//! `kuku-remote-app` (`KuKu远程`): 5-platform Tauri 2 client & Android 3-flavor application
//! (`docs/08-KUKU-REMOTE-ARCHITECTURE.md`).
//!
//! Architectural guarantees:
//! - **Zero hypervisor dependencies**: compiles on Windows, Linux, macOS, iOS, and Android without
//!   `kuku-qemu`, `kuku-image`, or `kuku-graphics`.
//! - **Compile-time flavor gating**: Cargo features `flavor-controller` (`com.kukuvm.remote`),
//!   `flavor-agent` (`com.kukuvm.remote.agent`), and `flavor-full` (`com.kukuvm.remote.full`)
//!   strip disabled roles at compile time.
//! - **100% shared domain logic**: reuses `kuku_core::InputDomainEvent` & `BUILTIN_PROFILES` for
//!   L3 keymap projection, `kuku_apk` for zero-external-binary `.apk`/`.apks` parsing, and
//!   `kuku_remote` for KRP v1 multi-host mesh streaming & native desktop shortcuts.

#[cfg(feature = "role-agent")]
pub mod agent_host;
pub mod app_sso;
pub mod autostart;
pub mod commands;
pub mod desktop_host;
pub mod desktop_tray;
pub mod frame_ws;
pub mod mcp;
pub mod ota_updater;
pub mod pin_vault;
pub mod pointer_lock;
pub mod qr_login;
pub mod system_key_hook;
pub mod win_service;
pub mod win_vdd;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use kuku_proto::{
    AndroidApkFlavor, DeviceMeshLease, EntitlementPolicy, RemoteAppLaunchUri,
    RemoteTargetSummary, TransportPathKind,
};
#[cfg(not(mobile))]
use kuku_proto::percent_encode;
use kuku_remote::{
    CloudMeshHandle, KrpRemoteClient, load_cloud_session, now_epoch_ms, spawn_cloud_mesh_agent,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(mobile))]
use tauri::{WebviewUrl, WebviewWindowBuilder};

#[cfg(any(target_os = "macos", target_os = "ios"))]
use kuku_proto::percent_decode;

#[cfg(all(target_os = "android", feature = "role-agent"))]
pub struct KukuAndroidAgentHandle(pub tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(all(target_os = "android", feature = "role-agent"))]
fn init_android_agent_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::<tauri::Wry, ()>::new("kuku-android")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("com.kukuvm.remote.agent", "KukuAgentPlugin")?;
            app.manage(KukuAndroidAgentHandle(handle));
            Ok(())
        })
        .build()
}

#[cfg(all(target_os = "android", feature = "role-controller"))]
pub struct KukuAndroidControllerHandle(pub tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(all(target_os = "android", feature = "role-controller"))]
fn init_android_controller_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::<tauri::Wry, ()>::new("kuku-controller")
        .setup(|app, api| {
            let handle = api.register_android_plugin(
                "com.kukuvm.remote.controller",
                "KukuControllerPlugin",
            )?;
            app.manage(KukuAndroidControllerHandle(handle));
            Ok(())
        })
        .build()
}

pub use kuku_remote::SavedHostBookmark;

pub const AUTHORIZED_SESSION_LEASE_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// 24h in-memory session authorization lease recorded whenever a GUI or MCP connection succeeds.
/// Stores zero cleartext PINs in memory: any session PIN is immediately AEAD-sealed via
/// `kuku_remote::seal_pin` (`"enc:v1:..."`) and unsealed transiently on reconnect + zeroized.
#[derive(Debug, Clone)]
pub struct AuthorizedSessionLease {
    pub host_id: String,
    pub host_name: String,
    pub host_platform: String,
    pub direct_addr: Option<String>,
    pub mesh_node: Option<kuku_proto::MeshNodeSummary>,
    pub peer_code: Option<String>,
    pub host_identity_pubkey_hex: Option<String>,
    pub sealed_session_pin: Option<String>,
    pub expires_at_ms: u64,
}

fn default_trust_mode_str() -> String {
    "trusted".into()
}

fn default_idle_timeout_mins() -> u32 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSessionView {
    pub signed_in: bool,
    pub email: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_prefs_json: Option<String>,
    #[serde(default)]
    pub cloud_url: Option<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(skip_serializing, default)]
    pub access_token: Option<String>,
    #[serde(skip_serializing, default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub lease: Option<DeviceMeshLease>,
    pub policy: EntitlementPolicy,
    #[serde(default)]
    pub cloud_online: bool,
    #[serde(default)]
    pub cloud_error: Option<String>,
    #[serde(default = "default_trust_mode_str")]
    pub trust_mode: String,
    #[serde(default = "default_idle_timeout_mins")]
    pub temp_idle_timeout_mins: u32,
}

impl Default for AccountSessionView {
    fn default() -> Self {
        Self {
            signed_in: false,
            email: None,
            display_name: None,
            avatar: None,
            client_prefs_json: None,
            cloud_url: None,
            device_id: String::new(),
            access_token: None,
            refresh_token: None,
            lease: None,
            policy: EntitlementPolicy::pioneer_free(),
            cloud_online: false,
            cloud_error: None,
            trust_mode: "trusted".into(),
            temp_idle_timeout_mins: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildFlavorInfo {
    pub app_version: String,
    pub flavor: AndroidApkFlavor,
    pub application_id: String,
    pub supports_controller_ui: bool,
    pub supports_agent_target: bool,
    pub os_platform: String,
    pub policy: EntitlementPolicy,
    #[serde(default)]
    pub is_community_build: bool,
    #[serde(default)]
    pub supports_trackpad_gestures: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectedHostView {
    pub host_id: String,
    pub host_name: String,
    pub host_platform: String,
    pub addr: String,
    pub connected: bool,
    pub transport_kind: TransportPathKind,
    pub rtt_ms: u32,
    pub policy: EntitlementPolicy,
    pub targets: Vec<RemoteTargetSummary>,
    #[serde(default)]
    pub host_app_version: Option<String>,
    #[serde(default)]
    pub supports_remote_ota: bool,
    #[serde(default)]
    pub is_lan: bool,
}

#[derive(Clone)]
pub struct HostHandoffGraceEntry {
    pub expires_at_ms: u64,
    pub handoff_token: String,
    pub preferred_endpoints: Vec<String>,
    pub monitor_id: String,
    pub prev_client: Option<Arc<KrpRemoteClient>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalPackagePreview {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub is_split_bundle: bool,
    pub split_count: usize,
    pub package_name: String,
    pub app_label: String,
    pub version_name: String,
    pub native_abis: Vec<String>,
    pub arm64_compatible: bool,
    pub is_game: bool,
    pub recommended_orientation: String,
    pub icon_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteInstallOutcome {
    pub package_name: Option<String>,
    pub detail: String,
    pub instant_dedup_hit: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuiltinKeymapSummary {
    pub id: String,
    pub name: String,
    pub binding_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingControlApprovalView {
    pub request_id: String,
    pub client_name: String,
    pub client_platform: String,
    pub peer_addr: String,
    pub is_self_hosted: bool,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveControllerSessionView {
    pub session_id: String,
    pub client_name: String,
    pub client_platform: String,
    pub peer_addr: String,
    pub is_relay: bool,
    #[serde(default)]
    pub is_lan: bool,
    pub connected_at_ms: u64,
    pub last_activity_kind: String,
    #[serde(default)]
    pub last_activity_detail: Option<String>,
    pub last_activity_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentHostStatusView {
    pub supported: bool,
    #[serde(default)]
    pub host_id: String,
    #[serde(default)]
    pub host_name: String,
    pub listening: bool,
    pub shield_paused: bool,
    pub krp_port: u16,
    #[serde(default)]
    pub hosting_remembered: bool,
    #[serde(default)]
    pub remember_hosting_state: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default)]
    pub close_to_tray: bool,
    #[serde(default)]
    pub silent_autostart: bool,
    #[serde(default)]
    pub active_controllers: Vec<ActiveControllerSessionView>,
    #[serde(default)]
    pub requires_pin: bool,
    #[serde(default)]
    pub has_static_pin: bool,
    #[serde(default)]
    pub has_custom_password: bool,
    #[serde(default)]
    pub dynamic_token_enabled: bool,
    #[serde(default)]
    pub dynamic_token: Option<String>,
    #[serde(default)]
    pub dynamic_token_expires_at_ms: u64,
    #[serde(default)]
    pub manual_approval_enabled: bool,
    #[serde(default)]
    pub require_verify_for_same_account: bool,
    #[serde(default)]
    pub self_hosted_security_enforced: bool,
    #[serde(default)]
    pub pending_approval: Option<PendingControlApprovalView>,
    #[serde(default)]
    pub restricted_settings_likely: bool,
    #[serde(default)]
    pub harmony_os_compat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harmony_os_version: Option<String>,
    #[serde(default)]
    pub screen_capture_granted: bool,
    #[serde(default)]
    pub input_control_granted: bool,
    pub bound_account_user_id: Option<String>,
    pub blackout_enabled: bool,
    pub emergency_revoked_count: u64,
    pub last_disconnect_reason: Option<String>,
    pub input_events_received: u64,
    pub launched_packages: Vec<String>,
    #[serde(default)]
    pub allow_remote_terminal: bool,
    #[serde(default)]
    pub allow_guest_power_control: bool,
    #[serde(default)]
    pub mcp_allowed: bool,
    #[serde(default)]
    pub mcp_allow_terminal_exec: bool,
    #[serde(default)]
    pub mcp_allow_file_read: bool,
    #[serde(default)]
    pub mcp_allow_file_write: bool,
    #[serde(default)]
    pub mcp_allow_screen_capture: bool,
    #[serde(default)]
    pub mcp_allow_gui_input: bool,
    #[serde(default)]
    pub active_pty_sessions: u32,
    #[serde(default)]
    pub host_identity_pubkey_hex: Option<String>,
    #[serde(default)]
    pub trusted_controller_count: usize,
    #[serde(default)]
    pub lan_only_mode: bool,
    #[serde(default)]
    pub guard_banner_mode: String,
    #[serde(default)]
    pub local_lan_ips: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameWsTicketView {
    pub port: u16,
    pub ticket: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTerminalAttachedView {
    pub summary: kuku_proto::RemoteTerminalSummary,
    pub term_num: u16,
    pub hydrate_mode: String,
    pub payload_base64: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTerminalPollView {
    pub data_base64: String,
    pub latest_offset: Option<u64>,
    pub exit_code: Option<i32>,
    pub exit_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTerminalEnvView {
    pub target_id: String,
    pub ready: bool,
    pub mux_backend: String,
    pub mux_version: Option<String>,
    pub available_shells: Vec<String>,
    pub default_shell: String,
    pub user_logged_in: bool,
    pub screen_locked: bool,
    pub access_verified: bool,
    pub supports_local_co_view: bool,
    pub os_platform: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTerminalVerifyView {
    pub target_id: String,
    pub verified: bool,
    pub attempts_used: u8,
    pub max_attempts: u8,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct StandaloneWindowBinding {
    pub slot_key: String,
    pub host_id: String,
    pub target_id: String,
    pub building: bool,
}

#[derive(Clone, Debug)]
pub struct WindowDisplaySlotBinding {
    pub slot: u16,
    pub bound_target: Arc<Mutex<Option<String>>>,
}

#[derive(Clone, Debug)]
pub struct SilentUpgradeBackoffState {
    pub failures: u32,
    pub next_allowed_at: std::time::Instant,
    pub last_udp_rebind_at: Option<std::time::Instant>,
    pub udp_rebind_failures: u32,
}

pub struct RemoteAppState {
    pub data_dir: PathBuf,
    pub device_id: String,
    pub device_pubkey_hex: String,
    pub clients: Arc<Mutex<HashMap<String, Arc<KrpRemoteClient>>>>,
    pub connect_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub silent_upgrade_backoff: Mutex<HashMap<String, SilentUpgradeBackoffState>>,
    pub standalone_windows: Mutex<HashMap<String, StandaloneWindowBinding>>,
    pub active_window_streams: Mutex<HashMap<String, String>>,
    pub window_display_slots: Mutex<HashMap<(String, String), WindowDisplaySlotBinding>>,
    pub last_net_reset_nic_hash: std::sync::atomic::AtomicU64,
    pub frame_ws_port: std::sync::atomic::AtomicU16,
    pub frame_ws_tickets: frame_ws::FrameWsTicketStore,
    pub ios_pip_gen: Arc<std::sync::atomic::AtomicU64>,
    pub mcp_http_port: std::sync::atomic::AtomicU16,
    pub mcp_engine: Mutex<Option<Arc<kuku_remote::McpAdapterEngine>>>,
    pub bookmarks: RwLock<Vec<SavedHostBookmark>>,
    pub authorized_leases: RwLock<HashMap<String, AuthorizedSessionLease>>,
    pub pending_auth_sealed_pins: Mutex<HashMap<String, (String, u64)>>,
    pub handoff_grace: Mutex<HashMap<String, HostHandoffGraceEntry>>,
    pub recently_kicked_hosts: Mutex<HashMap<String, (std::time::Instant, String)>>,
    pub startup_handoff_armed: std::sync::atomic::AtomicBool,
    pub account: RwLock<AccountSessionView>,
    pub cloud_handle: Mutex<Option<CloudMeshHandle>>,
    pub qr_challenge: Arc<Mutex<Option<qr_login::ActiveDesktopQrChallenge>>>,
    pub standby_sh_config: RwLock<Option<kuku_remote::StandbySelfHostedConfig>>,
    pub standby_sh_shutdown: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    pub pending_launch: Mutex<Option<RemoteAppLaunchUri>>,
    pub pending_packages: Mutex<Vec<String>>,
    #[allow(clippy::type_complexity)]
    pub cached_update_check:
        RwLock<Option<(String, String, kuku_remote::AppUpdateCheckView, std::time::Instant)>>,
    #[cfg(feature = "role-agent")]
    pub agent_backend: Arc<agent_host::LocalAgentHostBackend>,
}

impl RemoteAppState {
    pub fn connect_lock_for(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        if let Ok(mut g) = self.connect_locks.lock() {
            return Arc::clone(
                g.entry(key.to_owned())
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
            );
        }
        Arc::new(tokio::sync::Mutex::new(()))
    }

    pub fn record_window_stream(&self, window_label: &str, host_id: &str) {
        if let Ok(mut ws) = self.active_window_streams.lock() {
            ws.insert(window_label.to_owned(), host_id.to_owned());
        }
        if is_standalone_remote_window_label(window_label)
            && let Ok(mut wins) = self.standalone_windows.lock()
            && let Some(entry) = wins.get_mut(window_label)
            && entry.host_id.is_empty()
        {
            entry.host_id = host_id.to_owned();
        }
    }

    pub fn clear_window_stream(
        &self,
        window_label: &str,
        expected_host_id: Option<&str>,
    ) -> Option<String> {
        let mut ws = self.active_window_streams.lock().ok()?;
        if let Some(expected) = expected_host_id
            && ws.get(window_label).is_some_and(|cur| cur != expected)
        {
            return None;
        }
        ws.remove(window_label)
    }

    pub fn clear_all_streams_for_host(&self, host_id: &str) {
        if let Ok(mut ws) = self.active_window_streams.lock() {
            ws.retain(|_, h| h != host_id);
        }
        if let Ok(mut slots) = self.window_display_slots.lock() {
            slots.retain(|(_, h), _| h != host_id);
        }
    }

    fn is_live_window_label(&self, app: &AppHandle, label: &str) -> bool {
        #[cfg(mobile)]
        {
            let _ = app;
            label == "main"
        }
        #[cfg(not(mobile))]
        {
            app.get_webview_window(label).is_some()
                || self
                    .standalone_windows
                    .lock()
                    .ok()
                    .is_some_and(|m| m.get(label).is_some_and(|e| e.building))
        }
    }

    /// Resolves or allocates a per-window display stream slot (`0` primary, `1..=15` secondary)
    /// for `(window_label, host_id)` and updates its live `bound_target` when `target_id` is provided.
    pub fn resolve_or_assign_window_display_slot(
        &self,
        app: &AppHandle,
        window_label: &str,
        host_id: &str,
        target_id: Option<&str>,
        dedicated_slot: bool,
        client: Option<&KrpRemoteClient>,
    ) -> WindowDisplaySlotBinding {
        let clean_hid = host_id.trim();
        let clean_tid = target_id.map(str::trim).filter(|s| !s.is_empty());
        let Ok(mut map) = self.window_display_slots.lock() else {
            return WindowDisplaySlotBinding {
                slot: 0,
                bound_target: Arc::new(Mutex::new(clean_tid.map(str::to_owned))),
            };
        };
        map.retain(|(lbl, _), _| lbl == window_label || self.is_live_window_label(app, lbl));
        let key = (window_label.to_owned(), clean_hid.to_owned());
        if let Some(existing) = map.get(&key).cloned() {
            if let Some(tid) = clean_tid
                && let Ok(mut bt) = existing.bound_target.lock()
            {
                *bt = Some(tid.to_owned());
            }
            return existing;
        }

        let slot0_taken = map
            .iter()
            .any(|((lbl, hid), b)| hid == clean_hid && lbl != window_label && b.slot == 0);
        let slot = if !dedicated_slot && !slot0_taken {
            0
        } else {
            let used_slots: std::collections::HashSet<u16> = map
                .iter()
                .filter(|((_, hid), _)| hid == clean_hid)
                .map(|(_, b)| b.slot)
                .collect();
            client
                .zip(clean_tid)
                .map(|(c, tid)| c.allocate_or_get_target_slot(tid))
                .filter(|s| (1..=15).contains(s) && !used_slots.contains(s))
                .or_else(|| (1u16..=15).find(|s| !used_slots.contains(s)))
                .unwrap_or(1)
        };
        let bound_target = Arc::new(Mutex::new(clean_tid.map(str::to_owned)));
        let binding = WindowDisplaySlotBinding { slot, bound_target };
        map.insert(key, binding.clone());
        binding
    }

    /// Removes the display stream slot binding for `(window_label, host_id)` and returns
    /// `(removed_binding, any_other_live_window_holds_slot0)`.
    pub fn take_window_display_slot(
        &self,
        app: &AppHandle,
        window_label: &str,
        host_id: &str,
    ) -> Option<(WindowDisplaySlotBinding, bool)> {
        let clean_hid = host_id.trim();
        let mut map = self.window_display_slots.lock().ok()?;
        map.retain(|(lbl, _), _| lbl == window_label || self.is_live_window_label(app, lbl));
        let removed = map.remove(&(window_label.to_owned(), clean_hid.to_owned()))?;
        let other_slot0 = map
            .iter()
            .any(|((lbl, hid), b)| hid == clean_hid && lbl != window_label && b.slot == 0);
        Some((removed, other_slot0))
    }

    /// Detaches and unsubscribes any per-window display stream slots owned by `window_label` when
    /// that window closes or hides to tray while other windows remain connected to the same host.
    pub fn detach_window_display_slots_async(&self, app: &AppHandle, window_label: &str) {
        let detached: Vec<(String, WindowDisplaySlotBinding, bool)> = {
            let Ok(mut map) = self.window_display_slots.lock() else {
                return;
            };
            map.retain(|(lbl, _), _| lbl == window_label || self.is_live_window_label(app, lbl));
            let keys: Vec<(String, String)> = map
                .keys()
                .filter(|(lbl, _)| lbl == window_label)
                .cloned()
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(binding) = map.remove(&key) {
                    let other_slot0 = map
                        .iter()
                        .any(|((_, hid), b)| hid == &key.1 && b.slot == 0);
                    out.push((key.1, binding, other_slot0));
                }
            }
            out
        };
        for (hid, binding, other_slot0) in detached {
            let Some(cli) = self
                .clients
                .lock()
                .ok()
                .and_then(|m| m.get(&hid).cloned())
                .filter(|c| c.is_connected())
            else {
                continue;
            };
            if binding.slot >= 1 {
                if let Some(tid) = binding.bound_target.lock().ok().and_then(|g| g.clone()) {
                    let _ = cli.release_target_slot(&tid);
                }
                let slot = binding.slot;
                tauri::async_runtime::spawn(async move {
                    let _ = cli.unsubscribe_stream_slot(slot).await;
                });
            } else if !other_slot0 {
                tauri::async_runtime::spawn(async move {
                    let _ = cli.unsubscribe_stream().await;
                });
            }
        }
    }

    pub fn clear_silent_upgrade_backoff(&self, host_id: &str) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut g) = self.silent_upgrade_backoff.lock() {
            g.remove(trimmed);
        }
    }

    pub fn record_handoff_grace(
        &self,
        host_id: &str,
        handoff_token: String,
        preferred_endpoints: Vec<String>,
        monitor_id: String,
        prev_client: Option<Arc<KrpRemoteClient>>,
        ttl_ms: u64,
    ) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let now_ms = now_epoch_ms();
        if let Ok(mut map) = self.handoff_grace.lock() {
            map.retain(|_, e| e.expires_at_ms > now_ms);
            let merged_prev = prev_client
                .or_else(|| map.get(trimmed).and_then(|existing| existing.prev_client.clone()));
            map.insert(
                trimmed.to_owned(),
                HostHandoffGraceEntry {
                    expires_at_ms: now_ms.saturating_add(ttl_ms),
                    handoff_token,
                    preferred_endpoints,
                    monitor_id,
                    prev_client: merged_prev,
                },
            );
        }
    }

    pub fn attach_prev_client_to_handoff_grace(
        &self,
        host_id: &str,
        prev_client: Arc<KrpRemoteClient>,
    ) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let now_ms = now_epoch_ms();
        if let Ok(mut map) = self.handoff_grace.lock() {
            map.retain(|_, e| e.expires_at_ms > now_ms);
            if let Some(entry) = map.get_mut(trimmed) {
                if entry.prev_client.is_none() {
                    entry.prev_client = Some(prev_client);
                }
            } else {
                map.insert(
                    trimmed.to_owned(),
                    HostHandoffGraceEntry {
                        expires_at_ms: now_ms.saturating_add(15_000),
                        handoff_token: String::new(),
                        preferred_endpoints: Vec::new(),
                        monitor_id: String::new(),
                        prev_client: Some(prev_client),
                    },
                );
            }
        }
    }

    pub fn lookup_handoff_grace(&self, host_id: &str) -> Option<HostHandoffGraceEntry> {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        let now_ms = now_epoch_ms();
        let mut map = self.handoff_grace.lock().ok()?;
        map.retain(|_, e| e.expires_at_ms > now_ms);
        map.get(trimmed).cloned()
    }

    pub fn is_host_in_handoff_grace(&self, host_id: &str) -> bool {
        self.lookup_handoff_grace(host_id).is_some()
    }

    pub fn clear_handoff_grace(&self, host_id: &str) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut map) = self.handoff_grace.lock() {
            map.remove(trimmed);
        }
    }

    pub fn clear_all_handoff_grace(&self) {
        if let Ok(mut map) = self.handoff_grace.lock() {
            map.clear();
        }
    }

    pub fn record_recently_kicked_host(&self, host_id: &str, reason: &str) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        if let Ok(mut map) = self.recently_kicked_hosts.lock() {
            map.retain(|_, (ts, _)| now.saturating_duration_since(*ts).as_millis() < 6_000);
            map.insert(trimmed.to_owned(), (now, reason.to_owned()));
        }
    }

    pub fn clear_recently_kicked_host(&self, host_id: &str) {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut map) = self.recently_kicked_hosts.lock() {
            map.remove(trimmed);
        }
    }

    pub fn active_kicked_host_reason(&self, host_id: &str) -> Option<String> {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        let now = std::time::Instant::now();
        let mut map = self.recently_kicked_hosts.lock().ok()?;
        map.retain(|_, (ts, _)| now.saturating_duration_since(*ts).as_millis() < 5_500);
        map.get(trimmed).map(|(_, reason)| reason.clone())
    }

    /// Stages a user-submitted interactive auth PIN (immediately AEAD-sealed via `seal_pin`) for up
    /// to 2 minutes so the awaiting connection task can record it in `AuthorizedSessionLease`.
    pub fn stage_pending_auth_pin(
        &self,
        attempt_id: Option<&str>,
        host_id: Option<&str>,
        raw_pin: &str,
    ) {
        let trimmed = raw_pin.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(sealed) = kuku_remote::seal_pin(&self.data_dir, trimmed) else {
            return;
        };
        if sealed.is_empty() {
            return;
        }
        let now_ms = now_epoch_ms();
        let exp = now_ms.saturating_add(120_000);
        if let Ok(mut map) = self.pending_auth_sealed_pins.lock() {
            map.retain(|_, (_, expires)| *expires > now_ms);
            if let Some(hid) = host_id.map(str::trim).filter(|s| !s.is_empty()) {
                map.insert(format!("host:{hid}"), (sealed.clone(), exp));
            }
            if let Some(aid) = attempt_id.map(str::trim).filter(|s| !s.is_empty()) {
                map.insert(format!("attempt:{aid}"), (sealed, exp));
            }
        }
    }

    fn take_staged_pending_sealed_pin(&self, host_id: &str) -> Option<String> {
        let trimmed = host_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        let now_ms = now_epoch_ms();
        let mut map = self.pending_auth_sealed_pins.lock().ok()?;
        map.retain(|_, (_, expires)| *expires > now_ms);
        map.remove(&format!("host:{trimmed}")).map(|(s, _)| s)
    }

    /// Records or refreshes a 24h `AuthorizedSessionLease` for `client.host_id` with AEAD-sealed PIN.
    pub fn record_authorized_session_lease(
        &self,
        client: &KrpRemoteClient,
        direct_addr: Option<String>,
        mesh_node: Option<kuku_proto::MeshNodeSummary>,
        peer_code: Option<String>,
        raw_pin: Option<&str>,
    ) {
        let hid = client.host_id.trim();
        if hid.is_empty() {
            return;
        }
        let now_ms = now_epoch_ms();
        let fresh_sealed_pin = raw_pin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|p| kuku_remote::seal_pin(&self.data_dir, p).ok())
            .filter(|s| !s.is_empty())
            .or_else(|| self.take_staged_pending_sealed_pin(hid));

        let clean_direct = direct_addr
            .or_else(|| {
                let a = client.addr.trim();
                if !a.is_empty()
                    && !a.starts_with("relay://")
                    && !a.starts_with("ws://")
                    && !a.starts_with("wss://")
                {
                    Some(a.to_owned())
                } else {
                    None
                }
            });
        let derived_code = peer_code.or_else(|| Some(kuku_proto::derive_peer_code(hid)));

        if let Ok(mut map) = self.authorized_leases.write() {
            map.retain(|_, l| l.expires_at_ms > now_ms);
            let prev = map.remove(hid);
            let merged_sealed = if client.trusted_device_enrolled {
                // Enrolled Ed25519 controller identity supersedes transient dynamic tokens; preserve
                // static sealed PIN only if explicitly provided or previously stored.
                fresh_sealed_pin.or_else(|| prev.as_ref().and_then(|p| p.sealed_session_pin.clone()))
            } else {
                fresh_sealed_pin.or_else(|| prev.as_ref().and_then(|p| p.sealed_session_pin.clone()))
            };
            let lease = AuthorizedSessionLease {
                host_id: hid.to_owned(),
                host_name: client.current_host_name(),
                host_platform: client.host_platform.clone(),
                direct_addr: clean_direct.or_else(|| prev.as_ref().and_then(|p| p.direct_addr.clone())),
                mesh_node: mesh_node.or_else(|| prev.as_ref().and_then(|p| p.mesh_node.clone())),
                peer_code: derived_code.or_else(|| prev.as_ref().and_then(|p| p.peer_code.clone())),
                host_identity_pubkey_hex: client
                    .host_identity_pubkey_hex
                    .clone()
                    .or_else(|| prev.as_ref().and_then(|p| p.host_identity_pubkey_hex.clone())),
                sealed_session_pin: merged_sealed,
                expires_at_ms: now_ms.saturating_add(AUTHORIZED_SESSION_LEASE_TTL_MS),
            };
            map.insert(hid.to_owned(), lease);
        }
    }

    pub fn lookup_authorized_session_lease(&self, host_ref: &str) -> Option<AuthorizedSessionLease> {
        let trimmed = host_ref.trim();
        if trimmed.is_empty() {
            return None;
        }
        let clean_digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
        let now_ms = now_epoch_ms();
        let mut map = self.authorized_leases.write().ok()?;
        map.retain(|_, l| l.expires_at_ms > now_ms);
        if let Some(exact) = map.get(trimmed) {
            return Some(exact.clone());
        }
        map.values()
            .find(|l| {
                l.direct_addr.as_deref() == Some(trimmed)
                    || (!clean_digits.is_empty()
                        && clean_digits.len() == 9
                        && l.peer_code.as_deref() == Some(clean_digits.as_str()))
            })
            .cloned()
    }

    pub fn unseal_lease_pin(&self, lease: &AuthorizedSessionLease) -> Option<String> {
        let sealed = lease.sealed_session_pin.as_deref()?;
        kuku_remote::open_pin(&self.data_dir, sealed)
            .ok()
            .map(|(plain, _)| plain)
            .filter(|s| !s.is_empty())
    }

    pub fn remove_authorized_session_lease(&self, host_id: &str) {
        if let Ok(mut map) = self.authorized_leases.write() {
            map.remove(host_id.trim());
        }
    }

    pub fn clear_authorized_session_leases(&self) {
        if let Ok(mut map) = self.authorized_leases.write() {
            map.clear();
        }
        if let Ok(mut staged) = self.pending_auth_sealed_pins.lock() {
            staged.clear();
        }
    }

    /// Returns `true` when active MCP sessions or E2EE port tunnels require keeping the underlying
    /// KRP socket alive even when a GUI window explicitly requests disconnection on close.
    pub fn should_preserve_client_for_background_services(
        &self,
        host_id: &str,
        client: &KrpRemoteClient,
    ) -> bool {
        if !client.list_local_port_forwards().is_empty() {
            return true;
        }
        self.mcp_engine
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .is_some_and(|eng| eng.has_active_bound_session(host_id))
    }

    /// Returns `true` when closing a GUI video window should only unsubscribe video (0% GPU capture)
    /// while keeping the underlying KRP socket alive per user preference, active MCP sessions, or E2EE port tunnels!
    pub fn should_preserve_client_on_window_close(
        &self,
        host_id: &str,
        client: &KrpRemoteClient,
    ) -> bool {
        if load_ui_preferences(&self.data_dir).keep_connection_on_stage_exit {
            return true;
        }
        self.should_preserve_client_for_background_services(host_id, client)
    }

    pub fn has_any_other_window_viewing_host(
        &self,
        app: &AppHandle,
        host_id: &str,
        excluding_label: Option<&str>,
    ) -> bool {
        #[cfg(mobile)]
        {
            let _ = (app, host_id, excluding_label);
            false
        }
        #[cfg(not(mobile))]
        {
            if let Ok(mut wins) = self.standalone_windows.lock() {
                wins.retain(|lbl, e| e.building || app.get_webview_window(lbl).is_some());
                if wins.iter().any(|(lbl, e)| {
                    excluding_label != Some(lbl.as_str()) && e.host_id == host_id
                }) {
                    return true;
                }
            }
            if excluding_label != Some("main") {
                let main_subscribed = self
                    .active_window_streams
                    .lock()
                    .ok()
                    .is_some_and(|ws| ws.get("main").is_some_and(|h| h == host_id));
                if main_subscribed {
                    let main_visible = app
                        .get_webview_window("main")
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    if main_visible {
                        return true;
                    }
                }
            }
            false
        }
    }
}

fn load_or_init_device_id(data_dir: &Path) -> String {
    let f = data_dir.join("device-id.txt");
    if let Ok(s) = fs::read_to_string(&f) {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    let fresh = format!("kcremote-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let _ = fs::write(&f, &fresh);
    fresh
}

fn load_or_init_device_pubkey_hex(data_dir: &Path) -> String {
    if let Ok(kp) = kuku_remote::HostIdentityKeypair::load_or_generate(data_dir) {
        return kp.pubkey_hex();
    }
    kuku_remote::HostIdentityKeypair::generate_ephemeral().pubkey_hex()
}

impl Default for RemoteAppState {
    fn default() -> Self {
        Self::with_data_dir(resolve_remote_data_dir())
    }
}

impl RemoteAppState {
    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        Self::with_data_dir_opts(data_dir, true)
    }

    /// Headless `--mcp` constructor: loads saved account/bookmarks without registering a duplicate
    /// controller-only Cloud Mesh node (`krp_port: 0, targets: []`) that would overwrite the GUI's
    /// live host presence.
    pub fn with_data_dir_headless_mcp(data_dir: PathBuf) -> Self {
        Self::with_data_dir_opts(data_dir, false)
    }

    fn with_data_dir_opts(data_dir: PathBuf, publish_cloud_mesh: bool) -> Self {
        let _ = fs::create_dir_all(&data_dir);
        mcp::sync_mcp_gateway_enabled_from_disk(&data_dir);
        kuku_remote::init_network_profile_cache(&data_dir);
        let _ = kuku_remote::init_global_controller_identity(&data_dir);
        kuku_remote::init_global_pinned_hosts(&data_dir);
        let device_id = load_or_init_device_id(&data_dir);
        let device_pubkey_hex = load_or_init_device_pubkey_hex(&data_dir);
        let bookmarks = load_bookmarks(&data_dir);
        let mut account = load_account(&data_dir);
        let mut cloud_handle = None;

        #[cfg(feature = "role-agent")]
        let agent_backend = Arc::new(agent_host::LocalAgentHostBackend::new(
            device_id.clone(),
            resolve_local_device_name(&data_dir),
            current_os_label().to_owned(),
            data_dir.join("staging"),
            account.lease.as_ref().map(|l| l.user_id.clone()),
        ));
        #[cfg(feature = "role-agent")]
        let startup_handoff_armed = agent_backend.load_and_arm_startup_handoff();
        #[cfg(not(feature = "role-agent"))]
        let startup_handoff_armed = false;

        let defer_controller_cloud_mesh = {
            #[cfg(all(feature = "role-agent", not(mobile)))]
            {
                startup_handoff_armed || agent_backend.should_auto_restore_hosting()
            }
            #[cfg(all(feature = "role-agent", mobile))]
            {
                startup_handoff_armed
            }
            #[cfg(not(feature = "role-agent"))]
            {
                false
            }
        };

        let ui_prefs_boot = load_ui_preferences(&data_dir);
        kuku_remote::set_prefer_official_relay_only(ui_prefs_boot.prefer_official_relay_only);
        let standby_sh_config = kuku_remote::load_standby_self_hosted(&data_dir);
        let _has_self_hosted = standby_sh_config.is_some()
            || !kuku_remote::load_self_hosted_relays(&data_dir).is_empty();
        #[cfg(feature = "role-agent")]
        agent_backend.set_self_hosted_enforced(_has_self_hosted);
        let standby_sh_shutdown = None;

        // Temporary device sessions MUST never survive an app close / restart!
        if account.trust_mode == "temporary" {
            kuku_remote::clear_cloud_session(&data_dir);
            account = AccountSessionView::default();
            save_account(&data_dir, &account);
        }

        if let Some(persisted) = load_cloud_session(&data_dir) {
            let refresh_opt = Some(persisted.refresh_token.clone()).filter(|s| !s.is_empty());
            if persisted.lease.is_valid_at(now_epoch_ms()) {
                account.signed_in = true;
                account.email = Some(persisted.lease.email.clone());
                account.cloud_url = Some(persisted.cloud_base_url.clone());
                account.device_id = device_id.clone();
                account.access_token = Some(persisted.access_token.clone());
                account.refresh_token = refresh_opt;
                account.policy = persisted.lease.policy.clone();
                if account.policy.plan_id == "pioneer_free" {
                    let latest = EntitlementPolicy::pioneer_free();
                    account.policy.max_wan_fps = account.policy.max_wan_fps.max(latest.max_wan_fps);
                    account.policy.max_stream_bitrate_kbps = account
                        .policy
                        .max_stream_bitrate_kbps
                        .max(latest.max_stream_bitrate_kbps);
                    account.policy.relay_rate_limit_kbps = account
                        .policy
                        .relay_rate_limit_kbps
                        .max(latest.relay_rate_limit_kbps);
                }
                account.lease = Some(persisted.lease.clone());

                #[cfg(feature = "role-agent")]
                agent_backend.set_bound_user_id(Some(persisted.lease.user_id.clone()));

                // Local host mode is OFF by default on startup (anti-spy safety): register in
                // controller-only mode until the user completes required OS permissions and
                // explicitly enables local host mode in Security Center.
                let reg = kuku_proto::MeshDeviceRegistration {
                    device_id: device_id.clone(),
                    display_name: resolve_local_device_name(&data_dir),
                    os_platform: current_os_label().to_owned(),
                    node_kind: crate::commands::current_node_kind(),
                    apk_flavor: Some(active_apk_flavor()),
                    public_key_hex: device_pubkey_hex.clone(),
                    krp_port: 0,
                    lan_addrs: Vec::new(),
                    wan_addrs: Vec::new(),
                    requires_pin: {
                        #[cfg(feature = "role-agent")]
                        {
                            agent_backend.requires_pin()
                        }
                        #[cfg(not(feature = "role-agent"))]
                        {
                            false
                        }
                    },
                    targets: Vec::new(),
                };
                #[cfg(feature = "role-agent")]
                let lan_only_boot = agent_backend.is_lan_only_mode();
                #[cfg(not(feature = "role-agent"))]
                let lan_only_boot = false;
                if publish_cloud_mesh && !defer_controller_cloud_mesh && !lan_only_boot {
                    cloud_handle = Some(spawn_cloud_mesh_agent(
                        persisted.cloud_base_url,
                        persisted.access_token,
                        reg,
                        account.policy.clone(),
                        None,
                    ));
                }
            } else if refresh_opt.is_some() {
                // Keep URL + refresh_token so client can refresh expired lease automatically.
                account.signed_in = false;
                account.email = Some(persisted.lease.email.clone());
                account.cloud_url = Some(persisted.cloud_base_url.clone());
                account.device_id = device_id.clone();
                account.refresh_token = refresh_opt;
            }
        }

        #[cfg(feature = "role-agent")]
        if account.lease.is_none()
            && let Some(ref sh_cfg) = standby_sh_config {
                let key = sh_cfg.access_token.as_deref().map(str::trim).unwrap_or("");
                if !key.is_empty() {
                    agent_backend.set_bound_user_id(Some(kuku_proto::private_node_scope_id(Some(key))));
                }
            }

        Self {
            data_dir,
            device_id,
            device_pubkey_hex,
            clients: Arc::new(Mutex::new(HashMap::new())),
            connect_locks: Mutex::new(HashMap::new()),
            silent_upgrade_backoff: Mutex::new(HashMap::new()),
            standalone_windows: Mutex::new(HashMap::new()),
            active_window_streams: Mutex::new(HashMap::new()),
            window_display_slots: Mutex::new(HashMap::new()),
            last_net_reset_nic_hash: std::sync::atomic::AtomicU64::new(
                commands::compute_local_nic_hash_uncached(),
            ),
            frame_ws_port: std::sync::atomic::AtomicU16::new(0),
            frame_ws_tickets: frame_ws::FrameWsTicketStore::new(),
            ios_pip_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            mcp_http_port: std::sync::atomic::AtomicU16::new(0),
            mcp_engine: Mutex::new(None),
            bookmarks: RwLock::new(bookmarks),
            authorized_leases: RwLock::new(HashMap::new()),
            pending_auth_sealed_pins: Mutex::new(HashMap::new()),
            handoff_grace: Mutex::new(HashMap::new()),
            recently_kicked_hosts: Mutex::new(HashMap::new()),
            startup_handoff_armed: std::sync::atomic::AtomicBool::new(startup_handoff_armed),
            account: RwLock::new(account),
            cloud_handle: Mutex::new(cloud_handle),
            qr_challenge: Arc::new(Mutex::new(None)),
            standby_sh_config: RwLock::new(standby_sh_config),
            standby_sh_shutdown: Mutex::new(standby_sh_shutdown),
            pending_launch: Mutex::new(None),
            pending_packages: Mutex::new(Vec::new()),
            cached_update_check: RwLock::new(None),
            #[cfg(feature = "role-agent")]
            agent_backend,
        }
    }
}

pub fn active_apk_flavor() -> AndroidApkFlavor {
    if cfg!(all(feature = "role-controller", feature = "role-agent")) {
        AndroidApkFlavor::Full
    } else if cfg!(feature = "role-agent") {
        AndroidApkFlavor::Agent
    } else {
        AndroidApkFlavor::Controller
    }
}

pub(crate) fn current_os_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "unknown"
    }
}

pub(crate) fn detect_local_device_name() -> String {
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn kuku_ios_get_device_name() -> *mut std::ffi::c_char;
            fn kuku_ios_free_str(ptr: *mut std::ffi::c_char);
        }
        let raw = unsafe { kuku_ios_get_device_name() };
        if !raw.is_null() {
            let name = unsafe { std::ffi::CStr::from_ptr(raw) }
                .to_string_lossy()
                .trim()
                .to_owned();
            unsafe { kuku_ios_free_str(raw) };
            if !name.is_empty() {
                return if name.contains('(') {
                    name
                } else {
                    format!("{name} (iOS)")
                };
            }
        }
    }
    #[cfg(target_os = "android")]
    {
        for prop in [
            "ro.product.marketname",
            "ro.config.marketing_name",
            "ro.product.model",
        ] {
            if let Ok(out) = std::process::Command::new("getprop").arg(prop).output() {
                let model = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !model.is_empty() && !model.eq_ignore_ascii_case("unknown") {
                    return if model.contains('(') {
                        model
                    } else {
                        format!("{model} (Android)")
                    };
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
        {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !name.is_empty() {
                return format!("{name} (macOS)");
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(name) = std::env::var("COMPUTERNAME") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return format!("{trimmed} (Windows)");
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(raw_hn) = fs::read_to_string("/etc/hostname") {
            let hn = raw_hn.trim();
            if !hn.is_empty() {
                return format!("{hn} (Linux)");
            }
        }
    }
    let pretty_os = match current_os_label() {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        "ios" => "iOS",
        "android" => "Android",
        other => other,
    };
    if let Ok(name) = std::env::var("HOSTNAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return if trimmed.contains('(') {
                trimmed.to_owned()
            } else {
                format!("{trimmed} ({pretty_os})")
            };
        }
    }
    format!("KuKu Remote ({pretty_os})")
}

pub(crate) fn sanitize_custom_device_name(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub(crate) fn resolve_local_device_name(data_dir: &Path) -> String {
    let custom_file = data_dir.join("device-name.txt");
    if let Ok(raw) = fs::read_to_string(&custom_file)
        && let Some(custom) = sanitize_custom_device_name(Some(&raw)) {
            return custom;
        }
    detect_local_device_name()
}

pub(crate) fn persist_local_device_name(data_dir: &Path, custom: Option<&str>) -> String {
    let custom_file = data_dir.join("device-name.txt");
    match sanitize_custom_device_name(custom) {
        Some(clean) => {
            let _ = fs::write(&custom_file, &clean);
            clean
        }
        None => {
            let _ = fs::remove_file(&custom_file);
            detect_local_device_name()
        }
    }
}

pub(crate) fn resolve_remote_data_dir() -> PathBuf {
    kuku_remote::resolve_remote_data_dir()
}

pub(crate) fn load_bookmarks(data_dir: &Path) -> Vec<SavedHostBookmark> {
    kuku_remote::load_saved_host_bookmarks(data_dir)
}

pub(crate) fn save_bookmarks(data_dir: &Path, list: &[SavedHostBookmark]) {
    kuku_remote::save_saved_host_bookmarks(data_dir, list);
}

fn load_account(data_dir: &Path) -> AccountSessionView {
    kuku_remote::init_cloud_authority_cache_dir(data_dir);
    let acc: AccountSessionView = fs::read_to_string(data_dir.join("account.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    kuku_remote::set_active_cloud_lease(acc.lease.clone());
    acc
}

pub(crate) fn save_account(data_dir: &Path, acc: &AccountSessionView) {
    kuku_remote::init_cloud_authority_cache_dir(data_dir);
    kuku_remote::set_active_cloud_lease(acc.lease.clone());
    if let Ok(json) = serde_json::to_string_pretty(acc) {
        let _ = fs::write(data_dir.join("account.json"), json);
    }
}

fn ui_pref_default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPreferencesView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default)]
    pub prefer_official_relay_only: bool,
    #[serde(default = "ui_pref_default_true")]
    pub keep_connection_on_stage_exit: bool,
    #[serde(default = "ui_pref_default_true")]
    pub mobile_auto_pip_on_background: bool,
}

impl Default for UiPreferencesView {
    fn default() -> Self {
        Self {
            language: None,
            theme: None,
            prefer_official_relay_only: false,
            keep_connection_on_stage_exit: true,
            mobile_auto_pip_on_background: true,
        }
    }
}

fn sanitize_pref_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(crate) fn load_ui_preferences(data_dir: &Path) -> UiPreferencesView {
    fs::read_to_string(data_dir.join("ui_preferences.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_ui_preferences(
    data_dir: &Path,
    language: Option<&str>,
    theme: Option<&str>,
    prefer_official_relay_only: Option<bool>,
    keep_connection_on_stage_exit: Option<bool>,
    mobile_auto_pip_on_background: Option<bool>,
) -> UiPreferencesView {
    let mut prefs = load_ui_preferences(data_dir);
    if let Some(lang) = language.and_then(sanitize_pref_token) {
        prefs.language = Some(lang);
    }
    if let Some(th) = theme.and_then(sanitize_pref_token) {
        prefs.theme = Some(th);
    }
    if let Some(flag) = prefer_official_relay_only {
        prefs.prefer_official_relay_only = flag;
        kuku_remote::set_prefer_official_relay_only(flag);
    }
    if let Some(keep_conn) = keep_connection_on_stage_exit {
        prefs.keep_connection_on_stage_exit = keep_conn;
    }
    if let Some(auto_pip) = mobile_auto_pip_on_background {
        prefs.mobile_auto_pip_on_background = auto_pip;
    }
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let tmp = data_dir.join("ui_preferences.json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, data_dir.join("ui_preferences.json"));
        }
    }
    prefs
}

pub(crate) fn get_client(
    state: &RemoteAppState,
    host_id: &str,
) -> Result<Arc<KrpRemoteClient>, String> {
    let mut map = state
        .clients
        .lock()
        .map_err(|_| "clients lock poisoned".to_owned())?;
    let Some(client) = map.get(host_id).cloned() else {
        return Err(format!("host '{host_id}' is not connected"));
    };
    if !client.is_connected() {
        map.remove(host_id);
        return Err(format!("host '{host_id}' disconnected"));
    }
    Ok(client)
}

pub(crate) fn is_standalone_remote_window_label(label: &str) -> bool {
    label.starts_with("remote-") || label.starts_with("vm-")
}

#[cfg(not(mobile))]
static NEXT_DESKTOP_WIN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(not(mobile))]
static SETTINGS_WIN_LABEL: std::sync::LazyLock<Mutex<(Option<String>, bool)>> =
    std::sync::LazyLock::new(|| Mutex::new((None, false)));

#[cfg(not(mobile))]
type RecentDropRecord = (Vec<String>, std::time::Instant);

#[cfg(not(mobile))]
type RecentDropMap = HashMap<String, RecentDropRecord>;

#[cfg(not(mobile))]
static RECENT_NATIVE_FILE_DROPS: std::sync::LazyLock<Mutex<RecentDropMap>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(target_os = "windows")]
static WIRED_UIPI_HWNDS: std::sync::LazyLock<Mutex<std::collections::HashSet<isize>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

#[cfg(not(mobile))]
fn should_emit_deduped_file_drop(window_label: &str, paths: &[String]) -> bool {
    if paths.is_empty() {
        return true;
    }
    let mut normalized: Vec<String> = paths
        .iter()
        .map(|p| {
            if cfg!(target_os = "windows") {
                p.trim().replace('/', "\\").to_ascii_lowercase()
            } else {
                p.trim().to_owned()
            }
        })
        .collect();
    normalized.sort();
    let now = std::time::Instant::now();
    let Ok(mut map) = RECENT_NATIVE_FILE_DROPS.lock() else {
        return true;
    };
    map.retain(|_, (_, ts)| now.saturating_duration_since(*ts).as_millis() < 2_000);
    if let Some((prev_paths, prev_ts)) = map.get(window_label)
        && now.saturating_duration_since(*prev_ts).as_millis() <= 150
        && *prev_paths == normalized
    {
        return false;
    }
    map.insert(window_label.to_owned(), (normalized, now));
    true
}

#[cfg(not(mobile))]
fn attach_window_uipi_file_drop(win: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        if let Ok(hwnd) = win.hwnd() {
            let hwnd_isize = hwnd.0 as isize;
            if hwnd_isize != 0
                && WIRED_UIPI_HWNDS
                    .lock()
                    .ok()
                    .is_some_and(|mut s| s.insert(hwnd_isize))
            {
                let win_clone = win.clone();
                let label = win.label().to_owned();
                crate::desktop_host::enable_window_uipi_file_drop(
                    hwnd_isize,
                    move |paths, x, y| {
                        if paths.is_empty() || !should_emit_deduped_file_drop(&label, &paths) {
                            return;
                        }
                        let payload = serde_json::json!({
                            "kind": "drop",
                            "paths": paths,
                            "x": x as f64,
                            "y": y as f64,
                        });
                        let _ = win_clone.emit_to(&label, "kuku://native-drag-drop", payload);
                    },
                );
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = win;
    }
}

#[cfg(not(mobile))]
pub(crate) fn safely_close_webview_window(win: tauri::WebviewWindow) {
    #[cfg(target_os = "macos")]
    if win.is_fullscreen().unwrap_or(false) {
        let _ = win.set_fullscreen(false);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(380)).await;
            let _ = win.hide();
            let _ = win.close();
        });
        return;
    }
    let _ = win.hide();
    let _ = win.close();
}

pub(crate) fn close_remote_windows_for_host(app: &AppHandle, host_id: &str) {
    #[cfg(mobile)]
    {
        let _ = (app, host_id);
    }
    #[cfg(not(mobile))]
    {
        let mut labels_to_close = Vec::new();
        if let Some(st) = app.try_state::<RemoteAppState>() {
            st.clear_all_streams_for_host(host_id);
            if let Ok(mut map) = st.standalone_windows.lock() {
                map.retain(|lbl, entry| {
                    if entry.host_id == host_id {
                        labels_to_close.push(lbl.clone());
                        false
                    } else {
                        true
                    }
                });
            }
        }
        for lbl in labels_to_close {
            if let Some(win) = app.get_webview_window(&lbl) {
                safely_close_webview_window(win);
            }
        }
    }
}

pub(crate) fn untrack_remote_vm_window(
    app: &AppHandle,
    label: &str,
) -> Option<(String, String, bool)> {
    #[cfg(mobile)]
    {
        let _ = (app, label);
        None
    }
    #[cfg(not(mobile))]
    {
        let st = app.try_state::<RemoteAppState>()?;
        st.detach_window_display_slots_async(app, label);
        let stream_hid = st.clear_window_stream(label, None);
        let removed_entry = st
            .standalone_windows
            .lock()
            .ok()
            .and_then(|mut map| map.remove(label));
        let host_id = removed_entry
            .as_ref()
            .map(|e| e.host_id.clone())
            .filter(|s| !s.is_empty())
            .or(stream_hid)?;
        let target_id = removed_entry.map(|e| e.target_id).unwrap_or_default();
        let other_viewing = st.has_any_other_window_viewing_host(app, &host_id, Some(label));
        Some((host_id, target_id, other_viewing))
    }
}

#[cfg(not(mobile))]
fn on_standalone_remote_window_closed(app: &AppHandle, label: &str) {
    let Some((host_id, _target_id, other_viewing)) = untrack_remote_vm_window(app, label) else {
        return;
    };
    if other_viewing {
        return;
    }
    if let Some(st) = app.try_state::<RemoteAppState>() {
        st.clear_all_streams_for_host(&host_id);
        let existing_cli = st
            .clients
            .lock()
            .ok()
            .and_then(|map| map.get(&host_id).cloned());
        if let Some(cli) = existing_cli
            && st.should_preserve_client_on_window_close(&host_id, &cli)
        {
            // Keep E2EE KRP session alive for active MCP session / local TCP port tunnels while
            // dropping remote GPU screen capture to 0%!
            tauri::async_runtime::spawn(async move {
                let _ = cli.unsubscribe_stream().await;
            });
            return;
        }
        let removed_client = st
            .clients
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&host_id));
        if let Some(c) = removed_client {
            c.disconnect();
            let _ = app.emit(
                "remote-host-manually-disconnected",
                serde_json::json!({ "host_id": host_id }),
            );
        }
    }
}

pub(crate) fn spawn_standalone_remote_window(
    app: &AppHandle,
    launch: &RemoteAppLaunchUri,
) -> Result<(), String> {
    #[cfg(mobile)]
    {
        if let Ok(mut slot) = app.state::<RemoteAppState>().pending_launch.lock() {
            *slot = Some(launch.clone());
        }
        let _ = app.emit("remote-launch-uri", launch);
        Ok(())
    }
    #[cfg(not(mobile))]
    {
        let clean_host: String = launch
            .host
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let clean_target: String = launch
            .target
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let clean_pkg: String = launch
            .package_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slot_key = format!("standalone::{}::{}::{}", launch.host, launch.target, clean_pkg);
        let st = app
            .try_state::<RemoteAppState>()
            .ok_or_else(|| "application state not initialized".to_owned())?;
        let mut stale_to_close: Vec<String> = Vec::new();
        let label = {
            let mut map = st
                .standalone_windows
                .lock()
                .map_err(|_| "standalone window lock poisoned".to_owned())?;
            map.retain(|lbl, e| e.building || app.get_webview_window(lbl).is_some());
            if let Some((existing_lbl, existing_entry)) = map
                .iter()
                .find(|(_, e)| {
                    e.slot_key == slot_key
                        || (!launch.host.is_empty()
                            && e.host_id == launch.host
                            && e.target_id == launch.target)
                })
                .map(|(k, v)| (k.clone(), v.clone()))
            {
                if existing_entry.building {
                    return Ok(());
                }
                if let Some(win) = app.get_webview_window(&existing_lbl) {
                    drop(map);
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                    return Ok(());
                }
                stale_to_close.push(existing_lbl.clone());
                map.remove(&existing_lbl);
            }
            let seq = NEXT_DESKTOP_WIN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let next_label =
                format!("remote-standalone-{clean_host}-{clean_target}-{clean_pkg}-{seq}");
            map.insert(
                next_label.clone(),
                StandaloneWindowBinding {
                    slot_key,
                    host_id: launch.host.clone(),
                    target_id: launch.target.clone(),
                    building: true,
                },
            );
            next_label
        };
        for stale_lbl in stale_to_close {
            if let Some(win) = app.get_webview_window(&stale_lbl) {
                safely_close_webview_window(win);
            }
        }

        let ori = launch.orientation.as_deref().unwrap_or("portrait");
        let (w, h) = if ori == "landscape" {
            (1060.0, 630.0)
        } else {
            (430.0, 810.0)
        };
        let title = launch
            .title
            .clone()
            .unwrap_or_else(|| launch.package_name.clone());
        let query = format!(
            "index.html?view=standalone&uri={}",
            percent_encode(&launch.to_scheme_url())
        );

        let res = WebviewWindowBuilder::new(app, label.clone(), WebviewUrl::App(query.into()))
            .title(title)
            .inner_size(w, h)
            .min_inner_size(320.0, 480.0)
            .resizable(true)
            .build()
            .map(|win| {
                attach_window_uipi_file_drop(&win);
            })
            .map_err(|e| e.to_string());
        if let Ok(mut map) = st.standalone_windows.lock() {
            if res.is_ok() {
                if let Some(entry) = map.get_mut(&label) {
                    entry.building = false;
                }
            } else {
                map.remove(&label);
            }
        }
        res
    }
}

pub(crate) fn spawn_settings_window(app: &AppHandle, title: &str) -> Result<(), String> {
    #[cfg(mobile)]
    {
        let _ = (app, title);
        Ok(())
    }
    #[cfg(not(mobile))]
    {
        let label = {
            let mut guard = SETTINGS_WIN_LABEL
                .lock()
                .map_err(|_| "settings window lock poisoned".to_owned())?;
            if guard.1 {
                return Ok(());
            }
            if let Some(existing_lbl) = guard.0.clone()
                && let Some(win) = app.get_webview_window(&existing_lbl) {
                    drop(guard);
                    let _ = win.set_title(title);
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                    return Ok(());
                }
            let seq = NEXT_DESKTOP_WIN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let next_lbl = format!("settings-{seq}");
            *guard = (Some(next_lbl.clone()), true);
            next_lbl
        };

        let res = WebviewWindowBuilder::new(
            app,
            label.clone(),
            WebviewUrl::App("index.html?view=settings".into()),
        )
        .title(title)
        .inner_size(840.0, 620.0)
        .min_inner_size(640.0, 480.0)
        .resizable(true)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string());
        if let Ok(mut guard) = SETTINGS_WIN_LABEL.lock() {
            if res.is_ok() {
                *guard = (Some(label), false);
            } else {
                *guard = (None, false);
            }
        }
        res
    }
}

/// Spawns or focuses a standalone remote desktop/VM window (`remote-vm-*`).
/// Returns `Ok(true)` if a brand-new window was spawned, or `Ok(false)` if an existing live
/// window for `(host_id, target_id)` was focused in place.
pub(crate) fn spawn_vm_remote_window(
    app: &AppHandle,
    host_id: &str,
    target_id: &str,
    title: &str,
    width: u32,
    height: u32,
    dedicated_slot: bool,
) -> Result<bool, String> {
    #[cfg(mobile)]
    {
        let _ = (app, host_id, target_id, title, width, height, dedicated_slot);
        Ok(false)
    }
    #[cfg(not(mobile))]
    {
        let clean_host: String = host_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let clean_target: String = target_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slot_key = format!("vm::{host_id}::{target_id}");
        let st = app
            .try_state::<RemoteAppState>()
            .ok_or_else(|| "application state not initialized".to_owned())?;
        let mut stale_to_close: Vec<String> = Vec::new();
        let label = {
            let mut map = st
                .standalone_windows
                .lock()
                .map_err(|_| "remote window lock poisoned".to_owned())?;
            map.retain(|lbl, e| e.building || app.get_webview_window(lbl).is_some());
            if let Some((existing_lbl, existing_entry)) = map
                .iter()
                .find(|(_, e)| {
                    e.slot_key == slot_key
                        || (e.host_id == host_id && e.target_id == target_id)
                })
                .map(|(k, v)| (k.clone(), v.clone()))
            {
                if existing_entry.building {
                    return Ok(false);
                }
                if let Some(win) = app.get_webview_window(&existing_lbl) {
                    drop(map);
                    let _ = win.set_title(title);
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                    return Ok(false);
                }
                stale_to_close.push(existing_lbl.clone());
                map.remove(&existing_lbl);
            }
            let seq = NEXT_DESKTOP_WIN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let next_lbl = format!("remote-vm-{clean_host}-{clean_target}-{seq}");
            map.insert(
                next_lbl.clone(),
                StandaloneWindowBinding {
                    slot_key,
                    host_id: host_id.to_owned(),
                    target_id: target_id.to_owned(),
                    building: true,
                },
            );
            next_lbl
        };
        for stale_lbl in stale_to_close {
            if let Some(win) = app.get_webview_window(&stale_lbl) {
                safely_close_webview_window(win);
            }
        }

        let is_landscape = width >= height;
        let (w, h) = if is_landscape {
            (1200.0, 713.0)
        } else {
            (432.0, 820.0)
        };
        let query = if dedicated_slot {
            format!(
                "index.html?view=vm&hostId={}&targetId={}&dedicatedSlot=1",
                percent_encode(host_id),
                percent_encode(target_id),
            )
        } else {
            format!(
                "index.html?view=vm&hostId={}&targetId={}",
                percent_encode(host_id),
                percent_encode(target_id),
            )
        };
        let builder = WebviewWindowBuilder::new(app, label.clone(), WebviewUrl::App(query.into()))
            .title(title)
            .inner_size(w, h)
            .min_inner_size(420.0, 360.0)
            .resizable(true);
        #[cfg(target_os = "macos")]
        let builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
        let res = builder
            .build()
            .map(|win| {
                attach_window_uipi_file_drop(&win);
                true
            })
            .map_err(|e| e.to_string());
        if let Ok(mut map) = st.standalone_windows.lock() {
            if res.is_ok() {
                if let Some(entry) = map.get_mut(&label) {
                    entry.building = false;
                }
            } else {
                map.remove(&label);
            }
        }
        res
    }
}

static EXPLICIT_CRASH_DIALOG_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static CRASH_DIALOG_ONLY_MODE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(not(mobile))]
static MAIN_WINDOW_BUILDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn explicit_crash_dialog_file() -> Option<PathBuf> {
    EXPLICIT_CRASH_DIALOG_FILE.get().cloned()
}

pub(crate) fn is_crash_dialog_mode() -> bool {
    CRASH_DIALOG_ONLY_MODE.load(std::sync::atomic::Ordering::SeqCst)
}

/// Returns `true` when a Windows WebView2 creation failure is a known transient race
/// (e.g. `0x80070490` `ERROR_NOT_FOUND` while a previous `msedgewebview2.exe` singleton on the
/// same `UserDataFolder` is exiting after Core OTA, Edge Evergreen background version swap, or
/// `Winlogon` -> `Default` desktop transition).
#[cfg(any(not(mobile), test))]
pub(crate) fn is_transient_webview2_init_error(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    lower.contains("0x80070490")
        || lower.contains("找不到元素")
        || lower.contains("element not found")
        || lower.contains("0x800700aa")
        || lower.contains("0x80070020")
        || lower.contains("0x80080005")
        || lower.contains("0x800705b4")
        || lower.contains("0x80004004")
        || lower.contains("0x8007139f")
        || lower.contains("webview2 error")
}

/// Bounded backoff schedule `(delay_ms, optional_fallback_data_dir)` for recovering WebView2
/// window creation without panicking the Tauri host process.
///
/// The first two retries preserve the primary `WEBVIEW2_USER_DATA_FOLDER` (`localStorage` & session
/// cache) once an exiting `msedgewebview2.exe` releases its singleton pipe; the final two retries
/// isolate into `fallback_folder` if the primary profile directory lock is wedged.
#[cfg(any(not(mobile), test))]
pub(crate) fn webview2_recovery_attempts(
    base_data_dir: &Path,
    fallback_folder: &str,
) -> Vec<(u64, Option<PathBuf>)> {
    let fallback = base_data_dir.join(fallback_folder);
    vec![
        (350, None),
        (800, None),
        (1500, Some(fallback.clone())),
        (3000, Some(fallback)),
    ]
}

#[cfg(not(mobile))]
struct MainWindowBuildGuard;

#[cfg(not(mobile))]
impl Drop for MainWindowBuildGuard {
    fn drop(&mut self) {
        MAIN_WINDOW_BUILDING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(not(mobile))]
fn try_build_main_window_once<M: tauri::Manager<tauri::Wry>>(
    manager: &M,
    visible: bool,
    custom_data_dir: Option<PathBuf>,
) -> Result<tauri::WebviewWindow, String> {
    if let Some(existing) = manager.get_webview_window("main") {
        attach_window_uipi_file_drop(&existing);
        if visible {
            let _ = existing.show();
            let _ = existing.unminimize();
            let _ = existing.set_focus();
        }
        return Ok(existing);
    }
    if MAIN_WINDOW_BUILDING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        )
        .is_err()
    {
        return Err("main window build already in progress".to_owned());
    }
    let _guard = MainWindowBuildGuard;

    if let Some(existing) = manager.get_webview_window("main") {
        attach_window_uipi_file_drop(&existing);
        if visible {
            let _ = existing.show();
            let _ = existing.unminimize();
            let _ = existing.set_focus();
        }
        return Ok(existing);
    }

    let mut builder = if let Some(cfg) = manager
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
    {
        WebviewWindowBuilder::from_config(manager, cfg).map_err(|e| e.to_string())?
    } else {
        WebviewWindowBuilder::new(manager, "main", WebviewUrl::App("index.html".into()))
            .title("KuKu Remote")
            .inner_size(1240.0, 780.0)
            .min_inner_size(380.0, 540.0)
            .resizable(true)
    };
    builder = builder.visible(visible).focused(visible);
    if let Some(dir) = custom_data_dir {
        let _ = fs::create_dir_all(&dir);
        builder = builder.data_directory(dir);
    }
    let win = builder.build().map_err(|e| e.to_string())?;
    attach_window_uipi_file_drop(&win);
    if visible {
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(win)
}

#[cfg(not(mobile))]
pub(crate) async fn ensure_main_window_async(
    app: AppHandle,
    show_and_focus: bool,
    base_data_dir: PathBuf,
    skip_immediate: bool,
) {
    if let Some(win) = app.get_webview_window("main") {
        if show_and_focus {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
        return;
    }
    if !skip_immediate && try_build_main_window_once(&app, show_and_focus, None).is_ok() {
        return;
    }
    for (idx, (delay_ms, custom_dir)) in
        webview2_recovery_attempts(&base_data_dir, "webview2-elevated-fallback")
            .into_iter()
            .enumerate()
    {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        if let Some(win) = app.get_webview_window("main") {
            if show_and_focus {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            return;
        }
        let using_fallback = custom_dir.is_some();
        match try_build_main_window_once(&app, show_and_focus, custom_dir) {
            Ok(_) => {
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Info,
                    "webview2.init",
                    &format!(
                        "main window recovered on retry #{} (fallback_profile={})",
                        idx + 1,
                        using_fallback
                    ),
                );
                return;
            }
            Err(err) => {
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Warn,
                    "webview2.init",
                    &format!(
                        "main window retry #{} failed (transient={}, fallback_profile={}): {}",
                        idx + 1,
                        is_transient_webview2_init_error(&err),
                        using_fallback,
                        err
                    ),
                );
            }
        }
    }
}

#[derive(Debug, Default)]
struct StartupCliArgs {
    pkgs: Vec<String>,
    launch: Option<RemoteAppLaunchUri>,
    autostart: bool,
    relaunch_elevated: bool,
    ota_relaunch: bool,
    handoff: bool,
    loginwindow_agent: bool,
    crash_dialog_file: Option<PathBuf>,
}

fn parse_startup_cli() -> StartupCliArgs {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_startup_cli_from(&args)
}

fn parse_startup_cli_from(args: &[String]) -> StartupCliArgs {
    let mut parsed = StartupCliArgs::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--autostart" || a == "--minimized" {
            parsed.autostart = true;
            i += 1;
        } else if a == "--loginwindow-agent" {
            parsed.autostart = true;
            parsed.loginwindow_agent = true;
            i += 1;
        } else if a == "--relaunch-elevated" {
            parsed.relaunch_elevated = true;
            i += 1;
        } else if a == "--ota-relaunch" {
            parsed.ota_relaunch = true;
            i += 1;
        } else if a == "--handoff" {
            parsed.handoff = true;
            i += 1;
        } else if a == "--crash-dialog" && i + 1 < args.len() {
            parsed.crash_dialog_file = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else if a == "--launch-uri" && i + 1 < args.len() {
            parsed.launch = RemoteAppLaunchUri::parse(&args[i + 1]);
            i += 2;
        } else if a.starts_with("kukuremote://") {
            parsed.launch = RemoteAppLaunchUri::parse(a);
            i += 1;
        } else if (a.to_ascii_lowercase().ends_with(".apk")
            || a.to_ascii_lowercase().ends_with(".apks"))
            && Path::new(a).is_file()
        {
            parsed.pkgs.push(a.clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    parsed
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    kuku_proto::register_native_build_version(env!("KUKU_NATIVE_BUILD_VERSION"));

    #[cfg(target_os = "windows")]
    {
        let raw_args: Vec<String> = std::env::args().skip(1).collect();
        if raw_args.iter().any(|a| a == "--windows-service") {
            win_service::run_windows_service_entry();
            return;
        }
        if let Some(pos) = raw_args.iter().position(|a| a == "--uac-desktop-worker") {
            let desk = raw_args
                .get(pos + 1)
                .map(String::as_str)
                .unwrap_or("Winlogon");
            let sup_pid = raw_args
                .get(pos + 2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            win_service::run_windows_uac_desktop_worker(desk, sup_pid);
            return;
        }
        if raw_args.iter().any(|a| a == "--uac-helper") {
            win_service::run_windows_uac_helper();
            return;
        }
        if raw_args.iter().any(|a| a == "--ensure-windows-service") {
            win_service::ensure_windows_uac_service_installed_and_running(None);
            return;
        }
        if let Some(pos) = raw_args.iter().position(|a| a == "--apply-windows-core-ota") {
            if let (Some(staged_s), Some(target_s), Some(ver_s)) = (
                raw_args.get(pos + 1),
                raw_args.get(pos + 2),
                raw_args.get(pos + 3),
            ) {
                let code = ota_updater::run_elevated_windows_core_ota_helper(
                    Path::new(staged_s),
                    Path::new(target_s),
                    ver_s,
                );
                std::process::exit(code);
            }
            std::process::exit(2);
        }
        if let Some(pos) = raw_args.iter().position(|a| a == "--install-windows-prelogin") {
            if let Some(dir) = raw_args.get(pos + 1) {
                let _ = win_service::apply_windows_prelogin_install_elevated(Path::new(dir));
            }
            return;
        }
        if raw_args.iter().any(|a| a == "--uninstall-windows-prelogin") {
            let _ = win_service::apply_windows_prelogin_uninstall_elevated();
            return;
        }
        if let Some(pos) = raw_args.iter().position(|a| a == "--provision-windows-vdd") {
            let dir_s = raw_args.get(pos + 1).map(String::as_str).unwrap_or("");
            let w = raw_args
                .get(pos + 2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1920);
            let h = raw_args
                .get(pos + 3)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1080);
            let hz = raw_args
                .get(pos + 4)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(60);
            let count = raw_args
                .get(pos + 5)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1);
            let code = i32::from(
                win_vdd::handle_elevated_vdd_cli_provision(dir_s, w, h, hz, count).is_err(),
            );
            std::process::exit(code);
        }
    }

    ota_updater::cleanup_stale_old_executables();

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let raw_args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(pos) = raw_args.iter().position(|a| a == "--crash-watchdog") {
            if let (Some(pid_s), Some(dir_s)) = (raw_args.get(pos + 1), raw_args.get(pos + 2))
                && let Ok(parent_pid) = pid_s.parse::<u32>() {
                    kuku_proto::run_crash_watchdog_blocking(parent_pid, Path::new(dir_s));
                }
            return;
        }
    }

    #[cfg(not(mobile))]
    {
        let first_cli_arg = std::env::args().nth(1);
        if matches!(
            first_cli_arg.as_deref(),
            Some(
                "remote"
                    | "mcp"
                    | "login"
                    | "logout"
                    | "bind"
                    | "enroll"
                    | "auth"
                    | "--help"
                    | "-h"
                    | "--version"
                    | "-V"
            )
        ) {
            #[cfg(target_os = "windows")]
            attach_parent_console_on_windows();
            let exit_code = mcp::run_embedded_cli_from_env();
            std::process::exit(exit_code);
        }
    }

    #[cfg(not(mobile))]
    if std::env::args().skip(1).any(|a| a == "--mcp") {
        mcp::run_mcp_stdio_bridge(&resolve_remote_data_dir());
        return;
    }

    let StartupCliArgs {
        pkgs: cli_pkgs,
        launch: cli_launch,
        autostart: cli_autostart,
        relaunch_elevated: cli_relaunch_elevated,
        ota_relaunch: cli_ota_relaunch,
        handoff: cli_handoff,
        loginwindow_agent: cli_loginwindow_agent,
        crash_dialog_file: cli_crash_dialog,
    } = parse_startup_cli();
    let is_crash_dialog = cli_crash_dialog.is_some();
    if let Some(ref f) = cli_crash_dialog {
        let _ = EXPLICIT_CRASH_DIALOG_FILE.set(f.clone());
        CRASH_DIALOG_ONLY_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        desktop_tray::mark_quitting();
    }

    #[cfg(target_os = "windows")]
    if cli_loginwindow_agent {
        desktop_host::init_process_dpi_awareness();
        win_service::run_headless_loginwindow_agent();
        return;
    }

    desktop_host::init_process_dpi_awareness();
    #[cfg(any(not(mobile), feature = "role-agent"))]
    let boot_data_dir = resolve_remote_data_dir();
    let has_pending_handoff_file = {
        #[cfg(feature = "role-agent")]
        {
            agent_host::LocalAgentHostBackend::has_pending_startup_handoff_file(&boot_data_dir)
        }
        #[cfg(not(feature = "role-agent"))]
        {
            false
        }
    };
    let is_fast_handoff_boot = cli_handoff || has_pending_handoff_file;
    if (cli_relaunch_elevated || cli_ota_relaunch) && !is_fast_handoff_boot {
        // Give the non-elevated instance time to release its KRP socket and WebView2 profile lock.
        std::thread::sleep(std::time::Duration::from_millis(650));
    }
    #[cfg(target_os = "windows")]
    if !is_crash_dialog
        && (!is_fast_handoff_boot
            || Path::new(r"C:\Users\Public\KuKuRemote\prelogin_listening.flag").exists())
    {
        win_service::notify_prelogin_agent_yield_on_windows();
    }
    #[cfg(not(mobile))]
    {
        #[cfg(target_os = "linux")]
        {
            let allow_dmabuf = std::env::var("KUKU_ALLOW_WEBKIT_DMABUF")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            if !allow_dmabuf && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
                let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
                    || std::env::var("XDG_SESSION_TYPE")
                        .map(|s| s.eq_ignore_ascii_case("wayland"))
                        .unwrap_or(false);
                let has_nvidia = Path::new("/sys/module/nvidia").exists()
                    || Path::new("/proc/driver/nvidia/version").exists();
                if is_wayland || has_nvidia {
                    // SAFETY: Single-threaded before GTK / WebKitGTK / Tokio initialization.
                    unsafe {
                        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
                    }
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
                let folder_name = if is_crash_dialog {
                    "webview2-crash-dialog"
                } else {
                    "webview2-elevated"
                };
                let wv2_dir = boot_data_dir.join(folder_name);
                let _ = fs::create_dir_all(&wv2_dir);
                // SAFETY: Executed single-threaded before Tauri/Tokio runtime threads spawn.
                unsafe {
                    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &wv2_dir);
                }
            }
            // Keep Windows DWM + Edge WebView2 native window occlusion (`CalculateNativeWinOcclusion`),
            // renderer backgrounding, and occluded-window backgrounding enabled so any covered or
            // minimized window (e.g. `main` sitting behind `remote-vm-*`) automatically enters
            // Chromium EcoQoS / background mode while visible foreground windows run at 60–144fps.
            const WV2_BROWSER_FLAGS: &str = "--autoplay-policy=no-user-gesture-required --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";
            let merged_args = match std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
                Ok(existing) if !existing.trim().is_empty() => {
                    if existing.contains("msSmartScreenProtection") {
                        existing
                    } else {
                        format!("{existing} {WV2_BROWSER_FLAGS}")
                    }
                }
                _ => WV2_BROWSER_FLAGS.to_owned(),
            };
            // SAFETY: Executed single-threaded before Tauri/Tokio runtime threads spawn.
            unsafe {
                std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", merged_args);
            }
        }
        if !is_crash_dialog {
            let allow_multi = cli_launch.as_ref().is_some_and(|l| l.standalone);
            if !desktop_host::try_acquire_single_instance_or_signal_existing(
                &boot_data_dir,
                allow_multi,
            ) {
                if cli_launch.is_some() || !cli_pkgs.is_empty() {
                    let payload = serde_json::json!({
                        "launch": cli_launch,
                        "packages": cli_pkgs,
                    });
                    if let Ok(bytes) = serde_json::to_vec(&payload) {
                        let _ = fs::write(boot_data_dir.join("wake_args.json"), bytes);
                    }
                    let _ = fs::write(boot_data_dir.join("wake.signal"), b"wake");
                }
                return;
            }
            if !cli_loginwindow_agent {
                ota_updater::init_hot_ui_on_startup(&boot_data_dir);
                let disp_ver = kuku_proto::app_display_version();
                kuku_proto::init_diagnostic_logger(
                    "kuku-remote",
                    &disp_ver,
                    &boot_data_dir,
                );
                let lan_ips = kuku_remote::discovery::detect_local_lan_ips(kuku_proto::DEFAULT_KRP_PORT);
                let tun_egress = kuku_remote::discovery::find_primary_physical_egress_v4_if_tun_active();
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Info,
                    "net.env",
                    &format!(
                        "flavor={:?} lan_ips={:?} tun_active={} phys_egress={:?}",
                        active_apk_flavor(),
                        lan_ips,
                        tun_egress.is_some(),
                        tun_egress
                    ),
                );
                let crash_dir = kuku_proto::init_in_process_crash_hooks(
                    "kuku-remote",
                    &disp_ver,
                    &boot_data_dir,
                );
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                kuku_proto::spawn_detached_crash_watchdog(&crash_dir);
                #[cfg(target_os = "windows")]
                {
                    let svc_boot_dir = boot_data_dir.clone();
                    std::thread::spawn(move || {
                        win_service::ensure_windows_uac_service_installed_and_running(Some(
                            &svc_boot_dir,
                        ));
                    });
                }
            }
        }
    }
    let builder = tauri::Builder::default();
    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    let builder = builder.register_uri_scheme_protocol("kukuota", |ctx, request| {
        use tauri::Manager;
        let dir = ctx
            .app_handle()
            .try_state::<RemoteAppState>()
            .map(|st| st.data_dir.clone())
            .unwrap_or_else(resolve_remote_data_dir);
        ota_updater::handle_kukuota_uri_request(&dir, request)
    });
    #[cfg(all(target_os = "android", feature = "role-agent"))]
    let builder = builder.plugin(init_android_agent_plugin());
    #[cfg(all(target_os = "android", feature = "role-controller"))]
    let builder = builder.plugin(init_android_controller_plugin());

    let app = builder
        .on_window_event(|window, event| {
            #[cfg(not(mobile))]
            match event {
                tauri::WindowEvent::Focused(false) => {
                    if window.label() != desktop_tray::HOST_GUARD_WINDOW_LABEL
                        && crate::pointer_lock::is_pointer_locked()
                    {
                        crate::pointer_lock::restore_pointer_lock_unconditional();
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    if window.label() != desktop_tray::HOST_GUARD_WINDOW_LABEL {
                        crate::pointer_lock::restore_pointer_lock_unconditional();
                        crate::system_key_hook::clear_window_capture(window.label());
                    }
                    if !desktop_tray::is_quitting() {
                        if window.label() == desktop_tray::HOST_GUARD_WINDOW_LABEL {
                            api.prevent_close();
                            let _ = window.hide();
                            return;
                        }
                        if window.label() == "main" {
                            let should_hide_to_tray = window
                                .app_handle()
                                .try_state::<RemoteAppState>()
                                .map(|st| {
                                    #[cfg(feature = "role-agent")]
                                    {
                                        st.agent_backend.close_to_tray()
                                    }
                                    #[cfg(not(feature = "role-agent"))]
                                    {
                                        let _ = st;
                                        true
                                    }
                                })
                                .unwrap_or(true);
                            if should_hide_to_tray {
                                api.prevent_close();
                                if let Some(st) = window.app_handle().try_state::<RemoteAppState>()
                                {
                                    st.detach_window_display_slots_async(window.app_handle(), "main");
                                    st.clear_window_stream("main", None);
                                }
                                let _ = window.hide();
                            } else {
                                desktop_tray::mark_quitting();
                                if let Some(st) = window.app_handle().try_state::<RemoteAppState>()
                                {
                                    kuku_proto::mark_clean_process_exit(&st.data_dir);
                                }
                                window.app_handle().exit(0);
                            }
                            return;
                        }
                        if is_standalone_remote_window_label(window.label()) {
                            #[cfg(target_os = "macos")]
                            if let Some(wv) = window.app_handle().get_webview_window(window.label())
                                && wv.is_fullscreen().unwrap_or(false) {
                                    api.prevent_close();
                                    on_standalone_remote_window_closed(
                                        window.app_handle(),
                                        window.label(),
                                    );
                                    safely_close_webview_window(wv);
                                    return;
                                }
                            on_standalone_remote_window_closed(window.app_handle(), window.label());
                        }
                    }
                }
                tauri::WindowEvent::Destroyed => {
                    #[cfg(target_os = "windows")]
                    if let Ok(hwnd) = window.hwnd()
                        && let Ok(mut set) = WIRED_UIPI_HWNDS.lock()
                    {
                        set.remove(&(hwnd.0 as isize));
                    }
                    if window.label() != desktop_tray::HOST_GUARD_WINDOW_LABEL {
                        crate::pointer_lock::restore_pointer_lock_unconditional();
                        crate::system_key_hook::clear_window_capture(window.label());
                    }
                    if window.label() == "crash-dialog" {
                        window.app_handle().exit(0);
                    } else if is_standalone_remote_window_label(window.label()) {
                        on_standalone_remote_window_closed(window.app_handle(), window.label());
                    } else if window.label() == "main"
                        && let Some(st) = window.app_handle().try_state::<RemoteAppState>()
                    {
                        st.detach_window_display_slots_async(window.app_handle(), "main");
                        st.clear_window_stream("main", None);
                    }
                }
                tauri::WindowEvent::DragDrop(drop_event) => {
                    let payload = match drop_event {
                        tauri::DragDropEvent::Enter { paths, position } => Some(serde_json::json!({
                            "kind": "enter",
                            "paths": paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<String>>(),
                            "x": position.x,
                            "y": position.y,
                        })),
                        tauri::DragDropEvent::Over { position } => Some(serde_json::json!({
                            "kind": "over",
                            "paths": Vec::<String>::new(),
                            "x": position.x,
                            "y": position.y,
                        })),
                        tauri::DragDropEvent::Drop { paths, position } => {
                            let paths_vec: Vec<String> = paths
                                .iter()
                                .map(|p| p.to_string_lossy().into_owned())
                                .collect();
                            if should_emit_deduped_file_drop(window.label(), &paths_vec) {
                                Some(serde_json::json!({
                                    "kind": "drop",
                                    "paths": paths_vec,
                                    "x": position.x,
                                    "y": position.y,
                                }))
                            } else {
                                None
                            }
                        }
                        tauri::DragDropEvent::Leave => Some(serde_json::json!({
                            "kind": "leave",
                            "paths": Vec::<String>::new(),
                            "x": 0.0_f64,
                            "y": 0.0_f64,
                        })),
                        _ => None,
                    };
                    if let Some(payload) = payload {
                        let _ = window.emit_to(window.label(), "kuku://native-drag-drop", payload);
                    }
                }
                _ => {}
            }
            #[cfg(mobile)]
            let _ = (window, event);
        })
        .setup(move |app| {
            #[cfg(mobile)]
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| resolve_remote_data_dir());
            #[cfg(not(mobile))]
            let data_dir = resolve_remote_data_dir();

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            crate::desktop_host::startup_recover_host_cursor_cloak();

            #[cfg(target_os = "ios")]
            {
                unsafe extern "C" {
                    fn kuku_ios_configure_audio_session();
                }
                unsafe {
                    kuku_ios_configure_audio_session();
                }
            }
            #[cfg(mobile)]
            {
                ota_updater::init_hot_ui_on_startup(&data_dir);
                let disp_ver = kuku_proto::app_display_version();
                kuku_proto::init_diagnostic_logger(
                    "kuku-remote",
                    &disp_ver,
                    &data_dir,
                );
                let lan_ips = kuku_remote::discovery::detect_local_lan_ips(kuku_proto::DEFAULT_KRP_PORT);
                let tun_egress = kuku_remote::discovery::find_primary_physical_egress_v4_if_tun_active();
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Info,
                    "net.env",
                    &format!(
                        "flavor={:?} lan_ips={:?} tun_active={} phys_egress={:?}",
                        active_apk_flavor(),
                        lan_ips,
                        tun_egress.is_some(),
                        tun_egress
                    ),
                );
                let _ = kuku_proto::init_in_process_crash_hooks(
                    "kuku-remote",
                    &disp_ver,
                    &data_dir,
                );
            }

            let state = RemoteAppState::with_data_dir(data_dir);
            commands::apply_effective_cloud_base_url(&state);
            if is_crash_dialog {
                #[cfg(not(mobile))]
                let (win_title, crash_url, crash_base_dir) = {
                    let ui_prefs = load_ui_preferences(&state.data_dir);
                    let fallback_locale = kuku_proto::load_pending_crash_report(
                        explicit_crash_dialog_file().as_deref(),
                        &state.data_dir,
                    )
                    .and_then(|r| r.env_preview.locale);
                    let resolved_lang = ui_prefs
                        .language
                        .or(fallback_locale)
                        .and_then(|s| sanitize_pref_token(&s))
                        .unwrap_or_else(|| "en-US".to_owned());
                    let resolved_theme = ui_prefs
                        .theme
                        .and_then(|s| sanitize_pref_token(&s))
                        .unwrap_or_else(|| "light".to_owned());
                    let title = if resolved_lang.to_ascii_lowercase().starts_with("zh") {
                        "KuKu 远程 · 崩溃诊断与匿名上报".to_owned()
                    } else {
                        "KuKu Remote · Crash Guard & Anonymous Report".to_owned()
                    };
                    let url = format!(
                        "index.html?view=crash&lang={resolved_lang}&theme={resolved_theme}"
                    );
                    (title, url, state.data_dir.clone())
                };
                app.manage(state);
                #[cfg(not(mobile))]
                {
                    if let Some(main_win) = app.get_webview_window("main") {
                        let _ = main_win.hide();
                    }
                    let first_try = WebviewWindowBuilder::new(
                        app,
                        "crash-dialog",
                        WebviewUrl::App(crash_url.clone().into()),
                    )
                    .title(&win_title)
                    .inner_size(560.0, 620.0)
                    .min_inner_size(480.0, 520.0)
                    .center()
                    .always_on_top(true)
                    .focused(true)
                    .build();
                    if first_try.is_err() {
                        let retry_app = app.handle().clone();
                        tauri::async_runtime::spawn(async move {
                            for (delay_ms, custom_dir) in webview2_recovery_attempts(
                                &crash_base_dir,
                                "webview2-crash-dialog-fallback",
                            ) {
                                tokio::time::sleep(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                if retry_app.get_webview_window("crash-dialog").is_some() {
                                    return;
                                }
                                let mut b = WebviewWindowBuilder::new(
                                    &retry_app,
                                    "crash-dialog",
                                    WebviewUrl::App(crash_url.clone().into()),
                                )
                                .title(&win_title)
                                .inner_size(560.0, 620.0)
                                .min_inner_size(480.0, 520.0)
                                .center()
                                .always_on_top(true)
                                .focused(true);
                                if let Some(dir) = custom_dir {
                                    let _ = fs::create_dir_all(&dir);
                                    b = b.data_directory(dir);
                                }
                                if b.build().is_ok() {
                                    return;
                                }
                            }
                            retry_app.exit(0);
                        });
                    }
                }
                return Ok(());
            }
            #[cfg(feature = "role-agent")]
            let lan_only_boot = state.agent_backend.is_lan_only_mode();
            #[cfg(not(feature = "role-agent"))]
            let lan_only_boot = false;
            if !lan_only_boot {
                let boot_cloud_url = state
                    .account
                    .read()
                    .ok()
                    .and_then(|a| a.cloud_url.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| kuku_proto::DEFAULT_OFFICIAL_CLOUD_URL.to_owned());
                let ota_prefetch_dir = state.data_dir.clone();
                let ota_prefetch_url = commands::official_update_cloud_base_url(&state);
                ota_updater::spawn_background_ui_ota_prefetch(
                    ota_prefetch_dir,
                    ota_prefetch_url,
                    commands::current_update_platform_slot(),
                );
                tauri::async_runtime::spawn(async move {
                    let _ = kuku_remote::refresh_network_profile_from_cloud(&boot_cloud_url).await;
                    #[cfg(target_os = "windows")]
                    if crate::autostart::is_autostart_enabled() {
                        let _ = crate::autostart::set_autostart_enabled(true);
                    }
                });
            } else {
                #[cfg(target_os = "windows")]
                tauri::async_runtime::spawn(async move {
                    if crate::autostart::is_autostart_enabled() {
                        let _ = crate::autostart::set_autostart_enabled(true);
                    }
                });
            }
            let ws_port = frame_ws::spawn_frame_ws_server(
                Arc::clone(&state.clients),
                state.frame_ws_tickets.clone(),
            );
            state
                .frame_ws_port
                .store(ws_port, std::sync::atomic::Ordering::SeqCst);
            let auth_pending_app = app.handle().clone();
            kuku_remote::set_auth_pending_notifier(Arc::new(move |notice| {
                if notice.attempt_id.starts_with("mcp-nowait-") {
                    if !notice.credential_accepted && !notice.manual_approval_active {
                        let _ = kuku_remote::cancel_pending_auth(
                            Some(&notice.attempt_id),
                            Some(&notice.host_id),
                        );
                    }
                    return;
                }
                let _ = auth_pending_app.emit("remote-auth-pending", &notice);
            }));
            #[cfg(feature = "role-agent")]
            state.agent_backend.attach_app_handle(app.handle().clone());

            if !cli_pkgs.is_empty()
                && let Ok(mut q) = state.pending_packages.lock() {
                    q.extend(cli_pkgs);
                }
            #[cfg(not(mobile))]
            let mut hide_main_on_boot = false;
            #[cfg(not(mobile))]
            let fallback_main_data_dir = state.data_dir.clone();
            if let Some(req) = cli_launch {
                if req.standalone {
                    #[cfg(not(mobile))]
                    {
                        hide_main_on_boot = true;
                        if let Some(main_win) = app.get_webview_window("main") {
                            let _ = main_win.hide();
                        }
                    }
                    let h = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = spawn_standalone_remote_window(&h, &req);
                    });
                } else if let Ok(mut slot) = state.pending_launch.lock() {
                    *slot = Some(req);
                }
            } else if cli_autostart {
                #[cfg(not(mobile))]
                {
                    #[cfg(feature = "role-agent")]
                    let hide_on_boot =
                        cli_loginwindow_agent || state.agent_backend.silent_autostart();
                    #[cfg(not(feature = "role-agent"))]
                    let hide_on_boot = true;
                    if hide_on_boot {
                        hide_main_on_boot = true;
                        if let Some(main_win) = app.get_webview_window("main") {
                            let _ = main_win.hide();
                        }
                    }
                }
                #[cfg(mobile)]
                let _ = (cli_autostart, cli_loginwindow_agent);
            }
            app.manage(state);
            // Bind KRP 17582 and `/v1/signal` BEFORE initializing MCP HTTP, tray, or heavy WebView2
            // windows so `--handoff` restarts reach session readiness in <250ms.
            if let Some(st) = app.try_state::<RemoteAppState>() {
                if cli_loginwindow_agent {
                    commands::force_start_loginwindow_hosting(&st);
                } else {
                    commands::try_auto_restore_agent_hosting(&st);
                }
            }
            #[cfg(not(mobile))]
            if !cli_loginwindow_agent
                && let Some(st) = app.try_state::<RemoteAppState>() {
                    let eng = mcp::create_gui_mcp_engine(app.handle().clone());
                    let mcp_port = mcp::spawn_mcp_http_server(
                        Arc::clone(&eng),
                        &st.data_dir,
                        kuku_remote::DEFAULT_REMOTE_MCP_PORT,
                    );
                    st.mcp_http_port
                        .store(mcp_port, std::sync::atomic::Ordering::SeqCst);
                    if let Ok(mut g) = st.mcp_engine.lock() {
                        *g = Some(eng);
                    }
                }
            if !cli_loginwindow_agent {
                desktop_tray::setup_desktop_tray(app.handle());
                desktop_tray::refresh_desktop_tray_and_guard(app.handle());
            }
            #[cfg(not(mobile))]
            if !cli_loginwindow_agent {
                if let Some(existing_main) = app.get_webview_window("main") {
                    attach_window_uipi_file_drop(&existing_main);
                } else {
                    let show_main = !hide_main_on_boot;
                    if let Err(err) = try_build_main_window_once(app, show_main, None) {
                        kuku_proto::record_diag(
                            kuku_proto::DiagLevel::Warn,
                            "webview2.init",
                            &format!(
                                "initial main window creation deferred (transient={}, show={}): {}",
                                is_transient_webview2_init_error(&err),
                                show_main,
                                err
                            ),
                        );
                        tauri::async_runtime::spawn(ensure_main_window_async(
                            app.handle().clone(),
                            show_main,
                            fallback_main_data_dir,
                            true,
                        ));
                    }
                }
            }
            let watcher_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut tick: u32 = 0;
                let mut last_cloud_nodes_rev: u64 = 0;
                let mut client_name_revs: std::collections::HashMap<String, u64> =
                    std::collections::HashMap::new();
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(2_000)).await;
                    tick = tick.wrapping_add(1);
                    if let Some(st) = watcher_app.try_state::<RemoteAppState>() {
                        commands::evict_kicked_remote_hosts(&st, &watcher_app);
                        if let Some(updated_acc) = commands::sync_account_from_cloud_handle(&st) {
                            let _ = watcher_app.emit("account-profile-updated", &updated_acc);
                        }
                        let (nodes_opt, hosts_changed) = commands::sync_remote_host_identities_tick(
                            &st,
                            &mut last_cloud_nodes_rev,
                            &mut client_name_revs,
                        );
                        if let Some(updated_nodes) = nodes_opt {
                            let _ = watcher_app.emit("cloud-nodes-updated", &updated_nodes);
                        }
                        if hosts_changed {
                            let _ = watcher_app.emit("connected-hosts-updated", ());
                        }
                        let wake_file = st.data_dir.join("wake.signal");
                        if wake_file.exists() {
                            let _ = fs::remove_file(&wake_file);
                            let wake_args_file = st.data_dir.join("wake_args.json");
                            if let Ok(raw) = fs::read_to_string(&wake_args_file) {
                                let _ = fs::remove_file(&wake_args_file);
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                                    if let Some(launch_val) = v.get("launch")
                                        && let Ok(req) = serde_json::from_value::<RemoteAppLaunchUri>(
                                            launch_val.clone(),
                                        )
                                    {
                                        if req.standalone {
                                            let _ = spawn_standalone_remote_window(
                                                &watcher_app,
                                                &req,
                                            );
                                        } else {
                                            if let Ok(mut slot) = st.pending_launch.lock() {
                                                *slot = Some(req.clone());
                                            }
                                            let _ = watcher_app.emit("remote-launch-uri", &req);
                                        }
                                    }
                                    if let Some(pkgs) = v.get("packages").and_then(|p| p.as_array())
                                    {
                                        for item in pkgs {
                                            if let Some(p) = item.as_str() {
                                                if let Ok(mut q) = st.pending_packages.lock() {
                                                    q.push(p.to_owned());
                                                }
                                                let _ = watcher_app.emit(
                                                    "remote-package-opened",
                                                    p.to_owned(),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            desktop_tray::show_main_window(&watcher_app, None);
                        }
                    }
                    if tick.is_multiple_of(4) {
                        #[cfg(target_os = "macos")]
                        {
                            let has_live_controller = watcher_app
                                .try_state::<RemoteAppState>()
                                .and_then(|st| {
                                    st.clients
                                        .lock()
                                        .ok()
                                        .map(|g| g.values().any(|c| c.is_connected()))
                                })
                                .unwrap_or(false);
                            desktop_host::sync_controller_app_nap_keepawake(has_live_controller);
                        }
                        let expired = watcher_app
                            .try_state::<RemoteAppState>()
                            .and_then(|st| {
                                st.cloud_handle
                                    .lock()
                                    .ok()
                                    .and_then(|g| g.as_ref().map(|h| h.is_auth_expired()))
                            })
                            .unwrap_or(false);
                        if expired {
                            if let Some(st) = watcher_app.try_state::<RemoteAppState>() {
                                commands::force_sign_out_state(&st, "cloud_remote_signout");
                            }
                            let _ = watcher_app.emit(
                                "account-remotely-signed-out",
                                serde_json::json!({ "by": "cloud" }),
                            );
                        }
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_build_flavor_info,
            commands::set_local_device_name,
            commands::get_account_session,
            commands::sign_in_pioneer_account,
            commands::list_control_oauth_providers,
            commands::start_control_app_sso_login,
            commands::poll_control_app_sso_login,
            commands::cancel_control_app_sso_login,
            commands::start_desktop_qr_login,
            commands::poll_desktop_qr_login,
            commands::scan_qr_login_uri,
            commands::confirm_qr_login_uri,
            commands::create_device_enroll_token,
            commands::expire_temporary_session,
            commands::remote_sign_out_desktop_device,
            commands::refresh_cloud_session,
            commands::update_account_profile,
            commands::change_cloud_password,
            commands::request_cloud_password_reset,
            commands::confirm_cloud_password_reset,
            commands::fetch_app_changelogs,
            commands::submit_app_feedback,
            commands::lookup_app_feedback_tickets,
            commands::get_pending_crash_report,
            commands::submit_anonymous_crash_report,
            commands::dismiss_pending_crash_report,
            commands::record_frontend_fatal_error,
            commands::get_diagnostic_log_snapshot,
            commands::record_diagnostic_event,
            commands::clear_diagnostic_logs,
            commands::get_ui_preferences,
            commands::sync_ui_preferences,
            commands::delete_cloud_account,
            commands::sign_out_account,
            commands::list_cloud_mesh_nodes,
            commands::refresh_cloud_policy,
            commands::connect_cloud_relay_node,
            commands::list_official_relay_nodes,
            commands::list_self_hosted_relays,
            commands::add_self_hosted_relay,
            commands::remove_self_hosted_relay,
            commands::connect_self_hosted_room_node,
            commands::get_private_cloud_config,
            commands::set_private_cloud_config,
            commands::clear_private_cloud_config,
            commands::list_private_cloud_peers,
            commands::connect_private_cloud_peer_id,
            commands::smart_connect_mesh_node,
            commands::reset_remote_network_stack,
            commands::get_dynamic_network_profile,
            commands::sync_dynamic_network_profile,
            commands::list_saved_bookmarks,
            commands::remove_saved_bookmark,
            commands::reset_host_trust,
            commands::scan_lan_hosts,
            commands::connect_remote_host,
            commands::disconnect_remote_host,
            commands::list_connected_hosts,
            commands::refresh_host_targets,
            commands::control_remote_target,
            commands::subscribe_remote_stream,
            commands::unsubscribe_remote_stream,
            commands::reconnect_host_via_relay,
            commands::handoff_reconnect_host,
            commands::try_silent_upgrade_connection,
            commands::request_remote_keyframe,
            commands::send_remote_video_ack,
            commands::get_remote_frame_ws_port,
            commands::issue_remote_frame_ws_ticket,
            commands::poll_remote_frame,
            commands::list_remote_terminals,
            commands::check_remote_terminal_environment,
            commands::verify_remote_terminal_access,
            commands::open_remote_local_terminal_co_view,
            commands::open_remote_terminal,
            commands::attach_remote_terminal,
            commands::detach_remote_terminal,
            commands::rename_remote_terminal,
            commands::close_remote_terminal,
            commands::write_remote_terminal,
            commands::resize_remote_terminal,
            commands::signal_remote_terminal,
            commands::poll_remote_terminal_output,
            commands::exec_remote_command,
            commands::get_remote_system_telemetry,
            commands::bridge_remote_oauth_callback,
            commands::paste_image_to_remote_terminal,
            commands::set_agent_terminal_and_mcp_options,
            commands::host_power_control,
            mcp::get_mcp_gateway_status,
            mcp::set_mcp_gateway_enabled,
            mcp::get_mcp_control_states,
            mcp::set_mcp_allow_operate,
            mcp::set_mcp_human_pause,
            commands::get_mcp_audit_recent,
            commands::send_remote_multitouch,
            commands::send_remote_pointer,
            commands::send_remote_wheel,
            commands::send_remote_trackpad_gesture,
            commands::send_remote_gamepad,
            commands::set_remote_stream_quality,
            commands::list_remote_display_modes,
            commands::set_remote_display_resolution,
            commands::create_remote_virtual_display,
            commands::remove_remote_virtual_display,
            commands::send_remote_key_combo,
            commands::submit_pending_connect_auth,
            commands::cancel_pending_connect_auth,
            commands::set_native_pointer_lock,
            commands::set_native_system_key_capture,
            commands::set_native_trackpad_capture,
            commands::set_remote_cursor_capture,
            commands::set_remote_host_cursor_hidden,
            commands::release_remote_modifiers,
            commands::set_remote_auto_clipboard,
            commands::poll_remote_live_meta,
            commands::send_remote_domain_event,
            commands::send_remote_nav,
            commands::send_remote_hid_key,
            commands::send_remote_text,
            commands::get_remote_clipboard,
            commands::set_remote_clipboard,
            commands::get_remote_clipboard_bundle,
            commands::stage_remote_clipboard_files,
            commands::sync_remote_clipboard_files_to_local,
            commands::resolve_remote_drop_target,
            commands::inspect_remote_active_drag,
            commands::pull_remote_drag_files_to_local,
            commands::start_native_file_drag,
            commands::reveal_local_path_in_folder,
            commands::capture_target_thumbnail,
            commands::list_remote_apps,
            commands::launch_remote_app,
            commands::ensure_remote_app_ready,
            commands::stage_local_package_chunk,
            commands::inspect_local_package,
            commands::install_local_package_to_remote,
            commands::push_local_file_to_remote,
            commands::expand_local_drop_paths,
            commands::list_local_files,
            commands::create_local_dir,
            commands::delete_local_file,
            commands::list_remote_files,
            commands::create_remote_dir,
            commands::delete_remote_file,
            commands::pull_remote_file_to_local,
            commands::register_desktop_app_shortcut,
            commands::open_standalone_remote_window,
            commands::open_settings_window,
            commands::open_vm_remote_window,
            commands::close_current_remote_window,
            commands::list_builtin_keymap_presets,
            commands::get_builtin_keymap_profile,
            commands::take_pending_launch_uri,
            commands::take_pending_package_paths,
            commands::get_agent_host_status,
            commands::stop_all_agent_sessions,
            commands::disconnect_active_agent_sessions,
            commands::resume_agent_hosting,
            commands::set_agent_host_preferences,
            commands::show_main_app_window,
            commands::set_host_guard_collapsed,
            commands::move_host_guard_window,
            commands::set_agent_security_pin,
            commands::set_agent_security_options,
            commands::rotate_agent_dynamic_token,
            commands::resolve_incoming_control_approval,
            commands::list_trusted_controllers,
            commands::revoke_trusted_controller,
            commands::clear_trusted_controllers,
            commands::list_security_audit_logs,
            commands::get_desktop_permissions,
            commands::request_desktop_permission,
            commands::get_macos_prelogin_status,
            commands::install_macos_prelogin_service,
            commands::uninstall_macos_prelogin_service,
            commands::trigger_macos_filevault_authrestart,
            commands::get_windows_prelogin_status,
            commands::install_windows_prelogin_service,
            commands::uninstall_windows_prelogin_service,
            commands::request_mobile_screen_capture,
            commands::open_mobile_permission_wizard,
            commands::set_mobile_system_bar_theme,
            commands::check_mobile_biometric,
            commands::authenticate_mobile_biometric,
            commands::ensure_mobile_camera_permission,
            commands::read_local_clipboard_text,
            commands::read_local_clipboard_bundle,
            commands::write_local_clipboard_text,
            commands::write_local_clipboard_files,
            commands::set_mobile_keep_screen_awake,
            commands::trigger_mobile_haptic,
            commands::decode_qr_rgba_frame,
            commands::set_android_auto_pip_state,
            commands::enter_android_pip_mode,
            commands::set_mobile_screen_orientation,
            commands::set_mobile_immersive_system_bars,
            commands::check_app_update,
            commands::download_and_install_app_update,
            commands::check_remote_host_update,
            commands::trigger_remote_host_update,
            commands::get_hot_ui_boot_descriptor,
            commands::confirm_hot_ui_healthy,
            commands::report_hot_ui_boot_failure,
            commands::open_external_url,
            commands::fetch_official_announcements,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build KuKu Remote Tauri application");

    app.run(|app_handle, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = &event {
            desktop_tray::show_main_window(app_handle, None);
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let tauri::RunEvent::Opened { urls } = &event {
            for url in urls {
                let raw = url.as_str();
                if raw.starts_with("kukuremote://sso-complete") {
                    let _ = app_handle.emit("app-sso-wakeup", ());
                } else if let Some(req) = RemoteAppLaunchUri::parse(raw) {
                    if req.standalone {
                        let _ = spawn_standalone_remote_window(app_handle, &req);
                    } else {
                        if let Ok(mut slot) =
                            app_handle.state::<RemoteAppState>().pending_launch.lock()
                        {
                            *slot = Some(req.clone());
                        }
                        let _ = app_handle.emit("remote-launch-uri", &req);
                    }
                } else if url.scheme() == "file" {
                    let p = percent_decode(url.path());
                    let lower = p.to_ascii_lowercase();
                    if lower.ends_with(".apk") || lower.ends_with(".apks") {
                        if let Ok(mut q) =
                            app_handle.state::<RemoteAppState>().pending_packages.lock()
                        {
                            q.push(p.clone());
                        }
                        let _ = app_handle.emit("remote-package-opened", p);
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let tauri::RunEvent::ExitRequested { api, code, .. } = &event {
            if code.is_none() && !desktop_tray::is_quitting() && !is_crash_dialog_mode() {
                api.prevent_exit();
            } else {
                let _ = crate::desktop_host::set_host_cursor_hidden("all", false);
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let tauri::RunEvent::Exit = &event {
            crate::pointer_lock::restore_pointer_lock_unconditional();
            if let Some(st) = app_handle.try_state::<RemoteAppState>() {
                kuku_proto::mark_clean_process_exit(&st.data_dir);
            }
            desktop_host::set_privacy_blackout(false);
            desktop_host::restore_all_display_resolutions();
            let _ = crate::desktop_host::set_host_cursor_hidden("all", false);
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let _ = (app_handle, event);
    });
}

#[cfg(target_os = "windows")]
fn attach_parent_console_on_windows() {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dwProcessId: u32) -> i32;
    }
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_build_flavor_exposes_expected_capabilities_and_pioneer_free_policy() {
        let flavor = active_apk_flavor();
        if cfg!(all(feature = "role-controller", feature = "role-agent")) {
            assert_eq!(flavor, AndroidApkFlavor::Full);
            assert_eq!(flavor.application_id(), "com.kukuvm.remote.full");
        } else if cfg!(feature = "role-agent") {
            assert_eq!(flavor, AndroidApkFlavor::Agent);
            assert_eq!(flavor.application_id(), "com.kukuvm.remote.agent");
        } else {
            assert_eq!(flavor, AndroidApkFlavor::Controller);
            assert_eq!(flavor.application_id(), "com.kukuvm.remote");
        }
        let presets = commands::list_builtin_keymap_presets();
        assert_eq!(presets.len(), 5);
        assert!(presets.iter().all(|p| p.binding_count > 0));
    }

    #[test]
    fn webview2_transient_error_classifier_and_recovery_schedule_cover_0x80070490() {
        let reported_panic = "Failed to setup app: runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80070490), message: \"找不到元素。\" })";
        assert!(is_transient_webview2_init_error(reported_panic));
        assert!(is_transient_webview2_init_error(
            "HRESULT(0x800700AA): The requested resource is in use."
        ));
        assert!(!is_transient_webview2_init_error("invalid URL syntax"));

        let base = std::env::temp_dir().join("kuku-wv2-test");
        let plan = webview2_recovery_attempts(&base, "webview2-elevated-fallback");
        assert_eq!(plan.len(), 4);
        assert!(plan[0].1.is_none(), "first retry keeps primary profile");
        assert!(plan[1].1.is_none(), "second retry keeps primary profile");
        assert_eq!(
            plan[2].1.as_deref(),
            Some(base.join("webview2-elevated-fallback").as_path())
        );
        assert_eq!(
            plan[3].1.as_deref(),
            Some(base.join("webview2-elevated-fallback").as_path())
        );
    }

    #[test]
    fn authorized_session_lease_seals_pin_and_supports_peer_code_lookup_and_revocation() {
        let dir = std::env::temp_dir().join(format!(
            "kuku-lease-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::create_dir_all(&dir);
        let st = RemoteAppState::with_data_dir_headless_mcp(dir.clone());
        st.stage_pending_auth_pin(Some("att-1"), Some("host-win-01"), "908172");
        assert!(
            st.take_staged_pending_sealed_pin("host-unrelated-02")
                .is_none(),
            "staged PIN for host-win-01 must NEVER leak to another host"
        );
        let staged = st
            .take_staged_pending_sealed_pin("host-win-01")
            .expect("staged sealed pin");
        assert!(
            staged.starts_with("enc:v1:") && !staged.contains("908172"),
            "staged auth PIN must be AEAD-sealed in memory"
        );

        let peer_code = kuku_proto::derive_peer_code("host-win-01");
        let lease = AuthorizedSessionLease {
            host_id: "host-win-01".to_owned(),
            host_name: "Win Workstation".to_owned(),
            host_platform: "windows".to_owned(),
            direct_addr: Some("192.168.10.50:19850".to_owned()),
            mesh_node: None,
            peer_code: Some(peer_code.clone()),
            host_identity_pubkey_hex: None,
            sealed_session_pin: Some(staged),
            expires_at_ms: now_epoch_ms().saturating_add(AUTHORIZED_SESSION_LEASE_TTL_MS),
        };
        st.authorized_leases
            .write()
            .unwrap()
            .insert("host-win-01".to_owned(), lease);

        let found_by_id = st
            .lookup_authorized_session_lease("host-win-01")
            .expect("lookup by host_id");
        assert!(
            found_by_id
                .sealed_session_pin
                .as_deref()
                .is_some_and(|s| s.starts_with("enc:v1:") && !s.contains("908172"))
        );
        assert_eq!(st.unseal_lease_pin(&found_by_id).as_deref(), Some("908172"));
        assert!(
            st.lookup_authorized_session_lease("192.168.10.50:19850")
                .is_some(),
            "lookup by direct_addr"
        );
        assert!(
            st.lookup_authorized_session_lease(&peer_code).is_some(),
            "lookup by 9-digit peer_code"
        );

        st.remove_authorized_session_lease("host-win-01");
        assert!(st.lookup_authorized_session_lease("host-win-01").is_none());

        st.record_handoff_grace(
            "host-win-01",
            "tok-handoff-1".to_owned(),
            vec!["127.0.0.1:17582".to_owned()],
            "display-0".to_owned(),
            None,
            15_000,
        );
        assert!(st.is_host_in_handoff_grace("host-win-01"));
        let grace = st.lookup_handoff_grace("host-win-01").expect("handoff grace");
        assert_eq!(grace.handoff_token, "tok-handoff-1");
        assert_eq!(grace.preferred_endpoints, vec!["127.0.0.1:17582"]);
        assert_eq!(grace.monitor_id, "display-0");
        st.clear_handoff_grace("host-win-01");
        assert!(!st.is_host_in_handoff_grace("host-win-01"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_startup_cli_distinguishes_ota_relaunch_handoff_and_relaunch_elevated() {
        let ota = parse_startup_cli_from(&["--ota-relaunch".to_owned(), "--handoff".to_owned()]);
        assert!(ota.ota_relaunch);
        assert!(ota.handoff);
        assert!(!ota.relaunch_elevated);

        let elev = parse_startup_cli_from(&["--relaunch-elevated".to_owned()]);
        assert!(elev.relaunch_elevated);
        assert!(!elev.ota_relaunch);
        assert!(!elev.handoff);
    }
}
