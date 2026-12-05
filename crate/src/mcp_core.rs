//! Dual-Layer Safe MCP Protocol & Execution Engine (`docs/11` §§8–13).
//!
//! Implements the architectural contract of the *AI Remote Desktop & Terminal MCP Framework*:
//! - **Layer 1 (`McpAdapterEngine`)**: JSON-RPC 2.0 protocol surface, 28 model-visible `kuku_*`
//!   tool schemas with mandatory MCP `annotations` (`readOnlyHint`, `destructiveHint`,
//!   `openWorldHint`), **zero password/PIN fields in any model-visible schema**, session-level
//!   `instructions`, `SnapshotToken` lifecycle (30s TTL + `epoch` invalidation + adaptive
//!   `FRAME_STALE`), 5-step coordinate back-projection, `IdemStore` (128 entries / 5m TTL + 4-state
//!   outcome + `dirty` flag), Human-in-the-Loop control triad (`mode × paused × holder` with NO
//!   model-callable resume tool), `<= 64 KiB` / depth `<= 32` / `<= 32` in-flight fail-closed guards,
//!   and scrubbed append-only `mcp_audit.jsonl`.
//! - **Layer 2 (`McpBackendHost` / `KrpExecutor`)**: Native execution trait bridging into live
//!   `KrpRemoteClient` sessions (persistent PTY multiplexer, `exec_command`, chunked file transfer,
//!   on-demand PNG/RGBA snapshot encoding, and KRP mouse/keyboard/sequence injection with `0x09`
//!   `OP_INPUT_ACK` confirmation).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use kuku_core::TouchSlotCommand;
use kuku_proto::{
    InputAckStatus, KrpInputPacket, RemoteNodeKind, RemoteTargetSummary, TermSignalCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::client::KrpRemoteClient;
use crate::cloud::now_epoch_ms;
use crate::pty::strip_ansi_for_incremental;
use crate::pty::vt::VtScreenBuffer;
use crate::ws::base64_encode;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const DEFAULT_REMOTE_MCP_PORT: u16 = 17581;
pub const MAX_MCP_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_MCP_JSON_DEPTH: usize = 32;
pub const MAX_MCP_IN_FLIGHT: usize = 32;
pub const MAX_MCP_TEXT_INPUT_BYTES: usize = 16 * 1024;
pub const MAX_MCP_CLIPBOARD_WRITE_BYTES: usize = 16 * 1024;
pub const MAX_MCP_CLIPBOARD_READ_BYTES: usize = 128 * 1024;

const SNAPSHOT_TTL_MS: u64 = 30_000;
const MAX_CACHED_SNAPSHOTS: usize = 32;
const IDEM_TTL_MS: u64 = 5 * 60 * 1000;
const MAX_IDEM_ENTRIES: usize = 128;

pub const MCP_SESSION_INSTRUCTIONS: &str = "\
1. Capabilities First: Call `kuku_capabilities` before operating a newly connected host; never guess whether GUI capture, input ack, or file write is enabled.\n\
2. Prefer Terminal Over GUI: Whenever a task can be completed via `kuku_exec_command` or `kuku_term_*`, always prefer terminal tools over screen capture and pointer clicks (lower latency, deterministic exit codes, zero coordinate drift).\n\
3. Explicit Control Mode: Sessions start in `view` mode. Call `kuku_set_mode` with `mode=\"operate\"` before mutating actions, and return to `mode=\"view\"` once done.\n\
4. Snapshot Token Discipline: Every `kuku_pointer_action`, `kuku_scroll`, or coordinate-based `kuku_action_sequence` MUST reference a fresh `snapshot_token` (< 30s, matching `epoch`) from `kuku_screen_capture`. On `FRAME_STALE` or `SNAPSHOT_EPOCH_CHANGED`, capture a new snapshot first.\n\
5. Idempotency & Dirty Side-Effects: Always pass a unique `idem_key` on mutating calls. If an error returns `dirty: true` or `IDEM_INDETERMINATE_DIRTY`, STOP automatic retries immediately and inspect terminal/screen state before deciding next steps.\n\
6. Zero Secrets in Tool Arguments: NEVER ask the user to type passwords, PINs, or API tokens into chat or tool parameters. Call `kuku_open_panel` so the user completes authentication inside the trusted KuKu Remote UI.\n\
7. Respect Human Takeover: If any call returns `PAUSED_BY_HUMAN`, stop operating immediately, explain what you were doing, and wait for the human user to resume in the KuKu Remote UI (no model tool can unpause).\n\
8. Background Long Tasks: For builds, servers, or interactive AI CLIs (`claude`, `codex`, `gemini`), use persistent `kuku_term_open` + `kuku_term_write` + `kuku_term_read` (`incremental=true`) instead of huge `timeout_ms` values.\n\
9. Small Bounded Sequences: Keep `kuku_action_sequence` to 1..=8 deterministic steps and re-observe screen state after navigation or dialog transitions.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpControlMode {
    View,
    Operate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpControlHolder {
    None,
    Agent,
    Human,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSessionTriad {
    pub mode: McpControlMode,
    pub paused: bool,
    pub holder: McpControlHolder,
    pub epoch: u64,
}

impl Default for McpSessionTriad {
    fn default() -> Self {
        Self {
            mode: McpControlMode::View,
            paused: false,
            holder: McpControlHolder::None,
            epoch: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdemDeliveryState {
    Acked,
    Delivered,
    NotDelivered,
    Indeterminate,
}

fn canonicalize_json_without_idem(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                if k == "idem_key" {
                    continue;
                }
                sorted.insert(k.clone(), canonicalize_json_without_idem(v));
            }
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            Value::Array(arr.iter().map(canonicalize_json_without_idem).collect())
        }
        other => other.clone(),
    }
}

pub fn compute_canonical_args_digest(tool_name: &str, args: &Value) -> [u8; 32] {
    let canonical = canonicalize_json_without_idem(args);
    let mut hasher = Sha256::new();
    hasher.update(tool_name.as_bytes());
    hasher.update(b":");
    if let Ok(bytes) = serde_json::to_vec(&canonical) {
        hasher.update(&bytes);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

#[derive(Debug, Clone)]
struct IdemRecord {
    args_digest: [u8; 32],
    state: IdemDeliveryState,
    dirty: bool,
    cached_payload: Value,
    recorded_at_ms: u64,
}

#[derive(Default)]
pub struct McpIdemStore {
    entries: Mutex<VecDeque<(String, IdemRecord)>>,
}

impl McpIdemStore {
    /// Looks up `key` and verifies `args_digest` (`docs/11` §8.2):
    /// - `Ok(Some(rec))`: identical key + identical normalized parameters
    /// - `Ok(None)`: fresh key
    /// - `Err(())`: `IDEM_CONFLICT` (same `idem_key` reused with different arguments!)
    fn lookup(
        &self,
        key: &str,
        expected_digest: &[u8; 32],
        now_ms: u64,
    ) -> Result<Option<IdemRecord>, ()> {
        let Ok(mut q) = self.entries.lock() else {
            return Ok(None);
        };
        q.retain(|(_, rec)| now_ms.saturating_sub(rec.recorded_at_ms) <= IDEM_TTL_MS);
        let Some((_, found)) = q.iter().find(|(k, _)| k == key) else {
            return Ok(None);
        };
        if &found.args_digest != expected_digest {
            return Err(());
        }
        Ok(Some(found.clone()))
    }

    fn record(
        &self,
        key: String,
        args_digest: [u8; 32],
        state: IdemDeliveryState,
        dirty: bool,
        payload: Value,
    ) {
        let Ok(mut q) = self.entries.lock() else {
            return;
        };
        let now_ms = now_epoch_ms();
        q.retain(|(k, rec)| k != &key && now_ms.saturating_sub(rec.recorded_at_ms) <= IDEM_TTL_MS);
        if q.len() >= MAX_IDEM_ENTRIES {
            q.pop_front();
        }
        q.push_back((
            key,
            IdemRecord {
                args_digest,
                state,
                dirty,
                cached_payload: payload,
                recorded_at_ms: now_ms,
            },
        ));
    }
}

#[derive(Debug, Clone)]
pub struct SnapshotMeta {
    pub token: String,
    pub host_id: String,
    pub target_id: String,
    pub epoch: u64,
    pub snapshot_w: u32,
    pub snapshot_h: u32,
    pub crop_x: u32,
    pub crop_y: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub monitor_w: u32,
    pub monitor_h: u32,
    pub frame_seq: u32,
    pub refresh_hz: u32,
    pub dhash64: Option<u64>,
    pub captured_at_ms: u64,
}

#[derive(Default)]
pub struct McpSnapshotStore {
    items: Mutex<VecDeque<SnapshotMeta>>,
}

impl McpSnapshotStore {
    pub fn insert(&self, meta: SnapshotMeta) {
        if let Ok(mut q) = self.items.lock() {
            let now = now_epoch_ms();
            q.retain(|m| now.saturating_sub(m.captured_at_ms) <= SNAPSHOT_TTL_MS);
            if q.len() >= MAX_CACHED_SNAPSHOTS {
                q.pop_front();
            }
            q.push_back(meta);
        }
    }

    pub fn get_by_token(&self, token: &str) -> Option<SnapshotMeta> {
        self.items
            .lock()
            .ok()
            .and_then(|q| q.iter().find(|m| m.token == token.trim()).cloned())
    }

    pub fn validate(
        &self,
        token: &str,
        expected_host_id: &str,
        expected_target_id: &str,
        current_epoch: u64,
        now_ms: u64,
        live_frame_age_and_p95: Option<(u64, u64)>,
    ) -> Result<SnapshotMeta, McpStructuredError> {
        let q = self
            .items
            .lock()
            .map_err(|_| McpStructuredError::new("INTERNAL_ERROR", "snapshot lock poisoned", false, false))?;
        let Some(found) = q.iter().find(|m| m.token == token.trim()).cloned() else {
            return Err(McpStructuredError::new(
                "SNAPSHOT_TOKEN_UNKNOWN",
                "snapshot_token is unknown or expired (> 30s); call kuku_screen_capture first",
                false,
                false,
            ));
        };
        if found.host_id != expected_host_id || found.target_id != expected_target_id {
            return Err(McpStructuredError::new(
                "SNAPSHOT_TARGET_MISMATCH",
                "snapshot_token belongs to a different host_id or target_id",
                false,
                false,
            ));
        };
        if found.epoch != current_epoch {
            return Err(McpStructuredError::new(
                "SNAPSHOT_EPOCH_CHANGED",
                "display resolution or session epoch changed since snapshot was captured; re-capture screen",
                false,
                false,
            ));
        }
        let age_ms = now_ms.saturating_sub(found.captured_at_ms);
        if age_ms > SNAPSHOT_TTL_MS {
            return Err(McpStructuredError::new(
                "SNAPSHOT_TOKEN_EXPIRED",
                "snapshot_token exceeded 30s TTL; call kuku_screen_capture for a fresh view",
                false,
                false,
            ));
        }
        if let Some((live_age_ms, p95_ms)) = live_frame_age_and_p95 {
            let stale_limit_ms = (p95_ms.saturating_mul(3)).clamp(1_000, 5_000);
            if live_age_ms > stale_limit_ms {
                return Err(McpStructuredError::new(
                    "FRAME_STALE",
                    format!(
                        "live stream frame age {live_age_ms}ms exceeds adaptive freshness threshold {stale_limit_ms}ms; re-capture first"
                    ),
                    true,
                    false,
                ));
            }
        }
        Ok(found)
    }
}

/// Single authoritative 5-step coordinate back-projection chain (`docs/11` §8.3.1):
/// `snapshot px -> crop rect px -> monitor source px -> monitor clamp -> KRP 0..65535 norm`.
pub fn project_snapshot_coord_to_remote_norm(
    meta: &SnapshotMeta,
    x: f64,
    y: f64,
) -> Result<(i32, i32, u32, u32), McpStructuredError> {
    if !x.is_finite()
        || !y.is_finite()
        || x < 0.0
        || y < 0.0
        || x >= meta.snapshot_w.max(1) as f64
        || y >= meta.snapshot_h.max(1) as f64
    {
        return Err(McpStructuredError::new(
            "COORD_OUT_OF_BOUNDS",
            format!(
                "coordinate ({x}, {y}) falls outside snapshot bounds {}x{}",
                meta.snapshot_w, meta.snapshot_h
            ),
            false,
            false,
        ));
    }
    let scale_x = (meta.crop_w.max(1) as f64) / (meta.snapshot_w.max(1) as f64);
    let scale_y = (meta.crop_h.max(1) as f64) / (meta.snapshot_h.max(1) as f64);
    let src_x = (meta.crop_x as f64 + x * scale_x).floor() as i64;
    let src_y = (meta.crop_y as f64 + y * scale_y).floor() as i64;
    let clamped_x = src_x.clamp(0, meta.monitor_w.saturating_sub(1) as i64) as u32;
    let clamped_y = src_y.clamp(0, meta.monitor_h.saturating_sub(1) as i64) as u32;
    let denom_w = meta.monitor_w.saturating_sub(1).max(1) as u64;
    let denom_h = meta.monitor_h.saturating_sub(1).max(1) as u64;
    let norm_x = (((clamped_x as u64) * 65_535 + denom_w / 2) / denom_w).min(65_535) as i32;
    let norm_y = (((clamped_y as u64) * 65_535 + denom_h / 2) / denom_h).min(65_535) as i32;
    Ok((norm_x, norm_y, clamped_x, clamped_y))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpStructuredError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub dirty: bool,
}

impl McpStructuredError {
    pub fn new(code: &str, message: impl Into<String>, retryable: bool, dirty: bool) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            retryable,
            dirty,
        }
    }

    pub fn from_backend_err(raw: &str, dirty: bool) -> Self {
        let trimmed = raw.trim();
        let upper = trimmed.to_ascii_uppercase();
        for known in [
            "MCP_SCOPE_DENIED",
            "CAPABILITY_UNSUPPORTED",
            "HOST_IDENTITY_MISMATCH",
            "AGENT_SHIELD_PAUSED",
            "PATH_TRAVERSAL_FORBIDDEN",
            "FILESYSTEM_SCOPE_DENIED",
            "HOST_SCREEN_LOCKED",
        ] {
            if upper.starts_with(known) {
                return Self::new(known, trimmed, false, dirty);
            }
        }
        if trimmed.contains("pin") || trimmed.contains("auth") || trimmed.contains("credential") {
            return Self::new("CREDENTIAL_REQUIRED", trimmed, false, false);
        }
        if trimmed.contains("disconnected") || trimmed.contains("closed") {
            return Self::new("SESSION_LOST", trimmed, true, dirty);
        }
        Self::new("EXECUTION_FAILED", trimmed, false, dirty)
    }

    pub fn to_mcp_tool_result(&self) -> Value {
        let payload = json!({
            "ok": false,
            "error": {
                "code": self.code,
                "message": self.message,
                "retryable": self.retryable,
                "dirty": self.dirty,
            }
        });
        json!({
            "isError": true,
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| self.message.clone()),
            }],
            "structuredContent": payload,
        })
    }
}

/// Host environment adapter implemented by `kuku-remote/src-tauri` (or unit-test harnesses).
pub trait McpBackendHost: Send + Sync + 'static {
    fn data_dir(&self) -> PathBuf;
    fn list_known_devices(&self) -> Vec<Value>;
    fn get_connected_client(&self, host_id: &str) -> Option<Arc<KrpRemoteClient>>;
    fn list_connected_clients(&self) -> Vec<Arc<KrpRemoteClient>>;
    fn open_trusted_ui_panel(&self, panel: &str, host_id: Option<&str>) -> Result<String, String>;
    fn connect_authorized_device(
        &self,
        host_id_or_addr: &str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Arc<KrpRemoteClient>, McpStructuredError>> + Send + '_>>;
    fn disconnect_device(&self, host_id: &str) -> Result<(), String>;
}

struct AttachedMcpTerm {
    term_num: u16,
    read_cursor_chars: usize,
    raw_accum: Vec<u8>,
    vt: VtScreenBuffer,
}

pub struct McpAdapterEngine {
    host: Arc<dyn McpBackendHost>,
    triads: RwLock<HashMap<String, McpSessionTriad>>,
    last_target_geometry: Mutex<HashMap<(String, String), (u32, u32)>>,
    last_framebuffer_geometry: Mutex<HashMap<(String, String), (u32, u32)>>,
    allow_agent_operate: AtomicBool,
    snapshots: McpSnapshotStore,
    idem: McpIdemStore,
    attached_terms: Mutex<HashMap<(String, String), AttachedMcpTerm>>,
    in_flight: AtomicUsize,
    next_snap_seq: AtomicU64,
}

impl McpAdapterEngine {
    pub fn new(host: Arc<dyn McpBackendHost>) -> Arc<Self> {
        Arc::new(Self {
            host,
            triads: RwLock::new(HashMap::new()),
            last_target_geometry: Mutex::new(HashMap::new()),
            last_framebuffer_geometry: Mutex::new(HashMap::new()),
            allow_agent_operate: AtomicBool::new(true),
            snapshots: McpSnapshotStore::default(),
            idem: McpIdemStore::default(),
            attached_terms: Mutex::new(HashMap::new()),
            in_flight: AtomicUsize::new(0),
            next_snap_seq: AtomicU64::new(1),
        })
    }

    /// App-only (`ui_*`) control hook: human pauses or resumes AI operation on `host_id`.
    /// Immediately releases any held pointer/keyboard/touch inputs when `paused == true` (`docs/11` §8.4).
    pub fn ui_set_human_pause(&self, host_id: &str, paused: bool) -> McpSessionTriad {
        let snap = {
            let mut map = self
                .triads
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = map.entry(host_id.to_owned()).or_default();
            entry.paused = paused;
            entry.epoch = entry.epoch.saturating_add(1);
            if paused {
                entry.holder = McpControlHolder::Human;
            } else if entry.holder == McpControlHolder::Human {
                entry.holder = if entry.mode == McpControlMode::Operate {
                    McpControlHolder::Agent
                } else {
                    McpControlHolder::None
                };
            }
            entry.clone()
        };
        if paused
            && let Some(cli) = self.host.get_connected_client(host_id) {
                cli.release_held_inputs_now();
            }
        self.append_audit("ui_set_human_pause", Some(host_id), json!({ "paused": paused }));
        snap
    }

    /// App-only (`ui_*`) policy hook: locks or unlocks whether MCP agents may enter `operate` mode.
    pub fn ui_set_allow_agent_operate(&self, allow: bool) {
        self.allow_agent_operate.store(allow, Ordering::SeqCst);
        if !allow
            && let Ok(mut map) = self.triads.write() {
                for (_, entry) in map.iter_mut() {
                    if entry.mode == McpControlMode::Operate {
                        entry.mode = McpControlMode::View;
                        if entry.holder == McpControlHolder::Agent {
                            entry.holder = McpControlHolder::None;
                        }
                        entry.epoch = entry.epoch.saturating_add(1);
                    }
                }
            }
        self.append_audit("ui_set_allow_agent_operate", None, json!({ "allow": allow }));
    }

    pub fn ui_allow_agent_operate(&self) -> bool {
        self.allow_agent_operate.load(Ordering::SeqCst)
    }

    /// Returns all active/paused host control states for the Human-in-the-Loop UI banner.
    pub fn ui_list_control_states(&self) -> Vec<Value> {
        let Ok(map) = self.triads.read() else {
            return Vec::new();
        };
        map.iter()
            .filter(|(_, t)| t.paused || t.mode == McpControlMode::Operate || t.holder != McpControlHolder::None)
            .map(|(hid, t)| {
                json!({
                    "host_id": hid,
                    "mode": t.mode,
                    "paused": t.paused,
                    "holder": t.holder,
                    "epoch": t.epoch,
                })
            })
            .collect()
    }

    pub fn ui_bump_epoch(&self, host_id: &str) {
        if let Ok(mut map) = self.triads.write() {
            let entry = map.entry(host_id.to_owned()).or_default();
            entry.epoch = entry.epoch.saturating_add(1);
        }
    }

    pub fn triad_for(&self, host_id: &str) -> McpSessionTriad {
        self.triads
            .read()
            .ok()
            .and_then(|m| m.get(host_id).cloned())
            .unwrap_or_default()
    }

    fn require_operate_mode(&self, host_id: &str) -> Result<McpSessionTriad, McpStructuredError> {
        let triad = self.triad_for(host_id);
        if triad.paused {
            return Err(McpStructuredError::new(
                "PAUSED_BY_HUMAN",
                "human user paused AI operation on this host; wait for human resume in KuKu Remote UI",
                false,
                false,
            ));
        }
        if triad.mode != McpControlMode::Operate {
            return Err(McpStructuredError::new(
                "MODE_VIEW_ONLY",
                "session is currently in 'view' mode; call kuku_set_mode with mode='operate' first",
                false,
                false,
            ));
        }
        Ok(triad)
    }

    fn require_not_paused(&self, host_id: &str) -> Result<McpSessionTriad, McpStructuredError> {
        let triad = self.triad_for(host_id);
        if triad.paused {
            return Err(McpStructuredError::new(
                "PAUSED_BY_HUMAN",
                "human user paused AI access on this host",
                false,
                false,
            ));
        }
        Ok(triad)
    }

    fn resolve_client_and_target(
        &self,
        args: &Value,
    ) -> Result<(Arc<KrpRemoteClient>, RemoteTargetSummary), McpStructuredError> {
        let host_id_opt = args
            .get("host_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let client = if let Some(hid) = host_id_opt {
            self.host.get_connected_client(hid).ok_or_else(|| {
                McpStructuredError::new(
                    "HOST_NOT_CONNECTED",
                    format!("host '{hid}' is not connected; call kuku_connect first"),
                    false,
                    false,
                )
            })?
        } else {
            let mut all = self.host.list_connected_clients();
            all.retain(|c| c.is_connected());
            if all.len() == 1 {
                all.remove(0)
            } else if all.is_empty() {
                return Err(McpStructuredError::new(
                    "HOST_NOT_CONNECTED",
                    "no remote host is currently connected; call kuku_list_devices and kuku_connect",
                    false,
                    false,
                ));
            } else {
                return Err(McpStructuredError::new(
                    "AMBIGUOUS_HOST",
                    "multiple hosts are connected; specify 'host_id' explicitly",
                    false,
                    false,
                ));
            }
        };

        if !client.is_connected() {
            return Err(McpStructuredError::new(
                "SESSION_LOST",
                format!("connection to host '{}' was lost", client.host_id),
                true,
                false,
            ));
        }

        let targets = client.cached_targets();
        let target_id_opt = args
            .get("target_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let chosen = if let Some(tid) = target_id_opt {
            targets.into_iter().find(|t| t.id == tid).ok_or_else(|| {
                McpStructuredError::new(
                    "TARGET_NOT_FOUND",
                    format!("target '{tid}' not found on host '{}'", client.host_id),
                    false,
                    false,
                )
            })?
        } else {
            targets.into_iter().next().ok_or_else(|| {
                McpStructuredError::new(
                    "TARGET_NOT_FOUND",
                    format!("host '{}' exposed zero targets", client.host_id),
                    false,
                    false,
                )
            })?
        };
        if let Ok(mut geom) = self.last_target_geometry.lock() {
            let key = (client.host_id.clone(), chosen.id.clone());
            if let Some(&prev_res) = geom.get(&key) {
                if prev_res != chosen.resolution {
                    geom.insert(key, chosen.resolution);
                    self.ui_bump_epoch(&client.host_id);
                }
            } else {
                geom.insert(key, chosen.resolution);
            }
        }
        Ok((client, chosen))
    }

    fn append_audit(&self, tool_or_event: &str, host_id: Option<&str>, summary: Value) {
        let mut scrubbed = serde_json::to_string(&summary).unwrap_or_default();
        for secret_key in ["pin", "password", "secret", "access_token", "refresh_token"] {
            if scrubbed.contains(secret_key) {
                scrubbed = "[REDACTED_FIELDS]".to_owned();
                break;
            }
        }
        let line_obj = json!({
            "ts_ms": now_epoch_ms(),
            "op": tool_or_event,
            "host_id": host_id,
            "summary": scrubbed.chars().take(300).collect::<String>(),
        });
        let Ok(mut line) = serde_json::to_string(&line_obj) else {
            return;
        };
        line.push('\n');
        let dir = self.host.data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("mcp_audit.jsonl");
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            if let Ok(mut f) = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&path)
            {
                let _ = f.write_all(line.as_bytes());
            }
        }
        #[cfg(not(unix))]
        {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    /// Validates raw JSON-RPC payload size (`<= 64 KiB`), nesting depth (`<= 32`), and in-flight
    /// concurrency (`<= 32` -> `BUSY`), then dispatches the MCP JSON-RPC request.
    pub async fn handle_raw_jsonrpc_bytes(&self, raw: &[u8]) -> Result<Option<Value>, McpStructuredError> {
        if raw.len() > MAX_MCP_REQUEST_BYTES {
            return Err(McpStructuredError::new(
                "MESSAGE_TOO_LARGE",
                format!("MCP request exceeds {} KiB hard limit", MAX_MCP_REQUEST_BYTES / 1024),
                false,
                false,
            ));
        }
        if check_json_depth(raw, MAX_MCP_JSON_DEPTH).is_err() {
            return Err(McpStructuredError::new(
                "INVALID_ARGUMENT",
                format!("JSON nesting depth exceeds {MAX_MCP_JSON_DEPTH}"),
                false,
                false,
            ));
        }
        let parsed: Value = serde_json::from_slice(raw).map_err(|e| {
            McpStructuredError::new(
                "SESSION_LOST",
                format!("JSON stream parse error (fail-closed): {e}"),
                false,
                false,
            )
        })?;
        Ok(self.handle_jsonrpc_value(parsed).await)
    }

    pub async fn handle_jsonrpc_value(&self, msg: Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(|v| v.as_str()) else {
            return id.map(|req_id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32600, "message": "Invalid JSON-RPC request" }
                })
            });
        };

        // Notifications (no `id`) produce no response object
        if id.is_none() || method.starts_with("notifications/") {
            return None;
        }
        let req_id = id.unwrap_or(Value::Null);

        let prev = self.in_flight.fetch_add(1, Ordering::SeqCst);
        if prev >= MAX_MCP_IN_FLIGHT {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            let busy = McpStructuredError::new(
                "BUSY",
                format!("exceeded {MAX_MCP_IN_FLIGHT} concurrent in-flight MCP requests"),
                true,
                false,
            );
            if method == "tools/call" {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": busy.to_mcp_tool_result(),
                }));
            }
            return Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32000,
                    "message": format!("{}: {}", busy.code, busy.message),
                    "data": busy,
                },
            }));
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "kuku-remote-mcp",
                        "version": kuku_proto::app_display_version(),
                    },
                    "instructions": MCP_SESSION_INSTRUCTIONS,
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": build_mcp_tool_definitions(),
                }
            }),
            "tools/call" => {
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if name.starts_with("ui_") {
                    let err = McpStructuredError::new(
                        "UI_NAMESPACE_FORBIDDEN",
                        "ui_* methods are reserved exclusively for the local human UI and cannot be called by models",
                        false,
                        false,
                    );
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": err.to_mcp_tool_result(),
                    })
                } else {
                    let tool_res = self.dispatch_tool_call(name, args).await;
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": tool_res,
                    })
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        Some(response)
    }

    async fn dispatch_tool_call(&self, name: &str, args: Value) -> Value {
        let t0 = Instant::now();
        let idem_key = args
            .get("idem_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("{name}:{s}"));
        if is_mutating_mcp_tool(name) && idem_key.is_none() {
            return McpStructuredError::new(
                "INVALID_ARGUMENT",
                format!("tool '{name}' requires a non-empty 'idem_key' string for idempotent execution"),
                false,
                false,
            )
            .to_mcp_tool_result();
        }
        let args_digest = compute_canonical_args_digest(name, &args);

        if let Some(ref ik) = idem_key {
            match self.idem.lookup(ik, &args_digest, now_epoch_ms()) {
                Err(()) => {
                    return McpStructuredError::new(
                        "IDEM_CONFLICT",
                        "reused idem_key with different tool arguments; generate a fresh idem_key for new parameters",
                        false,
                        false,
                    )
                    .to_mcp_tool_result();
                }
                Ok(Some(existing)) => match existing.state {
                    IdemDeliveryState::Acked | IdemDeliveryState::Delivered => {
                        let mut replayed = existing.cached_payload;
                        if let Some(obj) = replayed.as_object_mut() {
                            obj.insert("replayed".to_owned(), json!(true));
                        }
                        return wrap_ok_tool_result(replayed);
                    }
                    IdemDeliveryState::Indeterminate => {
                        return McpStructuredError::new(
                            "IDEM_INDETERMINATE_DIRTY",
                            "previous call with this idem_key ended in indeterminate state with dirty=true; inspect state before retrying with a fresh idem_key",
                            false,
                            existing.dirty,
                        )
                        .to_mcp_tool_result();
                    }
                    IdemDeliveryState::NotDelivered => {
                        // Safe to retry cleanly
                    }
                },
                Ok(None) => {}
            }
        }

        let res = self.execute_tool_inner(name, &args, t0).await;
        match res {
            Ok((payload, state)) => {
                if let Some(ik) = idem_key {
                    self.idem.record(ik, args_digest, state, false, payload.clone());
                }
                wrap_ok_tool_result(payload)
            }
            Err(err) => {
                if let Some(ik) = idem_key {
                    let st = if err.dirty {
                        IdemDeliveryState::Indeterminate
                    } else {
                        IdemDeliveryState::NotDelivered
                    };
                    self.idem.record(ik, args_digest, st, err.dirty, Value::Null);
                }
                err.to_mcp_tool_result()
            }
        }
    }

    async fn execute_tool_inner(
        &self,
        name: &str,
        args: &Value,
        t0: Instant,
    ) -> Result<(Value, IdemDeliveryState), McpStructuredError> {
        let validate_ms = t0.elapsed().as_millis() as u64;

        if is_sensitive_or_mutating_mcp_tool(name) {
            let (client, _) = self.resolve_client_and_target(args)?;
            if !client.is_e2ee() {
                return Err(McpStructuredError::new(
                    "E2EE_REQUIRED",
                    format!("tool '{name}' requires an end-to-end encrypted KRP session"),
                    false,
                    false,
                ));
            }
        }

        match name {
            // ==================== 1. Connection & Session Governance (6) ====================
            "kuku_list_devices" => {
                let devices = self.host.list_known_devices();
                Ok((json!({ "ok": true, "devices": devices }), IdemDeliveryState::Acked))
            }
            "kuku_connect" => {
                let host_ref = args
                    .get("host_id")
                    .or_else(|| args.get("addr"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            "kuku_connect requires 'host_id'",
                            false,
                            false,
                        )
                    })?;
                let client = self.host.connect_authorized_device(host_ref).await?;
                let triad = self.triad_for(&client.host_id);
                self.append_audit("kuku_connect", Some(&client.host_id), json!({ "ok": true }));
                Ok((
                    json!({
                        "ok": true,
                        "host_id": client.host_id,
                        "host_name": client.host_name,
                        "host_platform": client.host_platform,
                        "transport_kind": client.transport_kind,
                        "rtt_ms": client.handshake_rtt_ms,
                        "host_identity_pubkey_hex": client.host_identity_pubkey_hex,
                        "session_state": triad,
                        "targets": client.cached_targets(),
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_disconnect" => {
                let (client, _) = self.resolve_client_and_target(args)?;
                let hid = client.host_id.clone();
                self.host
                    .disconnect_device(&hid)
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                self.append_audit("kuku_disconnect", Some(&hid), json!({}));
                Ok((json!({ "ok": true, "host_id": hid }), IdemDeliveryState::Acked))
            }
            "kuku_capabilities" => {
                let wait_for = args
                    .get("wait_for")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5_000)
                    .clamp(100, 15_000);

                if wait_for == Some("connected") {
                    let deadline =
                        tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                    while self.resolve_client_and_target(args).is_err()
                        && tokio::time::Instant::now() < deadline
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                }

                let (client, target) = self.resolve_client_and_target(args)?;
                let mut wait_satisfied = wait_for.is_none();
                if let Some(cond) = wait_for {
                    let deadline =
                        tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                    loop {
                        match cond {
                            "connected" => {
                                wait_satisfied = client.is_connected();
                            }
                            "resumed" => {
                                wait_satisfied = !self.triad_for(&client.host_id).paused;
                            }
                            "bell" => {
                                if let Ok(list) = client.list_terminals(&target.id).await {
                                    wait_satisfied = list.iter().any(|s| s.bell_pending);
                                }
                            }
                            _ => {
                                return Err(McpStructuredError::new(
                                    "INVALID_ARGUMENT",
                                    "wait_for must be 'connected', 'resumed', or 'bell'",
                                    false,
                                    false,
                                ));
                            }
                        }
                        if wait_satisfied || tokio::time::Instant::now() >= deadline {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    }
                }

                let triad = self.triad_for(&client.host_id);
                Ok((
                    json!({
                        "ok": true,
                        "host_id": client.host_id,
                        "host_name": client.host_name,
                        "target_id": target.id,
                        "resolution": target.resolution,
                        "refresh_rate": target.refresh_rate,
                        "session_state": triad,
                        "allow_agent_operate": self.ui_allow_agent_operate(),
                        "wait_satisfied": wait_satisfied,
                        "capabilities": target.capabilities,
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_set_mode" => {
                let (client, _) = self.resolve_client_and_target(args)?;
                let next_mode_str = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let next_mode = match next_mode_str {
                    "view" => McpControlMode::View,
                    "operate" => McpControlMode::Operate,
                    _ => {
                        return Err(McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            "mode must be 'view' or 'operate'",
                            false,
                            false,
                        ));
                    }
                };
                if next_mode == McpControlMode::Operate && !self.ui_allow_agent_operate() {
                    return Err(McpStructuredError::new(
                        "PERM_VIEW_ONLY",
                        "human user locked this controller to View-Only mode in KuKu Remote settings; agent cannot self-elevate to operate",
                        false,
                        false,
                    ));
                }
                let mut map = self
                    .triads
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let entry = map.entry(client.host_id.clone()).or_default();
                if entry.paused {
                    return Err(McpStructuredError::new(
                        "PAUSED_BY_HUMAN",
                        "session is paused by human user; wait for human resume in KuKu Remote UI",
                        false,
                        false,
                    ));
                }
                entry.mode = next_mode;
                entry.holder = if next_mode == McpControlMode::Operate {
                    McpControlHolder::Agent
                } else {
                    McpControlHolder::None
                };
                let snapshot = entry.clone();
                drop(map);
                self.append_audit(
                    "kuku_set_mode",
                    Some(&client.host_id),
                    json!({ "mode": next_mode_str }),
                );
                Ok((
                    json!({ "ok": true, "host_id": client.host_id, "session_state": snapshot }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_open_panel" => {
                let panel = args
                    .get("panel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("devices");
                let host_id = args.get("host_id").and_then(|v| v.as_str());
                let detail = self
                    .host
                    .open_trusted_ui_panel(panel, host_id)
                    .map_err(|e| McpStructuredError::new("UI_UNAVAILABLE", e, false, false))?;
                Ok((
                    json!({ "ok": true, "panel": panel, "detail": detail }),
                    IdemDeliveryState::Acked,
                ))
            }

            // ==================== 2. Terminal & Command Execution (7) ====================
            "kuku_exec_command" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                let command = args
                    .get("command")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            "command must be a non-empty string",
                            false,
                            false,
                        )
                    })?;
                let shell = args.get("shell").and_then(|v| v.as_str()).map(str::to_owned);
                let cwd = args.get("cwd").and_then(|v| v.as_str()).map(str::to_owned);
                let timeout_ms = args.get("timeout_ms").and_then(|v| v.as_u64());
                let max_output_bytes = args
                    .get("max_output_bytes")
                    .and_then(|v| v.as_u64())
                    .map(|n| n.clamp(1024, 2 * 1024 * 1024) as u32);
                let ipc_start = Instant::now();
                let res = client
                    .exec_command(
                        &target.id,
                        command,
                        shell,
                        cwd,
                        HashMap::new(),
                        timeout_ms,
                        max_output_bytes,
                        true,
                    )
                    .await
                    .map_err(|e| {
                        let dirty = !e.starts_with("MCP_SCOPE_DENIED")
                            && !e.starts_with("CAPABILITY_UNSUPPORTED");
                        McpStructuredError::from_backend_err(&e, dirty)
                    })?;
                let ipc_ms = ipc_start.elapsed().as_millis() as u64;
                self.append_audit(
                    "kuku_exec_command",
                    Some(&client.host_id),
                    json!({ "exit_code": res.exit_code, "timed_out": res.timed_out }),
                );
                Ok((
                    json!({
                        "ok": true,
                        "exit_code": res.exit_code,
                        "timed_out": res.timed_out,
                        "stdout": res.stdout,
                        "stderr": res.stderr,
                        "truncated": res.truncated,
                        "duration_ms": res.duration_ms,
                        "timing_ms": {
                            "validate": validate_ms,
                            "ipc": ipc_ms,
                            "inject": res.duration_ms,
                            "settle": 0,
                            "total": t0.elapsed().as_millis() as u64,
                        }
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_term_list" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                let sessions = client
                    .list_terminals(&target.id)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                Ok((
                    json!({ "ok": true, "sessions": sessions }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_term_open" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_target_mcp_scope(&target, "terminal_exec")?;
                let title = args.get("title").and_then(|v| v.as_str()).map(str::to_owned);
                let shell = args.get("shell").and_then(|v| v.as_str()).map(str::to_owned);
                let cwd = args.get("cwd").and_then(|v| v.as_str()).map(str::to_owned);
                let cols = args
                    .get("cols")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(120)
                    .clamp(20, 400) as u16;
                let rows = args
                    .get("rows")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(36)
                    .clamp(6, 200) as u16;
                let persistent = args
                    .get("persistent")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let (summary, term_num, hydrate_mode, initial_bytes) = client
                    .open_terminal(&target.id, title, shell, cols, rows, cwd, persistent, true)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                if let Ok(mut map) = self.attached_terms.lock() {
                    let mut vt = VtScreenBuffer::new(cols, rows);
                    if !initial_bytes.is_empty() {
                        vt.feed(&initial_bytes);
                    }
                    map.insert(
                        (client.host_id.clone(), summary.term_id.clone()),
                        AttachedMcpTerm {
                            term_num,
                            read_cursor_chars: 0,
                            raw_accum: initial_bytes,
                            vt,
                        },
                    );
                }
                self.append_audit(
                    "kuku_term_open",
                    Some(&client.host_id),
                    json!({ "term_id": summary.term_id }),
                );
                Ok((
                    json!({
                        "ok": true,
                        "session": summary,
                        "hydrate_mode": hydrate_mode,
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_term_write" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_target_mcp_scope(&target, "terminal_exec")?;
                let term_id = required_str(args, "term_id")?;
                let input = required_str(args, "input")?;
                if input.len() > MAX_MCP_TEXT_INPUT_BYTES {
                    return Err(McpStructuredError::new(
                        "MESSAGE_TOO_LARGE",
                        format!("terminal input exceeds {} KiB cap", MAX_MCP_TEXT_INPUT_BYTES / 1024),
                        false,
                        false,
                    ));
                }
                let post_wait_ms = args
                    .get("wait_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .min(5_000);
                let term_num = self
                    .ensure_mcp_term_attached(&client, &target.id, term_id)
                    .await?;
                let inject_t0 = Instant::now();
                client
                    .send_terminal_input(term_num, input.as_bytes())
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                let inject_ms = inject_t0.elapsed().as_millis() as u64;
                let mut observed_output = String::new();
                if post_wait_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(post_wait_ms)).await;
                    let (chunk, _, _) = client.drain_terminal_output(term_num);
                    if !chunk.is_empty()
                        && let Ok(mut map) = self.attached_terms.lock()
                            && let Some(entry) =
                                map.get_mut(&(client.host_id.clone(), term_id.to_owned()))
                            {
                                entry.vt.feed(&chunk);
                                entry.raw_accum.extend_from_slice(&chunk);
                                if entry.raw_accum.len() > 256 * 1024 {
                                    let drop_n = entry.raw_accum.len() - 256 * 1024;
                                    let dropped_chars =
                                        strip_ansi_for_incremental(&entry.raw_accum[..drop_n])
                                            .chars()
                                            .count();
                                    entry.raw_accum.drain(..drop_n);
                                    entry.read_cursor_chars =
                                        entry.read_cursor_chars.saturating_sub(dropped_chars);
                                }
                                let stripped = strip_ansi_for_incremental(&entry.raw_accum);
                                let chars: Vec<char> = stripped.chars().collect();
                                let start = entry.read_cursor_chars.min(chars.len());
                                observed_output = chars[start..].iter().collect();
                                entry.read_cursor_chars = chars.len();
                            }
                }
                self.append_audit(
                    "kuku_term_write",
                    Some(&client.host_id),
                    json!({ "term_id": term_id, "bytes": input.len() }),
                );
                Ok((
                    json!({
                        "ok": true,
                        "term_id": term_id,
                        "bytes_written": input.len(),
                        "confirmation": "delivered",
                        "observed_change": !observed_output.is_empty(),
                        "observed_output": observed_output,
                        "timing_ms": {
                            "validate": validate_ms,
                            "ipc": inject_ms,
                            "inject": inject_ms,
                            "settle": post_wait_ms,
                            "total": t0.elapsed().as_millis() as u64,
                        }
                    }),
                    IdemDeliveryState::Delivered,
                ))
            }
            "kuku_term_read" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                check_target_mcp_scope(&target, "terminal_exec")?;
                let term_id = required_str(args, "term_id")?;
                let screen_snapshot = args
                    .get("screen_snapshot")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let scrollback_lines = args
                    .get("scrollback_lines")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(40)
                    .min(500) as usize;
                let incremental = args
                    .get("incremental")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(!screen_snapshot);
                let wait_ms = args
                    .get("wait_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(120)
                    .min(5_000);
                let term_num = self
                    .ensure_mcp_term_attached(&client, &target.id, term_id)
                    .await?;
                if wait_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                }
                let (chunk, latest_offset, exit_info) = client.drain_terminal_output(term_num);
                let mut plain_out = String::new();
                if let Ok(mut map) = self.attached_terms.lock()
                    && let Some(entry) = map.get_mut(&(client.host_id.clone(), term_id.to_owned())) {
                        if !chunk.is_empty() {
                            entry.vt.feed(&chunk);
                            entry.raw_accum.extend_from_slice(&chunk);
                            if entry.raw_accum.len() > 256 * 1024 {
                                let drop_n = entry.raw_accum.len() - 256 * 1024;
                                let dropped_chars =
                                    strip_ansi_for_incremental(&entry.raw_accum[..drop_n])
                                        .chars()
                                        .count();
                                entry.raw_accum.drain(..drop_n);
                                entry.read_cursor_chars =
                                    entry.read_cursor_chars.saturating_sub(dropped_chars);
                            }
                        }
                        if screen_snapshot {
                            plain_out = entry.vt.render_plain_text(scrollback_lines);
                        } else {
                            let stripped = strip_ansi_for_incremental(&entry.raw_accum);
                            if incremental {
                                let chars: Vec<char> = stripped.chars().collect();
                                let start = entry.read_cursor_chars.min(chars.len());
                                plain_out = chars[start..].iter().collect();
                                entry.read_cursor_chars = chars.len();
                            } else {
                                plain_out = stripped;
                            }
                        }
                    }
                Ok((
                    json!({
                        "ok": true,
                        "term_id": term_id,
                        "mode": if screen_snapshot { "vt_snapshot" } else if incremental { "incremental" } else { "full_ring" },
                        "text": plain_out,
                        "latest_offset": latest_offset,
                        "exited": exit_info.as_ref().map(|(code, reason)| json!({ "exit_code": code, "reason": reason })),
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_term_signal" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_target_mcp_scope(&target, "terminal_exec")?;
                let term_id = required_str(args, "term_id")?;
                let sig_str = required_str(args, "signal")?;
                let term_num = self
                    .ensure_mcp_term_attached(&client, &target.id, term_id)
                    .await?;
                if sig_str.eq_ignore_ascii_case("eof") {
                    client
                        .send_terminal_input(term_num, &[0x04])
                        .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                } else {
                    let sig = TermSignalCode::from_name(sig_str).ok_or_else(|| {
                        McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            format!("unsupported signal '{sig_str}'"),
                            false,
                            false,
                        )
                    })?;
                    client
                        .send_terminal_signal(term_num, sig)
                        .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                }
                Ok((
                    json!({ "ok": true, "term_id": term_id, "signal": sig_str }),
                    IdemDeliveryState::Delivered,
                ))
            }
            "kuku_term_close" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                let term_id = required_str(args, "term_id")?;
                let force_kill = args
                    .get("force_kill")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let remaining = client
                    .close_terminal(&target.id, term_id, force_kill)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                if let Ok(mut map) = self.attached_terms.lock() {
                    map.remove(&(client.host_id.clone(), term_id.to_owned()));
                }
                Ok((
                    json!({ "ok": true, "closed_term_id": term_id, "remaining_sessions": remaining }),
                    IdemDeliveryState::Acked,
                ))
            }

            // ==================== 3. Filesystem & System Telemetry (6) ====================
            "kuku_fs_list" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                check_target_mcp_scope(&target, "file_read")?;
                let path = args.get("path").and_then(|v| v.as_str());
                let listing = client
                    .list_files(&target.id, path)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                Ok((json!({ "ok": true, "listing": listing }), IdemDeliveryState::Acked))
            }
            "kuku_fs_read_text" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                check_target_mcp_scope(&target, "file_read")?;
                let remote_path = required_str(args, "path")?;
                let max_bytes = args
                    .get("max_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(256 * 1024)
                    .min(2 * 1024 * 1024) as usize;
                let tmp_dir = self
                    .host
                    .data_dir()
                    .join("mcp_tmp")
                    .join(uuid::Uuid::new_v4().simple().to_string());
                let (saved_path, total_bytes) = client
                    .download_remote_file_to_dir(&target.id, remote_path, &tmp_dir)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                let bytes = std::fs::read(&saved_path).unwrap_or_default();
                let _ = std::fs::remove_dir_all(&tmp_dir);
                if bytes[..bytes.len().min(8192)].contains(&0) {
                    return Err(McpStructuredError::new(
                        "BINARY_FILE_REJECTED",
                        "target file appears to be binary (contains NUL bytes); use kuku_fs_download instead of kuku_fs_read_text",
                        false,
                        false,
                    ));
                }
                let truncated = bytes.len() > max_bytes;
                let text = String::from_utf8_lossy(&bytes[..bytes.len().min(max_bytes)]).into_owned();
                Ok((
                    json!({
                        "ok": true,
                        "path": remote_path,
                        "total_bytes": total_bytes,
                        "truncated": truncated,
                        "content": text,
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_fs_write_text" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_target_mcp_scope(&target, "file_write")?;
                let remote_path = required_str(args, "path")?;
                let content = args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        McpStructuredError::new("INVALID_ARGUMENT", "missing 'content'", false, false)
                    })?;
                if content.len() > 256 * 1024 {
                    return Err(McpStructuredError::new(
                        "MESSAGE_TOO_LARGE",
                        "kuku_fs_write_text is capped at 256 KiB; use kuku_fs_upload for larger files",
                        false,
                        false,
                    ));
                }
                let normalized_remote = remote_path.replace('\\', "/");
                let p = Path::new(&normalized_remote);
                let fname = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        McpStructuredError::new("INVALID_ARGUMENT", "invalid file path", false, false)
                    })?;
                let dest_dir = p
                    .parent()
                    .and_then(|d| d.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("/");
                let tmp_dir = self
                    .host
                    .data_dir()
                    .join("mcp_tmp")
                    .join(uuid::Uuid::new_v4().simple().to_string());
                let _ = std::fs::create_dir_all(&tmp_dir);
                let local_file = tmp_dir.join(fname);
                std::fs::write(&local_file, content.as_bytes()).map_err(|e| {
                    McpStructuredError::new("IO_ERROR", format!("temp write failed: {e}"), false, false)
                })?;
                let res = client
                    .upload_and_push_file_to(&local_file, &target.id, Some(dest_dir))
                    .await;
                let _ = std::fs::remove_dir_all(&tmp_dir);
                let (pushed_path, dedup) =
                    res.map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                self.append_audit(
                    "kuku_fs_write_text",
                    Some(&client.host_id),
                    json!({ "path": pushed_path, "bytes": content.len() }),
                );
                Ok((
                    json!({ "ok": true, "path": pushed_path, "bytes_written": content.len(), "dedup_hit": dedup }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_fs_upload" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_target_mcp_scope(&target, "file_write")?;
                let local_path_str = required_str(args, "local_path")?;
                let local_path = validate_local_mcp_transfer_path(local_path_str, true)?;
                let dest_dir = args.get("remote_dir").and_then(|v| v.as_str());
                let (pushed_path, dedup) = client
                    .upload_and_push_file_to(&local_path, &target.id, dest_dir)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                Ok((
                    json!({ "ok": true, "remote_path": pushed_path, "dedup_hit": dedup }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_fs_download" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                check_target_mcp_scope(&target, "file_read")?;
                let remote_path = required_str(args, "remote_path")?;
                let local_dir_str = required_str(args, "local_dir")?;
                let local_dir = validate_local_mcp_transfer_path(local_dir_str, false)?;
                let (saved_path, bytes) = client
                    .download_remote_file_to_dir(&target.id, remote_path, &local_dir)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                Ok((
                    json!({ "ok": true, "local_path": saved_path, "bytes": bytes }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_system_state" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                let telemetry = client
                    .get_system_telemetry(&target.id)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                Ok((
                    json!({ "ok": true, "telemetry": telemetry }),
                    IdemDeliveryState::Acked,
                ))
            }

            // ==================== 4. Screen Observation & GUI Computer-Use (9) ====================
            "kuku_screen_capture" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer
                    || target.resolution.0 == 0
                {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target is a headless server with zero graphical display; use kuku_exec_command or kuku_term_*",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "screen_capture")?;
                let max_edge = args
                    .get("max_edge")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1280)
                    .clamp(320, 2560) as u32;
                let crop_opt = parse_optional_crop_rect(args)?;
                let wait_change_ms = args
                    .get("wait_change_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .min(5_000);
                let baseline_hash_opt = args
                    .get("baseline_snapshot_token")
                    .and_then(|v| v.as_str())
                    .and_then(|tok| self.snapshots.get_by_token(tok))
                    .and_then(|m| m.dhash64);

                let poll_started = Instant::now();
                let (mut meta, mut b64) = self
                    .capture_and_issue_snapshot(&client, &target, max_edge, crop_opt)
                    .await?;
                let reference_hash = baseline_hash_opt.or(meta.dhash64);
                let mut changed: Option<bool> = baseline_hash_opt
                    .zip(meta.dhash64)
                    .map(|(h0, h1)| h0 != h1);
                let mut hamming_distance: Option<u32> = baseline_hash_opt
                    .zip(meta.dhash64)
                    .map(|(h0, h1)| (h0 ^ h1).count_ones());

                if wait_change_ms > 0 && changed != Some(true) {
                    let deadline = tokio::time::Instant::now()
                        + std::time::Duration::from_millis(wait_change_ms);
                    changed = Some(false);
                    hamming_distance = Some(0);
                    while tokio::time::Instant::now() < deadline {
                        tokio::time::sleep(std::time::Duration::from_millis(110)).await;
                        let _ = self.require_not_paused(&client.host_id)?;
                        let (next_meta, next_b64) = self
                            .capture_and_issue_snapshot(&client, &target, max_edge, crop_opt)
                            .await?;
                        meta = next_meta;
                        b64 = next_b64;
                        if let (Some(h0), Some(h1)) = (reference_hash, meta.dhash64) {
                            let dist = (h0 ^ h1).count_ones();
                            hamming_distance = Some(dist);
                            if dist >= 1 {
                                changed = Some(true);
                                break;
                            }
                        }
                    }
                }

                let mut structured = json!({
                    "ok": true,
                    "snapshot_token": meta.token,
                    "epoch": meta.epoch,
                    "width": meta.snapshot_w,
                    "height": meta.snapshot_h,
                    "monitor_width": meta.monitor_w,
                    "monitor_height": meta.monitor_h,
                    "frame_seq": meta.frame_seq,
                    "dhash64_hex": meta.dhash64.map(|d| format!("{d:016x}")),
                    "waited_ms": poll_started.elapsed().as_millis() as u64,
                    "mime_type": "image/png",
                    "image_base64": b64,
                });
                if crop_opt.is_some() {
                    structured["crop_rect"] = json!({
                        "x": meta.crop_x,
                        "y": meta.crop_y,
                        "width": meta.crop_w,
                        "height": meta.crop_h,
                    });
                }
                if let Some(ch) = changed {
                    structured["changed"] = json!(ch);
                }
                if let Some(hd) = hamming_distance {
                    structured["hamming_distance"] = json!(hd);
                }
                Ok((structured, IdemDeliveryState::Acked))
            }
            "kuku_pointer_action" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let triad = self.require_operate_mode(&client.host_id)?;
                check_gui_input_capable(&target)?;
                let token = required_str(args, "snapshot_token")?;
                let x = required_f64(args, "x")?;
                let y = required_f64(args, "y")?;
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("click");
                if !matches!(action, "click" | "double_click" | "drag" | "move" | "down" | "up") {
                    return Err(McpStructuredError::new(
                        "INVALID_ARGUMENT",
                        format!("unsupported pointer action '{action}'"),
                        false,
                        false,
                    ));
                }
                let button_mask: u8 = match args.get("button").and_then(|v| v.as_str()).unwrap_or("left") {
                    "right" => 0x02,
                    "middle" => 0x04,
                    _ => 0x01,
                };
                let snap = self.snapshots.validate(
                    token,
                    &client.host_id,
                    &target.id,
                    triad.epoch,
                    now_epoch_ms(),
                    client.live_stream_frame_age_and_p95_ms(),
                )?;
                let (nx, ny, src_x, src_y) = project_snapshot_coord_to_remote_norm(&snap, x, y)?;
                let drag_dest = if action == "drag" {
                    let tx = required_f64(args, "to_x")?;
                    let ty = required_f64(args, "to_y")?;
                    Some(project_snapshot_coord_to_remote_norm(&snap, tx, ty)?)
                } else {
                    None
                };
                let duration_ms = args
                    .get("duration_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(220)
                    .clamp(60, 3_000);

                let inject_start = Instant::now();
                let ack_baseline_seq = if let Some((to_nx, to_ny, _, _)) = drag_dest {
                    self.dispatch_drag_or_swipe_primitive(
                        &client,
                        &target,
                        button_mask,
                        nx,
                        ny,
                        to_nx,
                        to_ny,
                        duration_ms,
                    )
                    .await?
                } else {
                    dispatch_pointer_or_touch_primitive(&client, &target, action, button_mask, nx, ny).await?
                };
                let (delivery_state, inject_ms) =
                    await_optional_input_ack(&client, ack_baseline_seq, inject_start).await?;

                let mut resp = json!({
                    "ok": true,
                    "confirmation": delivery_state,
                    "screen_changed": "unknown",
                    "mapped_monitor_px": [src_x, src_y],
                });
                if let Some((_, _, dst_src_x, dst_src_y)) = drag_dest {
                    resp["mapped_to_monitor_px"] = json!([dst_src_x, dst_src_y]);
                }
                let settle_ms = self
                    .apply_optional_post_observation(
                        args,
                        &client,
                        &target,
                        Some(&snap),
                        &mut resp,
                    )
                    .await?;
                resp["timing_ms"] = json!({
                    "validate": validate_ms,
                    "ipc": inject_ms,
                    "inject": inject_ms,
                    "settle": settle_ms,
                    "total": t0.elapsed().as_millis() as u64,
                });
                Ok((resp, delivery_state))
            }
            "kuku_scroll" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let triad = self.require_operate_mode(&client.host_id)?;
                check_gui_input_capable(&target)?;
                let token = required_str(args, "snapshot_token")?;
                let x = required_f64(args, "x")?;
                let y = required_f64(args, "y")?;
                let dx = args.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let dy = args.get("dy").and_then(|v| v.as_f64()).unwrap_or(-120.0) as f32;
                let snap = self.snapshots.validate(
                    token,
                    &client.host_id,
                    &target.id,
                    triad.epoch,
                    now_epoch_ms(),
                    client.live_stream_frame_age_and_p95_ms(),
                )?;
                let (nx, ny, _, _) = project_snapshot_coord_to_remote_norm(&snap, x, y)?;
                let prev_ack_seq = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
                let inject_start = Instant::now();
                client
                    .send_input_now(&KrpInputPacket::PointerMouse {
                        relative: false,
                        buttons: 0,
                        x_or_dx: nx,
                        y_or_dy: ny,
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                client
                    .send_input_now(&KrpInputPacket::WheelScroll {
                        line_units: false,
                        dx,
                        dy,
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                let (delivery_state, _) =
                    await_optional_input_ack(&client, prev_ack_seq, inject_start).await?;
                let mut resp = json!({
                    "ok": true,
                    "confirmation": delivery_state,
                    "screen_changed": "unknown",
                });
                let _ = self
                    .apply_optional_post_observation(args, &client, &target, Some(&snap), &mut resp)
                    .await?;
                Ok((resp, delivery_state))
            }
            "kuku_keyboard_type" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_gui_input_capable(&target)?;
                let text = required_str(args, "text")?;
                if text.len() > MAX_MCP_TEXT_INPUT_BYTES {
                    return Err(McpStructuredError::new(
                        "MESSAGE_TOO_LARGE",
                        format!("text input exceeds {} KiB cap", MAX_MCP_TEXT_INPUT_BYTES / 1024),
                        false,
                        false,
                    ));
                }
                let base_snap = args
                    .get("snapshot_token")
                    .and_then(|v| v.as_str())
                    .and_then(|tok| self.snapshots.get_by_token(tok));
                let prev_ack_seq = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
                let inject_start = Instant::now();
                client
                    .send_text_commit(text)
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                let (delivery_state, _) =
                    await_optional_input_ack(&client, prev_ack_seq, inject_start).await?;
                let mut resp = json!({
                    "ok": true,
                    "chars_typed": text.chars().count(),
                    "confirmation": delivery_state,
                });
                let _ = self
                    .apply_optional_post_observation(args, &client, &target, base_snap.as_ref(), &mut resp)
                    .await?;
                Ok((resp, delivery_state))
            }
            "kuku_keyboard_key" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                check_gui_input_capable(&target)?;
                let combo = required_str(args, "key")?;
                let base_snap = args
                    .get("snapshot_token")
                    .and_then(|v| v.as_str())
                    .and_then(|tok| self.snapshots.get_by_token(tok));
                let detail = client
                    .send_key_combo(&target.id, combo)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                let mut resp = json!({
                    "ok": true,
                    "key": combo,
                    "detail": detail,
                    "confirmation": "acked",
                });
                let _ = self
                    .apply_optional_post_observation(args, &client, &target, base_snap.as_ref(), &mut resp)
                    .await?;
                Ok((resp, IdemDeliveryState::Acked))
            }
            "kuku_action_sequence" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let triad = self.require_operate_mode(&client.host_id)?;
                check_gui_input_capable(&target)?;
                let steps = args
                    .get("steps")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| {
                        McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            "steps must be an array of 1..=8 actions",
                            false,
                            false,
                        )
                    })?;
                if steps.is_empty() || steps.len() > 8 {
                    return Err(McpStructuredError::new(
                        "INVALID_ARGUMENT",
                        "kuku_action_sequence requires between 1 and 8 steps",
                        false,
                        false,
                    ));
                }
                let snap_opt = if let Some(tok) = args.get("snapshot_token").and_then(|v| v.as_str()) {
                    Some(self.snapshots.validate(
                        tok,
                        &client.host_id,
                        &target.id,
                        triad.epoch,
                        now_epoch_ms(),
                        client.live_stream_frame_age_and_p95_ms(),
                    )?)
                } else {
                    None
                };
                // Static pre-validation before executing step 0 (`docs/11` §3.2 & §10.2)
                let mut total_text_bytes = 0usize;
                let mut total_wait_ms = 0u64;
                for (idx, step) in steps.iter().enumerate() {
                    let kind = step.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if !matches!(
                        kind,
                        "click" | "double_click" | "drag" | "scroll" | "type" | "key" | "wait"
                    ) {
                        return Err(McpStructuredError::new(
                            "ACTION_SEQUENCE_INVALID",
                            format!("step[{idx}] has unsupported or hold-open kind '{kind}'"),
                            false,
                            false,
                        ));
                    }
                    if matches!(kind, "click" | "double_click" | "drag" | "scroll") {
                        let Some(ref snap) = snap_opt else {
                            return Err(McpStructuredError::new(
                                "SNAPSHOT_REQUIRED",
                                format!("{kind} steps inside kuku_action_sequence require snapshot_token"),
                                false,
                                false,
                            ));
                        };
                        let sx = required_f64(step, "x")?;
                        let sy = required_f64(step, "y")?;
                        let _ = project_snapshot_coord_to_remote_norm(snap, sx, sy)?;
                        if kind == "drag" {
                            let tx = required_f64(step, "to_x")?;
                            let ty = required_f64(step, "to_y")?;
                            let _ = project_snapshot_coord_to_remote_norm(snap, tx, ty)?;
                        }
                    } else if kind == "type" {
                        let txt = step.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        total_text_bytes = total_text_bytes.saturating_add(txt.len());
                        if total_text_bytes > MAX_MCP_TEXT_INPUT_BYTES {
                            return Err(McpStructuredError::new(
                                "MESSAGE_TOO_LARGE",
                                "sequence total text exceeds 16 KiB limit",
                                false,
                                false,
                            ));
                        }
                    } else if kind == "wait" {
                        total_wait_ms = total_wait_ms.saturating_add(
                            step.get("ms").and_then(|v| v.as_u64()).unwrap_or(100),
                        );
                        if total_wait_ms > 8_000 {
                            return Err(McpStructuredError::new(
                                "ACTION_SEQUENCE_INVALID",
                                "sequence total planned wait exceeds 8,000ms limit",
                                false,
                                false,
                            ));
                        }
                    }
                }

                let mut completed_steps = 0usize;
                for step in steps {
                    if self.triad_for(&client.host_id).paused {
                        return Err(McpStructuredError::new(
                            "PAUSED_BY_HUMAN",
                            format!("human paused mid-sequence after {completed_steps} steps"),
                            false,
                            completed_steps > 0,
                        ));
                    }
                    let kind = step.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    match kind {
                        "click" | "double_click" => {
                            let snap = snap_opt.as_ref().ok_or_else(|| {
                                McpStructuredError::new(
                                    "SNAPSHOT_TOKEN_REQUIRED",
                                    "coordinate step requires snapshot_token",
                                    false,
                                    completed_steps > 0,
                                )
                            })?;
                            let (nx, ny, _, _) = project_snapshot_coord_to_remote_norm(
                                snap,
                                step["x"].as_f64().unwrap_or(0.0),
                                step["y"].as_f64().unwrap_or(0.0),
                            )?;
                            let _ = dispatch_pointer_or_touch_primitive(&client, &target, kind, 0x01, nx, ny)
                                .await
                                .map_err(|mut e| {
                                    e.dirty = completed_steps > 0 || e.dirty;
                                    e
                                })?;
                        }
                        "drag" => {
                            let snap = snap_opt.as_ref().ok_or_else(|| {
                                McpStructuredError::new(
                                    "SNAPSHOT_TOKEN_REQUIRED",
                                    "drag step requires snapshot_token",
                                    false,
                                    completed_steps > 0,
                                )
                            })?;
                            let (nx, ny, _, _) = project_snapshot_coord_to_remote_norm(
                                snap,
                                step["x"].as_f64().unwrap_or(0.0),
                                step["y"].as_f64().unwrap_or(0.0),
                            )?;
                            let (to_nx, to_ny, _, _) = project_snapshot_coord_to_remote_norm(
                                snap,
                                step["to_x"].as_f64().unwrap_or(0.0),
                                step["to_y"].as_f64().unwrap_or(0.0),
                            )?;
                            let dur = step
                                .get("ms")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(200)
                                .clamp(60, 2_000);
                            let _ = self
                                .dispatch_drag_or_swipe_primitive(
                                    &client, &target, 0x01, nx, ny, to_nx, to_ny, dur,
                                )
                                .await
                                .map_err(|mut e| {
                                    e.dirty = completed_steps > 0 || e.dirty;
                                    e
                                })?;
                        }
                        "scroll" => {
                            let snap = snap_opt.as_ref().ok_or_else(|| {
                                McpStructuredError::new(
                                    "SNAPSHOT_TOKEN_REQUIRED",
                                    "scroll step requires snapshot_token",
                                    false,
                                    completed_steps > 0,
                                )
                            })?;
                            let (nx, ny, _, _) = project_snapshot_coord_to_remote_norm(
                                snap,
                                step["x"].as_f64().unwrap_or(0.0),
                                step["y"].as_f64().unwrap_or(0.0),
                            )?;
                            let dx = step.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                            let dy = step.get("dy").and_then(|v| v.as_f64()).unwrap_or(-120.0) as f32;
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 0,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, completed_steps > 0))?;
                            client
                                .send_input_now(&KrpInputPacket::WheelScroll {
                                    line_units: false,
                                    dx,
                                    dy,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                        "type" => {
                            let txt = step.get("text").and_then(|v| v.as_str()).unwrap_or("");
                            client.send_text_commit(txt).map_err(|e| {
                                McpStructuredError::from_backend_err(&e, true)
                            })?;
                        }
                        "key" => {
                            let k = step.get("key").and_then(|v| v.as_str()).unwrap_or("");
                            client
                                .send_key_combo(&target.id, k)
                                .await
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                        "wait" => {
                            let ms = step
                                .get("ms")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(100)
                                .min(3_000);
                            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                        }
                        _ => {}
                    }
                    completed_steps += 1;
                }
                let mut resp = json!({
                    "ok": true,
                    "completed_steps": completed_steps,
                    "screen_changed": "unknown",
                });
                let _ = self
                    .apply_optional_post_observation(
                        args,
                        &client,
                        &target,
                        snap_opt.as_ref(),
                        &mut resp,
                    )
                    .await?;
                Ok((resp, IdemDeliveryState::Delivered))
            }
            "kuku_clipboard_get" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if !target.capabilities.transfer.clipboard_sync {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target does not support system clipboard sync",
                        false,
                        false,
                    ));
                }
                let text = client
                    .get_clipboard(&target.id)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                let truncated = text.len() > MAX_MCP_CLIPBOARD_READ_BYTES;
                let safe_text = if truncated {
                    let mut end = MAX_MCP_CLIPBOARD_READ_BYTES;
                    while !text.is_char_boundary(end) && end > 0 {
                        end -= 1;
                    }
                    text[..end].to_owned()
                } else {
                    text
                };
                Ok((
                    json!({ "ok": true, "text": safe_text, "truncated": truncated }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_clipboard_set" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                if !target.capabilities.transfer.clipboard_sync {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target does not support system clipboard sync",
                        false,
                        false,
                    ));
                }
                let text = required_str(args, "text")?;
                if text.len() > MAX_MCP_CLIPBOARD_WRITE_BYTES {
                    return Err(McpStructuredError::new(
                        "MESSAGE_TOO_LARGE",
                        format!(
                            "clipboard write exceeds {} KiB limit",
                            MAX_MCP_CLIPBOARD_WRITE_BYTES / 1024
                        ),
                        false,
                        false,
                    ));
                }
                client
                    .set_clipboard(&target.id, text)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                Ok((
                    json!({ "ok": true, "chars": text.chars().count() }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_ui_tree" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer
                    || target.resolution.0 == 0
                {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server has no GUI semantic tree; use kuku_exec_command or kuku_term_*",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "screen_capture")?;
                let supports_a11y = target
                    .capabilities
                    .mcp
                    .as_ref()
                    .map(|m| m.supports_a11y_tree)
                    .unwrap_or(false);
                if !supports_a11y {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target does not expose semantic accessibility tree (supports_a11y_tree=false); use kuku_screen_capture or terminal tools",
                        false,
                        false,
                    ));
                }
                let max_depth = args
                    .get("max_depth")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(8)
                    .clamp(1, 12) as u8;
                let max_nodes = args
                    .get("max_nodes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(128)
                    .clamp(8, 256) as u16;
                let clickable_only = args
                    .get("clickable_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let query_opt = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());

                let (root_window, mon_w, mon_h, raw_nodes, truncated) = client
                    .inspect_ui_tree(&target.id, max_depth, max_nodes, clickable_only, true)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;

                let safe_mon_w = mon_w.max(target.resolution.0).max(1);
                let safe_mon_h = mon_h.max(target.resolution.1).max(1);
                let triad = self.triad_for(&client.host_id);
                let seq = self.next_snap_seq.fetch_add(1, Ordering::Relaxed);
                let token = format!(
                    "snap_{}_{}",
                    seq,
                    &uuid::Uuid::new_v4().simple().to_string()[..12]
                );
                let meta = SnapshotMeta {
                    token: token.clone(),
                    host_id: client.host_id.clone(),
                    target_id: target.id.clone(),
                    epoch: triad.epoch,
                    snapshot_w: safe_mon_w,
                    snapshot_h: safe_mon_h,
                    crop_x: 0,
                    crop_y: 0,
                    crop_w: safe_mon_w,
                    crop_h: safe_mon_h,
                    monitor_w: safe_mon_w,
                    monitor_h: safe_mon_h,
                    frame_seq: client.frames.latest_seq().unwrap_or(1),
                    refresh_hz: target.refresh_rate.max(30),
                    dhash64: None,
                    captured_at_ms: now_epoch_ms(),
                };
                self.snapshots.insert(meta);

                let mut enriched_nodes = Vec::with_capacity(raw_nodes.len());
                for n in raw_nodes {
                    if let Some(ref q) = query_opt {
                        let hit = n.title.to_ascii_lowercase().contains(q)
                            || n.value.to_ascii_lowercase().contains(q)
                            || n.role.to_ascii_lowercase().contains(q);
                        if !hit {
                            continue;
                        }
                    }
                    let [bx, by, bw, bh] = n.bounds;
                    let cx = (i64::from(bx) + i64::from(bw.max(0)) / 2)
                        .clamp(0, safe_mon_w.saturating_sub(1) as i64) as u32;
                    let cy = (i64::from(by) + i64::from(bh.max(0)) / 2)
                        .clamp(0, safe_mon_h.saturating_sub(1) as i64) as u32;
                    enriched_nodes.push(json!({
                        "id": n.id,
                        "role": n.role,
                        "title": n.title,
                        "value": n.value,
                        "bounds": n.bounds,
                        "center": [cx, cy],
                        "enabled": n.enabled,
                        "focused": n.focused,
                        "clickable": n.clickable,
                        "depth": n.depth,
                    }));
                }

                Ok((
                    json!({
                        "ok": true,
                        "snapshot_token": token,
                        "epoch": triad.epoch,
                        "root_window": root_window,
                        "monitor_width": safe_mon_w,
                        "monitor_height": safe_mon_h,
                        "count": enriched_nodes.len(),
                        "truncated": truncated,
                        "nodes": enriched_nodes,
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_capture_displays" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer
                    || target.resolution.0 == 0
                {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server has no graphical displays; use kuku_exec_command or kuku_term_*",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "screen_capture")?;
                let max_edge = args
                    .get("max_edge")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1280)
                    .clamp(320, 2560) as u32;
                let modes = client.list_display_modes(&target.id).await.ok();
                let (meta, b64) = self
                    .capture_and_issue_snapshot(&client, &target, max_edge, None)
                    .await?;
                let displays: Vec<Value> = client
                    .cached_targets()
                    .into_iter()
                    .map(|t| {
                        json!({
                            "target_id": t.id,
                            "name": t.name,
                            "resolution": t.resolution,
                            "refresh_rate": t.refresh_rate,
                            "node_kind": t.capabilities.node_kind,
                        })
                    })
                    .collect();
                Ok((
                    json!({
                        "ok": true,
                        "snapshot_token": meta.token,
                        "epoch": meta.epoch,
                        "width": meta.snapshot_w,
                        "height": meta.snapshot_h,
                        "monitor_width": meta.monitor_w,
                        "monitor_height": meta.monitor_h,
                        "displays": displays,
                        "display_modes": modes,
                        "png_base64": b64,
                    }),
                    IdemDeliveryState::Acked,
                ))
            }
            "kuku_wait_ui" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer
                    || target.resolution.0 == 0
                {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server has no GUI semantic tree",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "screen_capture")?;
                let supports_a11y = target
                    .capabilities
                    .mcp
                    .as_ref()
                    .map(|m| m.supports_a11y_tree)
                    .unwrap_or(false);
                if !supports_a11y {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target does not expose semantic accessibility tree (supports_a11y_tree=false)",
                        false,
                        false,
                    ));
                }
                let sel_text = args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let sel_res = args
                    .get("resource_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let sel_desc = args
                    .get("content_desc")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                if sel_text.is_none() && sel_res.is_none() && sel_desc.is_none() {
                    return Err(McpStructuredError::new(
                        "INVALID_ARGUMENT",
                        "kuku_wait_ui requires at least one selector: 'text', 'resource_id', or 'content_desc'",
                        false,
                        false,
                    ));
                }
                let wait_absent = args
                    .get("state")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("absent"));
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5_000)
                    .clamp(200, 30_000);
                let poll_ms = args
                    .get("poll_interval_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(250)
                    .clamp(100, 2_000);
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                loop {
                    let _ = self.require_not_paused(&client.host_id)?;
                    let (root_window, mon_w, mon_h, raw_nodes, _truncated) = client
                        .inspect_ui_tree(&target.id, 8, 192, false, true)
                        .await
                        .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                    let safe_mon_w = mon_w.max(target.resolution.0).max(1);
                    let safe_mon_h = mon_h.max(target.resolution.1).max(1);
                    let matched = raw_nodes.iter().find(|n| {
                        let t_ok = sel_text.as_ref().is_none_or(|q| {
                            n.title.to_ascii_lowercase().contains(q)
                                || n.value.to_ascii_lowercase().contains(q)
                        });
                        let r_ok = sel_res
                            .as_ref()
                            .is_none_or(|q| n.id.to_ascii_lowercase().contains(q));
                        let d_ok = sel_desc.as_ref().is_none_or(|q| {
                            n.title.to_ascii_lowercase().contains(q)
                                || n.role.to_ascii_lowercase().contains(q)
                                || n.value.to_ascii_lowercase().contains(q)
                        });
                        t_ok && r_ok && d_ok
                    });
                    if wait_absent && matched.is_none() {
                        return Ok((
                            json!({
                                "ok": true,
                                "state": "absent",
                                "root_window": root_window,
                                "elapsed_ms": t0.elapsed().as_millis() as u64,
                            }),
                            IdemDeliveryState::Acked,
                        ));
                    }
                    if !wait_absent
                        && let Some(n) = matched
                    {
                        let triad = self.triad_for(&client.host_id);
                        let seq = self.next_snap_seq.fetch_add(1, Ordering::Relaxed);
                        let token = format!(
                            "snap_{}_{}",
                            seq,
                            &uuid::Uuid::new_v4().simple().to_string()[..12]
                        );
                        self.snapshots.insert(SnapshotMeta {
                            token: token.clone(),
                            host_id: client.host_id.clone(),
                            target_id: target.id.clone(),
                            epoch: triad.epoch,
                            snapshot_w: safe_mon_w,
                            snapshot_h: safe_mon_h,
                            crop_x: 0,
                            crop_y: 0,
                            crop_w: safe_mon_w,
                            crop_h: safe_mon_h,
                            monitor_w: safe_mon_w,
                            monitor_h: safe_mon_h,
                            frame_seq: client.frames.latest_seq().unwrap_or(1),
                            refresh_hz: target.refresh_rate.max(30),
                            dhash64: None,
                            captured_at_ms: now_epoch_ms(),
                        });
                        let [bx, by, bw, bh] = n.bounds;
                        let cx = (i64::from(bx) + i64::from(bw.max(0)) / 2)
                            .clamp(0, safe_mon_w.saturating_sub(1) as i64) as u32;
                        let cy = (i64::from(by) + i64::from(bh.max(0)) / 2)
                            .clamp(0, safe_mon_h.saturating_sub(1) as i64) as u32;
                        return Ok((
                            json!({
                                "ok": true,
                                "state": "present",
                                "snapshot_token": token,
                                "epoch": triad.epoch,
                                "root_window": root_window,
                                "elapsed_ms": t0.elapsed().as_millis() as u64,
                                "node": {
                                    "id": n.id,
                                    "role": n.role,
                                    "title": n.title,
                                    "value": n.value,
                                    "bounds": n.bounds,
                                    "center": [cx, cy],
                                    "clickable": n.clickable,
                                }
                            }),
                            IdemDeliveryState::Acked,
                        ));
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(McpStructuredError::new(
                            "TIMEOUT",
                            format!("kuku_wait_ui timed out after {timeout_ms}ms"),
                            true,
                            false,
                        ));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(poll_ms)).await;
                }
            }
            "kuku_semantic_act" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let triad = self.require_operate_mode(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer
                    || target.resolution.0 == 0
                {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server has no GUI semantic tree",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "gui_input")?;
                let supports_a11y = target
                    .capabilities
                    .mcp
                    .as_ref()
                    .map(|m| m.supports_a11y_tree)
                    .unwrap_or(false);
                if !supports_a11y {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "target does not expose semantic accessibility tree (supports_a11y_tree=false)",
                        false,
                        false,
                    ));
                }
                if let Some(snap_tok) = args
                    .get("snapshot_token")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let _ = self.snapshots.validate(
                        snap_tok,
                        &client.host_id,
                        &target.id,
                        triad.epoch,
                        now_epoch_ms(),
                        None,
                    )?;
                }
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tap")
                    .trim()
                    .to_ascii_lowercase();
                let sel_text = args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let sel_res = args
                    .get("resource_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let sel_desc = args
                    .get("content_desc")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                if sel_text.is_none() && sel_res.is_none() && sel_desc.is_none() {
                    return Err(McpStructuredError::new(
                        "INVALID_ARGUMENT",
                        "kuku_semantic_act requires at least one selector: 'text', 'resource_id', or 'content_desc'",
                        false,
                        false,
                    ));
                }
                let (_, mon_w, mon_h, raw_nodes, _) = client
                    .inspect_ui_tree(&target.id, 8, 192, false, true)
                    .await
                    .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                let safe_mon_w = mon_w.max(target.resolution.0).max(1);
                let safe_mon_h = mon_h.max(target.resolution.1).max(1);
                let found = raw_nodes
                    .into_iter()
                    .find(|n| {
                        let t_ok = sel_text.as_ref().is_none_or(|q| {
                            n.title.to_ascii_lowercase().contains(q)
                                || n.value.to_ascii_lowercase().contains(q)
                        });
                        let r_ok = sel_res
                            .as_ref()
                            .is_none_or(|q| n.id.to_ascii_lowercase().contains(q));
                        let d_ok = sel_desc.as_ref().is_none_or(|q| {
                            n.title.to_ascii_lowercase().contains(q)
                                || n.role.to_ascii_lowercase().contains(q)
                                || n.value.to_ascii_lowercase().contains(q)
                        });
                        t_ok && r_ok && d_ok
                    })
                    .ok_or_else(|| {
                        McpStructuredError::new(
                            "UI_NODE_NOT_FOUND",
                            "no UI node matched the provided selector",
                            true,
                            false,
                        )
                    })?;
                let [bx, by, bw, bh] = found.bounds;
                let cx = (i64::from(bx) + i64::from(bw.max(0)) / 2)
                    .clamp(0, safe_mon_w.saturating_sub(1) as i64) as u32;
                let cy = (i64::from(by) + i64::from(bh.max(0)) / 2)
                    .clamp(0, safe_mon_h.saturating_sub(1) as i64) as u32;
                let nx = ((cx as f64 / safe_mon_w as f64) * 65535.0).round() as i32;
                let ny = ((cy as f64 / safe_mon_h as f64) * 65535.0).round() as i32;
                let is_touch = matches!(
                    target.capabilities.node_kind,
                    RemoteNodeKind::AndroidDevice | RemoteNodeKind::KukuVmInstance | RemoteNodeKind::HarmonyOsMobile
                );

                match action.as_str() {
                    "tap" | "click" => {
                        if is_touch {
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: 1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 512,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(35)).await;
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: -1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 0,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 1,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 0,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                    }
                    "long_press" => {
                        let hold_ms = args
                            .get("duration_ms")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(650)
                            .clamp(250, 3_000);
                        if is_touch {
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: 1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 512,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(hold_ms)).await;
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: -1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 0,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 1,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(hold_ms)).await;
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 0,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                    }
                    "type" => {
                        let input_text = required_str(args, "input_text")?;
                        if input_text.len() > MAX_MCP_TEXT_INPUT_BYTES {
                            return Err(McpStructuredError::new(
                                "MESSAGE_TOO_LARGE",
                                "input_text exceeds maximum allowed length",
                                false,
                                false,
                            ));
                        }
                        if is_touch {
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: 1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 512,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                            client
                                .send_input_now(&KrpInputPacket::Multitouch {
                                    normalized: true,
                                    slots: vec![TouchSlotCommand {
                                        slot: 0,
                                        tracking_id: -1,
                                        x: nx.max(0) as u32,
                                        y: ny.max(0) as u32,
                                        pressure: 0,
                                    }],
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 1,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                            client
                                .send_input_now(&KrpInputPacket::PointerMouse {
                                    relative: false,
                                    buttons: 0,
                                    x_or_dx: nx,
                                    y_or_dy: ny,
                                })
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                        client
                            .send_text_commit(input_text)
                            .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                    }
                    other => {
                        return Err(McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            format!("unsupported semantic action '{other}'; expected tap|click|long_press|type"),
                            false,
                            false,
                        ));
                    }
                }
                Ok((
                    json!({
                        "ok": true,
                        "action": action,
                        "node_id": found.id,
                        "node_title": found.title,
                        "center": [cx, cy],
                    }),
                    IdemDeliveryState::Delivered,
                ))
            }
            "kuku_release_inputs" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_not_paused(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server has no GUI input device to release",
                        false,
                        false,
                    ));
                }
                client.release_held_inputs_now();
                Ok((
                    json!({ "ok": true, "released": true, "host_id": client.host_id }),
                    IdemDeliveryState::Delivered,
                ))
            }
            "kuku_system_act" => {
                let (client, target) = self.resolve_client_and_target(args)?;
                let _ = self.require_operate_mode(&client.host_id)?;
                if target.capabilities.node_kind == RemoteNodeKind::LinuxServer {
                    return Err(McpStructuredError::new(
                        "CAPABILITY_UNSUPPORTED",
                        "headless server does not support GUI system navigation actions",
                        false,
                        false,
                    ));
                }
                check_target_mcp_scope(&target, "gui_input")?;
                let action = required_str(args, "action")?.trim().to_ascii_lowercase();
                let is_mobile_target = matches!(
                    target.capabilities.node_kind,
                    RemoteNodeKind::AndroidDevice | RemoteNodeKind::KukuVmInstance | RemoteNodeKind::HarmonyOsMobile
                );
                match action.as_str() {
                    "home" => {
                        if is_mobile_target {
                            client
                                .send_nav_action(kuku_proto::NavActionCode::Home)
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            let _ = client
                                .send_key_combo(&target.id, "show_desktop")
                                .await
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                    }
                    "back" => {
                        if is_mobile_target {
                            client
                                .send_nav_action(kuku_proto::NavActionCode::Back)
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            let _ = client
                                .send_key_combo(&target.id, "escape")
                                .await
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                    }
                    "recents" => {
                        if is_mobile_target {
                            client
                                .send_nav_action(kuku_proto::NavActionCode::Recents)
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        } else {
                            let _ = client
                                .send_key_combo(&target.id, "task_view")
                                .await
                                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                        }
                    }
                    "lock_screen" | "ctrl_alt_del" => {
                        let _ = client
                            .send_key_combo(&target.id, &action)
                            .await
                            .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                    }
                    other => {
                        return Err(McpStructuredError::new(
                            "INVALID_ARGUMENT",
                            format!(
                                "unsupported system action '{other}'; expected home|back|recents|lock_screen|ctrl_alt_del"
                            ),
                            false,
                            false,
                        ));
                    }
                }
                Ok((
                    json!({ "ok": true, "action": action, "host_id": client.host_id }),
                    IdemDeliveryState::Delivered,
                ))
            }
            unknown => Err(McpStructuredError::new(
                "UNKNOWN_TOOL",
                format!("unknown MCP tool '{unknown}'"),
                false,
                false,
            )),
        }
    }

    async fn ensure_mcp_term_attached(
        &self,
        client: &Arc<KrpRemoteClient>,
        target_id: &str,
        term_id: &str,
    ) -> Result<u16, McpStructuredError> {
        if let Ok(map) = self.attached_terms.lock()
            && let Some(existing) = map.get(&(client.host_id.clone(), term_id.to_owned())) {
                return Ok(existing.term_num);
            }
        // Pass `cols = 0, rows = 0` so MCP co-attaching preserves the human GUI's PTY geometry!
        let (summary, term_num, _, initial) = client
            .attach_terminal(target_id, term_id, 0, 0, None)
            .await
            .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
        if let Ok(mut map) = self.attached_terms.lock() {
            let mut vt = VtScreenBuffer::new(summary.cols.max(20), summary.rows.max(6));
            if !initial.is_empty() {
                vt.feed(&initial);
            }
            map.insert(
                (client.host_id.clone(), term_id.to_owned()),
                AttachedMcpTerm {
                    term_num,
                    read_cursor_chars: 0,
                    raw_accum: initial,
                    vt,
                },
            );
        }
        Ok(term_num)
    }

    async fn capture_and_issue_snapshot(
        &self,
        client: &Arc<KrpRemoteClient>,
        target: &RemoteTargetSummary,
        max_edge: u32,
        crop_opt: Option<kuku_proto::CropRect>,
    ) -> Result<(SnapshotMeta, String), McpStructuredError> {
        let (snap_w, snap_h, b64, mon_w, mon_h, frame_seq, dhash64) = match client
            .capture_snapshot_png_ex(&target.id, max_edge, crop_opt, true)
            .await
        {
            Ok(cap) => (
                cap.width,
                cap.height,
                cap.png_base64,
                cap.source_width.max(1),
                cap.source_height.max(1),
                if cap.frame_seq > 0 {
                    cap.frame_seq
                } else {
                    client.frames.latest_seq().unwrap_or(1)
                },
                cap.dhash64,
            ),
            Err(rpc_err)
                if rpc_err.contains("MCP_SCOPE_DENIED")
                    || rpc_err.contains("COORD_OUT_OF_BOUNDS")
                    || rpc_err.contains("INVALID_ARGUMENT") =>
            {
                return Err(McpStructuredError::from_backend_err(&rpc_err, false));
            }
            Err(_) => {
                if client.frames.latest().is_none() {
                    let _ = client.subscribe_stream(&target.id, 15).await;
                    let deadline =
                        tokio::time::Instant::now() + std::time::Duration::from_millis(600);
                    while client.frames.latest().is_none()
                        && tokio::time::Instant::now() < deadline
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    let _ = client.unsubscribe_stream().await;
                }
                let frame = client.frames.latest().ok_or_else(|| {
                    McpStructuredError::new(
                        "CAPTURE_UNAVAILABLE",
                        "no frame currently available from remote display",
                        true,
                        false,
                    )
                })?;
                let (roi_w, roi_h, cropped_owned) = if let Some(rect) = crop_opt {
                    let (cw, ch, cvec) =
                        crate::server::crop_rgba_subrect(&frame.rgba, frame.width, frame.height, rect)
                            .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
                    (cw, ch, Some(cvec))
                } else {
                    (frame.width, frame.height, None)
                };
                let roi_slice = cropped_owned.as_deref().unwrap_or(&frame.rgba);
                let dhash = crate::server::compute_rgba_dhash64(roi_slice, roi_w, roi_h);
                let mut cur_edge = max_edge;
                let (mut sw, mut sh, mut png_bytes) =
                    encode_downscaled_rgba_png(roi_slice, roi_w, roi_h, cur_edge)?;
                while png_bytes.len() > 2 * 1024 * 1024 && cur_edge > 320 {
                    cur_edge = ((cur_edge as u64 * 3) / 4).max(320) as u32;
                    let (nw, nh, next_png) =
                        encode_downscaled_rgba_png(roi_slice, roi_w, roi_h, cur_edge)?;
                    sw = nw;
                    sh = nh;
                    png_bytes = next_png;
                }
                (
                    sw,
                    sh,
                    base64_encode(&png_bytes),
                    frame.width,
                    frame.height,
                    frame.seq,
                    Some(dhash),
                )
            }
        };

        if let Ok(mut fb_geom) = self.last_framebuffer_geometry.lock() {
            let key = (client.host_id.clone(), target.id.clone());
            if let Some(&prev) = fb_geom.get(&key) {
                if prev != (mon_w, mon_h) {
                    fb_geom.insert(key, (mon_w, mon_h));
                    self.ui_bump_epoch(&client.host_id);
                }
            } else {
                fb_geom.insert(key, (mon_w, mon_h));
            }
        }

        let triad = self.triad_for(&client.host_id);
        let (crop_x, crop_y, crop_w, crop_h) = if let Some(rect) = crop_opt {
            let cx = rect.x.min(mon_w.saturating_sub(1));
            let cy = rect.y.min(mon_h.saturating_sub(1));
            let cw = rect.width.min(mon_w - cx).max(1);
            let ch = rect.height.min(mon_h - cy).max(1);
            (cx, cy, cw, ch)
        } else {
            (0, 0, mon_w, mon_h)
        };

        let seq = self.next_snap_seq.fetch_add(1, Ordering::Relaxed);
        let token = format!(
            "snap_{}_{}",
            seq,
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let meta = SnapshotMeta {
            token,
            host_id: client.host_id.clone(),
            target_id: target.id.clone(),
            epoch: triad.epoch,
            snapshot_w: snap_w,
            snapshot_h: snap_h,
            crop_x,
            crop_y,
            crop_w,
            crop_h,
            monitor_w: mon_w,
            monitor_h: mon_h,
            frame_seq,
            refresh_hz: target.refresh_rate.max(30),
            dhash64,
            captured_at_ms: now_epoch_ms(),
        };
        self.snapshots.insert(meta.clone());
        Ok((meta, b64))
    }

    async fn apply_optional_post_observation(
        &self,
        args: &Value,
        client: &Arc<KrpRemoteClient>,
        target: &RemoteTargetSummary,
        base_snap: Option<&SnapshotMeta>,
        resp: &mut Value,
    ) -> Result<u64, McpStructuredError> {
        let observe_opt = args.get("observe_after_ms").and_then(|v| v.as_u64());
        let return_snapshot = args
            .get("return_snapshot")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if observe_opt.is_none() && !return_snapshot {
            return Ok(0);
        }
        let settle_ms = observe_opt.unwrap_or(160).min(3_000);
        if settle_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(settle_ms)).await;
        }
        let _ = self.require_not_paused(&client.host_id)?;
        let max_edge = args
            .get("max_edge")
            .and_then(|v| v.as_u64())
            .unwrap_or_else(|| {
                base_snap
                    .map(|s| u64::from(s.snapshot_w.max(s.snapshot_h).clamp(320, 2560)))
                    .unwrap_or(1280)
            })
            .clamp(320, 2560) as u32;
        let crop_opt = base_snap.and_then(|s| {
            if s.crop_x > 0 || s.crop_y > 0 || s.crop_w < s.monitor_w || s.crop_h < s.monitor_h {
                Some(kuku_proto::CropRect {
                    x: s.crop_x,
                    y: s.crop_y,
                    width: s.crop_w,
                    height: s.crop_h,
                })
            } else {
                None
            }
        });

        let (next_meta, next_b64) = self
            .capture_and_issue_snapshot(client, target, max_edge, crop_opt)
            .await?;
        resp["next_snapshot_token"] = json!(next_meta.token);
        resp["snapshot_width"] = json!(next_meta.snapshot_w);
        resp["snapshot_height"] = json!(next_meta.snapshot_h);
        if let (Some(h0), Some(h1)) = (base_snap.and_then(|s| s.dhash64), next_meta.dhash64) {
            let dist = (h0 ^ h1).count_ones();
            resp["screen_changed"] = json!(if dist >= 1 { "changed" } else { "unchanged" });
            resp["hamming_distance"] = json!(dist);
        } else if return_snapshot {
            resp["screen_changed"] = json!("captured");
        }
        if return_snapshot {
            resp["mime_type"] = json!("image/png");
            resp["image_base64"] = json!(next_b64);
        }
        Ok(settle_ms)
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_drag_or_swipe_primitive(
        &self,
        client: &Arc<KrpRemoteClient>,
        target: &RemoteTargetSummary,
        button_mask: u8,
        nx: i32,
        ny: i32,
        to_nx: i32,
        to_ny: i32,
        duration_ms: u64,
    ) -> Result<u64, McpStructuredError> {
        let steps = (duration_ms / 18).clamp(6, 28) as usize;
        let step_sleep = std::time::Duration::from_millis((duration_ms / steps as u64).max(5));
        let use_touch = target.capabilities.input.multitouch_slots > 0
            && !target.capabilities.input.relative_mouse
            && target.capabilities.desktop.is_none();

        if use_touch {
            let ux0 = nx.max(0) as u32;
            let uy0 = ny.max(0) as u32;
            client
                .send_input_now(&KrpInputPacket::Multitouch {
                    normalized: true,
                    slots: vec![TouchSlotCommand {
                        slot: 0,
                        tracking_id: 102,
                        x: ux0,
                        y: uy0,
                        pressure: 1000,
                    }],
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            for i in 1..=steps {
                tokio::time::sleep(step_sleep).await;
                if self.triad_for(&client.host_id).paused {
                    client.release_held_inputs_now();
                    return Err(McpStructuredError::new(
                        "PAUSED_BY_HUMAN",
                        "human took over mid-drag; pointer immediately released",
                        false,
                        true,
                    ));
                }
                let t = (i as f64) / (steps as f64);
                let cx = ((nx as f64) + ((to_nx - nx) as f64) * t).round().clamp(0.0, 65_535.0) as u32;
                let cy = ((ny as f64) + ((to_ny - ny) as f64) * t).round().clamp(0.0, 65_535.0) as u32;
                client
                    .send_input_now(&KrpInputPacket::Multitouch {
                        normalized: true,
                        slots: vec![TouchSlotCommand {
                            slot: 0,
                            tracking_id: 102,
                            x: cx,
                            y: cy,
                            pressure: 1000,
                        }],
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            }
            let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
            client
                .send_input_now(&KrpInputPacket::Multitouch {
                    normalized: true,
                    slots: vec![TouchSlotCommand {
                        slot: 0,
                        tracking_id: -1,
                        x: to_nx.max(0) as u32,
                        y: to_ny.max(0) as u32,
                        pressure: 0,
                    }],
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            return Ok(pre_ack);
        }

        // Desktop mouse drag: move -> button down -> interpolated drag moves -> button up
        client
            .send_input_now(&KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0,
                x_or_dx: nx,
                y_or_dy: ny,
            })
            .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;
        client
            .send_input_now(&KrpInputPacket::PointerMouse {
                relative: false,
                buttons: button_mask,
                x_or_dx: nx,
                y_or_dy: ny,
            })
            .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
        for i in 1..=steps {
            tokio::time::sleep(step_sleep).await;
            if self.triad_for(&client.host_id).paused {
                client.release_held_inputs_now();
                return Err(McpStructuredError::new(
                    "PAUSED_BY_HUMAN",
                    "human took over mid-drag; mouse button immediately released",
                    false,
                    true,
                ));
            }
            let t = (i as f64) / (steps as f64);
            let cx = ((nx as f64) + ((to_nx - nx) as f64) * t).round().clamp(0.0, 65_535.0) as i32;
            let cy = ((ny as f64) + ((to_ny - ny) as f64) * t).round().clamp(0.0, 65_535.0) as i32;
            client
                .send_input_now(&KrpInputPacket::PointerMouse {
                    relative: false,
                    buttons: button_mask,
                    x_or_dx: cx,
                    y_or_dy: cy,
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
        }
        let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
        client
            .send_input_now(&KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0,
                x_or_dx: to_nx,
                y_or_dy: to_ny,
            })
            .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
        Ok(pre_ack)
    }
}

fn wrap_ok_tool_result(payload: Value) -> Value {
    if let (Some("image/png"), Some(b64)) = (
        payload.get("mime_type").and_then(|v| v.as_str()),
        payload.get("image_base64").and_then(|v| v.as_str()),
    ) {
        let mut meta_only = payload.clone();
        if let Some(obj) = meta_only.as_object_mut() {
            obj.remove("image_base64");
        }
        return json!({
            "isError": false,
            "content": [
                {
                    "type": "text",
                    "text": serde_json::to_string_pretty(&meta_only).unwrap_or_default(),
                },
                {
                    "type": "image",
                    "data": b64,
                    "mimeType": "image/png",
                }
            ],
            "structuredContent": meta_only,
        });
    }
    json!({
        "isError": false,
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_default(),
        }],
        "structuredContent": payload,
    })
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, McpStructuredError> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            McpStructuredError::new(
                "INVALID_ARGUMENT",
                format!("missing or empty required string argument '{key}'"),
                false,
                false,
            )
        })
}

fn required_f64(args: &Value, key: &str) -> Result<f64, McpStructuredError> {
    args.get(key)
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .ok_or_else(|| {
            McpStructuredError::new(
                "INVALID_ARGUMENT",
                format!("missing or non-finite numeric argument '{key}'"),
                false,
                false,
            )
        })
}

fn parse_optional_crop_rect(args: &Value) -> Result<Option<kuku_proto::CropRect>, McpStructuredError> {
    let Some(rect_val) = args.get("rect") else {
        return Ok(None);
    };
    if rect_val.is_null() {
        return Ok(None);
    }
    let obj = rect_val.as_object().ok_or_else(|| {
        McpStructuredError::new(
            "INVALID_ARGUMENT",
            "rect must be an object { x, y, width, height } in monitor pixels",
            false,
            false,
        )
    })?;
    let x = obj.get("x").and_then(|v| v.as_u64()).ok_or_else(|| {
        McpStructuredError::new("INVALID_ARGUMENT", "rect.x must be a non-negative integer", false, false)
    })? as u32;
    let y = obj.get("y").and_then(|v| v.as_u64()).ok_or_else(|| {
        McpStructuredError::new("INVALID_ARGUMENT", "rect.y must be a non-negative integer", false, false)
    })? as u32;
    let width = obj
        .get("width")
        .or_else(|| obj.get("w"))
        .and_then(|v| v.as_u64())
        .filter(|&w| w > 0)
        .ok_or_else(|| {
            McpStructuredError::new("INVALID_ARGUMENT", "rect.width must be > 0", false, false)
        })? as u32;
    let height = obj
        .get("height")
        .or_else(|| obj.get("h"))
        .and_then(|v| v.as_u64())
        .filter(|&h| h > 0)
        .ok_or_else(|| {
            McpStructuredError::new("INVALID_ARGUMENT", "rect.height must be > 0", false, false)
        })? as u32;
    Ok(Some(kuku_proto::CropRect {
        x,
        y,
        width,
        height,
    }))
}

fn check_target_mcp_scope(
    target: &RemoteTargetSummary,
    scope: &str,
) -> Result<(), McpStructuredError> {
    let Some(ref mcp) = target.capabilities.mcp else {
        return Ok(());
    };
    if !mcp.mcp_allowed {
        return Err(McpStructuredError::new(
            "MCP_SCOPE_DENIED",
            "controlled host has not enabled AI MCP control in Security Center",
            false,
            false,
        ));
    }
    let ok = match scope {
        "terminal_exec" => mcp.allow_terminal_exec,
        "file_read" => mcp.allow_file_read,
        "file_write" => mcp.allow_file_write,
        "screen_capture" => mcp.allow_screen_capture,
        "gui_input" => mcp.allow_gui_input,
        _ => true,
    };
    if !ok {
        return Err(McpStructuredError::new(
            "MCP_SCOPE_DENIED",
            format!("controlled host has not granted MCP permission '{scope}'"),
            false,
            false,
        ));
    }
    Ok(())
}

fn check_gui_input_capable(target: &RemoteTargetSummary) -> Result<(), McpStructuredError> {
    if target.capabilities.node_kind == RemoteNodeKind::LinuxServer || target.resolution.0 == 0 {
        return Err(McpStructuredError::new(
            "CAPABILITY_UNSUPPORTED",
            "headless Linux server does not support GUI pointer/keyboard injection; use kuku_term_* or kuku_exec_command",
            false,
            false,
        ));
    }
    check_target_mcp_scope(target, "gui_input")
}

async fn dispatch_pointer_or_touch_primitive(
    client: &Arc<KrpRemoteClient>,
    target: &RemoteTargetSummary,
    action: &str,
    button_mask: u8,
    nx: i32,
    ny: i32,
) -> Result<u64, McpStructuredError> {
    let use_touch = target.capabilities.input.multitouch_slots > 0
        && !target.capabilities.input.relative_mouse
        && target.capabilities.desktop.is_none();
    if use_touch {
        let ux = nx.max(0) as u32;
        let uy = ny.max(0) as u32;
        let tap_once = || async {
            client
                .send_input_now(&KrpInputPacket::Multitouch {
                    normalized: true,
                    slots: vec![TouchSlotCommand {
                        slot: 0,
                        tracking_id: 101,
                        x: ux,
                        y: uy,
                        pressure: 1000,
                    }],
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            tokio::time::sleep(std::time::Duration::from_millis(28)).await;
            let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
            client
                .send_input_now(&KrpInputPacket::Multitouch {
                    normalized: true,
                    slots: vec![TouchSlotCommand {
                        slot: 0,
                        tracking_id: -1,
                        x: ux,
                        y: uy,
                        pressure: 0,
                    }],
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            Ok::<u64, McpStructuredError>(pre_ack)
        };
        return match action {
            "move" => Ok(client.latest_input_ack().map(|(s, _)| s).unwrap_or(0)),
            "down" => {
                let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
                client
                    .send_input_now(&KrpInputPacket::Multitouch {
                        normalized: true,
                        slots: vec![TouchSlotCommand {
                            slot: 0,
                            tracking_id: 101,
                            x: ux,
                            y: uy,
                            pressure: 1000,
                        }],
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                Ok(pre_ack)
            }
            "up" => {
                let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
                client
                    .send_input_now(&KrpInputPacket::Multitouch {
                        normalized: true,
                        slots: vec![TouchSlotCommand {
                            slot: 0,
                            tracking_id: -1,
                            x: ux,
                            y: uy,
                            pressure: 0,
                        }],
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                Ok(pre_ack)
            }
            "double_click" => {
                let _ = tap_once().await?;
                tokio::time::sleep(std::time::Duration::from_millis(45)).await;
                tap_once().await
            }
            _ => tap_once().await,
        };
    }

    let move_pkt = KrpInputPacket::PointerMouse {
        relative: false,
        buttons: 0,
        x_or_dx: nx,
        y_or_dy: ny,
    };
    let pre_move_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
    client
        .send_input_now(&move_pkt)
        .map_err(|e| McpStructuredError::from_backend_err(&e, false))?;

    match action {
        "move" => Ok(pre_move_ack),
        "down" => {
            let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
            client
                .send_input_now(&KrpInputPacket::PointerMouse {
                    relative: false,
                    buttons: button_mask,
                    x_or_dx: nx,
                    y_or_dy: ny,
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            Ok(pre_ack)
        }
        "up" => {
            let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
            client
                .send_input_now(&KrpInputPacket::PointerMouse {
                    relative: false,
                    buttons: 0,
                    x_or_dx: nx,
                    y_or_dy: ny,
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            Ok(pre_ack)
        }
        "double_click" => {
            let mut last_pre = pre_move_ack;
            for idx in 0..2 {
                client
                    .send_input_now(&KrpInputPacket::PointerMouse {
                        relative: false,
                        buttons: button_mask,
                        x_or_dx: nx,
                        y_or_dy: ny,
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                tokio::time::sleep(std::time::Duration::from_millis(24)).await;
                last_pre = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
                client
                    .send_input_now(&KrpInputPacket::PointerMouse {
                        relative: false,
                        buttons: 0,
                        x_or_dx: nx,
                        y_or_dy: ny,
                    })
                    .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
                if idx == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(36)).await;
                }
            }
            Ok(last_pre)
        }
        _ => {
            client
                .send_input_now(&KrpInputPacket::PointerMouse {
                    relative: false,
                    buttons: button_mask,
                    x_or_dx: nx,
                    y_or_dy: ny,
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let pre_ack = client.latest_input_ack().map(|(s, _)| s).unwrap_or(0);
            client
                .send_input_now(&KrpInputPacket::PointerMouse {
                    relative: false,
                    buttons: 0,
                    x_or_dx: nx,
                    y_or_dy: ny,
                })
                .map_err(|e| McpStructuredError::from_backend_err(&e, true))?;
            Ok(pre_ack)
        }
    }
}

async fn await_optional_input_ack(
    client: &Arc<KrpRemoteClient>,
    prev_seq: u64,
    started: Instant,
) -> Result<(IdemDeliveryState, u64), McpStructuredError> {
    let wait_ms = (u64::from(client.handshake_rtt_ms).saturating_mul(2) + 80).clamp(100, 750);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    while tokio::time::Instant::now() < deadline {
        if let Some((seq, pkt)) = client.latest_input_ack()
            && seq > prev_seq
        {
            return match pkt.status {
                InputAckStatus::Acked => Ok((
                    IdemDeliveryState::Acked,
                    started.elapsed().as_millis() as u64,
                )),
                InputAckStatus::RejectedPaused => Err(McpStructuredError::new(
                    "AGENT_SHIELD_PAUSED",
                    "remote host paused input injection",
                    false,
                    false,
                )),
                InputAckStatus::RejectedPermission => Err(McpStructuredError::new(
                    "PERM_ELEVATED_BLOCKED",
                    "remote OS blocked input injection (UAC secure desktop or missing accessibility permission)",
                    false,
                    false,
                )),
                InputAckStatus::Unsupported => Ok((
                    IdemDeliveryState::NotDelivered,
                    started.elapsed().as_millis() as u64,
                )),
            };
        }
        tokio::time::sleep(std::time::Duration::from_millis(8)).await;
    }
    Ok((
        IdemDeliveryState::Delivered,
        started.elapsed().as_millis() as u64,
    ))
}

fn validate_local_mcp_transfer_path(raw: &str, must_exist_file: bool) -> Result<PathBuf, McpStructuredError> {
    let p = PathBuf::from(raw.trim());
    for comp in p.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return Err(McpStructuredError::new(
                "PATH_TRAVERSAL_FORBIDDEN",
                "local path must not contain '..'",
                false,
                false,
            ));
        }
    }
    if must_exist_file && !p.is_file() {
        return Err(McpStructuredError::new(
            "FILE_NOT_FOUND",
            format!("local file does not exist: {}", p.display()),
            false,
            false,
        ));
    }
    Ok(p)
}

#[allow(clippy::result_unit_err)]
pub fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), ()> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for &b in bytes {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    return Err(());
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Minimal pure-Rust RGBA -> PNG encoder (zero external image crate needed) with aspect-preserving
/// box downscaling to `max_edge`.
fn encode_downscaled_rgba_png(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    max_edge: u32,
) -> Result<(u32, u32, Vec<u8>), McpStructuredError> {
    if src_w == 0 || src_h == 0 || src_rgba.len() < (src_w as usize) * (src_h as usize) * 4 {
        return Err(McpStructuredError::new(
            "CAPTURE_UNAVAILABLE",
            "invalid RGBA buffer dimensions",
            false,
            false,
        ));
    }
    let longest = src_w.max(src_h);
    let (dst_w, dst_h) = if longest > max_edge && max_edge > 0 {
        let ratio = (max_edge as f64) / (longest as f64);
        (
            ((src_w as f64 * ratio).round() as u32).max(1),
            ((src_h as f64 * ratio).round() as u32).max(1),
        )
    } else {
        (src_w, src_h)
    };

    let mut raw_scanlines = Vec::with_capacity((dst_h as usize) * (1 + (dst_w as usize) * 4));
    for dy in 0..dst_h {
        raw_scanlines.push(0u8); // PNG filter 0 (None)
        let sy = ((dy as u64 * src_h as u64) / dst_h as u64) as usize;
        for dx in 0..dst_w {
            let sx = ((dx as u64 * src_w as u64) / dst_w as u64) as usize;
            let off = (sy * (src_w as usize) + sx) * 4;
            raw_scanlines.extend_from_slice(&src_rgba[off..off + 4]);
        }
    }

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw_scanlines)
        .map_err(|e| McpStructuredError::new("ENCODE_FAILED", e.to_string(), false, false))?;
    let idat = enc
        .finish()
        .map_err(|e| McpStructuredError::new("ENCODE_FAILED", e.to_string(), false, false))?;

    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&dst_w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&dst_h.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok((dst_w, dst_h, png))
}

fn write_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for &b in tag.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn is_mutating_mcp_tool(name: &str) -> bool {
    matches!(
        name,
        "kuku_exec_command"
            | "kuku_term_write"
            | "kuku_term_signal"
            | "kuku_fs_write_text"
            | "kuku_fs_upload"
            | "kuku_clipboard_set"
            | "kuku_pointer_action"
            | "kuku_scroll"
            | "kuku_keyboard_type"
            | "kuku_keyboard_key"
            | "kuku_action_sequence"
            | "kuku_semantic_act"
            | "kuku_release_inputs"
            | "kuku_system_act"
    )
}

fn is_sensitive_or_mutating_mcp_tool(name: &str) -> bool {
    is_mutating_mcp_tool(name)
        || matches!(
            name,
            "kuku_screen_capture"
                | "kuku_capture_displays"
                | "kuku_ui_tree"
                | "kuku_wait_ui"
                | "kuku_clipboard_get"
                | "kuku_fs_list"
                | "kuku_fs_read_text"
                | "kuku_fs_download"
                | "kuku_term_list"
                | "kuku_term_open"
                | "kuku_term_read"
                | "kuku_term_resize"
                | "kuku_term_close"
        )
}

fn tool_def(
    name: &str,
    description: &str,
    read_only: bool,
    destructive: bool,
    open_world: bool,
    properties: Value,
    required: &[&str],
) -> Value {
    let mut req_vec: Vec<&str> = required.to_vec();
    if is_mutating_mcp_tool(name) && !req_vec.contains(&"idem_key") {
        req_vec.push("idem_key");
    }
    json!({
        "name": name,
        "description": description,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "openWorldHint": open_world,
        },
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": req_vec,
            "additionalProperties": false,
        }
    })
}

/// Complete 28-tool catalog (`docs/11` §10). Every single tool carries MCP `annotations`, and ZERO
/// tools accept passwords, PINs, or raw secrets in their `inputSchema`!
pub fn build_mcp_tool_definitions() -> Vec<Value> {
    vec![
        // 1..=6: Connection & Session Governance
        tool_def(
            "kuku_list_devices",
            "Lists known remote servers, desktops, phones, and VMs visible to KuKu Remote along with online status and capabilities.",
            true,
            false,
            false,
            json!({}),
            &[],
        ),
        tool_def(
            "kuku_connect",
            "Connects to an already-paired/authorized remote device by host_id. Never accepts PINs or passwords; if authentication is needed, returns CREDENTIAL_REQUIRED so you can call kuku_open_panel.",
            false,
            false,
            true,
            json!({
                "host_id": { "type": "string", "description": "Device host_id from kuku_list_devices" },
                "idem_key": { "type": "string" }
            }),
            &["host_id"],
        ),
        tool_def(
            "kuku_disconnect",
            "Disconnects an active remote control connection while leaving persistent PTY sessions running on the remote host.",
            false,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_capabilities",
            "Returns static node_kind and live runtime MCP/terminal/screen permissions for the connected host, with optional bounded long-polling ('wait_for': 'connected'|'resumed'|'bell').",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "wait_for": { "type": "string", "enum": ["connected", "resumed", "bell"] },
                "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 15000 }
            }),
            &[],
        ),
        tool_def(
            "kuku_set_mode",
            "Switches the MCP session between 'view' (read-only observation) and 'operate' (mutating actions permitted). Cannot unpause a human-paused session.",
            false,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "mode": { "type": "string", "enum": ["view", "operate"] },
                "idem_key": { "type": "string" }
            }),
            &["mode"],
        ),
        tool_def(
            "kuku_open_panel",
            "Opens the local trusted KuKu Remote UI panel ('devices', 'pin_auth', 'permissions', or 'terminal') so the human user can enter credentials or grant permissions safely.",
            false,
            false,
            false,
            json!({
                "panel": { "type": "string", "enum": ["devices", "pin_auth", "permissions", "terminal"] },
                "host_id": { "type": "string" }
            }),
            &["panel"],
        ),
        // 7..=13: Terminal & Command Execution
        tool_def(
            "kuku_exec_command",
            "Executes a non-interactive login-shell command on the remote host and returns structured exit_code, stdout, stderr, and timing_ms. Preferred over GUI clicks whenever possible.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "command": { "type": "string" },
                "shell": { "type": "string" },
                "cwd": { "type": "string" },
                "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 300000 },
                "max_output_bytes": { "type": "integer", "minimum": 1024, "maximum": 2097152 },
                "idem_key": { "type": "string" }
            }),
            &["command"],
        ),
        tool_def(
            "kuku_term_list",
            "Lists all concurrent persistent PTY terminal sessions (running, idle, and exited tombstones) on the remote host.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_term_open",
            "Opens a new persistent interactive PTY terminal session on the remote host (survives disconnects until natural exit or kuku_term_close).",
            false,
            false,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "title": { "type": "string" },
                "shell": { "type": "string" },
                "cwd": { "type": "string" },
                "cols": { "type": "integer", "minimum": 20, "maximum": 400 },
                "rows": { "type": "integer", "minimum": 6, "maximum": 200 },
                "persistent": { "type": "boolean" },
                "idem_key": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_term_write",
            "Writes stdin characters or key sequences (include '\\n' or '\\r' to submit, <= 16 KiB) to an open remote PTY session, with optional wait_ms post-observation.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "term_id": { "type": "string" },
                "input": { "type": "string" },
                "wait_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                "idem_key": { "type": "string" }
            }),
            &["term_id", "input"],
        ),
        tool_def(
            "kuku_term_read",
            "Reads ANSI-stripped plain text or clean headless VT screen grid ('screen_snapshot': true) from a remote PTY session.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "term_id": { "type": "string" },
                "incremental": { "type": "boolean" },
                "screen_snapshot": { "type": "boolean" },
                "scrollback_lines": { "type": "integer", "minimum": 0, "maximum": 500 },
                "wait_ms": { "type": "integer", "minimum": 0, "maximum": 5000 }
            }),
            &["term_id"],
        ),
        tool_def(
            "kuku_term_signal",
            "Sends an out-of-band signal ('sigint', 'sigterm', 'sigkill', 'sigtstp', 'sighup', or 'eof') to the foreground process group of a remote PTY session.",
            false,
            true,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "term_id": { "type": "string" },
                "signal": { "type": "string", "enum": ["sigint", "sigterm", "sigkill", "sigtstp", "sighup", "eof"] },
                "idem_key": { "type": "string" }
            }),
            &["term_id", "signal"],
        ),
        tool_def(
            "kuku_term_close",
            "Explicitly terminates a remote PTY session's process tree (or clears an exited tombstone).",
            false,
            true,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "term_id": { "type": "string" },
                "force_kill": { "type": "boolean" },
                "idem_key": { "type": "string" }
            }),
            &["term_id"],
        ),
        // 14..=19: Filesystem & System Telemetry
        tool_def(
            "kuku_fs_list",
            "Lists files and directories inside the remote host's permitted filesystem scope.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "path": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_fs_read_text",
            "Reads a UTF-8 text file from the remote host (capped at max_bytes, default 256 KiB).",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "path": { "type": "string" },
                "max_bytes": { "type": "integer", "minimum": 64, "maximum": 2097152 }
            }),
            &["path"],
        ),
        tool_def(
            "kuku_fs_write_text",
            "Writes UTF-8 text atomically to a file on the remote host.",
            false,
            true,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "path": { "type": "string" },
                "content": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &["path", "content"],
        ),
        tool_def(
            "kuku_fs_upload",
            "Uploads a local file to the remote host using SHA-256 deduplicated chunked E2EE transfer.",
            false,
            true,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "local_path": { "type": "string" },
                "remote_dir": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &["local_path"],
        ),
        tool_def(
            "kuku_fs_download",
            "Downloads a file from the remote host into a local directory and verifies SHA-256 integrity.",
            false,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "remote_path": { "type": "string" },
                "local_dir": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &["remote_path", "local_dir"],
        ),
        tool_def(
            "kuku_system_state",
            "Returns structured CPU, memory, disk, uptime, active PTY count, and lock-screen state from the remote host.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" }
            }),
            &[],
        ),
        // 20..=28: Screen Observation & GUI Computer-Use
        tool_def(
            "kuku_screen_capture",
            "Captures an on-demand PNG snapshot (<= 2 MiB) of a graphical remote target, with optional monitor-space region crop ('rect') and perceptual change polling ('wait_change_ms'), issuing a 30s snapshot_token.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "rect": {
                    "type": "object",
                    "description": "Optional monitor-pixel region-of-interest crop {x, y, width, height}; coordinates in the returned snapshot still map accurately back to the full monitor.",
                    "properties": {
                        "x": { "type": "integer", "minimum": 0 },
                        "y": { "type": "integer", "minimum": 0 },
                        "width": { "type": "integer", "minimum": 1 },
                        "height": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["x", "y", "width", "height"]
                },
                "wait_change_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                "baseline_snapshot_token": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_pointer_action",
            "Performs a coordinate-verified mouse or touch action ('click', 'double_click', 'drag', 'move', 'down', 'up') bound to a fresh snapshot_token, with optional single-round-trip post-action visual diff ('observe_after_ms' / 'return_snapshot').",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "snapshot_token": { "type": "string" },
                "x": { "type": "number" },
                "y": { "type": "number" },
                "to_x": { "type": "number", "description": "Destination snapshot X when action='drag'" },
                "to_y": { "type": "number", "description": "Destination snapshot Y when action='drag'" },
                "duration_ms": { "type": "integer", "minimum": 60, "maximum": 3000 },
                "action": { "type": "string", "enum": ["click", "double_click", "drag", "move", "down", "up"] },
                "button": { "type": "string", "enum": ["left", "right", "middle"] },
                "observe_after_ms": { "type": "integer", "minimum": 0, "maximum": 3000 },
                "return_snapshot": { "type": "boolean" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "idem_key": { "type": "string" }
            }),
            &["snapshot_token", "x", "y"],
        ),
        tool_def(
            "kuku_scroll",
            "Scrolls the mouse wheel at snapshot coordinates (x, y) bound to a fresh snapshot_token, with optional post-scroll observation.",
            false,
            false,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "snapshot_token": { "type": "string" },
                "x": { "type": "number" },
                "y": { "type": "number" },
                "dx": { "type": "number" },
                "dy": { "type": "number" },
                "observe_after_ms": { "type": "integer", "minimum": 0, "maximum": 3000 },
                "return_snapshot": { "type": "boolean" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "idem_key": { "type": "string" }
            }),
            &["snapshot_token", "x", "y"],
        ),
        tool_def(
            "kuku_keyboard_type",
            "Types Unicode text into the focused GUI window on a graphical remote host.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "text": { "type": "string" },
                "snapshot_token": { "type": "string" },
                "observe_after_ms": { "type": "integer", "minimum": 0, "maximum": 3000 },
                "return_snapshot": { "type": "boolean" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "idem_key": { "type": "string" }
            }),
            &["text"],
        ),
        tool_def(
            "kuku_keyboard_key",
            "Sends a single key or shortcut chord (e.g., 'ctrl_c', 'cmd_v', 'alt_tab', 'enter') to a graphical remote host.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "key": { "type": "string" },
                "snapshot_token": { "type": "string" },
                "observe_after_ms": { "type": "integer", "minimum": 0, "maximum": 3000 },
                "return_snapshot": { "type": "boolean" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "idem_key": { "type": "string" }
            }),
            &["key"],
        ),
        tool_def(
            "kuku_action_sequence",
            "Executes a statically pre-validated micro-batch of 1..=8 GUI steps ('click', 'double_click', 'drag', 'scroll', 'type', 'key', 'wait'). Stops immediately on error or human pause.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "snapshot_token": { "type": "string" },
                "steps": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 8,
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string", "enum": ["click", "double_click", "drag", "scroll", "type", "key", "wait"] },
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "to_x": { "type": "number" },
                            "to_y": { "type": "number" },
                            "dx": { "type": "number" },
                            "dy": { "type": "number" },
                            "text": { "type": "string" },
                            "key": { "type": "string" },
                            "ms": { "type": "integer", "minimum": 1, "maximum": 3000 }
                        },
                        "required": ["kind"]
                    }
                },
                "observe_after_ms": { "type": "integer", "minimum": 0, "maximum": 3000 },
                "return_snapshot": { "type": "boolean" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 },
                "idem_key": { "type": "string" }
            }),
            &["steps"],
        ),
        tool_def(
            "kuku_clipboard_get",
            "Reads plain text from the remote host's system GUI clipboard.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_clipboard_set",
            "Writes plain text to the remote host's system GUI clipboard.",
            false,
            true,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "text": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &["text"],
        ),
        tool_def(
            "kuku_ui_tree",
            "Queries the semantic accessibility / window UI tree (macOS AXUIElement, Windows Win32, KuKuVM Android uiautomator) with password fields redacted, issuing a 30s snapshot_token and element 'center' coordinates ready for kuku_pointer_action.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "query": { "type": "string", "description": "Optional case-insensitive filter matching role, title, or value" },
                "clickable_only": { "type": "boolean" },
                "max_depth": { "type": "integer", "minimum": 1, "maximum": 12 },
                "max_nodes": { "type": "integer", "minimum": 8, "maximum": 256 }
            }),
            &[],
        ),
        tool_def(
            "kuku_capture_displays",
            "Returns available display geometries/modes on the connected host together with an on-demand PNG snapshot and fresh snapshot_token.",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "max_edge": { "type": "integer", "minimum": 320, "maximum": 2560 }
            }),
            &[],
        ),
        tool_def(
            "kuku_wait_ui",
            "Polls the semantic accessibility UI tree until a node matching text, resource_id, or content_desc appears (state='present') or disappears (state='absent').",
            true,
            false,
            false,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "text": { "type": "string" },
                "resource_id": { "type": "string" },
                "content_desc": { "type": "string" },
                "state": { "type": "string", "enum": ["present", "absent"] },
                "timeout_ms": { "type": "integer", "minimum": 200, "maximum": 30000 },
                "poll_interval_ms": { "type": "integer", "minimum": 100, "maximum": 2000 }
            }),
            &[],
        ),
        tool_def(
            "kuku_semantic_act",
            "Resolves a UI node by text, resource_id, or content_desc in the live accessibility tree and dispatches tap, long_press, or type at its center with optional snapshot_token epoch guard.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "action": { "type": "string", "enum": ["tap", "click", "long_press", "type"] },
                "text": { "type": "string" },
                "resource_id": { "type": "string" },
                "content_desc": { "type": "string" },
                "input_text": { "type": "string" },
                "duration_ms": { "type": "integer", "minimum": 250, "maximum": 3000 },
                "snapshot_token": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_release_inputs",
            "Immediately releases all held mouse buttons, modifier keys, and active touch slots on the remote host.",
            false,
            false,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "idem_key": { "type": "string" }
            }),
            &[],
        ),
        tool_def(
            "kuku_system_act",
            "Dispatches a capability-checked OS system action ('home', 'back', 'recents', 'lock_screen', 'ctrl_alt_del') on the remote target.",
            false,
            true,
            true,
            json!({
                "host_id": { "type": "string" },
                "target_id": { "type": "string" },
                "action": { "type": "string", "enum": ["home", "back", "recents", "lock_screen", "ctrl_alt_del"] },
                "idem_key": { "type": "string" }
            }),
            &["action"],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyMcpHost {
        dir: PathBuf,
    }

    impl McpBackendHost for DummyMcpHost {
        fn data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn list_known_devices(&self) -> Vec<Value> {
            vec![json!({ "host_id": "srv-1", "node_kind": "linux_server" })]
        }
        fn get_connected_client(&self, _host_id: &str) -> Option<Arc<KrpRemoteClient>> {
            None
        }
        fn list_connected_clients(&self) -> Vec<Arc<KrpRemoteClient>> {
            Vec::new()
        }
        fn open_trusted_ui_panel(&self, panel: &str, _host_id: Option<&str>) -> Result<String, String> {
            Ok(format!("opened {panel}"))
        }
        fn connect_authorized_device(
            &self,
            _host_id_or_addr: &str,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Arc<KrpRemoteClient>, McpStructuredError>> + Send + '_>,
        > {
            Box::pin(async {
                Err(McpStructuredError::new(
                    "CREDENTIAL_REQUIRED",
                    "PIN required; call kuku_open_panel(panel='pin_auth')",
                    false,
                    false,
                ))
            })
        }
        fn disconnect_device(&self, _host_id: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn schema_security_gate_enforces_28_annotated_tools_zero_secrets_and_blocks_ui_namespace() {
        let tools = build_mcp_tool_definitions();
        assert_eq!(tools.len(), 33, "must expose all 33 kuku_* tools");

        let forbidden_prop_names = ["pin", "security_pin", "password", "secret", "access_token"];
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(name.starts_with("kuku_"), "unexpected tool namespace: {name}");
            assert!(t.get("annotations").is_some(), "{name} missing MCP annotations");
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            for bad in forbidden_prop_names {
                assert!(
                    !props.contains_key(bad),
                    "SECURITY VIOLATION: tool {name} must NEVER expose credential field '{bad}' to the model!"
                );
            }
        }

        let dir = std::env::temp_dir().join(format!("kuku-mcp-core-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);
        let engine = McpAdapterEngine::new(Arc::new(DummyMcpHost { dir: dir.clone() }));

        // Calling a `ui_*` method via MCP `tools/call` MUST be rejected!
        let resp = engine
            .handle_jsonrpc_value(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "ui_set_human_pause", "arguments": { "paused": false } }
            }))
            .await
            .unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert_eq!(
            resp["result"]["structuredContent"]["error"]["code"],
            "UI_NAMESPACE_FORBIDDEN"
        );

        // Oversized > 64 KiB frame MUST fail with MESSAGE_TOO_LARGE
        let huge = vec![b' '; MAX_MCP_REQUEST_BYTES + 16];
        let err = engine.handle_raw_jsonrpc_bytes(&huge).await.unwrap_err();
        assert_eq!(err.code, "MESSAGE_TOO_LARGE");

        // Corrupt JSON MUST fail with SESSION_LOST (fail-closed)
        let bad = engine.handle_raw_jsonrpc_bytes(b"{corrupt").await.unwrap_err();
        assert_eq!(bad.code, "SESSION_LOST");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn five_step_snapshot_projection_and_human_pause_triad_enforce_invariants() {
        let meta = SnapshotMeta {
            token: "snap_1".into(),
            host_id: "h1".into(),
            target_id: "display-0".into(),
            epoch: 3,
            snapshot_w: 1280,
            snapshot_h: 720,
            crop_x: 0,
            crop_y: 0,
            crop_w: 2560,
            crop_h: 1440,
            monitor_w: 2560,
            monitor_h: 1440,
            frame_seq: 10,
            refresh_hz: 60,
            dhash64: Some(0x1234_5678_9abc_def0),
            captured_at_ms: now_epoch_ms(),
        };

        // Out-of-bounds rejected before IPC
        assert_eq!(
            project_snapshot_coord_to_remote_norm(&meta, 1280.0, 100.0)
                .unwrap_err()
                .code,
            "COORD_OUT_OF_BOUNDS"
        );
        assert_eq!(
            project_snapshot_coord_to_remote_norm(&meta, -1.0, 100.0)
                .unwrap_err()
                .code,
            "COORD_OUT_OF_BOUNDS"
        );

        // Center (640, 360) maps to monitor (1280, 720) -> ~32768 norm
        let (nx, ny, sx, sy) = project_snapshot_coord_to_remote_norm(&meta, 640.0, 360.0).unwrap();
        assert_eq!((sx, sy), (1280, 720));
        assert!((nx - 32780).abs() <= 30);
        assert!((ny - 32790).abs() <= 30);

        // Human pause bumps epoch (invalidating old snapshots!) and blocks operate mode
        let dir = std::env::temp_dir().join(format!("kuku-mcp-triad-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);
        let engine = McpAdapterEngine::new(Arc::new(DummyMcpHost { dir: dir.clone() }));
        assert_eq!(
            engine.require_operate_mode("h1").unwrap_err().code,
            "MODE_VIEW_ONLY"
        );
        let paused_triad = engine.ui_set_human_pause("h1", true);
        assert!(paused_triad.paused);
        assert_eq!(paused_triad.holder, McpControlHolder::Human);
        assert_eq!(
            engine.require_operate_mode("h1").unwrap_err().code,
            "PAUSED_BY_HUMAN"
        );

        // Adaptive FRAME_STALE gate (`clamp(3 * P95, 1000ms, 5000ms)`) & IDEM_CONFLICT check
        let store = McpSnapshotStore::default();
        store.insert(meta.clone());
        assert!(
            store
                .validate("snap_1", "h1", "display-0", 3, now_epoch_ms(), Some((200, 33)))
                .is_ok()
        );
        assert_eq!(
            store
                .validate("snap_1", "h1", "display-0", 3, now_epoch_ms(), Some((1800, 33)))
                .unwrap_err()
                .code,
            "FRAME_STALE"
        );

        let idem = McpIdemStore::default();
        let d1 = compute_canonical_args_digest("kuku_exec_command", &json!({"command":"ls","idem_key":"k1"}));
        let d1_reordered = compute_canonical_args_digest("kuku_exec_command", &json!({"idem_key":"k99","command":"ls"}));
        let d2 = compute_canonical_args_digest("kuku_exec_command", &json!({"command":"rm -rf /","idem_key":"k1"}));
        assert_eq!(d1, d1_reordered);
        idem.record("kuku_exec_command:k1".into(), d1, IdemDeliveryState::Acked, false, json!({"ok":true}));
        assert!(idem.lookup("kuku_exec_command:k1", &d1, now_epoch_ms()).unwrap().is_some());
        assert!(idem.lookup("kuku_exec_command:k1", &d2, now_epoch_ms()).is_err(), "mismatched args must trigger IDEM_CONFLICT");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mutating_tools_require_idem_key_and_backend_errors_normalize_case() {
        let dir = std::env::temp_dir().join(format!("kuku-mcp-idem-req-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);
        let engine = McpAdapterEngine::new(Arc::new(DummyMcpHost { dir: dir.clone() }));

        // Mutating tool without `idem_key` MUST fail with INVALID_ARGUMENT before reaching host!
        let missing = engine
            .handle_jsonrpc_value(json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "kuku_exec_command",
                    "arguments": { "host_id": "srv-1", "command": "echo hi" }
                }
            }))
            .await
            .unwrap();
        assert_eq!(missing["result"]["isError"], true);
        assert_eq!(
            missing["result"]["structuredContent"]["error"]["code"],
            "INVALID_ARGUMENT"
        );

        // Schema MUST list `idem_key` in `required` for mutating tools
        let tools = build_mcp_tool_definitions();
        let exec_def = tools
            .iter()
            .find(|t| t["name"] == "kuku_exec_command")
            .expect("kuku_exec_command present");
        let reqs = exec_def["inputSchema"]["required"].as_array().unwrap();
        assert!(reqs.iter().any(|v| v == "idem_key"));

        // Lowercase host shield error MUST map to structured `AGENT_SHIELD_PAUSED`
        let err = McpStructuredError::from_backend_err("agent_shield_paused: local user paused", false);
        assert_eq!(err.code, "AGENT_SHIELD_PAUSED");

        // Zero-stream on-demand snapshot validation (`None` live stream age) MUST NOT false-trigger FRAME_STALE
        let store = McpSnapshotStore::default();
        store.insert(SnapshotMeta {
            token: "snap_zero_stream".into(),
            host_id: "h1".into(),
            target_id: "display-0".into(),
            epoch: 1,
            snapshot_w: 1280,
            snapshot_h: 720,
            crop_x: 0,
            crop_y: 0,
            crop_w: 1280,
            crop_h: 720,
            monitor_w: 1280,
            monitor_h: 720,
            frame_seq: 1,
            refresh_hz: 60,
            dhash64: None,
            captured_at_ms: now_epoch_ms().saturating_sub(2_000),
        });
        assert!(
            store
                .validate("snap_zero_stream", "h1", "display-0", 1, now_epoch_ms(), None)
                .is_ok(),
            "zero-stream snapshot 2s old must remain valid within 30s TTL"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn live_end_to_end_mcp_full_operational_capabilities() {
        use crate::pty::PtySessionManager;
        use crate::server::{RemoteHostBackend, spawn_krp_host_server};
        use kuku_proto::{
            McpTargetCapabilities, RemoteAppEntry, TargetCapabilities,
            TerminalTargetCapabilities, UiNodeSummary,
        };
        use tokio::sync::watch;

        struct LiveMcpE2eBackend {
            root: PathBuf,
            pty: PtySessionManager,
            clipboard: Mutex<String>,
            received_inputs: Mutex<Vec<String>>,
        }

        impl RemoteHostBackend for LiveMcpE2eBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("mcp-e2e-host".into(), "McpE2eHost".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "654321",
                ))
            }
            fn staging_dir(&self) -> PathBuf {
                self.root.join("staging")
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                let mut caps = TargetCapabilities::for_desktop_host(
                    kuku_proto::RemoteNodeKind::MacOsDesktop,
                    1,
                    60,
                );
                caps.terminal = Some(TerminalTargetCapabilities {
                    pty_backend: "unix_pty".into(),
                    default_shell: "sh".into(),
                    available_shells: vec!["sh".into()],
                    supports_session_persistence: true,
                    supports_exec_command: true,
                    supports_loopback_tunnel: false,
                    filesystem_scope: "user_home".into(),
                    mux_available: false,
                    mux_version: None,
                    supports_local_co_view: false,
                });
                caps.mcp = Some(McpTargetCapabilities {
                    mcp_allowed: true,
                    allow_terminal_exec: true,
                    allow_file_read: true,
                    allow_file_write: true,
                    allow_screen_capture: true,
                    allow_gui_input: true,
                    supports_a11y_tree: true,
                    supports_input_ack: true,
                    supports_system_lock: false,
                    supports_action_sequence: true,
                    supports_unlock_channel: false,
                    missing_permissions_hint: None,
                });
                vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: "Primary Display".into(),
                    status: "online".into(),
                    resolution: (1280, 720),
                    refresh_rate: 60,
                    android_api: None,
                    battery_percent: None,
                    capabilities: caps,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Ok("c".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(Vec::new())
            }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                Some(42)
            }
            fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                let w = 640u32;
                let h = 360u32;
                let mut buf = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let idx = ((y * w + x) * 4) as usize;
                        buf[idx] = (x & 0xff) as u8;
                        buf[idx + 1] = (y & 0xff) as u8;
                        buf[idx + 2] = 0x80;
                        buf[idx + 3] = 0xff;
                    }
                }
                Some((w, h, 42, 60, Arc::new(buf)))
            }
            fn dispatch_input(&self, _: &str, pkt: KrpInputPacket) -> Result<(), String> {
                if let Ok(mut g) = self.received_inputs.lock() {
                    g.push(format!("{pkt:?}"));
                }
                Ok(())
            }
            fn pty_manager(&self) -> Option<&PtySessionManager> {
                Some(&self.pty)
            }
            fn allows_remote_terminal(&self) -> bool {
                true
            }
            fn check_mcp_permission(&self, _mcp_origin: bool, _scope: &str) -> Result<(), String> {
                Ok(())
            }
            fn get_clipboard(&self, _: &str) -> Result<String, String> {
                Ok(self.clipboard.lock().map(|g| g.clone()).unwrap_or_default())
            }
            fn set_clipboard(&self, _: &str, text: &str) -> Result<(), String> {
                if let Ok(mut g) = self.clipboard.lock() {
                    *g = text.to_owned();
                }
                Ok(())
            }
            fn inspect_ui_tree(
                &self,
                _: &str,
                _: u8,
                _: u16,
                _: bool,
            ) -> Result<(String, u32, u32, Vec<UiNodeSummary>, bool), String> {
                Ok((
                    "DemoApp".into(),
                    640,
                    360,
                    vec![UiNodeSummary {
                        id: "btn-ok".into(),
                        role: "button".into(),
                        title: "Confirm".into(),
                        value: String::new(),
                        bounds: [100, 120, 80, 32],
                        enabled: true,
                        focused: false,
                        clickable: true,
                        depth: 1,
                    }],
                    false,
                ))
            }
        }

        struct LiveMcpHost {
            dir: PathBuf,
            client: Mutex<Option<Arc<KrpRemoteClient>>>,
        }

        impl McpBackendHost for LiveMcpHost {
            fn data_dir(&self) -> PathBuf {
                self.dir.clone()
            }
            fn list_known_devices(&self) -> Vec<Value> {
                self.list_connected_clients()
                    .into_iter()
                    .map(|c| json!({ "host_id": c.host_id, "host_name": c.host_name, "connected": true }))
                    .collect()
            }
            fn get_connected_client(&self, host_id: &str) -> Option<Arc<KrpRemoteClient>> {
                self.client
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .filter(|c| c.host_id == host_id && c.is_connected())
            }
            fn list_connected_clients(&self) -> Vec<Arc<KrpRemoteClient>> {
                self.client
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .filter(|c| c.is_connected())
                    .into_iter()
                    .collect()
            }
            fn open_trusted_ui_panel(&self, panel: &str, _: Option<&str>) -> Result<String, String> {
                Ok(format!("opened {panel}"))
            }
            fn connect_authorized_device(
                &self,
                _: &str,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Arc<KrpRemoteClient>, McpStructuredError>> + Send + '_>,
            > {
                Box::pin(async {
                    self.client.lock().ok().and_then(|g| g.clone()).ok_or_else(|| {
                        McpStructuredError::new("HOST_NOT_FOUND", "not connected", false, false)
                    })
                })
            }
            fn disconnect_device(&self, _host_id: &str) -> Result<(), String> {
                if let Ok(mut g) = self.client.lock()
                    && let Some(c) = g.take()
                {
                    c.disconnect();
                }
                Ok(())
            }
        }

        let dir = std::env::temp_dir().join(format!("kuku-mcp-e2e-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(dir.join("staging"));
        let pty = PtySessionManager::with_mux_dir(dir.join("mux"));
        let backend = Arc::new(LiveMcpE2eBackend {
            root: dir.clone(),
            pty,
            clipboard: Mutex::new(String::new()),
            received_inputs: Mutex::new(Vec::new()),
        });
        let (stop_tx, stop_rx) = watch::channel(false);
        let port = spawn_krp_host_server("127.0.0.1:0", Arc::clone(&backend) as Arc<dyn RemoteHostBackend>, stop_rx)
            .expect("spawn_krp_host_server");
        let client = KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "McpE2eClient",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .expect("connect loopback KRP host");

        let engine = McpAdapterEngine::new(Arc::new(LiveMcpHost {
            dir: dir.clone(),
            client: Mutex::new(Some(Arc::clone(&client))),
        }));

        let call = |id: u64, name: &str, arguments: Value| {
            let eng = Arc::clone(&engine);
            let name_owned = name.to_owned();
            async move {
                eng.handle_jsonrpc_value(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name_owned, "arguments": arguments }
                }))
                .await
                .expect("jsonrpc response")
            }
        };

        // 1. initialize + notifications/initialized + tools/list
        let init = engine
            .handle_jsonrpc_value(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .await
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert!(
            engine
                .handle_jsonrpc_value(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await
                .is_none()
        );
        let listed = engine
            .handle_jsonrpc_value(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .await
            .unwrap();
        assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 33);

        // 2. list_devices & capabilities
        let devs = call(3, "kuku_list_devices", json!({})).await;
        assert_eq!(devs["result"]["isError"], false);
        assert_eq!(devs["result"]["structuredContent"]["devices"][0]["host_id"], "mcp-e2e-host");

        // 3. View-Only gate blocks mutating exec -> switch to Operate -> exec succeeds + idem replay + conflict
        let blocked = call(
            4,
            "kuku_exec_command",
            json!({"host_id":"mcp-e2e-host","command":"echo hi","idem_key":"exec-view-1"}),
        )
        .await;
        assert_eq!(blocked["result"]["isError"], true);
        assert_eq!(blocked["result"]["structuredContent"]["error"]["code"], "MODE_VIEW_ONLY");

        let op_mode = call(5, "kuku_set_mode", json!({"host_id":"mcp-e2e-host","mode":"operate"})).await;
        assert_eq!(op_mode["result"]["isError"], false);

        let exec_ok = call(
            6,
            "kuku_exec_command",
            json!({"host_id":"mcp-e2e-host","command":"echo KUKU_MCP_E2E_OK","idem_key":"exec-1"}),
        )
        .await;
        assert_eq!(exec_ok["result"]["isError"], false);
        assert!(
            exec_ok["result"]["structuredContent"]["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("KUKU_MCP_E2E_OK")
        );
        // Same idem_key + same args -> cached replay
        let exec_replay = call(
            7,
            "kuku_exec_command",
            json!({"host_id":"mcp-e2e-host","command":"echo KUKU_MCP_E2E_OK","idem_key":"exec-1"}),
        )
        .await;
        assert_eq!(exec_replay["result"]["structuredContent"]["replayed"], true);
        // Same idem_key + different args -> IDEM_CONFLICT
        let exec_conflict = call(
            8,
            "kuku_exec_command",
            json!({"host_id":"mcp-e2e-host","command":"echo DIFFERENT","idem_key":"exec-1"}),
        )
        .await;
        assert_eq!(exec_conflict["result"]["isError"], true);
        assert_eq!(exec_conflict["result"]["structuredContent"]["error"]["code"], "IDEM_CONFLICT");

        // 4. Terminal open + GUI co-attach (90x28) + MCP write/read (must preserve 90x28 & GUI term_num!)
        let opened = call(
            9,
            "kuku_term_open",
            json!({"host_id":"mcp-e2e-host","cols":90,"rows":28,"custom_title":"e2e-pty"}),
        )
        .await;
        assert_eq!(opened["result"]["isError"], false);
        let term_id = opened["result"]["structuredContent"]["session"]["term_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (gui_sum, gui_term_num, _, _) = client
            .attach_terminal("display-0", &term_id, 90, 28, None)
            .await
            .expect("GUI co-attach");
        assert_eq!((gui_sum.cols, gui_sum.rows), (90, 28));

        let term_w = call(
            10,
            "kuku_term_write",
            json!({"host_id":"mcp-e2e-host","term_id":term_id,"input":"echo TERM_E2E_42\n","wait_ms":250,"idem_key":"tw-1"}),
        )
        .await;
        assert_eq!(term_w["result"]["isError"], false);
        let term_r = call(
            11,
            "kuku_term_read",
            json!({"host_id":"mcp-e2e-host","term_id":term_id,"screen_snapshot":true,"wait_ms":150}),
        )
        .await;
        assert_eq!(term_r["result"]["isError"], false);
        assert!(
            term_r["result"]["structuredContent"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("TERM_E2E_42")
        );
        // Verify GUI viewer's term_num still works (was not overwritten by MCP!) and size stayed 90x28
        assert!(client.send_terminal_input(gui_term_num, b"").is_ok());
        let terms_now = client.list_terminals("display-0").await.unwrap();
        let cur_term = terms_now.iter().find(|s| s.term_id == term_id).unwrap();
        assert_eq!((cur_term.cols, cur_term.rows), (90, 28));
        let _ = call(
            12,
            "kuku_term_signal",
            json!({"host_id":"mcp-e2e-host","term_id":term_id,"signal":"sigint","idem_key":"ts-1"}),
        )
        .await;
        let closed = call(
            13,
            "kuku_term_close",
            json!({"host_id":"mcp-e2e-host","term_id":term_id,"force_kill":true}),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false);

        // 5. Filesystem write (with Windows backslash path!), read & list
        let fs_w = call(
            14,
            "kuku_fs_write_text",
            json!({"host_id":"mcp-e2e-host","path":"sub\\mcp_test.txt","content":"hello-mcp-fs","idem_key":"fw-1"}),
        )
        .await;
        assert_eq!(fs_w["result"]["isError"], false);
        let fs_r = call(
            15,
            "kuku_fs_read_text",
            json!({"host_id":"mcp-e2e-host","path":"/sub/mcp_test.txt"}),
        )
        .await;
        assert_eq!(fs_r["result"]["isError"], false);
        assert_eq!(fs_r["result"]["structuredContent"]["content"], "hello-mcp-fs");
        let fs_l = call(
            16,
            "kuku_fs_list",
            json!({"host_id":"mcp-e2e-host","path":"/sub"}),
        )
        .await;
        assert_eq!(fs_l["result"]["isError"], false);

        // 6. Clipboard set & get
        let cb_s = call(
            17,
            "kuku_clipboard_set",
            json!({"host_id":"mcp-e2e-host","text":"kuku-clip-e2e","idem_key":"cb-1"}),
        )
        .await;
        assert_eq!(cb_s["result"]["isError"], false);
        let cb_g = call(18, "kuku_clipboard_get", json!({"host_id":"mcp-e2e-host"})).await;
        assert_eq!(cb_g["result"]["structuredContent"]["text"], "kuku-clip-e2e");

        // 7. Screen capture (full + cropped ROI) + unsubscribe_stream() + 1.15s wait -> ZERO FRAME_STALE deadlock!
        client.subscribe_stream("display-0", 15).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        client.unsubscribe_stream().await.unwrap();
        let cap = call(
            19,
            "kuku_screen_capture",
            json!({"host_id":"mcp-e2e-host","max_edge":640,"rect":{"x":10,"y":10,"width":300,"height":200}}),
        )
        .await;
        assert_eq!(cap["result"]["isError"], false);
        let snap_tok = cap["result"]["structuredContent"]["snapshot_token"]
            .as_str()
            .unwrap()
            .to_owned();
        tokio::time::sleep(std::time::Duration::from_millis(1150)).await;

        let ui = call(20, "kuku_ui_tree", json!({"host_id":"mcp-e2e-host"})).await;
        assert_eq!(ui["result"]["isError"], false);
        assert_eq!(ui["result"]["structuredContent"]["nodes"][0]["title"], "Confirm");

        let click = call(
            21,
            "kuku_pointer_action",
            json!({"host_id":"mcp-e2e-host","snapshot_token":snap_tok,"action":"click","x":50,"y":50,"idem_key":"ptr-1"}),
        )
        .await;
        assert_eq!(click["result"]["isError"], false, "zero-stream click must NOT deadlock with FRAME_STALE: {click}");
        assert_eq!(click["result"]["structuredContent"]["confirmation"], "acked");

        let kb = call(
            22,
            "kuku_keyboard_type",
            json!({"host_id":"mcp-e2e-host","text":"hello","idem_key":"kb-1"}),
        )
        .await;
        assert_eq!(kb["result"]["isError"], false);

        let seq = call(
            23,
            "kuku_action_sequence",
            json!({
                "host_id":"mcp-e2e-host",
                "snapshot_token":snap_tok,
                "idem_key":"seq-1",
                "steps":[
                    {"kind":"click","x":20,"y":20},
                    {"kind":"type","text":"ok"}
                ]
            }),
        )
        .await;
        assert_eq!(seq["result"]["isError"], false);

        let disc = call(24, "kuku_disconnect", json!({"host_id":"mcp-e2e-host"})).await;
        assert_eq!(disc["result"]["isError"], false);

        let _ = stop_tx.send(true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
