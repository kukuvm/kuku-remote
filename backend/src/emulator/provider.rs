//! Pluggable `EmulatorProvider` trait, safe executable validation, and bounded subprocess runner.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::types::{EmulatorInstance, EmulatorProviderKind, decode_cli_output, sort_instances};

/// Pluggable backend provider for discovering and controlling a family of local Android emulators.
pub trait EmulatorProvider: Send + Sync {
    fn kind(&self) -> EmulatorProviderKind;

    /// Returns the validated CLI executable path if this emulator family is installed on this host.
    fn detect_installation(&self) -> Option<PathBuf>;

    /// Discovers all configured/running emulator instances for this provider.
    fn discover_instances(&self) -> Result<Vec<EmulatorInstance>, String>;

    fn start_instance(&self, instance_id: &str) -> Result<(), String>;
    fn stop_instance(&self, instance_id: &str) -> Result<(), String>;
    fn restart_instance(&self, instance_id: &str) -> Result<(), String>;
}

/// Validates that a registry- or path-discovered emulator binary is a regular, non-symlink `.exe`
/// outside world-writable temp folders before we ever execute it.
pub fn validate_emulator_exe_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    #[cfg(target_os = "windows")]
    {
        let ext_ok = canonical
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !ext_ok {
            return None;
        }
    }
    let temp_dir = std::env::temp_dir();
    if let Ok(canon_temp) = std::fs::canonicalize(&temp_dir)
        && canonical.starts_with(&canon_temp)
    {
        return None;
    }
    Some(canonical)
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs an executable directly via argv (NEVER through `cmd.exe`/`sh`) with `CREATE_NO_WINDOW`
/// on Windows and enforces a hard wall-clock timeout so wedged emulator CLIs never stall the host.
pub fn run_command_with_timeout(
    exe: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(parent) = exe.parent() {
        cmd.current_dir(parent);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", exe.display()))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(r) = stdout_pipe {
            let _ = r.take(2 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(r) = stderr_pipe {
            let _ = r.take(512 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!(
                        "command {} timed out after {}ms",
                        exe.display(),
                        timeout.as_millis()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err(format!("wait failed for {}: {e}", exe.display()));
            }
        }
    };

    let stdout_bytes = out_thread.join().unwrap_or_default();
    let stderr_bytes = err_thread.join().unwrap_or_default();
    Ok(CommandOutput {
        success: status.success(),
        exit_code: status.code(),
        stdout: decode_cli_output(&stdout_bytes),
        stderr: decode_cli_output(&stderr_bytes),
    })
}

/// Reads a Windows Registry string value (`REG_SZ` / `REG_EXPAND_SZ`) safely using `windows` crate.
#[cfg(target_os = "windows")]
pub fn read_win_reg_string(hive: WinRegHive, subkey: &str, value_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    let root: HKEY = match hive {
        WinRegHive::Hkcu => HKEY_CURRENT_USER,
        WinRegHive::Hklm => HKEY_LOCAL_MACHINE,
    };
    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let val_w: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut hkey = HKEY::default();
    let open_err = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if open_err.is_err() {
        return None;
    }

    let mut val_type = REG_VALUE_TYPE(0);
    let mut byte_len: u32 = 0;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        )
    };
    if q1.is_err() || byte_len == 0 || byte_len > 32_768 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }
    if val_type != REG_SZ && val_type != REG_EXPAND_SZ {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u8; byte_len as usize];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if q2.is_err() {
        return None;
    }

    let wide: Vec<u16> = buf[..byte_len as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&ch| ch != 0)
        .collect();
    let s = String::from_utf16(&wide).ok()?;
    let trimmed = s.trim().trim_matches('"').trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy)]
pub enum WinRegHive {
    Hkcu,
    Hklm,
}

/// Aggregates discovery output across native providers and generic ADB fallback, deduplicating any
/// ADB serial or local loopback port already owned by a native provider (e.g. MuMu / LDPlayer).
pub fn aggregate_and_deduplicate_instances(
    native_instances: Vec<EmulatorInstance>,
    fallback_instances: Vec<EmulatorInstance>,
) -> Vec<EmulatorInstance> {
    let mut claimed_serials: HashSet<String> = HashSet::new();
    let mut claimed_ports: HashSet<u16> = HashSet::new();
    let mut out = Vec::with_capacity(native_instances.len() + fallback_instances.len());

    for inst in native_instances {
        if let Some(ref s) = inst.adb_serial {
            claimed_serials.insert(s.to_ascii_lowercase());
        }
        if let Some(port) = inst.adb_port {
            claimed_ports.insert(port);
            claimed_serials.insert(format!("127.0.0.1:{port}"));
            if port >= 5555 && port % 2 == 1 {
                claimed_serials.insert(format!("emulator-{}", port - 1));
            }
        }
        out.push(inst);
    }

    for fb in fallback_instances {
        let serial_taken = fb
            .adb_serial
            .as_ref()
            .is_some_and(|s| claimed_serials.contains(&s.to_ascii_lowercase()));
        let port_taken = fb.adb_port.is_some_and(|p| claimed_ports.contains(&p));
        if serial_taken || port_taken {
            continue;
        }
        if let Some(ref s) = fb.adb_serial {
            claimed_serials.insert(s.to_ascii_lowercase());
        }
        if let Some(p) = fb.adb_port {
            claimed_ports.insert(p);
        }
        out.push(fb);
    }

    sort_instances(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::types::EmulatorStatus;

    #[test]
    fn deduplicates_ldplayer_and_generic_adb_by_port_and_serial() {
        let ld = EmulatorInstance {
            target_id: "emu:ldplayer:0".into(),
            provider: EmulatorProviderKind::LdPlayer9,
            instance_id: "0".into(),
            name: "雷电模拟器".into(),
            status: EmulatorStatus::Online,
            resolution: (1280, 720),
            dpi: 240,
            adb_serial: Some("emulator-5554".into()),
            adb_port: Some(5555),
            adb_ready: true,
            window_hwnd: Some(132858),
            pid: Some(29772),
            supports_lifecycle: true,
            capture_mode: "scrcpy".into(),
            adb_exe_hint: None,
        };
        let dup_adb = EmulatorInstance {
            target_id: "emu:adb:emulator-5554".into(),
            provider: EmulatorProviderKind::GenericAdb,
            instance_id: "emulator-5554".into(),
            name: "emulator-5554".into(),
            status: EmulatorStatus::Online,
            resolution: (1280, 720),
            dpi: 240,
            adb_serial: Some("emulator-5554".into()),
            adb_port: Some(5555),
            adb_ready: true,
            window_hwnd: None,
            pid: None,
            supports_lifecycle: false,
            capture_mode: "scrcpy".into(),
            adb_exe_hint: None,
        };
        let other_adb = EmulatorInstance {
            target_id: "emu:adb:127.0.0.1:5575".into(),
            provider: EmulatorProviderKind::GenericAdb,
            instance_id: "127.0.0.1:5575".into(),
            name: "BlueStacks".into(),
            status: EmulatorStatus::Online,
            resolution: (1920, 1080),
            dpi: 320,
            adb_serial: Some("127.0.0.1:5575".into()),
            adb_port: Some(5575),
            adb_ready: true,
            window_hwnd: None,
            pid: None,
            supports_lifecycle: false,
            capture_mode: "scrcpy".into(),
            adb_exe_hint: None,
        };
        let merged = aggregate_and_deduplicate_instances(vec![ld], vec![dup_adb, other_adb]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].target_id, "emu:ldplayer:0");
        assert_eq!(merged[1].target_id, "emu:adb:127.0.0.1:5575");
    }
}
