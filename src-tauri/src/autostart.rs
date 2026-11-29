//! Cross-platform OS Launch-at-Login (`开机自动启动`) manager for `KuKu Remote`.
//!
//! - **macOS**: User `LaunchAgent` plist at `~/Library/LaunchAgents/com.kukuvm.remote.autostart.plist`
//!   (works reliably with persistent local self-signed certificates as well as Developer ID).
//! - **Windows**: Current-user registry entry `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\KuKuRemote`
//!   (zero UAC elevation required; integrates natively with Windows Startup Apps).
//! - **Linux**: XDG Autostart entry at `~/.config/autostart/com.kukuvm.remote.desktop`.

use std::fs;
use std::path::Path;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::path::PathBuf;

pub const MACOS_LAUNCH_AGENT_LABEL: &str = "com.kukuvm.remote.autostart";

pub fn format_macos_launch_agent_plist(exe_path: &str) -> String {
    let escaped = exe_path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{MACOS_LAUNCH_AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{escaped}</string>
    <string>--autostart</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    )
}

pub fn format_linux_autostart_desktop(exe_path: &str) -> String {
    let escaped = exe_path.replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName=KuKu Remote\nComment=KuKu Remote Background Host & Controller\nExec=\"{escaped}\" --autostart\nTerminal=false\nStartupNotify=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub fn normalize_windows_exe_path(raw: &str) -> String {
    raw.strip_prefix(r"\\?\").unwrap_or(raw).to_owned()
}

#[allow(dead_code)]
fn current_executable_string() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("unable to locate executable: {e}"))?;
    let resolved = fs::canonicalize(&exe).unwrap_or(exe);
    let raw = resolved.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    {
        return Ok(normalize_windows_exe_path(&raw));
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(raw)
    }
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(
        home.join("Library/LaunchAgents")
            .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist")),
    )
}

#[cfg(target_os = "linux")]
fn linux_desktop_path() -> Option<PathBuf> {
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config_root.join("autostart/com.kukuvm.remote.desktop"))
}

#[allow(dead_code)]
fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::remove_file(path).map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
mod win_reg {
    use std::ffi::c_void;
    use std::ptr;

    const HKEY_CURRENT_USER: *mut c_void = 0x8000_0001usize as *mut c_void;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            hkey: *mut c_void,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut *mut c_void,
        ) -> i32;
        fn RegCreateKeyExW(
            hkey: *mut c_void,
            sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            options: u32,
            sam_desired: u32,
            security_attributes: *const c_void,
            phk_result: *mut *mut c_void,
            disposition: *mut u32,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: *mut c_void,
            value_name: *const u16,
            reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: *mut c_void,
            value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(hkey: *mut c_void, value_name: *const u16) -> i32;
        fn RegCloseKey(hkey: *mut c_void) -> i32;
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn query_run_entry_exists() -> bool {
        let subkey = wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let val_name = wide_null("KuKuRemote");
        unsafe {
            let mut hkey: *mut c_void = ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            ) != ERROR_SUCCESS
            {
                return false;
            }
            let mut reg_type: u32 = 0;
            let mut cb_data: u32 = 0;
            let st = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                ptr::null_mut(),
                &mut reg_type,
                ptr::null_mut(),
                &mut cb_data,
            );
            let _ = RegCloseKey(hkey);
            st == ERROR_SUCCESS && cb_data > 2
        }
    }

    pub fn set_run_entry(cmd_val: Option<&str>) -> Result<bool, String> {
        let subkey = wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let val_name = wide_null("KuKuRemote");
        unsafe {
            let mut hkey: *mut c_void = ptr::null_mut();
            let open_st = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            );
            if open_st != ERROR_SUCCESS {
                return Err(format!("failed to open HKCU Run registry key (code {open_st})"));
            }
            let res = match cmd_val {
                Some(cmd) => {
                    let wide = wide_null(cmd);
                    let st = RegSetValueExW(
                        hkey,
                        val_name.as_ptr(),
                        0,
                        REG_SZ,
                        wide.as_ptr() as *const u8,
                        (wide.len() * 2) as u32,
                    );
                    if st == ERROR_SUCCESS {
                        Ok(true)
                    } else {
                        Err(format!("failed to register Windows autostart (code {st})"))
                    }
                }
                None => {
                    let st = RegDeleteValueW(hkey, val_name.as_ptr());
                    if st == ERROR_SUCCESS || st == ERROR_FILE_NOT_FOUND {
                        Ok(false)
                    } else {
                        Err(format!("failed to remove Windows autostart (code {st})"))
                    }
                }
            };
            let _ = RegCloseKey(hkey);
            res
        }
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        return macos_plist_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .is_some_and(|raw| raw.contains("<key>RunAtLoad</key>") && raw.contains("<true/>"));
    }
    #[cfg(target_os = "linux")]
    {
        return linux_desktop_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .is_some_and(|raw| !raw.contains("X-GNOME-Autostart-enabled=false") && !raw.contains("Hidden=true"));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let task_exists = std::process::Command::new("schtasks")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/Query", "/TN", "KuKuRemoteAutostart"])
            .output()
            .is_ok_and(|o| o.status.success());
        return task_exists || win_reg::query_run_entry_exists();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let plist = macos_plist_path().ok_or_else(|| "HOME directory unavailable".to_owned())?;
        if enabled {
            if let Some(parent) = plist.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create LaunchAgents directory: {e}"))?;
            }
            let exe = current_executable_string()?;
            let content = format_macos_launch_agent_plist(&exe);
            fs::write(&plist, content)
                .map_err(|e| format!("failed to write LaunchAgent plist: {e}"))?;
            Ok(true)
        } else {
            remove_file_if_exists(&plist)?;
            Ok(false)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let desktop = linux_desktop_path().ok_or_else(|| "XDG config directory unavailable".to_owned())?;
        if enabled {
            if let Some(parent) = desktop.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create autostart directory: {e}"))?;
            }
            let exe = current_executable_string()?;
            let content = format_linux_autostart_desktop(&exe);
            fs::write(&desktop, content)
                .map_err(|e| format!("failed to write XDG autostart file: {e}"))?;
            Ok(true)
        } else {
            remove_file_if_exists(&desktop)?;
            Ok(false)
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if enabled {
            let exe = current_executable_string()?;
            let cmd_val = format!("\"{exe}\" --autostart");
            // Register highest-privilege Scheduled Task so `requireAdministrator` binary launches
            // silently at Windows logon without UAC prompts or Run-key suppression!
            let task_ok = std::process::Command::new("schtasks")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "/Create",
                    "/TN",
                    "KuKuRemoteAutostart",
                    "/TR",
                    &cmd_val,
                    "/SC",
                    "ONLOGON",
                    "/RL",
                    "HIGHEST",
                    "/F",
                ])
                .output()
                .is_ok_and(|o| o.status.success());
            if task_ok {
                let _ = win_reg::set_run_entry(None);
                Ok(true)
            } else {
                win_reg::set_run_entry(Some(&cmd_val))
            }
        } else {
            let _ = std::process::Command::new("schtasks")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["/Delete", "/TN", "KuKuRemoteAutostart", "/F"])
                .output();
            win_reg::set_run_entry(None)
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = enabled;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_valid_macos_launch_agent_and_linux_desktop_entries() {
        let plist = format_macos_launch_agent_plist("/Applications/KuKu Remote.app/Contents/MacOS/kuku-remote-app");
        assert!(plist.contains("<string>com.kukuvm.remote.autostart</string>"));
        assert!(plist.contains("<string>/Applications/KuKu Remote.app/Contents/MacOS/kuku-remote-app</string>"));
        assert!(plist.contains("<string>--autostart</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<true/>"));

        let desktop = format_linux_autostart_desktop("/usr/bin/kuku-remote-app");
        assert!(desktop.contains("Exec=\"/usr/bin/kuku-remote-app\" --autostart"));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));

        assert_eq!(
            normalize_windows_exe_path(r"\\?\C:\Program Files\KuKu Remote\kuku-remote-app.exe"),
            r"C:\Program Files\KuKu Remote\kuku-remote-app.exe"
        );
    }
}
