//! `KuKu Cloud` Mesh Client, 7-Day Offline `DeviceMeshLease` Cache, WSS Signaling & Token-Bucket
//! Rate Limiter (`docs/08` §5.1 & §8.1–§8.2).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kuku_proto::{
    AndroidApkFlavor, CloudAppSsoPollRequest, CloudAppSsoPollResponse, CloudAppSsoStartRequest,
    CloudAppSsoStartResponse, CloudChangePasswordRequest, CloudDeleteAccountRequest,
    CloudDeviceEnrollCreateRequest, CloudDeviceEnrollCreateResponse,
    CloudDeviceEnrollRedeemRequest, CloudDeviceEnrollRedeemResponse,
    CloudFeedbackLookupRequest, CloudFeedbackLookupTicket, CloudFeedbackStatusItem,
    CloudFeedbackSubmitRequest, CloudFeedbackSubmitResponse, CloudForgotPasswordRequest,
    CloudForgotPasswordResponse, CloudLoginRequest, CloudLoginResponse, CloudPolicyRefreshResponse,
    CloudQrConfirmRequest, CloudQrCreateRequest, CloudQrCreateResponse, CloudQrStatusResponse,
    CloudRefreshRequest, CloudRegisterRequest, CloudRemoteDeviceSignOutRequest,
    CloudResetPasswordRequest, DeviceMeshLease, EntitlementPolicy, MeshDeviceRegistration,
    MeshNodeSummary, OfficialRelayNodeCert, PublicChangelogEntry, PublicOAuthProviderBrief,
    RelayNodeRttProbe, RelaySessionRequest, RelaySessionTicket, RemoteNodeKind,
    SelfHostedPeerAnnounce, SelfHostedPeerSummary, SelfHostedPeersResponse,
    SelfHostedPunchRequest, SelfHostedPunchResponse, SelfHostedRelayNode,
    SelfHostedSignalEnvelope, SignalEnvelope, TransportPathKind, derive_peer_code, percent_encode,
    private_node_scope_id, ws_to_http_base,
};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot, watch};

use crate::server::{
    RemoteHostBackend, connect_host_to_relay_ws, connect_host_to_relay_ws_with_paired_notify,
};
use crate::ws::{WsFrame, client_ws_connect, try_pop_ws_frame, write_ws_frame};

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Token-bucket byte rate limiter enforcing `EntitlementPolicy::relay_rate_limit_kbps`
/// (`docs/08` §5.1 Tier 2).
#[derive(Debug)]
pub struct RelayRateLimiter {
    bytes_per_sec: f64,
    burst_bytes: f64,
    available: f64,
    last_refill: Instant,
}

impl RelayRateLimiter {
    pub fn from_kbps(kbps: u32) -> Self {
        let bps = (kbps.max(64) as f64) * 1000.0 / 8.0;
        let burst = (bps * 0.6).clamp(32.0 * 1024.0, 128.0 * 1024.0);
        Self {
            bytes_per_sec: bps,
            burst_bytes: burst,
            available: burst,
            last_refill: Instant::now(),
        }
    }

    pub fn update_kbps(&mut self, kbps: u32) {
        self.bytes_per_sec = (kbps.max(64) as f64) * 1000.0 / 8.0;
        self.burst_bytes = (self.bytes_per_sec * 0.6).clamp(32.0 * 1024.0, 128.0 * 1024.0);
        if self.available > self.burst_bytes {
            self.available = self.burst_bytes;
        }
    }

    /// Computes how long the caller should wait before sending `bytes_len` bytes, advancing the bucket.
    pub fn consume(&mut self, bytes_len: usize) -> Duration {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.available = (self.available + elapsed * self.bytes_per_sec).min(self.burst_bytes);

        let cost = bytes_len as f64;
        self.available -= cost;
        if self.available >= 0.0 {
            Duration::ZERO
        } else {
            let deficit = -self.available;
            Duration::from_secs_f64((deficit / self.bytes_per_sec).min(2.0))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedCloudSession {
    pub cloud_base_url: String,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    pub lease: DeviceMeshLease,
}

static ACTIVE_CLOUD_LEASE: OnceLock<RwLock<Option<DeviceMeshLease>>> = OnceLock::new();
static TRUSTED_CLOUD_AUTHORITY_PUBKEY: OnceLock<RwLock<Option<String>>> = OnceLock::new();
static CLOUD_AUTHORITY_CACHE_DIR: OnceLock<RwLock<Option<std::path::PathBuf>>> = OnceLock::new();
static GLOBAL_NETWORK_WAKE_TX: OnceLock<watch::Sender<u64>> = OnceLock::new();

fn global_network_wake_sender() -> &'static watch::Sender<u64> {
    GLOBAL_NETWORK_WAKE_TX.get_or_init(|| watch::channel(0u64).0)
}

/// Flushes DNS/HTTP caches and wakes all live `/v1/signal` connections to rebind cleanly
/// (e.g., after Windows Modern Standby wake or NIC/VPN topology changes).
pub fn trigger_signal_reconnect_on_network_change() {
    static LAST_FLUSH_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let prev = LAST_FLUSH_MS.load(std::sync::atomic::Ordering::Relaxed);
    if now_ms.saturating_sub(prev) >= 250
        && LAST_FLUSH_MS
            .compare_exchange(
                prev,
                now_ms,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_ok()
    {
        crate::ws::flush_dns_cache();
        reset_network_transports();
    }
    global_network_wake_sender().send_modify(|v| *v = v.wrapping_add(1));
}

tokio::task_local! {
    static SCOPED_EXPECTED_HOST_ID: String;
}

pub async fn with_expected_target_host_id<F: std::future::Future>(
    host_id: impl Into<String>,
    fut: F,
) -> F::Output {
    let hid = host_id.into();
    if hid.trim().is_empty() {
        fut.await
    } else {
        SCOPED_EXPECTED_HOST_ID.scope(hid, fut).await
    }
}

pub fn current_expected_target_host_id() -> Option<String> {
    SCOPED_EXPECTED_HOST_ID
        .try_with(|s| s.trim().to_owned())
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn init_cloud_authority_cache_dir(dir: &Path) {
    if let Ok(mut g) = CLOUD_AUTHORITY_CACHE_DIR
        .get_or_init(|| RwLock::new(None))
        .write()
    {
        *g = Some(dir.to_path_buf());
    }
    if let Ok(raw) = fs::read_to_string(dir.join("cloud_authority_pubkey.txt")) {
        set_trusted_cloud_authority_pubkey(Some(raw.trim()));
    }
}

pub fn set_active_cloud_lease(lease: Option<DeviceMeshLease>) {
    let lock = ACTIVE_CLOUD_LEASE.get_or_init(|| RwLock::new(None));
    if let Ok(mut g) = lock.write() {
        *g = lease;
    }
}

pub fn active_cloud_lease() -> Option<DeviceMeshLease> {
    ACTIVE_CLOUD_LEASE
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|g| g.clone())
}

pub fn set_trusted_cloud_authority_pubkey(pubkey_hex: Option<&str>) {
    let Some(clean) = pubkey_hex
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
    else {
        return;
    };
    let lock = TRUSTED_CLOUD_AUTHORITY_PUBKEY.get_or_init(|| RwLock::new(None));
    if let Ok(mut g) = lock.write() {
        *g = Some(clean.clone());
    }
    if let Some(dir) = CLOUD_AUTHORITY_CACHE_DIR
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|g| g.clone())
    {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("cloud_authority_pubkey.txt"), &clean);
    }
}

pub fn trusted_cloud_authority_pubkey() -> Option<String> {
    if let Some(pk) = TRUSTED_CLOUD_AUTHORITY_PUBKEY
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|g| g.clone())
    {
        return Some(pk);
    }
    CACHED_OFFICIAL_RELAY_CERTS
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|(_, pk, _, _)| pk.clone()))
}

fn write_private_json_atomic<T: Serialize + ?Sized>(
    dir: &Path,
    filename: &str,
    value: &T,
) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{filename}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let dst = dir.join(filename);
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

pub fn save_cloud_session(dir: &Path, session: &PersistedCloudSession) -> Result<(), String> {
    init_cloud_authority_cache_dir(dir);
    set_active_cloud_lease(Some(session.lease.clone()));
    write_private_json_atomic(dir, "cloud_session.json", session)
}

pub fn load_cloud_session(dir: &Path) -> Option<PersistedCloudSession> {
    init_cloud_authority_cache_dir(dir);
    let raw = fs::read_to_string(dir.join("cloud_session.json")).ok()?;
    let parsed: PersistedCloudSession = serde_json::from_str(&raw).ok()?;
    set_active_cloud_lease(Some(parsed.lease.clone()));
    Some(parsed)
}

pub fn clear_cloud_session(dir: &Path) {
    set_active_cloud_lease(None);
    let _ = fs::remove_file(dir.join("cloud_session.json"));
}

static TRUSTED_SELF_HOSTED_AUTHORITIES: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();

fn extract_ws_authority(ws_url: &str) -> String {
    let trimmed = ws_url.trim();
    let without_scheme = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("ws://"))
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    without_scheme
        .split(['/', '?'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn extract_ws_path(ws_url: &str) -> &str {
    let trimmed = ws_url.trim();
    let without_scheme = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("ws://"))
        .unwrap_or(trimmed);
    match without_scheme.find('/') {
        Some(idx) => {
            let rest = &without_scheme[idx..];
            rest.split('?').next().unwrap_or(rest)
        }
        None => "/",
    }
}

/// Registers customer-configured self-hosted relay `ws_url` authorities in the process-local allowlist
/// so `SignalEnvelope::RelayOpen { is_self_hosted: true }` can ONLY dial private RFC1918 LAN relays
/// that this host explicitly configured on local disk.
pub fn register_trusted_self_hosted_ws_urls<I, S>(urls: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let collected: Vec<String> = urls.into_iter().map(|u| u.as_ref().to_owned()).collect();
    crate::preflight::register_self_hosted_stun_ws_urls(collected.iter().map(String::as_str));
    let lock = TRUSTED_SELF_HOSTED_AUTHORITIES.get_or_init(|| RwLock::new(HashSet::new()));
    if let Ok(mut g) = lock.write() {
        for u in &collected {
            let auth = extract_ws_authority(u);
            if !auth.is_empty() {
                g.insert(auth);
            }
        }
    }
}

static SELF_HOSTED_OBSERVED_IPV4: OnceLock<RwLock<Option<(std::net::Ipv4Addr, Instant)>>> =
    OnceLock::new();
static SELF_HOSTED_PEER_ROOMS: OnceLock<RwLock<HashMap<(String, String), String>>> =
    OnceLock::new();

fn record_self_hosted_observed_ip(raw_ip: &str) {
    let trimmed = raw_ip.trim();
    if let Ok(std::net::IpAddr::V4(v4)) = trimmed.parse::<std::net::IpAddr>()
        && crate::portmap::is_routable_wan_ipv4(v4)
        && let Ok(mut g) = SELF_HOSTED_OBSERVED_IPV4
            .get_or_init(|| RwLock::new(None))
            .write()
    {
        *g = Some((v4, Instant::now()));
    }
}

fn cached_self_hosted_observed_public_ipv4() -> Option<std::net::Ipv4Addr> {
    let g = SELF_HOSTED_OBSERVED_IPV4.get()?.read().ok()?;
    let (ip, ts) = (*g)?;
    (ts.elapsed() < Duration::from_secs(180)).then_some(ip)
}

fn record_self_hosted_peer_room(ws_url: &str, device_id: &str, room_id: &str) {
    let clean_room = room_id.trim();
    let clean_dev = device_id.trim();
    if clean_room.is_empty() || clean_dev.is_empty() {
        return;
    }
    let norm_ws = ws_url.trim().trim_end_matches('/').to_owned();
    if let Ok(mut g) = SELF_HOSTED_PEER_ROOMS
        .get_or_init(|| RwLock::new(HashMap::new()))
        .write()
    {
        if g.len() >= 1024 {
            g.clear();
        }
        g.insert((norm_ws, clean_dev.to_owned()), clean_room.to_owned());
    }
}

fn lookup_self_hosted_peer_room(ws_url: &str, device_id: &str) -> Option<String> {
    let norm_ws = ws_url.trim().trim_end_matches('/').to_owned();
    SELF_HOSTED_PEER_ROOMS
        .get()?
        .read()
        .ok()?
        .get(&(norm_ws, device_id.trim().to_owned()))
        .cloned()
}

fn normalize_self_hosted_room_or_code(raw: &str) -> String {
    let compact = kuku_proto::normalize_peer_code(raw);
    if !compact.is_empty() && compact.bytes().all(|b| b.is_ascii_digit()) {
        compact
    } else {
        raw.trim().chars().filter(|c| !c.is_whitespace()).collect()
    }
}

fn is_ws_endpoint_loopback(ws_url: &str) -> bool {
    let auth = extract_ws_authority(ws_url);
    let host = if let Some(after_bracket) = auth.strip_prefix('[') {
        after_bracket.split(']').next().unwrap_or("")
    } else {
        auth.split(':').next().unwrap_or("")
    }
    .trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn is_ws_endpoint_private_or_local(ws_url: &str) -> bool {
    if is_ws_endpoint_loopback(ws_url) {
        return true;
    }
    let auth = extract_ws_authority(ws_url);
    let host = if let Some(after_bracket) = auth.strip_prefix('[') {
        after_bracket.split(']').next().unwrap_or("")
    } else {
        auth.split(':').next().unwrap_or("")
    }
    .trim();
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => !crate::portmap::is_routable_wan_ipv4(v4),
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback() || v6.is_unique_local(),
        Err(_) => host.ends_with(".local") || host.ends_with(".lan") || host.ends_with(".internal"),
    }
}

fn self_hosted_peer_to_mesh_summary(
    ws_url: &str,
    scope_id: &str,
    p: SelfHostedPeerSummary,
) -> MeshNodeSummary {
    if !p.room_id.is_empty() {
        record_self_hosted_peer_room(ws_url, &p.device_id, &p.room_id);
    }
    MeshNodeSummary {
        device_id: p.device_id,
        user_id: scope_id.to_owned(),
        display_name: p.display_name,
        os_platform: p.os_platform,
        node_kind: p.node_kind,
        apk_flavor: p.apk_flavor,
        public_key_hex: p.public_key_hex,
        online: p.online,
        krp_port: p.krp_port,
        lan_addrs: p.lan_addrs,
        wan_addrs: p.wan_addrs,
        requires_pin: p.requires_pin,
        targets: p.targets,
        last_seen_ms: p.last_seen_ms,
    }
}

fn is_trusted_local_self_hosted_authority(ws_url: &str) -> bool {
    let auth = extract_ws_authority(ws_url);
    if auth.is_empty() {
        return false;
    }
    TRUSTED_SELF_HOSTED_AUTHORITIES
        .get_or_init(|| RwLock::new(HashSet::new()))
        .read()
        .map(|g| g.contains(&auth))
        .unwrap_or(false)
}

/// Saves customer self-hosted relay nodes strictly on local disk (`self_hosted_relays.json`).
/// Never transmitted to or managed by `KuKu Cloud`.
pub fn save_self_hosted_relays(dir: &Path, nodes: &[SelfHostedRelayNode]) -> Result<(), String> {
    register_trusted_self_hosted_ws_urls(nodes.iter().map(|n| n.ws_url.as_str()));
    write_private_json_atomic(dir, "self_hosted_relays.json", nodes)
}

/// Reads customer self-hosted relay nodes stored strictly on local disk.
pub fn load_self_hosted_relays(dir: &Path) -> Vec<SelfHostedRelayNode> {
    let out: Vec<SelfHostedRelayNode> = fs::read_to_string(dir.join("self_hosted_relays.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    register_trusted_self_hosted_ws_urls(out.iter().map(|n| n.ws_url.as_str()));
    out
}

/// Optional zero-Cloud standby self-hosted relay configuration saved locally on a Host
/// (`standby_self_hosted.json`). Never transmitted to or managed by `KuKu Cloud`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandbySelfHostedConfig {
    pub ws_url: String,
    #[serde(default)]
    pub room_id: String,
    #[serde(default)]
    pub access_token: Option<String>,
}

pub fn save_standby_self_hosted(dir: &Path, cfg: &StandbySelfHostedConfig) -> Result<(), String> {
    register_trusted_self_hosted_ws_urls(std::iter::once(cfg.ws_url.as_str()));
    write_private_json_atomic(dir, "standby_self_hosted.json", cfg)
}

pub fn load_standby_self_hosted(dir: &Path) -> Option<StandbySelfHostedConfig> {
    let raw = fs::read_to_string(dir.join("standby_self_hosted.json")).ok()?;
    let parsed: StandbySelfHostedConfig = serde_json::from_str(&raw).ok()?;
    register_trusted_self_hosted_ws_urls(std::iter::once(parsed.ws_url.as_str()));
    Some(parsed)
}

pub fn clear_standby_self_hosted(dir: &Path) {
    let _ = fs::remove_file(dir.join("standby_self_hosted.json"));
}

#[derive(Debug, Clone)]
pub struct PrivateNodeAnnounceMeta {
    pub node_kind: RemoteNodeKind,
    pub apk_flavor: Option<AndroidApkFlavor>,
    pub krp_port: u16,
}

impl Default for PrivateNodeAnnounceMeta {
    fn default() -> Self {
        Self {
            node_kind: RemoteNodeKind::KukuVmInstance,
            apk_flavor: None,
            krp_port: 0,
        }
    }
}

/// Validates reachability & access key against a self-hosted `kuku-relay` node.
pub async fn probe_private_node_connection(
    ws_url: &str,
    access_token: Option<&str>,
) -> Result<(), String> {
    let clean_key = kuku_proto::validate_self_hosted_access_key(access_token)?;
    let http_base = ws_to_http_base(ws_url);
    let client = build_cloud_http_client(Duration::from_secs(4));
    let url = format!(
        "{http_base}/v1/self-hosted/peers?token={}",
        percent_encode(&clean_key)
    );
    let req = client
        .get(url)
        .timeout(Duration::from_secs(4))
        .header("x-kuku-relay-key", &clean_key);
    let resp = req
        .send()
        .await
        .map_err(|e| format!("无法连接自建私有节点 ({ws_url}): {e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("自建私有节点密钥错误（Access Key 不匹配）".into());
    }
    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("密钥错误尝试过于频繁，已被节点临时限流，请稍后再试".into());
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(CloudClient::extract_err_message(status, &text));
    }
    Ok(())
}

#[allow(clippy::type_complexity)]
static PRIVATE_PEERS_CACHE: OnceLock<RwLock<HashMap<(String, String), (Vec<MeshNodeSummary>, Instant)>>> =
    OnceLock::new();

fn private_peers_cache_key(ws_url: &str, access_token: Option<&str>) -> (String, String) {
    (
        ws_url.trim().trim_end_matches('/').to_owned(),
        access_token.map(str::trim).unwrap_or("").to_owned(),
    )
}

/// Returns recently fetched Private Cloud peers from in-memory cache (`<= 30s`) for 0ms Peer ID routing.
pub fn cached_private_node_peers(
    ws_url: &str,
    access_token: Option<&str>,
) -> Option<Vec<MeshNodeSummary>> {
    let key = private_peers_cache_key(ws_url, access_token);
    PRIVATE_PEERS_CACHE
        .get_or_init(|| RwLock::new(HashMap::new()))
        .read()
        .ok()
        .and_then(|g| {
            g.get(&key)
                .filter(|(_, ts)| ts.elapsed() < Duration::from_secs(30))
                .map(|(list, _)| list.clone())
        })
}

/// Queries all online peers currently registered on a self-hosted `kuku-relay` node
/// using only the node URL & shared Access Key (zero login required).
pub async fn list_private_node_peers(
    ws_url: &str,
    access_token: Option<&str>,
) -> Result<Vec<MeshNodeSummary>, String> {
    let clean_key = kuku_proto::validate_self_hosted_access_key(access_token)?;
    let http_base = ws_to_http_base(ws_url);
    let client = build_cloud_http_client(Duration::from_secs(5));
    let url = format!(
        "{http_base}/v1/self-hosted/peers?token={}",
        percent_encode(&clean_key)
    );
    let req = client
        .get(url)
        .timeout(Duration::from_secs(5))
        .header("x-kuku-relay-key", &clean_key);
    let resp = req
        .send()
        .await
        .map_err(|e| format!("private node peer list failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("自建私有节点密钥错误（Access Key 不匹配）".into());
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(CloudClient::extract_err_message(status, &text));
    }
    let parsed = resp
        .json::<SelfHostedPeersResponse>()
        .await
        .map_err(|e| format!("invalid self-hosted peers payload: {e}"))?;
    record_self_hosted_observed_ip(&parsed.observed_ip);
    let scope_id = private_node_scope_id(Some(&clean_key));
    let peers: Vec<MeshNodeSummary> = parsed
        .peers
        .into_iter()
        .map(|p| self_hosted_peer_to_mesh_summary(ws_url, &scope_id, p))
        .collect();
    if let Ok(mut guard) = PRIVATE_PEERS_CACHE
        .get_or_init(|| RwLock::new(HashMap::new()))
        .write()
    {
        guard.insert(
            private_peers_cache_key(ws_url, access_token),
            (peers.clone(), Instant::now()),
        );
    }
    Ok(peers)
}

fn append_global_ipv6_wan_and_udp_candidates(
    lan_addrs: &[String],
    allow_udp: bool,
    wan_addrs: &mut Vec<String>,
) {
    for a in lan_addrs {
        if a.starts_with('[') {
            if !wan_addrs.contains(a) {
                wan_addrs.push(a.clone());
            }
            if allow_udp
                && let Ok(sa) = a.parse::<std::net::SocketAddr>()
                && sa.port() >= 1024
                && let std::net::IpAddr::V6(v6) = sa.ip()
                && crate::discovery::is_global_unicast_ipv6(v6)
            {
                let udp_v6 = format!("udp://{sa}");
                if !wan_addrs.contains(&udp_v6) {
                    wan_addrs.push(udp_v6);
                }
            }
        }
    }
}

fn append_local_and_global_ipv6_punch_ready_addrs(
    local_lan_ips: &[String],
    allow_udp_punch: bool,
    allow_ipv6: bool,
    fresh_host_addrs: &mut Vec<String>,
) {
    for lan_a in local_lan_ips {
        if !fresh_host_addrs.contains(lan_a) {
            fresh_host_addrs.push(lan_a.clone());
        }
        if allow_udp_punch
            && let Ok(sa) = lan_a.parse::<std::net::SocketAddr>()
            && sa.port() >= 1024
        {
            let synth_udp = match sa.ip() {
                std::net::IpAddr::V4(v4) => {
                    v4.is_private() && !crate::discovery::is_cgnat_or_sdwan_ipv4(v4)
                }
                std::net::IpAddr::V6(v6) => {
                    allow_ipv6 && crate::discovery::is_global_unicast_ipv6(v6)
                }
            };
            if synth_udp {
                let udp_cand = format!("udp://{sa}");
                if !fresh_host_addrs.contains(&udp_cand) {
                    fresh_host_addrs.push(udp_cand);
                }
            }
        }
    }
}

async fn collect_self_hosted_host_addrs(ws_url: &str, krp_port: u16) -> (Vec<String>, Vec<String>) {
    if krp_port == 0 {
        return (Vec::new(), Vec::new());
    }
    let lan_addrs = crate::discovery::detect_local_lan_ips(krp_port);
    let mut wan_addrs: Vec<String> = Vec::new();
    let prof = crate::net_profile::active_network_profile();
    append_global_ipv6_wan_and_udp_candidates(
        &lan_addrs,
        prof.enable_udp_hole_punch && prof.enable_ipv6_direct,
        &mut wan_addrs,
    );
    for mapped in crate::portmap::active_portmap_wan_addrs() {
        if !wan_addrs.contains(&mapped) {
            wan_addrs.push(mapped);
        }
    }
    let extra_stun = crate::preflight::ws_url_to_stun_host_port(ws_url);
    for u in crate::udp_fast::active_host_discover_wan_udp_addrs_with_extra(
        false,
        extra_stun.as_deref(),
        Duration::from_millis(120),
    )
    .await
    {
        if !wan_addrs.contains(&u) {
            wan_addrs.push(u);
        }
    }
    if let Some(stun_mapped) =
        crate::preflight::discover_stun_mapped_addr(0, Duration::from_millis(120)).await
    {
        let cand = std::net::SocketAddr::new(stun_mapped.ip(), krp_port).to_string();
        if !wan_addrs.contains(&cand) {
            wan_addrs.push(cand);
        }
    }
    if let Some(obs_v4) = cached_self_hosted_observed_public_ipv4() {
        let cand = std::net::SocketAddr::new(std::net::IpAddr::V4(obs_v4), krp_port).to_string();
        if !wan_addrs.contains(&cand) {
            wan_addrs.push(cand);
        }
    }
    (lan_addrs, wan_addrs)
}

fn spawn_tcp_simul_open_towards(
    safe_peer_addrs: Vec<String>,
    host_krp_port: u16,
    enable_ipv6_direct: bool,
) {
    for addr_str in safe_peer_addrs {
        if addr_str.starts_with("udp://") {
            continue;
        }
        let Ok(sock_addr) = addr_str.parse::<std::net::SocketAddr>() else {
            continue;
        };
        if sock_addr.is_ipv6() && !enable_ipv6_direct {
            continue;
        }
        tokio::spawn(async move {
            let make_sock = || {
                if sock_addr.is_ipv4() {
                    tokio::net::TcpSocket::new_v4()
                } else {
                    tokio::net::TcpSocket::new_v6()
                }
            };
            if let Ok(s) = make_sock() {
                let _ = s.set_reuseaddr(true);
                #[cfg(unix)]
                let _ = s.set_reuseport(true);
                let bound_ok = if host_krp_port > 0 {
                    let bind_local: std::net::SocketAddr = if sock_addr.is_ipv4() {
                        ([0, 0, 0, 0], host_krp_port).into()
                    } else {
                        ([0u16; 8], host_krp_port).into()
                    };
                    s.bind(bind_local).is_ok()
                } else {
                    false
                };
                if bound_ok {
                    let _ =
                        tokio::time::timeout(Duration::from_millis(1150), s.connect(sock_addr))
                            .await;
                } else if let Ok(fallback) = make_sock() {
                    let _ = fallback.set_reuseaddr(true);
                    let _ = tokio::time::timeout(
                        Duration::from_millis(1150),
                        fallback.connect(sock_addr),
                    )
                    .await;
                }
            }
        });
    }
}

/// Keeps a host persistently standby on a customer self-hosted `kuku-relay` node, maintains a
/// real-time zero-login P2P hole-punch signaling WebSocket (`/v1/self-hosted/signal`), and falls
/// back automatically to `/v1/self-hosted/announce` for older `kuku-relay` deployments.
pub fn spawn_private_node_standby_worker(
    cfg: StandbySelfHostedConfig,
    meta: PrivateNodeAnnounceMeta,
    backend: Arc<dyn RemoteHostBackend>,
) -> watch::Sender<bool> {
    let (shut_tx, mut shut_rx) = watch::channel(false);
    let Ok(clean_ws) = kuku_proto::normalize_private_node_ws_url(&cfg.ws_url) else {
        tracing::warn!(ws_url = %cfg.ws_url, "invalid self-hosted relay URL; refusing standby start");
        return shut_tx;
    };
    register_trusted_self_hosted_ws_urls(std::iter::once(clean_ws.as_str()));
    let http_base = ws_to_http_base(&clean_ws);
    let (host_id, _, _) = backend.host_identity();
    let peer_code = derive_peer_code(&host_id);
    let clean_room = if cfg.room_id.trim().is_empty() {
        peer_code.clone()
    } else {
        normalize_self_hosted_room_or_code(&cfg.room_id)
    };
    let Ok(ws_token) = kuku_proto::validate_self_hosted_access_key(cfg.access_token.as_deref()) else {
        tracing::warn!("refusing to start self-hosted standby worker without a valid Access Key");
        return shut_tx;
    };
    let clean_key = Some(ws_token.clone());

    // 1. Standby WebSocket relay listener on `{clean_room}` with warm standby replenishment:
    //    the instant a standby socket pairs with an incoming controller, immediately spawn the next
    //    pre-authenticated standby socket so rapid/multi-window connects never wait on cold pairing.
    let backend_ws = Arc::clone(&backend);
    let mut shut_rx_ws = shut_rx.clone();
    let ws_token_encoded = percent_encode(&ws_token);
    let clean_ws_for_relay = clean_ws.clone();
    let clean_room_for_relay = clean_room.clone();
    let slots = Arc::new(tokio::sync::Semaphore::new(24));
    crate::spawn_detached("kuku-self-hosted-standby", async move {
        let host_url = format!(
            "{clean_ws_for_relay}/v1/relay/{clean_room_for_relay}?role=host&token={ws_token_encoded}"
        );
        loop {
            if *shut_rx_ws.borrow() {
                break;
            }
            let permit = tokio::select! {
                _ = shut_rx_ws.changed() => {
                    break;
                }
                res = Arc::clone(&slots).acquire_owned() => match res {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };
            let (paired_tx, paired_rx) = tokio::sync::oneshot::channel::<()>();
            let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
            let u = host_url.clone();
            let b = Arc::clone(&backend_ws);
            crate::spawn_detached("kuku-self-hosted-slot", async move {
                let _permit = permit;
                let res =
                    connect_host_to_relay_ws_with_paired_notify(&u, b, None, Some(paired_tx)).await;
                let _ = done_tx.send(res);
            });
            let mut retry_delay_ms = 0u64;
            tokio::select! {
                _ = shut_rx_ws.changed() => {
                    if *shut_rx_ws.borrow() {
                        break;
                    }
                }
                _ = paired_rx => {
                    // Paired and active: loop immediately without delay to keep a warm standby socket ready.
                }
                res = &mut done_rx => {
                    retry_delay_ms = if matches!(res, Ok(Ok(()))) { 50 } else { 180 };
                }
            }
            if *shut_rx_ws.borrow() {
                break;
            }
            if retry_delay_ms > 0 {
                tokio::select! {
                    _ = shut_rx_ws.changed() => break,
                    _ = tokio::time::sleep(Duration::from_millis(retry_delay_ms)) => {}
                }
            }
        }
    });

    // 2. Real-time zero-login P2P signaling WebSocket (`/v1/self-hosted/signal`) for instant
    //    `PunchHoleOffer` -> `HostUdpMux` outbound NAT hole-punch -> `PunchHoleReady`.
    let signal_online = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let signal_online_ws = Arc::clone(&signal_online);
        let backend_sig = Arc::clone(&backend);
        let meta_sig = meta.clone();
        let clean_ws_sig = clean_ws.clone();
        let clean_room_sig = clean_room.clone();
        let tok_enc_sig = percent_encode(&ws_token);
        let mut shut_rx_sig = shut_rx.clone();
        crate::spawn_detached("kuku-self-hosted-signal", async move {
            let mut net_wake_rx = global_network_wake_sender().subscribe();
            let sig_full_url = format!("{clean_ws_sig}/v1/self-hosted/signal?token={tok_enc_sig}");
            let extra_stun = crate::preflight::ws_url_to_stun_host_port(&clean_ws_sig);
            let relay_is_private_or_local = is_ws_endpoint_private_or_local(&clean_ws_sig);
            let relay_is_loopback = is_ws_endpoint_loopback(&clean_ws_sig);
            let mut backoff_ms = 800u64;

            loop {
                if *shut_rx_sig.borrow() {
                    break;
                }
                let _ = net_wake_rx.borrow_and_update();
                match client_ws_connect(&sig_full_url, "/v1/self-hosted/signal").await {
                    Err(err) => {
                        signal_online_ws.store(false, std::sync::atomic::Ordering::SeqCst);
                        let err_s = err.to_string();
                        if err_s.contains("404") || err_s.contains("405") {
                            // Older `kuku-relay` without `/v1/self-hosted/signal`: rely on HTTP `/announce`.
                            backoff_ms = 45_000;
                        } else if err_s.contains("401") || err_s.contains("403") {
                            backoff_ms = 15_000;
                        } else {
                            backoff_ms = (backoff_ms * 2).clamp(800, 10_000);
                        }
                    }
                    Ok((stream, mut rx_buf)) => {
                        backoff_ms = 800;
                        let (mut reader, mut writer) = tokio::io::split(stream);
                        let (device_id, display_name, os_platform) = backend_sig.host_identity();
                        let pubkey_hex = backend_sig
                            .host_identity_keypair()
                            .map(|kp| kp.pubkey_hex());
                        let (mut cur_lan, mut cur_wan) =
                            collect_self_hosted_host_addrs(&clean_ws_sig, meta_sig.krp_port).await;
                        let mut active_nic_fp =
                            crate::discovery::compute_local_nic_fingerprint(&cur_lan);
                        let reg_env = SelfHostedSignalEnvelope::RegisterHost {
                            registration: SelfHostedPeerAnnounce {
                                peer_code: derive_peer_code(&device_id),
                                device_id: device_id.clone(),
                                room_id: clean_room_sig.clone(),
                                public_key_hex: pubkey_hex,
                                display_name,
                                os_platform,
                                node_kind: meta_sig.node_kind,
                                apk_flavor: meta_sig.apk_flavor,
                                krp_port: meta_sig.krp_port,
                                lan_addrs: cur_lan.clone(),
                                wan_addrs: cur_wan.clone(),
                                requires_pin: backend_sig.requires_pin(),
                                targets: backend_sig.list_targets(),
                            },
                        };
                        if let Ok(json) = serde_json::to_string(&reg_env)
                            && write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                                .await
                                .is_ok()
                        {
                            let mut rx_frag: Option<(u8, Vec<u8>)> = None;
                            let mut chunk = [0u8; 4096];
                            let mut hb_iv = tokio::time::interval(Duration::from_secs(12));
                            hb_iv.tick().await;
                            let mut hb_ticks: u32 = 0;
                            let mut punch_offer_window: std::collections::VecDeque<Instant> =
                                std::collections::VecDeque::with_capacity(8);

                            'ws_loop: loop {
                                while let Ok(Some(ws_frame)) =
                                    crate::ws::try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag)
                                {
                                    match ws_frame {
                                        WsFrame::Close => break 'ws_loop,
                                        WsFrame::Ping(p) => {
                                            let _ =
                                                write_ws_frame(&mut writer, 0xA, &p, true).await;
                                        }
                                        WsFrame::Text(txt) => {
                                            let Ok(env) = serde_json::from_str::<
                                                SelfHostedSignalEnvelope,
                                            >(&txt) else {
                                                continue;
                                            };
                                            match env {
                                                SelfHostedSignalEnvelope::Registered {
                                                    observed_ip,
                                                    ..
                                                }
                                                | SelfHostedSignalEnvelope::HeartbeatAck {
                                                    observed_ip,
                                                    ..
                                                } => {
                                                    signal_online_ws.store(
                                                        true,
                                                        std::sync::atomic::Ordering::SeqCst,
                                                    );
                                                    record_self_hosted_observed_ip(&observed_ip);
                                                }
                                                SelfHostedSignalEnvelope::PunchHoleOffer {
                                                    session_id,
                                                    peer_addrs,
                                                    ..
                                                } => {
                                                    let now_inst = Instant::now();
                                                    while punch_offer_window.front().is_some_and(
                                                        |t| {
                                                            now_inst.duration_since(*t)
                                                                > Duration::from_secs(10)
                                                        },
                                                    ) {
                                                        punch_offer_window.pop_front();
                                                    }
                                                    if punch_offer_window.len() >= 6 {
                                                        continue;
                                                    }
                                                    punch_offer_window.push_back(now_inst);
                                                    let safe_peer_addrs =
                                                        sanitize_punch_hole_candidates(
                                                            &peer_addrs,
                                                            relay_is_private_or_local,
                                                        );
                                                    let offer_prof = crate::net_profile::active_network_profile();
                                                    let allow_udp_punch = offer_prof
                                                        .enable_udp_hole_punch
                                                        && crate::preflight::execute_udp_preflight()
                                                            .allows_punch_with_intranet(
                                                                relay_is_private_or_local,
                                                            );
                                                    if allow_udp_punch
                                                        && !safe_peer_addrs.is_empty()
                                                    {
                                                        crate::udp_fast::active_host_punch_towards_with_options(
                                                            &safe_peer_addrs,
                                                            relay_is_loopback,
                                                        );
                                                    }
                                                    if offer_prof.enable_tcp_simul_open {
                                                        spawn_tcp_simul_open_towards(
                                                            safe_peer_addrs,
                                                            meta_sig.krp_port,
                                                            offer_prof.enable_ipv6_direct,
                                                        );
                                                    }
                                                    let mut fresh_host_addrs = Vec::new();
                                                    if meta_sig.krp_port > 0 {
                                                        let detected = crate::discovery::detect_local_lan_ips(meta_sig.krp_port);
                                                        append_local_and_global_ipv6_punch_ready_addrs(
                                                            &detected,
                                                            allow_udp_punch,
                                                            offer_prof.enable_ipv6_direct,
                                                            &mut fresh_host_addrs,
                                                        );
                                                    }
                                                    for mapped in crate::portmap::active_portmap_wan_addrs() {
                                                        if !fresh_host_addrs.contains(&mapped) {
                                                            fresh_host_addrs.push(mapped);
                                                        }
                                                    }
                                                    if allow_udp_punch {
                                                        for u in crate::udp_fast::active_host_discover_wan_udp_addrs_with_extra(
                                                            true,
                                                            extra_stun.as_deref(),
                                                            Duration::from_millis(75),
                                                        )
                                                        .await
                                                        {
                                                            if !fresh_host_addrs.contains(&u) {
                                                                fresh_host_addrs.push(u);
                                                            }
                                                        }
                                                    }
                                                    for w in &cur_wan {
                                                        if fresh_host_addrs.len() < 20
                                                            && !fresh_host_addrs.contains(w)
                                                        {
                                                            fresh_host_addrs.push(w.clone());
                                                        }
                                                    }
                                                    let ready =
                                                        SelfHostedSignalEnvelope::PunchHoleReady {
                                                            session_id,
                                                            host_addrs: fresh_host_addrs,
                                                        };
                                                    if let Ok(rjson) =
                                                        serde_json::to_string(&ready)
                                                        && write_ws_frame(
                                                            &mut writer,
                                                            0x1,
                                                            rjson.as_bytes(),
                                                            true,
                                                        )
                                                        .await
                                                        .is_err()
                                                    {
                                                        break 'ws_loop;
                                                    }
                                                }
                                                _ => {}
                                            }
                                        }
                                        _ => {}
                                    }
                                }

                                tokio::select! {
                                    biased;
                                    _ = shut_rx_sig.changed() => {
                                        if *shut_rx_sig.borrow() {
                                            let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                            signal_online_ws.store(false, std::sync::atomic::Ordering::SeqCst);
                                            return;
                                        }
                                    }
                                    _ = net_wake_rx.changed() => {
                                        let _ = net_wake_rx.borrow_and_update();
                                        let _ = tokio::time::timeout(
                                            Duration::from_millis(80),
                                            write_ws_frame(&mut writer, 0x8, &[], true),
                                        )
                                        .await;
                                        backoff_ms = 80;
                                        break 'ws_loop;
                                    }
                                    read_res = reader.read(&mut chunk) => {
                                        match read_res {
                                            Ok(0) | Err(_) => break 'ws_loop,
                                            Ok(n) => rx_buf.extend_from_slice(&chunk[..n]),
                                        }
                                    }
                                    _ = hb_iv.tick() => {
                                        hb_ticks = hb_ticks.wrapping_add(1);
                                        let latest_lan = if meta_sig.krp_port > 0 {
                                            crate::discovery::detect_local_lan_ips(meta_sig.krp_port)
                                        } else {
                                            Vec::new()
                                        };
                                        let new_fp = crate::discovery::compute_local_nic_fingerprint(&latest_lan);
                                        if new_fp != active_nic_fp || hb_ticks.is_multiple_of(3) {
                                            active_nic_fp = new_fp;
                                            let (fl, fw) = collect_self_hosted_host_addrs(&clean_ws_sig, meta_sig.krp_port).await;
                                            cur_lan = fl;
                                            cur_wan = fw;
                                        } else {
                                            cur_lan = latest_lan;
                                        }
                                        let hb = SelfHostedSignalEnvelope::Heartbeat {
                                            device_id: device_id.clone(),
                                            lan_addrs: cur_lan.clone(),
                                            wan_addrs: cur_wan.clone(),
                                            targets: Some(backend_sig.list_targets()),
                                        };
                                        let Ok(hjson) = serde_json::to_string(&hb) else {
                                            continue;
                                        };
                                        if write_ws_frame(&mut writer, 0x1, hjson.as_bytes(), true).await.is_err() {
                                            break 'ws_loop;
                                        }
                                    }
                                }
                            }
                        }
                        signal_online_ws.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                }

                tokio::select! {
                    _ = shut_rx_sig.changed() => {
                        if *shut_rx_sig.borrow() {
                            break;
                        }
                    }
                    _ = net_wake_rx.changed() => {}
                    _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                }
            }
        });
    }

    // 3. Fallback zero-account HTTP presence announce to `/v1/self-hosted/announce` (active only
    //    while `/v1/self-hosted/signal` WS is connecting or against older `kuku-relay` servers).
    crate::spawn_detached("kuku-self-hosted-announce", async move {
        let client = build_cloud_http_client(Duration::from_secs(6));
        let mut iv = tokio::time::interval(Duration::from_secs(12));
        loop {
            tokio::select! {
                _ = shut_rx.changed() => {
                    if *shut_rx.borrow() {
                        break;
                    }
                }
                _ = iv.tick() => {
                    if signal_online.load(std::sync::atomic::Ordering::SeqCst) {
                        continue;
                    }
                    let (device_id, display_name, os_platform) = backend.host_identity();
                    let (lan_addrs, wan_addrs) =
                        collect_self_hosted_host_addrs(&clean_ws, meta.krp_port).await;
                    let pubkey_hex = backend
                        .host_identity_keypair()
                        .map(|kp| kp.pubkey_hex());
                    let body = SelfHostedPeerAnnounce {
                        peer_code: derive_peer_code(&device_id),
                        device_id,
                        room_id: clean_room.clone(),
                        public_key_hex: pubkey_hex,
                        display_name,
                        os_platform,
                        node_kind: meta.node_kind,
                        apk_flavor: meta.apk_flavor,
                        krp_port: meta.krp_port,
                        lan_addrs,
                        wan_addrs,
                        requires_pin: backend.requires_pin(),
                        targets: backend.list_targets(),
                    };
                    let announce_url = match clean_key {
                        Some(ref k) => format!("{http_base}/v1/self-hosted/announce?token={}", percent_encode(k)),
                        None => format!("{http_base}/v1/self-hosted/announce"),
                    };
                    let mut req = client.post(announce_url).timeout(Duration::from_secs(6)).json(&body);
                    if let Some(ref k) = clean_key {
                        req = req.header("x-kuku-relay-key", k);
                    }
                    if let Ok(resp) = req.send().await
                        && let Ok(val) = resp.json::<serde_json::Value>().await
                        && let Some(obs) = val.get("observed_ip").and_then(|v| v.as_str())
                    {
                        record_self_hosted_observed_ip(obs);
                    }
                }
            }
        }
    });

    shut_tx
}

/// Keeps a host persistently standby on a customer self-hosted `kuku-relay-node` room
/// without requiring any `KuKu Cloud` account, signaling, or telemetry.
pub fn spawn_standby_self_hosted_relay(
    cfg: StandbySelfHostedConfig,
    backend: Arc<dyn RemoteHostBackend>,
) -> watch::Sender<bool> {
    spawn_private_node_standby_worker(cfg, PrivateNodeAnnounceMeta::default(), backend)
}

async fn connect_self_hosted_room_raw(
    clean_ws: &str,
    clean_room: &str,
    clean_key: &str,
    client_name: &str,
    client_platform: &str,
    security_pin: Option<String>,
) -> Result<Arc<crate::client::KrpRemoteClient>, String> {
    let encoded_token = percent_encode(clean_key);
    let ctrl_url = format!("{clean_ws}/v1/relay/{clean_room}?role=controller&token={encoded_token}");
    let scope_uid = private_node_scope_id(Some(clean_key));
    crate::client::KrpRemoteClient::connect_via_relay_with_account(
        &ctrl_url,
        TransportPathKind::SelfHostedRelay,
        client_name,
        client_platform,
        security_pin,
        None,
        Some(scope_uid),
    )
    .await
}

async fn request_self_hosted_punch_hole(
    sh: &SelfHostedRelayNode,
    self_device_id: &str,
    target: &str,
    controller_addrs: Vec<String>,
    enforce_long_cooldown: bool,
) -> Result<SelfHostedPunchResponse, String> {
    let clean_target = target.trim();
    if clean_target.is_empty() {
        return Err("target cannot be empty".into());
    }
    let clean_key = kuku_proto::validate_self_hosted_access_key(sh.access_token.as_deref())?;
    let clean_ws = kuku_proto::normalize_private_node_ws_url(&sh.ws_url)?;
    let cooldown_key = format!("sh:{clean_ws}|{clean_target}");
    let mut nic_addrs = crate::discovery::detect_local_lan_ips(0);
    if let Some(stun_v4) = crate::preflight::cached_stun_public_ipv4() {
        nic_addrs.push(stun_v4.to_string());
    }
    let nic_fp = crate::discovery::compute_local_nic_fingerprint(&nic_addrs);
    if enforce_long_cooldown
        && !controller_addrs.is_empty()
        && let PunchHoleCooldownDecision::Throttle { cached_addrs } =
            try_acquire_punch_hole_slot(&cooldown_key, nic_fp, Instant::now())
    {
        return Ok(SelfHostedPunchResponse {
            ok: true,
            punched: !cached_addrs.is_empty(),
            observed_ip: String::new(),
            peer: None,
            host_addrs: cached_addrs,
        });
    }

    let http_base = ws_to_http_base(&clean_ws);
    let url = format!(
        "{http_base}/v1/self-hosted/punch?token={}",
        percent_encode(&clean_key)
    );
    let req_body = SelfHostedPunchRequest {
        target: clean_target.to_owned(),
        controller_device_id: self_device_id.trim().to_owned(),
        session_id: Some("p2p".to_owned()),
        controller_addrs: controller_addrs.clone(),
    };
    let timeout_dur = if controller_addrs.is_empty() {
        Duration::from_millis(550)
    } else {
        Duration::from_millis(820)
    };
    let resp = build_cloud_http_client(timeout_dur)
        .post(url)
        .timeout(timeout_dur)
        .header("x-kuku-relay-key", &clean_key)
        .json(&req_body)
        .send()
        .await
        .map_err(|e| format!("self-hosted punch failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("自建私有节点密钥错误（Access Key 不匹配）".into());
    }
    if !resp.status().is_success() {
        return Err(format!("self-hosted punch HTTP {}", resp.status()));
    }
    let parsed = resp
        .json::<SelfHostedPunchResponse>()
        .await
        .map_err(|e| format!("invalid self-hosted punch response: {e}"))?;
    record_self_hosted_observed_ip(&parsed.observed_ip);
    if enforce_long_cooldown && !parsed.host_addrs.is_empty() {
        record_punch_hole_response(&cooldown_key, nic_fp, &parsed.host_addrs);
    }
    Ok(parsed)
}

async fn resolve_self_hosted_peer_fast(
    sh: &SelfHostedRelayNode,
    clean_ws: &str,
    clean_key: &str,
    raw_target: &str,
) -> Result<Option<MeshNodeSummary>, String> {
    let norm_code = kuku_proto::normalize_peer_code(raw_target);
    let match_node = |n: &MeshNodeSummary| -> bool {
        n.online
            && (n.device_id == raw_target
                || (!norm_code.is_empty()
                    && (kuku_proto::normalize_peer_code(&n.device_id) == norm_code
                        || derive_peer_code(&n.device_id) == norm_code))
                || lookup_self_hosted_peer_room(clean_ws, &n.device_id).is_some_and(|r| {
                    r.eq_ignore_ascii_case(raw_target)
                        || (!norm_code.is_empty() && kuku_proto::normalize_peer_code(&r) == norm_code)
                }))
    };

    if let Some(cached) = cached_private_node_peers(clean_ws, Some(clean_key))
        && let Some(found) = cached.into_iter().find(match_node)
    {
        return Ok(Some(found));
    }

    // 1-RTT single-peer lookup via `POST /v1/self-hosted/punch` (`controller_addrs = []` -> 0ms server wait)
    match request_self_hosted_punch_hole(sh, "", raw_target, Vec::new(), false).await {
        Ok(resp) => {
            if let Some(p) = resp.peer {
                let scope_id = private_node_scope_id(Some(clean_key));
                let summary = self_hosted_peer_to_mesh_summary(clean_ws, &scope_id, p);
                return Ok(summary.online.then_some(summary));
            }
            Ok(None)
        }
        Err(err) if err.contains("密钥错误") => Err(err),
        Err(_) => {
            // Backward-compatible fallback for older `kuku-relay` v2.0 nodes without `/v1/self-hosted/punch`
            match tokio::time::timeout(
                Duration::from_millis(750),
                list_private_node_peers(clean_ws, Some(clean_key)),
            )
            .await
            {
                Ok(Ok(list)) => Ok(list.into_iter().find(match_node)),
                Ok(Err(err)) if err.contains("密钥错误") => Err(err),
                _ => Ok(None),
            }
        }
    }
}

/// Zero-login Smart Connect for self-hosted `kuku-relay` nodes:
/// - Resolves the target peer's LAN / IPv6 / UPnP / STUN WAN candidates & pinned Ed25519 host key,
/// - Executes the full Direct-P2P + Built-in STUN + `/v1/self-hosted/punch` NAT Hole-Punching +
///   `SelfHostedRelay` tie-break race (`TransportPathKind::DirectP2p` whenever P2P succeeds!),
/// - Seamlessly falls back to `TransportPathKind::SelfHostedRelay` for Symmetric CGNAT or ad-hoc rooms.
#[allow(clippy::too_many_arguments)]
pub async fn smart_connect_self_hosted_peer(
    ws_url: &str,
    target_code_or_room: &str,
    access_token: Option<&str>,
    server_pubkey_hex: Option<&str>,
    self_device_id: &str,
    client_name: &str,
    client_platform: &str,
    security_pin: Option<String>,
) -> Result<(Arc<crate::client::KrpRemoteClient>, TransportPathKind), String> {
    let ws_owned = ws_url.to_owned();
    let target_owned = target_code_or_room.to_owned();
    let tok_owned = access_token.map(str::to_owned);
    let pk_owned = server_pubkey_hex
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let self_did_owned = self_device_id.to_owned();
    let cname_owned = client_name.to_owned();
    let cplat_owned = client_platform.to_owned();

    Box::pin(async move {
        let clean_ws = kuku_proto::normalize_private_node_ws_url(&ws_owned)?;
        let raw_target = target_owned.trim();
        let clean_room = normalize_self_hosted_room_or_code(raw_target);
        if clean_room.is_empty() {
            return Err("远端设备识别码 / 房间号不能为空".into());
        }
        let clean_key = kuku_proto::validate_self_hosted_access_key(tok_owned.as_deref())?;
        register_trusted_self_hosted_ws_urls(std::iter::once(clean_ws.as_str()));

        let sh_node = SelfHostedRelayNode {
            id: "self-hosted".to_owned(),
            name: "Self-Hosted Node".to_owned(),
            ws_url: clean_ws.clone(),
            access_token: Some(clean_key.clone()),
            server_pubkey_hex: pk_owned,
        };
        verify_self_hosted_pubkey_if_pinned(&sh_node).await?;

        if let Some(peer) =
            resolve_self_hosted_peer_fast(&sh_node, &clean_ws, &clean_key, raw_target).await?
        {
            let scope_uid = private_node_scope_id(Some(&clean_key));
            return smart_connect_mesh_node(
                None,
                None,
                Some(&scope_uid),
                &self_did_owned,
                &cname_owned,
                &cplat_owned,
                &peer,
                security_pin,
                Some(&sh_node),
                None,
            )
            .await;
        }

        let cli = connect_self_hosted_room_raw(
            &clean_ws,
            &clean_room,
            &clean_key,
            &cname_owned,
            &cplat_owned,
            security_pin,
        )
        .await?;
        Ok((cli, TransportPathKind::SelfHostedRelay))
    })
    .await
}

/// Pairs a controller with a host on a customer's self-hosted `kuku-relay` node (zero `KuKu Cloud`
/// account required), automatically punching Direct P2P (`LAN` / `IPv6` / `WAN UDP`) first and
/// falling back seamlessly to `SelfHostedRelay`.
pub async fn connect_self_hosted_room(
    ws_url: &str,
    room_id: &str,
    access_token: Option<&str>,
    client_name: &str,
    client_platform: &str,
    security_pin: Option<String>,
) -> Result<Arc<crate::client::KrpRemoteClient>, String> {
    let (cli, _kind) = smart_connect_self_hosted_peer(
        ws_url,
        room_id,
        access_token,
        None,
        "",
        client_name,
        client_platform,
        security_pin,
    )
    .await?;
    Ok(cli)
}

/// Explicitly connects strictly over the customer's self-hosted `kuku-relay` WebSocket relay tunnel
/// without attempting Direct P2P (used when the user manually requests switching from P2P to their
/// private self-hosted relay).
pub async fn connect_self_hosted_room_relay_only(
    ws_url: &str,
    room_id: &str,
    access_token: Option<&str>,
    client_name: &str,
    client_platform: &str,
    security_pin: Option<String>,
) -> Result<Arc<crate::client::KrpRemoteClient>, String> {
    let ws_owned = ws_url.to_owned();
    let room_owned = room_id.to_owned();
    let tok_owned = access_token.map(str::to_owned);
    let cname_owned = client_name.to_owned();
    let cplat_owned = client_platform.to_owned();

    Box::pin(async move {
        let clean_ws = kuku_proto::normalize_private_node_ws_url(&ws_owned)?;
        let clean_room = normalize_self_hosted_room_or_code(&room_owned);
        if clean_room.is_empty() {
            return Err("远端设备识别码 / 房间号不能为空".into());
        }
        let clean_key = kuku_proto::validate_self_hosted_access_key(tok_owned.as_deref())?;
        connect_self_hosted_room_raw(
            &clean_ws,
            &clean_room,
            &clean_key,
            &cname_owned,
            &cplat_owned,
            security_pin,
        )
        .await
    })
    .await
}

/// Blocks SSRF against loopback, cloud-metadata (`169.254.0.0/16`), CGNAT (`100.64.0.0/10`),
/// benchmark (`198.18.0.0/15`), `0.0.0.0/8`, IPv4-mapped IPv6 (`::ffff:0:0/96`), broadcast/multicast,
/// and internal RFC1918 / IPv6-ULA LAN addresses unless explicitly whitelisted on local disk.
fn is_ssrf_internal_ws_target(ws_url: &str, allow_trusted_local_self_hosted: bool) -> bool {
    let trimmed = ws_url.trim();
    let without_scheme = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("ws://"))
        .unwrap_or(trimmed);
    let authority = without_scheme.split(['/', '?']).next().unwrap_or("");
    let host = if let Some(after_bracket) = authority.strip_prefix('[') {
        after_bracket.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
    .trim()
    .trim_end_matches('.')
    .to_ascii_lowercase();

    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "0.0.0.0"
    {
        return true;
    }
    let check_v4 = |v4: std::net::Ipv4Addr| -> bool {
        let oct = v4.octets();
        if v4.is_loopback()
            || v4.is_unspecified()
            || oct[0] == 0
            || v4.is_link_local()
            || v4.is_multicast()
            || v4.is_broadcast()
            || v4.is_documentation()
            || (oct[0] == 198 && (oct[1] & 0xfe) == 18)
        {
            return true;
        }
        let is_cgnat = oct[0] == 100 && (oct[1] & 0xc0) == 64;
        (v4.is_private() || is_cgnat)
            && !(allow_trusted_local_self_hosted
                && is_trusted_local_self_hosted_authority(ws_url))
    };
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                if check_v4(v4) {
                    return true;
                }
            }
            std::net::IpAddr::V6(v6) => {
                if v6.is_loopback() || v6.is_unspecified() {
                    return true;
                }
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return check_v4(v4);
                }
                let segs = v6.segments();
                if segs[..6] == [0, 0, 0, 0, 0, 0] {
                    return true;
                }
                if (segs[0] & 0xffc0) == 0xfe80 || v6.is_unicast_link_local() || v6.is_multicast()
                {
                    return true;
                }
                if v6.is_unique_local()
                    && !(allow_trusted_local_self_hosted
                        && is_trusted_local_self_hosted_authority(ws_url))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates a `SignalEnvelope::RelayOpen` dial target before the host opens an outbound WebSocket:
/// 1. Requires `ws://` or `wss://` scheme and `/v1/relay/` path prefix (blocks arbitrary HTTP/WS SSRF paths).
/// 2. Blocks all loopback, cloud-metadata, link-local, and (unless locally configured in `self_hosted_relays.json`
///    / `standby_self_hosted.json`) private RFC1918 / IPv6-ULA LAN targets when `!cloud_is_local`.
/// 3. For Official Relays (`!is_self_hosted`), if `relay_cert` is attached or `CACHED_OFFICIAL_RELAY_CERTS`
///    has verified node certs, enforces URL prefix / authority match.
fn is_relay_open_target_allowed(
    active_base_url: &str,
    relay_ws_url: &str,
    is_self_hosted: bool,
    relay_cert: Option<&OfficialRelayNodeCert>,
    cloud_is_local: bool,
) -> bool {
    let clean = relay_ws_url.trim();
    if !(clean.starts_with("wss://") || clean.starts_with("ws://")) {
        return false;
    }
    let path = extract_ws_path(clean);
    if !path.starts_with("/v1/relay/") {
        return false;
    }
    if !cloud_is_local && is_ssrf_internal_ws_target(clean, is_self_hosted) {
        return false;
    }
    if is_self_hosted {
        return true;
    }
    let target_auth = extract_ws_authority(clean);
    if target_auth.is_empty() {
        return false;
    }
    if let Some(cert) = relay_cert {
        if extract_ws_authority(&cert.ws_url) != target_auth {
            return false;
        }
        let cached_auth_pk = CACHED_OFFICIAL_RELAY_CERTS
            .get()
            .and_then(|lk| lk.read().ok())
            .and_then(|g| {
                g.as_ref().and_then(|(b, pk, _, _)| {
                    if b == active_base_url.trim().trim_end_matches('/') {
                        pk.clone()
                    } else {
                        None
                    }
                })
            });
        if let Some(pk) = cached_auth_pk
            && cert
                .verify_with_authority_pubkey(&pk, now_epoch_ms())
                .is_err()
        {
            return false;
        }
        return true;
    }
    if !cloud_is_local
        && let Some(cached) = cached_official_relay_certs(active_base_url, Duration::from_secs(600))
        && !cached.is_empty()
    {
        let active_cloud_auth = extract_ws_authority(active_base_url);
        if !active_cloud_auth.is_empty() && active_cloud_auth == target_auth {
            return true;
        }
        return cached
            .iter()
            .any(|c| extract_ws_authority(&c.ws_url) == target_auth);
    }
    true
}

/// Filters `PunchHoleOffer.peer_addrs` to safe unicast endpoints (`port >= 1024`), preserving up
/// to 4 same-subnet local RFC1918 LAN endpoints FIRST (for Windows Firewall stateful LAN UDP/TCP
/// hole-punching) plus up to 8 public WAN IPv4/IPv6 unicast endpoints while dropping broadcast,
/// multicast, loopback, link-local, Fake-IP (`198.18.0.0/15`), privileged ports, and foreign RFC1918 LAN IPs.
fn sanitize_punch_hole_candidates(raw: &[String], cloud_is_local: bool) -> Vec<String> {
    let local_prefixes: HashSet<[u8; 3]> = crate::discovery::detect_local_lan_ips(0)
        .iter()
        .filter_map(|s| match s.parse::<std::net::SocketAddr>().ok()?.ip() {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                Some([o[0], o[1], o[2]])
            }
            std::net::IpAddr::V6(_) => None,
        })
        .collect();
    let mut lan_out = Vec::with_capacity(4);
    let mut wan_v4_out = Vec::with_capacity(4);
    let mut wan_v6_out = Vec::with_capacity(4);
    for cand in raw {
        if lan_out.len() >= 4 && wan_v4_out.len() >= 4 && wan_v6_out.len() >= 4 {
            break;
        }
        let trimmed = cand.trim();
        let (is_udp, body) = match trimmed.strip_prefix("udp://") {
            Some(b) => (true, b),
            None => (false, trimmed),
        };
        let Ok(sa) = body.parse::<std::net::SocketAddr>() else {
            continue;
        };
        if sa.port() < 1024 {
            continue;
        };
        let mut is_local_lan_cand = false;
        let ip_ok = match sa.ip() {
            std::net::IpAddr::V4(v4) => {
                if v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || v4.is_link_local()
                    || v4.is_documentation()
                    || crate::ws::is_fake_tun_ipv4(std::net::IpAddr::V4(v4))
                {
                    false
                } else if v4.is_loopback() {
                    is_local_lan_cand = true;
                    cloud_is_local
                } else if v4.is_private() {
                    is_local_lan_cand = true;
                    let o = v4.octets();
                    cloud_is_local
                        || crate::discovery::find_local_physical_lan_bind_v4(v4).is_some()
                        || local_prefixes.contains(&[o[0], o[1], o[2]])
                } else {
                    true
                }
            }
            std::net::IpAddr::V6(v6) => {
                if v6.is_unspecified() || v6.is_multicast() || v6.is_unicast_link_local() {
                    false
                } else if v6.is_loopback() || v6.is_unique_local() {
                    is_local_lan_cand = true;
                    cloud_is_local
                } else {
                    crate::discovery::is_global_unicast_ipv6(v6)
                }
            }
        };
        if !ip_ok {
            continue;
        }
        let canonical = if is_udp {
            format!("udp://{sa}")
        } else {
            sa.to_string()
        };
        if is_local_lan_cand {
            if lan_out.len() < 4 && !lan_out.contains(&canonical) {
                lan_out.push(canonical);
            }
        } else if sa.is_ipv4() {
            if wan_v4_out.len() < 4 && !wan_v4_out.contains(&canonical) {
                wan_v4_out.push(canonical);
            }
        } else if wan_v6_out.len() < 4 && !wan_v6_out.contains(&canonical) {
            wan_v6_out.push(canonical);
        }
    }
    lan_out.extend(wan_v4_out);
    lan_out.extend(wan_v6_out);
    lan_out
}

/// Converts `http(s)://host:port` to `ws(s)://host:port/v1/signal`.
pub fn http_base_to_ws_signal(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}/v1/signal")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}/v1/signal")
    } else {
        format!("ws://{trimmed}/v1/signal")
    }
}

static SHARED_HTTP_CLIENT: OnceLock<RwLock<reqwest::Client>> = OnceLock::new();
static DIRECT_HTTP_CLIENT: OnceLock<RwLock<reqwest::Client>> = OnceLock::new();
static OTA_DOWNLOAD_CLIENT: OnceLock<RwLock<reqwest::Client>> = OnceLock::new();
static OTA_DIRECT_DOWNLOAD_CLIENT: OnceLock<RwLock<reqwest::Client>> = OnceLock::new();
static PREFER_DIRECT_HTTP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WHOAMI_CACHE: OnceLock<RwLock<Option<(String, String, Instant)>>> = OnceLock::new();
#[allow(clippy::type_complexity)]
static NEAREST_RELAY_CACHE: OnceLock<
    RwLock<Option<(String, OfficialRelayNodeCert, u32, Instant)>>,
> = OnceLock::new();
#[allow(clippy::type_complexity)]
static CACHED_OFFICIAL_RELAY_CERTS: OnceLock<
    RwLock<Option<(String, Option<String>, Vec<OfficialRelayNodeCert>, Instant)>>,
> = OnceLock::new();
static SELF_HOSTED_PUBKEY_CACHE: OnceLock<RwLock<Option<(String, String, Instant)>>> =
    OnceLock::new();

fn is_official_default_cloud_origin(url: &str) -> bool {
    let trimmed = url.trim().trim_end_matches('/').to_ascii_lowercase();
    matches!(
        trimmed.as_str(),
        "https://control-remote.kukuvm.com"
            | "https://cloud.kukuvm.com"
            | "https://api.kukuvm.com"
    )
}

/// Resolves the active primary + fallback `KuKu Cloud` base URLs when connected to the official
/// `control-remote.kukuvm.com` / `cloud.kukuvm.com` / `api.kukuvm.com` origin, seamlessly honoring signed control-plane hot-migrations.
pub fn resolve_effective_cloud_base_url(requested: &str) -> (String, Vec<String>) {
    let clean_req = requested.trim().trim_end_matches('/').to_owned();
    if !is_official_default_cloud_origin(&clean_req) {
        return (clean_req, Vec::new());
    }
    let prof = crate::net_profile::active_network_profile();
    let mut primary = clean_req.clone();
    if let Some(pref) = prof
        .preferred_cloud_base_url
        .as_deref()
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| s.starts_with("https://"))
    {
        primary = pref.to_owned();
    }
    let mut fallbacks: Vec<String> = Vec::new();
    for fb in &prof.fallback_cloud_base_urls {
        let c = fb.trim().trim_end_matches('/');
        if c.starts_with("https://") && c != primary && !fallbacks.iter().any(|x| x == c) {
            fallbacks.push(c.to_owned());
        }
    }
    if clean_req != primary && !fallbacks.iter().any(|x| x == &clean_req) {
        fallbacks.push(clean_req);
    }
    for builtin in [
        "https://control-remote.kukuvm.com",
        "https://cloud.kukuvm.com",
        "https://api.kukuvm.com",
    ] {
        if builtin != primary && !fallbacks.iter().any(|x| x == builtin) {
            fallbacks.push(builtin.to_owned());
        }
    }
    (primary, fallbacks)
}

pub fn cache_official_relay_certs(
    base_url: &str,
    authority_pubkey_hex: Option<&str>,
    certs: Vec<OfficialRelayNodeCert>,
) {
    set_trusted_cloud_authority_pubkey(authority_pubkey_hex);
    if certs.is_empty() {
        return;
    }
    let clean_base = base_url.trim().trim_end_matches('/').to_owned();
    let cache = CACHED_OFFICIAL_RELAY_CERTS.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = cache.write() {
        let pinned_auth = authority_pubkey_hex
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .or_else(|| guard.as_ref().and_then(|(_, prev_a, _, _)| prev_a.clone()));
        *guard = Some((clean_base, pinned_auth, certs, Instant::now()));
    }
}

fn cached_official_relay_certs(base_url: &str, max_age: Duration) -> Option<Vec<OfficialRelayNodeCert>> {
    let clean_base = base_url.trim().trim_end_matches('/');
    let guard = CACHED_OFFICIAL_RELAY_CERTS
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()?;
    let (ref base, _, ref certs, ts) = *guard.as_ref()?;
    if base == clean_base && !certs.is_empty() && ts.elapsed() < max_age {
        Some(certs.clone())
    } else {
        None
    }
}

fn make_http_client_inner(bypass_proxy: bool) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_millis(2600))
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(6))
        .tcp_nodelay(true)
        .user_agent(concat!("KuKuRemote/", env!("CARGO_PKG_VERSION")));
    if bypass_proxy {
        builder = builder.no_proxy();
    }
    if let Ok(tls) = crate::ws::rustls_http_client_config() {
        builder = builder.tls_backend_preconfigured(tls);
    }
    builder.build().unwrap_or_else(|_| {
        let mut fb = reqwest::Client::builder();
        if let Ok(tls) = crate::ws::rustls_http_client_config() {
            fb = fb.tls_backend_preconfigured(tls);
        }
        fb.build().expect("pure-rust rustls HTTP client must build")
    })
}

fn make_fresh_http_client() -> reqwest::Client {
    make_http_client_inner(false)
}

fn make_fresh_direct_http_client() -> reqwest::Client {
    make_http_client_inner(true)
}

fn shared_http_client() -> reqwest::Client {
    let lock = SHARED_HTTP_CLIENT.get_or_init(|| RwLock::new(make_fresh_http_client()));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| make_fresh_http_client())
}

fn direct_http_client() -> reqwest::Client {
    let lock = DIRECT_HTTP_CLIENT.get_or_init(|| RwLock::new(make_fresh_direct_http_client()));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| make_fresh_direct_http_client())
}

fn build_cloud_http_client(_timeout: Duration) -> reqwest::Client {
    if PREFER_DIRECT_HTTP.load(std::sync::atomic::Ordering::Relaxed) {
        direct_http_client()
    } else {
        shared_http_client()
    }
}

fn make_ota_http_client_inner(bypass_proxy: bool) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(6))
        .pool_max_idle_per_host(8)
        .pool_idle_timeout(Duration::from_secs(30))
        .tcp_nodelay(true)
        .user_agent(concat!("KuKuUpdater/", env!("CARGO_PKG_VERSION")));
    if bypass_proxy {
        builder = builder.no_proxy();
    }
    if let Ok(tls) = crate::ws::rustls_http_client_config() {
        builder = builder.tls_backend_preconfigured(tls);
    }
    builder.build().unwrap_or_else(|_| {
        let mut fb = reqwest::Client::builder();
        if let Ok(tls) = crate::ws::rustls_http_client_config() {
            fb = fb.tls_backend_preconfigured(tls);
        }
        fb.build().expect("pure-rust rustls HTTP client must build")
    })
}

fn ota_http_client() -> reqwest::Client {
    let lock = OTA_DOWNLOAD_CLIENT.get_or_init(|| RwLock::new(make_ota_http_client_inner(false)));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| make_ota_http_client_inner(false))
}

fn ota_direct_http_client() -> reqwest::Client {
    let lock =
        OTA_DIRECT_DOWNLOAD_CLIENT.get_or_init(|| RwLock::new(make_ota_http_client_inner(true)));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| make_ota_http_client_inner(true))
}

/// Flushes pooled HTTP/TLS keep-alive sockets, stale `/v1/signal` brokers, and WAN IP / Relay RTT
/// caches immediately after an OS network switch (e.g. Android 5G <-> Wi-Fi roaming) so reconnect
/// attempts dial over the newly active interface without hanging on blackholed sockets.
pub fn reset_network_transports() {
    PREFER_DIRECT_HTTP.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(lock) = SHARED_HTTP_CLIENT.get()
        && let Ok(mut g) = lock.write() {
            *g = make_fresh_http_client();
        }
    if let Some(lock) = DIRECT_HTTP_CLIENT.get()
        && let Ok(mut g) = lock.write() {
            *g = make_fresh_direct_http_client();
        }
    if let Some(lock) = OTA_DOWNLOAD_CLIENT.get()
        && let Ok(mut g) = lock.write() {
            *g = make_ota_http_client_inner(false);
        }
    if let Some(lock) = OTA_DIRECT_DOWNLOAD_CLIENT.get()
        && let Ok(mut g) = lock.write() {
            *g = make_ota_http_client_inner(true);
        }
    if let Some(w) = WHOAMI_CACHE.get()
        && let Ok(mut g) = w.write() {
            *g = None;
        }
    if let Some(n) = NEAREST_RELAY_CACHE.get()
        && let Ok(mut g) = n.write() {
            *g = None;
        }
    if let Some(ne) = NEAREST_RELAY_EMPTY_CACHE.get()
        && let Ok(mut g) = ne.write() {
            *g = None;
        }
    if let Some(rt) = RELAY_RTT_TABLE_CACHE.get()
        && let Ok(mut g) = rt.write() {
            *g = None;
        }
    if let Some(rc) = CACHED_OFFICIAL_RELAY_CERTS.get()
        && let Ok(mut g) = rc.write() {
            *g = None;
        }
    if let Some(br) = ACTIVE_SIGNAL_BROKERS.get()
        && let Ok(mut g) = br.write() {
            g.clear();
        }
    invalidate_punch_hole_cooldown_cache();
    crate::portmap::invalidate_portmap_cache();
    crate::preflight::invalidate_udp_preflight_cache();
}

/// Async REST client talking to `services/KuKu Cloud`.
#[derive(Clone)]
pub struct CloudClient {
    base_url: String,
    http: reqwest::Client,
    direct_http: reqwest::Client,
}

impl CloudClient {
    pub fn new(base_url: &str) -> Self {
        let (eff_base, _) = resolve_effective_cloud_base_url(base_url);
        Self {
            base_url: eff_base,
            http: shared_http_client(),
            direct_http: direct_http_client(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Executes `build_req` with automatic Windows/OS broken-proxy fallback:
    /// if the system-proxy client fails to connect or times out (e.g. closed local proxy port
    /// left in Windows `Internet Settings`), immediately retries over `direct_http` (`no_proxy()`)
    /// and caches `PREFER_DIRECT_HTTP` so subsequent calls succeed in 0ms without proxy stalls.
    async fn send_resilient<F>(&self, build_req: F) -> Result<reqwest::Response, reqwest::Error>
    where
        F: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        Box::pin(async move {
            if PREFER_DIRECT_HTTP.load(std::sync::atomic::Ordering::Relaxed) {
                return match build_req(&self.direct_http).send().await {
                    Ok(resp) => Ok(resp),
                    Err(e) if e.is_connect() || e.is_timeout() => {
                        match build_req(&self.http).send().await {
                            Ok(resp) => {
                                PREFER_DIRECT_HTTP
                                    .store(false, std::sync::atomic::Ordering::Relaxed);
                                Ok(resp)
                            }
                            Err(_) => Err(e),
                        }
                    }
                    Err(e) => Err(e),
                };
            }
            match build_req(&self.http).send().await {
                Ok(resp) => Ok(resp),
                Err(e) if e.is_connect() || e.is_timeout() => {
                    match build_req(&self.direct_http).send().await {
                        Ok(resp) => {
                            PREFER_DIRECT_HTTP.store(true, std::sync::atomic::Ordering::Relaxed);
                            Ok(resp)
                        }
                        Err(_) => Err(e),
                    }
                }
                Err(e) => Err(e),
            }
        })
        .await
    }

    fn extract_err_message(status: reqwest::StatusCode, text: &str) -> String {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
            && let Some(m) = v.get("error").or_else(|| v.get("message")).and_then(|s| s.as_str())
                && !m.trim().is_empty() {
                    return m.to_owned();
                }
        if text.trim().is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {text}")
        }
    }

    pub async fn register(&self, req: &CloudRegisterRequest) -> Result<CloudLoginResponse, String> {
        let url = format!("{}/v1/auth/register", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).json(req))
            .await
            .map_err(|e| format!("cloud register request failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudLoginResponse>()
            .await
            .map_err(|e| format!("invalid cloud register response: {e}"))
    }

    pub async fn login(&self, req: &CloudLoginRequest) -> Result<CloudLoginResponse, String> {
        let url = format!("{}/v1/auth/login", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).json(req))
            .await
            .map_err(|e| format!("cloud login request failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudLoginResponse>()
            .await
            .map_err(|e| format!("invalid cloud login response: {e}"))
    }

    pub async fn refresh_session(
        &self,
        refresh_token: &str,
        device_id: &str,
    ) -> Result<CloudLoginResponse, String> {
        let url = format!("{}/v1/auth/refresh", self.base_url);
        let body = CloudRefreshRequest {
            refresh_token: refresh_token.to_owned(),
            device_id: device_id.to_owned(),
        };
        let resp = self
            .send_resilient(|c| c.post(&url).json(&body))
            .await
            .map_err(|e| format!("cloud session refresh failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudLoginResponse>()
            .await
            .map_err(|e| format!("invalid cloud refresh response: {e}"))
    }

    pub async fn logout(&self, access_token: &str, refresh_token: Option<&str>) -> Result<(), String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/logout", self.base_url))
            .bearer_auth(access_token)
            .json(&serde_json::json!({ "refresh_token": refresh_token.unwrap_or("") }))
            .send()
            .await
            .map_err(|e| format!("cloud logout failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }

    pub async fn change_password(
        &self,
        access_token: &str,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/change-password", self.base_url))
            .bearer_auth(access_token)
            .json(&CloudChangePasswordRequest {
                current_password: current_password.to_owned(),
                new_password: new_password.to_owned(),
            })
            .send()
            .await
            .map_err(|e| format!("change password failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }

    pub async fn get_profile(
        &self,
        access_token: &str,
    ) -> Result<kuku_proto::CloudUserProfileResponse, String> {
        let url = format!("{}/v1/auth/profile", self.base_url);
        let resp = self
            .send_resilient(|c| c.get(&url).bearer_auth(access_token))
            .await
            .map_err(|e| format!("fetch profile failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<kuku_proto::CloudUserProfileResponse>()
            .await
            .map_err(|e| format!("decode profile response failed: {e}"))
    }

    pub async fn update_profile(
        &self,
        access_token: &str,
        req: &kuku_proto::CloudUpdateProfileRequest,
    ) -> Result<kuku_proto::CloudUserProfileResponse, String> {
        let url = format!("{}/v1/auth/profile", self.base_url);
        let resp = self
            .send_resilient(|c| c.put(&url).bearer_auth(access_token).json(req))
            .await
            .map_err(|e| format!("update profile failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<kuku_proto::CloudUserProfileResponse>()
            .await
            .map_err(|e| format!("decode update profile response failed: {e}"))
    }

    pub async fn request_password_reset(
        &self,
        email: &str,
        locale: &str,
    ) -> Result<CloudForgotPasswordResponse, String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/password/forgot", self.base_url))
            .json(&CloudForgotPasswordRequest {
                email: email.trim().to_owned(),
                locale: locale.trim().to_owned(),
            })
            .send()
            .await
            .map_err(|e| format!("password reset request failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudForgotPasswordResponse>()
            .await
            .map_err(|e| format!("invalid password reset response: {e}"))
    }

    pub async fn confirm_password_reset(
        &self,
        email: &str,
        code: &str,
        new_password: &str,
    ) -> Result<(), String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/password/reset", self.base_url))
            .json(&CloudResetPasswordRequest {
                email: email.trim().to_owned(),
                code: code.trim().to_owned(),
                new_password: new_password.to_owned(),
            })
            .send()
            .await
            .map_err(|e| format!("password reset confirmation failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }

    pub async fn fetch_public_changelogs(
        &self,
        product: &str,
    ) -> Result<Vec<PublicChangelogEntry>, String> {
        let resp = self
            .http
            .get(format!(
                "{}/v1/public/changelogs?product={}",
                self.base_url,
                percent_encode(product.trim())
            ))
            .send()
            .await
            .map_err(|e| format!("fetch changelogs failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        #[derive(Deserialize)]
        struct Wrap {
            #[serde(default)]
            items: Vec<PublicChangelogEntry>,
        }
        let w: Wrap = resp
            .json()
            .await
            .map_err(|e| format!("invalid changelogs json: {e}"))?;
        Ok(w.items)
    }

    /// Uploads a strictly sanitized, zero-PII anonymous crash report directly to
    /// `https://api.kukuvm.com/v1/public/crash-reports` without any Authorization token.
    pub async fn submit_anonymous_crash_report(
        &self,
        payload: kuku_proto::AnonymousCrashReportRequest,
    ) -> Result<kuku_proto::AnonymousCrashReportResponse, String> {
        let sanitized = payload.into_sanitized();
        let resp = self
            .http
            .post(format!(
                "{}{}",
                self.base_url.trim_end_matches('/'),
                kuku_proto::CRASH_REPORT_API_PATH
            ))
            .header("User-Agent", "KuKuCrashGuard/1.0")
            .json(&sanitized)
            .send()
            .await
            .map_err(|e| format!("anonymous crash upload failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<kuku_proto::AnonymousCrashReportResponse>()
            .await
            .map_err(|e| format!("invalid crash report response: {e}"))
    }

    pub async fn submit_feedback(
        &self,
        access_token: Option<&str>,
        payload: &CloudFeedbackSubmitRequest,
    ) -> Result<CloudFeedbackSubmitResponse, String> {
        let mut req = self
            .http
            .post(format!("{}/v1/feedback/submit", self.base_url))
            .json(payload);
        if let Some(tok) = access_token.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.bearer_auth(tok);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("submit feedback failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudFeedbackSubmitResponse>()
            .await
            .map_err(|e| format!("invalid feedback submit response: {e}"))
    }

    pub async fn lookup_feedback_tickets(
        &self,
        tickets: Vec<CloudFeedbackLookupTicket>,
    ) -> Result<Vec<CloudFeedbackStatusItem>, String> {
        let resp = self
            .http
            .post(format!("{}/v1/feedback/lookup", self.base_url))
            .json(&CloudFeedbackLookupRequest { tickets })
            .send()
            .await
            .map_err(|e| format!("lookup feedback failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        #[derive(Deserialize)]
        struct Wrap {
            #[serde(default)]
            items: Vec<CloudFeedbackStatusItem>,
        }
        let w: Wrap = resp
            .json()
            .await
            .map_err(|e| format!("invalid feedback lookup json: {e}"))?;
        Ok(w.items)
    }

    pub async fn delete_account(&self, access_token: &str, password: &str) -> Result<(), String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/delete-account", self.base_url))
            .bearer_auth(access_token)
            .json(&CloudDeleteAccountRequest {
                password: password.to_owned(),
            })
            .send()
            .await
            .map_err(|e| format!("delete account failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }

    pub async fn refresh_policy(
        &self,
        access_token: &str,
        device_id: &str,
    ) -> Result<CloudPolicyRefreshResponse, String> {
        let url = format!("{}/v1/mesh/policy?device_id={device_id}", self.base_url);
        let resp = self
            .send_resilient(|c| c.get(&url).bearer_auth(access_token))
            .await
            .map_err(|e| format!("cloud policy refresh failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("cloud policy refresh rejected ({status}): {text}"));
        }
        resp.json::<CloudPolicyRefreshResponse>()
            .await
            .map_err(|e| format!("invalid cloud policy JSON: {e}"))
    }

    pub async fn register_device(
        &self,
        access_token: &str,
        reg: &MeshDeviceRegistration,
    ) -> Result<MeshNodeSummary, String> {
        let url = format!("{}/v1/mesh/devices/register", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).bearer_auth(access_token).json(reg))
            .await
            .map_err(|e| format!("device register failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("device register failed ({status}): {text}"));
        }
        resp.json::<MeshNodeSummary>()
            .await
            .map_err(|e| format!("invalid node summary JSON: {e}"))
    }

    pub async fn list_nodes(&self, access_token: &str) -> Result<Vec<MeshNodeSummary>, String> {
        let url = format!("{}/v1/mesh/nodes", self.base_url);
        let resp = self
            .send_resilient(|c| c.get(&url).bearer_auth(access_token))
            .await
            .map_err(|e| format!("list mesh nodes failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("list mesh nodes rejected ({status}): {text}"));
        }
        resp.json::<Vec<MeshNodeSummary>>()
            .await
            .map_err(|e| format!("invalid mesh node list: {e}"))
    }

    pub async fn resolve_mesh_peer(
        &self,
        access_token: &str,
        peer_code: &str,
    ) -> Result<MeshNodeSummary, String> {
        let url = format!("{}/v1/mesh/peers/resolve", self.base_url);
        let body = serde_json::json!({ "peer_code": peer_code.trim() });
        let resp = self
            .send_resilient(|c| c.post(&url).bearer_auth(access_token).json(&body))
            .await
            .map_err(|e| format!("resolve peer failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<MeshNodeSummary>()
            .await
            .map_err(|e| format!("invalid peer summary JSON: {e}"))
    }

    pub async fn open_relay_session(
        &self,
        access_token: &str,
        target_device_id: &str,
    ) -> Result<RelaySessionTicket, String> {
        self.open_relay_session_with_node(access_token, target_device_id, None)
            .await
    }

    pub async fn open_relay_session_with_node(
        &self,
        access_token: &str,
        target_device_id: &str,
        preferred_relay_node_id: Option<&str>,
    ) -> Result<RelaySessionTicket, String> {
        self.open_relay_session_smart(
            access_token,
            target_device_id,
            preferred_relay_node_id,
            &[],
            &[],
        )
        .await
    }

    pub async fn open_relay_session_with_controller(
        &self,
        access_token: &str,
        controller_device_id: Option<&str>,
        controller_device_name: Option<&str>,
        controller_os: Option<&str>,
        target_device_id: &str,
        preferred_relay_node_id: Option<&str>,
    ) -> Result<RelaySessionTicket, String> {
        self.open_relay_session_smart_with_controller(
            access_token,
            controller_device_id,
            controller_device_name,
            controller_os,
            target_device_id,
            preferred_relay_node_id,
            &[],
            &[],
        )
        .await
    }

    pub async fn open_relay_session_smart(
        &self,
        access_token: &str,
        target_device_id: &str,
        preferred_relay_node_id: Option<&str>,
        node_rtts: &[RelayNodeRttProbe],
        exclude_node_ids: &[String],
    ) -> Result<RelaySessionTicket, String> {
        self.open_relay_session_smart_with_controller(
            access_token,
            None,
            None,
            None,
            target_device_id,
            preferred_relay_node_id,
            node_rtts,
            exclude_node_ids,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_relay_session_smart_with_controller(
        &self,
        access_token: &str,
        controller_device_id: Option<&str>,
        controller_device_name: Option<&str>,
        controller_os: Option<&str>,
        target_device_id: &str,
        preferred_relay_node_id: Option<&str>,
        node_rtts: &[RelayNodeRttProbe],
        exclude_node_ids: &[String],
    ) -> Result<RelaySessionTicket, String> {
        let url = format!("{}/v1/mesh/relay/session", self.base_url);
        let req_body = RelaySessionRequest {
            target_device_id: target_device_id.to_owned(),
            controller_device_id: controller_device_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            controller_device_name: controller_device_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            controller_os: controller_os
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            preferred_relay_node_id: preferred_relay_node_id.map(str::to_owned),
            node_rtts: node_rtts.to_vec(),
            exclude_node_ids: exclude_node_ids.to_vec(),
            official_only: prefer_official_relay_only(),
            require_wss: false,
            force_http_tunnel: false,
        };
        for attempt in 0..3u8 {
            let resp = self
                .send_resilient(|c| c.post(&url).bearer_auth(access_token).json(&req_body))
                .await
                .map_err(|e| format!("open relay session failed: {e}"))?;
            let status = resp.status();
            if status.is_success() {
                let ticket = resp
                    .json::<RelaySessionTicket>()
                    .await
                    .map_err(|e| format!("invalid relay session ticket: {e}"))?;
                let cloud_is_local = self.base_url.contains("127.0.0.1")
                    || self.base_url.contains("localhost")
                    || self.base_url.contains("[::1]");
                if !cloud_is_local {
                    crate::ws::mark_public_wan_relay_target(&ticket.controller_ws_url());
                }
                return Ok(ticket);
            }
            let text = resp.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::SERVICE_UNAVAILABLE && attempt < 2 {
                let backoff_ms = 750u64 * u64::from(attempt + 1);
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                continue;
            }
            let clean_msg = Self::extract_err_message(status, &text);
            if clean_msg.contains("target_hosting_disabled") {
                return Err(
                    "target_hosting_disabled: 目标被控设备尚未开启「允许本机被控」，请在被控设备的安全中心开启被控开关后重试"
                        .into(),
                );
            }
            if clean_msg.contains("not currently connected to signaling gateway") {
                return Err(
                    "target_offline_signaling: 目标被控设备当前未连接云端信令网关（可能已休眠、断网或退出客户端），请确认被控端在线后重试"
                        .into(),
                );
            }
            return Err(format!("open relay session rejected ({status}): {clean_msg}"));
        }
        Err("open relay session failed after retries".into())
    }

    /// Submits a client-attested transport byte counter receipt (`POST /v1/relay/client-receipt`)
    /// so `KuKu Cloud` reconciles untrusted community relay slice reports with zero client billing code.
    pub async fn report_relay_traffic_receipt(
        &self,
        access_token: &str,
        req: &kuku_proto::RelayTrafficReceiptRequest,
    ) -> Result<(), String> {
        let url = format!("{}/v1/relay/client-receipt", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).bearer_auth(access_token).json(req))
            .await
            .map_err(|e| format!("report relay traffic receipt failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }

    /// Returns cached observed public WAN IP in 0ms (TTL 5m) and refreshes in background when stale.
    pub fn cached_whoami_nonblocking(&self) -> Option<String> {
        let cache = WHOAMI_CACHE.get_or_init(|| RwLock::new(None));
        let mut stale_ip: Option<String> = None;
        if let Ok(guard) = cache.read()
            && let Some((ref base, ref ip, ts)) = *guard
                && base == &self.base_url {
                    if ts.elapsed() < Duration::from_secs(300) {
                        return Some(ip.clone());
                    }
                    stale_ip = Some(ip.clone());
                }
        let refresher = self.clone();
        crate::spawn_detached("kuku-whoami-refresh", async move {
            let _ = refresher.whoami().await;
        });
        stale_ip
    }

    /// Queries `KuKu Cloud` `/v1/rendezvous/whoami` to discover this host/controller's observed public WAN IP (cached 5m).
    pub async fn whoami(&self) -> Result<String, String> {
        let cache = WHOAMI_CACHE.get_or_init(|| RwLock::new(None));
        if let Ok(guard) = cache.read()
            && let Some((ref base, ref ip, ts)) = *guard
                && base == &self.base_url && ts.elapsed() < Duration::from_secs(300) {
                    return Ok(ip.clone());
                }
        #[derive(Deserialize)]
        struct WhoAmIBody {
            #[serde(default)]
            observed_ip: String,
        }
        let endpoint = format!("{}/v1/rendezvous/whoami", self.base_url);
        let resp = match self
            .direct_http
            .get(&endpoint)
            .timeout(Duration::from_millis(450))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => self
                .http
                .get(&endpoint)
                .timeout(Duration::from_millis(600))
                .send()
                .await
                .map_err(|e| format!("whoami request failed: {e}"))?,
        };
        if !resp.status().is_success() {
            return Err(format!("whoami status {}", resp.status()));
        }
        let body = resp
            .json::<WhoAmIBody>()
            .await
            .map_err(|e| format!("invalid whoami JSON: {e}"))?;
        let clean = body.observed_ip.trim().to_owned();
        if clean.is_empty() {
            return Err("empty observed_ip".into());
        }
        if let Ok(mut guard) = cache.write() {
            *guard = Some((self.base_url.clone(), clean.clone(), Instant::now()));
        }
        Ok(clean)
    }

    pub async fn fetch_authority_pubkey(&self) -> Result<String, String> {
        let resp = self
            .http
            .get(format!("{}/v1/mesh/authority-pubkey", self.base_url))
            .send()
            .await
            .map_err(|e| format!("fetch authority pubkey failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("authority pubkey status {}", resp.status()));
        }
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        body["authority_pubkey_hex"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "missing authority_pubkey_hex".into())
    }

    pub async fn fetch_public_oauth_providers(
        &self,
        product: &str,
    ) -> Result<Vec<PublicOAuthProviderBrief>, String> {
        let url = format!(
            "{}/v1/public/oauth-providers?product={}",
            self.base_url,
            percent_encode(product.trim())
        );
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("fetch OAuth providers failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("oauth providers status {}", resp.status()));
        }
        resp.json::<Vec<PublicOAuthProviderBrief>>()
            .await
            .map_err(|e| format!("invalid OAuth providers JSON: {e}"))
    }

    pub async fn app_sso_start(
        &self,
        req: &CloudAppSsoStartRequest,
    ) -> Result<CloudAppSsoStartResponse, String> {
        let url = format!("{}/v1/auth/app-sso/start", self.base_url);
        let resp = self
            .http
            .post(&url)
            .json(req)
            .send()
            .await
            .map_err(|e| format!("App SSO start failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!(
                "app_sso_start_{}: {}",
                status.as_u16(),
                Self::extract_err_message(status, &text)
            ));
        }
        resp.json::<CloudAppSsoStartResponse>()
            .await
            .map_err(|e| format!("invalid App SSO start JSON: {e}"))
    }

    pub async fn app_sso_poll(
        &self,
        ticket_id: &str,
        req: &CloudAppSsoPollRequest,
    ) -> Result<CloudAppSsoPollResponse, String> {
        let url = format!(
            "{}/v1/auth/app-sso/{}/poll",
            self.base_url,
            percent_encode(ticket_id.trim())
        );
        let resp = self
            .http
            .post(&url)
            .json(req)
            .send()
            .await
            .map_err(|e| format!("App SSO poll failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!(
                "app_sso_poll_{}: {}",
                status.as_u16(),
                Self::extract_err_message(status, &text)
            ));
        }
        resp.json::<CloudAppSsoPollResponse>()
            .await
            .map_err(|e| format!("invalid App SSO poll JSON: {e}"))
    }

    pub async fn qr_create(&self, req: &CloudQrCreateRequest) -> Result<CloudQrCreateResponse, String> {
        let url = format!("{}/v1/auth/qr/create", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).json(req))
            .await
            .map_err(|e| format!("QR create failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("qr_create_{}: {}", status.as_u16(), Self::extract_err_message(status, &text)));
        }
        resp.json::<CloudQrCreateResponse>()
            .await
            .map_err(|e| format!("invalid QR create JSON: {e}"))
    }

    pub async fn qr_status(&self, qr_id: &str, secret: &str) -> Result<CloudQrStatusResponse, String> {
        let url = format!(
            "{}/v1/auth/qr/{}/status?secret={}",
            self.base_url,
            percent_encode(qr_id),
            percent_encode(secret)
        );
        let resp = self
            .send_resilient(|c| c.get(&url))
            .await
            .map_err(|e| format!("QR status failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudQrStatusResponse>()
            .await
            .map_err(|e| format!("invalid QR status JSON: {e}"))
    }

    pub async fn qr_scan(&self, access_token: &str, qr_id: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/qr/{}/scan", self.base_url, percent_encode(qr_id)))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("QR scan notify failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("qr_scan_{}: {}", status.as_u16(), Self::extract_err_message(status, &text)));
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn qr_confirm(
        &self,
        access_token: &str,
        qr_id: &str,
        req: &CloudQrConfirmRequest,
    ) -> Result<(), String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/qr/{}/confirm", self.base_url, percent_encode(qr_id)))
            .bearer_auth(access_token)
            .json(req)
            .send()
            .await
            .map_err(|e| format!("QR confirm failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("qr_confirm_{}: {}", status.as_u16(), Self::extract_err_message(status, &text)));
        }
        Ok(())
    }

    pub async fn register_mesh_device_http(
        &self,
        access_token: &str,
        reg: &MeshDeviceRegistration,
    ) -> Result<MeshNodeSummary, String> {
        let resp = self
            .http
            .post(format!("{}/v1/mesh/devices/register", self.base_url))
            .bearer_auth(access_token)
            .json(reg)
            .send()
            .await
            .map_err(|e| format!("register mesh device failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<MeshNodeSummary>()
            .await
            .map_err(|e| format!("invalid mesh summary JSON: {e}"))
    }

    pub async fn create_device_enroll_token(
        &self,
        access_token: &str,
        req: &CloudDeviceEnrollCreateRequest,
    ) -> Result<CloudDeviceEnrollCreateResponse, String> {
        let url = format!("{}/v1/mesh/devices/enroll-token", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).bearer_auth(access_token).json(req))
            .await
            .map_err(|e| format!("create enroll token failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudDeviceEnrollCreateResponse>()
            .await
            .map_err(|e| format!("invalid enroll token JSON: {e}"))
    }

    pub async fn redeem_device_enroll_token(
        &self,
        req: &CloudDeviceEnrollRedeemRequest,
    ) -> Result<CloudDeviceEnrollRedeemResponse, String> {
        let url = format!("{}/v1/mesh/devices/enroll-redeem", self.base_url);
        let resp = self
            .send_resilient(|c| c.post(&url).json(req))
            .await
            .map_err(|e| format!("redeem enroll token failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        resp.json::<CloudDeviceEnrollRedeemResponse>()
            .await
            .map_err(|e| format!("invalid enroll redeem JSON: {e}"))
    }

    pub async fn sign_out_remote_device(
        &self,
        access_token: &str,
        caller_platform: &str,
        target_device_id: &str,
    ) -> Result<(), String> {
        let resp = self
            .http
            .post(format!(
                "{}/v1/mesh/devices/{}/signout",
                self.base_url,
                percent_encode(target_device_id)
            ))
            .bearer_auth(access_token)
            .json(&CloudRemoteDeviceSignOutRequest {
                caller_platform: caller_platform.to_owned(),
            })
            .send()
            .await
            .map_err(|e| format!("remote device signout failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(Self::extract_err_message(status, &text));
        }
        Ok(())
    }
}

enum SignalBrokerCmd {
    PunchHole {
        target_device_id: String,
        session_id: String,
        controller_addrs: Vec<String>,
        reply_tx: oneshot::Sender<Result<Vec<String>, String>>,
    },
    EphemeralBridge {
        target_device_id: String,
        session_id: String,
        relay_ws_url: String,
        host_token: String,
        reply_tx: oneshot::Sender<Result<(), String>>,
    },
}

#[allow(clippy::type_complexity)]
static ACTIVE_SIGNAL_BROKERS: OnceLock<
    RwLock<HashMap<(String, String), mpsc::UnboundedSender<SignalBrokerCmd>>>,
> = OnceLock::new();

fn active_signal_broker(
    base_url: &str,
    access_token: &str,
) -> Option<mpsc::UnboundedSender<SignalBrokerCmd>> {
    let key = (
        base_url.trim().trim_end_matches('/').to_owned(),
        access_token.to_owned(),
    );
    ACTIVE_SIGNAL_BROKERS
        .get_or_init(|| RwLock::new(HashMap::new()))
        .read()
        .ok()
        .and_then(|g| g.get(&key).filter(|tx| !tx.is_closed()).cloned())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppUpdateCheckView {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub product: String,
    pub platform_slot: String,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub sha256: String,
    pub download_url: String,
    pub published_at: String,
    /// `"none"` | `"ui_hot"` | `"core_silent"` | `"full_installer"`
    #[serde(default)]
    pub update_mode: String,
    #[serde(default)]
    pub is_major_baseline_update: bool,
    #[serde(default)]
    pub native_version: String,
    #[serde(default)]
    pub active_ui_version: Option<String>,
    #[serde(default)]
    pub authority_pubkey_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ota_ui_bundle: Option<kuku_proto::SignedClientOtaArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ota_core_patch: Option<kuku_proto::SignedClientOtaArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_changelog: Option<PublicChangelogEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClientAnnouncementItem {
    pub id: String,
    pub slug: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub product_scope: String,
    #[serde(default)]
    pub title_zh: String,
    #[serde(default)]
    pub title_en: String,
    #[serde(default)]
    pub summary_zh: String,
    #[serde(default)]
    pub summary_en: String,
    #[serde(default)]
    pub body_text_zh: String,
    #[serde(default)]
    pub body_text_en: String,
    #[serde(default)]
    pub body_html_zh: String,
    #[serde(default)]
    pub body_html_en: String,
    #[serde(default)]
    pub poster_image_url: String,
    #[serde(default)]
    pub target_url: String,
    #[serde(default)]
    pub canonical_web_url: String,
    #[serde(default)]
    pub popup_on_launch: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub published_at_ms: u64,
    #[serde(default)]
    pub published_date: String,
}

impl CloudClient {
    pub async fn check_latest_release(
        &self,
        product: &str,
        platform_slot: &str,
        current_version: &str,
    ) -> Result<AppUpdateCheckView, String> {
        #[derive(Deserialize)]
        struct MirrorDto {
            url: String,
            #[serde(default)]
            primary: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct LatestDto {
            version: String,
            #[serde(default)]
            published_at: String,
            #[serde(default)]
            file_name: String,
            #[serde(default)]
            file_size_bytes: Option<u64>,
            #[serde(default)]
            file_size_mb: Option<u64>,
            #[serde(default)]
            sha256: String,
            #[serde(default)]
            download_url: Option<String>,
            #[serde(default)]
            mirrors: Vec<MirrorDto>,
        }

        let url = format!(
            "{}/v1/releases/latest?product={}&platform={}",
            self.base_url,
            percent_encode(product),
            percent_encode(platform_slot)
        );
        let resp = self
            .send_resilient(|c| c.get(&url))
            .await
            .map_err(|e| format!("检查更新失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("检查更新返回状态 {}", resp.status()));
        }
        let dto = resp
            .json::<LatestDto>()
            .await
            .map_err(|e| format!("解析更新信息失败: {e}"))?;
        let dl_url = dto
            .download_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                dto.mirrors
                    .iter()
                    .find(|m| m.primary)
                    .or_else(|| dto.mirrors.first())
                    .map(|m| m.url.clone())
            })
            .unwrap_or_default();
        let size_bytes = dto
            .file_size_bytes
            .unwrap_or_else(|| dto.file_size_mb.unwrap_or(0) * 1024 * 1024);
        let has_update = kuku_proto::is_newer_semver(&dto.version, current_version);
        let native_ver = kuku_proto::native_build_version();
        let is_major = has_update && !kuku_proto::is_same_major_minor_patch(&dto.version, &native_ver);
        let target_changelog = if has_update {
            self.resolve_target_changelog_fallback(product, &dto.version, None)
                .await
        } else {
            None
        };
        Ok(AppUpdateCheckView {
            current_version: current_version.to_owned(),
            latest_version: dto.version,
            has_update,
            product: product.to_owned(),
            platform_slot: platform_slot.to_owned(),
            file_name: dto.file_name,
            file_size_bytes: size_bytes,
            sha256: dto.sha256,
            download_url: dl_url,
            published_at: dto.published_at,
            update_mode: if has_update {
                "full_installer".to_owned()
            } else {
                "none".to_owned()
            },
            is_major_baseline_update: is_major,
            native_version: native_ver,
            active_ui_version: kuku_proto::active_ota_ui_version(),
            authority_pubkey_hex: String::new(),
            ota_ui_bundle: None,
            ota_core_patch: None,
            target_changelog,
        })
    }

    async fn resolve_target_changelog_fallback(
        &self,
        product: &str,
        target_version: &str,
        manifest_entry: Option<PublicChangelogEntry>,
    ) -> Option<PublicChangelogEntry> {
        let norm_target = target_version.trim().trim_start_matches(['v', 'V']);
        if let Some(entry) = manifest_entry {
            return Some(entry);
        }
        if norm_target.is_empty() {
            return None;
        }
        let items = self.fetch_public_changelogs(product).await.ok()?;
        items
            .into_iter()
            .find(|e| e.version.trim().trim_start_matches(['v', 'V']) == norm_target)
    }

    /// Queries `/v1/releases/ota-manifest` for signed split OTA (`ui_hot` / `core_silent`) or
    /// full baseline installer updates, gracefully falling back to `/v1/releases/latest` if the
    /// endpoint is not yet deployed or if `allow_split_ota == false` (Store `controller` / `iOS`).
    pub async fn check_smart_app_update(
        &self,
        product: &str,
        platform_slot: &str,
        native_version: &str,
        effective_version: &str,
        ipc_abi: u32,
        allow_split_ota: bool,
    ) -> Result<AppUpdateCheckView, String> {
        Box::pin(self.check_smart_app_update_unboxed(
            product,
            platform_slot,
            native_version,
            effective_version,
            ipc_abi,
            allow_split_ota,
        ))
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn check_smart_app_update_unboxed(
        &self,
        product: &str,
        platform_slot: &str,
        native_version: &str,
        effective_version: &str,
        ipc_abi: u32,
        allow_split_ota: bool,
    ) -> Result<AppUpdateCheckView, String> {
        if !allow_split_ota {
            return self
                .check_latest_release(product, platform_slot, effective_version)
                .await;
        }
        let url = format!(
            "{}/v1/releases/ota-manifest?product={}&platform={}&native_version={}&effective_version={}&ipc_abi={}",
            self.base_url,
            percent_encode(product),
            percent_encode(platform_slot),
            percent_encode(native_version),
            percent_encode(effective_version),
            ipc_abi,
        );
        let Ok(resp) = self.send_resilient(|c| c.get(&url)).await else {
            return self
                .check_latest_release(product, platform_slot, effective_version)
                .await;
        };
        if !resp.status().is_success() {
            return self
                .check_latest_release(product, platform_slot, effective_version)
                .await;
        }
        let Ok(manifest) = resp.json::<kuku_proto::ClientOtaManifestResponse>().await else {
            return self
                .check_latest_release(product, platform_slot, effective_version)
                .await;
        };

        let manifest_changelog = manifest.target_changelog;
        let mode = manifest.recommended_action.as_str();
        match mode {
            "ui_hot" if manifest.ui_bundle.is_some() => {
                let b = manifest.ui_bundle.clone().unwrap();
                let target_changelog = self
                    .resolve_target_changelog_fallback(product, &b.version, manifest_changelog)
                    .await;
                Ok(AppUpdateCheckView {
                    current_version: effective_version.to_owned(),
                    latest_version: b.version.clone(),
                    has_update: true,
                    product: product.to_owned(),
                    platform_slot: platform_slot.to_owned(),
                    file_name: format!("ui-bundle-{}.tar.gz", b.version),
                    file_size_bytes: b.file_size_bytes,
                    sha256: b.sha256_hex.clone(),
                    download_url: b.download_url.clone(),
                    published_at: String::new(),
                    update_mode: "ui_hot".to_owned(),
                    is_major_baseline_update: false,
                    native_version: native_version.to_owned(),
                    active_ui_version: kuku_proto::active_ota_ui_version(),
                    authority_pubkey_hex: manifest.authority_pubkey_hex,
                    ota_ui_bundle: Some(b),
                    ota_core_patch: manifest.core_patch,
                    target_changelog,
                })
            }
            "core_silent" if manifest.core_patch.is_some() => {
                let c = manifest.core_patch.clone().unwrap();
                let target_changelog = self
                    .resolve_target_changelog_fallback(product, &c.version, manifest_changelog)
                    .await;
                Ok(AppUpdateCheckView {
                    current_version: effective_version.to_owned(),
                    latest_version: c.version.clone(),
                    has_update: true,
                    product: product.to_owned(),
                    platform_slot: platform_slot.to_owned(),
                    file_name: format!("kuku-remote-core-{}-{}", c.platform, c.version),
                    file_size_bytes: c.file_size_bytes,
                    sha256: c.sha256_hex.clone(),
                    download_url: c.download_url.clone(),
                    published_at: String::new(),
                    update_mode: "core_silent".to_owned(),
                    is_major_baseline_update: manifest.is_major_baseline_update,
                    native_version: native_version.to_owned(),
                    active_ui_version: kuku_proto::active_ota_ui_version(),
                    authority_pubkey_hex: manifest.authority_pubkey_hex,
                    ota_ui_bundle: manifest.ui_bundle,
                    ota_core_patch: Some(c),
                    target_changelog,
                })
            }
            "full_installer" => {
                let latest_ver = manifest
                    .latest_full_version
                    .unwrap_or_else(|| effective_version.to_owned());
                let dl = manifest.latest_full_url.unwrap_or_default();
                let has_upd =
                    !dl.is_empty() && kuku_proto::is_newer_semver(&latest_ver, effective_version);
                let target_changelog = if has_upd {
                    self.resolve_target_changelog_fallback(
                        product,
                        &latest_ver,
                        manifest_changelog,
                    )
                    .await
                } else {
                    manifest_changelog
                };
                Ok(AppUpdateCheckView {
                    current_version: effective_version.to_owned(),
                    latest_version: latest_ver,
                    has_update: has_upd,
                    product: product.to_owned(),
                    platform_slot: platform_slot.to_owned(),
                    file_name: manifest.latest_full_file_name,
                    file_size_bytes: manifest.latest_full_size_bytes,
                    sha256: manifest.latest_full_sha256.unwrap_or_default(),
                    download_url: dl,
                    published_at: String::new(),
                    update_mode: if has_upd {
                        "full_installer".to_owned()
                    } else {
                        "none".to_owned()
                    },
                    is_major_baseline_update: manifest.is_major_baseline_update,
                    native_version: native_version.to_owned(),
                    active_ui_version: kuku_proto::active_ota_ui_version(),
                    authority_pubkey_hex: manifest.authority_pubkey_hex,
                    ota_ui_bundle: None,
                    ota_core_patch: None,
                    target_changelog,
                })
            }
            _ => Ok(AppUpdateCheckView {
                current_version: effective_version.to_owned(),
                latest_version: manifest
                    .latest_full_version
                    .filter(|v| kuku_proto::is_newer_semver(v, effective_version))
                    .unwrap_or_else(|| effective_version.to_owned()),
                has_update: false,
                product: product.to_owned(),
                platform_slot: platform_slot.to_owned(),
                file_name: manifest.latest_full_file_name,
                file_size_bytes: manifest.latest_full_size_bytes,
                sha256: manifest.latest_full_sha256.unwrap_or_default(),
                download_url: manifest.latest_full_url.unwrap_or_default(),
                published_at: String::new(),
                update_mode: "none".to_owned(),
                is_major_baseline_update: false,
                native_version: native_version.to_owned(),
                active_ui_version: kuku_proto::active_ota_ui_version(),
                authority_pubkey_hex: manifest.authority_pubkey_hex,
                ota_ui_bundle: None,
                ota_core_patch: None,
                target_changelog: manifest_changelog,
            }),
        }
    }

    pub async fn fetch_public_announcements(
        &self,
        product: &str,
    ) -> Result<Vec<ClientAnnouncementItem>, String> {
        #[derive(Deserialize)]
        struct Envelope {
            #[serde(default)]
            items: Vec<ClientAnnouncementItem>,
        }
        let url = format!(
            "{}/v1/public/announcements?product={}",
            self.base_url,
            percent_encode(product)
        );
        let resp = self
            .send_resilient(|c| c.get(&url))
            .await
            .map_err(|e| format!("拉取官方公告失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("官方公告服务状态 {}", resp.status()));
        }
        let parsed = resp
            .json::<Envelope>()
            .await
            .map_err(|e| format!("解析官方公告失败: {e}"))?;
        Ok(parsed.items)
    }

    pub async fn download_verified_release_package(
        download_url: &str,
        expected_sha256: &str,
        dest_path: &std::path::Path,
    ) -> Result<std::path::PathBuf, String> {
        Self::download_verified_release_package_with_progress(
            download_url,
            expected_sha256,
            dest_path,
            |_, _, _| {},
        )
        .await
    }

    /// Streams or parallel-range-downloads (`4` concurrent HTTP `Range` connections for artifacts
    /// `>= 2 MiB`) a release/OTA package directly to disk with zero full-file RAM buffering,
    /// automatic `no_proxy()` direct fallback if a system proxy stalls, incremental/streaming
    /// `SHA-256` verification, and `80ms`-throttled `(downloaded_bytes, total_bytes, speed_bps)` callbacks.
    pub async fn download_verified_release_package_with_progress<F>(
        download_url: &str,
        expected_sha256: &str,
        dest_path: &std::path::Path,
        on_progress: F,
    ) -> Result<std::path::PathBuf, String>
    where
        F: Fn(u64, u64, u64) + Send + Sync + 'static,
    {
        let progress_cb: Arc<dyn Fn(u64, u64, u64) + Send + Sync> = Arc::new(on_progress);
        Box::pin(Self::download_verified_release_package_unboxed(
            download_url,
            expected_sha256,
            dest_path,
            progress_cb,
        ))
        .await
    }

    async fn download_verified_release_package_unboxed(
        download_url: &str,
        expected_sha256: &str,
        dest_path: &std::path::Path,
        on_progress: Arc<dyn Fn(u64, u64, u64) + Send + Sync>,
    ) -> Result<std::path::PathBuf, String> {
        let clean_url = download_url.trim();
        if !clean_url.starts_with("https://")
            && !clean_url.starts_with("http://127.0.0.1")
            && !clean_url.starts_with("http://localhost")
        {
            return Err("更新安装包必须使用受信任的 HTTPS 地址".into());
        }
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建更新缓存目录: {e}"))?;
        }
        let expected = expected_sha256.trim().to_ascii_lowercase();
        if dest_path.is_file() && expected.len() == 64 {
            let existing_path = dest_path.to_path_buf();
            if let Ok(Ok((hex, size))) =
                tokio::task::spawn_blocking(move || compute_file_sha256_1mb(&existing_path)).await
                && hex == expected
                && size >= 128
            {
                on_progress(size, size, 0);
                return Ok(dest_path.to_path_buf());
            }
        }

        let tmp_path = dest_path.with_extension(format!("part.{}", uuid::Uuid::new_v4().simple()));
        let prefer_direct = PREFER_DIRECT_HTTP.load(std::sync::atomic::Ordering::Relaxed);
        let primary_client = if prefer_direct {
            ota_direct_http_client()
        } else {
            ota_http_client()
        };

        // 1-byte Range probe resolves redirects once, detects `206 Partial Content` + total length,
        // and automatically falls back to `no_proxy()` direct client if a local HTTP/SOCKS proxy hangs!
        let (dl_client, probe_resp) = match tokio::time::timeout(
            Duration::from_millis(4_500),
            primary_client
                .get(clean_url)
                .header("Range", "bytes=0-0")
                .send(),
        )
        .await
        {
            Ok(Ok(r)) if r.status().is_success() || r.status() == reqwest::StatusCode::PARTIAL_CONTENT => {
                (primary_client, r)
            }
            _ if !prefer_direct => {
                let direct = ota_direct_http_client();
                let r = direct
                    .get(clean_url)
                    .header("Range", "bytes=0-0")
                    .send()
                    .await
                    .map_err(|e| format!("下载更新包失败: {e}"))?;
                (direct, r)
            }
            Ok(Ok(r)) => return Err(format!("下载更新包返回 HTTP {}", r.status())),
            Ok(Err(e)) => return Err(format!("下载更新包失败: {e}")),
            Err(_) => return Err("连接更新下载服务器超时".into()),
        };

        if !probe_resp.status().is_success()
            && probe_resp.status() != reqwest::StatusCode::PARTIAL_CONTENT
        {
            return Err(format!("下载更新包返回 HTTP {}", probe_resp.status()));
        }

        let resolved_url = probe_resp.url().as_str().to_owned();
        let ranged_total = if probe_resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            probe_resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
        } else {
            None
        };

        let mut probe_resp_opt = Some(probe_resp);
        const PARALLEL_RANGE_MIN_BYTES: u64 = 2 * 1024 * 1024;
        if let Some(total_bytes) = ranged_total
            && total_bytes >= PARALLEL_RANGE_MIN_BYTES
        {
            drop(probe_resp_opt.take());
            match download_parallel_ranges_to_file(
                &dl_client,
                &resolved_url,
                total_bytes,
                &tmp_path,
                Arc::clone(&on_progress),
            )
            .await
            {
                Ok(()) => {
                    let verify_path = tmp_path.clone();
                    let (actual_hex, written_len) =
                        tokio::task::spawn_blocking(move || compute_file_sha256_1mb(&verify_path))
                            .await
                            .map_err(|e| format!("校验线程异常: {e}"))??;
                    if written_len < 128 {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err("下载的更新包体积异常过小".into());
                    }
                    if expected.len() == 64 && actual_hex != expected {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(format!(
                            "更新包 SHA-256 完整性校验未通过 (期望 {expected}, 实际 {actual_hex})"
                        ));
                    }
                    if dest_path.exists() {
                        let _ = std::fs::remove_file(dest_path);
                    }
                    std::fs::rename(&tmp_path, dest_path)
                        .map_err(|e| {
                            let _ = std::fs::remove_file(&tmp_path);
                            format!("保存更新包失败: {e}")
                        })?;
                    return Ok(dest_path.to_path_buf());
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&tmp_path);
                }
            }
        }

        // Single-stream incremental download + streaming SHA-256 (0 full-file RAM buffering):
        // - If `probe_resp` returned `200 OK`, stream `probe_resp` directly without a second request!
        // - Otherwise issue a clean full `GET` and stream `resp.chunk().await`.
        let stream_resp = match probe_resp_opt.take() {
            Some(r) if r.status() == reqwest::StatusCode::OK => r,
            other => {
                drop(other);
                let r = dl_client
                    .get(&resolved_url)
                    .send()
                    .await
                    .map_err(|e| format!("下载更新包失败: {e}"))?;
                if !r.status().is_success() {
                    return Err(format!("下载更新包返回 HTTP {}", r.status()));
                }
                r
            }
        };

        let res = stream_single_response_to_file(
            stream_resp,
            &tmp_path,
            &expected,
            Arc::clone(&on_progress),
        )
        .await;
        if let Err(err) = res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        if dest_path.exists() {
            let _ = std::fs::remove_file(dest_path);
        }
        std::fs::rename(&tmp_path, dest_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("保存更新包失败: {e}")
        })?;
        Ok(dest_path.to_path_buf())
    }

    /// Queries verified nodes then passes them cleanly to [`warmup_nearest_official_relay_nodes`].
    pub async fn list_official_relay_nodes(
        &self,
        access_token: &str,
    ) -> Result<(String, Vec<OfficialRelayNodeCert>), String> {
        #[derive(Deserialize)]
        struct RelayNodesBody {
            authority_pubkey_hex: String,
            nodes: Vec<OfficialRelayNodeCert>,
        }
        let url = format!("{}/v1/mesh/relay/nodes", self.base_url);
        let resp = self
            .send_resilient(|c| c.get(&url).bearer_auth(access_token))
            .await
            .map_err(|e| format!("list official relay nodes failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("list official relay nodes status {}", resp.status()));
        }
        let parsed = resp
            .json::<RelayNodesBody>()
            .await
            .map_err(|e| format!("invalid official relay list: {e}"))?;
        let now = now_epoch_ms();
        let verified: Vec<OfficialRelayNodeCert> = parsed
            .nodes
            .into_iter()
            .filter(|cert| cert.verify_with_authority_pubkey(&parsed.authority_pubkey_hex, now).is_ok())
            .collect();
        cache_official_relay_certs(
            &self.base_url,
            Some(&parsed.authority_pubkey_hex),
            verified.clone(),
        );
        Ok((parsed.authority_pubkey_hex, verified))
    }

    /// Asks `KuKu Cloud` `/v1/signal` to forward `SignalEnvelope::EphemeralSelfHostedBridge`
    /// purely in RAM to `target_device_id`. Uses the active persistent `/v1/signal` WebSocket
    /// whenever available (zero TLS cold-start), falling back cleanly to a one-shot socket.
    #[allow(clippy::too_many_arguments)]
    pub async fn bridge_via_self_hosted_signal(
        &self,
        access_token: &str,
        self_device_id: &str,
        _self_device_name: &str,
        _self_os: &str,
        target_device_id: &str,
        session_id: &str,
        relay_ws_url: &str,
        host_token: &str,
    ) -> Result<(), String> {
        if let Some(broker) = active_signal_broker(&self.base_url, access_token) {
            let (tx, rx) = oneshot::channel();
            if broker
                .send(SignalBrokerCmd::EphemeralBridge {
                    target_device_id: target_device_id.to_owned(),
                    session_id: session_id.to_owned(),
                    relay_ws_url: relay_ws_url.to_owned(),
                    host_token: host_token.to_owned(),
                    reply_tx: tx,
                })
                .is_ok()
                && let Ok(Ok(res)) =
                    tokio::time::timeout(Duration::from_millis(450), rx).await
                {
                    return res;
                }
        }

        let sig_url = http_base_to_ws_signal(&self.base_url);
        let (mut stream, _) = client_ws_connect(&sig_url, "/v1/signal")
            .await
            .map_err(|e| format!("signal connect failed: {e}"))?;
        let auth_msg = serde_json::to_string(&SignalEnvelope::AuthenticateSession {
            access_token: access_token.to_owned(),
            controller_device_id: self_device_id.to_owned(),
        })
        .map_err(|e| e.to_string())?;
        write_ws_frame(&mut stream, 0x1, auth_msg.as_bytes(), true)
            .await
            .map_err(|e| e.to_string())?;

        let bridge = serde_json::to_string(&SignalEnvelope::EphemeralSelfHostedBridge {
            target_device_id: target_device_id.to_owned(),
            session_id: session_id.to_owned(),
            relay_ws_url: relay_ws_url.to_owned(),
            host_token: host_token.to_owned(),
        })
        .map_err(|e| e.to_string())?;
        write_ws_frame(&mut stream, 0x1, bridge.as_bytes(), true)
            .await
            .map_err(|e| e.to_string())?;
        let _ = write_ws_frame(&mut stream, 0x8, &[], true).await;
        Ok(())
    }

    /// Sends a signaling `PunchHoleRequest` to retrieve host LAN + WAN addresses while opening
    /// stateful NAT pinholes on the target host.
    /// Reuses the live persistent `/v1/signal` tunnel (`~15-30ms`) whenever active before falling back,
    /// and enforces a per-`target_device_id` `8s` minimum cooldown (unless the local NIC fingerprint
    /// changed) so background P2P upgrade probes never spam `/v1/signal` or hammer the remote host.
    pub async fn request_punch_hole_addrs(
        &self,
        access_token: &str,
        self_device_id: &str,
        _self_device_name: &str,
        _self_os: &str,
        target_device_id: &str,
        controller_addrs: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let clean_target = target_device_id.trim();
        if clean_target.is_empty() {
            return Ok(Vec::new());
        }
        let mut nic_addrs = crate::discovery::detect_local_lan_ips(0);
        if let Some(stun_v4) = crate::preflight::cached_stun_public_ipv4() {
            nic_addrs.push(stun_v4.to_string());
        }
        let nic_fp = crate::discovery::compute_local_nic_fingerprint(&nic_addrs);
        if let PunchHoleCooldownDecision::Throttle { cached_addrs } =
            try_acquire_punch_hole_slot(clean_target, nic_fp, Instant::now())
        {
            return Ok(cached_addrs);
        }

        let session_id = uuid::Uuid::new_v4().to_string();
        if let Some(broker) = active_signal_broker(&self.base_url, access_token) {
            let (tx, rx) = oneshot::channel();
            if broker
                .send(SignalBrokerCmd::PunchHole {
                    target_device_id: clean_target.to_owned(),
                    session_id: session_id.clone(),
                    controller_addrs: controller_addrs.clone(),
                    reply_tx: tx,
                })
                .is_ok()
                && let Ok(Ok(res)) =
                    tokio::time::timeout(Duration::from_millis(650), rx).await
                {
                    if let Ok(ref addrs) = res {
                        record_punch_hole_response(clean_target, nic_fp, addrs);
                    }
                    return res;
                }
        }

        let sig_url = http_base_to_ws_signal(&self.base_url);
        let (mut stream, mut rx_buf) = client_ws_connect(&sig_url, "/v1/signal")
            .await
            .map_err(|e| format!("signal connect failed: {e}"))?;
        let auth_msg = serde_json::to_string(&SignalEnvelope::AuthenticateSession {
            access_token: access_token.to_owned(),
            controller_device_id: self_device_id.to_owned(),
        })
        .map_err(|e| e.to_string())?;
        write_ws_frame(&mut stream, 0x1, auth_msg.as_bytes(), true)
            .await
            .map_err(|e| e.to_string())?;

        let punch = serde_json::to_string(&SignalEnvelope::PunchHoleRequest {
            target_device_id: clean_target.to_owned(),
            session_id,
            controller_addrs,
        })
        .map_err(|e| e.to_string())?;
        write_ws_frame(&mut stream, 0x1, punch.as_bytes(), true)
            .await
            .map_err(|e| e.to_string())?;

        let mut chunk = [0u8; 4096];
        let res = tokio::time::timeout(Duration::from_millis(650), async {
            loop {
                while let Some(frame) = try_pop_ws_frame(&mut rx_buf).map_err(|e| e.to_string())? {
                    if let WsFrame::Text(t) = frame
                        && let Ok(env) = serde_json::from_str::<SignalEnvelope>(&t) {
                            match env {
                                SignalEnvelope::PunchHoleReady { host_addrs, .. } => {
                                    return Ok::<Vec<String>, String>(host_addrs);
                                }
                                SignalEnvelope::Error { message, .. } => {
                                    return Err(message);
                                }
                                _ => {}
                            }
                        }
                }
                let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Ok(Vec::new());
                }
                rx_buf.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .unwrap_or_else(|_| Ok(Vec::new()));
        let _ = write_ws_frame(&mut stream, 0x8, &[], true).await;
        if let Ok(ref addrs) = res {
            record_punch_hole_response(clean_target, nic_fp, addrs);
        }
        res
    }
}

const PUNCH_HOLE_MIN_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq, Eq)]
enum PunchHoleCooldownDecision {
    Allow,
    Throttle { cached_addrs: Vec<String> },
}

#[derive(Default)]
struct PunchHoleCooldownTable {
    entries: HashMap<String, (Instant, u64, Vec<String>)>,
}

impl PunchHoleCooldownTable {
    fn check_or_reserve(
        &mut self,
        target_device_id: &str,
        nic_fingerprint: u64,
        now: Instant,
    ) -> PunchHoleCooldownDecision {
        let key = target_device_id.trim();
        if key.is_empty() {
            return PunchHoleCooldownDecision::Throttle {
                cached_addrs: Vec::new(),
            };
        }
        if self.entries.len() >= 128 {
            self.entries
                .retain(|_, (ts, _, _)| now.saturating_duration_since(*ts) < Duration::from_secs(60));
        }
        if let Some((last_at, prev_fp, cached)) = self.entries.get(key)
            && *prev_fp == nic_fingerprint
            && now.saturating_duration_since(*last_at) < PUNCH_HOLE_MIN_INTERVAL
        {
            return PunchHoleCooldownDecision::Throttle {
                cached_addrs: cached.clone(),
            };
        }
        self.entries
            .insert(key.to_owned(), (now, nic_fingerprint, Vec::new()));
        PunchHoleCooldownDecision::Allow
    }

    fn record_response(&mut self, target_device_id: &str, nic_fingerprint: u64, addrs: &[String]) {
        if let Some((_, prev_fp, slot_addrs)) = self.entries.get_mut(target_device_id.trim())
            && *prev_fp == nic_fingerprint
        {
            *slot_addrs = addrs.to_vec();
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

static PUNCH_HOLE_COOLDOWN: OnceLock<std::sync::Mutex<PunchHoleCooldownTable>> = OnceLock::new();

fn try_acquire_punch_hole_slot(
    target_device_id: &str,
    nic_fingerprint: u64,
    now: Instant,
) -> PunchHoleCooldownDecision {
    let lock = PUNCH_HOLE_COOLDOWN.get_or_init(|| std::sync::Mutex::new(PunchHoleCooldownTable::default()));
    match lock.lock() {
        Ok(mut g) => g.check_or_reserve(target_device_id, nic_fingerprint, now),
        Err(_) => PunchHoleCooldownDecision::Allow,
    }
}

fn record_punch_hole_response(target_device_id: &str, nic_fingerprint: u64, addrs: &[String]) {
    if let Some(lock) = PUNCH_HOLE_COOLDOWN.get()
        && let Ok(mut g) = lock.lock()
    {
        g.record_response(target_device_id, nic_fingerprint, addrs);
    }
}

fn invalidate_punch_hole_cooldown_cache() {
    if let Some(lock) = PUNCH_HOLE_COOLDOWN.get()
        && let Ok(mut g) = lock.lock()
    {
        g.clear();
    }
}

fn parse_content_range_total(hdr: &str) -> Option<u64> {
    let total_part = hdr.trim().split('/').nth(1)?.trim();
    if total_part == "*" {
        return None;
    }
    total_part.parse::<u64>().ok().filter(|&n| n > 0)
}

fn compute_file_sha256_1mb(path: &std::path::Path) -> Result<(String, u64), String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("读取待校验更新包失败: {e}"))?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新包校验数据失败: {e}"))?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
        total += n as u64;
    }
    let digest = ctx.finish();
    let mut actual_hex = String::with_capacity(64);
    for b in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut actual_hex, "{b:02x}");
    }
    Ok((actual_hex, total))
}

fn write_slice_at_file(file: &std::fs::File, offset: u64, data: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
            .map_err(|e| format!("写入更新包分片失败: {e}"))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut cur = offset;
        let mut rem = data;
        while !rem.is_empty() {
            let n = file
                .seek_write(rem, cur)
                .map_err(|e| format!("写入更新包分片失败: {e}"))?;
            if n == 0 {
                return Err("写入更新包分片返回 0 字节".into());
            }
            cur += n as u64;
            rem = &rem[n..];
        }
        Ok(())
    }
}

async fn download_parallel_ranges_to_file(
    client: &reqwest::Client,
    url: &str,
    total_bytes: u64,
    tmp_path: &std::path::Path,
    on_progress: Arc<dyn Fn(u64, u64, u64) + Send + Sync>,
) -> Result<(), String> {
    const RANGE_WORKERS: u64 = 4;
    const FLUSH_CHUNK_BYTES: usize = 256 * 1024;

    let tmp_init = tmp_path.to_path_buf();
    let shared_file = tokio::task::spawn_blocking(move || -> Result<Arc<std::fs::File>, String> {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_init)
            .map_err(|e| format!("创建临时更新包失败: {e}"))?;
        f.set_len(total_bytes)
            .map_err(|e| format!("预分配更新包空间失败: {e}"))?;
        Ok(Arc::new(f))
    })
    .await
    .map_err(|e| format!("预分配任务异常: {e}"))??;

    on_progress(0, total_bytes, 0);
    let downloaded = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let last_emit_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let started = Instant::now();
    let chunk_span = total_bytes.div_ceil(RANGE_WORKERS);

    let mut workers = tokio::task::JoinSet::new();
    for idx in 0..RANGE_WORKERS {
        let start = idx.saturating_mul(chunk_span);
        if start >= total_bytes {
            break;
        }
        let end = ((idx + 1).saturating_mul(chunk_span)).min(total_bytes) - 1;
        let expected_part_len = end - start + 1;
        let cli = client.clone();
        let target_url = url.to_owned();
        let file_ref = Arc::clone(&shared_file);
        let dl_ref = Arc::clone(&downloaded);
        let emit_ref = Arc::clone(&last_emit_ms);
        let prog_cb = Arc::clone(&on_progress);

        workers.spawn(async move {
            let mut resp = cli
                .get(&target_url)
                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .await
                .map_err(|e| format!("并发分片 #{idx} 请求失败: {e}"))?;
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                return Err(format!(
                    "并发分片 #{idx} 未返回 206 Partial Content (实际 {})",
                    resp.status()
                ));
            }
            let mut buf: Vec<u8> = Vec::with_capacity(FLUSH_CHUNK_BYTES + 65_536);
            let mut write_offset = start;
            let mut part_received = 0u64;

            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("读取并发分片 #{idx} 数据失败: {e}"))?
            {
                if chunk.is_empty() {
                    continue;
                }
                part_received = part_received.saturating_add(chunk.len() as u64);
                if part_received > expected_part_len {
                    return Err(format!("并发分片 #{idx} 超出预期字节边界"));
                }
                buf.extend_from_slice(&chunk);
                let cur_dl = dl_ref
                    .fetch_add(chunk.len() as u64, std::sync::atomic::Ordering::Relaxed)
                    .saturating_add(chunk.len() as u64);

                let elapsed_ms = started.elapsed().as_millis() as u64;
                let prev_ms = emit_ref.load(std::sync::atomic::Ordering::Relaxed);
                if elapsed_ms.saturating_sub(prev_ms) >= 80
                    && emit_ref
                        .compare_exchange(
                            prev_ms,
                            elapsed_ms,
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    let speed_bps = (cur_dl.saturating_mul(1000)).checked_div(elapsed_ms).unwrap_or(0);
                    prog_cb(cur_dl.min(total_bytes), total_bytes, speed_bps);
                }

                if buf.len() >= FLUSH_CHUNK_BYTES {
                    let to_write =
                        std::mem::replace(&mut buf, Vec::with_capacity(FLUSH_CHUNK_BYTES + 65_536));
                    let off = write_offset;
                    write_offset += to_write.len() as u64;
                    let f_clone = Arc::clone(&file_ref);
                    tokio::task::spawn_blocking(move || write_slice_at_file(&f_clone, off, &to_write))
                        .await
                        .map_err(|e| format!("分片落盘线程异常: {e}"))??;
                }
            }

            if !buf.is_empty() {
                let off = write_offset;
                let f_clone = Arc::clone(&file_ref);
                tokio::task::spawn_blocking(move || write_slice_at_file(&f_clone, off, &buf))
                    .await
                    .map_err(|e| format!("分片尾块落盘线程异常: {e}"))??;
            }
            if part_received != expected_part_len {
                return Err(format!(
                    "并发分片 #{idx} 字节不完整 ({part_received}/{expected_part_len})"
                ));
            }
            Ok::<(), String>(())
        });
    }

    while let Some(res) = workers.join_next().await {
        match res {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                workers.abort_all();
                return Err(err);
            }
            Err(join_err) => {
                workers.abort_all();
                return Err(format!("并发下载工作协程异常: {join_err}"));
            }
        }
    }

    tokio::task::spawn_blocking(move || {
        let _ = shared_file.sync_data();
    })
    .await
    .map_err(|e| format!("同步更新包磁盘缓存失败: {e}"))?;

    let elapsed_ms = started.elapsed().as_millis().max(1) as u64;
    let final_speed = total_bytes.saturating_mul(1000) / elapsed_ms;
    on_progress(total_bytes, total_bytes, final_speed);
    Ok(())
}

async fn stream_single_response_to_file(
    mut resp: reqwest::Response,
    tmp_path: &std::path::Path,
    expected_sha256: &str,
    on_progress: Arc<dyn Fn(u64, u64, u64) + Send + Sync>,
) -> Result<(), String> {
    const FLUSH_CHUNK_BYTES: usize = 256 * 1024;
    let total_bytes = resp.content_length().unwrap_or(0);
    let tmp_init = tmp_path.to_path_buf();
    let writer = tokio::task::spawn_blocking(
        move || -> Result<Arc<std::sync::Mutex<std::fs::File>>, String> {
            let f = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_init)
                .map_err(|e| format!("创建临时更新包失败: {e}"))?;
            Ok(Arc::new(std::sync::Mutex::new(f)))
        },
    )
    .await
    .map_err(|e| format!("创建文件线程异常: {e}"))??;

    on_progress(0, total_bytes, 0);
    let mut sha_ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf: Vec<u8> = Vec::with_capacity(FLUSH_CHUNK_BYTES + 65_536);
    let mut downloaded = 0u64;
    let started = Instant::now();
    let mut last_emit_ms = 0u64;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("流式读取更新包中断: {e}"))?
    {
        if chunk.is_empty() {
            continue;
        }
        sha_ctx.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        buf.extend_from_slice(&chunk);

        let elapsed_ms = started.elapsed().as_millis() as u64;
        if elapsed_ms.saturating_sub(last_emit_ms) >= 80 {
            last_emit_ms = elapsed_ms;
            let speed_bps = downloaded.saturating_mul(1000).checked_div(elapsed_ms).unwrap_or(0);
            on_progress(downloaded, total_bytes.max(downloaded), speed_bps);
        }

        if buf.len() >= FLUSH_CHUNK_BYTES {
            let to_write =
                std::mem::replace(&mut buf, Vec::with_capacity(FLUSH_CHUNK_BYTES + 65_536));
            let w_ref = Arc::clone(&writer);
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                use std::io::Write;
                let mut g = w_ref
                    .lock()
                    .map_err(|_| "更新包文件写入锁异常".to_owned())?;
                g.write_all(&to_write)
                    .map_err(|e| format!("流式写入更新包失败: {e}"))
            })
            .await
            .map_err(|e| format!("流式写入线程异常: {e}"))??;
        }
    }

    let tail = buf;
    let w_ref = Arc::clone(&writer);
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        use std::io::Write;
        let mut g = w_ref
            .lock()
            .map_err(|_| "更新包文件写入锁异常".to_owned())?;
        if !tail.is_empty() {
            g.write_all(&tail)
                .map_err(|e| format!("流式写入更新包尾块失败: {e}"))?;
        }
        g.flush()
            .map_err(|e| format!("刷新更新包文件缓冲失败: {e}"))?;
        let _ = g.sync_data();
        Ok(())
    })
    .await
    .map_err(|e| format!("刷新更新包线程异常: {e}"))??;

    if downloaded < 128 {
        return Err("下载的更新包体积异常过小".into());
    }
    let digest = sha_ctx.finish();
    let mut actual_hex = String::with_capacity(64);
    for b in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut actual_hex, "{b:02x}");
    }
    if expected_sha256.len() == 64 && actual_hex != expected_sha256 {
        return Err(format!(
            "更新包 SHA-256 完整性校验未通过 (期望 {expected_sha256}, 实际 {actual_hex})"
        ));
    }
    let elapsed_ms = started.elapsed().as_millis().max(1) as u64;
    let final_speed = downloaded.saturating_mul(1000) / elapsed_ms;
    on_progress(downloaded, total_bytes.max(downloaded), final_speed);
    Ok(())
}

async fn verify_self_hosted_pubkey_if_pinned(sh: &SelfHostedRelayNode) -> Result<(), String> {
    let Some(ref expected) = sh.server_pubkey_hex else {
        return Ok(());
    };
    let clean_expected = expected.trim().to_ascii_lowercase();
    if clean_expected.is_empty() {
        return Ok(());
    }
    let http_base = sh
        .ws_url
        .trim()
        .trim_end_matches('/')
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let cache = SELF_HOSTED_PUBKEY_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, ref pin_hex, ts)) = *guard
            && base == &http_base
                && pin_hex == &clean_expected
                && ts.elapsed() < Duration::from_secs(60)
            {
                return Ok(());
            }
    let mut req = shared_http_client()
        .get(format!("{http_base}/v1/rendezvous/whoami"))
        .timeout(Duration::from_millis(2500));
    if let Some(tok) = sh.access_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header("x-kuku-relay-key", tok);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("self-hosted relay pubkey check failed: {e}"))?;
    let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let got = body["node_pubkey_hex"]
        .as_str()
        .or_else(|| body["server_pubkey_hex"].as_str())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if got != clean_expected {
        return Err(format!(
            "self-hosted relay public key mismatch (expected {clean_expected}, got {got})"
        ));
    }
    if let Ok(mut guard) = cache.write() {
        *guard = Some((http_base, clean_expected, Instant::now()));
    }
    Ok(())
}

/// Measures direct (`no_proxy`) HTTP/HTTPS round-trip latency (ms) to a `kuku-relay` node
/// (`ws://` or `wss://`), bypassing system HTTP/SOCKS proxies so overseas proxies never distort
/// domestic vs international edge RTT ranking.
pub async fn measure_relay_rtt_ms(ws_url: &str) -> Option<u32> {
    let trimmed = ws_url.trim().trim_end_matches('/');
    let http_base = if let Some(rest) = trimmed.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        format!("http://{trimmed}")
    };
    let client = direct_http_client();
    let t0 = Instant::now();
    let ping_url = format!("{http_base}/v1/diag/ping?ts={}", now_epoch_ms());
    let resp = client
        .get(ping_url)
        .timeout(Duration::from_millis(450))
        .send()
        .await
        .ok()?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        let t1 = Instant::now();
        let fallback = client
            .get(format!("{http_base}/healthz"))
            .timeout(Duration::from_millis(450))
            .send()
            .await
            .ok()?;
        if !fallback.status().is_success() {
            return None;
        }
        return Some(t1.elapsed().as_millis().min(u32::MAX as u128) as u32);
    }
    if !resp.status().is_success() {
        return None;
    }
    Some(t0.elapsed().as_millis().min(u32::MAX as u128) as u32)
}

static NEAREST_RELAY_EMPTY_CACHE: OnceLock<RwLock<Option<(String, Instant)>>> = OnceLock::new();

/// Pre-probes a list of verified Official Relay certificates concurrently in the background
/// so `select_nearest_official_relay_node` hits `NEAREST_RELAY_CACHE` in 0ms when needed.
pub async fn warmup_nearest_official_relay_nodes(
    base_url: &str,
    certs: Vec<OfficialRelayNodeCert>,
) {
    let clean_base = base_url.trim().trim_end_matches('/').to_owned();
    if certs.is_empty() {
        if let Ok(mut g) = NEAREST_RELAY_EMPTY_CACHE
            .get_or_init(|| RwLock::new(None))
            .write()
        {
            *g = Some((clean_base, Instant::now()));
        }
        return;
    }
    let cache = NEAREST_RELAY_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, _, _, ts)) = *guard
            && base == &clean_base && ts.elapsed() < Duration::from_secs(90) {
                return;
            }
    let mut probes = tokio::task::JoinSet::new();
    for cert in certs {
        probes.spawn(async move {
            let rtt = measure_relay_rtt_ms(&cert.ws_url).await?;
            Some((cert, rtt))
        });
    }
    let mut best: Option<(OfficialRelayNodeCert, u32)> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            res = probes.join_next() => {
                let Some(res) = res else { break; };
                if let Ok(Some((cert, rtt))) = res
                    && best.as_ref().is_none_or(|(_, b)| rtt < *b) {
                        best = Some((cert, rtt));
                    }
            }
        }
    }
    probes.abort_all();
    if let Some((cert, rtt)) = best
        && let Ok(mut guard) = cache.write() {
            *guard = Some((clean_base, cert, rtt, Instant::now()));
        }
}

/// Fetches all verified official relay nodes from `KuKu Cloud`, probes them concurrently (cached 120s),
/// and returns the lowest-latency (nearest) reachable node alongside its measured RTT in milliseconds.
pub async fn select_nearest_official_relay_node(
    cloud: &CloudClient,
    access_token: &str,
) -> Option<(OfficialRelayNodeCert, u32)> {
    let cache = NEAREST_RELAY_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, ref cert, rtt, ts)) = *guard
            && base == &cloud.base_url && ts.elapsed() < Duration::from_secs(120) {
                return Some((cert.clone(), rtt));
            }
    if let Ok(guard) = NEAREST_RELAY_EMPTY_CACHE
        .get_or_init(|| RwLock::new(None))
        .read()
        && let Some((ref base, ts)) = *guard
            && base == &cloud.base_url && ts.elapsed() < Duration::from_secs(60) {
                return None;
            }
    let (_auth, certs) = cloud.list_official_relay_nodes(access_token).await.ok()?;
    if certs.is_empty() {
        if let Ok(mut guard) = NEAREST_RELAY_EMPTY_CACHE
            .get_or_init(|| RwLock::new(None))
            .write()
        {
            *guard = Some((cloud.base_url.clone(), Instant::now()));
        }
        return None;
    }
    let mut probes = tokio::task::JoinSet::new();
    for cert in certs {
        probes.spawn(async move {
            let rtt = measure_relay_rtt_ms(&cert.ws_url).await?;
            Some((cert, rtt))
        });
    }
    let mut best: Option<(OfficialRelayNodeCert, u32)> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            res = probes.join_next() => {
                let Some(res) = res else {
                    break;
                };
                if let Ok(Some((cert, rtt))) = res {
                    let is_better = best.as_ref().is_none_or(|(_, b_rtt)| rtt < *b_rtt);
                    if is_better {
                        best = Some((cert, rtt));
                    }
                    // If a healthy sub-50ms node responded, wait at most 60ms for any closer peer rather than
                    // blocking on dead/cross-ocean endpoints for the entire deadline.
                    if let Some((_, b_rtt)) = best.as_ref()
                        && *b_rtt < 50 {
                            let short_grace = tokio::time::sleep(Duration::from_millis(60));
                            tokio::pin!(short_grace);
                            loop {
                                tokio::select! {
                                    _ = &mut short_grace => break,
                                    extra = probes.join_next() => {
                                        let Some(extra) = extra else { break; };
                                        if let Ok(Some((c2, r2))) = extra
                                            && best.as_ref().is_none_or(|(_, b)| r2 < *b) {
                                                best = Some((c2, r2));
                                            }
                                    }
                                }
                            }
                            break;
                        }
                }
            }
        }
    }
    probes.abort_all();
    if let Some((ref cert, rtt)) = best
        && let Ok(mut guard) = cache.write() {
            *guard = Some((cloud.base_url.clone(), cert.clone(), rtt, Instant::now()));
        }
    best
}

#[allow(clippy::too_many_arguments)]
async fn connect_via_relay_paths_probe(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    target_device_id: &str,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
    preferred_official_node_id: Option<&str>,
) -> Result<(crate::client::KrpProbeStage, TransportPathKind), String> {
    Box::pin(connect_via_relay_paths_probe_unboxed(
        cloud,
        access_token,
        self_user_id,
        self_device_id,
        self_device_name,
        self_os,
        target_device_id,
        security_pin,
        preferred_self_hosted,
        preferred_official_node_id,
    ))
    .await
}

struct RelayMeterDropGuard {
    sid: String,
    role: &'static str,
    defused: bool,
}

impl RelayMeterDropGuard {
    fn new(sid: String, role: &'static str) -> Self {
        Self {
            sid,
            role,
            defused: false,
        }
    }

    fn defuse(&mut self) {
        self.defused = true;
    }
}

impl Drop for RelayMeterDropGuard {
    fn drop(&mut self) {
        if !self.defused {
            crate::ws::remove_relay_byte_meter(&self.sid, self.role);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect_via_relay_paths_probe_unboxed(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    target_device_id: &str,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
    preferred_official_node_id: Option<&str>,
) -> Result<(crate::client::KrpProbeStage, TransportPathKind), String> {
    if !self_device_id.trim().is_empty() && self_device_id.trim() == target_device_id.trim() {
        return Err("self_connection_forbidden: 不能远程连接本机自身".into());
    }
    // Customer Self-Hosted Relay path (optional Ed25519 pubkey pinning; zero-login Peer ID standby or Cloud signal bridge)
    if let Some(sh) = preferred_self_hosted {
        let self_hosted_res: Result<(crate::client::KrpProbeStage, TransportPathKind), String> =
            async {
                let room_token =
                    kuku_proto::validate_self_hosted_access_key(sh.access_token.as_deref())?;
                verify_self_hosted_pubkey_if_pinned(sh).await?;
                let (relay_ws_url, effective_uid) =
                    if let (Some(c), Some(tok)) = (cloud, access_token.filter(|s| !s.trim().is_empty())) {
                        let session_id = uuid::Uuid::new_v4().to_string();
                        let url = format!("{}/v1/relay/{session_id}", sh.ws_url.trim_end_matches('/'));
                        match c
                            .bridge_via_self_hosted_signal(
                                tok,
                                self_device_id,
                                self_device_name,
                                self_os,
                                target_device_id,
                                &session_id,
                                &url,
                                &room_token,
                            )
                            .await
                        {
                            Ok(()) => (url, self_user_id.map(str::to_owned)),
                            Err(sig_err) => {
                                if let Some(peer_room) =
                                    lookup_self_hosted_peer_room(&sh.ws_url, target_device_id)
                                        .filter(|r| !r.is_empty())
                                {
                                    let fb_url = format!(
                                        "{}/v1/relay/{peer_room}",
                                        sh.ws_url.trim_end_matches('/')
                                    );
                                    (fb_url, self_user_id.map(str::to_owned))
                                } else {
                                    return Err(format!(
                                        "self-hosted signal bridge failed ({sig_err}); skipping empty ephemeral room"
                                    ));
                                }
                            }
                        }
                    } else {
                        let peer_room = lookup_self_hosted_peer_room(&sh.ws_url, target_device_id)
                            .filter(|r| !r.is_empty())
                            .unwrap_or_else(|| derive_peer_code(target_device_id));
                        let url = format!("{}/v1/relay/{peer_room}", sh.ws_url.trim_end_matches('/'));
                        let scope_uid = self_user_id
                            .map(str::to_owned)
                            .unwrap_or_else(|| private_node_scope_id(sh.access_token.as_deref()));
                        (url, Some(scope_uid))
                    };
                let encoded_token = percent_encode(&room_token);
                let ctrl_url = format!("{relay_ws_url}?role=controller&token={encoded_token}");
                let stage = crate::client::KrpRemoteClient::connect_probe_via_relay_with_account(
                    &ctrl_url,
                    TransportPathKind::SelfHostedRelay,
                    self_device_name,
                    self_os,
                    security_pin.clone(),
                    access_token.map(str::to_owned),
                    effective_uid,
                )
                .await?;
                Ok((stage, TransportPathKind::SelfHostedRelay))
            }
            .await;
        match self_hosted_res {
            Ok(ok) => return Ok(ok),
            Err(err) => {
                let has_cloud = cloud.is_some()
                    && access_token.is_some_and(|s| !s.trim().is_empty());
                if !has_cloud || is_terminal_host_auth_error(&err) {
                    return Err(err);
                }
                tracing::warn!(error = %err, "self-hosted relay unavailable; falling back to Official Relay");
            }
        }
    }

    // Load-balanced + RTT-aware Official Managed Rust Relay with automatic 1-shot failover
    let (Some(c), Some(tok)) = (cloud, access_token.filter(|s| !s.trim().is_empty())) else {
        return Err("direct P2P unreachable and no Cloud session or self-hosted relay configured".into());
    };
    let explicit_node = preferred_official_node_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let rtts: Vec<RelayNodeRttProbe> = if explicit_node.is_none() {
        let cached = peek_or_warm_official_relay_rtts(c, tok);
        if !cached.is_empty() {
            cached
        } else {
            // Cold-start guard: never send an empty RTT vector that could route a domestic user
            // onto a 500ms+ overseas node; run a bounded 280ms fast probe with sub-45ms early exit!
            probe_official_relay_rtts_fast(c, tok).await
        }
    } else {
        Vec::new()
    };

    let mut exclude_ids: Vec<String> = Vec::new();
    let mut next_standby_hint: Option<String> = None;
    let mut last_err = String::new();
    let max_attempts = if explicit_node.is_some() { 1 } else { 3 };
    for _attempt in 0..max_attempts {
        let pref_for_attempt = explicit_node.or(next_standby_hint.as_deref());
        let ticket = c
            .open_relay_session_smart_with_controller(
                tok,
                Some(self_device_id),
                Some(self_device_name),
                Some(self_os),
                target_device_id,
                pref_for_attempt,
                &rtts,
                &exclude_ids,
            )
            .await?;
        if !ticket.standby_candidates.is_empty() {
            next_standby_hint = ticket
                .standby_candidates
                .iter()
                .find(|cand| !exclude_ids.contains(&cand.node_id))
                .map(|cand| cand.node_id.clone());
            cache_standby_official_relay_candidates(&c.base_url, ticket.standby_candidates.clone());
        } else {
            next_standby_hint = None;
        }
        let cloud_is_local = c.base_url.contains("127.0.0.1")
            || c.base_url.contains("localhost")
            || c.base_url.contains("[::1]");
        let ctrl_ws_url = ticket.controller_ws_url();
        if !cloud_is_local {
            if is_ssrf_internal_ws_target(&ctrl_ws_url, false) {
                last_err = "blocked unsafe non-global relay target".to_owned();
                if let Some(failed_id) = ticket.relay_node_id {
                    tracing::warn!(node_id = %failed_id, "blocked internal SSRF relay target; failing over to next candidate");
                    exclude_ids.push(failed_id);
                    continue;
                }
                break;
            }
            crate::ws::mark_public_wan_relay_target(&ctrl_ws_url);
        }
        let ctrl_meter = crate::ws::get_or_create_relay_byte_meter(&ticket.session_id, "controller");
        let mut meter_guard = RelayMeterDropGuard::new(ticket.session_id.clone(), "controller");
        match crate::client::KrpRemoteClient::connect_probe_via_relay_with_account(
            &ctrl_ws_url,
            TransportPathKind::OfficialRelay,
            self_device_name,
            self_os,
            security_pin.clone(),
            Some(tok.to_owned()),
            self_user_id.map(str::to_owned),
        )
        .await
        {
            Ok(stage) => {
                meter_guard.defuse();
                spawn_controller_relay_receipt_reporter(
                    c.clone(),
                    tok.to_owned(),
                    ticket.session_id.clone(),
                    ctrl_meter,
                );
                return Ok((stage, TransportPathKind::OfficialRelay));
            }
            Err(err) => {
                drop(meter_guard);
                if is_terminal_host_auth_error(&err) {
                    return Err(err);
                }
                last_err = err;
                if let Some(failed_id) = ticket.relay_node_id {
                    tracing::warn!(node_id = %failed_id, error = %last_err, "official relay node connect failed; failing over to next candidate");
                    exclude_ids.push(failed_id);
                } else {
                    break;
                }
            }
        }
    }
    Err(last_err)
}

#[allow(clippy::type_complexity)]
static RELAY_RTT_TABLE_CACHE: OnceLock<
    RwLock<Option<(String, Vec<RelayNodeRttProbe>, Instant)>>,
> = OnceLock::new();

/// Non-blocking 0ms RTT table lookup for instant cold connections: returns cached RTT probes if
/// warm (<180s), or returns empty immediately while refreshing the RTT cache in the background.
pub fn peek_or_warm_official_relay_rtts(
    cloud: &CloudClient,
    access_token: &str,
) -> Vec<RelayNodeRttProbe> {
    let cache = RELAY_RTT_TABLE_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, ref list, ts)) = *guard
            && base == &cloud.base_url && ts.elapsed() < Duration::from_secs(180) {
                return list.clone();
            }
    let c_bg = cloud.clone();
    let tok_bg = access_token.to_owned();
    crate::spawn_detached("kuku-relay-rtt-warm", async move {
        let _ = probe_official_relay_rtts(&c_bg, &tok_bg).await;
    });
    Vec::new()
}

///Caches a ranked list of verified Official Relay certificates for fast zero-RTT failover.
pub fn cache_standby_official_relay_candidates(base_url: &str, certs: Vec<OfficialRelayNodeCert>) {
    if certs.is_empty() {
        return;
    }
    let clean_base = base_url.trim().trim_end_matches('/').to_owned();
    crate::spawn_detached("kuku-standby-relay-warm", async move {
        warmup_nearest_official_relay_nodes(&clean_base, certs).await;
    });
}

/// Probes all verified Official Relay nodes in parallel (450ms budget, 120s cache) using both
/// stateless 0-RTT `UDP_PKT_EDGE_ECHO_REQ` (real UDP media path RTT + NAT discovery) and HTTP
/// `/healthz` fallback so `KuKu Cloud` assigns the genuinely fastest media edge node.
pub async fn probe_official_relay_rtts(
    cloud: &CloudClient,
    access_token: &str,
) -> Vec<RelayNodeRttProbe> {
    Box::pin(probe_official_relay_rtts_unboxed(cloud, access_token)).await
}

async fn probe_official_relay_rtts_unboxed(
    cloud: &CloudClient,
    access_token: &str,
) -> Vec<RelayNodeRttProbe> {
    let cache = RELAY_RTT_TABLE_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, ref list, ts)) = *guard
            && base == &cloud.base_url && ts.elapsed() < Duration::from_secs(120) {
                return list.clone();
            }
    let certs = match cached_official_relay_certs(&cloud.base_url, Duration::from_secs(300)) {
        Some(cached) => cached,
        None => {
            let Ok((_auth, fetched)) = cloud.list_official_relay_nodes(access_token).await else {
                return Vec::new();
            };
            fetched
        }
    };
    if certs.is_empty() {
        if let Ok(mut guard) = cache.write() {
            *guard = Some((cloud.base_url.clone(), Vec::new(), Instant::now()));
        }
        return Vec::new();
    }
    let ws_urls: Vec<String> = certs.iter().map(|c| c.ws_url.clone()).collect();
    let udp_echo_fut =
        crate::preflight::probe_multi_edge_udp_and_nat(&ws_urls, Duration::from_millis(140));
    let mut probes = tokio::task::JoinSet::new();
    for cert in certs.clone() {
        probes.spawn(async move {
            let rtt = measure_relay_rtt_ms(&cert.ws_url).await?;
            Some(RelayNodeRttProbe {
                node_id: cert.node_id,
                rtt_ms: rtt,
            })
        });
    }
    let (udp_rtts, _nat_kind) = udp_echo_fut.await;
    let mut out = Vec::new();
    for (url, urtt) in udp_rtts {
        if let Some(c) = certs.iter().find(|c| c.ws_url == url) {
            out.push(RelayNodeRttProbe {
                node_id: c.node_id.clone(),
                rtt_ms: urtt,
            });
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(320);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            res = probes.join_next() => {
                let Some(res) = res else { break; };
                if let Ok(Some(probe)) = res {
                    if let Some(existing) = out.iter_mut().find(|p| p.node_id == probe.node_id) {
                        existing.rtt_ms = existing.rtt_ms.min(probe.rtt_ms);
                    } else {
                        out.push(probe);
                    }
                }
            }
        }
    }
    probes.abort_all();
    out.sort_by_key(|p| p.rtt_ms);
    if !out.is_empty()
        && let Ok(mut guard) = cache.write() {
            *guard = Some((cloud.base_url.clone(), out.clone(), Instant::now()));
        }
    out
}

/// Fast cold-start Official Relay RTT probe (`<= 280ms` total budget, exits immediately once `>= 2`
/// sub-45ms regional edge nodes reply) so even the very first session routes to the nearest node.
async fn probe_official_relay_rtts_fast(
    cloud: &CloudClient,
    access_token: &str,
) -> Vec<RelayNodeRttProbe> {
    Box::pin(probe_official_relay_rtts_fast_unboxed(cloud, access_token)).await
}

async fn probe_official_relay_rtts_fast_unboxed(
    cloud: &CloudClient,
    access_token: &str,
) -> Vec<RelayNodeRttProbe> {
    let cache = RELAY_RTT_TABLE_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref base, ref list, ts)) = *guard
            && base == &cloud.base_url && !list.is_empty() && ts.elapsed() < Duration::from_secs(180) {
                return list.clone();
            }
    let certs = match cached_official_relay_certs(&cloud.base_url, Duration::from_secs(300)) {
        Some(cached) => cached,
        None => {
            let Ok(Ok((_auth, fetched))) = tokio::time::timeout(
                Duration::from_millis(1400),
                cloud.list_official_relay_nodes(access_token),
            )
            .await
            else {
                return Vec::new();
            };
            fetched
        }
    };
    if certs.is_empty() {
        return Vec::new();
    }
    let ws_urls: Vec<String> = certs.iter().map(|c| c.ws_url.clone()).collect();
    let udp_echo_fut =
        crate::preflight::probe_multi_edge_udp_and_nat(&ws_urls, Duration::from_millis(85));
    let mut probes = tokio::task::JoinSet::new();
    for cert in certs.clone() {
        probes.spawn(async move {
            let rtt = measure_relay_rtt_ms(&cert.ws_url).await?;
            Some(RelayNodeRttProbe {
                node_id: cert.node_id,
                rtt_ms: rtt,
            })
        });
    }
    let (udp_rtts, _nat_kind) = udp_echo_fut.await;
    let mut out = Vec::new();
    for (url, urtt) in udp_rtts {
        if let Some(c) = certs.iter().find(|c| c.ws_url == url) {
            out.push(RelayNodeRttProbe {
                node_id: c.node_id.clone(),
                rtt_ms: urtt,
            });
        }
    }
    let mut fast_domestic_grace: Option<tokio::time::Instant> =
        if out.iter().any(|p| p.rtt_ms <= 55) {
            Some(tokio::time::Instant::now() + Duration::from_millis(45))
        } else {
            None
        };
    let hard_deadline = tokio::time::Instant::now() + Duration::from_millis(240);
    loop {
        let cur_deadline = fast_domestic_grace.unwrap_or(hard_deadline).min(hard_deadline);
        tokio::select! {
            _ = tokio::time::sleep_until(cur_deadline) => break,
            res = probes.join_next() => {
                let Some(res) = res else { break; };
                if let Ok(Some(probe)) = res {
                    let is_fast = probe.rtt_ms <= 55;
                    if let Some(existing) = out.iter_mut().find(|p| p.node_id == probe.node_id) {
                        existing.rtt_ms = existing.rtt_ms.min(probe.rtt_ms);
                    } else {
                        out.push(probe);
                    }
                    if out.len() >= certs.len() {
                        break;
                    }
                    if is_fast && fast_domestic_grace.is_none() {
                        fast_domestic_grace =
                            Some(tokio::time::Instant::now() + Duration::from_millis(45));
                    }
                }
            }
        }
    }
    probes.abort_all();
    out.sort_by_key(|p| p.rtt_ms);
    if !out.is_empty()
        && let Ok(mut guard) = cache.write() {
            *guard = Some((cloud.base_url.clone(), out.clone(), Instant::now()));
        }
    out
}

/// Connects to a target `MeshNodeSummary` using strict same-account isolation & Direct-P2P priority:
/// 0. Rejects cross-account targets (`self_user_id != Some(node.user_id)`).
/// 1. Starts known `lan_addrs`/`wan_addrs` TCP dials IMMEDIATELY at t=0ms while concurrently querying
///    WAN punch-hole candidates -> `TransportPathKind::DirectP2p` (`0 B` relay).
/// 2. After a brief P2P head-start (or immediately if direct dials fail fast), races Relay
///    (Self-Hosted `kuku-relay` or nearest Official Relay) concurrently with any remaining P2P probes.
///
/// Silently probes ONLY Direct P2P paths (same-subnet physical-NIC LAN, UDP LAN beacon, Global IPv6,
/// CGNAT/SD-WAN, and STUN/TCP WAN hole-punching) WITHOUT touching any Relay servers.
/// Used to silently upgrade live Relay sessions to zero-cost Direct P2P / LAN whenever a direct route opens!
#[allow(clippy::too_many_arguments)]
pub async fn probe_direct_p2p_only(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    node: &MeshNodeSummary,
    security_pin: Option<String>,
) -> Result<Arc<crate::client::KrpRemoteClient>, String> {
    probe_direct_p2p_only_with_self_hosted(
        cloud,
        access_token,
        self_user_id,
        self_device_id,
        self_device_name,
        self_os,
        node,
        security_pin,
        None,
    )
    .await
}

/// Silently probes ONLY Direct P2P paths (`LAN`, `IPv6`, `CGNAT`, and `STUN` + Cloud OR Self-Hosted
/// `kuku-relay` `/v1/self-hosted/punch` NAT hole-punching) WITHOUT opening any Relay session.
#[allow(clippy::too_many_arguments)]
pub async fn probe_direct_p2p_only_with_self_hosted(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    node: &MeshNodeSummary,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
) -> Result<Arc<crate::client::KrpRemoteClient>, String> {
    let cloud_c = cloud.cloned();
    let tok_c = access_token.map(str::to_owned);
    let uid_c = self_user_id.map(str::to_owned);
    let did_c = self_device_id.to_owned();
    let dname_c = self_device_name.to_owned();
    let os_c = self_os.to_owned();
    let node_c = node.clone();
    let sh_c = preferred_self_hosted.cloned();

    Box::pin(async move {
        let res = tokio::time::timeout(
            Duration::from_millis(2800),
            smart_connect_mesh_node_internal(
                cloud_c.as_ref(),
                tok_c.as_deref(),
                uid_c.as_deref(),
                &did_c,
                &dname_c,
                &os_c,
                &node_c,
                security_pin,
                sh_c.as_ref(),
                None,
                true,
            ),
        )
        .await
        .map_err(|_| "direct P2P probe timed out".to_owned())??;
        maybe_spawn_p2p_session_telemetry(
            cloud_c.as_ref(),
            tok_c.as_deref(),
            &did_c,
            &dname_c,
            &os_c,
            &node_c.device_id,
            &res.0,
            res.1,
        );
        Ok(res.0)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn smart_connect_mesh_node(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    node: &MeshNodeSummary,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
    preferred_official_node_id: Option<&str>,
) -> Result<(Arc<crate::client::KrpRemoteClient>, TransportPathKind), String> {
    let res = smart_connect_mesh_node_internal(
        cloud,
        access_token,
        self_user_id,
        self_device_id,
        self_device_name,
        self_os,
        node,
        security_pin,
        preferred_self_hosted,
        preferred_official_node_id,
        false,
    )
    .await?;
    maybe_spawn_p2p_session_telemetry(
        cloud,
        access_token,
        self_device_id,
        self_device_name,
        self_os,
        &node.device_id,
        &res.0,
        res.1,
    );
    Ok(res)
}

/// Fire-and-forget connection duration reporter for Direct P2P (`LAN` / `IPv6` / `WAN P2P`) sessions
/// so the user's Control Center Usage Logs (`/console/logs`) accurately displays P2P session start/end/duration.
/// Contains ZERO billing or quota logic.
#[allow(clippy::too_many_arguments)]
fn maybe_spawn_p2p_session_telemetry(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    controller_device_id: &str,
    controller_device_name: &str,
    controller_os: &str,
    target_device_id: &str,
    client: &Arc<crate::client::KrpRemoteClient>,
    kind: TransportPathKind,
) {
    if kind != TransportPathKind::DirectP2p {
        return;
    }
    let (Some(c), Some(tok)) = (
        cloud.cloned(),
        access_token.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
    ) else {
        return;
    };
    let ctrl_id = controller_device_id.trim().to_owned();
    let ctrl_name = controller_device_name.trim().to_owned();
    let ctrl_os = controller_os.trim().to_owned();
    let target_id = target_device_id.trim().to_owned();
    let addr = client.addr.clone();
    let peer_kind = if crate::discovery::is_endpoint_on_local_lan(&addr, client.via_relay) {
        "lan"
    } else if addr.starts_with('[') {
        "ipv6"
    } else if addr
        .strip_prefix("udp://")
        .unwrap_or(addr.as_str())
        .parse::<std::net::SocketAddr>()
        .ok()
        .is_some_and(|sa| match sa.ip() {
            std::net::IpAddr::V4(v4) => crate::discovery::is_cgnat_or_sdwan_ipv4(v4),
            std::net::IpAddr::V6(_) => false,
        })
    {
        "sdwan"
    } else {
        "wan_p2p"
    };

    let sid = format!("p2p-{}", uuid::Uuid::new_v4());
    let mut dead_rx = client.subscribe_disconnect();
    let started = Instant::now();
    tokio::spawn(async move {
        let send_ev = |ev: &'static str, dur_secs: u64| {
            let base = c.base_url.clone();
            let hc = c.http.clone();
            let t = tok.clone();
            let s = sid.clone();
            let cid = ctrl_id.clone();
            let cname = ctrl_name.clone();
            let cos = ctrl_os.clone();
            let tid = target_id.clone();
            async move {
                let _ = hc
                    .post(format!("{base}/v1/mesh/session-log"))
                    .bearer_auth(t)
                    .json(&serde_json::json!({
                        "sessionId": s,
                        "controllerDeviceId": cid,
                        "controllerDeviceName": cname,
                        "controllerOs": cos,
                        "targetDeviceId": tid,
                        "peerKind": peer_kind,
                        "event": ev,
                        "durationSecs": dur_secs,
                    }))
                    .send()
                    .await;
            }
        };
        send_ev("start", 0).await;
        let mut hb = tokio::time::interval(Duration::from_secs(30));
        hb.tick().await;
        loop {
            tokio::select! {
                _ = hb.tick() => {
                    if *dead_rx.borrow() {
                        break;
                    }
                    send_ev("heartbeat", started.elapsed().as_secs()).await;
                }
                changed = dead_rx.changed() => {
                    if changed.is_err() || *dead_rx.borrow() {
                        break;
                    }
                }
            }
        }
        send_ev("end", started.elapsed().as_secs()).await;
    });
}

#[allow(clippy::too_many_arguments)]
async fn smart_connect_mesh_node_internal(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    node: &MeshNodeSummary,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
    preferred_official_node_id: Option<&str>,
    direct_only: bool,
) -> Result<(Arc<crate::client::KrpRemoteClient>, TransportPathKind), String> {
    // Heap-box the dual-stack Direct-P2P + STUN hole-punch + Relay race state machine so
    // Tauri IPC commands (especially on Android's 1 MiB WebView IPC thread) stay tiny on stack.
    Box::pin(async move {
        let attempt_id = crate::client::current_connect_attempt_id().unwrap_or_else(|| {
            format!("att_{}", &uuid::Uuid::new_v4().simple().to_string()[..16])
        });
        let prior_pinned_pk = crate::e2ee::get_global_pinned_host_key(&node.device_id);
        let (client, kind) = crate::client::with_connect_attempt_id(
            attempt_id,
            with_expected_target_host_id(
                node.device_id.clone(),
                smart_connect_mesh_node_internal_unboxed(
                    cloud,
                    access_token,
                    self_user_id,
                    self_device_id,
                    self_device_name,
                    self_os,
                    node,
                    security_pin,
                    preferred_self_hosted,
                    preferred_official_node_id,
                    direct_only,
                ),
            ),
        )
        .await?;
        let req_hid = node.device_id.trim();
        if !req_hid.is_empty() && client.host_id != req_hid {
            if prior_pinned_pk.is_none() {
                crate::e2ee::remove_global_pinned_host_key(&client.host_id);
            }
            client.disconnect();
            return Err(format!(
                "HOST_IDENTITY_MISMATCH: 目标设备标识不匹配（期望 {req_hid}，实际 {}），已自动阻断可疑重定向连接",
                client.host_id
            ));
        }
        if prior_pinned_pk.is_none()
            && let Some(expected_pk) = node
                .public_key_hex
                .as_deref()
                .map(str::trim)
                .filter(|s| s.len() == 64)
        {
            let actual_pk = client.host_identity_pubkey_hex.as_deref().unwrap_or("");
            if let Err(err) = crate::e2ee::verify_or_pin_global_host_key(
                &client.host_id,
                actual_pk,
                Some(expected_pk),
            ) {
                crate::e2ee::remove_global_pinned_host_key(&client.host_id);
                client.disconnect();
                return Err(err);
            }
        }
        Ok((client, kind))
    })
    .await
}

fn is_terminal_host_auth_error(err: &str) -> bool {
    err.contains("pin_or_token_required")
        || err.contains("invalid_pin_or_token")
        || err.contains("remote_control_disabled")
        || err.contains("manual_rejected")
        || err.contains("connection_cancelled")
        || err.contains("unauthorized")
        || err.contains("auth_required")
        || err.contains("rate_limited")
        || err.contains("HOST_IDENTITY_MISMATCH")
        || err.contains("cross-account")
        || err.contains("cross_account")
        || err.contains("安全码")
        || err.contains("安全密码")
        || err.contains("连接密码")
        || err.contains("安全令牌")
        || err.contains("动态口令")
        || err.contains("防爆破")
        || err.contains("保护锁定")
        || err.contains("被控端已拒绝")
        || err.contains("拒绝远控连接")
        || err.contains("超时未确认")
}

/// RAII drop guard around [`crate::client::KrpProbeStage`] ensuring that ANY losing, cancelled,
/// or timed-out `JoinSet` probe task immediately calls `stage.abort()` (`disconnect()` / close),
/// leaving **0 lingering half-open sockets or zombie background reader tasks** on the host!
struct ProbeStageAbortGuard(Option<crate::client::KrpProbeStage>);

impl ProbeStageAbortGuard {
    fn new(stage: crate::client::KrpProbeStage) -> Self {
        Self(Some(stage))
    }

    fn host_id(&self) -> &str {
        self.0.as_ref().map_or("", |s| s.host_id())
    }

    fn handshake_rtt_ms(&self) -> u32 {
        self.0.as_ref().map_or(0, |s| s.handshake_rtt_ms())
    }

    fn take(mut self) -> crate::client::KrpProbeStage {
        self.0.take().expect("probe stage guard already taken")
    }
}

impl Drop for ProbeStageAbortGuard {
    fn drop(&mut self) {
        if let Some(stage) = self.0.take() {
            stage.abort();
        }
    }
}

/// Topological locality relationship between the local controller and a target mesh peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerLanLocality {
    /// Genuine same physical/local LAN (loopback, matching public WAN IPv4 `/24`, shared global
    /// IPv6 `/64` prefix, or matching RFC1918 `/24` when public WAN IPv4 is not yet known).
    SameLan,
    /// Shared virtual overlay network (`100.64.0.0/10` RFC 6598 CGNAT mesh or `fd00::/8` ULA mesh),
    /// even when physical ISP public WAN IPv4 endpoints sit in different cities.
    OverlayMesh,
    /// Both peers advertise routable public WAN IPv4s in completely different `/24` blocks and
    /// share no virtual overlay -> any RFC1918 `/24` overlap (e.g. two separate `192.168.1.0/24`
    /// home routers in different cities) is a false-positive LAN collision!
    DifferentWan,
    /// Remote peer with no matching LAN subnet and no shared overlay.
    RemoteWan,
}

fn parse_endpoint_ip(raw: &str) -> Option<std::net::IpAddr> {
    let trimmed = raw.trim().strip_prefix("udp://").unwrap_or(raw.trim());
    if let Ok(sa) = trimmed.parse::<std::net::SocketAddr>() {
        Some(sa.ip())
    } else {
        trimmed.parse::<std::net::IpAddr>().ok()
    }
}

/// Classifies whether `peer` is genuinely on the same physical LAN, reachable over a shared
/// virtual overlay (`100.64.0.0/10` / `fd00::/8`), or behind a completely different public WAN.
pub(crate) fn classify_peer_lan_locality(
    my_local_addrs: &[String],
    my_public_wan_v4s: &[std::net::Ipv4Addr],
    peer_lan_addrs: &[String],
    peer_wan_addrs: &[String],
) -> PeerLanLocality {
    let mut my_rfc1918_24: HashSet<[u8; 3]> = HashSet::new();
    let mut my_has_cgnat_overlay = false;
    let mut my_has_overlay_ula_fd7a = false;
    let mut my_ula_48: HashSet<[u16; 3]> = HashSet::new();
    let mut my_global_v6_64: HashSet<u64> = HashSet::new();
    let mut my_wan_v4s: Vec<std::net::Ipv4Addr> = my_public_wan_v4s
        .iter()
        .copied()
        .filter(|&ip| crate::portmap::is_routable_wan_ipv4(ip))
        .collect();

    for raw in my_local_addrs {
        let Some(ip) = parse_endpoint_ip(raw) else {
            continue;
        };
        match ip {
            std::net::IpAddr::V4(v4) => {
                if crate::discovery::is_cgnat_or_sdwan_ipv4(v4) {
                    my_has_cgnat_overlay = true;
                } else if v4.is_private() {
                    let o = v4.octets();
                    my_rfc1918_24.insert([o[0], o[1], o[2]]);
                } else if crate::portmap::is_routable_wan_ipv4(v4) && !my_wan_v4s.contains(&v4) {
                    my_wan_v4s.push(v4);
                }
            }
            std::net::IpAddr::V6(v6) => {
                if crate::discovery::is_overlay_ula_ipv6(v6) {
                    let s = v6.segments();
                    if s[0] == 0xfd7a && s[1] == 0x115c {
                        my_has_overlay_ula_fd7a = true;
                    }
                    my_ula_48.insert([s[0], s[1], s[2]]);
                } else if crate::discovery::is_usable_direct_ipv6(v6) {
                    let o = v6.octets();
                    let pfx = u64::from_be_bytes([o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7]]);
                    my_global_v6_64.insert(pfx);
                }
            }
        }
    }

    let mut peer_wan_v4s: Vec<std::net::Ipv4Addr> = Vec::new();
    let mut peer_has_rfc1918 = false;
    let mut has_same_rfc1918_24 = false;
    let mut peer_has_cgnat_overlay = false;
    let mut peer_has_shared_ula = false;
    let mut has_same_global_v6_64 = false;

    for raw in peer_lan_addrs.iter().chain(peer_wan_addrs.iter()) {
        let Some(ip) = parse_endpoint_ip(raw) else {
            continue;
        };
        if ip.is_loopback() {
            return PeerLanLocality::SameLan;
        }
        match ip {
            std::net::IpAddr::V4(v4) => {
                if crate::discovery::is_cgnat_or_sdwan_ipv4(v4) {
                    peer_has_cgnat_overlay = true;
                } else if v4.is_private() {
                    peer_has_rfc1918 = true;
                    let o = v4.octets();
                    if my_rfc1918_24.contains(&[o[0], o[1], o[2]]) {
                        has_same_rfc1918_24 = true;
                    }
                } else if crate::portmap::is_routable_wan_ipv4(v4) && !peer_wan_v4s.contains(&v4) {
                    peer_wan_v4s.push(v4);
                }
            }
            std::net::IpAddr::V6(v6) => {
                if crate::discovery::is_overlay_ula_ipv6(v6) {
                    let s = v6.segments();
                    if (my_has_overlay_ula_fd7a && s[0] == 0xfd7a && s[1] == 0x115c)
                        || my_ula_48.contains(&[s[0], s[1], s[2]])
                    {
                        peer_has_shared_ula = true;
                    }
                } else if crate::discovery::is_usable_direct_ipv6(v6) {
                    let o = v6.octets();
                    let pfx = u64::from_be_bytes([o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7]]);
                    if my_global_v6_64.contains(&pfx) {
                        has_same_global_v6_64 = true;
                    }
                }
            }
        }
    }

    if has_same_global_v6_64 {
        return PeerLanLocality::SameLan;
    }

    let both_have_wan_v4 = !my_wan_v4s.is_empty() && !peer_wan_v4s.is_empty();
    let matching_wan_v4 = both_have_wan_v4
        && my_wan_v4s.iter().any(|m| {
            let mo = m.octets();
            peer_wan_v4s.iter().any(|p| {
                let po = p.octets();
                mo[0] == po[0] && mo[1] == po[1] && mo[2] == po[2]
            })
        });
    let definitely_different_wan = both_have_wan_v4 && !matching_wan_v4;
    let shared_overlay =
        (my_has_cgnat_overlay && peer_has_cgnat_overlay) || peer_has_shared_ula;

    if matching_wan_v4 && peer_has_rfc1918 {
        return PeerLanLocality::SameLan;
    }
    if definitely_different_wan {
        return if shared_overlay {
            PeerLanLocality::OverlayMesh
        } else {
            PeerLanLocality::DifferentWan
        };
    }
    if has_same_rfc1918_24 {
        PeerLanLocality::SameLan
    } else if shared_overlay {
        PeerLanLocality::OverlayMesh
    } else {
        PeerLanLocality::RemoteWan
    }
}

/// Returns genuine local physical-NIC public WAN IPv4 addresses discovered via direct UDP STUN or
/// router UPnP/NAT-PMP/PCP port mapping.
///
/// IMPORTANT: Never fall back to `CloudClient::cached_whoami_nonblocking()` here — `whoami` runs
/// over HTTPS and reflects userspace HTTP/TUN proxy exit IPs (e.g. Clash/Surge US/HK nodes), which
/// would misclassify two same-LAN devices as `PeerLanLocality::DifferentWan`!
fn collect_local_known_public_wan_ipv4s(_cloud: Option<&CloudClient>) -> Vec<std::net::Ipv4Addr> {
    let mut out = Vec::with_capacity(4);
    for cand in [
        crate::preflight::cached_stun_public_ipv4(),
        crate::portmap::active_portmap_external_ipv4(),
        crate::udp_fast::cached_host_wan_ipv4(),
        cached_self_hosted_observed_public_ipv4(),
    ]
    .into_iter()
    .flatten()
    {
        if !out.contains(&cand) {
            out.push(cand);
        }
    }
    out
}

fn has_system_http_proxy_env() -> bool {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .any(|k| std::env::var(k).ok().is_some_and(|v| !v.trim().is_empty()))
}

async fn finish_probe_stage_for_mode(
    stage_guard: ProbeStageAbortGuard,
    kind: TransportPathKind,
    direct_only: bool,
) -> Result<(Arc<crate::client::KrpRemoteClient>, TransportPathKind), String> {
    let stage = stage_guard.take();
    if direct_only && matches!(stage, crate::client::KrpProbeStage::AuthPending(_)) {
        stage.abort();
        return Err("pin_or_token_required: silent direct probe requires interactive auth".into());
    }
    let client = stage.finish().await?;
    Ok((client, kind))
}

#[allow(clippy::too_many_arguments)]
async fn smart_connect_mesh_node_internal_unboxed(
    cloud: Option<&CloudClient>,
    access_token: Option<&str>,
    self_user_id: Option<&str>,
    self_device_id: &str,
    self_device_name: &str,
    self_os: &str,
    node: &MeshNodeSummary,
    security_pin: Option<String>,
    preferred_self_hosted: Option<&SelfHostedRelayNode>,
    preferred_official_node_id: Option<&str>,
    direct_only: bool,
) -> Result<(Arc<crate::client::KrpRemoteClient>, TransportPathKind), String> {
    if !self_device_id.trim().is_empty() && self_device_id.trim() == node.device_id.trim() {
        return Err("self_connection_forbidden: 不能远程连接本机自身".into());
    }
    let has_explicit_pin = security_pin
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    let net_prof = crate::net_profile::active_network_profile();
    let has_cloud_token = cloud.is_some()
        && access_token.is_some_and(|s| !s.trim().is_empty());
    let has_relay = !direct_only && (preferred_self_hosted.is_some() || has_cloud_token);
    // Strict Direct-P2P First Policy: Official Relay bandwidth is metered/paid infrastructure,
    // so we NEVER bypass P2P probing for Official Relay when any LAN/Virtual-NIC/WAN direct path exists!
    let _ = preferred_official_node_id;

    let my_local_addrs = crate::discovery::detect_local_lan_ips(0);
    let my_public_wan_v4s = collect_local_known_public_wan_ipv4s(cloud);
    let locality = classify_peer_lan_locality(
        &my_local_addrs,
        &my_public_wan_v4s,
        &node.lan_addrs,
        &node.wan_addrs,
    );
    let same_lan_subnet = locality == PeerLanLocality::SameLan;
    let suppress_unrouted_rfc1918 = matches!(
        locality,
        PeerLanLocality::DifferentWan | PeerLanLocality::OverlayMesh
    ) && !my_public_wan_v4s.is_empty();

    let my_lan_prefixes: HashSet<[u8; 3]> = my_local_addrs
        .iter()
        .filter_map(|s| match s.parse::<std::net::SocketAddr>().ok()?.ip() {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                Some([o[0], o[1], o[2]])
            }
            std::net::IpAddr::V6(_) => None,
        })
        .collect();
    let my_global_v6_prefixes: HashSet<[u16; 4]> = my_local_addrs
        .iter()
        .filter_map(|s| match s.parse::<std::net::SocketAddr>().ok()?.ip() {
            std::net::IpAddr::V6(v6) if crate::discovery::is_usable_direct_ipv6(v6) => {
                let segs = v6.segments();
                Some([segs[0], segs[1], segs[2], segs[3]])
            }
            _ => None,
        })
        .collect();
    let local_has_ipv6 = net_prof.enable_ipv6_direct
        && my_local_addrs.iter().any(|s| s.starts_with('['));

    let has_intranet_sh = preferred_self_hosted
        .is_some_and(|sh| is_ws_endpoint_private_or_local(&sh.ws_url));
    let udp_punch_ok = (net_prof.enable_udp_hole_punch || net_prof.enable_tcp_simul_open)
        && crate::preflight::execute_udp_preflight().allows_punch_with_intranet(has_intranet_sh);

    let mut initial_direct: Vec<String> = Vec::new();
    for a in node.lan_addrs.iter().chain(node.wan_addrs.iter()) {
        if a.is_empty() || a.ends_with(":0") || initial_direct.contains(a) {
            continue;
        }
        if let Some(udp_body) = a.strip_prefix("udp://") {
            if !net_prof.enable_udp_hole_punch || !udp_punch_ok {
                continue;
            }
            if udp_body.parse::<std::net::SocketAddr>().is_err() {
                continue;
            }
            initial_direct.push(a.clone());
            continue;
        }
        if let Ok(sa) = a.parse::<std::net::SocketAddr>() {
            match sa.ip() {
                std::net::IpAddr::V6(_) if !net_prof.enable_ipv6_direct => continue,
                std::net::IpAddr::V4(v4)
                    if crate::discovery::is_cgnat_or_sdwan_ipv4(v4)
                        && !net_prof.enable_cgnat_direct =>
                {
                    continue;
                }
                _ => {}
            }
        }
        initial_direct.push(a.clone());
    }
    // Cap SLAAC temporary privacy IPv6 addresses to at most 2 per /64 prefix so older hosts that
    // uploaded 8+ temporary IPv6 addresses never trigger multi-socket pre-auth exhaustion.
    initial_direct = crate::discovery::cap_ipv6_addrs_per_64_prefix(initial_direct, 2);
    // Order candidates: genuine same-LAN IPv4 -> same-/64 LAN IPv6 -> Global/ULA IPv6 & CGNAT -> router-mapped/punched `udp://` -> public WAN TCP IPv4
    initial_direct.sort_by_key(|a| {
        let stripped = a.strip_prefix("udp://").unwrap_or(a.as_str());
        let is_udp_cand = a.starts_with("udp://");
        stripped
            .parse::<std::net::SocketAddr>()
            .ok()
            .map(|sa| match sa.ip() {
                std::net::IpAddr::V4(v4) if v4.is_loopback() => 0u8,
                std::net::IpAddr::V4(v4)
                    if crate::ws::is_private_lan_ip(&std::net::IpAddr::V4(v4))
                        && (crate::discovery::find_local_physical_lan_bind_v4(v4).is_some()
                            || my_lan_prefixes
                                .contains(&[v4.octets()[0], v4.octets()[1], v4.octets()[2]])) =>
                {
                    0u8
                }
                std::net::IpAddr::V6(v6)
                    if local_has_ipv6
                        && crate::discovery::is_usable_direct_ipv6(v6)
                        && my_global_v6_prefixes.contains(&[
                            v6.segments()[0],
                            v6.segments()[1],
                            v6.segments()[2],
                            v6.segments()[3],
                        ]) =>
                {
                    0u8
                }
                std::net::IpAddr::V4(v4) if crate::discovery::is_cgnat_or_sdwan_ipv4(v4) => 1u8,
                std::net::IpAddr::V6(v6) if local_has_ipv6 && crate::discovery::is_usable_direct_ipv6(v6) => 1u8,
                std::net::IpAddr::V4(v4) if !crate::ws::is_private_lan_ip(&std::net::IpAddr::V4(v4)) => {
                    if is_udp_cand { 2u8 } else { 3u8 }
                }
                _ => 4u8,
            })
            .unwrap_or(5u8)
    });

    let mut lan_only_direct: Vec<String> = Vec::new();
    let mut lan_udp_direct: Vec<String> = Vec::new();
    let mut wan_direct: Vec<String> = Vec::new();
    let mut has_same_subnet_v4 = false;
    let fallback_port = if node.krp_port > 0 {
        node.krp_port
    } else {
        kuku_proto::DEFAULT_KRP_PORT
    };
    for a in &initial_direct {
        let stripped = a.strip_prefix("udp://").unwrap_or(a.as_str());
        let is_udp_cand = a.starts_with("udp://");
        if let Ok(sa) = stripped.parse::<std::net::SocketAddr>() {
            match sa.ip() {
                std::net::IpAddr::V4(v4) => {
                    let port = sa.port();
                    if v4.is_loopback() {
                        has_same_subnet_v4 = true;
                        if !lan_only_direct.contains(a) {
                            lan_only_direct.push(a.clone());
                        }
                        continue;
                    }
                    if crate::ws::is_private_lan_ip(&std::net::IpAddr::V4(v4))
                        && !crate::discovery::is_cgnat_or_sdwan_ipv4(v4)
                    {
                        let same_sub = crate::discovery::find_local_physical_lan_bind_v4(v4)
                            .is_some()
                            || my_lan_prefixes
                                .contains(&[v4.octets()[0], v4.octets()[1], v4.octets()[2]]);
                        if same_sub {
                            has_same_subnet_v4 = true;
                        }
                        let has_virtual_route =
                            crate::discovery::find_local_virtual_nic_bind_v4(v4).is_some();
                        // CRITICAL: Never suppress a matching local physical-NIC subnet (`same_sub`)
                        // even when `locality == DifferentWan` (e.g. when one peer's `wan_addrs`
                        // previously captured an HTTP/TUN proxy exit IP)! Physical-NIC `IP_BOUND_IF` /
                        // `IP_UNICAST_IF` dials stay strictly on the local Ethernet/Wi-Fi wire.
                        let allow_rfc1918_dial = if same_sub || has_virtual_route {
                            true
                        } else if suppress_unrouted_rfc1918 {
                            false
                        } else if locality == PeerLanLocality::RemoteWan {
                            node.wan_addrs.is_empty()
                        } else {
                            true
                        };
                        if allow_rfc1918_dial {
                            if is_udp_cand {
                                if !lan_udp_direct.contains(a) {
                                    lan_udp_direct.push(a.clone());
                                }
                            } else {
                                if !lan_only_direct.contains(a) {
                                    lan_only_direct.push(a.clone());
                                }
                                if net_prof.enable_udp_hole_punch {
                                    let udp_lan = format!("udp://{v4}:{port}");
                                    if !lan_udp_direct.contains(&udp_lan) {
                                        lan_udp_direct.push(udp_lan);
                                    }
                                }
                                if port != fallback_port {
                                    let std_port_cand = std::net::SocketAddr::new(
                                        std::net::IpAddr::V4(v4),
                                        fallback_port,
                                    )
                                    .to_string();
                                    if !lan_only_direct.contains(&std_port_cand) {
                                        lan_only_direct.push(std_port_cand);
                                    }
                                    if net_prof.enable_udp_hole_punch {
                                        let std_udp_lan = format!("udp://{v4}:{fallback_port}");
                                        if !lan_udp_direct.contains(&std_udp_lan) {
                                            lan_udp_direct.push(std_udp_lan);
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                }
                std::net::IpAddr::V6(v6) => {
                    if v6.is_loopback() {
                        has_same_subnet_v4 = true;
                        if !lan_only_direct.contains(a) {
                            lan_only_direct.push(a.clone());
                        }
                        continue;
                    }
                    let segs = v6.segments();
                    if local_has_ipv6
                        && crate::discovery::is_usable_direct_ipv6(v6)
                        && my_global_v6_prefixes.contains(&[segs[0], segs[1], segs[2], segs[3]])
                    {
                        has_same_subnet_v4 = true;
                        if !lan_only_direct.contains(a) {
                            lan_only_direct.push(a.clone());
                        }
                        continue;
                    }
                }
            }
        }
        if !wan_direct.contains(a) {
            wan_direct.push(a.clone());
        }
    }
    for u in lan_udp_direct {
        if !lan_only_direct.contains(&u) {
            lan_only_direct.push(u);
        }
    }
    let lan_cands_count = lan_only_direct.len();
    let wan_cands_count = wan_direct.len();
    kuku_proto::record_diag(
        kuku_proto::DiagLevel::Info,
        "net.connect",
        &format!(
            "smart_connect start target={} locality={:?} same_lan={} lan_cands={} wan_cands={} my_lan={:?}",
            node.device_id,
            locality,
            same_lan_subnet || has_same_subnet_v4,
            lan_cands_count,
            wan_cands_count,
            my_local_addrs
        ),
    );
    let hint_lan_addrs = node.lan_addrs.clone();
    let has_ipv6_or_cgnat_candidate = locality == PeerLanLocality::OverlayMesh
        || initial_direct.iter().any(|a| {
            a.strip_prefix("udp://")
                .unwrap_or(a.as_str())
                .parse::<std::net::SocketAddr>()
                .ok()
                .is_some_and(|sa| match sa.ip() {
                    std::net::IpAddr::V6(v6) => {
                        local_has_ipv6 && crate::discovery::is_usable_direct_ipv6(v6)
                    }
                    std::net::IpAddr::V4(v4) => crate::discovery::is_cgnat_or_sdwan_ipv4(v4),
                })
        });
    let lan_probe_timeout = Duration::from_millis((net_prof.lan_probe_timeout_ms as u64).max(750));
    let wan_probe_timeout = Duration::from_millis(net_prof.wan_probe_timeout_ms as u64);
    let stun_timeout_dur = Duration::from_millis(net_prof.stun_timeout_ms as u64);
    let allow_ipv6_ctrl = net_prof.enable_ipv6_direct;
    let enable_udp_punch_flag = net_prof.enable_udp_hole_punch;

    let cloud_for_p2p = cloud.cloned();
    let tok_for_p2p = access_token.map(str::to_owned);
    let sh_for_p2p = preferred_self_hosted.cloned();
    let uid_for_p2p = self_user_id.map(str::to_owned).or_else(|| {
        sh_for_p2p
            .as_ref()
            .map(|sh| private_node_scope_id(sh.access_token.as_deref()))
    });
    let did_for_p2p = self_device_id.to_owned();
    let dname_for_p2p = self_device_name.to_owned();
    let os_for_p2p = self_os.to_owned();
    let target_for_p2p = node.device_id.clone();
    let pin_for_p2p = security_pin.clone();
    let has_lan_only_direct = !lan_only_direct.is_empty();
    let has_any_direct_cands = has_lan_only_direct || !wan_direct.is_empty();
    let explicit_pin_gate = has_explicit_pin
        .then(|| Arc::new(crate::client::ExplicitPinHelloGate::new()));
    let has_local_lan_nic = !my_lan_prefixes.is_empty();
    let my_lan_prefixes_for_p2p = my_lan_prefixes.clone();

    let direct_p2p_fut = async move {
        let mut tried: HashSet<String> = HashSet::new();
        let mut set = tokio::task::JoinSet::new();
        let mut best_auth_err: Option<String> = None;
        let spawn_probe = |set: &mut tokio::task::JoinSet<_>, addr: String| {
            let cname = dname_for_p2p.clone();
            let cos = os_for_p2p.clone();
            let pin_c = pin_for_p2p.clone();
            let tok_c = tok_for_p2p.clone();
            let uid_c = uid_for_p2p.clone();
            let pin_gate_c = explicit_pin_gate.clone();
            let stripped = addr.strip_prefix("udp://").unwrap_or(addr.as_str());
            let is_private_v4 = stripped
                .parse::<std::net::SocketAddr>()
                .ok()
                .is_some_and(|sa| match sa.ip() {
                    std::net::IpAddr::V4(v4) => {
                        v4.is_loopback()
                            || (crate::ws::is_private_lan_ip(&std::net::IpAddr::V4(v4))
                                && !crate::discovery::is_cgnat_or_sdwan_ipv4(v4))
                    }
                    std::net::IpAddr::V6(_) => false,
                });
            let probe_timeout = if is_private_v4 {
                lan_probe_timeout
            } else {
                wan_probe_timeout
            };
            let inherited_attempt_id = crate::client::current_connect_attempt_id();
            let inherited_auto_reconnect = crate::client::is_current_connect_auto_reconnect();
            set.spawn(async move {
                let probe_fut = tokio::time::timeout(probe_timeout, async move {
                    crate::client::KrpRemoteClient::connect_probe_with_account(
                        &addr, &cname, &cos, pin_c, tok_c, uid_c,
                    )
                    .await
                    .map(ProbeStageAbortGuard::new)
                });
                let gated = crate::client::with_explicit_pin_hello_gate(pin_gate_c, probe_fut);
                let auto_scoped = crate::client::with_auto_reconnect_connect(
                    inherited_auto_reconnect,
                    gated,
                );
                match inherited_attempt_id {
                    Some(att_id) => crate::client::with_connect_attempt_id(att_id, auto_scoped).await,
                    None => auto_scoped.await,
                }
            });
        };

        // Tier 1 (`t=0ms`, Pure LAN First):
        // 1. Immediately dial all physical-NIC same-subnet LAN TCP/UDP & same-/64 IPv6 candidates in
        //    parallel (`ExplicitPinHelloGate` serializes ONLY the encrypted `Hello`, so dead virtual
        //    NICs never stall live LAN IPs!).
        // 2. Always fire multi-NIC + OS ARP neighbor + CIDR broadcast UDP discovery (`probe_lan_peer_instant`)
        //    whenever `target_device_id` is known so peers with stale/empty Cloud `lan_addrs` or
        //    proxy-polluted `wan_addrs` are still discovered directly on the local LAN!
        for addr in &lan_only_direct {
            if tried.insert(addr.clone()) {
                spawn_probe(&mut set, addr.clone());
            }
        }
        let mut lan_beacon_pending = !target_for_p2p.trim().is_empty();
        let target_for_lan_beacon = target_for_p2p.clone();
        let lan_beacon_fut = async move {
            crate::discovery::probe_lan_peer_instant(&target_for_lan_beacon, &hint_lan_addrs, 240)
                .await
        };
        tokio::pin!(lan_beacon_fut);

        let initial_tier1_hold_ms = if !lan_only_direct.is_empty() {
            320u64
        } else if lan_beacon_pending
            && has_local_lan_nic
            && locality != PeerLanLocality::DifferentWan
        {
            110u64
        } else {
            0u64
        };
        let mut wan_launched = initial_tier1_hold_ms == 0;
        if wan_launched {
            for addr in &wan_direct {
                if tried.insert(addr.clone()) {
                    spawn_probe(&mut set, addr.clone());
                }
            }
        }
        let wan_defer_sleep = tokio::time::sleep(Duration::from_millis(initial_tier1_hold_ms));
        tokio::pin!(wan_defer_sleep);

        // Tier 2 (`wan_direct` + Active Firewall-Piercing LAN/WAN `PunchHoleRequest`, ZERO Relay calls):
        let want_wan_punch = (has_cloud_token || sh_for_p2p.is_some()) && udp_punch_ok;
        let mut punch_pending = wan_launched && want_wan_punch;
        let wan_direct_for_punch = wan_direct.clone();
        let punch_fut = {
            let cloud_p = cloud_for_p2p;
            let tok_p = tok_for_p2p.clone();
            let sh_p = sh_for_p2p;
            let dname_punch = dname_for_p2p.clone();
            let os_punch = os_for_p2p.clone();
            let target_punch = target_for_p2p.clone();
            let my_prefixes_punch = my_lan_prefixes_for_p2p;
            async move {
                let cloud_auth = cloud_p
                    .zip(tok_p.filter(|s| !s.trim().is_empty()));
                if cloud_auth.is_none() && sh_p.is_none() {
                    return Vec::new();
                }
                let extra_stun = sh_p
                    .as_ref()
                    .and_then(|s| crate::preflight::ws_url_to_stun_host_port(&s.ws_url));
                let target_is_loopback = sh_p
                    .as_ref()
                    .is_some_and(|s| is_ws_endpoint_loopback(&s.ws_url));
                // Bind and keep listening local IPv4 + IPv6 TCP sockets alive across the punch window
                // so OS kernels keep pinholes open instead of sending TCP RST if host probes arrive first.
                let (ctrl_punch_port, _ctrl_punch_listener) = tokio::net::TcpSocket::new_v4()
                    .and_then(|s| {
                        let _ = s.set_reuseaddr(true);
                        #[cfg(unix)]
                        let _ = s.set_reuseport(true);
                        s.bind("0.0.0.0:0".parse().unwrap())?;
                        let port = s.local_addr()?.port();
                        let listener = s.listen(8)?;
                        Ok((port, Some(listener)))
                    })
                    .unwrap_or((0, None));
                fn bind_ctrl_v6_tcp_punch_listener(
                    ctrl_punch_port: u16,
                ) -> Option<(u16, tokio::net::TcpListener)> {
                    let s6 = socket2::Socket::new(
                        socket2::Domain::IPV6,
                        socket2::Type::STREAM,
                        Some(socket2::Protocol::TCP),
                    )
                    .ok()?;
                    let _ = s6.set_only_v6(true);
                    let _ = s6.set_reuse_address(true);
                    #[cfg(unix)]
                    let _ = s6.set_reuse_port(true);
                    let pref_v6 = if ctrl_punch_port >= 1024 {
                        ctrl_punch_port
                    } else {
                        0
                    };
                    let bound = (pref_v6 > 0
                        && s6
                            .bind(&std::net::SocketAddr::from(([0u16; 8], pref_v6)).into())
                            .is_ok())
                        || s6
                            .bind(&std::net::SocketAddr::from(([0u16; 8], 0)).into())
                            .is_ok();
                    if !bound {
                        return None;
                    }
                    s6.listen(8).ok()?;
                    s6.set_nonblocking(true).ok()?;
                    let std_l: std::net::TcpListener = s6.into();
                    let port = std_l.local_addr().ok()?.port();
                    let tok_l = tokio::net::TcpListener::from_std(std_l).ok()?;
                    Some((port, tok_l))
                }

                fn bind_ctrl_v4_wan_punch_udp(
                    target_is_loopback: bool,
                ) -> Option<Arc<tokio::net::UdpSocket>> {
                    let s2 = socket2::Socket::new(
                        socket2::Domain::IPV4,
                        socket2::Type::DGRAM,
                        Some(socket2::Protocol::UDP),
                    )
                    .ok()?;
                    let sref = socket2::SockRef::from(&s2);
                    crate::discovery::disable_windows_udp_connreset_raw(&sref);
                    let _ = s2.set_reuse_address(true);
                    #[cfg(unix)]
                    let _ = s2.set_reuse_port(true);
                    let _ = s2.set_tos_v4(0x88);
                    let mut bound_phys = false;
                    if !target_is_loopback
                        && let Some((local_v4, if_idx)) =
                            crate::discovery::find_primary_physical_egress_v4_if_tun_active()
                    {
                        crate::discovery::bind_ipv4_socket_to_interface(&sref, if_idx);
                        let phys_bind_sa: std::net::SocketAddr = (local_v4, 0).into();
                        if s2.bind(&phys_bind_sa.into()).is_ok() {
                            bound_phys = true;
                        } else {
                            crate::discovery::bind_ipv4_socket_to_interface(&sref, None);
                        }
                    }
                    if !bound_phys {
                        let bind_any: std::net::SocketAddr = ([0, 0, 0, 0], 0).into();
                        s2.bind(&bind_any.into()).ok()?;
                    }
                    let std_u: std::net::UdpSocket = s2.into();
                    crate::udp_fast::tune_udp_socket_buffers(&std_u);
                    std_u.set_nonblocking(true).ok()?;
                    tokio::net::UdpSocket::from_std(std_u).ok().map(Arc::new)
                }

                fn bind_ctrl_v6_wan_punch_udp(
                    target_is_loopback: bool,
                ) -> Option<Arc<tokio::net::UdpSocket>> {
                    let s6 = socket2::Socket::new(
                        socket2::Domain::IPV6,
                        socket2::Type::DGRAM,
                        Some(socket2::Protocol::UDP),
                    )
                    .ok()?;
                    let _ = s6.set_only_v6(true);
                    let _ = s6.set_reuse_address(true);
                    #[cfg(unix)]
                    let _ = s6.set_reuse_port(true);
                    let sref = socket2::SockRef::from(&s6);
                    let mut bound_phys_v6 = false;
                    if !target_is_loopback
                        && let Some((local_v6, if_idx)) =
                            crate::discovery::find_primary_physical_egress_v6_if_tun_active()
                    {
                        crate::discovery::bind_ipv6_socket_to_interface(&sref, if_idx);
                        let phys_bind_sa: std::net::SocketAddr = (local_v6, 0).into();
                        if s6.bind(&phys_bind_sa.into()).is_ok() {
                            bound_phys_v6 = true;
                        } else {
                            crate::discovery::bind_ipv6_socket_to_interface(&sref, None);
                        }
                    }
                    if !bound_phys_v6 {
                        let bind_any_v6: std::net::SocketAddr = ([0u16; 8], 0).into();
                        s6.bind(&bind_any_v6.into()).ok()?;
                    }
                    let std_u6: std::net::UdpSocket = s6.into();
                    crate::udp_fast::tune_udp_socket_buffers(&std_u6);
                    std_u6.set_nonblocking(true).ok()?;
                    tokio::net::UdpSocket::from_std(std_u6).ok().map(Arc::new)
                }

                let (ctrl_punch_port_v6, _ctrl_punch_listener_v6) = if allow_ipv6_ctrl {
                    bind_ctrl_v6_tcp_punch_listener(ctrl_punch_port)
                        .map(|(p, l)| (p, Some(l)))
                        .unwrap_or((0, None))
                } else {
                    (0, None)
                };
                let mut controller_addrs: Vec<String> = Vec::new();

                // 1. Dedicated physical-NIC LAN UDP punch sockets (separate from WAN STUN `ctrl_punch_udp`
                //    so `take_punched_client_socket` never steals the LAN socket for a WAN dial or vice versa).
                //    Advertising `udp://<lan_ip>:<lan_udp_port>` makes the remote Windows/macOS host's
                //    `HostUdpMux` fire an outbound UDP packet on the local LAN, opening a stateful
                //    Windows Defender Firewall allow rule with zero UAC elevation and zero NAT hairpinning!
                let mut ctrl_lan_punch_udps: Vec<(
                    crate::discovery::PhysicalLanIfaceV4,
                    Arc<tokio::net::UdpSocket>,
                )> = Vec::new();
                for iface in crate::discovery::collect_all_physical_lan_ifaces_v4()
                    .into_iter()
                    .take(2)
                {
                    if let Some(lsock) = crate::discovery::bind_physical_lan_udp_for_iface(&iface)
                        && let Ok(local_sa) = lsock.local_addr()
                        && local_sa.port() >= 1024
                    {
                        let lan_udp_cand = format!("udp://{}:{}", iface.ip, local_sa.port());
                        if !controller_addrs.contains(&lan_udp_cand) {
                            controller_addrs.push(lan_udp_cand);
                        }
                        if ctrl_punch_port >= 1024 {
                            let lan_tcp_cand = format!("{}:{ctrl_punch_port}", iface.ip);
                            if !controller_addrs.contains(&lan_tcp_cand) {
                                controller_addrs.push(lan_tcp_cand);
                            }
                        }
                        ctrl_lan_punch_udps.push((iface, Arc::new(lsock)));
                    }
                }

                // 2. Separate persistent reusable controller WAN IPv4 & IPv6 UDP sockets for STUN & punch
                let ctrl_punch_udp = bind_ctrl_v4_wan_punch_udp(target_is_loopback);
                let ctrl_punch_udp_v6 = if allow_ipv6_ctrl {
                    bind_ctrl_v6_wan_punch_udp(target_is_loopback)
                } else {
                    None
                };

                let discovered_stun_cands = if let Some(ref psock) = ctrl_punch_udp {
                    crate::preflight::discover_stun_candidates_on_udp_socket_with_extra(
                        psock,
                        extra_stun.as_deref(),
                        stun_timeout_dur.min(Duration::from_millis(110)),
                    )
                    .await
                } else {
                    crate::preflight::discover_stun_mapped_addr(
                        0,
                        stun_timeout_dur.min(Duration::from_millis(110)),
                    )
                    .await
                    .into_iter()
                    .collect()
                };
                for stun_addr in &discovered_stun_cands {
                    let udp_cand = format!("udp://{stun_addr}");
                    if !controller_addrs.contains(&udp_cand) {
                        controller_addrs.push(udp_cand);
                    }
                }
                if let Some(first_stun) = discovered_stun_cands.first() {
                    let first_str = first_stun.to_string();
                    if !controller_addrs.contains(&first_str) {
                        controller_addrs.push(first_str);
                    }
                    if ctrl_punch_port >= 1024 {
                        let tcp_cand = std::net::SocketAddr::new(first_stun.ip(), ctrl_punch_port)
                            .to_string();
                        if !controller_addrs.contains(&tcp_cand) {
                            controller_addrs.push(tcp_cand);
                        }
                    }
                }
                if allow_ipv6_ctrl {
                    let v6_udp_port = ctrl_punch_udp_v6
                        .as_ref()
                        .and_then(|s| s.local_addr().ok())
                        .map(|a| a.port())
                        .unwrap_or(0);
                    for local_a in crate::discovery::detect_local_lan_ips(0) {
                        if let Ok(sa) = local_a.parse::<std::net::SocketAddr>()
                            && let std::net::IpAddr::V6(v6) = sa.ip()
                        {
                            if crate::discovery::is_global_unicast_ipv6(v6) && v6_udp_port >= 1024 {
                                let udp6 = format!("udp://[{v6}]:{v6_udp_port}");
                                if !controller_addrs.contains(&udp6) {
                                    controller_addrs.push(udp6);
                                }
                            }
                            if ctrl_punch_port_v6 >= 1024 {
                                let tcp6 = format!("[{v6}]:{ctrl_punch_port_v6}");
                                if !controller_addrs.contains(&tcp6) {
                                    controller_addrs.push(tcp6);
                                }
                            }
                        }
                    }
                }
                if ctrl_punch_port >= 1024 {
                    let proxy_active =
                        crate::discovery::find_primary_physical_egress_v4_if_tun_active().is_some()
                            || has_system_http_proxy_env();
                    if discovered_stun_cands.is_empty() && !proxy_active {
                        if let Some((ref c, _)) = cloud_auth
                            && let Some(ip_str) = c.cached_whoami_nonblocking()
                            && let Ok(ip) = ip_str.parse::<std::net::IpAddr>()
                        {
                            if ip.is_ipv4() {
                                let cand = std::net::SocketAddr::new(ip, ctrl_punch_port).to_string();
                                if !controller_addrs.contains(&cand) {
                                    controller_addrs.push(cand);
                                }
                            } else if allow_ipv6_ctrl && ctrl_punch_port_v6 >= 1024 {
                                let cand = std::net::SocketAddr::new(ip, ctrl_punch_port_v6).to_string();
                                if !controller_addrs.contains(&cand) {
                                    controller_addrs.push(cand);
                                }
                            }
                        } else if let Some(obs_v4) = cached_self_hosted_observed_public_ipv4() {
                            let cand = std::net::SocketAddr::new(
                                std::net::IpAddr::V4(obs_v4),
                                ctrl_punch_port,
                            )
                            .to_string();
                            if !controller_addrs.contains(&cand) {
                                controller_addrs.push(cand);
                            }
                        }
                    }
                }
                let mut extra: Vec<String> = Vec::new();
                if let Some((c, tok)) = cloud_auth
                    && let Ok(Ok(cloud_extra)) = tokio::time::timeout(
                        Duration::from_millis(850),
                        c.request_punch_hole_addrs(
                            &tok,
                            &did_for_p2p,
                            &dname_punch,
                            &os_punch,
                            &target_punch,
                            controller_addrs.clone(),
                        ),
                    )
                    .await
                {
                    extra = cloud_extra;
                }
                if extra.is_empty()
                    && let Some(ref sh) = sh_p
                    && let Ok(sh_resp) = request_self_hosted_punch_hole(
                        sh,
                        &did_for_p2p,
                        &target_punch,
                        controller_addrs,
                        direct_only,
                    )
                    .await
                {
                    extra = sh_resp.host_addrs;
                    if let Some(peer_meta) = sh_resp.peer {
                        for l in peer_meta.lan_addrs {
                            if !extra.contains(&l) {
                                extra.push(l);
                            }
                        }
                        for w in peer_meta.wan_addrs {
                            if !extra.contains(&w) {
                                extra.push(w);
                            }
                        }
                    }
                }
                if allow_ipv6_ctrl && enable_udp_punch_flag {
                    let snapshot_extra = extra.clone();
                    for cand in snapshot_extra {
                        if !cand.starts_with("udp://")
                            && let Ok(sa) = cand.parse::<std::net::SocketAddr>()
                            && let std::net::IpAddr::V6(v6) = sa.ip()
                            && crate::discovery::is_global_unicast_ipv6(v6)
                            && sa.port() >= 1024
                        {
                            let synth_v6_udp = format!("udp://{sa}");
                            if !extra.contains(&synth_v6_udp) {
                                extra.push(synth_v6_udp);
                            }
                        }
                    }
                }
                extra = crate::discovery::cap_ipv6_addrs_per_64_prefix(extra, 2);
                extra.sort_by_key(|a| {
                    let stripped = a.strip_prefix("udp://").unwrap_or(a.as_str());
                    let is_udp_a = a.starts_with("udp://");
                    stripped
                        .parse::<std::net::SocketAddr>()
                        .ok()
                        .map(|sa| match sa.ip() {
                            std::net::IpAddr::V4(v4)
                                if v4.is_private()
                                    && !crate::discovery::is_cgnat_or_sdwan_ipv4(v4)
                                    && (crate::discovery::find_local_physical_lan_bind_v4(v4)
                                        .is_some()
                                        || my_prefixes_punch.contains(&[
                                            v4.octets()[0],
                                            v4.octets()[1],
                                            v4.octets()[2],
                                        ])) =>
                            {
                                0u8
                            }
                            std::net::IpAddr::V4(v4)
                                if crate::discovery::is_cgnat_or_sdwan_ipv4(v4) =>
                            {
                                1u8
                            }
                            std::net::IpAddr::V6(_) => {
                                if is_udp_a { 1u8 } else { 2u8 }
                            }
                            _ => {
                                if is_udp_a { 2u8 } else { 3u8 }
                            }
                        })
                        .unwrap_or(4u8)
                });
                let mut all_host_cands = extra.clone();
                for w_cand in &wan_direct_for_punch {
                    if w_cand.starts_with("udp://") && !all_host_cands.contains(w_cand) {
                        all_host_cands.push(w_cand.clone());
                    } else if allow_ipv6_ctrl
                        && enable_udp_punch_flag
                        && let Ok(sa) = w_cand.parse::<std::net::SocketAddr>()
                        && let std::net::IpAddr::V6(v6) = sa.ip()
                        && crate::discovery::is_global_unicast_ipv6(v6)
                        && sa.port() >= 1024
                    {
                        let synth_w_v6 = format!("udp://{sa}");
                        if !all_host_cands.contains(&synth_w_v6) {
                            all_host_cands.push(synth_w_v6.clone());
                        }
                        if !extra.contains(&synth_w_v6) {
                            extra.push(synth_w_v6);
                        }
                    }
                }
                let base_nonce = rand::random::<u64>();
                for wave in 0..2u64 {
                    if wave > 0 {
                        tokio::time::sleep(Duration::from_millis(12)).await;
                    }
                    let probe_pkt =
                        crate::udp_stream::build_hole_punch_probe(base_nonce.wrapping_add(wave));
                    let mut sent_any_wave = false;
                    for cand in &all_host_cands {
                        let Some(body) = cand.strip_prefix("udp://") else {
                            continue;
                        };
                        let Ok(host_udp_sa) = body.parse::<std::net::SocketAddr>() else {
                            continue;
                        };
                        if host_udp_sa.port() == 0 {
                            continue;
                        }
                        match host_udp_sa.ip() {
                            std::net::IpAddr::V4(host_v4) => {
                                let is_lan_v4 = host_v4.is_private()
                                    && !crate::discovery::is_cgnat_or_sdwan_ipv4(host_v4);
                                if is_lan_v4 {
                                    let matched_lan = ctrl_lan_punch_udps
                                        .iter()
                                        .find(|(iface, _)| {
                                            let lu = u32::from_be_bytes(iface.ip.octets());
                                            let hu = u32::from_be_bytes(host_v4.octets());
                                            let mu = u32::from_be_bytes(iface.mask.octets());
                                            let mask = if mu == 0 { 0xFFFF_FF00 } else { mu };
                                            (lu & mask) == (hu & mask)
                                        })
                                        .or_else(|| ctrl_lan_punch_udps.first());
                                    if let Some((_, lan_psock)) = matched_lan {
                                        let _ = lan_psock.send_to(&probe_pkt, host_udp_sa).await;
                                        sent_any_wave = true;
                                        if wave == 0 {
                                            crate::udp_stream::stash_punched_client_socket(
                                                host_udp_sa,
                                                Arc::clone(lan_psock),
                                            );
                                        }
                                    }
                                } else if let Some(ref wan_psock) = ctrl_punch_udp {
                                    let _ = wan_psock.send_to(&probe_pkt, host_udp_sa).await;
                                    sent_any_wave = true;
                                    if crate::ws::is_public_unicast_ipv4(host_v4) {
                                        for delta in [1i32, -1i32, 2i32] {
                                            let np = i32::from(host_udp_sa.port()) + delta;
                                            if (1024..=65535).contains(&np) {
                                                let neighbor = std::net::SocketAddr::new(
                                                    std::net::IpAddr::V4(host_v4),
                                                    np as u16,
                                                );
                                                let _ =
                                                    wan_psock.send_to(&probe_pkt, neighbor).await;
                                            }
                                        }
                                    }
                                    if wave == 0 {
                                        crate::udp_stream::stash_punched_client_socket(
                                            host_udp_sa,
                                            Arc::clone(wan_psock),
                                        );
                                    }
                                }
                            }
                            std::net::IpAddr::V6(_) => {
                                if let Some(ref v6_psock) = ctrl_punch_udp_v6 {
                                    let _ = v6_psock.send_to(&probe_pkt, host_udp_sa).await;
                                    sent_any_wave = true;
                                    if wave == 0 {
                                        crate::udp_stream::stash_punched_client_socket(
                                            host_udp_sa,
                                            Arc::clone(v6_psock),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if !sent_any_wave {
                        break;
                    }
                }
                extra
            }
        };
        let mut punch_fut = Box::pin(punch_fut);

        loop {
            if !wan_launched && set.is_empty() && !lan_beacon_pending {
                wan_launched = true;
                for addr in &wan_direct {
                    if tried.insert(addr.clone()) {
                        spawn_probe(&mut set, addr.clone());
                    }
                }
                if want_wan_punch {
                    punch_pending = true;
                }
            }
            if !punch_pending && !lan_beacon_pending && wan_launched && set.is_empty() {
                return Err::<(ProbeStageAbortGuard, TransportPathKind), String>(
                    best_auth_err.unwrap_or_else(|| "direct P2P unreachable".into()),
                );
            }
            tokio::select! {
                _ = &mut wan_defer_sleep, if !wan_launched => {
                    wan_launched = true;
                    for addr in &wan_direct {
                        if tried.insert(addr.clone()) {
                            spawn_probe(&mut set, addr.clone());
                        }
                    }
                    if want_wan_punch {
                        punch_pending = true;
                    }
                }
                found_lan = &mut lan_beacon_fut, if lan_beacon_pending => {
                    lan_beacon_pending = false;
                    if let Some(live_lan_addr) = found_lan
                        && !live_lan_addr.is_empty()
                        && !live_lan_addr.ends_with(":0")
                    {
                        let mut spawned_live_lan = false;
                        if tried.insert(live_lan_addr.clone()) {
                            spawn_probe(&mut set, live_lan_addr.clone());
                            spawned_live_lan = true;
                        }
                        if enable_udp_punch_flag
                            && let Ok(sa) = live_lan_addr.parse::<std::net::SocketAddr>()
                            && sa.is_ipv4()
                        {
                            let live_udp = format!("udp://{sa}");
                            if tried.insert(live_udp.clone()) {
                                spawn_probe(&mut set, live_udp);
                                spawned_live_lan = true;
                            }
                        }
                        if spawned_live_lan && !wan_launched {
                            wan_defer_sleep
                                .as_mut()
                                .reset(tokio::time::Instant::now() + Duration::from_millis(280));
                        }
                    }
                }
                extra = &mut punch_fut, if punch_pending => {
                    punch_pending = false;
                    let mut spawned_extra: HashSet<String> = HashSet::new();
                    for a in extra {
                        if a.is_empty() || a.ends_with(":0") || !spawned_extra.insert(a.clone()) {
                            continue;
                        }
                        // Always dial freshly punched `udp://` candidates so stashed `ctrl_punch_udp` /
                        // `ctrl_punch_udp_v6` sockets whose 4-tuple pinholes just opened on the Host
                        // are claimed even when an earlier un-punched `t=0ms` probe saw the same `ip:port`!
                        let is_freshly_punched_udp = a.starts_with("udp://");
                        if tried.insert(a.clone()) || is_freshly_punched_udp {
                            spawn_probe(&mut set, a);
                        }
                    }
                }
                res = set.join_next(), if !set.is_empty() => {
                    if let Some(Ok(Ok(probe_res))) = res {
                        match probe_res {
                            Ok(stage_guard) => {
                                if !target_for_p2p.trim().is_empty()
                                    && stage_guard.host_id() != target_for_p2p.trim()
                                {
                                    drop(stage_guard);
                                    continue;
                                }
                                set.abort_all();
                                drop(set);
                                return Ok((stage_guard, TransportPathKind::DirectP2p));
                            }
                            Err(err) if is_terminal_host_auth_error(&err) => {
                                let is_cross = err.contains("cross-account")
                                    || err.contains("cross_account");
                                if !is_cross {
                                    set.abort_all();
                                    drop(set);
                                    return Err(err);
                                }
                                if best_auth_err.is_none() {
                                    best_auth_err = Some(err);
                                }
                            }
                            Err(_) => {}
                        }
                    }
                }
            }
        }
    };

    if !has_relay {
        let (stage_guard, kind) = direct_p2p_fut.await?;
        return finish_probe_stage_for_mode(stage_guard, kind, direct_only).await;
    }

    // Strict 3-Tier `LAN -> P2P -> Relay` Escalation Policy:
    // Tier 1 (Pure LAN) and Tier 2 (Active LAN/WAN P2P Hole-Punch) get a full exclusive Direct/P2P
    // budget BEFORE Tier 3 ever calls `POST /v1/mesh/relay/session` (`connect_via_relay_paths_probe`).
    // - Prevents nearby `<15ms` Relay nodes from stealing reachable LAN / Cone-NAT P2P sessions or
    //   writing spurious 1–4s Relay session records into account history.
    // - Whenever `direct_p2p_fut` exhausts all LAN + P2P candidates early, `tokio::select!` falls
    //   through to Tier 3 Relay in `0ms` without waiting for the budget timer!
    let p2p_exclusive_ms = if same_lan_subnet || has_same_subnet_v4 || has_lan_only_direct {
        (net_prof.lan_head_start_ms as u64).max(1_300)
    } else if has_ipv6_or_cgnat_candidate {
        (net_prof.ipv6_head_start_ms as u64).max(1_100)
    } else if has_any_direct_cands || (udp_punch_ok && (has_cloud_token || preferred_self_hosted.is_some())) {
        (net_prof.wan_ipv4_head_start_ms as u64).max(950)
    } else {
        120
    };
    let head_start = Duration::from_millis(p2p_exclusive_ms);
    let relay_tiebreak_ms = if udp_punch_ok && (has_cloud_token || preferred_self_hosted.is_some()) {
        (net_prof.relay_p2p_tiebreak_ms as u64).max(300)
    } else {
        net_prof.relay_p2p_tiebreak_ms as u64
    };
    let relay_tiebreak = Duration::from_millis(relay_tiebreak_ms);

    let (winning_stage, winning_kind) = {
        let mut direct_p2p_fut = Box::pin(direct_p2p_fut);
        let mut head_winner: Option<(ProbeStageAbortGuard, TransportPathKind)> = None;
        let mut p2p_exhausted = false;
        if !head_start.is_zero() {
            let timer = tokio::time::sleep(head_start);
            tokio::pin!(timer);
            tokio::select! {
                res = &mut direct_p2p_fut => {
                    match res {
                        Ok(ok) => head_winner = Some(ok),
                        Err(err) if is_terminal_host_auth_error(&err) => return Err(err),
                        Err(_) => p2p_exhausted = true,
                    }
                }
                _ = &mut timer => {}
            }
        }
        if let Some(winner) = head_winner {
            winner
        } else if p2p_exhausted {
            drop(direct_p2p_fut);
            connect_via_relay_paths_probe(
                cloud,
                access_token,
                self_user_id,
                self_device_id,
                self_device_name,
                self_os,
                &node.device_id,
                security_pin,
                preferred_self_hosted,
                preferred_official_node_id,
            )
            .await
            .map(|(st, k)| (ProbeStageAbortGuard::new(st), k))?
        } else {
            let relay_fut = async {
                connect_via_relay_paths_probe(
                    cloud,
                    access_token,
                    self_user_id,
                    self_device_id,
                    self_device_name,
                    self_os,
                    &node.device_id,
                    security_pin,
                    preferred_self_hosted,
                    preferred_official_node_id,
                )
                .await
                .map(|(st, k)| (ProbeStageAbortGuard::new(st), k))
            };
            tokio::pin!(relay_fut);

            tokio::select! {
                res = &mut direct_p2p_fut => {
                    match res {
                        Ok(ok) => {
                            kuku_proto::record_diag(
                                kuku_proto::DiagLevel::Info,
                                "net.connect",
                                &format!(
                                    "smart_connect winner={:?} target={} rtt={}ms",
                                    ok.1,
                                    node.device_id,
                                    ok.0.handshake_rtt_ms()
                                ),
                            );
                            ok
                        }
                        Err(p2p_err) => {
                            if is_terminal_host_auth_error(&p2p_err) {
                                return Err(p2p_err);
                            }
                            if same_lan_subnet {
                                kuku_proto::record_diag(
                                    kuku_proto::DiagLevel::Warn,
                                    "net.connect",
                                    &format!(
                                        "LAN direct failed for target={} (lan_cands={}): {p2p_err}; falling back to relay",
                                        node.device_id, lan_cands_count
                                    ),
                                );
                            }
                            relay_fut.await?
                        }
                    }
                }
                res = &mut relay_fut => {
                    match res {
                        Ok((relay_stage, relay_kind)) => {
                            // Dual-negotiate tie-breaker: when WAN Relay finishes just ahead of an in-flight
                            // direct P2P / hole-punch handshake, give P2P a bounded grace window (`relay_tiebreak`,
                            // 120ms default) to win zero-relay bandwidth & lower RTT cleanly.
                            if !relay_tiebreak.is_zero()
                                && let Ok(Ok((p2p_stage, p2p_kind))) =
                                    tokio::time::timeout(relay_tiebreak, &mut direct_p2p_fut).await
                            {
                                drop(relay_stage);
                                kuku_proto::record_diag(
                                    kuku_proto::DiagLevel::Info,
                                    "net.connect",
                                    &format!(
                                        "smart_connect tiebreak_winner={:?} target={} rtt={}ms",
                                        p2p_kind,
                                        node.device_id,
                                        p2p_stage.handshake_rtt_ms()
                                    ),
                                );
                                (p2p_stage, p2p_kind)
                            } else {
                                drop(direct_p2p_fut);
                                if same_lan_subnet {
                                    kuku_proto::record_diag(
                                        kuku_proto::DiagLevel::Warn,
                                        "net.connect",
                                        &format!(
                                            "smart_connect used {:?} instead of LAN for target={} rtt={}ms",
                                            relay_kind,
                                            node.device_id,
                                            relay_stage.handshake_rtt_ms()
                                        ),
                                    );
                                } else {
                                    kuku_proto::record_diag(
                                        kuku_proto::DiagLevel::Info,
                                        "net.connect",
                                        &format!(
                                            "smart_connect winner={:?} target={} rtt={}ms",
                                            relay_kind,
                                            node.device_id,
                                            relay_stage.handshake_rtt_ms()
                                        ),
                                    );
                                }
                                (relay_stage, relay_kind)
                            }
                        }
                        Err(relay_err) => {
                            if is_terminal_host_auth_error(&relay_err) {
                                return Err(relay_err);
                            }
                            match direct_p2p_fut.await {
                                Ok(ok) => ok,
                                Err(_) => {
                                    kuku_proto::record_diag(
                                        kuku_proto::DiagLevel::Error,
                                        "net.connect",
                                        &format!(
                                            "smart_connect failed for target={}: {relay_err}",
                                            node.device_id
                                        ),
                                    );
                                    return Err(relay_err);
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    finish_probe_stage_for_mode(winning_stage, winning_kind, direct_only).await
}

async fn collect_host_signal_addrs(
    active_base_url: &str,
    krp_port: u16,
    seed_wan: &[String],
) -> (Vec<String>, Vec<String>) {
    let lan_addrs = crate::discovery::detect_local_lan_ips(krp_port);
    let mut wan_addrs: Vec<String> = seed_wan.to_vec();

    // 1. Native Global Unicast IPv6 (`[2xxx:...]:krp_port` & `udp://[2xxx:...]:krp_port`)
    let prof = crate::net_profile::active_network_profile();
    append_global_ipv6_wan_and_udp_candidates(
        &lan_addrs,
        prof.enable_udp_hole_punch && prof.enable_ipv6_direct && krp_port > 0,
        &mut wan_addrs,
    );
    // 2. Zero-config router port mapping (`NAT-PMP` / `PCP` / `UPnP-IGD`)
    for mapped in crate::portmap::active_portmap_wan_addrs() {
        if !wan_addrs.contains(&mapped) {
            wan_addrs.push(mapped);
        }
    }
    // 3. Shared-socket `HostUdpMux` STUN + port-stride predictions (`udp://pub_ip:mapped_port`)
    for u in crate::udp_fast::active_host_discover_wan_udp_addrs(false, Duration::from_millis(120))
        .await
    {
        if !wan_addrs.contains(&u) {
            wan_addrs.push(u);
        }
    }
    // 4. Direct ISP public IPv4 (`krp_port` for DMZ / manual port-forwarded hosts)
    if let Some(stun_mapped) =
        crate::preflight::discover_stun_mapped_addr(0, Duration::from_millis(140)).await
    {
        let cand = std::net::SocketAddr::new(stun_mapped.ip(), krp_port).to_string();
        if !wan_addrs.contains(&cand) {
            wan_addrs.push(cand);
        }
    }
    let has_direct_wan_v4 = wan_addrs.iter().any(|w| {
        w.strip_prefix("udp://")
            .unwrap_or(w.as_str())
            .parse::<std::net::SocketAddr>()
            .ok()
            .is_some_and(|sa| sa.is_ipv4())
    });
    let proxy_active = crate::discovery::find_primary_physical_egress_v4_if_tun_active().is_some()
        || has_system_http_proxy_env();
    if !has_direct_wan_v4
        && !proxy_active
        && let Some(pub_ip) = CloudClient::new(active_base_url).cached_whoami_nonblocking()
    {
        let cand = match pub_ip.parse::<std::net::IpAddr>() {
            Ok(parsed) => std::net::SocketAddr::new(parsed, krp_port).to_string(),
            Err(_) => format!("{pub_ip}:{krp_port}"),
        };
        if !wan_addrs.contains(&cand) {
            wan_addrs.push(cand);
        }
    }
    (lan_addrs, wan_addrs)
}

/// Live runtime handle returned by [`spawn_cloud_mesh_agent`].
pub struct CloudMeshHandle {
    pub nodes: Arc<RwLock<Vec<MeshNodeSummary>>>,
    pub nodes_rev: Arc<std::sync::atomic::AtomicU64>,
    pub policy: Arc<RwLock<EntitlementPolicy>>,
    pub profile: Arc<RwLock<Option<(String, String)>>>,
    pub client_prefs_json: Arc<RwLock<Option<String>>>,
    pub profile_rev: Arc<std::sync::atomic::AtomicU64>,
    pub connected: Arc<std::sync::atomic::AtomicBool>,
    pub last_error: Arc<RwLock<Option<String>>>,
    pub auth_expired: Arc<std::sync::atomic::AtomicBool>,
    session_cloud_url: String,
    session_access_token: String,
    registration_state: Arc<RwLock<MeshDeviceRegistration>>,
    shutdown_tx: watch::Sender<bool>,
    reconnect_tx: watch::Sender<u64>,
    reregister_tx: watch::Sender<u64>,
}

impl CloudMeshHandle {
    pub fn snapshot_nodes(&self) -> Vec<MeshNodeSummary> {
        self.nodes.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn nodes_revision(&self) -> u64 {
        self.nodes_rev.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn latest_nodes(&self) -> (u64, Vec<MeshNodeSummary>) {
        let rev = self.nodes_rev.load(std::sync::atomic::Ordering::SeqCst);
        let list = self.nodes.read().map(|g| g.clone()).unwrap_or_default();
        (rev, list)
    }

    pub fn matches_session(&self, cloud_url: &str, access_token: &str) -> bool {
        self.session_cloud_url.trim().trim_end_matches('/')
            == cloud_url.trim().trim_end_matches('/')
            && self.session_access_token == access_token
    }

    pub fn matches_registration_endpoint(&self, krp_port: u16) -> bool {
        self.registration_state
            .read()
            .map(|r| r.krp_port == krp_port)
            .unwrap_or(false)
    }

    /// Updates cached device registration fields (such as custom host `display_name`) and
    /// immediately triggers an in-place `SignalEnvelope::RegisterDevice` frame on the live
    /// `/v1/signal` socket without tearing down the WebSocket or losing resolved `wan_addrs`.
    pub fn push_live_registration(
        &self,
        display_name: &str,
        requires_pin: Option<bool>,
        targets: Option<Vec<kuku_proto::RemoteTargetSummary>>,
    ) -> MeshDeviceRegistration {
        let snapshot = if let Ok(mut g) = self.registration_state.write() {
            let trimmed = display_name.trim();
            if !trimmed.is_empty() {
                g.display_name = trimmed.to_owned();
            }
            if let Some(pin) = requires_pin {
                g.requires_pin = pin;
            }
            if let Some(t) = targets {
                g.targets = t;
            }
            g.clone()
        } else {
            MeshDeviceRegistration {
                device_id: String::new(),
                display_name: display_name.trim().to_owned(),
                os_platform: String::new(),
                node_kind: RemoteNodeKind::WindowsDesktop,
                apk_flavor: None,
                public_key_hex: String::new(),
                krp_port: 0,
                lan_addrs: Vec::new(),
                wan_addrs: Vec::new(),
                requires_pin: requires_pin.unwrap_or(false),
                targets: targets.unwrap_or_default(),
            }
        };
        self.reregister_tx.send_modify(|v| *v = v.wrapping_add(1));
        snapshot
    }

    /// Triggers an immediate in-place `SignalEnvelope::RegisterDevice` frame on the live
    /// `/v1/signal` WebSocket using the current cached registration state.
    pub fn trigger_reregister(&self) {
        self.reregister_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn current_policy(&self) -> EntitlementPolicy {
        self.policy.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn latest_profile(&self) -> Option<(u64, String, String)> {
        let rev = self.profile_rev.load(std::sync::atomic::Ordering::SeqCst);
        if rev == 0 {
            return None;
        }
        let (name, avatar) = self.profile.read().ok()?.clone()?;
        Some((rev, name, avatar))
    }

    pub fn latest_client_prefs_json(&self) -> Option<String> {
        self.client_prefs_json.read().ok()?.clone()
    }

    pub fn is_online(&self) -> bool {
        self.connected.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.read().ok().and_then(|g| g.clone())
    }

    pub fn is_auth_expired(&self) -> bool {
        self.auth_expired.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Forces the `/v1/signal` WebSocket to immediately drop any blackholed socket and reconnect
    /// over the newly active OS network route (e.g. cellular <-> Wi-Fi switch).
    pub fn reconnect_now(&self) {
        self.reconnect_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Connects a local host (`KuKuVM` or Android Agent) or controller to `KuKu Cloud` `/v1/signal`:
/// - Registers device capabilities & LAN addresses,
/// - Keeps live node directory and `EntitlementPolicy` synchronized,
/// - Automatically dials reverse Relay tunnels when `SignalEnvelope::RelayOpen` arrives.
pub fn spawn_cloud_mesh_agent(
    cloud_base_url: String,
    access_token: String,
    registration: MeshDeviceRegistration,
    initial_policy: EntitlementPolicy,
    host_backend: Option<Arc<dyn RemoteHostBackend>>,
) -> CloudMeshHandle {
    spawn_cloud_mesh_agent_inner(
        cloud_base_url,
        access_token,
        registration,
        initial_policy,
        host_backend,
        false,
    )
}

/// Connects a host or controller to `KuKu Cloud` `/v1/signal` with optional `--handoff` fast-path
/// registration (`fast_initial_register == true` skips blocking STUN before the initial
/// `RegisterDevice` frame, then runs STUN in the background and invokes `trigger_reregister`).
pub fn spawn_cloud_mesh_agent_with_options(
    cloud_base_url: impl Into<String>,
    access_token: impl Into<String>,
    registration: MeshDeviceRegistration,
    host_backend: Option<Arc<dyn RemoteHostBackend>>,
    fast_initial_register: bool,
) -> Result<CloudMeshHandle, String> {
    let base = cloud_base_url.into();
    let tok = access_token.into();
    if base.trim().is_empty() {
        return Err("cloud_base_url must not be empty".into());
    }
    if tok.trim().is_empty() {
        return Err("access_token must not be empty".into());
    }
    let initial_policy = host_backend
        .as_ref()
        .map(|b| b.entitlement_policy())
        .unwrap_or_default();
    Ok(spawn_cloud_mesh_agent_inner(
        base,
        tok,
        registration,
        initial_policy,
        host_backend,
        fast_initial_register,
    ))
}

fn spawn_cloud_mesh_agent_inner(
    cloud_base_url: String,
    access_token: String,
    registration: MeshDeviceRegistration,
    initial_policy: EntitlementPolicy,
    host_backend: Option<Arc<dyn RemoteHostBackend>>,
    fast_initial_register: bool,
) -> CloudMeshHandle {
    let nodes = Arc::new(RwLock::new(Vec::new()));
    let nodes_rev = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let policy = Arc::new(RwLock::new(initial_policy));
    let profile = Arc::new(RwLock::new(None));
    let client_prefs_json = Arc::new(RwLock::new(None));
    let profile_rev = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let last_error = Arc::new(RwLock::new(None));
    let auth_expired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let session_cloud_url = cloud_base_url.clone();
    let session_access_token = access_token.clone();
    let initial_wan_addrs = registration.wan_addrs.clone();
    let registration_state = Arc::new(RwLock::new(registration));
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let (reconnect_tx, mut reconnect_rx) = watch::channel(0u64);
    let (reregister_tx, mut reregister_rx) = watch::channel(0u64);

    let nodes_task = Arc::clone(&nodes);
    let nodes_rev_task = Arc::clone(&nodes_rev);
    let policy_task = Arc::clone(&policy);
    let profile_task = Arc::clone(&profile);
    let client_prefs_task = Arc::clone(&client_prefs_json);
    let profile_rev_task = Arc::clone(&profile_rev);
    let connected_task = Arc::clone(&connected);
    let last_error_task = Arc::clone(&last_error);
    let auth_expired_task = Arc::clone(&auth_expired);
    let registration_task = Arc::clone(&registration_state);
    let reregister_tx_bg = reregister_tx.clone();
    let shutdown_rx_bg = shutdown_tx.subscribe();

    crate::spawn_detached("KuKu Cloud-signal", async move {
        let mut net_wake_rx = global_network_wake_sender().subscribe();
        let mut origin_idx: usize = 0;
        let mut fast_initial_pending = fast_initial_register;
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            let _ = net_wake_rx.borrow_and_update();
            let mut active_nic_fp =
                crate::discovery::compute_local_nic_fingerprint(&crate::discovery::detect_local_lan_ips(0));
            let (primary_base, fallback_bases) = resolve_effective_cloud_base_url(&cloud_base_url);
            let mut origins = vec![primary_base];
            for fb in fallback_bases {
                if !origins.contains(&fb) {
                    origins.push(fb);
                }
            }
            let active_base_url = origins[origin_idx % origins.len()].clone();
            let ws_url = http_base_to_ws_signal(&active_base_url);
            let _ = reconnect_rx.borrow_and_update();
            let mut fast_rebind = false;
            match client_ws_connect(&ws_url, "/v1/signal").await {
                Err(err) => {
                    origin_idx = origin_idx.wrapping_add(1);
                    connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                    if let Ok(mut eg) = last_error_task.write() {
                        *eg = Some(format!("signal connect failed: {err}"));
                    }
                }
                Ok((stream, mut rx_buf)) => {
                    origin_idx = 0;
                    if trusted_cloud_authority_pubkey().is_none() {
                        let base_for_pk = active_base_url.clone();
                        tokio::spawn(async move {
                            if let Ok(pk) = CloudClient::new(&base_for_pk).fetch_authority_pubkey().await {
                                set_trusted_cloud_authority_pubkey(Some(&pk));
                            }
                        });
                    }
                    let (mut reader, mut writer) = tokio::io::split(stream);
                let _ = reregister_rx.borrow_and_update();
                let mut reg_now = registration_task
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| MeshDeviceRegistration {
                        device_id: String::new(),
                        display_name: String::new(),
                        os_platform: String::new(),
                        node_kind: RemoteNodeKind::WindowsDesktop,
                        apk_flavor: None,
                        public_key_hex: String::new(),
                        krp_port: 0,
                        lan_addrs: Vec::new(),
                        wan_addrs: initial_wan_addrs.clone(),
                        requires_pin: false,
                        targets: Vec::new(),
                    });
                if let Some(ref b) = host_backend {
                    reg_now.targets = b.list_targets();
                    reg_now.requires_pin = b.requires_pin();
                }
                if reg_now.krp_port > 0 {
                    if fast_initial_pending {
                        fast_initial_pending = false;
                        let lan_list = crate::discovery::detect_local_lan_ips(reg_now.krp_port);
                        let mut wan_list = initial_wan_addrs.clone();
                        for a in &lan_list {
                            if a.starts_with('[') && !wan_list.contains(a) {
                                wan_list.push(a.clone());
                            }
                        }
                        reg_now.lan_addrs = lan_list;
                        reg_now.wan_addrs = wan_list;

                        let stun_base_url = active_base_url.clone();
                        let stun_port = reg_now.krp_port;
                        let stun_seed_wan = initial_wan_addrs.clone();
                        let stun_reg_state = Arc::clone(&registration_task);
                        let stun_reregister_tx = reregister_tx_bg.clone();
                        let stun_shutdown_rx = shutdown_rx_bg.clone();
                        tokio::spawn(async move {
                            let (lan_full, wan_full) = collect_host_signal_addrs(
                                &stun_base_url,
                                stun_port,
                                &stun_seed_wan,
                            )
                            .await;
                            if *stun_shutdown_rx.borrow() {
                                return;
                            }
                            if let Ok(mut rg) = stun_reg_state.write() {
                                rg.lan_addrs = lan_full;
                                rg.wan_addrs = wan_full;
                            }
                            stun_reregister_tx.send_modify(|v| *v = v.wrapping_add(1));
                        });
                    } else {
                        let (lan_list, wan_list) = collect_host_signal_addrs(
                            &active_base_url,
                            reg_now.krp_port,
                            &initial_wan_addrs,
                        )
                        .await;
                        reg_now.lan_addrs = lan_list;
                        reg_now.wan_addrs = wan_list;
                    }
                }
                if let Ok(mut rg) = registration_task.write() {
                    rg.lan_addrs = reg_now.lan_addrs.clone();
                    rg.wan_addrs = reg_now.wan_addrs.clone();
                    rg.requires_pin = reg_now.requires_pin;
                    rg.targets = reg_now.targets.clone();
                    reg_now.display_name = rg.display_name.clone();
                }
                let reg_msg = SignalEnvelope::RegisterDevice {
                    access_token: access_token.clone(),
                    registration: reg_now.clone(),
                };
                if let Ok(json) = serde_json::to_string(&reg_msg)
                    && write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                        .await
                        .is_err()
                    {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }

                let mut chunk = [0u8; 8192];
                let mut rx_frag: Option<(u8, Vec<u8>)> = None;
                let mut hb_interval = tokio::time::interval(Duration::from_secs(10));
                hb_interval.tick().await;
                let mut hb_ticks: u32 = 0;
                let mut last_server_rx = Instant::now();
                let (broker_tx, mut broker_rx) = mpsc::unbounded_channel::<SignalBrokerCmd>();
                let mut punch_waiters: HashMap<String, oneshot::Sender<Result<Vec<String>, String>>> =
                    HashMap::new();
                let mut relay_open_window: std::collections::VecDeque<Instant> =
                    std::collections::VecDeque::with_capacity(8);
                let mut punch_offer_window: std::collections::VecDeque<Instant> =
                    std::collections::VecDeque::with_capacity(8);
                let relay_dial_slots = Arc::new(tokio::sync::Semaphore::new(32));
                let broker_key = (
                    active_base_url.trim().trim_end_matches('/').to_owned(),
                    access_token.clone(),
                );
                struct SignalBrokerGuard {
                    key: (String, String),
                    tx: mpsc::UnboundedSender<SignalBrokerCmd>,
                }
                impl Drop for SignalBrokerGuard {
                    fn drop(&mut self) {
                        if let Some(map) = ACTIVE_SIGNAL_BROKERS.get()
                            && let Ok(mut bg) = map.write()
                            && bg.get(&self.key).is_some_and(|cur| cur.same_channel(&self.tx))
                        {
                            bg.remove(&self.key);
                        }
                    }
                }
                let _broker_guard = SignalBrokerGuard {
                    key: broker_key.clone(),
                    tx: broker_tx.clone(),
                };

                loop {
                    let mut peer_closed = false;
                    while let Ok(Some(ws_frame)) =
                        crate::ws::try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag)
                    {
                        match ws_frame {
                            WsFrame::Close => {
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                peer_closed = true;
                                break;
                            }
                            WsFrame::Ping(p) => {
                                let _ = write_ws_frame(&mut writer, 0xA, &p, true).await;
                            }
                            WsFrame::Text(txt) => {
                                if let Ok(env) = serde_json::from_str::<SignalEnvelope>(&txt) {
                                    match env {
                                        SignalEnvelope::HeartbeatAck { .. } => {
                                            connected_task.store(true, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        SignalEnvelope::Registered {
                                            policy: p,
                                            nodes: n,
                                            network_profile,
                                            relay_nodes,
                                            display_name,
                                            avatar,
                                            client_prefs_json: reg_prefs,
                                            ..
                                        } => {
                                            connected_task.store(true, std::sync::atomic::Ordering::SeqCst);
                                            if let Some(cp) = reg_prefs.filter(|s| !s.is_empty())
                                                && let Ok(mut cg) = client_prefs_task.write()
                                            {
                                                *cg = Some(cp);
                                            }
                                            if !display_name.is_empty() || !avatar.is_empty() {
                                                if let Ok(mut pg) = profile_task.write() {
                                                    *pg = Some((display_name, avatar));
                                                }
                                                profile_rev_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                            } else {
                                                let prof_cloud = CloudClient::new(&active_base_url);
                                                let prof_tok = access_token.clone();
                                                let prof_slot = Arc::clone(&profile_task);
                                                let prefs_slot = Arc::clone(&client_prefs_task);
                                                let prof_rev = Arc::clone(&profile_rev_task);
                                                crate::spawn_detached("kuku-profile-sync", async move {
                                                    if let Ok(prof) = prof_cloud.get_profile(&prof_tok).await {
                                                        if let Ok(mut pg) = prof_slot.write() {
                                                            *pg = Some((prof.display_name, prof.avatar));
                                                        }
                                                        if let Some(cp) = prof.client_prefs_json.filter(|s| !s.is_empty())
                                                            && let Ok(mut cg) = prefs_slot.write()
                                                        {
                                                            *cg = Some(cp);
                                                        }
                                                        prof_rev.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                                    }
                                                });
                                            }
                                            if let Some(np) = network_profile {
                                                let _ = crate::net_profile::apply_network_profile(*np, true);
                                            }
                                            if !relay_nodes.is_empty() {
                                                cache_official_relay_certs(
                                                    &active_base_url,
                                                    None,
                                                    relay_nodes,
                                                );
                                            }
                                            let warm_cloud = CloudClient::new(&active_base_url);
                                            let warm_tok = access_token.clone();
                                            let _ = peek_or_warm_official_relay_rtts(&warm_cloud, &warm_tok);
                                            if let Ok(mut bg) = ACTIVE_SIGNAL_BROKERS
                                                .get_or_init(|| RwLock::new(HashMap::new()))
                                                .write()
                                            {
                                                bg.insert(broker_key.clone(), broker_tx.clone());
                                            }
                                            if let Ok(mut eg) = last_error_task.write() {
                                                *eg = None;
                                            }
                                            if let Ok(mut pg) = policy_task.write() {
                                                *pg = p;
                                            }
                                            if let Ok(mut ng) = nodes_task.write() {
                                                *ng = n;
                                            }
                                            nodes_rev_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        SignalEnvelope::DirectorySnapshot { nodes: n } => {
                                            if let Ok(mut ng) = nodes_task.write() {
                                                *ng = n;
                                            }
                                            nodes_rev_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        SignalEnvelope::PolicyUpdated { policy: p } => {
                                            if let Ok(mut pg) = policy_task.write() {
                                                *pg = p;
                                            }
                                        }
                                        SignalEnvelope::ProfileUpdated {
                                            display_name,
                                            avatar,
                                            client_prefs_json: pushed_prefs,
                                            ..
                                        } => {
                                            if let Ok(mut pg) = profile_task.write() {
                                                *pg = Some((display_name, avatar));
                                            }
                                            if let Some(cp) = pushed_prefs.filter(|s| !s.is_empty())
                                                && let Ok(mut cg) = client_prefs_task.write()
                                            {
                                                *cg = Some(cp);
                                            }
                                            profile_rev_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        SignalEnvelope::NetworkProfileUpdated { network_profile } => {
                                            let _ = crate::net_profile::apply_network_profile(network_profile, true);
                                        }
                                        SignalEnvelope::CloudEndpointMigrated { directive } => {
                                            let allow_loopback = active_base_url.contains("127.0.0.1")
                                                || active_base_url.contains("localhost")
                                                || active_base_url.contains("[::1]");
                                            if crate::net_profile::apply_verified_endpoint_directive(
                                                &directive,
                                                allow_loopback,
                                            )
                                            .is_ok()
                                            {
                                                let new_clean = directive
                                                    .primary_cloud_base_url
                                                    .trim()
                                                    .trim_end_matches('/');
                                                if !new_clean.is_empty() && new_clean != active_base_url {
                                                    fast_rebind = true;
                                                    let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                                    break;
                                                }
                                            } else {
                                                tracing::warn!(
                                                    primary = %directive.primary_cloud_base_url,
                                                    "rejected CloudEndpointMigrated directive: failed offline Ed25519 root authority verification"
                                                );
                                            }
                                        }
                                        SignalEnvelope::RemoteAccountSignOut {
                                            target_device_id,
                                            ..
                                        } => {
                                            if target_device_id == reg_now.device_id {
                                                connected_task.store(
                                                    false,
                                                    std::sync::atomic::Ordering::SeqCst,
                                                );
                                                auth_expired_task.store(
                                                    true,
                                                    std::sync::atomic::Ordering::SeqCst,
                                                );
                                                let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                                return;
                                            }
                                        }
                                        SignalEnvelope::PunchHoleReady {
                                            session_id,
                                            host_addrs,
                                            ..
                                        } => {
                                            if let Some(waiter) = punch_waiters.remove(&session_id) {
                                                let _ = waiter.send(Ok(host_addrs));
                                            }
                                        }
                                        SignalEnvelope::RelayOpen {
                                            session_id,
                                            relay_ws_url,
                                            host_token,
                                            policy: session_policy,
                                            is_self_hosted,
                                            relay_cert,
                                            ..
                                        } => {
                                            let now_inst = Instant::now();
                                            while relay_open_window
                                                .front()
                                                .is_some_and(|t| now_inst.duration_since(*t) > Duration::from_secs(10))
                                            {
                                                relay_open_window.pop_front();
                                            }
                                            let rate_ok = relay_open_window.len() < 12;
                                            let host_tok_ok = !host_token.trim().is_empty()
                                                && host_token.len() <= 1024;
                                            let cloud_is_local = cloud_base_url.contains("127.0.0.1")
                                                || cloud_base_url.contains("localhost")
                                                || cloud_base_url.contains("[::1]");
                                            let target_ok = is_relay_open_target_allowed(
                                                &active_base_url,
                                                &relay_ws_url,
                                                is_self_hosted,
                                                relay_cert.as_ref(),
                                                cloud_is_local,
                                            );
                                            if rate_ok
                                                && host_tok_ok
                                                && target_ok
                                                && let Some(ref b) = host_backend
                                                && let Ok(permit) = Arc::clone(&relay_dial_slots).try_acquire_owned()
                                            {
                                                relay_open_window.push_back(now_inst);
                                                let sep = if relay_ws_url.contains('?') { '&' } else { '?' };
                                                let encoded_tok = percent_encode(host_token.trim());
                                                let host_url = format!("{relay_ws_url}{sep}role=host&token={encoded_tok}");
                                                if !is_self_hosted && !cloud_is_local {
                                                    crate::ws::mark_public_wan_relay_target(&host_url);
                                                }
                                                let backend_clone = Arc::clone(b);
                                                let effective_policy = if is_self_hosted {
                                                    None
                                                } else {
                                                    Some(session_policy)
                                                };
                                                let receipt_ctx = if is_self_hosted || session_id.trim().is_empty() {
                                                    None
                                                } else {
                                                    Some((
                                                        CloudClient::new(&active_base_url),
                                                        access_token.clone(),
                                                        session_id,
                                                    ))
                                                };
                                                tokio::spawn(async move {
                                                    let _permit = permit;
                                                    if let Some((cli, tok_r, sid_r)) = receipt_ctx {
                                                        let host_meter = crate::ws::get_or_create_relay_byte_meter(&sid_r, "host");
                                                        let (done_tx, mut done_rx) = watch::channel(false);
                                                        let cli_periodic = cli.clone();
                                                        let tok_periodic = tok_r.clone();
                                                        let sid_periodic = sid_r.clone();
                                                        let meter_periodic = Arc::clone(&host_meter);
                                                        tokio::spawn(async move {
                                                            let mut tick = tokio::time::interval(Duration::from_secs(15));
                                                            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                                                            tick.tick().await;
                                                            loop {
                                                                tokio::select! {
                                                                    _ = done_rx.changed() => break,
                                                                    _ = tick.tick() => {
                                                                        let tx_b = meter_periodic.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                                                                        let rx_b = meter_periodic.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                                                                        if tx_b > 0 || rx_b > 0 {
                                                                            let _ = cli_periodic.report_relay_traffic_receipt(
                                                                                &tok_periodic,
                                                                                &kuku_proto::RelayTrafficReceiptRequest {
                                                                                    session_id: sid_periodic.clone(),
                                                                                    role: "host".to_owned(),
                                                                                    tx_bytes: tx_b,
                                                                                    rx_bytes: rx_b,
                                                                                    closed: false,
                                                                                },
                                                                            ).await;
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        });
                                                        let _ = connect_host_to_relay_ws(
                                                            &host_url,
                                                            backend_clone,
                                                            effective_policy,
                                                        )
                                                        .await;
                                                        let _ = done_tx.send(true);
                                                        let tx_final = host_meter.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                                                        let rx_final = host_meter.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
                                                        crate::ws::remove_relay_byte_meter(&sid_r, "host");
                                                        let _ = cli.report_relay_traffic_receipt(
                                                            &tok_r,
                                                            &kuku_proto::RelayTrafficReceiptRequest {
                                                                session_id: sid_r,
                                                                role: "host".to_owned(),
                                                                tx_bytes: tx_final,
                                                                rx_bytes: rx_final,
                                                                closed: true,
                                                            },
                                                        ).await;
                                                    } else {
                                                        let _ = connect_host_to_relay_ws(
                                                            &host_url,
                                                            backend_clone,
                                                            effective_policy,
                                                        )
                                                        .await;
                                                    }
                                                });
                                            } else if !target_ok {
                                                tracing::warn!(
                                                    relay_ws_url = %relay_ws_url,
                                                    is_self_hosted,
                                                    "blocked untrusted or SSRF RelayOpen target from signaling channel"
                                                );
                                            } else if !rate_ok || !host_tok_ok {
                                                tracing::warn!(
                                                    rate_ok,
                                                    host_tok_ok,
                                                    "dropped RelayOpen from signaling channel due to rate limit or invalid host token"
                                                );
                                            } else if host_backend.is_some() {
                                                tracing::warn!(
                                                    session_id = %session_id,
                                                    "dropped RelayOpen: active relay session slots exhausted"
                                                );
                                            }
                                        }
                                        SignalEnvelope::PunchHoleOffer {
                                            session_id,
                                            controller_device_id,
                                            peer_addrs,
                                        } => {
                                            let now_inst = Instant::now();
                                            while punch_offer_window
                                                .front()
                                                .is_some_and(|t| now_inst.duration_since(*t) > Duration::from_secs(10))
                                            {
                                                punch_offer_window.pop_front();
                                            }
                                            if punch_offer_window.len() >= 4 {
                                                tracing::warn!("rate-limited excessive PunchHoleOffer burst on signaling channel");
                                            } else {
                                                punch_offer_window.push_back(now_inst);
                                                let cloud_is_local = cloud_base_url.contains("127.0.0.1")
                                                    || cloud_base_url.contains("localhost")
                                                    || cloud_base_url.contains("[::1]");
                                                let safe_peer_addrs =
                                                    sanitize_punch_hole_candidates(&peer_addrs, cloud_is_local);
                                                // Multi-layer NAT hole-punch:
                                                // 1. Fire staggered outbound UDP pinholes DIRECTLY from `HostUdpMux.socket`!
                                                // 2. Query fresh shared-socket STUN + port-stride + NAT-PMP/UPnP WAN endpoints
                                                //    and immediately report `PunchHoleReady` so `KuKu Cloud` wakes the controller
                                                //    AFTER the host's stateful NAT firewall pinhole is open!
                                                // 3. Also attempt reusable-port TCP simultaneous-open on `host_krp_port`.
                                                let offer_prof = crate::net_profile::active_network_profile();
                                                let allow_udp_punch = offer_prof.enable_udp_hole_punch
                                                    && crate::preflight::execute_udp_preflight().allows_wan_punch();
                                                let allow_tcp_simul = offer_prof.enable_tcp_simul_open;
                                                let host_krp_port = reg_now.krp_port;
                                                if allow_udp_punch && !safe_peer_addrs.is_empty() {
                                                    crate::udp_fast::active_host_punch_towards(&safe_peer_addrs);
                                                }
                                                for addr_str in safe_peer_addrs {
                                                    if addr_str.starts_with("udp://") {
                                                        continue;
                                                    }
                                                    if let Ok(sock_addr) = addr_str.parse::<std::net::SocketAddr>() {
                                                        if sock_addr.is_ipv6() && !offer_prof.enable_ipv6_direct {
                                                            continue;
                                                        }
                                                        if allow_tcp_simul {
                                                            tokio::spawn(async move {
                                                                let make_sock = || {
                                                                    if sock_addr.is_ipv4() {
                                                                        tokio::net::TcpSocket::new_v4()
                                                                    } else {
                                                                        tokio::net::TcpSocket::new_v6()
                                                                    }
                                                                };
                                                                if let Ok(s) = make_sock() {
                                                                    let _ = s.set_reuseaddr(true);
                                                                    #[cfg(unix)]
                                                                    let _ = s.set_reuseport(true);
                                                                    let bound_ok = if host_krp_port > 0 {
                                                                        let bind_local: std::net::SocketAddr =
                                                                            if sock_addr.is_ipv4() {
                                                                                ([0, 0, 0, 0], host_krp_port).into()
                                                                            } else {
                                                                                ([0u16; 8], host_krp_port).into()
                                                                            };
                                                                        s.bind(bind_local).is_ok()
                                                                    } else {
                                                                        false
                                                                    };
                                                                    if bound_ok {
                                                                        let _ = tokio::time::timeout(
                                                                            Duration::from_millis(1150),
                                                                            s.connect(sock_addr),
                                                                        )
                                                                        .await;
                                                                    } else if let Ok(fallback) = make_sock() {
                                                                        let _ = fallback.set_reuseaddr(true);
                                                                        let _ = tokio::time::timeout(
                                                                            Duration::from_millis(1150),
                                                                            fallback.connect(sock_addr),
                                                                        )
                                                                        .await;
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    }
                                                }
                                                if host_krp_port > 0 {
                                                    let mut fresh_host_addrs = Vec::new();
                                                    let detected = crate::discovery::detect_local_lan_ips(host_krp_port);
                                                    append_local_and_global_ipv6_punch_ready_addrs(
                                                        &detected,
                                                        allow_udp_punch,
                                                        offer_prof.enable_ipv6_direct,
                                                        &mut fresh_host_addrs,
                                                    );
                                                    for mapped in crate::portmap::active_portmap_wan_addrs() {
                                                        if !fresh_host_addrs.contains(&mapped) {
                                                            fresh_host_addrs.push(mapped);
                                                        }
                                                    }
                                                    if allow_udp_punch {
                                                        for u in crate::udp_fast::active_host_discover_wan_udp_addrs(
                                                            true,
                                                            Duration::from_millis(75),
                                                        )
                                                        .await
                                                        {
                                                            if !fresh_host_addrs.contains(&u) {
                                                                fresh_host_addrs.push(u);
                                                            }
                                                        }
                                                    }
                                                    let ans = SignalEnvelope::PunchHoleReady {
                                                        target_device_id: controller_device_id,
                                                        session_id,
                                                        host_addrs: fresh_host_addrs,
                                                    };
                                                    if let Ok(json) = serde_json::to_string(&ans) {
                                                        let _ = write_ws_frame(&mut writer, 0x1, json.as_bytes(), true).await;
                                                    }
                                                }
                                            }
                                        }
                                        SignalEnvelope::Error { code, message } => {
                                            if code != "target_offline" {
                                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                                if let Ok(mut eg) = last_error_task.write() {
                                                    *eg = Some(format!("{code}: {message}"));
                                                }
                                            }
                                            if matches!(code.as_str(), "unauthorized" | "register_denied") {
                                                auth_expired_task.store(true, std::sync::atomic::Ordering::SeqCst);
                                                let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                                return;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if peer_closed {
                        break;
                    }

                    tokio::select! {
                        biased;
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                return;
                            }
                        }
                        _ = net_wake_rx.changed() => {
                            let _ = net_wake_rx.borrow_and_update();
                            connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                            crate::ws::flush_dns_cache();
                            reset_network_transports();
                            let _ = tokio::time::timeout(
                                Duration::from_millis(80),
                                write_ws_frame(&mut writer, 0x8, &[], true),
                            )
                            .await;
                            fast_rebind = true;
                            break;
                        }
                        _ = reconnect_rx.changed() => {
                            connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                            crate::ws::flush_dns_cache();
                            reset_network_transports();
                            let _ = tokio::time::timeout(
                                Duration::from_millis(120),
                                write_ws_frame(&mut writer, 0x8, &[], true),
                            )
                            .await;
                            fast_rebind = true;
                            break;
                        }
                        _ = reregister_rx.changed() => {
                            let _ = reregister_rx.borrow_and_update();
                            if let Ok(latest) = registration_task.read() {
                                reg_now.display_name = latest.display_name.clone();
                                reg_now.requires_pin = latest.requires_pin;
                                reg_now.targets = latest.targets.clone();
                                reg_now.lan_addrs = latest.lan_addrs.clone();
                                reg_now.wan_addrs = latest.wan_addrs.clone();
                            }
                            if let Some(ref b) = host_backend {
                                reg_now.targets = b.list_targets();
                                reg_now.requires_pin = b.requires_pin();
                            }
                            let reg_msg = SignalEnvelope::RegisterDevice {
                                access_token: access_token.clone(),
                                registration: reg_now.clone(),
                            };
                            if let Ok(json) = serde_json::to_string(&reg_msg)
                                && write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                                    .await
                                    .is_err()
                            {
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                break;
                            }
                        }
                        cmd_opt = broker_rx.recv() => {
                            if let Some(cmd) = cmd_opt {
                                match cmd {
                                    SignalBrokerCmd::PunchHole {
                                        target_device_id,
                                        session_id,
                                        controller_addrs,
                                        reply_tx,
                                    } => {
                                        if let Ok(json) = serde_json::to_string(&SignalEnvelope::PunchHoleRequest {
                                            target_device_id,
                                            session_id: session_id.clone(),
                                            controller_addrs,
                                        }) {
                                            punch_waiters.insert(session_id.clone(), reply_tx);
                                            if write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                                                .await
                                                .is_err()
                                            {
                                                if let Some(tx) = punch_waiters.remove(&session_id) {
                                                    let _ = tx.send(Err("signal write failed".into()));
                                                }
                                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                                break;
                                            }
                                        }
                                    }
                                    SignalBrokerCmd::EphemeralBridge {
                                        target_device_id,
                                        session_id,
                                        relay_ws_url,
                                        host_token,
                                        reply_tx,
                                    } => {
                                        if let Ok(json) = serde_json::to_string(
                                            &SignalEnvelope::EphemeralSelfHostedBridge {
                                                target_device_id,
                                                session_id,
                                                relay_ws_url,
                                                host_token,
                                            },
                                        ) {
                                            let res = write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                                                .await
                                                .map_err(|e| e.to_string());
                                            let is_err = res.is_err();
                                            let _ = reply_tx.send(res);
                                            if is_err {
                                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        _ = hb_interval.tick() => {
                            if last_server_rx.elapsed() > Duration::from_secs(35) {
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                crate::ws::flush_dns_cache();
                                reset_network_transports();
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(120),
                                    write_ws_frame(&mut writer, 0x8, &[], true),
                                )
                                .await;
                                fast_rebind = true;
                                break;
                            }
                            let cur_nic_fp = crate::discovery::compute_local_nic_fingerprint(
                                &crate::discovery::detect_local_lan_ips(0),
                            );
                            if cur_nic_fp != active_nic_fp && cur_nic_fp != 0 {
                                active_nic_fp = cur_nic_fp;
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                crate::ws::flush_dns_cache();
                                reset_network_transports();
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(80),
                                    write_ws_frame(&mut writer, 0x8, &[], true),
                                )
                                .await;
                                fast_rebind = true;
                                break;
                            }
                            let _ = write_ws_frame(&mut writer, 0x9, &[], true).await;
                            hb_ticks = hb_ticks.wrapping_add(1);
                            let targets = host_backend
                                .as_ref()
                                .map(|b| b.list_targets())
                                .unwrap_or_default();
                            let (hb_lan, hb_wan) = if reg_now.krp_port > 0 && hb_ticks.is_multiple_of(3) {
                                collect_host_signal_addrs(
                                    &active_base_url,
                                    reg_now.krp_port,
                                    &initial_wan_addrs,
                                )
                                .await
                            } else {
                                (Vec::new(), Vec::new())
                            };
                            let hb = SignalEnvelope::Heartbeat {
                                device_id: reg_now.device_id.clone(),
                                targets,
                                lan_addrs: hb_lan,
                                wan_addrs: hb_wan,
                            };
                            if let Ok(json) = serde_json::to_string(&hb)
                                && write_ws_frame(&mut writer, 0x1, json.as_bytes(), true).await.is_err() {
                                    connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                    break;
                                }
                        }
                        read_res = reader.read(&mut chunk) => {
                            match read_res {
                                Ok(0) | Err(_) => {
                                    connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                    break;
                                }
                                Ok(n) => {
                                    last_server_rx = Instant::now();
                                    rx_buf.extend_from_slice(&chunk[..n]);
                                }
                            }
                        }
                    }
                }
            }
            }

            if *shutdown_rx.borrow() {
                break;
            }
            if !fast_rebind {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = net_wake_rx.changed() => {}
                    _ = reconnect_rx.changed() => {}
                    _ = tokio::time::sleep(Duration::from_millis(1200)) => {}
                }
            }
        }
    });

    CloudMeshHandle {
        nodes,
        nodes_rev,
        policy,
        profile,
        client_prefs_json,
        profile_rev,
        connected,
        last_error,
        auth_expired,
        session_cloud_url,
        session_access_token,
        registration_state,
        shutdown_tx,
        reconnect_tx,
        reregister_tx,
    }
}

static PREFER_OFFICIAL_RELAY_ONLY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Configures whether official Cloud relay scheduling should restrict exclusively to
/// `OfficialManaged` backbone nodes (`true`) or include verified `CommunityContributed` nodes (`false`).
pub fn set_prefer_official_relay_only(official_only: bool) {
    PREFER_OFFICIAL_RELAY_ONLY.store(official_only, std::sync::atomic::Ordering::Relaxed);
}

pub fn prefer_official_relay_only() -> bool {
    PREFER_OFFICIAL_RELAY_ONLY.load(std::sync::atomic::Ordering::Relaxed)
}

fn spawn_controller_relay_receipt_reporter(
    cloud: CloudClient,
    access_token: String,
    session_id: String,
    meter: Arc<crate::ws::RelayByteMeter>,
) {
    crate::spawn_detached("kuku-relay-ctrl-receipt", async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let mut idle_zero_conns = 0u8;
        loop {
            tick.tick().await;
            let active = meter.active_conns.load(std::sync::atomic::Ordering::Relaxed);
            let tx_b = meter.tx_bytes.load(std::sync::atomic::Ordering::Relaxed);
            let rx_b = meter.rx_bytes.load(std::sync::atomic::Ordering::Relaxed);
            if active == 0 {
                idle_zero_conns = idle_zero_conns.saturating_add(1);
                if idle_zero_conns >= 1 {
                    crate::ws::remove_relay_byte_meter(&session_id, "controller");
                    let _ = cloud
                        .report_relay_traffic_receipt(
                            &access_token,
                            &kuku_proto::RelayTrafficReceiptRequest {
                                session_id,
                                role: "controller".to_owned(),
                                tx_bytes: tx_b,
                                rx_bytes: rx_b,
                                closed: true,
                            },
                        )
                        .await;
                    break;
                }
            } else {
                idle_zero_conns = 0;
                if tx_b > 0 || rx_b > 0 {
                    let _ = cloud
                        .report_relay_traffic_receipt(
                            &access_token,
                            &kuku_proto::RelayTrafficReceiptRequest {
                                session_id: session_id.clone(),
                                role: "controller".to_owned(),
                                tx_bytes: tx_b,
                                rx_bytes: rx_b,
                                closed: false,
                            },
                        )
                        .await;
                }
            }
        }
    });
}

/// Opens a validated `https://` (or loopback `http://127.0.0.1:` / `http://localhost:`) URL in
/// the user's default system browser without exposing shell interpolation.
pub fn open_https_url_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let allowed = trimmed.starts_with("https://")
        || trimmed.starts_with("http://127.0.0.1:")
        || trimmed.starts_with("http://localhost:");
    if !allowed
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("refusing to open non-HTTPS or malformed external URL".to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("failed to launch browser: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("failed to launch browser: {e}"))?;
        Ok(())
    }
    #[cfg(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "android"),
        not(target_os = "ios")
    ))]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("failed to launch browser via xdg-open: {e}"))?;
        Ok(())
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = trimmed;
        Err("mobile external URL launch must use platform intent bridge".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kuku_proto::RemoteNodeKind;

    #[test]
    fn rate_limiter_enforces_narrowed_relay_quota() {
        let mut limiter = RelayRateLimiter::from_kbps(1_500);
        // Drain the burst (~93.75 KB)
        let _ = limiter.consume(120 * 1024);
        let delay = limiter.consume(30 * 1024);
        assert!(
            delay > Duration::from_millis(100),
            "sending past 1500 kbps burst must pace outbound packets, got {delay:?}"
        );
    }

    #[test]
    fn converts_http_url_to_ws_signal() {
        assert_eq!(
            http_base_to_ws_signal("http://127.0.0.1:17680/"),
            "ws://127.0.0.1:17680/v1/signal"
        );
        assert_eq!(
            http_base_to_ws_signal("https://cloud.kukuvm.com"),
            "wss://cloud.kukuvm.com/v1/signal"
        );
    }

    #[test]
    fn self_hosted_relays_persist_locally_without_cloud_sync() {
        let dir = std::env::temp_dir().join(format!("kuku-sh-test-{}", uuid::Uuid::new_v4()));
        let sample = vec![SelfHostedRelayNode {
            id: "home-nas".into(),
            name: "Home NAS Relay".into(),
            ws_url: "ws://192.168.1.50:17690".into(),
            access_token: Some("my-secret".into()),
            server_pubkey_hex: None,
        }];
        save_self_hosted_relays(&dir, &sample).unwrap();
        let loaded = load_self_hosted_relays(&dir);
        assert_eq!(loaded, sample);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn standby_self_hosted_persists_locally_and_clears() {
        let dir = std::env::temp_dir().join(format!("kuku-standby-sh-{}", uuid::Uuid::new_v4()));
        let cfg = StandbySelfHostedConfig {
            ws_url: "ws://192.168.1.99:17690".into(),
            room_id: "mac-home-room".into(),
            access_token: Some("room-secret".into()),
        };
        save_standby_self_hosted(&dir, &cfg).unwrap();
        assert_eq!(load_standby_self_hosted(&dir), Some(cfg));
        clear_standby_self_hosted(&dir);
        assert_eq!(load_standby_self_hosted(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn smart_connect_prefers_p2p_direct_before_relays() {
        use std::path::PathBuf;
        use std::sync::Mutex;
        use kuku_proto::{RemoteTargetSummary, TargetCapabilities};
        struct DummyHost {
            packets: Arc<Mutex<Vec<kuku_proto::KrpInputPacket>>>,
            owner_uid: Option<String>,
            trusted: crate::e2ee::TrustedControllerVault,
        }
        impl RemoteHostBackend for DummyHost {
            fn host_identity(&self) -> (String, String, String) {
                ("h-1".into(), "Local Mac".into(), "macos".into())
            }
            fn requires_pin(&self) -> bool { true }
            fn verify_pin(&self, pin: Option<&str>) -> bool { pin == Some("Abc#20269") }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(tid, proof, "Abc#20269"))
            }
            fn verify_trusted_controller(
                &self,
                pubkey_hex: &str,
            ) -> Option<kuku_proto::TrustedControllerEntry> {
                self.trusted.verify_and_touch(pubkey_hex, now_epoch_ms())
            }
            fn enroll_trusted_controller(
                &self,
                controller_id: &str,
                pubkey_hex: &str,
                client_name: &str,
                client_platform: &str,
            ) -> Option<kuku_proto::TrustedControllerEntry> {
                self.trusted.enroll(
                    controller_id,
                    pubkey_hex,
                    client_name,
                    client_platform,
                    Vec::new(),
                    now_epoch_ms(),
                )
            }
            fn bound_account_user_id(&self) -> Option<String> { self.owner_uid.clone() }
            fn staging_dir(&self) -> PathBuf { std::env::temp_dir() }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "vm-01".into(),
                    name: "VM".into(),
                    status: "running".into(),
                    resolution: (1280, 720),
                    refresh_rate: 60,
                    android_api: Some(34),
                    capabilities: TargetCapabilities::for_kukuvm_instance(false, 60),
                    battery_percent: None,
                }]
            }
            fn start_target(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn stop_target(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn clone_target(&self, _: &str, _: Option<&str>) -> Result<String, String> { Ok("vm-02".into()) }
            fn list_apps(&self, _: &str) -> Result<Vec<kuku_proto::RemoteAppEntry>, String> { Ok(vec![]) }
            fn launch_app(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String, String> { Ok("ok".into()) }
            fn install_staged_package(&self, _: &str, _: &Path, _: bool) -> Result<(Option<String>, String), String> { Ok((None, "ok".into())) }
            fn latest_frame_seq(&self, _: &str) -> Option<u32> { Some(1) }
            fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> { None }
            fn dispatch_input(&self, _: &str, pkt: kuku_proto::KrpInputPacket) -> Result<(), String> {
                self.packets.lock().unwrap().push(pkt);
                Ok(())
            }
        }

        let pkts = Arc::new(Mutex::new(Vec::new()));
        let trusted = crate::e2ee::TrustedControllerVault::in_memory();
        let (shut_tx, shut_rx) = watch::channel(false);
        let dummy = Arc::new(DummyHost {
            packets: Arc::clone(&pkts),
            owner_uid: Some("u-1".into()),
            trusted,
        });
        let bound_port = crate::server::spawn_krp_host_server(
            "127.0.0.1:0",
            Arc::clone(&dummy) as Arc<dyn RemoteHostBackend>,
            shut_rx,
        )
        .unwrap();
        let node = MeshNodeSummary {
            device_id: "h-1".into(),
            user_id: "u-1".into(),
            display_name: "Local Mac".into(),
            os_platform: "macos".into(),
            node_kind: RemoteNodeKind::KukuVmInstance,
            apk_flavor: None,
            public_key_hex: None,
            online: true,
            krp_port: bound_port,
            // Include one dead port AND the real local port -> P2P race picks real port
            lan_addrs: vec!["127.0.0.1:9".into(), format!("127.0.0.1:{bound_port}")],
            wan_addrs: vec![],
            requires_pin: true,
            targets: vec![],
            last_seen_ms: 0,
        };
        let bogus_sh = SelfHostedRelayNode {
            id: "unused".into(),
            name: "Should Not Be Used".into(),
            ws_url: "ws://127.0.0.1:9".into(),
            access_token: None,
            server_pubkey_hex: None,
        };
        // Cross-account caller u-attacker without PIN is no longer blocked client-side; it reaches
        // the host and requires credential/approval verification (`pin_or_token_required`).
        let cross_err = smart_connect_mesh_node(
            None,
            None,
            Some("u-attacker"),
            "ctrl-bad",
            "Tester",
            "macos",
            &node,
            None,
            Some(&bogus_sh),
            None,
        )
        .await
        .err()
        .unwrap();
        assert!(
            cross_err.contains("pin_or_token_required"),
            "unexpected cross-account unverified error: {cross_err}"
        );

        // Direct TCP handshake from mismatched account without PIN also prompts for PIN/token!
        let direct_cross_err = crate::client::KrpRemoteClient::connect_with_account(
            &format!("127.0.0.1:{bound_port}"),
            "Attacker",
            "macos",
            None,
            None,
            Some("u-attacker".into()),
        )
        .await
        .err()
        .unwrap();
        assert!(
            direct_cross_err.contains("pin_or_token_required"),
            "unexpected direct cross-account error: {direct_cross_err}"
        );

        // Zero Server-Trust: even a caller claiming matching `u-1` (e.g. forged by a compromised
        // Signaling Server) WITHOUT a signed CloudAccountLease, Security Code, or enrolled Ed25519 key MUST be rejected!
        let unenrolled_same_account_err = smart_connect_mesh_node(
            None,
            None,
            Some("u-1"),
            "ctrl-forged-by-signaling_server",
            "Forgedsignaling_server",
            "linux",
            &node,
            None,
            Some(&bogus_sh),
            None,
        )
        .await
        .err()
        .expect("forged same-account without PIN or Ed25519 whitelist must be rejected");
        assert!(
            unenrolled_same_account_err.contains("pin_or_token_required"),
            "unexpected error: {unenrolled_same_account_err}"
        );

        // Cross-account caller u-2 WITH valid Security Code succeeds cleanly via Direct P2P!
        let (cross_ok_cli, cross_ok_kind) = smart_connect_mesh_node(
            None,
            None,
            Some("u-2"),
            "ctrl-cross-ok",
            "CrossTester",
            "macos",
            &node,
            Some("Abc#20269".into()),
            Some(&bogus_sh),
            None,
        )
        .await
        .expect("cross-account caller with valid PIN must succeed");
        assert_eq!(cross_ok_kind, TransportPathKind::DirectP2p);
        cross_ok_cli.disconnect();
        crate::server::rotate_host_reconnect_secret_epoch();

        // First legitimate connection with Security Code enrolls the local Ed25519 controller keypair,
        // and subsequent connections succeed with 0 PIN prompts via Ed25519 signature!
        let (first_cli, _) = smart_connect_mesh_node(
            None,
            None,
            Some("u-1"),
            "ctrl-1",
            "Tester",
            "macos",
            &node,
            Some("Abc#20269".into()),
            Some(&bogus_sh),
            None,
        )
        .await
        .unwrap();
        first_cli.disconnect();
        crate::server::rotate_host_reconnect_secret_epoch();

        // Matching owner u-1 with enrolled Ed25519 controller key succeeds via Direct P2P with `security_pin = None`!
        let (client, kind) = smart_connect_mesh_node(
            None,
            None,
            Some("u-1"),
            "ctrl-1",
            "Tester",
            "macos",
            &node,
            None,
            Some(&bogus_sh),
            None,
        )
        .await
        .unwrap();
        assert_eq!(kind, TransportPathKind::DirectP2p);
        assert_eq!(client.transport_kind, TransportPathKind::DirectP2p);
        assert!(!client.via_relay);
        client.subscribe_stream("vm-01", 60).await.unwrap();
        client.send_hid_key(0x28, true).unwrap();
        client.send_text_commit("Hello KuKu").unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(pkts.lock().unwrap().len(), 2);
        client.disconnect();
        let _ = shut_tx.send(true);
    }

    #[tokio::test]
    async fn measure_relay_rtt_probes_live_healthz_and_rejects_unreachable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 512];
                    let _ = tokio::io::AsyncReadExt::read(&mut s, &mut buf).await;
                    let _ = tokio::io::AsyncWriteExt::write_all(
                        &mut s,
                        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                    )
                    .await;
                });
            }
        });
        let rtt = measure_relay_rtt_ms(&format!("ws://127.0.0.1:{port}")).await;
        assert!(rtt.is_some(), "live relay /healthz probe should succeed");
        let dead = measure_relay_rtt_ms("ws://127.0.0.1:9").await;
        assert!(dead.is_none(), "unreachable relay port must return None");
        srv.abort();
    }

    /// Regression guard for Android 1 MiB JVM WebView IPC thread (`Ipc.kt` -> `tokio::spawn`):
    /// every connection/OTA `Future` returned across crate boundaries MUST be heap-boxed (`<= 1 KiB`)
    /// so passing unpolled futures by value into `tauri::async_runtime::spawn` can never overflow stack.
    #[test]
    fn connection_and_ota_futures_fit_strict_mobile_ipc_stack_budget() {
        let cloud = CloudClient::new("https://cloud.kukuvm.com");
        let node = MeshNodeSummary {
            device_id: "kcremote-target".into(),
            user_id: "u-1".into(),
            display_name: "WinHost".into(),
            os_platform: "windows".into(),
            node_kind: RemoteNodeKind::WindowsDesktop,
            apk_flavor: None,
            public_key_hex: None,
            online: true,
            krp_port: 17582,
            lan_addrs: vec!["192.168.1.10:17582".into()],
            wan_addrs: vec!["203.0.113.10:17582".into()],
            requires_pin: false,
            targets: Vec::new(),
            last_seen_ms: 0,
        };

        let smart_fut = smart_connect_mesh_node(
            Some(&cloud),
            Some("tok"),
            Some("u-1"),
            "ctrl-1",
            "Phone",
            "android",
            &node,
            None,
            None,
            None,
        );
        let smart_sz = std::mem::size_of_val(&smart_fut);
        assert!(
            smart_sz <= 1024,
            "smart_connect_mesh_node future too large ({smart_sz} B > 1024 B); risk of Android IPC stack overflow"
        );

        let p2p_fut = probe_direct_p2p_only(
            Some(&cloud),
            Some("tok"),
            Some("u-1"),
            "ctrl-1",
            "Phone",
            "android",
            &node,
            None,
        );
        let p2p_sz = std::mem::size_of_val(&p2p_fut);
        assert!(
            p2p_sz <= 1024,
            "probe_direct_p2p_only future too large ({p2p_sz} B > 1024 B)"
        );

        let sh_node = SelfHostedRelayNode {
            id: "oss".into(),
            name: "OSS".into(),
            ws_url: "ws://127.0.0.1:17690".into(),
            access_token: Some("kuku_secret_1234".into()),
            server_pubkey_hex: None,
        };
        let p2p_sh_fut = probe_direct_p2p_only_with_self_hosted(
            None,
            None,
            None,
            "ctrl-1",
            "Phone",
            "android",
            &node,
            None,
            Some(&sh_node),
        );
        let p2p_sh_sz = std::mem::size_of_val(&p2p_sh_fut);
        assert!(
            p2p_sh_sz <= 1024,
            "probe_direct_p2p_only_with_self_hosted future too large ({p2p_sh_sz} B > 1024 B)"
        );

        let sh_smart_fut = smart_connect_self_hosted_peer(
            "ws://127.0.0.1:17690",
            "384920174",
            Some("kuku_secret_1234"),
            None,
            "ctrl-1",
            "Phone",
            "android",
            None,
        );
        let sh_smart_sz = std::mem::size_of_val(&sh_smart_fut);
        assert!(
            sh_smart_sz <= 1024,
            "smart_connect_self_hosted_peer future too large ({sh_smart_sz} B > 1024 B)"
        );

        let direct_cli_fut = crate::client::KrpRemoteClient::connect_with_account(
            "127.0.0.1:17582",
            "Phone",
            "android",
            None,
            None,
            None,
        );
        let direct_cli_sz = std::mem::size_of_val(&direct_cli_fut);
        assert!(
            direct_cli_sz <= 1024,
            "KrpRemoteClient::connect_with_account future too large ({direct_cli_sz} B > 1024 B)"
        );

        let relay_cli_fut = crate::client::KrpRemoteClient::connect_via_relay_with_account(
            "wss://relay.kukuvm.com/v1/relay/test",
            TransportPathKind::OfficialRelay,
            "Phone",
            "android",
            None,
            None,
            None,
        );
        let relay_cli_sz = std::mem::size_of_val(&relay_cli_fut);
        assert!(
            relay_cli_sz <= 1024,
            "KrpRemoteClient::connect_via_relay_with_account future too large ({relay_cli_sz} B > 1024 B)"
        );

        let ws_fut = crate::ws::client_ws_connect_with_caps("wss://relay.kukuvm.com/krp", "/krp");
        let ws_sz = std::mem::size_of_val(&ws_fut);
        assert!(
            ws_sz <= 512,
            "client_ws_connect_with_caps future too large ({ws_sz} B > 512 B)"
        );

        let upd_fut = cloud.check_smart_app_update(
            "kuku-remote",
            "android-arm64",
            "0.1.8.0038",
            "0.1.8.0038",
            1,
            true,
        );
        let upd_sz = std::mem::size_of_val(&upd_fut);
        assert!(
            upd_sz <= 1024,
            "check_smart_app_update future too large ({upd_sz} B > 1024 B)"
        );

        let dl_fut = CloudClient::download_verified_release_package_with_progress(
            "https://downloads.kukuvm.com/pkg.bin",
            "",
            Path::new("/tmp/pkg.bin"),
            |_, _, _| {},
        );
        let dl_sz = std::mem::size_of_val(&dl_fut);
        assert!(
            dl_sz <= 1024,
            "download_verified_release_package_with_progress future too large ({dl_sz} B > 1024 B)"
        );

        let sub_auth_fut =
            crate::client::submit_pending_auth(Some("att-1"), Some("host-1"), "123456", Some(true));
        let sub_auth_sz = std::mem::size_of_val(&sub_auth_fut);
        assert!(
            sub_auth_sz <= 1024,
            "submit_pending_auth future too large ({sub_auth_sz} B > 1024 B)"
        );
    }

    #[tokio::test]
    async fn parallel_range_download_reassembles_multi_megabyte_payload_and_verifies_sha256() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let total_len: usize = 2 * 1024 * 1024 + 137_913;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..total_len)
                .map(|i| ((i.wrapping_mul(31).wrapping_add(17)) & 0xFF) as u8)
                .collect(),
        );
        let digest = ring::digest::digest(&ring::digest::SHA256, &payload);
        let mut expected_sha = String::with_capacity(64);
        for b in digest.as_ref() {
            use std::fmt::Write as _;
            let _ = write!(&mut expected_sha, "{b:02x}");
        }

        let range_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_payload = Arc::clone(&payload);
        let srv_hits = Arc::clone(&range_hits);

        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let data = Arc::clone(&srv_payload);
                let hits = Arc::clone(&srv_hits);
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let mut read_total = 0usize;
                    loop {
                        let Ok(n) = s.read(&mut req_buf[read_total..]).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        read_total += n;
                        if req_buf[..read_total].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&req_buf[..read_total]);
                    let range_hdr = req_text.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("range") {
                            Some(v.trim().to_owned())
                        } else {
                            None
                        }
                    });
                    if let Some(r) = range_hdr
                        && let Some(spec) = r.strip_prefix("bytes=")
                        && let Some((st_s, en_s)) = spec.split_once('-')
                        && let (Ok(st), Ok(en)) = (st_s.parse::<usize>(), en_s.parse::<usize>())
                        && st <= en
                        && en < data.len()
                    {
                        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let slice = &data[st..=en];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {st}-{en}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len(),
                            slice.len()
                        );
                        let _ = s.write_all(hdr.as_bytes()).await;
                        let _ = s.write_all(slice).await;
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = s.write_all(hdr.as_bytes()).await;
                        let _ = s.write_all(&data).await;
                    }
                });
            }
        });

        let tmp_dir = std::env::temp_dir().join(format!("kuku-ota-range-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let dest_file = tmp_dir.join("release.bin");
        let progress_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let last_seen_dl = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let pc_ref = Arc::clone(&progress_calls);
        let dl_ref = Arc::clone(&last_seen_dl);

        let saved = CloudClient::download_verified_release_package_with_progress(
            &format!("http://127.0.0.1:{port}/release.bin"),
            &expected_sha,
            &dest_file,
            move |dl, _tot, _bps| {
                pc_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                dl_ref.store(dl, std::sync::atomic::Ordering::SeqCst);
            },
        )
        .await
        .expect("parallel range OTA download must succeed");

        assert_eq!(saved, dest_file);
        // 1 probe (bytes=0-0) + 4 parallel workers = 5 ranged requests
        assert!(
            range_hits.load(std::sync::atomic::Ordering::SeqCst) >= 5,
            "expected probe + 4 parallel range workers"
        );
        assert!(progress_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        assert_eq!(
            last_seen_dl.load(std::sync::atomic::Ordering::SeqCst),
            total_len as u64
        );
        let on_disk = std::fs::read(&dest_file).unwrap();
        assert_eq!(on_disk.len(), payload.len());
        assert_eq!(on_disk, *payload);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        srv.abort();
    }

    #[test]
    fn relay_open_ssrf_and_punch_hole_amplification_filters_block_forged_targets() {
        // Forged `is_self_hosted = true` pointing at an unconfigured LAN router IP MUST be blocked!
        assert!(
            !is_relay_open_target_allowed(
                "https://cloud.kukuvm.com",
                "ws://192.168.188.1:17690/v1/relay/room-1",
                true,
                None,
                false,
            ),
            "unconfigured RFC1918 LAN target in forged RelayOpen(is_self_hosted=true) must be blocked"
        );
        // Arbitrary non-relay path SSRF (`/admin/delete`) MUST be blocked even on public domains!
        assert!(
            !is_relay_open_target_allowed(
                "https://cloud.kukuvm.com",
                "wss://relay.example.com/admin/delete",
                true,
                None,
                false,
            ),
            "non-/v1/relay/ path must be blocked"
        );
        // Cloud metadata 169.254.169.254 MUST always be blocked!
        assert!(!is_relay_open_target_allowed(
            "https://cloud.kukuvm.com",
            "ws://169.254.169.254/v1/relay/meta",
            true,
            None,
            false,
        ));
        // Explicitly locally registered customer self-hosted LAN relay IS allowed on `/v1/relay/*`!
        register_trusted_self_hosted_ws_urls(["ws://192.168.188.77:17690"]);
        assert!(is_relay_open_target_allowed(
            "https://cloud.kukuvm.com",
            "ws://192.168.188.77:17690/v1/relay/room-ok",
            true,
            None,
            false,
        ));

        // PunchHoleOffer sanitization drops DNS/NTP/SSH (<1024), loopback, broadcast, multicast,
        // and caps valid public unicast candidates at 4.
        let raw_cands = vec![
            "udp://8.8.8.8:53".to_owned(),
            "udp://1.1.1.1:123".to_owned(),
            "127.0.0.1:17582".to_owned(),
            "udp://255.255.255.255:17582".to_owned(),
            "udp://224.0.0.1:17582".to_owned(),
            "udp://169.254.169.254:17582".to_owned(),
            "udp://198.51.100.10:45000".to_owned(), // RFC5737 documentation -> blocked
            "udp://1.0.0.1:41001".to_owned(),
            "1.0.0.2:41002".to_owned(),
            "udp://1.0.0.3:41003".to_owned(),
            "1.0.0.4:41004".to_owned(),
            "udp://1.0.0.5:41005".to_owned(),
        ];
        let clean = sanitize_punch_hole_candidates(&raw_cands, false);
        assert_eq!(
            clean,
            vec![
                "udp://1.0.0.1:41001",
                "1.0.0.2:41002",
                "udp://1.0.0.3:41003",
                "1.0.0.4:41004",
            ]
        );
    }

    #[test]
    fn peer_lan_locality_distinguishes_false_lan_true_lan_and_cgnat_overlay() {
        use std::net::Ipv4Addr;

        // 1. False-positive LAN: two remote PCs in different cities behind separate 192.168.1.0/24
        //    routers with completely different public WAN IPv4s MUST classify as DifferentWan!
        let my_home_lan = vec!["192.168.1.10:0".to_owned()];
        let my_wan_beijing = vec![Ipv4Addr::new(114, 240, 10, 20)];
        let peer_lan_shanghai = vec!["192.168.1.25:17582".to_owned()];
        let peer_wan_shanghai = vec![
            "180.168.55.90:17582".to_owned(),
            "udp://180.168.55.90:54321".to_owned(),
        ];
        assert_eq!(
            classify_peer_lan_locality(
                &my_home_lan,
                &my_wan_beijing,
                &peer_lan_shanghai,
                &peer_wan_shanghai,
            ),
            PeerLanLocality::DifferentWan,
            "identical 192.168.1.0/24 behind distinct public WAN IPs must NOT be treated as same_lan"
        );

        // 2. True same-LAN: matching public WAN IP (or same corporate NAT /24 pool), including
        //    multi-VLAN office subnets (10.10.1.x Wi-Fi <-> 10.10.2.x Ethernet) -> SameLan!
        let my_office_lan = vec!["10.10.1.15:0".to_owned()];
        let my_office_wan = vec![Ipv4Addr::new(223, 5, 5, 10)];
        let peer_office_lan = vec!["10.10.2.40:17582".to_owned()];
        let peer_office_wan = vec!["223.5.5.14:17582".to_owned()];
        assert_eq!(
            classify_peer_lan_locality(
                &my_office_lan,
                &my_office_wan,
                &peer_office_lan,
                &peer_office_wan,
            ),
            PeerLanLocality::SameLan
        );

        // 3. Unknown WAN IPv4 (offline LAN or cold start): matching /24 is SameLan, whereas
        //    unrelated foreign RFC1918 subnet (192.168.31.x vs 10.99.0.x) is RemoteWan!
        assert_eq!(
            classify_peer_lan_locality(
                &["192.168.31.10:0".to_owned()],
                &[],
                &["192.168.31.88:17582".to_owned()],
                &[],
            ),
            PeerLanLocality::SameLan
        );
        assert_eq!(
            classify_peer_lan_locality(
                &["192.168.31.10:0".to_owned()],
                &[],
                &["10.99.0.5:17582".to_owned()],
                &[],
            ),
            PeerLanLocality::RemoteWan
        );

        // 4. Shared CGNAT 100.64.0.0/10 or ULA fd7a:115c::/32 virtual overlay across different
        //    cities (distinct public WAN IPv4s) -> OverlayMesh!
        let my_with_overlay = vec![
            "192.168.1.10:0".to_owned(),
            "100.81.12.3:0".to_owned(),
        ];
        let peer_with_overlay = vec![
            "192.168.1.25:17582".to_owned(),
            "100.105.99.4:17582".to_owned(),
        ];
        assert_eq!(
            classify_peer_lan_locality(
                &my_with_overlay,
                &my_wan_beijing,
                &peer_with_overlay,
                &peer_wan_shanghai,
            ),
            PeerLanLocality::OverlayMesh
        );

        let my_with_ula = vec![
            "192.168.1.10:0".to_owned(),
            "[fd7a:115c:a1e0::101]:0".to_owned(),
        ];
        let peer_with_ula = vec![
            "192.168.1.25:17582".to_owned(),
            "[fd7a:115c:a1e0::202]:17582".to_owned(),
        ];
        assert_eq!(
            classify_peer_lan_locality(
                &my_with_ula,
                &my_wan_beijing,
                &peer_with_ula,
                &peer_wan_shanghai,
            ),
            PeerLanLocality::OverlayMesh
        );
    }

    #[test]
    fn punch_hole_cooldown_throttles_repeat_requests_and_resets_on_nic_change() {
        let mut table = PunchHoleCooldownTable::default();
        let t0 = Instant::now();
        let fp_wifi_a = crate::discovery::compute_local_nic_fingerprint(&[
            "192.168.1.10:0".to_owned(),
            "[240e:390:1234::5]:0".to_owned(),
        ]);
        // Ephemeral port change on the exact same NICs must yield the identical fingerprint
        let fp_wifi_a_diff_port = crate::discovery::compute_local_nic_fingerprint(&[
            "[240e:390:1234::5]:54321".to_owned(),
            "192.168.1.10:61002".to_owned(),
        ]);
        assert_eq!(fp_wifi_a, fp_wifi_a_diff_port);

        assert_eq!(
            table.check_or_reserve("dev-host-1", fp_wifi_a, t0),
            PunchHoleCooldownDecision::Allow
        );
        let sample_reply = vec!["udp://114.240.10.20:49152".to_owned()];
        table.record_response("dev-host-1", fp_wifi_a, &sample_reply);

        // Within 1500ms on unchanged NIC: throttled and returns cached host punch endpoints
        assert_eq!(
            table.check_or_reserve(
                "dev-host-1",
                fp_wifi_a_diff_port,
                t0 + Duration::from_millis(800),
            ),
            PunchHoleCooldownDecision::Throttle {
                cached_addrs: sample_reply,
            }
        );

        // Distinct target device ID is independent and permitted immediately
        assert_eq!(
            table.check_or_reserve("dev-host-2", fp_wifi_a, t0 + Duration::from_millis(800)),
            PunchHoleCooldownDecision::Allow
        );

        // Local NIC switch (e.g. Wi-Fi -> cellular) within 1500ms bypasses cooldown immediately!
        let fp_cellular =
            crate::discovery::compute_local_nic_fingerprint(&["10.148.22.9:0".to_owned()]);
        assert_ne!(fp_wifi_a, fp_cellular);
        assert_eq!(
            table.check_or_reserve("dev-host-1", fp_cellular, t0 + Duration::from_millis(950)),
            PunchHoleCooldownDecision::Allow
        );

        // After >= 1500ms (e.g. 1.6s post-Relay silent P2P upgrade probe) with unchanged NIC: permitted!
        assert_eq!(
            table.check_or_reserve("dev-host-1", fp_cellular, t0 + Duration::from_millis(2600)),
            PunchHoleCooldownDecision::Allow
        );
    }

    #[test]
    fn global_ipv6_udp_punch_candidates_generate_and_pass_sanitization() {
        let local_detected = vec![
            "192.168.31.18:17582".to_owned(),
            "[2408:8220:4a11:2233::88]:17582".to_owned(),
            "[fd7a:115c:a1e0::12]:17582".to_owned(),
        ];

        let mut wan_addrs = Vec::new();
        append_global_ipv6_wan_and_udp_candidates(&local_detected, true, &mut wan_addrs);
        assert!(wan_addrs.contains(&"[2408:8220:4a11:2233::88]:17582".to_owned()));
        assert!(wan_addrs.contains(&"udp://[2408:8220:4a11:2233::88]:17582".to_owned()));
        assert!(
            !wan_addrs.contains(&"udp://[fd7a:115c:a1e0::12]:17582".to_owned()),
            "overlay ULA IPv6 must not synthesize global WAN udp:// automatically"
        );

        let mut ready_addrs = Vec::new();
        append_local_and_global_ipv6_punch_ready_addrs(
            &local_detected,
            true,
            true,
            &mut ready_addrs,
        );
        assert!(ready_addrs.contains(&"udp://192.168.31.18:17582".to_owned()));
        assert!(ready_addrs.contains(&"[2408:8220:4a11:2233::88]:17582".to_owned()));
        assert!(ready_addrs.contains(&"udp://[2408:8220:4a11:2233::88]:17582".to_owned()));

        // Verify `sanitize_punch_hole_candidates` preserves global IPv6 TCP & UDP even behind 4 IPv4 WAN candidates
        // while rejecting Fake-IP `198.18.0.0/15`, documentation `2001:db8::/32`, Fake-IPv6 `fdfe:dcba::`, and <1024 ports.
        let controller_offer = vec![
            "udp://114.240.10.20:51001".to_owned(),
            "udp://114.240.10.20:51002".to_owned(),
            "114.240.10.20:51001".to_owned(),
            "114.240.10.20:52010".to_owned(),
            "udp://198.18.0.55:53000".to_owned(),
            "udp://[2001:db8::1]:17582".to_owned(),
            "udp://[fdfe:dcba:9876::1]:17582".to_owned(),
            "udp://[2408:8220:4a11:9999::7]:80".to_owned(),
            "udp://[2408:8220:4a11:9999::7]:54321".to_owned(),
            "[2408:8220:4a11:9999::7]:54322".to_owned(),
        ];
        let sanitized = sanitize_punch_hole_candidates(&controller_offer, false);
        assert!(sanitized.contains(&"udp://[2408:8220:4a11:9999::7]:54321".to_owned()));
        assert!(sanitized.contains(&"[2408:8220:4a11:9999::7]:54322".to_owned()));
        assert!(!sanitized.iter().any(|s| s.contains("198.18.")));
        assert!(!sanitized.iter().any(|s| s.contains("2001:db8")));
        assert!(!sanitized.iter().any(|s| s.contains("fdfe:dcba")));
        assert!(!sanitized.iter().any(|s| s.ends_with(":80")));
    }

    #[test]
    fn ssrf_ws_target_filter_blocks_ipv4_mapped_ipv6_cgnat_benchmark_and_link_local() {
        for url in [
            "ws://[::ffff:127.0.0.1]:17690/v1/relay/x",
            "ws://[::ffff:192.168.1.1]:17690/v1/relay/x",
            "ws://100.64.0.1:17690/v1/relay/x",
            "ws://[::ffff:100.100.100.200]:17690/v1/relay/x",
            "ws://198.18.0.1:17690/v1/relay/x",
            "ws://198.19.255.254:17690/v1/relay/x",
            "ws://0.0.0.1:17690/v1/relay/x",
            "ws://[fe80::1]:17690/v1/relay/x",
            "ws://[febf::1234]:17690/v1/relay/x",
        ] {
            assert!(
                is_ssrf_internal_ws_target(url, false),
                "expected {url} to be blocked when allow_trusted_local_self_hosted=false"
            );
            assert!(
                is_ssrf_internal_ws_target(url, true),
                "expected unconfigured {url} to be blocked even when allow_trusted_local_self_hosted=true"
            );
        }

        assert!(!is_ssrf_internal_ws_target(
            "wss://1.1.1.1:17690/v1/relay/x",
            false
        ));
        assert!(!is_ssrf_internal_ws_target(
            "wss://[2606:4700:4700::1111]:443/v1/relay/x",
            false
        ));
    }

    #[tokio::test]
    async fn relay_meter_drop_guard_and_controller_receipt_skip_t0_immediate_tick() {
        // 1. Cancelled relay probe (guard dropped without `.defuse()`) cleans up immediately
        let sid_cancel = format!("drop-cancel-{}", uuid::Uuid::new_v4());
        let _m1 = crate::ws::get_or_create_relay_byte_meter(&sid_cancel, "controller");
        {
            let _guard = RelayMeterDropGuard::new(sid_cancel.clone(), "controller");
            assert!(crate::ws::lookup_relay_byte_meter(&sid_cancel, "controller").is_some());
        }
        assert!(
            crate::ws::lookup_relay_byte_meter(&sid_cancel, "controller").is_none(),
            "cancelled relay probe must remove its meter entry on drop"
        );

        // 2. Defused guard hands ownership to `spawn_controller_relay_receipt_reporter`, which
        //    consumes the initial `t=0ms` interval tick instead of immediately firing/evicting at t=0ms!
        let sid_ok = format!("drop-defuse-{}", uuid::Uuid::new_v4());
        let m2 = crate::ws::get_or_create_relay_byte_meter(&sid_ok, "controller");
        {
            let mut guard = RelayMeterDropGuard::new(sid_ok.clone(), "controller");
            guard.defuse();
        }
        assert!(
            crate::ws::lookup_relay_byte_meter(&sid_ok, "controller").is_some(),
            "defused guard must preserve meter in RELAY_SESSION_METERS"
        );

        spawn_controller_relay_receipt_reporter(
            CloudClient::new("http://127.0.0.1:9"),
            "tok-test".to_owned(),
            sid_ok.clone(),
            m2,
        );
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            crate::ws::lookup_relay_byte_meter(&sid_ok, "controller").is_some(),
            "spawn_controller_relay_receipt_reporter must consume initial t=0ms tick and wait 15s"
        );
        crate::ws::remove_relay_byte_meter(&sid_ok, "controller");
    }

    #[tokio::test]
    async fn cloud_mesh_handle_push_live_registration_and_directory_snapshot_rev() {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accept_ref = Arc::clone(&accept_count);
        let saw_second_reg = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second_ref = Arc::clone(&saw_second_reg);

        tokio::spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            accept_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let Ok((_path, mut stream)) = crate::ws::accept_ws_upgrade(tcp).await else {
                return;
            };
            let mut buf = Vec::with_capacity(4096);
            let mut frag = None;
            let mut tmp = [0u8; 4096];
            loop {
                while let Ok(Some(frame)) = crate::ws::try_pop_ws_frame_stateful(&mut buf, &mut frag) {
                    if let crate::ws::WsFrame::Text(txt) = frame
                        && let Ok(env) = serde_json::from_str::<SignalEnvelope>(&txt)
                    {
                        match env {
                            SignalEnvelope::RegisterDevice { registration, .. } => {
                                let node = MeshNodeSummary {
                                    device_id: registration.device_id.clone(),
                                    user_id: "u-test".into(),
                                    display_name: registration.display_name.clone(),
                                    os_platform: "macos".into(),
                                    node_kind: RemoteNodeKind::MacOsDesktop,
                                    apk_flavor: None,
                                    public_key_hex: None,
                                    online: true,
                                    krp_port: registration.krp_port,
                                    lan_addrs: registration.lan_addrs.clone(),
                                    wan_addrs: registration.wan_addrs.clone(),
                                    requires_pin: registration.requires_pin,
                                    targets: vec![],
                                    last_seen_ms: 1,
                                };
                                if registration.display_name == "Host-After-Live" {
                                    assert_eq!(
                                        registration.wan_addrs,
                                        vec!["198.51.100.7:17580".to_owned()],
                                        "live rename must preserve existing wan_addrs"
                                    );
                                    second_ref.store(true, std::sync::atomic::Ordering::SeqCst);
                                    let snap = SignalEnvelope::DirectorySnapshot {
                                        nodes: vec![node],
                                    };
                                    let _ = crate::ws::write_ws_frame(
                                        &mut stream,
                                        0x1,
                                        serde_json::to_string(&snap).unwrap().as_bytes(),
                                        false,
                                    )
                                    .await;
                                } else {
                                    let reply = SignalEnvelope::Registered {
                                        device_id: registration.device_id,
                                        policy: EntitlementPolicy::pioneer_free(),
                                        nodes: vec![node],
                                        network_profile: None,
                                        relay_nodes: vec![],
                                        display_name: "Owner".into(),
                                        avatar: String::new(),
                                        client_prefs_json: None,
                                    };
                                    let _ = crate::ws::write_ws_frame(
                                        &mut stream,
                                        0x1,
                                        serde_json::to_string(&reply).unwrap().as_bytes(),
                                        false,
                                    )
                                    .await;
                                }
                            }
                            SignalEnvelope::Heartbeat { .. } => {}
                            _ => {}
                        }
                    }
                }
                match stream.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
        });

        let reg = MeshDeviceRegistration {
            device_id: "dev-rename-test".into(),
            display_name: "Host-Before".into(),
            os_platform: "macos".into(),
            node_kind: RemoteNodeKind::MacOsDesktop,
            apk_flavor: None,
            public_key_hex: String::new(),
            krp_port: 0,
            lan_addrs: vec![],
            wan_addrs: vec!["198.51.100.7:17580".into()],
            requires_pin: false,
            targets: vec![],
        };
        let handle = spawn_cloud_mesh_agent(
            format!("http://127.0.0.1:{port}"),
            "tok-test".into(),
            reg,
            EntitlementPolicy::pioneer_free(),
            None,
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        while handle.nodes_revision() == 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let (rev1, nodes1) = handle.latest_nodes();
        assert!(rev1 >= 1);
        assert_eq!(nodes1[0].display_name, "Host-Before");
        assert!(handle.matches_session(&format!("http://127.0.0.1:{port}/"), "tok-test"));
        assert!(handle.matches_registration_endpoint(0));

        let snap_reg = handle.push_live_registration("Host-After-Live", None, None);
        assert_eq!(snap_reg.display_name, "Host-After-Live");
        assert_eq!(snap_reg.wan_addrs, vec!["198.51.100.7:17580".to_owned()]);

        let deadline2 = Instant::now() + Duration::from_secs(3);
        while handle.nodes_revision() <= rev1 && Instant::now() < deadline2 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let (rev2, nodes2) = handle.latest_nodes();
        assert!(rev2 > rev1, "DirectorySnapshot must advance nodes_revision");
        assert_eq!(nodes2[0].display_name, "Host-After-Live");
        assert!(saw_second_reg.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            accept_count.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "in-place rename must reuse the active signal WebSocket without reconnect"
        );
        handle.shutdown();
    }

    #[tokio::test]
    async fn fast_initial_register_registers_immediately_and_supports_trigger_reregister() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let reg_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reg_count_srv = Arc::clone(&reg_count);

        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 2048];
            while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                req_buf.extend_from_slice(&tmp[..n]);
            }
            let req_text = String::from_utf8_lossy(&req_buf);
            let sec_key = req_text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                        Some(v.trim().to_owned())
                    } else {
                        None
                    }
                })
                .unwrap();
            let accept_hdr = crate::ws::compute_ws_accept_key(&sec_key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_hdr}\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).await.unwrap();

            let (mut reader, mut writer) = tokio::io::split(stream);
            let mut rx_buf = Vec::new();
            let mut rx_frag = None;
            let mut buf = [0u8; 4096];
            loop {
                while let Ok(Some(frame)) = crate::ws::try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag) {
                    match frame {
                        crate::ws::WsFrame::Text(txt) => {
                            if let Ok(SignalEnvelope::RegisterDevice { registration, .. }) =
                                serde_json::from_str::<SignalEnvelope>(&txt)
                            {
                                let count = reg_count_srv
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                                    + 1;
                                let snap = SignalEnvelope::DirectorySnapshot {
                                    nodes: vec![MeshNodeSummary {
                                        device_id: registration.device_id,
                                        user_id: "u-test".into(),
                                        display_name: registration.display_name,
                                        os_platform: registration.os_platform,
                                        node_kind: registration.node_kind,
                                        apk_flavor: registration.apk_flavor,
                                        public_key_hex: Some(registration.public_key_hex),
                                        krp_port: registration.krp_port,
                                        lan_addrs: registration.lan_addrs,
                                        wan_addrs: registration.wan_addrs,
                                        requires_pin: registration.requires_pin,
                                        online: true,
                                        last_seen_ms: now_epoch_ms(),
                                        targets: registration.targets,
                                    }],
                                };
                                let json = serde_json::to_string(&snap).unwrap();
                                let _ = crate::ws::write_ws_frame(
                                    &mut writer,
                                    0x1,
                                    json.as_bytes(),
                                    false,
                                )
                                .await;
                                if count >= 2 {
                                    return;
                                }
                            }
                        }
                        crate::ws::WsFrame::Ping(p) => {
                            let _ = crate::ws::write_ws_frame(&mut writer, 0xA, &p, false).await;
                        }
                        crate::ws::WsFrame::Close => return,
                        _ => {}
                    }
                }
                let n = reader.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                rx_buf.extend_from_slice(&buf[..n]);
            }
        });

        let reg = MeshDeviceRegistration {
            device_id: "dev-fast-handoff".into(),
            display_name: "FastHandoffHost".into(),
            os_platform: "macos".into(),
            node_kind: RemoteNodeKind::MacOsDesktop,
            apk_flavor: None,
            public_key_hex: String::new(),
            krp_port: 17582,
            lan_addrs: vec![],
            wan_addrs: vec![],
            requires_pin: false,
            targets: vec![],
        };
        let t0 = Instant::now();
        let handle = spawn_cloud_mesh_agent_with_options(
            format!("http://127.0.0.1:{port}"),
            "tok-fast",
            reg,
            None,
            true,
        )
        .expect("spawn_cloud_mesh_agent_with_options");

        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.nodes_revision() == 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            handle.nodes_revision() >= 1,
            "fast_initial_register must publish initial DirectorySnapshot promptly (elapsed {:?})",
            t0.elapsed()
        );
        let rev1 = handle.nodes_revision();
        handle.trigger_reregister();

        let deadline2 = Instant::now() + Duration::from_secs(3);
        while handle.nodes_revision() <= rev1 && Instant::now() < deadline2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            reg_count.load(std::sync::atomic::Ordering::SeqCst) >= 2,
            "trigger_reregister / background STUN must push second RegisterDevice"
        );
        handle.shutdown();
    }

    #[tokio::test]
    async fn zero_login_self_hosted_punches_udp_direct_p2p_and_falls_back_to_relay() {
        use std::path::PathBuf;
        use std::sync::Mutex;
        use kuku_proto::{RemoteTargetSummary, TargetCapabilities};
        use tokio::io::AsyncWriteExt;

        struct ZeroLoginHost {
            dev_id: String,
            owner_uid: Option<String>,
            packets: Arc<Mutex<Vec<kuku_proto::KrpInputPacket>>>,
            keypair: crate::e2ee::HostIdentityKeypair,
        }
        impl RemoteHostBackend for ZeroLoginHost {
            fn host_identity(&self) -> (String, String, String) {
                (self.dev_id.clone(), "OSS Self-Hosted Mac".into(), "macos".into())
            }
            fn host_identity_keypair(&self) -> Option<&crate::e2ee::HostIdentityKeypair> {
                Some(&self.keypair)
            }
            fn requires_pin(&self) -> bool {
                true
            }
            fn verify_pin(&self, pin: Option<&str>) -> bool {
                pin == Some("Pin#889900")
            }
            fn verify_pin_channel_bound(&self, tid: &[u8; 32], proof: &str) -> Option<bool> {
                Some(crate::e2ee::verify_exact_pin_channel_binding(
                    tid,
                    proof,
                    "Pin#889900",
                ))
            }
            fn bound_account_user_id(&self) -> Option<String> {
                self.owner_uid.clone()
            }
            fn staging_dir(&self) -> PathBuf {
                std::env::temp_dir()
            }
            fn list_targets(&self) -> Vec<RemoteTargetSummary> {
                vec![RemoteTargetSummary {
                    id: "desk-0".into(),
                    name: "Desktop".into(),
                    status: "running".into(),
                    resolution: (1920, 1080),
                    refresh_rate: 60,
                    android_api: None,
                    capabilities: TargetCapabilities::for_kukuvm_instance(false, 60),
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
                Ok("desk-1".into())
            }
            fn list_apps(&self, _: &str) -> Result<Vec<kuku_proto::RemoteAppEntry>, String> {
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
                Some(1)
            }
            fn latest_rgba_frame(&self, _: &str) -> Option<(u32, u32, u32, u16, Arc<Vec<u8>>)> {
                None
            }
            fn dispatch_input(
                &self,
                _: &str,
                pkt: kuku_proto::KrpInputPacket,
            ) -> Result<(), String> {
                self.packets.lock().unwrap().push(pkt);
                Ok(())
            }
        }

        // 1. Start minimal in-process self-hosted relay supporting:
        //    - Built-in RFC 5389 STUN Binding Responder on `127.0.0.1:<relay_port>` UDP
        //    - `GET /v1/self-hosted/signal` WS (`RegisterHost`, `Heartbeat`, `PunchHoleOffer` -> `PunchHoleReady`)
        //    - `POST /v1/self-hosted/punch` HTTP
        //    - `GET /v1/relay/{room}` WS byte-bridge
        let secret = "kuku_zero_login_p2p_key";
        let tcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_port = tcp_listener.local_addr().unwrap().port();
        let udp_listener =
            tokio::net::UdpSocket::bind(("127.0.0.1", relay_port)).await.unwrap();

        let stun_task = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            while let Ok((n, src)) = udp_listener.recv_from(&mut buf).await {
                if n == 20
                    && buf[0..2] == [0x00, 0x01]
                    && buf[4..8] == [0x21, 0x12, 0xA4, 0x42]
                {
                    let mut resp = [0u8; 32];
                    resp[0..2].copy_from_slice(&[0x01, 0x01]);
                    resp[2..4].copy_from_slice(&12u16.to_be_bytes());
                    resp[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
                    resp[8..20].copy_from_slice(&buf[8..20]);
                    resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
                    resp[22..24].copy_from_slice(&8u16.to_be_bytes());
                    resp[25] = 0x01;
                    resp[26..28].copy_from_slice(&(src.port() ^ 0x2112).to_be_bytes());
                    if let std::net::IpAddr::V4(v4) = src.ip() {
                        resp[28..32]
                            .copy_from_slice(&(u32::from(v4) ^ 0x2112_A442).to_be_bytes());
                        let _ = udp_listener.send_to(&resp, src).await;
                    }
                }
            }
        });

        type PunchOfferMsg = (
            String,
            Vec<String>,
            oneshot::Sender<Vec<String>>,
        );
        let peer_slot: Arc<RwLock<Option<SelfHostedPeerSummary>>> = Arc::new(RwLock::new(None));
        let sig_tx_slot: Arc<RwLock<Option<mpsc::UnboundedSender<PunchOfferMsg>>>> =
            Arc::new(RwLock::new(None));
        let strip_wan_for_fallback = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let relay_rooms: Arc<tokio::sync::Mutex<HashMap<String, tokio::net::TcpStream>>> =
            Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let punch_offer_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let peer_slot_srv = Arc::clone(&peer_slot);
        let sig_tx_srv = Arc::clone(&sig_tx_slot);
        let strip_srv = Arc::clone(&strip_wan_for_fallback);
        let rooms_srv = Arc::clone(&relay_rooms);
        let hits_srv = Arc::clone(&punch_offer_hits);

        let relay_http_srv = tokio::spawn(async move {
            while let Ok((mut stream, _)) = tcp_listener.accept().await {
                let peer_slot_c = Arc::clone(&peer_slot_srv);
                let sig_tx_c = Arc::clone(&sig_tx_srv);
                let strip_c = Arc::clone(&strip_srv);
                let rooms_c = Arc::clone(&rooms_srv);
                let hits_c = Arc::clone(&hits_srv);
                tokio::spawn(async move {
                    let mut req_buf = Vec::new();
                    let mut tmp = [0u8; 2048];
                    let hdr_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        req_buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    };
                    let head_str = String::from_utf8_lossy(&req_buf[..hdr_end]).into_owned();
                    let first_line = head_str.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let raw_target_path = parts.next().unwrap_or("");
                    let path_only = raw_target_path.split('?').next().unwrap_or("");

                    if method == "POST" && path_only == "/v1/self-hosted/punch" {
                        let content_len = head_str
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        while req_buf.len() < hdr_end + 4 + content_len {
                            let Ok(n) = stream.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            req_buf.extend_from_slice(&tmp[..n]);
                        }
                        let body_bytes = &req_buf[hdr_end + 4..(hdr_end + 4 + content_len).min(req_buf.len())];
                        let preq: SelfHostedPunchRequest =
                            serde_json::from_slice(body_bytes).unwrap();

                        let mut peer_opt = peer_slot_c.read().unwrap().clone();
                        let mut host_addrs = Vec::new();
                        let mut punched = false;
                        if strip_c.load(std::sync::atomic::Ordering::SeqCst) {
                            if let Some(ref mut p) = peer_opt {
                                p.lan_addrs.clear();
                                p.wan_addrs.clear();
                            }
                        } else if !preq.controller_addrs.is_empty() {
                            let maybe_tx = sig_tx_c.read().unwrap().clone();
                            if let Some(tx) = maybe_tx {
                                let (otx, orx) = oneshot::channel();
                                let sid = format!("shp-test-{}", now_epoch_ms());
                                if tx.send((sid, preq.controller_addrs, otx)).is_ok()
                                    && let Ok(Ok(fresh)) =
                                        tokio::time::timeout(Duration::from_millis(500), orx).await
                                {
                                    hits_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                    punched = true;
                                    host_addrs = fresh;
                                }
                            }
                        }
                        // Simulate NAT firewall: TCP LAN/WAN ports are NOT reachable directly;
                        // ONLY the STUN-punched `udp://` endpoint returned via `PunchHoleReady` works!
                        if let Some(ref mut p) = peer_opt {
                            p.lan_addrs.clear();
                            p.wan_addrs.clear();
                        }
                        let resp_obj = SelfHostedPunchResponse {
                            ok: true,
                            punched,
                            observed_ip: "127.0.0.1".into(),
                            peer: peer_opt,
                            host_addrs,
                        };
                        let json = serde_json::to_string(&resp_obj).unwrap();
                        let http = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                            json.len()
                        );
                        let _ = stream.write_all(http.as_bytes()).await;
                        return;
                    }

                    // WebSocket upgrade endpoints (`/v1/self-hosted/signal` & `/v1/relay/{sid}`)
                    let Some(sec_key) = head_str.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("sec-websocket-key")
                            .then(|| v.trim().to_owned())
                    }) else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    let accept_hdr = crate::ws::compute_ws_accept_key(&sec_key);
                    let upgrade_resp = format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_hdr}\r\n\r\n"
                    );
                    if stream.write_all(upgrade_resp.as_bytes()).await.is_err() {
                        return;
                    }

                    if path_only == "/v1/self-hosted/signal" {
                        let (mut reader, mut writer) = tokio::io::split(stream);
                        let mut rx_buf = req_buf[hdr_end + 4..].to_vec();
                        let mut rx_frag = None;
                        let mut chunk = [0u8; 4096];
                        let (ptx, mut prx) = mpsc::unbounded_channel::<PunchOfferMsg>();
                        let mut waiters: HashMap<String, oneshot::Sender<Vec<String>>> =
                            HashMap::new();
                        *sig_tx_c.write().unwrap() = Some(ptx);

                        loop {
                            while let Ok(Some(frame)) =
                                crate::ws::try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag)
                            {
                                if let crate::ws::WsFrame::Text(txt) = frame
                                    && let Ok(env) =
                                        serde_json::from_str::<SelfHostedSignalEnvelope>(&txt)
                                {
                                    match env {
                                        SelfHostedSignalEnvelope::RegisterHost { registration } => {
                                            let code = registration.peer_code.clone();
                                            *peer_slot_c.write().unwrap() =
                                                Some(SelfHostedPeerSummary {
                                                    device_id: registration.device_id,
                                                    peer_code: code.clone(),
                                                    room_id: registration.room_id,
                                                    public_key_hex: registration.public_key_hex,
                                                    display_name: registration.display_name,
                                                    os_platform: registration.os_platform,
                                                    node_kind: registration.node_kind,
                                                    apk_flavor: registration.apk_flavor,
                                                    online: true,
                                                    krp_port: registration.krp_port,
                                                    lan_addrs: registration.lan_addrs,
                                                    wan_addrs: registration.wan_addrs,
                                                    requires_pin: registration.requires_pin,
                                                    targets: registration.targets,
                                                    last_seen_ms: now_epoch_ms(),
                                                });
                                            let ack = SelfHostedSignalEnvelope::Registered {
                                                peer_code: code,
                                                observed_ip: "127.0.0.1".into(),
                                                server_time_ms: now_epoch_ms(),
                                            };
                                            let j = serde_json::to_string(&ack).unwrap();
                                            let _ = crate::ws::write_ws_frame(
                                                &mut writer,
                                                0x1,
                                                j.as_bytes(),
                                                false,
                                            )
                                            .await;
                                        }
                                        SelfHostedSignalEnvelope::PunchHoleReady {
                                            session_id,
                                            host_addrs,
                                        } => {
                                            if let Some(w) = waiters.remove(&session_id) {
                                                let _ = w.send(host_addrs);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            tokio::select! {
                                Some((sid, caddrs, otx)) = prx.recv() => {
                                    waiters.insert(sid.clone(), otx);
                                    let offer = SelfHostedSignalEnvelope::PunchHoleOffer {
                                        session_id: sid,
                                        controller_device_id: "ctrl-zero-login".into(),
                                        peer_addrs: caddrs,
                                    };
                                    let j = serde_json::to_string(&offer).unwrap();
                                    if crate::ws::write_ws_frame(&mut writer, 0x1, j.as_bytes(), false).await.is_err() {
                                        break;
                                    }
                                }
                                r = reader.read(&mut chunk) => {
                                    let Ok(n) = r else { break; };
                                    if n == 0 { break; }
                                    rx_buf.extend_from_slice(&chunk[..n]);
                                }
                            }
                        }
                        return;
                    }

                    if let Some(sid) = path_only.strip_prefix("/v1/relay/") {
                        let room_key = sid.to_owned();
                        let peer_opt = rooms_c.lock().await.remove(&room_key);
                        if let Some(mut other) = peer_opt {
                            let _ = tokio::io::copy_bidirectional(&mut stream, &mut other).await;
                        } else {
                            rooms_c.lock().await.insert(room_key, stream);
                        }
                    }
                });
            }
        });

        // 2. Start real `KrpHostServer` on `0.0.0.0:0` (which binds & registers `HostUdpMux` for `udp://`)
        //    and pass a closed TCP port (`krp_port = 9`) in `PrivateNodeAnnounceMeta` so TCP P2P is
        //    guaranteed unreachable — forcing the session to prove real STUN + `/v1/self-hosted/punch`
        //    -> `PunchHoleOffer` -> `PunchHoleReady` -> `udp://` NAT hole-punching without login!
        let dev_id = "host-oss-zerologin-p2p".to_owned();
        let peer_code = derive_peer_code(&dev_id);
        let scope_uid = private_node_scope_id(Some(secret));
        let pkts = Arc::new(Mutex::new(Vec::new()));
        let host_kp = crate::e2ee::HostIdentityKeypair::generate_ephemeral();
        let expected_host_pk = host_kp.pubkey_hex();
        let host_backend = Arc::new(ZeroLoginHost {
            dev_id: dev_id.clone(),
            owner_uid: Some(scope_uid),
            packets: Arc::clone(&pkts),
            keypair: host_kp,
        });
        let (host_shut_tx, host_shut_rx) = watch::channel(false);
        let _real_tcp_port = crate::server::spawn_krp_host_server(
            "0.0.0.0:0",
            Arc::clone(&host_backend) as Arc<dyn RemoteHostBackend>,
            host_shut_rx,
        )
        .unwrap();

        let relay_ws = format!("ws://127.0.0.1:{relay_port}");
        let standby_shut = spawn_private_node_standby_worker(
            StandbySelfHostedConfig {
                ws_url: relay_ws.clone(),
                room_id: String::new(),
                access_token: Some(secret.into()),
            },
            PrivateNodeAnnounceMeta {
                node_kind: RemoteNodeKind::MacOsDesktop,
                apk_flavor: None,
                krp_port: 9,
            },
            Arc::clone(&host_backend) as Arc<dyn RemoteHostBackend>,
        );

        // Wait until host registers on `/v1/self-hosted/signal`
        let reg_deadline = Instant::now() + Duration::from_secs(3);
        while peer_slot.read().unwrap().is_none() && Instant::now() < reg_deadline {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(
            peer_slot.read().unwrap().is_some(),
            "host must register over /v1/self-hosted/signal without Cloud account"
        );

        // 3. Connect as a zero-login Controller using ONLY `(relay_ws, peer_code, secret, PIN)`!
        let (p2p_cli, p2p_kind) = smart_connect_self_hosted_peer(
            &relay_ws,
            &peer_code,
            Some(secret),
            None,
            "ctrl-oss-1",
            "OSS Controller",
            "macos",
            Some("Pin#889900".into()),
        )
        .await
        .expect("zero-login self-hosted P2P hole-punch connect must succeed");

        assert_eq!(
            p2p_kind,
            TransportPathKind::DirectP2p,
            "zero-login self-hosted connect must win DirectP2p via UDP hole-punch"
        );
        assert!(!p2p_cli.via_relay);
        assert!(
            p2p_cli.addr.starts_with("udp://127.0.0.1:"),
            "expected punched udp:// endpoint, got {}",
            p2p_cli.addr
        );
        assert!(
            punch_offer_hits.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "must have executed real PunchHoleOffer -> PunchHoleReady round-trip"
        );
        assert_eq!(
            p2p_cli.host_identity_pubkey_hex.as_deref(),
            Some(expected_host_pk.as_str())
        );
        p2p_cli.subscribe_stream("desk-0", 60).await.unwrap();
        p2p_cli.send_text_commit("ZeroLoginP2pOk").unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(pkts.lock().unwrap().len(), 1);
        p2p_cli.disconnect();
        crate::server::rotate_host_reconnect_secret_epoch();

        // 4. Simulate Symmetric CGNAT / UDP-blocked firewall (`strip_wan_for_fallback = true`):
        //    verify `smart_connect_self_hosted_peer` seamlessly falls back to `SelfHostedRelay`!
        strip_wan_for_fallback.store(true, std::sync::atomic::Ordering::SeqCst);
        let (relay_cli, relay_kind) = smart_connect_self_hosted_peer(
            &relay_ws,
            &peer_code,
            Some(secret),
            None,
            "ctrl-oss-2",
            "OSS Controller",
            "macos",
            Some("Pin#889900".into()),
        )
        .await
        .expect("fallback to SelfHostedRelay must succeed when P2P UDP is blocked");
        assert_eq!(relay_kind, TransportPathKind::SelfHostedRelay);
        assert!(relay_cli.via_relay);
        relay_cli.send_text_commit("RelayFallbackOk").unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(pkts.lock().unwrap().len(), 2);
        relay_cli.disconnect();

        let _ = standby_shut.send(true);
        let _ = host_shut_tx.send(true);
        stun_task.abort();
        relay_http_srv.abort();
    }
}
