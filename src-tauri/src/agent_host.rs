use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use kuku_proto::{
    CursorShapeSync, DEFAULT_DISCOVERY_UDP_PORT, KrpInputPacket, LanDiscoveryBeacon,
    RemoteAppEntry, RemoteFileEntry, RemoteNodeKind, RemoteTargetSummary, TargetCapabilities,
    account_hint_for_user,
};
use kuku_remote::{
    RemoteHostBackend, detect_local_lan_ips, now_epoch_ms, spawn_krp_host_server,
    spawn_lan_discovery_responder,
};
use tokio::sync::watch;

use crate::AgentHostStatusView;
use crate::desktop_host::{self, DesktopInputState, DesktopMonitorInfo};

#[derive(Debug, Clone)]
struct QueuedH264Unit {
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
    keyframe: bool,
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
    host_name: String,
    os_platform: String,
    staging_dir: PathBuf,
    bound_user_id: RwLock<Option<String>>,
    security_pin: RwLock<Option<String>>,
    blackout_enabled: AtomicBool,
    shield_paused: AtomicBool,
    prefer_h264: AtomicBool,
    battery_percent: AtomicU8,
    krp_port: AtomicU16,
    emergency_revoked_count: AtomicU64,
    input_events_received: AtomicU64,
    h264_keyframe_requests: AtomicU64,
    last_disconnect_reason: RwLock<Option<String>>,
    last_frame_seq: AtomicU32,
    latest_frame: RwLock<(u32, u32, u32, u16, Arc<Vec<u8>>)>,
    h264_queue: Mutex<VecDeque<QueuedH264Unit>>,
    apps_catalog: RwLock<Vec<RemoteAppEntry>>,
    clipboard: RwLock<String>,
    launched_packages: Mutex<Vec<String>>,
    installed_packages: Mutex<Vec<String>>,
    krp_shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    desktop_input_state: Mutex<DesktopInputState>,
    desktop_last_poll_ms: AtomicU64,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    desktop_last_capture_ms: AtomicU64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    desktop_active_display: RwLock<Option<String>>,
    #[cfg(target_os = "android")]
    app_handle: RwLock<Option<tauri::AppHandle>>,
    #[cfg(target_os = "android")]
    active_touch_slots: Mutex<std::collections::HashMap<u32, i32>>,
}

impl LocalAgentHostBackend {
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

        let is_desktop = matches!(os_platform.as_str(), "macos" | "windows");
        Self {
            host_id,
            host_name,
            os_platform,
            staging_dir,
            bound_user_id: RwLock::new(initial_bound_user_id),
            security_pin: RwLock::new(None),
            blackout_enabled: AtomicBool::new(false),
            // Local host mode is OFF by default until the user completes required OS permissions
            // and explicitly enables hosting in the Security Center.
            shield_paused: AtomicBool::new(true),
            prefer_h264: AtomicBool::new(true),
            battery_percent: AtomicU8::new(u8::MAX),
            krp_port: AtomicU16::new(0),
            emergency_revoked_count: AtomicU64::new(0),
            input_events_received: AtomicU64::new(0),
            h264_keyframe_requests: AtomicU64::new(0),
            last_disconnect_reason: RwLock::new(None),
            last_frame_seq: AtomicU32::new(if is_desktop { 0 } else { 1 }),
            latest_frame: RwLock::new((width, height, if is_desktop { 0 } else { 1 }, 0, Arc::new(standby))),
            h264_queue: Mutex::new(VecDeque::with_capacity(32)),
            apps_catalog: RwLock::new(default_apps),
            clipboard: RwLock::new(String::new()),
            launched_packages: Mutex::new(Vec::new()),
            installed_packages: Mutex::new(Vec::new()),
            krp_shutdown_tx: Mutex::new(None),
            desktop_input_state: Mutex::new(DesktopInputState::default()),
            desktop_last_poll_ms: AtomicU64::new(0),
            desktop_last_capture_ms: AtomicU64::new(0),
            desktop_active_display: RwLock::new(None),
            #[cfg(target_os = "android")]
            app_handle: RwLock::new(None),
            #[cfg(target_os = "android")]
            active_touch_slots: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn is_desktop_host(&self) -> bool {
        matches!(self.os_platform.as_str(), "macos" | "windows")
    }

    fn desktop_node_kind(&self) -> RemoteNodeKind {
        if self.os_platform == "macos" {
            RemoteNodeKind::MacOsDesktop
        } else {
            RemoteNodeKind::WindowsDesktop
        }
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
        #[cfg(target_os = "android")]
        {
            if let Ok(mut g) = self.app_handle.write() {
                *g = Some(app.clone());
            }
            let backend = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                use tauri::Manager;
                let mut last_rgba_seq = 0i64;
                let mut last_h264_seq = 0i64;
                let mut status_tick = 0u32;
                loop {
                    let want_h264 = backend.prefer_h264.load(Ordering::Relaxed);
                    tokio::time::sleep(std::time::Duration::from_millis(if want_h264 {
                        8
                    } else {
                        16
                    }))
                    .await;
                    if backend.is_shield_paused() {
                        continue;
                    }
                    let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() else {
                        continue;
                    };

                    status_tick = status_tick.wrapping_add(1);
                    if status_tick % 400 == 1 {
                        if let Ok(st) = handle
                            .0
                            .run_mobile_plugin::<serde_json::Value>("getAgentStatus", serde_json::json!({}))
                        {
                            if let Some(pct) = st.get("batteryPercent").and_then(|v| v.as_u64()) {
                                if pct <= 100 {
                                    backend.battery_percent.store(pct as u8, Ordering::Relaxed);
                                }
                            }
                        }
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
                                if let Some(annex_b) = decode_base64_bytes(b64) {
                                    last_h264_seq = seq;
                                    backend.push_frame_h264(
                                        w as u32,
                                        h as u32,
                                        0,
                                        is_key,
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
                        ) {
                            if let Some(rgba) = decode_base64_bytes(b64) {
                                backend.push_frame_rgba(w as u32, h as u32, 0, Arc::new(rgba));
                            }
                        }
                    }
                }
            });
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = app;
            #[cfg(target_os = "macos")]
            {
                let backend = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        let last = backend.desktop_last_poll_ms.load(Ordering::Relaxed);
                        if last > 0 && now_epoch_ms().saturating_sub(last) > 6_000 {
                            desktop_host::stop_capture();
                            backend.desktop_last_poll_ms.store(0, Ordering::Relaxed);
                            if let Ok(mut g) = backend.desktop_active_display.write() {
                                *g = None;
                            }
                        }
                    }
                });
            }
        }
    }

    pub fn set_bound_user_id(&self, user_id: Option<String>) {
        if let Ok(mut g) = self.bound_user_id.write() {
            *g = user_id.filter(|s| !s.trim().is_empty());
        }
    }

    pub fn set_security_pin(&self, pin: Option<String>) {
        if let Ok(mut g) = self.security_pin.write() {
            *g = pin.filter(|s| !s.trim().is_empty());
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
        if let Ok(mut g) = self.latest_frame.write() {
            *g = (width, height, next_seq, rotation_deg, rgba);
        }
    }

    pub fn push_frame_h264(
        &self,
        width: u32,
        height: u32,
        rotation_deg: u16,
        keyframe: bool,
        annex_b: Arc<Vec<u8>>,
    ) {
        let next_seq = self.last_frame_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.latest_frame.write() {
            g.0 = width;
            g.1 = height;
            g.2 = next_seq;
            g.3 = rotation_deg;
        }
        if let Ok(mut hq) = self.h264_queue.lock() {
            if keyframe {
                hq.clear();
            } else if hq.len() >= 60 {
                hq.pop_front();
            }
            hq.push_back(QueuedH264Unit {
                width,
                height,
                seq: next_seq,
                rotation_deg,
                keyframe,
                annex_b,
            });
        }
    }

    /// Starts (or restarts) the LAN KRP listener and UDP LAN discovery responder.
    pub fn start_lan_listener(self: &Arc<Self>, preferred_port: u16) -> u16 {
        self.stop_lan_listener();

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let backend_dyn: Arc<dyn RemoteHostBackend> = Arc::clone(self) as Arc<dyn RemoteHostBackend>;
        let port = spawn_krp_host_server(
            &format!("0.0.0.0:{preferred_port}"),
            Arc::clone(&backend_dyn),
            shutdown_rx.clone(),
        )
        .or_else(|_| {
            spawn_krp_host_server("0.0.0.0:0", Arc::clone(&backend_dyn), shutdown_rx.clone())
        })
        .unwrap_or(0);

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
                        host_name: beacon_self.host_name.clone(),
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
        if let Ok(mut g) = self.krp_shutdown_tx.lock() {
            if let Some(tx) = g.take() {
                let _ = tx.send(true);
            }
        }
        self.krp_port.store(0, Ordering::SeqCst);
    }

    /// Emergency anti-spy kill switch (`notification button`, `Vol-Down x2`, or UI Panic Stop).
    pub fn emergency_stop(&self, reason: &str) {
        self.shield_paused.store(true, Ordering::SeqCst);
        self.blackout_enabled.store(false, Ordering::SeqCst);
        self.emergency_revoked_count.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = self.last_disconnect_reason.write() {
            *g = Some(reason.to_owned());
        }
        if let Ok(mut hq) = self.h264_queue.lock() {
            hq.clear();
        }
        #[cfg(target_os = "android")]
        self.sync_android_blackout(false);
        if self.is_desktop_host() {
            desktop_host::stop_capture();
            self.desktop_last_poll_ms.store(0, Ordering::Relaxed);
            if let Ok(mut g) = self.desktop_active_display.write() {
                *g = None;
            }
        }
        self.stop_lan_listener();
    }

    pub fn requires_pin(&self) -> bool {
        self.security_pin
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|p| !p.trim().is_empty()))
            .unwrap_or(false)
    }

    #[cfg(target_os = "android")]
    fn sync_android_blackout(&self, enabled: bool) {
        use tauri::Manager;
        if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
            if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                    "setBlackoutKeepAwake",
                    serde_json::json!({ "enabled": enabled }),
                );
            }
        }
    }

    fn shared_storage_root(&self) -> PathBuf {
        #[cfg(target_os = "android")]
        {
            for candidate in ["/storage/emulated/0", "/sdcard"] {
                let p = PathBuf::from(candidate);
                if p.is_dir() && fs::read_dir(&p).is_ok() {
                    return p;
                }
            }
        }
        if self.is_desktop_host() {
            if let Some(home) = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
            {
                return home;
            }
        }
        let fallback = self.staging_dir.join("shared_files");
        let _ = fs::create_dir_all(&fallback);
        fallback
    }

    fn resolve_agent_file_path(
        &self,
        raw_path: Option<&str>,
    ) -> Result<(PathBuf, String, Option<String>), String> {
        let root = self.shared_storage_root();
        let trimmed = raw_path.unwrap_or("").trim();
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

    /// Returns `(screen_capture_granted, input_control_granted)` for the current runtime OS.
    pub fn permission_grants(&self) -> (bool, bool) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            let perms = desktop_host::permission_status();
            return (perms.screen_capture_granted, perms.input_control_granted);
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    if let Ok(st) = handle
                        .0
                        .run_mobile_plugin::<serde_json::Value>("getAgentStatus", serde_json::json!({}))
                    {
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
                }
            }
            return (false, false);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "android")))]
        {
            (false, false)
        }
    }

    pub fn status_view(&self) -> AgentHostStatusView {
        let port = self.krp_port.load(Ordering::SeqCst);
        let paused = self.shield_paused.load(Ordering::SeqCst);
        let (screen_capture_granted, input_control_granted) = self.permission_grants();
        AgentHostStatusView {
            supported: cfg!(any(
                target_os = "android",
                target_os = "macos",
                target_os = "windows"
            )),
            listening: !paused && port > 0,
            shield_paused: paused,
            krp_port: port,
            requires_pin: self.requires_pin(),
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
            self.host_name.clone(),
            self.os_platform.clone(),
        )
    }

    fn requires_pin(&self) -> bool {
        self.security_pin
            .read()
            .map(|g| g.as_ref().is_some_and(|p| !p.is_empty()))
            .unwrap_or(false)
    }

    fn verify_pin(&self, pin: Option<&str>) -> bool {
        let Ok(guard) = self.security_pin.read() else {
            return false;
        };
        match guard.as_deref() {
            None | Some("") => true,
            Some(expected) => pin.is_some_and(|given| given == expected),
        }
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
            if monitors.is_empty() {
                return vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: format!("{} · Display 1", self.host_name),
                    status,
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: TargetCapabilities::for_desktop_host(kind, 1, 60),
                    battery_percent: None,
                }];
            }
            return monitors
                .into_iter()
                .map(|m| RemoteTargetSummary {
                    id: m.id,
                    name: m.name,
                    status: status.clone(),
                    resolution: (m.width, m.height),
                    refresh_rate: m.refresh_rate,
                    android_api: None,
                    capabilities: TargetCapabilities::for_desktop_host(kind, count, m.refresh_rate),
                    battery_percent: None,
                })
                .collect();
        }
        if !cfg!(target_os = "android") && self.os_platform != "android" {
            return Vec::new();
        }
        let (w, h) = self
            .latest_frame
            .read()
            .map(|g| (g.0, g.1))
            .unwrap_or((360, 640));
        let bat = self.battery_percent.load(Ordering::Relaxed);
        vec![RemoteTargetSummary {
            id: "primary".into(),
            name: self.host_name.clone(),
            status: if self.is_shield_paused() {
                "stopped".into()
            } else {
                "online".into()
            },
            resolution: (w, h),
            refresh_rate: 90,
            android_api: Some(35),
            capabilities: TargetCapabilities::for_physical_android_phone(90),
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
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    if let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "listInstalledApps",
                        serde_json::json!({}),
                    ) {
                        if let Some(arr) = res.get("apps").and_then(|v| v.as_array()) {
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
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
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
        }
        Ok(format!("agent queued launch for {package_name}"))
    }

    fn install_staged_package(
        &self,
        _target_id: &str,
        package_path: &Path,
        _auto_launch: bool,
    ) -> Result<(Option<String>, String), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let meta = kuku_apk::inspect_package_file(package_path).map_err(|e| e.to_string())?;
        if let Ok(mut g) = self.installed_packages.lock() {
            g.push(meta.package_name.clone());
        }
        if let Ok(mut catalog) = self.apps_catalog.write() {
            if !catalog.iter().any(|a| a.package_name == meta.package_name) {
                catalog.push(RemoteAppEntry {
                    package_name: meta.package_name.clone(),
                    label: meta.app_label.clone(),
                    version_name: meta.version_name.clone(),
                    is_game: meta.is_game,
                    recommended_orientation: meta.recommended_orientation.clone(),
                    icon_data_url: None,
                });
            }
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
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
                    return Ok((Some(meta.package_name), detail));
                }
            }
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
        let (fs_dir, display_dir, parent) = self.resolve_agent_file_path(path)?;
        let rd = fs::read_dir(&fs_dir)
            .map_err(|e| format!("unable to read {display_dir}: {e}"))?;
        let mut entries = Vec::new();
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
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
        Ok(())
    }

    fn get_clipboard(&self, _target_id: &str) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host() {
            if let Ok(txt) = desktop_host::get_clipboard() {
                if let Ok(mut g) = self.clipboard.write() {
                    *g = txt.clone();
                }
                return Ok(txt);
            }
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    if let Ok(res) = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "getSystemClipboard",
                        serde_json::json!({}),
                    ) {
                        if let Some(txt) = res.get("text").and_then(|v| v.as_str()) {
                            if let Ok(mut g) = self.clipboard.write() {
                                *g = txt.to_owned();
                            }
                            return Ok(txt.to_owned());
                        }
                    }
                }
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
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setSystemClipboard",
                        serde_json::json!({ "text": text }),
                    );
                }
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
            #[cfg(target_os = "macos")]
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
                    || desktop_host::latest_capture_seq() == 0;
                if need_start && desktop_host::ensure_capture_started(&mon, mon.refresh_rate.clamp(30, 120)) {
                    if let Ok(mut g) = self.desktop_active_display.write() {
                        *g = Some(mon.id.clone());
                    }
                }
                let seq = desktop_host::latest_capture_seq();
                return if seq > 0 { Some(seq) } else { None };
            }
            #[cfg(target_os = "windows")]
            {
                let prev = self.desktop_last_capture_ms.load(Ordering::Relaxed);
                // DXGI Desktop Duplication supports up to 120 FPS (<0.05ms when static via WAIT_TIMEOUT).
                if now.saturating_sub(prev) >= 8
                    && self
                        .desktop_last_capture_ms
                        .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
                        .is_ok()
                {
                    if let Some((w, h, seq, rgba)) = desktop_host::capture_monitor_rgba_now(&mon) {
                        if let Ok(mut g) = self.latest_frame.write() {
                            *g = (w, h, seq, 0, Arc::new(rgba));
                        }
                        self.last_frame_seq.store(seq, Ordering::SeqCst);
                    }
                }
                let seq = self.last_frame_seq.load(Ordering::SeqCst);
                return if seq > 0 { Some(seq) } else { None };
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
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
            #[cfg(target_os = "macos")]
            {
                let need_start = self
                    .desktop_active_display
                    .read()
                    .ok()
                    .map(|g| g.as_deref() != Some(mon.id.as_str()))
                    .unwrap_or(true)
                    || desktop_host::latest_capture_seq() == 0;
                if need_start && desktop_host::ensure_capture_started(&mon, 60) {
                    if let Ok(mut g) = self.desktop_active_display.write() {
                        *g = Some(mon.id.clone());
                    }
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
                let cur_seq = self.last_frame_seq.load(Ordering::SeqCst);
                let prev = self.desktop_last_capture_ms.load(Ordering::Relaxed);
                if cur_seq == 0 || now.saturating_sub(prev) >= 8 {
                    self.desktop_last_capture_ms.store(now, Ordering::Relaxed);
                    if let Some((w, h, seq, rgba)) = desktop_host::capture_monitor_rgba_now(&mon) {
                        let frame = (w, h, seq, 0u16, Arc::new(rgba));
                        if let Ok(mut g) = self.latest_frame.write() {
                            *g = frame.clone();
                        }
                        self.last_frame_seq.store(seq, Ordering::SeqCst);
                        return Some(frame);
                    }
                }
                if self.last_frame_seq.load(Ordering::SeqCst) == 0 {
                    return None;
                }
                return self.latest_frame.read().ok().map(|g| g.clone());
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let _ = mon;
                return None;
            }
        }
        self.latest_frame.read().ok().map(|g| g.clone())
    }

    fn latest_h264_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<(u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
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
            if need_start && desktop_host::ensure_capture_started(&mon, mon.refresh_rate.clamp(30, 120)) {
                if let Ok(mut g) = self.desktop_active_display.write() {
                    *g = Some(mon.id.clone());
                }
            }
            if let Some((w, h, seq, is_key, annex_b)) = desktop_host::take_captured_h264(after_seq) {
                return Some((w, h, seq, 0, is_key, Arc::new(annex_b)));
            }
            return None;
        }
        let _ = target_id;
        let hq = self.h264_queue.lock().ok()?;
        let chosen = if after_seq == 0 {
            hq.iter().rev().find(|f| f.keyframe)
        } else {
            hq.iter().find(|f| f.seq > after_seq)
        }?;
        Some((
            chosen.width,
            chosen.height,
            chosen.seq,
            chosen.rotation_deg,
            chosen.keyframe,
            Arc::clone(&chosen.annex_b),
        ))
    }

    fn request_h264_keyframe(&self, _target_id: &str) {
        self.h264_keyframe_requests.fetch_add(1, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        if self.is_desktop_host() {
            desktop_host::request_h264_keyframe();
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "requestH264Keyframe",
                        serde_json::json!({}),
                    );
                }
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
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setH264Bitrate",
                        serde_json::json!({ "bitrateBps": bitrate_bps }),
                    );
                }
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        let _ = bitrate_bps;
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
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "setCaptureMode",
                        serde_json::json!({ "h264": prefer_h264 }),
                    );
                }
            }
        }
    }

    fn latest_cursor_shape(&self, _target_id: &str) -> Option<CursorShapeSync> {
        if self.is_shield_paused() || !self.is_desktop_host() {
            return None;
        }
        Some(desktop_host::current_cursor_shape())
    }

    fn send_key_combo(&self, _target_id: &str, combo: &str) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host() {
            return desktop_host::send_key_combo(combo);
        }
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            let action = match combo.trim().to_ascii_lowercase().as_str() {
                "lock_screen" | "win_l" => Some("lock"),
                "alt_tab" | "cmd_tab" | "recents" | "mission_control" => Some("recents"),
                "win_d" | "show_desktop" | "home" => Some("home"),
                "back" => Some("back"),
                _ => None,
            };
            if let Some(act) = action {
                if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                    if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                        let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                            "performGlobalNav",
                            serde_json::json!({ "action": act }),
                        );
                        return Ok(format!("performed Android global action {act}"));
                    }
                }
            }
        }
        Err(format!("unsupported key combo '{combo}'"))
    }

    fn dispatch_input(&self, target_id: &str, packet: KrpInputPacket) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        if self.is_desktop_host() {
            if let Some(mon) = self.resolve_desktop_monitor(target_id) {
                if let Ok(mut st) = self.desktop_input_state.lock() {
                    desktop_host::dispatch_input(&mon, &mut st, &packet)?;
                }
            }
            self.input_events_received.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        #[cfg(target_os = "android")]
        {
            use kuku_proto::NavActionCode;
            use tauri::Manager;
            if let Some(app) = self.app_handle.read().ok().and_then(|g| g.clone()) {
                if let Some(handle) = app.try_state::<crate::KukuAndroidAgentHandle>() {
                    let (w, h) = self
                        .latest_frame
                        .read()
                        .map(|g| (g.0.max(1) as f32, g.1.max(1) as f32))
                        .unwrap_or((1080.0, 2400.0));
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
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "dispatchTouch",
                                    serde_json::json!({
                                        "pointerId": slot.slot as i32,
                                        "phase": phase,
                                        "normX": nx.clamp(0.0_f32, 1.0_f32),
                                        "normY": ny.clamp(0.0_f32, 1.0_f32),
                                    }),
                                );
                            }
                        }
                        KrpInputPacket::NavAction(nav) => match nav {
                            NavActionCode::Home => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "home" }),
                                );
                            }
                            NavActionCode::Recents => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "recents" }),
                                );
                            }
                            NavActionCode::Back => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "back" }),
                                );
                            }
                            NavActionCode::LockScreen => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "lock" }),
                                );
                            }
                            NavActionCode::VolumeUp => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "adjustVolume",
                                    serde_json::json!({ "direction": 1 }),
                                );
                            }
                            NavActionCode::VolumeDown => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "adjustVolume",
                                    serde_json::json!({ "direction": -1 }),
                                );
                            }
                            NavActionCode::WakeScreen => {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "wakeScreen",
                                    serde_json::json!({}),
                                );
                            }
                            NavActionCode::RotateScreen => {}
                        },
                        KrpInputPacket::TextCommit(text) => {
                            if let Ok(mut g) = self.clipboard.write() {
                                *g = text.clone();
                            }
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "setSystemClipboard",
                                serde_json::json!({ "text": text }),
                            );
                        }
                        KrpInputPacket::HidKey {
                            usb_hid_usage,
                            pressed,
                            ..
                        } if *pressed => {
                            match *usb_hid_usage {
                                0x29 => {
                                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                        "performGlobalNav",
                                        serde_json::json!({ "action": "back" }),
                                    );
                                }
                                0x4A => {
                                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                        "performGlobalNav",
                                        serde_json::json!({ "action": "home" }),
                                    );
                                }
                                _ => {}
                            }
                        }
                        KrpInputPacket::PointerMouse {
                            relative,
                            buttons,
                            x_or_dx,
                            y_or_dy,
                        } if !*relative => {
                            let nx = ((*x_or_dx).clamp(0, 65_535) as f32) / 65_535.0;
                            let ny = ((*y_or_dy).clamp(0, 65_535) as f32) / 65_535.0;
                            let prev_down = self
                                .active_touch_slots
                                .lock()
                                .ok()
                                .is_some_and(|m| m.contains_key(&0));
                            if (*buttons & 0x02) != 0 {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "back" }),
                                );
                            } else if (*buttons & 0x01) != 0 {
                                let phase = if prev_down { "move" } else { "down" };
                                if let Ok(mut m) = self.active_touch_slots.lock() {
                                    m.insert(0, 99);
                                }
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "dispatchTouch",
                                    serde_json::json!({
                                        "pointerId": 0,
                                        "phase": phase,
                                        "normX": nx,
                                        "normY": ny,
                                    }),
                                );
                            } else if prev_down {
                                if let Ok(mut m) = self.active_touch_slots.lock() {
                                    m.remove(&0);
                                }
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "dispatchTouch",
                                    serde_json::json!({
                                        "pointerId": 0,
                                        "phase": "up",
                                        "normX": nx,
                                        "normY": ny,
                                    }),
                                );
                            }
                        }
                        KrpInputPacket::WheelScroll { dx, dy, .. } => {
                            let step_y = (dy.clamp(-120.0, 120.0) / 600.0) as f32;
                            let step_x = (dx.clamp(-120.0, 120.0) / 600.0) as f32;
                            let end_x = (0.5_f32 + step_x).clamp(0.15, 0.85);
                            let end_y = (0.5_f32 + step_y).clamp(0.15, 0.85);
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "dispatchTouch",
                                serde_json::json!({ "pointerId": 7, "phase": "down", "normX": 0.5, "normY": 0.5 }),
                            );
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "dispatchTouch",
                                serde_json::json!({ "pointerId": 7, "phase": "move", "normX": end_x, "normY": end_y }),
                            );
                            let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                "dispatchTouch",
                                serde_json::json!({ "pointerId": 7, "phase": "up", "normX": end_x, "normY": end_y }),
                            );
                        }
                        KrpInputPacket::Gamepad { buttons, lx, ly, .. } => {
                            // B button (0x02) -> Back; Start/Guide (0x200 / 0x1000) -> Home
                            if (*buttons & 0x0002) != 0 {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "back" }),
                                );
                            } else if (*buttons & 0x1200) != 0 {
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "performGlobalNav",
                                    serde_json::json!({ "action": "home" }),
                                );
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
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "dispatchTouch",
                                    serde_json::json!({
                                        "pointerId": 8,
                                        "phase": phase,
                                        "normX": nx,
                                        "normY": ny,
                                    }),
                                );
                            } else if prev_joy {
                                if let Ok(mut m) = self.active_touch_slots.lock() {
                                    m.remove(&8);
                                }
                                let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                                    "dispatchTouch",
                                    serde_json::json!({
                                        "pointerId": 8,
                                        "phase": "up",
                                        "normX": 0.20,
                                        "normY": 0.76,
                                    }),
                                );
                            }
                        }
                        _ => {}
                    }
                }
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

        let cli = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "iPhone / Android Controller",
            "ios",
            None,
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
        .expect("cross-account controller must be rejected");
        assert!(
            err.contains("cross-account control is disabled") || err.contains("cross_account"),
            "unexpected error: {err}"
        );

        let ok_cli = KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{port}"),
            "owner-ctrl",
            "macos",
            None,
            None,
            Some("owner-123".into()),
        )
        .await
        .expect("same-account controller should connect");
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
}
