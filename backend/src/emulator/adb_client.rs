//! Pure-Rust lightweight ADB protocol client talking directly to local ADB server (`127.0.0.1:5037`).
//!
//! Avoids spawning `adb.exe` for routine discovery, shell queries, `sync:` file pushes, and
//! socket forwarding. Falls back to spawning a validated `adb.exe start-server` only when no
//! local ADB daemon is listening on `127.0.0.1:5037`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::provider::{run_command_with_timeout, validate_emulator_exe_path};
use super::types::validate_adb_serial;

const ADB_HOST_ADDR: ([u8; 4], u16) = ([127, 0, 0, 1], 5037);
const SYNC_CHUNK_MAX: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct AdbDeviceEntry {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
    pub device: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AdbClient {
    adb_exe_hint: Option<PathBuf>,
}

impl AdbClient {
    pub fn new(adb_exe_hint: Option<PathBuf>) -> Self {
        Self {
            adb_exe_hint: adb_exe_hint.or_else(Self::detect_system_adb_exe),
        }
    }

    pub fn adb_exe_hint(&self) -> Option<&PathBuf> {
        self.adb_exe_hint.as_ref()
    }

    pub fn with_hint(&self, hint: Option<PathBuf>) -> Self {
        Self {
            adb_exe_hint: hint.or_else(|| self.adb_exe_hint.clone()),
        }
    }

    /// Locates a validated `adb.exe` from `ANDROID_HOME`, `LOCALAPPDATA\Android\Sdk`, or `PATH`.
    pub fn detect_system_adb_exe() -> Option<PathBuf> {
        for env_key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
            if let Ok(root) = std::env::var(env_key) {
                let p = PathBuf::from(root).join("platform-tools").join("adb.exe");
                if let Some(valid) = validate_emulator_exe_path(&p) {
                    return Some(valid);
                }
            }
        }
        #[cfg(target_os = "windows")]
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local)
                .join("Android")
                .join("Sdk")
                .join("platform-tools")
                .join("adb.exe");
            if let Some(valid) = validate_emulator_exe_path(&p) {
                return Some(valid);
            }
        }
        if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let p = dir.join(if cfg!(windows) { "adb.exe" } else { "adb" });
                if let Some(valid) = validate_emulator_exe_path(&p) {
                    return Some(valid);
                }
            }
        }
        None
    }

    /// Returns `true` if `127.0.0.1:5037` is reachable (or if a validated `adb.exe` is available).
    pub fn is_available(&self) -> bool {
        self.connect_server_raw(Duration::from_millis(250)).is_ok() || self.adb_exe_hint.is_some()
    }

    fn connect_server_raw(&self, timeout: Duration) -> Result<TcpStream, String> {
        let addr = SocketAddr::from(ADB_HOST_ADDR);
        let stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| format!("unable to reach local ADB server 127.0.0.1:5037: {e}"))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        Ok(stream)
    }

    fn connect_server(&self) -> Result<TcpStream, String> {
        if let Ok(s) = self.connect_server_raw(Duration::from_millis(400)) {
            return Ok(s);
        }
        if let Some(ref exe) = self.adb_exe_hint {
            let _ = run_command_with_timeout(exe, &["start-server"], Duration::from_secs(8));
        }
        self.connect_server_raw(Duration::from_secs(2))
    }

    fn write_adb_cmd(stream: &mut TcpStream, cmd: &str) -> Result<(), String> {
        let payload = cmd.as_bytes();
        if payload.len() > 0xFFFF {
            return Err("ADB command too long".into());
        }
        let header = format!("{:04x}", payload.len());
        stream
            .write_all(header.as_bytes())
            .and_then(|_| stream.write_all(payload))
            .map_err(|e| format!("ADB write failed: {e}"))
    }

    fn read_adb_status(stream: &mut TcpStream) -> Result<(), String> {
        let mut tag = [0u8; 4];
        stream
            .read_exact(&mut tag)
            .map_err(|e| format!("ADB status read failed: {e}"))?;
        if &tag == b"OKAY" {
            return Ok(());
        }
        if &tag == b"FAIL" {
            let msg = Self::read_len_prefixed_string(stream).unwrap_or_else(|_| "unknown".into());
            return Err(format!("ADB FAIL: {msg}"));
        }
        Err(format!("unexpected ADB status tag: {:?}", tag))
    }

    fn read_len_prefixed_string(stream: &mut TcpStream) -> Result<String, String> {
        let mut len_hex = [0u8; 4];
        stream
            .read_exact(&mut len_hex)
            .map_err(|e| format!("ADB length read failed: {e}"))?;
        let hex_str = std::str::from_utf8(&len_hex).map_err(|_| "invalid ADB hex length")?;
        let len = usize::from_str_radix(hex_str, 16).map_err(|_| "invalid ADB hex length")?;
        if len > 4 * 1024 * 1024 {
            return Err("ADB response exceeds 4 MiB safety limit".into());
        }
        let mut buf = vec![0u8; len];
        stream
            .read_exact(&mut buf)
            .map_err(|e| format!("ADB body read failed: {e}"))?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Runs `host:devices-l` and parses attached devices.
    pub fn list_devices(&self) -> Result<Vec<AdbDeviceEntry>, String> {
        let mut s = self.connect_server()?;
        Self::write_adb_cmd(&mut s, "host:devices-l")?;
        Self::read_adb_status(&mut s)?;
        let body = Self::read_len_prefixed_string(&mut s)?;
        Ok(Self::parse_devices_l(&body))
    }

    pub fn parse_devices_l(body: &str) -> Vec<AdbDeviceEntry> {
        let mut out = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let Some(serial) = parts.next() else {
                continue;
            };
            let Some(state) = parts.next() else {
                continue;
            };
            let mut model = None;
            let mut product = None;
            let mut device = None;
            for tok in parts {
                if let Some(v) = tok.strip_prefix("model:") {
                    model = Some(v.to_owned());
                } else if let Some(v) = tok.strip_prefix("product:") {
                    product = Some(v.to_owned());
                } else if let Some(v) = tok.strip_prefix("device:") {
                    device = Some(v.to_owned());
                }
            }
            out.push(AdbDeviceEntry {
                serial: serial.to_owned(),
                state: state.to_owned(),
                model,
                product,
                device,
            });
        }
        out
    }

    /// Connects ADB daemon to a loopback emulator TCP endpoint (`127.0.0.1:<port>`).
    pub fn connect_loopback(&self, port: u16) -> Result<String, String> {
        if port == 0 {
            return Err("invalid ADB port 0".into());
        }
        let mut s = self.connect_server()?;
        let cmd = format!("host:connect:127.0.0.1:{port}");
        Self::write_adb_cmd(&mut s, &cmd)?;
        Self::read_adb_status(&mut s)?;
        Self::read_len_prefixed_string(&mut s)
    }

    fn open_transport(&self, serial: &str, timeout: Duration) -> Result<TcpStream, String> {
        let clean = validate_adb_serial(serial)?;
        let mut s = self.connect_server()?;
        let _ = s.set_read_timeout(Some(timeout));
        let _ = s.set_write_timeout(Some(timeout));
        let cmd = format!("host:transport:{clean}");
        Self::write_adb_cmd(&mut s, &cmd)?;
        Self::read_adb_status(&mut s)?;
        Ok(s)
    }

    /// Executes a shell command on `serial` and returns UTF-8 output (capped at 2 MiB).
    pub fn shell(&self, serial: &str, command: &str) -> Result<String, String> {
        self.shell_with_timeout(serial, command, Duration::from_secs(12))
    }

    pub fn shell_with_timeout(
        &self,
        serial: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut s = self.open_transport(serial, timeout)?;
        let req = format!("shell:{command}");
        Self::write_adb_cmd(&mut s, &req)?;
        Self::read_adb_status(&mut s)?;
        let mut buf = Vec::new();
        let _ = s.take(2 * 1024 * 1024).read_to_end(&mut buf);
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Opens a persistent shell stream (used to keep `scrcpy-server` alive until dropped).
    pub fn open_shell_stream(&self, serial: &str, command: &str) -> Result<TcpStream, String> {
        let mut s = self.open_transport(serial, Duration::from_secs(10))?;
        let req = format!("shell:{command}");
        Self::write_adb_cmd(&mut s, &req)?;
        Self::read_adb_status(&mut s)?;
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        Ok(s)
    }

    /// Sets up `tcp:<local_port> -> localabstract:<abstract_name>` on `serial` (bound to loopback).
    /// Passing `local_port = 0` asks ADB to pick a free ephemeral localhost port and returns it.
    pub fn forward_tcp_to_localabstract(
        &self,
        serial: &str,
        local_port: u16,
        abstract_name: &str,
    ) -> Result<u16, String> {
        let clean = validate_adb_serial(serial)?;
        if abstract_name.is_empty()
            || !abstract_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid abstract socket name".into());
        }
        let mut s = self.connect_server()?;
        let cmd = format!("host-serial:{clean}:forward:tcp:{local_port};localabstract:{abstract_name}");
        Self::write_adb_cmd(&mut s, &cmd)?;
        Self::read_adb_status(&mut s)?;
        // Second OKAY from ADB forward protocol
        Self::read_adb_status(&mut s)?;
        if local_port == 0 {
            let port_str = Self::read_len_prefixed_string(&mut s)?;
            port_str
                .trim()
                .parse::<u16>()
                .map_err(|_| format!("invalid forwarded port '{port_str}'"))
        } else {
            Ok(local_port)
        }
    }

    /// Removes a previously created local TCP forward on `serial`.
    pub fn kill_forward_tcp(&self, serial: &str, local_port: u16) -> Result<(), String> {
        let clean = validate_adb_serial(serial)?;
        let mut s = self.connect_server()?;
        let cmd = format!("host-serial:{clean}:killforward:tcp:{local_port}");
        Self::write_adb_cmd(&mut s, &cmd)?;
        Self::read_adb_status(&mut s)?;
        let _ = Self::read_adb_status(&mut s);
        Ok(())
    }

    /// Pushes in-memory bytes directly to `remote_path` using native ADB `sync:` protocol.
    pub fn push_bytes(
        &self,
        serial: &str,
        bytes: &[u8],
        remote_path: &str,
        unix_mode: u32,
    ) -> Result<(), String> {
        let mut cursor = std::io::Cursor::new(bytes);
        self.push_reader(serial, &mut cursor, remote_path, unix_mode)
    }

    /// Streams a local file on disk to `remote_path` via native ADB `sync:` protocol.
    pub fn push_disk_file(
        &self,
        serial: &str,
        local_path: &Path,
        remote_path: &str,
        unix_mode: u32,
    ) -> Result<(), String> {
        let mut file = std::fs::File::open(local_path)
            .map_err(|e| format!("unable to open local file {}: {e}", local_path.display()))?;
        self.push_reader(serial, &mut file, remote_path, unix_mode)
    }

    fn push_reader<R: Read>(
        &self,
        serial: &str,
        reader: &mut R,
        remote_path: &str,
        unix_mode: u32,
    ) -> Result<(), String> {
        if !remote_path.starts_with('/') || remote_path.contains('\0') || remote_path.contains('\n') {
            return Err(format!("unsafe remote ADB path: {remote_path}"));
        }
        let mut s = self.open_transport(serial, Duration::from_secs(60))?;
        Self::write_adb_cmd(&mut s, "sync:")?;
        Self::read_adb_status(&mut s)?;

        let spec = format!("{remote_path},{unix_mode}");
        let spec_bytes = spec.as_bytes();
        s.write_all(b"SEND")
            .and_then(|_| s.write_all(&(spec_bytes.len() as u32).to_le_bytes()))
            .and_then(|_| s.write_all(spec_bytes))
            .map_err(|e| format!("ADB sync SEND header failed: {e}"))?;

        let mut chunk = vec![0u8; SYNC_CHUNK_MAX];
        loop {
            let n = reader
                .read(&mut chunk)
                .map_err(|e| format!("read source failed during ADB push: {e}"))?;
            if n == 0 {
                break;
            }
            s.write_all(b"DATA")
                .and_then(|_| s.write_all(&(n as u32).to_le_bytes()))
                .and_then(|_| s.write_all(&chunk[..n]))
                .map_err(|e| format!("ADB sync DATA failed: {e}"))?;
        }

        let mtime = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as u32)
            .unwrap_or(0);
        s.write_all(b"DONE")
            .and_then(|_| s.write_all(&mtime.to_le_bytes()))
            .map_err(|e| format!("ADB sync DONE failed: {e}"))?;

        let mut resp_id = [0u8; 4];
        let mut resp_len_le = [0u8; 4];
        s.read_exact(&mut resp_id)
            .and_then(|_| s.read_exact(&mut resp_len_le))
            .map_err(|e| format!("ADB sync reply read failed: {e}"))?;
        let resp_len = u32::from_le_bytes(resp_len_le) as usize;
        if &resp_id == b"OKAY" {
            return Ok(());
        }
        let mut err_buf = vec![0u8; resp_len.min(4096)];
        if !err_buf.is_empty() {
            let _ = s.read_exact(&mut err_buf);
        }
        Err(format!(
            "ADB sync push failed ({:?}): {}",
            std::str::from_utf8(&resp_id).unwrap_or("?"),
            String::from_utf8_lossy(&err_buf)
        ))
    }

    /// Checks whether `remote_path` already matches `expected_sha256` on the Android device.
    pub fn remote_file_matches_sha256(
        &self,
        serial: &str,
        remote_path: &str,
        expected_sha256: &str,
    ) -> bool {
        let cmd = format!("sha256sum '{remote_path}' 2>/dev/null");
        let Ok(out) = self.shell_with_timeout(serial, &cmd, Duration::from_secs(5)) else {
            return false;
        };
        let first = out.split_whitespace().next().unwrap_or("");
        first.eq_ignore_ascii_case(expected_sha256)
    }

    /// Installs an APK on `serial` via ADB `sync:` push + `pm install -r` with temp cleanup.
    pub fn install_apk(&self, serial: &str, local_apk: &Path) -> Result<String, String> {
        let tag = uuid::Uuid::new_v4().simple().to_string();
        let remote_tmp = format!("/data/local/tmp/kuku-install-{}.apk", &tag[..12]);
        self.push_disk_file(serial, local_apk, &remote_tmp, 0o644)?;
        let install_res = self.shell_with_timeout(
            serial,
            &format!("pm install -r '{remote_tmp}'"),
            Duration::from_secs(90),
        );
        let _ = self.shell_with_timeout(
            serial,
            &format!("rm -f '{remote_tmp}'"),
            Duration::from_secs(5),
        );
        let output = install_res?;
        if output.contains("Success") {
            Ok("installed".to_owned())
        } else {
            Err(format!("ADB pm install failed: {}", output.trim()))
        }
    }

    /// Queries physical screen size `(width, height)` via `wm size`.
    pub fn query_screen_size(&self, serial: &str) -> Option<(u32, u32)> {
        let out = self.shell_with_timeout(serial, "wm size", Duration::from_secs(4)).ok()?;
        let mut best = None;
        for line in out.lines() {
            if let Some((_, rhs)) = line.split_once(':')
                && let Some((ws, hs)) = rhs.trim().split_once('x')
                && let (Ok(w), Ok(h)) = (ws.trim().parse::<u32>(), hs.trim().parse::<u32>())
                && w >= 160
                && h >= 160
            {
                best = Some((w, h));
            }
        }
        best
    }

    /// Queries the emulator's actual Android API level via `getprop ro.build.version.sdk`.
    pub fn query_android_sdk(&self, serial: &str) -> Option<u32> {
        let out = self
            .shell_with_timeout(serial, "getprop ro.build.version.sdk", Duration::from_secs(3))
            .ok()?;
        out.trim().parse::<u32>().ok().filter(|&v| (19..=64).contains(&v))
    }

    /// Checks whether Android boot sequence has completed (`sys.boot_completed == 1`).
    pub fn is_boot_completed(&self, serial: &str) -> bool {
        self.shell_with_timeout(serial, "getprop sys.boot_completed", Duration::from_secs(3))
            .ok()
            .is_some_and(|v| v.trim() == "1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices_l_output() {
        let raw = "\
emulator-5554          device product:22081212C model:22081212C device:marlin transport_id:1\n\
127.0.0.1:16384        device product:MuMu model:MuMu12 device:x86_64 transport_id:2\n\
emulator-5556          offline\n";
        let list = AdbClient::parse_devices_l(raw);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].serial, "emulator-5554");
        assert_eq!(list[0].state, "device");
        assert_eq!(list[0].model.as_deref(), Some("22081212C"));
        assert_eq!(list[1].serial, "127.0.0.1:16384");
        assert_eq!(list[2].state, "offline");
    }
}
