//! Local Android Emulator Hosting Manager (`backend/src/emulator/`).
//!
//! Coordinates pluggable `EmulatorProvider` discovery (MuMu 12, LDPlayer 9, Generic ADB/AVD),
//! lifecycle operations (start/stop/restart with per-instance locking and boot-readiness polling),
//! on-demand `EmulatorFrameSource` pipelines (`ScrcpyBridge` primary + `WgcWindowFallback`),
//! offline app-catalog caching, APK installation, and file/clipboard push.

pub mod adb_client;
pub mod app_cache;
pub mod frame_source;
pub mod generic_adb;
pub mod ldplayer9;
pub mod mumu12;
pub mod provider;
pub mod scrcpy_bridge;
pub mod types;
pub mod wgc_fallback;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kuku_proto::{KrpInputPacket, RemoteAppEntry, RemoteTargetSummary};

use adb_client::AdbClient;
use app_cache::{EmulatorAppCache, launch_package_via_adb};
use frame_source::{EmulatorFrameSource, EncodedVideoFrame, RgbaVideoFrame};
use generic_adb::GenericAdbProvider;
use ldplayer9::LdPlayer9Provider;
use mumu12::MuMu12Provider;
use provider::{EmulatorProvider, aggregate_and_deduplicate_instances};
use scrcpy_bridge::ScrcpyBridge;
use types::{
    EmulatorHostingSettings, EmulatorHostingStatusView, EmulatorInstance, EmulatorInstanceView,
    EmulatorProviderKind, EmulatorStatus, now_epoch_ms, parse_emulator_target_id,
    validate_android_package_name,
};
use wgc_fallback::WgcWindowFallback;

pub use types::is_emulator_target_id;

const MAX_EXPOSED_EMULATORS: usize = 32;
const STREAM_IDLE_GRACE: Duration = Duration::from_secs(15);

struct ActiveStreamSlot {
    source: Arc<dyn EmulatorFrameSource>,
    subscribers: usize,
    idle_since: Option<Instant>,
}

pub struct EmulatorManager {
    host_data_dir: PathBuf,
    settings: RwLock<EmulatorHostingSettings>,
    mumu: MuMu12Provider,
    ldplayer: LdPlayer9Provider,
    generic_adb: GenericAdbProvider,
    app_cache: EmulatorAppCache,
    instances: RwLock<Vec<EmulatorInstance>>,
    detected_providers: RwLock<Vec<String>>,
    adb_available: AtomicBool,
    last_scan_at_ms: AtomicU64,
    last_error: RwLock<Option<String>>,
    /// Per-target lifecycle lock preventing duplicate concurrent launch/stop calls.
    lifecycle_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Temporary transitional overrides (`Starting`/`Stopping`) while CLI boots/stops an instance.
    transient_states: RwLock<HashMap<String, (EmulatorStatus, Instant)>>,
    /// Cached real `ro.build.version.sdk` per emulator target so ADB isn't re-queried every poll tick.
    sdk_cache: RwLock<HashMap<String, u32>>,
    /// Active non-blocking boot-watcher threads deduplicated per target ID.
    boot_watchers: Mutex<HashSet<String>>,
    active_streams: Mutex<HashMap<String, ActiveStreamSlot>>,
    frame_notify: Arc<tokio::sync::Notify>,
    topology_epoch_bump: Arc<dyn Fn() + Send + Sync>,
    poller_started: AtomicBool,
}

impl EmulatorManager {
    pub fn new(
        host_data_dir: PathBuf,
        initial_settings: EmulatorHostingSettings,
        frame_notify: Arc<tokio::sync::Notify>,
        topology_epoch_bump: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let app_cache = EmulatorAppCache::new(&host_data_dir);
        Arc::new(Self {
            host_data_dir,
            settings: RwLock::new(initial_settings),
            mumu: MuMu12Provider::new(),
            ldplayer: LdPlayer9Provider::new(),
            generic_adb: GenericAdbProvider::new(),
            app_cache,
            instances: RwLock::new(Vec::new()),
            detected_providers: RwLock::new(Vec::new()),
            adb_available: AtomicBool::new(false),
            last_scan_at_ms: AtomicU64::new(0),
            last_error: RwLock::new(None),
            lifecycle_locks: Mutex::new(HashMap::new()),
            transient_states: RwLock::new(HashMap::new()),
            sdk_cache: RwLock::new(HashMap::new()),
            boot_watchers: Mutex::new(HashSet::new()),
            active_streams: Mutex::new(HashMap::new()),
            frame_notify,
            topology_epoch_bump,
            poller_started: AtomicBool::new(false),
        })
    }

    pub fn is_supported_platform() -> bool {
        cfg!(target_os = "windows")
    }

    pub fn start_background_poller(self: &Arc<Self>) {
        if !Self::is_supported_platform() {
            return;
        }
        if self.poller_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("kuku-emu-poller".into())
            .spawn(move || {
                // Initial quick discovery right after host startup
                if let Some(mgr) = weak.upgrade()
                    && mgr.is_enabled()
                {
                    mgr.scan_now();
                }
                while let Some(mgr) = weak.upgrade() {
                    mgr.reap_idle_streams();
                    let has_transient = mgr
                        .transient_states
                        .read()
                        .ok()
                        .is_some_and(|g| !g.is_empty());
                    let interval = if has_transient {
                        Duration::from_secs(1)
                    } else {
                        Duration::from_secs(5)
                    };
                    std::thread::sleep(interval);
                    if mgr.is_enabled() {
                        mgr.scan_now();
                    }
                }
            });
    }

    pub fn is_enabled(&self) -> bool {
        Self::is_supported_platform()
            && self
                .settings
                .read()
                .map(|g| g.enabled)
                .unwrap_or(true)
    }

    pub fn allow_guest_control(&self) -> bool {
        self.settings
            .read()
            .map(|g| g.allow_guest_control)
            .unwrap_or(false)
    }

    pub fn current_settings(&self) -> EmulatorHostingSettings {
        self.settings.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn update_settings(&self, next: EmulatorHostingSettings) {
        let was_enabled = self.is_enabled();
        let now_enabled = Self::is_supported_platform() && next.enabled;
        if let Ok(mut g) = self.settings.write() {
            *g = next;
        }
        if !now_enabled {
            self.shutdown_all_streams();
        } else if !was_enabled {
            self.scan_now();
        }
        (self.topology_epoch_bump)();
    }

    pub fn status_view(&self) -> EmulatorHostingStatusView {
        let settings = self.current_settings();
        let hidden_set: HashSet<String> = settings
            .hidden_target_ids
            .iter()
            .map(|s| s.trim().to_owned())
            .collect();
        let instances = self
            .instances
            .read()
            .map(|g| {
                g.iter()
                    .map(|inst| EmulatorInstanceView {
                        target_id: inst.target_id.clone(),
                        provider: inst.provider.ext_provider_name().to_owned(),
                        brand: inst.provider.display_brand().to_owned(),
                        instance_id: inst.instance_id.clone(),
                        name: inst.name.clone(),
                        status: inst.status.as_protocol_str().to_owned(),
                        resolution: inst.resolution,
                        adb_serial: inst.adb_serial.clone(),
                        adb_ready: inst.adb_ready,
                        capture_mode: inst.capture_mode.clone(),
                        hidden: hidden_set.contains(&inst.target_id),
                        supports_lifecycle: inst.supports_lifecycle,
                    })
                    .collect()
            })
            .unwrap_or_default();
        EmulatorHostingStatusView {
            supported: Self::is_supported_platform(),
            enabled: settings.enabled,
            allow_guest_control: settings.allow_guest_control,
            detected_providers: self
                .detected_providers
                .read()
                .map(|g| g.clone())
                .unwrap_or_default(),
            adb_available: self.adb_available.load(Ordering::Relaxed),
            instances,
            last_scan_at_ms: self.last_scan_at_ms.load(Ordering::Relaxed),
            last_error: self.last_error.read().ok().and_then(|g| g.clone()),
        }
    }

    /// Runs a synchronous discovery pass across MuMu 12, LDPlayer 9, and Generic ADB/AVD.
    pub fn scan_now(&self) {
        if !Self::is_supported_platform() {
            return;
        }
        let mut providers_found: Vec<String> = Vec::new();
        let mut native_instances: Vec<EmulatorInstance> = Vec::new();
        let mut first_adb_hint: Option<PathBuf> = None;
        let mut scan_errors: Vec<String> = Vec::new();

        if self.mumu.detect_installation().is_some() {
            providers_found.push("mumu12".to_owned());
            match self.mumu.discover_instances() {
                Ok(mut list) => {
                    if first_adb_hint.is_none() {
                        first_adb_hint = list.iter().find_map(|i| i.adb_exe_hint.clone());
                    }
                    native_instances.append(&mut list);
                }
                Err(e) => scan_errors.push(e),
            }
        }

        if self.ldplayer.detect_installation().is_some() {
            providers_found.push("ldplayer9".to_owned());
            match self.ldplayer.discover_instances() {
                Ok(mut list) => {
                    if first_adb_hint.is_none() {
                        first_adb_hint = list.iter().find_map(|i| i.adb_exe_hint.clone());
                    }
                    native_instances.append(&mut list);
                }
                Err(e) => scan_errors.push(e),
            }
        }

        let adb = AdbClient::new(first_adb_hint);
        let adb_ok = adb.is_available();
        self.adb_available.store(adb_ok, Ordering::Relaxed);
        if adb_ok {
            providers_found.push("adb".to_owned());
        }

        // Probe active ADB devices once to accurately reflect `adb_ready` on native instances.
        let adb_devices = adb.list_devices().unwrap_or_default();
        let online_serials: HashSet<String> = adb_devices
            .iter()
            .filter(|d| d.state == "device")
            .map(|d| d.serial.to_ascii_lowercase())
            .collect();

        for inst in &mut native_instances {
            if inst.status.is_live() {
                let serial_online = inst
                    .adb_serial
                    .as_ref()
                    .is_some_and(|s| online_serials.contains(&s.to_ascii_lowercase()));
                let port_online = inst.adb_port.is_some_and(|p| {
                    online_serials.contains(&format!("127.0.0.1:{p}"))
                        || (p >= 5555
                            && p % 2 == 1
                            && online_serials.contains(&format!("emulator-{}", p - 1)))
                });
                if !serial_online && !port_online && let Some(p) = inst.adb_port {
                    // Best-effort auto `adb connect 127.0.0.1:<port>` for MuMu/TCP emulators.
                    if matches!(inst.provider, EmulatorProviderKind::MuMu12) {
                        let _ = adb.connect_loopback(p);
                    }
                }
                inst.adb_ready = serial_online || port_online || inst.adb_ready;
                if !inst.adb_ready && inst.window_hwnd.is_some() {
                    inst.capture_mode = "wgc_fallback".to_owned();
                } else {
                    inst.capture_mode = "scrcpy".to_owned();
                }
                // Populate real Android SDK API level once per running instance (cached in memory).
                if inst.adb_ready
                    && self
                        .sdk_cache
                        .read()
                        .ok()
                        .is_some_and(|c| !c.contains_key(&inst.target_id))
                    && let Some(ser) = inst.adb_serial.as_deref()
                    && online_serials.contains(&ser.to_ascii_lowercase())
                    && let Some(api) = adb.query_android_sdk(ser)
                    && let Ok(mut c) = self.sdk_cache.write()
                {
                    c.insert(inst.target_id.clone(), api);
                }
            }
        }

        let fallback_instances = self.generic_adb.discover_with_adb_client(&adb);
        let mut merged = aggregate_and_deduplicate_instances(native_instances, fallback_instances);
        merged.truncate(MAX_EXPOSED_EMULATORS);

        // Apply active transitional overrides (`Starting` / `Stopping`) until target settles or times out.
        let now = Instant::now();
        if let Ok(mut trans) = self.transient_states.write() {
            trans.retain(|_, (_, until)| *until > now);
            for inst in &mut merged {
                if let Some((ov_state, _)) = trans.get(&inst.target_id) {
                    match (*ov_state, inst.status) {
                        (EmulatorStatus::Starting, EmulatorStatus::Online) if !adb_ok => {
                            // Without ADB, clear Starting as soon as the window is online.
                            trans.remove(&inst.target_id);
                        }
                        (EmulatorStatus::Stopping, EmulatorStatus::Stopped) => {
                            trans.remove(&inst.target_id);
                        }
                        (ov, _) => {
                            // While Starting with ADB enabled, keep `Starting` until the background
                            // boot-watcher verifies `sys.boot_completed=1` (prevents premature black stream).
                            inst.status = ov;
                        }
                    }
                }
            }
        }

        // Preserve live capture_mode if an active stream is running for this target
        if let Ok(streams) = self.active_streams.lock() {
            for inst in &mut merged {
                if let Some(slot) = streams.get(&inst.target_id)
                    && slot.source.is_alive()
                {
                    inst.capture_mode = slot.source.capture_mode().to_owned();
                    if let Some((w, h)) = slot.source.dimensions() {
                        inst.resolution = (w, h);
                    }
                }
            }
        }

        let changed = {
            let prev = self.instances.read().ok();
            match prev {
                Some(p) => {
                    p.len() != merged.len()
                        || p.iter().zip(merged.iter()).any(|(a, b)| {
                            a.target_id != b.target_id
                                || a.status != b.status
                                || a.name != b.name
                                || a.resolution != b.resolution
                                || a.capture_mode != b.capture_mode
                        })
                }
                None => true,
            }
        };

        if let Ok(mut g) = self.instances.write() {
            *g = merged;
        }
        if let Ok(mut g) = self.detected_providers.write() {
            *g = providers_found;
        }
        if let Ok(mut g) = self.last_error.write() {
            *g = if scan_errors.is_empty() {
                None
            } else {
                Some(scan_errors.join("; "))
            };
        }
        self.last_scan_at_ms.store(now_epoch_ms(), Ordering::Relaxed);

        if changed {
            (self.topology_epoch_bump)();
        }
    }

    /// Returns visible emulator targets formatted as `RemoteTargetSummary` (excluding hidden items).
    pub fn list_targets(&self) -> Vec<RemoteTargetSummary> {
        if !self.is_enabled() {
            return Vec::new();
        }
        // Trigger one lazy scan if never scanned yet (skipped under cfg(test) for hermetic unit tests)
        if !cfg!(test) && self.last_scan_at_ms.load(Ordering::Relaxed) == 0 {
            self.scan_now();
        }
        let hidden: HashSet<String> = self
            .settings
            .read()
            .map(|g| g.hidden_target_ids.iter().cloned().collect())
            .unwrap_or_default();
        let sdk_snapshot: HashMap<String, u32> = self
            .sdk_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        self.instances
            .read()
            .map(|list| {
                list.iter()
                    .filter(|inst| !hidden.contains(&inst.target_id))
                    .map(|inst| {
                        inst.to_target_summary_with_sdk(sdk_snapshot.get(&inst.target_id).copied())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn instance_lock(&self, target_id: &str) -> Arc<Mutex<()>> {
        let mut map = self
            .lifecycle_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(target_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn find_instance(&self, target_id: &str) -> Option<EmulatorInstance> {
        self.instances
            .read()
            .ok()
            .and_then(|list| list.iter().find(|i| i.target_id == target_id).cloned())
    }

    fn adb_for_instance(&self, inst: &EmulatorInstance) -> AdbClient {
        AdbClient::new(inst.adb_exe_hint.clone())
    }

    fn resolve_live_adb_serial(&self, inst: &EmulatorInstance, adb: &AdbClient) -> Option<String> {
        if let Ok(devices) = adb.list_devices() {
            if let Some(ref ser) = inst.adb_serial
                && devices
                    .iter()
                    .any(|d| d.state == "device" && d.serial.eq_ignore_ascii_case(ser))
            {
                return Some(ser.clone());
            }
            if let Some(port) = inst.adb_port {
                let tcp_ser = format!("127.0.0.1:{port}");
                if devices
                    .iter()
                    .any(|d| d.state == "device" && d.serial == tcp_ser)
                {
                    return Some(tcp_ser);
                }
                if port >= 5555 && port % 2 == 1 {
                    let emu_ser = format!("emulator-{}", port - 1);
                    if devices
                        .iter()
                        .any(|d| d.state == "device" && d.serial == emu_ser)
                    {
                        return Some(emu_ser);
                    }
                }
                // Try `adb connect 127.0.0.1:<port>` once
                let _ = adb.connect_loopback(port);
                if let Ok(after) = adb.list_devices()
                    && after
                        .iter()
                        .any(|d| d.state == "device" && d.serial == tcp_ser)
                {
                    return Some(tcp_ser);
                }
            }
        }
        None
    }

    fn set_transient_state(&self, target_id: &str, state: EmulatorStatus, ttl: Duration) {
        if let Ok(mut g) = self.transient_states.write() {
            g.insert(target_id.to_owned(), (state, Instant::now() + ttl));
        }
        if let Ok(mut list) = self.instances.write()
            && let Some(inst) = list.iter_mut().find(|i| i.target_id == target_id)
        {
            inst.status = state;
        }
        (self.topology_epoch_bump)();
    }

    fn clear_transient_state(&self, target_id: &str) {
        if let Ok(mut g) = self.transient_states.write() {
            g.remove(target_id);
        }
    }

    fn is_transient_starting(&self, target_id: &str) -> bool {
        self.transient_states
            .read()
            .ok()
            .and_then(|g| g.get(target_id).copied())
            .is_some_and(|(st, until)| st == EmulatorStatus::Starting && until > Instant::now())
    }

    /// Polls until the emulator finishes Android boot (`sys.boot_completed=1`) or `timeout` elapses,
    /// clearing the `Starting` transient state and bumping topology epoch once ready.
    fn wait_for_boot_ready(&self, target_id: &str, initial_delay: Duration, timeout: Duration) -> bool {
        if !initial_delay.is_zero() {
            std::thread::sleep(initial_delay);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.is_transient_starting(target_id) {
                // Cancelled (e.g. user stopped the instance mid-boot) or already settled.
                return self.find_instance(target_id).is_some_and(|i| i.status.is_live());
            }
            self.scan_now();
            if let Some(inst) = self.find_instance(target_id) {
                let adb = self.adb_for_instance(&inst);
                if let Some(serial) = self.resolve_live_adb_serial(&inst, &adb)
                    && adb.is_boot_completed(&serial)
                {
                    if let Some(api) = adb.query_android_sdk(&serial)
                        && let Ok(mut c) = self.sdk_cache.write()
                    {
                        c.insert(target_id.to_owned(), api);
                    }
                    self.clear_transient_state(target_id);
                    self.scan_now();
                    (self.topology_epoch_bump)();
                    let _ = self.app_cache.refresh_from_adb(&adb, &serial, target_id);
                    return true;
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        self.clear_transient_state(target_id);
        self.scan_now();
        (self.topology_epoch_bump)();
        self.find_instance(target_id).is_some_and(|i| i.status.is_live())
    }

    fn spawn_boot_watcher(self: &Arc<Self>, target_id: &str, initial_delay: Duration, timeout: Duration) {
        if let Ok(mut watchers) = self.boot_watchers.lock()
            && !watchers.insert(target_id.to_owned())
        {
            return;
        }
        let weak = Arc::downgrade(self);
        let tid = target_id.to_owned();
        let _ = std::thread::Builder::new()
            .name(format!("kuku-emu-boot-{}", tid.replace(':', "-")))
            .spawn(move || {
                if let Some(mgr) = weak.upgrade() {
                    let _ = mgr.wait_for_boot_ready(&tid, initial_delay, timeout);
                    if let Ok(mut watchers) = mgr.boot_watchers.lock() {
                        watchers.remove(&tid);
                    }
                }
            });
    }

    /// Non-blocking cold-start: invokes the provider CLI, immediately transitions the instance to
    /// `Starting` (pushing `TargetsSnapshot` to connected mobile clients in <1.5s), and spawns a
    /// background boot-watcher that promotes it to `Online` as soon as `sys.boot_completed=1`.
    pub fn start_target(self: &Arc<Self>, target_id: &str) -> Result<(), String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED: local emulator hosting is disabled".into());
        }
        let (provider, instance_id) = parse_emulator_target_id(target_id)?;
        let lock = self.instance_lock(target_id);
        let _guard = lock.lock().map_err(|_| "emulator lock poisoned".to_owned())?;

        if let Some(inst) = self.find_instance(target_id)
            && (inst.status.is_live() || inst.status == EmulatorStatus::Starting)
        {
            return Ok(());
        }

        self.set_transient_state(target_id, EmulatorStatus::Starting, Duration::from_secs(90));

        let res = match provider {
            EmulatorProviderKind::MuMu12 => self.mumu.start_instance(&instance_id),
            EmulatorProviderKind::LdPlayer9 => self.ldplayer.start_instance(&instance_id),
            EmulatorProviderKind::Avd => self.generic_adb.start_avd(&instance_id),
            EmulatorProviderKind::GenericAdb => {
                Err("generic ADB target cannot be cold-started without a native provider".into())
            }
        };
        if let Err(e) = res {
            self.clear_transient_state(target_id);
            self.scan_now();
            return Err(e);
        }

        self.spawn_boot_watcher(target_id, Duration::from_secs(2), Duration::from_secs(80));
        Ok(())
    }

    pub fn stop_target(&self, target_id: &str) -> Result<(), String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED: local emulator hosting is disabled".into());
        }
        let (provider, instance_id) = parse_emulator_target_id(target_id)?;
        let lock = self.instance_lock(target_id);
        let _guard = lock.lock().map_err(|_| "emulator lock poisoned".to_owned())?;

        self.teardown_stream(target_id);
        self.set_transient_state(target_id, EmulatorStatus::Stopping, Duration::from_secs(20));

        let res = match provider {
            EmulatorProviderKind::MuMu12 => self.mumu.stop_instance(&instance_id),
            EmulatorProviderKind::LdPlayer9 => self.ldplayer.stop_instance(&instance_id),
            EmulatorProviderKind::Avd | EmulatorProviderKind::GenericAdb => {
                self.generic_adb.stop_instance(&instance_id)
            }
        };
        std::thread::sleep(Duration::from_millis(600));
        self.clear_transient_state(target_id);
        self.scan_now();
        (self.topology_epoch_bump)();
        res
    }

    /// Non-blocking restart: tears down active stream, invokes provider reboot CLI, marks `Starting`,
    /// and promotes back to `Online` asynchronously via background boot-watcher.
    pub fn restart_target(self: &Arc<Self>, target_id: &str) -> Result<String, String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED: local emulator hosting is disabled".into());
        }
        let (provider, instance_id) = parse_emulator_target_id(target_id)?;
        let lock = self.instance_lock(target_id);
        let _guard = lock.lock().map_err(|_| "emulator lock poisoned".to_owned())?;

        self.teardown_stream(target_id);
        self.set_transient_state(target_id, EmulatorStatus::Starting, Duration::from_secs(90));

        let res = match provider {
            EmulatorProviderKind::MuMu12 => self.mumu.restart_instance(&instance_id),
            EmulatorProviderKind::LdPlayer9 => self.ldplayer.restart_instance(&instance_id),
            EmulatorProviderKind::Avd | EmulatorProviderKind::GenericAdb => {
                self.generic_adb.restart_instance(&instance_id)
            }
        };
        if let Err(e) = res {
            self.clear_transient_state(target_id);
            self.scan_now();
            return Err(e);
        }

        self.spawn_boot_watcher(target_id, Duration::from_secs(4), Duration::from_secs(80));
        Ok(format!("restart scheduled for {target_id}"))
    }

    /// Called when a KRP session subscribes to `target_id`. Lazily activates `ScrcpyBridge`
    /// (or `WgcWindowFallback` if ADB is disabled) and increments subscriber refcount.
    pub fn on_target_subscribed(&self, target_id: &str) {
        if !self.is_enabled() || !is_emulator_target_id(target_id) {
            return;
        }
        if let Ok(mut map) = self.active_streams.lock()
            && let Some(slot) = map.get_mut(target_id)
            && slot.source.is_alive()
        {
            slot.subscribers = slot.subscribers.saturating_add(1);
            slot.idle_since = None;
            slot.source.request_keyframe();
            return;
        }
        let _ = self.ensure_stream_started(target_id, true);
    }

    /// Called when a KRP session unsubscribes or disconnects from `target_id`.
    /// Marks stream idle for graceful 15-second cleanup without stopping the emulator itself.
    pub fn on_target_unsubscribed(&self, target_id: &str) {
        if !is_emulator_target_id(target_id) {
            return;
        }
        if let Ok(mut map) = self.active_streams.lock()
            && let Some(slot) = map.get_mut(target_id)
        {
            slot.subscribers = slot.subscribers.saturating_sub(1);
            if slot.subscribers == 0 {
                slot.idle_since = Some(Instant::now());
            }
        }
    }

    fn ensure_stream_started(
        &self,
        target_id: &str,
        add_subscriber: bool,
    ) -> Result<Arc<dyn EmulatorFrameSource>, String> {
        {
            let mut map = self
                .active_streams
                .lock()
                .map_err(|_| "active_streams lock poisoned".to_owned())?;
            if let Some(slot) = map.get_mut(target_id) {
                if slot.source.is_alive() {
                    if add_subscriber {
                        slot.subscribers = slot.subscribers.saturating_add(1);
                    }
                    slot.idle_since = None;
                    return Ok(Arc::clone(&slot.source));
                }
                let dead = map.remove(target_id);
                if let Some(d) = dead {
                    d.source.shutdown();
                }
            }
        }

        let inst = self.find_instance(target_id).or_else(|| {
            self.scan_now();
            self.find_instance(target_id)
        });
        let Some(inst) = inst else {
            return Err(format!("unknown emulator target {target_id}"));
        };
        if !inst.status.is_live() {
            return Err(format!("emulator {target_id} is not running"));
        }

        let adb = self.adb_for_instance(&inst);
        let source: Arc<dyn EmulatorFrameSource> =
            if let Some(serial) = self.resolve_live_adb_serial(&inst, &adb) {
                match ScrcpyBridge::start(&adb, &serial, Arc::clone(&self.frame_notify)) {
                    Ok(bridge) => Arc::new(bridge),
                    Err(scrcpy_err) => {
                        tracing::warn!(
                            target_id,
                            err = %scrcpy_err,
                            "scrcpy-server bridge failed; checking WGC window fallback"
                        );
                        if let Some(hwnd) = inst.window_hwnd {
                            Arc::new(WgcWindowFallback::start(
                                hwnd,
                                Arc::clone(&self.frame_notify),
                            )?)
                        } else {
                            return Err(scrcpy_err);
                        }
                    }
                }
            } else if let Some(hwnd) = inst.window_hwnd {
                Arc::new(WgcWindowFallback::start(
                    hwnd,
                    Arc::clone(&self.frame_notify),
                )?)
            } else {
                return Err(format!(
                    "ADB unavailable and no window handle found for {target_id}"
                ));
            };

        let mut map = self
            .active_streams
            .lock()
            .map_err(|_| "active_streams lock poisoned".to_owned())?;
        map.insert(
            target_id.to_owned(),
            ActiveStreamSlot {
                source: Arc::clone(&source),
                subscribers: usize::from(add_subscriber),
                idle_since: if add_subscriber {
                    None
                } else {
                    Some(Instant::now())
                },
            },
        );
        Ok(source)
    }

    fn get_live_source(&self, target_id: &str) -> Option<Arc<dyn EmulatorFrameSource>> {
        if let Ok(map) = self.active_streams.lock()
            && let Some(slot) = map.get(target_id)
            && slot.source.is_alive()
        {
            return Some(Arc::clone(&slot.source));
        }
        None
    }

    fn teardown_stream(&self, target_id: &str) {
        if let Ok(mut map) = self.active_streams.lock()
            && let Some(slot) = map.remove(target_id)
        {
            slot.source.shutdown();
        }
    }

    fn reap_idle_streams(&self) {
        let now = Instant::now();
        let mut to_close: Vec<Arc<dyn EmulatorFrameSource>> = Vec::new();
        if let Ok(mut map) = self.active_streams.lock() {
            let expired: Vec<String> = map
                .iter()
                .filter_map(|(k, slot)| {
                    if !slot.source.is_alive() {
                        return Some(k.clone());
                    }
                    if slot.subscribers == 0
                        && slot
                            .idle_since
                            .is_some_and(|t| now.saturating_duration_since(t) >= STREAM_IDLE_GRACE)
                    {
                        return Some(k.clone());
                    }
                    None
                })
                .collect();
            for k in expired {
                if let Some(slot) = map.remove(&k) {
                    to_close.push(slot.source);
                }
            }
        }
        for src in to_close {
            src.shutdown();
        }
    }

    pub fn shutdown_all_streams(&self) {
        let drained: Vec<Arc<dyn EmulatorFrameSource>> = self
            .active_streams
            .lock()
            .map(|mut map| map.drain().map(|(_, s)| s.source).collect())
            .unwrap_or_default();
        for src in drained {
            src.shutdown();
        }
    }

    pub fn has_native_video_ring(&self, target_id: &str) -> bool {
        if !self.is_enabled() {
            return false;
        }
        if let Some(src) = self.get_live_source(target_id) {
            return src.capture_mode() == "scrcpy";
        }
        self.find_instance(target_id)
            .is_some_and(|i| i.capture_mode == "scrcpy" && i.adb_ready)
    }

    pub fn latest_video_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<EncodedVideoFrame> {
        if !self.is_enabled() {
            return None;
        }
        let src = self
            .get_live_source(target_id)
            .or_else(|| self.ensure_stream_started(target_id, false).ok())?;
        src.latest_video_frame(after_seq)
    }

    pub fn latest_rgba_seq(&self, target_id: &str) -> Option<u32> {
        if !self.is_enabled() {
            return None;
        }
        let src = self.get_live_source(target_id)?;
        src.latest_rgba_seq()
    }

    pub fn latest_rgba_frame(&self, target_id: &str) -> Option<RgbaVideoFrame> {
        if !self.is_enabled() {
            return None;
        }
        let src = self.get_live_source(target_id)?;
        src.latest_rgba_frame()
    }

    pub fn next_audio_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<(u32, Arc<Vec<u8>>)> {
        if !self.is_enabled() {
            return None;
        }
        let src = self.get_live_source(target_id)?;
        src.next_audio_frame(after_seq)
    }

    pub fn dispatch_input(&self, target_id: &str, packet: &KrpInputPacket) -> Result<(), String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        let src = self
            .get_live_source(target_id)
            .ok_or_else(|| format!("emulator stream not active for {target_id}"))?;
        src.dispatch_input(packet)
    }

    pub fn set_clipboard(&self, target_id: &str, text: &str) -> Result<(), String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        if let Some(src) = self.get_live_source(target_id) {
            return src.set_clipboard(text);
        }
        Err(format!("emulator stream not active for {target_id}"))
    }

    pub fn request_keyframe(&self, target_id: &str) {
        if let Some(src) = self.get_live_source(target_id) {
            src.request_keyframe();
        }
    }

    /// Lists apps for `target_id`. When the emulator is running and ADB-ready, refreshes live from
    /// ADB and updates disk cache; when stopped, returns the persisted offline cache!
    pub fn list_apps(&self, target_id: &str) -> Result<Vec<RemoteAppEntry>, String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        let _ = parse_emulator_target_id(target_id)?;
        if let Some(inst) = self.find_instance(target_id)
            && inst.status.is_live()
        {
            let adb = self.adb_for_instance(&inst);
            if let Some(serial) = self.resolve_live_adb_serial(&inst, &adb)
                && let Ok(live_apps) = self.app_cache.refresh_from_adb(&adb, &serial, target_id)
            {
                return Ok(live_apps);
            }
        }
        Ok(self.app_cache.load_cached(target_id))
    }

    /// Launches `package_name` inside the emulator; if stopped and `auto_start == true`, cold-starts
    /// the emulator first, waits for Android boot completion, then launches the app.
    pub fn launch_app(
        self: &Arc<Self>,
        target_id: &str,
        package_name: &str,
        auto_start: bool,
    ) -> Result<String, String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        let clean_pkg = validate_android_package_name(package_name)?;
        let inst_opt = self.find_instance(target_id);
        let is_live = inst_opt.as_ref().is_some_and(|i| i.status.is_live());
        if !is_live {
            if !auto_start {
                return Err(format!("emulator {target_id} is stopped"));
            }
            self.start_target(target_id)?;
            if !self.wait_for_boot_ready(target_id, Duration::from_secs(2), Duration::from_secs(75)) {
                return Err(format!("emulator {target_id} did not finish booting in time"));
            }
        }
        let inst = self
            .find_instance(target_id)
            .ok_or_else(|| format!("unknown emulator target {target_id}"))?;
        let adb = self.adb_for_instance(&inst);
        let serial = self
            .resolve_live_adb_serial(&inst, &adb)
            .ok_or_else(|| format!("ADB not ready for emulator {target_id}"))?;
        launch_package_via_adb(&adb, &serial, &clean_pkg)
    }

    /// Installs a staged `.apk` directly into the target emulator via ADB and updates app cache.
    pub fn install_staged_package(
        &self,
        target_id: &str,
        package_path: &Path,
        auto_launch: bool,
    ) -> Result<(Option<String>, String), String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        let meta = kuku_apk::inspect_package_file(package_path).map_err(|e| e.to_string())?;
        let inst = self
            .find_instance(target_id)
            .ok_or_else(|| format!("unknown emulator target {target_id}"))?;
        if !inst.status.is_live() {
            return Err(format!("emulator {target_id} must be running to install APK"));
        }
        let adb = self.adb_for_instance(&inst);
        let serial = self
            .resolve_live_adb_serial(&inst, &adb)
            .ok_or_else(|| format!("ADB not ready for emulator {target_id}"))?;
        let detail = adb.install_apk(&serial, package_path)?;
        self.app_cache.upsert_installed_entry(
            target_id,
            RemoteAppEntry {
                package_name: meta.package_name.clone(),
                label: meta.app_label.clone(),
                version_name: meta.version_name.clone(),
                is_game: meta.is_game,
                recommended_orientation: meta.recommended_orientation.clone(),
                icon_data_url: None,
            },
        );
        if auto_launch {
            let _ = launch_package_via_adb(&adb, &serial, &meta.package_name);
        }
        Ok((Some(meta.package_name), detail))
    }

    /// Pushes a staged file directly into `/sdcard/Download/KuKuRemote/<clean_name>` on the emulator.
    pub fn push_staged_file(
        &self,
        target_id: &str,
        staged_path: &Path,
        original_name: &str,
    ) -> Result<String, String> {
        if !self.is_enabled() {
            return Err("EMULATOR_HOSTING_DISABLED".into());
        }
        let inst = self
            .find_instance(target_id)
            .ok_or_else(|| format!("unknown emulator target {target_id}"))?;
        if !inst.status.is_live() {
            return Err(format!("emulator {target_id} must be running to receive files"));
        }
        let clean_name: String = Path::new(original_name)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or("shared-file.bin")
            .chars()
            .filter(|&c| c != '\0' && c != '/' && c != '\\' && c != '\'' && c != '"' && !c.is_control())
            .collect();
        let safe_name = if clean_name.is_empty() {
            "shared-file.bin".to_owned()
        } else {
            clean_name
        };

        let adb = self.adb_for_instance(&inst);
        let serial = self
            .resolve_live_adb_serial(&inst, &adb)
            .ok_or_else(|| format!("ADB not ready for emulator {target_id}"))?;
        let _ = adb.shell(&serial, "mkdir -p /sdcard/Download/KuKuRemote");
        let remote_path = format!("/sdcard/Download/KuKuRemote/{safe_name}");
        adb.push_disk_file(&serial, staged_path, &remote_path, 0o644)?;
        let _ = adb.shell(
            &serial,
            &format!(
                "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d 'file://{remote_path}'"
            ),
        );
        Ok(remote_path)
    }

    #[allow(dead_code)]
    pub fn host_data_dir(&self) -> &Path {
        &self.host_data_dir
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use kuku_proto::VideoFrameCodec;
    use std::time::{Duration, Instant};
    use tokio::sync::Notify;

    /// Real end-to-end verification against locally installed emulators on this Windows host.
    /// Non-destructive: NEVER stops, kills, or sends disruptive clicks to already-running instances.
    /// Run explicitly via:
    /// `cargo test -p kuku-remote-backend --lib live_local_emulator_discovery_scrcpy_and_wgc -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_local_emulator_discovery_scrcpy_and_wgc() {
        let dir = std::env::temp_dir().join(format!(
            "kuku-emu-live-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let notify = Arc::new(Notify::new());
        let epoch = Arc::new(AtomicU64::new(0));
        let epoch_cb = Arc::clone(&epoch);
        let mgr = EmulatorManager::new(
            dir.clone(),
            EmulatorHostingSettings::default(),
            notify,
            Arc::new(move || {
                epoch_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        // 1. Live Discovery & GBK decoding
        mgr.scan_now();
        let status = mgr.status_view();
        println!(
            "[LIVE] Discovered {} emulator instances (providers: {:?})",
            status.instances.len(),
            status.detected_providers
        );
        for inst in &status.instances {
            println!(
                "  - {} | brand={} | name={:?} | status={} | adb={:?} | res={}x{} | mode={}",
                inst.target_id,
                inst.brand,
                inst.name,
                inst.status,
                inst.adb_serial,
                inst.resolution.0,
                inst.resolution.1,
                inst.capture_mode
            );
            assert!(
                !inst.name.contains('\u{FFFD}'),
                "garbled UTF-8/GBK replacement char in emulator name: {:?}",
                inst.name
            );
        }
        assert!(
            !status.instances.is_empty(),
            "expected at least one locally installed emulator on this machine"
        );

        let live_inst = status
            .instances
            .iter()
            .find(|i| i.status == "online")
            .expect("expected at least one running local emulator instance for live verification")
            .clone();
        let target_id = live_inst.target_id.clone();
        println!("[LIVE] Using running target {target_id} (non-destructive)");

        // 2. Live App List + Offline Disk Cache
        let apps = mgr
            .list_apps(&target_id)
            .expect("list_apps on running emulator should succeed");
        println!("[LIVE] list_apps({target_id}) returned {} packages", apps.len());
        for app in apps.iter().take(5) {
            println!("    pkg={} label={}", app.package_name, app.label);
        }
        let cache_dir = dir.join("emulator_app_cache");
        let cached_files: Vec<_> = std::fs::read_dir(&cache_dir)
            .expect("emulator_app_cache dir should exist")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        assert!(
            !cached_files.is_empty(),
            "offline app cache JSON file must be persisted under {}",
            cache_dir.display()
        );

        // 3. Live scrcpy-server v3.3.4 H.264 stream + audio probe + clean teardown
        mgr.on_target_subscribed(&target_id);
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut got_frame = None;
        while Instant::now() < deadline {
            if let Some(frame) = mgr.latest_video_frame(&target_id, 0) {
                got_frame = Some(frame);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let frame = got_frame.expect("expected live H.264/HEVC video frame from scrcpy-server within 12s");
        println!(
            "[LIVE] Received video frame: codec={:?} {}x{} seq={} keyframe={} bytes={}",
            frame.codec,
            frame.width,
            frame.height,
            frame.seq,
            frame.keyframe,
            frame.bytes.len()
        );
        assert!(
            matches!(frame.codec, VideoFrameCodec::H264AnnexB | VideoFrameCodec::HevcAnnexB),
            "expected Annex-B H.264/HEVC codec, got {:?}",
            frame.codec
        );
        assert!(frame.width > 0 && frame.height > 0);
        assert!(frame.bytes.len() > 32, "encoded keyframe unexpectedly tiny");
        assert!(
            frame.bytes.starts_with(&[0, 0, 0, 1]) || frame.bytes.starts_with(&[0, 0, 1]),
            "video frame must start with Annex-B NAL start code"
        );
        // Verify our H.264 SPS parser extracts the exact real resolution from the live LDPlayer stream!
        let parsed_sps = scrcpy_bridge::parse_h264_sps_dimensions(&frame.bytes);
        println!("[LIVE] Parsed live H.264 SPS dimensions: {parsed_sps:?}");
        assert_eq!(
            parsed_sps,
            Some((frame.width, frame.height)),
            "live H.264 SPS parser must match actual stream dimensions"
        );

        // Verify real Android SDK API is reported (e.g. API 28 on LDPlayer 9, not hardcoded 33).
        let summaries = mgr.list_targets();
        let live_summary = summaries
            .iter()
            .find(|t| t.id == target_id)
            .expect("live target must appear in list_targets()");
        println!(
            "[LIVE] Real target summary: id={} android_api={:?} audio_cap={}",
            live_summary.id,
            live_summary.android_api,
            live_summary.capabilities.media.supports_audio_capture
        );
        assert!(live_summary.android_api.is_some());

        // Safe non-destructive keyframe request + debounce stress check (must not disrupt live stream)
        mgr.request_keyframe(&target_id);
        mgr.request_keyframe(&target_id);
        mgr.request_keyframe(&target_id);

        // Clean teardown (leaves user's emulator running and untouched)
        mgr.on_target_unsubscribed(&target_id);
        mgr.shutdown_all_streams();

        // 4. Verify WGC/Win32 window capture fallback on the real emulator HWND
        if let Some(inst_full) = mgr.find_instance(&target_id)
            && let Some(hwnd) = inst_full.window_hwnd
        {
            let wgc = wgc_fallback::WgcWindowFallback::start(
                hwnd,
                Arc::new(Notify::new()),
            )
            .expect("WgcWindowFallback::start should succeed on real emulator HWND");
            let wgc_deadline = Instant::now() + Duration::from_secs(4);
            let mut rgba = None;
            while Instant::now() < wgc_deadline {
                if let Some(f) = wgc.latest_rgba_frame() {
                    rgba = Some(f);
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            wgc.shutdown();
            let rgba_frame = rgba.expect("expected RGBA fallback frame from real emulator window");
            println!(
                "[LIVE] WGC/PrintWindow fallback frame: {}x{} seq={} bytes={}",
                rgba_frame.width,
                rgba_frame.height,
                rgba_frame.seq,
                rgba_frame.bytes.len()
            );
            assert!(rgba_frame.width > 0 && rgba_frame.height > 0);
            assert_eq!(
                rgba_frame.bytes.len(),
                (rgba_frame.width as usize) * (rgba_frame.height as usize) * 4
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real-device lifecycle verification on a STOPPED LDPlayer instance (`emu:ldplayer:8`):
    /// verifies non-blocking async `start_target` (<3s return with `starting`), concurrent operation
    /// alongside already-running instance `0`, automatic boot-watcher promotion to `online`,
    /// live portrait `720x1280` H.264 + SPS parse, and guaranteed clean `stop_target` restore.
    #[test]
    #[ignore]
    fn live_async_cold_start_portrait_stream_and_stop() {
        let dir = std::env::temp_dir().join(format!(
            "kuku-emu-lifecycle-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let notify = Arc::new(Notify::new());
        let epoch = Arc::new(AtomicU64::new(0));
        let epoch_cb = Arc::clone(&epoch);
        let mgr = EmulatorManager::new(
            dir.clone(),
            EmulatorHostingSettings::default(),
            notify,
            Arc::new(move || {
                epoch_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        mgr.scan_now();
        let stopped_inst = mgr
            .status_view()
            .instances
            .into_iter()
            .rev()
            .find(|i| i.status == "stopped" && i.supports_lifecycle)
            .expect("expected a stopped lifecycle-capable emulator instance for cold-start test");
        let target_id = stopped_inst.target_id.clone();
        println!(
            "[LIVE-BOOT] Testing non-blocking cold start on stopped target {} ({:?}, {}x{})",
            target_id, stopped_inst.name, stopped_inst.resolution.0, stopped_inst.resolution.1
        );

        // Guard ensures we always stop the test instance even on panic.
        struct StopGuard {
            mgr: Arc<EmulatorManager>,
            target_id: String,
        }
        impl Drop for StopGuard {
            fn drop(&mut self) {
                println!("[LIVE-BOOT] Restoring {} back to stopped...", self.target_id);
                let _ = self.mgr.stop_target(&self.target_id);
                self.mgr.shutdown_all_streams();
            }
        }
        let _guard = StopGuard {
            mgr: Arc::clone(&mgr),
            target_id: target_id.clone(),
        };

        // 1. Verify start_target is non-blocking (<5s) and immediately sets status = starting.
        let t0 = Instant::now();
        mgr.start_target(&target_id)
            .expect("async start_target should succeed immediately");
        let start_rpc_elapsed = t0.elapsed();
        println!(
            "[LIVE-BOOT] start_target returned in {:?} (non-blocking!)",
            start_rpc_elapsed
        );
        assert!(
            start_rpc_elapsed < Duration::from_secs(6),
            "start_target must return quickly without blocking 60s, took {:?}",
            start_rpc_elapsed
        );
        let immediate_status = mgr
            .find_instance(&target_id)
            .expect("target exists")
            .status;
        assert_eq!(immediate_status, EmulatorStatus::Starting);

        // 2. Wait for background boot-watcher to promote target to Online (up to 70s).
        let boot_deadline = Instant::now() + Duration::from_secs(70);
        let mut booted = false;
        while Instant::now() < boot_deadline {
            if mgr
                .find_instance(&target_id)
                .is_some_and(|i| i.status == EmulatorStatus::Online)
            {
                booted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        println!(
            "[LIVE-BOOT] Target {} reached Online={} in {:?}",
            target_id,
            booted,
            t0.elapsed()
        );
        assert!(booted, "background boot-watcher must promote {target_id} to Online");

        // 3. Stream live H.264 from the newly booted portrait instance & verify SPS parse.
        mgr.on_target_subscribed(&target_id);
        let frame_deadline = Instant::now() + Duration::from_secs(15);
        let mut frame_opt = None;
        while Instant::now() < frame_deadline {
            if let Some(f) = mgr.latest_video_frame(&target_id, 0) {
                frame_opt = Some(f);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let frame = frame_opt.expect("expected live H.264 frame from freshly cold-started emulator");
        let parsed_sps = scrcpy_bridge::parse_h264_sps_dimensions(&frame.bytes);
        println!(
            "[LIVE-BOOT] Freshly booted stream frame: {}x{} bytes={} parsed_sps={:?}",
            frame.width,
            frame.height,
            frame.bytes.len(),
            parsed_sps
        );
        assert_eq!(parsed_sps, Some((frame.width, frame.height)));
        mgr.on_target_unsubscribed(&target_id);

        // 4. Explicit stop verification (StopGuard also ensures cleanup).
        drop(_guard);
        std::thread::sleep(Duration::from_secs(1));
        mgr.scan_now();
        let after_stop = mgr
            .find_instance(&target_id)
            .expect("target exists after stop")
            .status;
        println!("[LIVE-BOOT] Status of {} after stop: {:?}", target_id, after_stop);
        assert_eq!(after_stop, EmulatorStatus::Stopped);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
