use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use kuku_proto::{
    DEFAULT_DISCOVERY_UDP_PORT, KrpInputPacket, LanDiscoveryBeacon, RemoteAppEntry,
    RemoteTargetSummary, TargetCapabilities, account_hint_for_user,
};
use kuku_remote::{
    RemoteHostBackend, detect_local_lan_ips, spawn_krp_host_server,
    spawn_lan_discovery_responder,
};
use tokio::sync::watch;

use crate::AgentHostStatusView;

/// Cross-platform `RemoteHostBackend` for `apps/kuku-remote` (`flavor-agent` & `flavor-full`).
///
/// Hosts a physical Android phone or desktop agent node on KRP v1 with:
/// - Strict same-account binding (`bound_account_user_id`),
/// - Physical-device capability enforcement (no root, no clone, AMOLED blackout keepawake),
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
    krp_port: AtomicU16,
    emergency_revoked_count: AtomicU64,
    input_events_received: AtomicU64,
    last_disconnect_reason: RwLock<Option<String>>,
    last_frame_seq: AtomicU32,
    latest_frame: RwLock<(u32, u32, u32, u16, Arc<Vec<u8>>)>,
    apps_catalog: RwLock<Vec<RemoteAppEntry>>,
    clipboard: RwLock<String>,
    launched_packages: Mutex<Vec<String>>,
    installed_packages: Mutex<Vec<String>>,
    krp_shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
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

        Self {
            host_id,
            host_name,
            os_platform,
            staging_dir,
            bound_user_id: RwLock::new(initial_bound_user_id),
            security_pin: RwLock::new(None),
            blackout_enabled: AtomicBool::new(false),
            shield_paused: AtomicBool::new(false),
            krp_port: AtomicU16::new(0),
            emergency_revoked_count: AtomicU64::new(0),
            input_events_received: AtomicU64::new(0),
            last_disconnect_reason: RwLock::new(None),
            last_frame_seq: AtomicU32::new(1),
            latest_frame: RwLock::new((width, height, 1, 0, Arc::new(standby))),
            apps_catalog: RwLock::new(default_apps),
            clipboard: RwLock::new(String::new()),
            launched_packages: Mutex::new(Vec::new()),
            installed_packages: Mutex::new(Vec::new()),
            krp_shutdown_tx: Mutex::new(None),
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
        self.stop_lan_listener();
    }

    pub fn status_view(&self) -> AgentHostStatusView {
        let port = self.krp_port.load(Ordering::SeqCst);
        let paused = self.shield_paused.load(Ordering::SeqCst);
        AgentHostStatusView {
            supported: true,
            listening: !paused && port > 0,
            shield_paused: paused,
            krp_port: port,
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
        let (w, h) = self
            .latest_frame
            .read()
            .map(|g| (g.0, g.1))
            .unwrap_or((360, 640));
        vec![RemoteTargetSummary {
            id: "primary".into(),
            name: format!("{} (Agent)", self.host_name),
            status: if self.is_shield_paused() {
                "stopped".into()
            } else {
                "online".into()
            },
            resolution: (w, h),
            refresh_rate: 90,
            android_api: Some(35),
            capabilities: TargetCapabilities::for_physical_android_phone(90),
            battery_percent: None,
        }]
    }

    fn start_target(&self, target_id: &str) -> Result<(), String> {
        if target_id != "primary" {
            return Err(format!("unknown agent target {target_id}"));
        }
        self.shield_paused.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn stop_target(&self, target_id: &str) -> Result<(), String> {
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
        Ok((
            Some(meta.package_name.clone()),
            format!("staged for PackageInstaller.Session: {}", package_path.display()),
        ))
    }

    fn set_blackout_keepawake(&self, _target_id: &str, enabled: bool) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        self.blackout_enabled.store(enabled, Ordering::SeqCst);
        Ok(())
    }

    fn get_clipboard(&self, _target_id: &str) -> Result<String, String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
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
        Ok(())
    }

    fn latest_frame_seq(&self, _target_id: &str) -> Option<u32> {
        if self.is_shield_paused() {
            return None;
        }
        Some(self.last_frame_seq.load(Ordering::SeqCst))
    }

    fn latest_rgba_frame(&self, _target_id: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
        if self.is_shield_paused() {
            return None;
        }
        self.latest_frame.read().ok().map(|g| g.clone())
    }

    fn dispatch_input(&self, _target_id: &str, packet: KrpInputPacket) -> Result<(), String> {
        if self.is_shield_paused() {
            return Err("agent_shield_paused".into());
        }
        let _ = packet;
        self.input_events_received.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuku_proto::NavActionCode;
    use kuku_remote::KrpRemoteClient;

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
}
