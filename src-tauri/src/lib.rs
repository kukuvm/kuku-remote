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
pub mod commands;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use kuku_proto::{
    AndroidApkFlavor, DeviceMeshLease, EntitlementPolicy, RemoteAppLaunchUri, RemoteNodeKind,
    RemoteTargetSummary, TransportPathKind, percent_encode,
};
#[cfg(feature = "role-agent")]
use kuku_remote::RemoteHostBackend;
use kuku_remote::{
    CloudMeshHandle, KrpRemoteClient, load_cloud_session, now_epoch_ms, spawn_cloud_mesh_agent,
};
use serde::{Deserialize, Serialize};
#[cfg(mobile)]
use tauri::Emitter;
use tauri::{AppHandle, Manager};
#[cfg(not(mobile))]
use tauri::{WebviewUrl, WebviewWindowBuilder};

#[cfg(all(not(mobile), any(target_os = "macos", target_os = "ios")))]
use kuku_proto::percent_decode;
#[cfg(all(not(mobile), any(target_os = "macos", target_os = "ios")))]
use tauri::Emitter;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedHostBookmark {
    pub host_id: String,
    pub host_name: String,
    pub addr: String,
    #[serde(default)]
    pub security_pin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSessionView {
    pub signed_in: bool,
    pub email: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub cloud_url: Option<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub lease: Option<DeviceMeshLease>,
    pub policy: EntitlementPolicy,
}

impl Default for AccountSessionView {
    fn default() -> Self {
        Self {
            signed_in: false,
            email: None,
            display_name: None,
            cloud_url: None,
            device_id: String::new(),
            access_token: None,
            lease: None,
            policy: EntitlementPolicy::pioneer_free(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildFlavorInfo {
    pub flavor: AndroidApkFlavor,
    pub application_id: String,
    pub supports_controller_ui: bool,
    pub supports_agent_target: bool,
    pub os_platform: String,
    pub policy: EntitlementPolicy,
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
pub struct AgentHostStatusView {
    pub supported: bool,
    pub listening: bool,
    pub shield_paused: bool,
    pub krp_port: u16,
    pub bound_account_user_id: Option<String>,
    pub blackout_enabled: bool,
    pub emergency_revoked_count: u64,
    pub last_disconnect_reason: Option<String>,
    pub input_events_received: u64,
    pub launched_packages: Vec<String>,
}

pub struct RemoteAppState {
    pub data_dir: PathBuf,
    pub device_id: String,
    pub clients: Mutex<HashMap<String, Arc<KrpRemoteClient>>>,
    pub bookmarks: RwLock<Vec<SavedHostBookmark>>,
    pub account: RwLock<AccountSessionView>,
    pub cloud_handle: Mutex<Option<CloudMeshHandle>>,
    pub pending_launch: Mutex<Option<RemoteAppLaunchUri>>,
    pub pending_packages: Mutex<Vec<String>>,
    #[cfg(feature = "role-agent")]
    pub agent_backend: Arc<agent_host::LocalAgentHostBackend>,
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

impl Default for RemoteAppState {
    fn default() -> Self {
        let data_dir = resolve_remote_data_dir();
        let device_id = load_or_init_device_id(&data_dir);
        let bookmarks = load_bookmarks(&data_dir);
        let mut account = load_account(&data_dir);
        let mut cloud_handle = None;

        #[cfg(feature = "role-agent")]
        let agent_backend = Arc::new(agent_host::LocalAgentHostBackend::new(
            device_id.clone(),
            format!("KuKu Remote ({})", current_os_label()),
            current_os_label().to_owned(),
            data_dir.join("staging"),
            account.lease.as_ref().map(|l| l.user_id.clone()),
        ));
        #[cfg(feature = "role-agent")]
        {
            agent_backend.start_lan_listener(kuku_proto::DEFAULT_KRP_PORT);
        }

        if let Some(persisted) = load_cloud_session(&data_dir) {
            if persisted.lease.is_valid_at(now_epoch_ms()) {
                account.signed_in = true;
                account.email = Some(persisted.lease.email.clone());
                account.cloud_url = Some(persisted.cloud_base_url.clone());
                account.device_id = device_id.clone();
                account.access_token = Some(persisted.access_token.clone());
                account.policy = persisted.lease.policy.clone();
                account.lease = Some(persisted.lease.clone());

                #[cfg(feature = "role-agent")]
                agent_backend.set_bound_user_id(Some(persisted.lease.user_id.clone()));

                #[cfg(feature = "role-agent")]
                let (krp_port, lan_addrs, targets, host_backend): (
                    u16,
                    Vec<String>,
                    Vec<RemoteTargetSummary>,
                    Option<Arc<dyn kuku_remote::RemoteHostBackend>>,
                ) = (
                    agent_backend.krp_port(),
                    agent_backend.lan_addrs_if_listening(),
                    agent_backend.list_targets(),
                    Some(Arc::clone(&agent_backend) as Arc<dyn kuku_remote::RemoteHostBackend>),
                );
                #[cfg(not(feature = "role-agent"))]
                let (krp_port, lan_addrs, targets, host_backend): (
                    u16,
                    Vec<String>,
                    Vec<RemoteTargetSummary>,
                    Option<Arc<dyn kuku_remote::RemoteHostBackend>>,
                ) = (0, Vec::new(), Vec::new(), None);

                let reg = kuku_proto::MeshDeviceRegistration {
                    device_id: device_id.clone(),
                    display_name: format!("KuKu Remote ({})", current_os_label()),
                    os_platform: current_os_label().to_owned(),
                    node_kind: if cfg!(target_os = "android") {
                        RemoteNodeKind::AndroidDevice
                    } else {
                        RemoteNodeKind::WindowsDesktop
                    },
                    apk_flavor: Some(active_apk_flavor()),
                    public_key_hex: persisted.lease.public_key_hex.clone(),
                    krp_port,
                    lan_addrs,
                    wan_addrs: Vec::new(),
                    requires_pin: false,
                    targets,
                };
                cloud_handle = Some(spawn_cloud_mesh_agent(
                    persisted.cloud_base_url,
                    persisted.access_token,
                    reg,
                    persisted.lease.policy,
                    host_backend,
                ));
            }
        }

        Self {
            data_dir,
            device_id,
            clients: Mutex::new(HashMap::new()),
            bookmarks: RwLock::new(bookmarks),
            account: RwLock::new(account),
            cloud_handle: Mutex::new(cloud_handle),
            pending_launch: Mutex::new(None),
            pending_packages: Mutex::new(Vec::new()),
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

fn resolve_remote_data_dir() -> PathBuf {
    let base = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = if cfg!(target_os = "macos") {
        base.join("Library/Application Support/com.kukuvm.remote")
    } else if cfg!(target_os = "windows") {
        base.join("KuKuRemote")
    } else {
        base.join(".config/kuku-remote")
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

fn load_bookmarks(data_dir: &Path) -> Vec<SavedHostBookmark> {
    fs::read_to_string(data_dir.join("hosts.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_bookmarks(data_dir: &Path, list: &[SavedHostBookmark]) {
    if let Ok(json) = serde_json::to_string_pretty(list) {
        let _ = fs::write(data_dir.join("hosts.json"), json);
    }
}

fn load_account(data_dir: &Path) -> AccountSessionView {
    fs::read_to_string(data_dir.join("account.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_account(data_dir: &Path, acc: &AccountSessionView) {
    if let Ok(json) = serde_json::to_string_pretty(acc) {
        let _ = fs::write(data_dir.join("account.json"), json);
    }
}

pub(crate) fn get_client(
    state: &RemoteAppState,
    host_id: &str,
) -> Result<Arc<KrpRemoteClient>, String> {
    state
        .clients
        .lock()
        .map_err(|_| "clients lock poisoned".to_owned())?
        .get(host_id)
        .cloned()
        .ok_or_else(|| format!("host '{host_id}' is not connected"))
}

pub(crate) fn spawn_standalone_remote_window(
    app: &AppHandle,
    launch: &RemoteAppLaunchUri,
) -> Result<(), String> {
    #[cfg(mobile)]
    {
        let _ = app.emit("remote-launch-uri", launch);
        return Ok(());
    }
    #[cfg(not(mobile))]
    {
        let clean_pkg: String = launch
            .package_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let label = format!("remote-standalone-{}-{}", launch.target, clean_pkg);
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
            return Ok(());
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

        WebviewWindowBuilder::new(app, label, WebviewUrl::App(query.into()))
            .title(title)
            .inner_size(w, h)
            .min_inner_size(320.0, 480.0)
            .resizable(true)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn parse_startup_cli() -> (Vec<String>, Option<RemoteAppLaunchUri>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pkgs = Vec::new();
    let mut launch = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--launch-uri" && i + 1 < args.len() {
            launch = RemoteAppLaunchUri::parse(&args[i + 1]);
            i += 2;
        } else if a.starts_with("kukuremote://") {
            launch = RemoteAppLaunchUri::parse(a);
            i += 1;
        } else if (a.to_ascii_lowercase().ends_with(".apk")
            || a.to_ascii_lowercase().ends_with(".apks"))
            && Path::new(a).is_file()
        {
            pkgs.push(a.clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    (pkgs, launch)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let (cli_pkgs, cli_launch) = parse_startup_cli();
    let app = tauri::Builder::default()
        .manage(RemoteAppState::default())
        .setup(move |app| {
            let st = app.state::<RemoteAppState>();
            if !cli_pkgs.is_empty() {
                if let Ok(mut q) = st.pending_packages.lock() {
                    q.extend(cli_pkgs);
                }
            }
            if let Some(req) = cli_launch {
                if req.standalone {
                    #[cfg(not(mobile))]
                    if let Some(main_win) = app.get_webview_window("main") {
                        let _ = main_win.hide();
                    }
                    let _ = spawn_standalone_remote_window(app.handle(), &req);
                } else if let Ok(mut slot) = st.pending_launch.lock() {
                    *slot = Some(req);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_build_flavor_info,
            commands::get_account_session,
            commands::sign_in_pioneer_account,
            commands::sign_out_account,
            commands::list_cloud_mesh_nodes,
            commands::refresh_cloud_policy,
            commands::connect_cloud_relay_node,
            commands::list_official_relay_nodes,
            commands::list_self_hosted_relays,
            commands::add_self_hosted_relay,
            commands::remove_self_hosted_relay,
            commands::connect_self_hosted_room_node,
            commands::smart_connect_mesh_node,
            commands::list_saved_bookmarks,
            commands::scan_lan_hosts,
            commands::connect_remote_host,
            commands::disconnect_remote_host,
            commands::list_connected_hosts,
            commands::refresh_host_targets,
            commands::control_remote_target,
            commands::subscribe_remote_stream,
            commands::poll_remote_frame,
            commands::send_remote_multitouch,
            commands::send_remote_domain_event,
            commands::send_remote_nav,
            commands::send_remote_hid_key,
            commands::send_remote_text,
            commands::get_remote_clipboard,
            commands::set_remote_clipboard,
            commands::list_remote_apps,
            commands::launch_remote_app,
            commands::ensure_remote_app_ready,
            commands::inspect_local_package,
            commands::install_local_package_to_remote,
            commands::register_desktop_app_shortcut,
            commands::open_standalone_remote_window,
            commands::list_builtin_keymap_presets,
            commands::get_builtin_keymap_profile,
            commands::take_pending_launch_uri,
            commands::take_pending_package_paths,
            commands::get_agent_host_status,
            commands::stop_all_agent_sessions,
            commands::resume_agent_hosting,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build KuKu Remote Tauri application");

    app.run(|app_handle, event| {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let tauri::RunEvent::Opened { urls } = &event {
            for url in urls {
                let raw = url.as_str();
                if let Some(req) = RemoteAppLaunchUri::parse(raw) {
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
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let _ = (app_handle, event);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_build_flavor_exposes_full_capabilities_and_pioneer_free_policy() {
        let flavor = active_apk_flavor();
        assert_eq!(flavor, AndroidApkFlavor::Full);
        assert_eq!(flavor.application_id(), "com.kukuvm.remote.full");
        let presets = commands::list_builtin_keymap_presets();
        assert_eq!(presets.len(), 5);
        assert!(presets.iter().all(|p| p.binding_count > 0));
    }
}
