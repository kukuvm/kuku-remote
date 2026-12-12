//! Fast local UDP reachability preflight & NAT mapping classifier for `KuKu Remote`.
//!
//! Executes a sub-25ms local socket + kernel route preflight before starting UDP hole-punching or
//! `KRP-UDP` datagram probing so enterprise/campus firewalls that drop or forbid UDP sockets skip
//! futile multi-second UDP timeouts and converge immediately onto WebSocket/TCP relay paths.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Local UDP stack & egress route availability discovered by [`execute_udp_preflight`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UdpPreflightState {
    /// Local UDP sockets bind cleanly, pass loopback datagrams, and have a valid external route.
    Available,
    /// Local UDP sockets work on `127.0.0.1` / LAN only (no external IPv4/IPv6 default UDP route).
    LoopbackOnly,
    /// OS sandbox or firewall policy blocks `AF_INET` UDP socket creation or `send_to`/`recv_from`.
    Blocked,
}

/// Observed NAT port-mapping behavior across multiple rendezvous / relay endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalNatKind {
    #[default]
    Unknown,
    /// Public `ip:port` stays stable across distinct external destinations — direct P2P hole-punch friendly.
    EndpointIndependentCone,
    /// Public port (or IP) varies per destination — direct P2P hole-punch unlikely against another Symmetric NAT.
    Symmetric,
    /// UDP egress unavailable.
    Blocked,
}

/// Cached result of [`execute_udp_preflight`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UdpPreflightReport {
    pub state: UdpPreflightState,
    pub ipv4_route_ok: bool,
    pub ipv6_route_ok: bool,
    pub elapsed_us: u32,
}

impl UdpPreflightReport {
    /// Whether `KRP-UDP` datagrams are viable towards `peer_addr`.
    pub fn allows_peer(&self, peer_addr: SocketAddr) -> bool {
        match self.state {
            UdpPreflightState::Blocked => false,
            UdpPreflightState::Available => true,
            UdpPreflightState::LoopbackOnly => match peer_addr.ip() {
                IpAddr::V4(v4) => v4.is_loopback() || crate::ws::is_private_lan_ip(&IpAddr::V4(v4)),
                IpAddr::V6(v6) => v6.is_loopback(),
            },
        }
    }

    /// Whether WAN UDP hole-punch bursts should be attempted at all.
    pub fn allows_wan_punch(&self) -> bool {
        self.state == UdpPreflightState::Available
    }

    /// Whether UDP hole-punching is viable either over public WAN or via a private/local self-hosted relay.
    pub fn allows_punch_with_intranet(&self, allow_intranet_or_local: bool) -> bool {
        match self.state {
            UdpPreflightState::Available => true,
            UdpPreflightState::LoopbackOnly => allow_intranet_or_local,
            UdpPreflightState::Blocked => false,
        }
    }
}

static PREFLIGHT_CACHE: OnceLock<RwLock<Option<(UdpPreflightReport, Instant)>>> = OnceLock::new();
const PREFLIGHT_CACHE_TTL: Duration = Duration::from_secs(90);

/// Invalidates the cached UDP preflight report and STUN reflex mapping (called on Wi-Fi <-> cellular network transitions).
pub fn invalidate_udp_preflight_cache() {
    if let Some(lock) = PREFLIGHT_CACHE.get()
        && let Ok(mut guard) = lock.write() {
            *guard = None;
        }
    if let Some(lock) = STUN_CACHE.get()
        && let Ok(mut guard) = lock.write() {
            *guard = None;
        }
    if let Some(lock) = STUN_DNS_CACHE.get()
        && let Ok(mut guard) = lock.write() {
            *guard = None;
        }
    if let Some(lock) = STUN_SINGLEFLIGHT.get()
        && let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
}

/// Runs (or returns cached) sub-25ms local UDP capability & route preflight.
///
/// Zero external packets are transmitted onto the Internet:
/// 1. Verifies real kernel UDP `send_to` + `recv_from` over `127.0.0.1:0`,
/// 2. Queries kernel routing table for IPv4 (`1.1.1.1:443`) and IPv6 (`[2606:4700:4700::1111]:443`)
///    via UDP `connect()` + `local_addr()` (a pure local routing-table lookup with 0 wire packets).
pub fn execute_udp_preflight() -> UdpPreflightReport {
    let cache = PREFLIGHT_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((report, ts)) = *guard
            && ts.elapsed() < PREFLIGHT_CACHE_TTL {
                return report;
            }

    let report = run_udp_preflight_uncached();
    if let Ok(mut guard) = cache.write() {
        *guard = Some((report, Instant::now()));
    }
    report
}

pub fn run_udp_preflight_uncached() -> UdpPreflightReport {
    let t0 = Instant::now();

    // Step 1: Verify local UDP bind + send/recv datagram round-trip on loopback.
    let loopback_ok = (|| -> Option<bool> {
        let rx_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let rx_addr = rx_sock.local_addr().ok()?;
        let _ = rx_sock.set_read_timeout(Some(Duration::from_millis(20)));
        let tx_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let _ = tx_sock.set_write_timeout(Some(Duration::from_millis(20)));
        let probe = *b"KUPF";
        if tx_sock.send_to(&probe, rx_addr).ok()? != probe.len() {
            return Some(false);
        }
        let mut buf = [0u8; 8];
        let (n, _) = rx_sock.recv_from(&mut buf).ok()?;
        Some(n == probe.len() && buf[..4] == probe)
    })()
    .unwrap_or(false);

    if !loopback_ok {
        return UdpPreflightReport {
            state: UdpPreflightState::Blocked,
            ipv4_route_ok: false,
            ipv6_route_ok: false,
            elapsed_us: t0.elapsed().as_micros().min(u32::MAX as u128) as u32,
        };
    }

    // Step 2: Pure kernel route lookup (0 wire packets) to detect external UDP route availability.
    let ipv4_route_ok = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|s| {
            s.connect(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443))?;
            let local = s.local_addr()?;
            Ok(!local.ip().is_unspecified() && !local.ip().is_loopback())
        })
        .unwrap_or(false);

    let ipv6_route_ok = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0))
        .and_then(|s| {
            let target = Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111);
            s.connect(SocketAddr::new(IpAddr::V6(target), 443))?;
            let local = s.local_addr()?;
            Ok(!local.ip().is_unspecified() && !local.ip().is_loopback())
        })
        .unwrap_or(false);

    let state = if ipv4_route_ok || ipv6_route_ok {
        UdpPreflightState::Available
    } else {
        UdpPreflightState::LoopbackOnly
    };

    UdpPreflightReport {
        state,
        ipv4_route_ok,
        ipv6_route_ok,
        elapsed_us: t0.elapsed().as_micros().min(u32::MAX as u128) as u32,
    }
}

/// Classifies NAT mapping behavior given >= 2 externally observed `ip:port` reflex addresses
/// obtained from distinct rendezvous / relay endpoints using the same local UDP socket.
pub fn classify_nat_from_observed_endpoints(observed: &[SocketAddr]) -> LocalNatKind {
    if observed.len() < 2 {
        return LocalNatKind::Unknown;
    }
    let first = observed[0];
    if first.port() == 0 {
        return LocalNatKind::Unknown;
    }
    let all_identical = observed.iter().skip(1).all(|&addr| addr == first);
    if all_identical {
        LocalNatKind::EndpointIndependentCone
    } else {
        LocalNatKind::Symmetric
    }
}

fn bind_physical_or_any_v4_udp_socket(local_port: u16) -> Option<tokio::net::UdpSocket> {
    let s = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .ok()?;
    let sref = socket2::SockRef::from(&s);
    crate::discovery::disable_windows_udp_connreset_raw(&sref);
    let _ = s.set_reuse_address(true);

    let mut bound = false;
    if let Some((local_ip, if_idx)) = crate::discovery::find_primary_physical_egress_v4_if_tun_active() {
        crate::discovery::bind_ipv4_socket_to_interface(&sref, if_idx);
        if local_port > 0 {
            let exact: SocketAddr = (local_ip, local_port).into();
            if s.bind(&exact.into()).is_ok() {
                bound = true;
            }
        }
        if !bound {
            let ephem: SocketAddr = (local_ip, 0).into();
            if s.bind(&ephem.into()).is_ok() {
                bound = true;
            }
        }
        if !bound {
            crate::discovery::bind_ipv4_socket_to_interface(&sref, None);
        }
    }
    if !bound && local_port > 0 {
        let any_port: SocketAddr = ([0, 0, 0, 0], local_port).into();
        if s.bind(&any_port.into()).is_ok() {
            bound = true;
        }
    }
    if !bound {
        let any_ephem: SocketAddr = ([0, 0, 0, 0], 0).into();
        s.bind(&any_ephem.into()).ok()?;
    }
    let std_s: std::net::UdpSocket = s.into();
    std_s.set_nonblocking(true).ok()?;
    tokio::net::UdpSocket::from_std(std_s).ok()
}

fn extract_ws_host_only(endpoint: &str) -> Option<&str> {
    let trimmed = endpoint
        .trim()
        .strip_prefix("wss://")
        .or_else(|| endpoint.trim().strip_prefix("ws://"))
        .or_else(|| endpoint.trim().strip_prefix("udp://"))
        .unwrap_or(endpoint.trim());
    let auth = trimmed.split(['/', '?']).next()?.trim();
    if auth.is_empty() || auth.starts_with('[') {
        return None;
    }
    let host = auth.rsplit_once(':').map(|(h, _)| h).unwrap_or(auth);
    (!host.is_empty() && !host.contains(':')).then_some(host)
}

/// Probes real end-to-end UDP datagram reachability, RTT (`ms`), and NAT port-mapping behavior
/// across up to 5 `kuku-relay` candidate URLs concurrently on a single shared UDP socket.
///
/// Uses stateless non-amplifying `UDP_PKT_EDGE_ECHO_REQ` (`36B -> 28B`) so UDP-blocked enterprise
/// networks fail fast within `timeout` (~65–140ms) and multi-node reflex ports classify Cone vs Symmetric NAT.
pub async fn probe_multi_edge_udp_and_nat(
    ws_urls: &[String],
    timeout: Duration,
) -> (Vec<(String, u32)>, LocalNatKind) {
    if ws_urls.is_empty() || !execute_udp_preflight().allows_wan_punch() {
        return (Vec::new(), LocalNatKind::Blocked);
    }
    let Some(sock) = bind_physical_or_any_v4_udp_socket(0) else {
        return (Vec::new(), LocalNatKind::Blocked);
    };
    let phys_bind = crate::discovery::find_primary_physical_egress_v4_if_tun_active();
    let t0 = Instant::now();
    let mut pending: Vec<(u64, String, SocketAddr, Instant)> = Vec::new();
    for (idx, url) in ws_urls.iter().take(16).enumerate() {
        let port = crate::udp_fast::parse_relay_ws_info(&format!(
            "{}/v1/relay/probe?token=x",
            url.trim().trim_end_matches('/')
        ))
        .map(|(_, p, _)| p)
        .unwrap_or(kuku_proto::RELAY_DEFAULT_NODE_PORT);
        let mut addr_opt = crate::udp_fast::resolve_udp_endpoint_addr(url, port)
            .filter(|sa| !crate::ws::is_fake_tun_ipv4(sa.ip()));
        if (addr_opt.is_none() || phys_bind.is_some())
            && let Some(host_only) = extract_ws_host_only(url)
            && crate::ws::is_domain_hostname(host_only)
        {
            let pb = phys_bind.unwrap_or((Ipv4Addr::UNSPECIFIED, None));
            if let Some(real_sa) = crate::ws::resolve_real_ipv4_via_physical_dns(
                host_only,
                port,
                pb,
                Duration::from_millis(90),
            )
            .await
            .into_iter()
            .next()
            {
                addr_opt = Some(real_sa);
            }
        }
        let Some(addr) = addr_opt else {
            continue;
        };
        if !addr.is_ipv4() || crate::ws::is_fake_tun_ipv4(addr.ip()) {
            continue;
        }
        let nonce = 0x4B55_4543_484F_0000u64 ^ ((idx as u64) + 1) ^ (t0.elapsed().as_nanos() as u64);
        let req = crate::udp_fast::build_edge_echo_request(nonce, 0);
        let sent_at = Instant::now();
        if sock.send_to(&req, addr).await.is_ok() {
            pending.push((nonce, url.clone(), addr, sent_at));
        }
    }
    if pending.is_empty() {
        return (Vec::new(), LocalNatKind::Unknown);
    }

    let mut rtts: Vec<(String, u32)> = Vec::with_capacity(pending.len());
    let mut reflex_addrs: Vec<(std::net::IpAddr, SocketAddr)> = Vec::with_capacity(pending.len());
    let deadline = tokio::time::Instant::now() + timeout;
    let mut buf = [0u8; 64];

    while rtts.len() < pending.len() {
        let step = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => None,
            r = sock.recv_from(&mut buf) => Some(r),
        };
        let (n, peer) = match step {
            None => break,
            Some(Ok(pair)) => pair,
            Some(Err(e))
                if e.kind() == std::io::ErrorKind::ConnectionReset
                    || e.raw_os_error() == Some(10054) =>
            {
                continue;
            }
            Some(Err(_)) => break,
        };
        for &(nonce, ref url, target_addr, sent_at) in &pending {
            if rtts.iter().any(|(u, _)| u == url) {
                continue;
            }
            if let Some((_ts, reflex_opt)) =
                crate::udp_fast::parse_edge_echo_response(&buf[..n], nonce)
            {
                let rtt_ms = sent_at.elapsed().as_millis().clamp(1, 5000) as u32;
                rtts.push((url.clone(), rtt_ms));
                if let Some(reflex) = reflex_opt
                    && !reflex_addrs.iter().any(|(rip, _)| *rip == target_addr.ip() || *rip == peer.ip()) {
                        reflex_addrs.push((target_addr.ip(), reflex));
                    }
                break;
            }
        }
    }

    rtts.sort_by_key(|(_, r)| *r);
    let unique_observed: Vec<SocketAddr> = reflex_addrs.into_iter().map(|(_, obs)| obs).collect();
    let nat = classify_nat_from_observed_endpoints(&unique_observed);
    (rtts, nat)
}

const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_RESPONSE: u16 = 0x0101;
const STUN_ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const STUN_ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const STUN_ATTR_XOR_MAPPED_ADDRESS_ALT: u16 = 0x8020;

pub fn build_stun_binding_request(txid: &[u8; 12]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    pkt[2..4].copy_from_slice(&0u16.to_be_bytes());
    pkt[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    pkt[8..20].copy_from_slice(txid);
    pkt
}

pub fn parse_stun_binding_response(pkt: &[u8], expected_txid: &[u8; 12]) -> Option<SocketAddr> {
    if pkt.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
    let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let cookie = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
    if msg_type != STUN_BINDING_RESPONSE
        || cookie != STUN_MAGIC_COOKIE
        || &pkt[8..20] != expected_txid
        || pkt.len() < 20 + msg_len
    {
        return None;
    }
    let body = &pkt[20..20 + msg_len];
    let mut off = 0usize;
    let mut fallback_mapped: Option<SocketAddr> = None;
    while off + 4 <= body.len() {
        let attr_type = u16::from_be_bytes([body[off], body[off + 1]]);
        let attr_len = u16::from_be_bytes([body[off + 2], body[off + 3]]) as usize;
        off += 4;
        if off + attr_len > body.len() {
            break;
        }
        let val = &body[off..off + attr_len];
        if (attr_type == STUN_ATTR_XOR_MAPPED_ADDRESS
            || attr_type == STUN_ATTR_XOR_MAPPED_ADDRESS_ALT)
            && val.len() >= 8
        {
            let family = val[1];
            let xport = u16::from_be_bytes([val[2], val[3]]) ^ ((STUN_MAGIC_COOKIE >> 16) as u16);
            if family == 0x01 {
                let raw_ip =
                    u32::from_be_bytes([val[4], val[5], val[6], val[7]]) ^ STUN_MAGIC_COOKIE;
                return Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(raw_ip)), xport));
            } else if family == 0x02 && val.len() >= 20 {
                let mut mask = [0u8; 16];
                mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
                mask[4..16].copy_from_slice(expected_txid);
                let mut v6 = [0u8; 16];
                for i in 0..16 {
                    v6[i] = val[4 + i] ^ mask[i];
                }
                return Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(v6)), xport));
            }
        } else if attr_type == STUN_ATTR_MAPPED_ADDRESS && val.len() >= 8 {
            let family = val[1];
            let port = u16::from_be_bytes([val[2], val[3]]);
            if family == 0x01 {
                fallback_mapped = Some(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(val[4], val[5], val[6], val[7])),
                    port,
                ));
            }
        }
        let padded = (attr_len + 3) & !3;
        off += padded;
    }
    fallback_mapped
}

#[derive(Clone, Copy)]
struct StunCacheEntry {
    mapped: Option<SocketAddr>,
    recorded_at: Instant,
}

const STUN_POSITIVE_CACHE_TTL: Duration = Duration::from_secs(45);
const STUN_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(6);
const STUN_PUBLIC_IP_HINT_TTL: Duration = Duration::from_secs(180);
const STUN_DNS_CACHE_TTL: Duration = Duration::from_secs(300);

type StunFlightOutcome = Option<SocketAddr>;
type StunFlightReceiver = watch::Receiver<Option<StunFlightOutcome>>;
type StunFlightSlot = Mutex<Option<(u64, StunFlightReceiver)>>;
type StunDnsCacheValue = (Vec<String>, Vec<SocketAddr>, Instant);

static STUN_CACHE: OnceLock<RwLock<Option<StunCacheEntry>>> = OnceLock::new();
static STUN_DNS_CACHE: OnceLock<RwLock<Option<StunDnsCacheValue>>> = OnceLock::new();
static STUN_SINGLEFLIGHT: OnceLock<StunFlightSlot> = OnceLock::new();
static STUN_FLIGHT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static SELF_HOSTED_STUN_ENDPOINTS: OnceLock<RwLock<Vec<String>>> = OnceLock::new();

/// Extracts `host:port` (supporting bracketed IPv6 `[::1]:17690`) from a `ws://` / `wss://`
/// self-hosted relay URL when an explicit UDP/TCP port is present, so `kuku-relay`'s built-in
/// RFC 5389 STUN responder can be queried directly over the same port without public port 3478.
pub fn ws_url_to_stun_host_port(ws_url: &str) -> Option<String> {
    let trimmed = ws_url.trim();
    let without_scheme = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("ws://"))
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let authority = without_scheme.split(['/', '?']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if let Some(after_bracket) = authority.strip_prefix('[') {
        let (v6_host, rest) = after_bracket.split_once("]:")?;
        let port: u16 = rest.parse().ok().filter(|&p| p > 0)?;
        Some(format!("[{v6_host}]:{port}"))
    } else {
        let (host, port_str) = authority.rsplit_once(':')?;
        if host.is_empty() || host.contains(':') {
            return None;
        }
        let port: u16 = port_str.parse().ok().filter(|&p| p > 0)?;
        Some(format!("{host}:{port}"))
    }
}

/// Registers configured self-hosted `kuku-relay` endpoints as auxiliary RFC 5389 STUN servers.
pub fn register_self_hosted_stun_ws_urls<'a, I>(urls: I)
where
    I: IntoIterator<Item = &'a str>,
{
    let lock = SELF_HOSTED_STUN_ENDPOINTS.get_or_init(|| RwLock::new(Vec::new()));
    let Ok(mut guard) = lock.write() else {
        return;
    };
    for u in urls {
        if let Some(hp) = ws_url_to_stun_host_port(u)
            && !guard.contains(&hp)
        {
            if guard.len() >= 8 {
                guard.remove(0);
            }
            guard.push(hp);
        }
    }
}

pub fn registered_self_hosted_stun_servers() -> Vec<String> {
    SELF_HOSTED_STUN_ENDPOINTS
        .get()
        .and_then(|lk| lk.read().ok())
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// Non-blocking 0ms read of the last STUN-discovered routable public IPv4 address (if fresh).
/// Used by `smart_connect` to distinguish true same-LAN from RFC1918 `/24` collisions across cities
/// without being fooled by HTTP system proxies.
pub fn cached_stun_public_ipv4() -> Option<Ipv4Addr> {
    let lock = STUN_CACHE.get()?;
    let guard = lock.read().ok()?;
    let entry = (*guard)?;
    if entry.recorded_at.elapsed() >= STUN_PUBLIC_IP_HINT_TTL {
        return None;
    }
    match entry.mapped?.ip() {
        IpAddr::V4(v4) if crate::portmap::is_routable_wan_ipv4(v4) => Some(v4),
        _ => None,
    }
}

const STUN_FALLBACK_PUBLIC_V4_LITERALS: [([u8; 4], u16); 2] = [
    ([162, 159, 207, 0], 3478),  // Cloudflare Anycast STUN (`stun.cloudflare.com`)
    ([74, 125, 250, 129], 19302), // Google Public STUN (`stun.l.google.com`)
];

/// Returns true iff `addr` is a publicly routable unicast IPv4 STUN endpoint, strictly rejecting
/// Fake-IP TUN (`198.18.0.0/15`), RFC1918 private LAN, CGNAT (`100.64.0.0/10`), loopback, and link-local.
#[inline]
pub(crate) fn is_valid_public_stun_server_addr(addr: SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(v4) => {
            addr.port() > 0
                && !crate::ws::is_fake_tun_ipv4(IpAddr::V4(v4))
                && crate::ws::is_public_unicast_ipv4(v4)
        }
        IpAddr::V6(_) => false,
    }
}

pub(crate) fn filter_public_stun_dns_addrs<I>(candidates: I) -> Vec<SocketAddr>
where
    I: IntoIterator<Item = SocketAddr>,
{
    let mut out = Vec::new();
    for sa in candidates {
        if is_valid_public_stun_server_addr(sa)
            && !out.iter().any(|existing: &SocketAddr| existing.ip() == sa.ip())
        {
            out.push(sa);
        }
    }
    out
}

/// Resolves an optional explicit self-hosted `kuku-relay` STUN `host:port` endpoint, permitting
/// loopback (`127.0.0.1`) and intranet literals while bypassing Fake-IP TUN (`198.18.0.0/15`) DNS.
pub(crate) async fn resolve_extra_stun_server_addr(ext: &str) -> Option<SocketAddr> {
    let clean = ext.trim();
    if clean.is_empty() {
        return None;
    }
    if let Ok(sa) = clean.parse::<SocketAddr>() {
        return (sa.is_ipv4() && sa.port() > 0 && !crate::ws::is_fake_tun_ipv4(sa.ip()))
            .then_some(sa);
    }
    let phys_bind = crate::discovery::find_primary_physical_egress_v4_if_tun_active();
    if let Some((h_only, p_str)) = clean.rsplit_once(':')
        && let Ok(port) = p_str.parse::<u16>()
        && port > 0
        && crate::ws::is_domain_hostname(h_only)
        && let Some(pb) = phys_bind
        && let Some(real_sa) = crate::ws::resolve_real_ipv4_via_physical_dns(
            h_only,
            port,
            pb,
            Duration::from_millis(100),
        )
        .await
        .into_iter()
        .next()
    {
        return Some(real_sa);
    }
    let os_resolved = tokio::time::timeout(Duration::from_millis(65), tokio::net::lookup_host(clean))
        .await
        .ok()
        .and_then(|r| r.ok())
        .and_then(|mut it| {
            it.find(|a| a.is_ipv4() && a.port() > 0 && !crate::ws::is_fake_tun_ipv4(a.ip()))
        });
    if os_resolved.is_some() {
        return os_resolved;
    }
    if let Some((h_only, p_str)) = clean.rsplit_once(':')
        && let Ok(port) = p_str.parse::<u16>()
        && port > 0
        && crate::ws::is_domain_hostname(h_only)
    {
        return crate::ws::resolve_real_ipv4_via_physical_dns(
            h_only,
            port,
            phys_bind.unwrap_or((Ipv4Addr::UNSPECIFIED, None)),
            Duration::from_millis(110),
        )
        .await
        .into_iter()
        .next();
    }
    None
}

pub(crate) async fn resolve_stun_server_addrs(stun_servers: &[String]) -> Vec<SocketAddr> {
    let key: Vec<String> = stun_servers.iter().take(5).cloned().collect();
    if key.is_empty() {
        return Vec::new();
    }
    let cache = STUN_DNS_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ref cached_key, ref addrs, ts)) = *guard
        && *cached_key == key
        && ts.elapsed() < STUN_DNS_CACHE_TTL
        && !addrs.is_empty()
        && addrs.iter().all(|a| !crate::ws::is_fake_tun_ipv4(a.ip()))
    {
        return addrs.clone();
    }

    let phys_bind = crate::discovery::find_primary_physical_egress_v4_if_tun_active();
    let mut resolved = Vec::with_capacity(key.len());
    let mut dns_set = tokio::task::JoinSet::new();
    for host in &key {
        if let Ok(sa) = host.parse::<SocketAddr>() {
            if sa.is_ipv4()
                && sa.port() > 0
                && !crate::ws::is_fake_tun_ipv4(sa.ip())
                && !resolved.iter().any(|a: &SocketAddr| a.ip() == sa.ip())
            {
                resolved.push(sa);
            }
            continue;
        }
        let host_str = host.clone();
        dns_set.spawn(async move {
            let parsed_hp = host_str
                .rsplit_once(':')
                .and_then(|(h, p)| p.parse::<u16>().ok().filter(|&n| n > 0).map(|n| (h, n)));
            // When `tun_active == true`, query domestic physical DNS (`223.5.5.5` / `119.29.29.29`)
            // directly on the hardware NIC FIRST so `stun.qq.com` / `stun.miwifi.com` / `stun.chat.bilibili.com`
            // never get hijacked by `198.18.0.0/15` Fake-IP DNS or overseas split-horizon resolvers.
            if let (Some(pb), Some((h_only, port))) = (phys_bind, parsed_hp)
                && crate::ws::is_domain_hostname(h_only)
                && let Some(real_sa) = filter_public_stun_dns_addrs(
                    crate::ws::resolve_real_ipv4_via_physical_dns(
                        h_only,
                        port,
                        pb,
                        Duration::from_millis(115),
                    )
                    .await,
                )
                .into_iter()
                .next()
            {
                return Some(real_sa);
            }
            let os_cand = tokio::time::timeout(
                Duration::from_millis(75),
                tokio::net::lookup_host(host_str.as_str()),
            )
            .await
            .ok()
            .and_then(|r| r.ok())
            .and_then(|it| filter_public_stun_dns_addrs(it).into_iter().next());
            if os_cand.is_some() {
                return os_cand;
            }
            // Router-level or unrecognized Fake-IP DNS intercepted `lookup_host`: bypass via direct UDP DNS.
            if phys_bind.is_none()
                && let Some((h_only, port)) = parsed_hp
                && crate::ws::is_domain_hostname(h_only)
            {
                return filter_public_stun_dns_addrs(
                    crate::ws::resolve_real_ipv4_via_physical_dns(
                        h_only,
                        port,
                        (Ipv4Addr::UNSPECIFIED, None),
                        Duration::from_millis(115),
                    )
                    .await,
                )
                .into_iter()
                .next();
            }
            None
        });
    }
    while let Some(res) = dns_set.join_next().await {
        if let Ok(Some(addr)) = res
            && !resolved.iter().any(|a: &SocketAddr| a.ip() == addr.ip())
        {
            resolved.push(addr);
        }
    }
    if !resolved.is_empty() {
        if let Ok(mut guard) = cache.write() {
            *guard = Some((key, resolved.clone(), Instant::now()));
        }
        return resolved;
    }
    STUN_FALLBACK_PUBLIC_V4_LITERALS
        .into_iter()
        .map(|(oct, p)| SocketAddr::from((oct, p)))
        .collect()
}

struct StunSingleflightGuard {
    slot: &'static StunFlightSlot,
    flight_id: u64,
    tx: Option<watch::Sender<Option<StunFlightOutcome>>>,
}

impl StunSingleflightGuard {
    fn complete(mut self, result: Option<SocketAddr>) {
        if let Ok(mut g) = self.slot.lock()
            && g.as_ref().is_some_and(|(id, _)| *id == self.flight_id)
        {
            *g = None;
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(result));
        }
    }
}

impl Drop for StunSingleflightGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            if let Ok(mut g) = self.slot.lock()
                && g.as_ref().is_some_and(|(id, _)| *id == self.flight_id)
            {
                *g = None;
            }
            let _ = tx.send(Some(None));
        }
    }
}

/// Cancel-safe singleflight deduplicator: coalesces concurrent STUN probes onto a single UDP burst
/// while allowing each caller to enforce its own bounded `wait_timeout`.
async fn execute_stun_singleflight_with<F, Fut>(
    slot: &'static StunFlightSlot,
    cache: &'static RwLock<Option<StunCacheEntry>>,
    wait_timeout: Duration,
    runner: F,
) -> Option<SocketAddr>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<SocketAddr>> + Send + 'static,
{
    if let Ok(g) = cache.read()
        && let Some(entry) = *g
    {
        let ttl = if entry.mapped.is_some() {
            STUN_POSITIVE_CACHE_TTL
        } else {
            STUN_NEGATIVE_CACHE_TTL
        };
        if entry.recorded_at.elapsed() < ttl {
            return entry.mapped;
        }
    }

    let mut rx = {
        let mut guard = match slot.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some((_, ref existing_rx)) = *guard {
            existing_rx.clone()
        } else {
            let flight_id = STUN_FLIGHT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (tx, rx) = watch::channel::<Option<Option<SocketAddr>>>(None);
            *guard = Some((flight_id, rx.clone()));
            let flight_guard = StunSingleflightGuard {
                slot,
                flight_id,
                tx: Some(tx),
            };
            tokio::spawn(async move {
                let mapped = runner().await;
                if let Ok(mut cg) = cache.write() {
                    *cg = Some(StunCacheEntry {
                        mapped,
                        recorded_at: Instant::now(),
                    });
                }
                flight_guard.complete(mapped);
            });
            rx
        }
    };

    if let Some(done) = *rx.borrow_and_update() {
        return done;
    }
    let wait_fut = async move {
        loop {
            if rx.changed().await.is_err() {
                return None;
            }
            if let Some(done) = *rx.borrow_and_update() {
                return done;
            }
        }
    };
    tokio::time::timeout(wait_timeout, wait_fut)
        .await
        .ok()
        .flatten()
}

/// Discovers the real direct ISP public `ip:port` on an EXISTING `tokio::net::UdpSocket`
/// so controller punch sockets preserve the exact 4-tuple NAT pinhole they just queried!
pub async fn discover_stun_on_udp_socket(
    sock: &tokio::net::UdpSocket,
    timeout: Duration,
) -> Option<SocketAddr> {
    discover_stun_on_udp_socket_with_extra(sock, None, timeout).await
}

/// Discovers the NAT-mapped `ip:port` on an EXISTING `tokio::net::UdpSocket`, querying an optional
/// self-hosted `kuku-relay` built-in STUN endpoint (`extra_stun_server`) in parallel with global STUN
/// servers so zero-login and intranet/port-3478-blocked networks still achieve 1-RTT UDP hole-punching.
pub async fn discover_stun_on_udp_socket_with_extra(
    sock: &tokio::net::UdpSocket,
    extra_stun_server: Option<&str>,
    timeout: Duration,
) -> Option<SocketAddr> {
    discover_stun_candidates_on_udp_socket_with_extra(sock, extra_stun_server, timeout)
        .await
        .into_iter()
        .next()
}

/// Discovers NAT-mapped `SocketAddr` candidates (including sequential port-stride predictions when
/// `>= 2` distinct STUN servers reply within a brief `18ms` grace window after the first reply) on
/// an EXISTING `tokio::net::UdpSocket`.
pub async fn discover_stun_candidates_on_udp_socket_with_extra(
    sock: &tokio::net::UdpSocket,
    extra_stun_server: Option<&str>,
    timeout: Duration,
) -> Vec<SocketAddr> {
    let prof = crate::net_profile::active_network_profile();
    if (!prof.enable_stun_discovery && extra_stun_server.is_none())
        || !execute_udp_preflight().allows_punch_with_intranet(extra_stun_server.is_some())
    {
        return Vec::new();
    }

    let mut extra_resolved: Option<SocketAddr> = None;
    if let Some(ext) = extra_stun_server.map(str::trim).filter(|s| !s.is_empty()) {
        extra_resolved = resolve_extra_stun_server_addr(ext).await;
    }

    let allow_loopback = extra_resolved.is_some_and(|sa| sa.ip().is_loopback());
    let stun_targets = if allow_loopback {
        // Loopback self-hosted relay (local test / local tunnel): query only the local relay STUN port.
        extra_resolved.into_iter().collect::<Vec<_>>()
    } else {
        let mut combined_hosts: Vec<String> = Vec::with_capacity(6);
        for sh_ep in registered_self_hosted_stun_servers() {
            if !combined_hosts.contains(&sh_ep) {
                combined_hosts.push(sh_ep);
            }
        }
        if prof.enable_stun_discovery {
            for s in &prof.stun_servers {
                if !combined_hosts.contains(s) {
                    combined_hosts.push(s.clone());
                }
            }
        }
        let mut targets = resolve_stun_server_addrs(&combined_hosts).await;
        if let Some(ext_sa) = extra_resolved
            && !targets.iter().any(|a| a.ip() == ext_sa.ip() && a.port() == ext_sa.port())
        {
            targets.insert(0, ext_sa);
        }
        targets
    };
    if stun_targets.is_empty() {
        return Vec::new();
    }
    let mut txids: Vec<[u8; 12]> = Vec::with_capacity(stun_targets.len().min(4));
    for addr in stun_targets.into_iter().take(4) {
        let txid: [u8; 12] = rand::random();
        let req = build_stun_binding_request(&txid);
        if sock.send_to(&req, addr).await.is_ok() {
            txids.push(txid);
        }
    }
    if txids.is_empty() {
        return Vec::new();
    }
    let hard_deadline = tokio::time::Instant::now()
        + timeout.clamp(Duration::from_millis(55), Duration::from_millis(350));
    let mut current_deadline = hard_deadline;
    let mut observed: Vec<(usize, SocketAddr)> = Vec::with_capacity(txids.len());
    let mut buf = [0u8; 256];
    loop {
        let step = tokio::select! {
            _ = tokio::time::sleep_until(current_deadline) => None,
            r = sock.recv_from(&mut buf) => Some(r),
        };
        let (n, _) = match step {
            None => break,
            Some(Ok(pair)) => pair,
            Some(Err(e))
                if e.kind() == std::io::ErrorKind::ConnectionReset
                    || e.raw_os_error() == Some(10054) =>
            {
                continue;
            }
            Some(Err(_)) => break,
        };
        let matched = txids
            .iter()
            .enumerate()
            .find_map(|(idx, txid)| parse_stun_binding_response(&buf[..n], txid).map(|m| (idx, m)));
        if let Some((idx, mapped)) = matched
            && !mapped.ip().is_unspecified()
            && (!mapped.ip().is_loopback() || allow_loopback)
            && mapped.port() > 0
            && !observed.iter().any(|(i, _)| *i == idx)
        {
            if let IpAddr::V4(v4) = mapped.ip()
                && crate::portmap::is_routable_wan_ipv4(v4)
                && let Ok(mut g) = STUN_CACHE.get_or_init(|| RwLock::new(None)).write()
            {
                *g = Some(StunCacheEntry {
                    mapped: Some(mapped),
                    recorded_at: Instant::now(),
                });
            }
            observed.push((idx, mapped));
            if txids.len() <= 1 || observed.len() >= 2 {
                break;
            }
            // Wait at most 18ms for a 2nd independent STUN observation to detect 5G Symmetric stride
            current_deadline =
                hard_deadline.min(tokio::time::Instant::now() + Duration::from_millis(18));
        }
    }
    if observed.is_empty() {
        return Vec::new();
    }
    observed.sort_by_key(|(idx, _)| *idx);
    let mut out: Vec<SocketAddr> = Vec::with_capacity(4);
    for (_, sa) in &observed {
        if !out.contains(sa) {
            out.push(*sa);
        }
    }
    if observed.len() >= 2 && observed[0].1.ip() == observed[1].1.ip() {
        let p0 = i32::from(observed[0].1.port());
        let p1 = i32::from(observed[1].1.port());
        let delta = p1 - p0;
        if delta != 0 && delta.abs() <= 16 {
            let ip = observed[1].1.ip();
            let pred = p1 + delta;
            if (1024..=65535).contains(&pred) {
                let cand = SocketAddr::new(ip, pred as u16);
                if !out.contains(&cand) {
                    out.push(cand);
                }
            }
        }
    }
    out
}

async fn run_stun_probe_once(
    local_port: u16,
    stun_servers: Arc<[String]>,
    eff_timeout: Duration,
) -> Option<SocketAddr> {
    let sock = bind_physical_or_any_v4_udp_socket(local_port)?;

    let stun_targets = resolve_stun_server_addrs(&stun_servers).await;
    if stun_targets.is_empty() {
        return None;
    }
    let txid: [u8; 12] = rand::random();
    let req = build_stun_binding_request(&txid);
    let mut sent_any = false;
    for addr in stun_targets {
        if sock.send_to(&req, addr).await.is_ok() {
            sent_any = true;
        }
    }
    if !sent_any {
        return None;
    }

    let deadline = tokio::time::Instant::now() + eff_timeout;
    let mut buf = [0u8; 256];
    loop {
        let step = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => None,
            r = sock.recv_from(&mut buf) => Some(r),
        };
        let (n, _) = match step {
            None => break,
            Some(Ok(pair)) => pair,
            Some(Err(e))
                if e.kind() == std::io::ErrorKind::ConnectionReset
                    || e.raw_os_error() == Some(10054) =>
            {
                continue;
            }
            Some(Err(_)) => break,
        };
        if let Some(mapped) = parse_stun_binding_response(&buf[..n], &txid)
            && !mapped.ip().is_unspecified()
            && !mapped.ip().is_loopback()
            && !crate::ws::is_fake_tun_ipv4(mapped.ip())
            && mapped.port() > 0
        {
            return Some(mapped);
        }
    }
    None
}

/// Discovers the real direct ISP public `ip:port` via RFC 5389 UDP STUN,
/// driven dynamically by `DynamicNetworkProfile` (`stun_servers` + `enable_stun_discovery`).
/// Coalesces concurrent `local_port == 0` callers via singleflight deduplication so parallel tasks
/// share a single STUN burst rather than multiplying DNS/UDP packets.
pub async fn discover_stun_mapped_addr(local_port: u16, timeout: Duration) -> Option<SocketAddr> {
    let prof = crate::net_profile::active_network_profile();
    if !prof.enable_stun_discovery || !execute_udp_preflight().allows_wan_punch() {
        return None;
    }
    let prof_timeout = Duration::from_millis(prof.stun_timeout_ms.clamp(60, 1500) as u64);
    let eff_timeout = if timeout.is_zero() {
        prof_timeout
    } else {
        timeout.min(prof_timeout.max(Duration::from_millis(120)))
    };
    let servers: Arc<[String]> = Arc::from(prof.stun_servers);

    if local_port == 0 {
        let slot = STUN_SINGLEFLIGHT.get_or_init(|| Mutex::new(None));
        let cache = STUN_CACHE.get_or_init(|| RwLock::new(None));
        let flight_timeout = prof_timeout.max(Duration::from_millis(140));
        return execute_stun_singleflight_with(slot, cache, eff_timeout, move || {
            run_stun_probe_once(0, servers, flight_timeout)
        })
        .await;
    }

    run_stun_probe_once(local_port, servers, eff_timeout).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_preflight_executes_quickly_and_allows_loopback() {
        let rep = run_udp_preflight_uncached();
        assert_ne!(rep.state, UdpPreflightState::Blocked);
        assert!(
            rep.allows_peer("127.0.0.1:17582".parse().unwrap()),
            "loopback peer must always be permitted when local UDP sockets work"
        );
        let loop_only = UdpPreflightReport {
            state: UdpPreflightState::LoopbackOnly,
            ipv4_route_ok: false,
            ipv6_route_ok: false,
            elapsed_us: 50,
        };
        assert!(loop_only.allows_peer("192.168.1.20:17582".parse().unwrap()));
        assert!(!loop_only.allows_peer("8.8.8.8:17582".parse().unwrap()));
        assert!(!loop_only.allows_wan_punch());

        let blocked = UdpPreflightReport {
            state: UdpPreflightState::Blocked,
            ipv4_route_ok: false,
            ipv6_route_ok: false,
            elapsed_us: 10,
        };
        assert!(!blocked.allows_peer("127.0.0.1:17582".parse().unwrap()));
        assert!(!blocked.allows_wan_punch());
    }

    #[test]
    fn nat_classifier_distinguishes_cone_and_symmetric_mappings() {
        let a: SocketAddr = "203.0.113.8:54321".parse().unwrap();
        let b: SocketAddr = "203.0.113.8:54321".parse().unwrap();
        let c: SocketAddr = "203.0.113.8:54999".parse().unwrap();

        assert_eq!(classify_nat_from_observed_endpoints(&[a]), LocalNatKind::Unknown);
        assert_eq!(
            classify_nat_from_observed_endpoints(&[a, b]),
            LocalNatKind::EndpointIndependentCone
        );
        assert_eq!(
            classify_nat_from_observed_endpoints(&[a, c]),
            LocalNatKind::Symmetric
        );
    }

    #[test]
    fn stun_rfc5389_xor_mapped_address_round_trips_ipv4_and_ipv6() {
        let txid = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = build_stun_binding_request(&txid);
        assert_eq!(&req[0..2], &[0x00, 0x01]);
        assert_eq!(&req[4..8], &[0x21, 0x12, 0xA4, 0x42]);
        assert_eq!(&req[8..20], &txid);

        // Build synthetic STUN Binding Success Response with XOR-MAPPED-ADDRESS IPv4 114.114.114.114:17582
        let port: u16 = 17582;
        let xport = port ^ 0x2112;
        let xip = u32::from(Ipv4Addr::new(114, 114, 114, 114)) ^ STUN_MAGIC_COOKIE;
        let mut resp = Vec::new();
        resp.extend_from_slice(&0x0101u16.to_be_bytes());
        resp.extend_from_slice(&12u16.to_be_bytes());
        resp.extend_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        resp.extend_from_slice(&txid);
        resp.extend_from_slice(&0x0020u16.to_be_bytes());
        resp.extend_from_slice(&8u16.to_be_bytes());
        resp.push(0x00);
        resp.push(0x01);
        resp.extend_from_slice(&xport.to_be_bytes());
        resp.extend_from_slice(&xip.to_be_bytes());

        let parsed = parse_stun_binding_response(&resp, &txid).expect("valid STUN XOR-MAPPED v4");
        assert_eq!(parsed, "114.114.114.114:17582".parse::<SocketAddr>().unwrap());
    }

    #[tokio::test]
    async fn stun_singleflight_coalesces_concurrent_callers_and_caches_result() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static TEST_SLOT: OnceLock<StunFlightSlot> = OnceLock::new();
        static TEST_CACHE: OnceLock<RwLock<Option<StunCacheEntry>>> = OnceLock::new();

        let slot = TEST_SLOT.get_or_init(|| Mutex::new(None));
        let cache = TEST_CACHE.get_or_init(|| RwLock::new(None));
        *cache.write().unwrap() = None;

        let invocations = Arc::new(AtomicUsize::new(0));
        let expected: SocketAddr = "203.0.113.77:51820".parse().unwrap();
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..6 {
            let cnt = Arc::clone(&invocations);
            set.spawn(async move {
                execute_stun_singleflight_with(
                    slot,
                    cache,
                    Duration::from_millis(500),
                    move || async move {
                        cnt.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(35)).await;
                        Some(expected)
                    },
                )
                .await
            });
        }
        while let Some(joined) = set.join_next().await {
            assert_eq!(joined.unwrap(), Some(expected));
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            1,
            "6 concurrent STUN callers must share a single underlying STUN flight"
        );

        // Subsequent caller within positive TTL hits cache with 0 network probes
        let cnt2 = Arc::clone(&invocations);
        let cached_hit = execute_stun_singleflight_with(
            slot,
            cache,
            Duration::from_millis(100),
            move || async move {
                cnt2.fetch_add(1, Ordering::SeqCst);
                None
            },
        )
        .await;
        assert_eq!(cached_hit, Some(expected));
        assert_eq!(invocations.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stun_dns_filter_rejects_fake_ip_rfc1918_cgnat_and_preserves_public_unicast() {
        let raw_dns = vec![
            "198.18.0.45:3478".parse::<SocketAddr>().unwrap(),
            "198.19.255.12:3478".parse::<SocketAddr>().unwrap(),
            "192.168.31.1:3478".parse::<SocketAddr>().unwrap(),
            "10.0.0.53:3478".parse::<SocketAddr>().unwrap(),
            "100.64.12.8:3478".parse::<SocketAddr>().unwrap(),
            "127.0.0.1:3478".parse::<SocketAddr>().unwrap(),
            "169.254.1.1:3478".parse::<SocketAddr>().unwrap(),
            "[2408:8220::1]:3478".parse::<SocketAddr>().unwrap(),
            "162.159.207.0:3478".parse::<SocketAddr>().unwrap(),
            "162.159.207.0:19302".parse::<SocketAddr>().unwrap(), // duplicate IP deduplicated
            "119.29.29.29:3478".parse::<SocketAddr>().unwrap(),
        ];
        let filtered = filter_public_stun_dns_addrs(raw_dns);
        assert_eq!(
            filtered,
            vec![
                "162.159.207.0:3478".parse::<SocketAddr>().unwrap(),
                "119.29.29.29:3478".parse::<SocketAddr>().unwrap(),
            ],
            "Fake-IP 198.18.0.0/15, RFC1918, CGNAT, and loopback must never enter STUN_DNS_CACHE"
        );
    }
}
