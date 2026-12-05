//! Loopback HTTP (`127.0.0.1:17581`) & `--mcp` Stdio Gateway for `KuKu Remote` (`docs/11` §§8–13).
//!
//! Security & Isolation Guarantees:
//! - Loopback-only (`127.0.0.1`) Streamable HTTP `POST /mcp` guarded by a `0600` `.mcp_token`
//!   Bearer secret, `Host` loopback check, and `Origin` CSWSH / DNS-rebinding defense.
//! - Fail-closed `--mcp` Stdio JSON-RPC 2.0 loop (`<= 64 KiB` per line, immediate process exit on
//!   any malformed JSON line so partial/corrupted streams never execute unintended actions).
//! - App-only `ui_set_human_pause` Tauri command allowing the human user to immediately freeze AI
//!   actions (`PAUSED_BY_HUMAN`) and invalidate active `SnapshotToken` epochs.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kuku_remote::{
    CloudClient, DEFAULT_REMOTE_MCP_PORT, KrpRemoteClient, MAX_MCP_REQUEST_BYTES,
    MCP_PROTOCOL_VERSION, McpAdapterEngine, McpBackendHost, McpSessionTriad, McpStructuredError,
    build_mcp_tool_definitions, load_self_hosted_relays, load_standby_self_hosted,
    smart_connect_mesh_node, zeroize_string,
};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::{RemoteAppState, current_os_label};

#[derive(Debug, Clone, Serialize)]
pub struct RemoteMcpGatewayStatus {
    pub running: bool,
    pub port: u16,
    pub http_url: String,
    pub protocol_version: String,
    pub tool_count: usize,
    pub allow_agent_operate: bool,
    pub stdio_config_json: String,
    pub http_config_json: String,
}

pub fn resolve_or_create_mcp_token(data_dir: &Path) -> String {
    let token_path = data_dir.join(".mcp_token");
    if let Ok(existing) = std::fs::read_to_string(&token_path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return trimmed.to_owned();
        }
    }
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let _ = std::fs::create_dir_all(data_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&token_path)
        {
            let _ = f.write_all(token.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::write(&token_path, &token);
    }
    token
}

static EPHEMERAL_FD_PINS: std::sync::OnceLock<std::sync::Mutex< std::collections::HashMap<String, String> >> =
    std::sync::OnceLock::new();
static MCP_GATEWAY_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

fn take_ephemeral_fd_pin(host_id_or_addr: &str) -> Option<String> {
    EPHEMERAL_FD_PINS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .ok()
        .and_then(|mut m| m.remove(host_id_or_addr))
}

#[cfg(unix)]
fn consume_ephemeral_cred_fd_once() {
    use std::io::Read;
    use std::os::unix::io::FromRawFd;
    let Ok(fd_str) = std::env::var("KUKU_MCP_CRED_FD") else {
        return;
    };
    let Ok(fd) = fd_str.trim().parse::<i32>() else {
        return;
    };
    if fd < 3 {
        return;
    }
    let mut raw = Vec::with_capacity(512);
    // SAFETY: `KUKU_MCP_CRED_FD` (>= 3) is explicitly passed by the parent adapter as a one-shot
    // credential pipe (`docs/11` §4.1 & §9.2) and closed immediately on drop here.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let _ = (&mut file).take(4096).read_to_end(&mut raw);
    drop(file);
    if let Ok(val) = serde_json::from_slice::<Value>(&raw)
        && let Some(map) = EPHEMERAL_FD_PINS
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .ok()
            .as_mut()
            && let (Some(h), Some(p)) = (
                val.get("host_id").and_then(|v| v.as_str()),
                val.get("pin").and_then(|v| v.as_str()),
            ) {
                map.insert(h.trim().to_owned(), p.trim().to_owned());
            }
    kuku_remote::zeroize_bytes(&mut raw);
}

#[cfg(not(unix))]
fn consume_ephemeral_cred_fd_once() {
    use std::io::Read;

    let mut raw = Vec::with_capacity(512);
    if let Ok(mut pipe_path) = std::env::var("KUKU_MCP_CRED_PIPE") {
        // SAFETY: Called once at MCP adapter startup before worker threads read env vars.
        unsafe {
            std::env::remove_var("KUKU_MCP_CRED_PIPE");
        }
        let trimmed = pipe_path.trim();
        if !trimmed.is_empty()
            && let Ok(mut file) = std::fs::File::open(trimmed)
        {
            let _ = (&mut file).take(4096).read_to_end(&mut raw);
        }
        kuku_remote::zeroize_string(&mut pipe_path);
    }
    if raw.is_empty()
        && let Ok(mut env_cred) = std::env::var("KUKU_MCP_EPHEMERAL_CRED")
    {
        // SAFETY: Called once at MCP adapter startup before worker threads read env vars.
        unsafe {
            std::env::remove_var("KUKU_MCP_EPHEMERAL_CRED");
        }
        raw.extend_from_slice(env_cred.as_bytes());
        kuku_remote::zeroize_string(&mut env_cred);
    }
    if !raw.is_empty()
        && let Ok(val) = serde_json::from_slice::<Value>(&raw)
        && let Some(map) = EPHEMERAL_FD_PINS
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .ok()
            .as_mut()
        && let (Some(h), Some(p)) = (
            val.get("host_id").and_then(|v| v.as_str()),
            val.get("pin").and_then(|v| v.as_str()),
        )
    {
        map.insert(h.trim().to_owned(), p.trim().to_owned());
    }
    kuku_remote::zeroize_bytes(&mut raw);
}

fn ct_eq_ascii(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

enum McpRuntimeContext {
    Gui(AppHandle),
    Headless(Arc<RemoteAppState>),
}

impl McpRuntimeContext {
    fn app_state(&self) -> &RemoteAppState {
        match self {
            McpRuntimeContext::Gui(app) => app.state::<RemoteAppState>().inner(),
            McpRuntimeContext::Headless(st) => st,
        }
    }
}

struct TauriMcpBackendHost {
    ctx: McpRuntimeContext,
}

impl McpBackendHost for TauriMcpBackendHost {
    fn data_dir(&self) -> PathBuf {
        self.ctx.app_state().data_dir.clone()
    }

    fn list_known_devices(&self) -> Vec<Value> {
        let st = self.ctx.app_state();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();

        if let Ok(map) = st.clients.lock() {
            for cli in map.values() {
                if cli.is_connected() {
                    seen.insert(cli.host_id.clone());
                    out.push(json!({
                        "host_id": cli.host_id,
                        "host_name": cli.host_name,
                        "platform": cli.host_platform,
                        "connected": true,
                        "transport_kind": cli.transport_kind,
                        "rtt_ms": cli.handshake_rtt_ms,
                        "targets": cli.cached_targets(),
                    }));
                }
            }
        }

        if let Ok(bms) = st.bookmarks.read() {
            for bm in bms.iter() {
                if seen.insert(bm.host_id.clone()) {
                    out.push(json!({
                        "host_id": bm.host_id,
                        "host_name": bm.host_name,
                        "addr": bm.addr,
                        "connected": false,
                        "source": "saved_bookmark",
                        "has_saved_credential": bm.security_pin.is_some(),
                        "has_pinned_host_key": bm.host_identity_pubkey_hex.is_some(),
                    }));
                }
            }
        }

        // Also surface cached Cloud Mesh / Private Cloud peers (including headless Linux agents)
        let mesh_cache_path = st.data_dir.join("mesh_peers_cache.json");
        if let Ok(raw) = std::fs::read_to_string(&mesh_cache_path)
            && let Ok(peers) = serde_json::from_str::<Vec<Value>>(&raw)
        {
            for peer in peers {
                let Some(hid) = peer
                    .get("device_id")
                    .or_else(|| peer.get("host_id"))
                    .and_then(|v| v.as_str())
                else {
                    continue;
                };
                if seen.insert(hid.to_owned()) {
                    out.push(json!({
                        "host_id": hid,
                        "host_name": peer.get("display_name").or_else(|| peer.get("host_name")).and_then(|v| v.as_str()).unwrap_or(hid),
                        "platform": peer.get("os_platform").or_else(|| peer.get("platform")).and_then(|v| v.as_str()).unwrap_or("unknown"),
                        "online": peer.get("online").and_then(|v| v.as_bool()).unwrap_or(false),
                        "connected": false,
                        "source": "cloud_mesh_cache",
                        "lan_addrs": peer.get("lan_addrs").cloned().unwrap_or_else(|| json!([])),
                        "requires_pin": peer.get("requires_pin").and_then(|v| v.as_bool()).unwrap_or(false),
                    }));
                }
            }
        }
        out
    }

    fn get_connected_client(&self, host_id: &str) -> Option<Arc<KrpRemoteClient>> {
        self.ctx
            .app_state()
            .clients
            .lock()
            .ok()
            .and_then(|m| m.get(host_id).cloned())
            .filter(|c| c.is_connected())
    }

    fn list_connected_clients(&self) -> Vec<Arc<KrpRemoteClient>> {
        self.ctx
            .app_state()
            .clients
            .lock()
            .ok()
            .map(|m| m.values().filter(|c| c.is_connected()).cloned().collect())
            .unwrap_or_default()
    }

    fn open_trusted_ui_panel(&self, panel: &str, _host_id: Option<&str>) -> Result<String, String> {
        match &self.ctx {
            McpRuntimeContext::Gui(app) => {
                #[cfg(not(mobile))]
                {
                    let section = match panel {
                        "permissions" => Some("settings"),
                        "terminal" => Some("terminal"),
                        _ => Some("devices"),
                    };
                    crate::desktop_tray::show_main_window(app, section);
                    Ok(format!(
                        "Focused KuKu Remote window on '{panel}' panel for human authorization"
                    ))
                }
                #[cfg(mobile)]
                {
                    let _ = app;
                    Err(format!(
                        "MCP panel wakeup ('{panel}') is only supported on desktop"
                    ))
                }
            }
            McpRuntimeContext::Headless(_) => Err(
                "KuKu Remote GUI is not currently open; please launch KuKu Remote to complete interactive pairing"
                    .to_owned(),
            ),
        }
    }

    fn connect_authorized_device(
        &self,
        host_id_or_addr: &str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Arc<KrpRemoteClient>, McpStructuredError>>
                + Send
                + '_,
        >,
    > {
        let target_ref = host_id_or_addr.trim().to_owned();
        Box::pin(async move {
            let st = self.ctx.app_state();
            if let Some(existing) = self.get_connected_client(&target_ref) {
                return Ok(existing);
            }

            // 1. Check saved bookmark with pre-authorized credential & TOFU Ed25519 key
            let bm_opt = st
                .bookmarks
                .read()
                .ok()
                .and_then(|bms| {
                    bms.iter()
                        .find(|b| b.host_id == target_ref || b.addr == target_ref)
                        .cloned()
                });
            let (token_opt, uid_opt, cloud_url_opt) = st
                .account
                .read()
                .map(|a| {
                    (
                        a.access_token.clone(),
                        a.lease.as_ref().map(|l| l.user_id.clone()),
                        a.cloud_url.clone(),
                    )
                })
                .unwrap_or((None, None, None));

            let client_name = format!(
                "{} (MCP)",
                crate::resolve_local_device_name(&st.data_dir)
            );

            if let Some(bm) = bm_opt {
                let mut eph_pin = take_ephemeral_fd_pin(&bm.host_id)
                    .or_else(|| take_ephemeral_fd_pin(&bm.addr));
                let chosen_pin = eph_pin.clone().or_else(|| bm.security_pin.clone());
                let cli_res = KrpRemoteClient::connect_with_account(
                    &bm.addr,
                    &client_name,
                    current_os_label(),
                    chosen_pin,
                    token_opt,
                    uid_opt,
                )
                .await;
                if let Some(ref mut p) = eph_pin {
                    zeroize_string(p);
                }
                let cli = cli_res.map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                if let Some(ref pinned_pk) = bm.host_identity_pubkey_hex
                    && let Err(err) = cli.verify_pinned_host_identity(pinned_pk) {
                        cli.disconnect();
                        return Err(McpStructuredError::new(
                            "HOST_IDENTITY_MISMATCH",
                            err,
                            false,
                            false,
                        ));
                    }
                st.clear_silent_upgrade_backoff(&cli.host_id);
                if let Ok(mut map) = st.clients.lock()
                    && let Some(prev) = map.insert(cli.host_id.clone(), Arc::clone(&cli))
                {
                    prev.disconnect();
                }
                return Ok(cli);
            }

            // 2. Check Cloud Mesh devices bound to the signed-in account
            if let (Some(url), Some(tok)) = (cloud_url_opt, token_opt.clone()) {
                let cloud_cli = CloudClient::new(&url);
                if let Ok(nodes) = cloud_cli.list_nodes(&tok).await
                    && let Some(node) = nodes.into_iter().find(|n| n.device_id == target_ref) {
                        if node.requires_pin {
                            return Err(McpStructuredError::new(
                                "CREDENTIAL_REQUIRED",
                                "device requires a Security PIN; call kuku_open_panel(panel='pin_auth') so the human user can authorize it",
                                false,
                                false,
                            ));
                        }
                        let sh_list = load_self_hosted_relays(&st.data_dir);
                        let standby_sh = load_standby_self_hosted(&st.data_dir).map(|cfg| {
                            kuku_proto::SelfHostedRelayNode {
                                id: "private-cloud".to_owned(),
                                name: "Private Cloud".to_owned(),
                                ws_url: cfg.ws_url,
                                access_token: cfg.access_token,
                                server_pubkey_hex: None,
                            }
                        });
                        let chosen_sh = sh_list.first().cloned().or(standby_sh);
                        let (cli, _) = smart_connect_mesh_node(
                            Some(&cloud_cli),
                            Some(&tok),
                            uid_opt.as_deref(),
                            &st.device_id,
                            &client_name,
                            current_os_label(),
                            &node,
                            None,
                            chosen_sh.as_ref(),
                            None,
                        )
                        .await
                        .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                        st.clear_silent_upgrade_backoff(&cli.host_id);
                        if let Ok(mut map) = st.clients.lock()
                            && let Some(prev) = map.insert(cli.host_id.clone(), Arc::clone(&cli))
                        {
                            prev.disconnect();
                        }
                        return Ok(cli);
                    }
            }

            Err(McpStructuredError::new(
                "CREDENTIAL_REQUIRED",
                format!(
                    "device '{target_ref}' is not yet paired or requires human PIN entry; call kuku_open_panel(panel='devices')"
                ),
                false,
                false,
            ))
        })
    }

    fn disconnect_device(&self, host_id: &str) -> Result<(), String> {
        let st = self.ctx.app_state();
        st.clear_silent_upgrade_backoff(host_id);
        if let Ok(mut map) = st.clients.lock()
            && let Some(prev) = map.remove(host_id) {
                prev.disconnect();
            }
        Ok(())
    }
}

pub fn create_gui_mcp_engine(app: AppHandle) -> Arc<McpAdapterEngine> {
    McpAdapterEngine::new(Arc::new(TauriMcpBackendHost {
        ctx: McpRuntimeContext::Gui(app),
    }))
}

/// Spawns the loopback Streamable HTTP MCP listener on `127.0.0.1:<preferred_port>` (default `17581`).
pub fn spawn_mcp_http_server(engine: Arc<McpAdapterEngine>, data_dir: &Path, preferred_port: u16) -> u16 {
    let token = Arc::new(resolve_or_create_mcp_token(data_dir));
    let mut std_listener_opt = None;
    for candidate in [preferred_port, preferred_port.saturating_add(1), 0] {
        if let Ok(l) = std::net::TcpListener::bind(("127.0.0.1", candidate))
            && l.set_nonblocking(true).is_ok() {
                std_listener_opt = Some(l);
                break;
            }
    }
    let Some(std_listener) = std_listener_opt else {
        return 0;
    };
    let bound_port = std_listener.local_addr().map(|a| a.port()).unwrap_or(0);
    if bound_port == 0 {
        return 0;
    }
    let port_file = data_dir.join(".mcp_port");
    let _ = std::fs::write(&port_file, bound_port.to_string());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&port_file, std::fs::Permissions::from_mode(0o600));
    }

    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        loop {
            match listener.accept().await {
                Ok((stream, peer)) => {
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    let eng = Arc::clone(&engine);
                    let tok = Arc::clone(&token);
                    tauri::async_runtime::spawn(async move {
                        let _ = handle_mcp_http_conn(stream, bound_port, eng, tok).await;
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });

    bound_port
}

async fn handle_mcp_http_conn(
    stream: TcpStream,
    bound_port: u16,
    engine: Arc<McpAdapterEngine>,
    expected_token: Arc<String>,
) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);

    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await? == 0 {
        return Ok(());
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");

    let mut content_len = 0usize;
    let mut host_hdr: Option<String> = None;
    let mut origin_hdr: Option<String> = None;
    let mut bearer_tok: Option<String> = None;

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let kn = k.trim();
            let vn = v.trim();
            if kn.eq_ignore_ascii_case("content-length") {
                content_len = vn.parse::<usize>().unwrap_or(0);
            } else if kn.eq_ignore_ascii_case("host") {
                host_hdr = Some(vn.to_owned());
            } else if kn.eq_ignore_ascii_case("origin") {
                origin_hdr = Some(vn.to_owned());
            } else if kn.eq_ignore_ascii_case("authorization")
                && let Some(rest) = vn.strip_prefix("Bearer ").or_else(|| vn.strip_prefix("bearer ")) {
                    bearer_tok = Some(rest.trim().to_owned());
                }
        }
    }

    if !crate::frame_ws::is_valid_loopback_host_header(host_hdr.as_deref(), bound_port)
        || !crate::frame_ws::is_trusted_local_origin(origin_hdr.as_deref())
    {
        return write_http_json(&mut w, "403 Forbidden", &json!({ "error": "FORBIDDEN_ORIGIN_OR_HOST" })).await;
    }

    if method == "GET" && path == "/healthz" {
        return write_http_json(
            &mut w,
            "200 OK",
            &json!({ "ok": true, "service": "kuku-remote-mcp", "version": kuku_proto::app_display_version() }),
        )
        .await;
    }

    if method == "OPTIONS" && path.starts_with("/mcp") {
        return w
            .write_all(
                b"HTTP/1.1 204 No Content\r\nAllow: POST, OPTIONS\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
    }

    let authed = bearer_tok
        .as_deref()
        .is_some_and(|given| ct_eq_ascii(given, &expected_token));
    if !authed {
        return write_http_json(&mut w, "401 Unauthorized", &json!({ "error": "UNAUTHORIZED" })).await;
    }

    if !path.starts_with("/mcp") {
        return write_http_json(&mut w, "404 Not Found", &json!({ "error": "NOT_FOUND" })).await;
    }

    if !MCP_GATEWAY_ENABLED.load(std::sync::atomic::Ordering::SeqCst) {
        return write_http_json(
            &mut w,
            "503 Service Unavailable",
            &json!({ "error": "MCP_GATEWAY_DISABLED" }),
        )
        .await;
    }

    // Per MCP 2025-03-26 Streamable HTTP spec, GET/DELETE on /mcp when standalone SSE is not
    // offered MUST return 405 Method Not Allowed (not 404).
    if method != "POST" {
        let body = serde_json::to_vec(&json!({ "error": "METHOD_NOT_ALLOWED" }))
            .unwrap_or_else(|_| b"{}".to_vec());
        let hdr = format!(
            "HTTP/1.1 405 Method Not Allowed\r\nAllow: POST, OPTIONS\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        w.write_all(hdr.as_bytes()).await?;
        w.write_all(&body).await?;
        return w.flush().await;
    }

    if content_len > MAX_MCP_REQUEST_BYTES {
        let err = McpStructuredError::new("MESSAGE_TOO_LARGE", "request body > 64 KiB", false, false);
        return write_http_json(&mut w, "413 Payload Too Large", &err.to_mcp_tool_result()).await;
    }

    let mut body = vec![0u8; content_len];
    reader.read_exact(&mut body).await?;

    match engine.handle_raw_jsonrpc_bytes(&body).await {
        Ok(Some(resp)) => write_http_json(&mut w, "200 OK", &resp).await,
        Ok(None) => {
            w.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
        }
        Err(err) => write_http_json(&mut w, "400 Bad Request", &err.to_mcp_tool_result()).await,
    }
}

async fn write_http_json<W: AsyncWriteExt + Unpin>(
    w: &mut W,
    status: &str,
    val: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    let hdr = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    w.write_all(hdr.as_bytes()).await?;
    w.write_all(&bytes).await?;
    w.flush().await
}

/// Runs the fail-closed `--mcp` Stdio JSON-RPC 2.0 loop (`docs/11` §4.3 & §8.2):
/// - Proxies transparently to the live `KuKu Remote` GUI (`127.0.0.1:17581/mcp`) when reachable,
/// - Falls back to standalone headless `McpAdapterEngine` when the GUI is not running,
/// - Immediately terminates (`std::process::exit(1)`) on any corrupt JSON line (`SESSION_LOST`).
pub fn run_mcp_stdio_bridge(data_dir: &Path) {
    consume_ephemeral_cred_fd_once();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("unable to initialize tokio runtime for --mcp");

    let token = resolve_or_create_mcp_token(data_dir);
    let data_dir_buf = data_dir.to_path_buf();

    rt.block_on(async move {
        let bound_port = std::fs::read_to_string(data_dir_buf.join(".mcp_port"))
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_REMOTE_MCP_PORT);
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(200))
            .timeout(Duration::from_secs(310))
            .build()
            .ok();
        let gui_url = format!("http://127.0.0.1:{bound_port}/mcp");
        let health_url = format!("http://127.0.0.1:{bound_port}/healthz");
        // Probe live GUI once at startup so offline sessions lock cleanly to standalone
        // `fallback_engine` (avoiding 1–2s Windows loopback WSAECONNREFUSED stalls and
        // preventing mid-session split-brain state loss if GUI opens later).
        let use_gui_proxy = if let Some(ref hc) = http_client {
            hc.get(&health_url)
                .header("Host", format!("127.0.0.1:{bound_port}"))
                .timeout(Duration::from_millis(180))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        } else {
            false
        };
        let mut fallback_engine: Option<Arc<McpAdapterEngine>> = None;

        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        let mut reader = stdin.lock();
        let mut line = String::new();

        loop {
            line.clear();
            let Ok(n) = reader.read_line(&mut line) else {
                break;
            };
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.len() > MAX_MCP_REQUEST_BYTES {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "MESSAGE_TOO_LARGE: exceeds 64 KiB" }
                });
                let _ = writeln!(stdout, "{err_resp}");
                let _ = stdout.flush();
                continue;
            }

            // Fail-closed check: any malformed JSON line terminates immediately (`docs/11` §4.3)!
            let Ok(parsed_val) = serde_json::from_str::<Value>(trimmed) else {
                eprintln!("kuku-remote --mcp: fatal JSON parse error on stdin; failing closed (SESSION_LOST)");
                std::process::exit(1);
            };
            let req_id_for_err = parsed_val.get("id").cloned().unwrap_or(Value::Null);

            // Prefer proxying to live GUI when GUI was active at session start
            let mut proxied_ok = false;
            if use_gui_proxy
                && let Some(ref hc) = http_client
                && let Ok(resp) = hc
                    .post(&gui_url)
                    .header("Host", format!("127.0.0.1:{bound_port}"))
                    .bearer_auth(&token)
                    .header("Content-Type", "application/json")
                    .body(trimmed.as_bytes().to_vec())
                    .send()
                    .await
                {
                    if resp.status().as_u16() == 202 {
                        proxied_ok = true;
                    } else if resp.status().is_success()
                        && let Ok(txt) = resp.text().await {
                            let clean = txt.trim();
                            if !clean.is_empty() {
                                let _ = writeln!(stdout, "{clean}");
                                let _ = stdout.flush();
                            }
                            proxied_ok = true;
                        }
                }
            if proxied_ok {
                continue;
            }

            let eng = fallback_engine.get_or_insert_with(|| {
                let st = Arc::new(RemoteAppState::with_data_dir_headless_mcp(
                    data_dir_buf.clone(),
                ));
                McpAdapterEngine::new(Arc::new(TauriMcpBackendHost {
                    ctx: McpRuntimeContext::Headless(st),
                }))
            });

            match eng.handle_raw_jsonrpc_bytes(trimmed.as_bytes()).await {
                Ok(Some(resp)) => {
                    if let Ok(out) = serde_json::to_string(&resp) {
                        let _ = writeln!(stdout, "{out}");
                        let _ = stdout.flush();
                    }
                }
                Ok(None) => {}
                Err(err) if err.code == "SESSION_LOST" => {
                    std::process::exit(1);
                }
                Err(err) => {
                    let rpc_err = json!({
                        "jsonrpc": "2.0",
                        "id": req_id_for_err,
                        "error": {
                            "code": -32600,
                            "message": format!("{}: {}", err.code, err.message),
                            "data": err,
                        }
                    });
                    if let Ok(out) = serde_json::to_string(&rpc_err) {
                        let _ = writeln!(stdout, "{out}");
                        let _ = stdout.flush();
                    }
                }
            }
        }
    });
}

#[tauri::command]
pub fn get_mcp_gateway_status(state: State<'_, RemoteAppState>) -> RemoteMcpGatewayStatus {
    let port = state
        .mcp_http_port
        .load(std::sync::atomic::Ordering::SeqCst);
    let token = resolve_or_create_mcp_token(&state.data_dir);
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "kuku-remote".to_owned());
    let http_url = if port > 0 {
        format!("http://127.0.0.1:{port}/mcp")
    } else {
        format!("http://127.0.0.1:{DEFAULT_REMOTE_MCP_PORT}/mcp")
    };
    let stdio_cfg = json!({
        "mcpServers": {
            "kuku-remote": {
                "command": exe,
                "args": ["--mcp"]
            }
        }
    });
    let http_cfg = json!({
        "mcpServers": {
            "kuku-remote": {
                "url": http_url,
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        }
    });
    let allow_agent_operate = state
        .mcp_engine
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|e| e.ui_allow_agent_operate()))
        .unwrap_or(true);
    let gateway_enabled = MCP_GATEWAY_ENABLED.load(std::sync::atomic::Ordering::SeqCst);
    RemoteMcpGatewayStatus {
        running: port > 0 && gateway_enabled,
        port,
        http_url,
        protocol_version: MCP_PROTOCOL_VERSION.to_owned(),
        tool_count: build_mcp_tool_definitions().len(),
        allow_agent_operate,
        stdio_config_json: serde_json::to_string_pretty(&stdio_cfg).unwrap_or_default(),
        http_config_json: serde_json::to_string_pretty(&http_cfg).unwrap_or_default(),
    }
}

#[tauri::command]
pub fn get_mcp_control_states(state: State<'_, RemoteAppState>) -> Vec<Value> {
    if let Ok(guard) = state.mcp_engine.lock()
        && let Some(ref eng) = *guard {
            return eng.ui_list_control_states();
        }
    Vec::new()
}

#[tauri::command]
pub fn set_mcp_gateway_enabled(
    enabled: bool,
    state: State<'_, RemoteAppState>,
) -> RemoteMcpGatewayStatus {
    MCP_GATEWAY_ENABLED.store(enabled, std::sync::atomic::Ordering::SeqCst);
    get_mcp_gateway_status(state)
}

#[tauri::command]
pub fn set_mcp_allow_operate(
    allow: bool,
    state: State<'_, RemoteAppState>,
) -> RemoteMcpGatewayStatus {
    if let Ok(guard) = state.mcp_engine.lock()
        && let Some(ref eng) = *guard {
            eng.ui_set_allow_agent_operate(allow);
        }
    get_mcp_gateway_status(state)
}

#[tauri::command]
pub fn set_mcp_human_pause(
    host_id: String,
    paused: bool,
    state: State<'_, RemoteAppState>,
) -> McpSessionTriad {
    if let Ok(guard) = state.mcp_engine.lock()
        && let Some(ref eng) = *guard {
            return eng.ui_set_human_pause(host_id.trim(), paused);
        }
    McpSessionTriad {
        paused,
        ..Default::default()
    }
}
