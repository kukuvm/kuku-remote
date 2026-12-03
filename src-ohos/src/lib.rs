//! `kuku-remote-ohos`: HarmonyOS NEXT (`aarch64-unknown-linux-ohos` / `x86_64-unknown-linux-ohos`)
//! native Node-API runtime for **KuKu远程** (`docs/12-HARMONYOS-REMOTE-ARCHITECTURE.md`).
//!
//! Architectural guarantees:
//! - **Zero external N-API crate dependencies**: links directly against OpenHarmony's system
//!   `libace_napi.z.so` under `#[cfg(target_env = "ohos")]` while compiling cleanly as a pure Rust
//!   `rlib` on macOS/Linux/Windows for `cargo test --workspace --locked`.
//! - **Zero hypervisor coupling**: depends exclusively on `kuku-core`, `kuku-proto`, `kuku-apk`,
//!   and `kuku-remote` (never `kuku-qemu`, `kuku-image`, `kuku-graphics`, or `tauri`).
//! - **Dual-plane IPC**: JSON control commands route through `dispatch_command_json`, while
//!   high-rate video frames, 16-byte multitouch/key/mouse inputs, and PTY byte streams flow over
//!   the shared `127.0.0.1` ticket-authenticated binary WebSocket (`kuku_remote::frame_ws`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use kuku_core::{BUILTIN_PROFILES, TouchSlotCommand};
use kuku_proto::{
    AndroidApkFlavor, CloudLoginRequest, CloudRegisterRequest, DEFAULT_DISCOVERY_UDP_PORT,
    DEFAULT_OFFICIAL_CLOUD_URL, DeviceMeshLease, EntitlementPolicy, MeshDeviceRegistration,
    MeshNodeSummary, NavActionCode, RemoteAppEntry, RemoteAppLaunchUri, RemoteNodeKind,
    RemoteTargetSummary, TransportPathKind, VideoFrameAck, account_hint_for_user,
};
use kuku_remote::frame_ws::{ClientsMap, FrameWsTicketStore, spawn_frame_ws_server_on_handle};
use kuku_remote::shortcut::RemoteShortcutRequest;
use kuku_remote::{
    CloudClient, CloudMeshHandle, DiscoveredPeer, KrpRemoteClient, PersistedCloudSession,
    clear_cloud_session, load_cloud_session, save_cloud_session, scan_lan_peers,
    smart_connect_mesh_node, spawn_cloud_mesh_agent,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const BOOKMARKS_FILE: &str = "saved_hosts.json";
const DEVICE_KEY_FILE: &str = "ohos_device_ed25519.json";
const UI_PREFS_FILE: &str = "ui_preferences.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiPreferencesView {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedHostBookmark {
    pub host_id: String,
    pub host_name: String,
    pub addr: String,
    #[serde(default)]
    pub security_pin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity_pubkey_hex: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedDeviceKey {
    device_id: String,
    secret_hex: String,
    pubkey_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OhosHostMetadata {
    pub files_dir: PathBuf,
    /// HarmonyOS `deviceInfo.deviceType`: `"phone"` | `"tablet"` | `"2in1"`.
    pub device_type: String,
    pub device_name: String,
    pub os_full_name: String,
}

impl Default for OhosHostMetadata {
    fn default() -> Self {
        let fallback_dir = std::env::temp_dir().join("kuku-remote-ohos");
        Self {
            files_dir: fallback_dir,
            device_type: "phone".to_owned(),
            device_name: "HarmonyOS Device".to_owned(),
            os_full_name: "HarmonyOS NEXT".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSessionView {
    pub signed_in: bool,
    pub email: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub cloud_url: Option<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(skip_serializing, default)]
    pub user_id: Option<String>,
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
    pub trust_mode: String,
    pub temp_idle_timeout_mins: u32,
}

impl Default for AccountSessionView {
    fn default() -> Self {
        Self {
            signed_in: false,
            email: None,
            display_name: None,
            avatar: None,
            cloud_url: None,
            device_id: String::new(),
            user_id: None,
            access_token: None,
            refresh_token: None,
            lease: None,
            policy: EntitlementPolicy::pioneer_free(),
            cloud_online: false,
            cloud_error: None,
            trust_mode: "trusted".to_owned(),
            temp_idle_timeout_mins: 30,
        }
    }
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

pub struct OhosRemoteRuntime {
    rt: tokio::runtime::Runtime,
    meta: RwLock<OhosHostMetadata>,
    device_id: RwLock<String>,
    device_pubkey_hex: RwLock<String>,
    clients: ClientsMap,
    frame_ws_port: AtomicU16,
    frame_ws_tickets: FrameWsTicketStore,
    bookmarks: RwLock<Vec<SavedHostBookmark>>,
    account: RwLock<AccountSessionView>,
    cloud_handle: Mutex<Option<CloudMeshHandle>>,
    staged_uploads: Mutex<HashMap<String, PathBuf>>,
}

static GLOBAL_RUNTIME: OnceLock<Arc<OhosRemoteRuntime>> = OnceLock::new();

pub fn global_ohos_runtime() -> Arc<OhosRemoteRuntime> {
    GLOBAL_RUNTIME
        .get_or_init(|| {
            Arc::new(
                OhosRemoteRuntime::new(OhosHostMetadata::default())
                    .expect("failed to initialize Tokio runtime for HarmonyOS"),
            )
        })
        .clone()
}

fn base64_std_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn load_or_create_device_identity(dir: &Path) -> (String, String) {
    let _ = fs::create_dir_all(dir);
    let path = dir.join(DEVICE_KEY_FILE);
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(parsed) = serde_json::from_str::<PersistedDeviceKey>(&raw)
            && !parsed.device_id.is_empty() && parsed.pubkey_hex.len() == 64 {
                return (parsed.device_id, parsed.pubkey_hex);
            }
    let mut secret = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut secret);
    let signing = ed25519_dalek::SigningKey::from_bytes(&secret);
    let pubkey_hex = hex_encode(signing.verifying_key().as_bytes());
    let device_id = format!("ohos-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let rec = PersistedDeviceKey {
        device_id: device_id.clone(),
        secret_hex: hex_encode(&secret),
        pubkey_hex: pubkey_hex.clone(),
    };
    if let Ok(json_str) = serde_json::to_string_pretty(&rec) {
        let _ = fs::write(&path, json_str);
    }
    (device_id, pubkey_hex)
}

fn load_or_create_ohos_pin_key(dir: &Path) -> Result<[u8; 32], String> {
    use rand::RngCore;
    let _ = fs::create_dir_all(dir);
    let key_path = dir.join(".host_pin_master.key");
    if let Ok(raw) = fs::read(&key_path)
        && raw.len() == 32
    {
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw);
        return Ok(key);
    }
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let _ = fs::write(&key_path, key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

fn load_bookmarks(dir: &Path) -> Vec<SavedHostBookmark> {
    let mut list: Vec<SavedHostBookmark> = fs::read_to_string(dir.join(BOOKMARKS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut needs_migration = false;
    let key_opt = load_or_create_ohos_pin_key(dir).ok();
    for bm in &mut list {
        if let Some(raw_pin) = bm.security_pin.as_deref() {
            let trimmed = raw_pin.trim();
            if trimmed.is_empty() {
                bm.security_pin = None;
                continue;
            }
            if kuku_remote::is_sealed_secret_at_rest(trimmed) {
                if let Some(ref key) = key_opt
                    && let Ok(plain) = kuku_remote::open_secret_at_rest(key, trimmed)
                {
                    bm.security_pin = if plain.is_empty() { None } else { Some(plain) };
                } else {
                    bm.security_pin = None;
                }
            } else {
                needs_migration = true;
            }
        }
    }
    if let Some(mut key) = key_opt {
        kuku_remote::zeroize_bytes(&mut key);
    }
    if needs_migration {
        save_bookmarks(dir, &list);
    }
    list
}

fn save_bookmarks(dir: &Path, list: &[SavedHostBookmark]) {
    let _ = fs::create_dir_all(dir);
    let key_opt = load_or_create_ohos_pin_key(dir).ok();
    let sealed_list: Vec<SavedHostBookmark> = list
        .iter()
        .cloned()
        .map(|mut bm| {
            if let Some(raw_pin) = bm.security_pin.as_deref() {
                let trimmed = raw_pin.trim();
                if trimmed.is_empty() {
                    bm.security_pin = None;
                } else if let Some(ref key) = key_opt
                    && let Ok(sealed) = kuku_remote::seal_secret_at_rest(key, trimmed)
                {
                    bm.security_pin = Some(sealed);
                }
            }
            bm
        })
        .collect();
    if let Some(mut key) = key_opt {
        kuku_remote::zeroize_bytes(&mut key);
    }
    if let Ok(s) = serde_json::to_string_pretty(&sealed_list) {
        let tmp = dir.join(".saved_hosts.json.tmp");
        if fs::write(&tmp, &s).is_ok() {
            let _ = fs::rename(&tmp, dir.join(BOOKMARKS_FILE));
        } else {
            let _ = fs::write(dir.join(BOOKMARKS_FILE), s);
        }
    }
}

fn load_ui_preferences(dir: &Path) -> UiPreferencesView {
    fs::read_to_string(dir.join(UI_PREFS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_ui_preferences(dir: &Path, language: Option<&str>, theme: Option<&str>) -> UiPreferencesView {
    let mut cur = load_ui_preferences(dir);
    if let Some(lang) = language.map(str::trim).filter(|s| !s.is_empty()) {
        cur.language = Some(lang.to_owned());
    }
    if let Some(th) = theme.map(str::trim).filter(|s| !s.is_empty()) {
        cur.theme = Some(th.to_owned());
    }
    let _ = fs::create_dir_all(dir);
    if let Ok(s) = serde_json::to_string_pretty(&cur) {
        let _ = fs::write(dir.join(UI_PREFS_FILE), s);
    }
    cur
}

fn to_connected_host_view(cli: &Arc<KrpRemoteClient>) -> ConnectedHostView {
    ConnectedHostView {
        host_id: cli.host_id.clone(),
        host_name: cli.host_name.clone(),
        host_platform: cli.host_platform.clone(),
        addr: cli.addr.clone(),
        connected: cli.is_connected(),
        transport_kind: cli.transport_kind,
        rtt_ms: cli.live_rtt_ms(),
        policy: cli.cached_policy(),
        targets: cli.cached_targets(),
    }
}

impl OhosRemoteRuntime {
    pub fn new(meta: OhosHostMetadata) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|e| format!("tokio init error: {e}"))?;
        let _ = fs::create_dir_all(&meta.files_dir);
        let (device_id, pubkey_hex) = load_or_create_device_identity(&meta.files_dir);
        let bookmarks = load_bookmarks(&meta.files_dir);
        let mut account = AccountSessionView {
            device_id: device_id.clone(),
            ..AccountSessionView::default()
        };
        if let Some(saved) = load_cloud_session(&meta.files_dir) {
            account.signed_in = true;
            account.user_id = Some(saved.lease.user_id.clone());
            account.email = Some(saved.lease.email.clone());
            account.display_name = Some(saved.lease.display_name.clone());
            account.cloud_url = Some(saved.cloud_base_url);
            account.access_token = Some(saved.access_token);
            account.refresh_token = Some(saved.refresh_token);
            account.policy = saved.lease.policy.clone();
            account.lease = Some(saved.lease);
        }

        let clients: ClientsMap = Arc::new(Mutex::new(HashMap::new()));
        let tickets = FrameWsTicketStore::new();
        let ws_port =
            spawn_frame_ws_server_on_handle(rt.handle(), Arc::clone(&clients), tickets.clone());

        let runtime = Self {
            rt,
            meta: RwLock::new(meta),
            device_id: RwLock::new(device_id),
            device_pubkey_hex: RwLock::new(pubkey_hex),
            clients,
            frame_ws_port: AtomicU16::new(ws_port),
            frame_ws_tickets: tickets,
            bookmarks: RwLock::new(bookmarks),
            account: RwLock::new(account),
            cloud_handle: Mutex::new(None),
            staged_uploads: Mutex::new(HashMap::new()),
        };
        runtime.respawn_cloud_mesh_if_signed_in();
        Ok(runtime)
    }

    pub fn tokio_handle(&self) -> &tokio::runtime::Handle {
        self.rt.handle()
    }

    pub fn ensure_frame_ws_port(&self) -> u16 {
        let cur = self.frame_ws_port.load(Ordering::SeqCst);
        if cur != 0 {
            return cur;
        }
        let port = spawn_frame_ws_server_on_handle(
            self.rt.handle(),
            Arc::clone(&self.clients),
            self.frame_ws_tickets.clone(),
        );
        if port != 0 {
            self.frame_ws_port.store(port, Ordering::SeqCst);
        }
        port
    }

    fn active_cloud_url(&self) -> String {
        self.account
            .read()
            .ok()
            .and_then(|a| a.cloud_url.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned())
    }

    fn current_files_dir(&self) -> PathBuf {
        self.meta
            .read()
            .map(|m| m.files_dir.clone())
            .unwrap_or_else(|_| std::env::temp_dir().join("kuku-remote-ohos"))
    }

    fn os_platform_tag(&self) -> String {
        let is_2in1 = self
            .meta
            .read()
            .ok()
            .is_some_and(|m| m.device_type.eq_ignore_ascii_case("2in1"));
        if is_2in1 {
            "harmonyos_2in1".to_owned()
        } else {
            "harmonyos".to_owned()
        }
    }

    fn node_kind(&self) -> RemoteNodeKind {
        let is_2in1 = self
            .meta
            .read()
            .ok()
            .is_some_and(|m| m.device_type.eq_ignore_ascii_case("2in1"));
        if is_2in1 {
            RemoteNodeKind::HarmonyOsDesktop
        } else {
            RemoteNodeKind::HarmonyOsMobile
        }
    }

    fn respawn_cloud_mesh_if_signed_in(&self) {
        if let Ok(mut prev) = self.cloud_handle.lock()
            && let Some(h) = prev.take() {
                h.shutdown();
            }
        let (token_opt, cloud_url, dev_id, pubkey, dev_name, kind, os_tag, initial_policy) = {
            let Ok(acc) = self.account.read() else {
                return;
            };
            let Some(ref tok) = acc.access_token else {
                return;
            };
            let url = acc
                .cloud_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned());
            let dev_id = self
                .device_id
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            let pubkey = self
                .device_pubkey_hex
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            let dev_name = self
                .meta
                .read()
                .map(|m| m.device_name.clone())
                .unwrap_or_else(|_| "HarmonyOS Device".to_owned());
            (
                tok.clone(),
                url,
                dev_id,
                pubkey,
                dev_name,
                self.node_kind(),
                self.os_platform_tag(),
                acc.policy.clone(),
            )
        };

        let rt_guard = self.rt.enter();
        let handle = spawn_cloud_mesh_agent(
            cloud_url,
            token_opt,
            MeshDeviceRegistration {
                device_id: dev_id,
                display_name: dev_name,
                os_platform: os_tag,
                node_kind: kind,
                apk_flavor: None,
                public_key_hex: pubkey,
                krp_port: 0,
                lan_addrs: Vec::new(),
                wan_addrs: Vec::new(),
                requires_pin: false,
                targets: Vec::new(),
            },
            initial_policy,
            None,
        );
        drop(rt_guard);
        if let Ok(mut slot) = self.cloud_handle.lock() {
            *slot = Some(handle);
        }
    }

    pub async fn dispatch_command_json(&self, cmd: &str, args_json: &str) -> Result<String, String> {
        let args: Value = if args_json.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args_json).map_err(|e| format!("invalid args JSON: {e}"))?
        };
        let out = self.dispatch_value(cmd, args).await?;
        serde_json::to_string(&out).map_err(|e| e.to_string())
    }

    async fn dispatch_value(&self, cmd: &str, args: Value) -> Result<Value, String> {
        match cmd {
            "init_ohos_context" => {
                let files_dir = args
                    .get("filesDir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from);
                let device_type = args
                    .get("deviceType")
                    .and_then(Value::as_str)
                    .unwrap_or("phone")
                    .to_owned();
                let device_name = args
                    .get("deviceName")
                    .and_then(Value::as_str)
                    .unwrap_or("HarmonyOS Device")
                    .to_owned();
                let os_full_name = args
                    .get("osFullName")
                    .and_then(Value::as_str)
                    .unwrap_or("HarmonyOS NEXT")
                    .to_owned();
                kuku_proto::register_native_build_version(env!("KUKU_NATIVE_BUILD_VERSION"));
                if let Some(dir) = files_dir {
                    let _ = fs::create_dir_all(&dir);
                    let _ = kuku_proto::init_in_process_crash_hooks(
                        "kuku-remote",
                        env!("KUKU_NATIVE_BUILD_VERSION"),
                        &dir,
                    );
                    let (dev_id, pubkey) = load_or_create_device_identity(&dir);
                    let bms = load_bookmarks(&dir);
                    if let Ok(mut m) = self.meta.write() {
                        m.files_dir = dir.clone();
                        m.device_type = device_type;
                        m.device_name = device_name;
                        m.os_full_name = os_full_name;
                    }
                    if let Ok(mut d) = self.device_id.write() {
                        *d = dev_id.clone();
                    }
                    if let Ok(mut pk) = self.device_pubkey_hex.write() {
                        *pk = pubkey;
                    }
                    if let Ok(mut bg) = self.bookmarks.write() {
                        *bg = bms;
                    }
                    if let Ok(mut acc) = self.account.write() {
                        acc.device_id = dev_id;
                        if let Some(saved) = load_cloud_session(&dir) {
                            acc.signed_in = true;
                            acc.user_id = Some(saved.lease.user_id.clone());
                            acc.email = Some(saved.lease.email.clone());
                            acc.display_name = Some(saved.lease.display_name.clone());
                            acc.cloud_url = Some(saved.cloud_base_url);
                            acc.access_token = Some(saved.access_token);
                            acc.refresh_token = Some(saved.refresh_token);
                            acc.policy = saved.lease.policy.clone();
                            acc.lease = Some(saved.lease);
                        }
                    }
                    self.respawn_cloud_mesh_if_signed_in();
                }
                let port = self.ensure_frame_ws_port();
                Ok(json!({ "ok": true, "frameWsPort": port }))
            }
            "get_build_flavor_info" => {
                let os_platform = self.os_platform_tag();
                let is_2in1 = os_platform == "harmonyos_2in1";
                let policy = self
                    .account
                    .read()
                    .map(|a| a.policy.clone())
                    .unwrap_or_else(|_| EntitlementPolicy::pioneer_free());
                Ok(json!({
                    "app_version": kuku_proto::app_display_version(),
                    "flavor": if is_2in1 { AndroidApkFlavor::Full } else { AndroidApkFlavor::Controller },
                    "application_id": "com.kukuvm.remote.hm",
                    "supports_controller_ui": true,
                    "supports_agent_target": false,
                    "os_platform": os_platform,
                    "policy": policy,
                }))
            }
            "get_account_session" | "refresh_cloud_session" => {
                let mut snap = self
                    .account
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let mut prof_changed = false;
                if let Ok(ch) = self.cloud_handle.lock()
                    && let Some(ref h) = *ch {
                        snap.cloud_online = h.is_online();
                        snap.cloud_error = h.last_error();
                        snap.policy = h.current_policy();
                        if snap.signed_in
                            && let Some((_, disp_name, avatar)) = h.latest_profile()
                        {
                            let clean_name = disp_name.trim().to_owned();
                            if !clean_name.is_empty()
                                && snap.display_name.as_deref() != Some(clean_name.as_str())
                            {
                                snap.display_name = Some(clean_name);
                                prof_changed = true;
                            }
                            let next_avatar = if avatar.trim().is_empty() {
                                None
                            } else {
                                Some(avatar.trim().to_owned())
                            };
                            if snap.avatar != next_avatar {
                                snap.avatar = next_avatar;
                                prof_changed = true;
                            }
                        }
                    }
                if prof_changed && let Ok(mut acc) = self.account.write() {
                    *acc = snap.clone();
                }
                Ok(serde_json::to_value(snap).map_err(|e| e.to_string())?)
            }
            "update_account_profile" => {
                let display_name = args
                    .get("displayName")
                    .or_else(|| args.get("display_name"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let avatar = args
                    .get("avatar")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (url_opt, token_opt) = self
                    .account
                    .read()
                    .map(|a| (a.cloud_url.clone(), a.access_token.clone()))
                    .unwrap_or((None, None));
                let mut updated = self
                    .account
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if let (Some(url), Some(tok)) = (url_opt, token_opt) {
                    let req = kuku_proto::CloudUpdateProfileRequest {
                        display_name: display_name.clone(),
                        avatar: avatar.clone(),
                    };
                    let profile = CloudClient::new(&url).update_profile(&tok, &req).await?;
                    updated.display_name = Some(profile.display_name);
                    updated.avatar = Some(profile.avatar).filter(|s| !s.is_empty());
                } else {
                    if let Some(name) = display_name
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                    {
                        updated.display_name = Some(name);
                    }
                    if let Some(av) = avatar {
                        let clean = av.trim().to_owned();
                        updated.avatar = if clean.is_empty() { None } else { Some(clean) };
                    }
                }
                if let Ok(mut acc) = self.account.write() {
                    *acc = updated.clone();
                }
                Ok(serde_json::to_value(updated).map_err(|e| e.to_string())?)
            }
            "sign_in_pioneer_account" => {
                let email = args
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let password = args
                    .get("password")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let display_name = args
                    .get("displayName")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let mode = args
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("login");
                let cloud_url = args
                    .get("cloudUrl")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(DEFAULT_OFFICIAL_CLOUD_URL)
                    .to_owned();

                let client = CloudClient::new(&cloud_url);
                let dev_id = self
                    .device_id
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let pubkey = self
                    .device_pubkey_hex
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let dev_name = self
                    .meta
                    .read()
                    .map(|m| m.device_name.clone())
                    .unwrap_or_else(|_| "HarmonyOS Device".to_owned());
                let os_platform = self.os_platform_tag();

                let resp = if mode == "register" {
                    client
                        .register(&CloudRegisterRequest {
                            email: email.clone(),
                            password,
                            display_name: display_name.unwrap_or_default(),
                            device_id: dev_id.clone(),
                            device_name: dev_name,
                            os_platform,
                            node_kind: self.node_kind(),
                            apk_flavor: None,
                            public_key_hex: pubkey,
                        })
                        .await?
                } else {
                    client
                        .login(&CloudLoginRequest {
                            email: email.clone(),
                            password,
                            device_id: dev_id.clone(),
                            device_name: dev_name,
                            os_platform,
                            node_kind: self.node_kind(),
                            apk_flavor: None,
                            public_key_hex: pubkey,
                        })
                        .await?
                };

                let files_dir = self
                    .meta
                    .read()
                    .map(|m| m.files_dir.clone())
                    .unwrap_or_else(|_| std::env::temp_dir());
                let persisted = PersistedCloudSession {
                    cloud_base_url: cloud_url.clone(),
                    access_token: resp.access_token.clone(),
                    refresh_token: resp.refresh_token.clone(),
                    lease: resp.lease.clone(),
                };
                let _ = save_cloud_session(&files_dir, &persisted);

                let view = AccountSessionView {
                    signed_in: true,
                    user_id: Some(resp.user_id),
                    email: Some(resp.email),
                    display_name: Some(resp.display_name),
                    avatar: Some(resp.avatar).filter(|s| !s.is_empty()),
                    cloud_url: Some(cloud_url),
                    device_id: dev_id,
                    access_token: Some(resp.access_token),
                    refresh_token: Some(resp.refresh_token),
                    lease: Some(resp.lease),
                    policy: resp.policy,
                    cloud_online: true,
                    cloud_error: None,
                    trust_mode: "trusted".to_owned(),
                    temp_idle_timeout_mins: 30,
                };
                if let Ok(mut acc) = self.account.write() {
                    *acc = view.clone();
                }
                self.respawn_cloud_mesh_if_signed_in();
                Ok(serde_json::to_value(view).map_err(|e| e.to_string())?)
            }
            "sign_out_account" => {
                if let Ok(mut prev) = self.cloud_handle.lock()
                    && let Some(h) = prev.take() {
                        h.shutdown();
                    }
                let files_dir = self
                    .meta
                    .read()
                    .map(|m| m.files_dir.clone())
                    .unwrap_or_else(|_| std::env::temp_dir());
                clear_cloud_session(&files_dir);
                let dev_id = self
                    .device_id
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let reset = AccountSessionView {
                    device_id: dev_id,
                    ..AccountSessionView::default()
                };
                if let Ok(mut acc) = self.account.write() {
                    *acc = reset.clone();
                }
                Ok(serde_json::to_value(reset).map_err(|e| e.to_string())?)
            }
            "get_remote_frame_ws_port" => Ok(json!(self.ensure_frame_ws_port())),
            "issue_remote_frame_ws_ticket" => {
                let host_id = args
                    .get("hostId")
                    .or_else(|| args.get("host_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let port = self.ensure_frame_ws_port();
                let ticket = if port > 0 && !host_id.is_empty() {
                    self.frame_ws_tickets.issue(host_id)
                } else {
                    String::new()
                };
                Ok(json!({ "port": port, "ticket": ticket }))
            }
            "list_cloud_mesh_nodes" => {
                if let Ok(ch) = self.cloud_handle.lock()
                    && let Some(ref h) = *ch {
                        let snap = h.snapshot_nodes();
                        if !snap.is_empty() {
                            return serde_json::to_value(snap).map_err(|e| e.to_string());
                        }
                    }
                let (tok_opt, url) = {
                    let Ok(acc) = self.account.read() else {
                        return Ok(json!([]));
                    };
                    (
                        acc.access_token.clone(),
                        acc.cloud_url
                            .clone()
                            .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned()),
                    )
                };
                let Some(tok) = tok_opt else {
                    return Ok(json!([]));
                };
                let nodes = CloudClient::new(&url).list_nodes(&tok).await?;
                serde_json::to_value(nodes).map_err(|e| e.to_string())
            }
            "scan_lan_hosts" => {
                let timeout_ms = args
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(450)
                    .clamp(120, 3000);
                let raw_peers = scan_lan_peers(DEFAULT_DISCOVERY_UDP_PORT, timeout_ms).await;
                let my_hint = self
                    .account
                    .read()
                    .ok()
                    .and_then(|a| a.user_id.as_deref().map(account_hint_for_user));
                let filtered: Vec<DiscoveredPeer> = raw_peers
                    .into_iter()
                    .filter(|p| match (&p.beacon.account_id_hint, &my_hint) {
                        (Some(bh), Some(mh)) => bh == mh,
                        (None, _) => p.beacon.requires_pin,
                        _ => false,
                    })
                    .collect();
                serde_json::to_value(filtered).map_err(|e| e.to_string())
            }
            "list_saved_bookmarks" => {
                let list = self
                    .bookmarks
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                serde_json::to_value(list).map_err(|e| e.to_string())
            }
            "save_host_bookmark" => {
                let bm: SavedHostBookmark = serde_json::from_value(
                    args.get("bookmark").cloned().unwrap_or(args),
                )
                .map_err(|e| format!("invalid bookmark: {e}"))?;
                let mut list = self
                    .bookmarks
                    .write()
                    .map_err(|_| "bookmarks lock poisoned".to_owned())?;
                if let Some(existing) = list.iter_mut().find(|x| x.host_id == bm.host_id) {
                    *existing = bm;
                } else {
                    list.push(bm);
                }
                if let Ok(m) = self.meta.read() {
                    save_bookmarks(&m.files_dir, &list);
                }
                serde_json::to_value(list.clone()).map_err(|e| e.to_string())
            }
            "remove_host_bookmark" => {
                let host_id = args
                    .get("hostId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut list = self
                    .bookmarks
                    .write()
                    .map_err(|_| "bookmarks lock poisoned".to_owned())?;
                list.retain(|x| x.host_id != host_id);
                if let Ok(m) = self.meta.read() {
                    save_bookmarks(&m.files_dir, &list);
                }
                serde_json::to_value(list.clone()).map_err(|e| e.to_string())
            }
            "connect_remote_host" => {
                let addr = args
                    .get("addr")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing addr".to_owned())?;
                let security_pin = args
                    .get("securityPin")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (tok, uid) = self
                    .account
                    .read()
                    .map(|a| (a.access_token.clone(), a.user_id.clone()))
                    .unwrap_or((None, None));
                let dev_name = self
                    .meta
                    .read()
                    .map(|m| m.device_name.clone())
                    .unwrap_or_else(|_| "HarmonyOS".to_owned());
                let cli = KrpRemoteClient::connect_with_account(
                    addr,
                    &dev_name,
                    &self.os_platform_tag(),
                    security_pin,
                    tok,
                    uid,
                )
                .await?;
                let view = to_connected_host_view(&cli);
                if let Ok(mut map) = self.clients.lock() {
                    map.insert(cli.host_id.clone(), cli);
                }
                serde_json::to_value(view).map_err(|e| e.to_string())
            }
            "smart_connect_mesh_node" | "smart_connect_cloud_node" => {
                let node: MeshNodeSummary = serde_json::from_value(
                    args.get("node").cloned().ok_or("missing node")?,
                )
                .map_err(|e| format!("invalid MeshNodeSummary: {e}"))?;
                let security_pin = args
                    .get("securityPin")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (tok, uid, cloud_url) = self
                    .account
                    .read()
                    .map(|a| {
                        (
                            a.access_token.clone(),
                            a.user_id.clone(),
                            a.cloud_url
                                .clone()
                                .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned()),
                        )
                    })
                    .unwrap_or((None, None, DEFAULT_OFFICIAL_CLOUD_URL.to_owned()));
                let dev_id = self
                    .device_id
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let dev_name = self
                    .meta
                    .read()
                    .map(|m| m.device_name.clone())
                    .unwrap_or_else(|_| "HarmonyOS".to_owned());
                let cloud = CloudClient::new(&cloud_url);
                let (cli, _path) = smart_connect_mesh_node(
                    Some(&cloud),
                    tok.as_deref(),
                    uid.as_deref(),
                    &dev_id,
                    &dev_name,
                    &self.os_platform_tag(),
                    &node,
                    security_pin,
                    None,
                    None,
                )
                .await?;
                let view = to_connected_host_view(&cli);
                if let Ok(mut map) = self.clients.lock() {
                    map.insert(cli.host_id.clone(), cli);
                }
                serde_json::to_value(view).map_err(|e| e.to_string())
            }
            "list_connected_hosts" => {
                let views: Vec<ConnectedHostView> = self
                    .clients
                    .lock()
                    .map(|m| m.values().map(to_connected_host_view).collect())
                    .unwrap_or_default();
                serde_json::to_value(views).map_err(|e| e.to_string())
            }
            "disconnect_remote_host" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                if let Ok(mut map) = self.clients.lock()
                    && let Some(cli) = map.remove(host_id) {
                        cli.disconnect();
                    }
                Ok(Value::Null)
            }
            "refresh_host_targets" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let cli = self.get_client(host_id)?;
                let targets = cli.refresh_targets().await?;
                serde_json::to_value(targets).map_err(|e| e.to_string())
            }
            "subscribe_remote_stream" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("");
                let max_fps = args.get("maxFps").and_then(Value::as_u64).unwrap_or(60) as u32;
                let cli = self.get_client(host_id)?;
                cli.subscribe_stream(target_id, max_fps).await?;
                Ok(Value::Null)
            }
            "unsubscribe_remote_stream" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                if let Ok(cli) = self.get_client(host_id) {
                    let _ = cli.unsubscribe_stream().await;
                }
                Ok(Value::Null)
            }
            "request_remote_keyframe" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let cli = self.get_client(host_id)?;
                cli.request_keyframe()?;
                Ok(Value::Null)
            }
            "send_remote_video_ack" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let seq = args.get("seq").and_then(Value::as_u64).unwrap_or(0) as u32;
                let cli = self.get_client(host_id)?;
                cli.send_video_ack(VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 0,
                    rx_kbps_div8: 0,
                    jitter_ms: 0,
                    flags: 0,
                })?;
                Ok(Value::Null)
            }
            "send_remote_multitouch" | "send_remote_touch_batch" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let normalized = args
                    .get("normalized")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let slots: Vec<TouchSlotCommand> = serde_json::from_value(
                    args.get("slots").cloned().unwrap_or_else(|| json!([])),
                )
                .map_err(|e| e.to_string())?;
                let cli = self.get_client(host_id)?;
                cli.send_multitouch(&slots, normalized)?;
                Ok(Value::Null)
            }
            "send_remote_nav" | "send_remote_nav_action" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let action = args
                    .get("nav")
                    .or_else(|| args.get("action"))
                    .and_then(Value::as_str)
                    .unwrap_or("back");
                let code = match action {
                    "home" => NavActionCode::Home,
                    "recents" => NavActionCode::Recents,
                    "vol_up" => NavActionCode::VolumeUp,
                    "vol_down" => NavActionCode::VolumeDown,
                    "rotate" => NavActionCode::RotateScreen,
                    "wake" => NavActionCode::WakeScreen,
                    "lock" => NavActionCode::LockScreen,
                    _ => NavActionCode::Back,
                };
                let cli = self.get_client(host_id)?;
                cli.send_nav_action(code)?;
                Ok(Value::Null)
            }
            "send_remote_hid_key" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let usage = args.get("usbHidUsage").and_then(Value::as_u64).unwrap_or(0) as u16;
                let pressed = args.get("pressed").and_then(Value::as_bool).unwrap_or(false);
                let modifiers = args.get("modifiers").and_then(Value::as_u64).unwrap_or(0) as u8;
                let cli = self.get_client(host_id)?;
                cli.send_hid_key_with_modifiers(usage, pressed, modifiers)?;
                Ok(Value::Null)
            }
            "send_remote_text" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                let cli = self.get_client(host_id)?;
                cli.send_text_commit(text)?;
                Ok(Value::Null)
            }
            "list_remote_apps" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("");
                let cli = self.get_client(host_id)?;
                let apps: Vec<RemoteAppEntry> = cli.list_apps(target_id).await?;
                serde_json::to_value(apps).map_err(|e| e.to_string())
            }
            "launch_remote_app" | "launch_remote_package" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("");
                let pkg = args.get("packageName").and_then(Value::as_str).unwrap_or("");
                let orientation = args
                    .get("orientation")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let cli = self.get_client(host_id)?;
                cli.ensure_app_ready(target_id, pkg, orientation).await?;
                Ok(Value::Null)
            }
            "stage_local_package_chunk" => {
                let upload_id = args
                    .get("uploadId")
                    .and_then(Value::as_str)
                    .ok_or("missing uploadId")?;
                let file_name = args
                    .get("fileName")
                    .and_then(Value::as_str)
                    .unwrap_or("package.apk");
                let reset = args.get("reset").and_then(Value::as_bool).unwrap_or(false);
                let chunk: Vec<u8> = serde_json::from_value(
                    args.get("chunk").cloned().unwrap_or_else(|| json!([])),
                )
                .map_err(|e| e.to_string())?;
                let safe_name = kuku_remote::shortcut::sanitize_filename(file_name);
                let stage_dir = self
                    .meta
                    .read()
                    .map(|m| m.files_dir.join("staged_apks"))
                    .unwrap_or_else(|_| std::env::temp_dir().join("staged_apks"));
                let _ = fs::create_dir_all(&stage_dir);
                let path = stage_dir.join(format!("{upload_id}-{safe_name}"));
                if reset {
                    fs::write(&path, &chunk).map_err(|e| e.to_string())?;
                } else {
                    use std::io::Write;
                    let mut f = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .map_err(|e| e.to_string())?;
                    f.write_all(&chunk).map_err(|e| e.to_string())?;
                }
                if let Ok(mut map) = self.staged_uploads.lock() {
                    map.insert(upload_id.to_owned(), path.clone());
                }
                Ok(json!(path.to_string_lossy().into_owned()))
            }
            "inspect_local_package" => {
                let path_str = args
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or("missing package path")?;
                let path = Path::new(path_str);
                let info = kuku_apk::inspect_package_file(path).map_err(|e| e.to_string())?;
                let icon_data_url = match (&info.icon_bytes, &info.icon_mime) {
                    (Some(bytes), Some(mime)) if !bytes.is_empty() => {
                        Some(format!("data:{mime};base64,{}", base64_std_encode(bytes)))
                    }
                    _ => None,
                };
                let preview = LocalPackagePreview {
                    path: path_str.to_owned(),
                    file_name: info.file_name,
                    size_bytes: info.size_bytes,
                    sha256: info.sha256,
                    is_split_bundle: info.is_split_bundle,
                    split_count: info.split_count,
                    package_name: info.package_name,
                    app_label: info.app_label,
                    version_name: info.version_name,
                    native_abis: info.native_abis,
                    arm64_compatible: info.arm64_compatible,
                    is_game: info.is_game,
                    recommended_orientation: info.recommended_orientation,
                    icon_data_url,
                };
                serde_json::to_value(preview).map_err(|e| e.to_string())
            }
            "install_local_package_to_remote" | "upload_and_install_package" => {
                let host_id = args.get("hostId").and_then(Value::as_str).unwrap_or("");
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("");
                let pkg_path = args.get("packagePath").and_then(Value::as_str).unwrap_or("");
                let auto_launch = args
                    .get("autoLaunch")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let cli = self.get_client(host_id)?;
                let (pkg_opt, detail, dedup) = cli
                    .upload_and_install_package(Path::new(pkg_path), target_id, auto_launch)
                    .await?;
                Ok(json!({
                    "package_name": pkg_opt,
                    "detail": detail,
                    "instant_dedup_hit": dedup,
                }))
            }
            "create_remote_app_shortcut" => {
                let req: RemoteShortcutRequest = serde_json::from_value(
                    args.get("request")
                        .or_else(|| args.get("req"))
                        .cloned()
                        .unwrap_or(args),
                )
                .map_err(|e| format!("invalid shortcut request: {e}"))?;
                let want = kuku_remote::shortcut::build_harmonyos_want_json(&req);
                let scheme_url = req.launch_uri.to_scheme_url();
                let aumid = format!(
                    "com.kukuvm.remote.hm.{}.{}.{}",
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.host),
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.target),
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.package_name),
                );
                let artifact = json!({
                    "platform": "harmonyos",
                    "path": want.to_string(),
                    "launch_url": scheme_url,
                    "app_user_model_id": aumid,
                    "app_name": req.app_name,
                });
                let dir = self.current_files_dir();
                let _ = fs::create_dir_all(&dir);
                let sc_path = dir.join("saved_shortcuts.json");
                let mut saved: Vec<Value> = fs::read_to_string(&sc_path)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                saved.retain(|v| {
                    v.get("app_user_model_id").and_then(Value::as_str) != Some(aumid.as_str())
                });
                saved.push(artifact.clone());
                if let Ok(raw) = serde_json::to_string_pretty(&saved) {
                    let _ = fs::write(&sc_path, raw);
                }
                Ok(artifact)
            }
            "register_desktop_app_shortcut" => {
                let req: RemoteShortcutRequest = serde_json::from_value(
                    args.get("req")
                        .or_else(|| args.get("request"))
                        .cloned()
                        .unwrap_or(args),
                )
                .map_err(|e| format!("invalid shortcut request: {e}"))?;
                let want = kuku_remote::shortcut::build_harmonyos_want_json(&req);
                let scheme_url = req.launch_uri.to_scheme_url();
                let aumid = format!(
                    "com.kukuvm.remote.hm.{}.{}.{}",
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.host),
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.target),
                    kuku_remote::shortcut::sanitize_id_slug(&req.launch_uri.package_name),
                );
                let artifact = json!({
                    "platform": "harmonyos",
                    "path": want.to_string(),
                    "launch_url": scheme_url,
                    "app_user_model_id": aumid,
                });
                Ok(json!([artifact, want.to_string()]))
            }
            "parse_launch_deep_link" => {
                let raw = args.get("url").and_then(Value::as_str).unwrap_or("");
                let parsed = RemoteAppLaunchUri::parse(raw);
                serde_json::to_value(parsed).map_err(|e| e.to_string())
            }
            "list_builtin_keymap_presets" | "list_builtin_keymaps" => {
                let items: Vec<Value> = BUILTIN_PROFILES
                    .iter()
                    .map(|p| {
                        json!({
                            "id": p.id,
                            "name": p.display_name,
                            "binding_count": 0,
                        })
                    })
                    .collect();
                Ok(Value::Array(items))
            }
            "get_agent_host_status" => {
                let is_2in1 = self.os_platform_tag() == "harmonyos_2in1";
                let dev_id = self
                    .device_id
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let dev_name = self
                    .meta
                    .read()
                    .map(|m| m.device_name.clone())
                    .unwrap_or_else(|_| "HarmonyOS".to_owned());
                Ok(json!({
                    "supported": is_2in1,
                    "host_id": dev_id,
                    "host_name": dev_name,
                    "listening": false,
                    "shield_paused": true,
                    "krp_port": 0,
                    "bound_account_user_id": null,
                    "blackout_enabled": false,
                    "emergency_revoked_count": 0,
                    "input_events_received": 0,
                    "launched_packages": [],
                }))
            }
            "get_desktop_permissions" => Ok(json!({
                "is_desktop": self.os_platform_tag() == "harmonyos_2in1",
                "os": self.os_platform_tag(),
                "screen_capture_granted": false,
                "input_control_granted": false,
                "firewall_configured": true,
                "is_elevated": false,
            })),
            "fetch_app_changelogs" => {
                let items = CloudClient::new(&self.active_cloud_url())
                    .fetch_public_changelogs("kuku-remote")
                    .await?;
                serde_json::to_value(items).map_err(|e| e.to_string())
            }
            "fetch_official_announcements" | "fetch_public_announcements" => {
                let items = CloudClient::new(&self.active_cloud_url())
                    .fetch_public_announcements("kuku-remote")
                    .await?;
                serde_json::to_value(items).map_err(|e| e.to_string())
            }
            "submit_app_feedback" => {
                let payload: kuku_proto::CloudFeedbackSubmitRequest = serde_json::from_value(
                    args.get("payload").cloned().unwrap_or(args),
                )
                .map_err(|e| format!("invalid feedback payload: {e}"))?;
                let tok = self.account.read().ok().and_then(|a| a.access_token.clone());
                let res = CloudClient::new(&self.active_cloud_url())
                    .submit_feedback(tok.as_deref(), &payload)
                    .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "lookup_app_feedback_tickets" => {
                let tickets: Vec<kuku_proto::CloudFeedbackLookupTicket> = serde_json::from_value(
                    args.get("tickets").cloned().unwrap_or_else(|| json!([])),
                )
                .map_err(|e| format!("invalid feedback tickets: {e}"))?;
                let res = CloudClient::new(&self.active_cloud_url())
                    .lookup_feedback_tickets(tickets)
                    .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "list_official_relay_nodes" => {
                let tok_opt = self.account.read().ok().and_then(|a| a.access_token.clone());
                let Some(tok) = tok_opt else {
                    return Ok(json!([]));
                };
                let url = self.active_cloud_url();
                let (_, verified) = CloudClient::new(&url)
                    .list_official_relay_nodes(&tok)
                    .await?;
                serde_json::to_value(verified).map_err(|e| e.to_string())
            }
            "list_self_hosted_relays" => {
                let list = kuku_remote::load_self_hosted_relays(&self.current_files_dir());
                serde_json::to_value(list).map_err(|e| e.to_string())
            }
            "add_self_hosted_relay" => {
                let name = args.get("name").and_then(Value::as_str).unwrap_or("");
                let ws_url = args.get("wsUrl").and_then(Value::as_str).unwrap_or("");
                let access_token = args.get("accessToken").and_then(Value::as_str);
                let server_pubkey_hex = args.get("serverPubkeyHex").and_then(Value::as_str);
                let clean_ws = kuku_proto::normalize_private_node_ws_url(ws_url)?;
                let clean_key = kuku_proto::validate_self_hosted_access_key(access_token)?;
                let clean_pk = server_pubkey_hex
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                if let Some(ref pk) = clean_pk
                    && (pk.len() != 64 || !pk.chars().all(|c| c.is_ascii_hexdigit())) {
                        return Err(
                            "server_pubkey_hex must be 64 hex chars (Ed25519 public key)".into(),
                        );
                    }
                let label = if name.trim().is_empty() {
                    clean_ws.clone()
                } else {
                    name.trim().to_owned()
                };
                let dir = self.current_files_dir();
                let mut list = kuku_remote::load_self_hosted_relays(&dir);
                list.push(kuku_proto::SelfHostedRelayNode {
                    id: format!("sh-{}", uuid::Uuid::new_v4().simple()),
                    name: label,
                    ws_url: clean_ws,
                    access_token: Some(clean_key),
                    server_pubkey_hex: clean_pk,
                });
                kuku_remote::save_self_hosted_relays(&dir, &list)?;
                serde_json::to_value(list).map_err(|e| e.to_string())
            }
            "remove_self_hosted_relay" => {
                let id = args.get("id").and_then(Value::as_str).unwrap_or("");
                let dir = self.current_files_dir();
                let mut list = kuku_remote::load_self_hosted_relays(&dir);
                list.retain(|n| n.id != id);
                kuku_remote::save_self_hosted_relays(&dir, &list)?;
                serde_json::to_value(list).map_err(|e| e.to_string())
            }
            "get_pending_crash_report" => {
                let rep = kuku_proto::load_pending_crash_report(None, &self.current_files_dir());
                serde_json::to_value(rep).map_err(|e| e.to_string())
            }
            "submit_anonymous_crash_report" => {
                let report_id = args.get("reportId").and_then(Value::as_str).unwrap_or("");
                let consented_fields: Vec<String> = serde_json::from_value(
                    args.get("consentedFields")
                        .cloned()
                        .unwrap_or_else(|| json!([])),
                )
                .unwrap_or_default();
                let user_note = args
                    .get("userNote")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let dir = self.current_files_dir();
                let pending = kuku_proto::load_pending_crash_report(None, &dir)
                    .filter(|r| r.report_id == report_id || report_id.is_empty())
                    .ok_or_else(|| "ERR_CRASH_REPORT_NOT_FOUND".to_owned())?;
                let req = kuku_proto::AnonymousCrashReportRequest {
                    product: pending.product.clone(),
                    app_version: pending.app_version.clone(),
                    crash_kind: pending.crash_kind.clone(),
                    signal_or_code: pending.signal_or_code.clone(),
                    error_summary: pending.error_summary.clone(),
                    location: pending.location.clone(),
                    backtrace: pending.backtrace_scrubbed.clone(),
                    uptime_secs: pending.uptime_secs,
                    occurred_at_ms: pending.occurred_at_ms,
                    consented_fields,
                    environment: Some(pending.env_preview.clone()),
                    breadcrumbs: pending.breadcrumbs_scrubbed.clone(),
                    user_note,
                };
                let res = CloudClient::new(kuku_proto::DEFAULT_CRASH_REPORT_API_ORIGIN)
                    .submit_anonymous_crash_report(req)
                    .await?;
                let p_override = pending.pending_file_path.as_deref().map(PathBuf::from);
                kuku_proto::remove_pending_crash_report(
                    &pending.report_id,
                    &dir,
                    p_override.as_deref(),
                );
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "dismiss_pending_crash_report" => {
                let report_id = args.get("reportId").and_then(Value::as_str).unwrap_or("");
                let dir = self.current_files_dir();
                let pending_path = kuku_proto::load_pending_crash_report(None, &dir)
                    .and_then(|r| r.pending_file_path.map(PathBuf::from));
                kuku_proto::remove_pending_crash_report(report_id, &dir, pending_path.as_deref());
                Ok(Value::Null)
            }
            "record_frontend_fatal_error" => {
                let error_summary = args
                    .get("errorSummary")
                    .and_then(Value::as_str)
                    .unwrap_or("unhandled_frontend_error");
                let backtrace = args.get("backtrace").and_then(Value::as_str);
                let rep = kuku_proto::record_component_crash(
                    &self.current_files_dir(),
                    "kuku-remote",
                    &kuku_proto::app_display_version(),
                    "webview_fatal",
                    Some("unhandled_frontend_error"),
                    error_summary,
                    backtrace,
                );
                serde_json::to_value(rep).map_err(|e| e.to_string())
            }
            "get_ui_preferences" => {
                let prefs = load_ui_preferences(&self.current_files_dir());
                serde_json::to_value(prefs).map_err(|e| e.to_string())
            }
            "sync_ui_preferences" => {
                let language = args.get("language").and_then(Value::as_str);
                let theme = args.get("theme").and_then(Value::as_str);
                let saved = save_ui_preferences(&self.current_files_dir(), language, theme);
                serde_json::to_value(saved).map_err(|e| e.to_string())
            }
            "get_dynamic_network_profile" => {
                serde_json::to_value(kuku_remote::active_network_profile())
                    .map_err(|e| e.to_string())
            }
            "sync_dynamic_network_profile" => {
                let _ = kuku_remote::refresh_network_profile_from_cloud(&self.active_cloud_url())
                    .await;
                serde_json::to_value(kuku_remote::active_network_profile())
                    .map_err(|e| e.to_string())
            }
            "get_private_cloud_config" => {
                let dir = self.current_files_dir();
                if let Some(cfg) = kuku_remote::load_standby_self_hosted(&dir) {
                    Ok(json!({
                        "configured": true,
                        "node_addr": cfg.ws_url,
                        "connected": true,
                        "last_error": null,
                    }))
                } else {
                    Ok(json!({
                        "configured": false,
                        "node_addr": null,
                        "connected": false,
                        "last_error": null,
                    }))
                }
            }
            "set_private_cloud_config" => {
                let ws_url = args
                    .get("wsUrl")
                    .or_else(|| args.get("nodeAddr"))
                    .and_then(Value::as_str)
                    .ok_or("missing wsUrl")?;
                let clean_ws = kuku_proto::normalize_private_node_ws_url(ws_url)?;
                let access_token = args
                    .get("accessToken")
                    .or_else(|| args.get("token"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let room_id = args
                    .get("roomId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("default")
                    .to_owned();
                let cfg = kuku_remote::StandbySelfHostedConfig {
                    ws_url: clean_ws.clone(),
                    room_id,
                    access_token,
                };
                kuku_remote::save_standby_self_hosted(&self.current_files_dir(), &cfg)?;
                Ok(json!({
                    "configured": true,
                    "node_addr": clean_ws,
                    "connected": true,
                    "last_error": null,
                }))
            }
            "clear_private_cloud_config" => {
                kuku_remote::clear_standby_self_hosted(&self.current_files_dir());
                Ok(json!({
                    "configured": false,
                    "node_addr": null,
                    "connected": false,
                    "last_error": null,
                }))
            }
            "list_private_cloud_peers" => {
                let dir = self.current_files_dir();
                if let Some(cfg) = kuku_remote::load_standby_self_hosted(&dir) {
                    let peers = kuku_remote::list_private_node_peers(
                        &cfg.ws_url,
                        cfg.access_token.as_deref(),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        kuku_remote::cached_private_node_peers(
                            &cfg.ws_url,
                            cfg.access_token.as_deref(),
                        )
                        .unwrap_or_default()
                    });
                    serde_json::to_value(peers).map_err(|e| e.to_string())
                } else {
                    Ok(json!([]))
                }
            }
            "send_remote_mouse" | "send_remote_pointer" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let relative = args.get("relative").and_then(Value::as_bool).unwrap_or(false);
                let buttons = args.get("buttons").and_then(Value::as_u64).unwrap_or(0) as u8;
                let x = args.get("x").or_else(|| args.get("xOrDx")).and_then(Value::as_i64).unwrap_or(0) as i32;
                let y = args.get("y").or_else(|| args.get("yOrDy")).and_then(Value::as_i64).unwrap_or(0) as i32;
                self.get_client(host_id)?.send_pointer_mouse(relative, buttons, x, y)?;
                Ok(Value::Null)
            }
            "send_remote_wheel" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let line_units = args.get("lineUnits").and_then(Value::as_bool).unwrap_or(true);
                let dx = args.get("dx").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let dy = args.get("dy").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                self.get_client(host_id)?.send_wheel_scroll(line_units, dx, dy)?;
                Ok(Value::Null)
            }
            "send_remote_key_combo" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let combo = args.get("combo").and_then(Value::as_str).ok_or("missing combo")?;
                let detail = self.get_client(host_id)?.send_key_combo(target_id, combo).await?;
                Ok(json!(detail))
            }
            "list_remote_display_modes" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let modes = self.get_client(host_id)?.list_display_modes(target_id).await?;
                serde_json::to_value(modes).map_err(|e| e.to_string())
            }
            "set_remote_display_resolution" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let width = args.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
                let height = args.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
                let detail = self.get_client(host_id)?.set_display_resolution(target_id, width, height).await?;
                Ok(json!(detail))
            }
            "create_remote_virtual_display" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let width = args.get("width").and_then(Value::as_u64).unwrap_or(1920) as u32;
                let height = args.get("height").and_then(Value::as_u64).unwrap_or(1080) as u32;
                let refresh_rate = args.get("refreshRate").and_then(Value::as_u64).unwrap_or(60) as u32;
                let hi_dpi = args.get("hiDpi").and_then(Value::as_bool).unwrap_or(false);
                let name = args.get("name").and_then(Value::as_str).map(str::to_owned);
                let targets = self
                    .get_client(host_id)?
                    .create_virtual_display(width, height, refresh_rate, hi_dpi, name)
                    .await?;
                serde_json::to_value(targets).map_err(|e| e.to_string())
            }
            "remove_remote_virtual_display" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).ok_or("missing targetId")?;
                let targets = self.get_client(host_id)?.remove_virtual_display(target_id).await?;
                serde_json::to_value(targets).map_err(|e| e.to_string())
            }
            "set_remote_stream_quality" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let preset: kuku_proto::StreamQualityPreset = args
                    .get("preset")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or(kuku_proto::StreamQualityPreset::Balanced);
                let max_fps = args.get("maxFps").and_then(Value::as_u64).map(|v| v as u32);
                let max_height_px = args.get("maxHeightPx").and_then(Value::as_u64).map(|v| v as u32);
                let bitrate_kbps = args.get("bitrateKbps").and_then(Value::as_u64).map(|v| v as u32);
                self.get_client(host_id)?
                    .set_stream_quality(target_id, preset, max_fps, max_height_px, bitrate_kbps)
                    .await?;
                Ok(Value::Null)
            }
            "get_remote_clipboard" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let text = self.get_client(host_id)?.get_clipboard(target_id).await?;
                Ok(json!(text))
            }
            "set_remote_clipboard" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                self.get_client(host_id)?.set_clipboard(target_id, text).await?;
                Ok(Value::Null)
            }
            "check_remote_terminal_env" | "check_remote_terminal_environment" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let msg = self.get_client(host_id)?.check_terminal_environment(target_id).await?;
                serde_json::to_value(msg).map_err(|e| e.to_string())
            }
            "verify_remote_terminal_access" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let credential = args
                    .get("credential")
                    .or_else(|| args.get("password"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let use_security_pin = args.get("useSecurityPin").and_then(Value::as_bool).unwrap_or(false);
                let msg = self
                    .get_client(host_id)?
                    .verify_terminal_access(target_id, credential, use_security_pin)
                    .await?;
                serde_json::to_value(msg).map_err(|e| e.to_string())
            }
            "open_remote_terminal_co_view" | "open_remote_local_terminal_co_view" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let term_id = args.get("termId").and_then(Value::as_str).ok_or("missing termId")?;
                let detail = self
                    .get_client(host_id)?
                    .open_local_terminal_co_view(target_id, term_id)
                    .await?;
                Ok(json!(detail))
            }
            "list_remote_terminals" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let list = self.get_client(host_id)?.list_terminals(target_id).await?;
                serde_json::to_value(list).map_err(|e| e.to_string())
            }
            "open_remote_terminal" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let custom_title = args.get("customTitle").and_then(Value::as_str).map(str::to_owned);
                let shell = args.get("shell").and_then(Value::as_str).map(str::to_owned);
                let cols = args.get("cols").and_then(Value::as_u64).unwrap_or(100) as u16;
                let rows = args.get("rows").and_then(Value::as_u64).unwrap_or(30) as u16;
                let cwd = args.get("cwd").and_then(Value::as_str).map(str::to_owned);
                let persistent = args.get("persistent").and_then(Value::as_bool).unwrap_or(true);
                let (summary, term_num, hydrate_mode, payload) = self
                    .get_client(host_id)?
                    .open_terminal(target_id, custom_title, shell, cols, rows, cwd, persistent, false)
                    .await?;
                Ok(json!({
                    "summary": summary,
                    "term_num": term_num,
                    "hydrate_mode": hydrate_mode,
                    "payload_base64": kuku_remote::base64_encode(&payload),
                }))
            }
            "poll_remote_terminal_output" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let term_num = args.get("termNum").and_then(Value::as_u64).ok_or("missing termNum")? as u16;
                let (bytes, latest_offset, exit_info) = self.get_client(host_id)?.drain_terminal_output(term_num);
                Ok(json!({
                    "data_base64": kuku_remote::base64_encode(&bytes),
                    "latest_offset": latest_offset,
                    "exit_code": exit_info.as_ref().and_then(|(c, _)| *c),
                    "exit_reason": exit_info.map(|(_, r)| r),
                }))
            }
            "write_remote_terminal" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let term_num = args.get("termNum").and_then(Value::as_u64).ok_or("missing termNum")? as u16;
                let raw_bytes = if let Some(b64) = args.get("dataBase64").and_then(Value::as_str) {
                    kuku_remote::base64_decode(b64).unwrap_or_default()
                } else {
                    args.get("text").and_then(Value::as_str).unwrap_or("").as_bytes().to_vec()
                };
                self.get_client(host_id)?.send_terminal_input(term_num, &raw_bytes)?;
                Ok(Value::Null)
            }
            "resize_remote_terminal" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let term_num = args.get("termNum").and_then(Value::as_u64).ok_or("missing termNum")? as u16;
                let cols = args.get("cols").and_then(Value::as_u64).unwrap_or(100) as u16;
                let rows = args.get("rows").and_then(Value::as_u64).unwrap_or(30) as u16;
                self.get_client(host_id)?.send_terminal_resize(term_num, cols, rows, 0, 0)?;
                Ok(Value::Null)
            }
            "signal_remote_terminal" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let term_num = args.get("termNum").and_then(Value::as_u64).ok_or("missing termNum")? as u16;
                let sig_str = args.get("signal").and_then(Value::as_str).unwrap_or("sigint").to_ascii_lowercase();
                let sig = match sig_str.as_str() {
                    "sigterm" | "term" => kuku_proto::TermSignalCode::SigTerm,
                    "sigkill" | "kill" => kuku_proto::TermSignalCode::SigKill,
                    "sighup" | "hup" => kuku_proto::TermSignalCode::SigHup,
                    _ => kuku_proto::TermSignalCode::SigInt,
                };
                self.get_client(host_id)?.send_terminal_signal(term_num, sig)?;
                Ok(Value::Null)
            }
            "close_remote_terminal" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let term_id = args.get("termId").and_then(Value::as_str).ok_or("missing termId")?;
                let force = args.get("force").and_then(Value::as_bool).unwrap_or(true);
                let remaining = self.get_client(host_id)?.close_terminal(target_id, term_id, force).await?;
                serde_json::to_value(remaining).map_err(|e| e.to_string())
            }
            "exec_remote_command" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let command = args.get("command").and_then(Value::as_str).ok_or("missing command")?;
                let shell = args.get("shell").and_then(Value::as_str).map(str::to_owned);
                let cwd = args.get("cwd").and_then(Value::as_str).map(str::to_owned);
                let timeout_ms = args.get("timeoutMs").and_then(Value::as_u64);
                let max_output_bytes = args.get("maxOutputBytes").and_then(Value::as_u64).map(|v| v as u32);
                let out = self
                    .get_client(host_id)?
                    .exec_command(target_id, command, shell, cwd, HashMap::new(), timeout_ms, max_output_bytes, false)
                    .await?;
                serde_json::to_value(out).map_err(|e| e.to_string())
            }
            "list_remote_files" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let path = args.get("path").and_then(Value::as_str).map(str::to_owned);
                let listing = self.get_client(host_id)?.list_files(target_id, path.as_deref()).await?;
                serde_json::to_value(listing).map_err(|e| e.to_string())
            }
            "download_remote_file" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let remote_path = args.get("remotePath").and_then(Value::as_str).ok_or("missing remotePath")?;
                let local_dir = args
                    .get("localDir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.current_files_dir().join("downloads"));
                let _ = fs::create_dir_all(&local_dir);
                let (saved_path, bytes) = self
                    .get_client(host_id)?
                    .download_remote_file_to_dir(target_id, remote_path, &local_dir)
                    .await?;
                Ok(json!({ "saved_path": saved_path, "bytes": bytes }))
            }
            "upload_remote_file" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let file_path = args
                    .get("filePath")
                    .or_else(|| args.get("localPath"))
                    .and_then(Value::as_str)
                    .ok_or("missing filePath")?;
                let dest_dir = args.get("destDir").and_then(Value::as_str).map(str::to_owned);
                let (detail, dedup) = self
                    .get_client(host_id)?
                    .upload_and_push_file_to(Path::new(file_path), target_id, dest_dir.as_deref())
                    .await?;
                Ok(json!({ "detail": detail, "instant_dedup_hit": dedup }))
            }
            "install_apk_to_remote" => {
                let host_id = args.get("hostId").and_then(Value::as_str).ok_or("missing hostId")?;
                let target_id = args.get("targetId").and_then(Value::as_str).unwrap_or("display-0");
                let pkg_path = args
                    .get("packagePath")
                    .or_else(|| args.get("filePath"))
                    .and_then(Value::as_str)
                    .ok_or("missing packagePath")?;
                let auto_launch = args.get("autoLaunch").and_then(Value::as_bool).unwrap_or(false);
                let (pkg_opt, detail, dedup) = self
                    .get_client(host_id)?
                    .upload_and_install_package(Path::new(pkg_path), target_id, auto_launch)
                    .await?;
                Ok(json!({
                    "package_name": pkg_opt,
                    "detail": detail,
                    "instant_dedup_hit": dedup,
                }))
            }
            "create_qr_login_challenge" => {
                let meta = self.meta.read().map(|g| g.clone()).unwrap_or_default();
                let device_id = self.device_id.read().map(|g| g.clone()).unwrap_or_default();
                let public_key_hex = self
                    .device_pubkey_hex
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let req = kuku_proto::CloudQrCreateRequest {
                    device_id,
                    device_name: meta.device_name,
                    os_platform: self.os_platform_tag(),
                    node_kind: self.node_kind(),
                    apk_flavor: None,
                    public_key_hex,
                };
                let created = CloudClient::new(&self.active_cloud_url()).qr_create(&req).await?;
                serde_json::to_value(created).map_err(|e| e.to_string())
            }
            "poll_qr_login_challenge" => {
                let qr_id = args.get("qrId").and_then(Value::as_str).ok_or("missing qrId")?;
                let secret = args.get("secret").and_then(Value::as_str).ok_or("missing secret")?;
                let st = CloudClient::new(&self.active_cloud_url()).qr_status(qr_id, secret).await?;
                serde_json::to_value(st).map_err(|e| e.to_string())
            }
            "confirm_qr_login_challenge" => {
                let qr_id = args.get("qrId").and_then(Value::as_str).ok_or("missing qrId")?;
                let tok = self
                    .account
                    .read()
                    .ok()
                    .and_then(|a| a.access_token.clone())
                    .ok_or("not signed in")?;
                let trust_mode = match args.get("trustMode").and_then(Value::as_str) {
                    Some("temporary") => kuku_proto::DeviceTrustMode::Temporary,
                    _ => kuku_proto::DeviceTrustMode::Trusted,
                };
                let idle_timeout_mins = args
                    .get("idleTimeoutMins")
                    .and_then(Value::as_u64)
                    .unwrap_or(30) as u32;
                let req = kuku_proto::CloudQrConfirmRequest {
                    trust_mode,
                    idle_timeout_mins,
                };
                CloudClient::new(&self.active_cloud_url())
                    .qr_confirm(&tok, qr_id, &req)
                    .await?;
                Ok(json!({ "ok": true }))
            }
            "request_password_reset_code" => {
                let email = args.get("email").and_then(Value::as_str).ok_or("missing email")?;
                let locale = args.get("locale").and_then(Value::as_str).unwrap_or("zh-CN");
                let res = CloudClient::new(&self.active_cloud_url())
                    .request_password_reset(email, locale)
                    .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "confirm_password_reset" => {
                let email = args.get("email").and_then(Value::as_str).ok_or("missing email")?;
                let code = args.get("code").and_then(Value::as_str).ok_or("missing code")?;
                let new_password = args.get("newPassword").and_then(Value::as_str).ok_or("missing newPassword")?;
                CloudClient::new(&self.active_cloud_url())
                    .confirm_password_reset(email, code, new_password)
                    .await?;
                Ok(json!({ "ok": true }))
            }
            "change_cloud_password" => {
                let current_password = args.get("currentPassword").and_then(Value::as_str).ok_or("missing currentPassword")?;
                let new_password = args.get("newPassword").and_then(Value::as_str).ok_or("missing newPassword")?;
                let tok = self
                    .account
                    .read()
                    .ok()
                    .and_then(|a| a.access_token.clone())
                    .ok_or("not signed in")?;
                CloudClient::new(&self.active_cloud_url())
                    .change_password(&tok, current_password, new_password)
                    .await?;
                Ok(json!({ "ok": true }))
            }
            "check_app_update" => {
                let ver = kuku_proto::app_display_version();
                let platform = self.os_platform_tag();
                let res = CloudClient::new(&self.active_cloud_url())
                    .check_smart_app_update("kuku-remote", &platform, &ver, &ver, 1, false)
                    .await?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            }
            "get_mcp_gateway_status" => Ok(json!({
                "enabled": false,
                "socket_path": "",
                "connected_clients": 0,
            })),
            "take_pending_launch_uri" => Ok(Value::Null),
            "take_pending_package_paths" | "get_mcp_control_states" => Ok(json!([])),
            "check_mobile_biometric" => Ok(json!(false)),
            "set_mobile_system_bar_theme" => Ok(Value::Null),
            other => Err(format!("OHOS_CMD_UNIMPLEMENTED: {other}")),
        }
    }

    fn get_client(&self, host_id: &str) -> Result<Arc<KrpRemoteClient>, String> {
        let guard = self
            .clients
            .lock()
            .map_err(|_| "clients lock poisoned".to_owned())?;
        guard
            .get(host_id)
            .cloned()
            .ok_or_else(|| format!("host '{host_id}' is not connected"))
    }
}

// ============================================================================
// Raw OpenHarmony Node-API (`libace_napi.z.so`) Async Bridge (`target_env = "ohos"`)
// ============================================================================

#[cfg(target_env = "ohos")]
mod ohos_napi {
    use super::*;
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;

    type NapiEnv = *mut c_void;
    type NapiValue = *mut c_void;
    type NapiCallbackInfo = *mut c_void;
    type NapiDeferred = *mut c_void;
    type NapiThreadsafeFunction = *mut c_void;
    type NapiCallback = unsafe extern "C" fn(NapiEnv, NapiCallbackInfo) -> NapiValue;

    const NAPI_OK: c_int = 0;
    const NAPI_AUTO_LENGTH: usize = usize::MAX;
    const NAPI_DEFAULT: u32 = 0;
    const NAPI_TSFN_NONBLOCKING: c_int = 0;
    const NAPI_TSFN_RELEASE: c_int = 0;

    #[repr(C)]
    struct NapiPropertyDescriptor {
        utf8name: *const c_char,
        name: NapiValue,
        method: Option<NapiCallback>,
        getter: Option<NapiCallback>,
        setter: Option<NapiCallback>,
        value: NapiValue,
        attributes: u32,
        data: *mut c_void,
    }

    #[repr(C)]
    struct NapiModule {
        nm_version: c_int,
        nm_flags: u32,
        nm_filename: *const c_char,
        nm_register_func: unsafe extern "C" fn(NapiEnv, NapiValue) -> NapiValue,
        nm_modname: *const c_char,
        nm_priv: *mut c_void,
        reserved: [*mut c_void; 4],
    }

    unsafe impl Sync for NapiModule {}

    #[link(name = "ace_napi.z")]
    unsafe extern "C" {
        fn napi_module_register(mod_ptr: *mut NapiModule);
        fn napi_define_properties(
            env: NapiEnv,
            object: NapiValue,
            property_count: usize,
            properties: *const NapiPropertyDescriptor,
        ) -> c_int;
        fn napi_get_cb_info(
            env: NapiEnv,
            cbinfo: NapiCallbackInfo,
            argc: *mut usize,
            argv: *mut NapiValue,
            this_arg: *mut NapiValue,
            data: *mut *mut c_void,
        ) -> c_int;
        fn napi_get_value_string_utf8(
            env: NapiEnv,
            value: NapiValue,
            buf: *mut c_char,
            bufsize: usize,
            result: *mut usize,
        ) -> c_int;
        fn napi_create_string_utf8(
            env: NapiEnv,
            str_ptr: *const c_char,
            length: usize,
            result: *mut NapiValue,
        ) -> c_int;
        fn napi_create_error(
            env: NapiEnv,
            code: NapiValue,
            msg: NapiValue,
            result: *mut NapiValue,
        ) -> c_int;
        fn napi_create_promise(
            env: NapiEnv,
            deferred: *mut NapiDeferred,
            promise: *mut NapiValue,
        ) -> c_int;
        fn napi_resolve_deferred(
            env: NapiEnv,
            deferred: NapiDeferred,
            resolution: NapiValue,
        ) -> c_int;
        fn napi_reject_deferred(
            env: NapiEnv,
            deferred: NapiDeferred,
            rejection: NapiValue,
        ) -> c_int;
        fn napi_create_threadsafe_function(
            env: NapiEnv,
            func: NapiValue,
            async_resource: NapiValue,
            async_resource_name: NapiValue,
            max_queue_size: usize,
            initial_thread_count: usize,
            thread_finalize_data: *mut c_void,
            thread_finalize_cb: Option<unsafe extern "C" fn(NapiEnv, *mut c_void, *mut c_void)>,
            context: *mut c_void,
            call_js_cb: unsafe extern "C" fn(NapiEnv, NapiValue, *mut c_void, *mut c_void),
            result: *mut NapiThreadsafeFunction,
        ) -> c_int;
        fn napi_call_threadsafe_function(
            func: NapiThreadsafeFunction,
            data: *mut c_void,
            is_blocking: c_int,
        ) -> c_int;
        fn napi_release_threadsafe_function(func: NapiThreadsafeFunction, mode: c_int) -> c_int;
    }

    struct AsyncCompletion {
        deferred: NapiDeferred,
        outcome: Result<String, String>,
    }

    unsafe fn read_utf8_arg(env: NapiEnv, val: NapiValue) -> String {
        let mut len = 0usize;
        if unsafe { napi_get_value_string_utf8(env, val, ptr::null_mut(), 0, &mut len) } != NAPI_OK
        {
            return String::new();
        }
        let mut buf = vec![0u8; len + 1];
        let mut written = 0usize;
        if unsafe {
            napi_get_value_string_utf8(
                env,
                val,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                &mut written,
            )
        } != NAPI_OK
        {
            return String::new();
        }
        buf.truncate(written);
        String::from_utf8_lossy(&buf).into_owned()
    }

    unsafe extern "C" fn complete_promise_on_js_thread(
        env: NapiEnv,
        _js_cb: NapiValue,
        _context: *mut c_void,
        data: *mut c_void,
    ) {
        if data.is_null() || env.is_null() {
            return;
        }
        let boxed = unsafe { Box::from_raw(data as *mut AsyncCompletion) };
        match boxed.outcome {
            Ok(json_str) => {
                let mut js_str: NapiValue = ptr::null_mut();
                let _ = unsafe {
                    napi_create_string_utf8(
                        env,
                        json_str.as_ptr() as *const c_char,
                        json_str.len(),
                        &mut js_str,
                    )
                };
                let _ = unsafe { napi_resolve_deferred(env, boxed.deferred, js_str) };
            }
            Err(err_msg) => {
                let mut msg_val: NapiValue = ptr::null_mut();
                let _ = unsafe {
                    napi_create_string_utf8(
                        env,
                        err_msg.as_ptr() as *const c_char,
                        err_msg.len(),
                        &mut msg_val,
                    )
                };
                let mut err_obj: NapiValue = ptr::null_mut();
                if unsafe { napi_create_error(env, ptr::null_mut(), msg_val, &mut err_obj) }
                    == NAPI_OK
                {
                    let _ = unsafe { napi_reject_deferred(env, boxed.deferred, err_obj) };
                } else {
                    let _ = unsafe { napi_reject_deferred(env, boxed.deferred, msg_val) };
                }
            }
        }
    }

    unsafe extern "C" fn js_invoke(env: NapiEnv, info: NapiCallbackInfo) -> NapiValue {
        let mut argc = 2usize;
        let mut argv: [NapiValue; 2] = [ptr::null_mut(), ptr::null_mut()];
        let _ = unsafe {
            napi_get_cb_info(
                env,
                info,
                &mut argc,
                argv.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        let cmd = if argc >= 1 {
            unsafe { read_utf8_arg(env, argv[0]) }
        } else {
            String::new()
        };
        let args_json = if argc >= 2 {
            unsafe { read_utf8_arg(env, argv[1]) }
        } else {
            "{}".to_owned()
        };

        let mut deferred: NapiDeferred = ptr::null_mut();
        let mut promise: NapiValue = ptr::null_mut();
        if unsafe { napi_create_promise(env, &mut deferred, &mut promise) } != NAPI_OK {
            return ptr::null_mut();
        }

        let res_name = b"kuku_ohos_invoke\0";
        let mut res_name_val: NapiValue = ptr::null_mut();
        let _ = unsafe {
            napi_create_string_utf8(
                env,
                res_name.as_ptr() as *const c_char,
                NAPI_AUTO_LENGTH,
                &mut res_name_val,
            )
        };

        let mut tsfn: NapiThreadsafeFunction = ptr::null_mut();
        if unsafe {
            napi_create_threadsafe_function(
                env,
                ptr::null_mut(),
                ptr::null_mut(),
                res_name_val,
                0,
                1,
                ptr::null_mut(),
                None,
                ptr::null_mut(),
                complete_promise_on_js_thread,
                &mut tsfn,
            )
        } != NAPI_OK
        {
            return promise;
        }

        let deferred_addr = deferred as usize;
        let tsfn_addr = tsfn as usize;
        let runtime = global_ohos_runtime();
        runtime.tokio_handle().spawn(async move {
            let outcome = runtime.dispatch_command_json(&cmd, &args_json).await;
            let completion = Box::new(AsyncCompletion {
                deferred: deferred_addr as NapiDeferred,
                outcome,
            });
            unsafe {
                let f = tsfn_addr as NapiThreadsafeFunction;
                let _ = napi_call_threadsafe_function(
                    f,
                    Box::into_raw(completion) as *mut c_void,
                    NAPI_TSFN_NONBLOCKING,
                );
                let _ = napi_release_threadsafe_function(f, NAPI_TSFN_RELEASE);
            }
        });

        promise
    }

    unsafe extern "C" fn register_exports(env: NapiEnv, exports: NapiValue) -> NapiValue {
        let desc = [NapiPropertyDescriptor {
            utf8name: c"invoke".as_ptr(),
            name: ptr::null_mut(),
            method: Some(js_invoke),
            getter: None,
            setter: None,
            value: ptr::null_mut(),
            attributes: NAPI_DEFAULT,
            data: ptr::null_mut(),
        }];
        let _ = unsafe { napi_define_properties(env, exports, desc.len(), desc.as_ptr()) };
        exports
    }

    static mut OHOS_MODULE: NapiModule = NapiModule {
        nm_version: 1,
        nm_flags: 0,
        nm_filename: c"libkuku_remote_ohos.so".as_ptr(),
        nm_register_func: register_exports,
        nm_modname: c"kuku_remote_ohos".as_ptr(),
        nm_priv: ptr::null_mut(),
        reserved: [ptr::null_mut(); 4],
    };

    unsafe extern "C" fn init_kuku_ohos_napi_module() {
        unsafe {
            napi_module_register(&raw mut OHOS_MODULE);
        }
    }

    #[used]
    #[unsafe(link_section = ".init_array")]
    static INIT_ARRAY_ENTRY: unsafe extern "C" fn() = init_kuku_ohos_napi_module;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ohos_runtime_initializes_loopback_ws_and_adapts_phone_vs_2in1_capabilities() {
        let tmp = std::env::temp_dir().join(format!(
            "kuku-ohos-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let runtime = OhosRemoteRuntime::new(OhosHostMetadata {
            files_dir: tmp.clone(),
            device_type: "phone".to_owned(),
            device_name: "Mate 70 Pro".to_owned(),
            os_full_name: "HarmonyOS 6.0".to_owned(),
        })
        .expect("init ohos runtime");

        let port = runtime.ensure_frame_ws_port();
        assert!(port > 0, "loopback frame_ws server must bind an ephemeral port");

        runtime.rt.block_on(async {
            // 1. Phone mode: controller enabled, agent target disabled
            let flavor_raw = runtime
                .dispatch_command_json("get_build_flavor_info", "{}")
                .await
                .unwrap();
            let flavor: Value = serde_json::from_str(&flavor_raw).unwrap();
            assert_eq!(flavor["application_id"], "com.kukuvm.remote.hm");
            assert_eq!(flavor["os_platform"], "harmonyos");
            assert_eq!(flavor["supports_controller_ui"], true);
            assert_eq!(flavor["supports_agent_target"], false);

            // 2. Switch context to HarmonyOS PC (`2in1`): unlocks desktop agent target
            let ctx_raw = runtime
                .dispatch_command_json(
                    "init_ohos_context",
                    &json!({
                        "filesDir": tmp.to_string_lossy(),
                        "deviceType": "2in1",
                        "deviceName": "MateBook Pro HarmonyOS",
                        "osFullName": "HarmonyOS 6.0 PC"
                    })
                    .to_string(),
                )
                .await
                .unwrap();
            let ctx_val: Value = serde_json::from_str(&ctx_raw).unwrap();
            assert_eq!(ctx_val["ok"], true);

            let pc_flavor: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json("get_build_flavor_info", "{}")
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(pc_flavor["os_platform"], "harmonyos_2in1");
            assert_eq!(pc_flavor["supports_agent_target"], false);

            // 3. Single-use ticket issuance
            let ticket_resp: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json(
                        "issue_remote_frame_ws_ticket",
                        r#"{"hostId":"vm-host-01"}"#,
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(ticket_resp["port"].as_u64(), Some(port as u64));
            assert_eq!(ticket_resp["ticket"].as_str().unwrap().len(), 32);

            // 4. HarmonyOS Service Card / Shortcut Want generation
            let sc_resp: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json(
                        "create_remote_app_shortcut",
                        &json!({
                            "request": {
                                "app_name": "王者荣耀",
                                "launch_uri": {
                                    "host": "mac-studio",
                                    "target": "vm-1",
                                    "package_name": "com.tencent.tmgp.sgame",
                                    "orientation": "landscape",
                                    "standalone": true,
                                    "title": "王者荣耀"
                                },
                                "destination": "desktop",
                                "icon_data_url": null
                            }
                        })
                        .to_string(),
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(sc_resp["platform"], "harmonyos");
            assert!(sc_resp["path"]
                .as_str()
                .unwrap()
                .contains("com.kukuvm.remote.hm"));

            // 5. UI preferences round-trip (`get_ui_preferences` / `sync_ui_preferences`)
            let synced_prefs: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json(
                        "sync_ui_preferences",
                        r#"{"language":"zh-CN","theme":"dark"}"#,
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(synced_prefs["language"], "zh-CN");
            assert_eq!(synced_prefs["theme"], "dark");
            let loaded_prefs: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json("get_ui_preferences", "{}")
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(loaded_prefs["language"], "zh-CN");

            // 6. Crash Guard round-trip (`record_frontend_fatal_error` -> `get_pending_crash_report` -> `dismiss`)
            let recorded: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json(
                        "record_frontend_fatal_error",
                        r#"{"errorSummary":"ohos test fatal","backtrace":"at App.tsx:1"}"#,
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            let rep_id = recorded["report_id"].as_str().unwrap().to_owned();
            let pending: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json("get_pending_crash_report", "{}")
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(pending["report_id"], rep_id);
            runtime
                .dispatch_command_json(
                    "dismiss_pending_crash_report",
                    &json!({ "reportId": rep_id }).to_string(),
                )
                .await
                .unwrap();
            let after_dismiss: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json("get_pending_crash_report", "{}")
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert!(after_dismiss.is_null());

            // 7. `register_desktop_app_shortcut` tuple contract matching `remote.ts`
            let reg_resp: Value = serde_json::from_str(
                &runtime
                    .dispatch_command_json(
                        "register_desktop_app_shortcut",
                        &json!({
                            "req": {
                                "app_name": "王者荣耀",
                                "launch_uri": {
                                    "host": "mac-studio",
                                    "target": "vm-1",
                                    "package_name": "com.tencent.tmgp.sgame",
                                    "orientation": "landscape",
                                    "standalone": true,
                                    "title": "王者荣耀"
                                },
                                "destination": "desktop",
                                "icon_data_url": null
                            }
                        })
                        .to_string(),
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert!(reg_resp.is_array() && reg_resp.as_array().unwrap().len() == 2);
            assert_eq!(reg_resp[0]["platform"], "harmonyos");
        });

        let _ = fs::remove_dir_all(&tmp);
    }
}
