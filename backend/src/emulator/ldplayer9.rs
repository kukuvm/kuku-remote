//! Native provider for LDPlayer 9 (雷电模拟器 9, via `ldconsole.exe` / `dnconsole.exe`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::provider::{EmulatorProvider, run_command_with_timeout, validate_emulator_exe_path};
use super::types::{
    EmulatorInstance, EmulatorProviderKind, EmulatorStatus, make_emulator_target_id,
    validate_instance_id,
};

#[derive(Debug, Default)]
pub struct LdPlayer9Provider;

impl LdPlayer9Provider {
    pub fn new() -> Self {
        Self
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn candidate_console_paths_from_root(root: &Path) -> Vec<PathBuf> {
        vec![root.join("ldconsole.exe"), root.join("dnconsole.exe")]
    }

    fn adb_hint_for_console(console_exe: &Path) -> Option<PathBuf> {
        let dir = console_exe.parent()?;
        validate_emulator_exe_path(&dir.join("adb.exe"))
    }

    /// Parses CSV lines returned by `ldconsole.exe list2`:
    /// `index,title,top_hwnd,bind_hwnd,is_running,pid,vbox_pid,width,height,dpi`
    pub fn parse_list2_output(raw: &str, adb_exe_hint: Option<PathBuf>) -> Vec<EmulatorInstance> {
        let mut out = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 10 {
                continue;
            }
            let index_str = cols[0].trim();
            if validate_instance_id(EmulatorProviderKind::LdPlayer9, index_str).is_err() {
                continue;
            }
            let Ok(idx_num) = index_str.parse::<u16>() else {
                continue;
            };
            let Ok(target_id) = make_emulator_target_id(EmulatorProviderKind::LdPlayer9, index_str)
            else {
                continue;
            };
            // Instance title might itself contain commas if user renamed it; join middle fields when cols > 10.
            let extra = cols.len() - 10;
            let title_raw = cols[1..=1 + extra].join(",");
            let name = if title_raw.trim().is_empty() {
                format!("雷电模拟器 #{index_str}")
            } else {
                title_raw.trim().to_owned()
            };
            let tail = &cols[2 + extra..];
            let top_hwnd = tail[0].trim().parse::<isize>().ok().filter(|&h| h > 0);
            let bind_hwnd = tail[1].trim().parse::<isize>().ok().filter(|&h| h > 0);
            let running_flag = tail[2].trim().parse::<i32>().unwrap_or(0);
            let pid = tail[3].trim().parse::<i64>().ok().filter(|&p| p > 0).map(|p| p as u32);
            let vbox_pid = tail[4].trim().parse::<i64>().ok().filter(|&p| p > 0).map(|p| p as u32);
            let width = tail[5].trim().parse::<u32>().unwrap_or(1280).max(160);
            let height = tail[6].trim().parse::<u32>().unwrap_or(720).max(160);
            let dpi = tail[7].trim().parse::<u32>().unwrap_or(240);

            let status = if running_flag == 1 {
                EmulatorStatus::Online
            } else if pid.is_some() || vbox_pid.is_some() {
                EmulatorStatus::Starting
            } else {
                EmulatorStatus::Stopped
            };

            // LDPlayer 9 standard ADB mapping: console port = 5554 + 2*idx, adb port = 5555 + 2*idx.
            let console_port = 5554u16.saturating_add(idx_num.saturating_mul(2));
            let adb_port = 5555u16.saturating_add(idx_num.saturating_mul(2));
            let adb_serial = format!("emulator-{console_port}");

            out.push(EmulatorInstance {
                target_id,
                provider: EmulatorProviderKind::LdPlayer9,
                instance_id: index_str.to_owned(),
                name,
                status,
                resolution: (width, height),
                dpi,
                adb_serial: Some(adb_serial),
                adb_port: Some(adb_port),
                adb_ready: status.is_live(),
                window_hwnd: bind_hwnd.or(top_hwnd),
                pid,
                supports_lifecycle: true,
                capture_mode: "scrcpy".to_owned(),
                adb_exe_hint: adb_exe_hint.clone(),
            });
        }
        out
    }
}

impl EmulatorProvider for LdPlayer9Provider {
    fn kind(&self) -> EmulatorProviderKind {
        EmulatorProviderKind::LdPlayer9
    }

    fn detect_installation(&self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            use super::provider::{WinRegHive, read_win_reg_string};

            let reg_keys = [
                (WinRegHive::Hkcu, r"Software\leidian\ldplayer9", "InstallDir"),
                (WinRegHive::Hklm, r"SOFTWARE\leidian\ldplayer9", "InstallDir"),
                (WinRegHive::Hkcu, r"Software\XuanZhi\LDPlayer9", "InstallDir"),
                (WinRegHive::Hklm, r"SOFTWARE\XuanZhi\LDPlayer9", "InstallDir"),
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\LDPlayer9",
                    "InstallLocation",
                ),
                (
                    WinRegHive::Hklm,
                    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\LDPlayer9",
                    "InstallLocation",
                ),
            ];
            for (hive, key, val_name) in reg_keys {
                if let Some(dir) = read_win_reg_string(hive, key, val_name) {
                    let root = PathBuf::from(dir);
                    for cand in Self::candidate_console_paths_from_root(&root) {
                        if let Some(valid) = validate_emulator_exe_path(&cand) {
                            return Some(valid);
                        }
                    }
                }
            }

            for drive in ["C", "D", "E", "F"] {
                for sub in [
                    r"LDPlayer\LDPlayer9",
                    r"Program Files\LDPlayer9",
                    r"leidian\LDPlayer9",
                ] {
                    let root = PathBuf::from(format!("{drive}:\\{sub}"));
                    for cand in Self::candidate_console_paths_from_root(&root) {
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
        let Some(console) = self.detect_installation() else {
            return Ok(Vec::new());
        };
        let adb_hint = Self::adb_hint_for_console(&console);
        let out = run_command_with_timeout(&console, &["list2"], Duration::from_secs(6))?;
        if !out.success && out.stdout.trim().is_empty() {
            return Err(format!("ldconsole list2 failed: {}", out.stderr.trim()));
        }
        Ok(Self::parse_list2_output(&out.stdout, adb_hint))
    }

    fn start_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::LdPlayer9, instance_id)?;
        let console = self
            .detect_installation()
            .ok_or_else(|| "LDPlayer 9 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &console,
            &["launch", "--index", instance_id.trim()],
            Duration::from_secs(15),
        )?;
        if out.success {
            Ok(())
        } else {
            Err(format!("ldconsole launch failed: {}", out.stderr.trim()))
        }
    }

    fn stop_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::LdPlayer9, instance_id)?;
        let console = self
            .detect_installation()
            .ok_or_else(|| "LDPlayer 9 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &console,
            &["quit", "--index", instance_id.trim()],
            Duration::from_secs(15),
        )?;
        if out.success {
            Ok(())
        } else {
            Err(format!("ldconsole quit failed: {}", out.stderr.trim()))
        }
    }

    fn restart_instance(&self, instance_id: &str) -> Result<(), String> {
        validate_instance_id(EmulatorProviderKind::LdPlayer9, instance_id)?;
        let console = self
            .detect_installation()
            .ok_or_else(|| "LDPlayer 9 installation not found".to_owned())?;
        let out = run_command_with_timeout(
            &console,
            &["reboot", "--index", instance_id.trim()],
            Duration::from_secs(15),
        )?;
        if out.success {
            Ok(())
        } else {
            Err(format!("ldconsole reboot failed: {}", out.stderr.trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ldplayer9_list2_csv() {
        let sample = "\
0,79区,132858,132846,1,29772,4372,1280,720,240\r\n\
1,79区-1,0,0,0,-1,-1,720,1280,320\r\n\
2,带,逗号的名字,0,0,0,-1,-1,1080,1920,480\r\n";
        let list = LdPlayer9Provider::parse_list2_output(sample, None);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].target_id, "emu:ldplayer:0");
        assert_eq!(list[0].name, "79区");
        assert_eq!(list[0].status, EmulatorStatus::Online);
        assert_eq!(list[0].adb_serial.as_deref(), Some("emulator-5554"));
        assert_eq!(list[0].adb_port, Some(5555));
        assert_eq!(list[0].window_hwnd, Some(132846));
        assert_eq!(list[0].resolution, (1280, 720));

        assert_eq!(list[1].status, EmulatorStatus::Stopped);
        assert_eq!(list[1].adb_serial.as_deref(), Some("emulator-5556"));
        assert_eq!(list[1].adb_port, Some(5557));

        assert_eq!(list[2].name, "带,逗号的名字");
        assert_eq!(list[2].resolution, (1080, 1920));
    }
}
