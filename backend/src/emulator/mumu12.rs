//! Native provider for NetEase MuMu Player 12 (`MuMuManager.exe`, supporting both v4 `shell/` and v5 `nx_main/`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::provider::{EmulatorProvider, run_command_with_timeout, validate_emulator_exe_path};
use super::types::{
    EmulatorInstance, EmulatorProviderKind, EmulatorStatus, make_emulator_target_id,
    validate_instance_id,
};

#[derive(Debug, Default)]
pub struct MuMu12Provider;

impl MuMu12Provider {
    pub fn new() -> Self {
        Self
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn candidate_manager_paths_from_root(root: &Path) -> Vec<PathBuf> {
        vec![
            root.join("shell").join("MuMuManager.exe"),
            root.join("nx_main").join("MuMuManager.exe"),
            root.join("MuMuManager.exe"),
        ]
    }

    fn adb_hint_for_manager(mgr_exe: &Path) -> Option<PathBuf> {
        let dir = mgr_exe.parent()?;
        let direct = dir.join("adb.exe");
        if let Some(v) = validate_emulator_exe_path(&direct) {
            return Some(v);
        }
        if let Some(root) = dir.parent() {
            for rel in ["shell\\adb.exe", "nx_main\\adb.exe", "vmonitor\\bin\\adb_server.exe"] {
                if let Some(v) = validate_emulator_exe_path(&root.join(rel)) {
                    return Some(v);
                }
            }
        }
        None
    }

    /// Parses JSON output from `MuMuManager.exe info -v all`.
    /// Handles both multi-instance object map (`{"0": {...}, "1": {...}}`) and single-instance object.
    pub fn parse_info_json(raw: &str, adb_exe_hint: Option<PathBuf>) -> Result<Vec<EmulatorInstance>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let val: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("failed to parse MuMuManager JSON: {e}"))?;

        let mut records: Vec<(Option<String>, &serde_json::Map<String, Value>)> = Vec::new();
        if let Some(obj) = val.as_object() {
            if obj.contains_key("index") || obj.contains_key("is_process_started") || obj.contains_key("adb_port") {
                records.push((None, obj));
            } else {
                for (k, v) in obj {
                    if let Some(inner) = v.as_object() {
                        records.push((Some(k.clone()), inner));
                    }
                }
            }
        } else if let Some(arr) = val.as_array() {
            for item in arr {
                if let Some(inner) = item.as_object() {
                    records.push((None, inner));
                }
            }
        }

        let mut out = Vec::with_capacity(records.len());
        for (key_hint, rec) in records {
            let index_str = rec
                .get("index")
                .and_then(|v| {
                    v.as_u64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_str().map(|s| s.trim().to_owned()))
                })
                .or(key_hint)
                .unwrap_or_default();
            if validate_instance_id(EmulatorProviderKind::MuMu12, &index_str).is_err() {
                continue;
            }
            let idx_num: u16 = index_str.parse::<u16>().unwrap_or(0);
            let target_id = make_emulator_target_id(EmulatorProviderKind::MuMu12, &index_str)?;
            let name = rec
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("MuMu 12 #{index_str}"));

            let is_proc = rec
                .get("is_process_started")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let is_android = rec
                .get("is_android_started")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let player_state = rec
                .get("player_state")
                .and_then(Value::as_str)
                .unwrap_or("");
            let status = if is_android || player_state.eq_ignore_ascii_case("start_finished") {
                EmulatorStatus::Online
            } else if is_proc || player_state.eq_ignore_ascii_case("starting") {
                EmulatorStatus::Starting
            } else {
                EmulatorStatus::Stopped
            };

            let adb_host = rec
                .get("adb_host_ip")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("127.0.0.1");
            let adb_port_raw = rec
                .get("adb_port")
                .and_then(|v| {
                    v.as_u64()
                        .and_then(|n| u16::try_from(n).ok())
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u16>().ok()))
                })
                .filter(|&p| p > 0);
            let adb_port = adb_port_raw.or_else(|| Some(16384u16.saturating_add(idx_num.saturating_mul(32))));
            let adb_serial = adb_port.map(|p| format!("{adb_host}:{p}"));

            let main_wnd = rec
                .get("render_wnd")
                .or_else(|| rec.get("main_wnd"))
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(parse_hwnd_str)))
                .filter(|&h| h > 0)
                .map(|h| h as isize);

            let pid = rec
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 0);

            let width = rec
                .get("width")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1280);
            let height = rec
                .get("height")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(720);
            let dpi = rec
                .get("dpi")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(240);

            out.push(EmulatorInstance {
                target_id,
                provider: EmulatorProviderKind::MuMu12,
                instance_id: index_str,
                name,
                status,
                resolution: (width, height),
                dpi,
                adb_serial,
                adb_port,
                adb_ready: status.is_live() && adb_port.is_some(),
                window_hwnd: main_wnd,
                pid,
                supports_lifecycle: true,
                capture_mode: "scrcpy".to_owned(),
                adb_exe_hint: adb_exe_hint.clone(),
            });
        }
        Ok(out)
    }
}

fn parse_hwnd_str(s: &str) -> Option<i64> {
    let clean = s.trim();
    if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()
    } else {
        clean.parse::<i64>().ok()
    }
}

impl EmulatorProvider for MuMu12Provider {
    fn kind(&self) -> EmulatorProviderKind {
        EmulatorProviderKind::MuMu12
    }

    fn detect_installation(&self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            use super::provider::{WinRegHive, read_win_reg_string};

            let reg_keys = [
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayer-12.0",
                ),
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayer-12.0",
                ),
                (
                    WinRegHive::Hkcu,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayer-12.0",
                ),
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayerGlobal-12.0",
                ),
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayer",
                ),
                (
                    WinRegHive::Hkcu,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MuMuPlayer",
                ),
            ];
            for (hive, key) in reg_keys {
                for val_name in ["InstallLocation", "UninstallString", "DisplayIcon"] {
                    if let Some(raw) = read_win_reg_string(hive, key, val_name) {
                        let p = PathBuf::from(raw.split(',').next().unwrap_or(&raw).trim().trim_matches('"'));
                        let root = if p.is_file() {
                            p.parent().map(Path::to_path_buf).unwrap_or(p)
                        } else {
                            p
                        };
                        for cand in Self::candidate_manager_paths_from_root(&root) {
                            if let Some(valid) = validate_emulator_exe_path(&cand) {
                                return Some(valid);
                            }
                        }
                        if let Some(parent) = root.parent() {
                            for cand in Self::candidate_manager_paths_from_root(parent) {
                                if let Some(valid) = validate_emulator_exe_path(&cand) {
                                    return Some(valid);
                                }
                            }
                        }
                    }
                }
            }

            for drive in ["C", "D", "E", "F"] {
                for sub in [
                    r"Program Files\Netease\MuMuPlayer-12.0",
                    r"Program Files\Netease\MuMu Player 12",
                    r"Program Files\Netease\MuMuPlayerGlobal-12.0",
                    r"Program Files\Netease\MuMuNXMain",
                    r"Netease\MuMuPlayer-12.0",
                ] {
                    let root = PathBuf::from(format!("{drive}:\\{sub}"));
                    for cand in Self::candidate_manager_paths_from_root(&root) {
                        if let Some(valid) = validate_emulator_exe_path(&cand) {
                            return Some(valid);
                        }
                    }
                }
            }
        }
        None
    }

    fn discover_instances(&self) -> Result<Vec<EmulatorInstance>, String> {
        let Some(mgr) = self.detect_installation() else {
            return Ok(Vec::new());
        };
        let adb_hint = Self::adb_hint_for_manager(&mgr);
        let out = run_command_with_timeout(&mgr, &["info", "-v", "all"], Duration::from_secs(6))?;
        if !out.success && out.stdout.trim().is_empty() {
            return Err(format!("MuMuManager info failed: {}", out.stderr.trim()));
        }
        Self::parse_info_json(&out.stdout, adb_hint)
    }

    fn start_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::MuMu12, instance_id)?;
        let mgr = self
            .detect_installation()
            .ok_or_else(|| "MuMu 12 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &mgr,
            &["control", "-v", instance_id.trim(), "launch"],
            Duration::from_secs(15),
        )?;
        if out.success {
            return Ok(());
        }
        // Fallback for older MuMu 12 builds using `api -v <idx> launch_player`
        let fb = run_command_with_timeout(
            &mgr,
            &["api", "-v", instance_id.trim(), "launch_player"],
            Duration::from_secs(15),
        )?;
        if fb.success {
            Ok(())
        } else {
            Err(format!(
                "MuMu 12 launch failed: {} {}",
                out.stderr.trim(),
                fb.stderr.trim()
            ))
        }
    }

    fn stop_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::MuMu12, instance_id)?;
        let mgr = self
            .detect_installation()
            .ok_or_else(|| "MuMu 12 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &mgr,
            &["control", "-v", instance_id.trim(), "shutdown"],
            Duration::from_secs(15),
        )?;
        if out.success {
            return Ok(());
        }
        let fb = run_command_with_timeout(
            &mgr,
            &["api", "-v", instance_id.trim(), "shutdown_player"],
            Duration::from_secs(15),
        )?;
        if fb.success {
            Ok(())
        } else {
            Err(format!(
                "MuMu 12 shutdown failed: {} {}",
                out.stderr.trim(),
                fb.stderr.trim()
            ))
        }
    }

    fn restart_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::MuMu12, instance_id)?;
        let mgr = self
            .detect_installation()
            .ok_or_else(|| "MuMu 12 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &mgr,
            &["control", "-v", instance_id.trim(), "restart"],
            Duration::from_secs(15),
        )?;
        if out.success {
            return Ok(());
        }
        self.stop_instance(instance_id)?;
        std::thread::sleep(Duration::from_millis(1200));
        self.start_instance(instance_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mumu12_multi_instance_json() {
        let sample = r#"{
            "0": {
                "adb_host_ip": "127.0.0.1",
                "adb_port": 16384,
                "index": "0",
                "is_android_started": true,
                "is_process_started": true,
                "main_wnd": "0x001A0B2C",
                "name": "MuMu模拟器12",
                "pid": 14512,
                "player_state": "start_finished"
            },
            "1": {
                "adb_host_ip": "127.0.0.1",
                "adb_port": 16416,
                "index": 1,
                "is_android_started": false,
                "is_process_started": false,
                "name": "小号多开",
                "player_state": "stopped"
            }
        }"#;
        let parsed = MuMu12Provider::parse_info_json(sample, None).unwrap();
        assert_eq!(parsed.len(), 2);
        let i0 = parsed.iter().find(|x| x.instance_id == "0").unwrap();
        assert_eq!(i0.target_id, "emu:mumu:0");
        assert_eq!(i0.status, EmulatorStatus::Online);
        assert_eq!(i0.adb_serial.as_deref(), Some("127.0.0.1:16384"));
        assert_eq!(i0.window_hwnd, Some(0x001A_0B2C));

        let i1 = parsed.iter().find(|x| x.instance_id == "1").unwrap();
        assert_eq!(i1.status, EmulatorStatus::Stopped);
        assert_eq!(i1.name, "小号多开");
    }
}
