//! Safe Loopback MCP Gateway & Control State Adapter for HarmonyOS (`docs/11` & `docs/12`).
//!
//! Exposes `RemoteMcpGatewayStatus` and `McpAdapterEngine` human-pause / operate-mode controls
//! matching `kuku-remote/src/api/remote.ts` (`get_mcp_gateway_status`, `set_mcp_gateway_enabled`,
//! `get_mcp_control_states`, `set_mcp_allow_operate`, `set_mcp_human_pause`, `get_mcp_audit_recent`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use kuku_remote::{
    CloudClient, DEFAULT_REMOTE_MCP_PORT, KrpRemoteClient, MCP_PROTOCOL_VERSION, McpAdapterEngine,
    McpBackendHost, McpSessionTriad, McpStructuredError, build_mcp_tool_definitions,
    load_self_hosted_relays, load_standby_self_hosted, smart_connect_mesh_node,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::OhosRemoteRuntime;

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

pub struct OhosMcpState {
    enabled: AtomicBool,
    engine: Arc<McpAdapterEngine>,
}

struct OhosMcpBackend {
    rt: Weak<OhosRemoteRuntime>,
}

impl McpBackendHost for OhosMcpBackend {
    fn data_dir(&self) -> PathBuf {
        self.rt
            .upgrade()
            .map(|r| r.current_files_dir())
            .unwrap_or_else(|| std::env::temp_dir().join("kuku-remote-ohos"))
    }

    fn list_known_devices(&self) -> Vec<Value> {
        let Some(rt) = self.rt.upgrade() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if let Ok(map) = rt.clients.lock() {
            for cli in map.values() {
                if cli.is_connected() && seen.insert(cli.host_id.clone()) {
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
        if let Ok(bms) = rt.bookmarks.read() {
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
        out
    }

    fn get_connected_client(&self, host_id: &str) -> Option<Arc<KrpRemoteClient>> {
        let rt = self.rt.upgrade()?;
        rt.clients
            .lock()
            .ok()
            .and_then(|m| m.get(host_id).cloned())
            .filter(|c| c.is_connected())
    }

    fn list_connected_clients(&self) -> Vec<Arc<KrpRemoteClient>> {
        let Some(rt) = self.rt.upgrade() else {
            return Vec::new();
        };
        rt.clients
            .lock()
            .ok()
            .map(|m| m.values().filter(|c| c.is_connected()).cloned().collect())
            .unwrap_or_default()
    }

    fn open_trusted_ui_panel(&self, panel: &str, _host_id: Option<&str>) -> Result<String, String> {
        if let Some(rt) = self.rt.upgrade() {
            let section = match panel {
                "permissions" => "settings",
                "terminal" => "terminal",
                _ => "devices",
            };
            rt.events.emit("navigate-main-section", json!(section));
            return Ok(format!(
                "Focused KuKu Remote HarmonyOS workspace on '{section}' section"
            ));
        }
        Err("HarmonyOS runtime unavailable".into())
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
            let rt = self.rt.upgrade().ok_or_else(|| {
                McpStructuredError::new("SESSION_LOST", "HarmonyOS runtime dropped", false, false)
            })?;
            if let Some(existing) = self.get_connected_client(&target_ref) {
                return Ok(existing);
            }
            let bm_opt = rt.bookmarks.read().ok().and_then(|bms| {
                bms.iter()
                    .find(|b| b.host_id == target_ref || b.addr == target_ref)
                    .cloned()
            });
            let acc = rt.snapshot_account();
            let uid_opt = acc
                .lease
                .as_ref()
                .map(|l| l.user_id.clone())
                .or_else(|| acc.user_id.clone());
            let client_name = format!("{} (MCP)", rt.current_device_name());
            let os_tag = rt.os_platform_tag();

            if let Some(bm) = bm_opt {
                let cli = KrpRemoteClient::connect_with_account(
                    &bm.addr,
                    &client_name,
                    &os_tag,
                    bm.security_pin.clone(),
                    acc.access_token.clone(),
                    uid_opt,
                )
                .await
                .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                if let Some(ref pk) = bm.host_identity_pubkey_hex
                    && let Err(err) = cli.verify_pinned_host_identity(pk)
                {
                    cli.disconnect();
                    return Err(McpStructuredError::new(
                        "HOST_IDENTITY_MISMATCH",
                        err,
                        false,
                        false,
                    ));
                }
                if let Ok(mut map) = rt.clients.lock() {
                    map.insert(cli.host_id.clone(), Arc::clone(&cli));
                }
                return Ok(cli);
            }

            if let (Some(url), Some(tok)) = (acc.cloud_url.clone(), acc.access_token.clone()) {
                let cloud = CloudClient::new(&url);
                if let Ok(nodes) = cloud.list_nodes(&tok).await
                    && let Some(node) = nodes.into_iter().find(|n| n.device_id == target_ref)
                {
                    if node.requires_pin {
                        return Err(McpStructuredError::new(
                            "CREDENTIAL_REQUIRED",
                            "device requires a Security PIN",
                            false,
                            false,
                        ));
                    }
                    let dir = rt.current_files_dir();
                    let chosen_sh = load_self_hosted_relays(&dir).into_iter().next().or_else(|| {
                        load_standby_self_hosted(&dir).map(|cfg| kuku_proto::SelfHostedRelayNode {
                            id: "private-cloud".to_owned(),
                            name: "Private Cloud".to_owned(),
                            ws_url: cfg.ws_url,
                            access_token: cfg.access_token,
                            server_pubkey_hex: None,
                        })
                    });
                    let (cli, _) = smart_connect_mesh_node(
                        Some(&cloud),
                        Some(&tok),
                        uid_opt.as_deref(),
                        &rt.current_device_id(),
                        &client_name,
                        &os_tag,
                        &node,
                        None,
                        chosen_sh.as_ref(),
                        None,
                    )
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                    if let Ok(mut map) = rt.clients.lock() {
                        map.insert(cli.host_id.clone(), Arc::clone(&cli));
                    }
                    return Ok(cli);
                }
            }

            Err(McpStructuredError::new(
                "CREDENTIAL_REQUIRED",
                format!("device '{target_ref}' is not paired"),
                false,
                false,
            ))
        })
    }

    fn disconnect_device(&self, host_id: &str) -> Result<(), String> {
        if let Some(rt) = self.rt.upgrade()
            && let Ok(mut map) = rt.clients.lock()
            && let Some(prev) = map.remove(host_id)
        {
            prev.disconnect();
        }
        Ok(())
    }
}

fn resolve_or_create_mcp_token(data_dir: &Path) -> String {
    let token_path = data_dir.join(".mcp_token");
    if let Ok(existing) = fs::read_to_string(&token_path) {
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
    let _ = fs::create_dir_all(data_dir);
    let _ = fs::write(&token_path, &token);
    token
}

impl OhosMcpState {
    pub fn new(rt: Weak<OhosRemoteRuntime>) -> Self {
        let backend = Arc::new(OhosMcpBackend { rt });
        Self {
            enabled: AtomicBool::new(false),
            engine: McpAdapterEngine::new(backend),
        }
    }

    pub fn status(&self, data_dir: &Path) -> RemoteMcpGatewayStatus {
        let token = resolve_or_create_mcp_token(data_dir);
        let http_url = format!("http://127.0.0.1:{DEFAULT_REMOTE_MCP_PORT}/mcp");
        let stdio_cfg = json!({
            "mcpServers": {
                "kuku-remote": {
                    "command": "kuku-remote",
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
        RemoteMcpGatewayStatus {
            running: false,
            port: 0,
            http_url,
            protocol_version: MCP_PROTOCOL_VERSION.to_owned(),
            tool_count: build_mcp_tool_definitions().len(),
            allow_agent_operate: self.engine.ui_allow_agent_operate(),
            stdio_config_json: serde_json::to_string_pretty(&stdio_cfg).unwrap_or_default(),
            http_config_json: serde_json::to_string_pretty(&http_cfg).unwrap_or_default(),
        }
    }

    pub fn set_enabled(&self, enabled: bool, data_dir: &Path) -> RemoteMcpGatewayStatus {
        self.enabled.store(enabled, Ordering::SeqCst);
        self.status(data_dir)
    }

    pub fn set_allow_operate(&self, allow: bool, data_dir: &Path) -> RemoteMcpGatewayStatus {
        self.engine.ui_set_allow_agent_operate(allow);
        self.status(data_dir)
    }

    pub fn control_states(&self) -> Vec<Value> {
        self.engine.ui_list_control_states()
    }

    pub fn set_human_pause(&self, host_id: &str, paused: bool) -> McpSessionTriad {
        self.engine.ui_set_human_pause(host_id.trim(), paused)
    }
}

pub fn read_mcp_audit_recent(data_dir: &Path, limit: usize) -> Vec<Value> {
    let max_lines = limit.clamp(1, 200);
    let path = data_dir.join("mcp_audit.jsonl");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..]
        .iter()
        .rev()
        .map(|line| serde_json::from_str::<Value>(line).unwrap_or_else(|_| json!({ "raw": line })))
        .collect()
}
