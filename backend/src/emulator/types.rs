//! Shared types, target-ID codecs, and validation helpers for local Android emulator hosting.

use std::collections::BTreeMap;
use std::path::PathBuf;

use kuku_proto::{
    KrpExtBag, RemoteNodeKind, RemoteTargetSummary, TargetCapabilities,
};
use serde::{Deserialize, Serialize};

pub const EMULATOR_TARGET_PREFIX: &str = "emu:";

/// Returns `true` when `target_id` belongs to a host-managed local Android emulator.
pub fn is_emulator_target_id(target_id: &str) -> bool {
    target_id.trim().starts_with(EMULATOR_TARGET_PREFIX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmulatorProviderKind {
    MuMu12,
    LdPlayer9,
    Avd,
    GenericAdb,
}

impl EmulatorProviderKind {
    pub fn as_id_segment(self) -> &'static str {
        match self {
            Self::MuMu12 => "mumu",
            Self::LdPlayer9 => "ldplayer",
            Self::Avd => "avd",
            Self::GenericAdb => "adb",
        }
    }

    pub fn ext_provider_name(self) -> &'static str {
        match self {
            Self::MuMu12 => "mumu12",
            Self::LdPlayer9 => "ldplayer9",
            Self::Avd => "avd",
            Self::GenericAdb => "adb",
        }
    }

    pub fn display_brand(self) -> &'static str {
        match self {
            Self::MuMu12 => "MuMu 12",
            Self::LdPlayer9 => "LDPlayer 9",
            Self::Avd => "Android AVD",
            Self::GenericAdb => "ADB",
        }
    }

    pub fn from_id_segment(seg: &str) -> Option<Self> {
        match seg.trim().to_ascii_lowercase().as_str() {
            "mumu" | "mumu12" => Some(Self::MuMu12),
            "ldplayer" | "ldplayer9" => Some(Self::LdPlayer9),
            "avd" => Some(Self::Avd),
            "adb" | "generic_adb" => Some(Self::GenericAdb),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmulatorStatus {
    Stopped,
    Starting,
    Online,
    Stopping,
    Failed,
}

impl EmulatorStatus {
    pub fn as_protocol_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Online => "online",
            Self::Stopping => "stopping",
            Self::Failed => "failed",
        }
    }

    pub fn is_live(self) -> bool {
        matches!(self, Self::Online)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorInstance {
    pub target_id: String,
    pub provider: EmulatorProviderKind,
    pub instance_id: String,
    pub name: String,
    pub status: EmulatorStatus,
    pub resolution: (u32, u32),
    pub dpi: u32,
    pub adb_serial: Option<String>,
    pub adb_port: Option<u16>,
    pub adb_ready: bool,
    pub window_hwnd: Option<isize>,
    pub pid: Option<u32>,
    pub supports_lifecycle: bool,
    pub capture_mode: String,
    pub adb_exe_hint: Option<PathBuf>,
}

impl EmulatorInstance {
    pub fn to_target_summary(&self) -> RemoteTargetSummary {
        self.to_target_summary_with_sdk(None)
    }

    pub fn to_target_summary_with_sdk(&self, sdk_api: Option<u32>) -> RemoteTargetSummary {
        let is_wgc_fallback = self.capture_mode == "wgc_fallback";
        let resolved_api = sdk_api.unwrap_or(match self.provider {
            EmulatorProviderKind::LdPlayer9 => 28,
            EmulatorProviderKind::MuMu12 => 32,
            EmulatorProviderKind::Avd | EmulatorProviderKind::GenericAdb => 30,
        });
        let mut caps = TargetCapabilities::for_physical_android_phone(60);
        caps.node_kind = RemoteNodeKind::KukuVmInstance;
        // scrcpy audio forwarding requires Android 11+ (API 30+).
        caps.media.supports_audio_capture = !is_wgc_fallback && resolved_api >= 30;
        caps.input.multitouch_slots = if is_wgc_fallback { 0 } else { 10 };
        caps.input.hid_keyboard = true;
        if let Some(ref mut android) = caps.android {
            android.supports_vm_lifecycle = self.supports_lifecycle;
            android.supports_vm_hardware_ctl = false;
            android.launch_package = self.adb_ready || self.supports_lifecycle;
            android.silent_apk_install = true;
            android.supports_amoled_blackout_keepawake = false;
        }
        let _ = caps.ext.insert_checked(
            "emulator_provider",
            serde_json::Value::String(self.provider.ext_provider_name().to_owned()),
        );
        let _ = caps.ext.insert_checked(
            "emulator_brand",
            serde_json::Value::String(self.provider.display_brand().to_owned()),
        );
        let _ = caps.ext.insert_checked(
            "emulator_instance_id",
            serde_json::Value::String(self.instance_id.clone()),
        );
        let _ = caps.ext.insert_checked(
            "emulator_capture_mode",
            serde_json::Value::String(self.capture_mode.clone()),
        );
        let _ = caps.ext.insert_checked(
            "emulator_adb_ready",
            serde_json::Value::Bool(self.adb_ready),
        );
        let _ = caps.ext.insert_checked(
            "emulator_supports_concurrent",
            serde_json::Value::Bool(true),
        );
        let _ = caps.ext.insert_checked(
            "emulator_supports_restart",
            serde_json::Value::Bool(self.supports_lifecycle),
        );

        RemoteTargetSummary {
            id: self.target_id.clone(),
            name: self.name.clone(),
            status: self.status.as_protocol_str().to_owned(),
            resolution: if self.resolution.0 > 0 && self.resolution.1 > 0 {
                self.resolution
            } else {
                (1280, 720)
            },
            refresh_rate: 60,
            android_api: Some(resolved_api),
            capabilities: caps,
            battery_percent: None,
        }
    }
}

/// Persisted host-side emulator hosting policy settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorHostingSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allow_guest_control: bool,
    #[serde(default)]
    pub hidden_target_ids: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl Default for EmulatorHostingSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_guest_control: false,
            hidden_target_ids: Vec::new(),
        }
    }
}

/// UI view returned to desktop SettingsCenterView for managing local hosted emulators.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorInstanceView {
    pub target_id: String,
    pub provider: String,
    pub brand: String,
    pub instance_id: String,
    pub name: String,
    pub status: String,
    pub resolution: (u32, u32),
    pub adb_serial: Option<String>,
    pub adb_ready: bool,
    pub capture_mode: String,
    pub hidden: bool,
    pub supports_lifecycle: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorHostingStatusView {
    pub supported: bool,
    pub enabled: bool,
    pub allow_guest_control: bool,
    pub detected_providers: Vec<String>,
    pub adb_available: bool,
    pub instances: Vec<EmulatorInstanceView>,
    pub last_scan_at_ms: u64,
    pub last_error: Option<String>,
}

/// Constructs a canonical validated emulator target ID: `emu:<provider>:<instance_id>`.
pub fn make_emulator_target_id(provider: EmulatorProviderKind, instance_id: &str) -> Result<String, String> {
    validate_instance_id(provider, instance_id)?;
    Ok(format!(
        "{EMULATOR_TARGET_PREFIX}{}:{}",
        provider.as_id_segment(),
        instance_id.trim()
    ))
}

/// Parses `emu:<provider>:<instance_id>` and strictly validates both segments.
pub fn parse_emulator_target_id(target_id: &str) -> Result<(EmulatorProviderKind, String), String> {
    let trimmed = target_id.trim();
    let Some(rest) = trimmed.strip_prefix(EMULATOR_TARGET_PREFIX) else {
        return Err(format!("not an emulator target id: {target_id}"));
    };
    let Some((prov_seg, inst_seg)) = rest.split_once(':') else {
        return Err(format!("malformed emulator target id: {target_id}"));
    };
    let provider = EmulatorProviderKind::from_id_segment(prov_seg)
        .ok_or_else(|| format!("unknown emulator provider: {prov_seg}"))?;
    validate_instance_id(provider, inst_seg)?;
    Ok((provider, inst_seg.trim().to_owned()))
}

/// Strict allowlist validation on `instance_id` to prevent CLI flag or path injection.
pub fn validate_instance_id(provider: EmulatorProviderKind, instance_id: &str) -> Result<(), String> {
    let s = instance_id.trim();
    if s.is_empty() || s.len() > 64 {
        return Err("INVALID_ARGUMENT: invalid emulator instance_id length".into());
    }
    if s.starts_with('-') || s.contains("..") {
        return Err("INVALID_ARGUMENT: unsafe emulator instance_id".into());
    }
    match provider {
        EmulatorProviderKind::MuMu12 | EmulatorProviderKind::LdPlayer9 => {
            if s.len() > 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!(
                    "INVALID_ARGUMENT: numeric emulator index required, got '{s}'"
                ));
            }
        }
        EmulatorProviderKind::Avd | EmulatorProviderKind::GenericAdb => {
            if !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
            {
                return Err(format!(
                    "INVALID_ARGUMENT: unsafe characters in emulator instance_id '{s}'"
                ));
            }
        }
    }
    Ok(())
}

/// Strict Android package name validation (e.g. `com.example.game_1`).
pub fn validate_android_package_name(pkg: &str) -> Result<String, String> {
    let s = pkg.trim();
    if s.len() < 3 || s.len() > 192 || !s.contains('.') {
        return Err(format!("INVALID_ARGUMENT: invalid Android package name '{pkg}'"));
    }
    for seg in s.split('.') {
        let mut bytes = seg.bytes();
        let Some(first) = bytes.next() else {
            return Err(format!("INVALID_ARGUMENT: empty segment in package name '{pkg}'"));
        };
        if !first.is_ascii_alphabetic() {
            return Err(format!("INVALID_ARGUMENT: invalid package segment '{seg}'"));
        }
        if !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("INVALID_ARGUMENT: illegal char in package segment '{seg}'"));
        }
    }
    Ok(s.to_owned())
}

/// Strict ADB serial validation (e.g. `emulator-5554` or `127.0.0.1:16384`).
pub fn validate_adb_serial(serial: &str) -> Result<String, String> {
    let s = serial.trim();
    if s.is_empty() || s.len() > 64 || s.starts_with('-') {
        return Err(format!("INVALID_ARGUMENT: invalid ADB serial '{serial}'"));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'_'))
    {
        return Err(format!("INVALID_ARGUMENT: unsafe chars in ADB serial '{serial}'"));
    }
    Ok(s.to_owned())
}

/// Decodes CLI stdout bytes from Windows emulator tools (`ldconsole.exe` outputs CP_ACP/GBK on
/// Chinese Windows whereas `MuMuManager.exe` outputs UTF-8).
pub fn decode_cli_output(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_owned();
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(decoded) = decode_windows_acp(bytes) {
            return decoded;
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(target_os = "windows")]
fn decode_windows_acp(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let len = i32::try_from(bytes.len()).ok()?;
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }
    const CP_ACP: u32 = 0;
    let wide_len = unsafe {
        MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0)
    };
    if wide_len <= 0 {
        return None;
    }
    let mut wide = vec![0u16; wide_len as usize];
    let written = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            0,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            wide_len,
        )
    };
    if written <= 0 {
        return None;
    }
    String::from_utf16(&wide[..written as usize]).ok()
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Normalizes a map of discovered instances for deterministic ordering (by provider priority, then instance_id).
pub fn sort_instances(list: &mut [EmulatorInstance]) {
    list.sort_by(|a, b| {
        let rank = |p: EmulatorProviderKind| match p {
            EmulatorProviderKind::MuMu12 => 0u8,
            EmulatorProviderKind::LdPlayer9 => 1u8,
            EmulatorProviderKind::Avd => 2u8,
            EmulatorProviderKind::GenericAdb => 3u8,
        };
        rank(a.provider)
            .cmp(&rank(b.provider))
            .then_with(|| {
                let na = a.instance_id.parse::<u32>().ok();
                let nb = b.instance_id.parse::<u32>().ok();
                match (na, nb) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    _ => a.instance_id.cmp(&b.instance_id),
                }
            })
            .then_with(|| a.target_id.cmp(&b.target_id))
    });
}

#[allow(dead_code)]
pub fn metadata_map_to_ext(map: BTreeMap<String, String>) -> KrpExtBag {
    let mut ext = KrpExtBag::new();
    for (k, v) in map {
        let _ = ext.insert_checked(k, serde_json::Value::String(v));
    }
    ext
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_id_roundtrip_and_rejection() {
        let tid = make_emulator_target_id(EmulatorProviderKind::MuMu12, "0").unwrap();
        assert_eq!(tid, "emu:mumu:0");
        assert!(is_emulator_target_id(&tid));
        let (prov, id) = parse_emulator_target_id(&tid).unwrap();
        assert_eq!(prov, EmulatorProviderKind::MuMu12);
        assert_eq!(id, "0");

        // Reject shell/flag/path injection attempts
        assert!(make_emulator_target_id(EmulatorProviderKind::MuMu12, "0 && calc").is_err());
        assert!(make_emulator_target_id(EmulatorProviderKind::LdPlayer9, "-1").is_err());
        assert!(make_emulator_target_id(EmulatorProviderKind::Avd, "../evil").is_err());
        assert!(make_emulator_target_id(EmulatorProviderKind::GenericAdb, "foo;bar").is_err());
        assert!(!is_emulator_target_id("display-0"));
    }

    #[test]
    fn android_package_validation() {
        assert!(validate_android_package_name("com.netease.mumu.launcher").is_ok());
        assert!(validate_android_package_name("com.tencent.tmgp.sgame").is_ok());
        assert!(validate_android_package_name("com.bad;rm -rf /").is_err());
        assert!(validate_android_package_name("nodot").is_err());
        assert!(validate_android_package_name("com..empty").is_err());
    }
}
