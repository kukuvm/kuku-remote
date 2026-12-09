//! Subcommand runner for `kuku remote ...` & `kuku mcp ...`.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kuku_remote::{atomic_write_bytes, base64_decode, now_epoch_ms, resolve_remote_data_dir};
use serde_json::{Value, json};

use super::args::{
    AuthCommand, CopyEndpoint, ForwardSpec, McpCommand, RemoteCommand, TopCommand,
    TunnelSubcommand, help_banner, parse_cli_args,
};
use super::backend::{
    CliMcpDispatcher, run_dynamic_mcp_stdio_loop, run_mcp_config_command, run_mcp_status_command,
};
use super::state::CliState;

pub fn run_from_args(args: &[String]) -> i32 {
    let parsed = match parse_cli_args(args) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("error: {msg}");
            return 2;
        }
    };

    match parsed {
        TopCommand::Help => {
            println!("{}", help_banner());
            0
        }
        TopCommand::Version => {
            println!("kuku {}", kuku_proto::app_display_version());
            0
        }
        TopCommand::Auth(auth_cmd) => match auth_cmd {
            AuthCommand::Help => {
                println!("{}", help_banner());
                0
            }
            other => {
                let rt = build_cli_runtime();
                rt.block_on(run_auth_command(other))
            }
        },
        TopCommand::Mcp(mcp_cmd) => {
            let data_dir = resolve_remote_data_dir();
            match mcp_cmd {
                McpCommand::Help => {
                    println!("{}", help_banner());
                    0
                }
                McpCommand::Config { prefer_http } => run_mcp_config_command(&data_dir, prefer_http),
                McpCommand::Status { json } => {
                    let rt = build_cli_runtime();
                    rt.block_on(run_mcp_status_command(&data_dir, json))
                }
                McpCommand::Stdio => {
                    let rt = build_cli_runtime();
                    rt.block_on(run_dynamic_mcp_stdio_loop(data_dir))
                }
            }
        }
        TopCommand::Remote(remote_cmd) => {
            if matches!(*remote_cmd, RemoteCommand::Help) {
                println!("{}", help_banner());
                return 0;
            }
            let rt = build_cli_runtime();
            rt.block_on(run_remote_command(*remote_cmd))
        }
    }
}

fn build_cli_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("unable to initialize tokio runtime for kuku CLI")
}

fn extract_tool_error(tool_res: &Value) -> Option<(String, String, Value)> {
    if tool_res.get("isError").and_then(|v| v.as_bool()) == Some(true) {
        let sc = tool_res.get("structuredContent").cloned().unwrap_or(Value::Null);
        let code = sc
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("EXECUTION_FAILED")
            .to_owned();
        let msg = sc
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("MCP tool execution failed")
            .to_owned();
        return Some((code, msg, sc));
    }
    None
}

fn extract_image_bytes(tool_res: &Value) -> Option<Vec<u8>> {
    let arr = tool_res.get("content")?.as_array()?;
    for block in arr {
        if block.get("type").and_then(|v| v.as_str()) == Some("image")
            && let Some(b64) = block.get("data").and_then(|v| v.as_str())
        {
            return base64_decode(b64);
        }
    }
    None
}

fn resolve_effective_host(explicit: Option<&str>, state: &CliState) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.default_host_id.clone())
}

/// Ensures the target host is connected and in at least `min_mode` (`"background"` or `"operate"`).
/// When talking to the headless in-process backend (each CLI invocation is a fresh process!), this
/// seamlessly auto-connects and elevates the in-process `McpAdapterEngine` mode; when talking to
/// the live GUI proxy and the session is still in `'view'`, auto-elevates with a safe 120s sliding
/// lease so single-shot CLI actions work ergonomically out of the box!
async fn ensure_connected_and_mode(
    disp: &CliMcpDispatcher,
    host_id_opt: Option<&str>,
    min_mode: Option<&str>,
) -> Result<Option<String>, String> {
    let resolved_hid = host_id_opt.map(str::to_owned);
    if !disp.is_using_live_gui()
        && let Some(ref hid) = resolved_hid
    {
        let mut conn_args = json!({ "host_id": hid });
        if let Some(m) = min_mode {
            conn_args["mode"] = json!(m);
        }
        let res = disp.call_tool("kuku_connect", conn_args).await?;
        if let Some((code, msg, _)) = extract_tool_error(&res) {
            return Err(format!("{code}: {msg}"));
        }
        let actual_hid = res
            .get("structuredContent")
            .and_then(|sc| sc.get("host_id"))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .or(resolved_hid);
        return Ok(actual_hid);
    }

    if let Some(req_mode) = min_mode {
        let mut cap_args = json!({});
        if let Some(ref hid) = resolved_hid {
            cap_args["host_id"] = json!(hid);
        }
        let mut cap_res = disp.call_tool("kuku_capabilities", cap_args.clone()).await?;
        if let Some((code, _, _)) = extract_tool_error(&cap_res)
            && code == "HOST_NOT_CONNECTED"
            && let Some(ref hid) = resolved_hid
        {
            let conn_res = disp
                .call_tool(
                    "kuku_connect",
                    json!({ "host_id": hid, "mode": req_mode, "ttl_ms": 120_000 }),
                )
                .await?;
            if let Some((c2, m2, _)) = extract_tool_error(&conn_res) {
                return Err(format!("{c2}: {m2}"));
            }
            let actual_hid = conn_res
                .get("structuredContent")
                .and_then(|sc| sc.get("host_id"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .or(resolved_hid);
            return Ok(actual_hid);
        }

        let sc = cap_res.get("structuredContent").cloned().unwrap_or(Value::Null);
        let cur_mode = sc.get("mode").and_then(|v| v.as_str()).unwrap_or("view");
        let actual_hid = sc
            .get("host_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .or(resolved_hid);
        let needs_elevate = match req_mode {
            "operate" => cur_mode != "operate",
            "background" => cur_mode == "view",
            _ => false,
        };
        if needs_elevate {
            let mut mode_args = json!({
                "mode": req_mode,
                "ttl_ms": 120_000,
                "fallback_mode": if cur_mode == "background" { "background" } else { "view" },
            });
            if let Some(ref hid) = actual_hid {
                mode_args["host_id"] = json!(hid);
            }
            cap_res = disp.call_tool("kuku_set_mode", mode_args).await?;
            if let Some((code, msg, _)) = extract_tool_error(&cap_res) {
                return Err(format!("{code}: {msg}"));
            }
        }
        return Ok(actual_hid);
    }

    if !disp.is_using_live_gui() {
        // Read-only tool on headless backend without explicit `--host`: if default_host_id wasn't
        // set, caller will pass `{}` and receive clear `HOST_NOT_CONNECTED`.
    }
    Ok(resolved_hid)
}

fn write_png_file(dest: &Path, png_bytes: &[u8]) -> Result<String, String> {
    atomic_write_bytes(dest, png_bytes)?;
    Ok(dest.to_string_lossy().into_owned())
}

async fn capture_and_cache_snapshot(
    disp: &CliMcpDispatcher,
    cli_state: &mut CliState,
    host_id: Option<&str>,
    output_opt: Option<&str>,
    rect_opt: Option<[u32; 4]>,
    parent_token_opt: Option<&str>,
    max_edge_opt: Option<u32>,
) -> Result<Value, String> {
    let mut args = json!({});
    if let Some(hid) = host_id {
        args["host_id"] = json!(hid);
    }
    if let Some([x, y, w, h]) = rect_opt {
        args["rect"] = json!({ "x": x, "y": y, "width": w, "height": h });
    }
    if let Some(pt) = parent_token_opt {
        args["parent_snapshot_token"] = json!(pt);
    }
    if let Some(me) = max_edge_opt {
        args["max_edge"] = json!(me);
    }

    let res = disp.call_tool("kuku_screen_capture", args).await?;
    if let Some((code, msg, _)) = extract_tool_error(&res) {
        return Err(format!("{code}: {msg}"));
    }
    let png_bytes = extract_image_bytes(&res)
        .ok_or_else(|| "kuku_screen_capture returned no PNG image payload".to_owned())?;
    let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);

    let out_path = match output_opt {
        Some(raw) => PathBuf::from(raw),
        None => std::env::temp_dir().join(format!("kuku-snap-{}.png", now_epoch_ms())),
    };
    let saved_path = write_png_file(&out_path, &png_bytes)?;

    let token = sc
        .get("snapshot_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let snap_w = sc.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let snap_h = sc.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let mon_w = sc.get("monitor_width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let mon_h = sc.get("monitor_height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let cr = sc.get("crop_rect").cloned().unwrap_or(Value::Null);
    let crop_arr = [
        cr.get("x").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        cr.get("y").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        cr.get("width").and_then(|v| v.as_u64()).unwrap_or(mon_w as u64) as u32,
        cr.get("height").and_then(|v| v.as_u64()).unwrap_or(mon_h as u64) as u32,
    ];

    let resolved_hid = host_id
        .map(str::to_owned)
        .or_else(|| cli_state.default_host_id.clone())
        .unwrap_or_else(|| "default".to_owned());
    cli_state.record_snapshot(
        &disp.data_dir,
        &resolved_hid,
        &token,
        [snap_w, snap_h],
        [mon_w, mon_h],
        crop_arr,
    );

    Ok(json!({
        "ok": true,
        "path": saved_path,
        "snapshot_size": [snap_w, snap_h],
        "monitor_size": [mon_w, mon_h],
        "crop_rect": sc.get("crop_rect").cloned().unwrap_or_else(|| json!({"x":0,"y":0,"width":mon_w,"height":mon_h})),
        "scale": sc.get("scale").cloned().unwrap_or_else(|| json!([1.0, 1.0])),
        "snapshot_token": token,
    }))
}

async fn resolve_or_capture_snapshot_token(
    disp: &CliMcpDispatcher,
    cli_state: &mut CliState,
    host_id: Option<&str>,
    explicit_token: Option<&str>,
) -> Result<String, String> {
    if let Some(tok) = explicit_token.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(tok.to_owned());
    }
    if disp.is_using_live_gui()
        && let Some(cached) = cli_state.latest_snapshot_for(host_id)
        && now_epoch_ms().saturating_sub(cached.captured_at_ms) <= 290_000
    {
        return Ok(cached.snapshot_token.clone());
    }
    let cap = capture_and_cache_snapshot(disp, cli_state, host_id, None, None, None, None).await?;
    Ok(cap["snapshot_token"].as_str().unwrap_or("").to_owned())
}

fn parse_json_u32_pair(val: Option<&Value>) -> Option<[u32; 2]> {
    let arr = val?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    Some([arr[0].as_u64()? as u32, arr[1].as_u64()? as u32])
}

fn parse_json_crop_rect_u32(val: Option<&Value>) -> Option<[u32; 4]> {
    let cr = val?;
    if let Some(arr) = cr.as_array()
        && arr.len() == 4
    {
        return Some([
            arr[0].as_u64()? as u32,
            arr[1].as_u64()? as u32,
            arr[2].as_u64()? as u32,
            arr[3].as_u64()? as u32,
        ]);
    }
    Some([
        cr.get("x")?.as_u64()? as u32,
        cr.get("y")?.as_u64()? as u32,
        cr.get("width")?.as_u64()? as u32,
        cr.get("height")?.as_u64()? as u32,
    ])
}

fn handle_post_action_snapshot(
    tool_res: &Value,
    after_snap_opt: Option<&str>,
    cli_state: &mut CliState,
    data_dir: &Path,
    host_id: Option<&str>,
    sc: &mut Value,
) -> Result<(), String> {
    if let Some(next_tok) = sc.get("next_snapshot_token").and_then(|v| v.as_str()) {
        let hid = host_id
            .or(cli_state.default_host_id.as_deref())
            .unwrap_or("default")
            .to_owned();
        let prev = cli_state.latest_snapshot_for(Some(&hid)).cloned();
        let sw = sc
            .get("snapshot_width")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .or_else(|| prev.as_ref().map(|p| p.snapshot_size[0]))
            .unwrap_or(0);
        let sh = sc
            .get("snapshot_height")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .or_else(|| prev.as_ref().map(|p| p.snapshot_size[1]))
            .unwrap_or(0);
        let monitor_size = parse_json_u32_pair(sc.get("monitor_size"))
            .or_else(|| {
                let mw = sc.get("monitor_width").and_then(|v| v.as_u64())? as u32;
                let mh = sc.get("monitor_height").and_then(|v| v.as_u64())? as u32;
                Some([mw, mh])
            })
            .or_else(|| prev.as_ref().map(|p| p.monitor_size))
            .unwrap_or([sw, sh]);
        let crop_rect = parse_json_crop_rect_u32(sc.get("crop_rect"))
            .or_else(|| prev.as_ref().map(|p| p.crop_rect))
            .unwrap_or([0, 0, monitor_size[0], monitor_size[1]]);
        cli_state.record_snapshot(
            data_dir,
            &hid,
            next_tok,
            [sw, sh],
            monitor_size,
            crop_rect,
        );
    }
    if let Some(after_path) = after_snap_opt
        && let Some(png_bytes) = extract_image_bytes(tool_res)
    {
        let saved = write_png_file(Path::new(after_path), &png_bytes)?;
        if let Some(obj) = sc.as_object_mut() {
            obj.remove("mime_type");
            obj.insert("after_snap_path".to_owned(), json!(saved));
        }
    }
    Ok(())
}

async fn run_remote_command(cmd: RemoteCommand) -> i32 {
    let data_dir = resolve_remote_data_dir();
    let mut cli_state = CliState::load(&data_dir);
    let disp = CliMcpDispatcher::connect_auto(data_dir.clone()).await;

    match cmd {
        RemoteCommand::Help => {
            println!("{}", help_banner());
            0
        }
        RemoteCommand::Devices { json: as_json } => {
            let res = match disp.call_tool("kuku_list_devices", json!({})).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                return 0;
            }
            let devices = sc
                .get("devices")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if devices.is_empty() {
                println!("No known devices found (sign in or pair a host in KuKu Remote).");
                return 0;
            }
            println!(
                "{:<28} {:<22} {:<10} {:<11} {:<10}",
                "HOST_ID", "NAME", "PLATFORM", "STATE", "MODE"
            );
            for d in devices {
                let hid = d.get("host_id").and_then(|v| v.as_str()).unwrap_or("-");
                let name = d.get("host_name").and_then(|v| v.as_str()).unwrap_or(hid);
                let plat = d.get("platform").and_then(|v| v.as_str()).unwrap_or("-");
                let connected = d.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
                let online = d.get("online").and_then(|v| v.as_bool()).unwrap_or(connected);
                let state_str = if connected {
                    "connected"
                } else if online {
                    "online"
                } else {
                    "saved"
                };
                let mode = d.get("mode").and_then(|v| v.as_str()).unwrap_or("view");
                let marker = if cli_state.default_host_id.as_deref() == Some(hid) {
                    "*"
                } else {
                    " "
                };
                println!("{marker}{hid:<27} {name:<22} {plat:<10} {state_str:<11} {mode:<10}");
            }
            0
        }
        RemoteCommand::Connect {
            host_id_or_addr,
            mode,
            ttl_ms,
            fallback_mode,
            wait_pin,
            json: as_json,
        } => {
            let build_args = || {
                let mut a = json!({ "host_id": host_id_or_addr });
                if let Some(ref m) = mode {
                    a["mode"] = json!(m);
                }
                if let Some(t) = ttl_ms {
                    a["ttl_ms"] = json!(t);
                }
                if let Some(ref fb) = fallback_mode {
                    a["fallback_mode"] = json!(fb);
                }
                a
            };
            let mut res = match disp.call_tool("kuku_connect", build_args()).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((ref code, ref msg, _)) = extract_tool_error(&res)
                && code == "CREDENTIAL_REQUIRED"
                && wait_pin
            {
                let _ = disp
                    .call_tool(
                        "kuku_open_panel",
                        json!({ "panel": "pin_auth", "host_id": host_id_or_addr }),
                    )
                    .await;
                eprintln!(
                    "Waiting for human PIN authorization in KuKu Remote GUI for '{host_id_or_addr}' ({msg})..."
                );
                let wait_budget = Duration::from_millis(ttl_ms.unwrap_or(120_000).max(5_000));
                let deadline = Instant::now() + wait_budget;
                while Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(1_000)).await;
                    if let Ok(attempt) = disp.call_tool("kuku_connect", build_args()).await
                        && extract_tool_error(&attempt).is_none()
                    {
                        res = attempt;
                        break;
                    }
                }
            }
            if let Some((code, msg, sc)) = extract_tool_error(&res) {
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                } else {
                    eprintln!("error [{code}]: {msg}");
                }
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Some(hid) = sc.get("host_id").and_then(|v| v.as_str()) {
                cli_state.set_default_host(&data_dir, hid);
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
            } else {
                println!(
                    "Connected to {} ({}) [transport={}, rtt={}ms, mode={}]",
                    sc.get("host_name").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("host_id").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("transport_kind")
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                    sc.get("rtt_ms").and_then(|v| v.as_u64()).unwrap_or(0),
                    sc.get("mode").and_then(|v| v.as_str()).unwrap_or("view"),
                );
            }
            0
        }
        RemoteCommand::Disconnect {
            host_id,
            json: as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let mut args = json!({});
            if let Some(ref hid) = eff_host {
                args["host_id"] = json!(hid);
            }
            let res = match disp.call_tool("kuku_disconnect", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Some(hid) = sc.get("host_id").and_then(|v| v.as_str()) {
                cli_state.clear_default_host_if_matches(&data_dir, hid);
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
            } else {
                println!(
                    "Disconnected {}",
                    sc.get("host_id").and_then(|v| v.as_str()).unwrap_or("")
                );
            }
            0
        }
        RemoteCommand::Mode {
            mode,
            host_id,
            ttl_ms,
            fallback_mode,
            json: as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let _ = ensure_connected_and_mode(&disp, eff_host.as_deref(), None).await;
            let mut args = json!({ "mode": mode });
            if let Some(ref hid) = eff_host {
                args["host_id"] = json!(hid);
            }
            if let Some(t) = ttl_ms {
                args["ttl_ms"] = json!(t);
            }
            if let Some(ref fb) = fallback_mode {
                args["fallback_mode"] = json!(fb);
            }
            let res = match disp.call_tool("kuku_set_mode", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
            } else {
                println!(
                    "Host {} mode={} lease_remaining_ms={:?}",
                    sc.get("host_id").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("mode").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("mode_lease_remaining_ms").and_then(|v| v.as_u64()),
                );
            }
            0
        }
        RemoteCommand::Exec {
            host_id,
            cwd,
            shell,
            pwsh_file,
            read_stdin,
            env,
            timeout_ms,
            lease_mode,
            json: as_json,
            command,
            args: cmd_args,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let eff_lease = lease_mode.unwrap_or_else(|| "background".to_owned());
            if !disp.is_using_live_gui()
                && let Err(e) =
                    ensure_connected_and_mode(&disp, eff_host.as_deref(), Some(&eff_lease)).await
            {
                eprintln!("error: {e}");
                return 1;
            }

            let (final_cmd, final_args, stdin_payload) = if let Some(ref ps1_path) = pwsh_file {
                let script = match fs::read_to_string(ps1_path) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: failed to read --pwsh-file '{ps1_path}': {e}");
                        return 1;
                    }
                };
                let bin = shell
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("powershell")
                    .to_owned();
                let mut p_args = vec![
                    "-NoProfile".to_owned(),
                    "-NonInteractive".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-Command".to_owned(),
                    "-".to_owned(),
                ];
                p_args.extend(cmd_args);
                (bin, p_args, Some(script))
            } else {
                let stdin_str = if read_stdin {
                    let mut buf = String::new();
                    if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
                        eprintln!("error reading stdin: {e}");
                        return 1;
                    }
                    Some(buf)
                } else {
                    None
                };
                (command.unwrap_or_default(), cmd_args, stdin_str)
            };

            let mut tool_args = json!({
                "command": final_cmd,
                "lease_mode": eff_lease,
            });
            if !final_args.is_empty() {
                tool_args["args"] = json!(final_args);
            }
            if let Some(ref hid) = eff_host {
                tool_args["host_id"] = json!(hid);
            }
            if let Some(ref c) = cwd {
                tool_args["cwd"] = json!(c);
            }
            if pwsh_file.is_none()
                && let Some(ref sh) = shell
            {
                tool_args["shell"] = json!(sh);
            }
            if let Some(ref s) = stdin_payload {
                tool_args["stdin"] = json!(s);
            }
            if !env.is_empty() {
                let env_map: HashMap<String, String> = env.into_iter().collect();
                tool_args["env"] = json!(env_map);
            }
            if let Some(t) = timeout_ms {
                tool_args["timeout_ms"] = json!(t);
            }

            let mut res = match disp.call_tool("kuku_exec_command", tool_args.clone()).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((ref code, _, _)) = extract_tool_error(&res)
                && code == "HOST_NOT_CONNECTED"
                && let Some(ref hid) = eff_host
            {
                let _ = disp
                    .call_tool(
                        "kuku_connect",
                        json!({ "host_id": hid, "mode": "background", "ttl_ms": 120_000 }),
                    )
                    .await;
                if let Ok(retried) = disp.call_tool("kuku_exec_command", tool_args).await {
                    res = retried;
                }
            }

            if let Some((code, msg, sc)) = extract_tool_error(&res) {
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                } else {
                    eprintln!("error [{code}]: {msg}");
                }
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            let exit_code = sc.get("exit_code").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
            } else {
                if let Some(out) = sc.get("stdout").and_then(|v| v.as_str())
                    && !out.is_empty()
                {
                    print!("{out}");
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                }
                if let Some(err_out) = sc.get("stderr").and_then(|v| v.as_str())
                    && !err_out.is_empty()
                {
                    eprint!("{err_out}");
                    let _ = std::io::Write::flush(&mut std::io::stderr());
                }
            }
            exit_code
        }
        RemoteCommand::Cp {
            host_id,
            lease_mode,
            recursive,
            src,
            dst,
            json: as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let eff_lease = lease_mode.unwrap_or_else(|| "background".to_owned());
            let resolved_hid =
                match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some(eff_lease.as_str()))
                    .await
                {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match execute_cp_command(
                &disp,
                resolved_hid.as_deref(),
                &eff_lease,
                recursive,
                src,
                dst,
            )
            .await
            {
                Ok(summary) => {
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&summary).unwrap_or_default()
                        );
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        RemoteCommand::Ls {
            host_id,
            path,
            json: as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), None).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut args = json!({});
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            if let Some(ref p) = path {
                args["path"] = json!(p);
            }
            let res = match disp.call_tool("kuku_fs_list", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                return 0;
            }
            let listing = sc.get("listing").cloned().unwrap_or(Value::Null);
            println!(
                "Directory: {}",
                listing
                    .get("current_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or(".")
            );
            if let Some(entries) = listing.get("entries").and_then(|v| v.as_array()) {
                for e in entries {
                    let is_dir = e.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
                    let size = e.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
                    let name = e.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if is_dir {
                        println!("  {:>10}  {}/", "<DIR>", name);
                    } else {
                        println!("  {:>10}  {}", size, name);
                    }
                }
            }
            0
        }
        RemoteCommand::Snap {
            host_id,
            output,
            rect,
            parent_token,
            max_edge,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), None).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            match capture_and_cache_snapshot(
                &disp,
                &mut cli_state,
                resolved_hid.as_deref(),
                output.as_deref(),
                rect,
                parent_token.as_deref(),
                max_edge,
            )
            .await
            {
                Ok(summary) => {
                    // Always emit compact JSON without base64!
                    println!("{}", serde_json::to_string(&summary).unwrap_or_default());
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        RemoteCommand::Click {
            host_id,
            x,
            y,
            button,
            double,
            coord_space,
            after_snap,
            observe_ms,
            snapshot_token,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut tok = match resolve_or_capture_snapshot_token(
                &disp,
                &mut cli_state,
                resolved_hid.as_deref(),
                snapshot_token.as_deref(),
            )
            .await
            {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let action_name = if double { "double_click" } else { "click" };
            let build_click_args = |token_val: &str| {
                let mut a = json!({
                    "snapshot_token": token_val,
                    "x": x,
                    "y": y,
                    "action": action_name,
                    "button": button,
                    "coord_space": coord_space,
                });
                if let Some(ref hid) = resolved_hid {
                    a["host_id"] = json!(hid);
                }
                if after_snap.is_some() {
                    a["return_snapshot"] = json!(true);
                    a["observe_after_ms"] = json!(observe_ms.unwrap_or(350));
                } else if let Some(obs) = observe_ms {
                    a["observe_after_ms"] = json!(obs);
                }
                a
            };

            let mut res = match disp.call_tool("kuku_pointer_action", build_click_args(&tok)).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if snapshot_token.is_none()
                && let Some((ref code, _, _)) = extract_tool_error(&res)
                && matches!(
                    code.as_str(),
                    "SNAPSHOT_TOKEN_UNKNOWN"
                        | "SNAPSHOT_TOKEN_EXPIRED"
                        | "SNAPSHOT_EXPIRED"
                        | "SNAPSHOT_EPOCH_CHANGED"
                )
                && let Ok(fresh_cap) = capture_and_cache_snapshot(
                    &disp,
                    &mut cli_state,
                    resolved_hid.as_deref(),
                    None,
                    None,
                    None,
                    None,
                )
                .await
            {
                tok = fresh_cap["snapshot_token"].as_str().unwrap_or("").to_owned();
                if let Ok(retried) = disp.call_tool("kuku_pointer_action", build_click_args(&tok)).await {
                    res = retried;
                }
            }
            if let Some((code, msg, sc)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                let details = sc.get("error").and_then(|e| e.get("details"));
                if let Some(new_tok) = sc
                    .get("snapshot_token")
                    .or_else(|| details.and_then(|d| d.get("snapshot_token")))
                    .and_then(|v| v.as_str())
                    && let Some(ref hid) = resolved_hid
                {
                    let prev = cli_state.latest_snapshot_for(Some(hid)).cloned();
                    let snap_size = parse_json_u32_pair(details.and_then(|d| d.get("snapshot_size")))
                        .or_else(|| parse_json_u32_pair(sc.get("snapshot_size")))
                        .or_else(|| prev.as_ref().map(|p| p.snapshot_size))
                        .unwrap_or([0, 0]);
                    let mon_size = parse_json_u32_pair(details.and_then(|d| d.get("monitor_size")))
                        .or_else(|| parse_json_u32_pair(sc.get("monitor_size")))
                        .or_else(|| prev.as_ref().map(|p| p.monitor_size))
                        .unwrap_or(snap_size);
                    let crop_rect =
                        parse_json_crop_rect_u32(details.and_then(|d| d.get("crop_rect")))
                            .or_else(|| parse_json_crop_rect_u32(sc.get("crop_rect")))
                            .or_else(|| prev.as_ref().map(|p| p.crop_rect))
                            .unwrap_or([0, 0, mon_size[0], mon_size[1]]);
                    cli_state.record_snapshot(
                        &data_dir,
                        hid,
                        new_tok,
                        snap_size,
                        mon_size,
                        crop_rect,
                    );
                }
                return 1;
            }
            let mut sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Err(e) = handle_post_action_snapshot(
                &res,
                after_snap.as_deref(),
                &mut cli_state,
                &data_dir,
                resolved_hid.as_deref(),
                &mut sc,
            ) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Drag {
            host_id,
            x1,
            y1,
            x2,
            y2,
            duration_ms,
            coord_space,
            after_snap,
            observe_ms,
            snapshot_token,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let tok = match resolve_or_capture_snapshot_token(
                &disp,
                &mut cli_state,
                resolved_hid.as_deref(),
                snapshot_token.as_deref(),
            )
            .await
            {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut args = json!({
                "snapshot_token": tok,
                "action": "drag",
                "x": x1,
                "y": y1,
                "to_x": x2,
                "to_y": y2,
                "duration_ms": duration_ms,
                "coord_space": coord_space,
            });
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            if after_snap.is_some() {
                args["return_snapshot"] = json!(true);
                args["observe_after_ms"] = json!(observe_ms.unwrap_or(350));
            }
            let res = match disp.call_tool("kuku_pointer_action", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let mut sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Err(e) = handle_post_action_snapshot(
                &res,
                after_snap.as_deref(),
                &mut cli_state,
                &data_dir,
                resolved_hid.as_deref(),
                &mut sc,
            ) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Scroll {
            host_id,
            x,
            y,
            dx,
            dy,
            unit,
            coord_space,
            after_snap,
            observe_ms,
            snapshot_token,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let tok = match resolve_or_capture_snapshot_token(
                &disp,
                &mut cli_state,
                resolved_hid.as_deref(),
                snapshot_token.as_deref(),
            )
            .await
            {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut args = json!({
                "snapshot_token": tok,
                "x": x,
                "y": y,
                "dx": dx,
                "dy": dy,
                "unit": unit,
                "coord_space": coord_space,
            });
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            if after_snap.is_some() {
                args["return_snapshot"] = json!(true);
                args["observe_after_ms"] = json!(observe_ms.unwrap_or(350));
            }
            let res = match disp.call_tool("kuku_scroll", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let mut sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Err(e) = handle_post_action_snapshot(
                &res,
                after_snap.as_deref(),
                &mut cli_state,
                &data_dir,
                resolved_hid.as_deref(),
                &mut sc,
            ) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Key {
            host_id,
            chord,
            modifiers,
            after_snap,
            observe_ms,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut args = json!({ "key": chord });
            if !modifiers.is_empty() {
                args["modifiers"] = json!(modifiers);
            }
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            if after_snap.is_some() {
                args["return_snapshot"] = json!(true);
                args["observe_after_ms"] = json!(observe_ms.unwrap_or(350));
            }
            let res = match disp.call_tool("kuku_keyboard_key", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let mut sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Err(e) = handle_post_action_snapshot(
                &res,
                after_snap.as_deref(),
                &mut cli_state,
                &data_dir,
                resolved_hid.as_deref(),
                &mut sc,
            ) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Type {
            host_id,
            text,
            paste,
            crlf,
            sync_delay_ms,
            restore_clipboard,
            enter,
            after_snap,
            observe_ms,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let (tool_name, mut args) = if paste {
                (
                    "kuku_paste_text",
                    json!({
                        "text": text,
                        "line_ending": if crlf { "crlf" } else { "preserve" },
                        "sync_delay_ms": sync_delay_ms.unwrap_or(80),
                        "restore_clipboard": restore_clipboard,
                        "press_enter": enter,
                    }),
                )
            } else {
                ("kuku_keyboard_type", json!({ "text": text }))
            };
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            if after_snap.is_some() {
                args["return_snapshot"] = json!(true);
                args["observe_after_ms"] = json!(observe_ms.unwrap_or(350));
            }
            let res = match disp.call_tool(tool_name, args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            if !paste && enter {
                let mut enter_args = json!({ "key": "enter" });
                if let Some(ref hid) = resolved_hid {
                    enter_args["host_id"] = json!(hid);
                }
                let _ = disp.call_tool("kuku_keyboard_key", enter_args).await;
            }
            let mut sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            if let Err(e) = handle_post_action_snapshot(
                &res,
                after_snap.as_deref(),
                &mut cli_state,
                &data_dir,
                resolved_hid.as_deref(),
                &mut sc,
            ) {
                eprintln!("error: {e}");
                return 1;
            }
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Sys {
            host_id,
            action,
            json: _as_json,
        } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid = match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("operate")).await {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let mut args = json!({ "action": action });
            if let Some(ref hid) = resolved_hid {
                args["host_id"] = json!(hid);
            }
            let res = match disp.call_tool("kuku_system_act", args).await {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            if let Some((code, msg, _)) = extract_tool_error(&res) {
                eprintln!("error [{code}]: {msg}");
                return 1;
            }
            let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
            println!("{}", serde_json::to_string(&sc).unwrap_or_default());
            0
        }
        RemoteCommand::Forward { host_id, specs } => {
            let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
            let resolved_hid =
                match ensure_connected_and_mode(&disp, eff_host.as_deref(), Some("background")).await {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
            run_foreground_port_forwards(&disp, resolved_hid.as_deref(), &specs).await
        }
        RemoteCommand::Tunnel(tcmd) => match tcmd {
            TunnelSubcommand::List {
                host_id,
                json: as_json,
            } => {
                let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
                let mut args = json!({});
                if let Some(ref hid) = eff_host {
                    args["host_id"] = json!(hid);
                }
                let res = match disp.call_tool("kuku_tunnel_list", args).await {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    eprintln!("error [{code}]: {msg}");
                    return 1;
                }
                let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                } else if let Some(arr) = sc.get("tunnels").and_then(|v| v.as_array()) {
                    if arr.is_empty() {
                        println!("No active port-forward tunnels.");
                    } else {
                        for t in arr {
                            println!(
                                "{}: {}:{} -> {}:{} (active={}, tx={}B, rx={}B)",
                                t.get("tunnel_id").and_then(|v| v.as_str()).unwrap_or("-"),
                                t.get("bind_ip").and_then(|v| v.as_str()).unwrap_or("127.0.0.1"),
                                t.get("local_port").and_then(|v| v.as_u64()).unwrap_or(0),
                                t.get("remote_host").and_then(|v| v.as_str()).unwrap_or(""),
                                t.get("remote_port").and_then(|v| v.as_u64()).unwrap_or(0),
                                t.get("active_streams").and_then(|v| v.as_u64()).unwrap_or(0),
                                t.get("bytes_tx").and_then(|v| v.as_u64()).unwrap_or(0),
                                t.get("bytes_rx").and_then(|v| v.as_u64()).unwrap_or(0),
                            );
                        }
                    }
                }
                0
            }
            TunnelSubcommand::Open {
                host_id,
                spec,
                label,
                ttl_secs,
                json: as_json,
            } => {
                if !disp.is_using_live_gui() {
                    eprintln!(
                        "warning: KuKu Remote GUI is not running; background tunnels only outlive this command when GUI daemon is running (use 'kuku remote forward -L ...' for foreground forwarding)."
                    );
                }
                let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
                let resolved_hid = match ensure_connected_and_mode(
                    &disp,
                    eff_host.as_deref(),
                    Some("background"),
                )
                .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                let mut args = json!({
                    "bind_ip": spec.bind_ip,
                    "local_port": spec.local_port,
                    "remote_host": spec.remote_host,
                    "remote_port": spec.remote_port,
                });
                if let Some(ref hid) = resolved_hid {
                    args["host_id"] = json!(hid);
                }
                if let Some(ref l) = label {
                    args["label"] = json!(l);
                }
                if let Some(ttl) = ttl_secs {
                    args["ttl_secs"] = json!(ttl);
                }
                let res = match disp.call_tool("kuku_tunnel_open", args).await {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    eprintln!("error [{code}]: {msg}");
                    return 1;
                }
                let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                } else {
                    let t = sc.get("tunnel").cloned().unwrap_or(Value::Null);
                    println!(
                        "Opened tunnel {}: {}:{} -> {}:{}",
                        t.get("tunnel_id").and_then(|v| v.as_str()).unwrap_or(""),
                        t.get("bind_ip").and_then(|v| v.as_str()).unwrap_or("127.0.0.1"),
                        t.get("local_port").and_then(|v| v.as_u64()).unwrap_or(0),
                        t.get("remote_host").and_then(|v| v.as_str()).unwrap_or(""),
                        t.get("remote_port").and_then(|v| v.as_u64()).unwrap_or(0),
                    );
                }
                0
            }
            TunnelSubcommand::Close {
                host_id,
                tunnel_id,
                all,
                json: as_json,
            } => {
                let eff_host = resolve_effective_host(host_id.as_deref(), &cli_state);
                let resolved_hid = match ensure_connected_and_mode(
                    &disp,
                    eff_host.as_deref(),
                    Some("background"),
                )
                .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                let mut args = json!({ "all": all });
                if let Some(ref hid) = resolved_hid {
                    args["host_id"] = json!(hid);
                }
                if let Some(ref tid) = tunnel_id {
                    args["tunnel_id"] = json!(tid);
                }
                let res = match disp.call_tool("kuku_tunnel_close", args).await {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                };
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    eprintln!("error [{code}]: {msg}");
                    return 1;
                }
                let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&sc).unwrap_or_default());
                } else {
                    println!(
                        "Closed {} tunnel(s).",
                        sc.get("closed_count").and_then(|v| v.as_u64()).unwrap_or(0)
                    );
                }
                0
            }
        },
    }
}

async fn run_foreground_port_forwards(
    disp: &CliMcpDispatcher,
    host_id: Option<&str>,
    specs: &[ForwardSpec],
) -> i32 {
    let mut opened_ids: Vec<String> = Vec::new();
    for spec in specs {
        let mut args = json!({
            "bind_ip": spec.bind_ip,
            "local_port": spec.local_port,
            "remote_host": spec.remote_host,
            "remote_port": spec.remote_port,
            "label": "kuku-cli-forward",
        });
        if let Some(hid) = host_id {
            args["host_id"] = json!(hid);
        }
        let res = match disp.call_tool("kuku_tunnel_open", args).await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error opening forward: {e}");
                for id in &opened_ids {
                    let mut cargs = json!({ "tunnel_id": id });
                    if let Some(hid) = host_id {
                        cargs["host_id"] = json!(hid);
                    }
                    let _ = disp.call_tool("kuku_tunnel_close", cargs).await;
                }
                return 1;
            }
        };
        if let Some((code, msg, _)) = extract_tool_error(&res) {
            eprintln!("error [{code}]: {msg}");
            for id in &opened_ids {
                let mut cargs = json!({ "tunnel_id": id });
                if let Some(hid) = host_id {
                    cargs["host_id"] = json!(hid);
                }
                let _ = disp.call_tool("kuku_tunnel_close", cargs).await;
            }
            return 1;
        }
        let t = res["structuredContent"]["tunnel"].clone();
        let tid = t.get("tunnel_id").and_then(|v| v.as_str()).unwrap_or("").to_owned();
        println!(
            "Forwarding {}:{} -> {}:{} (tunnel_id={})",
            t.get("bind_ip").and_then(|v| v.as_str()).unwrap_or("127.0.0.1"),
            t.get("local_port").and_then(|v| v.as_u64()).unwrap_or(0),
            t.get("remote_host").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("remote_port").and_then(|v| v.as_u64()).unwrap_or(0),
            tid
        );
        opened_ids.push(tid);
    }

    eprintln!("Port forwarding active over E2EE KRP tunnel. Press Ctrl+C to stop.");
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("\nClosing {} port-forward tunnel(s)...", opened_ids.len());
    for id in &opened_ids {
        let mut cargs = json!({ "tunnel_id": id });
        if let Some(hid) = host_id {
            cargs["host_id"] = json!(hid);
        }
        let _ = disp.call_tool("kuku_tunnel_close", cargs).await;
    }
    0
}

fn to_abs_local_string(raw: &str) -> String {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        return p.to_string_lossy().into_owned();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(&p).to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw.to_owned())
}

fn join_remote_path(base: &str, child: &str) -> String {
    let b = base.trim_end_matches(['/', '\\']);
    if b.is_empty() || b == "." {
        child.to_owned()
    } else {
        format!("{b}/{child}")
    }
}

async fn execute_cp_command(
    disp: &CliMcpDispatcher,
    host_id: Option<&str>,
    lease_mode: &str,
    recursive: bool,
    src: CopyEndpoint,
    dst: CopyEndpoint,
) -> Result<Value, String> {
    match (src, dst) {
        (CopyEndpoint::Local(local_src_raw), CopyEndpoint::Remote(remote_dst)) => {
            let local_src_abs = PathBuf::from(to_abs_local_string(&local_src_raw));
            if !local_src_abs.exists() {
                return Err(format!("local source does not exist: {}", local_src_abs.display()));
            }
            if local_src_abs.is_dir() {
                if !recursive {
                    return Err(format!(
                        "'{}' is a directory; pass '-r' to copy recursively",
                        local_src_abs.display()
                    ));
                }
                let mut stat_args = json!({ "path": remote_dst });
                if let Some(hid) = host_id {
                    stat_args["host_id"] = json!(hid);
                }
                let st_res = disp.call_tool("kuku_fs_stat", stat_args).await?;
                let dst_exists_dir = extract_tool_error(&st_res).is_none()
                    && st_res["structuredContent"]["entry"]["is_dir"]
                        .as_bool()
                        .unwrap_or(false);
                let target_root = if dst_exists_dir
                    || remote_dst.ends_with('/')
                    || remote_dst.ends_with('\\')
                    || remote_dst == "."
                {
                    let dir_name = local_src_abs
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("dir");
                    join_remote_path(&remote_dst, dir_name)
                } else {
                    remote_dst.clone()
                };
                let mut files_copied = 0u64;
                upload_dir_recursive(
                    disp,
                    host_id,
                    lease_mode,
                    &local_src_abs,
                    &target_root,
                    &mut files_copied,
                )
                .await?;
                Ok(json!({
                    "ok": true,
                    "direction": "upload",
                    "recursive": true,
                    "files_copied": files_copied,
                    "remote_path": target_root,
                }))
            } else {
                eprintln!("Uploading {} -> remote:{} ...", local_src_abs.display(), remote_dst);
                let mut args = json!({
                    "local_path": local_src_abs.to_string_lossy(),
                    "remote_path": remote_dst,
                    "lease_mode": lease_mode,
                });
                if let Some(hid) = host_id {
                    args["host_id"] = json!(hid);
                }
                let res = disp.call_tool("kuku_fs_upload", args).await?;
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    return Err(format!("{code}: {msg}"));
                }
                let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
                eprintln!(
                    "Uploaded -> {} (dedup={})",
                    sc.get("remote_path").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("dedup_hit").and_then(|v| v.as_bool()).unwrap_or(false)
                );
                Ok(sc)
            }
        }
        (CopyEndpoint::Remote(remote_src), CopyEndpoint::Local(local_dst_raw)) => {
            let local_dst_abs = PathBuf::from(to_abs_local_string(&local_dst_raw));
            let mut stat_args = json!({ "path": remote_src });
            if let Some(hid) = host_id {
                stat_args["host_id"] = json!(hid);
            }
            let st_res = disp.call_tool("kuku_fs_stat", stat_args).await?;
            if let Some((code, msg, _)) = extract_tool_error(&st_res) {
                return Err(format!("{code}: {msg}"));
            }
            let st_sc = &st_res["structuredContent"];
            if st_sc.get("exists").and_then(|v| v.as_bool()) == Some(false) {
                return Err(format!("FILE_NOT_FOUND: remote path '{remote_src}' does not exist"));
            }
            let remote_is_dir = st_sc["entry"]["is_dir"].as_bool().unwrap_or(false);
            if remote_is_dir {
                if !recursive {
                    return Err(format!(
                        "'remote:{remote_src}' is a directory; pass '-r' to copy recursively"
                    ));
                }
                let target_local_root = if local_dst_abs.is_dir() {
                    let base = Path::new(&remote_src)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("remote_dir");
                    local_dst_abs.join(base)
                } else {
                    local_dst_abs.clone()
                };
                let mut files_copied = 0u64;
                download_dir_recursive(
                    disp,
                    host_id,
                    &remote_src,
                    &target_local_root,
                    &mut files_copied,
                )
                .await?;
                Ok(json!({
                    "ok": true,
                    "direction": "download",
                    "recursive": true,
                    "files_copied": files_copied,
                    "local_path": target_local_root.to_string_lossy(),
                }))
            } else {
                eprintln!(
                    "Downloading remote:{remote_src} -> {} ...",
                    local_dst_abs.display()
                );
                let mut args = json!({
                    "remote_path": remote_src,
                    "local_path": local_dst_abs.to_string_lossy(),
                });
                if local_dst_raw.ends_with('/') || local_dst_raw.ends_with('\\') || local_dst_abs.is_dir() {
                    args = json!({
                        "remote_path": remote_src,
                        "local_dir": local_dst_abs.to_string_lossy(),
                    });
                }
                if let Some(hid) = host_id {
                    args["host_id"] = json!(hid);
                }
                let res = disp.call_tool("kuku_fs_download", args).await?;
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    return Err(format!("{code}: {msg}"));
                }
                let sc = res.get("structuredContent").cloned().unwrap_or(Value::Null);
                eprintln!(
                    "Downloaded -> {} ({} bytes)",
                    sc.get("local_path").and_then(|v| v.as_str()).unwrap_or(""),
                    sc.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0)
                );
                Ok(sc)
            }
        }
        _ => Err("invalid copy endpoints".into()),
    }
}

fn upload_dir_recursive<'a>(
    disp: &'a CliMcpDispatcher,
    host_id: Option<&'a str>,
    lease_mode: &'a str,
    local_dir: &'a Path,
    remote_dir: &'a str,
    files_copied: &'a mut u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + 'a>> {
    Box::pin(async move {
        let mut mk_args = json!({ "path": remote_dir });
        if let Some(hid) = host_id {
            mk_args["host_id"] = json!(hid);
        }
        let mk_res = disp.call_tool("kuku_fs_mkdir", mk_args).await?;
        if let Some((code, msg, _)) = extract_tool_error(&mk_res) {
            return Err(format!("{code}: {msg}"));
        }
        let rd = fs::read_dir(local_dir)
            .map_err(|e| format!("failed to read local dir {}: {e}", local_dir.display()))?;
        for item in rd.flatten() {
            let p = item.path();
            let fname = item.file_name().to_string_lossy().into_owned();
            let child_remote = join_remote_path(remote_dir, &fname);
            if p.is_dir() {
                upload_dir_recursive(disp, host_id, lease_mode, &p, &child_remote, files_copied)
                    .await?;
            } else if p.is_file() {
                eprintln!("  -> remote:{child_remote}");
                let mut up_args = json!({
                    "local_path": p.to_string_lossy(),
                    "remote_path": child_remote,
                    "lease_mode": lease_mode,
                });
                if let Some(hid) = host_id {
                    up_args["host_id"] = json!(hid);
                }
                let res = disp.call_tool("kuku_fs_upload", up_args).await?;
                if let Some((code, msg, _)) = extract_tool_error(&res) {
                    return Err(format!("{code}: {msg}"));
                }
                *files_copied += 1;
            }
        }
        Ok(())
    })
}

fn download_dir_recursive<'a>(
    disp: &'a CliMcpDispatcher,
    host_id: Option<&'a str>,
    remote_dir: &'a str,
    local_dir: &'a Path,
    files_copied: &'a mut u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + 'a>> {
    Box::pin(async move {
        fs::create_dir_all(local_dir)
            .map_err(|e| format!("failed to create local dir {}: {e}", local_dir.display()))?;
        let mut ls_args = json!({ "path": remote_dir });
        if let Some(hid) = host_id {
            ls_args["host_id"] = json!(hid);
        }
        let ls_res = disp.call_tool("kuku_fs_list", ls_args).await?;
        if let Some((code, msg, _)) = extract_tool_error(&ls_res) {
            return Err(format!("{code}: {msg}"));
        }
        if let Some(entries) = ls_res["structuredContent"]["listing"]["entries"].as_array() {
            for entry in entries {
                let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name.is_empty() || name == "." || name == ".." {
                    continue;
                }
                let rpath = entry
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| join_remote_path(remote_dir, name));
                let is_dir = entry.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
                let lchild = local_dir.join(name);
                if is_dir {
                    download_dir_recursive(disp, host_id, &rpath, &lchild, files_copied).await?;
                } else {
                    eprintln!("  <- {}", lchild.display());
                    let mut dl_args = json!({
                        "remote_path": rpath,
                        "local_path": lchild.to_string_lossy(),
                    });
                    if let Some(hid) = host_id {
                        dl_args["host_id"] = json!(hid);
                    }
                    let res = disp.call_tool("kuku_fs_download", dl_args).await?;
                    if let Some((code, msg, _)) = extract_tool_error(&res) {
                        return Err(format!("{code}: {msg}"));
                    }
                    *files_copied += 1;
                }
            }
        }
        Ok(())
    })
}

fn find_sibling_agent_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "kuku-remote-agent.exe"
    } else {
        "kuku-remote-agent"
    };
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        let cand = dir.join(bin_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    for prefix in ["/usr/local/bin", "/usr/bin"] {
        let cand = Path::new(prefix).join(bin_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let cand = home.join(".local/bin").join(bin_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn detect_cli_hostname() -> String {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(key) {
            let clean = v.trim();
            if !clean.is_empty() {
                return clean.chars().take(64).collect();
            }
        }
    }
    if let Ok(raw) = fs::read_to_string("/etc/hostname") {
        let clean = raw.trim();
        if !clean.is_empty() {
            return clean.chars().take(64).collect();
        }
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().chars().take(64).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "kuku-cli-host".to_owned())
}

fn load_or_create_cli_device_id(data_dir: &Path) -> String {
    let p = data_dir.join("device_id.txt");
    if let Ok(existing) = fs::read_to_string(&p) {
        let clean = existing.trim();
        if !clean.is_empty() {
            return clean.to_owned();
        }
    }
    let _ = fs::create_dir_all(data_dir);
    let fresh = format!("kcremote-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let _ = atomic_write_bytes(&p, fresh.as_bytes());
    fresh
}

fn cli_node_kind_and_platform() -> (kuku_proto::RemoteNodeKind, &'static str) {
    if cfg!(target_os = "macos") {
        (kuku_proto::RemoteNodeKind::MacOsDesktop, "macos")
    } else if cfg!(target_os = "windows") {
        (kuku_proto::RemoteNodeKind::WindowsDesktop, "windows")
    } else {
        (kuku_proto::RemoteNodeKind::LinuxDesktop, "linux")
    }
}

fn compute_cli_sas_code_6(pubkey_hex: &str, qr_id: &str) -> String {
    let hex = kuku_proto::sha256_hex_str(&format!("kuku-sas-v1:{pubkey_hex}:{qr_id}"));
    let val = u32::from_str_radix(&hex[..8], 16).unwrap_or(0) % 1_000_000;
    format!("{val:06}")
}

#[allow(clippy::type_complexity)]
fn render_cli_qr_half_blocks(payload: &str) -> Option<String> {
    let data = payload.as_bytes();
    const SPECS: &[(usize, usize, usize, usize, usize, usize, usize, &[usize])] = &[
        (1, 26, 7, 1, 19, 0, 0, &[]),
        (2, 44, 10, 1, 34, 0, 0, &[6, 18]),
        (3, 70, 15, 1, 55, 0, 0, &[6, 22]),
        (4, 100, 20, 1, 80, 0, 0, &[6, 26]),
        (5, 134, 26, 1, 108, 0, 0, &[6, 30]),
        (6, 172, 18, 2, 68, 0, 0, &[6, 34]),
        (7, 196, 20, 2, 78, 0, 0, &[6, 22, 38]),
        (8, 242, 24, 2, 97, 0, 0, &[6, 24, 42]),
        (9, 292, 30, 2, 116, 0, 0, &[6, 26, 46]),
        (10, 346, 18, 2, 68, 2, 69, &[6, 28, 50]),
        (11, 404, 20, 4, 81, 0, 0, &[6, 30, 54]),
        (12, 466, 24, 2, 92, 2, 93, &[6, 32, 58]),
    ];

    let spec = SPECS.iter().find(|&&(ver, _, _, g1b, g1d, g2b, g2d, _)| {
        let cap_bytes = g1b * g1d + g2b * g2d;
        let hdr_bits = 4 + if ver <= 9 { 8 } else { 16 };
        (hdr_bits + data.len() * 8) <= cap_bytes * 8
    })?;
    let (ver, _total_cw, ec_len, g1_blocks, g1_dcw, g2_blocks, g2_dcw, align) = *spec;
    let total_data_cw = g1_blocks * g1_dcw + g2_blocks * g2_dcw;

    let mut bits: Vec<bool> = Vec::with_capacity(total_data_cw * 8);
    let push_bits = |v: &mut Vec<bool>, val: usize, n: usize| {
        for i in (0..n).rev() {
            v.push(((val >> i) & 1) != 0);
        }
    };
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len(), if ver <= 9 { 8 } else { 16 });
    for &b in data {
        push_bits(&mut bits, b as usize, 8);
    }
    let term = (total_data_cw * 8).saturating_sub(bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut codewords: Vec<u8> = Vec::with_capacity(total_data_cw);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }
    let mut pad_toggle = false;
    while codewords.len() < total_data_cw {
        codewords.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }

    let gf_mul = |mut a: u8, mut b: u8| -> u8 {
        let mut res = 0u8;
        for _ in 0..8 {
            if (b & 1) != 0 {
                res ^= a;
            }
            let hi = (a & 0x80) != 0;
            a <<= 1;
            if hi {
                a ^= 0x1D;
            }
            b >>= 1;
        }
        res
    };
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    let rs_encode = |block: &[u8]| -> Vec<u8> {
        let mut rem = vec![0u8; ec_len];
        for &b in block {
            let factor = b ^ rem[0];
            rem.rotate_left(1);
            rem[ec_len - 1] = 0;
            for (r, &g) in rem.iter_mut().zip(poly.iter().skip(1)) {
                *r ^= gf_mul(g, factor);
            }
        }
        rem
    };

    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut offset = 0usize;
    for _ in 0..g1_blocks {
        let b = &codewords[offset..offset + g1_dcw];
        offset += g1_dcw;
        ec_blocks.push(rs_encode(b));
        data_blocks.push(b);
    }
    for _ in 0..g2_blocks {
        let b = &codewords[offset..offset + g2_dcw];
        offset += g2_dcw;
        ec_blocks.push(rs_encode(b));
        data_blocks.push(b);
    }

    let max_dcw = g1_dcw.max(g2_dcw);
    let mut interleaved: Vec<u8> = Vec::with_capacity(total_data_cw + ec_blocks.len() * ec_len);
    for i in 0..max_dcw {
        for b in &data_blocks {
            if i < b.len() {
                interleaved.push(b[i]);
            }
        }
    }
    for i in 0..ec_len {
        for eb in &ec_blocks {
            interleaved.push(eb[i]);
        }
    }

    let size = ver * 4 + 17;
    let mut modules = vec![vec![false; size]; size];
    let mut is_fn = vec![vec![false; size]; size];
    let mut set_fn = |r: usize, c: usize, dark: bool| {
        if r < size && c < size {
            modules[r][c] = dark;
            is_fn[r][c] = true;
        }
    };

    for &(fr, fc) in &[(0usize, 0usize), (0, size - 7), (size - 7, 0)] {
        for dr in -1isize..=7 {
            for dc in -1isize..=7 {
                let r = fr as isize + dr;
                let c = fc as isize + dc;
                if r >= 0 && r < size as isize && c >= 0 && c < size as isize {
                    let in_box = (0..=6).contains(&dr) && (0..=6).contains(&dc);
                    let dark = in_box
                        && (dr == 0
                            || dr == 6
                            || dc == 0
                            || dc == 6
                            || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                    set_fn(r as usize, c as usize, dark);
                }
            }
        }
    }

    for i in 8..(size - 8) {
        set_fn(6, i, i % 2 == 0);
        set_fn(i, 6, i % 2 == 0);
    }

    for &ar in align {
        for &ac in align {
            let overlaps_finder =
                (ar < 9 && (ac < 9 || ac >= size - 8)) || (ar >= size - 8 && ac < 9);
            if overlaps_finder {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let dark = dr.abs().max(dc.abs()) != 1;
                    set_fn((ar as isize + dr) as usize, (ac as isize + dc) as usize, dark);
                }
            }
        }
    }

    set_fn(size - 8, 8, true);
    for i in 0..9 {
        if i != 6 {
            set_fn(8, i, false);
            set_fn(i, 8, false);
        }
    }
    for i in 0..8 {
        set_fn(8, size - 1 - i, false);
        set_fn(size - 1 - i, 8, false);
    }
    if ver >= 7 {
        let mut v_rem = ver as u32;
        for _ in 0..12 {
            v_rem = (v_rem << 1) ^ ((v_rem >> 11) * 0x1F25);
        }
        let v_bits = ((ver as u32) << 12) | v_rem;
        for i in 0..18 {
            let dark = ((v_bits >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_fn(a, b, dark);
            set_fn(b, a, dark);
        }
    }

    let mut bit_idx = 0usize;
    let total_bits = interleaved.len() * 8;
    let mut right = size as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for dx in 0..2isize {
                let c = (right - dx) as usize;
                if !is_fn[r][c] {
                    let raw_bit = if bit_idx < total_bits {
                        ((interleaved[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    bit_idx += 1;
                    let mask = (r + c).is_multiple_of(2);
                    modules[r][c] = raw_bit ^ mask;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    let fmt: u16 = 0x77C4;
    for (i, row) in modules.iter_mut().enumerate().take(6) {
        row[8] = ((fmt >> i) & 1) != 0;
    }
    modules[7][8] = ((fmt >> 6) & 1) != 0;
    modules[8][8] = ((fmt >> 7) & 1) != 0;
    modules[8][7] = ((fmt >> 8) & 1) != 0;
    for i in 9..15 {
        modules[8][14 - i] = ((fmt >> i) & 1) != 0;
    }
    for i in 0..8 {
        modules[8][size - 1 - i] = ((fmt >> i) & 1) != 0;
    }
    for i in 8..15 {
        modules[size - 15 + i][8] = ((fmt >> i) & 1) != 0;
    }

    let quiet = 2usize;
    let total = size + quiet * 2;
    let is_light = |r: usize, c: usize| -> bool {
        if r < quiet || c < quiet || r >= quiet + size || c >= quiet + size {
            true
        } else {
            !modules[r - quiet][c - quiet]
        }
    };
    let mut out = String::new();
    let mut r = 0usize;
    while r < total {
        out.push_str("  ");
        for c in 0..total {
            let top = is_light(r, c);
            let bot = if r + 1 < total { is_light(r + 1, c) } else { true };
            out.push(match (top, bot) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
        r += 2;
    }
    Some(out)
}

async fn run_auth_command(cmd: AuthCommand) -> i32 {
    use std::io::Write;
    let ctrl_dir = resolve_remote_data_dir();
    match cmd {
        AuthCommand::Help => {
            println!("{}", help_banner());
            0
        }
        AuthCommand::Logout {
            controller_only,
            json,
        } => {
            kuku_remote::clear_cloud_session(&ctrl_dir);
            let _ = fs::remove_file(ctrl_dir.join("account.json"));
            if !controller_only && cfg!(target_os = "linux") {
                for agent_dir in [
                    PathBuf::from("/etc/kuku-remote-agent"),
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .unwrap_or_default()
                        .join(".config/kuku-remote-agent"),
                ] {
                    if agent_dir.join("cloud_session.json").is_file() {
                        kuku_remote::clear_cloud_session(&agent_dir);
                    }
                }
            }
            if json {
                println!("{}", json!({ "ok": true, "signed_out": true }));
            } else {
                println!("Signed out local KuKu CLI session.");
            }
            0
        }
        AuthCommand::Login {
            token,
            name,
            email,
            password_stdin,
            cloud_url,
            allow_mcp,
            controller_only,
            agent_only,
            status,
            json,
        } => {
            if status {
                let ctrl_sess = kuku_remote::load_cloud_session(&ctrl_dir);
                let agent_bin = find_sibling_agent_binary();
                if json {
                    println!(
                        "{}",
                        json!({
                            "ok": true,
                            "controller_signed_in": ctrl_sess.is_some(),
                            "controller_email": ctrl_sess.as_ref().map(|c| c.lease.email.clone()),
                            "controller_user_id": ctrl_sess.as_ref().map(|c| c.lease.user_id.clone()),
                            "controller_data_dir": ctrl_dir.display().to_string(),
                            "agent_installed": agent_bin.is_some(),
                        })
                    );
                } else {
                    if let Some(ref cs) = ctrl_sess {
                        println!(
                            "Controller CLI : Signed in as {} ({})",
                            cs.lease.email, cs.cloud_base_url
                        );
                    } else {
                        println!("Controller CLI : Not signed in (run 'kuku login')");
                    }
                    if let Some(bin) = agent_bin {
                        let _ = std::process::Command::new(bin).arg("status").status();
                    }
                }
                return 0;
            }

            let is_linux_headless_or_root = cfg!(target_os = "linux")
                && (std::env::var("USER").as_deref() == Ok("root")
                    || std::env::var_os("SUDO_USER").is_some()
                    || (std::env::var_os("DISPLAY").is_none()
                        && std::env::var_os("WAYLAND_DISPLAY").is_none()));
            let prefer_agent =
                !controller_only && (agent_only || is_linux_headless_or_root);

            if prefer_agent && let Some(agent_bin) = find_sibling_agent_binary() {
                let mut cmd_proc = std::process::Command::new(&agent_bin);
                if let Some(ref tok) = token {
                    cmd_proc.args(["enroll", "--token", tok]);
                } else {
                    cmd_proc.arg("bind");
                }
                if let Some(ref nm) = name {
                    cmd_proc.args(["--name", nm]);
                }
                if let Some(ref em) = email {
                    cmd_proc.args(["--email", em]);
                }
                if password_stdin {
                    cmd_proc.arg("--password-stdin");
                }
                if let Some(ref cu) = cloud_url {
                    cmd_proc.args(["--cloud-url", cu]);
                }
                if allow_mcp {
                    cmd_proc.arg("--allow-mcp");
                }
                match cmd_proc.status() {
                    Ok(st) => {
                        let code = st.code().unwrap_or(1);
                        if code == 0
                            && std::env::var("USER").as_deref() != Ok("root")
                            && let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
                        {
                            let user_agent_dir = home.join(".config/kuku-remote-agent");
                            if let Some(cs) = kuku_remote::load_cloud_session(&user_agent_dir) {
                                let _ = kuku_remote::save_cloud_session(&ctrl_dir, &cs);
                            }
                        }
                        return code;
                    }
                    Err(e) => {
                        eprintln!("error: failed to launch {}: {e}", agent_bin.display());
                        return 1;
                    }
                }
            }

            // Native Controller CLI Cloud Pairing (QR Code / One-Click Token / Email+Password)
            let eff_cloud_url = cloud_url
                .as_deref()
                .map(|s| s.trim().trim_end_matches('/'))
                .filter(|s| !s.is_empty())
                .unwrap_or(kuku_proto::DEFAULT_OFFICIAL_CLOUD_URL)
                .to_owned();
            let dev_id = load_or_create_cli_device_id(&ctrl_dir);
            let dev_name = name
                .map(|s| s.trim().chars().take(64).collect::<String>())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(detect_cli_hostname);
            let host_key = match kuku_remote::HostIdentityKeypair::load_or_generate(&ctrl_dir) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let (node_kind, os_plat) = cli_node_kind_and_platform();
            let cli = kuku_remote::CloudClient::new(&eff_cloud_url);

            if let Some(tok) = token.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                let req = kuku_proto::CloudDeviceEnrollRedeemRequest {
                    enroll_token: tok,
                    device_id: dev_id.clone(),
                    device_name: dev_name.clone(),
                    os_platform: os_plat.to_owned(),
                    node_kind,
                    apk_flavor: None,
                    public_key_hex: host_key.pubkey_hex(),
                };
                match cli.redeem_device_enroll_token(&req).await {
                    Ok(redeemed) => {
                        if let Err(e) = kuku_remote::save_cloud_session(
                            &ctrl_dir,
                            &kuku_remote::PersistedCloudSession {
                                cloud_base_url: eff_cloud_url,
                                access_token: redeemed.login.access_token,
                                refresh_token: redeemed.login.refresh_token,
                                lease: redeemed.login.lease.clone(),
                            },
                        ) {
                            eprintln!("error: {e}");
                            return 1;
                        }
                        if json {
                            println!(
                                "{}",
                                json!({
                                    "ok": true,
                                    "device_id": dev_id,
                                    "email": redeemed.login.lease.email,
                                })
                            );
                        } else {
                            println!(
                                "[OK] Signed in KuKu CLI ({dev_name} · {dev_id}) as {}.",
                                redeemed.login.lease.email
                            );
                        }
                        return 0;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                }
            }

            if let Some(em) = email.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                let mut pw = String::new();
                if !password_stdin {
                    eprint!("Enter KuKu Cloud password for {em}: ");
                    let _ = std::io::stderr().flush();
                }
                if let Err(e) = std::io::stdin().read_line(&mut pw) {
                    eprintln!("error: failed reading password: {e}");
                    return 1;
                }
                let clean_pw = pw.trim().to_owned();
                kuku_remote::zeroize_string(&mut pw);
                let login_req = kuku_proto::CloudLoginRequest {
                    email: em,
                    password: clean_pw,
                    device_id: dev_id.clone(),
                    device_name: dev_name.clone(),
                    os_platform: os_plat.to_owned(),
                    node_kind,
                    apk_flavor: None,
                    public_key_hex: host_key.pubkey_hex(),
                };
                match cli.login(&login_req).await {
                    Ok(resp) => {
                        if let Err(e) = kuku_remote::save_cloud_session(
                            &ctrl_dir,
                            &kuku_remote::PersistedCloudSession {
                                cloud_base_url: eff_cloud_url,
                                access_token: resp.access_token,
                                refresh_token: resp.refresh_token,
                                lease: resp.lease.clone(),
                            },
                        ) {
                            eprintln!("error: {e}");
                            return 1;
                        }
                        println!(
                            "[OK] Signed in KuKu CLI ({dev_name} · {dev_id}) as {}.",
                            resp.lease.email
                        );
                        return 0;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return 1;
                    }
                }
            }

            // Default: Zero-password Terminal QR Code Login!
            let create_req = kuku_proto::CloudQrCreateRequest {
                device_id: dev_id.clone(),
                device_name: dev_name.clone(),
                os_platform: os_plat.to_owned(),
                node_kind,
                apk_flavor: None,
                public_key_hex: host_key.pubkey_hex(),
            };
            let created = match cli.qr_create(&create_req).await {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            let qr_uri = format!(
                "kukuremote://qrlogin?v=1&id={}&n={}&dev={}&name={}&os={}&pk={}&lan=&cid={}&cloud={}",
                kuku_proto::percent_encode(&created.qr_id),
                kuku_proto::percent_encode(&nonce),
                kuku_proto::percent_encode(&dev_id),
                kuku_proto::percent_encode(&dev_name),
                kuku_proto::percent_encode(os_plat),
                kuku_proto::percent_encode(&host_key.pubkey_hex()),
                kuku_proto::percent_encode(&created.qr_id),
                kuku_proto::percent_encode(&eff_cloud_url),
            );
            let sas = compute_cli_sas_code_6(&host_key.pubkey_hex(), &created.qr_id);
            println!("╭────────────────────────────────────────────────────────────────────╮");
            println!("│  KuKu CLI Zero-Password QR Code Sign-In                            │");
            println!("╰────────────────────────────────────────────────────────────────────╯");
            println!("  Device Name : {dev_name}");
            println!(
                "  Device ID   : {} (Peer ID: {})",
                dev_id,
                kuku_proto::derive_peer_code(&dev_id)
            );
            println!("  SAS Code    : {}-{}", &sas[..3], &sas[3..]);
            println!("  Pairing URI : {qr_uri}");
            if let Some(qr_art) = render_cli_qr_half_blocks(&qr_uri) {
                println!("\n{qr_art}");
            }
            println!(
                "\nOpen KuKu Remote on your signed-in phone or PC -> Scan QR / Paste Pairing URI to authorize (valid 3m)..."
            );

            let deadline = Instant::now() + Duration::from_secs(180);
            let mut announced_scan = false;
            while Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                if let Ok(st) = cli.qr_status(&created.qr_id, &created.secret).await {
                    if st.status == "scanned" && !announced_scan {
                        announced_scan = true;
                        println!(
                            "  [Scanned] {} — please tap Confirm on your device...",
                            st.scanner_email.as_deref().unwrap_or("authorized device")
                        );
                    }
                    if let Some(resp) = st.login {
                        if let Err(e) = kuku_remote::save_cloud_session(
                            &ctrl_dir,
                            &kuku_remote::PersistedCloudSession {
                                cloud_base_url: eff_cloud_url,
                                access_token: resp.access_token,
                                refresh_token: resp.refresh_token,
                                lease: resp.lease.clone(),
                            },
                        ) {
                            eprintln!("error: {e}");
                            return 1;
                        }
                        println!(
                            "  [Confirmed] Signed in KuKu CLI ({dev_name}) as {}. Run 'kuku remote devices' to list hosts!",
                            resp.lease.email
                        );
                        return 0;
                    }
                    if st.status == "expired" {
                        break;
                    }
                }
            }
            eprintln!("error: QR sign-in challenge expired; re-run 'kuku login'");
            1
        }
    }
}
