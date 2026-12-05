use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use kuku_proto::{
    CursorShapeSync, DEFAULT_DISCOVERY_UDP_PORT, KrpInputPacket, LanDiscoveryBeacon,
    McpTargetCapabilities, RemoteAppEntry, RemoteFileEntry, RemoteNodeKind, RemoteSystemTelemetry,
    RemoteTargetSummary, TargetCapabilities, TerminalTargetCapabilities, account_hint_for_user,
};
use kuku_remote::{
    HostIdentityKeypair, PtySessionManager, RemoteHostBackend, collect_host_system_telemetry,
    detect_local_lan_ips, now_epoch_ms, spawn_krp_host_server, spawn_lan_discovery_responder,
};
use tokio::sync::watch;

use crate::{ActiveControllerSessionView, AgentHostStatusView, PendingControlApprovalView};
use crate::desktop_host::{self, DesktopInputState, DesktopMonitorInfo};

const DYNAMIC_TOKEN_TTL_MS: u64 = 5 * 60 * 1000;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersistedHostSecuritySettings {
    #[serde(default)]
    pub custom_device_name: Option<String>,
    #[serde(default)]
    pub security_pin: Option<String>,
    #[serde(default = "default_true")]
    pub dynamic_token_enabled: bool,
    #[serde(default = "default_true")]
    pub manual_approval_enabled: bool,
    #[serde(default)]
    pub require_verify_for_same_account: bool,
    #[serde(default)]
    pub hosting_remembered: bool,
    #[serde(default = "default_true")]
    pub remember_hosting_state: bool,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub silent_autostart: bool,
    #[serde(default = "default_true")]
    pub allow_remote_terminal: bool,
    #[serde(default)]
    pub mcp_allowed: bool,
    #[serde(default = "default_true")]
    pub mcp_allow_terminal_exec: bool,
    #[serde(default = "default_true")]
    pub mcp_allow_file_read: bool,
    #[serde(default)]
    pub mcp_allow_file_write: bool,
    #[serde(default)]
    pub mcp_allow_screen_capture: bool,
    #[serde(default)]
    pub mcp_allow_gui_input: bool,
}

impl Default for PersistedHostSecuritySettings {
    fn default() -> Self {
        Self {
            custom_device_name: None,
            security_pin: None,
            dynamic_token_enabled: true,
            manual_approval_enabled: true,
            require_verify_for_same_account: false,
            hosting_remembered: false,
            remember_hosting_state: true,
            close_to_tray: true,
            silent_autostart: true,
            allow_remote_terminal: true,
            mcp_allowed: false,
            mcp_allow_terminal_exec: true,
            mcp_allow_file_read: true,
            mcp_allow_file_write: false,
            mcp_allow_screen_capture: false,
            mcp_allow_gui_input: false,
        }
    }
}

#[derive(Debug, Clone)]
struct DynamicTokenState {
    current_token: String,
    expires_at_ms: u64,
    prev_token: Option<String>,
    prev_grace_until_ms: u64,
}

impl DynamicTokenState {
    fn generate_random_code() -> String {
        use rand::Rng;
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut rng = rand::rng();
        let mut out = String::with_capacity(8);
        for _ in 0..8 {
            let idx = rng.random_range(0..ALPHABET.len());
            out.push(ALPHABET[idx] as char);
        }
        out
    }

    fn new_fresh(now_ms: u64) -> Self {
        Self {
            current_token: Self::generate_random_code(),
            expires_at_ms: now_ms + DYNAMIC_TOKEN_TTL_MS,
            prev_token: None,
            prev_grace_until_ms: 0,
        }
    }

    fn ensure_current(&mut self, now_ms: u64) {
        if now_ms >= self.expires_at_ms || self.current_token.is_empty() {
            let old = std::mem::replace(&mut self.current_token, Self::generate_random_code());
            if !old.is_empty() {
                self.prev_token = Some(old);
                self.prev_grace_until_ms = now_ms + 15_000;
            }
            self.expires_at_ms = now_ms + DYNAMIC_TOKEN_TTL_MS;
        }
    }

    fn rotate_now(&mut self, now_ms: u64) {
        self.current_token = Self::generate_random_code();
        self.expires_at_ms = now_ms + DYNAMIC_TOKEN_TTL_MS;
        self.prev_token = None;
        self.prev_grace_until_ms = 0;
    }

    fn matches(&mut self, given: &str, now_ms: u64) -> bool {
        self.ensure_current(now_ms);
        let normalized: String = given
            .trim()
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if normalized.is_empty() {
            return false;
        }
        if normalized == self.current_token {
            return true;
        }
        if now_ms <= self.prev_grace_until_ms
            && let Some(ref prev) = self.prev_token
                && &normalized == prev {
                    return true;
                }
        false
    }
}

struct PendingApprovalSlot {
    view: PendingControlApprovalView,
    tx: tokio::sync::oneshot::Sender<bool>,
}

#[cfg(target_os = "ios")]
#[allow(dead_code)]
unsafe extern "C" {
    fn kuku_ios_is_screen_capture_available() -> i32;
    fn kuku_ios_is_capturing() -> i32;
    fn kuku_ios_latest_capture_seq() -> u32;
    fn kuku_ios_start_screen_capture() -> i32;
    fn kuku_ios_stop_screen_capture();
    fn kuku_ios_take_rgba_frame(
        after_seq: u32,
        out_w: *mut u32,
        out_h: *mut u32,
        out_seq: *mut u32,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    fn kuku_ios_free_buf(ptr: *mut u8);
}

#[derive(Debug, Clone)]
struct QueuedH264Unit {
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
    keyframe: bool,
    is_hevc: bool,
    annex_b: Arc<Vec<u8>>,
}

/// Cross-platform `RemoteHostBackend` for `apps/kuku-remote` (`flavor-agent` & `flavor-full`).
///
/// Hosts a physical Android phone (for Android-to-Android direct mutual control and Apple
/// `macOS`/`iOS`-to-Android control) on KRP v1 with:
/// - Hardware `MediaCodec` H.264 Annex-B streaming (`latest_h264_frame`) + automatic RGBA fallback,
/// - Strict same-account binding (`bound_account_user_id`),
/// - Full Accessibility touch/nav/volume/wake/lock/clipboard/app-launch + shared storage files,
/// - Explicit anti-spy kill switch (`emergency_stop`) that immediately shuts down active KRP
///   listeners, drops blackout mode, and suppresses outbound frames/input until re-armed.
pub struct LocalAgentHostBackend {
    host_id: String,
    host_name: RwLock<String>,
    os_platform: String,
    host_data_dir: PathBuf,
    staging_dir: PathBuf,
    security_config_file: PathBuf,
    bound_user_id: RwLock<Option<String>>,
    security_pin: RwLock<Option<String>>,
    dynamic_token_enabled: AtomicBool,
    dynamic_token_state: Mutex<DynamicTokenState>,
    manual_approval_enabled: AtomicBool,
    require_verify_for_same_account: AtomicBool,
    self_hosted_enforced: AtomicBool,
    trusted_controllers: kuku_remote::TrustedControllerVault,
    pending_approvals: Mutex<Vec<PendingApprovalSlot>>,
    hosting_remembered: AtomicBool,
    remember_hosting_state: AtomicBool,
    close_to_tray: AtomicBool,
    silent_autostart: AtomicBool,
    allow_remote_terminal: AtomicBool,
    mcp_allowed: AtomicBool,
    mcp_allow_terminal_exec: AtomicBool,
    mcp_allow_file_read: AtomicBool,
    mcp_allow_file_write: AtomicBool,
    mcp_allow_screen_capture: AtomicBool,
    mcp_allow_gui_input: AtomicBool,
    host_identity_key: Option<HostIdentityKeypair>,
    pty_mgr: PtySessionManager,
    held_hid_keys: Mutex<std::collections::BTreeSet<u16>>,
    last_desktop_input_ms: AtomicU64,
    session_kick_epoch: AtomicU64,
    active_controllers: RwLock<Vec<ActiveControllerSessionView>>,
    last_guard_push_ms: AtomicU64,
    blackout_enabled: AtomicBool,
    shield_paused: AtomicBool,
    prefer_h264: AtomicBool,
    prefer_hevc: AtomicBool,
    target_max_height: AtomicU32,
    target_capture_fps: AtomicU32,
    battery_percent: AtomicU8,
    android_status_synced: AtomicBool,
    android_capturing: AtomicBool,
    android_a11y_granted: AtomicBool,
    android_screen_off: AtomicBool,
    android_charging: AtomicBool,
    android_max_refresh_hz: AtomicU16,
    krp_port: AtomicU16,
    emergency_revoked_count: AtomicU64,
    input_events_received: AtomicU64,
    h264_keyframe_requests: AtomicU64,
    last_auto_idr_req_ms: AtomicU64,
    last_disconnect_reason: RwLock<Option<String>>,
    last_frame_seq: AtomicU32,
    video_dimensions: RwLock<(u32, u32)>,
    #[allow(clippy::type_complexity)]
    latest_frame: RwLock<(u32, u32, u32, u16, Arc<Vec<u8>>)>,
    h264_queue: Mutex<VecDeque<QueuedH264Unit>>,
    latest_idr_unit: Mutex<Option<QueuedH264Unit>>,
    frame_notify: Arc<tokio::sync::Notify>,
    audio_encoder: Mutex<kuku_proto::ImaAdpcmStereoEncoder>,
    audio_ring: Mutex<VecDeque<(u32, Arc<Vec<u8>>)>>,
    last_audio_push_ms: AtomicU64,
    apps_catalog: RwLock<Vec<RemoteAppEntry>>,
    clipboard: RwLock<String>,
    launched_packages: Mutex<Vec<String>>,
    installed_packages: Mutex<Vec<String>>,
    krp_shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    desktop_input_state: Mutex<DesktopInputState>,
    desktop_last_poll_ms: AtomicU64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    desktop_active_display: RwLock<Option<String>>,
    app_handle: RwLock<Option<tauri::AppHandle>>,
    #[cfg(target_os = "android")]
    active_touch_slots: Mutex<std::collections::HashMap<u32, i32>>,
    #[cfg(target_os = "android")]
    last_pointer_norm: Mutex<(f32, f32)>,
}

impl LocalAgentHostBackend {
    pub fn android_runtime_flags(&self) -> (bool, bool, bool, bool) {
        (
            self.android_capturing.load(Ordering::Relaxed),
            self.android_a11y_granted.load(Ordering::Relaxed),
            self.android_screen_off.load(Ordering::Relaxed),
            self.android_charging.load(Ordering::Relaxed),
        )
    }

    pub fn new(
        host_id: String,
        host_name: String,
        os_platform: String,
        staging_dir: PathBuf,
        initial_bound_user_id: Option<String>,
    ) -> Self {
        let _ = fs::create_dir_all(&staging_dir);
        let width = 360u32;
        let height = 640u32;
        let mut standby = vec![16u8; (width * height * 4) as usize];
        for px in standby.chunks_exact_mut(4) {
            px[0] = 14;
            px[1] = 18;
            px[2] = 28;
            px[3] = 255;
        }

        let default_apps = vec![
            RemoteAppEntry {
                package_name: "com.kukuvm.remote.launcher".into(),
                label: "Agent Home".into(),
                version_name: "1.0.0".into(),
                is_game: false,
                recommended_orientation: "portrait".into(),
                icon_data_url: None,
            },
            RemoteAppEntry {
                package_name: "com.android.settings".into(),
                label: "System Settings".into(),
                version_name: "15".into(),
                is_game: false,
                recommended_orientation: "portrait".into(),
                icon_data_url: None,
            },
        ];

        let is_desktop = matches!(os_platform.as_str(), "macos" | "windows" | "linux");
        let host_data_dir = staging_dir.parent().unwrap_or(&staging_dir).to_path_buf();
        let security_config_file = host_data_dir.join("host_security.json");
        let mut saved_sec: PersistedHostSecuritySettings = fs::read_to_string(&security_config_file)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let mut sec_pin_needs_migration = false;
        let decrypted_pin = saved_sec
            .security_pin
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| match crate::pin_vault::open_pin(&host_data_dir, raw) {
                Ok((plain, was_cleartext)) => {
                    if was_cleartext {
                        sec_pin_needs_migration = true;
                    }
                    if plain.is_empty() { None } else { Some(plain) }
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "failed to decrypt host_security.json security_pin; clearing unreadable entry"
                    );
                    None
                }
            });
        if sec_pin_needs_migration
            && let Some(ref plain_pin) = decrypted_pin
            && let Ok(sealed) = crate::pin_vault::seal_pin(&host_data_dir, plain_pin)
        {
            saved_sec.security_pin = Some(sealed);
            let cfg_clone = saved_sec.clone();
            let sec_path = security_config_file.clone();
            crate::pin_vault::with_migrate_lock(&host_data_dir, || {
                if let Ok(json) = serde_json::to_string_pretty(&cfg_clone) {
                    let _ = crate::pin_vault::atomic_write_string(&sec_path, &json);
                }
            });
        }
        let host_identity_key = HostIdentityKeypair::load_or_generate(&host_data_dir)
            .or_else(|_| Ok::<_, String>(HostIdentityKeypair::generate_ephemeral()))
            .ok();
        let trusted_controllers = kuku_remote::TrustedControllerVault::load_or_create(&host_data_dir)
            .unwrap_or_else(|_| kuku_remote::TrustedControllerVault::in_memory());
        let initial_dynamic_enabled = saved_sec.dynamic_token_enabled;
        let initial_host_name = saved_sec
            .custom_device_name
            .as_deref()
            .and_then(|s| crate::sanitize_custom_device_name(Some(s)))
            .unwrap_or(host_name);
        let now_ms = now_epoch_ms();
        let mux_dir = host_data_dir.join("kuku-mux");
        Self {
            host_id,
            host_name: RwLock::new(initial_host_name),
            os_platform,
            host_data_dir,
            staging_dir,
            security_config_file,
            bound_user_id: RwLock::new(initial_bound_user_id),
            security_pin: RwLock::new(decrypted_pin),
            dynamic_token_enabled: AtomicBool::new(initial_dynamic_enabled),
            dynamic_token_state: Mutex::new(DynamicTokenState::new_fresh(now_ms)),
            manual_approval_enabled: AtomicBool::new(saved_sec.manual_approval_enabled),
            require_verify_for_same_account: AtomicBool::new(saved_sec.require_verify_for_same_account),
            self_hosted_enforced: AtomicBool::new(false),
            trusted_controllers,
            pending_approvals: Mutex::new(Vec::new()),
            hosting_remembered: AtomicBool::new(saved_sec.hosting_remembered),
            remember_hosting_state: AtomicBool::new(saved_sec.remember_hosting_state),
            close_to_tray: AtomicBool::new(saved_sec.close_to_tray),
            silent_autostart: AtomicBool::new(saved_sec.silent_autostart),
            allow_remote_terminal: AtomicBool::new(saved_sec.allow_remote_terminal),
            mcp_allowed: AtomicBool::new(saved_sec.mcp_allowed),
            mcp_allow_terminal_exec: AtomicBool::new(saved_sec.mcp_allow_terminal_exec),
            mcp_allow_file_read: AtomicBool::new(saved_sec.mcp_allow_file_read),
            mcp_allow_file_write: AtomicBool::new(saved_sec.mcp_allow_file_write),
            mcp_allow_screen_capture: AtomicBool::new(saved_sec.mcp_allow_screen_capture),
            mcp_allow_gui_input: AtomicBool::new(saved_sec.mcp_allow_gui_input),
            host_identity_key,
            pty_mgr: PtySessionManager::with_mux_dir(mux_dir),
            held_hid_keys: Mutex::new(std::collections::BTreeSet::new()),
            last_desktop_input_ms: AtomicU64::new(0),
            session_kick_epoch: AtomicU64::new(0),
            active_controllers: RwLock::new(Vec::new()),
            last_guard_push_ms: AtomicU64::new(0),
            blackout_enabled: AtomicBool::new(false),
            // Local host mode is OFF by default until the user completes required OS permissions
            // and explicitly enables hosting in the Security Center.
            shield_paused: AtomicBool::new(true),
            prefer_h264: AtomicBool::new(true),
            prefer_hevc: AtomicBool::new(false),
            target_max_height: AtomicU32::new(0),
            target_capture_fps: AtomicU32::new(60),
            battery_percent: AtomicU8::new(u8::MAX),
            android_status_synced: AtomicBool::new(false),
            android_capturing: AtomicBool::new(false),
            android_a11y_granted: AtomicBool::new(false),
            android_screen_off: AtomicBool::new(false),
            android_charging: AtomicBool::new(false),
            android_max_refresh_hz: AtomicU16::new(120),
            krp_port: AtomicU16::new(0),
            emergency_revoked_count: AtomicU64::new(0),
            input_events_received: AtomicU64::new(0),
            h264_keyframe_requests: AtomicU64::new(0),
            last_auto_idr_req_ms: AtomicU64::new(0),
            last_disconnect_reason: RwLock::new(None),
            last_frame_seq: AtomicU32::new(if is_desktop { 0 } else { 1 }),
            video_dimensions: RwLock::new((0, 0)),
            latest_frame: RwLock::new((width, height, if is_desktop { 0 } else { 1 }, 0, Arc::new(standby))),
            h264_queue: Mutex::new(VecDeque::with_capacity(64)),
            latest_idr_unit: Mutex::new(None),
            frame_notify: Arc::new(tokio::sync::Notify::new()),
            audio_encoder: Mutex::new(kuku_proto::ImaAdpcmStereoEncoder::new(24_000)),
            audio_ring: Mutex::new(VecDeque::with_capacity(32)),
            last_audio_push_ms: AtomicU64::new(0),
            apps_catalog: RwLock::new(default_apps),
            clipboard: RwLock::new(String::new()),
            launched_packages: Mutex::new(Vec::new()),
            installed_packages: Mutex::new(Vec::new()),
            krp_shutdown_tx: Mutex::new(None),
            desktop_input_state: Mutex::new(DesktopInputState::default()),
            desktop_last_poll_ms: AtomicU64::new(0),
            desktop_active_display: RwLock::new(None),
            app_handle: RwLock::new(None),
            #[cfg(target_os = "android")]
            active_touch_slots: Mutex::new(std::collections::HashMap::new()),
            #[cfg(target_os = "android")]
            last_pointer_norm: Mutex::new((0.5, 0.5)),
        }
    }

    fn is_desktop_host(&self) -> bool {
        matches!(self.os_platform.as_str(), "macos" | "windows" | "linux")
    }

    fn desktop_node_kind(&self) -> RemoteNodeKind {
        match self.os_platform.as_str() {
            "macos" => RemoteNodeKind::MacOsDesktop,
            "linux" => RemoteNodeKind::LinuxDesktop,
            _ => RemoteNodeKind::WindowsDesktop,
        }
    }

    pub fn current_mcp_capabilities(&self) -> McpTargetCapabilities {
        let (screen_ok, input_ok) = self.permission_grants();
        let missing_hint = match self.os_platform.as_str() {
            "macos" if !screen_ok || !input_ok => Some(
                "macOS System Settings -> Privacy & Security: grant Screen Recording and Accessibility for GUI screen/input control (Remote Terminal & File Transfer remain available)".into(),
            ),
            "linux" if !screen_ok || !input_ok => {
                let mut missing = Vec::new();
                if !screen_ok {
                    missing.push("screen capture inactive (install libX11 or grim)");
                }
                if !input_ok {
                    missing.push(
                        "GUI input unavailable (grant /dev/uinput via `sudo usermod -aG input $USER` and re-login, or install libxtst6 / ydotool)",
                    );
                }
                Some(format!(
                    "Linux desktop: {} (Remote Terminal & File Transfer remain available)",
                    missing.join("; ")
                ))
            }
            _ if !screen_ok || !input_ok => {
                Some("OS screen capture or input permission not granted".into())
            }
            _ => None,
        };
        McpTargetCapabilities {
            mcp_allowed: self.mcp_allowed.load(Ordering::SeqCst),
            allow_terminal_exec: self.mcp_allow_terminal_exec.load(Ordering::SeqCst),
            allow_file_read: self.mcp_allow_file_read.load(Ordering::SeqCst),
            allow_file_write: self.mcp_allow_file_write.load(Ordering::SeqCst),
            allow_screen_capture: self.mcp_allow_screen_capture.load(Ordering::SeqCst) && screen_ok,
            allow_gui_input: self.mcp_allow_gui_input.load(Ordering::SeqCst) && input_ok,
            supports_input_ack: true,
            supports_a11y_tree: matches!(self.os_platform.as_str(), "macos" | "windows")
                && input_ok
                && self.mcp_allow_screen_capture.load(Ordering::SeqCst),
            supports_system_lock: matches!(self.os_platform.as_str(), "macos" | "windows" | "android"),
            supports_unlock_channel: false,
            supports_action_sequence: input_ok,
            missing_permissions_hint: missing_hint,
        }
    }

    /// 15-second held-input watchdog & disconnect cleanup (`docs/11` §8.4): releases any held
    /// HID keys or mouse buttons so a stalled client or human takeover never leaves Shift/Ctrl stuck,
    /// without firing stray synthetic keyboard events when nothing is held.
    pub fn release_all_held_desktop_inputs(&self) {
        self.release_all_held_desktop_inputs_with_force(false);
    }

    fn release_all_held_desktop_inputs_with_force(&self, force_modifiers: bool) {
        if !self.is_desktop_host() {
            return;
        }
        let keys_to_release: Vec<u16> = self
            .held_hid_keys
            .lock()
            .map(|mut set| {
                let v: Vec<u16> = set.iter().copied().collect();
                set.clear();
                v
            })
            .unwrap_or_default();
        let mut had_any_held = !keys_to_release.is_empty();
        if let Ok(mut st) = self.desktop_input_state.lock() {
            if st.last_buttons != 0 || st.held_modifier_mask != 0 {
                had_any_held = true;
            }
            if let Some(mon) = self.resolve_desktop_monitor("display-0") {
                for usb_hid_usage in keys_to_release {
                    let _ = desktop_host::dispatch_input(
                        &mon,
                        &mut st,
                        &KrpInputPacket::HidKey {
                            usb_hid_usage,
                            pressed: false,
                            modifiers: 0,
                            lock_flags: 0,
                        },
                    );
                }
                if st.last_buttons != 0 {
                    let _ = desktop_host::dispatch_input(
                        &mon,
                        &mut st,
                        &KrpInputPacket::PointerMouse {
                            relative: true,
                            buttons: 0,
                            x_or_dx: 0,
                            y_or_dy: 0,
                        },
                    );
                }
            } else {
                st.last_buttons = 0;
            }
            st.held_modifier_mask = 0;
        }
        if had_any_held || force_modifiers {
            desktop_host::release_all_modifiers();
        }
        self.last_desktop_input_ms.store(0, Ordering::Relaxed);
    }

    fn resolve_desktop_monitor(&self, target_id: &str) -> Option<DesktopMonitorInfo> {
        let monitors = desktop_host::list_monitors();
        monitors
            .iter()
            .find(|m| m.id == target_id)
            .cloned()
            .or_else(|| monitors.into_iter().next())
    }

    pub fn attach_app_handle(self: &Arc<Self>, app: tauri::AppHandle) {
        if let Ok(mut g) = self.app_handle.write() {
            *g = Some(app.clone());
        }
        #[cfg(target_os = "android")]
        {
            android_jni_bridge::register_android_backend(self);
            let backend = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                use tauri::Manager;
                let mut last_rgba_seq = 0i64;
                let mut last_h264_seq = 0i64;
                let mut status_tick = 0u32;
                loop {
                    let jni_direct = android_jni_bridge::is_jni_video_active();
                    let want_h264 = backend.prefer_h264.load(Ordering::Relaxed);
                    let has_pending_apr = backend.has_pending_approval();
                    let sleep_ms = if backend.is_shield_paused() {
                        250
                    } else if has_pending_apr {
                        80
                    } else if jni_direct && want_h264 {
                        // Direct JNI (`KukuNativeBridge`) pushes encoded frames & audio in real time
                        // with <50µs `frame_notify` wakeup; only wake once per second for status/kill-switch!
                        1_000
                    } else if want_h264 {
                        8
                    } else {
                        16
                    };
                    tokio::time::sleep(std::time::Duration::from_millis(sleep_ms)).await;
                    if backend.is_shield_paused() {
                        continue;
                    }
                    let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() else {
                        continue;
                    };

                    status_tick = status_tick.wrapping_add(1);
                    if (has_pending_apr || (jni_direct && want_h264) || status_tick % 32 == 1)
                        && let Ok(st) = handle
                            .0
                            .run_mobile_plugin::<serde_json::Value>("getAgentStatus", serde_json::json!({}))
                        {
                            if let Some(pct) = st.get("batteryPercent").and_then(|v| v.as_u64())
                                && pct <= 100 {
                                    backend.battery_percent.store(pct as u8, Ordering::Relaxed);
                                }
                            if let Some(cap) = st.get("mediaProjectionActive").and_then(|v| v.as_bool()) {
                                backend.android_capturing.store(cap, Ordering::Relaxed);
                                backend.android_status_synced.store(true, Ordering::Relaxed);
                            }
                            if let Some(a11y) = st.get("accessibilityEnabled").and_then(|v| v.as_bool()) {
                                backend.android_a11y_granted.store(a11y, Ordering::Relaxed);
                                backend.android_status_synced.store(true, Ordering::Relaxed);
                            }
                            if let Some(hz) = st.get("maxRefreshHz").and_then(|v| v.as_u64()) {
                                backend
                                    .android_max_refresh_hz
                                    .store((hz as u16).clamp(30, 120), Ordering::Relaxed);
                            }
                            if let Some(apr_id) = st
                                .get("pendingApprovalRequestId")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                && let Some(apr_ok) = st
                                    .get("pendingApprovalAccepted")
                                    .and_then(|v| v.as_bool())
                            {
                                let _ = backend.resolve_manual_approval(apr_id, apr_ok);
                            }
                            if let Some(reason) = st
                                .get("pendingDisconnectReason")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                            {
                                if let Some(app_st) = app.try_state::<crate::RemoteAppState>() {
                                    if reason == "notification_stop_button"
                                        || reason == "media_projection_stopped"
                                    {
                                        let _ = crate::commands::stop_all_agent_sessions_inner(
                                            &app_st,
                                            reason,
                                        );
                                    } else {
                                        let _ = crate::commands::disconnect_active_agent_sessions_inner(
                                            &app_st,
                                            reason,
                                        );
                                    }
                                }
                                continue;
                            }
                        }

                    if jni_direct && want_h264 {
                        continue;
                    }

                    if want_h264 {
                        let mut h264_handled = false;
                        for _ in 0..4 {
                            let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "getLatestH264Frame",
                                serde_json::json!({ "sinceSeq": last_h264_seq }),
                            ) else {
                                break;
                            };
                            if let Some(arr) = res.get("audioPcmBase64").and_then(|v| v.as_array()) {
                                for item in arr {
                                    if let Some(raw_pcm) = item.as_str().and_then(decode_base64_bytes) {
                                        backend.push_audio_pcm24k_le(&raw_pcm);
                                    }
                                }
                            }
                            let h264_on = res
                                .get("h264Active")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if !h264_on {
                                break;
                            }
                            h264_handled = true;
                            let seq = res.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
                            if seq <= last_h264_seq {
                                break;
                            }
                            if let (Some(w), Some(h), Some(b64)) = (
                                res.get("width").and_then(|v| v.as_u64()),
                                res.get("height").and_then(|v| v.as_u64()),
                                res.get("annexBBase64").and_then(|v| v.as_str()),
                            ) {
                                let is_key = res
                                    .get("keyframe")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                let is_hevc = res
                                    .get("hevc")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                if let Some(annex_b) = decode_base64_bytes(b64) {
                                    last_h264_seq = seq;
                                    backend.push_frame_video(
                                        w as u32,
                                        h as u32,
                                        0,
                                        is_key,
                                        is_hevc,
                                        Arc::new(annex_b),
                                    );
                                } else {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                        if h264_handled {
                            continue;
                        }
                    }

                    let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "getLatestFrame",
                        serde_json::json!({ "sinceSeq": last_rgba_seq }),
                    ) else {
                        continue;
                    };
                    let seq = res.get("seq").and_then(|v| v.as_i64()).unwrap_or(0);
                    if seq > last_rgba_seq {
                        last_rgba_seq = seq;
                        if let (Some(w), Some(h), Some(b64)) = (
                            res.get("width").and_then(|v| v.as_u64()),
                            res.get("height").and_then(|v| v.as_u64()),
                            res.get("rgbaBase64").and_then(|v| v.as_str()),
                        )
                            && let Some(rgba) = decode_base64_bytes(b64) {
                                backend.push_frame_rgba(w as u32, h as u32, 0, Arc::new(rgba));
                            }
                    }
                }
            });
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = app;
            let watchdog_backend = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let now = now_epoch_ms();
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    {
                        let last = watchdog_backend.desktop_last_poll_ms.load(Ordering::Relaxed);
                        if last > 0 && now.saturating_sub(last) > 6_000 {
                            desktop_host::stop_capture();
                            watchdog_backend.desktop_last_poll_ms.store(0, Ordering::Relaxed);
                            if let Ok(mut g) = watchdog_backend.desktop_active_display.write() {
                                *g = None;
                            }
                        }
                    }
                    // 15s held-input watchdog (`docs/11` §8.4)
                    let last_in = watchdog_backend.last_desktop_input_ms.load(Ordering::Relaxed);
                    if last_in > 0 && now.saturating_sub(last_in) > 15_000 {
                        watchdog_backend.release_all_held_desktop_inputs();
                    }
                }
            });
        }
    }

    pub fn set_bound_user_id(&self, user_id: Option<String>) {
        if let Ok(mut g) = self.bound_user_id.write() {
            *g = user_id.filter(|s| !s.trim().is_empty());
        }
    }

    pub fn current_host_name(&self) -> String {
        self.host_name
            .read()
            .ok()
            .map(|g| g.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(crate::detect_local_device_name)
    }

    pub fn set_host_name(&self, next_name: String, is_custom: bool) {
        if let Ok(mut g) = self.host_name.write() {
            *g = next_name;
        }
        let pin = self.security_pin.read().ok().and_then(|g| g.clone());
        let custom_opt = if is_custom {
            Some(self.current_host_name())
        } else {
            None
        };
        self.persist_security_settings_with_name(pin, custom_opt);
        self.notify_guard_ui_changed();
    }

    fn persist_security_settings(&self) {
        let pin = self.security_pin.read().ok().and_then(|g| g.clone());
        let existing_custom: Option<String> = fs::read_to_string(&self.security_config_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedHostSecuritySettings>(&raw).ok())
            .and_then(|s| s.custom_device_name);
        self.persist_security_settings_with_name(pin, existing_custom);
    }

    fn persist_security_settings_with_name(
        &self,
        pin: Option<String>,
        custom_device_name: Option<String>,
    ) {
        let host_data_dir = self
            .security_config_file
            .parent()
            .unwrap_or(&self.staging_dir);
        let sealed_pin = pin
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| crate::pin_vault::seal_pin(host_data_dir, raw).ok());
        let cfg = PersistedHostSecuritySettings {
            custom_device_name,
            security_pin: sealed_pin,
            dynamic_token_enabled: self.dynamic_token_enabled.load(Ordering::SeqCst),
            manual_approval_enabled: self.manual_approval_enabled.load(Ordering::SeqCst),
            require_verify_for_same_account: self
                .require_verify_for_same_account
                .load(Ordering::SeqCst),
            hosting_remembered: self.hosting_remembered.load(Ordering::SeqCst),
            remember_hosting_state: self.remember_hosting_state.load(Ordering::SeqCst),
            close_to_tray: self.close_to_tray.load(Ordering::SeqCst),
            silent_autostart: self.silent_autostart.load(Ordering::SeqCst),
            allow_remote_terminal: self.allow_remote_terminal.load(Ordering::SeqCst),
            mcp_allowed: self.mcp_allowed.load(Ordering::SeqCst),
            mcp_allow_terminal_exec: self.mcp_allow_terminal_exec.load(Ordering::SeqCst),
            mcp_allow_file_read: self.mcp_allow_file_read.load(Ordering::SeqCst),
            mcp_allow_file_write: self.mcp_allow_file_write.load(Ordering::SeqCst),
            mcp_allow_screen_capture: self.mcp_allow_screen_capture.load(Ordering::SeqCst),
            mcp_allow_gui_input: self.mcp_allow_gui_input.load(Ordering::SeqCst),
        };
        if let Ok(json) = serde_json::to_string_pretty(&cfg) {
            let _ = crate::pin_vault::atomic_write_string(&self.security_config_file, &json);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_terminal_and_mcp_options(
        &self,
        allow_remote_terminal: Option<bool>,
        mcp_allowed: Option<bool>,
        mcp_allow_terminal_exec: Option<bool>,
        mcp_allow_file_read: Option<bool>,
        mcp_allow_file_write: Option<bool>,
        mcp_allow_screen_capture: Option<bool>,
        mcp_allow_gui_input: Option<bool>,
    ) {
        if let Some(v) = allow_remote_terminal {
            self.allow_remote_terminal.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allowed {
            self.mcp_allowed.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allow_terminal_exec {
            self.mcp_allow_terminal_exec.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allow_file_read {
            self.mcp_allow_file_read.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allow_file_write {
            self.mcp_allow_file_write.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allow_screen_capture {
            self.mcp_allow_screen_capture.store(v, Ordering::SeqCst);
        }
        if let Some(v) = mcp_allow_gui_input {
            self.mcp_allow_gui_input.store(v, Ordering::SeqCst);
        }
        self.persist_security_settings();
        self.notify_guard_ui_changed();
    }

    pub fn mark_hosting_remembered(&self, remembered: bool) {
        self.hosting_remembered.store(remembered, Ordering::SeqCst);
        self.persist_security_settings();
        self.notify_guard_ui_changed();
    }

    pub fn should_auto_restore_hosting(&self) -> bool {
        self.remember_hosting_state.load(Ordering::SeqCst)
            && self.hosting_remembered.load(Ordering::SeqCst)
    }

    pub fn close_to_tray(&self) -> bool {
        self.close_to_tray.load(Ordering::SeqCst)
    }

    pub fn silent_autostart(&self) -> bool {
        self.silent_autostart.load(Ordering::SeqCst)
    }

    pub fn set_host_preferences(
        &self,
        remember_hosting_state: Option<bool>,
        close_to_tray: Option<bool>,
        silent_autostart: Option<bool>,
    ) {
        if let Some(v) = remember_hosting_state {
            self.remember_hosting_state.store(v, Ordering::SeqCst);
            if !v {
                self.hosting_remembered.store(false, Ordering::SeqCst);
            } else if !self.is_shield_paused() && self.krp_port() > 0 {
                self.hosting_remembered.store(true, Ordering::SeqCst);
            }
        }
        if let Some(v) = close_to_tray {
            self.close_to_tray.store(v, Ordering::SeqCst);
        }
        if let Some(v) = silent_autostart {
            self.silent_autostart.store(v, Ordering::SeqCst);
        }
        self.persist_security_settings();
        self.notify_guard_ui_changed();
    }

    pub fn active_controller_count(&self) -> usize {
        self.active_controllers
            .read()
            .map(|g| g.len())
            .unwrap_or(0)
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    fn format_activity_zh(kind: &str, detail: Option<&str>) -> String {
        let short_detail = detail
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                Path::new(s)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(s)
            });
        match kind {
            "mouse_click" => "鼠标点击操作中".to_owned(),
            "mouse_move" => "鼠标指针移动中".to_owned(),
            "mouse_scroll" => "鼠标滚轮浏览中".to_owned(),
            "keyboard_input" => "正在输入键盘按键".to_owned(),
            "shortcut_combo" => match short_detail {
                Some(d) => format!("触发系统快捷键 ({d})"),
                None => "触发系统快捷键".to_owned(),
            },
            "touch_control" => "正在触控屏幕".to_owned(),
            "system_nav" => "触发系统导航操作".to_owned(),
            "gamepad_input" => "手柄操控中".to_owned(),
            "clipboard_sync" => "正在同步系统剪贴板".to_owned(),
            "file_upload" => match short_detail {
                Some(d) => format!("正在发送文件: {d}"),
                None => "正在向本机发送文件".to_owned(),
            },
            "apk_install" => match short_detail {
                Some(d) => format!("正在安装应用: {d}"),
                None => "正在远程安装应用".to_owned(),
            },
            "file_download" => match short_detail {
                Some(d) => format!("正在读取文件: {d}"),
                None => "正在读取本机文件".to_owned(),
            },
            "launch_app" => match short_detail {
                Some(d) => format!("正在启动应用: {d}"),
                None => "正在启动本机应用".to_owned(),
            },
            "privacy_blackout" => "已开启防窥黑屏托管".to_owned(),
            "terminal_session" => "远程终端交互中".to_owned(),
            "mcp_command" => "AI MCP 指令执行中".to_owned(),
            _ => "正在实时观看屏幕".to_owned(),
        }
    }

    pub fn notify_guard_ui_changed(&self) {
        if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
            #[cfg(not(mobile))]
            crate::desktop_tray::refresh_desktop_tray_and_guard(&app);
            #[cfg(mobile)]
            {
                use tauri::Emitter;
                let _ = app.emit("agent-host-guard-updated", ());
            }
            #[cfg(target_os = "android")]
            self.sync_android_guard_overlay(&app);
        }
    }

    #[cfg(target_os = "android")]
    fn sync_android_guard_overlay(&self, app: &tauri::AppHandle) {
        use tauri::Manager;
        let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() else {
            return;
        };
        let (count, peer_name, activity_text) = self
            .active_controllers
            .read()
            .ok()
            .map(|list| {
                let c = list.len();
                if let Some(first) = list.first() {
                    let act = Self::format_activity_zh(
                        &first.last_activity_kind,
                        first.last_activity_detail.as_deref(),
                    );
                    (c, first.client_name.clone(), act)
                } else {
                    (0, String::new(), String::new())
                }
            })
            .unwrap_or((0, String::new(), String::new()));

        let pending = self.current_pending_approval_view();
        if let Ok(resp) = handle.0.run_mobile_plugin::<serde_json::Value>(
            "syncRemoteGuardState",
            serde_json::json!({
                "activeCount": count,
                "controllerName": peer_name,
                "activityLabel": activity_text,
                "pendingRequestId": pending.as_ref().map(|p| p.request_id.as_str()).unwrap_or(""),
                "pendingClientName": pending.as_ref().map(|p| p.client_name.as_str()).unwrap_or(""),
                "pendingClientPlatform": pending.as_ref().map(|p| p.client_platform.as_str()).unwrap_or(""),
                "pendingPeerAddr": pending.as_ref().map(|p| p.peer_addr.as_str()).unwrap_or(""),
                "pendingExpiresAtMs": pending.as_ref().map(|p| p.expires_at_ms).unwrap_or(0),
            }),
        ) && let Some(apr_id) = resp
            .get("pendingApprovalRequestId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(apr_ok) = resp
                .get("pendingApprovalAccepted")
                .and_then(|v| v.as_bool())
        {
            let _ = self.resolve_manual_approval(apr_id, apr_ok);
        }
    }

    pub fn set_security_pin(&self, pin: Option<String>) {
        let cleaned = pin.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        if let Ok(mut g) = self.security_pin.write() {
            *g = cleaned;
        }
        // Dynamic Security Code and Custom Password coexist independently:
        // setting or clearing `security_pin` NEVER alters `self.dynamic_token_enabled`.
        kuku_remote::clear_host_auth_brute_force_lockout(&self.host_id);
        kuku_remote::rotate_host_reconnect_secret_epoch();
        self.persist_security_settings();
        self.record_local_audit("security_pin_updated", "local_ui", None);
        self.notify_guard_ui_changed();
    }

    pub fn set_security_options(
        &self,
        dynamic_token_enabled: Option<bool>,
        manual_approval_enabled: Option<bool>,
        require_verify_for_same_account: Option<bool>,
    ) {
        if let Some(v) = dynamic_token_enabled {
            self.dynamic_token_enabled.store(v, Ordering::SeqCst);
            if v
                && let Ok(mut st) = self.dynamic_token_state.lock()
            {
                st.ensure_current(now_epoch_ms());
            }
        }
        if let Some(v) = manual_approval_enabled {
            self.manual_approval_enabled.store(v, Ordering::SeqCst);
        }
        if let Some(v) = require_verify_for_same_account {
            self.require_verify_for_same_account.store(v, Ordering::SeqCst);
        }
        kuku_remote::clear_host_auth_brute_force_lockout(&self.host_id);
        self.persist_security_settings();
        self.notify_guard_ui_changed();
    }

    pub fn rotate_dynamic_token_now(&self) {
        if let Ok(mut st) = self.dynamic_token_state.lock() {
            st.rotate_now(now_epoch_ms());
        }
        self.dynamic_token_enabled.store(true, Ordering::SeqCst);
        kuku_remote::clear_host_auth_brute_force_lockout(&self.host_id);
        kuku_remote::rotate_host_reconnect_secret_epoch();
        self.persist_security_settings();
        self.notify_guard_ui_changed();
    }

    pub fn set_self_hosted_enforced(&self, enforced: bool) {
        self.self_hosted_enforced.store(enforced, Ordering::SeqCst);
    }

    pub fn has_static_pin(&self) -> bool {
        self.security_pin
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|p| !p.trim().is_empty()))
            .unwrap_or(false)
    }

    /// Independent Dynamic Security Code state: coexists freely alongside Custom Password (`security_pin`).
    pub fn effective_dynamic_token_enabled(&self) -> bool {
        self.dynamic_token_enabled.load(Ordering::SeqCst)
    }

    pub fn has_any_active_verification(&self) -> bool {
        self.has_static_pin()
            || self.effective_dynamic_token_enabled()
            || !self.is_shield_paused()
    }

    pub fn has_pending_approval(&self) -> bool {
        self.current_pending_approval_view().is_some()
    }

    pub fn current_pending_approval_view(&self) -> Option<PendingControlApprovalView> {
        let now_ms = now_epoch_ms();
        let Ok(mut list) = self.pending_approvals.lock() else {
            return None;
        };
        list.retain(|s| s.view.expires_at_ms > now_ms && !s.tx.is_closed());
        list.first().map(|s| s.view.clone())
    }

    pub fn list_trusted_controllers(&self) -> Vec<kuku_proto::TrustedControllerEntry> {
        self.trusted_controllers.list_active(now_epoch_ms())
    }

    pub fn revoke_trusted_controller(&self, id_or_pubkey: &str) -> bool {
        let removed = self.trusted_controllers.revoke(id_or_pubkey, now_epoch_ms());
        if removed {
            kuku_remote::rotate_host_reconnect_secret_epoch();
            self.record_local_audit(
                "trusted_controller_revoked",
                "local_ui",
                Some(&format!("target={}", id_or_pubkey.trim())),
            );
            self.notify_guard_ui_changed();
        }
        removed
    }

    pub fn clear_trusted_controllers(&self) -> usize {
        let count = self.trusted_controllers.clear_all(now_epoch_ms());
        if count > 0 {
            kuku_remote::rotate_host_reconnect_secret_epoch();
            self.record_local_audit(
                "trusted_controllers_cleared",
                "local_ui",
                Some(&format!("count={count}")),
            );
            self.notify_guard_ui_changed();
        }
        count
    }

    pub fn list_security_audit_logs(&self, limit: usize) -> Vec<kuku_proto::SecurityAuditRecord> {
        kuku_remote::read_recent_security_audit_records(&self.host_data_dir, limit)
    }

    fn record_local_audit(&self, event: &str, session_id: &str, detail: Option<&str>) {
        kuku_remote::append_security_audit_record(&self.host_data_dir, event, session_id, detail);
    }

    pub fn resolve_manual_approval(&self, request_id: &str, approved: bool) -> bool {
        let mut taken: Option<PendingApprovalSlot> = None;
        if let Ok(mut list) = self.pending_approvals.lock() {
            let now_ms = now_epoch_ms();
            list.retain(|s| s.view.expires_at_ms > now_ms && !s.tx.is_closed());
            if let Some(pos) = list.iter().position(|s| s.view.request_id == request_id) {
                taken = Some(list.remove(pos));
            }
        }
        if let Some(slot) = taken {
            let _ = slot.tx.send(approved);
            self.notify_guard_ui_changed();
            return true;
        }
        false
    }

    pub fn expire_manual_approval(&self, request_id: &str) {
        let mut removed = false;
        if let Ok(mut list) = self.pending_approvals.lock() {
            let before = list.len();
            let now_ms = now_epoch_ms();
            list.retain(|s| {
                s.view.request_id != request_id
                    && s.view.expires_at_ms > now_ms
                    && !s.tx.is_closed()
            });
            removed = list.len() != before;
        }
        if removed {
            self.notify_guard_ui_changed();
        }
    }

    pub fn krp_port(&self) -> u16 {
        self.krp_port.load(Ordering::SeqCst)
    }

    pub fn is_shield_paused(&self) -> bool {
        self.shield_paused.load(Ordering::SeqCst)
    }

    pub fn push_frame_rgba(&self, width: u32, height: u32, rotation_deg: u16, rgba: Arc<Vec<u8>>) {
        let next_seq = self.last_frame_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut vd) = self.video_dimensions.write() {
            *vd = (width, height);
        }
        if let Ok(mut g) = self.latest_frame.write() {
            *g = (width, height, next_seq, rotation_deg, rgba);
        }
        self.frame_notify.notify_waiters();
    }

    pub fn push_frame_h264(
        &self,
        width: u32,
        height: u32,
        rotation_deg: u16,
        keyframe: bool,
        annex_b: Arc<Vec<u8>>,
    ) {
        self.push_frame_video(width, height, rotation_deg, keyframe, false, annex_b);
    }

    pub fn push_audio_pcm16_interleaved(&self, samples: &[i16]) {
        if samples.len() < 2 || !samples.len().is_multiple_of(2) {
            return;
        }
        let encoded_pkt = {
            let Ok(mut enc) = self.audio_encoder.lock() else {
                return;
            };
            enc.encode_frame(samples)
        };
        if let Some(pkt) = encoded_pkt {
            let seq = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
            self.last_audio_push_ms
                .store(now_epoch_ms(), Ordering::Relaxed);
            if let Ok(mut q) = self.audio_ring.lock() {
                while q.len() >= 28 {
                    q.pop_front();
                }
                q.push_back((seq, Arc::new(pkt)));
            }
            self.frame_notify.notify_waiters();
        }
    }

    pub fn push_audio_pcm24k_le(&self, raw_pcm_bytes: &[u8]) {
        if raw_pcm_bytes.len() < 4 || !raw_pcm_bytes.len().is_multiple_of(4) {
            return;
        }
        let sample_len = raw_pcm_bytes.len() / 2;
        if sample_len <= 960 {
            let mut stack_samples = [0i16; 960];
            for (dst, pair) in stack_samples[..sample_len]
                .iter_mut()
                .zip(raw_pcm_bytes.chunks_exact(2))
            {
                *dst = i16::from_le_bytes([pair[0], pair[1]]);
            }
            self.push_audio_pcm16_interleaved(&stack_samples[..sample_len]);
        } else {
            let mut samples = Vec::with_capacity(sample_len);
            for pair in raw_pcm_bytes.chunks_exact(2) {
                samples.push(i16::from_le_bytes([pair[0], pair[1]]));
            }
            self.push_audio_pcm16_interleaved(&samples);
        }
    }

    fn clear_queued_audio(&self) {
        self.last_audio_push_ms.store(0, Ordering::Relaxed);
        if let Ok(mut q) = self.audio_ring.lock() {
            q.clear();
        }
    }

    #[cfg(target_os = "android")]
    fn release_all_held_android_inputs(&self) {
        let slots: Vec<u32> = self
            .active_touch_slots
            .lock()
            .ok()
            .map(|mut m| {
                let keys: Vec<u32> = m.keys().copied().collect();
                m.clear();
                keys
            })
            .unwrap_or_default();
        if slots.is_empty() {
            return;
        }
        use tauri::Manager;
        let app_opt = self.app_handle.read().ok().and_then(|g| g.clone());
        for slot in slots {
            if matches!(
                android_jni_bridge::try_dispatch_touch_jni(slot as i32, 3, 0.5, 0.5),
                Some(true)
            ) {
                continue;
            }
            if let Some(ref app) = app_opt
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>()
            {
                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                    "dispatchTouch",
                    serde_json::json!({
                        "pointerId": slot as i32,
                        "phase": "cancel",
                        "normX": 0.5,
                        "normY": 0.5,
                    }),
                );
            }
        }
    }

    fn request_proactive_h264_keyframe_throttled(&self, min_interval_ms: u64) {
        let now = now_epoch_ms();
        let prev = self.last_auto_idr_req_ms.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= min_interval_ms
            && self
                .last_auto_idr_req_ms
                .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.request_h264_keyframe("");
        }
    }

    pub fn push_frame_video(
        &self,
        width: u32,
        height: u32,
        rotation_deg: u16,
        keyframe: bool,
        is_hevc: bool,
        annex_b: Arc<Vec<u8>>,
    ) {
        let next_seq = self.last_frame_seq.fetch_add(1, Ordering::SeqCst) + 1;
        // Update `video_dimensions` without overwriting `latest_frame` dimensions so `latest_frame`
        // strictly preserves `rgba.len() == w * h * 4` for `ZlibRgb565` / `CaptureThumbnail` fallback!
        if let Ok(mut vd) = self.video_dimensions.write() {
            *vd = (width, height);
        }
        let unit = QueuedH264Unit {
            width,
            height,
            seq: next_seq,
            rotation_deg,
            keyframe,
            is_hevc,
            annex_b,
        };
        if keyframe {
            self.last_auto_idr_req_ms.store(0, Ordering::Relaxed);
            if let Ok(mut idr_slot) = self.latest_idr_unit.lock() {
                *idr_slot = Some(unit.clone());
            }
        }
        let mut need_proactive_idr = false;
        let mut clear_mismatched_idr = false;
        if let Ok(mut hq) = self.h264_queue.lock() {
            if keyframe {
                hq.clear();
                hq.push_back(unit);
            } else {
                let format_mismatch = hq.front().is_some_and(|first| {
                    first.width != width || first.height != height || first.is_hevc != is_hevc
                });
                if format_mismatch {
                    hq.clear();
                    clear_mismatched_idr = true;
                    need_proactive_idr = true;
                } else if hq.is_empty() {
                    // Never enqueue orphan P-frames without an anchor IDR; request a sync frame instead.
                    need_proactive_idr = true;
                } else {
                    // Proactively request a fresh IDR at 88 frames BEFORE hitting queue capacity,
                    // while keeping `hq[0]` (the anchor IDR) intact up to 128 frames so active
                    // controllers suffer zero P-frame drops and newly connecting controllers
                    // (`after_seq == 0`) NEVER lose their valid IDR anchor on a static screen!
                    if hq.len() == 88 || hq.len() >= 96 {
                        need_proactive_idr = true;
                    }
                    if hq.len() < 128 {
                        hq.push_back(unit);
                    }
                }
            }
        }
        if clear_mismatched_idr
            && let Ok(mut idr_slot) = self.latest_idr_unit.lock()
            && idr_slot.as_ref().is_some_and(|u| {
                u.width != width || u.height != height || u.is_hevc != is_hevc
            })
        {
            *idr_slot = None;
        }
        if need_proactive_idr {
            self.request_proactive_h264_keyframe_throttled(80);
        }
        self.frame_notify.notify_waiters();
    }

    /// Starts (or ensures active) the LAN KRP listener and UDP LAN discovery responder.
    /// Reuses the existing bound port when already listening so reconnects/settings refreshes
    /// never tear down `17582` and accidentally fall back to a random ephemeral port.
    pub fn start_lan_listener(self: &Arc<Self>, preferred_port: u16) -> u16 {
        if preferred_port > 0 && !self.shield_paused.load(Ordering::SeqCst) {
            let existing_port = self.krp_port.load(Ordering::SeqCst);
            let has_active_listener = self
                .krp_shutdown_tx
                .lock()
                .ok()
                .is_some_and(|g| g.is_some());
            if existing_port > 0
                && has_active_listener
                && (existing_port == preferred_port
                    || (preferred_port..=preferred_port.saturating_add(4)).contains(&existing_port))
            {
                return existing_port;
            }
        }

        self.stop_lan_listener();

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let backend_dyn: Arc<dyn RemoteHostBackend> = Arc::clone(self) as Arc<dyn RemoteHostBackend>;
        let port = if preferred_port == 0 {
            spawn_krp_host_server("0.0.0.0:0", Arc::clone(&backend_dyn), shutdown_rx.clone())
                .unwrap_or(0)
        } else {
            let mut bound = 0u16;
            for offset in 0..=3u16 {
                let candidate = preferred_port.saturating_add(offset);
                if let Ok(p) = spawn_krp_host_server(
                    &format!("0.0.0.0:{candidate}"),
                    Arc::clone(&backend_dyn),
                    shutdown_rx.clone(),
                ) {
                    bound = p;
                    break;
                }
            }
            if bound == 0 {
                bound = spawn_krp_host_server(
                    "0.0.0.0:0",
                    Arc::clone(&backend_dyn),
                    shutdown_rx.clone(),
                )
                .unwrap_or(0);
            }
            bound
        };

        if port > 0 {
            let beacon_self = Arc::clone(self);
            spawn_lan_discovery_responder(
                DEFAULT_DISCOVERY_UDP_PORT,
                Arc::new(move || {
                    let targets = beacon_self.list_targets();
                    let hint = beacon_self
                        .bound_account_user_id()
                        .map(|u| account_hint_for_user(&u));
                    LanDiscoveryBeacon {
                        protocol_version: 1,
                        host_id: beacon_self.host_id.clone(),
                        host_name: beacon_self.current_host_name(),
                        platform: beacon_self.os_platform.clone(),
                        krp_port: port,
                        requires_pin: beacon_self.requires_pin(),
                        target_count: targets.len(),
                        running_count: if beacon_self.is_shield_paused() { 0 } else { targets.len() },
                        account_id_hint: hint,
                    }
                }),
                shutdown_rx,
            );
        }

        if let Ok(mut g) = self.krp_shutdown_tx.lock() {
            *g = Some(shutdown_tx);
        }
        self.krp_port.store(port, Ordering::SeqCst);
        self.shield_paused.store(false, Ordering::SeqCst);
        port
    }

    pub fn stop_lan_listener(&self) {
        if let Ok(mut g) = self.krp_shutdown_tx.lock()
            && let Some(tx) = g.take() {
                let _ = tx.send(true);
            }
        self.krp_port.store(0, Ordering::SeqCst);
        if self.is_desktop_host() {
            desktop_host::set_cursor_capture_enabled(false);
            desktop_host::set_privacy_blackout(false);
        }
    }

    /// Evicts all currently connected remote controllers immediately via `SessionKicked` (so the
    /// controller stops auto-retrying cleanly) while keeping LAN & Cloud standby online for
    /// instant manual reconnection at any time.
    pub fn disconnect_active_controllers(&self, reason: &str) {
        kuku_remote::rotate_host_reconnect_secret_epoch();
        self.session_kick_epoch.fetch_add(1, Ordering::SeqCst);
        self.blackout_enabled.store(false, Ordering::SeqCst);
        self.emergency_revoked_count.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = self.last_disconnect_reason.write() {
            *g = Some(reason.to_owned());
        }
        if let Ok(mut list) = self.active_controllers.write() {
            list.clear();
        }
        if let Ok(mut pending) = self.pending_approvals.lock() {
            pending.clear();
        }
        if let Ok(mut hq) = self.h264_queue.lock() {
            hq.clear();
        }
        if let Ok(mut idr) = self.latest_idr_unit.lock() {
            *idr = None;
        }
        self.clear_queued_audio();
        #[cfg(target_os = "android")]
        {
            self.release_all_held_android_inputs();
            self.sync_android_blackout(false);
        }
        if self.is_desktop_host() {
            self.release_all_held_desktop_inputs_with_force(true);
            desktop_host::set_cursor_capture_enabled(false);
            desktop_host::set_privacy_blackout(false);
            desktop_host::restore_all_display_resolutions();
            desktop_host::stop_capture();
            self.desktop_last_poll_ms.store(0, Ordering::Relaxed);
            if let Ok(mut g) = self.desktop_active_display.write() {
                *g = None;
            }
        }
        self.notify_guard_ui_changed();
    }

    /// Emergency anti-spy kill switch (`notification button`, `Vol-Down x2`, or UI Panic Stop).
    pub fn emergency_stop(&self, reason: &str) {
        kuku_remote::rotate_host_reconnect_secret_epoch();
        self.session_kick_epoch.fetch_add(1, Ordering::SeqCst);
        self.shield_paused.store(true, Ordering::SeqCst);
        self.blackout_enabled.store(false, Ordering::SeqCst);
        self.emergency_revoked_count.fetch_add(1, Ordering::SeqCst);
        self.pty_mgr.close_all_terminals(true);
        if let Ok(mut g) = self.last_disconnect_reason.write() {
            *g = Some(reason.to_owned());
        }
        if let Ok(mut list) = self.active_controllers.write() {
            list.clear();
        }
        if let Ok(mut pending) = self.pending_approvals.lock() {
            pending.clear();
        }
        if let Ok(mut hq) = self.h264_queue.lock() {
            hq.clear();
        }
        if let Ok(mut idr) = self.latest_idr_unit.lock() {
            *idr = None;
        }
        self.clear_queued_audio();
        #[cfg(target_os = "android")]
        {
            self.release_all_held_android_inputs();
            self.sync_android_blackout(false);
        }
        if self.is_desktop_host() {
            self.release_all_held_desktop_inputs_with_force(true);
            desktop_host::set_cursor_capture_enabled(false);
            desktop_host::set_privacy_blackout(false);
            desktop_host::restore_all_display_resolutions();
            desktop_host::stop_capture();
            self.desktop_last_poll_ms.store(0, Ordering::Relaxed);
            if let Ok(mut g) = self.desktop_active_display.write() {
                *g = None;
            }
        }
        self.stop_lan_listener();
        self.notify_guard_ui_changed();
    }

    pub fn requires_pin(&self) -> bool {
        self.has_static_pin() || self.effective_dynamic_token_enabled()
    }

    #[cfg(target_os = "android")]
    fn sync_android_blackout(&self, enabled: bool) {
        use tauri::Manager;
        if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
            && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                    "setBlackoutKeepAwake",
                    serde_json::json!({ "enabled": enabled }),
                );
            }
    }

    fn shared_storage_root(&self) -> PathBuf {
        #[cfg(target_os = "ios")]
        {
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                let docs = home.join("Documents");
                let _ = fs::create_dir_all(&docs);
                if docs.is_dir() {
                    return docs;
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            for candidate in ["/storage/emulated/0", "/sdcard"] {
                let p = PathBuf::from(candidate);
                if p.is_dir() && fs::read_dir(&p).is_ok() {
                    return p;
                }
            }
        }
        if self.is_desktop_host()
            && let Some(home) = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
            {
                return home;
            }
        let fallback = self.staging_dir.join("shared_files");
        let _ = fs::create_dir_all(&fallback);
        fallback
    }

    fn resolve_agent_file_path(
        &self,
        raw_path: Option<&str>,
    ) -> Result<(PathBuf, String, Option<String>), String> {
        let trimmed = raw_path.unwrap_or("").trim();
        #[cfg(target_os = "windows")]
        if self.is_desktop_host() {
            let mut segs: Vec<String> = Vec::new();
            for seg in trimmed.split(['/', '\\']) {
                if seg.is_empty() || seg == "." {
                    continue;
                }
                if seg == ".." {
                    return Err("path traversal ('..') is forbidden".into());
                }
                segs.push(seg.to_owned());
            }
            if segs.is_empty() {
                let home = self.shared_storage_root();
                let clean = home.to_string_lossy();
                let clean = clean.strip_prefix(r"\\?\").unwrap_or(&clean);
                let mut home_segs: Vec<String> = clean
                    .split(['/', '\\'])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if home_segs.is_empty() {
                    home_segs.push("C:".into());
                }
                segs = home_segs;
            }
            if segs.first().is_some_and(|first| {
                first.len() == 2
                    && first.as_bytes()[0].is_ascii_alphabetic()
                    && first.as_bytes()[1] == b':'
            }) {
                let drive = segs[0].to_ascii_uppercase();
                let mut fs_path = PathBuf::from(format!("{drive}\\"));
                for seg in &segs[1..] {
                    fs_path.push(seg);
                }
                let display = if segs.len() == 1 {
                    format!("/{drive}")
                } else {
                    format!("/{}/{}", drive, segs[1..].join("/"))
                };
                let parent = if segs.len() == 1 {
                    Some("/@drives".to_owned())
                } else if segs.len() == 2 {
                    Some(format!("/{drive}"))
                } else {
                    Some(format!("/{}/{}", drive, segs[1..segs.len() - 1].join("/")))
                };
                return Ok((fs_path, display, parent));
            }
        }

        let root = self.shared_storage_root();
        let rel_str = trimmed
            .strip_prefix("/storage/emulated/0")
            .or_else(|| trimmed.strip_prefix("/sdcard"))
            .unwrap_or(trimmed);
        let mut parts: Vec<String> = Vec::new();
        for seg in rel_str.split(['/', '\\']) {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                return Err("path traversal ('..') is forbidden".into());
            }
            parts.push(seg.to_owned());
        }
        let mut fs_path = root;
        for seg in &parts {
            fs_path.push(seg);
        }
        let display = if parts.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", parts.join("/"))
        };
        let parent = if parts.is_empty() {
            None
        } else if parts.len() == 1 {
            Some("/".to_owned())
        } else {
            Some(format!("/{}", parts[..parts.len() - 1].join("/")))
        };
        Ok((fs_path, display, parent))
    }

    #[cfg(target_os = "android")]
    fn query_android_plugin_status(&self) -> Option<serde_json::Value> {
        use tauri::Manager;
        let app = self.app_handle.read().ok().and_then(|g| g.clone())?;
        let handle = app.try_state::<crate::KukuAndroidAgentHandle>()?;
        let st = handle
            .0
            .run_mobile_plugin::<serde_json::Value>("getAgentStatus", serde_json::json!({}))
            .ok()?;
        if let Some(cap) = st.get("mediaProjectionActive").and_then(|v| v.as_bool()) {
            self.android_capturing.store(cap, Ordering::Relaxed);
            self.android_status_synced.store(true, Ordering::Relaxed);
        }
        if let Some(a11y) = st.get("accessibilityEnabled").and_then(|v| v.as_bool()) {
            self.android_a11y_granted.store(a11y, Ordering::Relaxed);
            self.android_status_synced.store(true, Ordering::Relaxed);
        }
        if let Some(pct) = st.get("batteryPercent").and_then(|v| v.as_u64())
            && pct <= 100
        {
            self.battery_percent.store(pct as u8, Ordering::Relaxed);
        }
        if let Some(hz) = st.get("maxRefreshHz").and_then(|v| v.as_u64()) {
            self.android_max_refresh_hz
                .store((hz as u16).clamp(30, 120), Ordering::Relaxed);
        }
        Some(st)
    }

    /// Returns `(screen_capture_granted, input_control_granted)` for the current runtime OS.
    pub fn permission_grants(&self) -> (bool, bool) {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            let perms = desktop_host::permission_status();
            (perms.screen_capture_granted, perms.input_control_granted)
        }
        #[cfg(target_os = "android")]
        {
            if let Some(st) = self.query_android_plugin_status() {
                let screen_ok = st
                    .get("mediaProjectionActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let input_ok = st
                    .get("accessibilityEnabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                return (screen_ok, input_ok);
            }
            if self.android_status_synced.load(Ordering::Relaxed) {
                return (
                    self.android_capturing.load(Ordering::Relaxed),
                    self.android_a11y_granted.load(Ordering::Relaxed),
                );
            }
            (false, false)
        }
        #[cfg(target_os = "ios")]
        {
            let screen_ok = unsafe { kuku_ios_is_capturing() != 0 };
            (screen_ok, true)
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        )))]
        {
            (false, false)
        }
    }

    pub fn status_view(&self) -> AgentHostStatusView {
        let port = self.krp_port.load(Ordering::SeqCst);
        let paused = self.shield_paused.load(Ordering::SeqCst);
        #[cfg(target_os = "android")]
        let (
            (screen_capture_granted, input_control_granted),
            (restricted_settings_likely, harmony_os_compat, harmony_os_version),
        ) = {
            if let Some(st) = self.query_android_plugin_status() {
                let screen_ok = st
                    .get("mediaProjectionActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let input_ok = st
                    .get("accessibilityEnabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let restricted = st
                    .get("restrictedSettingsLikely")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let harmony = st
                    .get("harmonyOsCompat")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let harmony_ver = st
                    .get("harmonyOsVersion")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                ((screen_ok, input_ok), (restricted, harmony, harmony_ver))
            } else if self.android_status_synced.load(Ordering::Relaxed) {
                (
                    (
                        self.android_capturing.load(Ordering::Relaxed),
                        self.android_a11y_granted.load(Ordering::Relaxed),
                    ),
                    (false, false, None),
                )
            } else {
                ((false, false), (false, false, None))
            }
        };
        #[cfg(not(target_os = "android"))]
        let (
            (screen_capture_granted, input_control_granted),
            (restricted_settings_likely, harmony_os_compat, harmony_os_version),
        ): ((bool, bool), (bool, bool, Option<String>)) =
            (self.permission_grants(), (false, false, None));
        let now_ms = now_epoch_ms();
        let dyn_enabled = self.effective_dynamic_token_enabled();
        let (dynamic_token, dynamic_token_expires_at_ms) = if dyn_enabled {
            if let Ok(mut st) = self.dynamic_token_state.lock() {
                st.ensure_current(now_ms);
                let raw = st.current_token.clone();
                let formatted = if raw.len() == 8 {
                    format!("{}-{}", &raw[0..4], &raw[4..8])
                } else {
                    raw
                };
                (Some(formatted), st.expires_at_ms)
            } else {
                (None, 0)
            }
        } else {
            (None, 0)
        };
        let pending_approval = self.current_pending_approval_view();
        let has_custom_pwd = self.has_static_pin();

        AgentHostStatusView {
            supported: cfg!(any(
                target_os = "android",
                target_os = "ios",
                target_os = "macos",
                target_os = "windows",
                target_os = "linux"
            )),
            host_id: self.host_id.clone(),
            host_name: self.current_host_name(),
            listening: !paused && port > 0,
            shield_paused: paused,
            krp_port: port,
            hosting_remembered: self.hosting_remembered.load(Ordering::SeqCst),
            remember_hosting_state: self.remember_hosting_state.load(Ordering::SeqCst),
            launch_at_login: crate::autostart::is_autostart_enabled(),
            close_to_tray: self.close_to_tray.load(Ordering::SeqCst),
            silent_autostart: self.silent_autostart.load(Ordering::SeqCst),
            active_controllers: self
                .active_controllers
                .read()
                .map(|g| g.clone())
                .unwrap_or_default(),
            requires_pin: self.requires_pin(),
            has_static_pin: has_custom_pwd,
            has_custom_password: has_custom_pwd,
            dynamic_token_enabled: dyn_enabled,
            dynamic_token,
            dynamic_token_expires_at_ms,
            manual_approval_enabled: !paused,
            require_verify_for_same_account: self
                .require_verify_for_same_account
                .load(Ordering::SeqCst),
            self_hosted_security_enforced: self.self_hosted_enforced.load(Ordering::SeqCst),
            pending_approval,
            restricted_settings_likely,
            harmony_os_compat,
            harmony_os_version,
            screen_capture_granted,
            input_control_granted,
            bound_account_user_id: self.bound_account_user_id(),
            blackout_enabled: self.blackout_enabled.load(Ordering::SeqCst),
            emergency_revoked_count: self.emergency_revoked_count.load(Ordering::SeqCst),
            last_disconnect_reason: self
                .last_disconnect_reason
                .read()
                .ok()
                .and_then(|g| g.clone()),
            input_events_received: self.input_events_received.load(Ordering::SeqCst),
            launched_packages: self
                .launched_packages
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default(),
            allow_remote_terminal: self.allow_remote_terminal.load(Ordering::SeqCst),
            mcp_allowed: self.mcp_allowed.load(Ordering::SeqCst),
            mcp_allow_terminal_exec: self.mcp_allow_terminal_exec.load(Ordering::SeqCst),
            mcp_allow_file_read: self.mcp_allow_file_read.load(Ordering::SeqCst),
            mcp_allow_file_write: self.mcp_allow_file_write.load(Ordering::SeqCst),
            mcp_allow_screen_capture: self.mcp_allow_screen_capture.load(Ordering::SeqCst),
            mcp_allow_gui_input: self.mcp_allow_gui_input.load(Ordering::SeqCst),
            active_pty_sessions: self.pty_mgr.active_count(),
            host_identity_pubkey_hex: self.host_identity_key.as_ref().map(|k| k.pubkey_hex()),
            trusted_controller_count: self.trusted_controllers.list_active(now_ms).len(),
        }
    }

    pub fn lan_addrs_if_listening(&self) -> Vec<String> {
        let port = self.krp_port.load(Ordering::SeqCst);
        if port == 0 || self.shield_paused.load(Ordering::SeqCst) {
            return Vec::new();
        }
        detect_local_lan_ips(port)
    }
}

impl RemoteHostBackend for LocalAgentHostBackend {
    fn host_identity(&self) -> (String, String, String) {
        (
            self.host_id.clone(),
            self.current_host_name(),
            self.os_platform.clone(),
        )
    }

    fn host_identity_keypair(&self) -> Option<&HostIdentityKeypair> {
        self.host_identity_key.as_ref()
    }

    fn pty_manager(&self) -> Option<&PtySessionManager> {
        if self.is_desktop_host() {
            Some(&self.pty_mgr)
        } else {
            None
        }
    }

    fn allows_remote_terminal(&self) -> bool {
        !self.is_shield_paused()
            && self.is_desktop_host()
            && self.allow_remote_terminal.load(Ordering::SeqCst)
    }

    fn query_host_lock_state(&self, _target_id: &str) -> (bool, bool) {
        if self.is_desktop_host() {
            desktop_host::query_session_lock_state()
        } else if self.os_platform == "android"
            && self.android_status_synced.load(Ordering::Relaxed)
        {
            (true, self.android_screen_off.load(Ordering::Relaxed))
        } else {
            (true, false)
        }
    }

    fn verify_terminal_lock_credential(
        &self,
        _target_id: &str,
        credential: &str,
        _unlock_desktop: bool,
    ) -> bool {
        let clean = credential.trim();
        if clean.is_empty() {
            return false;
        }
        if self.has_any_active_verification() && self.verify_pin_or_token(Some(clean)) {
            return true;
        }
        kuku_remote::verify_host_os_password_non_unlocking(None, credential)
    }

    fn open_local_terminal_co_view(&self, _target_id: &str, term_id: &str) -> Result<String, String> {
        if !self.is_desktop_host() {
            return Err("PLATFORM_CAP_UNSUPPORTED: local terminal co-viewing requires a desktop host".into());
        }
        self.pty_mgr.open_local_co_view(term_id)
    }

    fn check_mcp_permission(&self, mcp_origin: bool, scope: &str) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("AGENT_SHIELD_PAUSED: remote hosting is currently paused on the controlled host".into());
        }
        if !mcp_origin {
            return Ok(());
        }
        if !self.mcp_allowed.load(Ordering::SeqCst) {
            return Err(
                "MCP_SCOPE_DENIED: AI MCP control is disabled in Security Center on the controlled host".into(),
            );
        }
        let allowed = match scope {
            "terminal" | "terminal_exec" => self.mcp_allow_terminal_exec.load(Ordering::SeqCst),
            "file_read" => self.mcp_allow_file_read.load(Ordering::SeqCst),
            "file_write" => self.mcp_allow_file_write.load(Ordering::SeqCst),
            "screen_capture" => self.mcp_allow_screen_capture.load(Ordering::SeqCst),
            "gui_input" => self.mcp_allow_gui_input.load(Ordering::SeqCst),
            _ => false,
        };
        if !allowed {
            return Err(format!("MCP_SCOPE_DENIED: scope '{scope}' is not granted on the controlled host"));
        }
        Ok(())
    }

    fn system_telemetry(&self, _target_id: &str) -> Option<RemoteSystemTelemetry> {
        if self.is_shield_paused() {
            return None;
        }
        let (_, screen_locked) = self.query_host_lock_state("display-0");
        Some(collect_host_system_telemetry(self.pty_mgr.active_count(), screen_locked))
    }

    fn inspect_ui_tree(
        &self,
        target_id: &str,
        max_depth: u8,
        max_nodes: u16,
        clickable_only: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        if self.is_shield_paused() {
            return Err("AGENT_SHIELD_PAUSED: remote hosting is paused".into());
        }
        if !self.is_desktop_host() {
            return Err("CAPABILITY_UNSUPPORTED: semantic UI tree is disabled on mobile hosts for anti-spy security".into());
        }
        let mon = self
            .resolve_desktop_monitor(target_id)
            .ok_or_else(|| "CAPABILITY_UNSUPPORTED: no active desktop monitor available".to_owned())?;
        desktop_host::inspect_ui_tree(&mon, max_depth, max_nodes, clickable_only)
    }

    fn requires_pin(&self) -> bool {
        LocalAgentHostBackend::requires_pin(self)
    }

    fn has_credential_auth(&self) -> bool {
        self.has_static_pin() || self.effective_dynamic_token_enabled()
    }

    fn verify_pin(&self, pin: Option<&str>) -> bool {
        self.verify_pin_or_token(pin)
    }

    fn trusted_cloud_authority_pubkey(&self) -> Option<String> {
        kuku_remote::trusted_cloud_authority_pubkey()
    }

    fn requires_verification_for(
        &self,
        verified_client_account_uid: Option<&str>,
        _is_self_hosted: bool,
        _is_lan: bool,
    ) -> bool {
        if let (Some(client_uid), Some(host_uid)) = (
            verified_client_account_uid.map(str::trim).filter(|s| !s.is_empty()),
            self.bound_account_user_id(),
        ) && !host_uid.starts_with("private:")
            && client_uid == host_uid
        {
            return false;
        }
        true
    }

    fn verify_trusted_controller(
        &self,
        pubkey_hex: &str,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        // When the user explicitly turns on strict per-session verification, bypass the saved
        // device whitelist so every connection must enter the PIN/token or pass manual approval.
        if self.require_verify_for_same_account.load(Ordering::SeqCst) {
            return None;
        }
        self.trusted_controllers
            .verify_and_touch(pubkey_hex, now_epoch_ms())
    }

    fn enroll_trusted_controller(
        &self,
        controller_id: &str,
        pubkey_hex: &str,
        client_name: &str,
        client_platform: &str,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        if self.require_verify_for_same_account.load(Ordering::SeqCst) {
            return None;
        }
        let enrolled = self.trusted_controllers.enroll(
            controller_id,
            pubkey_hex,
            client_name,
            client_platform,
            Vec::new(),
            now_epoch_ms(),
        );
        if let Some(ref e) = enrolled {
            kuku_remote::append_security_audit_record(
                &self.host_data_dir,
                "trusted_controller_enrolled",
                controller_id,
                Some(&format!(
                    "client={} platform={} fp={} scopes={}",
                    e.display_name,
                    e.platform,
                    e.pubkey_fingerprint,
                    e.allowed_scopes.join(",")
                )),
            );
        }
        enrolled
    }

    fn check_controller_scope(
        &self,
        controller_pubkey_hex: Option<&str>,
        scope: &str,
    ) -> Result<(), String> {
        if scope == "terminal_exec" && !self.allows_remote_terminal() {
            return Err("TERMINAL_DISABLED: 被控端已关闭远程终端访问权限".into());
        }
        if let Some(pk) = controller_pubkey_hex
            && let Some(entry) = self
                .trusted_controllers
                .verify_and_touch(pk, now_epoch_ms())
            && !entry.has_scope(scope)
        {
            return Err(format!(
                "SCOPE_DENIED: 当前主控设备未获授 [{scope}] 能力范围，请在被控端安全中心重新授权"
            ));
        }
        Ok(())
    }

    fn on_security_event(&self, event: &str, session_id: &str, detail: Option<&str>) {
        self.record_local_audit(event, session_id, detail);
    }

    fn verify_pin_or_token(&self, credential: Option<&str>) -> bool {
        let Some(given) = credential.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if self.effective_dynamic_token_enabled()
            && let Ok(mut st) = self.dynamic_token_state.lock()
            && st.matches(given, now_epoch_ms())
        {
            return true;
        }
        if let Ok(guard) = self.security_pin.read()
            && let Some(ref expected) = *guard
            && !expected.trim().is_empty()
            && given == expected.trim()
        {
            return true;
        }
        false
    }

    fn verify_pin_channel_bound(&self, transcript_id: &[u8; 32], proof: &str) -> Option<bool> {
        let clean = proof.trim();
        if clean.is_empty() {
            return Some(false);
        }
        if self.effective_dynamic_token_enabled()
            && let Ok(mut st) = self.dynamic_token_state.lock()
        {
            let now = now_epoch_ms();
            st.ensure_current(now);
            if kuku_remote::verify_dynamic_token_channel_binding(
                transcript_id,
                clean,
                &st.current_token,
            ) {
                return Some(true);
            }
            if now <= st.prev_grace_until_ms
                && let Some(ref prev) = st.prev_token
                && kuku_remote::verify_dynamic_token_channel_binding(transcript_id, clean, prev)
            {
                return Some(true);
            }
        }
        if let Ok(guard) = self.security_pin.read()
            && let Some(ref expected) = *guard
            && !expected.trim().is_empty()
            && kuku_remote::verify_exact_pin_channel_binding(transcript_id, clean, expected)
        {
            return Some(true);
        }
        Some(false)
    }

    fn allows_manual_approval(&self) -> bool {
        !self.is_shield_paused()
    }

    fn enqueue_manual_approval(
        &self,
        _client_id: &str,
        client_name: &str,
        client_platform: &str,
        peer_desc: &str,
    ) -> Option<(String, tokio::sync::oneshot::Receiver<bool>)> {
        if self.is_shield_paused() {
            return None;
        }
        let now_ms = now_epoch_ms();
        let req_id = format!("apr_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
        let is_self_hosted = peer_desc.to_ascii_lowercase().contains("selfhosted")
            || peer_desc.to_ascii_lowercase().contains("self-hosted");
        let view = PendingControlApprovalView {
            request_id: req_id.clone(),
            client_name: if client_name.trim().is_empty() {
                "KuKu Controller".into()
            } else {
                client_name.trim().to_owned()
            },
            client_platform: client_platform.to_owned(),
            peer_addr: peer_desc.to_owned(),
            is_self_hosted,
            expires_at_ms: now_ms + 30_000,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Ok(mut list) = self.pending_approvals.lock() {
            list.retain(|s| s.view.expires_at_ms > now_ms && !s.tx.is_closed());
            if list.len() >= 6 {
                list.remove(0);
            }
            list.push(PendingApprovalSlot {
                view: view.clone(),
                tx,
            });
        }
        if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
            use tauri::{Emitter, Manager};
            let _ = app.emit("incoming-control-approval", &view);
            let timer_app = app.clone();
            let timer_req_id = req_id.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(30_100)).await;
                if let Some(st) = timer_app.try_state::<crate::RemoteAppState>() {
                    st.agent_backend.expire_manual_approval(&timer_req_id);
                }
            });
        }
        self.notify_guard_ui_changed();
        Some((req_id, rx))
    }

    fn cancel_manual_approval(&self, request_id: &str) {
        self.expire_manual_approval(request_id);
    }

    fn set_cursor_capture(&self, _target_id: &str, capture_cursor: bool) {
        if self.is_desktop_host() {
            desktop_host::set_cursor_capture_enabled(capture_cursor);
        }
    }

    fn sign_out_host_account(&self, caller_platform: &str) -> Result<(), String> {
        let caller = caller_platform.trim().to_ascii_lowercase();
        if !matches!(caller.as_str(), "android" | "ios") {
            return Err("仅手机端可远程退出其他设备账号，电脑端不可退出任何账号".into());
        }
        use tauri::{Emitter, Manager};
        let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) else {
            return Err("host app handle unavailable".into());
        };
        let Some(state) = app.try_state::<crate::RemoteAppState>() else {
            return Err("host state unavailable".into());
        };
        crate::commands::force_sign_out_state(&state, "signed_out_by_mobile");
        let _ = app.emit("account-remotely-signed-out", serde_json::json!({ "by": caller }));
        Ok(())
    }

    fn check_connection_allowed(&self) -> Result<(), (String, String)> {
        if self.is_shield_paused() {
            return Err((
                "agent_shield_paused".into(),
                "被控端当前未开启远程被控".into(),
            ));
        }
        Ok(())
    }

    fn session_kick_epoch(&self) -> u64 {
        self.session_kick_epoch.load(Ordering::SeqCst)
    }

    fn session_kick_message(&self) -> (String, String) {
        (
            "kicked_by_host_user".into(),
            "被控端用户已主动断开本次远程连接".into(),
        )
    }

    fn list_display_modes(
        &self,
        target_id: &str,
    ) -> Result<((u32, u32), (u32, u32), Vec<kuku_proto::DisplayResolutionOption>), String> {
        if self.is_desktop_host() {
            let mon = self
                .resolve_desktop_monitor(target_id)
                .ok_or_else(|| "找不到指定的被控显示器".to_owned())?;
            return desktop_host::list_monitor_display_modes(&mon);
        }
        let cur = self
            .list_targets()
            .into_iter()
            .find(|t| t.id == target_id)
            .map(|t| t.resolution)
            .unwrap_or((1080, 2400));
        Ok((
            cur,
            cur,
            vec![kuku_proto::DisplayResolutionOption {
                width: cur.0,
                height: cur.1,
                is_native: true,
            }],
        ))
    }

    fn set_display_resolution(
        &self,
        target_id: &str,
        width: u32,
        height: u32,
    ) -> Result<(u32, u32), String> {
        if !self.is_desktop_host() {
            return Err("移动端被控设备不支持修改物理屏幕分辨率，请使用画质档位调节清晰度".into());
        }
        let mon = self
            .resolve_desktop_monitor(target_id)
            .ok_or_else(|| "找不到指定的被控显示器".to_owned())?;
        let applied = desktop_host::set_monitor_display_resolution(&mon, width, height)?;
        // Force fresh capture pipeline re-sync at the newly applied resolution
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            desktop_host::stop_capture();
            if let Ok(mut g) = self.desktop_active_display.write() {
                *g = None;
            }
        }
        desktop_host::wake_capture(self.target_capture_fps.load(Ordering::Relaxed));
        Ok(applied)
    }

    fn create_virtual_display(
        &self,
        width: u32,
        height: u32,
        refresh_rate: u32,
        hi_dpi: bool,
        name: Option<&str>,
    ) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if !self.is_desktop_host() {
            return Err("VIRTUAL_DISPLAY_DESKTOP_ONLY: virtual extended displays require a desktop host".into());
        }
        let created = desktop_host::create_virtual_display(
            width.clamp(800, 3840),
            height.clamp(600, 2160),
            refresh_rate.clamp(30, 144),
            hi_dpi,
            name,
        )?;
        desktop_host::wake_capture(self.target_capture_fps.load(Ordering::Relaxed));
        Ok(created)
    }

    fn remove_virtual_display(&self, target_id: &str) -> Result<(), String> {
        if !self.is_desktop_host() {
            return Err("VIRTUAL_DISPLAY_NOT_FOUND: mobile host has no virtual display".into());
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let active_matches = self
                .desktop_active_display
                .read()
                .ok()
                .is_some_and(|g| g.as_deref() == Some(target_id) || target_id == "all");
            if active_matches {
                desktop_host::stop_capture();
                if let Ok(mut g) = self.desktop_active_display.write() {
                    *g = None;
                }
            }
        }
        desktop_host::remove_virtual_display(target_id)?;
        desktop_host::wake_capture(self.target_capture_fps.load(Ordering::Relaxed));
        Ok(())
    }

    fn on_controller_connected(
        &self,
        session_id: &str,
        client_name: &str,
        client_platform: &str,
        peer_desc: &str,
        is_relay: bool,
    ) {
        let now = now_epoch_ms();
        let entry = ActiveControllerSessionView {
            session_id: session_id.to_owned(),
            client_name: if client_name.trim().is_empty() {
                "KuKu Controller".into()
            } else {
                client_name.trim().to_owned()
            },
            client_platform: client_platform.to_owned(),
            peer_addr: peer_desc.to_owned(),
            is_relay,
            connected_at_ms: now,
            last_activity_kind: "stream_view".into(),
            last_activity_detail: None,
            last_activity_at_ms: now,
        };
        if let Ok(mut list) = self.active_controllers.write() {
            list.retain(|s| s.session_id != session_id);
            list.push(entry.clone());
        }
        kuku_remote::append_security_audit_record(
            &self.host_data_dir,
            "session_connected",
            session_id,
            Some(&format!(
                "client={} platform={} peer={} relay={is_relay}",
                entry.client_name, entry.client_platform, entry.peer_addr
            )),
        );
        self.last_guard_push_ms.store(now, Ordering::Relaxed);
        if self.os_platform == "android" && !self.is_shield_paused() {
            self.request_h264_keyframe("primary");
        }
        self.notify_guard_ui_changed();
    }

    fn on_controller_activity(
        &self,
        session_id: &str,
        activity_kind: &str,
        detail: Option<&str>,
    ) {
        let now = now_epoch_ms();
        let mut kind_changed = false;
        if let Ok(mut list) = self.active_controllers.write()
            && let Some(sess) = list.iter_mut().find(|s| s.session_id == session_id) {
                let next_detail = detail.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
                if sess.last_activity_kind != activity_kind || sess.last_activity_detail != next_detail {
                    kind_changed = true;
                    sess.last_activity_kind = activity_kind.to_owned();
                    sess.last_activity_detail = next_detail;
                }
                sess.last_activity_at_ms = now;
            }
        let prev_push = self.last_guard_push_ms.load(Ordering::Relaxed);
        if kind_changed || now.saturating_sub(prev_push) >= 5_000 {
            self.last_guard_push_ms.store(now, Ordering::Relaxed);
            self.notify_guard_ui_changed();
        }
    }

    fn on_controller_disconnected(&self, session_id: &str) {
        let mut became_empty = false;
        if let Ok(mut list) = self.active_controllers.write() {
            list.retain(|s| s.session_id != session_id);
            became_empty = list.is_empty();
        }
        if became_empty {
            self.blackout_enabled.store(false, Ordering::SeqCst);
            self.clear_queued_audio();
            #[cfg(target_os = "android")]
            {
                self.release_all_held_android_inputs();
                self.sync_android_blackout(false);
            }
            if self.is_desktop_host() {
                self.release_all_held_desktop_inputs_with_force(true);
                desktop_host::set_cursor_capture_enabled(false);
                desktop_host::set_privacy_blackout(false);
                desktop_host::restore_all_display_resolutions();
                desktop_host::stop_capture();
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if let Ok(mut g) = self.desktop_active_display.write() {
                    *g = None;
                }
            }
        }
        self.notify_guard_ui_changed();
    }

    fn bound_account_user_id(&self) -> Option<String> {
        self.bound_user_id.read().ok().and_then(|g| g.clone())
    }

    fn staging_dir(&self) -> PathBuf {
        self.staging_dir.clone()
    }

    fn list_targets(&self) -> Vec<RemoteTargetSummary> {
        if self.is_desktop_host() {
            let monitors = desktop_host::list_monitors();
            let count = monitors.len().min(u8::MAX as usize).max(1) as u8;
            let kind = self.desktop_node_kind();
            let status = if self.is_shield_paused() {
                "stopped".to_owned()
            } else {
                "online".to_owned()
            };
            let term_caps = if self.allow_remote_terminal.load(Ordering::SeqCst) {
                Some(TerminalTargetCapabilities::for_node_kind(kind, "user_home"))
            } else {
                None
            };
            let mcp_caps = Some(self.current_mcp_capabilities());
            if monitors.is_empty() {
                let (screen_ok, _) = self.permission_grants();
                let mut caps = TargetCapabilities::for_desktop_host(kind, 1, 60);
                let (res, hz) = if kind == RemoteNodeKind::LinuxDesktop && !screen_ok {
                    caps.media.codecs.clear();
                    caps.media.max_refresh_rate = 0;
                    caps.input = kuku_proto::InputCapabilities {
                        multitouch_slots: 0,
                        hid_keyboard: false,
                        gamepad: false,
                        relative_mouse: false,
                        cursor_shape_sync: false,
                    };
                    ((0, 0), 0)
                } else {
                    ((1920, 1080), 60)
                };
                caps.terminal = term_caps;
                caps.mcp = mcp_caps;
                return vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: format!("{} · Display 1", self.current_host_name()),
                    status,
                    resolution: res,
                    refresh_rate: hz,
                    android_api: None,
                    capabilities: caps,
                    battery_percent: None,
                }];
            }
            return monitors
                .into_iter()
                .map(|m| {
                    let mut caps = TargetCapabilities::for_desktop_host(kind, count, m.refresh_rate);
                    if let Some(ref mut d) = caps.desktop {
                        d.is_virtual = m.is_virtual;
                    }
                    caps.terminal = term_caps.clone();
                    caps.mcp = mcp_caps.clone();
                    RemoteTargetSummary {
                        id: m.id,
                        name: m.name,
                        status: status.clone(),
                        resolution: (m.width, m.height),
                        refresh_rate: m.refresh_rate,
                        android_api: None,
                        capabilities: caps,
                        battery_percent: None,
                    }
                })
                .collect();
        }
        if !cfg!(any(target_os = "android", target_os = "ios"))
            && !matches!(self.os_platform.as_str(), "android" | "ios")
        {
            return Vec::new();
        }
        let (vw, vh) = self
            .video_dimensions
            .read()
            .ok()
            .map(|g| *g)
            .unwrap_or((0, 0));
        let (w, h) = if vw > 0 && vh > 0 {
            (vw, vh)
        } else {
            self.latest_frame
                .read()
                .map(|g| (g.0, g.1))
                .unwrap_or((360, 640))
        };
        let bat = self.battery_percent.load(Ordering::Relaxed);
        let max_hz = if self.os_platform == "android" {
            u32::from(self.android_max_refresh_hz.load(Ordering::Relaxed).clamp(30, 120))
        } else {
            90
        };
        let mut caps = TargetCapabilities::for_physical_android_phone(max_hz);
        if self.os_platform == "android" && self.android_status_synced.load(Ordering::Relaxed) {
            caps.input.multitouch_slots = if self.android_a11y_granted.load(Ordering::Relaxed) {
                10
            } else {
                0
            };
        }
        vec![RemoteTargetSummary {
            id: "primary".into(),
            name: self.current_host_name(),
            status: if self.is_shield_paused() {
                "stopped".into()
            } else {
                "online".into()
            },
            resolution: (w, h),
            refresh_rate: max_hz,
            android_api: Some(35),
            capabilities: caps,
            battery_percent: if bat <= 100 { Some(bat) } else { None },
        }]
    }

    fn start_target(&self, target_id: &str) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host() {
            if !target_id.starts_with("display-") && target_id != "primary" {
                return Err(format!("unknown desktop display {target_id}"));
            }
            return Ok(());
        }
        if target_id != "primary" {
            return Err(format!("unknown agent target {target_id}"));
        }
        Ok(())
    }

    fn stop_target(&self, target_id: &str) -> Result<(), String> {
        if self.is_desktop_host() {
            if !target_id.starts_with("display-") && target_id != "primary" {
                return Err(format!("unknown desktop display {target_id}"));
            }
            desktop_host::stop_capture();
            return Ok(());
        }
        if target_id != "primary" {
            return Err(format!("unknown agent target {target_id}"));
        }
        self.blackout_enabled.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn clone_target(&self, _target_id: &str, _new_name: Option<&str>) -> Result<String, String> {
        Err("physical_device_clone_unsupported".into())
    }

    fn list_apps(&self, _target_id: &str) -> Result<Vec<RemoteAppEntry>, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>()
                    && let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "listInstalledApps",
                        serde_json::json!({}),
                    )
                        && let Some(arr) = res.get("apps").and_then(|v| v.as_array()) {
                            let mut parsed = Vec::with_capacity(arr.len());
                            for item in arr {
                                let Some(pkg) = item.get("packageName").and_then(|v| v.as_str()) else {
                                    continue;
                                };
                                parsed.push(RemoteAppEntry {
                                    package_name: pkg.to_owned(),
                                    label: item
                                        .get("label")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(pkg)
                                        .to_owned(),
                                    version_name: item
                                        .get("versionName")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("1.0")
                                        .to_owned(),
                                    is_game: item
                                        .get("isGame")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false),
                                    recommended_orientation: item
                                        .get("recommendedOrientation")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("portrait")
                                        .to_owned(),
                                    icon_data_url: None,
                                });
                            }
                            if !parsed.is_empty() {
                                parsed.sort_by(|a, b| {
                                    b.is_game
                                        .cmp(&a.is_game)
                                        .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
                                });
                                if let Ok(mut cat) = self.apps_catalog.write() {
                                    *cat = parsed.clone();
                                }
                                return Ok(parsed);
                            }
                        }
        }
        Ok(self
            .apps_catalog
            .read()
            .map(|g| g.clone())
            .unwrap_or_default())
    }

    fn launch_app(
        &self,
        _target_id: &str,
        package_name: &str,
        _auto_start: bool,
        _orientation: Option<&str>,
    ) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if let Ok(mut g) = self.launched_packages.lock() {
            g.push(package_name.to_owned());
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let res = handle
                        .0
                        .run_mobile_plugin::<serde_json::Value>(
                            "launchApp",
                            serde_json::json!({ "packageName": package_name }),
                        )
                        .map_err(|e| e.to_string())?;
                    return Ok(res
                        .get("detail")
                        .and_then(|v| v.as_str())
                        .unwrap_or("launched")
                        .to_owned());
                }
        }
        Ok(format!("agent queued launch for {package_name}"))
    }

    fn install_staged_package(
        &self,
        target_id: &str,
        package_path: &Path,
        auto_launch: bool,
    ) -> Result<(Option<String>, String), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let meta = kuku_apk::inspect_package_file(package_path).map_err(|e| e.to_string())?;
        if let Ok(mut g) = self.installed_packages.lock() {
            g.push(meta.package_name.clone());
        }
        if let Ok(mut catalog) = self.apps_catalog.write()
            && !catalog.iter().any(|a| a.package_name == meta.package_name) {
                catalog.push(RemoteAppEntry {
                    package_name: meta.package_name.clone(),
                    label: meta.app_label.clone(),
                    version_name: meta.version_name.clone(),
                    is_game: meta.is_game,
                    recommended_orientation: meta.recommended_orientation.clone(),
                    icon_data_url: None,
                });
            }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let res = handle
                        .0
                        .run_mobile_plugin::<serde_json::Value>(
                            "installSplitPackages",
                            serde_json::json!({
                                "packageFiles": [package_path.to_string_lossy().to_string()]
                            }),
                        )
                        .map_err(|e| e.to_string())?;
                    let detail = res
                        .get("detail")
                        .and_then(|v| v.as_str())
                        .unwrap_or("PackageInstaller completed")
                        .to_owned();
                    if auto_launch {
                        let _ = self.launch_app(
                            target_id,
                            &meta.package_name,
                            true,
                            Some(&meta.recommended_orientation),
                        );
                    }
                    return Ok((Some(meta.package_name), detail));
                }
        }
        if auto_launch {
            let _ = self.launch_app(
                target_id,
                &meta.package_name,
                true,
                Some(&meta.recommended_orientation),
            );
        }
        Ok((
            Some(meta.package_name.clone()),
            format!("staged for PackageInstaller.Session: {}", package_path.display()),
        ))
    }

    fn list_remote_files(
        &self,
        _target_id: &str,
        path: Option<&str>,
    ) -> Result<(String, Option<String>, Vec<RemoteFileEntry>), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        #[cfg(target_os = "windows")]
        if self.is_desktop_host()
            && path.is_some_and(|p| matches!(p.trim(), "@drives" | "/@drives"))
        {
            let mut entries = Vec::new();
            for letter in b'A'..=b'Z' {
                let drive_fs = format!("{}:\\", letter as char);
                if PathBuf::from(&drive_fs).is_dir() {
                    let label = format!("{}:", letter as char);
                    entries.push(RemoteFileEntry {
                        name: label.clone(),
                        path: format!("/{label}"),
                        is_dir: true,
                        size_bytes: 0,
                        modified_ms: 0,
                    });
                }
            }
            return Ok(("/@drives".into(), None, entries));
        }
        let (fs_dir, display_dir, parent) = self.resolve_agent_file_path(path)?;
        let rd = fs::read_dir(&fs_dir)
            .map_err(|e| format!("unable to read {display_dir}: {e}"))?;
        let mut entries = Vec::new();
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if !self.is_desktop_host() && name.starts_with('.') {
                continue;
            }
            let Ok(meta) = item.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            let size_bytes = if is_dir { 0 } else { meta.len() };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let child_path = if display_dir == "/" {
                format!("/{name}")
            } else {
                format!("{display_dir}/{name}")
            };
            entries.push(RemoteFileEntry {
                name,
                path: child_path,
                is_dir,
                size_bytes,
                modified_ms,
            });
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok((display_dir, parent, entries))
    }

    fn create_remote_dir(&self, _target_id: &str, path: &str) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let (fs_dir, display_dir, _) = self.resolve_agent_file_path(Some(path))?;
        if display_dir == "/" {
            return Err("cannot recreate root directory".into());
        }
        fs::create_dir_all(&fs_dir).map_err(|e| format!("unable to create directory: {e}"))
    }

    fn delete_remote_file(&self, _target_id: &str, path: &str) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let (fs_path, display_path, _) = self.resolve_agent_file_path(Some(path))?;
        if display_path == "/" {
            return Err("cannot delete root directory".into());
        }
        let meta = fs::metadata(&fs_path).map_err(|e| format!("not found: {e}"))?;
        if meta.is_dir() {
            fs::remove_dir_all(&fs_path).map_err(|e| format!("unable to delete folder: {e}"))
        } else {
            fs::remove_file(&fs_path).map_err(|e| format!("unable to delete file: {e}"))
        }
    }

    fn push_staged_file_to(
        &self,
        _target_id: &str,
        staged_path: &Path,
        original_name: &str,
        dest_dir: Option<&str>,
    ) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let default_dest = if self.is_desktop_host() {
            "/Downloads/KuKuShare"
        } else {
            "/Download/KuKuShare"
        };
        let target_dir_str = dest_dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_dest);
        let (fs_dir, display_dir, _) = self.resolve_agent_file_path(Some(target_dir_str))?;
        fs::create_dir_all(&fs_dir).map_err(|e| format!("unable to create destination dir: {e}"))?;
        let clean_name = Path::new(original_name)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("shared-file.bin");
        let dest = fs_dir.join(clean_name);
        fs::copy(staged_path, &dest).map_err(|e| format!("unable to copy file: {e}"))?;
        let joined = if display_dir == "/" {
            format!("/{clean_name}")
        } else {
            format!("{display_dir}/{clean_name}")
        };
        Ok(joined)
    }

    fn stage_remote_file_for_download(
        &self,
        _target_id: &str,
        remote_path: &str,
    ) -> Result<(PathBuf, String, bool), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let (fs_path, display_path, _) = self.resolve_agent_file_path(Some(remote_path))?;
        if display_path == "/" || !fs_path.is_file() {
            return Err("target path is not a downloadable file".into());
        }
        let name = fs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download.bin")
            .to_owned();
        Ok((fs_path, name, false))
    }

    fn set_blackout_keepawake(&self, _target_id: &str, enabled: bool) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        self.blackout_enabled.store(enabled, Ordering::SeqCst);
        #[cfg(target_os = "android")]
        self.sync_android_blackout(enabled);
        if self.is_desktop_host() {
            desktop_host::set_privacy_blackout(enabled);
        }
        self.notify_guard_ui_changed();
        Ok(())
    }

    fn get_clipboard(&self, _target_id: &str) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host()
            && let Ok(txt) = desktop_host::get_clipboard() {
                if let Ok(mut g) = self.clipboard.write() {
                    *g = txt.clone();
                }
                return Ok(txt);
            }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>()
                    && let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "getSystemClipboard",
                        serde_json::json!({}),
                    )
                        && let Some(txt) = res.get("text").and_then(|v| v.as_str()) {
                            if let Ok(mut g) = self.clipboard.write() {
                                *g = txt.to_owned();
                            }
                            return Ok(txt.to_owned());
                        }
        }
        #[cfg(target_os = "ios")]
        {
            unsafe extern "C" {
                fn kuku_ios_get_clipboard() -> *mut std::ffi::c_char;
                fn kuku_ios_free_str(ptr: *mut std::ffi::c_char);
            }
            let raw = unsafe { kuku_ios_get_clipboard() };
            if !raw.is_null() {
                let txt = unsafe { std::ffi::CStr::from_ptr(raw) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { kuku_ios_free_str(raw) };
                if let Ok(mut g) = self.clipboard.write() {
                    *g = txt.clone();
                }
                return Ok(txt);
            }
        }
        Ok(self.clipboard.read().map(|g| g.clone()).unwrap_or_default())
    }

    fn set_clipboard(&self, _target_id: &str, text: &str) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if let Ok(mut g) = self.clipboard.write() {
            *g = text.to_owned();
        }
        if self.is_desktop_host() {
            let _ = desktop_host::set_clipboard(text);
        }
        #[cfg(target_os = "ios")]
        {
            unsafe extern "C" {
                fn kuku_ios_set_clipboard(utf8: *const std::ffi::c_char) -> i32;
            }
            if let Ok(cstr) = std::ffi::CString::new(text) {
                unsafe {
                    let _ = kuku_ios_set_clipboard(cstr.as_ptr());
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setSystemClipboard",
                        serde_json::json!({ "text": text }),
                    );
                }
        }
        Ok(())
    }

    fn latest_frame_seq(&self, target_id: &str) -> Option<u32> {
        if self.is_shield_paused() {
            return None;
        }
        if self.is_desktop_host() {
            let now = now_epoch_ms();
            self.desktop_last_poll_ms.store(now, Ordering::Relaxed);
            let mon = self.resolve_desktop_monitor(target_id)?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                if self.prefer_h264.load(Ordering::Relaxed) && desktop_host::latest_h264_seq() > 0 {
                    // Zero-copy SCStream -> VideoToolbox H.264 is active; avoid falling back to RGBA path.
                    return None;
                }
                let need_start = self
                    .desktop_active_display
                    .read()
                    .ok()
                    .map(|g| g.as_deref() != Some(mon.id.as_str()))
                    .unwrap_or(true)
                    || (desktop_host::latest_capture_seq() == 0 && desktop_host::latest_h264_seq() == 0);
                if need_start
                    && desktop_host::permission_status().screen_capture_granted
                    && desktop_host::ensure_capture_started(&mon, mon.refresh_rate.clamp(30, 144))
                    && let Ok(mut g) = self.desktop_active_display.write() {
                        *g = Some(mon.id.clone());
                    }
                let seq = desktop_host::latest_capture_seq();
                return if seq > 0 { Some(seq) } else { None };
            }
            #[cfg(target_os = "windows")]
            {
                let _ = now;
                desktop_host::register_frame_notify(&self.frame_notify);
                let fps = self.target_capture_fps.load(Ordering::Relaxed).clamp(15, 144);
                let seq = desktop_host::latest_capture_seq_for(&mon, fps);
                return if seq > 0 { Some(seq) } else { None };
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                let _ = mon;
                return None;
            }
        }
        Some(self.last_frame_seq.load(Ordering::SeqCst))
    }

    fn latest_rgba_frame(&self, target_id: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
        if self.is_shield_paused() {
            return None;
        }
        if self.is_desktop_host() {
            let now = now_epoch_ms();
            self.desktop_last_poll_ms.store(now, Ordering::Relaxed);
            let mon = self.resolve_desktop_monitor(target_id)?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                let need_start = self
                    .desktop_active_display
                    .read()
                    .ok()
                    .map(|g| g.as_deref() != Some(mon.id.as_str()))
                    .unwrap_or(true)
                    || (desktop_host::latest_capture_seq() == 0 && desktop_host::latest_h264_seq() == 0);
                if need_start
                    && desktop_host::permission_status().screen_capture_granted
                    && desktop_host::ensure_capture_started(&mon, mon.refresh_rate.clamp(30, 144))
                    && let Ok(mut g) = self.desktop_active_display.write() {
                        *g = Some(mon.id.clone());
                    }
                let cur_seq = self.last_frame_seq.load(Ordering::SeqCst);
                if let Some((w, h, seq, rgba)) = desktop_host::take_captured_rgba(cur_seq) {
                    let frame = (w, h, seq, 0u16, Arc::new(rgba));
                    if let Ok(mut g) = self.latest_frame.write() {
                        *g = frame.clone();
                    }
                    self.last_frame_seq.store(seq, Ordering::SeqCst);
                    return Some(frame);
                }
                if cur_seq == 0 {
                    return None;
                }
                return self.latest_frame.read().ok().map(|g| g.clone());
            }
            #[cfg(target_os = "windows")]
            {
                let _ = now;
                desktop_host::register_frame_notify(&self.frame_notify);
                let fps = self.target_capture_fps.load(Ordering::Relaxed).clamp(15, 144);
                let (w, h, seq, rot, rgba_arc) =
                    desktop_host::latest_captured_rgba_arc(&mon, fps)?;
                let prev_seq = self.last_frame_seq.swap(seq, Ordering::SeqCst);
                if seq != prev_seq {
                    let prev_arc = if let Ok(mut g) = self.latest_frame.write() {
                        let old =
                            std::mem::replace(&mut *g, (w, h, seq, rot, Arc::clone(&rgba_arc)));
                        Some(old.4)
                    } else {
                        None
                    };
                    if let Some(old_arc) = prev_arc {
                        desktop_host::recycle_rgba_arc(old_arc);
                    }
                }
                return Some((w, h, seq, rot, rgba_arc));
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                let _ = mon;
                return None;
            }
        }
        #[cfg(target_os = "ios")]
        if self.os_platform == "ios" {
            let cur_seq = self.last_frame_seq.load(Ordering::SeqCst);
            let short_cap = self.target_max_height.load(Ordering::Relaxed);
            let mut w = 0u32;
            let mut h = 0u32;
            let mut seq = 0u32;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len: usize = 0;
            let got = unsafe {
                kuku_ios_take_rgba_frame(cur_seq, &mut w, &mut h, &mut seq, &mut ptr, &mut len)
            };
            if got != 0 && !ptr.is_null() && len > 0 {
                let slice = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
                unsafe { kuku_ios_free_buf(ptr) };
                let (out_w, out_h, out_rgba) =
                    desktop_host::downscale_rgba_short_edge(w, h, &slice, short_cap)
                        .unwrap_or((w, h, slice));
                let frame = (out_w, out_h, seq, 0u16, Arc::new(out_rgba));
                if let Ok(mut g) = self.latest_frame.write() {
                    *g = frame.clone();
                }
                self.last_frame_seq.store(seq, Ordering::SeqCst);
                return Some(frame);
            }
        }
        self.latest_frame.read().ok().map(|g| g.clone())
    }

    fn frame_notify(&self) -> Option<&tokio::sync::Notify> {
        #[cfg(any(target_os = "windows", target_os = "android"))]
        {
            Some(&self.frame_notify)
        }
        #[cfg(not(any(target_os = "windows", target_os = "android")))]
        {
            None
        }
    }

    fn latest_h264_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<(u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
        self.latest_video_frame(target_id, after_seq)
            .map(|(_, w, h, seq, rot, is_key, bytes)| (w, h, seq, rot, is_key, bytes))
    }

    fn latest_video_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<(kuku_proto::VideoFrameCodec, u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
        if self.is_shield_paused() {
            return None;
        }
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            let now = now_epoch_ms();
            self.desktop_last_poll_ms.store(now, Ordering::Relaxed);
            let mon = self.resolve_desktop_monitor(target_id)?;
            let need_start = self
                .desktop_active_display
                .read()
                .ok()
                .map(|g| g.as_deref() != Some(mon.id.as_str()))
                .unwrap_or(true);
            if need_start
                && desktop_host::permission_status().screen_capture_granted
                && desktop_host::ensure_capture_started(&mon, mon.refresh_rate.clamp(30, 144))
                && let Ok(mut g) = self.desktop_active_display.write() {
                    *g = Some(mon.id.clone());
                }
            if let Some((is_hevc, w, h, seq, is_key, annex_b)) =
                desktop_host::take_captured_video(after_seq)
            {
                let codec = if is_hevc {
                    kuku_proto::VideoFrameCodec::HevcAnnexB
                } else {
                    kuku_proto::VideoFrameCodec::H264AnnexB
                };
                return Some((codec, w, h, seq, 0, is_key, Arc::new(annex_b)));
            }
            return None;
        }
        let _ = target_id;
        // Non-destructive ring lookup so ≥2 simultaneous controllers never steal P-frames from each other,
        // backed by `latest_idr_unit` so a reconnecting controller (`after_seq == 0`) ALWAYS receives a
        // valid SPS/PPS+IDR anchor and triggers a static-screen IDR nudge if newer P-frames exist!
        let (chosen_opt, need_fresh_idr) = {
            let hq = self.h264_queue.lock().ok()?;
            if after_seq == 0 {
                let idr = hq
                    .iter()
                    .rev()
                    .find(|f| f.keyframe)
                    .cloned()
                    .or_else(|| self.latest_idr_unit.lock().ok().and_then(|g| g.clone()));
                let stale_or_missing = match &idr {
                    None => true,
                    Some(anchor) => hq.back().is_some_and(|tail| tail.seq > anchor.seq),
                };
                (idr, stale_or_missing)
            } else if hq.is_empty() {
                (None, false)
            } else {
                let next_unit = hq
                    .iter()
                    .rev()
                    .find(|f| f.seq > after_seq && f.keyframe)
                    .or_else(|| {
                        if hq.front().is_some_and(|f| f.keyframe) {
                            hq.iter().find(|f| f.seq > after_seq)
                        } else {
                            None
                        }
                    })
                    .cloned();
                (next_unit, false)
            }
        };
        if need_fresh_idr {
            if chosen_opt.is_some() {
                self.request_proactive_h264_keyframe_throttled(100);
            } else {
                self.request_h264_keyframe("");
            }
        }
        let chosen = chosen_opt?;
        let codec = if chosen.is_hevc {
            kuku_proto::VideoFrameCodec::HevcAnnexB
        } else {
            kuku_proto::VideoFrameCodec::H264AnnexB
        };
        Some((
            codec,
            chosen.width,
            chosen.height,
            chosen.seq,
            chosen.rotation_deg,
            chosen.keyframe,
            chosen.annex_b,
        ))
    }

    fn has_native_h264_ring(&self, _target_id: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.is_desktop_host()
        }
        #[cfg(target_os = "android")]
        {
            (self.android_capturing.load(Ordering::Relaxed)
                && self.prefer_h264.load(Ordering::Relaxed))
                || self.h264_queue.lock().ok().is_some_and(|q| !q.is_empty())
                || self.latest_idr_unit.lock().ok().is_some_and(|u| u.is_some())
        }
        #[cfg(not(any(target_os = "macos", target_os = "android")))]
        {
            false
        }
    }

    fn request_h264_keyframe(&self, _target_id: &str) {
        self.h264_keyframe_requests.fetch_add(1, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            desktop_host::request_h264_keyframe();
        }
        #[cfg(target_os = "android")]
        {
            if android_jni_bridge::try_request_keyframe_jni() {
                return;
            }
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "requestH264Keyframe",
                        serde_json::json!({}),
                    );
                }
        }
    }

    fn set_h264_bitrate(&self, _target_id: &str, bitrate_bps: u32) {
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            desktop_host::set_h264_bitrate(bitrate_bps);
        }
        #[cfg(target_os = "android")]
        {
            if android_jni_bridge::try_update_bitrate_jni(bitrate_bps.min(i32::MAX as u32) as i32) {
                return;
            }
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setH264Bitrate",
                        serde_json::json!({ "bitrateBps": bitrate_bps }),
                    );
                }
        }
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        let _ = bitrate_bps;
    }

    fn set_h264_fps(&self, _target_id: &str, fps: u32) {
        self.target_capture_fps
            .store(fps.clamp(12, 144), Ordering::Relaxed);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if self.is_desktop_host() {
            desktop_host::set_capture_fps(fps.clamp(12, 144));
        }
        #[cfg(target_os = "android")]
        {
            let clamped = fps.clamp(15, 120) as i32;
            if android_jni_bridge::try_update_stream_shape_jni(-1, clamped, -1) {
                return;
            }
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setStreamShape",
                        serde_json::json!({ "fps": fps.clamp(15, 120) }),
                    );
                }
        }
        #[cfg(not(any(
            target_os = "android",
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        )))]
        let _ = fps;
    }

    fn set_h264_max_height(&self, _target_id: &str, max_height_px: u32) {
        self.target_max_height.store(max_height_px, Ordering::Relaxed);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if self.is_desktop_host() {
            desktop_host::set_max_height(max_height_px);
        }
        #[cfg(target_os = "android")]
        {
            let edge = max_height_px.min(4096) as i32;
            if android_jni_bridge::try_update_stream_shape_jni(edge, -1, -1) {
                return;
            }
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setStreamShape",
                        serde_json::json!({ "maxShortEdge": max_height_px }),
                    );
                }
        }
    }

    fn set_preferred_stream_h264(&self, _target_id: &str, prefer_h264: bool) {
        self.prefer_h264.store(prefer_h264, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            desktop_host::set_h264_mode(prefer_h264);
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setCaptureMode",
                        serde_json::json!({ "h264": prefer_h264 }),
                    );
                }
        }
    }

    fn set_preferred_stream_hevc(&self, _target_id: &str, prefer_hevc: bool) {
        self.prefer_hevc.store(prefer_hevc, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            desktop_host::set_hevc_mode(prefer_hevc);
        }
        #[cfg(target_os = "android")]
        {
            if android_jni_bridge::try_update_stream_shape_jni(-1, -1, if prefer_hevc { 1 } else { 0 }) {
                return;
            }
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setStreamShape",
                        serde_json::json!({ "hevc": prefer_hevc }),
                    );
                }
        }
    }

    fn targets_topology_epoch(&self) -> u64 {
        if self.is_desktop_host() {
            desktop_host::monitor_topology_epoch()
        } else {
            0
        }
    }

    fn last_capture_tenths_ms(&self, target_id: &str) -> Option<u16> {
        #[cfg(target_os = "windows")]
        if self.is_desktop_host() {
            let mon = self.resolve_desktop_monitor(target_id)?;
            return desktop_host::last_capture_tenths_ms_for(&mon.id);
        }
        let _ = target_id;
        None
    }

    fn latest_cursor_shape(&self, _target_id: &str) -> Option<CursorShapeSync> {
        if self.is_shield_paused() || !self.is_desktop_host() {
            return None;
        }
        Some(desktop_host::current_cursor_shape())
    }

    fn next_audio_frame(&self, _target_id: &str, after_seq: u32) -> Option<(u32, Arc<Vec<u8>>)> {
        if self.is_shield_paused() {
            return None;
        }
        if self.is_desktop_host() {
            return desktop_host::take_captured_audio(after_seq);
        }
        let mut q = self.audio_ring.lock().ok()?;
        if q.is_empty() {
            return None;
        }
        if after_seq == 0 {
            let last_ms = self.last_audio_push_ms.load(Ordering::Relaxed);
            if last_ms > 0 && now_epoch_ms().saturating_sub(last_ms) > 500 {
                q.clear();
                return None;
            }
            return q.back().cloned();
        }
        q.iter()
            .find(|(s, _)| s.wrapping_sub(after_seq) < 0x8000_0000 && *s != after_seq)
            .cloned()
    }

    fn send_key_combo(&self, _target_id: &str, combo: &str) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if matches!(
            combo.trim().to_ascii_lowercase().as_str(),
            "release_all_modifiers" | "release_all"
        ) {
            if self.is_desktop_host() {
                self.release_all_held_desktop_inputs_with_force(true);
            }
            return Ok("released all modifiers".into());
        }
        if self.is_desktop_host() {
            return desktop_host::send_key_combo(combo);
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            let action = match combo.trim().to_ascii_lowercase().as_str() {
                "lock_screen" | "win_l" => Some(("lock", 3)),
                "alt_tab" | "cmd_tab" | "recents" | "mission_control" => Some(("recents", 2)),
                "win_d" | "show_desktop" | "home" => Some(("home", 1)),
                "back" => Some(("back", 0)),
                "notifications" | "notification_shade" => Some(("notifications", 7)),
                _ => None,
            };
            if let Some((act, code)) = action {
                if matches!(android_jni_bridge::try_perform_nav_jni(code), Some(true)) {
                    return Ok(format!("performed Android global action {act}"));
                }
                if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone())
                    && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                        let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                            "performGlobalNav",
                            serde_json::json!({ "action": act }),
                        );
                        return Ok(format!("performed Android global action {act}"));
                    }
            }
        }
        Err(format!("unsupported key combo '{combo}'"))
    }

    fn wake_capture(&self, _target_id: &str, moving_fps: u32) {
        if self.is_shield_paused() {
            return;
        }
        if self.is_desktop_host() {
            desktop_host::wake_capture(moving_fps.clamp(15, 144));
        }
    }

    fn dispatch_input(&self, target_id: &str, packet: KrpInputPacket) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host() {
            if matches!(packet, KrpInputPacket::ReleaseAll) {
                self.release_all_held_desktop_inputs();
                self.input_events_received.fetch_add(1, Ordering::SeqCst);
                return Ok(());
            }
            self.last_desktop_input_ms.store(now_epoch_ms(), Ordering::Relaxed);
            // Exclude latching lock keys (`CapsLock=0x39`, `ScrollLock=0x47`, `NumLock=0x53`)
            // so `release_all_held_desktop_inputs()` never synthesizes stray lock-state flips!
            if let KrpInputPacket::HidKey { usb_hid_usage, pressed, .. } = &packet
                && !matches!(*usb_hid_usage, 0x39 | 0x47 | 0x53)
                && let Ok(mut keys) = self.held_hid_keys.lock() {
                    if *pressed {
                        keys.insert(*usb_hid_usage);
                    } else {
                        keys.remove(usb_hid_usage);
                    }
                }
            if let Some(mon) = self.resolve_desktop_monitor(target_id)
                && let Ok(mut st) = self.desktop_input_state.lock() {
                    desktop_host::dispatch_input(&mon, &mut st, &packet)?;
                }
            self.input_events_received.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        #[cfg(target_os = "android")]
        {
            use kuku_proto::NavActionCode;
            use tauri::Manager;
            let app_opt = self.app_handle.read().ok().and_then(|g| g.clone());
            let (w, h) = self
                .video_dimensions
                .read()
                .ok()
                .filter(|vd| vd.0 > 0 && vd.1 > 0)
                .map(|vd| (vd.0 as f32, vd.1 as f32))
                .or_else(|| {
                    self.latest_frame
                        .read()
                        .ok()
                        .map(|g| (g.0.max(1) as f32, g.1.max(1) as f32))
                })
                .unwrap_or((1080.0, 2400.0));

            let send_touch = |pointer_id: i32, phase: &str, nx: f32, ny: f32| {
                let code = match phase {
                    "down" => 0,
                    "move" => 1,
                    "up" => 2,
                    _ => 3,
                };
                let cnx = nx.clamp(0.0_f32, 1.0_f32);
                let cny = ny.clamp(0.0_f32, 1.0_f32);
                if matches!(
                    android_jni_bridge::try_dispatch_touch_jni(pointer_id, code, cnx, cny),
                    Some(true)
                ) {
                    return;
                }
                if let Some(ref app) = app_opt
                    && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                        let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                            "dispatchTouch",
                            serde_json::json!({
                                "pointerId": pointer_id,
                                "phase": phase,
                                "normX": cnx,
                                "normY": cny,
                            }),
                        );
                    }
            };

            let send_nav = |act: &str, code: i32| {
                if matches!(android_jni_bridge::try_perform_nav_jni(code), Some(true)) {
                    return;
                }
                if let Some(ref app) = app_opt
                    && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                        let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                            "performGlobalNav",
                            serde_json::json!({ "action": act }),
                        );
                    }
            };

            match &packet {
                KrpInputPacket::Multitouch { slots, normalized } => {
                    for slot in slots {
                        let phase = {
                            let mut guard = self.active_touch_slots.lock().ok();
                            if slot.tracking_id < 0 || slot.pressure == 0 {
                                if let Some(ref mut map) = guard {
                                    map.remove(&slot.slot);
                                }
                                "up"
                            } else if let Some(ref mut map) = guard {
                                if map.get(&slot.slot) == Some(&slot.tracking_id) {
                                    "move"
                                } else {
                                    map.insert(slot.slot, slot.tracking_id);
                                    "down"
                                }
                            } else {
                                "down"
                            }
                        };
                        let nx = if *normalized {
                            (slot.x as f32) / 65535.0
                        } else {
                            (slot.x as f32) / w
                        };
                        let ny = if *normalized {
                            (slot.y as f32) / 65535.0
                        } else {
                            (slot.y as f32) / h
                        };
                        if slot.slot == 0
                            && phase != "up"
                            && let Ok(mut ptr) = self.last_pointer_norm.lock()
                        {
                            *ptr = (nx.clamp(0.0, 1.0), ny.clamp(0.0, 1.0));
                        }
                        send_touch(slot.slot as i32, phase, nx, ny);
                    }
                }
                KrpInputPacket::NavAction(nav) => match nav {
                    NavActionCode::Home => send_nav("home", 1),
                    NavActionCode::Recents => send_nav("recents", 2),
                    NavActionCode::Back => send_nav("back", 0),
                    NavActionCode::LockScreen => send_nav("lock", 3),
                    NavActionCode::VolumeUp => {
                        if matches!(android_jni_bridge::try_perform_nav_jni(4), Some(true)) {
                            // Handled directly via AccessibilityService AudioManager JNI
                        } else if let Some(ref app) = app_opt
                            && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "adjustVolume",
                                    serde_json::json!({ "direction": 1 }),
                                );
                            }
                    }
                    NavActionCode::VolumeDown => {
                        if matches!(android_jni_bridge::try_perform_nav_jni(5), Some(true)) {
                            // Handled directly via AccessibilityService AudioManager JNI
                        } else if let Some(ref app) = app_opt
                            && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "adjustVolume",
                                    serde_json::json!({ "direction": -1 }),
                                );
                            }
                    }
                    NavActionCode::WakeScreen => {
                        if matches!(android_jni_bridge::try_perform_nav_jni(6), Some(true)) {
                            // Handled directly via AccessibilityService PowerManager JNI
                        } else if let Some(ref app) = app_opt
                            && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "wakeScreen",
                                    serde_json::json!({}),
                                );
                            }
                    }
                    NavActionCode::RotateScreen => {}
                },
                KrpInputPacket::TextCommit(text) => {
                    if let Ok(mut g) = self.clipboard.write() {
                        *g = text.clone();
                    }
                    if let Some(ref app) = app_opt
                        && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "setSystemClipboard",
                                serde_json::json!({ "text": text }),
                            );
                        }
                }
                KrpInputPacket::HidKey {
                    usb_hid_usage,
                    pressed,
                    ..
                } if *pressed => match *usb_hid_usage {
                    0x29 => send_nav("back", 0),
                    0x4A => send_nav("home", 1),
                    _ => {}
                },
                KrpInputPacket::PointerMouse {
                    relative,
                    buttons,
                    x_or_dx,
                    y_or_dy,
                } if !*relative => {
                    let nx = ((*x_or_dx).clamp(0, 65_535) as f32) / 65_535.0;
                    let ny = ((*y_or_dy).clamp(0, 65_535) as f32) / 65_535.0;
                    if let Ok(mut ptr) = self.last_pointer_norm.lock() {
                        *ptr = (nx, ny);
                    }
                    let prev_down = self
                        .active_touch_slots
                        .lock()
                        .ok()
                        .is_some_and(|m| m.contains_key(&0));
                    if (*buttons & 0x02) != 0 {
                        send_nav("back", 0);
                    } else if (*buttons & 0x01) != 0 {
                        let phase = if prev_down { "move" } else { "down" };
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.insert(0, 99);
                        }
                        send_touch(0, phase, nx, ny);
                    } else if prev_down {
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.remove(&0);
                        }
                        send_touch(0, "up", nx, ny);
                    }
                }
                KrpInputPacket::WheelScroll {
                    line_units,
                    dx,
                    dy,
                } => {
                    let unit_scale = if *line_units { 16.0_f32 } else { 1.0_f32 };
                    let delta_nx = ((dx * unit_scale) / 720.0).clamp(-0.45, 0.45);
                    let delta_ny = ((dy * unit_scale) / 960.0).clamp(-0.45, 0.45);
                    if delta_nx.abs() >= 0.001 || delta_ny.abs() >= 0.001 {
                        let (raw_ax, raw_ay) = self
                            .last_pointer_norm
                            .lock()
                            .map(|g| *g)
                            .unwrap_or((0.5, 0.5));
                        let anchor_x = raw_ax.clamp(0.15, 0.85);
                        let anchor_y = raw_ay.clamp(0.20, 0.80);
                        if !matches!(
                            android_jni_bridge::try_dispatch_wheel_jni(
                                anchor_x, anchor_y, delta_nx, delta_ny
                            ),
                            Some(true)
                        ) && let Some(ref app) = app_opt
                            && let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>()
                        {
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "dispatchWheelScroll",
                                serde_json::json!({
                                    "anchorNormX": anchor_x,
                                    "anchorNormY": anchor_y,
                                    "deltaNormX": delta_nx,
                                    "deltaNormY": delta_ny,
                                }),
                            );
                        }
                    }
                }
                KrpInputPacket::Gamepad { buttons, lx, ly, .. } => {
                    if (*buttons & 0x0002) != 0 {
                        send_nav("back", 0);
                    } else if (*buttons & 0x1200) != 0 {
                        send_nav("home", 1);
                    }
                    let fx = (*lx as f32) / 32767.0;
                    let fy = (*ly as f32) / 32767.0;
                    let mag = (fx * fx + fy * fy).sqrt();
                    let prev_joy = self
                        .active_touch_slots
                        .lock()
                        .ok()
                        .is_some_and(|m| m.contains_key(&8));
                    if mag > 0.18 {
                        let nx = (0.20 + fx * 0.10).clamp(0.05, 0.45);
                        let ny = (0.76 + fy * 0.10).clamp(0.50, 0.95);
                        let phase = if prev_joy { "move" } else { "down" };
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.insert(8, 800);
                        }
                        send_touch(8, phase, nx, ny);
                    } else if prev_joy {
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.remove(&8);
                        }
                        send_touch(8, "up", 0.20, 0.76);
                    }
                }
                KrpInputPacket::ReleaseAll => {
                    let active_slots: Vec<u32> = self
                        .active_touch_slots
                        .lock()
                        .ok()
                        .map(|mut m| {
                            let keys: Vec<u32> = m.keys().copied().collect();
                            m.clear();
                            keys
                        })
                        .unwrap_or_default();
                    for slot in active_slots {
                        send_touch(slot as i32, "cancel", 0.5, 0.5);
                    }
                }
                _ => {}
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = packet;
        self.input_events_received.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(target_os = "android")]
fn decode_base64_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|&b| !b.is_ascii_whitespace() && b != b'=')
        .collect();
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut i = 0;
    while i + 1 < clean.len() {
        let a = val(clean[i])?;
        let b = val(clean[i + 1])?;
        out.push((a << 2) | (b >> 4));
        if i + 2 < clean.len() {
            let c = val(clean[i + 2])?;
            out.push((b << 4) | (c >> 2));
            if i + 3 < clean.len() {
                let d = val(clean[i + 3])?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

#[cfg(target_os = "android")]
mod android_jni_bridge {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    use jni::objects::{GlobalRef, JByteArray, JClass, JShortArray, JValue};
    use jni::sys::{jboolean, jint, JNI_TRUE};
    use jni::{JNIEnv, JavaVM};

    use super::LocalAgentHostBackend;

    static ANDROID_BACKEND: OnceLock<Mutex<Weak<LocalAgentHostBackend>>> = OnceLock::new();
    static ANDROID_BRIDGE_JVM: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();
    static JNI_VIDEO_ACTIVE: AtomicBool = AtomicBool::new(false);

    pub fn register_android_backend(backend: &Arc<LocalAgentHostBackend>) {
        let cell = ANDROID_BACKEND.get_or_init(|| Mutex::new(Weak::new()));
        if let Ok(mut guard) = cell.lock() {
            *guard = Arc::downgrade(backend);
        }
    }

    fn current_backend() -> Option<Arc<LocalAgentHostBackend>> {
        ANDROID_BACKEND
            .get()?
            .lock()
            .ok()
            .and_then(|w| w.upgrade())
    }

    pub fn is_jni_video_active() -> bool {
        JNI_VIDEO_ACTIVE.load(Ordering::Relaxed)
    }

    pub fn try_dispatch_touch_jni(
        pointer_id: i32,
        action_code: i32,
        norm_x: f32,
        norm_y: f32,
    ) -> Option<bool> {
        let (jvm, cls_ref) = ANDROID_BRIDGE_JVM.get()?;
        let mut env = jvm.attach_current_thread_as_daemon().ok()?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let ret = env
            .call_static_method(
                cls,
                "dispatchTouchFromNative",
                "(IIFF)Z",
                &[
                    JValue::Int(pointer_id),
                    JValue::Int(action_code),
                    JValue::Float(norm_x),
                    JValue::Float(norm_y),
                ],
            )
            .ok()?
            .z()
            .ok()?;
        Some(ret)
    }

    pub fn try_dispatch_wheel_jni(
        anchor_norm_x: f32,
        anchor_norm_y: f32,
        delta_norm_x: f32,
        delta_norm_y: f32,
    ) -> Option<bool> {
        let (jvm, cls_ref) = ANDROID_BRIDGE_JVM.get()?;
        let mut env = jvm.attach_current_thread_as_daemon().ok()?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let ret = env
            .call_static_method(
                cls,
                "dispatchWheelScrollFromNative",
                "(FFFF)Z",
                &[
                    JValue::Float(anchor_norm_x),
                    JValue::Float(anchor_norm_y),
                    JValue::Float(delta_norm_x),
                    JValue::Float(delta_norm_y),
                ],
            )
            .ok()?
            .z()
            .ok()?;
        Some(ret)
    }

    pub fn try_perform_nav_jni(action_code: i32) -> Option<bool> {
        let (jvm, cls_ref) = ANDROID_BRIDGE_JVM.get()?;
        let mut env = jvm.attach_current_thread_as_daemon().ok()?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let ret = env
            .call_static_method(
                cls,
                "performGlobalNavFromNative",
                "(I)Z",
                &[JValue::Int(action_code)],
            )
            .ok()?
            .z()
            .ok()?;
        Some(ret)
    }

    pub fn try_request_keyframe_jni() -> bool {
        let Some((jvm, cls_ref)) = ANDROID_BRIDGE_JVM.get() else {
            return false;
        };
        let Ok(mut env) = jvm.attach_current_thread_as_daemon() else {
            return false;
        };
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        env.call_static_method(cls, "requestKeyframeFromNative", "()V", &[])
            .is_ok()
    }

    pub fn try_update_bitrate_jni(bitrate_bps: i32) -> bool {
        let Some((jvm, cls_ref)) = ANDROID_BRIDGE_JVM.get() else {
            return false;
        };
        let Ok(mut env) = jvm.attach_current_thread_as_daemon() else {
            return false;
        };
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        env.call_static_method(
            cls,
            "updateBitrateFromNative",
            "(I)V",
            &[JValue::Int(bitrate_bps)],
        )
        .is_ok()
    }

    pub fn try_update_stream_shape_jni(max_short_edge: i32, fps: i32, use_hevc_code: i32) -> bool {
        let Some((jvm, cls_ref)) = ANDROID_BRIDGE_JVM.get() else {
            return false;
        };
        let Ok(mut env) = jvm.attach_current_thread_as_daemon() else {
            return false;
        };
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        env.call_static_method(
            cls,
            "updateStreamShapeFromNative",
            "(III)V",
            &[
                JValue::Int(max_short_edge),
                JValue::Int(fps),
                JValue::Int(use_hevc_code),
            ],
        )
        .is_ok()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_kukuvm_remote_agent_KukuNativeBridge_nativeRegisterBridgeClass(
        env: JNIEnv<'_>,
        class: JClass<'_>,
    ) {
        if ANDROID_BRIDGE_JVM.get().is_some() {
            return;
        }
        if let (Ok(jvm), Ok(gref)) = (env.get_java_vm(), env.new_global_ref(class)) {
            let _ = ANDROID_BRIDGE_JVM.set((jvm, gref));
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_kukuvm_remote_agent_KukuNativeBridge_nativeOnEncodedFrame(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        width: jint,
        height: jint,
        rotation_deg: jint,
        is_keyframe: jboolean,
        is_hevc: jboolean,
        annex_b: JByteArray<'_>,
    ) {
        JNI_VIDEO_ACTIVE.store(true, Ordering::Relaxed);
        let Some(backend) = current_backend() else {
            return;
        };
        if backend.is_shield_paused() || width <= 0 || height <= 0 {
            return;
        }
        let Ok(bytes) = env.convert_byte_array(annex_b) else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        backend.push_frame_video(
            width as u32,
            height as u32,
            (rotation_deg.max(0) as u16) % 360,
            is_keyframe == JNI_TRUE,
            is_hevc == JNI_TRUE,
            Arc::new(bytes),
        );
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_kukuvm_remote_agent_KukuNativeBridge_nativePushAudioPcm16(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        samples: JShortArray<'_>,
    ) {
        let Some(backend) = current_backend() else {
            return;
        };
        if backend.is_shield_paused() || backend.active_controller_count() == 0 {
            return;
        }
        let Ok(len_i32) = env.get_array_length(&samples) else {
            return;
        };
        if !(2..=8_192).contains(&len_i32) {
            return;
        }
        let len = len_i32 as usize;
        if len <= 960 {
            let mut stack_buf = [0i16; 960];
            if env
                .get_short_array_region(&samples, 0, &mut stack_buf[..len])
                .is_ok()
            {
                backend.push_audio_pcm16_interleaved(&stack_buf[..len]);
            }
        } else {
            let mut heap_buf = vec![0i16; len];
            if env
                .get_short_array_region(&samples, 0, &mut heap_buf)
                .is_ok()
            {
                backend.push_audio_pcm16_interleaved(&heap_buf);
            }
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_kukuvm_remote_agent_KukuNativeBridge_nativeOnAudioPcm24k(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        pcm_bytes: JByteArray<'_>,
    ) {
        let Some(backend) = current_backend() else {
            return;
        };
        if backend.is_shield_paused() || backend.active_controller_count() == 0 {
            return;
        }
        let Ok(bytes) = env.convert_byte_array(pcm_bytes) else {
            return;
        };
        if !bytes.is_empty() {
            backend.push_audio_pcm24k_le(&bytes);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_kukuvm_remote_agent_KukuNativeBridge_nativeOnAgentStatus(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
        capturing: jboolean,
        a11y_granted: jboolean,
        screen_off: jboolean,
        battery_percent: jint,
        charging: jboolean,
        max_refresh_hz: jint,
    ) {
        let Some(backend) = current_backend() else {
            return;
        };
        backend
            .android_capturing
            .store(capturing == JNI_TRUE, Ordering::Relaxed);
        backend
            .android_a11y_granted
            .store(a11y_granted == JNI_TRUE, Ordering::Relaxed);
        backend
            .android_screen_off
            .store(screen_off == JNI_TRUE, Ordering::Relaxed);
        backend
            .android_charging
            .store(charging == JNI_TRUE, Ordering::Relaxed);
        backend
            .android_max_refresh_hz
            .store(max_refresh_hz.clamp(30, 120) as u16, Ordering::Relaxed);
        backend
            .android_status_synced
            .store(true, Ordering::Relaxed);
        if (0..=100).contains(&battery_percent) {
            backend
                .battery_percent
                .store(battery_percent as u8, Ordering::Relaxed);
        }
    }
}

/// Ensures all required OS permissions are granted before enabling local controlled host mode.
pub fn validate_host_permissions(
    os_platform: &str,
    screen_capture_granted: bool,
    input_control_granted: bool,
) -> Result<(), String> {
    let mut missing = Vec::new();
    match os_platform {
        "macos" => {
            if !screen_capture_granted {
                missing.push("屏幕录制权限");
            }
            if !input_control_granted {
                missing.push("辅助功能控键");
            }
        }
        "android" => {
            if !screen_capture_granted {
                missing.push("录屏权限");
            }
            if !input_control_granted {
                missing.push("无障碍触控");
            }
        }
        "ios" => {
            if !screen_capture_granted {
                missing.push("ReplayKit 屏幕共享权限");
            }
        }
        "linux" => {
            if !screen_capture_granted {
                missing.push("屏幕采集权限（X11 libX11 或 Wayland grim）");
            }
            if !input_control_granted {
                missing.push(
                    "键鼠控制权限（执行 sudo usermod -aG input $USER 重新登录授权 /dev/uinput，或安装 libxtst6 / ydotool）",
                );
            }
        }
        _ => {}
    }
    if !missing.is_empty() {
        return Err(format!(
            "开启本机被控前请先完成授权：{}",
            missing.join("、")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuku_proto::{NavActionCode, VideoFrameCodec};
    use kuku_remote::{KrpRemoteClient, LIVE_H264_PACKET_MAGIC};

    fn temp_staging_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kuku-agent-host-test-{label}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn physical_capabilities_reject_clone_and_root() {
        let backend = LocalAgentHostBackend::new(
            "agent-1".into(),
            "Test Phone".into(),
            "android".into(),
            temp_staging_dir("caps"),
            Some("user-own".into()),
        );
        let targets = backend.list_targets();
        assert_eq!(targets.len(), 1);
        let caps = &targets[0].capabilities;
        let android = caps.android.as_ref().expect("android caps");
        assert!(!android.supports_root_su);
        assert!(!android.supports_vm_lifecycle);
        assert!(android.supports_amoled_blackout_keepawake);
        assert!(
            backend
                .clone_target("primary", None)
                .unwrap_err()
                .contains("clone_unsupported")
        );
    }

    #[test]
    fn desktop_host_exposes_display_targets_with_desktop_capabilities() {
        for (platform, expected_kind) in [
            ("macos", RemoteNodeKind::MacOsDesktop),
            ("windows", RemoteNodeKind::WindowsDesktop),
        ] {
            let backend = LocalAgentHostBackend::new(
                format!("desk-{platform}"),
                format!("My {platform} PC"),
                platform.into(),
                temp_staging_dir(platform),
                Some("owner-desktop".into()),
            );
            let targets = backend.list_targets();
            assert!(!targets.is_empty(), "{platform} host must expose at least one display");
            assert!(targets[0].id.starts_with("display-"));
            assert_eq!(targets[0].capabilities.node_kind, expected_kind);
            assert!(targets[0].capabilities.desktop.is_some());
            assert!(targets[0].capabilities.android.is_none());
            assert!(targets[0].capabilities.input.relative_mouse);
            assert!(targets[0].capabilities.input.hid_keyboard);
        }
    }

    #[tokio::test]
    async fn android_host_streams_preencoded_h264_and_files_to_android_or_apple_controller() {
        let backend = Arc::new(LocalAgentHostBackend::new(
            "android-phone-a".into(),
            "Xiaomi 15 Pro".into(),
            "android".into(),
            temp_staging_dir("h264-p2p"),
            Some("owner-42".into()),
        ));
        let port = backend.start_lan_listener(0);
        assert_ne!(port, 0);
        let dyn_token = backend
            .status_view()
            .dynamic_token
            .expect("Zero-Trust auto-enables 5m dynamic token when static PIN is unset");

        let cli = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "iPhone / Android Controller",
            "ios",
            Some(dyn_token),
            None,
            Some("owner-42".into()),
        )
        .await
        .expect("controller should connect to Android phone host");

        // Push a synthetic hardware MediaCodec H.264 IDR access unit on the Android host
        let sample_idr = vec![0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x65, 0x88, 0x99];
        backend.push_frame_h264(720, 1280, 0, true, Arc::new(sample_idr.clone()));

        cli.subscribe_stream_with_codecs(
            "primary",
            60,
            vec![VideoFrameCodec::H264AnnexB, VideoFrameCodec::ZlibRgb565],
        )
        .await
        .expect("subscribe with H264AnnexB");

        let mut received_pkt = Vec::new();
        for _ in 0..30 {
            let (pkt, _, _) = cli.frames.encode_next_h264_packet(0);
            if !pkt.is_empty() {
                received_pkt = pkt;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(received_pkt.len() == 20 + sample_idr.len());
        assert_eq!(
            u32::from_le_bytes([received_pkt[0], received_pkt[1], received_pkt[2], received_pkt[3]]),
            LIVE_H264_PACKET_MAGIC
        );
        assert_eq!(&received_pkt[20..], sample_idr.as_slice());

        // Verify remote file directory creation & listing work on the Android phone host
        cli.create_dir("primary", "/Docs").await.expect("create_dir");
        let listing = cli.list_files("primary", Some("/")).await.expect("list_files");
        assert!(listing.entries.iter().any(|e| e.name == "Docs" && e.is_dir));
    }

    #[tokio::test]
    async fn krp_hello_enforces_same_account_and_emergency_stop_clears_blackout() {
        let backend = Arc::new(LocalAgentHostBackend::new(
            "agent-2".into(),
            "Test Phone 2".into(),
            "android".into(),
            temp_staging_dir("krp"),
            Some("owner-123".into()),
        ));
        let port = backend.start_lan_listener(0);
        assert_ne!(port, 0);

        // Cross-account caller without PIN triggers host top-right manual approval; host clicking
        // Reject immediately denies the connection (`manual_rejected`).
        let backend_reject = Arc::clone(&backend);
        tokio::spawn(async move {
            for _ in 0..80 {
                if let Some(pending) = backend_reject.current_pending_approval_view() {
                    backend_reject.resolve_manual_approval(&pending.request_id, false);
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let err = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "intruder",
            "macos",
            None,
            None,
            Some("other-999".into()),
        )
        .await
        .err()
        .expect("cross-account controller rejected on host must fail");
        assert!(
            err.contains("manual_rejected") || err.contains("被控端已拒绝"),
            "unexpected error: {err}"
        );

        // Zero Server-Trust: even a forged same-account caller WITHOUT a signed Cloud lease,
        // dynamic token, or enrolled Ed25519 key MUST require verification; controller cancelling
        // immediately clears the host's pending approval banner!
        let cancel_task = tokio::spawn({
            let backend_check = Arc::clone(&backend);
            async move {
                for _ in 0..80 {
                    if backend_check.current_pending_approval_view().is_some() {
                        kuku_remote::cancel_pending_auth(None, Some("agent-2"));
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            }
        });
        let unenrolled_err = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "forged-same-account",
            "macos",
            None,
            None,
            Some("owner-123".into()),
        )
        .await
        .err()
        .expect("unenrolled same-account caller without signed lease must not auto-connect");
        let _ = cancel_task.await;
        assert!(
            unenrolled_err.contains("connection_cancelled") || unenrolled_err.contains("已取消"),
            "unexpected error: {unenrolled_err}"
        );
        for _ in 0..40 {
            if backend.current_pending_approval_view().is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            backend.current_pending_approval_view().is_none(),
            "controller cancel must dismiss host pending approval immediately"
        );

        let dyn_token = backend
            .status_view()
            .dynamic_token
            .expect("dynamic token auto-enabled");
        let ok_cli = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "owner-ctrl",
            "macos",
            Some(dyn_token),
            None,
            Some("owner-123".into()),
        )
        .await
        .expect("same-account controller with dynamic token should connect");
        assert_eq!(ok_cli.host_id, "agent-2");

        backend
            .set_blackout_keepawake("primary", true)
            .expect("blackout enables");
        assert!(backend.status_view().blackout_enabled);
        assert!(backend.latest_frame_seq("primary").is_some());

        ok_cli
            .set_clipboard("primary", "Phone-Clip-Sync")
            .await
            .expect("set_clipboard must succeed");
        assert_eq!(
            ok_cli.get_clipboard("primary").await.unwrap(),
            "Phone-Clip-Sync"
        );

        backend.emergency_stop("vol_down_double_press");
        let st = backend.status_view();
        assert!(st.shield_paused);
        assert!(!st.listening);
        assert!(!st.blackout_enabled);
        assert_eq!(st.emergency_revoked_count, 1);
        assert_eq!(
            st.last_disconnect_reason.as_deref(),
            Some("vol_down_double_press")
        );
        assert!(backend.latest_frame_seq("primary").is_none());
        assert!(
            backend
                .dispatch_input("primary", KrpInputPacket::NavAction(NavActionCode::Home))
                .is_err()
        );
    }

    #[test]
    fn local_agent_host_starts_paused_by_default_and_blocks_remote_start() {
        let backend = LocalAgentHostBackend::new(
            "desk-default-off".into(),
            "My Mac".into(),
            "macos".into(),
            temp_staging_dir("default-off"),
            Some("owner-1".into()),
        );
        let st = backend.status_view();
        assert!(st.shield_paused, "local host mode must be paused by default");
        assert!(!st.listening, "local host mode must not listen by default");
        assert_eq!(st.krp_port, 0);
        assert!(backend.start_target("display-0").is_err());
        assert!(backend.latest_frame_seq("display-0").is_none());
        assert!(
            backend
                .dispatch_input("display-0", KrpInputPacket::NavAction(NavActionCode::Back))
                .is_err()
        );
    }

    #[test]
    fn validate_host_permissions_requires_both_grants_before_enabling() {
        let err_both_mac = validate_host_permissions("macos", false, false).unwrap_err();
        assert!(err_both_mac.contains("屏幕录制权限"));
        assert!(err_both_mac.contains("辅助功能控键"));

        let err_screen_mac = validate_host_permissions("macos", false, true).unwrap_err();
        assert!(err_screen_mac.contains("屏幕录制权限"));
        assert!(!err_screen_mac.contains("辅助功能控键"));

        let err_input_mac = validate_host_permissions("macos", true, false).unwrap_err();
        assert!(!err_input_mac.contains("屏幕录制权限"));
        assert!(err_input_mac.contains("辅助功能控键"));

        assert!(validate_host_permissions("macos", true, true).is_ok());

        let err_android = validate_host_permissions("android", false, true).unwrap_err();
        assert!(err_android.contains("录屏权限"));
        assert!(validate_host_permissions("android", true, true).is_ok());

        assert!(validate_host_permissions("windows", true, true).is_ok());
    }

    #[tokio::test]
    async fn host_remembers_enabled_state_tracks_live_controller_activity_and_enforces_kick_cooldown() {
        let root_dir = temp_staging_dir("persist-and-guard");
        let staging = root_dir.join("staging");
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(LocalAgentHostBackend::new(
            "desk-persist-1".into(),
            "Studio Mac".into(),
            "macos".into(),
            staging.clone(),
            Some("owner-guard".into()),
        ));
        assert!(!backend.should_auto_restore_hosting());

        let port = backend.start_lan_listener(0);
        assert_ne!(port, 0);
        backend.mark_hosting_remembered(true);
        assert!(backend.should_auto_restore_hosting());

        // Reloading from the same data directory must remember `hosting_remembered = true`
        let reloaded = LocalAgentHostBackend::new(
            "desk-persist-1".into(),
            "Studio Mac".into(),
            "macos".into(),
            staging.clone(),
            Some("owner-guard".into()),
        );
        assert!(reloaded.should_auto_restore_hosting());
        assert!(reloaded.close_to_tray());
        assert!(reloaded.silent_autostart());

        // Connect a controller with the auto-enabled 5m dynamic token -> enrolls Ed25519 key in vault!
        let dyn_token = backend
            .status_view()
            .dynamic_token
            .expect("dynamic token auto-enabled");
        let cli = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "Xiaomi 15 Pro",
            "android",
            Some(dyn_token),
            None,
            Some("owner-guard".into()),
        )
        .await
        .expect("controller should connect");
        assert_eq!(backend.list_trusted_controllers().len(), 1);

        let st_connected = backend.status_view();
        assert_eq!(st_connected.active_controllers.len(), 1);
        assert_eq!(st_connected.active_controllers[0].client_name, "Xiaomi 15 Pro");
        assert_eq!(st_connected.active_controllers[0].client_platform, "android");

        cli.set_clipboard("display-0", "GuardTest").await.expect("clipboard sync");
        let st_clip = backend.status_view();
        assert_eq!(st_clip.active_controllers[0].last_activity_kind, "clipboard_sync");

        // Host user clicks Disconnect: active session receives `SessionKicked` and closes cleanly,
        // while keeping the LAN listener alive so a fresh manual reconnect succeeds immediately!
        backend.disconnect_active_controllers("guard_banner_disconnect");
        assert_eq!(backend.status_view().active_controllers.len(), 0);
        assert!(backend.should_auto_restore_hosting(), "disconnecting session must keep remembered standby");
        assert_eq!(backend.krp_port(), port, "LAN listener must stay bound without port churn");

        for _ in 0..40 {
            if !cli.is_connected() && cli.was_kicked_by_host() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        assert!(cli.was_kicked_by_host(), "evicted session must receive explicit SessionKicked notice");
        assert!(!cli.is_connected(), "evicted session must disconnect cleanly");

        let cli_reconn = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "Xiaomi 15 Pro",
            "android",
            None,
            None,
            Some("owner-guard".into()),
        )
        .await
        .expect("fresh manual reconnect right after host disconnect must succeed immediately");
        assert!(cli_reconn.is_connected());
        cli_reconn.disconnect();
    }

    #[tokio::test]
    async fn signed_lease_same_account_zero_prompt_and_coexisting_credentials() {
        use ed25519_dalek::SigningKey;
        use kuku_proto::{CLOUD_LEASE_TTL_MS, DeviceMeshLease, EntitlementPolicy, hex_encode};

        let root_dir = temp_staging_dir("coexisting-cred-and-lease");
        let staging = root_dir.join("staging");
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(LocalAgentHostBackend::new(
            "desk-excl-1".into(),
            "Workstation".into(),
            "windows".into(),
            staging,
            Some("user-same-77".into()),
        ));
        backend.set_self_hosted_enforced(true);
        backend.set_security_options(None, None, Some(true));
        let port = backend.start_lan_listener(0);
        assert_ne!(port, 0);

        // 1. Signed Cloud `DeviceMeshLease` under the same account ALWAYS connects with ZERO prompt
        // across Official, LAN, AND Self-Hosted (`requires_verification_for(..., is_self_hosted=true) == false`)!
        assert!(
            !backend.requires_verification_for(Some("user-same-77"), true, false),
            "same-account signed lease must bypass verification even on self-hosted relays"
        );
        let auth_secret = [42u8; 32];
        let auth_secret_hex = hex_encode(&auth_secret);
        let auth_pub_hex = hex_encode(&SigningKey::from_bytes(&auth_secret).verifying_key().to_bytes());
        kuku_remote::set_trusted_cloud_authority_pubkey(Some(&auth_pub_hex));

        let now_ms = now_epoch_ms();
        let mut lease = DeviceMeshLease {
            lease_id: "lease-same-1".into(),
            user_id: "user-same-77".into(),
            email: "me@kukuvm.com".into(),
            device_id: "ctrl-phone-1".into(),
            node_kind: RemoteNodeKind::AndroidDevice,
            apk_flavor: None,
            display_name: "My Android".into(),
            os_platform: "android".into(),
            public_key_hex: "00".repeat(32),
            policy: EntitlementPolicy::pioneer_free(),
            issued_at_ms: now_ms.saturating_sub(1_000),
            expires_at_ms: now_ms + CLOUD_LEASE_TTL_MS,
            signature_hex: String::new(),
        };
        lease.sign_with_secret_hex(&auth_secret_hex).unwrap();
        kuku_remote::set_active_cloud_lease(Some(lease));

        // Even when caller passes `private:...` (self-hosted peer room scope), active signed lease upgrades to zero-prompt!
        let cli_same = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "My Android",
            "android",
            None,
            None,
            Some("private:room-123".into()),
        )
        .await
        .expect("signed same-account lease must connect with zero prompt on official and self-hosted");
        assert!(backend.current_pending_approval_view().is_none());
        cli_same.disconnect();
        kuku_remote::set_active_cloud_lease(None);
        backend.set_security_options(None, None, Some(false));
        backend.clear_trusted_controllers();
        kuku_remote::rotate_host_reconnect_secret_epoch();

        // 2. Simultaneous Coexisting Credentials:
        // Setting a Custom Password (`KuKu#8899`) MUST keep 5-minute Dynamic Security Code enabled,
        // and BOTH credentials MUST be accepted simultaneously!
        let active_dyn = backend.status_view().dynamic_token.expect("initial dynamic token");
        backend.set_security_pin(Some("KuKu#8899".into()));
        let st_both = backend.status_view();
        assert!(st_both.has_static_pin);
        assert!(st_both.has_custom_password);
        assert!(
            st_both.dynamic_token_enabled,
            "setting custom password must not turn off dynamic security code"
        );
        assert!(st_both.dynamic_token.is_some());

        let cli_dyn_both = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "Partner PC",
            "macos",
            Some(active_dyn),
            None,
            Some("partner-user-99".into()),
        )
        .await
        .expect("dynamic security code must work while custom password is also set");
        cli_dyn_both.disconnect();
        backend.clear_trusted_controllers();
        kuku_remote::rotate_host_reconnect_secret_epoch();

        let cli_pwd_both = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "Partner PC",
            "macos",
            Some("KuKu#8899".into()),
            None,
            Some("partner-user-99".into()),
        )
        .await
        .expect("custom password must fall through and succeed while dynamic token is enabled");
        cli_pwd_both.disconnect();
        backend.clear_trusted_controllers();
        kuku_remote::rotate_host_reconnect_secret_epoch();

        // 3. Simultaneous `AuthPending` + `SubmitAuth` race:
        // Wrong PIN returns non-fatal error while keeping `pending_approval` alive; right PIN completes
        // `Welcome` and cancels the host's top-right `pending_approval` immediately!
        let submit_driver = tokio::spawn({
            let backend_obs = Arc::clone(&backend);
            async move {
                for _ in 0..80 {
                    if backend_obs.current_pending_approval_view().is_some() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                let bad = kuku_remote::submit_pending_auth(
                    None,
                    Some("desk-excl-1"),
                    "wrong-pin-1",
                    Some(true),
                )
                .await;
                assert!(bad.is_err(), "wrong SubmitAuth credential must return non-fatal Err");
                assert!(
                    backend_obs.current_pending_approval_view().is_some(),
                    "host manual approval must remain active after 1 wrong PIN"
                );
                kuku_remote::submit_pending_auth(
                    None,
                    Some("desk-excl-1"),
                    "KuKu#8899",
                    Some(true),
                )
                .await
                .expect("valid SubmitAuth credential must succeed");
            }
        });
        let cli_interactive = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "Interactive Partner",
            "macos",
            None,
            None,
            Some("partner-user-99".into()),
        )
        .await
        .expect("interactive SubmitAuth must complete handshake");
        submit_driver.await.unwrap();
        assert!(
            backend.current_pending_approval_view().is_none(),
            "valid SubmitAuth must immediately cancel host pending_approval"
        );
        cli_interactive.disconnect();
        backend.clear_trusted_controllers();
        kuku_remote::rotate_host_reconnect_secret_epoch();

        // 4. Independent toggling: disabling Dynamic Security Code (`false`) while clearing custom password
        // leaves `dynamic_token_enabled == false` without forced re-enabling!
        backend.set_security_options(Some(false), None, None);
        backend.set_security_pin(None);
        let st_manual_only = backend.status_view();
        assert!(!st_manual_only.dynamic_token_enabled);
        assert!(!st_manual_only.has_custom_password);
        assert!(st_manual_only.manual_approval_enabled);
    }

    #[test]
    fn android_static_screen_reconnect_preserves_anchor_idr_across_long_p_frame_runs() {
        let backend = Arc::new(LocalAgentHostBackend::new(
            "android-static-idr".into(),
            "Android 15 120Hz".into(),
            "android".into(),
            temp_staging_dir("static-idr"),
            Some("owner-idr".into()),
        ));
        let _port = backend.start_lan_listener(0);

        let targets = backend.list_targets();
        assert_eq!(targets[0].refresh_rate, 120);
        assert_eq!(targets[0].capabilities.media.max_refresh_rate, 120);
        backend.set_h264_fps("primary", 120);

        // Orphan P-frames before any initial IDR must NOT poison `h264_queue` or leak to `after_seq > 0`
        let orphan_p = vec![0, 0, 0, 1, 0x41, 0x9a, 0x01];
        backend.push_frame_h264(720, 1600, 0, false, Arc::new(orphan_p));
        assert!(
            backend.latest_video_frame("primary", 0).is_none(),
            "orphan P-frame must not masquerade as an initial frame"
        );
        assert!(
            backend.latest_video_frame("primary", 1).is_none(),
            "orphan P-frame must not be served without an anchor IDR"
        );
        assert!(backend.h264_keyframe_requests.load(Ordering::Relaxed) >= 1);

        // Push initial SPS+PPS+IDR followed by 140 P-frames (exceeding 96-frame threshold) and stop
        // to simulate an Android static screen after Controller 1 disconnects!
        let initial_idr = vec![0, 0, 0, 1, 0x67, 0x42, 0, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1, 0x65, 0x88];
        backend.push_frame_h264(720, 1600, 0, true, Arc::new(initial_idr.clone()));
        let reqs_before_burst = backend.h264_keyframe_requests.load(Ordering::Relaxed);
        let p_slice = vec![0, 0, 0, 1, 0x41, 0x9a, 0x22, 0x33];
        for _ in 0..140 {
            backend.push_frame_h264(720, 1600, 0, false, Arc::new(p_slice.clone()));
        }
        assert!(
            backend.h264_keyframe_requests.load(Ordering::Relaxed) > reqs_before_burst,
            "proactive IDR request must fire before P-frame queue overflows"
        );

        // Reconnecting controller (`after_seq == 0`) on a 100% static screen MUST still receive the
        // valid SPS+PPS+IDR anchor immediately instead of `None`!
        let (codec, w, h, idr_seq, _rot, is_key, payload) = backend
            .latest_video_frame("primary", 0)
            .expect("after_seq == 0 must always return valid anchor IDR on static screen");
        assert_eq!(codec, VideoFrameCodec::H264AnnexB);
        assert_eq!((w, h), (720, 1600));
        assert!(is_key);
        assert_eq!(payload.as_slice(), initial_idr.as_slice());
        assert!(idr_seq > 0);
    }

    #[test]
    fn android_pcm16_audio_ring_encodes_ima_adpcm_and_flushes_on_disconnect() {
        let backend = Arc::new(LocalAgentHostBackend::new(
            "android-audio-host".into(),
            "Android 15 Audio".into(),
            "android".into(),
            temp_staging_dir("audio-ring"),
            Some("owner-audio".into()),
        ));
        let _port = backend.start_lan_listener(0);

        // Digital silence beyond tail is gated out; non-silent stereo 24kHz 20ms frame (`960` i16) encodes cleanly.
        let mut tone_20ms = [0i16; 960];
        for (idx, sample) in tone_20ms.iter_mut().enumerate() {
            let phase = (idx / 2) % 32;
            *sample = if phase < 16 { 4_200 } else { -4_200 };
        }
        backend.push_audio_pcm16_interleaved(&tone_20ms);
        let (seq1, pkt1) = backend
            .next_audio_frame("primary", 0)
            .expect("fresh encoded IMA-ADPCM packet must be available");
        assert!(seq1 >= 1);
        let (hdr, decoded) =
            kuku_proto::decode_audio_frame_to_interleaved_i16(&pkt1).expect("valid KRP audio frame");
        assert_eq!(hdr.sample_rate_hz, 24_000);
        assert_eq!(hdr.channels, 2);
        assert_eq!(decoded.len(), 960);

        // Second packet advances sequence monotonically
        backend.push_audio_pcm16_interleaved(&tone_20ms);
        let (seq2, _) = backend
            .next_audio_frame("primary", seq1)
            .expect("next audio packet after seq1");
        assert_eq!(seq2, seq1 + 1);

        // Stale initial seed (>500ms old) must be flushed on `after_seq == 0`
        backend
            .last_audio_push_ms
            .store(now_epoch_ms().saturating_sub(1_200), Ordering::Relaxed);
        assert!(
            backend.next_audio_frame("primary", 0).is_none(),
            "stale pre-silence audio must not replay on new session attach"
        );

        // Disconnect / emergency stop immediately clears queued audio
        backend.push_audio_pcm16_interleaved(&tone_20ms);
        assert!(backend.next_audio_frame("primary", 0).is_some());
        backend.disconnect_active_controllers("test_disconnect");
        assert!(backend.next_audio_frame("primary", 0).is_none());

        // Linux permission validator surfaces crisp `/dev/uinput` group hint when input is missing
        let linux_err = validate_host_permissions("linux", true, false).unwrap_err();
        assert!(linux_err.contains("sudo usermod -aG input $USER"));
    }
}
