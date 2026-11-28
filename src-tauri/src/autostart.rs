//! Cross-platform OS Launch-at-Login (`开机自动启动`) manager for `KuKu Remote`.
//!
//! - **macOS**: User `LaunchAgent` plist at `~/Library/LaunchAgents/com.kukuvm.remote.autostart.plist`
//!   (works reliably with persistent local self-signed certificates as well as Developer ID).
//! - **Windows**: Current-user registry entry `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\KuKuRemote`
//!   (zero UAC elevation required; integrates natively with Windows Startup Apps).
//! - **Linux**: XDG Autostart entry at `~/.config/autostart/com.kukuvm.remote.desktop`.

use std::fs;
use std::path::{Path, PathBuf};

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

#[allow(dead_code)]
fn current_executable_string() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("unable to locate executable: {e}"))?;
    let resolved = fs::canonicalize(&exe).unwrap_or(exe);
    Ok(resolved.to_string_lossy().into_owned())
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
        return std::process::Command::new("reg")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "KuKuRemote",
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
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
            let out = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "KuKuRemote",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &cmd_val,
                    "/f",
                ])
                .output()
                .map_err(|e| format!("failed to invoke reg.exe: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "failed to register Windows autostart: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Ok(true)
        } else {
            let _ = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "KuKuRemote",
                    "/f",
                ])
                .output();
            Ok(false)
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
    }
}
