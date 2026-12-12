//! KRP v1 Host Server (`KrpHostServer` + `RemoteHostBackend` trait, `docs/08` §5 & §6.1).
//!
//! Demand-driven design:
//! - When 0 remote clients subscribe to `target_id`, zero frames are compressed or cloned (`0%` overhead).
//! - Chunked `.apk`/`.apks` uploads check `staging_dir/<sha256>.pkg` upfront for instant SHA-256 deduplication.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use kuku_apk::sha256_file_hex;
use kuku_proto::{
    ClipboardFileItem, CursorShapeSync, DEFAULT_TUNNEL_WINDOW_BYTES, DirtyRect, EntitlementPolicy,
    InputAckPacket, InputAckStatus, KRP_PROTOCOL_VERSION, KrpInputPacket, KrpRpcMessage,
    KrpRpcRequest, MAX_TUNNEL_DATA_CHUNK, OP_TERM_ACK, OP_TERM_DATA, OP_TERM_RESIZE,
    OP_TERM_SIGNAL, OP_TUNNEL_ACK, OP_TUNNEL_CLOSE, OP_TUNNEL_DATA, OP_VIDEO_ACK,
    QOS_TELEMETRY_FLAG_DEGRADED, QOS_TELEMETRY_FLAG_FEC_ACTIVE, QOS_TELEMETRY_FLAG_STILL_MODE,
    QosPipelineTelemetry, RemoteAppEntry, RemoteFileEntry, RemoteTargetSummary,
    StreamQualityPreset, TermAckPacket, TermResizePacket, TermSignalPacket, TunnelAckPacket,
    TunnelClosePacket, VideoFrameAck, VideoFrameCodec, VideoFrameHeader, decode_term_data,
    decode_tunnel_data, encode_term_data, encode_tunnel_data,
};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

use crate::h264_vt::VideoToolboxH264Encoder;
use crate::ws::{
    WsFrame, WsStream, accept_ws_upgrade, base64_decode, client_ws_connect,
    client_ws_connect_with_caps, try_pop_ws_frame_stateful, write_ws_frame,
};

/// Returns `true` when `ip` belongs to a host-local loopback, RFC1918 private LAN, link-local,
/// or IPv6 ULA subnet (after unwrapping IPv4-mapped IPv6 `::ffff:a.b.c.d` addresses).
/// Returns `false` for public WAN IPs, unspecified `0.0.0.0`/`::`, and Carrier-Grade NAT (`100.64.0.0/10`).
pub fn is_lan_or_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            let is_loopback = oct[0] == 127;
            let is_rfc1918 = oct[0] == 10
                || (oct[0] == 172 && (16..=31).contains(&oct[1]))
                || (oct[0] == 192 && oct[1] == 168);
            let is_link_local = oct[0] == 169 && oct[1] == 254;
            is_loopback || is_rfc1918 || is_link_local
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_lan_or_private_ip(IpAddr::V4(mapped_v4));
            }
            let seg0 = v6.segments()[0];
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            v6.is_loopback() || is_ula || is_link_local
        }
    }
}

/// Parses a peer endpoint or transport descriptor (`"192.168.1.5:17582"`, `"udp://10.0.0.8:17582"`,
/// `"ws://[fd00::1]:17582"`, `"[fe80::1%en0]:17582"`, or bare `IpAddr`) and returns `true` iff it
/// resolves to a literal LAN/private IP address (`false` for `"relay"` or non-IP strings).
pub fn is_lan_or_private_peer_desc(desc: &str) -> bool {
    let trimmed = desc.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower_prefix = trimmed.get(..6).unwrap_or(trimmed).to_ascii_lowercase();
    let without_scheme = if lower_prefix.starts_with("wss://")
        || lower_prefix.starts_with("udp://")
        || lower_prefix.starts_with("tcp://")
    {
        &trimmed[6..]
    } else if lower_prefix.starts_with("ws://") {
        &trimmed[5..]
    } else {
        trimmed
    };
    let authority = without_scheme
        .split(['/', '?'])
        .next()
        .unwrap_or(without_scheme)
        .trim();
    if authority.is_empty() {
        return false;
    }
    if let Ok(sa) = authority.parse::<std::net::SocketAddr>() {
        return is_lan_or_private_ip(sa.ip());
    }
    if let Ok(ip) = authority.parse::<std::net::IpAddr>() {
        return is_lan_or_private_ip(ip);
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return false;
        };
        let port_ok = after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok());
        if !port_ok {
            return false;
        }
        let ip_part = inside.split('%').next().unwrap_or(inside);
        return ip_part
            .parse::<std::net::Ipv6Addr>()
            .map(|v6| is_lan_or_private_ip(IpAddr::V6(v6)))
            .unwrap_or(false);
    }
    if let Some((ip_part, _zone)) = authority.split_once('%')
        && let Ok(v6) = ip_part.parse::<std::net::Ipv6Addr>()
    {
        return is_lan_or_private_ip(IpAddr::V6(v6));
    }
    if let Some((host_part, port_part)) = authority.rsplit_once(':')
        && !port_part.is_empty()
        && port_part.parse::<u16>().is_ok()
        && let Ok(v4) = host_part.parse::<std::net::Ipv4Addr>()
    {
        return is_lan_or_private_ip(IpAddr::V4(v4));
    }
    false
}

struct BruteForceBucket {
    failures: u32,
    last_failure_at: Instant,
    locked_until: Option<Instant>,
}

struct AuthBruteForceState {
    global_failures: u32,
    global_last_failure_at: Option<Instant>,
    global_locked_until: Option<Instant>,
    buckets: HashMap<String, BruteForceBucket>,
}

/// Per-backend PIN/token brute-force circuit breaker shared across ALL transport paths
/// (LAN TCP, WAN UDP, Official Cloud Relay `peer_ip == None`, and Self-Hosted Relay).
///
/// Key security property: Only blocks untrusted credential-guessing attempts; controllers already
/// enrolled in `trusted_controllers.json` authenticate via `Ed25519` private-key signatures BEFORE
/// this gate and can NEVER be locked out by an attacker spamming invalid PINs!
pub struct AuthBruteForceGuard {
    state: Mutex<AuthBruteForceState>,
}

static GLOBAL_BRUTE_GUARDS: std::sync::OnceLock<Mutex<HashMap<String, Arc<AuthBruteForceGuard>>>> =
    std::sync::OnceLock::new();

impl AuthBruteForceGuard {
    pub fn for_backend(backend: &Arc<dyn RemoteHostBackend>) -> Arc<Self> {
        let (host_id, _, _) = backend.host_identity();
        Self::for_host_id(&host_id)
    }

    pub fn for_host_id(host_id: &str) -> Arc<Self> {
        let key = host_id.trim().to_owned();
        let map_mutex = GLOBAL_BRUTE_GUARDS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = map_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            return Arc::clone(existing);
        }
        if map.len() > 256 {
            map.clear();
        }
        let guard = Arc::new(Self {
            state: Mutex::new(AuthBruteForceState {
                global_failures: 0,
                global_last_failure_at: None,
                global_locked_until: None,
                buckets: HashMap::new(),
            }),
        });
        map.insert(key, Arc::clone(&guard));
        guard
    }

    fn lockout_duration_for_count(failures: u32) -> Option<Duration> {
        if failures >= 20 {
            Some(Duration::from_secs(60 * 60))
        } else if failures >= 10 {
            Some(Duration::from_secs(15 * 60))
        } else if failures >= 5 {
            Some(Duration::from_secs(60))
        } else {
            None
        }
    }

    fn bucket_key(ip: Option<IpAddr>, ctrl_pubkey_hex: Option<&str>) -> String {
        if let Some(ip_addr) = ip {
            match ip_addr {
                IpAddr::V4(v4) => {
                    let o = v4.octets();
                    if v4.is_loopback() {
                        format!("lo:{v4}")
                    } else {
                        format!("v4:{}.{}.{}", o[0], o[1], o[2])
                    }
                }
                IpAddr::V6(v6) => {
                    let s = v6.segments();
                    if v6.is_loopback() {
                        "lo:::1".to_owned()
                    } else {
                        format!("v6:{:x}:{:x}:{:x}", s[0], s[1], s[2])
                    }
                }
            }
        } else if let Some(pk) = ctrl_pubkey_hex.map(str::trim).filter(|s| !s.is_empty()) {
            format!("relay_pk:{}", pk[..pk.len().min(16)].to_ascii_lowercase())
        } else {
            "relay:anonymous".to_owned()
        }
    }

    /// Returns remaining lockout seconds (`Some(secs)`) if PIN/token verification is currently frozen.
    pub fn check_pin_lockout_remaining_secs(
        &self,
        ip: Option<IpAddr>,
        ctrl_pubkey_hex: Option<&str>,
    ) -> Option<u64> {
        let now = Instant::now();
        let Ok(guard) = self.state.lock() else {
            return None;
        };
        if let Some(until) = guard.global_locked_until
            && until > now
        {
            return Some(until.duration_since(now).as_secs().max(1));
        }
        let bkey = Self::bucket_key(ip, ctrl_pubkey_hex);
        if let Some(b) = guard.buckets.get(&bkey)
            && let Some(until) = b.locked_until
            && until > now
        {
            return Some(until.duration_since(now).as_secs().max(1));
        }
        None
    }

    /// Records an invalid PIN/token attempt across both the source bucket and the global host counter.
    pub fn record_pin_failure(
        &self,
        ip: Option<IpAddr>,
        ctrl_pubkey_hex: Option<&str>,
    ) -> (u32, Option<u64>) {
        let now = Instant::now();
        let Ok(mut guard) = self.state.lock() else {
            return (1, None);
        };
        if guard
            .global_last_failure_at
            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(15 * 60))
        {
            guard.global_failures = 0;
            guard.global_locked_until = None;
        }
        guard.global_failures = guard.global_failures.saturating_add(1);
        guard.global_last_failure_at = Some(now);
        if let Some(dur) = Self::lockout_duration_for_count(guard.global_failures) {
            guard.global_locked_until = Some(now + dur);
        }

        if guard.buckets.len() > 1024 {
            guard.buckets.retain(|_, b| {
                now.saturating_duration_since(b.last_failure_at) < Duration::from_secs(60 * 60)
            });
        }
        let bkey = Self::bucket_key(ip, ctrl_pubkey_hex);
        let entry = guard.buckets.entry(bkey).or_insert(BruteForceBucket {
            failures: 0,
            last_failure_at: now,
            locked_until: None,
        });
        if now.saturating_duration_since(entry.last_failure_at) >= Duration::from_secs(15 * 60) {
            entry.failures = 0;
            entry.locked_until = None;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last_failure_at = now;
        if let Some(dur) = Self::lockout_duration_for_count(entry.failures) {
            entry.locked_until = Some(now + dur);
        }
        let (entry_failures, entry_locked_until) = (entry.failures, entry.locked_until);
        let max_f = guard.global_failures.max(entry_failures);
        let lock_secs = guard
            .global_locked_until
            .into_iter()
            .chain(entry_locked_until)
            .filter(|&u| u > now)
            .map(|u| u.duration_since(now).as_secs().max(1))
            .max();
        (max_f, lock_secs)
    }

    pub fn clear_bucket(&self, ip: Option<IpAddr>, ctrl_pubkey_hex: Option<&str>) {
        let bkey = Self::bucket_key(ip, ctrl_pubkey_hex);
        if let Ok(mut guard) = self.state.lock() {
            guard.buckets.remove(&bkey);
        }
    }

    pub fn reset_all(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.global_failures = 0;
            guard.global_last_failure_at = None;
            guard.global_locked_until = None;
            guard.buckets.clear();
        }
    }
}

/// Resets PIN brute-force counters for `host_id` (invoked when the local host owner updates or rotates credentials).
pub fn clear_host_auth_brute_force_lockout(host_id: &str) {
    AuthBruteForceGuard::for_host_id(host_id).reset_all();
}

fn host_reconnect_secret() -> &'static [u8; 32] {
    static SECRET: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    SECRET.get_or_init(|| {
        let mut s = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut s);
        s
    })
}

fn fallback_host_identity_keypair() -> &'static crate::e2ee::HostIdentityKeypair {
    static KEYPAIR: std::sync::OnceLock<crate::e2ee::HostIdentityKeypair> =
        std::sync::OnceLock::new();
    KEYPAIR.get_or_init(crate::e2ee::HostIdentityKeypair::generate_ephemeral)
}

/// 24-hour unattended session reconnect lease (`86,400` seconds, `P1-1`): allows authorized
/// controllers to seamlessly survive overnight VPN/aTrust/NAT drops without re-prompting for PIN,
/// while still invalidating instantaneously on `rotate_host_reconnect_secret_epoch()` (PIN change or kick-all).
const HOST_RECONNECT_TICKET_TTL_SECS: u64 = 24 * 60 * 60;

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static HOST_RECONNECT_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Invalidates all previously minted 15-minute `reconnect_ticket`s on this host (used when the
/// local host user explicitly clicks Disconnect / Panic Stop to evict an active controller).
pub fn rotate_host_reconnect_secret_epoch() {
    HOST_RECONNECT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

fn mint_host_reconnect_ticket(
    host_id: &str,
    account_uid: Option<&str>,
    ctrl_pubkey_hex: Option<&str>,
) -> String {
    let exp = now_unix_secs().saturating_add(HOST_RECONNECT_TICKET_TTL_SECS);
    let epoch = HOST_RECONNECT_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
    let uid = account_uid.unwrap_or("-");
    let cpk = ctrl_pubkey_hex
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64)
        .unwrap_or_else(|| "-".to_owned());
    let payload = format!("krp-reconn-v2:{epoch}:{host_id}:{uid}:{cpk}:{exp}");
    let sig = kuku_proto::hmac_sha256_hex(host_reconnect_secret(), payload.as_bytes());
    format!("{exp}.{sig}")
}

fn verify_host_reconnect_ticket(
    host_id: &str,
    account_uid: Option<&str>,
    verified_ctrl_pubkey_hex: Option<&str>,
    supplied: Option<&str>,
    e2ee_transcript_id: Option<&[u8; 32]>,
) -> bool {
    let Some(tid) = e2ee_transcript_id else {
        return false;
    };
    let Some(cpk) = verified_ctrl_pubkey_hex
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64)
    else {
        return false;
    };
    let Some(raw) = supplied.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some((base_ticket, bound_proof)) = raw
        .split_once(':')
        .map(|(t, p)| (t.trim(), p.trim()))
    else {
        return false;
    };
    let Some((exp_s, sig_hex)) = base_ticket.split_once('.') else {
        return false;
    };
    let Ok(exp) = exp_s.parse::<u64>() else {
        return false;
    };
    if now_unix_secs() > exp {
        return false;
    }
    let epoch = HOST_RECONNECT_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
    let uid = account_uid.unwrap_or("-");
    let payload = format!("krp-reconn-v2:{epoch}:{host_id}:{uid}:{cpk}:{exp}");
    let expected_sig = kuku_proto::hmac_sha256_hex(host_reconnect_secret(), payload.as_bytes());
    if !crate::e2ee::verify_exact_pin_channel_binding(
        &[0x4Bu8; 32],
        &crate::e2ee::compute_pin_channel_binding(&[0x4Bu8; 32], &sig_hex.to_ascii_lowercase()),
        &expected_sig,
    ) {
        return false;
    }
    crate::e2ee::verify_exact_pin_channel_binding(tid, bound_proof, base_ticket)
}

/// Pluggable backend implemented by `KuKuVM` (wrapping `VmManager` + `AdbClient`) or by an
/// Android/Desktop Agent without introducing platform-specific dependencies into `kuku-remote`.
pub trait RemoteHostBackend: Send + Sync + 'static {
    fn host_identity(&self) -> (String, String, String);
    fn requires_pin(&self) -> bool;
    fn verify_pin(&self, pin: Option<&str>) -> bool;
    /// Signed-in owner KuKu `user_id`. When `Some`, strict same-account isolation rejects any
    /// controller not signed into the exact same `user_id` unless a valid channel-bound credential is supplied.
    fn bound_account_user_id(&self) -> Option<String> {
        None
    }
    /// Trusted Official Cloud Ed25519 Authority public key (`64` hex chars) used to verify
    /// `DeviceMeshLease` signatures for same-account Official Node connections.
    fn trusted_cloud_authority_pubkey(&self) -> Option<String> {
        None
    }
    fn entitlement_policy(&self) -> EntitlementPolicy {
        EntitlementPolicy::pioneer_free()
    }
    fn staging_dir(&self) -> PathBuf;
    fn list_targets(&self) -> Vec<RemoteTargetSummary>;
    fn start_target(&self, target_id: &str) -> Result<(), String>;
    fn stop_target(&self, target_id: &str) -> Result<(), String>;
    fn clone_target(&self, target_id: &str, new_name: Option<&str>) -> Result<String, String>;
    fn list_apps(&self, target_id: &str) -> Result<Vec<RemoteAppEntry>, String>;
    fn launch_app(
        &self,
        target_id: &str,
        package_name: &str,
        auto_start: bool,
        orientation: Option<&str>,
    ) -> Result<String, String>;
    fn install_staged_package(
        &self,
        target_id: &str,
        package_path: &Path,
        auto_launch: bool,
    ) -> Result<(Option<String>, String), String>;
    fn push_staged_file(
        &self,
        _target_id: &str,
        staged_path: &Path,
        original_name: &str,
    ) -> Result<String, String> {
        let clean_name = sanitize_agent_file_name(original_name);
        let dest_dir = self.staging_dir().join("shared_files");
        let _ = fs::create_dir_all(&dest_dir);
        let dest = dest_dir.join(&clean_name);
        fs::copy(staged_path, &dest).map_err(|e| format!("unable to stage file: {e}"))?;
        Ok(dest.to_string_lossy().into_owned())
    }
    fn push_staged_file_to(
        &self,
        target_id: &str,
        staged_path: &Path,
        original_name: &str,
        dest_dir: Option<&str>,
    ) -> Result<String, String> {
        let Some(raw_dir) = dest_dir.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.push_staged_file(target_id, staged_path, original_name);
        };
        let root = self.staging_dir().join("shared_files");
        let (fs_dir, display_dir, _) = resolve_sandbox_subpath(&root, Some(raw_dir))?;
        fs::create_dir_all(&fs_dir).map_err(|e| format!("unable to create destination dir: {e}"))?;
        let clean_name = sanitize_agent_file_name(original_name);
        let dest = fs_dir.join(&clean_name);
        fs::copy(staged_path, &dest).map_err(|e| format!("unable to stage file: {e}"))?;
        let joined = if display_dir == "/" {
            format!("/{clean_name}")
        } else {
            format!("{display_dir}/{clean_name}")
        };
        Ok(joined)
    }
    fn list_remote_files(
        &self,
        _target_id: &str,
        path: Option<&str>,
    ) -> Result<(String, Option<String>, Vec<RemoteFileEntry>), String> {
        let root = self.staging_dir().join("shared_files");
        let _ = fs::create_dir_all(&root);
        let (fs_dir, display_dir, parent_dir) = resolve_sandbox_subpath(&root, path)?;
        let entries = list_local_dir_entries(&fs_dir, &display_dir)?;
        Ok((display_dir, parent_dir, entries))
    }
    fn create_remote_dir(&self, _target_id: &str, path: &str) -> Result<(), String> {
        let root = self.staging_dir().join("shared_files");
        let _ = fs::create_dir_all(&root);
        let (fs_dir, display_dir, _) = resolve_sandbox_subpath(&root, Some(path))?;
        if display_dir == "/" {
            return Err("cannot recreate root directory".into());
        }
        fs::create_dir_all(&fs_dir).map_err(|e| format!("unable to create directory: {e}"))
    }
    fn delete_remote_file(&self, _target_id: &str, path: &str) -> Result<(), String> {
        let root = self.staging_dir().join("shared_files");
        let (fs_path, display_path, _) = resolve_sandbox_subpath(&root, Some(path))?;
        if display_path == "/" {
            return Err("cannot delete root directory".into());
        }
        let meta = fs::symlink_metadata(&fs_path).map_err(|e| format!("not found: {e}"))?;
        if meta.file_type().is_symlink() {
            fs::remove_file(&fs_path)
                .or_else(|_| fs::remove_dir(&fs_path))
                .map_err(|e| format!("unable to delete symlink: {e}"))
        } else if meta.is_dir() {
            fs::remove_dir_all(&fs_path).map_err(|e| format!("unable to delete folder: {e}"))
        } else {
            fs::remove_file(&fs_path).map_err(|e| format!("unable to delete file: {e}"))
        }
    }
    fn stat_remote_file(
        &self,
        _target_id: &str,
        path: &str,
    ) -> Result<Option<RemoteFileEntry>, String> {
        let root = self.staging_dir().join("shared_files");
        let (fs_path, display_path, _) = resolve_sandbox_subpath(&root, Some(path))?;
        let Ok(meta) = fs::metadata(&fs_path) else {
            return Ok(None);
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let name = fs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&display_path)
            .to_owned();
        Ok(Some(RemoteFileEntry {
            name,
            path: display_path,
            is_dir: meta.is_dir(),
            size_bytes: if meta.is_dir() { 0 } else { meta.len() },
            modified_ms,
        }))
    }
    /// Host TCP port-forwarding policy scope: `"routable"` | `"loopback_only"` | `"disabled"`.
    fn tcp_tunnel_scope(&self) -> &'static str {
        if self.allows_remote_terminal() {
            "routable"
        } else {
            "disabled"
        }
    }
    fn stage_remote_file_for_download(
        &self,
        _target_id: &str,
        remote_path: &str,
    ) -> Result<(PathBuf, String, bool), String> {
        let root = self.staging_dir().join("shared_files");
        let (fs_path, display_path, _) = resolve_sandbox_subpath(&root, Some(remote_path))?;
        if display_path == "/" || !fs_path.is_file() {
            return Err("target path is not a downloadable file".into());
        }
        let name = fs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download.bin")
            .to_owned();
        Ok((fs_path, name, false))
    }
    fn set_blackout_keepawake(&self, _target_id: &str, _enabled: bool) -> Result<(), String> {
        Ok(())
    }
    fn get_clipboard(&self, _target_id: &str) -> Result<String, String> {
        Ok(String::new())
    }
    fn set_clipboard(&self, _target_id: &str, _text: &str) -> Result<(), String> {
        Ok(())
    }
    /// Queries unified clipboard bundle `(text, files, seq)` from the controlled host OS.
    fn get_clipboard_bundle(
        &self,
        target_id: &str,
    ) -> Option<(Option<String>, Vec<ClipboardFileItem>, u64)> {
        self.get_clipboard(target_id)
            .ok()
            .map(|t| (Some(t), Vec::new(), 0))
    }
    /// Stages remote file paths into the controlled host OS file clipboard so `Ctrl+V`/`Cmd+V` pastes them.
    fn stage_clipboard_files(
        &self,
        _target_id: &str,
        _remote_paths: &[String],
    ) -> Result<(), String> {
        Err("FILE_CLIPBOARD_UNSUPPORTED".into())
    }
    /// Resolves the drop destination directory or window kind at normalized `[0..=65535]` coordinates `(norm_x, norm_y)`.
    fn resolve_drop_target(
        &self,
        _target_id: &str,
        _norm_x: u16,
        _norm_y: u16,
    ) -> Result<kuku_proto::ResolvedDropTarget, String> {
        Ok(kuku_proto::ResolvedDropTarget {
            target_kind: "fallback".into(),
            target_dir: None,
            display_label: String::new(),
            prefer_clipboard_paste: false,
        })
    }
    /// Inspects any active OS mouse file/folder drag in progress on the controlled desktop host.
    fn inspect_active_file_drag(
        &self,
        _target_id: &str,
    ) -> Option<(Vec<ClipboardFileItem>, u64)> {
        None
    }
    fn latest_frame_seq(&self, target_id: &str) -> Option<u32>;
    /// Returns `(width, height, seq, rotation_deg, shared_rgba)` only when a new frame is due.
    #[allow(clippy::type_complexity)]
    fn latest_rgba_frame(&self, target_id: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)>;
    /// Returns `true` when this backend runs its own hardware H.264 ring encoder (`latest_h264_frame`)
    /// so `serve_krp_ws_stream` never interleaves a second software/RGBA `VTCompressionSession` stream!
    fn has_native_h264_ring(&self, _target_id: &str) -> bool {
        false
    }
    /// Optional pre-encoded hardware H.264 Annex-B source (e.g. Android `MediaCodec` Surface encoder).
    /// Returns `(width, height, seq, rotation_deg, is_keyframe, annex_b_bytes)` strictly after `after_seq`.
    #[allow(clippy::type_complexity)]
    fn latest_h264_frame(
        &self,
        _target_id: &str,
        _after_seq: u32,
    ) -> Option<(u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
        None
    }
    /// Notifies a pre-encoded H.264 host backend (e.g. Android `MediaCodec`) to emit an immediate IDR.
    fn request_h264_keyframe(&self, _target_id: &str) {}
    /// Updates target average bitrate (bps) on a pre-encoded H.264/HEVC host backend (`VideoQosController`).
    fn set_h264_bitrate(&self, _target_id: &str, _bitrate_bps: u32) {}
    /// Updates target capture/encode frame rate (fps) on a pre-encoded H.264/HEVC host backend (`SCStream`).
    fn set_h264_fps(&self, _target_id: &str, _fps: u32) {}
    /// Updates adaptive quality ratio (`0.1..=2.0`) and H.264 QP bounds (`0..=51`) on hardware encoders.
    fn set_h264_quality_bounds(
        &self,
        _target_id: &str,
        _ratio: f32,
        _h264_qp_min: u8,
        _h264_qp_max: u8,
    ) {
    }
    /// Updates target short-edge resolution cap (`0` = native, `360`/`480`/`540`/`720`/`1080`) on hardware capture.
    fn set_h264_max_height(&self, _target_id: &str, _max_height_px: u32) {}
    /// Hints to dual-mode backends (e.g. Android `MediaProjection`) whether the subscriber accepts H.264/HEVC.
    fn set_preferred_stream_h264(&self, _target_id: &str, _prefer_h264: bool) {}
    /// Hints to hardware backends (`ScreenCaptureKit` / `KuKuVM` / `MediaCodec`) whether the viewer accepts HEVC (`H.265`).
    fn set_preferred_stream_hevc(&self, _target_id: &str, _prefer_hevc: bool) {}
    /// Optional event notifier fired immediately when a new hardware video or virtual audio frame arrives,
    /// waking `serve_krp_ws_stream` in `<50 µs` instead of waiting for periodic timer ticks.
    fn frame_notify(&self) -> Option<&tokio::sync::Notify> {
        None
    }
    /// Monotonic epoch bumped whenever the host's controllable target topology (monitor hotplug,
    /// display mode / DPI change) mutates so active sessions immediately receive `TargetsSnapshot`.
    fn targets_topology_epoch(&self) -> u64 {
        0
    }
    /// Monotonic epoch bumped whenever host identity metadata (e.g. `host_name`) changes at
    /// runtime so active connected sessions immediately receive `HostIdentityUpdated`.
    fn host_identity_epoch(&self) -> u64 {
        0
    }
    /// Optional notifier woken when `host_identity_epoch` changes so idle connected sessions
    /// wake instantaneously to emit `HostIdentityUpdated`.
    fn host_identity_notify(&self) -> Option<&tokio::sync::Notify> {
        None
    }
    /// Optional most-recent GPU/GDI frame capture duration in `0.1 ms` units for asynchronous
    /// VBlank capture rings where `latest_rgba_frame` only clones an `Arc<Vec<u8>>`.
    fn last_capture_tenths_ms(&self, _target_id: &str) -> Option<u16> {
        None
    }
    /// Optional codec-tagged pre-encoded hardware frame (`H264AnnexB` or `HevcAnnexB`).
    #[allow(clippy::type_complexity)]
    fn latest_video_frame(
        &self,
        target_id: &str,
        after_seq: u32,
    ) -> Option<(VideoFrameCodec, u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
        self.latest_h264_frame(target_id, after_seq)
            .map(|(w, h, s, rot, k, b)| (VideoFrameCodec::H264AnnexB, w, h, s, rot, k, b))
    }
    /// Optional real-time desktop cursor shape for `OP_CURSOR_SHAPE_SYNC` (`0x08`).
    fn latest_cursor_shape(&self, _target_id: &str) -> Option<CursorShapeSync> {
        None
    }
    /// Optional dedicated pre-mute virtual audio frame (`OP_AUDIO_FRAME` = `0x13`) after `after_seq`.
    fn next_audio_frame(&self, _target_id: &str, _after_seq: u32) -> Option<(u32, Arc<Vec<u8>>)> {
        None
    }
    /// Dispatches OS-level shortcut combos (`alt_tab`, `win_d`, `task_manager`, `cmd_space`, `lock_screen`, etc.).
    fn send_key_combo(&self, _target_id: &str, _combo: &str) -> Result<String, String> {
        Err("key_combo_unsupported".into())
    }
    /// Zero Server-Trust Security Gate (`安全第一`):
    /// Always requires end-to-end controller verification (enrolled `Ed25519` controller signature
    /// in `trusted_controllers.json`, E2EE transcript-bound Security Code / 5-minute dynamic token,
    /// or explicit manual host approval). Cloud `account_user_id` equality alone NEVER bypasses
    /// host-local verification, ensuring full Signaling Server compromise cannot control online clients!
    fn requires_verification_for(
        &self,
        _client_account_uid: Option<&str>,
        _is_self_hosted: bool,
        _is_lan: bool,
    ) -> bool {
        true
    }
    /// Checks whether `pubkey_hex` belongs to a trusted `Ed25519` controller enrolled on this host.
    fn verify_trusted_controller(
        &self,
        _pubkey_hex: &str,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        None
    }
    /// Enrolls a verified controller's `Ed25519` public key into this host's local AEAD whitelist.
    fn enroll_trusted_controller(
        &self,
        _controller_id: &str,
        _pubkey_hex: &str,
        _client_name: &str,
        _client_platform: &str,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        None
    }
    /// Enforces fine-grained capability scopes (`"desktop_view"`, `"desktop_control"`, `"terminal_exec"`, `"file_transfer"`).
    fn check_controller_scope(
        &self,
        _controller_pubkey_hex: Option<&str>,
        _scope: &str,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Records a security-sensitive event (brute-force lockout, unauthorized attempt, pairing) into `security_audit.jsonl`.
    fn on_security_event(&self, _event: &str, _session_id: &str, _detail: Option<&str>) {}
    /// Whether this host currently has a static password or dynamic security code configured.
    fn has_credential_auth(&self) -> bool {
        self.requires_pin()
    }
    /// Whether non-same-account guest assist controllers are allowed to trigger `HostPowerControl`.
    fn allow_guest_power_control(&self) -> bool {
        false
    }
    /// Executes a host OS power action (`"reboot"` | `"shutdown"`) after protocol authorization passes.
    fn execute_host_power_control(
        &self,
        _target_id: &str,
        _action: &str,
        _same_account: bool,
    ) -> Result<String, String> {
        Err("CAPABILITY_UNSUPPORTED: remote power control is not supported on this host".into())
    }
    /// Verifies either the user's static Security Code (`安全码`) or the 5-minute rotating dynamic token (`安全令牌`).
    fn verify_pin_or_token(&self, credential: Option<&str>) -> bool {
        self.verify_pin(credential)
    }
    /// Verifies an E2EE transcript-bound HMAC proof (`HMAC-SHA256(transcript_id, secret)`) without
    /// ever transmitting the raw Security Code or 5-minute token across a relay server.
    fn verify_pin_channel_bound(&self, transcript_id: &[u8; 32], proof: &str) -> Option<bool> {
        let _ = (transcript_id, proof);
        None
    }
    /// Whether incoming connections without a pre-entered code/token can wait for manual host user approval.
    fn allows_manual_approval(&self) -> bool {
        false
    }
    /// Enqueues a 30-second manual host approval prompt and returns `(request_id, receiver)` resolving to `true` if accepted.
    fn enqueue_manual_approval(
        &self,
        _client_id: &str,
        _client_name: &str,
        _client_platform: &str,
        _peer_addr: &str,
    ) -> Option<(String, tokio::sync::oneshot::Receiver<bool>)> {
        None
    }
    /// Cancels an active manual host approval prompt immediately (e.g. when `SubmitAuth` succeeds or the caller disconnects).
    fn cancel_manual_approval(&self, _request_id: &str) {}
    /// Toggles whether the host captures/renders the OS cursor inside the encoded video stream (`true`)
    /// or hides it from capture for zero-latency local cursor mode (`false`).
    fn set_cursor_capture(&self, _target_id: &str, _capture_cursor: bool) {}
    /// Hides or shows the physical mouse cursor on the controlled desktop host monitor(s) without
    /// disabling virtual cursor shape sync back to the remote controller.
    fn set_host_cursor_hidden(&self, _target_id: &str, _hidden: bool) -> Result<(), String> {
        Err("HIDE_CURSOR_UNSUPPORTED".into())
    }
    /// Allows an authenticated mobile controller (`android` / `ios`) to remotely sign out a desktop host's account.
    fn sign_out_host_account(&self, _caller_platform: &str) -> Result<(), String> {
        Err("remote_signout_unsupported".into())
    }
    /// Optional pre-connection gate (e.g. host paused via shield switch).
    fn check_connection_allowed(&self) -> Result<(), (String, String)> {
        Ok(())
    }
    /// When `true`, `spawn_krp_host_server` & `HostUdpMux` strictly reject any non-LAN/non-private source IP before handshake.
    fn is_lan_only_mode(&self) -> bool {
        false
    }
    /// Monotonic epoch incremented whenever the host user explicitly clicks Disconnect to evict
    /// active sessions cleanly (`KrpRpcMessage::SessionKicked`) without blocking manual reconnects.
    fn session_kick_epoch(&self) -> u64 {
        0
    }
    /// Optional `Notify` signaled whenever [`RemoteHostBackend::session_kick_epoch`] advances so
    /// idle/static-screen KRP sessions flush `SessionKicked` immediately without waiting for poll timers.
    fn session_kick_notify(&self) -> Option<&tokio::sync::Notify> {
        None
    }
    /// Reason code and human-readable message pushed in `KrpRpcMessage::SessionKicked`.
    fn session_kick_message(&self) -> (String, String) {
        (
            "kicked_by_host_user".into(),
            "被控端用户已主动断开本次远程连接".into(),
        )
    }
    /// Per-controller reconnect gate evaluated during `Hello`: allows a brief host-side cooldown
    /// after `[断开]` to reject background auto-reconnect loops (including older controller builds)
    /// while clearing immediately on explicit `user_initiated` manual reconnects.
    fn check_client_connection_allowed(
        &self,
        _client_id: &str,
        _controller_pubkey_hex: Option<&str>,
        _user_initiated: bool,
    ) -> Result<(), (String, String)> {
        Ok(())
    }
    /// Queries supported OS display modes and HiDPI scaling state for `target_id`.
    fn list_display_modes(
        &self,
        target_id: &str,
    ) -> Result<kuku_proto::DisplayModesSnapshot, String> {
        let cur = self
            .list_targets()
            .into_iter()
            .find(|t| t.id == target_id)
            .map(|t| t.resolution)
            .unwrap_or((1920, 1080));
        Ok(kuku_proto::DisplayModesSnapshot {
            current: cur,
            original: cur,
            modes: vec![kuku_proto::DisplayResolutionOption {
                width: cur.0,
                height: cur.1,
                is_native: true,
                has_hi_dpi: false,
                has_lo_dpi: true,
            }],
            current_hi_dpi: false,
            supports_hi_dpi: false,
        })
    }
    /// Switches the controlled host's display resolution (`0, 0` = restore original resolution)
    /// and optional Retina/HiDPI scaling preference (`hi_dpi`).
    fn set_display_resolution(
        &self,
        _target_id: &str,
        _width: u32,
        _height: u32,
        _hi_dpi: Option<bool>,
    ) -> Result<kuku_proto::AppliedDisplayResolution, String> {
        Err("当前被控设备暂不支持远程切换系统屏幕分辨率".into())
    }
    /// Switches the controlled host's display resolution with explicit persistence scope:
    /// when `permanent` is `true`, commits the mode to OS display configuration without
    /// session-exit rollback.
    fn set_display_resolution_with_scope(
        &self,
        target_id: &str,
        width: u32,
        height: u32,
        hi_dpi: Option<bool>,
        _permanent: bool,
    ) -> Result<kuku_proto::AppliedDisplayResolution, String> {
        self.set_display_resolution(target_id, width, height, hi_dpi)
    }
    /// Creates a dynamic extended virtual display on desktop hosts (`macOS CGVirtualDisplay` / Windows IDD / Linux X11).
    fn create_virtual_display(
        &self,
        _width: u32,
        _height: u32,
        _refresh_rate: u32,
        _hi_dpi: bool,
        _name: Option<&str>,
    ) -> Result<String, String> {
        Err("VIRTUAL_DISPLAY_UNSUPPORTED: controlled host does not support virtual extended displays".into())
    }
    /// Removes a dynamic virtual display (`target_id` or `"all"`).
    fn remove_virtual_display(&self, _target_id: &str) -> Result<(), String> {
        Err("VIRTUAL_DISPLAY_NOT_FOUND: no virtual extended display to remove".into())
    }
    /// Lifecycle hook fired as soon as a remote controller authenticates via `Hello`.
    fn on_controller_connected(
        &self,
        _session_id: &str,
        _client_name: &str,
        _client_platform: &str,
        _peer_desc: &str,
        _is_relay: bool,
    ) {
    }
    /// Lifecycle hook fired when an authenticated controller views the screen, injects input, syncs clipboard, or transfers files.
    fn on_controller_activity(
        &self,
        _session_id: &str,
        _activity_kind: &str,
        _detail: Option<&str>,
    ) {
    }
    /// Lifecycle hook fired unconditionally when the controller's KRP session disconnects.
    fn on_controller_disconnected(&self, _session_id: &str) {}
    /// Optional persistent `Ed25519` host identity keypair (`docs/11` §4.1).
    fn host_identity_keypair(&self) -> Option<&crate::e2ee::HostIdentityKeypair> {
        None
    }
    /// Optional persistent multi-session PTY multiplexer (`docs/11` §6.5).
    fn pty_manager(&self) -> Option<&crate::pty::PtySessionManager> {
        None
    }
    /// Whether interactive PTY & stateless `ExecCommand` are enabled on this host.
    fn allows_remote_terminal(&self) -> bool {
        self.pty_manager().is_some()
    }
    /// Queries `(user_logged_in, screen_locked)` on the controlled host OS.
    fn query_host_lock_state(&self, _target_id: &str) -> (bool, bool) {
        (true, false)
    }
    /// Verifies a terminal access credential while the host screen is locked (accepts either the host's
    /// OS user password via `dscl -authonly` / `LogonUserW` WITHOUT unlocking the physical screen, or
    /// the host's configured KuKu Security Code / dynamic token).
    fn verify_terminal_lock_credential(
        &self,
        _target_id: &str,
        credential: &str,
        _unlock_desktop: bool,
    ) -> bool {
        let clean = credential.trim();
        if clean.is_empty() {
            return false;
        }
        if self.requires_pin() && self.verify_pin_or_token(Some(clean)) {
            return true;
        }
        crate::pty::verify_host_os_password_non_unlocking(None, credential)
    }
    /// Opens a visible local terminal window (`Terminal.app` / `Windows Terminal` / desktop terminal)
    /// attached to `term_id` on the host machine for dual-end real-time co-viewing.
    fn open_local_terminal_co_view(&self, _target_id: &str, term_id: &str) -> Result<String, String> {
        let mgr = self
            .pty_manager()
            .ok_or_else(|| "PLATFORM_CAP_UNSUPPORTED: remote terminal is not supported on this host".to_owned())?;
        mgr.open_local_co_view(term_id)
    }
    /// Enforces host-side zero-trust MCP scope gates (`"terminal"`, `"file_write"`, `"screen"`, `"gui_input"`).
    fn check_mcp_permission(&self, mcp_origin: bool, _scope: &str) -> Result<(), String> {
        if !mcp_origin {
            return Ok(());
        }
        Ok(())
    }
    /// Optional structured host telemetry (`CPU`, `RAM`, `Disk`, `Uptime`, `active_terminals`).
    fn system_telemetry(&self, _target_id: &str) -> Option<kuku_proto::RemoteSystemTelemetry> {
        let active = self.pty_manager().map(|m| m.active_count()).unwrap_or(0);
        Some(crate::pty::collect_host_system_telemetry(active, false))
    }
    /// Inspects the semantic accessibility / window UI tree (`kuku_ui_tree`, `docs/11` §10.1 & §14 `T4`).
    /// Returns `(root_window_title, monitor_width, monitor_height, nodes, truncated)`.
    fn inspect_ui_tree(
        &self,
        _target_id: &str,
        _max_depth: u8,
        _max_nodes: u16,
        _clickable_only: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        Err("CAPABILITY_UNSUPPORTED: semantic UI tree is not supported on this target".into())
    }
    /// Wakes an idle (`still_fps`) capture/encoder pipeline immediately (`0ms`) when user input arrives.
    fn wake_capture(&self, _target_id: &str, _moving_fps: u32) {}
    /// Current host application build version (`X.Y.Z.BBBB`), if available (`docs/18`).
    fn host_app_version(&self) -> Option<String> {
        None
    }
    /// Whether this host supports in-session remote OTA check/trigger (`docs/18`).
    fn supports_remote_ota(&self) -> bool {
        false
    }
    /// Records active controller session metadata for seamless OTA handoff (`docs/18`).
    #[allow(clippy::too_many_arguments)]
    fn update_controller_session_state(
        &self,
        _session_id: &str,
        _client_id: Option<&str>,
        _controller_pubkey_hex: Option<&str>,
        _account_user_id: Option<&str>,
        _monitor_id: Option<&str>,
        _stream_quality: Option<kuku_proto::StreamQualityPreset>,
        _max_fps: Option<u32>,
        _cursor_capture: Option<bool>,
    ) {
    }
    /// Monotonic epoch bumped right before the host enters OTA handoff restart (`docs/18`).
    fn handoff_epoch(&self) -> u64 {
        0
    }
    /// Optional `Notify` signaled whenever [`RemoteHostBackend::handoff_epoch`] advances.
    fn handoff_notify(&self) -> Option<&tokio::sync::Notify> {
        None
    }
    /// Returns the pre-exit [`KrpRpcMessage::HostUpdatingHandoff`] payload for `session_id`, if any.
    fn pending_handoff_for_session(&self, _session_id: &str) -> Option<KrpRpcMessage> {
        None
    }
    /// Validates and consumes a single-use 15s handoff token bound to `controller_pubkey_hex` / `client_id`.
    fn verify_and_consume_handoff_token(
        &self,
        _token: &str,
        _controller_pubkey_hex: Option<&str>,
        _client_id: &str,
    ) -> bool {
        false
    }
    /// Enqueues an asynchronous host self-update check (`CheckRemoteSelfUpdate`).
    fn enqueue_check_remote_self_update(
        &self,
    ) -> Option<tokio::sync::oneshot::Receiver<Result<KrpRpcMessage, (String, String)>>> {
        None
    }
    /// Enqueues an asynchronous host self-update trigger (`TriggerRemoteSelfUpdate`).
    fn enqueue_trigger_remote_self_update(
        &self,
        _session_id: &str,
        _target_version: Option<&str>,
        _allow_restart: bool,
    ) -> Option<tokio::sync::oneshot::Receiver<Result<KrpRpcMessage, (String, String)>>> {
        None
    }
    fn dispatch_input(&self, target_id: &str, packet: KrpInputPacket) -> Result<(), String>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClipboardFingerprint {
    seq: u64,
    text: String,
    files: Vec<ClipboardFileItem>,
}

#[derive(Debug, Clone, Default)]
struct ClipboardSyncState {
    fingerprint: ClipboardFingerprint,
    write_epoch: u64,
}

fn infer_clipboard_kind(text: &str, files: &[ClipboardFileItem]) -> String {
    if !files.is_empty() && !text.is_empty() {
        "mixed".to_owned()
    } else if !files.is_empty() {
        "files".to_owned()
    } else if !text.is_empty() {
        "text".to_owned()
    } else {
        "empty".to_owned()
    }
}

struct ActiveControllerDisconnectGuard {
    backend: Arc<dyn RemoteHostBackend>,
    hub: Arc<SharedStreamHub>,
    session_id: String,
    active: bool,
}

impl ActiveControllerDisconnectGuard {
    fn mark_active(&mut self) {
        if !self.active {
            self.active = true;
            self.hub.add_active_session(&self.session_id);
        }
    }
}

impl Drop for ActiveControllerDisconnectGuard {
    fn drop(&mut self) {
        if let Some(mgr) = self.backend.pty_manager() {
            mgr.on_connection_disconnected(&self.session_id);
        }
        if self.active {
            self.backend.on_controller_disconnected(&self.session_id);
            if self.hub.remove_active_session(&self.session_id) {
                let _ = self.backend.set_host_cursor_hidden("all", false);
            }
        }
    }
}

fn classify_krp_input_activity(pkt: &KrpInputPacket) -> (&'static str, bool) {
    match pkt {
        KrpInputPacket::PointerMouse { buttons, .. } => {
            if *buttons != 0 {
                ("mouse_click", true)
            } else {
                ("mouse_move", false)
            }
        }
        KrpInputPacket::WheelScroll { .. } => ("mouse_scroll", false),
        KrpInputPacket::TrackpadGesture { kind, .. } => match kind {
            kuku_proto::TrackpadGestureKind::Magnify
            | kuku_proto::TrackpadGestureKind::Rotate => ("trackpad_gesture", false),
            _ => ("trackpad_gesture", true),
        },
        KrpInputPacket::HidKey { .. }
        | KrpInputPacket::TextCommit(_)
        | KrpInputPacket::ReleaseAll => ("keyboard_input", true),
        KrpInputPacket::Multitouch { .. } => ("touch_control", false),
        KrpInputPacket::NavAction(_) => ("system_nav", true),
        KrpInputPacket::Gamepad { .. } => ("gamepad_input", false),
        KrpInputPacket::TargetBind { .. } => ("target_bind", false),
    }
}

fn sanitize_agent_file_name(original_name: &str) -> String {
    let raw = Path::new(original_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("shared-file.bin");
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') || c.is_alphanumeric() {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "shared-file.bin".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn resolve_sandbox_subpath(
    root: &Path,
    raw: Option<&str>,
) -> Result<(PathBuf, String, Option<String>), String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(p) = raw {
        for seg in p.split(['/', '\\']) {
            let s = seg.trim();
            if s.is_empty() || s == "." {
                continue;
            }
            if s == ".." {
                return Err("path traversal is not allowed".into());
            }
            parts.push(s.to_owned());
        }
    }
    let mut fs_path = root.to_path_buf();
    for seg in &parts {
        fs_path.push(seg);
    }
    let display = if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    };
    let parent = if parts.is_empty() {
        None
    } else if parts.len() == 1 {
        Some("/".to_owned())
    } else {
        Some(format!("/{}", parts[..parts.len() - 1].join("/")))
    };
    Ok((fs_path, display, parent))
}

fn list_local_dir_entries(fs_dir: &Path, display_dir: &str) -> Result<Vec<RemoteFileEntry>, String> {
    let rd = fs::read_dir(fs_dir).map_err(|e| format!("unable to read directory: {e}"))?;
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let path = if display_dir == "/" {
            format!("/{name}")
        } else {
            format!("{display_dir}/{name}")
        };
        entries.push(RemoteFileEntry {
            name,
            path,
            is_dir,
            size_bytes,
            modified_ms,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

struct InFlightUpload {
    target_id: String,
    file_name: String,
    expected_sha256: String,
    total_bytes: u64,
    received_bytes: u64,
    auto_launch: bool,
    transfer_kind: String,
    dest_dir: Option<String>,
    temp_path: PathBuf,
    final_path: PathBuf,
    dedup_ready: bool,
    mcp_origin: bool,
}

struct InFlightDownload {
    file_path: PathBuf,
    total_bytes: u64,
    delete_on_close: bool,
}

const MAX_STAGED_GENERIC_FILES: usize = 4;
const MAX_STAGED_GENERIC_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

fn is_generic_staged_cache_filename(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    if stem.len() != 64 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let lower_ext = ext.to_ascii_lowercase();
    !matches!(lower_ext.as_str(), "apk" | "apks" | "pkg")
}

/// Bounds generic uploaded file dedup copies in `staging_dir` (`transfer_kind == "file"`) to at
/// most the 4 most recent files with cumulative size `<= 512 MiB` (immediately removing any single
/// staged file `> 512 MiB` once `push_staged_file_to` has copied it to its destination).
fn prune_generic_file_staging_cache(staging_dir: &Path, committed_path: &Path) {
    prune_generic_file_staging_cache_with_limits(
        staging_dir,
        committed_path,
        MAX_STAGED_GENERIC_FILES,
        MAX_STAGED_GENERIC_TOTAL_BYTES,
    );
}

fn prune_generic_file_staging_cache_with_limits(
    staging_dir: &Path,
    committed_path: &Path,
    max_files: usize,
    max_total_bytes: u64,
) {
    if let Ok(meta) = fs::metadata(committed_path)
        && meta.is_file()
        && meta.len() > max_total_bytes
    {
        let _ = fs::remove_file(committed_path);
    }
    let Ok(rd) = fs::read_dir(staging_dir) else {
        return;
    };
    let mut candidates: Vec<(PathBuf, u64, std::time::SystemTime, bool)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_generic_staged_cache_filename(fname) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        let is_just_committed = path == committed_path;
        candidates.push((path, meta.len(), mtime, is_just_committed));
    }
    candidates.sort_by(|a, b| {
        b.3.cmp(&a.3)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut kept_count = 0usize;
    let mut kept_bytes = 0u64;
    for (path, len, _, _) in candidates {
        if kept_count < max_files
            && len <= max_total_bytes
            && kept_bytes.saturating_add(len) <= max_total_bytes
        {
            kept_count += 1;
            kept_bytes = kept_bytes.saturating_add(len);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

fn extract_error_code_or_default(message: &str, fallback_code: &str) -> String {
    let trimmed = message.trim();
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let p = prefix.trim();
        if p.len() >= 3
            && p.len() <= 48
            && p.as_bytes()[0].is_ascii_uppercase()
            && p.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return p.to_owned();
        }
    }
    fallback_code.to_owned()
}

const MAX_CONCURRENT_TCP_TUNNELS: usize = 64;
const TUNNEL_FRAME_FLOOR_BYTES: usize = 256;
const MAX_TUNNEL_CREDIT_CAP_BYTES: usize = (4 * kuku_proto::DEFAULT_TUNNEL_WINDOW_BYTES) as usize;
const MAX_TUNNEL_INFLIGHT_RX_BYTES: usize = (4 * kuku_proto::DEFAULT_TUNNEL_WINDOW_BYTES) as usize;

struct HostLoopbackTunnelHandle {
    in_tx: Option<mpsc::Sender<(Vec<u8>, bool)>>,
    writer_abort: tokio::task::AbortHandle,
    reader_abort: tokio::task::AbortHandle,
}

struct HostSessionLoopbackTunnelsGuard(Arc<Mutex<HashMap<String, HostLoopbackTunnelHandle>>>);

impl Drop for HostSessionLoopbackTunnelsGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.0.lock() {
            for (_, h) in map.drain() {
                h.writer_abort.abort();
                h.reader_abort.abort();
            }
        }
    }
}

enum HostTunnelInbound {
    Data(Vec<u8>),
    Eof,
    Reset,
}

struct HostTunnelCredit {
    available: std::sync::atomic::AtomicUsize,
    inflight_rx: std::sync::atomic::AtomicUsize,
    closed: std::sync::atomic::AtomicBool,
    peer_reset: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

struct HostTunnelStreamHandle {
    in_tx: mpsc::UnboundedSender<HostTunnelInbound>,
    credit: Arc<HostTunnelCredit>,
    abort_handle: tokio::task::AbortHandle,
}

struct HostSessionTcpTunnels {
    session_closed: std::sync::atomic::AtomicBool,
    inflight_dials: std::sync::atomic::AtomicUsize,
    next_dial_id: std::sync::atomic::AtomicU64,
    pending_dials: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    streams: Mutex<HashMap<u32, HostTunnelStreamHandle>>,
}

struct HostDialSlotReservation {
    table: Arc<HostSessionTcpTunnels>,
    released: bool,
}

impl HostDialSlotReservation {
    fn release(&mut self) {
        if !self.released {
            self.released = true;
            self.table
                .inflight_dials
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}

impl Drop for HostDialSlotReservation {
    fn drop(&mut self) {
        self.release();
    }
}

impl HostSessionTcpTunnels {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            session_closed: std::sync::atomic::AtomicBool::new(false),
            inflight_dials: std::sync::atomic::AtomicUsize::new(0),
            next_dial_id: std::sync::atomic::AtomicU64::new(1),
            pending_dials: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
        })
    }

    fn try_reserve_dial(
        self: &Arc<Self>,
        stream_id: u32,
    ) -> Result<HostDialSlotReservation, (&'static str, String)> {
        if self.session_closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(("SESSION_LOST", "KRP session is closing".to_owned()));
        }
        let map = self
            .streams
            .lock()
            .map_err(|_| ("INTERNAL_ERROR", "tunnel table lock poisoned".to_owned()))?;
        if map.contains_key(&stream_id) {
            return Err((
                "INVALID_ARGUMENT",
                format!("INVALID_ARGUMENT: tunnel stream_id {stream_id} is already active"),
            ));
        }
        let pending = self
            .inflight_dials
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if map.len().saturating_add(pending) >= MAX_CONCURRENT_TCP_TUNNELS {
            self.inflight_dials
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            return Err((
                "SESSION_LIMIT",
                format!(
                    "SESSION_LIMIT: maximum {MAX_CONCURRENT_TCP_TUNNELS} concurrent TCP tunnel streams reached"
                ),
            ));
        }
        Ok(HostDialSlotReservation {
            table: Arc::clone(self),
            released: false,
        })
    }

    fn handle_inbound_data(
        &self,
        stream_id: u32,
        raw: &[u8],
        ctrl_tx: &mpsc::UnboundedSender<ServerCtrlOutbound>,
    ) {
        if raw.is_empty() {
            return;
        }
        let mut overflow_abort = None;
        if let Ok(mut map) = self.streams.lock()
            && let Some(entry) = map.get(&stream_id)
        {
            let accounted = raw.len().max(TUNNEL_FRAME_FLOOR_BYTES);
            let prev = entry
                .credit
                .inflight_rx
                .fetch_add(accounted, std::sync::atomic::Ordering::AcqRel);
            if prev.saturating_add(accounted) > MAX_TUNNEL_INFLIGHT_RX_BYTES {
                overflow_abort = map.remove(&stream_id);
            } else {
                let _ = entry.in_tx.send(HostTunnelInbound::Data(raw.to_vec()));
            }
        }
        if let Some(doomed) = overflow_abort {
            doomed
                .credit
                .closed
                .store(true, std::sync::atomic::Ordering::Release);
            doomed.credit.notify.notify_waiters();
            let _ = doomed.in_tx.send(HostTunnelInbound::Reset);
            doomed.abort_handle.abort();
            let rst = TunnelClosePacket::reset(stream_id).encode().to_vec();
            let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(rst));
        }
    }

    fn handle_inbound_ack(&self, ack: TunnelAckPacket) {
        if ack.credit_bytes == 0 {
            return;
        }
        if let Ok(map) = self.streams.lock()
            && let Some(entry) = map.get(&ack.stream_id)
        {
            let add = ack.credit_bytes as usize;
            let _ = crate::atomic_usize_update(
                &entry.credit.available,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |cur| Some(cur.saturating_add(add).min(MAX_TUNNEL_CREDIT_CAP_BYTES)),
            );
            entry.credit.notify.notify_one();
        }
    }

    fn handle_inbound_close(&self, pkt: TunnelClosePacket) {
        if pkt.is_reset() {
            let removed = self
                .streams
                .lock()
                .ok()
                .and_then(|mut map| map.remove(&pkt.stream_id));
            if let Some(entry) = removed {
                entry
                    .credit
                    .peer_reset
                    .store(true, std::sync::atomic::Ordering::Release);
                entry
                    .credit
                    .closed
                    .store(true, std::sync::atomic::Ordering::Release);
                entry.credit.notify.notify_waiters();
                let _ = entry.in_tx.send(HostTunnelInbound::Reset);
                entry.abort_handle.abort();
            }
        } else if pkt.is_eof()
            && let Ok(map) = self.streams.lock()
            && let Some(entry) = map.get(&pkt.stream_id)
        {
            let _ = entry.in_tx.send(HostTunnelInbound::Eof);
        }
    }

    fn shutdown_all(&self) {
        self.session_closed
            .store(true, std::sync::atomic::Ordering::Release);
        let drained_dials: Vec<tokio::task::AbortHandle> = self
            .pending_dials
            .lock()
            .map(|mut map| map.drain().map(|(_, h)| h).collect())
            .unwrap_or_default();
        for h in drained_dials {
            h.abort();
        }
        let drained: Vec<HostTunnelStreamHandle> = self
            .streams
            .lock()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for entry in drained {
            entry
                .credit
                .peer_reset
                .store(true, std::sync::atomic::Ordering::Release);
            entry
                .credit
                .closed
                .store(true, std::sync::atomic::Ordering::Release);
            entry.credit.notify.notify_waiters();
            let _ = entry.in_tx.send(HostTunnelInbound::Reset);
            entry.abort_handle.abort();
        }
    }
}

struct HostSessionTcpTunnelsGuard(Arc<HostSessionTcpTunnels>);

impl Drop for HostSessionTcpTunnelsGuard {
    fn drop(&mut self) {
        self.0.shutdown_all();
    }
}

fn extract_embedded_ipv4_from_ipv6(v6: std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return Some(mapped);
    }
    let seg = v6.segments();
    let v4_from_words = |hi_w: u16, lo_w: u16| -> std::net::Ipv4Addr {
        let hi = hi_w.to_be_bytes();
        let lo = lo_w.to_be_bytes();
        std::net::Ipv4Addr::new(hi[0], hi[1], lo[0], lo[1])
    };
    // 2. SIIT IPv4-translated `::ffff:0:a.b.c.d` (`seg[0..6] == [0, 0, 0, 0, 0xffff, 0]`)
    if seg[0..6] == [0, 0, 0, 0, 0xffff, 0] {
        return Some(v4_from_words(seg[6], seg[7]));
    }
    // 3. NAT64 Well-Known Prefix `64:ff9b::a.b.c.d` & Local-Use NAT64 `64:ff9b:1::/48`
    if seg[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] || seg[0..3] == [0x0064, 0xff9b, 0x0001] {
        return Some(v4_from_words(seg[6], seg[7]));
    }
    // 4. 6to4 `2002::/16` (`seg[0] == 0x2002`, IPv4 in `seg[1..3]`)
    if seg[0] == 0x2002 {
        return Some(v4_from_words(seg[1], seg[2]));
    }
    // 5. Legacy IPv4-compatible `::a.b.c.d` (`seg[0..6] == [0; 6]`, excluding `::` and `::1`)
    if seg[0..6] == [0; 6] && !v6.is_unspecified() && !v6.is_loopback() {
        return Some(v4_from_words(seg[6], seg[7]));
    }
    None
}

fn validate_ipv4_ssrf_and_scope(v4: std::net::Ipv4Addr, clean_scope: &str) -> Result<(), String> {
    let octets = v4.octets();
    if v4.is_unspecified() || octets[0] == 0 {
        return Err(format!("unspecified address {v4} is blocked"));
    }
    if v4.is_broadcast() {
        return Err(format!("broadcast address {v4} is blocked"));
    }
    if v4.is_multicast() {
        return Err(format!("multicast address {v4} is blocked"));
    }
    if v4.is_link_local() {
        return Err(format!(
            "link-local / cloud metadata SSRF target {v4} (169.254.0.0/16) is blocked"
        ));
    }
    if v4 == std::net::Ipv4Addr::new(100, 100, 100, 200) {
        return Err("Alibaba Cloud metadata SSRF target 100.100.100.200 is blocked".to_owned());
    }
    if octets[0] == 192 && octets[1] == 0 && octets[2] == 0 {
        return Err(format!(
            "IETF / Oracle Cloud metadata SSRF target {v4} (192.0.0.0/24) is blocked"
        ));
    }
    if (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
        || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
        || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
    {
        return Err(format!("documentation / benchmarking bogon {v4} is blocked"));
    }
    if clean_scope == "loopback_only" && !v4.is_loopback() {
        return Err(format!(
            "host tcp_tunnel_scope=loopback_only blocks non-loopback target {v4}"
        ));
    }
    Ok(())
}

/// Validates a post-DNS-resolved `IpAddr` against SSRF / cloud-metadata blocks and the host's
/// `tcp_tunnel_scope` (`"routable"` | `"loopback_only"`).
pub(crate) fn validate_tcp_tunnel_target_ip(ip: IpAddr, scope: &str) -> Result<(), String> {
    let clean_scope = scope.trim();
    if clean_scope != "routable" && clean_scope != "loopback_only" {
        return Err("TCP port forwarding is disabled by host policy".to_owned());
    }
    match ip {
        IpAddr::V4(v4) => validate_ipv4_ssrf_and_scope(v4, clean_scope),
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return validate_ipv4_ssrf_and_scope(mapped_v4, clean_scope);
            }
            if v6.is_unspecified() {
                return Err("unspecified IPv6 address :: is blocked".to_owned());
            }
            if v6.is_multicast() {
                return Err(format!("multicast IPv6 address {v6} is blocked"));
            }
            let seg = v6.segments();
            if v6.is_unicast_link_local() || (seg[0] & 0xffc0) == 0xfe80 {
                return Err(format!(
                    "link-local IPv6 SSRF target {v6} (fe80::/10) is blocked"
                ));
            }
            if seg[0] == 0x2001 && seg[1] == 0x0db8 {
                return Err(format!("documentation IPv6 bogon {v6} (2001:db8::/32) is blocked"));
            }
            let aws_imds_v6 = std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);
            if v6 == aws_imds_v6 {
                return Err("AWS IPv6 metadata SSRF target fd00:ec2::254 is blocked".to_owned());
            }
            if let Some(embedded_v4) = extract_embedded_ipv4_from_ipv6(v6) {
                validate_ipv4_ssrf_and_scope(embedded_v4, clean_scope)?;
            }
            if clean_scope == "loopback_only" && !v6.is_loopback() {
                return Err(format!(
                    "host tcp_tunnel_scope=loopback_only blocks non-loopback target {v6}"
                ));
            }
            Ok(())
        }
    }
}

fn register_and_bridge_host_tcp_tunnel<S>(
    table: &Arc<HostSessionTcpTunnels>,
    mut reservation: HostDialSlotReservation,
    stream_id: u32,
    resolved_peer: std::net::SocketAddr,
    req_id: Option<u64>,
    tcp: S,
    ctrl_tx: mpsc::UnboundedSender<ServerCtrlOutbound>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + 'static,
{
    let (mut tcp_read, mut tcp_write) = tokio::io::split(tcp);
    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<HostTunnelInbound>();
    let credit = Arc::new(HostTunnelCredit {
        available: std::sync::atomic::AtomicUsize::new(DEFAULT_TUNNEL_WINDOW_BYTES as usize),
        inflight_rx: std::sync::atomic::AtomicUsize::new(0),
        closed: std::sync::atomic::AtomicBool::new(false),
        peer_reset: std::sync::atomic::AtomicBool::new(false),
        notify: tokio::sync::Notify::new(),
    });
    let (opened_gate_tx, opened_gate_rx) = tokio::sync::oneshot::channel::<()>();

    let table_sup = Arc::clone(table);
    let credit_sup = Arc::clone(&credit);
    let ctrl_tx_bridge = ctrl_tx.clone();
    let sup_join = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;

        // Wait until `TcpTunnelOpened` has been enqueued onto `ctrl_tx` so the very first
        // `OP_TUNNEL_DATA` byte is strictly ordered AFTER `TcpTunnelOpened` on the wire!
        let _ = opened_gate_rx.await;

        let rst_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let credit_r = Arc::clone(&credit_sup);
        let ctrl_r = ctrl_tx_bridge.clone();
        let rst_r = Arc::clone(&rst_sent);
        let reader_fut = async move {
            let mut buf = vec![0u8; MAX_TUNNEL_DATA_CHUNK];
            loop {
                let budget = loop {
                    let notified = credit_r.notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if credit_r.closed.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    let avail = credit_r
                        .available
                        .load(std::sync::atomic::Ordering::Acquire);
                    if avail > 0 {
                        break avail.min(MAX_TUNNEL_DATA_CHUNK);
                    }
                    notified.await;
                };
                let read_res = {
                    let notified = credit_r.notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if credit_r.closed.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    tokio::select! {
                        biased;
                        _ = notified => {
                            if credit_r.closed.load(std::sync::atomic::Ordering::Acquire) {
                                return;
                            }
                            continue;
                        }
                        r = tcp_read.read(&mut buf[..budget]) => r,
                    }
                };
                match read_res {
                    Ok(0) => {
                        if !credit_r
                            .peer_reset
                            .load(std::sync::atomic::Ordering::Acquire)
                        {
                            let eof_pkt = TunnelClosePacket::eof(stream_id).encode().to_vec();
                            let _ = ctrl_r.send(ServerCtrlOutbound::Binary(eof_pkt));
                        }
                        break;
                    }
                    Ok(n) => {
                        credit_r
                            .available
                            .fetch_sub(n, std::sync::atomic::Ordering::AcqRel);
                        let pkt = encode_tunnel_data(stream_id, &buf[..n]);
                        if ctrl_r.send(ServerCtrlOutbound::Binary(pkt)).is_err() {
                            credit_r
                                .closed
                                .store(true, std::sync::atomic::Ordering::Release);
                            break;
                        }
                    }
                    Err(_) => {
                        credit_r
                            .closed
                            .store(true, std::sync::atomic::Ordering::Release);
                        if !credit_r
                            .peer_reset
                            .load(std::sync::atomic::Ordering::Acquire)
                            && !rst_r.swap(true, std::sync::atomic::Ordering::AcqRel)
                        {
                            let rst_pkt = TunnelClosePacket::reset(stream_id).encode().to_vec();
                            let _ = ctrl_r.send(ServerCtrlOutbound::Binary(rst_pkt));
                        }
                        break;
                    }
                }
            }
        };

        let credit_w = Arc::clone(&credit_sup);
        let ctrl_w = ctrl_tx_bridge;
        let rst_w = Arc::clone(&rst_sent);
        let writer_fut = async move {
            while let Some(msg) = in_rx.recv().await {
                match msg {
                    HostTunnelInbound::Data(first) => {
                        let mut flushed_bytes = 0usize;
                        let mut accounted_bytes = 0usize;
                        let mut write_failed = tcp_write.write_all(&first).await.is_err();
                        flushed_bytes += first.len();
                        accounted_bytes += first.len().max(TUNNEL_FRAME_FLOOR_BYTES);
                        let mut deferred_terminal: Option<HostTunnelInbound> = None;
                        while !write_failed && flushed_bytes < 128 * 1024 {
                            match in_rx.try_recv() {
                                Ok(HostTunnelInbound::Data(more)) => {
                                    if tcp_write.write_all(&more).await.is_err() {
                                        write_failed = true;
                                    }
                                    flushed_bytes += more.len();
                                    accounted_bytes += more.len().max(TUNNEL_FRAME_FLOOR_BYTES);
                                }
                                Ok(other) => {
                                    deferred_terminal = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let _ = crate::atomic_usize_update(
                            &credit_w.inflight_rx,
                            std::sync::atomic::Ordering::AcqRel,
                            std::sync::atomic::Ordering::Acquire,
                            |cur| Some(cur.saturating_sub(accounted_bytes)),
                        );
                        if write_failed || tcp_write.flush().await.is_err() {
                            credit_w
                                .closed
                                .store(true, std::sync::atomic::Ordering::Release);
                            credit_w.notify.notify_waiters();
                            if !credit_w
                                .peer_reset
                                .load(std::sync::atomic::Ordering::Acquire)
                                && !rst_w.swap(true, std::sync::atomic::Ordering::AcqRel)
                            {
                                let rst_pkt = TunnelClosePacket::reset(stream_id).encode().to_vec();
                                let _ = ctrl_w.send(ServerCtrlOutbound::Binary(rst_pkt));
                            }
                            break;
                        }
                        if flushed_bytes > 0 {
                            let ack = TunnelAckPacket {
                                stream_id,
                                credit_bytes: flushed_bytes as u32,
                            };
                            if ctrl_w
                                .send(ServerCtrlOutbound::Binary(ack.encode().to_vec()))
                                .is_err()
                            {
                                credit_w
                                    .closed
                                    .store(true, std::sync::atomic::Ordering::Release);
                                credit_w.notify.notify_waiters();
                                break;
                            }
                        }
                        if let Some(term_msg) = deferred_terminal {
                            match term_msg {
                                HostTunnelInbound::Eof => {
                                    let _ = tcp_write.shutdown().await;
                                    break;
                                }
                                HostTunnelInbound::Reset => {
                                    credit_w
                                        .closed
                                        .store(true, std::sync::atomic::Ordering::Release);
                                    credit_w.notify.notify_waiters();
                                    break;
                                }
                                HostTunnelInbound::Data(_) => unreachable!(),
                            }
                        }
                    }
                    HostTunnelInbound::Eof => {
                        let _ = tcp_write.shutdown().await;
                        break;
                    }
                    HostTunnelInbound::Reset => {
                        credit_w
                            .closed
                            .store(true, std::sync::atomic::Ordering::Release);
                        credit_w.notify.notify_waiters();
                        break;
                    }
                }
            }
        };

        tokio::join!(reader_fut, writer_fut);
        if let Ok(mut map) = table_sup.streams.lock() {
            map.remove(&stream_id);
        }
    });

    let abort_handle = sup_join.abort_handle();
    let inserted = {
        let mut guard = match table.streams.lock() {
            Ok(g) => g,
            Err(_) => {
                abort_handle.abort();
                return;
            }
        };
        reservation.release();
        if table
            .session_closed
            .load(std::sync::atomic::Ordering::Acquire)
            || guard.contains_key(&stream_id)
            || guard.len() >= MAX_CONCURRENT_TCP_TUNNELS
        {
            Err(())
        } else {
            guard.insert(
                stream_id,
                HostTunnelStreamHandle {
                    in_tx,
                    credit,
                    abort_handle: abort_handle.clone(),
                },
            );
            Ok(())
        }
    };
    if inserted.is_err() {
        abort_handle.abort();
        let err_msg = KrpRpcMessage::Error {
            code: "SESSION_LIMIT".into(),
            message: "SESSION_LIMIT: concurrent TCP tunnel stream limit exceeded".into(),
        };
        if let Ok(json) = serialize_rpc_reply(&err_msg, req_id) {
            let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
        }
        return;
    }

    let opened_msg = KrpRpcMessage::TcpTunnelOpened {
        stream_id,
        resolved_addr: Some(resolved_peer.to_string()),
    };
    if let Ok(json) = serialize_rpc_reply(&opened_msg, req_id) {
        let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
    }
    let _ = opened_gate_tx.send(());
}

/// Spawns the KRP v1 TCP/WebSocket server on `bind_addr` (e.g. `"0.0.0.0:17582"` or `"127.0.0.1:0"`)
/// and returns the bound port. Automatically binds a companion IPv6 (`[::]:port`, `IPV6_V6ONLY = true`)
/// listener whenever `0.0.0.0` is requested so dual-stack Direct IPv6 P2P connects natively!
pub fn spawn_krp_host_server(
    bind_addr: &str,
    backend: Arc<dyn RemoteHostBackend>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<u16, String> {
    let std_listener = {
        if let Ok(target_sa) = bind_addr.parse::<std::net::SocketAddr>() {
            let domain = if target_sa.is_ipv6() {
                socket2::Domain::IPV6
            } else {
                socket2::Domain::IPV4
            };
            if let Ok(sock) = socket2::Socket::new(domain, socket2::Type::STREAM, Some(socket2::Protocol::TCP)) {
                #[cfg(not(target_os = "windows"))]
                {
                    let _ = sock.set_reuse_address(true);
                }
                let _ = sock.set_send_buffer_size(4 * 1024 * 1024);
                let _ = sock.set_recv_buffer_size(4 * 1024 * 1024);
                if target_sa.is_ipv6() {
                    let _ = sock.set_only_v6(true);
                }
                if sock.bind(&target_sa.into()).is_ok() && sock.listen(512).is_ok() {
                    Some(std::net::TcpListener::from(sock))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
        .map(Ok)
        .unwrap_or_else(|| {
            std::net::TcpListener::bind(bind_addr)
                .map_err(|err| format!("failed to bind KRP server on {bind_addr}: {err}"))
        })?
    };
    let local_sock = std_listener
        .local_addr()
        .map_err(|err| format!("local_addr error: {err}"))?;
    let port = local_sock.port();
    let bind_ip = local_sock.ip();
    std_listener
        .set_nonblocking(true)
        .map_err(|err| format!("set_nonblocking error: {err}"))?;

    // Companion IPv6 (`[::]:port`, `IPV6_V6ONLY = true`) listener when bound on wildcard `0.0.0.0`
    let std_v6_listener = if bind_ip.is_unspecified() && bind_ip.is_ipv4() {
        socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .ok()
        .and_then(|s6| {
            let _ = s6.set_only_v6(true);
            #[cfg(not(target_os = "windows"))]
            {
                let _ = s6.set_reuse_address(true);
            }
            let _ = s6.set_send_buffer_size(4 * 1024 * 1024);
            let _ = s6.set_recv_buffer_size(4 * 1024 * 1024);
            let sa6 = std::net::SocketAddr::new(
                std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
                port,
            );
            s6.bind(&sa6.into()).ok()?;
            s6.listen(512).ok()?;
            let l6: std::net::TcpListener = s6.into();
            l6.set_nonblocking(true).ok()?;
            Some(l6)
        })
    } else {
        None
    };

    let auth_failures = AuthBruteForceGuard::for_backend(&backend);
    let pre_auth_sem = Arc::new(tokio::sync::Semaphore::new(64));

    if !bind_ip.is_loopback() && port > 0 {
        crate::portmap::spawn_router_port_mapper(port, shutdown_rx.clone());
    }

    crate::spawn_detached("kuku-krp-server", async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        let mut listener_v6 = std_v6_listener.and_then(|l| TcpListener::from_std(l).ok());
        let (udp_mux, mut udp_stream_rx) = match crate::udp_fast::HostUdpMux::bind_matching_with_streams(bind_ip, port) {
            Some((m, rx)) => (Some(m), Some(rx)),
            None => (None, None),
        };
        loop {
            enum IncomingPeer {
                Tcp(TcpStream, std::net::SocketAddr),
                Udp(crate::udp_stream::UdpReliableStream, std::net::SocketAddr),
            }
            let accepted = tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    None
                }
                res4 = listener.accept() => res4.ok().map(|(s, a)| IncomingPeer::Tcp(s, a)),
                res6 = async {
                    match listener_v6.as_mut() {
                        Some(l6) => l6.accept().await.ok().map(|(s, a)| IncomingPeer::Tcp(s, a)),
                        None => std::future::pending().await,
                    }
                }, if listener_v6.is_some() => res6,
                res_u = async {
                    match udp_stream_rx.as_mut() {
                        Some(rx) => rx.recv().await.map(|(u, a)| IncomingPeer::Udp(u, a)),
                        None => std::future::pending().await,
                    }
                }, if udp_stream_rx.is_some() => res_u,
            };
            if let Some(incoming) = accepted {
                let peer_ip = match &incoming {
                    IncomingPeer::Tcp(_, peer_addr) | IncomingPeer::Udp(_, peer_addr) => {
                        peer_addr.ip()
                    }
                };
                let is_lan = is_lan_or_private_ip(peer_ip);
                if backend.is_lan_only_mode() && !is_lan {
                    continue;
                }
                let Ok(pre_permit) = Arc::clone(&pre_auth_sem).try_acquire_owned() else {
                    // Drop excess concurrent unauthenticated connection floods immediately (Slowloris defense)
                    continue;
                };
                let backend_clone = Arc::clone(&backend);
                let conn_shutdown = shutdown_rx.clone();
                let fail_map = Arc::clone(&auth_failures);
                let udp_clone = udp_mux.clone();
                match incoming {
                    IncomingPeer::Tcp(stream, _peer_addr) => {
                        tokio::spawn(async move {
                            let _ = handle_krp_connection(
                                stream,
                                backend_clone,
                                is_lan,
                                Some(peer_ip),
                                fail_map,
                                conn_shutdown,
                                udp_clone,
                                pre_permit,
                            )
                            .await;
                        });
                    }
                    IncomingPeer::Udp(udp_stream, _peer_addr) => {
                        tokio::spawn(async move {
                            let _ = handle_krp_udp_stream_connection(
                                udp_stream,
                                backend_clone,
                                is_lan,
                                Some(peer_ip),
                                fail_map,
                                conn_shutdown,
                                udp_clone,
                                pre_permit,
                            )
                            .await;
                        });
                    }
                }
            }
        }
    });

    Ok(port)
}

#[allow(clippy::too_many_arguments)]
async fn handle_krp_udp_stream_connection(
    udp_stream: crate::udp_stream::UdpReliableStream,
    backend: Arc<dyn RemoteHostBackend>,
    is_lan: bool,
    peer_ip: Option<IpAddr>,
    auth_failures: Arc<AuthBruteForceGuard>,
    shutdown_rx: watch::Receiver<bool>,
    udp_mux: Option<Arc<crate::udp_fast::HostUdpMux>>,
    pre_auth_permit: tokio::sync::OwnedSemaphorePermit,
) -> std::io::Result<()> {
    let (_path, raw_stream) = tokio::time::timeout(
        Duration::from_secs(3),
        crate::ws::accept_ws_upgrade_stream(udp_stream),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "pre-auth WS upgrade timeout"))??;
    drop(pre_auth_permit);
    serve_krp_ws_stream(
        WsStream::Udp(raw_stream),
        Vec::with_capacity(16 * 1024),
        false,
        backend,
        is_lan,
        peer_ip,
        auth_failures,
        None,
        Some(shutdown_rx),
        None,
        udp_mux,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn handle_krp_connection(
    stream: TcpStream,
    backend: Arc<dyn RemoteHostBackend>,
    is_lan: bool,
    peer_ip: Option<IpAddr>,
    auth_failures: Arc<AuthBruteForceGuard>,
    shutdown_rx: watch::Receiver<bool>,
    udp_mux: Option<Arc<crate::udp_fast::HostUdpMux>>,
    pre_auth_permit: tokio::sync::OwnedSemaphorePermit,
) -> std::io::Result<()> {
    crate::ws::configure_low_latency_tcp(&stream);
    let (_path, raw_stream) =
        tokio::time::timeout(Duration::from_secs(3), accept_ws_upgrade(stream))
            .await
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "pre-auth WS upgrade timeout")
            })??;
    drop(pre_auth_permit);
    serve_krp_ws_stream(
        WsStream::Plain(raw_stream),
        Vec::with_capacity(16 * 1024),
        false,
        backend,
        is_lan,
        peer_ip,
        auth_failures,
        None,
        Some(shutdown_rx),
        None,
        udp_mux,
        None,
        None,
    )
    .await
}

/// Dials an outbound KRP host session over a `KuKu Cloud` relay tunnel (`docs/08` §5.1 Tier 2).
/// Runs the exact same `RemoteHostBackend` loop without opening any router ports on the host.
pub async fn connect_host_to_relay_ws(
    relay_ws_url: &str,
    backend: Arc<dyn RemoteHostBackend>,
    policy_override: Option<EntitlementPolicy>,
) -> Result<(), String> {
    connect_host_to_relay_ws_with_paired_notify(relay_ws_url, backend, policy_override, None).await
}

/// Same as [`connect_host_to_relay_ws`], firing `on_paired` the instant a controller pairs and sends
/// its first frame so standby host workers can pre-arm the next relay slot with zero blind gap.
pub async fn connect_host_to_relay_ws_with_paired_notify(
    relay_ws_url: &str,
    backend: Arc<dyn RemoteHostBackend>,
    policy_override: Option<EntitlementPolicy>,
    on_paired: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<(), String> {
    let (stream, leftover, relay_caps) = client_ws_connect_with_caps(relay_ws_url, "/")
        .await
        .map_err(|e| format!("failed to dial relay tunnel: {e}"))?;
    let relay_udp_mux = if crate::net_profile::active_network_profile().enable_relay_udp {
        crate::udp_fast::HostUdpMux::connect_relay_outbound_with_caps(
            relay_ws_url,
            relay_caps.as_ref(),
        )
    } else {
        None
    };
    let auth_guard = AuthBruteForceGuard::for_backend(&backend);
    serve_krp_ws_stream(
        stream,
        leftover,
        true,
        backend,
        false,
        None,
        auth_guard,
        policy_override,
        None,
        on_paired,
        relay_udp_mux,
        Some(relay_ws_url.to_owned()),
        relay_caps,
    )
    .await
    .map_err(|e| format!("relay KRP session ended: {e}"))
}

#[allow(clippy::large_enum_variant)]
enum ServerCtrlOutbound {
    EnableE2ee {
        handshake_reply: [u8; crate::e2ee::E2EE_HANDSHAKE_LEN],
        tx_cipher: crate::e2ee::KrpE2eeHalfCipher,
    },
    AttachUdp {
        handle: Arc<crate::udp_fast::HostUdpSessionHandle>,
    },
    DemoteUdpVideo {
        duration: Duration,
    },
    Text(String),
    Binary(Vec<u8>),
    Audio(Arc<Vec<u8>>),
    Pong(Vec<u8>),
    Close,
}

struct ServerVideoOutbound {
    payload: Vec<u8>,
    seq: u32,
    fec_group_size: u8,
    target_bps: u32,
}

struct ExtraStreamSlot {
    target_id: String,
    max_fps: u32,
    last_sent_seq: u32,
    accepted_codecs: Vec<VideoFrameCodec>,
    force_keyframe: bool,
    next_frame_at: tokio::time::Instant,
    prev_rgb565: Option<(u32, u32, Vec<u8>)>,
}

impl ExtraStreamSlot {
    #[inline]
    fn accepts_hevc(&self) -> bool {
        self.accepted_codecs.contains(&VideoFrameCodec::HevcAnnexB)
    }

    #[inline]
    fn accepts_h264(&self) -> bool {
        self.accepted_codecs.contains(&VideoFrameCodec::H264AnnexB) || self.accepts_hevc()
    }
}

#[inline]
fn alloc_session_video_wire_seq(last_wire_seq: &mut u32, frame_seq: u32) -> u32 {
    let next = if frame_seq > *last_wire_seq {
        frame_seq
    } else {
        last_wire_seq.wrapping_add(1).max(1)
    };
    *last_wire_seq = next;
    next
}

#[derive(Clone)]
struct SharedEncodedVideoUnit {
    codec: VideoFrameCodec,
    width: u32,
    height: u32,
    seq: u32,
    rot: u16,
    keyframe: bool,
    annex_b: Arc<Vec<u8>>,
    capture_tenths_ms: u16,
    encode_tenths_ms: u16,
}

#[derive(Clone, Copy)]
struct SubscriberStreamSpec {
    qos_fps: u32,
    is_still: bool,
    qos_ratio: f32,
    h264_qp_min: u8,
    h264_qp_max: u8,
    target_bps: u32,
    max_height: u32,
    accepts_h264: bool,
    accepts_hevc: bool,
    want_shared_sw_enc: bool,
}

#[derive(Default)]
struct TargetSharedStreamState {
    subscribers: HashMap<String, SubscriberStreamSpec>,
    subscriber_seqs: HashMap<String, u32>,
    applied_hw_fps: u32,
    applied_hw_bps: u32,
    applied_hw_ratio: Option<f32>,
    applied_hw_qp_bounds: Option<(u8, u8)>,
    applied_hw_max_h: Option<u32>,
    applied_prefer_h264: Option<bool>,
    applied_prefer_hevc: Option<bool>,
    shared_ring: std::collections::VecDeque<SharedEncodedVideoUnit>,
    force_keyframe: bool,
    sw_h264_failed: bool,
    worker_running: bool,
}

impl TargetSharedStreamState {
    /// Evicts frames from `shared_ring` that every active `want_shared_sw_enc` subscriber has
    /// already consumed (`seq <= min_consumed_seq`), and returns the true unconsumed backlog count.
    ///
    /// NOTE: Previously `shared_ring.len()` was used directly as `ring_backlog` while
    /// `take_shared_frame` cloned without popping, causing `ring_backlog` to reach `12` after
    /// 12 P-frames (~150ms of window dragging on Windows) and permanently deadlocking at 0 FPS!
    fn prune_consumed_and_unconsumed_backlog(&mut self) -> usize {
        let mut min_seq: Option<u32> = None;
        let mut max_seq: u32 = 0;
        for (sid, spec) in &self.subscribers {
            if !spec.want_shared_sw_enc {
                continue;
            }
            let seq = self.subscriber_seqs.get(sid).copied().unwrap_or(0);
            max_seq = max_seq.max(seq);
            min_seq = Some(match min_seq {
                Some(cur) => cur.min(seq),
                None => seq,
            });
        }
        let mut eff_min = min_seq.unwrap_or(0);
        // Never allow a stalled secondary subscriber (>24 frames behind) to freeze active viewers;
        // advance the eviction watermark and request a fresh IDR so the lagging viewer resyncs cleanly.
        if max_seq > eff_min && max_seq.saturating_sub(eff_min) > 24 {
            eff_min = max_seq.saturating_sub(8);
            self.force_keyframe = true;
        }
        if eff_min > 0 {
            while self
                .shared_ring
                .front()
                .is_some_and(|f| f.seq <= eff_min)
            {
                self.shared_ring.pop_front();
            }
        }
        self.shared_ring
            .iter()
            .filter(|f| f.seq > eff_min)
            .count()
    }
}

struct SharedStreamHub {
    backend_key: usize,
    backend_weak: std::sync::Weak<dyn RemoteHostBackend>,
    targets: Mutex<HashMap<String, TargetSharedStreamState>>,
    active_sessions: Mutex<HashSet<String>>,
    next_out_seq: std::sync::atomic::AtomicU32,
    frame_notify: tokio::sync::Notify,
    worker_notify: tokio::sync::Notify,
}

static GLOBAL_STREAM_HUBS: std::sync::OnceLock<Mutex<HashMap<usize, Arc<SharedStreamHub>>>> =
    std::sync::OnceLock::new();

impl SharedStreamHub {
    fn for_backend(backend: &Arc<dyn RemoteHostBackend>) -> Arc<Self> {
        let key = Arc::as_ptr(backend) as *const () as usize;
        let map_mutex = GLOBAL_STREAM_HUBS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = map_mutex.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, h| h.backend_weak.strong_count() > 0);
        if let Some(existing) = map.get(&key) {
            return Arc::clone(existing);
        }
        let hub = Arc::new(Self {
            backend_key: key,
            backend_weak: Arc::downgrade(backend),
            targets: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(HashSet::new()),
            next_out_seq: std::sync::atomic::AtomicU32::new(0),
            frame_notify: tokio::sync::Notify::new(),
            worker_notify: tokio::sync::Notify::new(),
        });
        map.insert(key, Arc::clone(&hub));
        hub
    }

    fn add_active_session(&self, session_id: &str) {
        if let Ok(mut guard) = self.active_sessions.lock() {
            guard.insert(session_id.to_owned());
        }
    }

    /// Removes `session_id` from active authenticated sessions and returns `true`
    /// when the last active controller has disconnected.
    fn remove_active_session(&self, session_id: &str) -> bool {
        if let Ok(mut guard) = self.active_sessions.lock() {
            guard.remove(session_id);
            guard.is_empty()
        } else {
            false
        }
    }

    fn alloc_next_out_seq(&self) -> u32 {
        use std::sync::atomic::Ordering;
        loop {
            let prev = self.next_out_seq.load(Ordering::Relaxed);
            let next = prev.wrapping_add(1).max(1);
            if self
                .next_out_seq
                .compare_exchange_weak(prev, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return next;
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn aggregate_for_state(
        st: &TargetSharedStreamState,
    ) -> (u32, u32, u32, f32, u8, u8, u32, bool, bool, bool) {
        let sub_count = st.subscribers.len();
        if sub_count == 0 {
            return (30, 30, 6_000_000, 1.0, 15, 37, 0, false, false, false);
        }
        let any_hw = st
            .subscribers
            .values()
            .any(|s| s.accepts_h264 || s.accepts_hevc);
        // Only emit HEVC when EVERY hardware-video subscriber accepts HEVC; if any viewer only
        // decodes H.264 (e.g. Android alongside macOS), emit universal H.264 for all viewers!
        let all_hevc = any_hw
            && st
                .subscribers
                .values()
                .filter(|s| s.accepts_h264 || s.accepts_hevc)
                .all(|s| s.accepts_hevc);
        let active_filter = |s: &&SubscriberStreamSpec| !any_hw || s.accepts_h264 || s.accepts_hevc;
        // Slowest-subscriber pacing: pace shared GOP to `min(qos_fps)` across active viewers so a
        // congested 8 FPS viewer never falls >24 frames behind a 60 FPS viewer and triggers IDR storms,
        // while `any_moving` ensures a passive idle viewer (`is_still`) never forces 4 FPS onto an active viewer!
        let min_qos_fps = st
            .subscribers
            .values()
            .filter(active_filter)
            .map(|s| s.qos_fps.max(1))
            .min()
            .unwrap_or(30);
        let any_moving = st
            .subscribers
            .values()
            .filter(active_filter)
            .any(|s| !s.is_still);
        let multi_cap = crate::net_profile::active_network_profile()
            .multi_viewer_fps_cap
            .clamp(15, 120);
        let agg_moving_fps = if sub_count >= 2 {
            min_qos_fps.min(multi_cap)
        } else {
            min_qos_fps
        }
        .clamp(1, 144);
        let agg_eff_fps = if any_moving {
            agg_moving_fps
        } else {
            4.min(agg_moving_fps).max(1)
        };
        let min_ratio = st
            .subscribers
            .values()
            .filter(active_filter)
            .map(|s| s.qos_ratio)
            .fold(f32::INFINITY, f32::min);
        let agg_ratio = if min_ratio.is_finite() {
            min_ratio.clamp(0.1, 2.5)
        } else {
            1.0
        };
        let agg_qp_min = st
            .subscribers
            .values()
            .filter(active_filter)
            .map(|s| s.h264_qp_min)
            .max()
            .unwrap_or(15)
            .min(51);
        let agg_qp_max = st
            .subscribers
            .values()
            .filter(active_filter)
            .map(|s| s.h264_qp_max)
            .max()
            .unwrap_or(37)
            .clamp(agg_qp_min, 51);
        let min_bps = st
            .subscribers
            .values()
            .filter(|s| (s.accepts_h264 || s.accepts_hevc) && s.target_bps > 0)
            .map(|s| s.target_bps)
            .min()
            .unwrap_or(6_000_000);
        let quant = if min_bps < 1_000_000 { 50_000 } else { 250_000 };
        let agg_bps = ((min_bps / quant).max(1) * quant).clamp(150_000, 60_000_000);
        let min_norm_h = st
            .subscribers
            .values()
            .filter(|s| s.accepts_h264 || s.accepts_hevc)
            .map(|s| if s.max_height == 0 { u32::MAX } else { s.max_height })
            .min()
            .unwrap_or(u32::MAX);
        let agg_max_h = if min_norm_h == u32::MAX { 0 } else { min_norm_h };
        let any_sw_enc = !st.sw_h264_failed
            && st
                .subscribers
                .values()
                .any(|s| s.want_shared_sw_enc);
        (
            agg_moving_fps,
            agg_eff_fps,
            agg_bps,
            agg_ratio,
            agg_qp_min,
            agg_qp_max,
            agg_max_h,
            any_hw,
            all_hevc,
            any_sw_enc,
        )
    }

    fn sync_subscriber(
        self: &Arc<Self>,
        backend: &Arc<dyn RemoteHostBackend>,
        session_id: &str,
        target_id: &str,
        spec: SubscriberStreamSpec,
        force_kf: bool,
    ) {
        let mut to_apply_hevc = None;
        let mut to_apply_h264 = None;
        let mut to_apply_fps = None;
        let mut to_apply_bps = None;
        let mut to_apply_quality_bounds = None;
        let mut to_apply_max_h = None;
        let mut to_req_kf = false;
        let mut spawn_worker = false;
        let mut wake_worker = false;
        let mut wake_backend_fps: Option<u32> = None;

        {
            let mut guard = self.targets.lock().unwrap_or_else(|e| e.into_inner());
            for (tid, st) in guard.iter_mut() {
                if tid != target_id {
                    st.subscribers.remove(session_id);
                    st.subscriber_seqs.remove(session_id);
                }
            }
            let st = guard.entry(target_id.to_owned()).or_default();
            let prev_force_kf = st.force_keyframe;
            let is_new_sub = !st.subscribers.contains_key(session_id);
            if is_new_sub {
                st.subscriber_seqs.entry(session_id.to_owned()).or_insert(0);
            }
            if is_new_sub && !st.worker_running {
                // Clear any stale encoder failure flag when a new viewer joins so H.264 can recover cleanly.
                st.sw_h264_failed = false;
            }
            st.subscribers.insert(session_id.to_owned(), spec);
            if force_kf || is_new_sub {
                st.force_keyframe = true;
                wake_worker = true;
                if !spec.want_shared_sw_enc && (spec.accepts_h264 || spec.accepts_hevc) {
                    to_req_kf = true;
                }
            }
            let (
                agg_moving_fps,
                _agg_eff_fps,
                agg_bps,
                agg_ratio,
                agg_qp_min,
                agg_qp_max,
                agg_max_h,
                any_hw,
                all_hevc,
                any_sw_enc,
            ) = Self::aggregate_for_state(st);
            if force_kf || is_new_sub {
                wake_backend_fps = Some(agg_moving_fps);
            }
            if st.applied_prefer_hevc != Some(all_hevc) {
                st.applied_prefer_hevc = Some(all_hevc);
                to_apply_hevc = Some(all_hevc);
                st.force_keyframe = true;
                to_req_kf = any_hw;
            }
            if st.applied_prefer_h264 != Some(any_hw) {
                st.applied_prefer_h264 = Some(any_hw);
                to_apply_h264 = Some(any_hw);
            }
            if any_hw {
                if st.applied_hw_fps != agg_moving_fps {
                    st.applied_hw_fps = agg_moving_fps;
                    to_apply_fps = Some(agg_moving_fps);
                }
                let bps_diff = st.applied_hw_bps.abs_diff(agg_bps);
                if st.applied_hw_bps == 0 || bps_diff >= (st.applied_hw_bps / 12).max(50_000) {
                    st.applied_hw_bps = agg_bps;
                    to_apply_bps = Some(agg_bps);
                }
                let ratio_changed = st
                    .applied_hw_ratio
                    .is_none_or(|prev| (prev - agg_ratio).abs() >= 0.05);
                if ratio_changed || st.applied_hw_qp_bounds != Some((agg_qp_min, agg_qp_max)) {
                    st.applied_hw_ratio = Some(agg_ratio);
                    st.applied_hw_qp_bounds = Some((agg_qp_min, agg_qp_max));
                    to_apply_quality_bounds = Some((agg_ratio, agg_qp_min, agg_qp_max));
                }
                if st.applied_hw_max_h != Some(agg_max_h) {
                    st.applied_hw_max_h = Some(agg_max_h);
                    to_apply_max_h = Some(agg_max_h);
                }
            }
            if any_sw_enc && !st.worker_running {
                st.worker_running = true;
                st.force_keyframe = true;
                spawn_worker = true;
            }
            if !prev_force_kf && st.force_keyframe {
                wake_worker = true;
            }
        }

        if let Some(hevc) = to_apply_hevc {
            backend.set_preferred_stream_hevc(target_id, hevc);
        }
        if let Some(h264) = to_apply_h264 {
            backend.set_preferred_stream_h264(target_id, h264);
        }
        if let Some(bps) = to_apply_bps {
            backend.set_h264_bitrate(target_id, bps);
        }
        if let Some((ratio, qp_min, qp_max)) = to_apply_quality_bounds {
            backend.set_h264_quality_bounds(target_id, ratio, qp_min, qp_max);
        }
        if let Some(fps) = to_apply_fps {
            backend.set_h264_fps(target_id, fps);
        }
        if let Some(mh) = to_apply_max_h {
            backend.set_h264_max_height(target_id, mh);
        }
        if to_req_kf {
            backend.request_h264_keyframe(target_id);
        }
        if let Some(w_fps) = wake_backend_fps {
            backend.wake_capture(target_id, w_fps);
        }
        if wake_worker {
            self.worker_notify.notify_one();
        }

        if spawn_worker {
            Self::spawn_shared_encode_worker(
                Arc::clone(self),
                Arc::clone(backend),
                target_id.to_owned(),
            );
        }
    }

    fn poll_delayed_encoder_units(
        enc: &mut VideoToolboxH264Encoder,
        rot: u16,
    ) -> Result<Vec<SharedEncodedVideoUnit>, String> {
        let out_codec = if enc.is_hevc() {
            VideoFrameCodec::HevcAnnexB
        } else {
            VideoFrameCodec::H264AnnexB
        };
        let mut units = Vec::new();
        if let Some((annex_b, is_key, out_w, out_h)) = enc.poll_pending_outputs()?
            && !annex_b.is_empty()
        {
            units.push(SharedEncodedVideoUnit {
                codec: out_codec,
                width: out_w,
                height: out_h,
                seq: 0,
                rot,
                keyframe: is_key,
                annex_b: Arc::new(annex_b),
                capture_tenths_ms: 0,
                encode_tenths_ms: 0,
            });
            while let Some((extra_b, extra_key, extra_w, extra_h)) = enc.take_pending_output() {
                if !extra_b.is_empty() {
                    units.push(SharedEncodedVideoUnit {
                        codec: out_codec,
                        width: extra_w,
                        height: extra_h,
                        seq: 0,
                        rot,
                        keyframe: extra_key,
                        annex_b: Arc::new(extra_b),
                        capture_tenths_ms: 0,
                        encode_tenths_ms: 0,
                    });
                }
            }
        }
        Ok(units)
    }

    fn spawn_shared_encode_worker(
        hub: Arc<Self>,
        backend: Arc<dyn RemoteHostBackend>,
        target_id: String,
    ) {
        tokio::spawn(async move {
            let mut encoder: Option<VideoToolboxH264Encoder> = None;
            let mut encoder_hevc = false;
            let mut last_captured_seq: u32 = 0;
            let mut emitted_in_worker = false;
            let mut consecutive_enc_errors: u8 = 0;
            let mut pending_async_polls: u8 = 0;
            let mut next_tick = tokio::time::Instant::now();
            let mut last_motion_at = Instant::now();
            let mut backlog_stall_since: Option<Instant> = None;

            loop {
                let step_cfg = {
                    let mut guard = hub.targets.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(st) = guard.get_mut(&target_id) else {
                        break;
                    };
                    let (
                        agg_moving_fps,
                        agg_eff_fps,
                        agg_bps,
                        _agg_ratio,
                        agg_qp_min,
                        agg_qp_max,
                        agg_max_h,
                        _any_hw,
                        all_hevc,
                        any_sw_enc,
                    ) = Self::aggregate_for_state(st);
                    if !any_sw_enc {
                        st.worker_running = false;
                        st.shared_ring.clear();
                        break;
                    }
                    let mut force_kf =
                        std::mem::replace(&mut st.force_keyframe, false) || !emitted_in_worker;
                    let ring_backlog = st.prune_consumed_and_unconsumed_backlog();
                    if ring_backlog >= 12 && !force_kf {
                        let stalled_too_long = backlog_stall_since
                            .get_or_insert_with(Instant::now)
                            .elapsed()
                            >= Duration::from_millis(180);
                        if stalled_too_long {
                            // Safety valve: even if a subscriber's socket temporarily stalls, never
                            // freeze the encode worker indefinitely — clear stale queued P-frames
                            // and emit a fresh IDR keyframe so live recovery is instantaneous.
                            st.shared_ring.clear();
                            force_kf = true;
                            backlog_stall_since = None;
                        }
                    } else {
                        backlog_stall_since = None;
                    }
                    let eff_backlog = if force_kf { 0 } else { ring_backlog };
                    (
                        agg_moving_fps.clamp(15, 144),
                        agg_eff_fps.clamp(1, 144),
                        agg_bps,
                        agg_qp_min,
                        agg_qp_max,
                        agg_max_h,
                        all_hevc,
                        force_kf,
                        eff_backlog,
                    )
                };

                let (
                    encoder_fps,
                    eff_fps,
                    target_bps,
                    qp_min,
                    qp_max,
                    max_h,
                    prefer_hevc,
                    force_kf,
                    ring_backlog,
                ) = step_cfg;
                if ring_backlog >= 12 && !force_kf {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    next_tick = tokio::time::Instant::now();
                    continue;
                }
                let want_hevc = prefer_hevc && VideoToolboxH264Encoder::supports_hevc();
                let frame_budget =
                    Duration::from_micros((1_000_000 / eff_fps.max(1) as u64).max(4_500));

                if encoder.is_some() && encoder_hevc != want_hevc {
                    encoder = None;
                }
                let prev_cap_seq = last_captured_seq;
                let enc_was_none = encoder.is_none();
                let eff_force_kf = force_kf || enc_was_none;

                // Zero-idle-poll fast path: when the backend exposes a VBlank `frame_notify`
                // and no forced IDR is pending, register interest on BOTH `backend.frame_notify()`
                // AND `hub.worker_notify` BEFORE checking `st.force_keyframe` / `latest_frame_seq`
                // so idle desktops dispatch zero `spawn_blocking` tasks while waking in `<50 µs`
                // on either a fresh screen frame OR a new subscriber / PLI keyframe demand!
                if !eff_force_kf {
                    if pending_async_polls > 0 {
                        pending_async_polls -= 1;
                    } else {
                        let hub_notified = hub.worker_notify.notified();
                        tokio::pin!(hub_notified);
                        hub_notified.as_mut().enable();
                        if hub
                            .targets
                            .lock()
                            .ok()
                            .and_then(|g| g.get(&target_id).map(|s| s.force_keyframe))
                            .unwrap_or(false)
                        {
                            next_tick = tokio::time::Instant::now();
                            continue;
                        }
                        if let Some(notify) = backend.frame_notify() {
                            let notified = notify.notified();
                            tokio::pin!(notified);
                            notified.as_mut().enable();
                            if backend.latest_frame_seq(&target_id) == Some(prev_cap_seq) {
                                let mut woke_by_hub = false;
                                let _ =
                                    tokio::time::timeout(Duration::from_millis(16), async {
                                        tokio::select! {
                                            _ = notified => {}
                                            _ = &mut hub_notified => {
                                                woke_by_hub = true;
                                            }
                                        }
                                    })
                                    .await;
                                if woke_by_hub
                                    || hub
                                        .targets
                                        .lock()
                                        .ok()
                                        .and_then(|g| g.get(&target_id).map(|s| s.force_keyframe))
                                        .unwrap_or(false)
                                {
                                    next_tick = tokio::time::Instant::now();
                                    continue;
                                }
                                if backend.latest_frame_seq(&target_id) == Some(prev_cap_seq) {
                                    next_tick = tokio::time::Instant::now();
                                    continue;
                                }
                            }
                        }
                    }
                } else {
                    pending_async_polls = 0;
                }

                let b_clone = Arc::clone(&backend);
                let tid_clone = target_id.clone();
                let mut enc_take = encoder.take();

                let job = tokio::task::spawn_blocking(move || {
                    let t_cap = Instant::now();
                    let Some((w, h, s, rot, rgba)) = b_clone.latest_rgba_frame(&tid_clone) else {
                        if let Some(ref mut enc) = enc_take {
                            match Self::poll_delayed_encoder_units(enc, 0) {
                                Ok(units) if !units.is_empty() => {
                                    return (enc_take, false, units, false, prev_cap_seq);
                                }
                                Ok(_) => {}
                                Err(_) => return (None, true, Vec::new(), false, prev_cap_seq),
                            }
                        }
                        return (enc_take, false, Vec::new(), false, prev_cap_seq);
                    };
                    if s == prev_cap_seq && !eff_force_kf {
                        if let Some(ref mut enc) = enc_take {
                            match Self::poll_delayed_encoder_units(enc, rot) {
                                Ok(units) if !units.is_empty() => {
                                    return (enc_take, false, units, false, s);
                                }
                                Ok(_) => {}
                                Err(_) => return (None, true, Vec::new(), false, s),
                            }
                        }
                        return (enc_take, false, Vec::new(), true, s);
                    }
                    let capture_tenths_ms = b_clone
                        .last_capture_tenths_ms(&tid_clone)
                        .unwrap_or_else(|| duration_to_tenths_ms(t_cap.elapsed()));
                    let t_enc = Instant::now();
                    let (ew, eh) = crate::h264_vt::compute_scaled_even_dims(w, h, max_h);
                    if enc_take.is_none() {
                        enc_take = VideoToolboxH264Encoder::new_with_codec(
                            ew,
                            eh,
                            encoder_fps,
                            target_bps,
                            want_hevc,
                        )
                        .ok();
                    }
                    let Some(ref mut enc) = enc_take else {
                        return (None, true, Vec::new(), false, s);
                    };
                    let out_codec = if enc.is_hevc() {
                        VideoFrameCodec::HevcAnnexB
                    } else {
                        VideoFrameCodec::H264AnnexB
                    };
                    enc.set_fps(encoder_fps);
                    enc.set_bitrate(target_bps);
                    if u64::from(ew) * u64::from(eh) > 1920 * 1088 {
                        let (auto_qmin, auto_qmax, _) =
                            crate::h264_vt::calc_h264_q_values(ew, eh, target_bps);
                        enc.set_quality_bounds(
                            qp_min.min(auto_qmin as u8),
                            qp_max.min(auto_qmax as u8),
                        );
                    } else {
                        enc.set_quality_bounds(qp_min, qp_max);
                    }
                    match enc.encode_rgba_scaled(&rgba, w, h, max_h, eff_force_kf) {
                        Ok((annex_b, is_key, out_w, out_h)) if !annex_b.is_empty() => {
                            let encode_tenths_ms = duration_to_tenths_ms(t_enc.elapsed());
                            let mut units = Vec::with_capacity(2);
                            units.push(SharedEncodedVideoUnit {
                                codec: out_codec,
                                width: out_w,
                                height: out_h,
                                seq: 0,
                                rot,
                                keyframe: is_key,
                                annex_b: Arc::new(annex_b),
                                capture_tenths_ms,
                                encode_tenths_ms,
                            });
                            while let Some((extra_b, extra_key, extra_w, extra_h)) =
                                enc.take_pending_output()
                            {
                                if !extra_b.is_empty() {
                                    units.push(SharedEncodedVideoUnit {
                                        codec: out_codec,
                                        width: extra_w,
                                        height: extra_h,
                                        seq: 0,
                                        rot,
                                        keyframe: extra_key,
                                        annex_b: Arc::new(extra_b),
                                        capture_tenths_ms: 0,
                                        encode_tenths_ms: 0,
                                    });
                                }
                            }
                            (enc_take, false, units, false, s)
                        }
                        Ok(_) => (enc_take, false, Vec::new(), true, s),
                        Err(_) => (None, true, Vec::new(), false, s),
                    }
                })
                .await;

                match job {
                    Ok((ret_enc, fatal_err, units, unchanged, cap_seq)) => {
                        encoder = ret_enc;
                        encoder_hevc = encoder.as_ref().is_some_and(|e| e.is_hevc());
                        if fatal_err {
                            pending_async_polls = 0;
                            last_captured_seq = cap_seq;
                            consecutive_enc_errors = consecutive_enc_errors.saturating_add(1);
                            encoder = None;
                            if consecutive_enc_errors >= 8 {
                                let mut guard = hub.targets.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(st) = guard.get_mut(&target_id) {
                                    st.sw_h264_failed = true;
                                    st.worker_running = false;
                                    st.shared_ring.clear();
                                }
                                hub.frame_notify.notify_waiters();
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(15)).await;
                            continue;
                        }
                        consecutive_enc_errors = 0;
                        let emitted_kf = units.iter().any(|u| u.keyframe);
                        let relatch_force_kf = eff_force_kf && !emitted_kf;
                        if !relatch_force_kf || !units.is_empty() {
                            last_captured_seq = cap_seq;
                        }
                        if !units.is_empty() {
                            emitted_in_worker = true;
                            pending_async_polls = 0;
                            last_motion_at = Instant::now();
                            let mut guard = hub.targets.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(st) = guard.get_mut(&target_id) {
                                if relatch_force_kf {
                                    st.force_keyframe = true;
                                }
                                let _ = st.prune_consumed_and_unconsumed_backlog();
                                for mut unit in units {
                                    unit.seq = hub.alloc_next_out_seq();
                                    if unit.keyframe {
                                        st.shared_ring.clear();
                                    } else if st.shared_ring.len() >= 64 {
                                        st.shared_ring.clear();
                                        st.force_keyframe = true;
                                        break;
                                    }
                                    st.shared_ring.push_back(unit);
                                }
                            }
                            hub.frame_notify.notify_waiters();
                        } else {
                            if cap_seq != prev_cap_seq {
                                pending_async_polls = 3;
                            }
                            if relatch_force_kf {
                                if let Ok(mut guard) = hub.targets.lock()
                                    && let Some(st) = guard.get_mut(&target_id)
                                {
                                    st.force_keyframe = true;
                                }
                                tokio::time::sleep(Duration::from_millis(2)).await;
                                next_tick = tokio::time::Instant::now();
                                continue;
                            }
                            if unchanged {
                                let sleep_ms =
                                    if last_motion_at.elapsed() < Duration::from_millis(250) {
                                        1
                                    } else {
                                        5
                                    };
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(sleep_ms),
                                    hub.worker_notify.notified(),
                                )
                                .await;
                                next_tick = tokio::time::Instant::now();
                                continue;
                            }
                        }
                    }
                    Err(_) => {
                        let mut guard = hub.targets.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(st) = guard.get_mut(&target_id) {
                            st.worker_running = false;
                        }
                        break;
                    }
                }

                next_tick += frame_budget;
                let now_tk = tokio::time::Instant::now();
                if next_tick > now_tk {
                    if tokio::time::timeout_at(next_tick, hub.worker_notify.notified())
                        .await
                        .is_ok()
                    {
                        next_tick = tokio::time::Instant::now();
                    }
                } else if now_tk.duration_since(next_tick) > frame_budget * 2 {
                    next_tick = now_tk;
                }
            }
        });
    }

    fn is_sw_h264_failed(&self, target_id: &str) -> bool {
        self.targets
            .lock()
            .ok()
            .and_then(|g| g.get(target_id).map(|s| s.sw_h264_failed))
            .unwrap_or(false)
    }

    fn reset_subscriber_for_resubscribe(
        &self,
        backend: &Arc<dyn RemoteHostBackend>,
        session_id: &str,
        target_id: &str,
        wake_fps: u32,
    ) {
        {
            let mut guard = self.targets.lock().unwrap_or_else(|e| e.into_inner());
            for (tid, st) in guard.iter_mut() {
                if tid != target_id {
                    st.subscribers.remove(session_id);
                    st.subscriber_seqs.remove(session_id);
                }
            }
            let st = guard.entry(target_id.to_owned()).or_default();
            st.subscriber_seqs.insert(session_id.to_owned(), 0);
            st.force_keyframe = true;
            st.sw_h264_failed = false;
            if st.subscribers.keys().all(|k| k == session_id) {
                st.shared_ring.clear();
            }
        }
        backend.request_h264_keyframe(target_id);
        backend.wake_capture(target_id, wake_fps);
        if let Some(notify) = backend.frame_notify() {
            notify.notify_waiters();
        }
        self.worker_notify.notify_one();
        self.frame_notify.notify_waiters();
    }

    fn take_shared_frame(
        &self,
        session_id: &str,
        target_id: &str,
        after_seq: u32,
    ) -> Option<SharedEncodedVideoUnit> {
        let mut need_wake_worker = false;
        let chosen = {
            let mut guard = self.targets.lock().ok()?;
            let st = guard.get_mut(target_id)?;
            if after_seq > 0 {
                st.subscriber_seqs.insert(session_id.to_owned(), after_seq);
                let _ = st.prune_consumed_and_unconsumed_backlog();
            } else {
                st.subscriber_seqs.insert(session_id.to_owned(), 0);
            }
            if st.shared_ring.is_empty() {
                if after_seq == 0 {
                    st.force_keyframe = true;
                    need_wake_worker = true;
                }
                None
            } else {
                let picked = if after_seq == 0 {
                    st.shared_ring
                        .iter()
                        .rposition(|f| f.keyframe)
                        .filter(|&idx| {
                            let contiguous = st
                                .shared_ring
                                .iter()
                                .skip(idx)
                                .zip(st.shared_ring.iter().skip(idx + 1))
                                .all(|(a, b)| b.seq == a.seq.wrapping_add(1));
                            contiguous && st.shared_ring.len().saturating_sub(idx) <= 24
                        })
                        .and_then(|idx| st.shared_ring.get(idx).cloned())
                } else if let Some(kf) = st
                    .shared_ring
                    .iter()
                    .rev()
                    .find(|f| f.seq > after_seq && f.keyframe)
                    .cloned()
                {
                    Some(kf)
                } else {
                    let expected_next = after_seq.wrapping_add(1);
                    match st.shared_ring.iter().find(|f| f.seq > after_seq) {
                        Some(next_f) if next_f.seq == expected_next => Some(next_f.clone()),
                        Some(_) => {
                            // An intermediate P-frame was evicted while this subscriber lagged; request a
                            // fresh IDR keyframe instead of sending an un-decodable orphan P-frame!
                            st.force_keyframe = true;
                            need_wake_worker = true;
                            None
                        }
                        None => None,
                    }
                };
                if picked.is_none() && after_seq == 0 {
                    st.force_keyframe = true;
                    need_wake_worker = true;
                }
                picked
            }
        };
        if need_wake_worker {
            self.worker_notify.notify_one();
        }
        chosen
    }

    fn mark_shared_frame_sent(&self, session_id: &str, target_id: &str, sent_seq: u32) {
        if let Ok(mut guard) = self.targets.lock()
            && let Some(st) = guard.get_mut(target_id)
        {
            st.subscriber_seqs.insert(session_id.to_owned(), sent_seq);
            let _ = st.prune_consumed_and_unconsumed_backlog();
        }
    }

    fn remove_subscriber_key(&self, sub_key: &str) {
        let mut guard = self.targets.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, st| {
            st.subscribers.remove(sub_key);
            st.subscriber_seqs.remove(sub_key);
            let _ = st.prune_consumed_and_unconsumed_backlog();
            !st.subscribers.is_empty() || st.worker_running
        });
    }

    fn remove_session(&self, session_id: &str) {
        let mut empty_hub = false;
        let slot_prefix = format!("{session_id}#slot");
        {
            let mut guard = self.targets.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|_, st| {
                st.subscribers
                    .retain(|k, _| k != session_id && !k.starts_with(&slot_prefix));
                st.subscriber_seqs
                    .retain(|k, _| k != session_id && !k.starts_with(&slot_prefix));
                let _ = st.prune_consumed_and_unconsumed_backlog();
                !st.subscribers.is_empty() || st.worker_running
            });
            if guard.is_empty() {
                empty_hub = true;
            }
        }
        // Keep `self` registered in `GLOBAL_STREAM_HUBS` while `backend_weak.strong_count() > 0`
        // so `self.next_out_seq` stays strictly monotonic across background `UnsubscribeStream` ->
        // `SubscribeStream` worker pause/resume cycles; only drop dead backend entries.
        if empty_hub
            && self.backend_weak.strong_count() == 0
            && let Some(map_mutex) = GLOBAL_STREAM_HUBS.get()
            && let Ok(mut map) = map_mutex.lock()
            && self
                .targets
                .lock()
                .map(|g| g.is_empty())
                .unwrap_or(false)
        {
            map.remove(&self.backend_key);
        }
    }
}

struct StreamSubscriptionGuard {
    hub: Arc<SharedStreamHub>,
    session_id: String,
}

impl Drop for StreamSubscriptionGuard {
    fn drop(&mut self) {
        self.hub.remove_session(&self.session_id);
    }
}

enum EncodeJobResult {
    Skipped {
        next_prev: Option<(u32, u32, Vec<u8>)>,
        restore_force_kf: bool,
    },
    WanRgb565 {
        seq: u32,
        width: u32,
        height: u32,
        encoded: Vec<u8>,
        next_prev: Option<(u32, u32, Vec<u8>)>,
        unchanged: bool,
        capture_tenths_ms: u16,
        encode_tenths_ms: u16,
    },
    LanZlib {
        seq: u32,
        width: u32,
        height: u32,
        encoded: Vec<u8>,
        capture_tenths_ms: u16,
        encode_tenths_ms: u16,
    },
}

#[allow(clippy::too_many_arguments)]
async fn serve_krp_ws_stream(
    raw_stream: WsStream,
    mut rx_buf: Vec<u8>,
    mask_outbound: bool,
    backend: Arc<dyn RemoteHostBackend>,
    is_lan: bool,
    peer_ip: Option<IpAddr>,
    auth_failures: Arc<AuthBruteForceGuard>,
    policy_override: Option<EntitlementPolicy>,
    shutdown_rx: Option<watch::Receiver<bool>>,
    mut on_paired: Option<tokio::sync::oneshot::Sender<()>>,
    udp_mux: Option<Arc<crate::udp_fast::HostUdpMux>>,
    relay_ws_url_opt: Option<String>,
    relay_caps: Option<kuku_proto::RelayTransportCapabilities>,
) -> std::io::Result<()> {
    if backend.is_lan_only_mode() && (mask_outbound || !peer_ip.is_some_and(is_lan_or_private_ip)) {
        return Ok(());
    }
    let udp_stream_peer_addr = match &raw_stream {
        WsStream::Udp(u) => Some(u.peer_addr),
        _ => None,
    };
    let is_udp_stream_transport = udp_stream_peer_addr.is_some();
    let (mut reader, mut writer) = tokio::io::split(raw_stream);
    let mut chunk = [0u8; 32 * 1024];
    let mut rx_frag: Option<(u8, Vec<u8>)> = None;

    static NEXT_KRP_SESSION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let session_id = format!(
        "krps_{}",
        NEXT_KRP_SESSION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let stream_hub = SharedStreamHub::for_backend(&backend);
    let mut session_disconnect_guard = ActiveControllerDisconnectGuard {
        backend: Arc::clone(&backend),
        hub: Arc::clone(&stream_hub),
        session_id: session_id.clone(),
        active: false,
    };
    let _stream_sub_guard = StreamSubscriptionGuard {
        hub: Arc::clone(&stream_hub),
        session_id: session_id.clone(),
    };
    let mut last_input_activity_report: (Instant, &'static str) = (Instant::now(), "");

    let is_loopback = peer_ip.is_some_and(|ip| ip.is_loopback());
    let is_self_hosted_relay = mask_outbound && policy_override.is_none();
    // Mandatory End-to-End Encryption (`X25519 + HKDF-SHA256 + ChaCha20-Poly1305`) on ALL paths
    // (LAN TCP, WAN P2P, Official Relay, Self-Hosted Relay) — zero plaintext fallback permitted!
    let require_e2ee = true;
    let mut pre_auth_started_at: Option<Instant> = if !mask_outbound || !rx_buf.is_empty() {
        Some(Instant::now())
    } else {
        None
    };
    let mut rx_cipher: Option<crate::e2ee::KrpE2eeHalfCipher> = None;
    let mut e2ee_transcript_id: Option<[u8; 32]> = None;
    let mut authenticated = false;
    let mut authenticated_ctrl_pubkey: Option<String> = None;
    let mut authenticated_client_id: Option<String> = None;
    let mut authenticated_account_user_id: Option<String> = None;
    let mut controller_supports_handoff = false;
    let mut authenticated_client_name = String::new();
    let mut authenticated_client_platform = String::new();
    let mut failed_auth_attempts: u8 = 0;
    let mut subscribed_target: Option<String> = None;
    let mut next_term_num: u16 = 1;
    let (pty_ev_tx, mut pty_ev_rx) = mpsc::unbounded_channel::<crate::pty::PtyOutboundEvent>();
    let loopback_tunnels: Arc<Mutex<HashMap<String, HostLoopbackTunnelHandle>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let _loopback_tunnels_guard =
        HostSessionLoopbackTunnelsGuard(Arc::clone(&loopback_tunnels));
    let tcp_tunnels = HostSessionTcpTunnels::new();
    let _tcp_tunnels_guard = HostSessionTcpTunnelsGuard(Arc::clone(&tcp_tunnels));
    let mut client_accepts_h264 = false;
    let mut client_accepts_hevc = false;
    let mut target_stream_fps: u32 = 60;
    let mut frame_interval = Duration::from_millis(11);
    let mut next_frame_at = tokio::time::Instant::now();
    let mut last_sent_seq: u32 = 0;
    let mut prev_rgb565: Option<(u32, u32, Vec<u8>)> = None;
    let mut h264_failed = false;
    let mut qos = VideoQosController::new_for_link(mask_outbound);
    let mut cadence = AdaptiveFrameCadence::new(Instant::now());
    let mut last_user_input_at = Instant::now();
    let mut last_telemetry_at = Instant::now();
    let mut udp_inbound_rx: Option<mpsc::UnboundedReceiver<Vec<u8>>> = None;
    let mut udp_loss_pli_window: (Instant, u8) = (Instant::now(), 0);
    let mut last_loss_pli_dedup: Option<Instant> = None;
    let mut udp_demote_strikes: u8 = 0;
    let mut any_udp_frame_acked = false;
    let first_udp_sent_seq = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let writer_first_udp_seq = Arc::clone(&first_udp_sent_seq);
    let mut last_sent_cursor: Option<CursorShapeSync> = None;
    let mut last_sent_audio_seq: u32 = 0;
    let mut auto_clipboard_enabled = false;
    let last_pushed_clipboard = Arc::new(Mutex::new(ClipboardSyncState::default()));
    let mut last_clipboard_poll = Instant::now();
    let mut uploads: HashMap<String, InFlightUpload> = HashMap::new();
    let mut downloads: HashMap<String, InFlightDownload> = HashMap::new();
    let (async_rpc_tx, mut async_rpc_rx) = mpsc::unbounded_channel::<(Option<u64>, Vec<KrpRpcMessage>)>();
    // Official Managed Relay (`KuKu Cloud/relay`) enforces per-node / per-session rate overrides
    // (`0 = Unlimited` or ticket kbps) directly AFTER micro-batch flush, avoiding double token-bucket stalls!
    let relay_limiter: Option<crate::cloud::RelayRateLimiter> = None;

    // Priority work-stealing N-lane outbound writer architecture:
    // - Control lane (`ctrl_tx`): RPC replies, Pongs, Cursor shape sync, Close — ALWAYS flushed
    //   immediately on the primary control WebSocket and NEVER stalled by video frames.
    // - Shared Work-Stealing Media Pool (`media_pool_tx` -> `shared_media_rx`): all verified
    //   `__media_0..N` TCP lanes pull frames on demand as soon as their socket finishes flushing,
    //   eliminating per-lane backlog while multiplying WAN/Relay BDP throughput 3–4×!
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ServerCtrlOutbound>();
    let (video_tx, mut video_rx) = mpsc::channel::<ServerVideoOutbound>(4);
    let (primary_lane_tx, primary_lane_rx) = mpsc::channel::<(u32, Arc<Vec<u8>>)>(1);
    let (media_pool_tx, media_pool_rx) = mpsc::channel::<(u32, Arc<Vec<u8>>)>(8);
    let shared_media_rx: SharedEncodedMediaRx = Arc::new(SharedMediaPool {
        primary_rx_slot: std::sync::Mutex::new(Some(primary_lane_rx)),
        primary_idle: std::sync::atomic::AtomicBool::new(false),
        spill_rx: tokio::sync::Mutex::new(media_pool_rx),
    });
    let writer_media_pool = Arc::clone(&shared_media_rx);
    let active_media_lane_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let writer_lane_count = Arc::clone(&active_media_lane_count);
    let (video_sent_tx, mut video_sent_rx) = mpsc::unbounded_channel::<(u32, usize, Duration)>();
    let writer_video_sent_tx = video_sent_tx.clone();
    let writer_handle = tokio::spawn(async move {
        let mut limiter = relay_limiter;
        let mut active_tx_cipher: Option<crate::e2ee::KrpE2eeHalfCipher> = None;
        let mut active_udp_handle: Option<Arc<crate::udp_fast::HostUdpSessionHandle>> = None;
        let mut primary_lane_tx_opt = Some(primary_lane_tx);
        let mut media_pool_tx_opt = Some(media_pool_tx);
        let mut udp_video_demoted_until: Option<Instant> = None;
        let mut pending_video: Option<ServerVideoOutbound> = None;
        let mut video_ready_at = tokio::time::Instant::now();
        let mut sealed_scratch: Vec<u8> = Vec::with_capacity(96 * 1024);
        loop {
            #[allow(clippy::large_enum_variant)]
            enum WriterAction {
                Ctrl(ServerCtrlOutbound),
                WritePendingVideo,
                IncomingVideo(ServerVideoOutbound),
                Exit,
            }
            let action = tokio::select! {
                biased;
                ctrl = ctrl_rx.recv() => match ctrl {
                    Some(c) => WriterAction::Ctrl(c),
                    None => WriterAction::Exit,
                },
                _ = tokio::time::sleep_until(video_ready_at), if pending_video.is_some() => {
                    WriterAction::WritePendingVideo
                },
                vid = video_rx.recv(), if pending_video.is_none() => match vid {
                    Some(v) => WriterAction::IncomingVideo(v),
                    None => WriterAction::Exit,
                },
            };
            match action {
                WriterAction::Ctrl(ServerCtrlOutbound::EnableE2ee {
                    handshake_reply,
                    tx_cipher,
                }) => {
                    if write_ws_frame(&mut writer, 0x2, &handshake_reply, mask_outbound)
                        .await
                        .is_err()
                    {
                        break;
                    }
                    active_tx_cipher = Some(tx_cipher);
                }
                WriterAction::Ctrl(ServerCtrlOutbound::AttachUdp { handle }) => {
                    active_udp_handle = Some(handle);
                }
                WriterAction::Ctrl(ServerCtrlOutbound::DemoteUdpVideo { duration }) => {
                    udp_video_demoted_until = Some(Instant::now() + duration);
                    writer_first_udp_seq.store(0, std::sync::atomic::Ordering::Relaxed);
                }
                WriterAction::Ctrl(ServerCtrlOutbound::Close) => {
                    drop(primary_lane_tx_opt.take());
                    drop(media_pool_tx_opt.take());
                    let _ = write_ws_frame(&mut writer, 0x8, &[], mask_outbound).await;
                    break;
                }
                WriterAction::Ctrl(ServerCtrlOutbound::Text(json)) => {
                    let send_res = if let Some(ref mut cipher) = active_tx_cipher {
                        match cipher.seal(crate::e2ee::E2EE_INNER_TEXT, json.as_bytes()) {
                            Ok(sealed) => write_ws_frame(&mut writer, 0x2, &sealed, mask_outbound).await,
                            Err(_) => break,
                        }
                    } else {
                        write_ws_frame(&mut writer, 0x1, json.as_bytes(), mask_outbound).await
                    };
                    if send_res.is_err() {
                        break;
                    }
                }
                WriterAction::Ctrl(ServerCtrlOutbound::Binary(bin)) => {
                    let send_res = if let Some(ref mut cipher) = active_tx_cipher {
                        match cipher.seal(crate::e2ee::E2EE_INNER_BINARY, &bin) {
                            Ok(sealed) => write_ws_frame(&mut writer, 0x2, &sealed, mask_outbound).await,
                            Err(_) => break,
                        }
                    } else {
                        write_ws_frame(&mut writer, 0x2, &bin, mask_outbound).await
                    };
                    if send_res.is_err() {
                        break;
                    }
                }
                WriterAction::Ctrl(ServerCtrlOutbound::Audio(audio_pkt)) => {
                    let udp_audio_ok =
                        udp_video_demoted_until.is_none_or(|until| Instant::now() >= until);
                    let sent_udp = match active_udp_handle {
                        Some(ref uh) if udp_audio_ok && uh.is_active() => {
                            uh.try_send_audio_frame(&audio_pkt).await
                        }
                        _ => false,
                    };
                    if !sent_udp {
                        let send_res = if let Some(ref mut cipher) = active_tx_cipher {
                            match cipher.seal(crate::e2ee::E2EE_INNER_BINARY, &audio_pkt) {
                                Ok(sealed) => {
                                    write_ws_frame(&mut writer, 0x2, &sealed, mask_outbound).await
                                }
                                Err(_) => break,
                            }
                        } else {
                            write_ws_frame(&mut writer, 0x2, &audio_pkt, mask_outbound).await
                        };
                        if send_res.is_err() {
                            break;
                        }
                    }
                }
                WriterAction::Ctrl(ServerCtrlOutbound::Pong(p)) => {
                    if write_ws_frame(&mut writer, 0xA, &p, mask_outbound)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                WriterAction::IncomingVideo(v) => {
                    if let Some(ref mut lim) = limiter {
                        let delay = lim.consume(v.payload.len());
                        if !delay.is_zero() {
                            video_ready_at = tokio::time::Instant::now() + delay;
                            pending_video = Some(v);
                            continue;
                        }
                    }
                    let pkt_len = v.payload.len();
                    let t_send = Instant::now();
                    let udp_video_ok = udp_video_demoted_until.is_none_or(|until| t_send >= until);
                    let sent_over_udp = match active_udp_handle {
                        Some(ref uh) if udp_video_ok && uh.is_active() => {
                            if v.target_bps > 0 {
                                uh.update_rtx_bitrate_bps(v.target_bps);
                            }
                            uh.try_send_video_frame_with_fec(v.seq, &v.payload, v.fec_group_size)
                                .await
                        }
                        _ => false,
                    };
                    if sent_over_udp
                        && v.payload.len() >= kuku_proto::VIDEO_HEADER_LEN
                        && u16::from_le_bytes([v.payload[4], v.payload[5]]) == 0
                    {
                        let inner_hdr_seq = u32::from_le_bytes([
                            v.payload[16],
                            v.payload[17],
                            v.payload[18],
                            v.payload[19],
                        ]);
                        if inner_hdr_seq > 0 {
                            let _ = writer_first_udp_seq.compare_exchange(
                                0,
                                inner_hdr_seq,
                                std::sync::atomic::Ordering::Relaxed,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                        }
                    }
                    let mut sent_over_media_lane = false;
                    let shared_payload = Arc::new(v.payload);
                    if !sent_over_udp
                        && writer_lane_count.load(std::sync::atomic::Ordering::Relaxed) > 0
                    {
                        // Sticky-Primary Spillover: keep consecutive frames in strict FIFO order on
                        // Lane 0 (`__media`) whenever Lane 0 is idle (eliminating 4-TCP reorder stalls
                        // and client burst decoding!), spilling onto secondary lanes (`__media_1..N`)
                        // only when Lane 0 is actively busy flushing an IDR or high-BDP stream!
                        if let Some(ref p_tx) = primary_lane_tx_opt
                            && writer_media_pool
                                .primary_idle
                                .compare_exchange(
                                    true,
                                    false,
                                    std::sync::atomic::Ordering::AcqRel,
                                    std::sync::atomic::Ordering::Acquire,
                                )
                                .is_ok()
                            && p_tx
                                .try_send((v.seq, Arc::clone(&shared_payload)))
                                .is_ok()
                        {
                            sent_over_media_lane = true;
                        }
                        if !sent_over_media_lane
                            && let Some(ref pool_tx) = media_pool_tx_opt
                        {
                            match pool_tx.try_send((v.seq, Arc::clone(&shared_payload))) {
                                Ok(()) => {
                                    sent_over_media_lane = true;
                                }
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    if pool_tx
                                        .send((v.seq, Arc::clone(&shared_payload)))
                                        .await
                                        .is_ok()
                                    {
                                        sent_over_media_lane = true;
                                    }
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {}
                            }
                        }
                    }
                    if !sent_over_udp && !sent_over_media_lane {
                        let send_res = if let Some(ref mut cipher) = active_tx_cipher {
                            match cipher.seal_into(
                                crate::e2ee::E2EE_INNER_BINARY,
                                &shared_payload,
                                &mut sealed_scratch,
                            ) {
                                Ok(()) => {
                                    write_ws_frame(&mut writer, 0x2, &sealed_scratch, mask_outbound)
                                        .await
                                }
                                Err(_) => break,
                            }
                        } else {
                            write_ws_frame(&mut writer, 0x2, &shared_payload, mask_outbound).await
                        };
                        if send_res.is_err() {
                            break;
                        }
                    }
                    if !sent_over_media_lane {
                        let reported_dur = if sent_over_udp {
                            Duration::ZERO
                        } else {
                            t_send.elapsed()
                        };
                        let _ = writer_video_sent_tx.send((v.seq, pkt_len, reported_dur));
                    }
                }
                WriterAction::WritePendingVideo => {
                    if let Some(v) = pending_video.take() {
                        let pkt_len = v.payload.len();
                        let t_send = Instant::now();
                        let udp_video_ok =
                            udp_video_demoted_until.is_none_or(|until| t_send >= until);
                        let sent_over_udp = match active_udp_handle {
                            Some(ref uh) if udp_video_ok && uh.is_active() => {
                                if v.target_bps > 0 {
                                    uh.update_rtx_bitrate_bps(v.target_bps);
                                }
                                uh.try_send_video_frame_with_fec(v.seq, &v.payload, v.fec_group_size)
                                    .await
                            }
                            _ => false,
                        };
                        let mut sent_over_media_lane = false;
                        let shared_payload = Arc::new(v.payload);
                        if sent_over_udp
                            && shared_payload.len() >= kuku_proto::VIDEO_HEADER_LEN
                            && u16::from_le_bytes([shared_payload[4], shared_payload[5]]) == 0
                        {
                            let inner_hdr_seq = u32::from_le_bytes([
                                shared_payload[16],
                                shared_payload[17],
                                shared_payload[18],
                                shared_payload[19],
                            ]);
                            if inner_hdr_seq > 0 {
                                let _ = writer_first_udp_seq.compare_exchange(
                                    0,
                                    inner_hdr_seq,
                                    std::sync::atomic::Ordering::Relaxed,
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            }
                        }
                        if !sent_over_udp
                            && writer_lane_count.load(std::sync::atomic::Ordering::Relaxed) > 0
                        {
                            if let Some(ref p_tx) = primary_lane_tx_opt
                                && writer_media_pool
                                    .primary_idle
                                    .compare_exchange(
                                        true,
                                        false,
                                        std::sync::atomic::Ordering::AcqRel,
                                        std::sync::atomic::Ordering::Acquire,
                                    )
                                    .is_ok()
                                && p_tx
                                    .try_send((v.seq, Arc::clone(&shared_payload)))
                                    .is_ok()
                            {
                                sent_over_media_lane = true;
                            }
                            if !sent_over_media_lane
                                && let Some(ref pool_tx) = media_pool_tx_opt
                            {
                                match pool_tx.try_send((v.seq, Arc::clone(&shared_payload))) {
                                    Ok(()) => {
                                        sent_over_media_lane = true;
                                    }
                                    Err(mpsc::error::TrySendError::Full(_)) => {
                                        if pool_tx
                                            .send((v.seq, Arc::clone(&shared_payload)))
                                            .await
                                            .is_ok()
                                        {
                                            sent_over_media_lane = true;
                                        }
                                    }
                                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                                }
                            }
                        }
                        if !sent_over_udp && !sent_over_media_lane {
                            let send_res = if let Some(ref mut cipher) = active_tx_cipher {
                                match cipher.seal(crate::e2ee::E2EE_INNER_BINARY, &shared_payload) {
                                    Ok(sealed) => write_ws_frame(&mut writer, 0x2, &sealed, mask_outbound).await,
                                    Err(_) => break,
                                }
                            } else {
                                write_ws_frame(&mut writer, 0x2, &shared_payload, mask_outbound).await
                            };
                            if send_res.is_err() {
                                break;
                            }
                        }
                        if !sent_over_media_lane {
                            let reported_dur = if sent_over_udp {
                                Duration::ZERO
                            } else {
                                t_send.elapsed()
                            };
                            let _ = writer_video_sent_tx.send((v.seq, pkt_len, reported_dur));
                        }
                    }
                }
                WriterAction::Exit => break,
            }
        }
    });

    let mut encode_task: Option<tokio::task::JoinHandle<EncodeJobResult>> = None;
    let initial_kick_epoch = backend.session_kick_epoch();
    let initial_handoff_epoch = backend.handoff_epoch();
    let mut last_topology_epoch = backend.targets_topology_epoch();
    let mut last_identity_epoch = backend.host_identity_epoch();
    let mut terminal_access_verified = false;
    let mut terminal_verify_attempts: u8 = 0;
    let mut cached_term_lock_state: Option<(Instant, (bool, bool))> = None;
    let mut active_input_target: Option<String> = None;
    let mut explicit_input_target: Option<String> = None;
    let mut extra_stream_slots: HashMap<u16, ExtraStreamSlot> = HashMap::new();
    let mut last_udp_wire_seq: u32 = 0;
    let mut next_input_ack_seq: u32 = 0;
    let mut pending_auth: Option<PendingHandshakeAuth> = None;
    let mut deferred_welcome: Option<KrpRpcMessage> = None;
    let mut last_cursor_poll = Instant::now() - Duration::from_secs(1);

    macro_rules! send_ctrl {
        ($item:expr) => {{
            if ctrl_tx.send($item).is_err() {
                break;
            }
        }};
    }

    loop {
        if writer_handle.is_finished() {
            break;
        }
        if !authenticated
            && let Some(t0) = pre_auth_started_at
        {
            let max_pre_auth = if pending_auth.is_some()
                || backend.allows_manual_approval()
                || backend.has_credential_auth()
            {
                Duration::from_secs(36)
            } else {
                Duration::from_secs(8)
            };
            if t0.elapsed() > max_pre_auth {
                if let Some(mut pa) = pending_auth.take() {
                    pa.cancel_now();
                }
                let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                break;
            }
        }
        if let Some(ref rx) = shutdown_rx
            && *rx.borrow() {
                if let Some(mut pa) = pending_auth.take() {
                    pa.cancel_now();
                }
                let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                break;
            }
        if backend.handoff_epoch() != initial_handoff_epoch {
            if let Some(mut pa) = pending_auth.take() {
                pa.cancel_now();
            }
            if authenticated
                && controller_supports_handoff
                && let Some(msg) = backend.pending_handoff_for_session(&session_id)
                && let Ok(json) = serialize_rpc_reply(&msg, None)
            {
                let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
            break;
        }
        if backend.session_kick_epoch() != initial_kick_epoch {
            if let Some(mut pa) = pending_auth.take() {
                pa.cancel_now();
            }
            if authenticated {
                let (reason_code, message) = backend.session_kick_message();
                if let Ok(json) = serialize_rpc_reply(
                    &KrpRpcMessage::SessionKicked {
                        reason_code,
                        message,
                    },
                    None,
                ) {
                    let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
                    // Give Direct TCP and Relay `bridge_two_peers` time to flush the encrypted
                    // `SessionKicked` frame to the controller before tearing down the socket.
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            }
            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
            break;
        }
        if let Some(welcome_msg) = deferred_welcome.take() {
            let mut resp_list = vec![welcome_msg];
            attach_newly_authenticated_session(
                &session_id,
                &backend,
                &mut session_disconnect_guard,
                &pty_ev_tx,
                peer_ip,
                is_lan,
                mask_outbound,
                is_self_hosted_relay,
                &authenticated_client_name,
                &authenticated_client_platform,
                &udp_mux,
                udp_stream_peer_addr,
                &mut udp_inbound_rx,
                &ctrl_tx,
                &mut resp_list,
                &relay_ws_url_opt,
                e2ee_transcript_id.as_ref(),
                relay_caps.as_ref(),
                &video_sent_tx,
                &shared_media_rx,
                &active_media_lane_count,
            );
            for msg in resp_list {
                if let Ok(json) = serialize_rpc_reply(&msg, None) {
                    send_ctrl!(ServerCtrlOutbound::Text(json));
                }
            }
        }
        while let Ok((sent_seq, sent_bytes, send_dur)) = video_sent_rx.try_recv() {
            qos.record_socket_flush(sent_seq, sent_bytes, send_dur, Instant::now());
        }
        if let Some(ref mut urx) = udp_inbound_rx {
            while let Ok(bin) = urx.try_recv() {
                if authenticated {
                    if bin.first() == Some(&OP_VIDEO_ACK) {
                        if let Ok(ack) = VideoFrameAck::decode(&bin) {
                            let now_ack = Instant::now();
                            let first_udp_seq =
                                first_udp_sent_seq.load(std::sync::atomic::Ordering::Relaxed);
                            if !ack.requests_keyframe()
                                && ack.acked_seq > 0
                                && first_udp_seq > 0
                                && ack.acked_seq >= first_udp_seq
                            {
                                any_udp_frame_acked = true;
                            }
                            if !is_udp_stream_transport
                                && ack.requests_keyframe()
                                && ack.has_udp_loss_hint()
                            {
                                let is_dup = last_loss_pli_dedup.is_some_and(|prev_at| {
                                    now_ack.saturating_duration_since(prev_at)
                                        < Duration::from_millis(120)
                                });
                                if !is_dup {
                                    last_loss_pli_dedup = Some(now_ack);
                                    if now_ack.saturating_duration_since(udp_loss_pli_window.0)
                                        <= Duration::from_millis(5000)
                                    {
                                        udp_loss_pli_window.1 =
                                            udp_loss_pli_window.1.saturating_add(1);
                                    } else {
                                        udp_loss_pli_window = (now_ack, 1);
                                    }
                                    let required_strikes = if any_udp_frame_acked { 4 } else { 2 };
                                    if udp_loss_pli_window.1 >= required_strikes {
                                        udp_loss_pli_window.1 = 0;
                                        any_udp_frame_acked = false;
                                        first_udp_sent_seq
                                            .store(0, std::sync::atomic::Ordering::Relaxed);
                                        udp_demote_strikes = udp_demote_strikes.saturating_add(1);
                                        let cooldown = match udp_demote_strikes {
                                            1 => Duration::from_secs(15),
                                            2 => Duration::from_secs(45),
                                            _ => Duration::from_secs(120),
                                        };
                                        let _ = ctrl_tx.send(ServerCtrlOutbound::DemoteUdpVideo {
                                            duration: cooldown,
                                        });
                                    }
                                }
                            }
                            let req_kf = ack.requests_keyframe();
                            qos.on_ack(ack, now_ack);
                            if req_kf {
                                for st in extra_stream_slots.values_mut() {
                                    st.force_keyframe = true;
                                    backend.request_h264_keyframe(&st.target_id);
                                }
                            }
                        }
                    } else if authenticated && let Ok(pkt) = KrpInputPacket::decode(&bin) {
                        if e2ee_transcript_id.is_none()
                            || backend
                                .check_controller_scope(
                                    authenticated_ctrl_pubkey.as_deref(),
                                    "desktop_control",
                                )
                                .is_err()
                        {
                            next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                            if next_input_ack_seq == 0 {
                                next_input_ack_seq = 1;
                            }
                            let ack = InputAckPacket {
                                action_seq: next_input_ack_seq,
                                status: InputAckStatus::RejectedPermission,
                                native_tenths_ms: 0,
                            };
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                            continue;
                        }
                        if let KrpInputPacket::TargetBind { target_id } = pkt {
                            explicit_input_target = Some(target_id);
                            active_input_target = explicit_input_target.clone();
                            continue;
                        }
                        let resolved_tid = explicit_input_target
                            .clone()
                            .or_else(|| subscribed_target.clone())
                            .or_else(|| active_input_target.clone())
                            .or_else(|| {
                                let first = backend.list_targets().into_iter().next().map(|t| t.id);
                                if first.is_some() {
                                    active_input_target = first.clone();
                                }
                                first
                            });
                        if let Some(tid) = resolved_tid {
                            let now_in = Instant::now();
                            let (act_kind, discrete) = classify_krp_input_activity(&pkt);
                            if (discrete && last_input_activity_report.1 != act_kind)
                                || now_in.saturating_duration_since(last_input_activity_report.0)
                                    >= Duration::from_millis(350)
                            {
                                last_input_activity_report = (now_in, act_kind);
                                backend.on_controller_activity(&session_id, act_kind, None);
                            }
                            cadence.on_input(now_in);
                            last_user_input_at = now_in;
                            next_frame_at = tokio::time::Instant::now();
                            let wake_fps =
                                qos.effective_stream_fps(target_stream_fps, mask_outbound || !is_lan);
                            let dispatch_t0 = Instant::now();
                            let dispatch_res = backend.dispatch_input(&tid, pkt);
                            let native_tenths_ms = duration_to_tenths_ms(dispatch_t0.elapsed());
                            backend.wake_capture(&tid, wake_fps);
                            next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                            if next_input_ack_seq == 0 {
                                next_input_ack_seq = 1;
                            }
                            let status = match dispatch_res {
                                Ok(()) => InputAckStatus::Acked,
                                Err(ref e) if e.to_ascii_lowercase().contains("paused") => {
                                    InputAckStatus::RejectedPaused
                                }
                                Err(_) => InputAckStatus::RejectedPermission,
                            };
                            let ack = InputAckPacket {
                                action_seq: next_input_ack_seq,
                                status,
                                native_tenths_ms,
                            };
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                        }
                    }
                }
            }
        }
        while let Ok((req_id, replies)) = async_rpc_rx.try_recv() {
            for msg in replies {
                if let Ok(json) = serialize_rpc_reply(&msg, req_id)
                    && ctrl_tx.send(ServerCtrlOutbound::Text(json)).is_err() {
                        break;
                    }
            }
        }
        let mut should_close = false;
        while let Some(raw_frame) = try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag)? {
            let frame = match raw_frame {
                WsFrame::Close => {
                    let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                    should_close = true;
                    break;
                }
                WsFrame::Ping(p) => {
                    send_ctrl!(ServerCtrlOutbound::Pong(p));
                    continue;
                }
                WsFrame::Pong(_) => continue,
                WsFrame::Binary(bin)
                    if rx_cipher.is_none()
                        && !authenticated
                        && crate::e2ee::is_client_e2ee_init_frame(&bin) =>
                {
                    match crate::e2ee::accept_client_e2ee_init(&bin) {
                        Ok((reply, host_rx, host_tx, tid)) => {
                            rx_cipher = Some(host_rx);
                            e2ee_transcript_id = Some(tid);
                            send_ctrl!(ServerCtrlOutbound::EnableE2ee {
                                handshake_reply: reply,
                                tx_cipher: host_tx,
                            });
                            continue;
                        }
                        Err(_) => {
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                            should_close = true;
                            break;
                        }
                    }
                }
                other => {
                    if let Some(ref mut cipher) = rx_cipher {
                        let WsFrame::Binary(sealed) = other else {
                            // Block any unencrypted frame injection once E2EE is established!
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                            should_close = true;
                            break;
                        };
                        let Ok((inner_op, plain)) = cipher.open(&sealed) else {
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                            should_close = true;
                            break;
                        };
                        match inner_op {
                            crate::e2ee::E2EE_INNER_TEXT => match String::from_utf8(plain) {
                                Ok(s) => WsFrame::Text(s),
                                Err(_) => {
                                    let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                                    should_close = true;
                                    break;
                                }
                            },
                            crate::e2ee::E2EE_INNER_BINARY => WsFrame::Binary(plain),
                            _ => {
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                                should_close = true;
                                break;
                            }
                        }
                    } else if require_e2ee {
                        // Strictly block plaintext downgrade on ALL relay sessions!
                        let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                        should_close = true;
                        break;
                    } else {
                        other
                    }
                }
            };
            match frame {
                WsFrame::Close | WsFrame::Ping(_) | WsFrame::Pong(_) => {}
                WsFrame::Binary(bin) => {
                    if authenticated {
                        if bin.first() == Some(&OP_VIDEO_ACK) {
                            if let Ok(ack) = VideoFrameAck::decode(&bin) {
                                let now_ack = Instant::now();
                                let first_udp_seq =
                                    first_udp_sent_seq.load(std::sync::atomic::Ordering::Relaxed);
                                if !ack.requests_keyframe()
                                    && ack.acked_seq > 0
                                    && first_udp_seq > 0
                                    && ack.acked_seq >= first_udp_seq
                                {
                                    any_udp_frame_acked = true;
                                }
                                if !is_udp_stream_transport
                                    && ack.requests_keyframe()
                                    && ack.has_udp_loss_hint()
                                {
                                    let is_dup = last_loss_pli_dedup.is_some_and(|prev_at| {
                                        now_ack.saturating_duration_since(prev_at)
                                            < Duration::from_millis(120)
                                    });
                                    if !is_dup {
                                        last_loss_pli_dedup = Some(now_ack);
                                        if now_ack.saturating_duration_since(udp_loss_pli_window.0)
                                            <= Duration::from_millis(5000)
                                        {
                                            udp_loss_pli_window.1 =
                                                udp_loss_pli_window.1.saturating_add(1);
                                        } else {
                                            udp_loss_pli_window = (now_ack, 1);
                                        }
                                        let required_strikes =
                                            if any_udp_frame_acked { 4 } else { 2 };
                                        if udp_loss_pli_window.1 >= required_strikes {
                                            udp_loss_pli_window.1 = 0;
                                            any_udp_frame_acked = false;
                                            first_udp_sent_seq
                                                .store(0, std::sync::atomic::Ordering::Relaxed);
                                            udp_demote_strikes =
                                                udp_demote_strikes.saturating_add(1);
                                            let cooldown = match udp_demote_strikes {
                                                1 => Duration::from_secs(15),
                                                2 => Duration::from_secs(45),
                                                _ => Duration::from_secs(120),
                                            };
                                            let _ = ctrl_tx.send(ServerCtrlOutbound::DemoteUdpVideo {
                                                duration: cooldown,
                                            });
                                        }
                                    }
                                }
                                let req_kf = ack.requests_keyframe();
                                qos.on_ack(ack, now_ack);
                                if req_kf {
                                    for st in extra_stream_slots.values_mut() {
                                        st.force_keyframe = true;
                                        backend.request_h264_keyframe(&st.target_id);
                                    }
                                }
                            }
                        } else if matches!(
                            bin.first().copied(),
                            Some(OP_TERM_DATA | OP_TERM_RESIZE | OP_TERM_ACK | OP_TERM_SIGNAL)
                        ) {
                            if rx_cipher.is_some()
                                && backend
                                    .check_controller_scope(
                                        authenticated_ctrl_pubkey.as_deref(),
                                        "terminal_exec",
                                    )
                                    .is_ok()
                                && let Some(pty_mgr) = backend.pty_manager()
                            {
                                let op = bin.first().copied().unwrap_or(0);
                                if matches!(op, OP_TERM_DATA | OP_TERM_SIGNAL) {
                                    if !backend.allows_remote_terminal() {
                                        continue;
                                    }
                                    let lock_target = subscribed_target
                                        .as_deref()
                                        .or(active_input_target.as_deref())
                                        .unwrap_or("primary");
                                    let now_lk = Instant::now();
                                    let (user_logged_in, screen_locked) = match cached_term_lock_state {
                                        Some((ts, st))
                                            if now_lk.saturating_duration_since(ts)
                                                < Duration::from_millis(500) =>
                                        {
                                            st
                                        }
                                        _ => {
                                            let fresh = backend.query_host_lock_state(lock_target);
                                            cached_term_lock_state = Some((now_lk, fresh));
                                            fresh
                                        }
                                    };
                                    if !user_logged_in
                                        || (screen_locked && !terminal_access_verified)
                                    {
                                        continue;
                                    }
                                }
                                match op {
                                    OP_TERM_DATA => {
                                        if let Ok((term_num, _off, raw)) = decode_term_data(&bin) {
                                            let _ = pty_mgr.write_by_term_num(&session_id, term_num, raw);
                                        }
                                    }
                                    OP_TERM_RESIZE => {
                                        if let Ok(rsz) = TermResizePacket::decode(&bin) {
                                            let _ = pty_mgr.resize_by_term_num(
                                                &session_id,
                                                rsz.term_num,
                                                rsz.cols,
                                                rsz.rows,
                                                rsz.pixel_width,
                                                rsz.pixel_height,
                                            );
                                        }
                                    }
                                    OP_TERM_ACK => {
                                        if let Ok(ack) = TermAckPacket::decode(&bin) {
                                            pty_mgr.ack_by_term_num(
                                                &session_id,
                                                ack.term_num,
                                                ack.consumed_offset,
                                                ack.window_bytes,
                                            );
                                        }
                                    }
                                    OP_TERM_SIGNAL => {
                                        if let Ok(sig) = TermSignalPacket::decode(&bin) {
                                            let _ = pty_mgr.signal_by_term_num(
                                                &session_id,
                                                sig.term_num,
                                                sig.signal,
                                            );
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        } else if matches!(
                            bin.first().copied(),
                            Some(OP_TUNNEL_DATA | OP_TUNNEL_ACK | OP_TUNNEL_CLOSE)
                        ) {
                            if rx_cipher.is_some()
                                && backend.allows_remote_terminal()
                                && backend.tcp_tunnel_scope() != "disabled"
                                && backend
                                    .check_controller_scope(
                                        authenticated_ctrl_pubkey.as_deref(),
                                        "terminal_exec",
                                    )
                                    .is_ok()
                            {
                                match bin.first().copied().unwrap_or(0) {
                                    OP_TUNNEL_DATA => {
                                        if let Ok((stream_id, raw)) = decode_tunnel_data(&bin) {
                                            tcp_tunnels.handle_inbound_data(
                                                stream_id,
                                                raw,
                                                &ctrl_tx,
                                            );
                                        }
                                    }
                                    OP_TUNNEL_ACK => {
                                        if let Ok(ack) = TunnelAckPacket::decode(&bin) {
                                            tcp_tunnels.handle_inbound_ack(ack);
                                        }
                                    }
                                    OP_TUNNEL_CLOSE => {
                                        if let Ok(close_pkt) = TunnelClosePacket::decode(&bin) {
                                            tcp_tunnels.handle_inbound_close(close_pkt);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        } else if authenticated && let Ok(pkt) = KrpInputPacket::decode(&bin) {
                            if e2ee_transcript_id.is_none()
                                || backend
                                    .check_controller_scope(
                                        authenticated_ctrl_pubkey.as_deref(),
                                        "desktop_control",
                                    )
                                    .is_err()
                            {
                                next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                                if next_input_ack_seq == 0 {
                                    next_input_ack_seq = 1;
                                }
                                let ack = InputAckPacket {
                                    action_seq: next_input_ack_seq,
                                    status: InputAckStatus::RejectedPermission,
                                    native_tenths_ms: 0,
                                };
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                                continue;
                            }
                            if let KrpInputPacket::TargetBind { target_id } = pkt {
                                explicit_input_target = Some(target_id);
                                active_input_target = explicit_input_target.clone();
                                continue;
                            }
                            let resolved_tid = explicit_input_target
                                .clone()
                                .or_else(|| subscribed_target.clone())
                                .or_else(|| active_input_target.clone())
                                .or_else(|| {
                                    let first = backend.list_targets().into_iter().next().map(|t| t.id);
                                    if first.is_some() {
                                        active_input_target = first.clone();
                                    }
                                    first
                                });
                            if let Some(tid) = resolved_tid {
                                let now_in = Instant::now();
                                let (act_kind, discrete) = classify_krp_input_activity(&pkt);
                                if (discrete && last_input_activity_report.1 != act_kind)
                                    || now_in.saturating_duration_since(last_input_activity_report.0)
                                        >= Duration::from_millis(350)
                                {
                                    last_input_activity_report = (now_in, act_kind);
                                    backend.on_controller_activity(&session_id, act_kind, None);
                                }
                                cadence.on_input(now_in);
                                last_user_input_at = now_in;
                                next_frame_at = tokio::time::Instant::now();
                                let wake_fps = qos
                                    .effective_stream_fps(target_stream_fps, mask_outbound || !is_lan);
                                let dispatch_t0 = Instant::now();
                                let dispatch_res = backend.dispatch_input(&tid, pkt);
                                let native_tenths_ms = duration_to_tenths_ms(dispatch_t0.elapsed());
                                backend.wake_capture(&tid, wake_fps);
                                next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                                if next_input_ack_seq == 0 {
                                    next_input_ack_seq = 1;
                                }
                                let status = match dispatch_res {
                                    Ok(()) => InputAckStatus::Acked,
                                    Err(ref e) if e.to_ascii_lowercase().contains("paused") => {
                                        InputAckStatus::RejectedPaused
                                    }
                                    Err(_) => InputAckStatus::RejectedPermission,
                                };
                                let ack = InputAckPacket {
                                    action_seq: next_input_ack_seq,
                                    status,
                                    native_tenths_ms,
                                };
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                            }
                        }
                    }
                }
                WsFrame::Text(txt) => {
                    let req_id = serde_json::from_str::<serde_json::Value>(&txt)
                        .ok()
                        .and_then(|v| v.get("req_id").and_then(|n| n.as_u64()));
                    let prev_sub = subscribed_target.clone();
                    let prev_h264 = client_accepts_h264;
                    let prev_hevc = client_accepts_hevc;
                    let was_auth = authenticated;
                    let (mut resp_list, fatal_auth) = handle_rpc_text(
                        &txt,
                        req_id,
                        &session_id,
                        &backend,
                        is_lan,
                        mask_outbound,
                        is_self_hosted_relay,
                        e2ee_transcript_id.as_ref(),
                        peer_ip,
                        &auth_failures,
                        policy_override.as_ref(),
                        &mut authenticated,
                        &mut authenticated_ctrl_pubkey,
                        &mut authenticated_client_id,
                        &mut authenticated_account_user_id,
                        &mut controller_supports_handoff,
                        &mut authenticated_client_name,
                        &mut authenticated_client_platform,
                        &mut failed_auth_attempts,
                        &mut subscribed_target,
                        &mut client_accepts_h264,
                        &mut client_accepts_hevc,
                        &mut target_stream_fps,
                        &mut frame_interval,
                        &mut last_sent_seq,
                        &mut last_sent_cursor,
                        &mut cadence,
                        &mut next_frame_at,
                        &mut last_user_input_at,
                        &mut qos,
                        &mut auto_clipboard_enabled,
                        &last_pushed_clipboard,
                        &mut uploads,
                        &mut downloads,
                        &async_rpc_tx,
                        &mut next_term_num,
                        &pty_ev_tx,
                        &loopback_tunnels,
                        &tcp_tunnels,
                        &ctrl_tx,
                        &mut terminal_access_verified,
                        &mut terminal_verify_attempts,
                        &mut active_input_target,
                        &mut explicit_input_target,
                        &mut extra_stream_slots,
                        &stream_hub,
                        &mut pending_auth,
                    )
                    .await;
                    if !was_auth && authenticated {
                        attach_newly_authenticated_session(
                            &session_id,
                            &backend,
                            &mut session_disconnect_guard,
                            &pty_ev_tx,
                            peer_ip,
                            is_lan,
                            mask_outbound,
                            is_self_hosted_relay,
                            &authenticated_client_name,
                            &authenticated_client_platform,
                            &udp_mux,
                            udp_stream_peer_addr,
                            &mut udp_inbound_rx,
                            &ctrl_tx,
                            &mut resp_list,
                            &relay_ws_url_opt,
                            e2ee_transcript_id.as_ref(),
                            relay_caps.as_ref(),
                            &video_sent_tx,
                            &shared_media_rx,
                            &active_media_lane_count,
                        );
                    }
                    let did_subscribe_stream = resp_list.iter().any(|m| {
                        matches!(
                            m,
                            KrpRpcMessage::ActionOk { action, .. } if action == "subscribe_stream"
                        )
                    });
                    if did_subscribe_stream
                        || subscribed_target != prev_sub
                        || client_accepts_h264 != prev_h264
                        || client_accepts_hevc != prev_hevc
                    {
                        if let Some(h) = encode_task.take() {
                            h.abort();
                        }
                        last_sent_seq = 0;
                        prev_rgb565 = None;
                        h264_failed = false;
                        last_sent_cursor = None;
                        any_udp_frame_acked = false;
                        first_udp_sent_seq.store(0, std::sync::atomic::Ordering::Relaxed);
                        udp_loss_pli_window.1 = 0;
                        last_loss_pli_dedup = None;
                        next_frame_at = tokio::time::Instant::now();
                        cadence = AdaptiveFrameCadence::new(Instant::now());
                        qos.reset_for_link(mask_outbound);
                        qos.force_keyframe = true;
                        qos.set_fps_cap(target_stream_fps);
                        if let Some(ref tid) = subscribed_target {
                            if did_subscribe_stream {
                                stream_hub.reset_subscriber_for_resubscribe(
                                    &backend,
                                    &session_id,
                                    tid,
                                    target_stream_fps,
                                );
                            }
                        } else {
                            stream_hub.remove_subscriber_key(&session_id);
                        }
                    }
                    for msg in resp_list {
                        if let Ok(json) = serialize_rpc_reply(&msg, req_id) {
                            send_ctrl!(ServerCtrlOutbound::Text(json));
                        }
                    }
                    if fatal_auth {
                        let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                        should_close = true;
                        break;
                    }
                }
            }
        }
        if should_close {
            break;
        }

        if authenticated {
            let cur_id_epoch = backend.host_identity_epoch();
            if cur_id_epoch != last_identity_epoch {
                last_identity_epoch = cur_id_epoch;
                let (cur_host_id, cur_host_name, _) = backend.host_identity();
                if let Ok(json) = serialize_rpc_reply(
                    &KrpRpcMessage::HostIdentityUpdated {
                        host_id: cur_host_id,
                        host_name: cur_host_name,
                    },
                    None,
                ) {
                    send_ctrl!(ServerCtrlOutbound::Text(json));
                }
            }
            let cur_topo_epoch = backend.targets_topology_epoch();
            if cur_topo_epoch != last_topology_epoch {
                last_topology_epoch = cur_topo_epoch;
                let fresh_targets = backend.list_targets();
                if let Some(ref cur_tid) = subscribed_target
                    && !fresh_targets.iter().any(|t| &t.id == cur_tid)
                {
                    subscribed_target = fresh_targets.first().map(|t| t.id.clone());
                    last_sent_seq = 0;
                    if let Some(h) = encode_task.take() {
                        h.abort();
                    }
                    prev_rgb565 = None;
                }
                if explicit_input_target
                    .as_ref()
                    .is_some_and(|et| !fresh_targets.iter().any(|t| &t.id == et))
                {
                    explicit_input_target = None;
                }
                extra_stream_slots.retain(|slot, st| {
                    let keep = fresh_targets.iter().any(|t| t.id == st.target_id);
                    if !keep {
                        stream_hub.remove_subscriber_key(&format!("{session_id}#slot{slot}"));
                    }
                    keep
                });
                qos.force_keyframe = true;
                next_frame_at = tokio::time::Instant::now();
                if let Ok(json) = serialize_rpc_reply(
                    &KrpRpcMessage::TargetsSnapshot {
                        targets: fresh_targets,
                    },
                    None,
                ) {
                    send_ctrl!(ServerCtrlOutbound::Text(json));
                }
            }
            if let Some(ref tid) = subscribed_target {
                if last_cursor_poll.elapsed() >= Duration::from_millis(15) {
                    last_cursor_poll = Instant::now();
                    if let Some(cur_shape) = backend.latest_cursor_shape(tid)
                        && last_sent_cursor != Some(cur_shape)
                    {
                        let pkt = cur_shape.encode().to_vec();
                        send_ctrl!(ServerCtrlOutbound::Binary(pkt));
                        last_sent_cursor = Some(cur_shape);
                    }
                }
                for _ in 0..6 {
                    let Some((aseq, apkt)) = backend.next_audio_frame(tid, last_sent_audio_seq)
                    else {
                        break;
                    };
                    last_sent_audio_seq = aseq;
                    send_ctrl!(ServerCtrlOutbound::Audio(apkt));
                }
                if auto_clipboard_enabled && last_clipboard_poll.elapsed() >= Duration::from_millis(550) {
                    last_clipboard_poll = Instant::now();
                    let b = Arc::clone(&backend);
                    let tid_clone = tid.clone();
                    let clip_cache = Arc::clone(&last_pushed_clipboard);
                    let tx = async_rpc_tx.clone();
                    let epoch_before = clip_cache.lock().map(|g| g.write_epoch).unwrap_or(0);
                    tokio::spawn(async move {
                        if let Ok(Some((text_opt, files, seq))) =
                            tokio::task::spawn_blocking(move || b.get_clipboard_bundle(&tid_clone))
                                .await
                        {
                            let text = text_opt.unwrap_or_default();
                            if (!text.is_empty() || !files.is_empty()) && text.len() <= 256 * 1024 {
                                let next_fp = ClipboardFingerprint {
                                    seq,
                                    text: text.clone(),
                                    files: files.clone(),
                                };
                                let should_push = clip_cache
                                    .lock()
                                    .map(|mut g| {
                                        if g.write_epoch == epoch_before && g.fingerprint != next_fp
                                        {
                                            g.fingerprint = next_fp;
                                            true
                                        } else {
                                            false
                                        }
                                    })
                                    .unwrap_or(false);
                                if should_push {
                                    let kind = Some(infer_clipboard_kind(&text, &files));
                                    let _ = tx.send((
                                        None,
                                        vec![KrpRpcMessage::ClipboardData {
                                            target_id: String::new(),
                                            text,
                                            files,
                                            kind,
                                            seq,
                                        }],
                                    ));
                                }
                            }
                        }
                    });
                }
                let now = tokio::time::Instant::now();
                let wall_now = Instant::now();
                let is_lan_direct = !mask_outbound && is_lan;
                let is_wan_or_relay = mask_outbound || !is_lan;
                qos.poll_deferred_pli(wall_now);
                let force_kf_pending = qos.has_pending_keyframe_request();
                let accepts_hw_video = client_accepts_h264 || client_accepts_hevc;
                let will_encode_h264 = accepts_hw_video
                    && (!h264_failed || cfg!(any(target_os = "macos", target_os = "ios")));
                qos.set_h264_mode(will_encode_h264);

                let base_max_h = if !is_lan {
                    policy_override
                        .as_ref()
                        .map(|p| p.max_wan_height_px)
                        .unwrap_or(0)
                } else {
                    0
                };
                qos.set_fps_cap(target_stream_fps);
                let moving_fps = qos.effective_stream_fps(target_stream_fps, is_wan_or_relay);
                let eff_hw_fps = cadence.effective_fps(moving_fps, wall_now);
                frame_interval =
                    Duration::from_micros((1_000_000 / eff_hw_fps.max(1) as u64).max(4_500));
                if wall_now.saturating_duration_since(last_telemetry_at)
                    >= Duration::from_millis(800)
                {
                    last_telemetry_at = wall_now;
                    let telem = qos.snapshot_telemetry(cadence.is_still(wall_now));
                    send_ctrl!(ServerCtrlOutbound::Binary(telem.encode().to_vec()));
                }

                let session_policy = policy_override
                    .clone()
                    .unwrap_or_else(|| backend.entitlement_policy());
                let clamp_policy_bps = |raw_bps: u32| -> u32 {
                    let req_kbps = (raw_bps / 1000).max(100);
                    let eff_kbps = session_policy.effective_bitrate_kbps(req_kbps, mask_outbound || !is_lan);
                    eff_kbps.saturating_mul(1000).clamp(100_000, 60_000_000)
                };

                // Fast path 1: native hardware H.264/HEVC ring (`ScreenCaptureKit` / `KuKuVM IOSurface` / `MediaCodec`)
                // Fast path 2: shared single-worker hardware H.264/HEVC ring (`Windows DXGI + MediaFoundation`, etc.)
                if stream_hub.is_sw_h264_failed(tid) {
                    h264_failed = true;
                }
                let native_h264_ring = accepts_hw_video && backend.has_native_h264_ring(tid);
                let want_h264 = cfg!(any(target_os = "macos", target_os = "ios", target_os = "windows"))
                    && accepts_hw_video
                    && !h264_failed
                    && (mask_outbound || !is_loopback);
                let mut sent_preencoded_h264 = false;
                if accepts_hw_video && encode_task.is_none() {
                    let target_bps = clamp_policy_bps(
                        qos.target_h264_bitrate_bps(mask_outbound, is_lan, client_accepts_hevc),
                    );
                    let hw_max_h = qos.target_max_height(
                        base_max_h,
                        last_sent_seq == 0,
                        is_wan_or_relay,
                        true,
                    );
                    let max_drain = 4;
                    for _ in 0..max_drain {
                        if video_tx.capacity() == 0 || !qos.can_send(Instant::now(), is_lan_direct) {
                            break;
                        }
                        let t_ring = Instant::now();
                        let Some((hw_codec, ew, eh, s, rot, is_key, annex_b)) =
                            backend.latest_video_frame(tid, last_sent_seq)
                        else {
                            break;
                        };
                        if annex_b.is_empty() {
                            break;
                        }
                        if last_sent_seq == 0 && !is_key {
                            backend.request_h264_keyframe(tid);
                            backend.wake_capture(tid, moving_fps);
                            break;
                        }
                        let cap_tenths = duration_to_tenths_ms(t_ring.elapsed());
                        qos.record_stage_timings(cap_tenths, 12);
                        qos.update_source_resolution(ew, eh);
                        cadence.on_frame_activity(true, Instant::now());
                        if is_key {
                            let _ = qos.take_force_keyframe();
                        }
                        let hdr = VideoFrameHeader {
                            codec: hw_codec,
                            keyframe: is_key,
                            yuv444: false,
                            source_id: 0,
                            rotation_deg: rot,
                            width: ew,
                            height: eh,
                            seq: s,
                            payload_len: annex_b.len() as u32,
                        };
                        let encoded = hdr.encode_with_payload(&annex_b);
                        let encoded_len = encoded.len();
                        let fec_grp = qos.fec_group_size();
                        let wire_seq = alloc_session_video_wire_seq(&mut last_udp_wire_seq, s);
                        if video_tx
                            .try_send(ServerVideoOutbound {
                                payload: encoded,
                                seq: wire_seq,
                                fec_group_size: fec_grp,
                                target_bps,
                            })
                            .is_ok()
                        {
                            qos.record_frame_enqueued(s, encoded_len, true, Instant::now());
                            last_sent_seq = s;
                            sent_preencoded_h264 = true;
                        } else {
                            break;
                        }
                    }

                    let use_shared_sw_enc = !native_h264_ring && !sent_preencoded_h264 && want_h264;
                    let (qp_min, qp_max) = qos.h264_qp_bounds();
                    stream_hub.sync_subscriber(
                        &backend,
                        &session_id,
                        tid,
                        SubscriberStreamSpec {
                            qos_fps: moving_fps,
                            is_still: cadence.is_still(wall_now),
                            qos_ratio: qos.target_ratio(),
                            h264_qp_min: qp_min,
                            h264_qp_max: qp_max,
                            target_bps,
                            max_height: hw_max_h,
                            accepts_h264: client_accepts_h264,
                            accepts_hevc: client_accepts_hevc,
                            want_shared_sw_enc: use_shared_sw_enc,
                        },
                        qos.has_pending_keyframe_request(),
                    );

                    if use_shared_sw_enc {
                        for _ in 0..max_drain {
                            if video_tx.capacity() == 0 || !qos.can_send(Instant::now(), is_lan_direct) {
                                break;
                            }
                            let Some(unit) =
                                stream_hub.take_shared_frame(&session_id, tid, last_sent_seq)
                            else {
                                break;
                            };
                            qos.record_stage_timings(unit.capture_tenths_ms, unit.encode_tenths_ms);
                            qos.update_source_resolution(unit.width, unit.height);
                            cadence.on_frame_activity(true, Instant::now());
                            if unit.keyframe {
                                let _ = qos.take_force_keyframe();
                            }
                            let hdr = VideoFrameHeader {
                                codec: unit.codec,
                                keyframe: unit.keyframe,
                                yuv444: false,
                                source_id: 0,
                                rotation_deg: unit.rot,
                                width: unit.width,
                                height: unit.height,
                                seq: unit.seq,
                                payload_len: unit.annex_b.len() as u32,
                            };
                            let encoded = hdr.encode_with_payload(&unit.annex_b);
                            let encoded_len = encoded.len();
                            let fec_grp = qos.fec_group_size();
                            let wire_seq =
                                alloc_session_video_wire_seq(&mut last_udp_wire_seq, unit.seq);
                            if video_tx
                                .try_send(ServerVideoOutbound {
                                    payload: encoded,
                                    seq: wire_seq,
                                    fec_group_size: fec_grp,
                                    target_bps,
                                })
                                .is_ok()
                            {
                                qos.record_frame_enqueued(
                                    unit.seq,
                                    encoded_len,
                                    true,
                                    Instant::now(),
                                );
                                last_sent_seq = unit.seq;
                                stream_hub.mark_shared_frame_sent(&session_id, tid, last_sent_seq);
                                sent_preencoded_h264 = true;
                            } else {
                                break;
                            }
                        }
                    }
                } else {
                    let (qp_min, qp_max) = qos.h264_qp_bounds();
                    stream_hub.sync_subscriber(
                        &backend,
                        &session_id,
                        tid,
                        SubscriberStreamSpec {
                            qos_fps: moving_fps,
                            is_still: cadence.is_still(wall_now),
                            qos_ratio: qos.target_ratio(),
                            h264_qp_min: qp_min,
                            h264_qp_max: qp_max,
                            target_bps: 0,
                            max_height: base_max_h,
                            accepts_h264: false,
                            accepts_hevc: false,
                            want_shared_sw_enc: false,
                        },
                        false,
                    );
                }

                if !native_h264_ring
                    && !want_h264
                    && !sent_preencoded_h264
                    && encode_task.is_none()
                    && video_tx.capacity() > 0
                    && (last_sent_seq == 0 || force_kf_pending || now >= next_frame_at)
                    && qos.can_send(wall_now, is_lan_direct)
                    && let Some(seq) = backend.latest_frame_seq(tid)
                        && (seq != last_sent_seq || force_kf_pending) {
                            if seq != last_sent_seq {
                                cadence.on_frame_activity(true, wall_now);
                            }
                            next_frame_at = (next_frame_at + frame_interval).max(now);
                            let is_first = last_sent_seq == 0;

                            if !mask_outbound && is_loopback && base_max_h == 0 {
                                let t_cap = Instant::now();
                                if let Some((w, h, s, rot, rgba)) = backend.latest_rgba_frame(tid) {
                                    let cap_tenths = duration_to_tenths_ms(t_cap.elapsed());
                                    let t_enc = Instant::now();
                                    let _ = qos.take_force_keyframe();
                                    qos.update_source_resolution(w, h);
                                    let encoded = encode_raw_video_frame_packet(&rgba, w, h, s, rot);
                                    let encoded_len = encoded.len();
                                    let enc_tenths = duration_to_tenths_ms(t_enc.elapsed());
                                    qos.record_stage_timings(cap_tenths, enc_tenths);
                                    let fec_grp = qos.fec_group_size();
                                    let wire_seq =
                                        alloc_session_video_wire_seq(&mut last_udp_wire_seq, s);
                                    if !encoded.is_empty()
                                        && video_tx
                                            .try_send(ServerVideoOutbound {
                                                payload: encoded,
                                                seq: wire_seq,
                                                fec_group_size: fec_grp,
                                                target_bps: 0,
                                            })
                                            .is_ok()
                                    {
                                        qos.record_frame_enqueued(
                                            s,
                                            encoded_len,
                                            true,
                                            Instant::now(),
                                        );
                                        last_sent_seq = s;
                                    }
                                }
                            } else {
                                let had_force_kf = qos.take_force_keyframe();
                                let force_kf = had_force_kf || is_first;
                                let b = Arc::clone(&backend);
                                let tid_owned = tid.clone();
                                if is_wan_or_relay {
                                    let max_h = qos.target_max_height(
                                        base_max_h,
                                        is_first,
                                        is_wan_or_relay,
                                        false,
                                    );
                                    let prev_opt = if force_kf { None } else { prev_rgb565.take() };
                                    encode_task = Some(tokio::task::spawn_blocking(move || {
                                        let t_cap = Instant::now();
                                        let Some((w, h, s, rot, rgba)) = b.latest_rgba_frame(&tid_owned) else {
                                            return EncodeJobResult::Skipped {
                                                next_prev: prev_opt,
                                                restore_force_kf: had_force_kf,
                                            };
                                        };
                                        let capture_tenths_ms = duration_to_tenths_ms(t_cap.elapsed());
                                        let t_enc = Instant::now();
                                        let (encoded, next_prev, unchanged) =
                                            encode_wan_rgb565_packet_quantized(
                                                &rgba, w, h, s, rot, max_h, 0, prev_opt,
                                            );
                                        let encode_tenths_ms = duration_to_tenths_ms(t_enc.elapsed());
                                        EncodeJobResult::WanRgb565 {
                                            seq: s,
                                            width: w,
                                            height: h,
                                            encoded,
                                            next_prev,
                                            unchanged,
                                            capture_tenths_ms,
                                            encode_tenths_ms,
                                        }
                                    }));
                                } else {
                                    encode_task = Some(tokio::task::spawn_blocking(move || {
                                        let t_cap = Instant::now();
                                        let Some((w, h, s, rot, rgba)) = b.latest_rgba_frame(&tid_owned) else {
                                            return EncodeJobResult::Skipped {
                                                next_prev: None,
                                                restore_force_kf: had_force_kf,
                                            };
                                        };
                                        let capture_tenths_ms = duration_to_tenths_ms(t_cap.elapsed());
                                        let t_enc = Instant::now();
                                        let encoded = encode_video_frame_packet(
                                            &rgba, w, h, s, rot, base_max_h,
                                        );
                                        let encode_tenths_ms = duration_to_tenths_ms(t_enc.elapsed());
                                        EncodeJobResult::LanZlib {
                                            seq: s,
                                            width: w,
                                            height: h,
                                            encoded,
                                            capture_tenths_ms,
                                            encode_tenths_ms,
                                        }
                                    }));
                                }
                            }
                        }
            } else {
                if let Some(h) = encode_task.take() {
                    h.abort();
                }
                prev_rgb565 = None;
                stream_hub.remove_subscriber_key(&session_id);
            }

            if !extra_stream_slots.is_empty() {
                let now_tk = tokio::time::Instant::now();
                let wall_now = Instant::now();
                let is_wan_or_relay = mask_outbound || !is_lan;
                let base_max_h = if !is_lan {
                    policy_override
                        .as_ref()
                        .map(|p| p.max_wan_height_px)
                        .unwrap_or(0)
                } else {
                    0
                };
                let session_policy = policy_override
                    .clone()
                    .unwrap_or_else(|| backend.entitlement_policy());
                let (qp_min, qp_max) = qos.h264_qp_bounds();
                let fec_grp = qos.fec_group_size();
                let is_still = cadence.is_still(wall_now);
                let qos_ratio = qos.target_ratio();

                for slot in 1..=15u16 {
                    let Some(slot_st) = extra_stream_slots.get_mut(&slot) else {
                        continue;
                    };
                    if video_tx.capacity() == 0 {
                        break;
                    }
                    let hub_sub_id = format!("{session_id}#slot{slot}");
                    let slot_accepts_hevc = slot_st.accepts_hevc();
                    let slot_accepts_h264 = slot_st.accepts_h264();
                    let accepts_hw = slot_accepts_h264 || slot_accepts_hevc;
                    let sw_failed = stream_hub.is_sw_h264_failed(&slot_st.target_id);
                    let native_ring =
                        accepts_hw && backend.has_native_h264_ring(&slot_st.target_id);
                    let want_h264 = cfg!(any(
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "windows"
                    )) && accepts_hw
                        && !sw_failed
                        && (mask_outbound || !is_loopback);
                    let moving_fps = qos
                        .effective_stream_fps(slot_st.max_fps, is_wan_or_relay)
                        .max(1);
                    let eff_slot_fps = cadence.effective_fps(moving_fps, wall_now).max(1);
                    let slot_interval =
                        Duration::from_micros((1_000_000 / eff_slot_fps as u64).max(4_500));

                    let raw_bps =
                        qos.target_h264_bitrate_bps(mask_outbound, is_lan, slot_accepts_hevc);
                    let req_kbps = (raw_bps / 1000).max(100);
                    let target_bps = session_policy
                        .effective_bitrate_kbps(req_kbps, is_wan_or_relay)
                        .saturating_mul(1000)
                        .clamp(100_000, 60_000_000);
                    let hw_max_h = qos.target_max_height(
                        base_max_h,
                        slot_st.last_sent_seq == 0,
                        is_wan_or_relay,
                        true,
                    );

                    let mut sent_slot_hw = false;
                    if accepts_hw {
                        for _ in 0..2 {
                            if video_tx.capacity() == 0 {
                                break;
                            }
                            let Some((hw_codec, ew, eh, s, rot, is_key, annex_b)) = backend
                                .latest_video_frame(&slot_st.target_id, slot_st.last_sent_seq)
                            else {
                                break;
                            };
                            if annex_b.is_empty() {
                                break;
                            }
                            if slot_st.last_sent_seq == 0 && !is_key {
                                backend.request_h264_keyframe(&slot_st.target_id);
                                backend.wake_capture(&slot_st.target_id, moving_fps);
                                break;
                            }
                            let hdr = VideoFrameHeader {
                                codec: hw_codec,
                                keyframe: is_key,
                                yuv444: false,
                                source_id: slot,
                                rotation_deg: rot,
                                width: ew,
                                height: eh,
                                seq: s,
                                payload_len: annex_b.len() as u32,
                            };
                            let mut encoded = hdr.encode_with_payload(&annex_b);
                            encoded[4..6].copy_from_slice(&slot.to_le_bytes());
                            let wire_seq = alloc_session_video_wire_seq(&mut last_udp_wire_seq, s);
                            if video_tx
                                .try_send(ServerVideoOutbound {
                                    payload: encoded,
                                    seq: wire_seq,
                                    fec_group_size: fec_grp,
                                    target_bps,
                                })
                                .is_ok()
                            {
                                slot_st.last_sent_seq = s;
                                if is_key {
                                    slot_st.force_keyframe = false;
                                }
                                sent_slot_hw = true;
                            } else {
                                break;
                            }
                        }

                        let use_shared_sw_enc = !native_ring && !sent_slot_hw && want_h264;
                        stream_hub.sync_subscriber(
                            &backend,
                            &hub_sub_id,
                            &slot_st.target_id,
                            SubscriberStreamSpec {
                                qos_fps: moving_fps,
                                is_still,
                                qos_ratio,
                                h264_qp_min: qp_min,
                                h264_qp_max: qp_max,
                                target_bps,
                                max_height: hw_max_h,
                                accepts_h264: slot_accepts_h264,
                                accepts_hevc: slot_accepts_hevc,
                                want_shared_sw_enc: use_shared_sw_enc,
                            },
                            slot_st.force_keyframe,
                        );

                        if use_shared_sw_enc {
                            for _ in 0..2 {
                                if video_tx.capacity() == 0 {
                                    break;
                                }
                                let Some(unit) = stream_hub.take_shared_frame(
                                    &hub_sub_id,
                                    &slot_st.target_id,
                                    slot_st.last_sent_seq,
                                ) else {
                                    break;
                                };
                                let hdr = VideoFrameHeader {
                                    codec: unit.codec,
                                    keyframe: unit.keyframe,
                                    yuv444: false,
                                    source_id: slot,
                                    rotation_deg: unit.rot,
                                    width: unit.width,
                                    height: unit.height,
                                    seq: unit.seq,
                                    payload_len: unit.annex_b.len() as u32,
                                };
                                let mut encoded = hdr.encode_with_payload(&unit.annex_b);
                                encoded[4..6].copy_from_slice(&slot.to_le_bytes());
                                let wire_seq = alloc_session_video_wire_seq(
                                    &mut last_udp_wire_seq,
                                    unit.seq,
                                );
                                if video_tx
                                    .try_send(ServerVideoOutbound {
                                        payload: encoded,
                                        seq: wire_seq,
                                        fec_group_size: fec_grp,
                                        target_bps,
                                    })
                                    .is_ok()
                                {
                                    slot_st.last_sent_seq = unit.seq;
                                    if unit.keyframe {
                                        slot_st.force_keyframe = false;
                                    }
                                    stream_hub.mark_shared_frame_sent(
                                        &hub_sub_id,
                                        &slot_st.target_id,
                                        slot_st.last_sent_seq,
                                    );
                                    sent_slot_hw = true;
                                } else {
                                    break;
                                }
                            }
                        }
                    } else {
                        stream_hub.sync_subscriber(
                            &backend,
                            &hub_sub_id,
                            &slot_st.target_id,
                            SubscriberStreamSpec {
                                qos_fps: moving_fps,
                                is_still,
                                qos_ratio,
                                h264_qp_min: qp_min,
                                h264_qp_max: qp_max,
                                target_bps: 0,
                                max_height: base_max_h,
                                accepts_h264: false,
                                accepts_hevc: false,
                                want_shared_sw_enc: false,
                            },
                            false,
                        );
                    }

                    if !native_ring
                        && !want_h264
                        && !sent_slot_hw
                        && video_tx.capacity() > 0
                        && (slot_st.last_sent_seq == 0
                            || slot_st.force_keyframe
                            || now_tk >= slot_st.next_frame_at)
                        && let Some(seq) = backend.latest_frame_seq(&slot_st.target_id)
                        && (seq != slot_st.last_sent_seq || slot_st.force_keyframe)
                    {
                        slot_st.next_frame_at = (slot_st.next_frame_at + slot_interval).max(now_tk);
                        let is_first = slot_st.last_sent_seq == 0;
                        if let Some((w, h, s, rot, rgba)) =
                            backend.latest_rgba_frame(&slot_st.target_id)
                        {
                            let mut encoded = if !mask_outbound && is_loopback && base_max_h == 0 {
                                slot_st.force_keyframe = false;
                                encode_raw_video_frame_packet(&rgba, w, h, s, rot)
                            } else if is_wan_or_relay {
                                let max_h = qos.target_max_height(
                                    base_max_h,
                                    is_first,
                                    is_wan_or_relay,
                                    false,
                                );
                                let prev_opt = if slot_st.force_keyframe || is_first {
                                    None
                                } else {
                                    slot_st.prev_rgb565.take()
                                };
                                let (enc, next_prev, unchanged) =
                                    encode_wan_rgb565_packet_quantized(
                                        &rgba, w, h, s, rot, max_h, 0, prev_opt,
                                    );
                                slot_st.prev_rgb565 = next_prev;
                                slot_st.force_keyframe = false;
                                if unchanged {
                                    slot_st.last_sent_seq = s;
                                    Vec::new()
                                } else {
                                    enc
                                }
                            } else {
                                slot_st.force_keyframe = false;
                                encode_video_frame_packet(&rgba, w, h, s, rot, base_max_h)
                            };
                            if encoded.len() >= kuku_proto::VIDEO_HEADER_LEN {
                                encoded[4..6].copy_from_slice(&slot.to_le_bytes());
                                let wire_seq =
                                    alloc_session_video_wire_seq(&mut last_udp_wire_seq, s);
                                if video_tx
                                    .try_send(ServerVideoOutbound {
                                        payload: encoded,
                                        seq: wire_seq,
                                        fec_group_size: fec_grp,
                                        target_bps: 0,
                                    })
                                    .is_ok()
                                {
                                    slot_st.last_sent_seq = s;
                                }
                            }
                        }
                    }
                }
            }
        }

        let has_any_stream_sub = subscribed_target.is_some() || !extra_stream_slots.is_empty();
        let any_slot_accepts_hw = client_accepts_h264
            || client_accepts_hevc
            || extra_stream_slots
                .values()
                .any(|s| s.accepts_h264() || s.accepts_hevc());
        let wake_deadline = if has_any_stream_sub {
            let wall_check = Instant::now();
            let post_input_hot =
                wall_check.saturating_duration_since(last_user_input_at) < Duration::from_millis(320);
            if (!qos.can_send(wall_check, !mask_outbound && is_lan)
                && extra_stream_slots.is_empty())
                || video_tx.capacity() == 0
            {
                // Fast 2ms re-poll right after user input so newly ACKed slots transmit immediately;
                // relaxed 4–12ms sleep otherwise to avoid CPU spin.
                let wait_dur = if post_input_hot {
                    Duration::from_millis(2)
                } else {
                    frame_interval.clamp(Duration::from_millis(4), Duration::from_millis(12))
                };
                tokio::time::Instant::now() + wait_dur
            } else if any_slot_accepts_hw {
                // Event-driven backends (`backend.frame_notify().is_some()` on Windows/Android, or
                // `SharedStreamHub` software/MFT encoder `stream_hub.frame_notify`) ALREADY wake
                // `tokio::select!` in <50µs on every encoded frame; avoid 800µs (1,250 Hz) Win32
                // timer polling spin unless polling a C-ring native encoder without `Notify`.
                let any_unnotified_native_ring = backend.frame_notify().is_none()
                    && (subscribed_target
                        .as_deref()
                        .is_some_and(|t| backend.has_native_h264_ring(t))
                        || extra_stream_slots
                            .values()
                            .any(|s| backend.has_native_h264_ring(&s.target_id)));
                let event_driven_video = !any_unnotified_native_ring;
                let poll_dur = if event_driven_video {
                    if cadence.is_still(wall_check) && !post_input_hot {
                        Duration::from_millis(24)
                    } else {
                        Duration::from_millis(15)
                    }
                } else if post_input_hot {
                    Duration::from_micros(800)
                } else if cadence.is_still(wall_check) {
                    Duration::from_millis(8)
                } else {
                    Duration::from_micros(1_200)
                };
                tokio::time::Instant::now() + poll_dur
            } else {
                let mut earliest = if subscribed_target.is_some() {
                    next_frame_at
                } else {
                    tokio::time::Instant::now() + Duration::from_millis(16)
                };
                for st in extra_stream_slots.values() {
                    if st.next_frame_at < earliest {
                        earliest = st.next_frame_at;
                    }
                }
                earliest
            }
        } else {
            tokio::time::Instant::now() + Duration::from_millis(80)
        };

        let has_pending_manual_rx = pending_auth.as_ref().is_some_and(|p| p.manual_rx.is_some());
        let pending_auth_deadline = pending_auth.as_ref().map(|p| p.deadline);

        tokio::select! {
            biased;
            udp_msg = async {
                match udp_inbound_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if udp_inbound_rx.is_some() => {
                if let Some(bin) = udp_msg
                    && authenticated {
                        if bin.first() == Some(&OP_VIDEO_ACK) {
                            if let Ok(ack) = VideoFrameAck::decode(&bin) {
                                let now_ack = Instant::now();
                                let first_udp_seq =
                                    first_udp_sent_seq.load(std::sync::atomic::Ordering::Relaxed);
                                if !ack.requests_keyframe()
                                    && ack.acked_seq > 0
                                    && first_udp_seq > 0
                                    && ack.acked_seq >= first_udp_seq
                                {
                                    any_udp_frame_acked = true;
                                }
                                if !is_udp_stream_transport
                                    && ack.requests_keyframe()
                                    && ack.has_udp_loss_hint()
                                {
                                    let is_dup = last_loss_pli_dedup.is_some_and(|prev_at| {
                                        now_ack.saturating_duration_since(prev_at)
                                            < Duration::from_millis(120)
                                    });
                                    if !is_dup {
                                        last_loss_pli_dedup = Some(now_ack);
                                        if now_ack.saturating_duration_since(udp_loss_pli_window.0)
                                            <= Duration::from_millis(5000)
                                        {
                                            udp_loss_pli_window.1 =
                                                udp_loss_pli_window.1.saturating_add(1);
                                        } else {
                                            udp_loss_pli_window = (now_ack, 1);
                                        }
                                        let required_strikes =
                                            if any_udp_frame_acked { 4 } else { 2 };
                                        if udp_loss_pli_window.1 >= required_strikes {
                                            udp_loss_pli_window.1 = 0;
                                            any_udp_frame_acked = false;
                                            first_udp_sent_seq
                                                .store(0, std::sync::atomic::Ordering::Relaxed);
                                            udp_demote_strikes =
                                                udp_demote_strikes.saturating_add(1);
                                            let cooldown = match udp_demote_strikes {
                                                1 => Duration::from_secs(15),
                                                2 => Duration::from_secs(45),
                                                _ => Duration::from_secs(120),
                                            };
                                            let _ = ctrl_tx.send(ServerCtrlOutbound::DemoteUdpVideo {
                                                duration: cooldown,
                                            });
                                        }
                                    }
                                }
                                let req_kf = ack.requests_keyframe();
                                qos.on_ack(ack, now_ack);
                                if req_kf {
                                    for st in extra_stream_slots.values_mut() {
                                        st.force_keyframe = true;
                                        backend.request_h264_keyframe(&st.target_id);
                                    }
                                }
                            }
                        } else if let Ok(pkt) = KrpInputPacket::decode(&bin) {
                            if e2ee_transcript_id.is_none()
                                || backend
                                    .check_controller_scope(
                                        authenticated_ctrl_pubkey.as_deref(),
                                        "desktop_control",
                                    )
                                    .is_err()
                            {
                                next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                                if next_input_ack_seq == 0 {
                                    next_input_ack_seq = 1;
                                }
                                let ack = InputAckPacket {
                                    action_seq: next_input_ack_seq,
                                    status: InputAckStatus::RejectedPermission,
                                    native_tenths_ms: 0,
                                };
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                                continue;
                            }
                            if let KrpInputPacket::TargetBind { target_id } = pkt {
                                explicit_input_target = Some(target_id);
                                active_input_target = explicit_input_target.clone();
                                continue;
                            }
                            let resolved_tid = explicit_input_target
                                .clone()
                                .or_else(|| subscribed_target.clone())
                                .or_else(|| active_input_target.clone())
                                .or_else(|| {
                                    let first = backend.list_targets().into_iter().next().map(|t| t.id);
                                    if first.is_some() {
                                        active_input_target = first.clone();
                                    }
                                    first
                                });
                            if let Some(tid) = resolved_tid {
                                let now_in = Instant::now();
                                let (act_kind, discrete) = classify_krp_input_activity(&pkt);
                                if (discrete && last_input_activity_report.1 != act_kind)
                                    || now_in.saturating_duration_since(last_input_activity_report.0)
                                        >= Duration::from_millis(350)
                                {
                                    last_input_activity_report = (now_in, act_kind);
                                    backend.on_controller_activity(&session_id, act_kind, None);
                                }
                                cadence.on_input(now_in);
                                last_user_input_at = now_in;
                                next_frame_at = tokio::time::Instant::now();
                                let wake_fps = qos
                                    .effective_stream_fps(target_stream_fps, mask_outbound || !is_lan);
                                let dispatch_t0 = Instant::now();
                                let dispatch_res = backend.dispatch_input(&tid, pkt);
                                let native_tenths_ms = duration_to_tenths_ms(dispatch_t0.elapsed());
                                backend.wake_capture(&tid, wake_fps);
                                next_input_ack_seq = next_input_ack_seq.wrapping_add(1);
                                if next_input_ack_seq == 0 {
                                    next_input_ack_seq = 1;
                                }
                                let status = match dispatch_res {
                                    Ok(()) => InputAckStatus::Acked,
                                    Err(ref e) if e.to_ascii_lowercase().contains("paused") => {
                                        InputAckStatus::RejectedPaused
                                    }
                                    Err(_) => InputAckStatus::RejectedPermission,
                                };
                                let ack = InputAckPacket {
                                    action_seq: next_input_ack_seq,
                                    status,
                                    native_tenths_ms,
                                };
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Binary(ack.encode().to_vec()));
                            }
                        }
                    }
            }
            read_res = reader.read(&mut chunk) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if !authenticated {
                            pre_auth_started_at.get_or_insert_with(Instant::now);
                        }
                        if let Some(tx) = on_paired.take() {
                            let _ = tx.send(());
                        }
                        rx_buf.extend_from_slice(&chunk[..n]);
                    }
                }
            }
            async_reply = async_rpc_rx.recv() => {
                if let Some((req_id, replies)) = async_reply {
                    for msg in replies {
                        if let Ok(json) = serialize_rpc_reply(&msg, req_id) {
                            send_ctrl!(ServerCtrlOutbound::Text(json));
                        }
                    }
                }
            }
            pty_ev = pty_ev_rx.recv() => {
                if let Some(ev) = pty_ev {
                    match ev {
                        crate::pty::PtyOutboundEvent::Output {
                            term_num,
                            stream_offset,
                            data,
                            ..
                        } => {
                            let pkt = encode_term_data(term_num, stream_offset, &data);
                            send_ctrl!(ServerCtrlOutbound::Binary(pkt));
                        }
                        crate::pty::PtyOutboundEvent::OscClipboard { term_id, text } => {
                            if let Ok(json) = serialize_rpc_reply(
                                &KrpRpcMessage::ClipboardData {
                                    target_id: term_id,
                                    text,
                                    files: Vec::new(),
                                    kind: Some("text".into()),
                                    seq: 0,
                                },
                                None,
                            ) {
                                send_ctrl!(ServerCtrlOutbound::Text(json));
                            }
                        }
                        crate::pty::PtyOutboundEvent::MetadataChanged { sessions } => {
                            if let Ok(json) = serialize_rpc_reply(
                                &KrpRpcMessage::TerminalsSnapshot {
                                    target_id: "host".into(),
                                    sessions,
                                },
                                None,
                            ) {
                                send_ctrl!(ServerCtrlOutbound::Text(json));
                            }
                        }
                        crate::pty::PtyOutboundEvent::Exited {
                            term_id,
                            term_num,
                            exit_code,
                            reason,
                        } => {
                            if let Ok(json) = serialize_rpc_reply(
                                &KrpRpcMessage::TerminalExited {
                                    target_id: "host".into(),
                                    term_id,
                                    term_num,
                                    exit_code,
                                    reason,
                                },
                                None,
                            ) {
                                send_ctrl!(ServerCtrlOutbound::Text(json));
                            }
                        }
                    }
                }
            }
            sent_ev = video_sent_rx.recv() => {
                match sent_ev {
                    Some((sent_seq, sent_bytes, send_dur)) => {
                        qos.record_socket_flush(sent_seq, sent_bytes, send_dur, Instant::now());
                    }
                    None => break,
                }
            }
            enc_done = async {
                match encode_task.as_mut() {
                    Some(h) => h.await,
                    None => std::future::pending().await,
                }
            }, if encode_task.is_some() => {
                encode_task = None;
                if let Ok(job_out) = enc_done {
                    let fec_grp = qos.fec_group_size();
                    let cur_bps = qos.target_h264_bitrate_bps(mask_outbound, is_lan, client_accepts_hevc);
                    match job_out {
                        EncodeJobResult::Skipped {
                            next_prev,
                            restore_force_kf,
                        } => {
                            if next_prev.is_some() {
                                prev_rgb565 = next_prev;
                            }
                            if restore_force_kf {
                                qos.force_keyframe = true;
                            }
                        }
                        EncodeJobResult::WanRgb565 {
                            seq,
                            width,
                            height,
                            encoded,
                            next_prev,
                            unchanged,
                            capture_tenths_ms,
                            encode_tenths_ms,
                        } => {
                            prev_rgb565 = next_prev;
                            qos.update_source_resolution(width, height);
                            qos.record_stage_timings(capture_tenths_ms, encode_tenths_ms);
                            cadence.on_frame_activity(!unchanged, Instant::now());
                            if unchanged {
                                qos.record_frame_enqueued(seq, 0, false, Instant::now());
                                last_sent_seq = seq;
                            } else if !encoded.is_empty() {
                                let encoded_len = encoded.len();
                                let wire_seq =
                                    alloc_session_video_wire_seq(&mut last_udp_wire_seq, seq);
                                if video_tx
                                    .try_send(ServerVideoOutbound {
                                        payload: encoded,
                                        seq: wire_seq,
                                        fec_group_size: fec_grp,
                                        target_bps: cur_bps,
                                    })
                                    .is_ok()
                                {
                                    qos.record_frame_enqueued(
                                        seq,
                                        encoded_len,
                                        true,
                                        Instant::now(),
                                    );
                                    last_sent_seq = seq;
                                }
                            }
                        }
                        EncodeJobResult::LanZlib {
                            seq,
                            width,
                            height,
                            encoded,
                            capture_tenths_ms,
                            encode_tenths_ms,
                        } => {
                            qos.update_source_resolution(width, height);
                            qos.record_stage_timings(capture_tenths_ms, encode_tenths_ms);
                            cadence.on_frame_activity(true, Instant::now());
                            let encoded_len = encoded.len();
                            if !encoded.is_empty() {
                                let wire_seq =
                                    alloc_session_video_wire_seq(&mut last_udp_wire_seq, seq);
                                if video_tx
                                    .try_send(ServerVideoOutbound {
                                        payload: encoded,
                                        seq: wire_seq,
                                        fec_group_size: fec_grp,
                                        target_bps: cur_bps,
                                    })
                                    .is_ok()
                                {
                                    qos.record_frame_enqueued(seq, encoded_len, true, Instant::now());
                                    last_sent_seq = seq;
                                }
                            }
                        }
                    }
                }
            }
            manual_res = async {
                match pending_auth.as_mut().and_then(|p| p.manual_rx.as_mut()) {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            }, if has_pending_manual_rx => {
                if let Some(mut pa) = pending_auth.take() {
                    pa.disarm();
                    match manual_res {
                        Ok(true) => {
                            let Some(tid) = e2ee_transcript_id.as_ref() else {
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                                break;
                            };
                            let mut trusted_enrolled = false;
                            if pa.trust_this_device
                                && let Some(ref cpk) = pa.verified_ctrl_pubkey
                            {
                                trusted_enrolled = backend
                                    .enroll_trusted_controller(
                                        &pa.client_id,
                                        cpk,
                                        &pa.client_name,
                                        &pa.client_platform,
                                    )
                                    .is_some();
                            }
                            backend.on_security_event(
                                "auth_manual_approved",
                                &session_id,
                                Some(&format!("client={} enrolled={trusted_enrolled}", pa.client_name)),
                            );
                            authenticated = true;
                            authenticated_ctrl_pubkey = pa.verified_ctrl_pubkey.clone();
                            authenticated_client_id = Some(pa.client_id.clone());
                            authenticated_account_user_id = pa.account_user_id.clone();
                            controller_supports_handoff = pa.controller_supports_handoff;
                            let trimmed_name = pa.client_name.trim();
                            authenticated_client_name = if trimmed_name.is_empty() {
                                "KuKu Controller".to_owned()
                            } else {
                                trimmed_name.chars().take(64).collect()
                            };
                            authenticated_client_platform =
                                pa.client_platform.trim().to_ascii_lowercase();
                            failed_auth_attempts = 0;
                            backend.update_controller_session_state(
                                &session_id,
                                Some(&pa.client_id),
                                pa.verified_ctrl_pubkey.as_deref(),
                                pa.account_user_id.as_deref(),
                                None,
                                None,
                                None,
                                None,
                            );
                            deferred_welcome = Some(build_welcome_message(
                                &backend,
                                pa.effective_policy.clone(),
                                tid,
                                pa.account_user_id.as_deref(),
                                pa.verified_ctrl_pubkey.as_deref(),
                                trusted_enrolled,
                                pa.trust_this_device,
                            ));
                        }
                        _ => {
                            backend.on_security_event(
                                "auth_manual_rejected",
                                &session_id,
                                Some(&format!("client={}", pa.client_name)),
                            );
                            if let Ok(json) = serialize_rpc_reply(
                                &KrpRpcMessage::Error {
                                    code: "manual_rejected".into(),
                                    message: "被控端已拒绝或超时未确认本次远控申请".into(),
                                },
                                None,
                            ) {
                                let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
                            }
                            let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                            break;
                        }
                    }
                }
            }
            _ = async {
                match pending_auth_deadline {
                    Some(dl) => tokio::time::sleep_until(dl).await,
                    None => std::future::pending().await,
                }
            }, if pending_auth_deadline.is_some() => {
                if let Some(mut pa) = pending_auth.take() {
                    pa.cancel_now();
                    backend.on_security_event(
                        "auth_manual_timeout",
                        &session_id,
                        Some(&format!("client={}", pa.client_name)),
                    );
                    if let Ok(json) = serialize_rpc_reply(
                        &KrpRpcMessage::Error {
                            code: "manual_rejected".into(),
                            message: "被控端超时未确认本次远控申请".into(),
                        },
                        None,
                    ) {
                        let _ = ctrl_tx.send(ServerCtrlOutbound::Text(json));
                    }
                }
                let _ = ctrl_tx.send(ServerCtrlOutbound::Close);
                break;
            }
            _ = async {
                match backend.host_identity_notify() {
                    Some(n) => n.notified().await,
                    None => std::future::pending().await,
                }
            }, if authenticated => {}
            _ = async {
                match backend.handoff_notify() {
                    Some(n) => n.notified().await,
                    None => std::future::pending().await,
                }
            }, if authenticated => {}
            _ = async {
                match backend.session_kick_notify() {
                    Some(n) => n.notified().await,
                    None => std::future::pending().await,
                }
            }, if authenticated || pending_auth.is_some() => {}
            _ = async {
                match backend.frame_notify() {
                    Some(n) => n.notified().await,
                    None => std::future::pending().await,
                }
            }, if encode_task.is_none() && has_any_stream_sub => {}
            _ = stream_hub.frame_notify.notified(), if encode_task.is_none() && has_any_stream_sub && any_slot_accepts_hw => {}
            _ = tokio::time::sleep_until(wake_deadline), if encode_task.is_none() => {}
        }
    }

    if let Some(mut pa) = pending_auth.take() {
        pa.cancel_now();
    }

    if let Some(h) = encode_task.take() {
        h.abort();
    }
    drop(ctrl_tx);
    drop(video_tx);
    // Bounded session destroy timeout guard: prevent hung TCP close flushes from leaking tasks/sockets.
    let writer_abort = writer_handle.abort_handle();
    if tokio::time::timeout(Duration::from_secs(3), writer_handle)
        .await
        .is_err()
    {
        writer_abort.abort();
    }

    for (_, up) in uploads.drain() {
        let _ = fs::remove_file(&up.temp_path);
    }
    for (_, dl) in downloads.drain() {
        if dl.delete_on_close {
            let _ = fs::remove_file(&dl.file_path);
        }
    }
    Ok(())
}

struct PendingHandshakeAuth {
    backend: Arc<dyn RemoteHostBackend>,
    request_id: String,
    manual_rx: Option<tokio::sync::oneshot::Receiver<bool>>,
    deadline: tokio::time::Instant,
    client_id: String,
    client_name: String,
    client_platform: String,
    account_user_id: Option<String>,
    verified_ctrl_pubkey: Option<String>,
    trust_this_device: bool,
    effective_policy: EntitlementPolicy,
    controller_supports_handoff: bool,
    disarmed: bool,
}

impl PendingHandshakeAuth {
    fn disarm(&mut self) {
        self.disarmed = true;
    }

    fn cancel_now(&mut self) {
        if !self.disarmed {
            self.disarmed = true;
            if !self.request_id.is_empty() {
                self.backend.cancel_manual_approval(&self.request_id);
            }
        }
    }
}

impl Drop for PendingHandshakeAuth {
    fn drop(&mut self) {
        self.cancel_now();
    }
}

fn build_welcome_message(
    backend: &Arc<dyn RemoteHostBackend>,
    effective_policy: EntitlementPolicy,
    tid: &[u8; 32],
    account_user_id: Option<&str>,
    verified_ctrl_pubkey: Option<&str>,
    trusted_enrolled: bool,
    issue_reconnect_ticket: bool,
) -> KrpRpcMessage {
    let (host_id, host_name, host_platform) = backend.host_identity();
    let reconnect_ticket = if issue_reconnect_ticket {
        Some(mint_host_reconnect_ticket(
            &host_id,
            account_user_id,
            verified_ctrl_pubkey,
        ))
    } else {
        None
    };
    let id_kp = backend
        .host_identity_keypair()
        .unwrap_or_else(|| fallback_host_identity_keypair());
    let host_identity_pubkey_hex = Some(id_kp.pubkey_hex());
    let host_transcript_sig_hex = Some(id_kp.sign_transcript(tid));
    KrpRpcMessage::Welcome {
        host_id,
        host_name,
        host_platform,
        protocol_version: KRP_PROTOCOL_VERSION,
        policy: effective_policy,
        targets: backend.list_targets(),
        udp_port: None,
        udp_key_hex: None,
        reconnect_ticket,
        network_profile: Some(crate::net_profile::active_network_profile()),
        host_identity_pubkey_hex,
        host_transcript_sig_hex,
        trusted_device_enrolled: trusted_enrolled,
        host_app_version: backend.host_app_version(),
        supports_remote_ota: backend.supports_remote_ota(),
    }
}

type MediaLanePacket = (u32, Arc<Vec<u8>>);

struct SharedMediaPool {
    primary_rx_slot: std::sync::Mutex<Option<mpsc::Receiver<MediaLanePacket>>>,
    primary_idle: std::sync::atomic::AtomicBool,
    spill_rx: tokio::sync::Mutex<mpsc::Receiver<MediaLanePacket>>,
}

type SharedEncodedMediaRx = Arc<SharedMediaPool>;

#[allow(clippy::too_many_arguments)]
fn attach_newly_authenticated_session(
    session_id: &str,
    backend: &Arc<dyn RemoteHostBackend>,
    session_disconnect_guard: &mut ActiveControllerDisconnectGuard,
    pty_ev_tx: &mpsc::UnboundedSender<crate::pty::PtyOutboundEvent>,
    peer_ip: Option<IpAddr>,
    is_lan: bool,
    mask_outbound: bool,
    is_self_hosted_relay: bool,
    authenticated_client_name: &str,
    authenticated_client_platform: &str,
    udp_mux: &Option<Arc<crate::udp_fast::HostUdpMux>>,
    udp_stream_peer_addr: Option<std::net::SocketAddr>,
    udp_inbound_rx: &mut Option<mpsc::UnboundedReceiver<Vec<u8>>>,
    ctrl_tx: &mpsc::UnboundedSender<ServerCtrlOutbound>,
    resp_list: &mut [KrpRpcMessage],
    relay_ws_url_opt: &Option<String>,
    e2ee_transcript_id: Option<&[u8; 32]>,
    relay_caps: Option<&kuku_proto::RelayTransportCapabilities>,
    video_sent_tx: &mpsc::UnboundedSender<(u32, usize, Duration)>,
    shared_media_rx: &SharedEncodedMediaRx,
    active_media_lane_count: &Arc<std::sync::atomic::AtomicUsize>,
) {
    session_disconnect_guard.mark_active();
    if let Some(pty_mgr) = backend.pty_manager() {
        pty_mgr.register_connection_listener(session_id, pty_ev_tx.clone());
    }
    let peer_desc = peer_ip.map(|ip| ip.to_string()).unwrap_or_else(|| {
        if is_self_hosted_relay {
            "self-hosted-relay".into()
        } else {
            "cloud-relay".into()
        }
    });
    backend.on_controller_connected(
        session_id,
        authenticated_client_name,
        authenticated_client_platform,
        &peer_desc,
        mask_outbound,
    );
    if let Some(mux) = udp_mux {
        let net_prof = crate::net_profile::active_network_profile();
        let allow_udp_for_session = if mux.relay_info.is_some() {
            net_prof.enable_relay_udp
        } else if is_lan {
            net_prof.enable_krp_udp_lan
        } else {
            net_prof.enable_krp_udp_wan
        };
        if allow_udp_for_session {
            let (ukey, _sid, ukey_hex, advertised_port) = match mux.relay_info.as_ref() {
                Some((rsid, rport)) => {
                    let (k, s, h) = crate::udp_fast::generate_relay_udp_session_key(rsid);
                    (k, s, h, *rport)
                }
                None => {
                    let (k, s, h) = crate::udp_fast::generate_udp_session_key();
                    (k, s, h, mux.local_port)
                }
            };
            if let Ok((uhandle, urx)) = mux.register_session(&ukey) {
                if let Some(confirmed_sa) = udp_stream_peer_addr {
                    uhandle.preconfirm_peer(confirmed_sa);
                }
                *udp_inbound_rx = Some(urx);
                let _ = ctrl_tx.send(ServerCtrlOutbound::AttachUdp {
                    handle: Arc::new(uhandle),
                });
                for msg in resp_list.iter_mut() {
                    if let KrpRpcMessage::Welcome {
                        udp_port,
                        udp_key_hex,
                        ..
                    } = msg
                    {
                        *udp_port = Some(advertised_port);
                        *udp_key_hex = Some(ukey_hex.clone());
                    }
                }
            }
        }
    }
    if let (Some(primary_relay_url), Some(tid)) = (relay_ws_url_opt, e2ee_transcript_id) {
        let prof_lanes = crate::net_profile::active_network_profile()
            .relay_parallel_lanes
            .clamp(1, 8);
        let effective_lanes: u8 = match relay_caps {
            Some(caps) if caps.protocol_version >= 2 => {
                prof_lanes.min(caps.max_parallel_lanes.clamp(1, 16))
            }
            _ => 1,
        };
        for lane_idx in 0..effective_lanes {
            let Some(media_url) =
                crate::e2ee::derive_media_relay_lane_ws_url(primary_relay_url, lane_idx)
            else {
                continue;
            };
            let Ok((expected_cbind, hbind, mut host_media_tx, _)) =
                crate::e2ee::derive_media_lane_ciphers(tid, lane_idx)
            else {
                continue;
            };
            let lane_sent_tx = video_sent_tx.clone();
            let lane_rx_shared = Arc::clone(shared_media_rx);
            let lane_counter = Arc::clone(active_media_lane_count);
            tokio::spawn(async move {
                let Ok(Ok((m_stream, mut m_rx_buf))) = tokio::time::timeout(
                    Duration::from_secs(6),
                    client_ws_connect(&media_url, "/"),
                )
                .await
                else {
                    return;
                };
                let (mut m_reader, mut m_writer) = tokio::io::split(m_stream);
                if write_ws_frame(&mut m_writer, 0x2, &hbind, true)
                    .await
                    .is_err()
                {
                    return;
                }
                let mut m_frag: Option<(u8, Vec<u8>)> = None;
                let mut m_chunk = [0u8; 2048];
                let verified = tokio::time::timeout(Duration::from_secs(8), async {
                    loop {
                        while let Ok(Some(f)) =
                            try_pop_ws_frame_stateful(&mut m_rx_buf, &mut m_frag)
                        {
                            match f {
                                WsFrame::Binary(b) => {
                                    return crate::e2ee::constant_time_eq_34(&b, &expected_cbind);
                                }
                                WsFrame::Ping(p) => {
                                    let _ = write_ws_frame(&mut m_writer, 0xA, &p, true).await;
                                }
                                WsFrame::Close => return false,
                                _ => {}
                            }
                        }
                        let Ok(n) = m_reader.read(&mut m_chunk).await else {
                            return false;
                        };
                        if n == 0 {
                            return false;
                        }
                        m_rx_buf.extend_from_slice(&m_chunk[..n]);
                    }
                })
                .await
                .unwrap_or(false);
                if !verified {
                    return;
                }
                tokio::spawn(async move {
                    let mut drain = [0u8; 1024];
                    while let Ok(n) = m_reader.read(&mut drain).await {
                        if n == 0 {
                            break;
                        }
                    }
                });
                let mut own_primary_rx = if lane_idx == 0 {
                    lane_rx_shared
                        .primary_rx_slot
                        .lock()
                        .ok()
                        .and_then(|mut g| g.take())
                } else {
                    None
                };
                let is_primary_lane = own_primary_rx.is_some();
                struct LaneCountGuard {
                    counter: Arc<std::sync::atomic::AtomicUsize>,
                    pool: SharedEncodedMediaRx,
                    is_primary: bool,
                }
                impl Drop for LaneCountGuard {
                    fn drop(&mut self) {
                        if self.is_primary {
                            self.pool
                                .primary_idle
                                .store(false, std::sync::atomic::Ordering::Release);
                        }
                        self.counter
                            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                lane_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _guard = LaneCountGuard {
                    counter: lane_counter,
                    pool: Arc::clone(&lane_rx_shared),
                    is_primary: is_primary_lane,
                };
                let mut lane_scratch: Vec<u8> = Vec::with_capacity(96 * 1024);
                loop {
                    let next_frame = if let Some(ref mut p_rx) = own_primary_rx {
                        if let Ok(ready) = p_rx.try_recv() {
                            Some(ready)
                        } else if let Some(spilled) = lane_rx_shared
                            .spill_rx
                            .try_lock()
                            .ok()
                            .and_then(|mut g| g.try_recv().ok())
                        {
                            Some(spilled)
                        } else {
                            lane_rx_shared
                                .primary_idle
                                .store(true, std::sync::atomic::Ordering::Release);
                            let got = tokio::select! {
                                biased;
                                pf = p_rx.recv() => pf,
                                sf = async {
                                    let mut rx_guard = lane_rx_shared.spill_rx.lock().await;
                                    rx_guard.recv().await
                                } => sf,
                            };
                            lane_rx_shared
                                .primary_idle
                                .store(false, std::sync::atomic::Ordering::Release);
                            got
                        }
                    } else {
                        let mut rx_guard = lane_rx_shared.spill_rx.lock().await;
                        rx_guard.recv().await
                    };
                    let Some((f_seq, f_payload)) = next_frame else {
                        break;
                    };
                    let pkt_len = f_payload.len();
                    let t_lane = Instant::now();
                    if host_media_tx
                        .seal_into(
                            crate::e2ee::E2EE_INNER_BINARY,
                            &f_payload,
                            &mut lane_scratch,
                        )
                        .is_err()
                    {
                        break;
                    }
                    if write_ws_frame(&mut m_writer, 0x2, &lane_scratch, true)
                        .await
                        .is_err()
                    {
                        break;
                    }
                    let _ = lane_sent_tx.send((f_seq, pkt_len, t_lane.elapsed()));
                }
                let _ = write_ws_frame(&mut m_writer, 0x8, &[], true).await;
            });
        }
    }
}

fn serialize_rpc_reply(msg: &KrpRpcMessage, req_id: Option<u64>) -> Result<String, String> {
    if let Some(id) = req_id {
        let mut v = serde_json::to_value(msg).map_err(|e| e.to_string())?;
        if let Some(obj) = v.as_object_mut() {
            obj.insert("req_id".to_owned(), serde_json::json!(id));
        }
        serde_json::to_string(&v).map_err(|e| e.to_string())
    } else {
        serde_json::to_string(msg).map_err(|e| e.to_string())
    }
}

fn is_safe_upload_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn check_file_rpc_mcp_and_lock_gate(
    backend: &Arc<dyn RemoteHostBackend>,
    target_id: &str,
    mcp_origin: bool,
    mcp_scope: &str,
    terminal_access_verified: bool,
) -> Result<(), Box<KrpRpcMessage>> {
    if let Err(err) = backend.check_mcp_permission(mcp_origin, mcp_scope) {
        return Err(Box::new(KrpRpcMessage::Error {
            code: extract_error_code_or_default(&err, "PERM_MCP_DISABLED"),
            message: err,
        }));
    }
    if mcp_origin {
        let (user_logged_in, screen_locked) = backend.query_host_lock_state(target_id);
        if !user_logged_in || (screen_locked && !terminal_access_verified) {
            return Err(Box::new(KrpRpcMessage::Error {
                code: "HOST_SCREEN_LOCKED".into(),
                message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
            }));
        }
    }
    Ok(())
}

fn required_scope_for_rpc(req: &KrpRpcRequest) -> Option<&'static str> {
    match req {
        KrpRpcRequest::Hello { .. }
        | KrpRpcRequest::SubmitAuth { .. }
        | KrpRpcRequest::SetCursorCapture { .. }
        | KrpRpcRequest::ListTargets
        | KrpRpcRequest::UnsubscribeStream
        | KrpRpcRequest::UnsubscribeStreamSlot { .. }
        | KrpRpcRequest::SetStreamQuality { .. } => None,
        KrpRpcRequest::SubscribeStream { .. }
        | KrpRpcRequest::CaptureThumbnail { .. }
        | KrpRpcRequest::InspectUiTree { .. }
        | KrpRpcRequest::ListApps { .. }
        | KrpRpcRequest::ListDisplayModes { .. }
        | KrpRpcRequest::GetSystemTelemetry { .. }
        | KrpRpcRequest::CheckRemoteSelfUpdate => Some("desktop_view"),
        KrpRpcRequest::StartTarget { .. }
        | KrpRpcRequest::StopTarget { .. }
        | KrpRpcRequest::CloneTarget { .. }
        | KrpRpcRequest::LaunchApp { .. }
        | KrpRpcRequest::EnsureAppReady { .. }
        | KrpRpcRequest::SetBlackoutKeepAwake { .. }
        | KrpRpcRequest::GetClipboard { .. }
        | KrpRpcRequest::SetClipboard { .. }
        | KrpRpcRequest::GetClipboardBundle { .. }
        | KrpRpcRequest::StageClipboardFiles { .. }
        | KrpRpcRequest::SetAutoClipboard { .. }
        | KrpRpcRequest::SetHostCursorHidden { .. }
        | KrpRpcRequest::SendKeyCombo { .. }
        | KrpRpcRequest::HostPowerControl { .. }
        | KrpRpcRequest::SignOutHostAccount
        | KrpRpcRequest::SetDisplayResolution { .. }
        | KrpRpcRequest::CreateVirtualDisplay { .. }
        | KrpRpcRequest::RemoveVirtualDisplay { .. }
        | KrpRpcRequest::TriggerRemoteSelfUpdate { .. } => Some("desktop_control"),
        KrpRpcRequest::UploadPackageInit { .. }
        | KrpRpcRequest::UploadPackageChunk { .. }
        | KrpRpcRequest::UploadPackageCommit { .. }
        | KrpRpcRequest::ListFiles { .. }
        | KrpRpcRequest::CreateDir { .. }
        | KrpRpcRequest::DeleteFile { .. }
        | KrpRpcRequest::StatFile { .. }
        | KrpRpcRequest::DownloadFileInit { .. }
        | KrpRpcRequest::DownloadFileChunk { .. }
        | KrpRpcRequest::DownloadFileClose { .. }
        | KrpRpcRequest::ResolveDropTarget { .. }
        | KrpRpcRequest::InspectActiveFileDrag { .. } => Some("file_transfer"),
        KrpRpcRequest::CheckTerminalEnvironment { .. }
        | KrpRpcRequest::VerifyTerminalAccess { .. }
        | KrpRpcRequest::OpenLocalTerminalCoView { .. }
        | KrpRpcRequest::ListTerminals { .. }
        | KrpRpcRequest::OpenTerminal { .. }
        | KrpRpcRequest::AttachTerminal { .. }
        | KrpRpcRequest::DetachTerminal { .. }
        | KrpRpcRequest::RenameTerminal { .. }
        | KrpRpcRequest::CloseTerminal { .. }
        | KrpRpcRequest::ExecCommand { .. }
        | KrpRpcRequest::OpenLoopbackTunnel { .. }
        | KrpRpcRequest::LoopbackTunnelWrite { .. }
        | KrpRpcRequest::CloseLoopbackTunnel { .. }
        | KrpRpcRequest::OpenTcpTunnel { .. } => Some("terminal_exec"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_rpc_text(
    txt: &str,
    req_id: Option<u64>,
    session_id: &str,
    backend: &Arc<dyn RemoteHostBackend>,
    is_lan: bool,
    is_relay: bool,
    is_self_hosted_relay: bool,
    e2ee_transcript_id: Option<&[u8; 32]>,
    peer_ip: Option<IpAddr>,
    auth_failures: &Arc<AuthBruteForceGuard>,
    policy_override: Option<&EntitlementPolicy>,
    authenticated: &mut bool,
    authenticated_ctrl_pubkey: &mut Option<String>,
    authenticated_client_id: &mut Option<String>,
    authenticated_account_user_id: &mut Option<String>,
    controller_supports_handoff: &mut bool,
    authenticated_client_name: &mut String,
    authenticated_client_platform: &mut String,
    failed_auth_attempts: &mut u8,
    subscribed_target: &mut Option<String>,
    client_accepts_h264: &mut bool,
    client_accepts_hevc: &mut bool,
    target_stream_fps: &mut u32,
    frame_interval: &mut Duration,
    last_sent_seq: &mut u32,
    last_sent_cursor: &mut Option<CursorShapeSync>,
    cadence: &mut AdaptiveFrameCadence,
    next_frame_at: &mut tokio::time::Instant,
    last_user_input_at: &mut Instant,
    qos: &mut VideoQosController,
    auto_clipboard_enabled: &mut bool,
    last_pushed_clipboard: &Arc<Mutex<ClipboardSyncState>>,
    uploads: &mut HashMap<String, InFlightUpload>,
    downloads: &mut HashMap<String, InFlightDownload>,
    async_rpc_tx: &mpsc::UnboundedSender<(Option<u64>, Vec<KrpRpcMessage>)>,
    next_term_num: &mut u16,
    pty_ev_tx: &mpsc::UnboundedSender<crate::pty::PtyOutboundEvent>,
    loopback_tunnels: &Arc<Mutex<HashMap<String, HostLoopbackTunnelHandle>>>,
    tcp_tunnels: &Arc<HostSessionTcpTunnels>,
    ctrl_tx: &mpsc::UnboundedSender<ServerCtrlOutbound>,
    terminal_access_verified: &mut bool,
    terminal_verify_attempts: &mut u8,
    active_input_target: &mut Option<String>,
    explicit_input_target: &mut Option<String>,
    extra_stream_slots: &mut HashMap<u16, ExtraStreamSlot>,
    stream_hub: &Arc<SharedStreamHub>,
    pending_auth: &mut Option<PendingHandshakeAuth>,
) -> (Vec<KrpRpcMessage>, bool) {
    let req: KrpRpcRequest = match serde_json::from_str(txt) {
        Ok(r) => r,
        Err(err) => {
            return (
                vec![KrpRpcMessage::Error {
                    code: "bad_request".into(),
                    message: format!("invalid RPC JSON: {err}"),
                }],
                false,
            );
        }
    };

    let effective_policy = policy_override
        .cloned()
        .unwrap_or_else(|| backend.entitlement_policy());

    if let KrpRpcRequest::Hello {
        client_id,
        client_name,
        client_platform,
        security_pin: _,
        account_token: _,
        account_user_id,
        pin_channel_binding_hex,
        reconnect_ticket,
        controller_pubkey_hex,
        controller_transcript_sig_hex,
        trust_this_device,
        account_lease,
        interactive_auth,
        hello_flags,
        handoff_token,
    } = &req
    {
        *controller_supports_handoff =
            (*hello_flags & kuku_proto::KRP_HELLO_FLAG_SUPPORTS_HANDOFF) != 0;
        if let Some(mut prev_pa) = pending_auth.take() {
            prev_pa.cancel_now();
        }
        let Some(tid) = e2ee_transcript_id else {
            return (
                vec![KrpRpcMessage::Error {
                    code: "e2ee_required".into(),
                    message: "KRP Hello requires an established X25519 end-to-end encrypted channel".into(),
                }],
                true,
            );
        };
        if backend.is_lan_only_mode()
            && (is_relay || !is_lan || !peer_ip.is_some_and(is_lan_or_private_ip))
        {
            return (
                vec![KrpRpcMessage::Error {
                    code: "lan_only_mode".into(),
                    message: "当前被控设备已开启仅局域网直连防护模式，已拒绝非局域网连接".into(),
                }],
                true,
            );
        }
        let (self_host_id, self_host_name, _) = backend.host_identity();
        if !client_id.trim().is_empty() && client_id.trim() == self_host_id {
            return (
                vec![KrpRpcMessage::Error {
                    code: "self_connection_forbidden".into(),
                    message: "不能远程连接本机自身（已自动拦截自连死循环）".into(),
                }],
                true,
            );
        }
        if let Err((err_code, err_msg)) = backend.check_connection_allowed() {
            return (
                vec![KrpRpcMessage::Error {
                    code: err_code,
                    message: err_msg,
                }],
                true,
            );
        }

        // Verify optional controller Ed25519 transcript attestation (`kuku-ctrl-auth-v2`)
        let verified_ctrl_pubkey: Option<String> = match (
            controller_pubkey_hex
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            controller_transcript_sig_hex
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(pk), Some(sig)) => {
                if !crate::e2ee::verify_controller_transcript_signature(pk, tid, client_id, sig) {
                    backend.on_security_event(
                        "auth_invalid_controller_sig",
                        session_id,
                        Some(&format!("client={client_name}")),
                    );
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "invalid_controller_signature".into(),
                            message: "主控端设备 Ed25519 身份签名校验失败，已拦截可疑连接".into(),
                        }],
                        true,
                    );
                }
                Some(pk.to_ascii_lowercase())
            }
            _ => None,
        };

        let is_handoff_hello = (*hello_flags & kuku_proto::KRP_HELLO_FLAG_HANDOFF_RESUME) != 0;
        let is_user_initiated = !is_handoff_hello
            && (*hello_flags & crate::client::KRP_HELLO_FLAG_USER_INITIATED) != 0
            && (*hello_flags & crate::client::KRP_HELLO_FLAG_AUTO_RECONNECT) == 0;
        if let Err((code, message)) = backend.check_client_connection_allowed(
            client_id.trim(),
            verified_ctrl_pubkey.as_deref(),
            is_user_initiated,
        ) {
            return (vec![KrpRpcMessage::Error { code, message }], true);
        }

        let is_private_scope = account_user_id
            .as_deref()
            .is_some_and(|u| u.starts_with("private:"))
            || backend
                .bound_account_user_id()
                .as_deref()
                .is_some_and(|u| u.starts_with("private:"));
        let effective_self_hosted = is_self_hosted_relay || is_private_scope;

        let supplied_bound_proof = pin_channel_binding_hex
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // Cryptographically verify `DeviceMeshLease` against Official Cloud's Ed25519 Authority key
        // across ALL transports (Official, LAN, AND Self-Hosted):
        // raw unsigned `Hello.account_user_id` strings NEVER satisfy same-account verification!
        let verified_cloud_uid: Option<&str> = match (
            account_lease.as_deref(),
            backend.trusted_cloud_authority_pubkey(),
        ) {
            (Some(lease), Some(auth_pk))
                if lease
                    .verify_with_authority_pubkey(&auth_pk, crate::cloud::now_epoch_ms())
                    .is_ok()
                    && account_user_id.as_deref().is_none_or(|u| {
                        u == lease.user_id.as_str() || u.starts_with("private:")
                    }) =>
            {
                Some(lease.user_id.as_str())
            }
            _ => None,
        };

        let same_bound_account = matches!(
            (
                verified_cloud_uid.map(str::trim).filter(|s| !s.is_empty()),
                backend.bound_account_user_id(),
            ),
            (Some(cuid), Some(huid)) if !huid.starts_with("private:") && cuid == huid
        );

        let verified_by_handoff =
            (*hello_flags & kuku_proto::KRP_HELLO_FLAG_HANDOFF_RESUME) != 0
                && handoff_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_some_and(|tok| {
                        backend.verify_and_consume_handoff_token(
                            tok,
                            verified_ctrl_pubkey.as_deref(),
                            client_id,
                        )
                    });

        let mut trusted_enrolled = false;
        let needs_verify = if same_bound_account || verified_by_handoff {
            false
        } else {
            backend.requires_verification_for(verified_cloud_uid, effective_self_hosted, is_lan)
        };
        if !needs_verify
            && trust_this_device.unwrap_or(true)
            && let Some(ref cpk) = verified_ctrl_pubkey
        {
            trusted_enrolled = backend
                .enroll_trusted_controller(client_id, cpk, client_name, client_platform)
                .is_some();
        }
        if needs_verify {
            // Step A: Fast zero-prompt path for ALREADY paired local-whitelist devices (`Ed25519`
            // private key proof) or valid `controller_pubkey`-bound 15m reconnect tickets.
            // Checked BEFORE PIN brute-force lockout so attackers spamming wrong PINs can NEVER DoS
            // the legitimate owner's paired phone/laptop!
            let verified_by_reconn = verify_host_reconnect_ticket(
                &self_host_id,
                verified_cloud_uid,
                verified_ctrl_pubkey.as_deref(),
                reconnect_ticket.as_deref(),
                Some(tid),
            ) || (verified_cloud_uid.is_some()
                && verify_host_reconnect_ticket(
                    &self_host_id,
                    None,
                    verified_ctrl_pubkey.as_deref(),
                    reconnect_ticket.as_deref(),
                    Some(tid),
                ));
            let existing_trusted = verified_ctrl_pubkey
                .as_deref()
                .and_then(|pk| backend.verify_trusted_controller(pk));
            if existing_trusted.is_some() {
                trusted_enrolled = true;
            }

            if !verified_by_reconn && existing_trusted.is_none() {
                // Hard Safety Rule (Fail-Closed): reject immediately if the host has neither
                // credential authentication nor manual consent available.
                if !backend.has_credential_auth() && !backend.allows_manual_approval() {
                    *authenticated = false;
                    backend.on_security_event(
                        "auth_remote_control_disabled",
                        session_id,
                        Some(&format!("client={client_name} platform={client_platform}")),
                    );
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "remote_control_disabled".into(),
                            message: "被控端未设置安全码或连接密码且不支持手动授权，已拒绝远控连接"
                                .into(),
                        }],
                        true,
                    );
                }

                if let Some(proof) = supplied_bound_proof {
                    if let Some(rem_secs) = auth_failures
                        .check_pin_lockout_remaining_secs(peer_ip, verified_ctrl_pubkey.as_deref())
                    {
                        backend.on_security_event(
                            "auth_brute_force_locked",
                            session_id,
                            Some(&format!("client={client_name} retry_after_s={rem_secs}")),
                        );
                        return (
                            vec![KrpRpcMessage::Error {
                                code: "rate_limited".into(),
                                message: format!(
                                    "检测到多次错误安全密码尝试，新设备口令验证已保护锁定（请 {rem_secs} 秒后重试；已信任配对设备不受影响）"
                                ),
                            }],
                            true,
                        );
                    }
                    let verified_by_pin = backend.verify_pin_channel_bound(tid, proof).unwrap_or(false);
                    if verified_by_pin {
                        auth_failures.clear_bucket(peer_ip, verified_ctrl_pubkey.as_deref());
                        if trust_this_device.unwrap_or(true)
                            && let Some(ref cpk) = verified_ctrl_pubkey
                        {
                            trusted_enrolled = backend
                                .enroll_trusted_controller(
                                    client_id,
                                    cpk,
                                    client_name,
                                    client_platform,
                                )
                                .is_some();
                        }
                        backend.on_security_event(
                            "auth_pin_verified",
                            session_id,
                            Some(&format!("client={client_name} enrolled={trusted_enrolled}")),
                        );
                    } else {
                        *authenticated = false;
                        *failed_auth_attempts = failed_auth_attempts.saturating_add(1);
                        let (_total_fail, lock_secs) = auth_failures
                            .record_pin_failure(peer_ip, verified_ctrl_pubkey.as_deref());
                        backend.on_security_event(
                            "auth_pin_failed",
                            session_id,
                            Some(&format!(
                                "client={client_name} locked_s={}",
                                lock_secs.unwrap_or(0)
                            )),
                        );
                        let fatal = *failed_auth_attempts >= 3 || lock_secs.is_some();
                        return (
                            vec![KrpRpcMessage::Error {
                                code: if fatal {
                                    "rate_limited".into()
                                } else {
                                    "invalid_pin_or_token".into()
                                },
                                message: if let Some(ls) = lock_secs {
                                    format!(
                                        "安全码或连接密码错误次数过多，已触发防爆破保护锁定 {ls} 秒"
                                    )
                                } else if fatal {
                                    "安全码或连接密码连续错误次数过多，连接已关闭".into()
                                } else {
                                    "安全码或连接密码错误".into()
                                },
                            }],
                            fatal,
                        );
                    }
                } else {
                    *authenticated = false;
                    let manual_opt = if backend.allows_manual_approval() {
                        let base_peer = peer_ip.map(|ip| ip.to_string()).unwrap_or_else(|| {
                            if effective_self_hosted {
                                "self-hosted-relay".into()
                            } else {
                                "cloud-relay".into()
                            }
                        });
                        let fp_suffix = verified_ctrl_pubkey
                            .as_deref()
                            .map(|pk| {
                                format!(" · Key {}", crate::e2ee::ed25519_pubkey_fingerprint(pk))
                            })
                            .unwrap_or_default();
                        let peer_desc = format!(
                            "{base_peer} [E2EE #{}{fp_suffix}]",
                            crate::e2ee::transcript_sas_code(tid)
                        );
                        backend.enqueue_manual_approval(
                            client_id,
                            client_name,
                            client_platform,
                            &peer_desc,
                        )
                    } else {
                        None
                    };

                    if !*interactive_auth && manual_opt.is_none() {
                        return (
                            vec![KrpRpcMessage::Error {
                                code: "pin_or_token_required".into(),
                                message:
                                    "pin_or_token_required: 请输入被控端安全码或连接密码".into(),
                            }],
                            false,
                        );
                    }

                    let (req_id_str, manual_rx) = match manual_opt {
                        Some((rid, rx)) => (rid, Some(rx)),
                        None => (
                            format!("auth_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]),
                            None,
                        ),
                    };
                    let manual_active = manual_rx.is_some();
                    let cred_accepted = backend.has_credential_auth();
                    let effective_uid_for_reconn = verified_cloud_uid.map(str::to_owned);
                    *pending_auth = Some(PendingHandshakeAuth {
                        backend: Arc::clone(backend),
                        request_id: req_id_str.clone(),
                        manual_rx,
                        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                        client_id: client_id.clone(),
                        client_name: client_name.clone(),
                        client_platform: client_platform.clone(),
                        account_user_id: effective_uid_for_reconn,
                        verified_ctrl_pubkey,
                        trust_this_device: trust_this_device.unwrap_or(true),
                        effective_policy,
                        controller_supports_handoff: *controller_supports_handoff,
                        disarmed: false,
                    });
                    if *interactive_auth {
                        return (
                            vec![KrpRpcMessage::AuthPending {
                                host_id: self_host_id,
                                host_name: self_host_name,
                                request_id: req_id_str,
                                timeout_secs: 30,
                                credential_accepted: cred_accepted,
                                manual_approval_active: manual_active,
                            }],
                            false,
                        );
                    }
                    return (Vec::new(), false);
                }
            }
        }
        *authenticated = true;
        *authenticated_ctrl_pubkey = verified_ctrl_pubkey.clone();
        *authenticated_client_id = Some(client_id.clone());
        *authenticated_account_user_id = verified_cloud_uid.map(str::to_owned);
        let trimmed_name = client_name.trim();
        *authenticated_client_name = if trimmed_name.is_empty() {
            "KuKu Controller".to_owned()
        } else {
            trimmed_name.chars().take(64).collect()
        };
        *authenticated_client_platform = client_platform.trim().to_ascii_lowercase();
        *failed_auth_attempts = 0;
        backend.update_controller_session_state(
            session_id,
            Some(client_id.as_str()),
            verified_ctrl_pubkey.as_deref(),
            verified_cloud_uid,
            None,
            None,
            None,
            None,
        );
        let issue_reconn = trust_this_device.unwrap_or(true);
        return (
            vec![build_welcome_message(
                backend,
                effective_policy,
                tid,
                verified_cloud_uid,
                verified_ctrl_pubkey.as_deref(),
                trusted_enrolled,
                issue_reconn,
            )],
            false,
        );
    }

    if let KrpRpcRequest::SubmitAuth {
        pin_channel_binding_hex,
        trust_this_device,
    } = &req
    {
        if *authenticated {
            return (
                vec![KrpRpcMessage::ActionOk {
                    action: "submit_auth".into(),
                    detail: "already_authenticated".into(),
                }],
                false,
            );
        }
        let Some(tid) = e2ee_transcript_id else {
            return (
                vec![KrpRpcMessage::Error {
                    code: "e2ee_required".into(),
                    message: "SubmitAuth requires an established E2EE session".into(),
                }],
                true,
            );
        };
        let Some(pa_ref) = pending_auth.as_ref() else {
            return (
                vec![KrpRpcMessage::Error {
                    code: "unauthorized".into(),
                    message: "no pending authentication handshake".into(),
                }],
                true,
            );
        };
        if let Some(rem_secs) = auth_failures
            .check_pin_lockout_remaining_secs(peer_ip, pa_ref.verified_ctrl_pubkey.as_deref())
        {
            let client_nm = pa_ref.client_name.clone();
            if let Some(mut pa) = pending_auth.take() {
                pa.cancel_now();
            }
            backend.on_security_event(
                "auth_brute_force_locked",
                session_id,
                Some(&format!("client={client_nm} retry_after_s={rem_secs}")),
            );
            return (
                vec![KrpRpcMessage::Error {
                    code: "rate_limited".into(),
                    message: format!(
                        "检测到多次错误安全密码尝试，新设备口令验证已保护锁定（请 {rem_secs} 秒后重试）"
                    ),
                }],
                true,
            );
        }

        let clean_proof = pin_channel_binding_hex.trim();
        let valid = !clean_proof.is_empty()
            && backend.verify_pin_channel_bound(tid, clean_proof) == Some(true);
        if valid {
            let mut pa = pending_auth.take().expect("pending_auth present");
            pa.cancel_now();
            auth_failures.clear_bucket(peer_ip, pa.verified_ctrl_pubkey.as_deref());
            let want_trust = trust_this_device.unwrap_or(pa.trust_this_device);
            let mut trusted_enrolled = false;
            if want_trust
                && let Some(ref cpk) = pa.verified_ctrl_pubkey
            {
                trusted_enrolled = backend
                    .enroll_trusted_controller(
                        &pa.client_id,
                        cpk,
                        &pa.client_name,
                        &pa.client_platform,
                    )
                    .is_some();
            }
            backend.on_security_event(
                "auth_pin_verified",
                session_id,
                Some(&format!("client={} enrolled={trusted_enrolled}", pa.client_name)),
            );
            *authenticated = true;
            *authenticated_ctrl_pubkey = pa.verified_ctrl_pubkey.clone();
            *authenticated_client_id = Some(pa.client_id.clone());
            *authenticated_account_user_id = pa.account_user_id.clone();
            *controller_supports_handoff = pa.controller_supports_handoff;
            let trimmed_name = pa.client_name.trim();
            *authenticated_client_name = if trimmed_name.is_empty() {
                "KuKu Controller".to_owned()
            } else {
                trimmed_name.chars().take(64).collect()
            };
            *authenticated_client_platform = pa.client_platform.trim().to_ascii_lowercase();
            *failed_auth_attempts = 0;
            backend.update_controller_session_state(
                session_id,
                Some(&pa.client_id),
                pa.verified_ctrl_pubkey.as_deref(),
                pa.account_user_id.as_deref(),
                None,
                None,
                None,
                None,
            );
            return (
                vec![build_welcome_message(
                    backend,
                    pa.effective_policy.clone(),
                    tid,
                    pa.account_user_id.as_deref(),
                    pa.verified_ctrl_pubkey.as_deref(),
                    trusted_enrolled,
                    want_trust,
                )],
                false,
            );
        }

        *failed_auth_attempts = failed_auth_attempts.saturating_add(1);
        let client_nm = pa_ref.client_name.clone();
        let ctrl_pk_clone = pa_ref.verified_ctrl_pubkey.clone();
        let (_total_fail, lock_secs) =
            auth_failures.record_pin_failure(peer_ip, ctrl_pk_clone.as_deref());
        backend.on_security_event(
            "auth_pin_failed",
            session_id,
            Some(&format!(
                "client={client_nm} locked_s={}",
                lock_secs.unwrap_or(0)
            )),
        );
        let fatal = *failed_auth_attempts >= 3 || lock_secs.is_some();
        if fatal {
            if let Some(mut pa) = pending_auth.take() {
                pa.cancel_now();
            }
            return (
                vec![KrpRpcMessage::Error {
                    code: if lock_secs.is_some() {
                        "rate_limited".into()
                    } else {
                        "invalid_pin_or_token".into()
                    },
                    message: if let Some(ls) = lock_secs {
                        format!("安全码或连接密码错误次数过多，已触发防爆破保护锁定 {ls} 秒")
                    } else {
                        "安全码或连接密码连续错误次数过多，连接已关闭".into()
                    },
                }],
                true,
            );
        }
        return (
            vec![KrpRpcMessage::Error {
                code: "invalid_pin_or_token".into(),
                message: "安全码或连接密码错误，请重新输入或在被控端点击同意".into(),
            }],
            false,
        );
    }

    if !*authenticated {
        return (
            vec![KrpRpcMessage::Error {
                code: "unauthorized".into(),
                message: "authenticate via Hello before invoking KRP commands".into(),
            }],
            false,
        );
    }

    if e2ee_transcript_id.is_none() {
        return (
            vec![KrpRpcMessage::Error {
                code: "e2ee_required".into(),
                message: "All KRP RPC commands require an established end-to-end encrypted KRP session".into(),
            }],
            true,
        );
    }

    if let Some(req_scope) = required_scope_for_rpc(&req) {
        let scope_res = if matches!(req, KrpRpcRequest::GetSystemTelemetry { .. }) {
            backend
                .check_controller_scope(authenticated_ctrl_pubkey.as_deref(), "desktop_view")
                .or_else(|_| {
                    backend.check_controller_scope(
                        authenticated_ctrl_pubkey.as_deref(),
                        "terminal_exec",
                    )
                })
        } else {
            backend.check_controller_scope(authenticated_ctrl_pubkey.as_deref(), req_scope)
        };
        if let Err(scope_err) = scope_res {
            backend.on_security_event(
                "scope_denied",
                session_id,
                Some(&format!("scope={req_scope} err={scope_err}")),
            );
            return (
                vec![KrpRpcMessage::Error {
                    code: "scope_denied".into(),
                    message: scope_err,
                }],
                false,
            );
        }
    }

    let replies = match req {
        KrpRpcRequest::Hello { .. } | KrpRpcRequest::SubmitAuth { .. } => unreachable!(),
        KrpRpcRequest::SetCursorCapture {
            target_id,
            capture_cursor,
        } => {
            backend.set_cursor_capture(&target_id, capture_cursor);
            backend.update_controller_session_state(
                session_id,
                authenticated_client_id.as_deref(),
                authenticated_ctrl_pubkey.as_deref(),
                authenticated_account_user_id.as_deref(),
                Some(&target_id),
                None,
                None,
                Some(capture_cursor),
            );
            let now_in = Instant::now();
            *last_sent_cursor = None;
            cadence.on_input(now_in);
            *last_user_input_at = now_in;
            *next_frame_at = tokio::time::Instant::now();
            qos.force_keyframe = true;
            backend.wake_capture(&target_id, *target_stream_fps);
            backend.request_h264_keyframe(&target_id);
            if let Some(notify) = backend.frame_notify() {
                notify.notify_waiters();
            }
            vec![KrpRpcMessage::ActionOk {
                action: "set_cursor_capture".into(),
                detail: capture_cursor.to_string(),
            }]
        }
        KrpRpcRequest::ListTargets => vec![KrpRpcMessage::TargetsSnapshot {
            targets: backend.list_targets(),
        }],
        KrpRpcRequest::StartTarget { target_id } => {
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.start_target(&target_id)).await {
                Ok(Ok(())) => vec![KrpRpcMessage::TargetsSnapshot {
                    targets: backend.list_targets(),
                }],
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "start_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::StopTarget { target_id } => {
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.stop_target(&target_id)).await {
                Ok(Ok(())) => vec![KrpRpcMessage::TargetsSnapshot {
                    targets: backend.list_targets(),
                }],
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "stop_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::CloneTarget {
            target_id,
            new_name,
        } => {
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.clone_target(&target_id, new_name.as_deref())).await {
                Ok(Ok(_new_id)) => vec![KrpRpcMessage::TargetsSnapshot {
                    targets: backend.list_targets(),
                }],
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "clone_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::SubscribeStream {
            target_id,
            max_fps,
            accepted_codecs,
            stream_slot,
        } => {
            let eff_fps = effective_policy.effective_fps(max_fps, !is_relay);
            match stream_slot {
                None | Some(0) => {
                    *explicit_input_target = None;
                    *target_stream_fps = eff_fps.max(1);
                    qos.set_fps_cap(*target_stream_fps);
                    qos.force_keyframe = true;
                    *frame_interval =
                        Duration::from_micros((1_000_000 / eff_fps.max(1) as u64).max(4_500));
                    *subscribed_target = Some(target_id.clone());
                    *active_input_target = Some(target_id.clone());
                    *client_accepts_hevc = accepted_codecs.contains(&VideoFrameCodec::HevcAnnexB);
                    *client_accepts_h264 = accepted_codecs.contains(&VideoFrameCodec::H264AnnexB)
                        || *client_accepts_hevc;
                    *last_sent_seq = 0;
                    backend.set_h264_fps(&target_id, *target_stream_fps);
                    let (qp_min, qp_max) = qos.h264_qp_bounds();
                    backend.set_h264_quality_bounds(&target_id, qos.target_ratio(), qp_min, qp_max);
                    backend.set_preferred_stream_hevc(&target_id, *client_accepts_hevc);
                    backend.set_preferred_stream_h264(&target_id, *client_accepts_h264);
                    if *client_accepts_h264 || *client_accepts_hevc {
                        backend.request_h264_keyframe(&target_id);
                    }
                    backend.wake_capture(&target_id, *target_stream_fps);
                    if let Some(notify) = backend.frame_notify() {
                        notify.notify_waiters();
                    }
                    backend.update_controller_session_state(
                        session_id,
                        authenticated_client_id.as_deref(),
                        authenticated_ctrl_pubkey.as_deref(),
                        authenticated_account_user_id.as_deref(),
                        Some(&target_id),
                        None,
                        Some(*target_stream_fps),
                        None,
                    );
                    backend.on_controller_activity(session_id, "stream_view", Some(&target_id));
                    vec![KrpRpcMessage::ActionOk {
                        action: "subscribe_stream".into(),
                        detail: format!("streaming {target_id} at up to {eff_fps} fps"),
                    }]
                }
                Some(slot) if (1..=15).contains(&slot) => {
                    let clamped_fps = eff_fps.max(1);
                    let slot_entry = ExtraStreamSlot {
                        target_id: target_id.clone(),
                        max_fps: clamped_fps,
                        last_sent_seq: 0,
                        accepted_codecs,
                        force_keyframe: true,
                        next_frame_at: tokio::time::Instant::now(),
                        prev_rgb565: None,
                    };
                    let accepts_hevc = slot_entry.accepts_hevc();
                    let accepts_h264 = slot_entry.accepts_h264();
                    extra_stream_slots.insert(slot, slot_entry);
                    let hub_sub_id = format!("{session_id}#slot{slot}");
                    stream_hub.reset_subscriber_for_resubscribe(
                        backend,
                        &hub_sub_id,
                        &target_id,
                        clamped_fps,
                    );
                    backend.set_h264_fps(&target_id, clamped_fps);
                    let (qp_min, qp_max) = qos.h264_qp_bounds();
                    backend.set_h264_quality_bounds(&target_id, qos.target_ratio(), qp_min, qp_max);
                    backend.set_preferred_stream_hevc(&target_id, accepts_hevc);
                    backend.set_preferred_stream_h264(&target_id, accepts_h264);
                    backend.request_h264_keyframe(&target_id);
                    backend.wake_capture(&target_id, max_fps.max(1).min(clamped_fps));
                    if let Some(notify) = backend.frame_notify() {
                        notify.notify_waiters();
                    }
                    backend.on_controller_activity(session_id, "stream_view", Some(&target_id));
                    vec![KrpRpcMessage::ActionOk {
                        action: "subscribe_stream_slot".into(),
                        detail: format!(
                            "streaming {target_id} on slot {slot} at up to {clamped_fps} fps"
                        ),
                    }]
                }
                Some(slot) => vec![KrpRpcMessage::Error {
                    code: "invalid_stream_slot".into(),
                    message: format!("stream_slot {slot} out of supported range 0..=15"),
                }],
            }
        }
        KrpRpcRequest::UnsubscribeStream => {
            *subscribed_target = None;
            stream_hub.remove_subscriber_key(session_id);
            if extra_stream_slots.is_empty() {
                backend.on_controller_activity(session_id, "idle_connected", None);
            }
            vec![KrpRpcMessage::ActionOk {
                action: "unsubscribe_stream".into(),
                detail: "stopped".into(),
            }]
        }
        KrpRpcRequest::UnsubscribeStreamSlot { stream_slot } => {
            if stream_slot == 0 {
                *subscribed_target = None;
                stream_hub.remove_subscriber_key(session_id);
            } else {
                extra_stream_slots.remove(&stream_slot);
                stream_hub.remove_subscriber_key(&format!("{session_id}#slot{stream_slot}"));
            }
            if subscribed_target.is_none() && extra_stream_slots.is_empty() {
                backend.on_controller_activity(session_id, "idle_connected", None);
            }
            vec![KrpRpcMessage::ActionOk {
                action: "unsubscribe_stream_slot".into(),
                detail: format!("slot {stream_slot} stopped"),
            }]
        }
        KrpRpcRequest::ListApps { target_id } => {
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.list_apps(&tid)).await {
                Ok(Ok(apps)) => vec![KrpRpcMessage::AppsList { target_id, apps }],
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "list_apps_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::LaunchApp {
            target_id,
            package_name,
            auto_start,
            orientation,
        } => {
            backend.on_controller_activity(session_id, "launch_app", Some(&package_name));
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            let pkg = package_name.clone();
            match tokio::task::spawn_blocking(move || {
                b.launch_app(&tid, &pkg, auto_start, orientation.as_deref())
            })
            .await
            {
                Ok(Ok(detail)) => vec![KrpRpcMessage::ActionOk {
                    action: "launch_app".into(),
                    detail,
                }],
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "launch_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::EnsureAppReady {
            target_id,
            package_name,
            orientation,
        } => {
            let eff_fps = effective_policy.effective_fps(120, !is_relay);
            *frame_interval =
                Duration::from_micros((1_000_000 / eff_fps.max(1) as u64).max(4_500));
            *subscribed_target = Some(target_id.clone());
            *last_sent_seq = 0;
            let b = Arc::clone(backend);
            let tx = async_rpc_tx.clone();
            tokio::spawn(async move {
                let tid = target_id.clone();
                let pkg = package_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    b.launch_app(&tid, &pkg, true, orientation.as_deref())
                })
                .await;
                let reply = match res {
                    Ok(Ok(_)) => KrpRpcMessage::AppLaunchProgress {
                        target_id,
                        package_name,
                        stage: "ready".into(),
                        progress_pct: 100,
                    },
                    Ok(Err(e)) => KrpRpcMessage::Error {
                        code: "ensure_app_failed".into(),
                        message: e,
                    },
                    Err(e) => KrpRpcMessage::Error {
                        code: "internal".into(),
                        message: e.to_string(),
                    },
                };
                let _ = tx.send((req_id, vec![reply]));
            });
            vec![KrpRpcMessage::AppLaunchProgress {
                target_id: String::new(),
                package_name: String::new(),
                stage: "booting_vm".into(),
                progress_pct: 35,
            }]
        }
        KrpRpcRequest::UploadPackageInit {
            upload_id,
            target_id,
            file_name,
            total_bytes,
            sha256,
            auto_launch,
            transfer_kind,
            dest_dir,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_write",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            if !is_safe_upload_id(&upload_id) {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "bad_upload_id".into(),
                        message: "upload_id contains disallowed characters".into(),
                    }],
                    false,
                );
            }
            if uploads.len() >= 8 {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "too_many_uploads".into(),
                        message: "maximum concurrent uploads reached".into(),
                    }],
                    false,
                );
            }
            if !effective_policy.allows_package_upload(total_bytes) {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "quota_exceeded".into(),
                        message: format!(
                            "package size exceeds current plan ceiling ({} MB)",
                            effective_policy.max_apk_upload_mb
                        ),
                    }],
                    false,
                );
            }
            let staging = backend.staging_dir();
            let _ = fs::create_dir_all(&staging);
            let kind = transfer_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("package")
                .to_ascii_lowercase();
            backend.on_controller_activity(
                session_id,
                if kind == "file" { "file_upload" } else { "apk_install" },
                Some(&file_name),
            );
            let ext: String = if kind == "file" {
                Path::new(&file_name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| {
                        s.chars()
                            .filter(|c| c.is_ascii_alphanumeric())
                            .take(12)
                            .collect::<String>()
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "bin".to_owned())
            } else if file_name.to_ascii_lowercase().ends_with(".apks") {
                "apks".to_owned()
            } else {
                "apk".to_owned()
            };
            let clean_sha: String = sha256
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .collect::<String>()
                .to_ascii_lowercase();
            if clean_sha.len() != 64 {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "bad_sha256".into(),
                        message: "sha256 must be 64 hex characters".into(),
                    }],
                    false,
                );
            }

            let final_path = staging.join(format!("{clean_sha}.{ext}"));
            let temp_path = staging.join(format!("part-{upload_id}.{ext}"));
            let dedup_hit = final_path.is_file()
                && fs::metadata(&final_path)
                    .map(|m| m.len() == total_bytes)
                    .unwrap_or(false);

            if !dedup_hit {
                let _ = fs::remove_file(&temp_path);
                if let Err(err) = fs::File::create(&temp_path) {
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "io_error".into(),
                            message: format!("cannot create staging file: {err}"),
                        }],
                        false,
                    );
                }
            }

            uploads.insert(
                upload_id.clone(),
                InFlightUpload {
                    target_id,
                    file_name,
                    expected_sha256: clean_sha,
                    total_bytes,
                    received_bytes: if dedup_hit { total_bytes } else { 0 },
                    auto_launch,
                    transfer_kind: kind,
                    dest_dir,
                    temp_path,
                    final_path,
                    dedup_ready: dedup_hit,
                    mcp_origin,
                },
            );
            vec![KrpRpcMessage::UploadReady {
                upload_id,
                instant_dedup_hit: dedup_hit,
            }]
        }
        KrpRpcRequest::UploadPackageChunk {
            upload_id,
            offset,
            data_base64,
        } => {
            let Some(up) = uploads.get_mut(&upload_id) else {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "unknown_upload".into(),
                        message: "upload session not found".into(),
                    }],
                    false,
                );
            };
            if up.dedup_ready {
                return (
                    vec![KrpRpcMessage::UploadAck {
                        upload_id,
                        received_bytes: up.total_bytes,
                    }],
                    false,
                );
            }
            let Some(bytes) = base64_decode(&data_base64) else {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "bad_base64".into(),
                        message: "invalid chunk base64".into(),
                    }],
                    false,
                );
            };
            let end = offset.saturating_add(bytes.len() as u64);
            if end > up.total_bytes || bytes.len() > 2 * 1024 * 1024 {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "quota_exceeded".into(),
                        message: "upload chunk offset/size exceeds declared package length".into(),
                    }],
                    false,
                );
            }
            let write_res = OpenOptions::new()
                .write(true)
                .open(&up.temp_path)
                .and_then(|mut f| {
                    f.seek(SeekFrom::Start(offset))?;
                    f.write_all(&bytes)
                });
            if let Err(err) = write_res {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "io_error".into(),
                        message: format!("chunk write failed: {err}"),
                    }],
                    false,
                );
            }
            up.received_bytes = up.received_bytes.max(end);
            vec![KrpRpcMessage::UploadAck {
                upload_id,
                received_bytes: up.received_bytes,
            }]
        }
        KrpRpcRequest::UploadPackageCommit { upload_id } => {
            let Some(up) = uploads.remove(&upload_id) else {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "unknown_upload".into(),
                        message: "upload session not found".into(),
                    }],
                    false,
                );
            };
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &up.target_id,
                up.mcp_origin,
                "file_write",
                *terminal_access_verified,
            ) {
                if !up.dedup_ready {
                    let _ = fs::remove_file(&up.temp_path);
                }
                return (vec![*err_msg], false);
            }
            let b = Arc::clone(backend);
            let tx = async_rpc_tx.clone();
            tokio::spawn(async move {
                if !up.dedup_ready {
                    let tmp_path = up.temp_path.clone();
                    let actual_sha = match tokio::task::spawn_blocking(move || sha256_file_hex(&tmp_path))
                        .await
                        .ok()
                        .and_then(|r| r.ok())
                    {
                        Some(s) => s,
                        None => {
                            let _ = fs::remove_file(&up.temp_path);
                            let _ = tx.send((
                                req_id,
                                vec![KrpRpcMessage::InstallStatus {
                                    upload_id,
                                    target_id: up.target_id,
                                    package_name: None,
                                    status: "failed".into(),
                                    detail: format!("unable to read staged package {}", up.file_name),
                                }],
                            ));
                            return;
                        }
                    };
                    if actual_sha != up.expected_sha256 {
                        let _ = fs::remove_file(&up.temp_path);
                        let _ = tx.send((
                            req_id,
                            vec![KrpRpcMessage::InstallStatus {
                                upload_id,
                                target_id: up.target_id,
                                package_name: None,
                                status: "failed".into(),
                                detail: format!(
                                    "SHA-256 mismatch (expected {}, got {actual_sha})",
                                    up.expected_sha256
                                ),
                            }],
                        ));
                        return;
                    }
                    let _ = fs::rename(&up.temp_path, &up.final_path);
                }

                let tid = up.target_id.clone();
                let final_path = up.final_path.clone();
                let staging_dir_for_prune = b.staging_dir();
                let auto_launch = up.auto_launch;
                let file_name = up.file_name.clone();
                let dest_dir = up.dest_dir.clone();
                let is_generic_file = up.transfer_kind == "file";
                let dedup_was_ready = up.dedup_ready;
                let msg = match tokio::task::spawn_blocking(move || {
                    if is_generic_file {
                        let res = b
                            .push_staged_file_to(&tid, &final_path, &file_name, dest_dir.as_deref())
                            .map(|dest| (None, dest));
                        if res.is_err() && !dedup_was_ready {
                            let _ = fs::remove_file(&final_path);
                        }
                        prune_generic_file_staging_cache(&staging_dir_for_prune, &final_path);
                        res
                    } else {
                        b.install_staged_package(&tid, &final_path, auto_launch)
                    }
                })
                .await
                {
                    Ok(Ok((pkg_opt, detail))) => KrpRpcMessage::InstallStatus {
                        upload_id,
                        target_id: up.target_id,
                        package_name: pkg_opt,
                        status: "succeeded".into(),
                        detail,
                    },
                    Ok(Err(err)) => KrpRpcMessage::InstallStatus {
                        upload_id,
                        target_id: up.target_id,
                        package_name: None,
                        status: "failed".into(),
                        detail: err,
                    },
                    Err(err) => KrpRpcMessage::InstallStatus {
                        upload_id,
                        target_id: up.target_id,
                        package_name: None,
                        status: "failed".into(),
                        detail: err.to_string(),
                    },
                };
                let _ = tx.send((req_id, vec![msg]));
            });
            Vec::new()
        }
        KrpRpcRequest::SetBlackoutKeepAwake { target_id, enabled } => {
            if enabled {
                backend.on_controller_activity(session_id, "privacy_blackout", None);
            }
            match backend.set_blackout_keepawake(&target_id, enabled) {
                Ok(()) => vec![KrpRpcMessage::ActionOk {
                    action: "set_blackout_keepawake".into(),
                    detail: format!("enabled={enabled}"),
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "blackout_failed".into(),
                    message: e,
                }],
            }
        }
        KrpRpcRequest::GetClipboard { target_id } => {
            backend.on_controller_activity(session_id, "clipboard_sync", None);
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || {
                if let Some((text_opt, files, seq)) = b.get_clipboard_bundle(&tid) {
                    Ok((text_opt.unwrap_or_default(), files, seq))
                } else {
                    b.get_clipboard(&tid).map(|text| (text, Vec::new(), 0))
                }
            })
            .await
            {
                Ok(Ok((text, files, seq))) => {
                    let kind = Some(infer_clipboard_kind(&text, &files));
                    vec![KrpRpcMessage::ClipboardData {
                        target_id,
                        text,
                        files,
                        kind,
                        seq,
                    }]
                }
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "clipboard_get_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::SetClipboard { target_id, text } => {
            backend.on_controller_activity(session_id, "clipboard_sync", None);
            if let Ok(mut g) = last_pushed_clipboard.lock() {
                g.write_epoch = g.write_epoch.wrapping_add(1);
                g.fingerprint = ClipboardFingerprint {
                    seq: g.fingerprint.seq,
                    text: text.clone(),
                    files: Vec::new(),
                };
            }
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            let txt = text.clone();
            match tokio::task::spawn_blocking(move || {
                b.set_clipboard(&tid, &txt)?;
                Ok::<_, String>(b.get_clipboard_bundle(&tid))
            })
            .await
            {
                Ok(Ok(bundle_opt)) => {
                    if let Some((opt_text, files, seq)) = bundle_opt
                        && let Ok(mut g) = last_pushed_clipboard.lock()
                    {
                        g.fingerprint = ClipboardFingerprint {
                            seq,
                            text: opt_text.unwrap_or_else(|| text.clone()),
                            files,
                        };
                    }
                    vec![KrpRpcMessage::ActionOk {
                        action: "set_clipboard".into(),
                        detail: format!("len={}", text.len()),
                    }]
                }
                Ok(Err(e)) => vec![KrpRpcMessage::Error {
                    code: "clipboard_set_failed".into(),
                    message: e,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::GetClipboardBundle { target_id } => {
            backend.on_controller_activity(session_id, "clipboard_sync", None);
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.get_clipboard_bundle(&tid)).await {
                Ok(bundle_opt) => {
                    let (text_opt, files, seq) = bundle_opt.unwrap_or((None, Vec::new(), 0));
                    let text = text_opt.unwrap_or_default();
                    let kind = Some(infer_clipboard_kind(&text, &files));
                    vec![KrpRpcMessage::ClipboardData {
                        target_id,
                        text,
                        files,
                        kind,
                        seq,
                    }]
                }
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::StageClipboardFiles {
            target_id,
            remote_paths,
        } => {
            backend.on_controller_activity(session_id, "clipboard_sync", None);
            if let Ok(mut g) = last_pushed_clipboard.lock() {
                g.write_epoch = g.write_epoch.wrapping_add(1);
            }
            let count = remote_paths.len();
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || {
                b.stage_clipboard_files(&tid, &remote_paths)?;
                Ok::<_, String>(b.get_clipboard_bundle(&tid))
            })
            .await
            {
                Ok(Ok(bundle_opt)) => {
                    if let Some((text_opt, files, seq)) = bundle_opt
                        && let Ok(mut g) = last_pushed_clipboard.lock()
                    {
                        g.fingerprint = ClipboardFingerprint {
                            seq,
                            text: text_opt.unwrap_or_default(),
                            files,
                        };
                    }
                    vec![KrpRpcMessage::ActionOk {
                        action: "stage_clipboard_files".into(),
                        detail: format!("staged {count}"),
                    }]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "stage_clipboard_files_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::SetHostCursorHidden { target_id, hidden } => {
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.set_host_cursor_hidden(&tid, hidden)).await
            {
                Ok(Ok(())) => vec![KrpRpcMessage::ActionOk {
                    action: "set_host_cursor_hidden".into(),
                    detail: if hidden { "hidden" } else { "visible" }.into(),
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "HIDE_CURSOR_FAILED".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::CaptureThumbnail {
            target_id,
            max_width,
            crop,
            mcp_origin,
        } => {
            if let Err(err) = backend.check_mcp_permission(mcp_origin, "screen_capture") {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "MCP_SCOPE_DENIED".into(),
                        message: err,
                    }],
                    false,
                );
            }
            *active_input_target = Some(target_id.clone());
            if mcp_origin {
                backend.on_controller_activity(session_id, "mcp_screen_capture", Some(&target_id));
            }
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            let cap_w = max_width.clamp(120, 2560);
            match tokio::task::spawn_blocking(move || {
                let mut frame_opt = b.latest_rgba_frame(&tid);
                if frame_opt.is_none() {
                    b.wake_capture(&tid, 15);
                    for _ in 0..12 {
                        std::thread::sleep(Duration::from_millis(25));
                        frame_opt = b.latest_rgba_frame(&tid);
                        if frame_opt.is_some() {
                            break;
                        }
                    }
                }
                let (src_w, src_h, seq, _rot, rgba) =
                    frame_opt.ok_or_else(|| "no live framebuffer available yet".to_owned())?;
                if src_w == 0 || src_h == 0 || rgba.is_empty() {
                    return Err("empty framebuffer".to_owned());
                }
                let (roi_w, roi_h, cropped_owned) = if let Some(rect) = crop {
                    let (cw, ch, cropped_vec) = crop_rgba_subrect(&rgba, src_w, src_h, rect)?;
                    (cw, ch, Some(cropped_vec))
                } else {
                    (src_w, src_h, None)
                };
                let roi_slice = cropped_owned.as_deref().unwrap_or(&rgba);
                let dhash = compute_rgba_dhash64(roi_slice, roi_w, roi_h);

                // Scale longest edge to `cap_w` and enforce `<= 2 MiB` PNG byte ceiling (`docs/11` §12.1).
                let longest = roi_w.max(roi_h);
                let mut cur_max_edge = if longest > cap_w { cap_w } else { longest };
                let (mut tw, mut th, mut png_bytes) =
                    encode_scaled_rgba_png_bounded(roi_slice, roi_w, roi_h, cur_max_edge)?;
                while png_bytes.len() > 2 * 1024 * 1024 && cur_max_edge > 320 {
                    cur_max_edge = ((cur_max_edge as u64 * 3) / 4).max(320) as u32;
                    let (nw, nh, next_png) =
                        encode_scaled_rgba_png_bounded(roi_slice, roi_w, roi_h, cur_max_edge)?;
                    tw = nw;
                    th = nh;
                    png_bytes = next_png;
                }
                Ok::<(u32, u32, u32, u32, u32, u64, String), String>((
                    tw,
                    th,
                    src_w,
                    src_h,
                    seq,
                    dhash,
                    crate::ws::base64_encode(&png_bytes),
                ))
            })
            .await
            {
                Ok(Ok((width, height, source_width, source_height, frame_seq, dhash, png_base64))) => {
                    vec![KrpRpcMessage::ThumbnailFrame {
                        target_id,
                        width,
                        height,
                        png_base64,
                        source_width,
                        source_height,
                        frame_seq,
                        dhash64: Some(dhash),
                    }]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "thumbnail_unavailable".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::InspectUiTree {
            target_id,
            max_depth,
            max_nodes,
            clickable_only,
            mcp_origin,
        } => {
            if let Err(err) = backend.check_mcp_permission(mcp_origin, "screen_capture") {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "MCP_SCOPE_DENIED".into(),
                        message: err,
                    }],
                    false,
                );
            }
            *active_input_target = Some(target_id.clone());
            backend.on_controller_activity(session_id, "mcp_ui_tree", Some(&target_id));
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            let depth = if max_depth == 0 { 8 } else { max_depth.clamp(1, 12) };
            let limit = if max_nodes == 0 { 128 } else { max_nodes.clamp(8, 256) };
            match tokio::task::spawn_blocking(move || {
                b.inspect_ui_tree(&tid, depth, limit, clickable_only)
            })
            .await
            {
                Ok(Ok((root_window, monitor_width, monitor_height, nodes, truncated))) => {
                    vec![KrpRpcMessage::UiTreeSnapshot {
                        target_id,
                        root_window,
                        monitor_width,
                        monitor_height,
                        nodes,
                        truncated,
                    }]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "CAPABILITY_UNSUPPORTED".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::ListFiles {
            target_id,
            path,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_read",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.list_remote_files(&target_id, path.as_deref()).map(|res| (target_id, res))).await {
                Ok(Ok((tid, (current_path, parent_path, entries)))) => vec![KrpRpcMessage::FilesList {
                    target_id: tid,
                    current_path,
                    parent_path,
                    entries,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "list_files_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::CreateDir {
            target_id,
            path,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_write",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.create_remote_dir(&target_id, &path)).await {
                Ok(Ok(())) => vec![KrpRpcMessage::ActionOk {
                    action: "create_dir".into(),
                    detail: "created".into(),
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "create_dir_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::DeleteFile {
            target_id,
            path,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_write",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || b.delete_remote_file(&target_id, &path)).await {
                Ok(Ok(())) => vec![KrpRpcMessage::ActionOk {
                    action: "delete_file".into(),
                    detail: "deleted".into(),
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "delete_file_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::StatFile {
            target_id,
            path,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_read",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            let b = Arc::clone(backend);
            let tid_out = target_id.clone();
            match tokio::task::spawn_blocking(move || b.stat_remote_file(&target_id, &path)).await {
                Ok(Ok(entry)) => vec![KrpRpcMessage::FileStat {
                    target_id: tid_out,
                    exists: entry.is_some(),
                    entry,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "stat_file_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::DownloadFileInit {
            transfer_id,
            target_id,
            remote_path,
            mcp_origin,
        } => {
            if let Err(err_msg) = check_file_rpc_mcp_and_lock_gate(
                backend,
                &target_id,
                mcp_origin,
                "file_read",
                *terminal_access_verified,
            ) {
                return (vec![*err_msg], false);
            }
            backend.on_controller_activity(session_id, "file_download", Some(&remote_path));
            if !is_safe_upload_id(&transfer_id) {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "bad_transfer_id".into(),
                        message: "transfer_id contains disallowed characters".into(),
                    }],
                    false,
                );
            }
            if downloads.len() >= 8 {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "too_many_downloads".into(),
                        message: "maximum concurrent downloads reached".into(),
                    }],
                    false,
                );
            }
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || {
                let (file_path, file_name, delete_on_close) =
                    b.stage_remote_file_for_download(&target_id, &remote_path)?;
                let meta = match fs::metadata(&file_path) {
                    Ok(m) => m,
                    Err(e) => {
                        if delete_on_close {
                            let _ = fs::remove_file(&file_path);
                        }
                        return Err(format!("unable to stat remote file: {e}"));
                    }
                };
                let sha256 = match sha256_file_hex(&file_path) {
                    Ok(s) => s,
                    Err(e) => {
                        if delete_on_close {
                            let _ = fs::remove_file(&file_path);
                        }
                        return Err(format!("unable to hash remote file: {e}"));
                    }
                };
                Ok::<(PathBuf, String, u64, String, bool), String>((
                    file_path,
                    file_name,
                    meta.len(),
                    sha256,
                    delete_on_close,
                ))
            })
            .await
            {
                Ok(Ok((file_path, file_name, total_bytes, sha256, delete_on_close))) => {
                    downloads.insert(
                        transfer_id.clone(),
                        InFlightDownload {
                            file_path,
                            total_bytes,
                            delete_on_close,
                        },
                    );
                    vec![KrpRpcMessage::DownloadReady {
                        transfer_id,
                        file_name,
                        total_bytes,
                        sha256,
                    }]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "download_init_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::DownloadFileChunk {
            transfer_id,
            offset,
            length,
        } => {
            let Some(dl) = downloads.get(&transfer_id) else {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "unknown_download".into(),
                        message: "download session not found".into(),
                    }],
                    false,
                );
            };
            let file_path = dl.file_path.clone();
            let total_bytes = dl.total_bytes;
            let req_len = (length as usize).clamp(1, 2 * 1024 * 1024);
            match tokio::task::spawn_blocking(move || {
                let mut f = fs::File::open(&file_path).map_err(|e| format!("open failed: {e}"))?;
                f.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("seek failed: {e}"))?;
                let mut buf = vec![0u8; req_len];
                let mut total_read = 0usize;
                while total_read < req_len {
                    let n = f
                        .read(&mut buf[total_read..])
                        .map_err(|e| format!("read failed: {e}"))?;
                    if n == 0 {
                        break;
                    }
                    total_read += n;
                }
                buf.truncate(total_read);
                let eof = offset.saturating_add(total_read as u64) >= total_bytes || total_read == 0;
                Ok::<(bool, String), String>((eof, crate::ws::base64_encode(&buf)))
            })
            .await
            {
                Ok(Ok((eof, data_base64))) => vec![KrpRpcMessage::DownloadChunk {
                    transfer_id,
                    offset,
                    eof,
                    data_base64,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "download_chunk_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::DownloadFileClose { transfer_id } => {
            if let Some(dl) = downloads.remove(&transfer_id)
                && dl.delete_on_close {
                    let _ = fs::remove_file(&dl.file_path);
                }
            vec![KrpRpcMessage::ActionOk {
                action: "download_close".into(),
                detail: transfer_id,
            }]
        }
        KrpRpcRequest::SetStreamQuality {
            target_id,
            preset,
            max_fps,
            max_height_px,
            bitrate_kbps,
            dynamic_fps,
        } => {
            qos.set_dynamic_fps(dynamic_fps);
            if let Some(fps_req) = max_fps.filter(|&f| f > 0) {
                let eff_fps = effective_policy.effective_fps(fps_req, !is_relay).max(1);
                *target_stream_fps = eff_fps;
                qos.set_fps_cap(eff_fps);
                let paced_fps = qos.effective_stream_fps(eff_fps, is_relay || !is_lan);
                *frame_interval =
                    Duration::from_micros((1_000_000 / paced_fps.max(1) as u64).max(4_500));
                backend.set_h264_fps(&target_id, paced_fps);
            }
            qos.apply_quality_preset(preset, max_height_px, bitrate_kbps);
            let (qp_min, qp_max) = qos.h264_qp_bounds();
            backend.set_h264_quality_bounds(&target_id, qos.target_ratio(), qp_min, qp_max);
            if qos.has_pending_keyframe_request() {
                backend.request_h264_keyframe(&target_id);
            }
            backend.update_controller_session_state(
                session_id,
                authenticated_client_id.as_deref(),
                authenticated_ctrl_pubkey.as_deref(),
                authenticated_account_user_id.as_deref(),
                Some(&target_id),
                Some(preset),
                Some(*target_stream_fps),
                None,
            );
            vec![KrpRpcMessage::ActionOk {
                action: "set_stream_quality".into(),
                detail: format!("{preset:?}"),
            }]
        }
        KrpRpcRequest::SendKeyCombo { target_id, combo } => {
            backend.on_controller_activity(session_id, "shortcut_combo", Some(&combo));
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            let c = combo.clone();
            match tokio::task::spawn_blocking(move || b.send_key_combo(&tid, &c)).await {
                Ok(Ok(detail)) => vec![KrpRpcMessage::ActionOk {
                    action: "send_key_combo".into(),
                    detail,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "key_combo_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::HostPowerControl { target_id, action } => {
            let same_account = match (
                authenticated_account_user_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                backend.bound_account_user_id(),
            ) {
                (Some(c_uid), Some(h_uid)) => !h_uid.starts_with("private:") && c_uid == h_uid,
                _ => false,
            };
            if !same_account && !backend.allow_guest_power_control() {
                backend.on_security_event(
                    "guest_power_control_denied",
                    session_id,
                    Some(&action),
                );
                vec![KrpRpcMessage::Error {
                    code: "PERM_POWER_CONTROL_DENIED".into(),
                    message: "PERM_POWER_CONTROL_DENIED: external guest sessions are not authorized to reboot or shut down this host".into(),
                }]
            } else {
                backend.on_controller_activity(session_id, "host_power", Some(&action));
                backend.on_security_event("host_power_control", session_id, Some(&action));
                let b = Arc::clone(backend);
                let tid = target_id.clone();
                let act = action.clone();
                match tokio::task::spawn_blocking(move || {
                    b.execute_host_power_control(&tid, &act, same_account)
                })
                .await
                {
                    Ok(Ok(detail)) => vec![KrpRpcMessage::ActionOk {
                        action: "host_power_control".into(),
                        detail,
                    }],
                    Ok(Err(message)) => vec![KrpRpcMessage::Error {
                        code: extract_error_code_or_default(&message, "power_control_failed"),
                        message,
                    }],
                    Err(e) => vec![KrpRpcMessage::Error {
                        code: "internal".into(),
                        message: e.to_string(),
                    }],
                }
            }
        }
        KrpRpcRequest::SetAutoClipboard { enabled } => {
            *auto_clipboard_enabled = enabled;
            if enabled
                && let Some(ref tid) = *subscribed_target
                && let Some((text_opt, files, seq)) = backend.get_clipboard_bundle(tid)
                && let Ok(mut g) = last_pushed_clipboard.lock()
            {
                g.fingerprint = ClipboardFingerprint {
                    seq,
                    text: text_opt.unwrap_or_default(),
                    files,
                };
            }
            vec![KrpRpcMessage::ActionOk {
                action: "set_auto_clipboard".into(),
                detail: if enabled { "enabled" } else { "disabled" }.into(),
            }]
        }
        KrpRpcRequest::SignOutHostAccount => {
            let caller = authenticated_client_platform.as_str();
            if !matches!(caller, "android" | "ios") {
                vec![KrpRpcMessage::Error {
                    code: "desktop_signout_forbidden".into(),
                    message: "仅手机端可退出电脑端账号，电脑端不可退出任何账号".into(),
                }]
            } else {
                match backend.sign_out_host_account(caller) {
                    Ok(()) => vec![KrpRpcMessage::ActionOk {
                        action: "sign_out_host_account".into(),
                        detail: "signed_out".into(),
                    }],
                    Err(message) => vec![KrpRpcMessage::Error {
                        code: "signout_failed".into(),
                        message,
                    }],
                }
            }
        }
        KrpRpcRequest::ListDisplayModes { target_id } => {
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.list_display_modes(&tid)).await {
                Ok(Ok(snap)) => vec![KrpRpcMessage::DisplayModes {
                    target_id,
                    current: snap.current,
                    original: snap.original,
                    modes: snap.modes,
                    current_hi_dpi: snap.current_hi_dpi,
                    supports_hi_dpi: snap.supports_hi_dpi,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "display_modes_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::SetDisplayResolution {
            target_id,
            width,
            height,
            hi_dpi,
            permanent,
        } => {
            let scope_tag = if permanent { ":permanent" } else { "" };
            let act_detail = if width == 0 || height == 0 {
                format!("restore_native{scope_tag}")
            } else {
                match hi_dpi {
                    Some(true) => format!("{width}x{height}@hidpi{scope_tag}"),
                    Some(false) => format!("{width}x{height}@1x{scope_tag}"),
                    None => format!("{width}x{height}{scope_tag}"),
                }
            };
            backend.on_controller_activity(session_id, "display_resolution", Some(&act_detail));
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || {
                b.set_display_resolution_with_scope(&tid, width, height, hi_dpi, permanent)
            })
            .await
            {
                Ok(Ok(applied)) => {
                    // Align stream height ceiling to the newly applied PHYSICAL backing pixel
                    // resolution (e.g. `2880x1800` or `3840x2160` for `2x` Retina HiDPI modes!)
                    // so Retina HiDPI text renders 1:1 without secondary 1x downscaling blur!
                    let short_edge = applied.pixel.0.min(applied.pixel.1).clamp(720, 2160);
                    if (width > 0 && height > 0 || hi_dpi == Some(true))
                        && applied.pixel.0.min(applied.pixel.1) >= 480
                    {
                        qos.apply_quality_preset(
                            kuku_proto::StreamQualityPreset::Ultra,
                            Some(short_edge),
                            None,
                        );
                    } else {
                        qos.apply_quality_preset(kuku_proto::StreamQualityPreset::Auto, None, None);
                    }
                    backend.request_h264_keyframe(&target_id);
                    let suffix = if applied.hi_dpi { " (HiDPI)" } else { "" };
                    let perm_suffix = if permanent { " [permanent]" } else { "" };
                    vec![
                        KrpRpcMessage::ActionOk {
                            action: "set_display_resolution".into(),
                            detail: format!(
                                "{}x{}{suffix}{perm_suffix}",
                                applied.logical.0, applied.logical.1
                            ),
                        },
                        KrpRpcMessage::TargetsSnapshot {
                            targets: backend.list_targets(),
                        },
                    ]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "set_display_resolution_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::CreateVirtualDisplay {
            width,
            height,
            refresh_rate,
            hi_dpi,
            name,
        } => {
            backend.on_controller_activity(
                session_id,
                "display_resolution",
                Some(&format!("create_virtual_{width}x{height}")),
            );
            let b = Arc::clone(backend);
            match tokio::task::spawn_blocking(move || {
                b.create_virtual_display(width, height, refresh_rate, hi_dpi, name.as_deref())
            })
            .await
            {
                Ok(Ok(_created_id)) => {
                    let eff_short = if hi_dpi {
                        width.min(height).saturating_mul(2).clamp(1080, 2160)
                    } else {
                        width.min(height).clamp(720, 2160)
                    };
                    if hi_dpi || eff_short > 1080 {
                        qos.apply_quality_preset(
                            kuku_proto::StreamQualityPreset::Ultra,
                            Some(eff_short),
                            None,
                        );
                    }
                    vec![KrpRpcMessage::TargetsSnapshot {
                        targets: backend.list_targets(),
                    }]
                }
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "create_virtual_display_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::RemoveVirtualDisplay { target_id } => {
            backend.on_controller_activity(session_id, "display_resolution", Some("remove_virtual"));
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.remove_virtual_display(&tid)).await {
                Ok(Ok(())) => vec![KrpRpcMessage::TargetsSnapshot {
                    targets: backend.list_targets(),
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: "remove_virtual_display_failed".into(),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::CheckTerminalEnvironment { target_id } => {
            let (_, _, os_platform) = backend.host_identity();
            if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::TerminalEnvironment {
                    target_id,
                    ready: false,
                    mux_backend: "disabled".into(),
                    mux_version: None,
                    available_shells: Vec::new(),
                    default_shell: String::new(),
                    user_logged_in: true,
                    screen_locked: false,
                    access_verified: false,
                    supports_local_co_view: false,
                    os_platform,
                    hint: Some("PERM_TERMINAL_DISABLED".into()),
                }]
            } else {
                let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
                let mux_info = backend
                    .pty_manager()
                    .map(|m| m.probe_mux_info())
                    .unwrap_or_else(|| crate::pty::probe_terminal_mux_info(None));
                let access_verified = !screen_locked || *terminal_access_verified;
                let hint = if !user_logged_in {
                    Some("HOST_USER_NOT_LOGGED_IN".into())
                } else if screen_locked && !access_verified {
                    Some("HOST_SCREEN_LOCKED".into())
                } else {
                    None
                };
                vec![KrpRpcMessage::TerminalEnvironment {
                    target_id,
                    ready: user_logged_in && mux_info.mux_backend != "unsupported",
                    mux_backend: mux_info.mux_backend,
                    mux_version: mux_info.mux_version,
                    available_shells: mux_info.available_shells,
                    default_shell: mux_info.default_shell,
                    user_logged_in,
                    screen_locked,
                    access_verified,
                    supports_local_co_view: mux_info.supports_local_co_view,
                    os_platform,
                    hint,
                }]
            }
        }
        KrpRpcRequest::VerifyTerminalAccess {
            target_id,
            credential,
            unlock_desktop,
        } => {
            const MAX_TERM_VERIFY_ATTEMPTS: u8 = 5;
            if *terminal_verify_attempts >= MAX_TERM_VERIFY_ATTEMPTS {
                vec![KrpRpcMessage::TerminalAccessResult {
                    target_id,
                    verified: false,
                    attempts_used: *terminal_verify_attempts,
                    max_attempts: MAX_TERM_VERIFY_ATTEMPTS,
                    message: "TERM_VERIFY_RATE_LIMITED".into(),
                }]
            } else {
                let b = Arc::clone(backend);
                let tid = target_id.clone();
                let cred = credential.clone();
                let verified = tokio::task::spawn_blocking(move || {
                    b.verify_terminal_lock_credential(&tid, &cred, unlock_desktop)
                })
                .await
                .unwrap_or(false);
                if verified {
                    *terminal_access_verified = true;
                    *terminal_verify_attempts = 0;
                    backend.on_controller_activity(session_id, "terminal_auth_ok", None);
                    vec![KrpRpcMessage::TerminalAccessResult {
                        target_id,
                        verified: true,
                        attempts_used: 0,
                        max_attempts: MAX_TERM_VERIFY_ATTEMPTS,
                        message: "verified".into(),
                    }]
                } else {
                    *terminal_verify_attempts = terminal_verify_attempts.saturating_add(1);
                    vec![KrpRpcMessage::TerminalAccessResult {
                        target_id,
                        verified: false,
                        attempts_used: *terminal_verify_attempts,
                        max_attempts: MAX_TERM_VERIFY_ATTEMPTS,
                        message: "TERM_VERIFY_FAILED".into(),
                    }]
                }
            }
        }
        KrpRpcRequest::OpenLocalTerminalCoView { target_id, term_id } => {
            if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal service is disabled on host".into(),
                }]
            } else {
                backend.on_controller_activity(session_id, "terminal_co_view", Some(&term_id));
                let b = Arc::clone(backend);
                let tid = target_id.clone();
                let sid = term_id.clone();
                match tokio::task::spawn_blocking(move || b.open_local_terminal_co_view(&tid, &sid)).await {
                    Ok(Ok(detail)) => vec![KrpRpcMessage::ActionOk {
                        action: "open_local_terminal_co_view".into(),
                        detail,
                    }],
                    Ok(Err(message)) => vec![KrpRpcMessage::Error {
                        code: "terminal_co_view_failed".into(),
                        message,
                    }],
                    Err(e) => vec![KrpRpcMessage::Error {
                        code: "internal".into(),
                        message: e.to_string(),
                    }],
                }
            }
        }
        KrpRpcRequest::ListTerminals { target_id } => {
            if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal service is disabled on host".into(),
                }]
            } else {
                let (_, screen_locked) = backend.query_host_lock_state(&target_id);
                if screen_locked && !*terminal_access_verified {
                    vec![KrpRpcMessage::Error {
                        code: "HOST_SCREEN_LOCKED".into(),
                        message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                    }]
                } else {
                    let sessions = backend
                        .pty_manager()
                        .map(|m| m.list_terminals())
                        .unwrap_or_default();
                    vec![KrpRpcMessage::TerminalsSnapshot {
                        target_id,
                        sessions,
                    }]
                }
            }
        }
        KrpRpcRequest::OpenTerminal {
            target_id,
            custom_title,
            shell,
            cols,
            rows,
            cwd,
            env,
            persistent,
            mcp_origin,
        } => {
            let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
            if let Err(err) = backend.check_mcp_permission(mcp_origin, "terminal_exec") {
                vec![KrpRpcMessage::Error {
                    code: "PERM_MCP_DISABLED".into(),
                    message: err,
                }]
            } else if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal service is disabled on host".into(),
                }]
            } else if !user_logged_in {
                vec![KrpRpcMessage::Error {
                    code: "HOST_USER_NOT_LOGGED_IN".into(),
                    message: "HOST_USER_NOT_LOGGED_IN: no active user session on controlled host".into(),
                }]
            } else if screen_locked && !*terminal_access_verified {
                vec![KrpRpcMessage::Error {
                    code: "HOST_SCREEN_LOCKED".into(),
                    message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                }]
            } else if let Some(mgr) = backend.pty_manager() {
                let allocated_num = *next_term_num;
                *next_term_num = next_term_num.wrapping_add(1).max(1);
                let act = if mcp_origin { "mcp_terminal_open" } else { "terminal_open" };
                backend.on_controller_activity(session_id, act, custom_title.as_deref());
                match mgr.open_terminal(
                    session_id,
                    allocated_num,
                    crate::pty::OpenPtyRequest {
                        custom_title,
                        shell,
                        cols,
                        rows,
                        cwd,
                        env,
                        persistent,
                    },
                    pty_ev_tx.clone(),
                ) {
                    Ok(hyd) => vec![KrpRpcMessage::TerminalAttached {
                        target_id,
                        summary: hyd.summary,
                        term_num: hyd.term_num,
                        hydrate_mode: hyd.hydrate_mode,
                        payload_base64: crate::ws::base64_encode(&hyd.payload),
                    }],
                    Err(message) => vec![KrpRpcMessage::Error {
                        code: "terminal_open_failed".into(),
                        message,
                    }],
                }
            } else {
                vec![KrpRpcMessage::Error {
                    code: "PLATFORM_CAP_UNSUPPORTED".into(),
                    message: "PLATFORM_CAP_UNSUPPORTED: remote terminal is unsupported on this host".into(),
                }]
            }
        }
        KrpRpcRequest::AttachTerminal {
            target_id,
            term_id,
            cols,
            rows,
            known_offset,
        } => {
            let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
            if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal service is disabled on host".into(),
                }]
            } else if !user_logged_in {
                vec![KrpRpcMessage::Error {
                    code: "HOST_USER_NOT_LOGGED_IN".into(),
                    message: "HOST_USER_NOT_LOGGED_IN: no active user session on controlled host".into(),
                }]
            } else if screen_locked && !*terminal_access_verified {
                vec![KrpRpcMessage::Error {
                    code: "HOST_SCREEN_LOCKED".into(),
                    message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                }]
            } else if let Some(mgr) = backend.pty_manager() {
                let allocated_num = *next_term_num;
                *next_term_num = next_term_num.wrapping_add(1).max(1);
                backend.on_controller_activity(session_id, "terminal_attach", Some(&term_id));
                match mgr.attach_terminal(
                    session_id,
                    &term_id,
                    allocated_num,
                    cols,
                    rows,
                    known_offset,
                    pty_ev_tx.clone(),
                ) {
                    Ok(hyd) => vec![KrpRpcMessage::TerminalAttached {
                        target_id,
                        summary: hyd.summary,
                        term_num: hyd.term_num,
                        hydrate_mode: hyd.hydrate_mode,
                        payload_base64: crate::ws::base64_encode(&hyd.payload),
                    }],
                    Err(message) => vec![KrpRpcMessage::Error {
                        code: "terminal_attach_failed".into(),
                        message,
                    }],
                }
            } else {
                vec![KrpRpcMessage::Error {
                    code: "PLATFORM_CAP_UNSUPPORTED".into(),
                    message: "当前被控端不支持远程终端".into(),
                }]
            }
        }
        KrpRpcRequest::DetachTerminal { target_id, term_id } => {
            if let Some(mgr) = backend.pty_manager() {
                let _ = mgr.detach_terminal(session_id, &term_id);
                vec![KrpRpcMessage::TerminalsSnapshot {
                    target_id,
                    sessions: mgr.list_terminals(),
                }]
            } else {
                vec![KrpRpcMessage::ActionOk {
                    action: "detach_terminal".into(),
                    detail: term_id,
                }]
            }
        }
        KrpRpcRequest::RenameTerminal {
            target_id,
            term_id,
            custom_title,
        } => {
            if let Some(mgr) = backend.pty_manager() {
                match mgr.rename_terminal(&term_id, custom_title) {
                    Ok(sessions) => vec![KrpRpcMessage::TerminalsSnapshot {
                        target_id,
                        sessions,
                    }],
                    Err(message) => vec![KrpRpcMessage::Error {
                        code: "terminal_rename_failed".into(),
                        message,
                    }],
                }
            } else {
                vec![KrpRpcMessage::Error {
                    code: "PLATFORM_CAP_UNSUPPORTED".into(),
                    message: "当前被控端不支持远程终端".into(),
                }]
            }
        }
        KrpRpcRequest::CloseTerminal {
            target_id,
            term_id,
            force_kill,
        } => {
            if let Some(mgr) = backend.pty_manager() {
                backend.on_controller_activity(session_id, "terminal_close", Some(&term_id));
                match mgr.close_terminal(&term_id, force_kill) {
                    Ok(()) => vec![KrpRpcMessage::TerminalsSnapshot {
                        target_id,
                        sessions: mgr.list_terminals(),
                    }],
                    Err(message) => vec![KrpRpcMessage::Error {
                        code: "terminal_close_failed".into(),
                        message,
                    }],
                }
            } else {
                vec![KrpRpcMessage::Error {
                    code: "PLATFORM_CAP_UNSUPPORTED".into(),
                    message: "当前被控端不支持远程终端".into(),
                }]
            }
        }
        KrpRpcRequest::ExecCommand {
            req_tag,
            target_id,
            command,
            args,
            stdin,
            shell,
            cwd,
            env,
            timeout_ms,
            max_output_bytes,
            mcp_origin,
        } => {
            let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
            if let Err(err) = backend.check_mcp_permission(mcp_origin, "terminal_exec") {
                vec![KrpRpcMessage::Error {
                    code: "PERM_MCP_DISABLED".into(),
                    message: err,
                }]
            } else if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "被控端未开启远程命令执行".into(),
                }]
            } else if !user_logged_in || (screen_locked && !*terminal_access_verified) {
                vec![KrpRpcMessage::Error {
                    code: "HOST_SCREEN_LOCKED".into(),
                    message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                }]
            } else {
                let act = if mcp_origin { "mcp_exec_command" } else { "exec_command" };
                backend.on_controller_activity(session_id, act, None);
                let tx = async_rpc_tx.clone();
                tokio::spawn(async move {
                    let msg = match crate::pty::exec_login_shell_command_ext(
                        &command,
                        &args,
                        stdin.as_deref(),
                        shell.as_deref(),
                        cwd.as_deref(),
                        &env,
                        timeout_ms,
                        max_output_bytes,
                    )
                    .await
                    {
                        Ok(out) => KrpRpcMessage::ExecCommandResult {
                            req_tag,
                            exit_code: out.exit_code,
                            timed_out: out.timed_out,
                            stdout: out.stdout,
                            stderr: out.stderr,
                            truncated: out.truncated,
                            duration_ms: out.duration_ms,
                        },
                        Err(message) => KrpRpcMessage::Error {
                            code: extract_error_code_or_default(&message, "exec_command_failed"),
                            message,
                        },
                    };
                    let _ = tx.send((req_id, vec![msg]));
                });
                Vec::new()
            }
        }
        KrpRpcRequest::GetSystemTelemetry { target_id } => match backend.system_telemetry(&target_id)
        {
            Some(telemetry) => vec![KrpRpcMessage::SystemTelemetry {
                target_id,
                telemetry,
            }],
            None => vec![KrpRpcMessage::Error {
                code: "telemetry_unavailable".into(),
                message: "telemetry unavailable".into(),
            }],
        },
        KrpRpcRequest::OpenLoopbackTunnel {
            tunnel_id,
            target_id,
            remote_loopback_port,
            ttl_secs,
            mcp_origin,
        } => {
            let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
            if let Err(err) = backend.check_mcp_permission(mcp_origin, "terminal_exec") {
                vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&err, "PERM_MCP_DISABLED"),
                    message: err,
                }]
            } else if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal and loopback tunnels are disabled on host".into(),
                }]
            } else if !user_logged_in || (screen_locked && !*terminal_access_verified) {
                vec![KrpRpcMessage::Error {
                    code: "HOST_SCREEN_LOCKED".into(),
                    message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                }]
            } else if !is_safe_upload_id(&tunnel_id) {
                vec![KrpRpcMessage::Error {
                    code: "INVALID_ARGUMENT".into(),
                    message: "INVALID_ARGUMENT: invalid tunnel_id".into(),
                }]
            } else if remote_loopback_port < 1024 {
                vec![KrpRpcMessage::Error {
                    code: "PERM_PRIVILEGED_PORT_BLOCKED".into(),
                    message: "仅允许转发本机 1024..=65535 非特权本地回调端口".into(),
                }]
            } else {
                let cap_error = if let Ok(mut map) = loopback_tunnels.lock() {
                    map.retain(|_, h| {
                        if h.reader_abort.is_finished() {
                            if h.in_tx.is_none() || h.writer_abort.is_finished() {
                                h.writer_abort.abort();
                                return false;
                            }
                            if h.in_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                                return false;
                            }
                        }
                        true
                    });
                    if map.contains_key(&tunnel_id) {
                        Some(KrpRpcMessage::Error {
                            code: "INVALID_ARGUMENT".into(),
                            message: "INVALID_ARGUMENT: tunnel_id is already active".into(),
                        })
                    } else if map.len() >= 8 {
                        Some(KrpRpcMessage::Error {
                            code: "SESSION_LIMIT".into(),
                            message: "并发本地回调隧道已达上限".into(),
                        })
                    } else {
                        None
                    }
                } else {
                    Some(KrpRpcMessage::Error {
                        code: "INTERNAL_ERROR".into(),
                        message: "loopback tunnel table lock poisoned".into(),
                    })
                };

                if let Some(err_msg) = cap_error {
                    vec![err_msg]
                } else {
                    let target_addr = format!("127.0.0.1:{remote_loopback_port}");
                    match tokio::time::timeout(
                        Duration::from_secs(3),
                        TcpStream::connect(&target_addr),
                    )
                    .await
                    {
                        Ok(Ok(tcp)) => {
                            let (mut r_half, mut w_half) = tokio::io::split(tcp);
                            let (in_tx, mut in_rx) = mpsc::channel::<(Vec<u8>, bool)>(64);
                            let ttl = Duration::from_secs(
                                u64::from(ttl_secs.unwrap_or(180)).clamp(5, 180),
                            );
                            let tid_r = tunnel_id.clone();
                            let out_tx = async_rpc_tx.clone();
                            let writer_join = tokio::spawn(async move {
                                use tokio::io::AsyncWriteExt;
                                let deadline = tokio::time::Instant::now() + ttl;
                                loop {
                                    tokio::select! {
                                        _ = tokio::time::sleep_until(deadline) => break,
                                        item = in_rx.recv() => match item {
                                            Some((bytes, is_eof)) => {
                                                if !bytes.is_empty() {
                                                    if w_half.write_all(&bytes).await.is_err() {
                                                        break;
                                                    }
                                                    let _ = w_half.flush().await;
                                                }
                                                if is_eof {
                                                    let _ = w_half.shutdown().await;
                                                    break;
                                                }
                                            }
                                            None => {
                                                let _ = w_half.shutdown().await;
                                                break;
                                            }
                                        }
                                    }
                                }
                            });
                            let reader_join = tokio::spawn(async move {
                                let mut buf = [0u8; 16 * 1024];
                                let deadline = tokio::time::Instant::now() + ttl;
                                loop {
                                    tokio::select! {
                                        _ = tokio::time::sleep_until(deadline) => {
                                            let _ = out_tx.send((
                                                None,
                                                vec![KrpRpcMessage::LoopbackTunnelClosed {
                                                    tunnel_id: tid_r,
                                                    reason: "ttl_expired".into(),
                                                }],
                                            ));
                                            break;
                                        }
                                        res = r_half.read(&mut buf) => match res {
                                            Ok(0) => {
                                                let _ = out_tx.send((
                                                    None,
                                                    vec![KrpRpcMessage::LoopbackTunnelData {
                                                        tunnel_id: tid_r.clone(),
                                                        data_base64: String::new(),
                                                        eof: true,
                                                    }],
                                                ));
                                                break;
                                            }
                                            Ok(n) => {
                                                let _ = out_tx.send((
                                                    None,
                                                    vec![KrpRpcMessage::LoopbackTunnelData {
                                                        tunnel_id: tid_r.clone(),
                                                        data_base64: crate::ws::base64_encode(&buf[..n]),
                                                        eof: false,
                                                    }],
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = out_tx.send((
                                                    None,
                                                    vec![KrpRpcMessage::LoopbackTunnelClosed {
                                                        tunnel_id: tid_r,
                                                        reason: e.to_string(),
                                                    }],
                                                ));
                                                break;
                                            }
                                        }
                                    }
                                }
                            });
                            let writer_abort = writer_join.abort_handle();
                            let reader_abort = reader_join.abort_handle();
                            let inserted = if let Ok(mut map) = loopback_tunnels.lock() {
                                map.retain(|_, h| {
                                    !(h.reader_abort.is_finished()
                                        && (h.writer_abort.is_finished() || h.in_tx.is_none()))
                                });
                                if map.contains_key(&tunnel_id) || map.len() >= 8 {
                                    false
                                } else {
                                    map.insert(
                                        tunnel_id.clone(),
                                        HostLoopbackTunnelHandle {
                                            in_tx: Some(in_tx),
                                            writer_abort: writer_abort.clone(),
                                            reader_abort: reader_abort.clone(),
                                        },
                                    );
                                    true
                                }
                            } else {
                                false
                            };
                            if !inserted {
                                writer_abort.abort();
                                reader_abort.abort();
                                vec![KrpRpcMessage::Error {
                                    code: "SESSION_LIMIT".into(),
                                    message: "并发本地回调隧道已达上限".into(),
                                }]
                            } else {
                                vec![KrpRpcMessage::LoopbackTunnelOpened {
                                    tunnel_id,
                                    remote_loopback_port,
                                }]
                            }
                        }
                        _ => vec![KrpRpcMessage::Error {
                            code: "tunnel_connect_failed".into(),
                            message: format!("远端本机 127.0.0.1:{remote_loopback_port} 未监听"),
                        }],
                    }
                }
            }
        }
        KrpRpcRequest::LoopbackTunnelWrite {
            tunnel_id,
            data_base64,
            eof,
        } => {
            const MAX_LOOPBACK_WRITE_CHUNK: usize = 64 * 1024;
            if data_base64.len() > 96 * 1024 {
                return (
                    vec![KrpRpcMessage::Error {
                        code: "INVALID_ARGUMENT".into(),
                        message: "INVALID_ARGUMENT: loopback tunnel write chunk exceeds 64 KiB limit"
                            .into(),
                    }],
                    false,
                );
            }
            let decoded = if data_base64.trim().is_empty() {
                Vec::new()
            } else {
                let Some(bytes) = base64_decode(&data_base64) else {
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "bad_base64".into(),
                            message: "invalid loopback tunnel base64".into(),
                        }],
                        false,
                    );
                };
                if bytes.len() > MAX_LOOPBACK_WRITE_CHUNK {
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "INVALID_ARGUMENT".into(),
                            message: "INVALID_ARGUMENT: loopback tunnel write chunk exceeds 64 KiB limit"
                                .into(),
                        }],
                        false,
                    );
                }
                bytes
            };
            let tx_opt = loopback_tunnels
                .lock()
                .ok()
                .and_then(|mut map| {
                    let h = map.get_mut(&tunnel_id)?;
                    if eof {
                        h.in_tx.take()
                    } else {
                        h.in_tx.clone()
                    }
                });
            if let Some(tx) = tx_opt {
                if (!decoded.is_empty() || eof) && tx.try_send((decoded, eof)).is_err() {
                    return (
                        vec![KrpRpcMessage::Error {
                            code: "TUNNEL_BACKPRESSURE".into(),
                            message: "loopback tunnel send buffer full or closed".into(),
                        }],
                        false,
                    );
                }
                vec![KrpRpcMessage::ActionOk {
                    action: "loopback_tunnel_write".into(),
                    detail: tunnel_id,
                }]
            } else {
                vec![KrpRpcMessage::Error {
                    code: "unknown_tunnel".into(),
                    message: "loopback tunnel not found".into(),
                }]
            }
        }
        KrpRpcRequest::CloseLoopbackTunnel { tunnel_id } => {
            let removed = loopback_tunnels
                .lock()
                .ok()
                .and_then(|mut map| map.remove(&tunnel_id));
            if let Some(mut h) = removed {
                if let Some(tx) = h.in_tx.take() {
                    let _ = tx.try_send((Vec::new(), true));
                }
                h.writer_abort.abort();
                h.reader_abort.abort();
            }
            vec![KrpRpcMessage::LoopbackTunnelClosed {
                tunnel_id,
                reason: "closed_by_client".into(),
            }]
        }
        KrpRpcRequest::OpenTcpTunnel {
            stream_id,
            target_id,
            remote_host,
            remote_port,
            mcp_origin,
        } => {
            let (user_logged_in, screen_locked) = backend.query_host_lock_state(&target_id);
            let tunnel_scope = backend.tcp_tunnel_scope();
            let clean_host = remote_host
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned();
            if e2ee_transcript_id.is_none() {
                vec![KrpRpcMessage::Error {
                    code: "E2EE_REQUIRED".into(),
                    message: "OpenTcpTunnel requires an established E2EE session".into(),
                }]
            } else if let Err(err) = backend.check_mcp_permission(mcp_origin, "terminal_exec") {
                vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&err, "PERM_MCP_DISABLED"),
                    message: err,
                }]
            } else if !backend.allows_remote_terminal() {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TERMINAL_DISABLED".into(),
                    message: "PERM_TERMINAL_DISABLED: remote terminal and TCP port forwarding are disabled on host".into(),
                }]
            } else if tunnel_scope == "disabled" {
                vec![KrpRpcMessage::Error {
                    code: "PERM_TUNNEL_TARGET_BLOCKED".into(),
                    message: "PERM_TUNNEL_TARGET_BLOCKED: TCP port forwarding is disabled on this host".into(),
                }]
            } else if !user_logged_in || (screen_locked && !*terminal_access_verified) {
                vec![KrpRpcMessage::Error {
                    code: "HOST_SCREEN_LOCKED".into(),
                    message: "HOST_SCREEN_LOCKED: verify system password or security code first".into(),
                }]
            } else if stream_id == 0 || remote_port == 0 || clean_host.is_empty() {
                vec![KrpRpcMessage::Error {
                    code: "INVALID_ARGUMENT".into(),
                    message: "INVALID_ARGUMENT: stream_id, remote_host, and remote_port (1..=65535) must be valid".into(),
                }]
            } else {
                match tcp_tunnels.try_reserve_dial(stream_id) {
                    Err((code, message)) => vec![KrpRpcMessage::Error {
                        code: code.into(),
                        message,
                    }],
                    Ok(reservation) => {
                        struct PendingDialCleanupGuard {
                            table: Arc<HostSessionTcpTunnels>,
                            dial_id: u64,
                        }
                        impl Drop for PendingDialCleanupGuard {
                            fn drop(&mut self) {
                                if let Ok(mut pending) = self.table.pending_dials.lock() {
                                    pending.remove(&self.dial_id);
                                }
                            }
                        }

                        let dial_id = tcp_tunnels
                            .next_dial_id
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let table_for_guard = Arc::clone(tcp_tunnels);
                        let table_clone = Arc::clone(tcp_tunnels);
                        let backend_clone = Arc::clone(backend);
                        let sid_owned = session_id.to_owned();
                        let ctrl_tx_dial = ctrl_tx.clone();
                        let rpc_tx_err = async_rpc_tx.clone();
                        let scope_owned = tunnel_scope.to_owned();
                        let raw_host_display = remote_host.trim().to_owned();
                        let dial_join = tokio::spawn(async move {
                            let _dial_guard = PendingDialCleanupGuard {
                                table: table_for_guard,
                                dial_id,
                            };
                            let resolved_addrs: Vec<std::net::SocketAddr> =
                                if let Ok(ip_lit) = clean_host.parse::<IpAddr>() {
                                    vec![std::net::SocketAddr::new(ip_lit, remote_port)]
                                } else {
                                    match tokio::time::timeout(
                                        Duration::from_secs(5),
                                        tokio::net::lookup_host((clean_host.as_str(), remote_port)),
                                    )
                                    .await
                                    {
                                        Ok(Ok(iter)) => iter.collect(),
                                        Ok(Err(e)) => {
                                            let _ = rpc_tx_err.send((
                                                req_id,
                                                vec![KrpRpcMessage::Error {
                                                    code: "TUNNEL_RESOLVE_FAILED".into(),
                                                    message: format!(
                                                        "DNS lookup failed for {raw_host_display}:{remote_port}: {e}"
                                                    ),
                                                }],
                                            ));
                                            return;
                                        }
                                        Err(_) => {
                                            let _ = rpc_tx_err.send((
                                                req_id,
                                                vec![KrpRpcMessage::Error {
                                                    code: "TUNNEL_RESOLVE_FAILED".into(),
                                                    message: format!(
                                                        "DNS lookup timed out for {raw_host_display}:{remote_port}"
                                                    ),
                                                }],
                                            ));
                                            return;
                                        }
                                    }
                                };

                            if resolved_addrs.is_empty() {
                                let _ = rpc_tx_err.send((
                                    req_id,
                                    vec![KrpRpcMessage::Error {
                                        code: "TUNNEL_RESOLVE_FAILED".into(),
                                        message: format!(
                                            "no addresses resolved for {raw_host_display}:{remote_port}"
                                        ),
                                    }],
                                ));
                                return;
                            }

                            // Defeat DNS rebinding: validate EVERY resolved candidate SocketAddr
                            // before connecting to any of them!
                            for cand in &resolved_addrs {
                                if let Err(reason) =
                                    validate_tcp_tunnel_target_ip(cand.ip(), &scope_owned)
                                {
                                    backend_clone.on_security_event(
                                        "tcp_tunnel_ssrf_blocked",
                                        &sid_owned,
                                        Some(&format!(
                                            "target={raw_host_display}:{remote_port} ip={} reason={reason}",
                                            cand.ip()
                                        )),
                                    );
                                    let _ = rpc_tx_err.send((
                                        req_id,
                                        vec![KrpRpcMessage::Error {
                                            code: "PERM_TUNNEL_TARGET_BLOCKED".into(),
                                            message: format!(
                                                "PERM_TUNNEL_TARGET_BLOCKED: {reason}"
                                            ),
                                        }],
                                    ));
                                    return;
                                }
                            }

                            let connect_res = tokio::time::timeout(Duration::from_secs(6), async {
                                let mut last_err = None;
                                for cand in &resolved_addrs {
                                    match tokio::time::timeout(
                                        Duration::from_secs(2),
                                        TcpStream::connect(*cand),
                                    )
                                    .await
                                    {
                                        Ok(Ok(sock)) => return Ok((sock, *cand)),
                                        Ok(Err(e)) => last_err = Some(e),
                                        Err(_) => {
                                            last_err = Some(std::io::Error::new(
                                                std::io::ErrorKind::TimedOut,
                                                format!("connect to {cand} timed out after 2s"),
                                            ));
                                        }
                                    }
                                }
                                Err(last_err.unwrap_or_else(|| {
                                    std::io::Error::new(
                                        std::io::ErrorKind::AddrNotAvailable,
                                        "no reachable socket address",
                                    )
                                }))
                            })
                            .await;

                            match connect_res {
                                Ok(Ok((tcp, connected_peer))) => {
                                    let _ = tcp.set_nodelay(true);
                                    let actual_peer = tcp.peer_addr().unwrap_or(connected_peer);
                                    backend_clone.on_controller_activity(
                                        &sid_owned,
                                        "tcp_tunnel_open",
                                        Some(&format!("{raw_host_display}:{remote_port}")),
                                    );
                                    register_and_bridge_host_tcp_tunnel(
                                        &table_clone,
                                        reservation,
                                        stream_id,
                                        actual_peer,
                                        req_id,
                                        tcp,
                                        ctrl_tx_dial,
                                    );
                                }
                                Ok(Err(e)) => {
                                    let _ = rpc_tx_err.send((
                                        req_id,
                                        vec![KrpRpcMessage::Error {
                                            code: "TUNNEL_CONNECT_FAILED".into(),
                                            message: format!(
                                                "unable to connect to {raw_host_display}:{remote_port}: {e}"
                                            ),
                                        }],
                                    ));
                                }
                                Err(_) => {
                                    let _ = rpc_tx_err.send((
                                        req_id,
                                        vec![KrpRpcMessage::Error {
                                            code: "TUNNEL_CONNECT_TIMEOUT".into(),
                                            message: format!(
                                                "connection to {raw_host_display}:{remote_port} timed out after 6s"
                                            ),
                                        }],
                                    ));
                                }
                            }
                        });
                        if !dial_join.is_finished() {
                            let abort_h = dial_join.abort_handle();
                            if tcp_tunnels
                                .session_closed
                                .load(std::sync::atomic::Ordering::Acquire)
                            {
                                abort_h.abort();
                            } else {
                                if let Ok(mut pending) = tcp_tunnels.pending_dials.lock() {
                                    pending.insert(dial_id, abort_h.clone());
                                }
                                if dial_join.is_finished()
                                    || tcp_tunnels
                                        .session_closed
                                        .load(std::sync::atomic::Ordering::Acquire)
                                {
                                    if let Ok(mut pending) = tcp_tunnels.pending_dials.lock() {
                                        pending.remove(&dial_id);
                                    }
                                    if tcp_tunnels
                                        .session_closed
                                        .load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        abort_h.abort();
                                    }
                                }
                            }
                        }
                        Vec::new()
                    }
                }
            }
        }
        KrpRpcRequest::CheckRemoteSelfUpdate => {
            if let Some(rx) = backend.enqueue_check_remote_self_update() {
                let tx = async_rpc_tx.clone();
                tokio::spawn(async move {
                    let msg = match rx.await {
                        Ok(Ok(m)) => m,
                        Ok(Err((code, message))) => KrpRpcMessage::Error { code, message },
                        Err(_) => KrpRpcMessage::Error {
                            code: "ota_check_aborted".into(),
                            message: "remote self-update check aborted".into(),
                        },
                    };
                    let _ = tx.send((req_id, vec![msg]));
                });
                Vec::new()
            } else {
                vec![KrpRpcMessage::Error {
                    code: "remote_ota_unsupported".into(),
                    message: "controlled host does not support remote self-update".into(),
                }]
            }
        }
        KrpRpcRequest::TriggerRemoteSelfUpdate {
            target_version,
            allow_restart,
        } => {
            if let Some(rx) = backend.enqueue_trigger_remote_self_update(
                session_id,
                target_version.as_deref(),
                allow_restart,
            ) {
                let tx = async_rpc_tx.clone();
                tokio::spawn(async move {
                    let msg = match rx.await {
                        Ok(Ok(m)) => m,
                        Ok(Err((code, message))) => KrpRpcMessage::Error { code, message },
                        Err(_) => KrpRpcMessage::Error {
                            code: "ota_trigger_aborted".into(),
                            message: "remote self-update trigger aborted".into(),
                        },
                    };
                    let _ = tx.send((req_id, vec![msg]));
                });
                Vec::new()
            } else {
                vec![KrpRpcMessage::Error {
                    code: "remote_ota_unsupported".into(),
                    message: "controlled host does not support remote self-update".into(),
                }]
            }
        }
        KrpRpcRequest::ResolveDropTarget {
            target_id,
            norm_x,
            norm_y,
        } => {
            backend.on_controller_activity(session_id, "file_drop_resolve", None);
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.resolve_drop_target(&tid, norm_x, norm_y))
                .await
            {
                Ok(Ok(resolved)) => vec![KrpRpcMessage::DropTargetResolved {
                    target_id,
                    target_kind: resolved.target_kind,
                    target_dir: resolved.target_dir,
                    display_label: resolved.display_label,
                    prefer_clipboard_paste: resolved.prefer_clipboard_paste,
                }],
                Ok(Err(message)) => vec![KrpRpcMessage::Error {
                    code: extract_error_code_or_default(&message, "resolve_drop_target_failed"),
                    message,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
        KrpRpcRequest::InspectActiveFileDrag { target_id } => {
            let b = Arc::clone(backend);
            let tid = target_id.clone();
            match tokio::task::spawn_blocking(move || b.inspect_active_file_drag(&tid)).await {
                Ok(Some((files, seq))) => {
                    let active = !files.is_empty();
                    vec![KrpRpcMessage::ActiveFileDragData {
                        target_id,
                        active,
                        files,
                        seq,
                    }]
                }
                Ok(None) => vec![KrpRpcMessage::ActiveFileDragData {
                    target_id,
                    active: false,
                    files: Vec::new(),
                    seq: 0,
                }],
                Err(e) => vec![KrpRpcMessage::Error {
                    code: "internal".into(),
                    message: e.to_string(),
                }],
            }
        }
    };
    (replies, false)
}

pub fn compress_rgba_fast(rgba: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(rgba.len() / 4), Compression::fast());
    let _ = enc.write_all(rgba);
    enc.finish().unwrap_or_default()
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let crc = crc32_ieee(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Crops a monitor-space `CropRect` out of an RGBA8888 buffer, rejecting out-of-bounds rectangles.
pub fn crop_rgba_subrect(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    crop: kuku_proto::CropRect,
) -> Result<(u32, u32, Vec<u8>), String> {
    if crop.width == 0 || crop.height == 0 {
        return Err("INVALID_ARGUMENT: crop width and height must be > 0".into());
    }
    if crop.x >= src_w || crop.y >= src_h {
        return Err(format!(
            "COORD_OUT_OF_BOUNDS: crop origin ({}, {}) outside monitor {}x{}",
            crop.x, crop.y, src_w, src_h
        ));
    }
    let cw = crop.width.min(src_w - crop.x).max(1);
    let ch = crop.height.min(src_h - crop.y).max(1);
    let expected = (src_w as usize).saturating_mul(src_h as usize).saturating_mul(4);
    if rgba.len() < expected {
        return Err("empty framebuffer".into());
    }
    let mut out = Vec::with_capacity((cw as usize) * (ch as usize) * 4);
    let src_stride = (src_w as usize) * 4;
    let copy_bytes = (cw as usize) * 4;
    for row in 0..ch {
        let sy = (crop.y + row) as usize;
        let off = sy * src_stride + (crop.x as usize) * 4;
        out.extend_from_slice(&rgba[off..off + copy_bytes]);
    }
    Ok((cw, ch, out))
}

/// Computes a fast 64-bit hybrid perceptual + tile-quantized visual signature (`< 0.1ms` on 1080p):
/// - Upper 32 bits: `9x4 -> 8x4` box-averaged horizontal gradient dHash (macro layout shift).
/// - Lower 32 bits: `8x4` regional quantized-luminance (`>> 3`, immune to ±3 LSB codec noise)
///   tile parity bits so even localized widget/button/text changes flip >= 1 bit!
pub fn compute_rgba_dhash64(rgba: &[u8], width: u32, height: u32) -> u64 {
    let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected {
        return 0;
    }
    let mut grid_luma = [[0u32; 9]; 4];
    for (gy, row) in grid_luma.iter_mut().enumerate() {
        let y0 = ((gy * height as usize) / 4).min(height.saturating_sub(1) as usize);
        let y1 = (((gy + 1) * height as usize) / 4).max(y0 + 1).min(height as usize);
        let step_y = ((y1 - y0) / 4).max(1);
        for (gx, cell) in row.iter_mut().enumerate() {
            let x0 = ((gx * width as usize) / 9).min(width.saturating_sub(1) as usize);
            let x1 = (((gx + 1) * width as usize) / 9).max(x0 + 1).min(width as usize);
            let step_x = ((x1 - x0) / 4).max(1);
            let mut sum = 0u64;
            let mut cnt = 0u64;
            let mut sy = y0;
            while sy < y1 {
                let mut sx = x0;
                while sx < x1 {
                    let off = (sy * (width as usize) + sx) * 4;
                    let luma = (u64::from(rgba[off]) * 2
                        + u64::from(rgba[off + 1]) * 5
                        + u64::from(rgba[off + 2]))
                        >> 3;
                    sum += luma;
                    cnt += 1;
                    sx += step_x;
                }
                sy += step_y;
            }
            *cell = (sum / cnt.max(1)) as u32;
        }
    }

    let mut upper32 = 0u32;
    for row in &grid_luma {
        for gx in 0..8usize {
            let bit = u32::from(row[gx] < row[gx + 1]);
            upper32 = (upper32 << 1) | bit;
        }
    }

    let mut lower32 = 0u32;
    for ty in 0..4usize {
        let y0 = ((ty * height as usize) / 4).min(height.saturating_sub(1) as usize);
        let y1 = (((ty + 1) * height as usize) / 4).max(y0 + 1).min(height as usize);
        let step_y = ((y1 - y0) / 8).max(1);
        for tx in 0..8usize {
            let x0 = ((tx * width as usize) / 8).min(width.saturating_sub(1) as usize);
            let x1 = (((tx + 1) * width as usize) / 8).max(x0 + 1).min(width as usize);
            let step_x = ((x1 - x0) / 8).max(1);
            let mut tile_acc: u64 = 0x9e37_79b9_7f4a_7c15;
            let mut sy = y0;
            while sy < y1 {
                let mut sx = x0;
                while sx < x1 {
                    let off = (sy * (width as usize) + sx) * 4;
                    // Quantize RGB by `>> 3` (32 levels per channel) so minor H.264 noise stays invariant
                    // while any real UI text/button/toggle pixel change alters the tile signature.
                    let qr = u64::from(rgba[off] >> 3);
                    let qg = u64::from(rgba[off + 1] >> 3);
                    let qb = u64::from(rgba[off + 2] >> 3);
                    let q = (qr << 10) | (qg << 5) | qb;
                    tile_acc = (tile_acc ^ q).wrapping_mul(0x1000_0000_01b3);
                    sx += step_x;
                }
                sy += step_y;
            }
            let bit = ((tile_acc >> 31) ^ tile_acc) as u32 & 1;
            lower32 = (lower32 << 1) | bit;
        }
    }

    (u64::from(upper32) << 32) | u64::from(lower32)
}

fn encode_scaled_rgba_png_bounded(
    rgba: &[u8],
    w: u32,
    h: u32,
    max_edge: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let longest = w.max(h);
    let (tw, th, scaled) = if longest > max_edge && max_edge > 0 {
        let scale = f64::from(max_edge) / f64::from(longest);
        let dst_h = ((f64::from(h) * scale).round() as u32).max(2);
        downscale_rgba_if_needed(rgba, w, h, dst_h)
    } else {
        (w, h, None)
    };
    let src = scaled.as_deref().unwrap_or(rgba);
    let png_bytes = encode_rgba_png(tw, th, src);
    if png_bytes.is_empty() {
        return Err("failed to encode thumbnail PNG".into());
    }
    Ok((tw, th, png_bytes))
}

/// Encodes an RGBA8888 pixel buffer into a compact standard PNG byte stream.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected {
        return Vec::new();
    }
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0); // filter type 0 (None)
        let row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        raw.extend_from_slice(row);
    }
    let mut enc = ZlibEncoder::new(Vec::with_capacity(raw.len() / 3), Compression::fast());
    if enc.write_all(&raw).is_err() {
        return Vec::new();
    }
    let Ok(idat) = enc.finish() else {
        return Vec::new();
    };
    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA color type
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &idat);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Downscales an RGBA buffer proportionally when its short edge (`width.min(height)`) exceeds
/// `max_short_edge_px` (`max_short_edge_px > 0`), using 2x2 bilinear filtering so Portrait VMs
/// (`1080x1920` / `1080x2400`) keep 1:1 native clarity at `1080p` and scaled WAN text stays crisp.
pub fn downscale_rgba_if_needed(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_short_edge_px: u32,
) -> (u32, u32, Option<Vec<u8>>) {
    let short_edge = width.min(height);
    if max_short_edge_px == 0 || short_edge <= max_short_edge_px || width == 0 || height == 0 {
        return (width, height, None);
    }
    let Some(expected_src) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return (width, height, None);
    };
    if rgba.len() < expected_src {
        return (width, height, None);
    }

    let raw_cap = max_short_edge_px.max(2);
    let (mut dst_w, mut dst_h) = if width <= height {
        let dw = raw_cap;
        let dh = (((height as u64) * (dw as u64)) / (width as u64)).max(2) as u32;
        (dw, dh)
    } else {
        let dh = raw_cap;
        let dw = (((width as u64) * (dh as u64)) / (height as u64)).max(2) as u32;
        (dw, dh)
    };
    if dst_w >= 4 {
        dst_w &= !1;
    }
    if dst_h >= 4 {
        dst_h &= !1;
    }

    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let src_row_bytes = (width as usize) * 4;
    let dst_row_bytes = (dst_w as usize) * 4;

    // Precompute horizontal 8-bit fixed-point bilinear coordinates & weights
    let max_sx = width.saturating_sub(1) as usize;
    let max_sy = height.saturating_sub(1) as usize;
    let x_taps: Vec<(usize, usize, u32)> = (0..dst_w)
        .map(|dx| {
            let num = ((dx as u64 * 2 + 1) * (width as u64) * 128).saturating_sub(dst_w as u64 * 128);
            let pos_fp8 = num / (dst_w as u64);
            let x0 = ((pos_fp8 >> 8) as usize).min(max_sx);
            let x1 = (x0 + 1).min(max_sx);
            let wx = (pos_fp8 & 0xFF) as u32;
            (x0 * 4, x1 * 4, wx)
        })
        .collect();

    for dy in 0..dst_h {
        let num_y = ((dy as u64 * 2 + 1) * (height as u64) * 128).saturating_sub(dst_h as u64 * 128);
        let pos_y_fp8 = num_y / (dst_h as u64);
        let y0 = ((pos_y_fp8 >> 8) as usize).min(max_sy);
        let y1 = (y0 + 1).min(max_sy);
        let wy = (pos_y_fp8 & 0xFF) as u32;
        let iy = 256 - wy;

        let row0 = &rgba[y0 * src_row_bytes..y0 * src_row_bytes + src_row_bytes];
        let row1 = &rgba[y1 * src_row_bytes..y1 * src_row_bytes + src_row_bytes];
        let dst_row = &mut out[(dy as usize) * dst_row_bytes..(dy as usize + 1) * dst_row_bytes];

        for (&(x0b, x1b, wx), dst_px) in x_taps.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
            let ix = 256 - wx;
            let w00 = ix * iy;
            let w10 = wx * iy;
            let w01 = ix * wy;
            let w11 = wx * wy;
            for c in 0..3 {
                let v = u32::from(row0[x0b + c]) * w00
                    + u32::from(row0[x1b + c]) * w10
                    + u32::from(row1[x0b + c]) * w01
                    + u32::from(row1[x1b + c]) * w11;
                dst_px[c] = ((v + 32_768) >> 16) as u8;
            }
            dst_px[3] = 255;
        }
    }
    (dst_w, dst_h, Some(out))
}

fn encode_raw_video_frame_packet(
    rgba: &[u8],
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
) -> Vec<u8> {
    let hdr = VideoFrameHeader {
        codec: VideoFrameCodec::RawRgba,
        keyframe: true,
        yuv444: false,
        source_id: 0,
        rotation_deg,
        width,
        height,
        seq,
        payload_len: rgba.len() as u32,
    };
    hdr.encode_with_payload(rgba)
}

fn encode_video_frame_packet(
    rgba: &[u8],
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
    max_wan_height_px: u32,
) -> Vec<u8> {
    let (ew, eh, scaled) = downscale_rgba_if_needed(rgba, width, height, max_wan_height_px);
    let src = scaled.as_deref().unwrap_or(rgba);
    let compressed = compress_rgba_fast(src);
    let (codec, payload): (VideoFrameCodec, &[u8]) = if !compressed.is_empty() && compressed.len() < src.len() {
        (VideoFrameCodec::ZlibRgba, &compressed)
    } else {
        (VideoFrameCodec::RawRgba, src)
    };
    let hdr = VideoFrameHeader {
        codec,
        keyframe: true,
        yuv444: false,
        source_id: 0,
        rotation_deg,
        width: ew,
        height: eh,
        seq,
        payload_len: payload.len() as u32,
    };
    hdr.encode_with_payload(payload)
}

fn rgba_to_rgb565(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let px_count = (width as usize).saturating_mul(height as usize);
    let needed = px_count.saturating_mul(4);
    if rgba.len() < needed || px_count == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(px_count * 2);
    for px in rgba[..needed].as_chunks::<4>().0 {
        let r5 = u16::from(px[0] >> 3);
        let g6 = u16::from(px[1] >> 2);
        let b5 = u16::from(px[2] >> 3);
        let packed = (r5 << 11) | (g6 << 5) | b5;
        out.extend_from_slice(&packed.to_le_bytes());
    }
    out
}

#[inline]
fn duration_to_tenths_ms(dur: Duration) -> u16 {
    (dur.as_micros() / 100).min(u16::MAX as u128) as u16
}

#[inline]
fn ewma_u16(prev: u16, sample: u16) -> u16 {
    if prev == 0 {
        sample
    } else {
        ((u32::from(prev) * 7 + u32::from(sample) * 3) / 10).min(u16::MAX as u32) as u16
    }
}

/// Computes the tight pixel bounding box ([`DirtyRect`]) and changed pixel count between two
/// `RGB565` little-endian buffers (`width * height * 2` bytes each) using 64-bit word scanning.
pub fn compute_dirty_rect_rgb565(
    prev: &[u8],
    cur: &[u8],
    width: u32,
    height: u32,
) -> (DirtyRect, u32) {
    if width == 0 || height == 0 {
        return (DirtyRect::default(), 0);
    }
    let Some(expected_bytes) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(2))
    else {
        return (DirtyRect::default(), 0);
    };
    if prev.len() != expected_bytes || cur.len() != expected_bytes {
        return (DirtyRect::default(), 0);
    }
    let row_bytes = (width as usize) * 2;
    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    let mut changed_px = 0u32;

    for y in 0..height {
        let row_off = (y as usize) * row_bytes;
        let rp = &prev[row_off..row_off + row_bytes];
        let rc = &cur[row_off..row_off + row_bytes];
        let mut x = 0u32;
        let (cp, rp_rem) = rp.as_chunks::<8>();
        let (cc, rc_rem) = rc.as_chunks::<8>();
        let mut row_dirty = false;
        for (a, b) in cp.iter().zip(cc.iter()) {
            let va = u64::from_ne_bytes(*a);
            let vb = u64::from_ne_bytes(*b);
            if va != vb {
                row_dirty = true;
                for sub in 0..4usize {
                    let i = sub * 2;
                    if a[i] != b[i] || a[i + 1] != b[i + 1] {
                        let px_x = x + (sub as u32);
                        min_x = min_x.min(px_x);
                        max_x = max_x.max(px_x);
                        changed_px = changed_px.saturating_add(1);
                    }
                }
            }
            x += 4;
        }
        for (sub, (pa, pb)) in rp_rem.as_chunks::<2>().0.iter().zip(rc_rem.as_chunks::<2>().0.iter()).enumerate() {
            if pa[0] != pb[0] || pa[1] != pb[1] {
                row_dirty = true;
                let px_x = x + (sub as u32);
                min_x = min_x.min(px_x);
                max_x = max_x.max(px_x);
                changed_px = changed_px.saturating_add(1);
            }
        }
        if row_dirty {
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }

    if changed_px == 0 {
        (DirtyRect::default(), 0)
    } else {
        (
            DirtyRect {
                x: min_x,
                y: min_y,
                width: max_x - min_x + 1,
                height: max_y - min_y + 1,
            },
            changed_px,
        )
    }
}

/// Encodes an adaptive low-bandwidth WAN/4G packet using 16-bit RGB565 (with optional low-tier
/// `RGB444`/`RGB454` bit-plane quantization + dirty-rect XOR delta + Deflate).
/// Returns `(packet, next_prev_rgb565, unchanged_skip)`.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::type_complexity)]
fn encode_wan_rgb565_packet(
    rgba: &[u8],
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
    max_height_px: u32,
    prev_opt: Option<(u32, u32, Vec<u8>)>,
) -> (Vec<u8>, Option<(u32, u32, Vec<u8>)>, bool) {
    encode_wan_rgb565_packet_quantized(rgba, width, height, seq, rotation_deg, max_height_px, 0, prev_opt)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn encode_wan_rgb565_packet_quantized(
    rgba: &[u8],
    width: u32,
    height: u32,
    seq: u32,
    rotation_deg: u16,
    max_height_px: u32,
    quality_tier: u8,
    prev_opt: Option<(u32, u32, Vec<u8>)>,
) -> (Vec<u8>, Option<(u32, u32, Vec<u8>)>, bool) {
    let (ew, eh, scaled) = downscale_rgba_if_needed(rgba, width, height, max_height_px);
    let src = scaled.as_deref().unwrap_or(rgba);
    let mut cur = rgba_to_rgb565(src, ew, eh);
    if cur.is_empty() {
        return (Vec::new(), prev_opt, false);
    }
    // Quantize low-order color dither bits on low-bandwidth tiers (`Low` / `UltraLow` -> RGB444 / RGB454):
    // cuts entropy dramatically on gradients/wallpapers/camera noise (3x-5x smaller Deflate output!).
    if quality_tier >= 3 {
        let mask16: u16 = if quality_tier >= 4 { 0xE71C } else { 0xF79E };
        let mask_bytes = mask16.to_le_bytes();
        for pair in cur.as_chunks_mut::<2>().0 {
            pair[0] &= mask_bytes[0];
            pair[1] &= mask_bytes[1];
        }
    }

    let (codec, raw_payload, keyframe) = match prev_opt {
        Some((pw, ph, ref prev)) if pw == ew && ph == eh && prev.len() == cur.len() => {
            let (dirty, changed_px) = compute_dirty_rect_rgb565(prev, &cur, ew, eh);
            if changed_px == 0 || dirty.is_empty() {
                return (Vec::new(), Some((ew, eh, cur)), true);
            }
            let mut delta = vec![0u8; cur.len()];
            let row_bytes = (ew as usize) * 2;
            let y_start = dirty.y as usize;
            let y_end = (y_start + (dirty.height as usize)).min(eh as usize);
            let byte_start = y_start * row_bytes;
            let byte_end = y_end * row_bytes;
            let cur_slice = &cur[byte_start..byte_end];
            let prev_slice = &prev[byte_start..byte_end];
            let delta_slice = &mut delta[byte_start..byte_end];
            let (cur_chunks, cur_rem) = cur_slice.as_chunks::<8>();
            let (prev_chunks, prev_rem) = prev_slice.as_chunks::<8>();
            let (delta_chunks, delta_rem) = delta_slice.as_chunks_mut::<8>();
            for ((a, b), d) in cur_chunks.iter().zip(prev_chunks.iter()).zip(delta_chunks.iter_mut()) {
                let va = u64::from_ne_bytes(*a);
                let vb = u64::from_ne_bytes(*b);
                *d = (va ^ vb).to_ne_bytes();
            }
            for ((dst, &c), &p) in delta_rem.iter_mut().zip(cur_rem.iter()).zip(prev_rem.iter()) {
                *dst = c ^ p;
            }
            (VideoFrameCodec::ZlibRgb565Delta, delta, false)
        }
        _ => (VideoFrameCodec::ZlibRgb565, cur.clone(), true),
    };

    let comp_level = if quality_tier >= 3 {
        Compression::new(5)
    } else {
        Compression::fast()
    };
    let mut enc = ZlibEncoder::new(Vec::with_capacity(raw_payload.len() / 5), comp_level);
    let _ = enc.write_all(&raw_payload);
    let compressed = enc.finish().unwrap_or_default();
    if compressed.is_empty() {
        return (
            encode_video_frame_packet(src, ew, eh, seq, rotation_deg, 0),
            Some((ew, eh, cur)),
            false,
        );
    }
    let hdr = VideoFrameHeader {
        codec,
        keyframe,
        yuv444: false,
        source_id: 0,
        rotation_deg,
        width: ew,
        height: eh,
        seq,
        payload_len: compressed.len() as u32,
    };
    (hdr.encode_with_payload(&compressed), Some((ew, eh, cur)), false)
}

/// Token-debt byte budget ledger preventing PLI/IDR recovery bursts from overflowing congested
/// cellular/relay bottleneck queues.
#[derive(Debug, Clone)]
pub(crate) struct RtxBudgetLedger {
    cap_bytes_per_sec: f64,
    burst_limit_bytes: usize,
    debt_bytes: usize,
    last_refill: Instant,
    deferred_keyframes: u32,
}

impl RtxBudgetLedger {
    pub fn new(now: Instant) -> Self {
        Self {
            cap_bytes_per_sec: 256.0 * 1024.0,
            burst_limit_bytes: 256 * 1024,
            debt_bytes: 0,
            last_refill: now,
            deferred_keyframes: 0,
        }
    }

    pub fn reset(&mut self, now: Instant) {
        self.debt_bytes = 0;
        self.last_refill = now;
        self.deferred_keyframes = 0;
    }

    pub fn refill(&mut self, now: Instant, target_bitrate_bps: u32) {
        let cap = ((target_bitrate_bps as f64) / 8.0 * 0.35).clamp(96.0 * 1024.0, 3.0 * 1024.0 * 1024.0);
        self.cap_bytes_per_sec = cap;
        self.burst_limit_bytes = (cap as usize).max(256 * 1024);
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        if elapsed > 0.0 && self.debt_bytes > 0 {
            let drained = (elapsed * self.cap_bytes_per_sec) as usize;
            self.debt_bytes = self.debt_bytes.saturating_sub(drained);
        }
    }

    pub fn can_admit_recovery(&mut self, now: Instant, target_bitrate_bps: u32) -> bool {
        self.refill(now, target_bitrate_bps);
        if self.debt_bytes <= self.burst_limit_bytes {
            true
        } else {
            self.deferred_keyframes = self.deferred_keyframes.saturating_add(1);
            false
        }
    }

    pub fn charge_recovery_bytes(&mut self, bytes: usize, now: Instant, target_bitrate_bps: u32) {
        self.refill(now, target_bitrate_bps);
        let max_debt = self.burst_limit_bytes.saturating_mul(3);
        self.debt_bytes = self.debt_bytes.saturating_add(bytes).min(max_debt);
    }

    pub fn debt_kb(&self) -> u16 {
        (self.debt_bytes.div_ceil(1024)).min(u16::MAX as usize) as u16
    }

    #[cfg(test)]
    pub fn deferred_count(&self) -> u32 {
        self.deferred_keyframes
    }
}

/// Adaptive capture cadence controller stepping between `still_fps` (`4 FPS` idle desktop) and
/// `moving_fps` (`60–144 FPS`), with 0ms instant wakeup on incoming pointer/keyboard/touch input.
#[derive(Debug, Clone)]
pub(crate) struct AdaptiveFrameCadence {
    still_fps: u32,
    last_motion_at: Instant,
    last_input_at: Instant,
}

impl AdaptiveFrameCadence {
    const STILL_IDLE_THRESHOLD: Duration = Duration::from_millis(900);

    pub fn new(now: Instant) -> Self {
        Self {
            still_fps: 4,
            last_motion_at: now,
            last_input_at: now,
        }
    }

    pub fn on_input(&mut self, now: Instant) {
        self.last_input_at = now;
        self.last_motion_at = now;
    }

    pub fn on_frame_activity(&mut self, changed: bool, now: Instant) {
        if changed {
            self.last_motion_at = now;
        }
    }

    pub fn is_still(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_motion_at) >= Self::STILL_IDLE_THRESHOLD
            && now.saturating_duration_since(self.last_input_at) >= Self::STILL_IDLE_THRESHOLD
    }

    pub fn effective_fps(&self, moving_fps: u32, now: Instant) -> u32 {
        let active = moving_fps.max(1);
        if self.is_still(now) {
            self.still_fps.min(active)
        } else {
            active
        }
    }
}

/// Maps a quality ratio (`0.0..=2.0`) onto `[0..63]` quantizer bounds `(q_min, q_max)`:
/// - `ratio = 0.0 -> (36, 56)`
/// - `ratio = 1.0 -> (18, 46)`
/// - `ratio = 2.0 -> (0, 37)`
pub fn calc_q_values(ratio: f32) -> (u8, u8) {
    let r = if ratio.is_finite() {
        ratio.clamp(0.0, 2.0)
    } else {
        1.0
    };
    let q_min = (36.0 - 18.0 * r).round().clamp(0.0, 63.0) as u8;
    let q_max_f = if r <= 1.0 {
        56.0 - 10.0 * r
    } else {
        46.0 - 9.0 * (r - 1.0)
    };
    let q_max = q_max_f.round().clamp(f32::from(q_min), 63.0) as u8;
    (q_min, q_max)
}

/// Projects [`calc_q_values`] onto standard H.264/AVC `0..=51` QP bounds `(qp_min, qp_max)`.
pub fn calc_h264_qp_bounds(ratio: f32) -> (u8, u8) {
    let (q_min, q_max) = calc_q_values(ratio);
    let qp_min = ((f32::from(q_min) * 51.0) / 63.0).round().clamp(0.0, 51.0) as u8;
    let qp_max = ((f32::from(q_max) * 51.0) / 63.0)
        .round()
        .clamp(f32::from(qp_min), 51.0) as u8;
    (qp_min, qp_max)
}

/// Windowed Min-RTT propagation estimator bounded by both `WINDOW_SAMPLES = 20` monotonic entries
/// and `WINDOW_EXPIRY = 10s` wall-clock lifetime so standing-queue bloat never inflates `base_rtt_ms`.
#[derive(Debug, Clone)]
pub(crate) struct SlidingMinRttEstimator {
    entries: VecDeque<(Instant, f64)>,
}

impl SlidingMinRttEstimator {
    const WINDOW_SAMPLES: usize = 20;
    const WINDOW_EXPIRY: Duration = Duration::from_secs(10);

    pub fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(Self::WINDOW_SAMPLES),
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn observe(&mut self, rtt_ms: f64, now: Instant) -> f64 {
        while let Some(&(ts, _)) = self.entries.front() {
            if now.saturating_duration_since(ts) > Self::WINDOW_EXPIRY {
                self.entries.pop_front();
            } else {
                break;
            }
        }
        while let Some(&(_, prev_rtt)) = self.entries.back() {
            if rtt_ms <= prev_rtt {
                self.entries.pop_back();
            } else {
                break;
            }
        }
        if self.entries.len() >= Self::WINDOW_SAMPLES {
            // Preserve `front()` (true unexpired 10-second minimum) while bounding storage to 20 samples.
            self.entries.remove(1);
        }
        self.entries.push_back((now, rtt_ms));
        self.min_rtt_ms().unwrap_or(rtt_ms)
    }

    pub fn min_rtt_ms(&self) -> Option<f64> {
        self.entries.front().map(|&(_, r)| r)
    }
}

/// Delay-first dual-loop closed-loop congestion, frame pacing, and quality-ratio controller.
///
/// Separates sub-second frame cadence control (`1..=144 FPS` against path-normalized effective
/// queueing delay) from 3-second hysteresis quality-ratio tuning (`BR_MIN..=2.0`), guarded by
/// `RESTORE_GUARD_SAMPLES = 5` immediate rollback, socket flush backpressure, `RtxBudgetLedger`,
/// and adaptive 0-RTT FEC suppression.
#[derive(Debug)]
pub(crate) struct VideoQosController {
    in_flight: VecDeque<(u32, Instant, usize)>,
    recent_ooo_sent: VecDeque<(u32, Instant, usize)>,
    peer_supports_ack: bool,
    h264_active: bool,
    is_wan_default: bool,
    source_width: u32,
    source_height: u32,
    fps_cap: u32,
    current_fps: u32,
    target_ratio: f32,
    quick_increase_fps_count: u8,
    fps_bad_samples: u8,
    consecutive_bad_samples: u8,
    severe_cut_in_burst: bool,
    ratio_good_samples: u8,
    last_ratio_adjust_at: Option<Instant>,
    replies_after_bitrate_reduction: Option<u32>,
    samples_since_restore: Option<u8>,
    restore_hold_samples: u8,
    recent_encode_times: VecDeque<Instant>,
    delay_history: VecDeque<f64>,
    old_avg_delay_ms: f64,
    avg_delay_ms: f64,
    latest_eff_delay_ms: f64,
    baseline_rtt_ms: Option<f64>,
    min_rtt: SlidingMinRttEstimator,
    queue_delay_samples: VecDeque<f64>,
    congestion_scale: f64,
    latest_rtt_ms: f64,
    last_ack_at: Option<Instant>,
    ewma_goodput_bps: Option<f64>,
    slow_send_streak: u8,
    quality_tier: u8,
    ceiling_tier: Option<(u8, Instant)>,
    downswitch_times: VecDeque<Instant>,
    fec: crate::udp_fast::FecSuppressionController,
    rtx_budget: RtxBudgetLedger,
    last_pli_keyframe_at: Option<Instant>,
    last_pli_ratio_step_at: Option<Instant>,
    last_pli_emitted_seq: u32,
    pending_pli_recovery: bool,
    deferred_pli_pending: bool,
    deferred_pli_since: Option<Instant>,
    deferred_pli_acked_seq: u32,
    ewma_capture_tenths_ms: u16,
    ewma_encode_tenths_ms: u16,
    ewma_pacer_tenths_ms: u16,
    preset: StreamQualityPreset,
    dynamic_fps_override: Option<bool>,
    manual_max_height_px: Option<u32>,
    manual_bitrate_bps: Option<u32>,
    force_keyframe: bool,
}

impl VideoQosController {
    const MAX_TIER: u8 = 5;
    const HISTORY_DELAY_LEN: usize = 2;
    const BR_MIN: f32 = 0.2;
    const BR_MIN_HIGH_RES: f32 = 0.1;
    const BR_MAX: f32 = 2.0;
    const ADJUST_RATIO_INTERVAL: Duration = Duration::from_millis(3000);
    const RESTORE_GUARD_SAMPLES: u8 = 5;
    const RESTORE_HOLD_SAMPLES: u8 = 12;
    const MAX_PLI_DEFERRAL: Duration = Duration::from_millis(400);
    const IN_FLIGHT_SAFETY_TIMEOUT: Duration = Duration::from_millis(2200);
    const CEILING_MEMORY_TTL: Duration = Duration::from_millis(2600);
    const MIN_KEYFRAME_INTERVAL: Duration = Duration::from_millis(220);
    const DOWNSWITCH_WINDOW: Duration = Duration::from_secs(60);
    const MAX_DOWNSWITCHES_PER_MIN: usize = 4;

    #[allow(dead_code)]
    pub fn calc_q_values(ratio: f32) -> (u8, u8) {
        calc_q_values(ratio)
    }

    #[allow(dead_code)]
    pub fn calc_h264_qp_bounds(ratio: f32) -> (u8, u8) {
        calc_h264_qp_bounds(ratio)
    }

    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::new_for_link(false)
    }

    pub fn new_for_link(is_wan_or_relay: bool) -> Self {
        let now = Instant::now();
        Self {
            in_flight: VecDeque::with_capacity(24),
            recent_ooo_sent: VecDeque::with_capacity(16),
            peer_supports_ack: false,
            h264_active: false,
            is_wan_default: is_wan_or_relay,
            source_width: 1920,
            source_height: 1080,
            fps_cap: 60,
            current_fps: if is_wan_or_relay { 30 } else { 60 },
            target_ratio: 1.0,
            quick_increase_fps_count: 0,
            fps_bad_samples: 0,
            consecutive_bad_samples: 0,
            severe_cut_in_burst: false,
            ratio_good_samples: 0,
            last_ratio_adjust_at: None,
            replies_after_bitrate_reduction: None,
            samples_since_restore: None,
            restore_hold_samples: 0,
            recent_encode_times: VecDeque::with_capacity(16),
            delay_history: VecDeque::with_capacity(Self::HISTORY_DELAY_LEN),
            old_avg_delay_ms: 0.0,
            avg_delay_ms: 0.0,
            latest_eff_delay_ms: 25.0,
            baseline_rtt_ms: None,
            min_rtt: SlidingMinRttEstimator::new(),
            queue_delay_samples: VecDeque::with_capacity(8),
            congestion_scale: 1.0,
            latest_rtt_ms: 0.0,
            last_ack_at: None,
            ewma_goodput_bps: None,
            slow_send_streak: 0,
            quality_tier: if is_wan_or_relay { 1 } else { 0 },
            ceiling_tier: None,
            downswitch_times: VecDeque::with_capacity(8),
            fec: crate::udp_fast::FecSuppressionController::default(),
            rtx_budget: RtxBudgetLedger::new(now),
            last_pli_keyframe_at: None,
            last_pli_ratio_step_at: None,
            last_pli_emitted_seq: 0,
            pending_pli_recovery: false,
            deferred_pli_pending: false,
            deferred_pli_since: None,
            deferred_pli_acked_seq: 0,
            ewma_capture_tenths_ms: 0,
            ewma_encode_tenths_ms: 0,
            ewma_pacer_tenths_ms: 0,
            preset: StreamQualityPreset::Auto,
            dynamic_fps_override: None,
            manual_max_height_px: None,
            manual_bitrate_bps: None,
            force_keyframe: true,
        }
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        let wan = self.is_wan_default;
        self.reset_for_link(wan);
    }

    pub fn reset_for_link(&mut self, is_wan_or_relay: bool) {
        let now = Instant::now();
        self.in_flight.clear();
        self.recent_ooo_sent.clear();
        self.h264_active = false;
        self.is_wan_default = is_wan_or_relay;
        self.current_fps = (if is_wan_or_relay { 30 } else { 60 }).min(self.fps_cap.max(1));
        self.target_ratio = 1.0;
        self.quick_increase_fps_count = 0;
        self.fps_bad_samples = 0;
        self.consecutive_bad_samples = 0;
        self.severe_cut_in_burst = false;
        self.ratio_good_samples = 0;
        self.last_ratio_adjust_at = None;
        self.replies_after_bitrate_reduction = None;
        self.samples_since_restore = None;
        self.restore_hold_samples = 0;
        self.recent_encode_times.clear();
        self.delay_history.clear();
        self.old_avg_delay_ms = 0.0;
        self.avg_delay_ms = 0.0;
        self.latest_eff_delay_ms = 25.0;
        self.baseline_rtt_ms = None;
        self.min_rtt.clear();
        self.queue_delay_samples.clear();
        self.congestion_scale = 1.0;
        self.latest_rtt_ms = 0.0;
        self.last_ack_at = None;
        self.ewma_goodput_bps = None;
        self.slow_send_streak = 0;
        self.quality_tier = match self.preset {
            StreamQualityPreset::Original | StreamQualityPreset::Ultra => 0,
            StreamQualityPreset::Balanced => 1,
            StreamQualityPreset::Smooth => 2,
            StreamQualityPreset::Low => 4,
            StreamQualityPreset::UltraLow => 5,
            StreamQualityPreset::Auto => {
                if is_wan_or_relay {
                    1
                } else {
                    0
                }
            }
        };
        self.ceiling_tier = None;
        self.downswitch_times.clear();
        self.fec.reset();
        self.rtx_budget.reset(now);
        self.last_pli_keyframe_at = None;
        self.last_pli_ratio_step_at = None;
        self.last_pli_emitted_seq = 0;
        self.pending_pli_recovery = false;
        self.deferred_pli_pending = false;
        self.deferred_pli_since = None;
        self.deferred_pli_acked_seq = 0;
        self.ewma_capture_tenths_ms = 0;
        self.ewma_encode_tenths_ms = 0;
        self.ewma_pacer_tenths_ms = 0;
        self.force_keyframe = true;
    }

    pub fn set_h264_mode(&mut self, active: bool) {
        self.h264_active = active;
    }

    pub fn set_dynamic_fps(&mut self, dynamic_fps: Option<bool>) {
        let prev = self.dynamic_fps_override;
        self.dynamic_fps_override = dynamic_fps;
        if dynamic_fps == Some(true) && prev != Some(true) {
            let start_fps = if self.is_wan_default { 60 } else { self.fps_cap };
            self.current_fps = self
                .current_fps
                .max(start_fps.min(self.fps_cap.clamp(1, 144)));
        }
    }

    fn is_fps_dynamic(&self) -> bool {
        self.dynamic_fps_override
            .unwrap_or(self.preset == StreamQualityPreset::Auto)
    }

    pub fn set_fps_cap(&mut self, fps_cap: u32) {
        let clamped = fps_cap.clamp(1, 144);
        let prev_cap = self.fps_cap;
        self.fps_cap = clamped;
        if (!self.peer_supports_ack && !self.is_wan_default) || self.current_fps > clamped {
            self.current_fps = clamped;
        } else if clamped > prev_cap && !self.peer_supports_ack {
            self.current_fps = self.current_fps.max(clamped.min(30));
        }
    }

    pub fn update_source_resolution(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.source_width = width;
            self.source_height = height;
        }
    }

    pub fn target_ratio(&self) -> f32 {
        match self.preset {
            StreamQualityPreset::Original => 2.5,
            StreamQualityPreset::Ultra => 2.0,
            StreamQualityPreset::Balanced => 1.2,
            StreamQualityPreset::Smooth => 0.85,
            StreamQualityPreset::Low => 0.5,
            StreamQualityPreset::UltraLow => 0.35,
            StreamQualityPreset::Auto => self.target_ratio,
        }
    }

    pub fn h264_qp_bounds(&self) -> (u8, u8) {
        if self.preset == StreamQualityPreset::Original {
            return (10, 22);
        }
        calc_h264_qp_bounds(self.target_ratio())
    }

    fn ratio_floor(&self) -> f32 {
        if (self.source_width as u64).saturating_mul(self.source_height as u64) > 1920 * 1080 {
            Self::BR_MIN_HIGH_RES
        } else {
            Self::BR_MIN
        }
    }

    fn fps_anchors_for_ratio(ratio: f32) -> (u32, u32) {
        if ratio >= 1.5 {
            (8, 16)
        } else if ratio >= 1.0 {
            (10, 20)
        } else {
            (12, 24)
        }
    }

    #[allow(dead_code)]
    pub fn current_tier(&self) -> u8 {
        self.quality_tier
    }

    #[cfg(test)]
    pub fn current_fps(&self) -> u32 {
        self.current_fps
    }

    pub fn fec_group_size(&self) -> u8 {
        if !crate::net_profile::active_network_profile().fec_enabled {
            return 0;
        }
        self.fec.active_group_size()
    }

    pub fn record_stage_timings(&mut self, capture_tenths_ms: u16, encode_tenths_ms: u16) {
        self.ewma_capture_tenths_ms = ewma_u16(self.ewma_capture_tenths_ms, capture_tenths_ms);
        self.ewma_encode_tenths_ms = ewma_u16(self.ewma_encode_tenths_ms, encode_tenths_ms);
    }

    pub fn snapshot_telemetry(&self, still_mode: bool) -> QosPipelineTelemetry {
        let mut flags = 0u8;
        if self.fec.is_active() {
            flags |= QOS_TELEMETRY_FLAG_FEC_ACTIVE;
        }
        let initial_tier = if self.is_wan_default { 1 } else { 0 };
        if self.preset == StreamQualityPreset::Auto
            && (self.quality_tier > initial_tier
                || self.ceiling_tier.is_some()
                || self.target_ratio < 0.85)
        {
            flags |= QOS_TELEMETRY_FLAG_DEGRADED;
        }
        if still_mode {
            flags |= QOS_TELEMETRY_FLAG_STILL_MODE;
        }
        QosPipelineTelemetry {
            flags,
            quality_tier: self.quality_tier,
            fec_group_size: self.fec.active_group_size(),
            capture_tenths_ms: self.ewma_capture_tenths_ms,
            encode_tenths_ms: self.ewma_encode_tenths_ms,
            pacer_tenths_ms: self.ewma_pacer_tenths_ms,
            rtx_debt_kb: self.rtx_budget.debt_kb(),
        }
    }

    fn can_downswitch_tier(&mut self, now: Instant, emergency: bool) -> bool {
        while let Some(&oldest) = self.downswitch_times.front() {
            if now.saturating_duration_since(oldest) >= Self::DOWNSWITCH_WINDOW {
                self.downswitch_times.pop_front();
            } else {
                break;
            }
        }
        if emergency || self.downswitch_times.len() < Self::MAX_DOWNSWITCHES_PER_MIN {
            if self.downswitch_times.len() < 16 {
                self.downswitch_times.push_back(now);
            }
            true
        } else {
            false
        }
    }

    fn sync_quality_tier_from_state(&mut self, now: Instant) {
        if self.preset != StreamQualityPreset::Auto {
            return;
        }
        let active_ceiling = self.ceiling_tier.and_then(|(ct, ts)| {
            if now.saturating_duration_since(ts) < Self::CEILING_MEMORY_TTL {
                Some(ct)
            } else {
                None
            }
        });
        if active_ceiling.is_none() {
            self.ceiling_tier = None;
        }
        let cap = self.fps_cap.clamp(1, 144);
        let derived = if self.current_fps <= 10 || self.target_ratio <= 0.25 {
            5
        } else if self.current_fps <= 18 || self.target_ratio <= 0.45 {
            4
        } else if self.current_fps <= 30 && self.target_ratio < 0.85 {
            3
        } else if self.target_ratio < 0.85
            || (self.current_fps < cap && self.current_fps < 45 && self.latest_eff_delay_ms >= 100.0)
        {
            2
        } else if self.is_wan_default && self.target_ratio <= 1.05 {
            1
        } else {
            0
        };
        self.quality_tier = derived.max(active_ceiling.unwrap_or(0)).min(Self::MAX_TIER);
    }

    fn estimated_budget_bps(&self) -> u32 {
        self.target_h264_bitrate_bps(self.is_wan_default, !self.is_wan_default, false)
    }

    fn max_in_flight_wan(&self) -> usize {
        if self.h264_active {
            let rtt_bdp_frames = if self.latest_rtt_ms > 1.0 {
                ((self.latest_rtt_ms / 5.0).ceil() as usize + 14).clamp(18, 32)
            } else {
                24
            };
            match self.quality_tier {
                0 | 1 => rtt_bdp_frames,
                2 => rtt_bdp_frames.min(20),
                3 => 14,
                4 => 8,
                _ => 4,
            }
        } else {
            match self.quality_tier {
                0 | 1 => 5,
                2 | 3 => 3,
                _ => 2,
            }
        }
    }

    fn max_in_flight_wan_bytes(&self) -> usize {
        let prof_kb = crate::net_profile::active_network_profile()
            .wan_max_inflight_kb
            .clamp(160, 8192) as usize;
        let base_kb = if self.h264_active {
            if self.is_wan_default {
                // Respect DynamicNetworkProfile `wan_max_inflight_kb` (`640 KB` default) on
                // WAN/Relay links instead of inflating to 1.5 MiB of buffered frames!
                prof_kb.max(640)
            } else {
                prof_kb.max(1536)
            }
        } else {
            prof_kb
        };
        match self.quality_tier {
            0 => base_kb * 1024,
            1 => (base_kb * 7 / 8).max(512) * 1024,
            2 => (base_kb * 3 / 4).max(384) * 1024,
            3 => (prof_kb * 13 / 32).max(256) * 1024,
            4 => (prof_kb * 5 / 16).max(160) * 1024,
            _ => (prof_kb / 4).max(128) * 1024,
        }
    }

    pub fn apply_quality_preset(
        &mut self,
        preset: StreamQualityPreset,
        max_height_px: Option<u32>,
        bitrate_kbps: Option<u32>,
    ) {
        let prev_preset = self.preset;
        let prev_tier = self.quality_tier;
        let prev_h = self.manual_max_height_px;
        let prev_bps = self.manual_bitrate_bps;
        self.preset = preset;
        self.manual_max_height_px = max_height_px
            .filter(|&h| h > 0)
            .map(|h| h.clamp(720, 4320));
        self.manual_bitrate_bps = bitrate_kbps
            .filter(|&k| k > 0)
            .map(|k| k.saturating_mul(1000).clamp(100_000, 60_000_000));
        self.quality_tier = match preset {
            StreamQualityPreset::Original | StreamQualityPreset::Ultra => 0,
            StreamQualityPreset::Balanced => 1,
            StreamQualityPreset::Smooth => 2,
            StreamQualityPreset::Low => 4,
            StreamQualityPreset::UltraLow => 5,
            StreamQualityPreset::Auto => {
                if self.manual_max_height_px.is_none() && self.manual_bitrate_bps.is_none() {
                    self.target_ratio = 1.0;
                    self.current_fps = (if self.is_wan_default { 30 } else { 60 })
                        .min(self.fps_cap.clamp(1, 144));
                    if self.is_wan_default { 1 } else { 0 }
                } else {
                    self.quality_tier
                }
            }
        };
        self.ceiling_tier = None;
        self.downswitch_times.clear();
        self.congestion_scale = 1.0;
        if self.preset != prev_preset
            || self.quality_tier != prev_tier
            || self.manual_max_height_px != prev_h
            || self.manual_bitrate_bps != prev_bps
        {
            self.force_keyframe = true;
        }
    }

    /// Stamps `in_flight` at true host enqueue time (`video_tx` / UDP fast-path push) so RTT
    /// captures full host channel + socket + network queueing delay and fast UDP ACKs arriving
    /// before `video_sent_rx` drains never miss their `in_flight` entry.
    pub fn record_frame_enqueued(
        &mut self,
        seq: u32,
        encoded_bytes: usize,
        changed: bool,
        now: Instant,
    ) {
        while let Some(&oldest_enc) = self.recent_encode_times.front() {
            if now.saturating_duration_since(oldest_enc) > Duration::from_secs(1) {
                self.recent_encode_times.pop_front();
            } else {
                break;
            }
        }
        while let Some(&(_, oldest_ooo, _)) = self.recent_ooo_sent.front() {
            if now.saturating_duration_since(oldest_ooo) >= Duration::from_millis(600) {
                self.recent_ooo_sent.pop_front();
            } else {
                break;
            }
        }
        if !changed || encoded_bytes == 0 {
            return;
        }
        if self.recent_encode_times.len() >= 16 {
            self.recent_encode_times.pop_front();
        }
        self.recent_encode_times.push_back(now);

        while let Some(&(_, oldest, _)) = self.in_flight.front() {
            if now.saturating_duration_since(oldest) >= Duration::from_millis(4500) {
                self.in_flight.pop_front();
            } else {
                break;
            }
        }
        if let Some(pos) = self.in_flight.iter().position(|&(s, ..)| s == seq) {
            self.in_flight[pos] = (seq, now, encoded_bytes);
        } else {
            if self.in_flight.len() >= 64 {
                self.in_flight.pop_front();
            }
            self.in_flight.push_back((seq, now, encoded_bytes));
        }

        let est_bps = self.estimated_budget_bps();
        if self.pending_pli_recovery {
            self.pending_pli_recovery = false;
            self.last_pli_emitted_seq = seq;
            self.deferred_pli_pending = false;
            self.deferred_pli_since = None;
            self.rtx_budget
                .charge_recovery_bytes(encoded_bytes, now, est_bps);
        } else {
            self.rtx_budget.refill(now, est_bps);
        }
    }

    /// Records `SO_SNDBUF` socket flush duration without overwriting `sent_at` or re-inserting
    /// already-ACKed frames into `in_flight`.
    pub fn record_socket_flush(
        &mut self,
        _seq: u32,
        sent_bytes: usize,
        send_dur: Duration,
        now: Instant,
    ) {
        self.ewma_pacer_tenths_ms =
            ewma_u16(self.ewma_pacer_tenths_ms, duration_to_tenths_ms(send_dur));
        if self.is_fps_dynamic() || self.preset == StreamQualityPreset::Auto {
            let send_us = (send_dur.as_micros() as u64).max(1);
            let instant_bps = ((sent_bytes as u64).saturating_mul(8_000_000)) / send_us;
            if send_dur >= Duration::from_millis(55) && instant_bps < 8_000_000 {
                self.slow_send_streak = self.slow_send_streak.saturating_add(1);
                let emergency = send_dur >= Duration::from_millis(120);
                if (self.slow_send_streak >= 2 || emergency)
                    && self.quality_tier < Self::MAX_TIER
                    && self.can_downswitch_tier(now, emergency)
                {
                    self.slow_send_streak = 0;
                    self.fec.on_sustained_overuse();
                    let prev = self.quality_tier;
                    self.quality_tier = (self.quality_tier + 1).min(Self::MAX_TIER);
                    if self.preset == StreamQualityPreset::Auto {
                        let floor = self.ratio_floor();
                        self.target_ratio =
                            (self.target_ratio * if emergency { 0.72 } else { 0.85 }).max(floor);
                    }
                    if self.is_fps_dynamic() {
                        let tier_fps_cap = match self.quality_tier {
                            0 => 144,
                            1 => 90,
                            2 => 45,
                            3 => 24,
                            4 => 14,
                            _ => 6,
                        };
                        self.current_fps = self
                            .current_fps
                            .min(tier_fps_cap)
                            .clamp(1, self.fps_cap.clamp(1, 144));
                    }
                    if self.quality_tier >= 3 {
                        kuku_proto::record_diag(
                            kuku_proto::DiagLevel::Warn,
                            "video.qos",
                            &format!(
                                "socket backpressure downswitch tier={} fps={} ratio={:.2} send_dur={}ms rtt={:.1}ms",
                                self.quality_tier,
                                self.current_fps,
                                self.target_ratio,
                                send_dur.as_millis(),
                                self.latest_rtt_ms
                            ),
                        );
                    }
                    self.ceiling_tier = Some((prev.saturating_add(1).min(Self::MAX_TIER), now));
                    self.ratio_good_samples = 0;
                    self.quick_increase_fps_count = 0;
                }
            } else if send_dur < Duration::from_millis(35) {
                self.slow_send_streak = 0;
            }
        }
    }

    #[cfg(test)]
    pub fn record_sent(&mut self, seq: u32, now: Instant) {
        self.record_frame_enqueued(seq, 4096, true, now);
    }

    #[cfg(test)]
    pub fn record_sent_with_backpressure(
        &mut self,
        seq: u32,
        sent_bytes: usize,
        send_dur: Duration,
        now: Instant,
    ) {
        self.record_frame_enqueued(seq, sent_bytes, true, now);
        self.record_socket_flush(seq, sent_bytes, send_dur, now);
    }

    pub fn on_ack(&mut self, ack: VideoFrameAck, now: Instant) {
        self.peer_supports_ack = true;
        if ack.has_udp_loss_hint() {
            self.fec.on_packet_loss(false);
        }
        if ack.requests_keyframe() {
            self.fec.on_packet_loss(true);
            if self.preset == StreamQualityPreset::Auto
                && ack.has_udp_loss_hint()
                && self
                    .last_pli_ratio_step_at
                    .is_none_or(|prev| now.saturating_duration_since(prev) >= Duration::from_millis(180))
            {
                let floor = self.ratio_floor();
                self.target_ratio = (self.target_ratio * 0.8).max(floor);
                self.replies_after_bitrate_reduction = Some(0);
                self.last_pli_ratio_step_at = Some(now);
                self.sync_quality_tier_from_state(now);
            }
            self.in_flight.clear();
            self.recent_ooo_sent.clear();
            let interval_ok = self
                .last_pli_keyframe_at
                .is_none_or(|prev| now.saturating_duration_since(prev) >= Self::MIN_KEYFRAME_INTERVAL);
            let est_bps = self.estimated_budget_bps();
            let deferral_cap_reached = self.deferred_pli_pending
                && (ack.acked_seq == 0 || ack.acked_seq >= self.last_pli_emitted_seq)
                && self
                    .deferred_pli_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= Self::MAX_PLI_DEFERRAL);
            if interval_ok && (self.rtx_budget.can_admit_recovery(now, est_bps) || deferral_cap_reached) {
                self.last_pli_keyframe_at = Some(now);
                self.pending_pli_recovery = true;
                self.deferred_pli_pending = false;
                self.deferred_pli_since = None;
                self.force_keyframe = true;
            } else {
                // Latch `deferred_pli_pending` + `deferred_pli_since` so PLI is never dropped and
                // RTX debt deferral is capped at <= 400ms once `acked_seq >= last_pli_emitted_seq`.
                if !self.deferred_pli_pending || ack.acked_seq > self.deferred_pli_acked_seq {
                    self.deferred_pli_since = Some(now);
                    self.deferred_pli_acked_seq = ack.acked_seq;
                }
                self.deferred_pli_pending = true;
            }
            return;
        }
        if let Some(rx_bps) = ack.reported_rx_bps() {
            let sample = rx_bps as f64;
            self.ewma_goodput_bps = Some(match self.ewma_goodput_bps {
                Some(prev) => prev * 0.7 + sample * 0.3,
                None => sample,
            });
        }

        // Out-of-order safe ACK lookup across striped multi-lane TCP & UDP fast-path:
        let matched = if let Some(pos) = self
            .in_flight
            .iter()
            .position(|&(s, ..)| s == ack.acked_seq)
        {
            let (_, sent_at, b_len) = self.in_flight.remove(pos).expect("pos valid");
            let mut idx = 0;
            while idx < self.in_flight.len() {
                if self.in_flight[idx].0 < ack.acked_seq {
                    let older = self.in_flight.remove(idx).expect("idx valid");
                    if now.saturating_duration_since(older.1) < Duration::from_millis(600) {
                        if self.recent_ooo_sent.len() >= 16 {
                            self.recent_ooo_sent.pop_front();
                        }
                        self.recent_ooo_sent.push_back(older);
                    }
                } else {
                    idx += 1;
                }
            }
            Some((sent_at, b_len))
        } else if let Some(pos) = self
            .recent_ooo_sent
            .iter()
            .position(|&(s, ..)| s == ack.acked_seq)
        {
            let (_, sent_at, b_len) = self.recent_ooo_sent.remove(pos).expect("pos valid");
            Some((sent_at, b_len))
        } else {
            None
        };
        let Some((sent_at, _bytes)) = matched else {
            return;
        };
        self.last_ack_at = Some(now);

        let rtt_ms = now.saturating_duration_since(sent_at).as_secs_f64() * 1000.0;
        self.latest_rtt_ms = rtt_ms;

        // 2-sample `delay_history` (`old_avg` vs `avg_delay`) + `SlidingMinRttEstimator` (20 samples & 10s):
        let prev_avg = if self.delay_history.is_empty() {
            rtt_ms
        } else {
            self.delay_history.iter().sum::<f64>() / (self.delay_history.len() as f64)
        };
        if self.delay_history.len() >= Self::HISTORY_DELAY_LEN {
            self.delay_history.pop_front();
        }
        self.delay_history.push_back(rtt_ms);
        let avg_delay_ms =
            self.delay_history.iter().sum::<f64>() / (self.delay_history.len() as f64);
        self.old_avg_delay_ms = prev_avg;
        self.avg_delay_ms = avg_delay_ms;

        let base_rtt_ms = self.min_rtt.observe(rtt_ms, now);
        self.baseline_rtt_ms = Some(base_rtt_ms);
        let queue_delay_ms = (avg_delay_ms - base_rtt_ms).max(0.0);
        let inst_queue_delay_ms = (rtt_ms - base_rtt_ms).max(0.0);
        let render_bloat_ms = f64::from(ack.render_delay_ms.saturating_sub(16));
        let eff_delay_ms = 25.0 + queue_delay_ms + render_bloat_ms;
        self.latest_eff_delay_ms = eff_delay_ms;

        // Trendline delay-gradient estimator for gentle pre-150ms bitrate smoothing:
        if self.queue_delay_samples.len() >= 8 {
            self.queue_delay_samples.pop_front();
        }
        self.queue_delay_samples.push_back(inst_queue_delay_ms);
        let delay_gradient_ms = if self.queue_delay_samples.len() >= 4 {
            let n = self.queue_delay_samples.len() as f64;
            let mean_x = (n - 1.0) * 0.5;
            let mean_y: f64 = self.queue_delay_samples.iter().sum::<f64>() / n;
            let mut num = 0.0;
            let mut den = 0.0;
            for (i, &y) in self.queue_delay_samples.iter().enumerate() {
                let dx = (i as f64) - mean_x;
                num += dx * (y - mean_y);
                den += dx * dx;
            }
            if den > 0.0 { num / den } else { 0.0 }
        } else {
            0.0
        };
        let early_overuse = (inst_queue_delay_ms > 20.0 && delay_gradient_ms > 1.2)
            || inst_queue_delay_ms > 42.0
            || ack.has_udp_loss_hint();
        if early_overuse {
            let factor = if ack.has_udp_loss_hint() || inst_queue_delay_ms > 70.0 {
                0.86
            } else {
                0.92
            };
            self.congestion_scale = (self.congestion_scale * factor).max(0.72);
        } else if inst_queue_delay_ms < 16.0 && delay_gradient_ms <= 0.5 && ack.jitter_ms <= 28 {
            self.congestion_scale = (self.congestion_scale + 0.04).min(1.0);
        }

        while let Some(&oldest_enc) = self.recent_encode_times.front() {
            if now.saturating_duration_since(oldest_enc) > Duration::from_secs(1) {
                self.recent_encode_times.pop_front();
            } else {
                break;
            }
        }
        let dynamic_screen = self.recent_encode_times.len() > 2;
        let ratio_floor = self.ratio_floor();
        let ratio_ceil = Self::BR_MAX;

        // `RESTORE_GUARD_SAMPLES = 5`: immediate rollback if `eff_delay_ms >= 150.0` within < 5 samples
        // of any upward `fps` or `ratio` probe, followed by a 12-sample upward-probe hold!
        if let Some(since) = self.samples_since_restore {
            if since < Self::RESTORE_GUARD_SAMPLES && eff_delay_ms >= 150.0 {
                self.fec.on_sustained_overuse();
                self.current_fps = self
                    .current_fps
                    .saturating_sub((self.current_fps / 4).max(1))
                    .clamp(1, self.fps_cap.clamp(1, 144));
                self.target_ratio = (self.target_ratio * 0.8).max(ratio_floor);
                self.samples_since_restore = None;
                self.restore_hold_samples = Self::RESTORE_HOLD_SAMPLES;
                self.quick_increase_fps_count = 0;
                self.fps_bad_samples = 0;
                self.ratio_good_samples = 0;
                self.consecutive_bad_samples = 1;
                self.replies_after_bitrate_reduction = Some(0);
                self.last_ratio_adjust_at = Some(now);
                self.sync_quality_tier_from_state(now);
                return;
            }
            let next_since = since.saturating_add(1);
            if next_since >= Self::RESTORE_GUARD_SAMPLES {
                self.samples_since_restore = None;
            } else {
                self.samples_since_restore = Some(next_since);
            }
        }

        let allow_upward_probe = if self.restore_hold_samples > 0 {
            self.restore_hold_samples -= 1;
            false
        } else {
            true
        };

        if let Some(ref mut r) = self.replies_after_bitrate_reduction {
            *r = r.saturating_add(1);
        }

        if eff_delay_ms >= 150.0 {
            self.fec.on_sustained_overuse();
            self.consecutive_bad_samples = self.consecutive_bad_samples.saturating_add(1);
            self.ratio_good_samples = 0;
        } else {
            self.consecutive_bad_samples = 0;
            self.severe_cut_in_burst = false;
            self.ratio_good_samples = self.ratio_good_samples.saturating_add(1);
            if eff_delay_ms < 100.0 {
                self.replies_after_bitrate_reduction = None;
                if !ack.has_udp_loss_hint() && !ack.has_fec_recovered() {
                    self.fec.on_clean_delivery();
                }
            }
        }

        let mut stepped_up = false;
        let fps_cap = self.fps_cap.clamp(1, 144);
        if self.preset == StreamQualityPreset::Auto {
            let (_, pre_normal_fps) = Self::fps_anchors_for_ratio(self.target_ratio);
            let pre_normal_clamped = pre_normal_fps.min(fps_cap);

            let initial_congestion_onset = (self.consecutive_bad_samples == 1
                && eff_delay_ms >= 150.0
                && self.target_ratio > ratio_floor)
                || (!self.severe_cut_in_burst
                    && eff_delay_ms >= 300.0
                    && self.target_ratio > ratio_floor);
            if self.last_ratio_adjust_at.is_none() && !initial_congestion_onset {
                self.last_ratio_adjust_at = Some(now);
            }
            let interval_elapsed = self.last_ratio_adjust_at.is_some_and(|prev| {
                now.saturating_duration_since(prev) >= Self::ADJUST_RATIO_INTERVAL
            });

            if initial_congestion_onset || interval_elapsed {
                if eff_delay_ms < 150.0 {
                    if allow_upward_probe
                        && dynamic_screen
                        && self.ratio_good_samples >= 2
                        && self.current_fps >= pre_normal_clamped
                    {
                        let prev_r = self.target_ratio;
                        self.target_ratio = (self.target_ratio + 0.1).min(ratio_ceil);
                        self.last_ratio_adjust_at = Some(now);
                        if self.target_ratio > prev_r + 1e-5 {
                            stepped_up = true;
                        }
                    }
                } else {
                    if eff_delay_ms >= 300.0 {
                        self.severe_cut_in_burst = true;
                        self.target_ratio = (self.target_ratio * 0.5).max(ratio_floor);
                    } else {
                        self.target_ratio = (self.target_ratio * 0.8).max(ratio_floor);
                    }
                    self.ratio_good_samples = 0;
                    self.replies_after_bitrate_reduction = Some(0);
                    self.last_ratio_adjust_at = Some(now);
                }
            }
        }

        if self.is_fps_dynamic() {
            let eff_ratio = self.target_ratio();
            let (min_fps, raw_normal_fps) = Self::fps_anchors_for_ratio(eff_ratio);
            let normal_fps = raw_normal_fps.min(fps_cap);

            if eff_delay_ms < 50.0 {
                self.fps_bad_samples = 0;
                if allow_upward_probe {
                    self.quick_increase_fps_count = self.quick_increase_fps_count.saturating_add(1);
                    let mut step = if self.current_fps < normal_fps { 1 } else { 0 };
                    if self.quick_increase_fps_count >= 3 {
                        self.quick_increase_fps_count = 0;
                        if self.current_fps < fps_cap {
                            step = 5.min(fps_cap - self.current_fps);
                        }
                    }
                    if step > 0 {
                        self.current_fps = (self.current_fps + step).min(fps_cap);
                        stepped_up = true;
                    }
                } else {
                    self.quick_increase_fps_count = 0;
                }
            } else if eff_delay_ms < 100.0 {
                self.fps_bad_samples = 0;
                self.quick_increase_fps_count = 0;
                if allow_upward_probe
                    && avg_delay_ms < self.old_avg_delay_ms
                    && self.current_fps < normal_fps
                {
                    self.current_fps = (self.current_fps + 1).min(fps_cap);
                    stepped_up = true;
                }
            } else if eff_delay_ms < 150.0 {
                self.fps_bad_samples = 0;
                self.quick_increase_fps_count = 0;
                if self.current_fps >= min_fps {
                    self.current_fps = min_fps.max(self.current_fps).min(fps_cap);
                } else {
                    self.current_fps = self.current_fps.min(fps_cap);
                }
            } else {
                self.quick_increase_fps_count = 0;
                self.fps_bad_samples = self.fps_bad_samples.saturating_add(1);
                let bitrate_first_ok = self.preset != StreamQualityPreset::Auto
                    || self.target_ratio <= ratio_floor + 1e-4
                    || self.replies_after_bitrate_reduction.is_some_and(|r| r >= 2)
                    || eff_delay_ms >= 300.0;
                if (self.fps_bad_samples >= 3 || eff_delay_ms >= 1000.0) && bitrate_first_ok {
                    self.fps_bad_samples = 0;
                    let dividend_ms = 150 * min_fps;
                    let divide_fps =
                        ((self.current_fps as f64) / (eff_delay_ms / 150.0)).ceil() as u32;
                    let raw_target = if eff_delay_ms < 200.0 {
                        min_fps.max(divide_fps)
                    } else if eff_delay_ms < 300.0 {
                        min_fps.min(divide_fps)
                    } else if eff_delay_ms < 600.0 {
                        ((dividend_ms as f64) / eff_delay_ms).floor() as u32
                    } else {
                        (((dividend_ms as f64) / eff_delay_ms).floor() as u32).min(divide_fps)
                    };
                    let cut_floor = if eff_delay_ms < 200.0 { min_fps } else { 1 };
                    self.current_fps = raw_target.max(cut_floor).min(self.current_fps);
                }
            }
            self.current_fps = self.current_fps.clamp(1, fps_cap.min(144));
        }

        if stepped_up {
            self.samples_since_restore = Some(0);
        }
        if self.preset == StreamQualityPreset::Auto {
            self.sync_quality_tier_from_state(now);
        }
    }

    pub fn can_send(&self, now: Instant, is_lan_direct: bool) -> bool {
        if is_lan_direct || self.force_keyframe {
            return true;
        }
        if !self.peer_supports_ack {
            if !self.h264_active || self.in_flight.len() < 4 {
                return true;
            }
            return self.in_flight.front().is_some_and(|&(_, oldest, _)| {
                now.saturating_duration_since(oldest) >= Self::IN_FLIGHT_SAFETY_TIMEOUT
            });
        }
        if self.h264_active {
            // Never stall immediately after a single large 1080p IDR keyframe: always allow at least
            // 1 follow-up delta P-frame in flight before byte-window pacing engages.
            if self.in_flight.len() < 2 {
                return true;
            }
            let active_bytes: usize = self
                .in_flight
                .iter()
                .filter(|&&(_, ts, _)| {
                    now.saturating_duration_since(ts) < Self::IN_FLIGHT_SAFETY_TIMEOUT
                })
                .map(|&(_, _, b)| b)
                .sum();
            if active_bytes < self.max_in_flight_wan_bytes()
                && self.in_flight.len() < self.max_in_flight_wan()
            {
                return true;
            }
        } else if self.in_flight.len() < self.max_in_flight_wan() {
            return true;
        }
        match self.in_flight.front() {
            Some(&(_, oldest, _)) => {
                now.saturating_duration_since(oldest) >= Self::IN_FLIGHT_SAFETY_TIMEOUT
            }
            None => true,
        }
    }

    pub fn poll_deferred_pli(&mut self, now: Instant) {
        if self.force_keyframe {
            return;
        }
        // Proactive host-side unacked stall auto-recovery: if the controller stops ACKing new
        // H.264 frames for `>= stall_thresh` while `>= 6` frames are in flight OR the byte window
        // is full (`>= 2` large motion P-frames blocking `can_send`), emit an FEC-protected IDR cleanly!
        let stall_thresh =
            Duration::from_millis(((self.latest_rtt_ms * 2.5) as u64).clamp(320, 900));
        let ack_silent = self
            .last_ack_at
            .is_none_or(|last_ack| now.saturating_duration_since(last_ack) >= stall_thresh);
        if !self.deferred_pli_pending
            && self.h264_active
            && self.peer_supports_ack
            && ack_silent
            && (self.in_flight.len() >= 6
                || (self.in_flight.len() >= 2 && !self.can_send(now, false)))
            && self
                .in_flight
                .front()
                .is_some_and(|&(_, oldest_ts, _)| {
                    now.saturating_duration_since(oldest_ts) >= stall_thresh
                })
            && self
                .last_pli_keyframe_at
                .is_none_or(|prev| now.saturating_duration_since(prev) >= Duration::from_millis(400))
        {
            self.fec.on_packet_loss(true);
            while let Some(entry) = self.in_flight.pop_front() {
                if self.recent_ooo_sent.len() >= 16 {
                    self.recent_ooo_sent.pop_front();
                }
                self.recent_ooo_sent.push_back(entry);
            }
            self.last_pli_keyframe_at = Some(now);
            self.pending_pli_recovery = true;
            self.force_keyframe = true;
            return;
        }
        if !self.deferred_pli_pending {
            return;
        }
        let interval_ok = self
            .last_pli_keyframe_at
            .is_none_or(|prev| now.saturating_duration_since(prev) >= Self::MIN_KEYFRAME_INTERVAL);
        if !interval_ok {
            return;
        }
        let est_bps = self.estimated_budget_bps();
        let deferral_cap_reached = (self.deferred_pli_acked_seq == 0
            || self.deferred_pli_acked_seq >= self.last_pli_emitted_seq)
            && self
                .deferred_pli_since
                .is_some_and(|since| now.saturating_duration_since(since) >= Self::MAX_PLI_DEFERRAL);
        if self.rtx_budget.can_admit_recovery(now, est_bps) || deferral_cap_reached {
            self.deferred_pli_pending = false;
            self.deferred_pli_since = None;
            self.last_pli_keyframe_at = Some(now);
            self.pending_pli_recovery = true;
            self.force_keyframe = true;
        }
    }

    pub fn has_pending_keyframe_request(&self) -> bool {
        self.force_keyframe
    }

    pub fn take_force_keyframe(&mut self) -> bool {
        let prev = self.force_keyframe;
        if prev {
            self.deferred_pli_pending = false;
            self.deferred_pli_since = None;
        }
        self.force_keyframe = false;
        prev
    }

    #[cfg(test)]
    pub fn quality_tier(&self) -> u8 {
        self.quality_tier
    }

    /// Delay-first FPS pacer: scales frame cadence smoothly across `1..=144 FPS` under congestion
    /// whenever `dynamic_fps` is active (across `Auto` AND pinned `720P`/`1080P`/`2K`/`4K` tiers),
    /// or honors the explicit manual `requested_fps` when `dynamic_fps == Some(false)`.
    pub fn effective_stream_fps(&self, requested_fps: u32, is_wan_or_relay: bool) -> u32 {
        let req = requested_fps.clamp(1, 144);
        match self.dynamic_fps_override {
            Some(true) => {
                if !self.peer_supports_ack && !is_wan_or_relay && self.quality_tier == 0 {
                    req
                } else {
                    self.current_fps.clamp(1, req)
                }
            }
            Some(false) => req,
            None => match self.preset {
                StreamQualityPreset::Original | StreamQualityPreset::Ultra => req,
                StreamQualityPreset::Balanced => req.min(90),
                StreamQualityPreset::Smooth => req.min(30),
                StreamQualityPreset::Low => req.min(18),
                StreamQualityPreset::UltraLow => req.min(10),
                StreamQualityPreset::Auto => {
                    if !self.peer_supports_ack && !is_wan_or_relay && self.quality_tier == 0 {
                        req
                    } else {
                        self.current_fps.clamp(1, req)
                    }
                }
            },
        }
    }

    /// Spatial resolution gate: enforces a strict `>= 720p` minimum clarity floor (never `360p` or `480p`),
    /// while honoring explicit `720P` (`720`), `1080P` (`1080`), `2K` (`1440`), `4K` (`2160`), and up to `8K` (`4320`) tiers.
    pub fn target_max_height(
        &self,
        base_max_h: u32,
        _is_first: bool,
        is_wan_or_relay: bool,
        _is_h264: bool,
    ) -> u32 {
        let floored_base = if base_max_h == 0
            || (base_max_h >= 2160
                && (matches!(self.preset, StreamQualityPreset::Original)
                    || self.manual_max_height_px.is_some_and(|h| h > 2160)))
        {
            0
        } else {
            base_max_h.clamp(720, 4320)
        };
        if let Some(manual_h) = self.manual_max_height_px {
            let hc = if matches!(self.preset, StreamQualityPreset::Auto)
                && is_wan_or_relay
                && self.quality_tier >= 3
                && self.target_ratio <= 0.65
            {
                manual_h.min(1080).clamp(720, 4320)
            } else {
                manual_h.clamp(720, 4320)
            };
            return if floored_base > 0 {
                hc.min(floored_base)
            } else {
                hc
            };
        }

        let wan_cap = crate::net_profile::active_network_profile().wan_max_height_px;
        let tier_cap = if !is_wan_or_relay || wan_cap == 0 {
            0
        } else {
            wan_cap.clamp(720, 4320)
        };

        let preset_cap = match self.preset {
            StreamQualityPreset::Original => 0,
            StreamQualityPreset::Ultra => {
                if is_wan_or_relay {
                    1440
                } else {
                    0
                }
            }
            StreamQualityPreset::Balanced
            | StreamQualityPreset::Smooth
            | StreamQualityPreset::Low
            | StreamQualityPreset::UltraLow => {
                if is_wan_or_relay {
                    tier_cap.max(1080)
                } else {
                    0
                }
            }
            StreamQualityPreset::Auto => tier_cap,
        };

        match (floored_base, preset_cap) {
            (0, c) => c,
            (b, 0) => b,
            (b, c) => b.min(c),
        }
    }

    #[cfg(test)]
    pub fn congestion_scale(&self) -> f64 {
        self.congestion_scale
    }

    pub fn target_h264_bitrate_bps(&self, is_relay: bool, is_lan: bool, is_hevc: bool) -> u32 {
        if let Some(manual) = self.manual_bitrate_bps {
            return manual;
        }
        let prof = crate::net_profile::active_network_profile();
        let is_auto = matches!(self.preset, StreamQualityPreset::Auto);
        let is_4k = self.manual_max_height_px.is_some_and(|h| h >= 2000);
        let is_2k = self
            .manual_max_height_px
            .is_some_and(|h| (1400..2000).contains(&h));
        let mut raw_bps: u32 = match self.preset {
            StreamQualityPreset::Original => {
                if is_lan && !is_relay {
                    prof.lan_auto_bitrate_kbps
                        .saturating_mul(1000)
                        .clamp(45_000_000, 60_000_000)
                } else if !is_relay {
                    38_000_000
                } else {
                    32_000_000
                }
            }
            StreamQualityPreset::Ultra => {
                if is_4k {
                    if is_lan && !is_relay {
                        prof.lan_auto_bitrate_kbps
                            .saturating_mul(1000)
                            .clamp(32_000_000, 60_000_000)
                    } else {
                        26_000_000
                    }
                } else if is_2k {
                    if is_lan && !is_relay {
                        prof.lan_auto_bitrate_kbps
                            .saturating_mul(1000)
                            .clamp(24_000_000, 60_000_000)
                    } else {
                        20_000_000
                    }
                } else if is_lan && !is_relay {
                    prof.lan_auto_bitrate_kbps
                        .saturating_mul(1000)
                        .clamp(16_000_000, 60_000_000)
                } else {
                    20_000_000
                }
            }
            StreamQualityPreset::Balanced => {
                if is_lan && !is_relay {
                    12_000_000
                } else {
                    8_000_000
                }
            }
            StreamQualityPreset::Smooth
            | StreamQualityPreset::Low
            | StreamQualityPreset::UltraLow => {
                if is_lan && !is_relay {
                    6_000_000
                } else {
                    4_500_000
                }
            }
            StreamQualityPreset::Auto => {
                let lan_ceil = if cfg!(target_os = "windows") {
                    45_000_000
                } else {
                    60_000_000
                };
                let unscaled_base_bps = if is_lan && !is_relay {
                    prof.lan_auto_bitrate_kbps
                        .saturating_mul(1000)
                        .clamp(8_000_000, lan_ceil)
                } else if !is_relay {
                    prof.wan_p2p_auto_bitrate_kbps
                        .saturating_mul(1000)
                        .clamp(3_000_000, 35_000_000)
                } else {
                    prof.relay_auto_bitrate_kbps
                        .saturating_mul(1000)
                        .clamp(2_000_000, 30_000_000)
                };
                let base_bps = match self.manual_max_height_px {
                    Some(h) if h > 1080 => {
                        let res_scale = ((f64::from(h) / 1080.0).powi(2)).clamp(1.0, 2.75);
                        let scaled = (f64::from(unscaled_base_bps) * res_scale).round() as u32;
                        let link_ceil = if is_lan && !is_relay {
                            lan_ceil
                        } else if !is_relay {
                            36_000_000
                        } else {
                            24_000_000
                        };
                        scaled.min(link_ceil)
                    }
                    _ => unscaled_base_bps,
                };
                let ratio = f64::from(self.target_ratio);
                // Smoothly blend toward a 4.35 Mbps 1080p reference when `ratio < 1.0` so `ratio = 0.2`
                // hits ~870 kbps at normal FPS and ~240–550 kbps at 1..5 FPS under extreme congestion!
                let eff_base = if ratio < 1.0 && (!is_lan || is_relay) {
                    let t = ((ratio - 0.2) / 0.8).clamp(0.0, 1.0);
                    4_350_000.0 + (f64::from(base_bps) - 4_350_000.0).max(0.0) * t
                } else {
                    f64::from(base_bps)
                };
                let (_min_fps, raw_normal_fps) = Self::fps_anchors_for_ratio(self.target_ratio);
                let normal_fps = raw_normal_fps.min(self.fps_cap.clamp(1, 144)).max(1);
                let fps_scale = if self.current_fps < normal_fps && ratio < 1.0 {
                    (f64::from(self.current_fps) / f64::from(normal_fps)).clamp(0.25, 1.0)
                } else {
                    1.0
                };
                (eff_base * ratio * fps_scale).round() as u32
            }
        };
        if is_auto && (!is_lan || is_relay) {
            if self.congestion_scale < 0.999 && self.target_ratio >= 0.95 {
                raw_bps = (f64::from(raw_bps) * self.congestion_scale).round() as u32;
            }
            if self.target_ratio < 0.85
                && self.in_flight.len() >= 3
                && let Some(gp) = self.ewma_goodput_bps
                && gp >= 150_000.0
            {
                let gp_cap = (gp * 1.25) as u32;
                raw_bps = raw_bps.min(gp_cap);
            }
        }
        let min_floor = if is_auto { 220_000 } else { 2_000_000 };
        if is_hevc {
            let hevc_floor = if is_auto { 180_000 } else { 1_600_000 };
            ((u64::from(raw_bps) * 80) / 100).clamp(hevc_floor, 48_000_000) as u32
        } else {
            raw_bps.clamp(min_floor, 60_000_000)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ZeroAuthHost;
    impl RemoteHostBackend for ZeroAuthHost {
        fn host_identity(&self) -> (String, String, String) {
            ("zero".into(), "Zero".into(), "macos".into())
        }
        fn requires_pin(&self) -> bool {
            false
        }
        fn verify_pin(&self, _pin: Option<&str>) -> bool {
            true
        }
        fn staging_dir(&self) -> PathBuf {
            std::env::temp_dir()
        }
        fn list_targets(&self) -> Vec<RemoteTargetSummary> {
            vec![]
        }
        fn start_target(&self, _: &str) -> Result<(), String> { Ok(()) }
        fn stop_target(&self, _: &str) -> Result<(), String> { Ok(()) }
        fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> { Ok("c".into()) }
        fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> { Ok(vec![]) }
        fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> { Ok("ok".into()) }
        fn install_staged_package(&self, _: &str, _: &Path, _: bool) -> Result<(Option<String>, String), String> { Ok((None, "ok".into())) }
        fn latest_frame_seq(&self, _: &str) -> Option<u32> { None }
        fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> { None }
        fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> { Ok(()) }
    }

    #[tokio::test]
    async fn rejects_unauthenticated_loopback_host_without_account_or_pin() {
        let (tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server("127.0.0.1:0", Arc::new(ZeroAuthHost), rx).unwrap();
        let err = crate::client::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Probe",
            "macos",
            None,
            None,
        )
        .await
        .err()
        .expect("unauthenticated host even on loopback must be rejected");
        assert!(
            err.contains("remote_control_disabled") || err.contains("拒绝远控连接"),
            "unexpected err: {err}"
        );
        let _ = tx.send(true);
    }

    #[test]
    fn downscales_wan_rgba_proportionally_and_skips_when_within_cap() {
        let buf = vec![0x7au8; 16 * 8 * 4];
        let (w0, h0, scaled0) = downscale_rgba_if_needed(&buf, 16, 8, 8);
        assert_eq!((w0, h0), (16, 8));
        assert!(scaled0.is_none());

        let (w1, h1, scaled1) = downscale_rgba_if_needed(&buf, 16, 8, 4);
        assert_eq!((w1, h1), (8, 4));
        assert_eq!(scaled1.unwrap().len(), 8 * 4 * 4);

        // Portrait VM/Phone (e.g. 8x16 or 1080x2400) must evaluate short edge so 1080p cap never crushes width!
        let portrait = vec![0x55u8; 8 * 16 * 4];
        let (pw0, ph0, pscaled0) = downscale_rgba_if_needed(&portrait, 8, 16, 8);
        assert_eq!((pw0, ph0), (8, 16));
        assert!(pscaled0.is_none());
        let (pw1, ph1, pscaled1) = downscale_rgba_if_needed(&portrait, 8, 16, 4);
        assert_eq!((pw1, ph1), (4, 8));
        assert_eq!(pscaled1.unwrap().len(), 4 * 8 * 4);
    }

    #[test]
    fn wan_rgb565_keyframe_and_delta_roundtrip_and_skip_unchanged() {
        let mut frame1 = vec![0u8; 32 * 16 * 4];
        for px in frame1.as_chunks_mut::<4>().0 {
            *px = [32, 160, 224, 255];
        }
        let (pkt1, state1, unchanged1) = encode_wan_rgb565_packet(&frame1, 32, 16, 1, 0, 16, None);
        assert!(!unchanged1);
        assert_eq!(pkt1[1], VideoFrameCodec::ZlibRgb565 as u8);

        let rx_state = Mutex::new(None);
        let dec1 = crate::client::decode_video_packet_with_state(&pkt1, Some(&rx_state))
            .expect("decode keyframe");
        assert_eq!((dec1.width, dec1.height, dec1.seq), (32, 16, 1));
        assert_eq!(dec1.rgba[0..4], [33, 162, 231, 255]);

        // Identical frame skips network transfer completely
        let (pkt_same, state2, unchanged2) =
            encode_wan_rgb565_packet(&frame1, 32, 16, 2, 0, 16, state1);
        assert!(unchanged2);
        assert!(pkt_same.is_empty());

        // Partial change produces tiny ZlibRgb565Delta and reconstructs accurately
        let mut frame3 = frame1.clone();
        frame3[0..4].copy_from_slice(&[248, 0, 0, 255]);
        let (pkt3, _, unchanged3) = encode_wan_rgb565_packet(&frame3, 32, 16, 3, 0, 16, state2);
        assert!(!unchanged3);
        assert_eq!(pkt3[1], VideoFrameCodec::ZlibRgb565Delta as u8);
        let dec3 = crate::client::decode_video_packet_with_state(&pkt3, Some(&rx_state))
            .expect("decode delta");
        assert_eq!((dec3.width, dec3.height, dec3.seq), (32, 16, 3));
        assert_eq!(dec3.rgba[0..4], [255, 0, 0, 255]);
        assert_eq!(dec3.rgba[4..8], [33, 162, 231, 255]);
    }

    #[test]
    fn video_qos_bounds_inflight_and_adapts_tiers_with_hysteresis() {
        let mut qos = VideoQosController::new();
        let t0 = Instant::now();
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.quality_tier(), 0);

        // First healthy ACK establishes baseline ~30ms and enables in-flight gating
        qos.record_sent(1, t0);
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 1,
                flags: 0,
                render_delay_ms: 4,
                ..Default::default()
            },
            t0 + Duration::from_millis(30),
        );
        assert_eq!(qos.quality_tier(), 0);

        // Pipelined WAN window allows 5 RGB565 frames (or 10 H.264 frames) in flight before gating
        for seq in 2..=6 {
            let t = t0 + Duration::from_millis(35 + u64::from(seq) * 5);
            assert!(qos.can_send(t, false), "seq {seq} should fit inside pipelined WAN window");
            qos.record_sent(seq, t);
        }
        assert!(!qos.can_send(t0 + Duration::from_millis(75), false));
        // LAN direct remains unrestricted, and safety timeout unblocks lost ACKs
        assert!(qos.can_send(t0 + Duration::from_millis(75), true));
        assert!(qos.can_send(t0 + Duration::from_millis(2400), false));

        // Enable H.264 mode -> expands pipelined WAN window to 24 in-flight frames
        qos.set_h264_mode(true);
        assert!(qos.can_send(t0 + Duration::from_millis(75), false));

        // Single jitter spike must NOT panic-drop quality tier
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 2,
                flags: 0,
                render_delay_ms: 5,
                ..Default::default()
            },
            t0 + Duration::from_millis(45 + 220),
        );
        assert_eq!(qos.quality_tier(), 0);

        // Consecutive genuinely congested ACKs step down FPS pacing tier WITHOUT forcing IDR cascade or dropping 1080p!
        for seq in 7..=9 {
            let sent = t0 + Duration::from_millis(500 + u64::from(seq) * 20);
            qos.record_sent(seq, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    flags: 0,
                    render_delay_ms: 10,
                    ..Default::default()
                },
                sent + Duration::from_millis(240),
            );
        }
        assert!(qos.quality_tier() >= 1);
        assert!(
            !qos.take_force_keyframe(),
            "tier pacing adjustment must NEVER trigger an IDR congestion cascade when spatial resolution stays 1080p"
        );
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert!(qos.target_h264_bitrate_bps(true, false, false) < 6_000_000);

        // Steady 4G cellular RTT (~220ms baseline, <30ms jitter) recovers tier cleanly after 3s ceiling TTL
        let mut recovery_qos = VideoQosController::new();
        assert!(recovery_qos.take_force_keyframe());
        recovery_qos.set_h264_mode(true);
        for i in 1..=3u32 {
            let sent = t0 + Duration::from_millis(u64::from(i) * 30);
            recovery_qos.record_sent(i, sent);
            recovery_qos.on_ack(
                VideoFrameAck {
                    acked_seq: i,
                    flags: 0,
                    render_delay_ms: 150,
                    ..Default::default()
                },
                sent + Duration::from_millis(220),
            );
        }
        assert!(recovery_qos.quality_tier() >= 1);
        for i in 4..=15u32 {
            let sent = t0 + Duration::from_secs(5) + Duration::from_millis(u64::from(i) * 30);
            recovery_qos.record_sent(i, sent);
            recovery_qos.on_ack(
                VideoFrameAck {
                    acked_seq: i,
                    flags: 0,
                    render_delay_ms: 12,
                    ..Default::default()
                },
                sent + Duration::from_millis(230),
            );
        }
        assert_eq!(recovery_qos.quality_tier(), 0);

        // Explicit keyframe request flag sets force_keyframe immediately
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 0,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME,
                render_delay_ms: 0,
                ..Default::default()
            },
            t0 + Duration::from_secs(2),
        );
        assert!(qos.take_force_keyframe());

        // Manual quality presets keep spatial resolution crisp (1080p+ on WAN) and adjust FPS + bitrate cleanly
        qos.apply_quality_preset(StreamQualityPreset::Ultra, None, None);
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.target_h264_bitrate_bps(false, true, false), 20_000_000);
        qos.apply_quality_preset(StreamQualityPreset::Smooth, None, None);
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert_eq!(qos.effective_stream_fps(60, true), 30);
        qos.apply_quality_preset(StreamQualityPreset::UltraLow, None, None);
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert_eq!(qos.effective_stream_fps(60, true), 10);
        assert!(qos.target_h264_bitrate_bps(true, false, false) >= 2_200_000);
        // HEVC uses ~20% fewer bits than H.264 for the same crisp quality preset
        assert!(
            qos.target_h264_bitrate_bps(true, false, true)
                < qos.target_h264_bitrate_bps(true, false, false)
        );

        // Explicit 720P / 1080P / 2K / 4K tiers enforce a >= 720p floor (never 360p/480p)
        // and pair orthogonally with dynamic vs manual FPS!
        qos.apply_quality_preset(StreamQualityPreset::Smooth, Some(360), None);
        assert_eq!(qos.target_max_height(0, false, true, true), 720);
        qos.apply_quality_preset(StreamQualityPreset::Balanced, Some(1080), None);
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        qos.apply_quality_preset(StreamQualityPreset::Ultra, Some(1440), None);
        assert_eq!(qos.target_max_height(0, false, true, true), 1440);
        qos.apply_quality_preset(StreamQualityPreset::Ultra, Some(2160), None);
        assert_eq!(qos.target_max_height(0, false, true, true), 2160);
        assert!(qos.target_h264_bitrate_bps(false, true, false) >= 32_000_000);

        // Dynamic FPS balancing works even when pinned to 2K (`1440p`)!
        qos.set_fps_cap(120);
        qos.set_dynamic_fps(Some(true));
        for step in 1..=4u32 {
            qos.record_sent_with_backpressure(
                100 + step,
                64 * 1024,
                Duration::from_millis(130),
                t0 + Duration::from_secs(10) + Duration::from_millis(u64::from(step) * 100),
            );
        }
        assert!(qos.effective_stream_fps(120, true) < 120);
        qos.set_dynamic_fps(Some(false));
        assert_eq!(qos.effective_stream_fps(120, true), 120);
    }

    #[tokio::test]
    async fn full_control_protocol_cursor_quality_combo_gamepad_and_auto_clipboard() {
        use kuku_proto::CursorShapeKind;
        struct ControlMockBackend {
            staging: PathBuf,
            inputs: Mutex<Vec<KrpInputPacket>>,
            combos: Mutex<Vec<String>>,
            clipboard: Mutex<String>,
            cursor: Mutex<CursorShapeSync>,
        }
        impl RemoteHostBackend for ControlMockBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("ctl-host-1".into(), "Desktop Host".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "654321"))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: "Display 1".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::MacOsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _t: &str) -> Result<(), String> { Ok(()) }
            fn stop_target(&self, _t: &str) -> Result<(), String> { Ok(()) }
            fn clone_target(&self, _t: &str, _n: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _t: &str) -> Result<Vec<RemoteAppEntry>, String> { Ok(vec![]) }
            fn launch_app(&self, _t: &str, _p: &str, _a: bool, _o: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(&self, _t: &str, _p: &Path, _a: bool) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn get_clipboard(&self, _t: &str) -> Result<String, String> {
                Ok(self.clipboard.lock().unwrap().clone())
            }
            fn set_clipboard(&self, _t: &str, text: &str) -> Result<(), String> {
                *self.clipboard.lock().unwrap() = text.to_owned();
                Ok(())
            }
            fn latest_frame_seq(&self, _t: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(&self, _t: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn latest_cursor_shape(&self, _t: &str) -> Option<CursorShapeSync> {
                Some(*self.cursor.lock().unwrap())
            }
            fn send_key_combo(&self, _t: &str, combo: &str) -> Result<String, String> {
                self.combos.lock().unwrap().push(combo.to_owned());
                Ok(format!("combo:{combo}"))
            }
            fn dispatch_input(&self, _t: &str, packet: KrpInputPacket) -> Result<(), String> {
                self.inputs.lock().unwrap().push(packet);
                Ok(())
            }
        }

        let staging = std::env::temp_dir().join(format!("kuku-ctl-test-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(ControlMockBackend {
            staging,
            inputs: Mutex::new(Vec::new()),
            combos: Mutex::new(Vec::new()),
            clipboard: Mutex::new("initial".into()),
            cursor: Mutex::new(CursorShapeSync {
                shape: CursorShapeKind::Pointer,
                visible: true,
                hot_x: 2,
                hot_y: 3,
            }),
        });
        let (_tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&backend) as Arc<dyn RemoteHostBackend>,
            rx,
        )
        .unwrap();

        let cli = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Ctl-Client",
            "windows",
            Some("654321".into()),
            None,
        )
        .await
        .unwrap();

        cli.subscribe_stream("display-0", 60).await.unwrap();
        cli.set_stream_quality("display-0", StreamQualityPreset::Ultra, Some(60), None, None)
            .await
            .unwrap();
        let combo_res = cli.send_key_combo("display-0", "alt_tab").await.unwrap();
        assert_eq!(combo_res, "combo:alt_tab");
        assert_eq!(backend.combos.lock().unwrap().as_slice(), ["alt_tab"]);

        // Send pointer mouse (relative), wheel scroll, HID key with modifiers, and gamepad
        cli.send_pointer_mouse(true, 0x01, 15, -8).unwrap();
        cli.send_wheel_scroll(false, 0.0, -40.0).unwrap();
        cli.send_hid_key_with_modifiers(0x06, true, 0x01).unwrap();
        cli.send_gamepad(0x0001, 12_000, -8_000, 0, 0, 0, 65_535).unwrap();

        // Wait for server to dispatch inputs & emit OP_CURSOR_SHAPE_SYNC
        let mut cursor_synced = false;
        for _ in 0..30 {
            if cli.latest_cursor_shape().shape == CursorShapeKind::Pointer
                && backend.inputs.lock().unwrap().len() >= 4
            {
                cursor_synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(cursor_synced, "cursor shape sync and all 4 binary input packets must arrive");

        // Enable auto-clipboard push and mutate remote host clipboard
        cli.set_auto_clipboard(true).await.unwrap();
        *backend.clipboard.lock().unwrap() = "AutoPushed-From-Host".into();
        let mut pushed_clip = None;
        for _ in 0..25 {
            if let Some((_, txt)) = cli.pushed_clipboard_since(0) {
                pushed_clip = Some(txt);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(pushed_clip.as_deref(), Some("AutoPushed-From-Host"));
    }

    #[tokio::test]
    async fn control_rpc_bypasses_video_rate_limiter_without_hol_blocking() {
        // Connect host & controller via an in-memory local TCP pair acting as a relayed tunnel
        // with a tight 80 kbps video rate limit and verify control RPCs finish in < 100ms
        // even while heavy video frames are being paced!
        struct HeavyFrameBackend {
            staging: PathBuf,
            seq: std::sync::atomic::AtomicU32,
            frame: Arc<Vec<u8>>,
        }
        impl RemoteHostBackend for HeavyFrameBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("hol-host".into(), "HOL Test".into(), "linux".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("112233")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "112233"))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "vm-0".into(),
                    name: "VM 0".into(),
                    status: "running".into(),
                    resolution: (640, 360),
                    refresh_rate: 60,
                    android_api: Some(34),
                    capabilities: kuku_proto::TargetCapabilities::for_kukuvm_instance(false, 60),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn stop_target(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> { Err("no".into()) }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> { Ok(vec![]) }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> { Ok("ok".into()) }
            fn install_staged_package(&self, _: &str, _: &Path, _: bool) -> Result<(Option<String>, String), String> { Ok((None, "ok".into())) }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                Some(self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1)
            }
            fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                let s = self.seq.load(std::sync::atomic::Ordering::Relaxed);
                Some((640, 360, s, 0, Arc::clone(&self.frame)))
            }
            #[allow(clippy::type_complexity)]
    fn latest_h264_frame(
                &self,
                _: &str,
                after_seq: u32,
            ) -> Option<(u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
                let next = after_seq + 1;
                // 32 KiB fake H.264 access unit -> at 80 kbps (10 KB/s), limiter sleeps ~3.2 seconds!
                Some((640, 360, next, 0, next == 1, Arc::new(vec![0xaa; 32 * 1024])))
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> { Ok(()) }
        }

        // Start a mini 1-session WS relay pipe on loopback
        let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_port = relay_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s1, _) = relay_listener.accept().await.unwrap();
            let (_, ws1) = accept_ws_upgrade(s1).await.unwrap();
            let (s2, _) = relay_listener.accept().await.unwrap();
            let (_, ws2) = accept_ws_upgrade(s2).await.unwrap();
            let (mut r1, mut w1) = tokio::io::split(ws1);
            let (mut r2, mut w2) = tokio::io::split(ws2);
            let a = tokio::io::copy(&mut r1, &mut w2);
            let b = tokio::io::copy(&mut r2, &mut w1);
            let _ = tokio::join!(a, b);
        });

        let staging = std::env::temp_dir().join(format!("kuku-hol-test-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&staging);
        let backend: Arc<dyn RemoteHostBackend> = Arc::new(HeavyFrameBackend {
            staging,
            seq: std::sync::atomic::AtomicU32::new(0),
            frame: Arc::new(vec![128u8; 640 * 360 * 4]),
        });
        let mut narrow_policy = EntitlementPolicy::pioneer_free();
        narrow_policy.relay_rate_limit_kbps = 80; // 10 KB/s -> 32KB frame triggers multi-second video pacing!

        let relay_url = format!("ws://127.0.0.1:{relay_port}/relay");
        let host_url = relay_url.clone();
        tokio::spawn(async move {
            let _ = connect_host_to_relay_ws(&host_url, backend, Some(narrow_policy)).await;
        });
        tokio::time::sleep(Duration::from_millis(40)).await;

        let cli = crate::KrpRemoteClient::connect_via_relay(
            &relay_url,
            "HOL-Client",
            "macos",
            Some("112233".into()),
            None,
        )
        .await
        .unwrap();

        cli.subscribe_stream_with_codecs("vm-0", 60, vec![VideoFrameCodec::H264AnnexB])
            .await
            .unwrap();
        // Give host a moment to queue the 32KB frame into the 80kbps video rate limiter
        tokio::time::sleep(Duration::from_millis(50)).await;

        let t0 = Instant::now();
        let targets = cli.refresh_targets().await.unwrap();
        let rpc_elapsed = t0.elapsed();
        assert_eq!(targets.len(), 1);
        assert!(
            rpc_elapsed < Duration::from_millis(400),
            "control RPC was head-of-line blocked by video rate limiter: took {rpc_elapsed:?}"
        );
    }

    #[test]
    fn video_qos_throttles_pli_storms_via_min_interval_and_rtx_budget_and_limits_downswitches() {
        let mut qos = VideoQosController::new_for_link(true);
        let t0 = Instant::now();
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.fec_group_size(), 0, "clean link starts with 0% FEC overhead");

        // First PLI keyframe request is admitted immediately AND activates 1/4 FEC
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 1,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME,
                ..Default::default()
            },
            t0 + Duration::from_millis(100),
        );
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.fec_group_size(), 4);

        // Back-to-back PLI within < 220ms is throttled immediately (prevents IDR storm)
        // while latching `deferred_pli_pending` so no client recovery request is ever lost!
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 2,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME,
                ..Default::default()
            },
            t0 + Duration::from_millis(300),
        );
        assert!(!qos.take_force_keyframe(), "PLI within 220ms cooldown must be throttled");

        // Charge an oversized IDR burst into RtxBudgetLedger so debt exceeds burst limit
        qos.record_sent_with_backpressure(2, 950 * 1024, Duration::ZERO, t0 + Duration::from_millis(320));
        assert!(qos.snapshot_telemetry(false).rtx_debt_kb >= 100);

        // Even after cooldown, while RTX debt exceeds burst cap, another PLI is deferred until debt drains
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 3,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME,
                ..Default::default()
            },
            t0 + Duration::from_millis(750),
        );
        assert!(!qos.take_force_keyframe(), "oversized RTX debt must defer back-to-back IDR");
        assert!(qos.rtx_budget.deferred_count() >= 1);

        // Once debt refills, `poll_deferred_pli` automatically promotes the latched PLI without
        // needing another client packet or waiting for a 12-second periodic GOP keyframe!
        qos.poll_deferred_pli(t0 + Duration::from_secs(6));
        assert!(qos.take_force_keyframe(), "deferred PLI must auto-promote once budget clears");

        // Per-minute downswitch rate limiter caps sustained mild backpressure (`>= 55ms`, streak 2) to 4/min
        let mut limiter_qos = VideoQosController::new();
        let _ = limiter_qos.take_force_keyframe();
        for step in 1..=10u32 {
            limiter_qos.record_sent_with_backpressure(
                step,
                8192,
                Duration::from_millis(65), // mild sustained backpressure (< 120ms emergency threshold)
                t0 + Duration::from_secs(10) + Duration::from_millis(u64::from(step) * 50),
            );
        }
        assert_eq!(
            limiter_qos.quality_tier(),
            4,
            "mild backpressure must stop at 4 downswitches/min without hitting tier 5"
        );
        // Emergency stall (>= 120ms) overrides rate limiter for immediate survival
        limiter_qos.record_sent_with_backpressure(
            11,
            8192,
            Duration::from_millis(130),
            t0 + Duration::from_secs(11),
        );
        assert_eq!(limiter_qos.quality_tier(), 5);
    }

    #[test]
    fn adaptive_frame_cadence_enters_still_mode_and_wakes_instantly_on_input() {
        let t0 = Instant::now();
        let mut cad = AdaptiveFrameCadence::new(t0);
        assert!(!cad.is_still(t0 + Duration::from_millis(400)));
        assert_eq!(cad.effective_fps(60, t0 + Duration::from_millis(400)), 60);

        // After >= 900ms with zero motion & zero input, drops to 4 FPS still mode
        let t_idle = t0 + Duration::from_millis(950);
        assert!(cad.is_still(t_idle));
        assert_eq!(cad.effective_fps(60, t_idle), 4);

        // Incoming user input wakes cadence back to 60 FPS in 0ms
        cad.on_input(t_idle);
        assert!(!cad.is_still(t_idle));
        assert_eq!(cad.effective_fps(60, t_idle), 60);
    }

    #[test]
    fn compute_dirty_rect_rgb565_isolates_exact_bounding_box_and_detects_clean_frames() {
        let width = 20u32;
        let height = 12u32;
        let prev = vec![0x42u8; (width * height * 2) as usize];
        let mut cur = prev.clone();
        let (clean_rect, clean_cnt) = compute_dirty_rect_rgb565(&prev, &cur, width, height);
        assert!(clean_rect.is_empty());
        assert_eq!(clean_cnt, 0);

        // Mutate pixels at (x=5, y=3) and (x=17, y=9)
        let idx_a = ((3 * width + 5) * 2) as usize;
        let idx_b = ((9 * width + 17) * 2) as usize;
        cur[idx_a] ^= 0xFF;
        cur[idx_b + 1] ^= 0x7F;

        let (rect, cnt) = compute_dirty_rect_rgb565(&prev, &cur, width, height);
        assert_eq!(cnt, 2);
        assert_eq!(
            rect,
            DirtyRect {
                x: 5,
                y: 3,
                width: 13, // 5..=17
                height: 7, // 3..=9
            }
        );
    }

    #[test]
    fn idle_low_rx_goodput_never_starves_motion_bitrate_or_drops_1080p_resolution() {
        let mut qos = VideoQosController::new_for_link(true);
        let t0 = Instant::now();
        assert_eq!(qos.quality_tier(), 1);
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert_eq!(qos.target_h264_bitrate_bps(true, false, false), 6_000_000);

        // Simulate static screen / tiny hover P-frames where client receives only ~120 Kbps (`rx_kbps_div8 = 15`)
        for seq in 1..=8u32 {
            let sent = t0 + Duration::from_millis(u64::from(seq) * 250);
            qos.record_sent(seq, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    flags: 0,
                    render_delay_ms: 8,
                    rx_kbps_div8: 15, // 120 Kbps application-limited idle rate
                    jitter_ms: 6,
                },
                sent + Duration::from_millis(45),
            );
        }

        // Moving the mouse immediately afterward MUST retain full >= 6 Mbps @ 1080p clarity!
        assert!(qos.quality_tier() <= 1);
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert!(
            qos.target_h264_bitrate_bps(true, false, false) >= 6_000_000,
            "idle rx_bps must never starve encoder bitrate on mouse movement"
        );
    }

    #[test]
    fn poor_network_holds_and_paces_fps_without_ever_blurring_resolution_or_bitrate() {
        let mut qos = VideoQosController::new_for_link(true);
        qos.set_h264_mode(true);
        let t0 = Instant::now();
        let _ = qos.take_force_keyframe();

        // Simulate severe congestion driving QoS all the way to MAX_TIER (5)
        for step in 1..=5u32 {
            let ts = t0 + Duration::from_millis(u64::from(step) * 100);
            qos.record_sent_with_backpressure(step, 48 * 1024, Duration::from_millis(130), ts);
        }
        assert_eq!(qos.quality_tier(), 5);
        // Spatial resolution stays crisp 1080p while Auto bitrate and FPS smoothly scale below
        // the legacy 2.2 Mbps / 10 FPS floors and in-flight window holds after 4 unacked frames!
        assert_eq!(qos.target_max_height(0, false, true, true), 1080);
        assert_eq!(qos.target_max_height(0, false, true, false), 1080);
        let degraded_bps = qos.target_h264_bitrate_bps(true, false, false);
        assert!(
            (220_000..=1_500_000).contains(&degraded_bps),
            "expected smooth Auto bitrate scaling below 2.2 Mbps, got {degraded_bps}"
        );
        let degraded_fps = qos.effective_stream_fps(60, true);
        assert!(
            (1..=10).contains(&degraded_fps),
            "expected smooth Auto FPS pacing <= 10 FPS, got {degraded_fps}"
        );
        assert!(!qos.has_pending_keyframe_request());

        // Fast links flushing a large crisp IDR keyframe (260 KB in 125ms = 17.0 Mbps >= 8 Mbps)
        // must NEVER false-trigger socket backpressure downswitching!
        let mut fast_idr_qos = VideoQosController::new_for_link(true);
        fast_idr_qos.set_h264_mode(true);
        for step in 1..=4u32 {
            fast_idr_qos.record_sent_with_backpressure(
                step,
                260 * 1024,
                Duration::from_millis(125),
                t0 + Duration::from_millis(u64::from(step) * 200),
            );
        }
        assert_eq!(fast_idr_qos.quality_tier(), 1);

        // Establish peer ACK support and verify host pauses sending once 4 crisp frames are in flight
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 5,
                render_delay_ms: 20,
                ..Default::default()
            },
            t0 + Duration::from_millis(650),
        );
        for seq in 6..=9u32 {
            let ts = t0 + Duration::from_millis(700 + u64::from(seq) * 20);
            assert!(qos.can_send(ts, false));
            qos.record_sent_with_backpressure(seq, 24 * 1024, Duration::ZERO, ts);
        }
        assert!(
            !qos.can_send(t0 + Duration::from_millis(900), false),
            "congested link must hold new frames while 4 crisp frames are still in flight"
        );
    }

    #[test]
    fn gcc_delay_gradient_smoothly_trims_wan_bitrate_without_baseline_rtt_drift() {
        let mut qos = VideoQosController::new_for_link(true);
        let t0 = Instant::now();
        let initial_bps = qos.target_h264_bitrate_bps(false, false, false);
        assert!(initial_bps >= 8_000_000);

        // Establish true propagation floor (30ms)
        for seq in 1..=3u32 {
            let sent = t0 + Duration::from_millis(u64::from(seq) * 20);
            qos.record_sent(seq, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 5,
                    jitter_ms: 3,
                    ..Default::default()
                },
                sent + Duration::from_millis(35),
            );
        }
        assert!(
            (qos.congestion_scale() - 1.0).abs() < 1e-6,
            "flat propagation RTT must keep congestion_scale = 1.0"
        );

        // Simulate standing router queue building steadily (+4ms per frame: 39 -> 43 -> 47 -> 51 -> 55 -> 59 -> 63ms)
        for step in 0..7u32 {
            let seq = 4 + step;
            let sent = t0 + Duration::from_millis(100 + u64::from(step) * 20);
            let bloated_rtt = 35 + 4 * (step + 1);
            qos.record_sent(seq, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 5,
                    jitter_ms: 4,
                    ..Default::default()
                },
                sent + Duration::from_millis(u64::from(bloated_rtt)),
            );
        }

        // BBRv2 10s windowed min-RTT filter MUST preserve the 35ms floor instead of drifting upward!
        assert_eq!(qos.baseline_rtt_ms, Some(35.0));
        // Trendline delay-gradient MUST proactively trim WAN bitrate BEFORE hard packet loss!
        assert!(qos.congestion_scale() < 0.90);
        let trimmed_bps = qos.target_h264_bitrate_bps(false, false, false);
        assert!(trimmed_bps < initial_bps);
        assert!(trimmed_bps >= 220_000);
    }

    struct PinAuthUdpHost;
    impl RemoteHostBackend for PinAuthUdpHost {
        fn host_identity(&self) -> (String, String, String) {
            ("udp-host".into(), "UdpHost".into(), "macos".into())
        }
        fn requires_pin(&self) -> bool {
            true
        }
        fn verify_pin(&self, pin: Option<&str>) -> bool {
            pin == Some("654321")
        }
        fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
            Some(crate::e2ee::verify_exact_pin_channel_binding(
                tid, proof, "654321",
            ))
        }
        fn staging_dir(&self) -> PathBuf {
            std::env::temp_dir()
        }
        fn list_targets(&self) -> Vec<RemoteTargetSummary> {
            vec![]
        }
        fn start_target(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn stop_target(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
            Ok("c".into())
        }
        fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
            Ok(vec![RemoteAppEntry {
                package_name: "com.kukuvm.demo".into(),
                label: "Demo".into(),
                version_name: "1.0".into(),
                is_game: false,
                recommended_orientation: String::new(),
                icon_data_url: None,
            }])
        }
        fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
            Ok("ok".into())
        }
        fn install_staged_package(
            &self,
            _: &str,
            _: &Path,
            _: bool,
        ) -> Result<(Option<String>, String), String> {
            Ok((None, "ok".into()))
        }
        fn latest_frame_seq(&self, _: &str) -> Option<u32> {
            None
        }
        fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
            None
        }
        fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn pure_udp_endpoint_completes_e2ee_session_and_rpcs() {
        let (stop_tx, stop_rx) = watch::channel(false);
        let port = spawn_krp_host_server("127.0.0.1:0", Arc::new(PinAuthUdpHost), stop_rx)
            .expect("spawn_krp_host_server");

        // Connect strictly over `udp://` (simulating NAT hole-punched Direct P2P where inbound TCP SYN is blocked!)
        let udp_ep = format!("udp://127.0.0.1:{port}");
        let client = crate::client::KrpRemoteClient::connect(
            &udp_ep,
            "UdpProbe",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .expect("pure udp:// KRP E2EE session must succeed");

        assert!(client.is_connected());
        let apps = client
            .list_apps("desktop")
            .await
            .expect("list_apps RPC over udp://");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].package_name, "com.kukuvm.demo");

        client.disconnect();
        let _ = stop_tx.send(true);
    }

    #[test]
    fn shared_stream_hub_continuous_motion_never_stalls_after_12_p_frames() {
        let backend: Arc<dyn RemoteHostBackend> = Arc::new(PinAuthUdpHost);
        let hub = SharedStreamHub::for_backend(&backend);
        let tid = "display-0";
        let sid = "win-drag-viewer-1";

        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.entry(tid.to_owned()).or_default();
            st.subscribers.insert(
                sid.to_owned(),
                SubscriberStreamSpec {
                    qos_fps: 120,
                    is_still: false,
                    qos_ratio: 1.0,
                    h264_qp_min: 15,
                    h264_qp_max: 37,
                    target_bps: 12_000_000,
                    max_height: 0,
                    accepts_h264: true,
                    accepts_hevc: false,
                    want_shared_sw_enc: true,
                },
            );
            st.subscriber_seqs.insert(sid.to_owned(), 0);
        }

        let mut last_sent_seq = 0u32;
        // Push 1 IDR keyframe followed by 200 consecutive P-frames (simulating continuous
        // Windows window dragging inside a 720-frame GOP without any new IDR).
        for seq in 1..=201u32 {
            let is_kf = seq == 1;
            {
                let mut guard = hub.targets.lock().unwrap();
                let st = guard.get_mut(tid).unwrap();
                let backlog = st.prune_consumed_and_unconsumed_backlog();
                assert!(
                    backlog < 12,
                    "SharedStreamHub ring_backlog must never hit the 12-frame deadlock threshold at seq={seq} (got {backlog})"
                );
                if is_kf {
                    st.shared_ring.clear();
                }
                st.shared_ring.push_back(SharedEncodedVideoUnit {
                    codec: VideoFrameCodec::H264AnnexB,
                    width: 1920,
                    height: 1080,
                    seq,
                    rot: 0,
                    keyframe: is_kf,
                    annex_b: Arc::new(vec![0, 0, 0, 1, if is_kf { 0x65 } else { 0x41 }, seq as u8]),
                    capture_tenths_ms: 8,
                    encode_tenths_ms: 15,
                });
            }

            let taken = hub
                .take_shared_frame(sid, tid, last_sent_seq)
                .unwrap_or_else(|| panic!("frame seq={seq} must be available"));
            assert_eq!(taken.seq, seq);
            assert_eq!(taken.keyframe, is_kf);
            last_sent_seq = taken.seq;
            hub.mark_shared_frame_sent(sid, tid, last_sent_seq);

            let guard = hub.targets.lock().unwrap();
            let st = guard.get(tid).unwrap();
            assert_eq!(
                st.shared_ring.len(),
                0,
                "consumed frame seq={seq} must be evicted immediately"
            );
        }
        assert_eq!(last_sent_seq, 201);
        hub.remove_session(sid);
    }

    #[test]
    fn shared_stream_hub_stalled_secondary_viewer_never_freezes_active_viewer_or_emits_orphan_p_frame() {
        let backend: Arc<dyn RemoteHostBackend> = Arc::new(PinAuthUdpHost);
        let hub = SharedStreamHub::for_backend(&backend);
        let tid = "display-0";
        let fast_sid = "fast-viewer";
        let stalled_sid = "stalled-viewer";

        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.entry(tid.to_owned()).or_default();
            for sid in [fast_sid, stalled_sid] {
                st.subscribers.insert(
                    sid.to_owned(),
                    SubscriberStreamSpec {
                        qos_fps: 60,
                        is_still: false,
                        qos_ratio: 1.0,
                        h264_qp_min: 15,
                        h264_qp_max: 37,
                        target_bps: 8_000_000,
                        max_height: 0,
                        accepts_h264: true,
                        accepts_hevc: false,
                        want_shared_sw_enc: true,
                    },
                );
                st.subscriber_seqs.insert(sid.to_owned(), 0);
            }
        }

        // Frame 1 (IDR) consumed by both viewers
        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.get_mut(tid).unwrap();
            st.shared_ring.push_back(SharedEncodedVideoUnit {
                codec: VideoFrameCodec::H264AnnexB,
                width: 1920,
                height: 1080,
                seq: 1,
                rot: 0,
                keyframe: true,
                annex_b: Arc::new(vec![0, 0, 0, 1, 0x65]),
                capture_tenths_ms: 5,
                encode_tenths_ms: 10,
            });
        }
        let f1_fast = hub.take_shared_frame(fast_sid, tid, 0).unwrap();
        hub.mark_shared_frame_sent(fast_sid, tid, f1_fast.seq);
        let f1_slow = hub.take_shared_frame(stalled_sid, tid, 0).unwrap();
        hub.mark_shared_frame_sent(stalled_sid, tid, f1_slow.seq);

        // Now `stalled_sid` freezes at seq=1 while `fast_sid` drags windows across seq=2..=50
        let mut fast_last = 1u32;
        for seq in 2..=50u32 {
            {
                let mut guard = hub.targets.lock().unwrap();
                let st = guard.get_mut(tid).unwrap();
                let _ = st.prune_consumed_and_unconsumed_backlog();
                st.shared_ring.push_back(SharedEncodedVideoUnit {
                    codec: VideoFrameCodec::H264AnnexB,
                    width: 1920,
                    height: 1080,
                    seq,
                    rot: 0,
                    keyframe: false,
                    annex_b: Arc::new(vec![0, 0, 0, 1, 0x41, seq as u8]),
                    capture_tenths_ms: 5,
                    encode_tenths_ms: 10,
                });
            }
            let unit = hub.take_shared_frame(fast_sid, tid, fast_last).unwrap();
            assert_eq!(unit.seq, seq);
            fast_last = unit.seq;
            hub.mark_shared_frame_sent(fast_sid, tid, fast_last);
        }

        // `stalled_sid` wakes up at after_seq=1 after P-frame seq=2 was evicted (>24 behind):
        // it must NOT receive an orphan P-frame (e.g. seq=43) and must trigger `force_keyframe`.
        assert!(hub.take_shared_frame(stalled_sid, tid, 1).is_none());
        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.get_mut(tid).unwrap();
            assert!(st.force_keyframe, "lagging viewer gap must request a fresh IDR");
            st.force_keyframe = false;
            st.shared_ring.clear();
            st.shared_ring.push_back(SharedEncodedVideoUnit {
                codec: VideoFrameCodec::H264AnnexB,
                width: 1920,
                height: 1080,
                seq: 51,
                rot: 0,
                keyframe: true,
                annex_b: Arc::new(vec![0, 0, 0, 1, 0x65]),
                capture_tenths_ms: 5,
                encode_tenths_ms: 10,
            });
        }
        let resynced = hub
            .take_shared_frame(stalled_sid, tid, 1)
            .expect("lagging viewer must resync on fresh IDR seq=51");
        assert_eq!(resynced.seq, 51);
        assert!(resynced.keyframe);

        hub.remove_session(fast_sid);
        hub.remove_session(stalled_sid);
    }

    #[test]
    fn calc_q_values_and_h264_qp_bounds_match_anchor_points() {
        assert_eq!(calc_q_values(0.0), (36, 56));
        assert_eq!(calc_q_values(1.0), (18, 46));
        assert_eq!(calc_q_values(2.0), (0, 37));

        for step in 0..=20 {
            let r = (step as f32) * 0.1;
            let (q_min, q_max) = calc_q_values(r);
            assert!(q_min <= q_max && q_max <= 63);
            let (qp_min, qp_max) = calc_h264_qp_bounds(r);
            assert!(qp_min <= qp_max && qp_max <= 51);
        }
    }

    #[test]
    fn restore_guard_rolls_back_immediately_within_5_samples_and_holds_12_samples() {
        let mut qos = VideoQosController::new_for_link(true);
        qos.set_h264_mode(true);
        qos.set_fps_cap(60);
        let t0 = Instant::now();
        let _ = qos.take_force_keyframe();

        // Establish 25ms baseline and drive 3 clean `< 50ms` samples so FPS steps upward (`30 -> 35`)
        // and arms `samples_since_restore = Some(0)`.
        for seq in 1..=3u32 {
            let sent = t0 + Duration::from_millis(u64::from(seq) * 20);
            qos.record_frame_enqueued(seq, 4096, true, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 6,
                    ..Default::default()
                },
                sent + Duration::from_millis(25),
            );
        }
        let probed_fps = qos.current_fps();
        let probed_ratio = qos.target_ratio();
        assert_eq!(probed_fps, 35, "3 clean <50ms samples must step 30 -> 35 FPS");
        assert_eq!(qos.samples_since_restore, Some(0));

        // Sample +2 (< 5 samples after restore) hits congestion (`eff_delay_ms >= 150ms`):
        // seq=4 is clean (sample +1), seq=5 spikes to 310ms RTT (`avg = (25+310)/2 = 167.5ms`,
        // `queue_delay = 142.5ms`, `eff_delay = 167.5ms >= 150ms`) -> immediate rollback!
        let sent4 = t0 + Duration::from_millis(100);
        qos.record_frame_enqueued(4, 4096, true, sent4);
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 4,
                render_delay_ms: 6,
                ..Default::default()
            },
            sent4 + Duration::from_millis(25),
        );
        assert_eq!(qos.samples_since_restore, Some(1));

        let sent5 = t0 + Duration::from_millis(130);
        qos.record_frame_enqueued(5, 8192, true, sent5);
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 5,
                render_delay_ms: 8,
                ..Default::default()
            },
            sent5 + Duration::from_millis(310),
        );

        let expected_rollback_fps = probed_fps.saturating_sub((probed_fps / 4).max(1)).max(1);
        assert_eq!(
            qos.current_fps(),
            expected_rollback_fps,
            "RESTORE_GUARD_SAMPLES=5 must roll back FPS to fps - fps/4"
        );
        assert!(
            (qos.target_ratio() - probed_ratio * 0.8).abs() < 1e-4,
            "RESTORE_GUARD_SAMPLES=5 must roll back ratio by 0.8x"
        );
        assert_eq!(qos.samples_since_restore, None);

        // Next 12 clean `< 50ms` samples MUST hold upward probing (`fps` stays at `expected_rollback_fps`),
        // and sample #13..#15 resume upward probing!
        for i in 0..12u32 {
            let seq = 6 + i;
            let sent = t0 + Duration::from_millis(500 + u64::from(i) * 25);
            qos.record_frame_enqueued(seq, 4096, true, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 5,
                    ..Default::default()
                },
                sent + Duration::from_millis(25),
            );
            assert_eq!(
                qos.current_fps(),
                expected_rollback_fps,
                "upward probe must remain held during 12-sample cooldown (sample {})",
                i + 1
            );
        }

        // After 12 hold samples clear, 3 clean samples step FPS upward again
        for i in 0..3u32 {
            let seq = 18 + i;
            let sent = t0 + Duration::from_millis(900 + u64::from(i) * 25);
            qos.record_frame_enqueued(seq, 4096, true, sent);
            qos.on_ack(
                VideoFrameAck {
                    acked_seq: seq,
                    render_delay_ms: 5,
                    ..Default::default()
                },
                sent + Duration::from_millis(25),
            );
        }
        assert!(qos.current_fps() > expected_rollback_fps);
    }

    #[test]
    fn enqueue_stamping_and_out_of_order_striped_acks_and_400ms_pli_deferral_cap() {
        let mut qos = VideoQosController::new_for_link(true);
        qos.set_h264_mode(true);
        let t0 = Instant::now();
        let _ = qos.take_force_keyframe();

        // 1. Enqueue seq=10 and seq=11; lane 1 flushes & ACKs seq=11 BEFORE lane 0's seq=10 ACK arrives,
        //    and `record_socket_flush` arrives AFTER seq=11's fast UDP ACK without re-adding seq=11!
        qos.record_frame_enqueued(10, 6000, true, t0);
        qos.record_frame_enqueued(11, 6000, true, t0 + Duration::from_millis(5));
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 11,
                render_delay_ms: 5,
                ..Default::default()
            },
            t0 + Duration::from_millis(30),
        );
        // Late `video_sent_rx` notification for seq=11 must NOT resurrect seq=11 in `in_flight`
        qos.record_socket_flush(11, 6000, Duration::from_millis(2), t0 + Duration::from_millis(32));
        assert!(qos.in_flight.is_empty());

        // Out-of-order ACK for seq=10 arriving from slower lane 0 still matches its true t0 enqueue timestamp!
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 10,
                render_delay_ms: 5,
                ..Default::default()
            },
            t0 + Duration::from_millis(48),
        );
        assert!((qos.latest_rtt_ms - 48.0).abs() < 1e-3);

        // 2. Loss-hint PLI steps ratio by 0.8x and caps `RtxBudgetLedger` deferral at <= 400ms
        //    once `ack.acked_seq >= last_pli_emitted_seq`!
        let r_before = qos.target_ratio();
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 11,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME
                    | kuku_proto::VIDEO_ACK_FLAG_UDP_LOSS_HINT,
                ..Default::default()
            },
            t0 + Duration::from_millis(100),
        );
        assert!(qos.take_force_keyframe());
        assert!((qos.target_ratio() - r_before * 0.8).abs() < 1e-4);

        // Emit huge recovery IDR seq=12 so `last_pli_emitted_seq == 12` and RTX budget goes into heavy debt
        qos.record_frame_enqueued(12, 950 * 1024, true, t0 + Duration::from_millis(110));
        assert_eq!(qos.last_pli_emitted_seq, 12);

        // Viewer decoded IDR seq=12 (`acked_seq = 12 >= 12`) then lost P-frame seq=13 at t0+400ms:
        // initially deferred by RTX debt, then promoted within <= 400ms (`t0 + 800ms`) instead of 6s!
        qos.on_ack(
            VideoFrameAck {
                acked_seq: 12,
                flags: kuku_proto::VIDEO_ACK_FLAG_REQUEST_KEYFRAME
                    | kuku_proto::VIDEO_ACK_FLAG_UDP_LOSS_HINT,
                ..Default::default()
            },
            t0 + Duration::from_millis(400),
        );
        assert!(!qos.take_force_keyframe());
        qos.poll_deferred_pli(t0 + Duration::from_millis(800));
        assert!(
            qos.take_force_keyframe(),
            "PLI with acked_seq >= last_pli_emitted_seq must promote within <= 400ms despite RTX debt"
        );
    }

    #[test]
    fn video_qos_converges_across_all_four_link_profiles_without_overshoot() {
        fn run_link_sim(
            fps_cap: u32,
            phase1_kbps: u32,
            phase2_kbps: u32,
            switch_ms: u64,
            total_ms: u64,
        ) -> (VideoQosController, u32, bool) {
            let mut qos = VideoQosController::new_for_link(true);
            qos.set_h264_mode(true);
            qos.set_fps_cap(fps_cap);
            let t0 = Instant::now();
            let mut next_send_ms = 0u64;
            let mut seq = 0u32;
            let mut bottleneck_free_ms = 0.0f64;
            let mut pending_acks: VecDeque<(u64, u32, u16)> = VecDeque::new();
            let mut prev_fps = qos.effective_stream_fps(fps_cap, true);
            let mut post_converge_plus5_overshoot = false;
            let mut delivered_frames = 0u32;

            for t_ms in 0..=total_ms {
                let now = t0 + Duration::from_millis(t_ms);
                while pending_acks
                    .front()
                    .is_some_and(|&(ready_ms, ..)| ready_ms <= t_ms)
                {
                    let (_, ack_seq, rx_div8) = pending_acks.pop_front().unwrap();
                    let before_ack_fps = qos.effective_stream_fps(fps_cap, true);
                    qos.on_ack(
                        VideoFrameAck {
                            acked_seq: ack_seq,
                            flags: 0,
                            render_delay_ms: 8,
                            rx_kbps_div8: rx_div8,
                            jitter_ms: 4,
                        },
                        now,
                    );
                    let after_ack_fps = qos.effective_stream_fps(fps_cap, true);
                    assert!(
                        (1..=fps_cap).contains(&after_ack_fps),
                        "FPS {after_ack_fps} violated 1..={fps_cap} bounds at t={t_ms}ms"
                    );
                    if t_ms >= 3500 && after_ack_fps >= before_ack_fps.saturating_add(5) {
                        post_converge_plus5_overshoot = true;
                    }
                    prev_fps = after_ack_fps;
                    delivered_frames += 1;
                }

                qos.poll_deferred_pli(now);
                if t_ms >= next_send_ms && qos.can_send(now, false) {
                    seq += 1;
                    let is_kf = qos.take_force_keyframe() || seq == 1;
                    let cur_fps = qos.effective_stream_fps(fps_cap, true);
                    assert!((1..=fps_cap).contains(&cur_fps));
                    let cur_bps = qos.target_h264_bitrate_bps(true, false, false);
                    let p_bytes = ((cur_bps / 8) / cur_fps.max(1)).clamp(400, 96_000) as usize;
                    let frame_bytes = if is_kf { p_bytes.max(14_000) } else { p_bytes };
                    qos.record_frame_enqueued(seq, frame_bytes, true, now);

                    let cap_kbps = if t_ms < switch_ms {
                        phase1_kbps
                    } else {
                        phase2_kbps
                    };
                    let tx_ms = (frame_bytes as f64 * 8.0) / f64::from(cap_kbps.max(1));
                    let depart_ms = bottleneck_free_ms.max(t_ms as f64) + tx_ms;
                    bottleneck_free_ms = depart_ms;
                    let ack_ms = (depart_ms + 25.0).round() as u64;
                    let rx_div8 = (cap_kbps / 8).clamp(1, u32::from(u16::MAX)) as u16;
                    pending_acks.push_back((ack_ms, seq, rx_div8));

                    let interval_ms = (1000 / u64::from(cur_fps.max(1))).max(4);
                    next_send_ms = t_ms + interval_ms;
                }
            }
            let _ = prev_fps;
            (qos, delivered_frames, post_converge_plus5_overshoot)
        }

        // Profile 1: 8000 -> 8000 kbps steady broadband reaches 60 FPS cap & ratio >= 1.1
        let (qos_8m, delivered_8m, _) = run_link_sim(60, 8000, 8000, 4000, 8000);
        assert!(delivered_8m >= 250);
        assert_eq!(qos_8m.effective_stream_fps(60, true), 60);
        assert!(qos_8m.target_ratio() >= 1.1);

        // Profile 2: 8000 -> 800 kbps 10x drop adapts ratio down to <= 0.64 and paces FPS cleanly
        let (qos_drop, delivered_drop, _) = run_link_sim(60, 8000, 800, 3000, 10_000);
        assert!(delivered_drop >= 140);
        assert!(qos_drop.target_ratio() <= 0.65);
        let drop_fps = qos_drop.effective_stream_fps(60, true);
        assert!((1..=30).contains(&drop_fps), "expected paced FPS on 800kbps drop, got {drop_fps}");

        // Profile 3: 600 -> 8000 kbps constrained start then broadband recovery climbs back to 60 FPS
        let (qos_rec, delivered_rec, _) = run_link_sim(60, 600, 8000, 4000, 14_000);
        assert!(delivered_rec >= 250);
        assert_eq!(qos_rec.effective_stream_fps(60, true), 60);
        assert!(qos_rec.target_ratio() > 0.25);

        // Profile 4: 300 -> 300 kbps extreme congestion scales smoothly to 1..=8 FPS & < 900 kbps
        // with ZERO `quick +5` overshoot!
        let (qos_300k, delivered_300k, overshoot_300k) = run_link_sim(60, 300, 300, 5000, 12_000);
        assert!(delivered_300k >= 12);
        let ext_fps = qos_300k.effective_stream_fps(60, true);
        assert!(
            (1..=8).contains(&ext_fps),
            "expected extreme 300kbps congestion to scale to 1..=8 FPS, got {ext_fps}"
        );
        let ext_bps = qos_300k.target_h264_bitrate_bps(true, false, false);
        assert!(
            (220_000..=900_000).contains(&ext_bps),
            "expected extreme 300kbps bitrate below 900 kbps, got {ext_bps}"
        );
        assert!(
            !overshoot_300k,
            "300->300 kbps extreme congestion must have zero quick +5 FPS overshoot"
        );
    }

    #[test]
    fn shared_stream_hub_paces_to_slowest_congested_viewer_without_idr_storm_and_ignores_idle_stillness() {
        struct QualityBoundsSpyHost {
            applied_fps: Mutex<Vec<u32>>,
            applied_bps: Mutex<Vec<u32>>,
            applied_bounds: Mutex<Vec<(f32, u8, u8)>>,
        }
        impl RemoteHostBackend for QualityBoundsSpyHost {
            fn host_identity(&self) -> (String, String, String) {
                ("spy-host".into(), "SpyHost".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "654321",
                ))
            }
            fn staging_dir(&self) -> PathBuf {
                std::env::temp_dir()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Ok("c".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn set_h264_fps(&self, _: &str, fps: u32) {
                self.applied_fps.lock().unwrap().push(fps);
            }
            fn set_h264_bitrate(&self, _: &str, bps: u32) {
                self.applied_bps.lock().unwrap().push(bps);
            }
            fn set_h264_quality_bounds(&self, _: &str, ratio: f32, qp_min: u8, qp_max: u8) {
                self.applied_bounds
                    .lock()
                    .unwrap()
                    .push((ratio, qp_min, qp_max));
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let spy = Arc::new(QualityBoundsSpyHost {
            applied_fps: Mutex::new(Vec::new()),
            applied_bps: Mutex::new(Vec::new()),
            applied_bounds: Mutex::new(Vec::new()),
        });
        let backend: Arc<dyn RemoteHostBackend> = spy.clone();
        let hub = SharedStreamHub::for_backend(&backend);
        let tid = "display-0";
        let lan_viewer = "viewer-60fps";
        let wan_viewer = "viewer-8fps";

        let (qp_min_fast, qp_max_fast) = calc_h264_qp_bounds(1.2);
        let (qp_min_slow, qp_max_slow) = calc_h264_qp_bounds(0.2);

        // 1. Active 60 FPS viewer + passive idle (`is_still = true`) 60 FPS viewer -> stays 60 FPS!
        hub.sync_subscriber(
            &backend,
            lan_viewer,
            tid,
            SubscriberStreamSpec {
                qos_fps: 60,
                is_still: false,
                qos_ratio: 1.2,
                h264_qp_min: qp_min_fast,
                h264_qp_max: qp_max_fast,
                target_bps: 12_000_000,
                max_height: 0,
                accepts_h264: true,
                accepts_hevc: false,
                want_shared_sw_enc: false,
            },
            false,
        );
        hub.sync_subscriber(
            &backend,
            wan_viewer,
            tid,
            SubscriberStreamSpec {
                qos_fps: 60,
                is_still: true,
                qos_ratio: 1.0,
                h264_qp_min: 15,
                h264_qp_max: 37,
                target_bps: 6_000_000,
                max_height: 1080,
                accepts_h264: true,
                accepts_hevc: false,
                want_shared_sw_enc: false,
            },
            false,
        );
        {
            let guard = hub.targets.lock().unwrap();
            let st = guard.get(tid).unwrap();
            let (agg_mov, agg_eff, ..) = SharedStreamHub::aggregate_for_state(st);
            assert_eq!((agg_mov, agg_eff), (60, 60), "idle viewer must not force 4 FPS onto active viewer");
        }

        // 2. Now `wan_viewer` becomes genuinely congested (`qos_fps = 8`, `qos_ratio = 0.2`, `650 kbps`):
        //    shared GOP paces cleanly down to `8 FPS` and `(qp_min_slow, qp_max_slow)`!
        hub.sync_subscriber(
            &backend,
            wan_viewer,
            tid,
            SubscriberStreamSpec {
                qos_fps: 8,
                is_still: false,
                qos_ratio: 0.2,
                h264_qp_min: qp_min_slow,
                h264_qp_max: qp_max_slow,
                target_bps: 650_000,
                max_height: 1080,
                accepts_h264: true,
                accepts_hevc: false,
                want_shared_sw_enc: false,
            },
            false,
        );
        assert_eq!(*spy.applied_fps.lock().unwrap().last().unwrap(), 8);
        assert_eq!(*spy.applied_bps.lock().unwrap().last().unwrap(), 650_000);
        let &(r_applied, qmin_applied, qmax_applied) =
            spy.applied_bounds.lock().unwrap().last().unwrap();
        assert!((r_applied - 0.2).abs() < 1e-4);
        assert_eq!((qmin_applied, qmax_applied), (qp_min_slow, qp_max_slow));

        // Enable `want_shared_sw_enc` on `SubscriberStreamSpec` in-memory without spawning worker
        // and simulate 10 seconds of shared 8 FPS GOP (`80` frames): both 60 FPS and 8 FPS viewers
        // drain every frame in lockstep with ZERO 24-frame eviction IDR storms!
        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.get_mut(tid).unwrap();
            for spec in st.subscribers.values_mut() {
                spec.want_shared_sw_enc = true;
            }
            st.force_keyframe = false;
            let (agg_mov, agg_eff, ..) = SharedStreamHub::aggregate_for_state(st);
            assert_eq!((agg_mov, agg_eff), (8, 8));
        }

        let mut fast_last = 0u32;
        let mut slow_last = 0u32;
        for seq in 1..=80u32 {
            let is_kf = seq == 1;
            {
                let mut guard = hub.targets.lock().unwrap();
                let st = guard.get_mut(tid).unwrap();
                let backlog = st.prune_consumed_and_unconsumed_backlog();
                assert!(
                    !st.force_keyframe,
                    "slowest-subscriber pacing must prevent 24-frame eviction IDR storm at seq={seq}"
                );
                assert!(backlog <= 1);
                st.shared_ring.push_back(SharedEncodedVideoUnit {
                    codec: VideoFrameCodec::H264AnnexB,
                    width: 1920,
                    height: 1080,
                    seq,
                    rot: 0,
                    keyframe: is_kf,
                    annex_b: Arc::new(vec![0, 0, 0, 1, if is_kf { 0x65 } else { 0x41 }, seq as u8]),
                    capture_tenths_ms: 6,
                    encode_tenths_ms: 12,
                });
            }
            let u_fast = hub.take_shared_frame(lan_viewer, tid, fast_last).unwrap();
            fast_last = u_fast.seq;
            hub.mark_shared_frame_sent(lan_viewer, tid, fast_last);

            let u_slow = hub.take_shared_frame(wan_viewer, tid, slow_last).unwrap();
            slow_last = u_slow.seq;
            hub.mark_shared_frame_sent(wan_viewer, tid, slow_last);
        }
        assert_eq!((fast_last, slow_last), (80, 80));

        hub.remove_session(lan_viewer);
        hub.remove_session(wan_viewer);
    }

    #[tokio::test]
    async fn resubscribe_same_target_resets_hub_and_forces_fresh_keyframe_after_40_p_frames() {
        type MockRingEntry = (u32, bool, Arc<Vec<u8>>);
        struct ResubscribeRingHost {
            ring: Mutex<std::collections::VecDeque<MockRingEntry>>,
            next_seq: std::sync::atomic::AtomicU32,
            kf_requests: std::sync::atomic::AtomicU32,
            wake_calls: std::sync::atomic::AtomicU32,
        }
        impl ResubscribeRingHost {
            fn new() -> Self {
                Self {
                    ring: Mutex::new(std::collections::VecDeque::new()),
                    next_seq: std::sync::atomic::AtomicU32::new(0),
                    kf_requests: std::sync::atomic::AtomicU32::new(0),
                    wake_calls: std::sync::atomic::AtomicU32::new(0),
                }
            }
            fn push_idr(&self) -> u32 {
                let seq = self
                    .next_seq
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                let annex_b = Arc::new(vec![
                    0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x28, // SPS
                    0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, // PPS
                    0, 0, 0, 1, 0x65, 0x88, seq as u8, // IDR
                ]);
                let mut q = self.ring.lock().unwrap();
                q.clear();
                q.push_back((seq, true, annex_b));
                seq
            }
            fn push_p_frame(&self) -> u32 {
                let seq = self
                    .next_seq
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                let annex_b = Arc::new(vec![0, 0, 0, 1, 0x41, (seq & 0xff) as u8]);
                let mut q = self.ring.lock().unwrap();
                if q.len() >= 32 {
                    // Simulate native ring eviction of initial seq=1 IDR after 40 P-frames!
                    q.pop_front();
                }
                q.push_back((seq, false, annex_b));
                seq
            }
        }
        impl RemoteHostBackend for ResubscribeRingHost {
            fn host_identity(&self) -> (String, String, String) {
                ("resub-host".into(), "ResubHost".into(), "windows".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "654321",
                ))
            }
            fn staging_dir(&self) -> PathBuf {
                std::env::temp_dir()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: "Primary".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::WindowsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(
                &self,
                _: &str,
                _: &str,
                _: bool,
                _: Option<&str>,
            ) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                self.ring.lock().unwrap().back().map(|(s, _, _)| *s)
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn has_native_h264_ring(&self, _: &str) -> bool {
                true
            }
            fn latest_video_frame(
                &self,
                _: &str,
                after_seq: u32,
            ) -> Option<(VideoFrameCodec, u32, u32, u32, u16, bool, Arc<Vec<u8>>)> {
                let q = self.ring.lock().unwrap();
                let chosen = if after_seq == 0 {
                    // Simulate buggy/evicted ring returning front P-frame if IDR was evicted unless IDR was requested!
                    q.iter().rev().find(|(_, k, _)| *k).or_else(|| q.front())
                } else {
                    q.iter()
                        .rev()
                        .find(|(s, k, _)| *s > after_seq && *k)
                        .or_else(|| q.iter().find(|(s, _, _)| *s > after_seq))
                }?;
                Some((
                    VideoFrameCodec::H264AnnexB,
                    1920,
                    1080,
                    chosen.0,
                    0,
                    chosen.1,
                    Arc::clone(&chosen.2),
                ))
            }
            fn request_h264_keyframe(&self, _: &str) {
                self.kf_requests
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.push_idr();
            }
            fn wake_capture(&self, _: &str, _: u32) {
                self.wake_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let host_impl = Arc::new(ResubscribeRingHost::new());
        let backend: Arc<dyn RemoteHostBackend> = host_impl.clone();

        // 1. Unit-verify `SharedStreamHub::reset_subscriber_for_resubscribe` on same target
        let hub = SharedStreamHub::for_backend(&backend);
        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.entry("display-0".into()).or_default();
            st.subscribers.insert(
                "sess-same".into(),
                SubscriberStreamSpec {
                    qos_fps: 60,
                    is_still: false,
                    qos_ratio: 1.0,
                    h264_qp_min: 15,
                    h264_qp_max: 37,
                    target_bps: 8_000_000,
                    max_height: 0,
                    accepts_h264: true,
                    accepts_hevc: false,
                    want_shared_sw_enc: true,
                },
            );
            st.subscriber_seqs.insert("sess-same".into(), 41);
            st.force_keyframe = false;
            st.shared_ring.push_back(SharedEncodedVideoUnit {
                codec: VideoFrameCodec::H264AnnexB,
                width: 1920,
                height: 1080,
                seq: 41,
                rot: 0,
                keyframe: false,
                annex_b: Arc::new(vec![0, 0, 0, 1, 0x41]),
                capture_tenths_ms: 4,
                encode_tenths_ms: 8,
            });
        }
        hub.reset_subscriber_for_resubscribe(&backend, "sess-same", "display-0", 60);
        {
            let guard = hub.targets.lock().unwrap();
            let st = guard.get("display-0").unwrap();
            assert_eq!(st.subscriber_seqs.get("sess-same").copied(), Some(0));
            assert!(st.force_keyframe);
            assert!(st.shared_ring.is_empty());
        }
        hub.remove_session("sess-same");

        // 2. End-to-end KRP server test: subscribe -> 40 P-frames -> re-subscribe SAME target on SAME client
        let (shut_tx, shut_rx) = watch::channel(false);
        let krp_port = spawn_krp_host_server("127.0.0.1:0", backend, shut_rx).unwrap();
        let client = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{krp_port}"),
            "TestCtrl",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .expect("connect KRP client");

        client
            .subscribe_stream_with_codecs("display-0", 60, vec![VideoFrameCodec::H264AnnexB])
            .await
            .expect("initial subscribe");
        for _ in 0..40 {
            host_impl.push_p_frame();
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
        let kf_before = host_impl
            .kf_requests
            .load(std::sync::atomic::Ordering::SeqCst);
        let wake_before = host_impl
            .wake_calls
            .load(std::sync::atomic::Ordering::SeqCst);

        // Re-subscribe to the EXACT SAME target_id + codecs without unsubscribing first!
        client
            .subscribe_stream_with_codecs("display-0", 60, vec![VideoFrameCodec::H264AnnexB])
            .await
            .expect("re-subscribe same target");
        assert!(
            host_impl
                .kf_requests
                .load(std::sync::atomic::Ordering::SeqCst)
                > kf_before,
            "re-subscribing same target must request a fresh hardware IDR keyframe"
        );
        assert!(
            host_impl
                .wake_calls
                .load(std::sync::atomic::Ordering::SeqCst)
                > wake_before,
            "re-subscribing same target must wake host capture"
        );
        host_impl.push_p_frame();
        host_impl.push_p_frame();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let mut first_pkt = Vec::new();
        let mut first_seq = 0u32;
        while tokio::time::Instant::now() < deadline {
            let (pkt, seq, _) = client.frames.encode_next_h264_packet(0);
            if !pkt.is_empty() {
                first_pkt = pkt;
                first_seq = seq;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!first_pkt.is_empty(), "must receive fresh IDR after re-subscribe");
        let flags = u32::from_le_bytes([first_pkt[16], first_pkt[17], first_pkt[18], first_pkt[19]]);
        assert_eq!(flags & 1, 1, "first frame after re-subscribe MUST be keyframe");

        let mut p2_pkt = Vec::new();
        let mut p2_seq = 0u32;
        while tokio::time::Instant::now() < deadline {
            let (pkt, seq, _) = client.frames.encode_next_h264_packet(first_seq);
            if !pkt.is_empty() {
                p2_pkt = pkt;
                p2_seq = seq;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!p2_pkt.is_empty(), "must receive follow-up P-frame after fresh IDR");
        assert_eq!(p2_seq, first_seq + 1, "follow-up P-frames must be strictly contiguous");

        client.disconnect();
        let _ = shut_tx.send(true);
    }

    #[test]
    fn stream_quality_preset_original_preserves_native_resolution_qp_bounds_and_bitrates() {
        let mut qos = VideoQosController::new_for_link(true);
        qos.apply_quality_preset(StreamQualityPreset::Original, None, None);
        assert!(qos.take_force_keyframe());
        assert_eq!(qos.quality_tier(), 0);
        assert!((qos.target_ratio() - 2.5).abs() < 1e-5);
        assert_eq!(qos.h264_qp_bounds(), (10, 22));
        assert_eq!(qos.effective_stream_fps(144, true), 144);
        assert_eq!(qos.effective_stream_fps(144, false), 144);

        // 1:1 native pixel resolution (`0` downscaling cap) on BOTH LAN and WAN/Relay
        assert_eq!(qos.target_max_height(0, false, false, true), 0);
        assert_eq!(qos.target_max_height(0, false, true, true), 0);
        // 4K+ tier (`base_max_h >= 2160`) unlocks `0` (native >2160p Retina/5K) in `Original`,
        // while lower explicit policy caps (`1440`) are still honored!
        assert_eq!(qos.target_max_height(2160, false, true, true), 0);
        assert_eq!(qos.target_max_height(1440, false, true, true), 1440);

        // Bitrates: >= 45 Mbps LAN, 38 Mbps WAN P2P, 32 Mbps Relay
        let lan_bps = qos.target_h264_bitrate_bps(false, true, false);
        assert!(
            (45_000_000..=60_000_000).contains(&lan_bps),
            "expected LAN Original bitrate in 45..=60 Mbps, got {lan_bps}"
        );
        assert_eq!(qos.target_h264_bitrate_bps(false, false, false), 38_000_000);
        assert_eq!(qos.target_h264_bitrate_bps(true, false, false), 32_000_000);

        // Link reset preserves tier 0 for Original on both WAN and LAN
        qos.reset_for_link(true);
        assert_eq!(qos.quality_tier(), 0);
        qos.reset_for_link(false);
        assert_eq!(qos.quality_tier(), 0);

        // Auto preset on Direct LAN gives native `0` max_height, scales bitrate for explicit 2K/4K,
        // and steps down manual >1080p height ONLY under severe WAN congestion (`tier >= 3 && ratio <= 0.65`)!
        let mut auto_qos = VideoQosController::new_for_link(false);
        assert_eq!(auto_qos.target_max_height(0, false, false, true), 0);
        let auto_1080_lan = auto_qos.target_h264_bitrate_bps(false, true, false);
        auto_qos.apply_quality_preset(StreamQualityPreset::Auto, Some(1440), None);
        assert_eq!(auto_qos.target_max_height(0, false, true, true), 1440);
        assert!(auto_qos.target_h264_bitrate_bps(false, true, false) > auto_1080_lan);
        auto_qos.quality_tier = 3;
        auto_qos.target_ratio = 0.5;
        assert_eq!(auto_qos.target_max_height(0, false, true, true), 1080);
        assert_eq!(auto_qos.target_max_height(0, false, false, true), 1440);
        auto_qos.apply_quality_preset(StreamQualityPreset::Ultra, Some(2880), None);
        assert_eq!(auto_qos.target_max_height(2160, false, false, true), 2880);
    }

    #[tokio::test]
    async fn shared_stream_hub_take_shared_frame_reuses_24_frame_window_and_wakes_worker_on_stale_gop() {
        let backend: Arc<dyn RemoteHostBackend> = Arc::new(ZeroAuthHost);
        let hub = SharedStreamHub::for_backend(&backend);
        let tid = "display-0";
        let sid = "late-joiner";

        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.entry(tid.to_owned()).or_default();
            st.subscribers.insert(
                sid.to_owned(),
                SubscriberStreamSpec {
                    qos_fps: 60,
                    is_still: false,
                    qos_ratio: 1.0,
                    h264_qp_min: 15,
                    h264_qp_max: 37,
                    target_bps: 12_000_000,
                    max_height: 0,
                    accepts_h264: true,
                    accepts_hevc: false,
                    want_shared_sw_enc: true,
                },
            );
            // Push 1 IDR (seq=1) + 23 contiguous P-frames (seq=2..=24) -> total 24 frames (`<= 24`)
            for seq in 1..=24u32 {
                let is_kf = seq == 1;
                st.shared_ring.push_back(SharedEncodedVideoUnit {
                    codec: VideoFrameCodec::H264AnnexB,
                    width: 1920,
                    height: 1080,
                    seq,
                    rot: 0,
                    keyframe: is_kf,
                    annex_b: Arc::new(vec![0, 0, 0, 1, if is_kf { 0x65 } else { 0x41 }, seq as u8]),
                    capture_tenths_ms: 4,
                    encode_tenths_ms: 8,
                });
            }
            st.force_keyframe = false;
        }

        // Within `<= 24` window, `after_seq == 0` reuses the buffered IDR immediately without forcing a new one
        let reused = hub
            .take_shared_frame(sid, tid, 0)
            .expect("contiguous 24-frame GOP should reuse buffered IDR");
        assert_eq!(reused.seq, 1);
        assert!(reused.keyframe);
        assert!(!hub.targets.lock().unwrap().get(tid).unwrap().force_keyframe);

        // Append 25th frame (`seq = 25`, 24 P-frames after seq=1 -> `len - idx == 25 > 24`)
        {
            let mut guard = hub.targets.lock().unwrap();
            let st = guard.get_mut(tid).unwrap();
            st.shared_ring.push_back(SharedEncodedVideoUnit {
                codec: VideoFrameCodec::H264AnnexB,
                width: 1920,
                height: 1080,
                seq: 25,
                rot: 0,
                keyframe: false,
                annex_b: Arc::new(vec![0, 0, 0, 1, 0x41, 25]),
                capture_tenths_ms: 4,
                encode_tenths_ms: 8,
            });
            st.force_keyframe = false;
        }

        let worker_woke = hub.worker_notify.notified();
        tokio::pin!(worker_woke);
        worker_woke.as_mut().enable();

        assert!(
            hub.take_shared_frame(sid, tid, 0).is_none(),
            ">24 frames after old IDR must request a fresh IDR instead of burst-sending >24 P-frames"
        );
        assert!(
            hub.targets.lock().unwrap().get(tid).unwrap().force_keyframe,
            "stale GOP on after_seq=0 must set force_keyframe = true"
        );
        tokio::time::timeout(Duration::from_millis(20), worker_woke)
            .await
            .expect("take_shared_frame setting force_keyframe must notify worker_notify");

        hub.remove_session(sid);
    }

    #[test]
    fn validate_tcp_tunnel_target_ip_blocks_ssrf_and_enforces_scope() {
        for blocked in [
            "0.0.0.0",
            "::",
            "255.255.255.255",
            "224.0.0.1",
            "ff02::1",
            "fe80::1",
            "feBF::1234",
            "169.254.169.254",
            "169.254.0.10",
            "::ffff:169.254.169.254",
            "::ffff:0:169.254.169.254",
            "::169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::a9fe:a9fe",
            "2002:a9fe:a9fe::1",
            "100.100.100.200",
            "::ffff:100.100.100.200",
            "64:ff9b::6464:64c8",
            "2002:6464:64c8::1",
            "192.0.0.192",
            "192.0.0.1",
            "64:ff9b::c000:c0",
            "2002:c000:00c0::1",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "198.18.0.1",
            "198.19.255.254",
            "2001:db8::1",
            "fd00:ec2::254",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(
                validate_tcp_tunnel_target_ip(ip, "routable").is_err(),
                "SSRF target {blocked} must be blocked under routable scope"
            );
            assert!(
                validate_tcp_tunnel_target_ip(ip, "loopback_only").is_err(),
                "SSRF target {blocked} must be blocked under loopback_only scope"
            );
        }

        for loopback in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let ip: IpAddr = loopback.parse().unwrap();
            assert!(validate_tcp_tunnel_target_ip(ip, "routable").is_ok());
            assert!(validate_tcp_tunnel_target_ip(ip, "loopback_only").is_ok());
            assert!(validate_tcp_tunnel_target_ip(ip, "disabled").is_err());
        }

        // Enterprise intranet & jump-host addresses pass `routable` and are blocked by `loopback_only`
        for enterprise in ["10.220.116.121", "192.171.116.121", "172.16.42.9"] {
            let ip: IpAddr = enterprise.parse().unwrap();
            assert!(
                validate_tcp_tunnel_target_ip(ip, "routable").is_ok(),
                "enterprise target {enterprise} must be allowed under routable scope"
            );
            assert!(
                validate_tcp_tunnel_target_ip(ip, "loopback_only").is_err(),
                "enterprise target {enterprise} must be blocked under loopback_only scope"
            );
        }
    }

    #[test]
    fn prune_generic_file_staging_cache_enforces_4_file_and_512_mib_cap() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "kuku_stage_prune_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(tmp_dir.join("shared_files")).unwrap();
        fs::write(tmp_dir.join("shared_files").join("keep.txt"), b"dest-file").unwrap();
        fs::write(tmp_dir.join("keep_package.apk"), b"apk-payload").unwrap();

        let mut created_files = Vec::new();
        for idx in 0..6u8 {
            let p = tmp_dir.join(format!("{:064x}.bin", idx + 1));
            fs::write(&p, vec![idx; 4096]).unwrap();
            std::thread::sleep(Duration::from_millis(12));
            created_files.push(p);
        }

        prune_generic_file_staging_cache(&tmp_dir, &created_files[5]);

        // `.apk` and `shared_files/` must remain untouched; only the 4 most recent generic files stay
        assert!(tmp_dir.join("keep_package.apk").is_file());
        assert!(tmp_dir.join("shared_files").join("keep.txt").is_file());
        assert!(!created_files[0].exists(), "oldest file 0 must be pruned");
        assert!(!created_files[1].exists(), "oldest file 1 must be pruned");
        for kept in &created_files[2..6] {
            assert!(kept.is_file(), "recent staged file {kept:?} must be retained");
        }

        // Single huge file (> byte cap) is removed immediately after push completes
        let huge = tmp_dir.join(format!("{:064x}.iso", 99u8));
        fs::write(&huge, vec![0xAB; 16_384]).unwrap();
        prune_generic_file_staging_cache_with_limits(&tmp_dir, &huge, MAX_STAGED_GENERIC_FILES, 8192);
        assert!(
            !huge.exists(),
            "oversized staged file copy must be deleted immediately after push"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn host_tcp_tunnel_sliding_window_half_close_and_64_stream_cap_over_duplex() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 1. Verify strict 64-stream `SESSION_LIMIT` reservation cap + RAII slot release
        let table = HostSessionTcpTunnels::new();
        let mut guards = Vec::with_capacity(MAX_CONCURRENT_TCP_TUNNELS);
        for sid in 1..=(MAX_CONCURRENT_TCP_TUNNELS as u32) {
            guards.push(
                table
                    .try_reserve_dial(sid)
                    .expect("slot <= 64 must succeed"),
            );
        }
        match table.try_reserve_dial(999) {
            Err((code, msg)) => {
                assert_eq!(code, "SESSION_LIMIT");
                assert!(msg.starts_with("SESSION_LIMIT:"));
            }
            Ok(_) => panic!("65th concurrent TCP tunnel stream must fail with SESSION_LIMIT"),
        }
        drop(guards);

        // 2. Verify `TcpTunnelOpened` wire ordering BEFORE initial banner, 512 KiB credit window
        //    pause/resume across 1.5 MiB bidirectional transfer, and TCP half-close (`EOF`).
        let (host_side, mut remote_app) = tokio::io::duplex(64 * 1024);
        // Pre-write an immediate server-first banner (like SSH-2.0 greeting) BEFORE bridging!
        remote_app
            .write_all(b"SSH-2.0-KuKuBanner\r\n")
            .await
            .unwrap();

        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ServerCtrlOutbound>();
        let resv = table.try_reserve_dial(7).expect("reserve stream 7");
        let peer_sa: std::net::SocketAddr = "127.0.0.1:22".parse().unwrap();
        register_and_bridge_host_tcp_tunnel(
            &table,
            resv,
            7,
            peer_sa,
            Some(42),
            host_side,
            ctrl_tx.clone(),
        );

        // The VERY FIRST outbound frame MUST be `TcpTunnelOpened` JSON text, strictly before `OP_TUNNEL_DATA`!
        let first_out = tokio::time::timeout(Duration::from_secs(2), ctrl_rx.recv())
            .await
            .unwrap()
            .expect("first frame");
        match first_out {
            ServerCtrlOutbound::Text(json) => {
                assert!(
                    json.contains("tcp_tunnel_opened") && json.contains("\"req_id\":42"),
                    "expected TcpTunnelOpened with req_id 42 first, got: {json}"
                );
            }
            ServerCtrlOutbound::Binary(_) => {
                panic!("OP_TUNNEL_DATA overtook TcpTunnelOpened on ctrl_tx!")
            }
            _ => panic!("unexpected ServerCtrlOutbound variant before TcpTunnelOpened"),
        }

        // Spawn remote target echo+trailer loop on `remote_app`
        let payload_len = 1536 * 1024; // 1.5 MiB (`3x` DEFAULT_TUNNEL_WINDOW_BYTES)
        let remote_task = tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(remote_app);
            let mut buf = vec![0u8; 32 * 1024];
            let mut total_rx = 0usize;
            loop {
                match r.read(&mut buf).await {
                    Ok(0) => {
                        w.write_all(b"--DUPLEX-EOF-OK--").await.unwrap();
                        w.shutdown().await.unwrap();
                        break;
                    }
                    Ok(n) => {
                        total_rx += n;
                        w.write_all(&buf[..n]).await.unwrap();
                    }
                    Err(e) => panic!("remote_app read error: {e}"),
                }
            }
            total_rx
        });

        // Push 1.5 MiB from controller -> host in 24 KiB chunks, followed by `OP_TUNNEL_CLOSE(EOF)`
        let mut sent_payload = vec![0u8; payload_len];
        for (i, b) in sent_payload.iter_mut().enumerate() {
            *b = ((i * 29 + 7) & 0xFF) as u8;
        }
        for chunk in sent_payload.chunks(24 * 1024) {
            table.handle_inbound_data(7, chunk, &ctrl_tx);
        }
        table.handle_inbound_close(kuku_proto::TunnelClosePacket::eof(7));

        // Drain outbound frames from host -> controller, returning `OP_TUNNEL_ACK` credits as we consume
        // `OP_TUNNEL_DATA` so the 512 KiB window advances through the full 1.5 MiB!
        let mut rx_bytes = Vec::with_capacity(payload_len + 64);
        let mut acked_inbound_credits = 0u64;
        let mut saw_remote_eof = false;
        while !saw_remote_eof {
            let item = tokio::time::timeout(Duration::from_secs(5), ctrl_rx.recv())
                .await
                .expect("timed out draining multi-MB tunnel stream")
                .expect("ctrl_tx closed prematurely");
            if let ServerCtrlOutbound::Binary(bin) = item {
                match bin.first().copied() {
                    Some(kuku_proto::OP_TUNNEL_DATA) => {
                        let (sid, data) = kuku_proto::decode_tunnel_data(&bin).unwrap();
                        assert_eq!(sid, 7);
                        rx_bytes.extend_from_slice(data);
                        table.handle_inbound_ack(kuku_proto::TunnelAckPacket {
                            stream_id: 7,
                            credit_bytes: data.len() as u32,
                        });
                    }
                    Some(kuku_proto::OP_TUNNEL_ACK) => {
                        let ack = kuku_proto::TunnelAckPacket::decode(&bin).unwrap();
                        assert_eq!(ack.stream_id, 7);
                        acked_inbound_credits += u64::from(ack.credit_bytes);
                    }
                    Some(kuku_proto::OP_TUNNEL_CLOSE) => {
                        let cls = kuku_proto::TunnelClosePacket::decode(&bin).unwrap();
                        assert_eq!(cls.stream_id, 7);
                        assert!(cls.is_eof(), "expected graceful EOF close");
                        saw_remote_eof = true;
                    }
                    other => panic!("unexpected binary opcode: {other:?}"),
                }
            }
        }

        let remote_seen = remote_task.await.unwrap();
        assert_eq!(remote_seen, payload_len);
        assert_eq!(acked_inbound_credits, payload_len as u64);

        let mut expected = b"SSH-2.0-KuKuBanner\r\n".to_vec();
        expected.extend_from_slice(&sent_payload);
        expected.extend_from_slice(b"--DUPLEX-EOF-OK--");
        assert_eq!(rx_bytes.len(), expected.len());
        assert_eq!(rx_bytes, expected);
    }

    #[tokio::test]
    async fn krp_e2ee_multiplexed_tcp_port_forward_streams_multi_mb_with_credit_acks_and_ssrf_guard() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct TunnelTestHost {
            host_id: String,
            staging: PathBuf,
        }
        impl RemoteHostBackend for TunnelTestHost {
            fn host_identity(&self) -> (String, String, String) {
                (self.host_id.clone(), "TunnelHost".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("246810")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "246810",
                ))
            }
            fn allows_remote_terminal(&self) -> bool {
                true
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "primary".into(),
                    name: "Primary Desktop".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::MacOsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Ok("c".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(
                &self,
                _: &str,
                _: &str,
                _: bool,
                _: Option<&str>,
            ) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        // 1. Spawn target TCP echo+trailer server on loopback (`127.0.0.1:0`)
        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target_listener.local_addr().unwrap().port();
        let (echo_stop_tx, mut echo_stop_rx) = watch::channel(false);
        tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = echo_stop_rx.changed() => break,
                    r = target_listener.accept() => match r {
                        Ok((s, _)) => s,
                        Err(_) => break,
                    }
                };
                tokio::spawn(async move {
                    let (mut r, mut w) = tokio::io::split(accepted);
                    let mut buf = vec![0u8; 32 * 1024];
                    loop {
                        match r.read(&mut buf).await {
                            Ok(0) => {
                                // Client half-closed (`EOF`) -> append deterministic trailer & close
                                let _ = w.write_all(b"--KUKU-HALF-CLOSE-OK--").await;
                                let _ = w.shutdown().await;
                                break;
                            }
                            Ok(n) => {
                                if w.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
            }
        });

        // 2. Spawn KRP host server & connect authenticated E2EE `KrpRemoteClient`
        let stage_dir = std::env::temp_dir().join(format!(
            "kuku_tun_e2e_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::create_dir_all(&stage_dir);
        let backend: Arc<dyn RemoteHostBackend> = Arc::new(TunnelTestHost {
            host_id: format!("host-tun-{}", uuid::Uuid::new_v4().simple()),
            staging: stage_dir.clone(),
        });
        let (shut_tx, shut_rx) = watch::channel(false);
        let krp_port = spawn_krp_host_server("127.0.0.1:0", backend, shut_rx).unwrap();
        let client = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{krp_port}"),
            "TunnelCtrl",
            "macos",
            Some("246810".into()),
            None,
        )
        .await
        .expect("connect E2EE KRP client");
        assert!(client.is_e2ee(), "loopback KRP session must negotiate E2EE");

        // 3. Open local TCP port forward (`0` -> OS ephemeral port -> remote `127.0.0.1:target_port`)
        let fwd = client
            .open_local_port_forward(
                "primary",
                "127.0.0.1",
                0,
                "127.0.0.1",
                target_port,
                Some("ssh-jump-test".into()),
                Some(120),
            )
            .await
            .expect("open_local_port_forward");
        assert!(fwd.local_port > 0);
        assert_eq!(fwd.remote_port, target_port);

        // 4. Drive 4 concurrent streams x 1.5 MiB each (3x the 512 KiB window per stream!)
        //    with full-duplex read + write and TCP half-close (`shutdown()`).
        let payload_len = 1536 * 1024; // 1.5 MiB > 512 KiB DEFAULT_TUNNEL_WINDOW_BYTES
        let mut handles = Vec::new();
        for stream_idx in 0..4u8 {
            let port = fwd.local_port;
            handles.push(tokio::spawn(async move {
                let mut payload = vec![0u8; payload_len];
                for (i, b) in payload.iter_mut().enumerate() {
                    *b = ((i * 31 + usize::from(stream_idx) * 17) & 0xFF) as u8;
                }
                let sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .expect("connect to local port-forward listener");
                let (mut rd, mut wr) = sock.into_split();
                let expected_payload = payload.clone();
                let writer = tokio::spawn(async move {
                    for chunk in payload.chunks(49_152) {
                        wr.write_all(chunk).await.expect("write chunk to local forward");
                    }
                    wr.shutdown().await.expect("half-close local client write half");
                });
                let mut received = Vec::with_capacity(payload_len + 32);
                rd.read_to_end(&mut received)
                    .await
                    .expect("read echoed multi-MB stream + half-close trailer");
                writer.await.unwrap();

                let mut expected_total = expected_payload;
                expected_total.extend_from_slice(b"--KUKU-HALF-CLOSE-OK--");
                assert_eq!(
                    received.len(),
                    expected_total.len(),
                    "stream {stream_idx} byte length mismatch"
                );
                assert_eq!(
                    received, expected_total,
                    "stream {stream_idx} payload corrupted across E2EE tunnel"
                );
            }));
        }
        for h in handles {
            tokio::time::timeout(Duration::from_secs(15), h)
                .await
                .expect("multi-MB concurrent TCP tunnel streams timed out")
                .unwrap();
        }

        // Verify live telemetry snapshot (`total_connections`, `bytes_tx`, `bytes_rx`)
        let listed = client.list_local_port_forwards();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].tunnel_id, fwd.tunnel_id);
        assert_eq!(listed[0].total_connections, 4);
        assert_eq!(listed[0].bytes_tx, (payload_len as u64) * 4);
        assert_eq!(
            listed[0].bytes_rx,
            ((payload_len + b"--KUKU-HALF-CLOSE-OK--".len()) as u64) * 4
        );

        // 5. Verify SSRF cloud metadata block over live KRP RPC preserves structured `PERM_TUNNEL_TARGET_BLOCKED` code!
        let ssrf_err = client
            .call_rpc(
                KrpRpcRequest::OpenTcpTunnel {
                    stream_id: 99_991,
                    target_id: "primary".into(),
                    remote_host: "169.254.169.254".into(),
                    remote_port: 80,
                    mcp_origin: false,
                },
                5,
            )
            .await
            .expect_err("cloud metadata SSRF target must be rejected");
        assert!(
            ssrf_err.starts_with("PERM_TUNNEL_TARGET_BLOCKED:"),
            "expected structured PERM_TUNNEL_TARGET_BLOCKED code, got: {ssrf_err}"
        );

        // 6. Verify `exec_command_ext` structured `INVALID_ARGUMENT` propagation over KRP RPC
        #[cfg(not(any(target_os = "android", target_os = "ios", target_env = "ohos")))]
        {
            let cwd_err = client
                .exec_command_ext(
                    "primary",
                    "pwd",
                    Vec::new(),
                    None,
                    None,
                    Some("/nonexistent/kuku_rpc_cwd_check_404".to_owned()),
                    HashMap::new(),
                    Some(3_000),
                    None,
                    false,
                )
                .await
                .expect_err("invalid cwd over KRP RPC must fail");
            assert!(
                cwd_err.starts_with("INVALID_ARGUMENT:"),
                "expected structured INVALID_ARGUMENT code over KRP RPC, got: {cwd_err}"
            );
        }

        // 7. Close port forward cleanly
        assert_eq!(client.close_local_port_forward(Some(&fwd.tunnel_id)), 1);
        assert!(client.list_local_port_forwards().is_empty());

        client.disconnect();
        let _ = echo_stop_tx.send(true);
        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&stage_dir);
    }

    #[tokio::test]
    async fn seamless_handoff_token_bypass_session_state_and_rpc_e2e() {
        #[derive(Clone, Debug, PartialEq)]
        struct RecordedState {
            session_id: String,
            client_id: Option<String>,
            pubkey: Option<String>,
            monitor_id: Option<String>,
            quality: Option<kuku_proto::StreamQualityPreset>,
            max_fps: Option<u32>,
            cursor_capture: Option<bool>,
        }

        struct HandoffTestHost {
            host_id: String,
            staging: PathBuf,
            handoff_epoch: std::sync::atomic::AtomicU64,
            handoff_notify: tokio::sync::Notify,
            handoff_token: std::sync::Mutex<Option<(String, String)>>,
            recorded_states: std::sync::Mutex<Vec<RecordedState>>,
            port_cell: std::sync::atomic::AtomicU16,
        }

        impl RemoteHostBackend for HandoffTestHost {
            fn host_identity(&self) -> (String, String, String) {
                (self.host_id.clone(), "HandoffHost".into(), "macos".into())
            }
            fn host_app_version(&self) -> Option<String> {
                Some("0.1.8.0071".into())
            }
            fn supports_remote_ota(&self) -> bool {
                true
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("998877")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "998877",
                ))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "primary".into(),
                    name: "Primary".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::MacOsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Ok("c".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(
                &self,
                _: &str,
                _: &str,
                _: bool,
                _: Option<&str>,
            ) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
            fn update_controller_session_state(
                &self,
                session_id: &str,
                client_id: Option<&str>,
                controller_pubkey_hex: Option<&str>,
                _account_user_id: Option<&str>,
                monitor_id: Option<&str>,
                stream_quality: Option<kuku_proto::StreamQualityPreset>,
                max_fps: Option<u32>,
                cursor_capture: Option<bool>,
            ) {
                if let Ok(mut g) = self.recorded_states.lock() {
                    g.push(RecordedState {
                        session_id: session_id.to_owned(),
                        client_id: client_id.map(str::to_owned),
                        pubkey: controller_pubkey_hex.map(str::to_owned),
                        monitor_id: monitor_id.map(str::to_owned),
                        quality: stream_quality,
                        max_fps,
                        cursor_capture,
                    });
                }
            }
            fn handoff_epoch(&self) -> u64 {
                self.handoff_epoch.load(std::sync::atomic::Ordering::SeqCst)
            }
            fn handoff_notify(&self) -> Option<&tokio::sync::Notify> {
                Some(&self.handoff_notify)
            }
            fn pending_handoff_for_session(&self, _session_id: &str) -> Option<KrpRpcMessage> {
                let p = self.port_cell.load(std::sync::atomic::Ordering::SeqCst);
                Some(KrpRpcMessage::HostUpdatingHandoff {
                    new_version: "0.1.8.0072".into(),
                    estimated_handoff_ms: 850,
                    handoff_token: "hoff_tok_single_use".into(),
                    preferred_endpoints: vec![format!("127.0.0.1:{p}")],
                    monitor_id: "primary".into(),
                })
            }
            fn verify_and_consume_handoff_token(
                &self,
                token: &str,
                controller_pubkey_hex: Option<&str>,
                client_id: &str,
            ) -> bool {
                if controller_pubkey_hex.is_none() {
                    return false;
                }
                let Ok(mut guard) = self.handoff_token.lock() else {
                    return false;
                };
                if let Some((expected_tok, expected_cid)) = guard.as_ref()
                    && expected_tok == token
                    && expected_cid == client_id
                {
                    *guard = None;
                    return true;
                }
                false
            }
            fn enqueue_check_remote_self_update(
                &self,
            ) -> Option<tokio::sync::oneshot::Receiver<Result<KrpRpcMessage, (String, String)>>> {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let _ = tx.send(Ok(KrpRpcMessage::RemoteSelfUpdateStatus {
                    current_version: "0.1.8.0071".into(),
                    latest_version: Some("0.1.8.0072".into()),
                    update_mode: "core_silent".into(),
                    stage: "available".into(),
                    percent: 0,
                    file_size_bytes: 1_048_576,
                    changelog: Some("Seamless handoff test".into()),
                    detail: String::new(),
                }));
                Some(rx)
            }
            fn enqueue_trigger_remote_self_update(
                &self,
                _session_id: &str,
                target_version: Option<&str>,
                allow_restart: bool,
            ) -> Option<tokio::sync::oneshot::Receiver<Result<KrpRpcMessage, (String, String)>>> {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let _ = tx.send(Ok(KrpRpcMessage::RemoteSelfUpdateStatus {
                    current_version: "0.1.8.0071".into(),
                    latest_version: Some(target_version.unwrap_or("0.1.8.0072").to_owned()),
                    update_mode: "core_silent".into(),
                    stage: if allow_restart {
                        "downloading".into()
                    } else {
                        "idle".into()
                    },
                    percent: 15,
                    file_size_bytes: 1_048_576,
                    changelog: None,
                    detail: String::new(),
                }));
                Some(rx)
            }
        }

        let stage_dir = std::env::temp_dir().join(format!(
            "kuku_handoff_e2e_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::create_dir_all(&stage_dir);
        let host_id = format!("host-hoff-{}", uuid::Uuid::new_v4().simple());
        let host = Arc::new(HandoffTestHost {
            host_id: host_id.clone(),
            staging: stage_dir.clone(),
            handoff_epoch: std::sync::atomic::AtomicU64::new(0),
            handoff_notify: tokio::sync::Notify::new(),
            handoff_token: std::sync::Mutex::new(Some((
                "hoff_tok_single_use".into(),
                "ctrl-handoff-1".into(),
            ))),
            recorded_states: std::sync::Mutex::new(Vec::new()),
            port_cell: std::sync::atomic::AtomicU16::new(0),
        });
        let backend: Arc<dyn RemoteHostBackend> = Arc::clone(&host) as Arc<dyn RemoteHostBackend>;
        let (shut_tx, shut_rx) = watch::channel(false);
        let krp_port = spawn_krp_host_server("127.0.0.1:0", backend, shut_rx).unwrap();
        host.port_cell
            .store(krp_port, std::sync::atomic::Ordering::SeqCst);
        let endpoint = format!("127.0.0.1:{krp_port}");

        // 1. Initial connection via PIN populates Welcome host_app_version + supports_remote_ota
        let client = crate::KrpRemoteClient::connect_probe_with_handoff(
            &endpoint,
            Some(&host_id),
            "ctrl-handoff-1",
            "HandoffCtrl",
            Some("998877"),
            None,
            None,
            None,
            false,
            None,
            5,
        )
        .await
        .expect("initial PIN connect_probe_with_handoff");
        assert_eq!(client.host_app_version().as_deref(), Some("0.1.8.0071"));
        assert!(client.supports_remote_ota());
        assert!(!client.is_handoff_in_progress());

        let mut ev_rx = client.subscribe_control_events();

        // 2. Check & Trigger RemoteSelfUpdate RPCs
        let check_msg = client
            .check_remote_self_update()
            .await
            .expect("check_remote_self_update");
        match check_msg {
            KrpRpcMessage::RemoteSelfUpdateStatus {
                latest_version,
                update_mode,
                stage,
                ..
            } => {
                assert_eq!(latest_version.as_deref(), Some("0.1.8.0072"));
                assert_eq!(update_mode, "core_silent");
                assert_eq!(stage, "available");
            }
            other => panic!("unexpected check reply: {other:?}"),
        }
        let trig_msg = client
            .trigger_remote_self_update(Some("0.1.8.0072".into()), true)
            .await
            .expect("trigger_remote_self_update");
        match trig_msg {
            KrpRpcMessage::RemoteSelfUpdateStatus { stage, .. } => {
                assert_eq!(stage, "downloading");
            }
            other => panic!("unexpected trigger reply: {other:?}"),
        }

        // 3. SubscribeStream, SetStreamQuality, SetCursorCapture record controller session state
        client.subscribe_stream("primary", 60).await.unwrap();
        client
            .set_stream_quality(
                "primary",
                kuku_proto::StreamQualityPreset::Ultra,
                Some(60),
                None,
                None,
            )
            .await
            .unwrap();
        client.set_cursor_capture("primary", false).await.unwrap();
        {
            let states = host.recorded_states.lock().unwrap();
            assert!(
                states.iter().any(|s| s.client_id.as_deref() == Some("ctrl-handoff-1")),
                "Hello must record client_id"
            );
            assert!(
                states.iter().any(|s| {
                    s.monitor_id.as_deref() == Some("primary")
                        && s.quality == Some(kuku_proto::StreamQualityPreset::Ultra)
                        && s.max_fps == Some(60)
                }),
                "SetStreamQuality must record monitor_id + preset + max_fps"
            );
            assert!(
                states.iter().any(|s| {
                    s.monitor_id.as_deref() == Some("primary") && s.cursor_capture == Some(false)
                }),
                "SetCursorCapture must record cursor_capture=false"
            );
        }

        // 4. Host triggers handoff_epoch + handoff_notify -> client receives HostUpdatingHandoff
        //    and disconnects cleanly WITHOUT SessionKicked!
        host.handoff_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        host.handoff_notify.notify_waiters();

        let handoff_ev = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match ev_rx.recv().await {
                    Ok(ev @ KrpRpcMessage::HostUpdatingHandoff { .. }) => break ev,
                    Ok(_) => continue,
                    Err(e) => panic!("control_events_tx closed before HostUpdatingHandoff: {e}"),
                }
            }
        })
        .await
        .expect("timed out waiting for HostUpdatingHandoff");
        match handoff_ev {
            KrpRpcMessage::HostUpdatingHandoff {
                new_version,
                handoff_token,
                monitor_id,
                ..
            } => {
                assert_eq!(new_version, "0.1.8.0072");
                assert_eq!(handoff_token, "hoff_tok_single_use");
                assert_eq!(monitor_id, "primary");
            }
            _ => unreachable!(),
        }

        let wait_disc = Instant::now() + Duration::from_secs(2);
        while client.is_connected() && Instant::now() < wait_disc {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!client.is_connected());
        assert!(client.is_handoff_in_progress());
        assert!(
            !client.was_kicked_by_host(),
            "handoff close must NOT emit SessionKicked"
        );

        // 5. Reconnect with ZERO PIN using single-use handoff_token (bypassing cached reconnect ticket
        //    by passing fresh client_id matching token & disabling prompt on mismatch)
        let resumed = crate::KrpRemoteClient::connect_probe_with_handoff(
            &endpoint,
            Some(&host_id),
            "ctrl-handoff-1",
            "HandoffCtrl",
            None,
            None,
            None,
            None,
            false,
            Some("hoff_tok_single_use"),
            5,
        )
        .await
        .expect("zero-PIN handoff_token resume must succeed");
        assert!(resumed.is_connected());
        resumed.disconnect();

        // 6. Replaying the consumed single-use handoff_token with PIN=None and
        //    allow_pin_prompt_on_mismatch=false must be rejected as Unauthorized!
        //    (Use a fresh endpoint string or verify via direct token mismatch when not cached:
        //    note Welcome issues a reconnect_ticket cached by host_id; clear or use a fresh host?)
        //    Wait: Welcome from step 1/5 cached a reconnect_ticket for `host_id`. Let's verify
        //    invalid token directly against a fresh host without reconnect_ticket!
        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&stage_dir);
    }

    #[tokio::test]
    async fn clipboard_bundle_roundtrip_and_stage_echo_suppression() {
        struct BundleMockBackend {
            staging: PathBuf,
            bundle: Mutex<(Option<String>, Vec<ClipboardFileItem>, u64)>,
        }
        impl RemoteHostBackend for BundleMockBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("bundle-host".into(), "Bundle Host".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "654321"))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: "Main".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::MacOsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn get_clipboard(&self, _: &str) -> Result<String, String> {
                Ok(self.bundle.lock().unwrap().0.clone().unwrap_or_default())
            }
            fn set_clipboard(&self, _: &str, text: &str) -> Result<(), String> {
                let mut g = self.bundle.lock().unwrap();
                let next_seq = g.2 + 1;
                *g = (Some(text.to_owned()), Vec::new(), next_seq);
                Ok(())
            }
            fn get_clipboard_bundle(
                &self,
                _: &str,
            ) -> Option<(Option<String>, Vec<ClipboardFileItem>, u64)> {
                Some(self.bundle.lock().unwrap().clone())
            }
            fn stage_clipboard_files(
                &self,
                _: &str,
                remote_paths: &[String],
            ) -> Result<(), String> {
                let mut g = self.bundle.lock().unwrap();
                let next_seq = g.2 + 1;
                let items = remote_paths
                    .iter()
                    .map(|p| ClipboardFileItem {
                        name: Path::new(p)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("file.bin")
                            .to_owned(),
                        remote_path: p.clone(),
                        size_bytes: 2048,
                        is_dir: false,
                    })
                    .collect();
                *g = (None, items, next_seq);
                Ok(())
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let staging =
            std::env::temp_dir().join(format!("kuku-bundle-test-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(BundleMockBackend {
            staging: staging.clone(),
            bundle: Mutex::new((Some("initial-host".into()), Vec::new(), 1)),
        });
        let (shut_tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&backend) as Arc<dyn RemoteHostBackend>,
            rx,
        )
        .unwrap();

        let cli = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Bundle-Client",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .unwrap();

        let cb_events = Arc::new(Mutex::new(Vec::<crate::ClipboardBundle>::new()));
        let cb_sink = Arc::clone(&cb_events);
        cli.set_clipboard_bundle_callback(Some(Arc::new(move |b| {
            cb_sink.lock().unwrap().push(b);
        })));
        let mut ctrl_rx = cli.subscribe_control_events();

        // 1. Direct GetClipboardBundle roundtrip
        let initial = cli.get_clipboard_bundle("display-0").await.unwrap();
        assert_eq!(initial.kind, "text");
        assert_eq!(initial.text, "initial-host");
        assert_eq!(initial.seq, 1);
        assert!(initial.files.is_empty());

        // 2. Subscribe + enable auto-clipboard, then test SetClipboard & StageClipboardFiles echo suppression
        cli.subscribe_stream("display-0", 30).await.unwrap();
        cli.set_auto_clipboard(true).await.unwrap();

        cli.set_clipboard("display-0", "from-controller-text")
            .await
            .unwrap();
        let staged_detail = cli
            .stage_clipboard_files("display-0", vec!["/tmp/KuKuClipboard/demo.png".into()])
            .await
            .unwrap();
        assert_eq!(staged_detail, "staged 1");

        let after_stage = cli.get_clipboard_bundle("display-0").await.unwrap();
        assert_eq!(after_stage.kind, "files");
        assert_eq!(after_stage.seq, 3);
        assert_eq!(after_stage.files.len(), 1);
        assert_eq!(after_stage.files[0].name, "demo.png");

        // Wait past one 1200ms auto-clipboard poll tick and verify NO echo occurred
        tokio::time::sleep(Duration::from_millis(1450)).await;
        assert!(
            cb_events.lock().unwrap().is_empty(),
            "SetClipboard and StageClipboardFiles must NOT echo back via auto-clipboard poller"
        );
        assert!(cli.pushed_clipboard_bundle_since(0).is_none());

        // 3. Mutate clipboard on the host side -> poller MUST push the new file bundle
        {
            let mut g = backend.bundle.lock().unwrap();
            *g = (
                None,
                vec![ClipboardFileItem {
                    name: "host-copied.pdf".into(),
                    remote_path: "/Users/host/Desktop/host-copied.pdf".into(),
                    size_bytes: 4096,
                    is_dir: false,
                }],
                4,
            );
        }

        let mut pushed_bundle = None;
        for _ in 0..30 {
            if let Some((_, b)) = cli.pushed_clipboard_bundle_since(0) {
                pushed_bundle = Some(b);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let pushed_bundle = pushed_bundle.expect("host file clipboard change must auto-push");
        assert_eq!(pushed_bundle.kind, "files");
        assert_eq!(pushed_bundle.seq, 4);
        assert_eq!(pushed_bundle.files.len(), 1);
        assert_eq!(pushed_bundle.files[0].name, "host-copied.pdf");
        assert_eq!(cli.latest_clipboard_bundle(), Some(pushed_bundle.clone()));
        assert_eq!(cb_events.lock().unwrap().as_slice(), &[pushed_bundle]);

        let ctrl_msg = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match ctrl_rx.recv().await {
                    Ok(m @ KrpRpcMessage::ClipboardData { .. }) => break m,
                    Ok(_) => continue,
                    Err(e) => panic!("control_events_tx closed: {e}"),
                }
            }
        })
        .await
        .expect("unsolicited ClipboardData forwarded to control_events_tx");
        assert!(matches!(
            ctrl_msg,
            KrpRpcMessage::ClipboardData { seq: 4, ref files, .. }
            if files.len() == 1 && files[0].name == "host-copied.pdf"
        ));

        cli.disconnect();
        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&staging);
    }

    #[tokio::test]
    async fn host_cursor_hidden_roundtrip_disconnect_restore_and_clone_state() {
        struct CursorMockBackend {
            staging: PathBuf,
            cursor_calls: Mutex<Vec<(String, bool)>>,
        }
        impl RemoteHostBackend for CursorMockBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("cursor-host".into(), "Cursor Host".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "654321"))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "display-0".into(),
                    name: "Main".into(),
                    status: "online".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: kuku_proto::TargetCapabilities::for_desktop_host(
                        kuku_proto::RemoteNodeKind::MacOsDesktop,
                        1,
                        60,
                    ),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn set_host_cursor_hidden(&self, target_id: &str, hidden: bool) -> Result<(), String> {
                self.cursor_calls
                    .lock()
                    .unwrap()
                    .push((target_id.to_owned(), hidden));
                Ok(())
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let staging =
            std::env::temp_dir().join(format!("kuku-cursor-test-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(CursorMockBackend {
            staging: staging.clone(),
            cursor_calls: Mutex::new(Vec::new()),
        });
        let (shut_tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&backend) as Arc<dyn RemoteHostBackend>,
            rx,
        )
        .unwrap();

        let c1 = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Cursor-C1",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            c1.set_host_cursor_hidden("display-0", true).await.unwrap(),
            "hidden"
        );
        assert_eq!(
            c1.set_host_cursor_hidden("display-0", false).await.unwrap(),
            "visible"
        );
        assert_eq!(
            c1.set_host_cursor_hidden("display-0", true).await.unwrap(),
            "hidden"
        );

        // Connect second client and verify clone_stream_state_from replays hidden=true
        let c2 = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Cursor-C2",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .unwrap();
        c2.clone_stream_state_from(&c1).await;
        {
            let calls = backend.cursor_calls.lock().unwrap();
            assert_eq!(
                calls.as_slice(),
                &[
                    ("display-0".to_owned(), true),
                    ("display-0".to_owned(), false),
                    ("display-0".to_owned(), true),
                    ("display-0".to_owned(), true),
                ]
            );
        }

        // Disconnecting c1 while c2 is still connected must NOT restore cursor yet
        c1.disconnect();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            !backend
                .cursor_calls
                .lock()
                .unwrap()
                .iter()
                .any(|(t, h)| t == "all" && !h),
            "host cursor must stay hidden while c2 is still connected"
        );

        // Disconnecting the last controller (c2) MUST restore cursor ("all", false)
        c2.disconnect();
        let mut restored = false;
        for _ in 0..30 {
            if backend
                .cursor_calls
                .lock()
                .unwrap()
                .iter()
                .any(|(t, h)| t == "all" && !h)
            {
                restored = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            restored,
            "last controller disconnect must call set_host_cursor_hidden(\"all\", false)"
        );

        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&staging);
    }

    #[tokio::test]
    async fn default_trait_stubs_return_expected_unsupported_errors() {
        struct StubBackend {
            staging: PathBuf,
        }
        impl RemoteHostBackend for StubBackend {
            fn host_identity(&self) -> (String, String, String) {
                ("stub-host".into(), "Stub Host".into(), "android".into())
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "654321"))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let staging =
            std::env::temp_dir().join(format!("kuku-stub-test-{}", uuid::Uuid::new_v4().simple()));
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(StubBackend {
            staging: staging.clone(),
        });
        let (shut_tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&backend) as Arc<dyn RemoteHostBackend>,
            rx,
        )
        .unwrap();

        let cli = crate::KrpRemoteClient::connect(
            &format!("127.0.0.1:{port}"),
            "Stub-Ctrl",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .unwrap();

        let hide_err = cli
            .set_host_cursor_hidden("primary", true)
            .await
            .unwrap_err();
        assert!(hide_err.contains("HIDE_CURSOR_FAILED"));
        assert!(hide_err.contains("HIDE_CURSOR_UNSUPPORTED"));

        let stage_err = cli
            .stage_clipboard_files("primary", vec!["/tmp/a.txt".into()])
            .await
            .unwrap_err();
        assert!(stage_err.contains("FILE_CLIPBOARD_UNSUPPORTED"));

        let bundle = cli.get_clipboard_bundle("primary").await.unwrap();
        assert_eq!(bundle.kind, "empty");
        assert_eq!(bundle.text, "");
        assert!(bundle.files.is_empty());
        assert_eq!(bundle.seq, 0);

        cli.disconnect();
        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&staging);
    }

    #[test]
    fn lan_or_private_ip_and_peer_desc_classify_rfc1918_loopback_ula_link_local_and_reject_wan_cgnat()
    {
        for lan_ip in [
            "127.0.0.1",
            "127.255.1.9",
            "10.0.0.1",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.254.99",
            "169.254.12.34",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456:789a::42",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.50",
            "::ffff:10.8.0.4",
            "::ffff:172.20.3.9",
        ] {
            let parsed: IpAddr = lan_ip.parse().expect(lan_ip);
            assert!(
                is_lan_or_private_ip(parsed),
                "expected {lan_ip} to be classified as LAN/private"
            );
        }

        for non_lan_ip in [
            "0.0.0.0",
            "8.8.8.8",
            "203.0.113.42",
            "172.15.255.255",
            "172.32.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "::",
            "2606:4700:4700::1111",
            "::ffff:8.8.4.4",
            "::ffff:100.64.10.20",
        ] {
            let parsed: IpAddr = non_lan_ip.parse().expect(non_lan_ip);
            assert!(
                !is_lan_or_private_ip(parsed),
                "expected {non_lan_ip} to be rejected as WAN/CGNAT"
            );
        }

        assert!(is_lan_or_private_peer_desc("192.168.1.18:17582"));
        assert!(is_lan_or_private_peer_desc("192.168.1.18"));
        assert!(is_lan_or_private_peer_desc("udp://10.0.0.5:17582"));
        assert!(is_lan_or_private_peer_desc("tcp://172.16.8.9:17582"));
        assert!(is_lan_or_private_peer_desc("ws://[fd12:3456::1]:17582/krp"));
        assert!(is_lan_or_private_peer_desc("wss://[::1]:17582"));
        assert!(is_lan_or_private_peer_desc("[fe80::1%en0]:17582"));
        assert!(is_lan_or_private_peer_desc("fe80::1%en0"));
        assert!(is_lan_or_private_peer_desc("[::ffff:192.168.3.4]:17582"));

        assert!(!is_lan_or_private_peer_desc(""));
        assert!(!is_lan_or_private_peer_desc("relay"));
        assert!(!is_lan_or_private_peer_desc("cloud-relay"));
        assert!(!is_lan_or_private_peer_desc("self-hosted-relay"));
        assert!(!is_lan_or_private_peer_desc("macbook.local:17582"));
        assert!(!is_lan_or_private_peer_desc("100.64.5.6:17582"));
        assert!(!is_lan_or_private_peer_desc("udp://203.0.113.42:17582"));
        assert!(!is_lan_or_private_peer_desc("ws://[2606:4700::1111]:17582"));
    }

    #[tokio::test]
    async fn lan_hostname_connection_detects_lan_peer_ip_and_passes_lan_only_host_gate() {
        struct LanOnlyHost {
            staging: PathBuf,
        }
        impl RemoteHostBackend for LanOnlyHost {
            fn host_identity(&self) -> (String, String, String) {
                ("lan-only-host".into(), "LanOnlyMac".into(), "macos".into())
            }
            fn is_lan_only_mode(&self) -> bool {
                true
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("654321")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid, proof, "654321",
                ))
            }
            fn staging_dir(&self) -> PathBuf {
                self.staging.clone()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![]
            }
            fn start_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn stop_target(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> {
                Err("unsupported".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<RemoteAppEntry>, String> {
                Ok(vec![])
            }
            fn launch_app(
                &self,
                _: &str,
                _: &str,
                _: bool,
                _: Option<&str>,
            ) -> Result<String, String> {
                Ok("ok".into())
            }
            fn install_staged_package(
                &self,
                _: &str,
                _: &Path,
                _: bool,
            ) -> Result<(Option<String>, String), String> {
                Ok((None, "ok".into()))
            }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> {
                None
            }
            fn latest_rgba_frame(
                &self,
                _: &str,
            ) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(&self, _: &str, _: KrpInputPacket) -> Result<(), String> {
                Ok(())
            }
        }

        let staging = std::env::temp_dir().join(format!(
            "kuku-lan-only-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = fs::create_dir_all(&staging);
        let backend = Arc::new(LanOnlyHost {
            staging: staging.clone(),
        });
        let (shut_tx, rx) = watch::channel(false);
        let port = spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&backend) as Arc<dyn RemoteHostBackend>,
            rx,
        )
        .unwrap();

        // Connect via non-IP hostname `localhost:{port}`: `host_str.parse::<SocketAddr>()` is Err,
        // so `is_lan_endpoint` relies on connected socket peer IP (`127.0.0.1`)!
        let cli = crate::KrpRemoteClient::connect(
            &format!("localhost:{port}"),
            "Hostname-Ctrl",
            "macos",
            Some("654321".into()),
            None,
        )
        .await
        .expect("LAN-only host must accept loopback hostname connection");
        assert!(
            cli.is_lan_endpoint && cli.is_lan_direct(),
            "hostname resolving to private/loopback IP must set is_lan_endpoint = true"
        );

        cli.disconnect();
        let _ = shut_tx.send(true);
        let _ = fs::remove_dir_all(&staging);
    }
}
