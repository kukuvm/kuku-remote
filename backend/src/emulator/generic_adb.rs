//! Fallback provider for Generic ADB emulators (BlueStacks, Nox, MEmu, etc.) and Android Studio AVDs.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::adb_client::{AdbClient, AdbDeviceEntry};
use super::provider::{EmulatorProvider, validate_emulator_exe_path};
use super::types::{
    EmulatorInstance, EmulatorProviderKind, EmulatorStatus, make_emulator_target_id,
    validate_instance_id,
};

#[derive(Debug, Default)]
pub struct GenericAdbProvider;

impl GenericAdbProvider {
    pub fn new() -> Self {
        Self
    }

    /// Finds the Android Studio `emulator.exe` binary if Android SDK is installed.
    pub fn detect_avd_emulator_exe() -> Option<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for env_key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
            if let Ok(v) = std::env::var(env_key)
                && !v.trim().is_empty()
            {
                roots.push(PathBuf::from(v.trim()));
            }
        }
        #[cfg(target_os = "windows")]
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            roots.push(PathBuf::from(local).join("Android").join("Sdk"));
        }
        for root in roots {
            let cand = root.join("emulator").join("emulator.exe");
            if let Some(valid) = validate_emulator_exe_path(&cand) {
                return Some(valid);
            }
        }
        None
    }

    /// Lists configured Android Studio AVD names from `%ANDROID_AVD_HOME%` or `%USERPROFILE%\.android\avd`.
    pub fn discover_avd_names() -> Vec<String> {
        let avd_dir = std::env::var("ANDROID_AVD_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .or_else(|_| std::env::var("HOME"))
                    .ok()
                    .map(|h| PathBuf::from(h).join(".android").join("avd"))
            });
        let Some(dir) = avd_dir else {
            return Vec::new();
        };
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("ini")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                && validate_instance_id(EmulatorProviderKind::Avd, stem).is_ok()
            {
                names.push(stem.to_owned());
            }
        }
        names.sort();
        names
    }

    pub fn is_likely_local_emulator_serial(serial: &str) -> bool {
        let s = serial.trim();
        s.starts_with("emulator-")
            || s.starts_with("127.0.0.1:")
            || s.starts_with("localhost:")
    }

    pub fn parse_port_from_serial(serial: &str) -> Option<u16> {
        let s = serial.trim();
        if let Some(rest) = s.strip_prefix("emulator-") {
            return rest.parse::<u16>().ok().map(|p| p.saturating_add(1));
        }
        if let Some((_, p_str)) = s.rsplit_once(':') {
            return p_str.parse::<u16>().ok();
        }
        None
    }

    pub fn instances_from_adb_devices(
        devices: &[AdbDeviceEntry],
        adb_exe_hint: Option<PathBuf>,
    ) -> Vec<EmulatorInstance> {
        let mut out = Vec::new();
        for dev in devices {
            if !Self::is_likely_local_emulator_serial(&dev.serial) {
                continue;
            }
            if validate_instance_id(EmulatorProviderKind::GenericAdb, &dev.serial).is_err() {
                continue;
            }
            let Ok(target_id) =
                make_emulator_target_id(EmulatorProviderKind::GenericAdb, &dev.serial)
            else {
                continue;
            };
            let is_online = dev.state == "device";
            let status = if is_online {
                EmulatorStatus::Online
            } else {
                EmulatorStatus::Starting
            };
            let label = dev
                .model
                .as_deref()
                .filter(|m| !m.is_empty())
                .map(|m| format!("{} ({})", m.replace('_', " "), dev.serial))
                .unwrap_or_else(|| format!("Android 模拟器 ({})", dev.serial));

            out.push(EmulatorInstance {
                target_id,
                provider: EmulatorProviderKind::GenericAdb,
                instance_id: dev.serial.clone(),
                name: label,
                status,
                resolution: (1280, 720),
                dpi: 320,
                adb_serial: Some(dev.serial.clone()),
                adb_port: Self::parse_port_from_serial(&dev.serial),
                adb_ready: is_online,
                window_hwnd: None,
                pid: None,
                supports_lifecycle: dev.serial.starts_with("emulator-"),
                capture_mode: "scrcpy".to_owned(),
                adb_exe_hint: adb_exe_hint.clone(),
            });
        }
        out
    }

    pub fn discover_with_adb_client(&self, adb: &AdbClient) -> Vec<EmulatorInstance> {
        let mut out = Vec::new();
        let adb_hint = adb.adb_exe_hint().cloned();
        if let Ok(devices) = adb.list_devices() {
            out.extend(Self::instances_from_adb_devices(&devices, adb_hint.clone()));
        }
        // Append stopped Android Studio AVDs if `emulator.exe` exists.
        if Self::detect_avd_emulator_exe().is_some() {
            for avd_name in Self::discover_avd_names() {
                let already_running = out.iter().any(|inst| {
                    inst.adb_serial.as_deref().is_some_and(|ser| {
                        adb.shell(ser, "getprop ro.boot.qemu.avd_name")
                            .ok()
                            .is_some_and(|n| n.trim() == avd_name)
                    })
                });
                if already_running {
                    continue;
                }
                if let Ok(target_id) =
                    make_emulator_target_id(EmulatorProviderKind::Avd, &avd_name)
                {
                    out.push(EmulatorInstance {
                        target_id,
                        provider: EmulatorProviderKind::Avd,
                        instance_id: avd_name.clone(),
                        name: format!("AVD · {avd_name}"),
                        status: EmulatorStatus::Stopped,
                        resolution: (1080, 2400),
                        dpi: 420,
                        adb_serial: None,
                        adb_port: None,
                        adb_ready: false,
                        window_hwnd: None,
                        pid: None,
                        supports_lifecycle: true,
                        capture_mode: "scrcpy".to_owned(),
                        adb_exe_hint: adb_hint.clone(),
                    });
                }
            }
        }
        out
    }

    pub fn start_avd(&self, avd_name: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::Avd, avd_name)?;
        let exe = Self::detect_avd_emulator_exe()
            .ok_or_else(|| "Android Studio emulator.exe not found".to_owned())?;
        let mut cmd = Command::new(&exe);
        cmd.args(["-avd", avd_name.trim(), "-no-snapshot-save"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.spawn()
            .map_err(|e| format!("failed to launch AVD '{avd_name}': {e}"))?;
        Ok(())
    }
}

impl EmulatorProvider for GenericAdbProvider {
    fn kind(&self) -> EmulatorProviderKind {
        EmulatorProviderKind::GenericAdb
    }

    fn detect_installation(&self) -> Option<PathBuf> {
        AdbClient::detect_system_adb_exe().or_else(Self::detect_avd_emulator_exe)
    }

    fn discover_instances(&self) -> Result<Vec<EmulatorInstance>, String> {
        let adb = AdbClient::new(AdbClient::detect_system_adb_exe());
        Ok(self.discover_with_adb_client(&adb))
    }

    fn start_instance(&self, instance_id: &str) -> Result<(), String> {
        self.start_avd(instance_id)
    }

    fn stop_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::GenericAdb, instance_id)?;
        let adb = AdbClient::new(AdbClient::detect_system_adb_exe());
        if instance_id.starts_with("emulator-") {
            let _ = adb.shell(instance_id, "reboot -p");
            return Ok(());
        }
        Err("generic ADB emulator stop requires native provider or AVD serial".into())
    }

    fn restart_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::GenericAdb, instance_id)?;
        let adb = AdbClient::new(AdbClient::detect_system_adb_exe());
        adb.shell(instance_id, "reboot").map(|_| ())
    }
}
