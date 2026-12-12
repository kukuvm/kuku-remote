//! Zero-configuration LAN UDP beacon & active probe discovery (`docs/08` §5.1 Tier 0).
//!
//! Allows `apps/kuku-remote` (on Windows, Linux, macOS, iOS, Android) and `KuKuVM` to discover
//! online hosts and physical Android phone agents on the same Wi-Fi/Ethernet subnet in < 300ms.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kuku_proto::{DEFAULT_DISCOVERY_UDP_PORT, LanDiscoveryBeacon};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::watch;

const DISCOVERY_PROBE_MAGIC: &[u8] = b"KUKU_REMOTE_DISCOVER_V1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub addr: String,
    pub beacon: LanDiscoveryBeacon,
}

/// Disables Windows Winsock `SIO_UDP_CONNRESET` so ICMP `Port Unreachable` packets never queue
/// spurious `WSAECONNRESET` (`10054`) errors on unconnected UDP sockets.
pub fn disable_windows_udp_connreset_raw(sock_ref: &socket2::SockRef<'_>) {
    #[cfg(target_os = "windows")]
    unsafe {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawSocket;
        #[link(name = "ws2_32")]
        unsafe extern "system" {
            fn WSAIoctl(
                s: usize,
                dw_io_control_code: u32,
                lpv_in_buffer: *const c_void,
                cb_in_buffer: u32,
                lpv_out_buffer: *mut c_void,
                cb_out_buffer: u32,
                lpcb_bytes_returned: *mut u32,
                lp_overlapped: *mut c_void,
                lp_completion_routine: *const c_void,
            ) -> i32;
        }
        const SIO_UDP_CONNRESET_CODE: u32 = 0x9800_000C;
        let enable: u32 = 0;
        let mut bytes_returned: u32 = 0;
        let _ = WSAIoctl(
            sock_ref.as_raw_socket() as usize,
            SIO_UDP_CONNRESET_CODE,
            (&enable as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
            std::ptr::null(),
        );
    }
    #[cfg(not(target_os = "windows"))]
    let _ = sock_ref;
}

/// Convenience wrapper applying [`disable_windows_udp_connreset_raw`] to a `tokio::net::UdpSocket`.
pub fn disable_windows_udp_connreset_tokio(sock: &UdpSocket) {
    let sock_ref = socket2::SockRef::from(sock);
    disable_windows_udp_connreset_raw(&sock_ref);
}

fn bind_reusable_lan_udp_listener(port: u16) -> Option<UdpSocket> {
    for candidate in [port, port.saturating_add(1)] {
        let Ok(sock) = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        ) else {
            continue;
        };
        let sock_ref = socket2::SockRef::from(&sock);
        disable_windows_udp_connreset_raw(&sock_ref);
        let _ = sock.set_reuse_address(true);
        #[cfg(unix)]
        let _ = sock.set_reuse_port(true);
        let _ = sock.set_broadcast(true);
        let _ = sock.set_nonblocking(true);
        let sa = SocketAddr::from(([0, 0, 0, 0], candidate));
        if sock.bind(&sa.into()).is_ok() {
            let std_sock: std::net::UdpSocket = sock.into();
            if let Ok(u) = UdpSocket::from_std(std_sock) {
                return Some(u);
            }
        }
    }
    None
}

/// Applies OS-native kernel outbound NIC pinning (`IP_BOUND_IF` on macOS/iOS, `IP_UNICAST_IF` on
/// Windows and Linux/Android — neither of which requires root/Administrator privileges!) plus
/// source IPv4 binding so LAN TCP/UDP traffic bypasses userspace proxy TUNs (`utun`/`Wintun`/`tun0`)
/// directly onto the hardware wire. Passing `None` or `Some(0)` clears any prior interface pin.
pub fn bind_ipv4_socket_to_interface(
    sock_ref: &socket2::SockRef<'_>,
    if_idx: Option<u32>,
) {
    let idx = if_idx.unwrap_or(0);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let _ = sock_ref.bind_device_by_index_v4(std::num::NonZeroU32::new(idx));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        use std::os::fd::AsRawFd;
        const LINUX_IP_UNICAST_IF: libc::c_int = 50;
        let idx_be = idx.to_be();
        let _ = libc::setsockopt(
            sock_ref.as_raw_fd(),
            libc::IPPROTO_IP,
            LINUX_IP_UNICAST_IF,
            (&idx_be as *const u32).cast::<libc::c_void>(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        );
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        use windows::Win32::Networking::WinSock::{
            IP_UNICAST_IF, IPPROTO_IP, SOCKET, setsockopt,
        };
        let idx_be = idx.to_be_bytes();
        let _ = setsockopt(
            SOCKET(sock_ref.as_raw_socket() as usize),
            IPPROTO_IP.0,
            IP_UNICAST_IF,
            Some(&idx_be),
        );
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "linux",
        target_os = "android",
        target_os = "windows"
    )))]
    let _ = (sock_ref, idx);
}

/// Applies OS-native kernel outbound IPv6 NIC pinning (`IPV6_BOUND_IF = 125` on macOS/iOS,
/// `IPV6_UNICAST_IF = 76` on Linux/Android, and `IPV6_UNICAST_IF = 31` in host byte order on Windows)
/// so global-unicast IPv6 P2P TCP/UDP sockets bypass userspace Fake-IP / TUN routes directly onto
/// the physical ISP IPv6 interface. Passing `None` or `Some(0)` clears any prior interface pin.
pub fn bind_ipv6_socket_to_interface(
    sock_ref: &socket2::SockRef<'_>,
    if_idx: Option<u32>,
) {
    let idx = if_idx.unwrap_or(0);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    unsafe {
        use std::os::fd::AsRawFd;
        const APPLE_IPV6_BOUND_IF: libc::c_int = 125;
        let _ = libc::setsockopt(
            sock_ref.as_raw_fd(),
            libc::IPPROTO_IPV6,
            APPLE_IPV6_BOUND_IF,
            (&idx as *const u32).cast::<libc::c_void>(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        );
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        use std::os::fd::AsRawFd;
        const LINUX_IPV6_UNICAST_IF: libc::c_int = 76;
        let idx_be = idx.to_be();
        let _ = libc::setsockopt(
            sock_ref.as_raw_fd(),
            libc::IPPROTO_IPV6,
            LINUX_IPV6_UNICAST_IF,
            (&idx_be as *const u32).cast::<libc::c_void>(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        );
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use std::os::windows::io::AsRawSocket;
        use windows::Win32::Networking::WinSock::{SOCKET, setsockopt};
        const WIN_IPPROTO_IPV6: i32 = 41;
        const WIN_IPV6_UNICAST_IF: i32 = 31;
        // Winsock `IPV6_UNICAST_IF` requires host byte order (unlike `IP_UNICAST_IF` network byte order).
        let idx_ne = idx.to_ne_bytes();
        let _ = setsockopt(
            SOCKET(sock_ref.as_raw_socket() as usize),
            WIN_IPPROTO_IPV6,
            WIN_IPV6_UNICAST_IF,
            Some(&idx_ne),
        );
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "linux",
        target_os = "android",
        target_os = "windows"
    )))]
    let _ = (sock_ref, idx);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalLanIfaceV4 {
    pub ip: std::net::Ipv4Addr,
    pub mask: std::net::Ipv4Addr,
    pub if_idx: Option<u32>,
}

/// Enumerates all active non-TUN physical Ethernet/Wi-Fi IPv4 LAN interfaces (up to 6 NICs),
/// ordered with primary gateway/Ethernet/Wi-Fi adapters first.
pub fn collect_all_physical_lan_ifaces_v4() -> Vec<PhysicalLanIfaceV4> {
    #[cfg(unix)]
    {
        let (entries, _) = collect_unix_ipv4_ifaces_and_tun_state();
        let mut ranked: Vec<(u8, PhysicalLanIfaceV4)> = Vec::new();
        for e in entries {
            if !e.is_p2p
                && !is_virtual_unix_iface_name(&e.name)
                && is_usable_lan_ipv4(e.ip)
                && e.ip.is_private()
                && !is_cgnat_or_sdwan_ipv4(e.ip)
            {
                let rank = if e.name.starts_with("en")
                    || e.name.starts_with("eth")
                    || e.name.starts_with("wl")
                {
                    0u8
                } else {
                    1u8
                };
                let mask = if u32::from_be_bytes(e.mask.octets()) == 0 {
                    std::net::Ipv4Addr::new(255, 255, 255, 0)
                } else {
                    e.mask
                };
                ranked.push((
                    rank,
                    PhysicalLanIfaceV4 {
                        ip: e.ip,
                        mask,
                        if_idx: e.if_idx,
                    },
                ));
            }
        }
        ranked.sort_by_key(|(r, _)| *r);
        let mut out: Vec<PhysicalLanIfaceV4> = Vec::with_capacity(ranked.len().min(6));
        for (_, item) in ranked {
            if !out.iter().any(|x| x.ip == item.ip) {
                out.push(item);
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }
    #[cfg(target_os = "windows")]
    {
        let mut adapters: Vec<WinIpv4AdapterEntry> = collect_windows_ipv4_adapters()
            .into_iter()
            .filter(|a| {
                !a.is_virtual
                    && !a.is_tun_proxy
                    && is_usable_lan_ipv4(a.ip)
                    && a.ip.is_private()
                    && !is_cgnat_or_sdwan_ipv4(a.ip)
            })
            .collect();
        adapters.sort_by_key(|a| (!a.has_gateway, a.ipv4_metric));
        let mut out: Vec<PhysicalLanIfaceV4> = Vec::with_capacity(adapters.len().min(6));
        for ad in adapters {
            if !out.iter().any(|x| x.ip == ad.ip) {
                let mask = if u32::from_be_bytes(ad.mask.octets()) == 0 {
                    std::net::Ipv4Addr::new(255, 255, 255, 0)
                } else {
                    ad.mask
                };
                out.push(PhysicalLanIfaceV4 {
                    ip: ad.ip,
                    mask,
                    if_idx: (ad.if_index > 0).then_some(ad.if_index),
                });
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }
    #[cfg(all(not(unix), not(target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Computes directed subnet broadcast IPv4 addresses for `(ip, mask)` — both the exact CIDR
/// broadcast `(ip | !mask)` (critical for `/16`, `/20`, `/22`, `/23` LANs) and the `/24` `.255`
/// broadcast so devices on non-`/24` or split-mask routers all receive LAN discovery probes.
pub fn subnet_broadcasts_v4(
    ip: std::net::Ipv4Addr,
    mask: std::net::Ipv4Addr,
) -> Vec<std::net::Ipv4Addr> {
    let mut out = Vec::with_capacity(2);
    let ip_u32 = u32::from_be_bytes(ip.octets());
    let mask_u32 = u32::from_be_bytes(mask.octets());
    if mask_u32 != 0 && mask_u32 != 0xFFFF_FFFF {
        let cidr_bcast = std::net::Ipv4Addr::from((ip_u32 & mask_u32) | !mask_u32);
        if !cidr_bcast.is_unspecified() && cidr_bcast != ip {
            out.push(cidr_bcast);
        }
    }
    let o = ip.octets();
    let slash24_bcast = std::net::Ipv4Addr::new(o[0], o[1], o[2], 255);
    if slash24_bcast != ip && !out.contains(&slash24_bcast) {
        out.push(slash24_bcast);
    }
    out
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "windows",
    test
))]
fn is_valid_arp_neighbor_for_ifaces(
    ip: std::net::Ipv4Addr,
    ifaces: &[PhysicalLanIfaceV4],
) -> bool {
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_link_local()
        || !ip.is_private()
        || is_cgnat_or_sdwan_ipv4(ip)
    {
        return false;
    }
    let o = ip.octets();
    if o[3] == 0 || o[3] == 255 {
        return false;
    }
    let ip_u32 = u32::from_be_bytes(o);
    for iface in ifaces {
        if ip == iface.ip {
            return false;
        }
        let local_u32 = u32::from_be_bytes(iface.ip.octets());
        let raw_mask = u32::from_be_bytes(iface.mask.octets());
        let mask_u32 = if raw_mask == 0 { 0xFFFF_FF00 } else { raw_mask };
        let net_u32 = local_u32 & mask_u32;
        let bcast_u32 = net_u32 | !mask_u32;
        if (ip_u32 & mask_u32) == net_u32 && ip_u32 != net_u32 && ip_u32 != bcast_u32 {
            return true;
        }
    }
    false
}

/// Zero-subprocess OS kernel ARP cache reader (`sysctl PF_ROUTE RTF_LLINFO` on macOS,
/// `/proc/net/arp` on Linux/Android, `GetIpNetTable` via `iphlpapi` on Windows).
/// Returns up to 48 live private-LAN IPv4 neighbors on active physical NIC subnets so unicast UDP
/// probes find same-LAN peers even when Wi-Fi AP isolation blocks broadcast or Cloud `lan_addrs` is stale.
pub fn read_local_arp_lan_neighbors_v4(ifaces: &[PhysicalLanIfaceV4]) -> Vec<std::net::Ipv4Addr> {
    if ifaces.is_empty() {
        return Vec::new();
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut out = Vec::new();
        if let Ok(text) = std::fs::read_to_string("/proc/net/arp") {
            for line in text.lines().skip(1) {
                let mut cols = line.split_whitespace();
                let Some(ip_str) = cols.next() else {
                    continue;
                };
                let _hw_type = cols.next();
                let flags = cols.next().unwrap_or("");
                if flags == "0x0" {
                    continue;
                }
                if let Ok(ip) = ip_str.parse::<std::net::Ipv4Addr>()
                    && is_valid_arp_neighbor_for_ifaces(ip, ifaces)
                    && !out.contains(&ip)
                {
                    out.push(ip);
                    if out.len() >= 48 {
                        break;
                    }
                }
            }
        }
        out
    }
    #[cfg(target_os = "macos")]
    {
        const CTL_NET_MACOS: libc::c_int = 4;
        const NET_RT_FLAGS_MACOS: libc::c_int = 2;
        const RTF_LLINFO_MACOS: libc::c_int = 0x400;
        const RT_MSGHDR_LEN: usize = 92;
        const AF_LINK_MACOS: u8 = 18;

        let mut out = Vec::new();
        let mut mib = [
            CTL_NET_MACOS,
            libc::PF_ROUTE,
            0,
            libc::AF_INET,
            NET_RT_FLAGS_MACOS,
            RTF_LLINFO_MACOS,
        ];
        let mut needed: libc::size_t = 0;
        unsafe {
            if libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut needed,
                std::ptr::null_mut(),
                0,
            ) != 0
                || needed == 0
                || needed > 1024 * 1024
            {
                return out;
            }
            let alloc_len = needed.saturating_add(4096);
            let mut buf = vec![0u8; alloc_len];
            let mut actual = alloc_len;
            if libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                &mut actual,
                std::ptr::null_mut(),
                0,
            ) != 0
            {
                return out;
            }
            let valid_len = actual.min(buf.len());
            let mut off = 0usize;
            while off + RT_MSGHDR_LEN + 16 <= valid_len {
                let msglen = u16::from_ne_bytes([buf[off], buf[off + 1]]) as usize;
                if msglen < RT_MSGHDR_LEN + 16 || off + msglen > valid_len {
                    break;
                }
                let sin_off = off + RT_MSGHDR_LEN;
                let sin_len = buf[sin_off] as usize;
                let sin_family = buf[sin_off + 1];
                if sin_family == libc::AF_INET as u8 && sin_len >= 16 {
                    let ip = std::net::Ipv4Addr::new(
                        buf[sin_off + 4],
                        buf[sin_off + 5],
                        buf[sin_off + 6],
                        buf[sin_off + 7],
                    );
                    let rounded_sin = (sin_len + 3) & !3;
                    let sdl_off = sin_off + rounded_sin;
                    let has_resolved_mac = if sdl_off + 8 <= off + msglen
                        && buf[sdl_off + 1] == AF_LINK_MACOS
                    {
                        buf[sdl_off + 6] > 0
                    } else {
                        true
                    };
                    if has_resolved_mac
                        && is_valid_arp_neighbor_for_ifaces(ip, ifaces)
                        && !out.contains(&ip)
                    {
                        out.push(ip);
                        if out.len() >= 48 {
                            break;
                        }
                    }
                }
                off += msglen;
            }
        }
        out
    }
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MibIpNetRowRaw {
            dw_index: u32,
            dw_phys_addr_len: u32,
            b_phys_addr: [u8; 8],
            dw_addr: u32,
            dw_type: u32,
        }
        #[link(name = "iphlpapi")]
        unsafe extern "system" {
            fn GetIpNetTable(
                p_ip_net_table: *mut u8,
                pdw_size: *mut u32,
                b_order: i32,
            ) -> u32;
        }
        let mut out = Vec::new();
        unsafe {
            let mut size: u32 = 0;
            let _ = GetIpNetTable(std::ptr::null_mut(), &mut size, 0);
            if !(4..=2 * 1024 * 1024).contains(&size) {
                return out;
            }
            let alloc_u32 = ((size as usize) + 256).div_ceil(4);
            let mut words = vec![0u32; alloc_u32];
            let mut cap_bytes = (words.len() * 4) as u32;
            if GetIpNetTable(words.as_mut_ptr().cast::<u8>(), &mut cap_bytes, 0) != 0 {
                return out;
            }
            let num_entries = (words[0] as usize).min(2048);
            let row_bytes = std::mem::size_of::<MibIpNetRowRaw>();
            let max_fit = ((cap_bytes as usize).saturating_sub(4)) / row_bytes;
            let count = num_entries.min(max_fit);
            let rows_ptr = words.as_ptr().add(1).cast::<MibIpNetRowRaw>();
            for idx in 0..count {
                let row = std::ptr::read_unaligned(rows_ptr.add(idx));
                if (row.dw_type == 3 || row.dw_type == 4) && row.dw_phys_addr_len > 0 {
                    let ip = std::net::Ipv4Addr::from(u32::from_be(row.dw_addr));
                    if is_valid_arp_neighbor_for_ifaces(ip, ifaces) && !out.contains(&ip) {
                        out.push(ip);
                        if out.len() >= 48 {
                            break;
                        }
                    }
                }
            }
        }
        out
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "windows"
    )))]
    {
        let _ = ifaces;
        Vec::new()
    }
}

/// Binds a broadcast-capable non-blocking UDP socket pinned directly to `iface` (`IP_BOUND_IF` /
/// `IP_UNICAST_IF` + source IPv4 bind) so LAN probes and LAN UDP hole-punches bypass VPN/TUN interfaces.
pub fn bind_physical_lan_udp_for_iface(iface: &PhysicalLanIfaceV4) -> Option<UdpSocket> {
    let sock = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .ok()?;
    let _ = sock.set_broadcast(true);
    let _ = sock.set_nonblocking(true);
    let sock_ref = socket2::SockRef::from(&sock);
    disable_windows_udp_connreset_raw(&sock_ref);
    bind_ipv4_socket_to_interface(&sock_ref, iface.if_idx);
    let bind_sa = SocketAddr::from((iface.ip, 0));
    sock.bind(&bind_sa.into()).ok()?;
    let std_sock: std::net::UdpSocket = sock.into();
    UdpSocket::from_std(std_sock).ok()
}

fn bind_all_physical_lan_probe_udps() -> Vec<(PhysicalLanIfaceV4, UdpSocket)> {
    let ifaces = collect_all_physical_lan_ifaces_v4();
    let mut out = Vec::with_capacity(ifaces.len());
    for iface in ifaces {
        if let Some(sock) = bind_physical_lan_udp_for_iface(&iface) {
            out.push((iface, sock));
        }
    }
    out
}

fn iface_matches_target_v4(iface: &PhysicalLanIfaceV4, target: std::net::Ipv4Addr) -> bool {
    let local_u32 = u32::from_be_bytes(iface.ip.octets());
    let target_u32 = u32::from_be_bytes(target.octets());
    let raw_mask = u32::from_be_bytes(iface.mask.octets());
    let mask_u32 = if raw_mask == 0 { 0xFFFF_FF00 } else { raw_mask };
    (local_u32 & mask_u32) == (target_u32 & mask_u32)
}

async fn recv_any_lan_probe_udp(
    wildcard: &UdpSocket,
    phys_socks: &[(PhysicalLanIfaceV4, UdpSocket)],
) -> std::io::Result<(Vec<u8>, SocketAddr)> {
    let mut buf = [0u8; 2048];
    std::future::poll_fn(|cx| {
        let mut rbuf = tokio::io::ReadBuf::new(&mut buf);
        if let std::task::Poll::Ready(res) = wildcard.poll_recv_from(cx, &mut rbuf) {
            return std::task::Poll::Ready(res.map(|addr| (rbuf.filled().to_vec(), addr)));
        }
        for (_, ps) in phys_socks {
            let mut pbuf = tokio::io::ReadBuf::new(&mut buf);
            if let std::task::Poll::Ready(res) = ps.poll_recv_from(cx, &mut pbuf) {
                return std::task::Poll::Ready(res.map(|addr| (pbuf.filled().to_vec(), addr)));
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// Spawns a responder on `0.0.0.0:discovery_port` (`SO_REUSEADDR` + `SO_REUSEPORT` so `KuKuVM` and
/// `KuKu Remote` coexist on the same host) that replies to `KUKU_REMOTE_DISCOVER_V1` UDP probes
/// and periodically announces presence on all physical LAN NIC subnet broadcasts.
pub fn spawn_lan_discovery_responder(
    discovery_port: u16,
    beacon_provider: Arc<dyn Fn() -> LanDiscoveryBeacon + Send + Sync>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    crate::spawn_detached("kuku-krp-discovery", async move {
        let Some(sock) = bind_reusable_lan_udp_listener(discovery_port) else {
            tracing::debug!("LAN discovery responder could not bind 0.0.0.0:{discovery_port}");
            return;
        };
        let mut buf = [0u8; 1024];

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                recv = sock.recv_from(&mut buf) => {
                    if let Ok((len, peer)) = recv
                        && buf[..len].starts_with(DISCOVERY_PROBE_MAGIC) {
                            let beacon = beacon_provider();
                            if let Ok(json) = serde_json::to_vec(&beacon) {
                                let sent_ok = sock.send_to(&json, peer).await.is_ok();
                                if let std::net::IpAddr::V4(peer_v4) = peer.ip()
                                    && peer_v4.is_private()
                                    && (!sent_ok || find_primary_physical_egress_v4_if_tun_active().is_some())
                                {
                                    for iface in collect_all_physical_lan_ifaces_v4() {
                                        if iface_matches_target_v4(&iface, peer_v4)
                                            && let Some(ps) = bind_physical_lan_udp_for_iface(&iface)
                                        {
                                            let _ = ps.send_to(&json, peer).await;
                                        }
                                    }
                                }
                            }
                        }
                }
                _ = tokio::time::sleep(Duration::from_secs(5)) => {
                    let beacon = beacon_provider();
                    if let Ok(json) = serde_json::to_vec(&beacon) {
                        let _ = sock.send_to(&json, ("255.255.255.255", discovery_port)).await;
                        for iface in collect_all_physical_lan_ifaces_v4() {
                            if let Some(ps) = bind_physical_lan_udp_for_iface(&iface) {
                                for bcast in subnet_broadcasts_v4(iface.ip, iface.mask) {
                                    let _ = ps.send_to(&json, (bcast, discovery_port)).await;
                                }
                                let _ = ps.send_to(&json, ("255.255.255.255", discovery_port)).await;
                            }
                        }
                    }
                }
            }
        }
    });
}

async fn emit_lan_discovery_probe_wave(
    wildcard: &UdpSocket,
    phys_socks: &[(PhysicalLanIfaceV4, UdpSocket)],
    ports: [u16; 2],
    unicast_hints: &[std::net::Ipv4Addr],
    arp_neighbors: &[std::net::Ipv4Addr],
) {
    for target_port in ports {
        let _ = wildcard
            .send_to(DISCOVERY_PROBE_MAGIC, ("127.0.0.1", target_port))
            .await;

        // 1. Explicit hint LAN IPs (survives AP broadcast isolation & multi-VLAN L3 routing)
        for &v4 in unicast_hints {
            let mut sent_phys = false;
            for (iface, ps) in phys_socks {
                if iface_matches_target_v4(iface, v4) {
                    let _ = ps.send_to(DISCOVERY_PROBE_MAGIC, (v4, target_port)).await;
                    sent_phys = true;
                }
            }
            if !sent_phys {
                for (_, ps) in phys_socks {
                    let _ = ps.send_to(DISCOVERY_PROBE_MAGIC, (v4, target_port)).await;
                }
            }
            let _ = wildcard
                .send_to(DISCOVERY_PROBE_MAGIC, (v4, target_port))
                .await;
        }

        // 2. Live OS ARP neighbor unicast sweep (finds peers even when AP isolation drops broadcast
        //    AND Cloud `lan_addrs` is empty or stale after DHCP lease change)
        for &arp_v4 in arp_neighbors {
            if unicast_hints.contains(&arp_v4) {
                continue;
            }
            let mut sent_phys = false;
            for (iface, ps) in phys_socks {
                if iface_matches_target_v4(iface, arp_v4) {
                    let _ = ps
                        .send_to(DISCOVERY_PROBE_MAGIC, (arp_v4, target_port))
                        .await;
                    sent_phys = true;
                }
            }
            if !sent_phys {
                let _ = wildcard
                    .send_to(DISCOVERY_PROBE_MAGIC, (arp_v4, target_port))
                    .await;
            }
        }

        // 3. Exact CIDR directed broadcasts + /24 broadcasts + 255.255.255.255 across EVERY physical NIC
        for (iface, ps) in phys_socks {
            for bcast in subnet_broadcasts_v4(iface.ip, iface.mask) {
                let _ = ps
                    .send_to(DISCOVERY_PROBE_MAGIC, (bcast, target_port))
                    .await;
                let _ = wildcard
                    .send_to(DISCOVERY_PROBE_MAGIC, (bcast, target_port))
                    .await;
            }
            let _ = ps
                .send_to(DISCOVERY_PROBE_MAGIC, ("255.255.255.255", target_port))
                .await;
        }
        let _ = wildcard
            .send_to(DISCOVERY_PROBE_MAGIC, ("255.255.255.255", target_port))
            .await;
    }
}

/// Actively probes `127.0.0.1`, all physical Ethernet/Wi-Fi NIC CIDR broadcasts, and live OS ARP
/// neighbors on `DEFAULT_DISCOVERY_UDP_PORT` (`+1`), returning all unique responding `KuKuVM` hosts
/// and `kuku-remote` agents within `timeout_ms`.
pub async fn scan_lan_peers(discovery_port: u16, timeout_ms: u64) -> Vec<DiscoveredPeer> {
    let port = if discovery_port == 0 {
        DEFAULT_DISCOVERY_UDP_PORT
    } else {
        discovery_port
    };
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new();
    };
    disable_windows_udp_connreset_tokio(&sock);
    let _ = sock.set_broadcast(true);
    let phys_socks = bind_all_physical_lan_probe_udps();
    let ifaces: Vec<PhysicalLanIfaceV4> = phys_socks.iter().map(|(i, _)| *i).collect();
    let arp_neighbors = read_local_arp_lan_neighbors_v4(&ifaces);
    let ports = [port, port.saturating_add(1)];

    emit_lan_discovery_probe_wave(&sock, &phys_socks, ports, &[], &arp_neighbors).await;

    let mut by_host_id: HashMap<String, DiscoveredPeer> = HashMap::new();
    let clamped_ms = timeout_ms.clamp(80, 3_000);
    let mut deadline = Instant::now() + Duration::from_millis(clamped_ms);
    let mut second_wave_at = if clamped_ms >= 110 {
        Some(Instant::now() + Duration::from_millis(55))
    } else {
        None
    };
    let mut tightened_after_hit = false;

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if let Some(sw) = second_wave_at
            && now >= sw
        {
            second_wave_at = None;
            emit_lan_discovery_probe_wave(&sock, &phys_socks, ports, &[], &arp_neighbors).await;
        }
        let wait_until = match second_wave_at {
            Some(sw) if sw < deadline => sw,
            _ => deadline,
        };
        let rem = wait_until.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            continue;
        }
        let recv_res = tokio::time::timeout(rem, recv_any_lan_probe_udp(&sock, &phys_socks)).await;
        match recv_res {
            Ok(Ok((payload, src_addr))) => {
                if let Ok(beacon) = serde_json::from_slice::<LanDiscoveryBeacon>(&payload) {
                    let connect_addr = SocketAddr::new(src_addr.ip(), beacon.krp_port).to_string();
                    // Prefer non-loopback LAN address when both loopback and LAN reply for the same host_id.
                    let replace = by_host_id
                        .get(&beacon.host_id)
                        .map(|prev| prev.addr.starts_with("127."))
                        .unwrap_or(true);
                    if replace {
                        by_host_id.insert(
                            beacon.host_id.clone(),
                            DiscoveredPeer {
                                addr: connect_addr,
                                beacon,
                            },
                        );
                    }
                    // Once local/LAN peers respond, collect stragglers for at most 120ms instead of blocking full timeout.
                    if !tightened_after_hit {
                        tightened_after_hit = true;
                        deadline = deadline.min(Instant::now() + Duration::from_millis(120));
                    }
                }
            }
            // Windows WSAECONNRESET / ICMP Port Unreachable from probing loopback or closed hosts
            // triggers transient recv_from errors; keep listening until deadline expires.
            Ok(Err(_)) => continue,
            Err(_) => continue,
        }
    }

    let mut out: Vec<DiscoveredPeer> = by_host_id.into_values().collect();
    out.sort_by(|a, b| a.beacon.host_name.cmp(&b.beacon.host_name));
    out
}

/// Ultra-fast (`1–4ms` on Wi-Fi/Ethernet) targeted multi-NIC LAN discovery probe for `target_device_id`.
/// Sweeps `hint_lan_addrs`, live OS kernel ARP neighbors across ALL physical Ethernet/Wi-Fi adapters
/// (piercing AP-isolated Wi-Fi and stale Cloud `lan_addrs`), and exact CIDR subnet broadcasts,
/// returning the live `ip:krp_port` immediately when `beacon.host_id == target_device_id` responds!
pub async fn probe_lan_peer_instant(
    target_device_id: &str,
    hint_lan_addrs: &[String],
    timeout_ms: u64,
) -> Option<String> {
    let clean_target = target_device_id.trim();
    if clean_target.is_empty() {
        return None;
    }
    let port = DEFAULT_DISCOVERY_UDP_PORT;
    let sock = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    disable_windows_udp_connreset_tokio(&sock);
    let _ = sock.set_broadcast(true);

    let mut hint_v4s: Vec<std::net::Ipv4Addr> = Vec::new();
    for hint in hint_lan_addrs {
        let stripped = hint.trim().strip_prefix("udp://").unwrap_or(hint.trim());
        if let Ok(sa) = stripped.parse::<SocketAddr>()
            && let std::net::IpAddr::V4(v4) = sa.ip()
            && (v4.is_private() || v4.is_loopback())
            && !hint_v4s.contains(&v4)
        {
            hint_v4s.push(v4);
        }
    }
    let first_hint_v4 = hint_v4s.iter().copied().find(|v4| v4.is_private());
    let phys_socks = bind_all_physical_lan_probe_udps();
    let ifaces: Vec<PhysicalLanIfaceV4> = phys_socks.iter().map(|(i, _)| *i).collect();
    let arp_neighbors = read_local_arp_lan_neighbors_v4(&ifaces);
    let ports = [port, port.saturating_add(1)];

    emit_lan_discovery_probe_wave(&sock, &phys_socks, ports, &hint_v4s, &arp_neighbors).await;

    let clamped_ms = timeout_ms.clamp(20, 600);
    let deadline = Instant::now() + Duration::from_millis(clamped_ms);
    let mut second_wave_at = if clamped_ms >= 90 {
        Some(Instant::now() + Duration::from_millis(45))
    } else {
        None
    };

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if let Some(sw) = second_wave_at
            && now >= sw
        {
            second_wave_at = None;
            emit_lan_discovery_probe_wave(&sock, &phys_socks, ports, &hint_v4s, &arp_neighbors)
                .await;
        }
        let wait_until = match second_wave_at {
            Some(sw) if sw < deadline => sw,
            _ => deadline,
        };
        let rem = wait_until.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            continue;
        }
        let recv_res = tokio::time::timeout(rem, recv_any_lan_probe_udp(&sock, &phys_socks)).await;
        match recv_res {
            Ok(Ok((payload, src_addr))) => {
                if let Ok(beacon) = serde_json::from_slice::<LanDiscoveryBeacon>(&payload)
                    && beacon.host_id.trim() == clean_target
                    && beacon.krp_port > 0
                {
                    let ip = if src_addr.ip().is_loopback() {
                        first_hint_v4
                            .map(std::net::IpAddr::V4)
                            .unwrap_or_else(|| src_addr.ip())
                    } else {
                        src_addr.ip()
                    };
                    return Some(SocketAddr::new(ip, beacon.krp_port).to_string());
                }
            }
            Ok(Err(_)) => continue,
            Err(_) => continue,
        }
    }
    None
}

#[cfg(unix)]
fn is_virtual_unix_iface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "utun", "tun", "tap", "wg", "tailscale", "zt", "mihomo", "clash", "meta", "sing",
        "nekobox", "docker", "podman", "veth", "br-", "virbr", "lxdbr", "lxcbr", "incusbr",
        "cni", "flannel", "cali", "cilium", "vmnet", "vmenet", "vboxnet", "bridge", "awdl",
        "llw", "anpi",
    ]
    .iter()
    .any(|pfx| lower.starts_with(pfx))
}

#[cfg(any(target_os = "windows", test))]
fn prefix_len_to_ipv4_mask(prefix_len: u8) -> std::net::Ipv4Addr {
    if prefix_len == 0 {
        std::net::Ipv4Addr::new(0, 0, 0, 0)
    } else if prefix_len >= 32 {
        std::net::Ipv4Addr::new(255, 255, 255, 255)
    } else {
        std::net::Ipv4Addr::from((!0u32) << (32 - prefix_len))
    }
}

#[cfg(any(target_os = "windows", test))]
fn classify_windows_adapter_names(is_hw_type: bool, desc_lower: &str, friendly_lower: &str) -> (bool, bool) {
    let combined_has = |pat: &str| desc_lower.contains(pat) || friendly_lower.contains(pat);
    let is_tun_proxy = [
        "wintun",
        "clash",
        "mihomo",
        "sing-tun",
        "singbox",
        "sing-box",
        "nekobox",
        "flclash",
        "verge",
        "meta",
        "v2ray",
        "xray",
        "hysteria",
        "shadowsocks",
        "outline",
        "trusttun",
        "netfilter",
        "uu ",
        "uubooster",
        "leigod",
        "xunyou",
        "qiyou",
    ]
    .iter()
    .any(|k| combined_has(k));
    let is_virtual = !is_hw_type
        || is_tun_proxy
        || [
            "tap-",
            "wireguard",
            "tailscale",
            "zerotier",
            "radmin",
            "hamachi",
            "hyper-v",
            "vethernet",
            "wsl",
            "vmware",
            "virtualbox",
            "vbox",
            "npcap",
            "loopback",
            "sangfor",
            "astrill",
            "openvpn",
            "anyconnect",
            "fortissl",
            "bluetooth",
            "ndiswan",
            "teredo",
            "6to4",
            "isatap",
            "vpn",
            "tunnel",
            "virtual",
        ]
        .iter()
        .any(|k| combined_has(k));
    (is_virtual, is_tun_proxy)
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
struct WinIpv4AdapterEntry {
    if_index: u32,
    ip: std::net::Ipv4Addr,
    mask: std::net::Ipv4Addr,
    has_gateway: bool,
    ipv4_metric: u32,
    is_virtual: bool,
    is_tun_proxy: bool,
}

#[cfg(target_os = "windows")]
unsafe fn pwstr_to_string_lossy(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *p.0.add(len) != 0 && len < 512 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len))
            .trim()
            .to_owned()
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
struct WinIpv6AdapterEntry {
    if_index: u32,
    ip: std::net::Ipv6Addr,
    has_gateway: bool,
    ipv6_metric: u32,
    is_physical: bool,
}

#[cfg(target_os = "windows")]
fn collect_windows_adapters() -> (Vec<WinIpv4AdapterEntry>, Vec<WinIpv6AdapterEntry>, bool) {
    use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_IEEE80211, IF_TYPE_IEEE8023AD_LAG,
        IP_ADAPTER_ADDRESSES_LH, MIB_IF_TYPE_ETHERNET,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, IpDadStatePreferred, SOCKADDR_IN, SOCKADDR_IN6,
    };

    let mut v4_out = Vec::new();
    let mut v6_out = Vec::new();
    let mut any_tun_proxy = false;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 32 * 1024;
    let mut aligned: Vec<u64> = vec![0u64; (buf_len as usize).div_ceil(8)];
    unsafe {
        let mut rc = GetAdaptersAddresses(
            AF_UNSPEC.0 as u32,
            flags,
            None,
            Some(aligned.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
            &mut buf_len,
        );
        if rc == ERROR_BUFFER_OVERFLOW.0 && buf_len > 0 && buf_len <= 4 * 1024 * 1024 {
            aligned.resize((buf_len as usize).div_ceil(8), 0);
            rc = GetAdaptersAddresses(
                AF_UNSPEC.0 as u32,
                flags,
                None,
                Some(aligned.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut buf_len,
            );
        }
        if rc != 0 {
            return (v4_out, v6_out, false);
        }
        let mut cur: *const IP_ADAPTER_ADDRESSES_LH =
            aligned.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut ad_guard = 0usize;
        while !cur.is_null() && ad_guard < 128 {
            ad_guard += 1;
            let ad = &*cur;
            if ad.OperStatus == IfOperStatusUp {
                let desc = pwstr_to_string_lossy(ad.Description).to_ascii_lowercase();
                let friendly = pwstr_to_string_lossy(ad.FriendlyName).to_ascii_lowercase();
                let has_gateway = !ad.FirstGatewayAddress.is_null();
                let is_hw_type = matches!(
                    ad.IfType,
                    MIB_IF_TYPE_ETHERNET | IF_TYPE_IEEE80211 | IF_TYPE_IEEE8023AD_LAG
                );
                let (is_virtual, is_tun_proxy) =
                    classify_windows_adapter_names(is_hw_type, &desc, &friendly);
                if is_tun_proxy {
                    any_tun_proxy = true;
                }
                let if_index = ad.Anonymous1.Anonymous.IfIndex;

                let mut uni = ad.FirstUnicastAddress.cast_const();
                let mut uni_guard = 0usize;
                while !uni.is_null() && uni_guard < 64 {
                    uni_guard += 1;
                    let u = &*uni;
                    let sa_ptr = u.Address.lpSockaddr;
                    if !sa_ptr.is_null() {
                        let fam = (*sa_ptr).sa_family;
                        if fam == AF_INET && u.Address.iSockaddrLength >= size_of::<SOCKADDR_IN>() as i32 {
                            let sin = &*(sa_ptr as *const SOCKADDR_IN);
                            let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                            if !ip.is_unspecified() && !ip.is_loopback() {
                                let o = ip.octets();
                                let fake_tun = o[0] == 198 && (o[1] == 18 || o[1] == 19);
                                if fake_tun {
                                    any_tun_proxy = true;
                                }
                                let mask = prefix_len_to_ipv4_mask(u.OnLinkPrefixLength);
                                v4_out.push(WinIpv4AdapterEntry {
                                    if_index,
                                    ip,
                                    mask,
                                    has_gateway,
                                    ipv4_metric: ad.Ipv4Metric,
                                    is_virtual: is_virtual || fake_tun || is_cgnat_or_sdwan_ipv4(ip),
                                    is_tun_proxy: is_tun_proxy || fake_tun,
                                });
                            }
                        } else if fam == AF_INET6
                            && u.Address.iSockaddrLength >= size_of::<SOCKADDR_IN6>() as i32
                            && u.DadState == IpDadStatePreferred
                        {
                            let sin6 = &*(sa_ptr as *const SOCKADDR_IN6);
                            let v6 = std::net::Ipv6Addr::from(sin6.sin6_addr.u.Byte);
                            let scope = sin6.Anonymous.sin6_scope_id;
                            let segs = v6.segments();
                            if segs[0] == 0xfc00 || (segs[0] == 0xfdfe && segs[1] == 0xdcba) {
                                any_tun_proxy = true;
                            }
                            if scope == 0 && is_usable_direct_ipv6(v6) && !is_tun_proxy {
                                let is_overlay_v6 = segs[0] == 0xfd7a && segs[1] == 0x115c;
                                if !is_virtual || is_overlay_v6 {
                                    v6_out.push(WinIpv6AdapterEntry {
                                        if_index,
                                        ip: v6,
                                        has_gateway,
                                        ipv6_metric: ad.Ipv6Metric,
                                        is_physical: !is_virtual,
                                    });
                                }
                            }
                        }
                    }
                    uni = u.Next.cast_const();
                }
            }
            cur = ad.Next.cast_const();
        }
    }
    (v4_out, v6_out, any_tun_proxy)
}

#[cfg(target_os = "windows")]
fn collect_windows_ipv4_adapters() -> Vec<WinIpv4AdapterEntry> {
    collect_windows_adapters().0
}

#[cfg(unix)]
#[derive(Debug, Clone)]
struct UnixIpv4IfaceEntry {
    name: String,
    ip: std::net::Ipv4Addr,
    mask: std::net::Ipv4Addr,
    if_idx: Option<u32>,
    is_p2p: bool,
}

/// Queries active IPv4 interfaces on Unix (`macOS`, `iOS`, `Linux`, `Android`).
///
/// Critical Android 11–16 (`targetSdk >= 30`) fix: Bionic's `getifaddrs()` uses Netlink
/// `RTM_GETLINK`, which Android SELinux blocks with `EACCES` for non-system apps! Whenever
/// `getifaddrs()` fails or yields zero physical interfaces on Android/Linux, we fall back to
/// unprivileged `AF_INET` `ioctl(SIOCGIFFLAGS / SIOCGIFADDR / SIOCGIFNETMASK)` + `if_nametoindex`,
/// which is 100% permitted by Android SELinux and lets `IP_UNICAST_IF` (`oif wlan0`) hit Android
/// `ip rule 17000` ahead of global `VpnService` `tun0` (`ip rule 24000`)!
#[cfg(unix)]
fn collect_unix_ipv4_ifaces_and_tun_state() -> (Vec<UnixIpv4IfaceEntry>, bool) {
    use std::ffi::CStr;
    let mut entries: Vec<UnixIpv4IfaceEntry> = Vec::new();
    let mut tun_detected = false;
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    unsafe {
        if libc::getifaddrs(&mut ifap) == 0 && !ifap.is_null() {
            let mut cur = ifap;
            while !cur.is_null() {
                let ifa = &*cur;
                let flags = ifa.ifa_flags as i32;
                let is_up = (flags & libc::IFF_UP) != 0;
                let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
                let is_p2p = (flags & libc::IFF_POINTOPOINT) != 0;
                if is_up && !is_loopback && !ifa.ifa_addr.is_null() {
                    let name = if ifa.ifa_name.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned()
                    };
                    if (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                        let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                        let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                        let o = ip.octets();
                        if (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                            || (is_p2p && (name.starts_with("utun") || name.starts_with("tun") || name.starts_with("ppp")))
                        {
                            tun_detected = true;
                        }
                        let mask = if !ifa.ifa_netmask.is_null()
                            && (*ifa.ifa_netmask).sa_family as i32 == libc::AF_INET
                        {
                            let msin = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                            std::net::Ipv4Addr::from(u32::from_be(msin.sin_addr.s_addr))
                        } else {
                            std::net::Ipv4Addr::new(255, 255, 255, 0)
                        };
                        let if_idx = if !ifa.ifa_name.is_null() {
                            let idx = libc::if_nametoindex(ifa.ifa_name);
                            (idx > 0).then_some(idx)
                        } else {
                            None
                        };
                        entries.push(UnixIpv4IfaceEntry {
                            name,
                            ip,
                            mask,
                            if_idx,
                            is_p2p,
                        });
                    } else if is_p2p && (name.starts_with("utun") || name.starts_with("tun")) {
                        tun_detected = true;
                    }
                }
                cur = ifa.ifa_next;
            }
            libc::freeifaddrs(ifap);
        }
    }

    #[cfg(any(target_os = "android", target_os = "linux"))]
    if !entries.iter().any(|e| !e.is_p2p && !is_virtual_unix_iface_name(&e.name)) {
        const SIOCGIFFLAGS: u32 = 0x8913;
        const SIOCGIFADDR: u32 = 0x8915;
        const SIOCGIFNETMASK: u32 = 0x891b;
        const CAND_NAMES: &[&str] = &[
            "wlan0", "wlan1", "wlan2", "eth0", "eth1", "swlan0", "ap0", "rndis0", "ncm0", "usb0",
            "tun0", "tun1", "tun2", "ppp0", "wg0", "tailscale0",
        ];
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
            if fd >= 0 {
                for &cand in CAND_NAMES {
                    let mut c_name = [0u8; 17];
                    let bytes = cand.as_bytes();
                    if bytes.is_empty() || bytes.len() >= 16 {
                        continue;
                    }
                    c_name[..bytes.len()].copy_from_slice(bytes);

                    let mut ifr_flags = [0u8; 40];
                    ifr_flags[..bytes.len()].copy_from_slice(bytes);
                    if libc::ioctl(fd, SIOCGIFFLAGS as _, ifr_flags.as_mut_ptr()) != 0 {
                        continue;
                    }
                    let flags = i16::from_ne_bytes([ifr_flags[16], ifr_flags[17]]) as i32;
                    let is_up = (flags & libc::IFF_UP) != 0;
                    let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
                    let is_p2p = (flags & libc::IFF_POINTOPOINT) != 0;
                    if !is_up || is_loopback {
                        continue;
                    }
                    if cand.starts_with("tun") || cand.starts_with("ppp") {
                        tun_detected = true;
                    }

                    let mut ifr_addr = [0u8; 40];
                    ifr_addr[..bytes.len()].copy_from_slice(bytes);
                    if libc::ioctl(fd, SIOCGIFADDR as _, ifr_addr.as_mut_ptr()) != 0 {
                        continue;
                    }
                    let fam = u16::from_ne_bytes([ifr_addr[16], ifr_addr[17]]) as i32;
                    if fam != libc::AF_INET {
                        continue;
                    }
                    let ip = std::net::Ipv4Addr::new(
                        ifr_addr[20],
                        ifr_addr[21],
                        ifr_addr[22],
                        ifr_addr[23],
                    );
                    let o = ip.octets();
                    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
                        tun_detected = true;
                    }

                    let mut ifr_mask = [0u8; 40];
                    ifr_mask[..bytes.len()].copy_from_slice(bytes);
                    let mask = if libc::ioctl(fd, SIOCGIFNETMASK as _, ifr_mask.as_mut_ptr()) == 0 {
                        std::net::Ipv4Addr::new(
                            ifr_mask[20],
                            ifr_mask[21],
                            ifr_mask[22],
                            ifr_mask[23],
                        )
                    } else {
                        std::net::Ipv4Addr::new(255, 255, 255, 0)
                    };

                    let raw_idx = libc::if_nametoindex(c_name.as_ptr().cast::<libc::c_char>());
                    let if_idx = (raw_idx > 0).then_some(raw_idx);
                    if !entries.iter().any(|e| e.name == cand && e.ip == ip) {
                        entries.push(UnixIpv4IfaceEntry {
                            name: cand.to_owned(),
                            ip,
                            mask,
                            if_idx,
                            is_p2p,
                        });
                    }
                }
                let _ = libc::close(fd);
            }
        }
    }

    (entries, tun_detected)
}

const TUN_PHYS_EGRESS_CACHE_TTL: Duration = Duration::from_millis(2_000);

#[allow(clippy::type_complexity)]
static PRIMARY_PHYS_EGRESS_V4_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<(Instant, Option<(std::net::Ipv4Addr, Option<u32>)>)>>,
> = std::sync::OnceLock::new();

#[allow(clippy::type_complexity)]
static PRIMARY_PHYS_EGRESS_V6_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<(Instant, Option<(std::net::Ipv6Addr, Option<u32>)>)>>,
> = std::sync::OnceLock::new();

/// When a userspace VPN/Proxy TUN interface (`utun*` / `tun*` / `Wintun` / `198.18.0.0/15` Fake-IP TUN)
/// is active on the host, returns the primary physical Ethernet/Wi-Fi NIC `(local_ipv4, optional_ifindex)`.
pub fn find_primary_physical_egress_v4_if_tun_active() -> Option<(std::net::Ipv4Addr, Option<u32>)> {
    let cache = PRIMARY_PHYS_EGRESS_V4_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = *guard
        && ts.elapsed() < TUN_PHYS_EGRESS_CACHE_TTL
    {
        return cached;
    }

    fn compute_phys_v4() -> Option<(std::net::Ipv4Addr, Option<u32>)> {
        #[cfg(unix)]
        {
            let (entries, tun_detected) = collect_unix_ipv4_ifaces_and_tun_state();
            if !tun_detected {
                return None;
            }
            let mut best_phys: Option<(u8, std::net::Ipv4Addr, Option<u32>)> = None;
            for e in entries {
                if !e.is_p2p
                    && is_usable_lan_ipv4(e.ip)
                    && !is_cgnat_or_sdwan_ipv4(e.ip)
                    && !is_virtual_unix_iface_name(&e.name)
                {
                    let rank = if e.name.starts_with("en")
                        || e.name.starts_with("eth")
                        || e.name.starts_with("wl")
                    {
                        0u8
                    } else {
                        1u8
                    };
                    if best_phys.as_ref().is_none_or(|(r, _, _)| rank < *r) {
                        best_phys = Some((rank, e.ip, e.if_idx));
                    }
                }
            }
            best_phys.map(|(_, ip, idx)| (ip, idx))
        }
        #[cfg(target_os = "windows")]
        {
            let (adapters, _, tun_flag) = collect_windows_adapters();
            let tun_detected = tun_flag || adapters.iter().any(|a| a.is_tun_proxy);
            if !tun_detected {
                return None;
            }
            adapters
                .into_iter()
                .filter(|a| !a.is_virtual && is_usable_lan_ipv4(a.ip) && !is_cgnat_or_sdwan_ipv4(a.ip))
                .min_by_key(|a| (if a.has_gateway { 0u8 } else { 1u8 }, a.ipv4_metric))
                .map(|a| (a.ip, (a.if_index > 0).then_some(a.if_index)))
        }
        #[cfg(all(not(unix), not(target_os = "windows")))]
        {
            None
        }
    }
    let computed = compute_phys_v4();

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), computed));
    }
    computed
}

/// When a userspace VPN/Proxy TUN interface (`utun*` / `tun*` / `Wintun` / Fake-IP TUN) is active,
/// returns the primary physical Ethernet/Wi-Fi NIC's Global Unicast IPv6 `(local_ipv6, optional_ifindex)`
/// so outbound IPv6 P2P TCP/UDP sockets bind directly to the ISP IPv6 interface instead of TUN routes.
pub fn find_primary_physical_egress_v6_if_tun_active() -> Option<(std::net::Ipv6Addr, Option<u32>)> {
    let cache = PRIMARY_PHYS_EGRESS_V6_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = *guard
        && ts.elapsed() < TUN_PHYS_EGRESS_CACHE_TTL
    {
        return cached;
    }

    fn compute_phys_v6() -> Option<(std::net::Ipv6Addr, Option<u32>)> {
        #[cfg(unix)]
        {
            use std::ffi::CStr;
            let (_, mut tun_detected) = collect_unix_ipv4_ifaces_and_tun_state();
            let mut best_phys: Option<(u8, std::net::Ipv6Addr, Option<u32>)> = None;
            let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
            unsafe {
                if libc::getifaddrs(&mut ifap) == 0 && !ifap.is_null() {
                    let mut cur = ifap;
                    while !cur.is_null() {
                        let ifa = &*cur;
                        let flags = ifa.ifa_flags as i32;
                        let is_up = (flags & libc::IFF_UP) != 0;
                        let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
                        let is_p2p = (flags & libc::IFF_POINTOPOINT) != 0;
                        if is_up && !is_loopback && !ifa.ifa_addr.is_null() {
                            let name = if ifa.ifa_name.is_null() {
                                String::new()
                            } else {
                                CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned()
                            };
                            if is_p2p
                                && (name.starts_with("utun")
                                    || name.starts_with("tun")
                                    || name.starts_with("ppp"))
                            {
                                tun_detected = true;
                            }
                            if (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET6 {
                                let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                                let v6 = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                                let segs = v6.segments();
                                if segs[0] == 0xfc00 || (segs[0] == 0xfdfe && segs[1] == 0xdcba) {
                                    tun_detected = true;
                                }
                                if !is_p2p
                                    && sin6.sin6_scope_id == 0
                                    && is_global_unicast_ipv6(v6)
                                    && !is_virtual_unix_iface_name(&name)
                                {
                                    let rank = if name.starts_with("en")
                                        || name.starts_with("eth")
                                        || name.starts_with("wl")
                                    {
                                        0u8
                                    } else {
                                        1u8
                                    };
                                    let if_idx = if !ifa.ifa_name.is_null() {
                                        let idx = libc::if_nametoindex(ifa.ifa_name);
                                        (idx > 0).then_some(idx)
                                    } else {
                                        None
                                    };
                                    if best_phys.as_ref().is_none_or(|(r, _, _)| rank < *r) {
                                        best_phys = Some((rank, v6, if_idx));
                                    }
                                }
                            }
                        }
                        cur = ifa.ifa_next;
                    }
                    libc::freeifaddrs(ifap);
                }
            }

            #[cfg(any(target_os = "linux", target_os = "android"))]
            if best_phys.is_none()
                && tun_detected
                && let Ok(inet6_txt) = std::fs::read_to_string("/proc/net/if_inet6")
            {
                for line in inet6_txt.lines() {
                    let mut cols = line.split_whitespace();
                    let (Some(hex_ip), Some(hex_idx), Some(_plen), Some(hex_scope), Some(hex_flags), Some(name)) = (
                        cols.next(),
                        cols.next(),
                        cols.next(),
                        cols.next(),
                        cols.next(),
                        cols.next(),
                    ) else {
                        continue;
                    };
                    if hex_ip.len() != 32 || is_virtual_unix_iface_name(name) {
                        continue;
                    }
                    let scope = u8::from_str_radix(hex_scope, 16).unwrap_or(0xff);
                    let ifa_flags = u8::from_str_radix(hex_flags, 16).unwrap_or(0xff);
                    // Require global scope (0x00) and skip tentative/deprecated/failed DAD (0xe0).
                    if scope != 0 || (ifa_flags & 0xe0) != 0 {
                        continue;
                    }
                    let mut oct = [0u8; 16];
                    let mut ok_hex = true;
                    for (i, slot) in oct.iter_mut().enumerate() {
                        match u8::from_str_radix(&hex_ip[i * 2..i * 2 + 2], 16) {
                            Ok(b) => *slot = b,
                            Err(_) => {
                                ok_hex = false;
                                break;
                            }
                        }
                    }
                    if !ok_hex {
                        continue;
                    }
                    let v6 = std::net::Ipv6Addr::from(oct);
                    if !is_global_unicast_ipv6(v6) {
                        continue;
                    }
                    let idx_opt = u32::from_str_radix(hex_idx, 16)
                        .ok()
                        .filter(|&n| n > 0);
                    let rank = if name.starts_with("eth") || name.starts_with("wl") || name.starts_with("en") {
                        0u8
                    } else {
                        1u8
                    };
                    if best_phys.as_ref().is_none_or(|(r, _, _)| rank < *r) {
                        best_phys = Some((rank, v6, idx_opt));
                    }
                }
            }

            if !tun_detected {
                None
            } else {
                best_phys.map(|(_, ip, idx)| (ip, idx))
            }
        }
        #[cfg(target_os = "windows")]
        {
            let (v4_adapters, v6_adapters, tun_flag) = collect_windows_adapters();
            let tun_detected = tun_flag || v4_adapters.iter().any(|a| a.is_tun_proxy);
            if !tun_detected {
                return None;
            }
            v6_adapters
                .into_iter()
                .filter(|a| a.is_physical && is_global_unicast_ipv6(a.ip))
                .min_by_key(|a| (if a.has_gateway { 0u8 } else { 1u8 }, a.ipv6_metric))
                .map(|a| (a.ip, (a.if_index > 0).then_some(a.if_index)))
        }
        #[cfg(all(not(unix), not(target_os = "windows")))]
        {
            None
        }
    }
    let computed = compute_phys_v6();

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), computed));
    }
    computed
}

/// Finds the local **physical** NIC `(local_ipv4, optional_ifindex)` on the same subnet as `peer_v4`
/// across macOS (`IP_BOUND_IF`), Windows (`IP_UNICAST_IF`), and Linux (`IP_UNICAST_IF`), so outbound
/// LAN TCP/UDP sockets bind directly to Ethernet/Wi-Fi and bypass userspace proxy TUN interfaces.
pub fn find_local_physical_lan_bind_v4(
    peer_v4: std::net::Ipv4Addr,
) -> Option<(std::net::Ipv4Addr, Option<u32>)> {
    if peer_v4.is_loopback() || !peer_v4.is_private() || is_cgnat_or_sdwan_ipv4(peer_v4) {
        return None;
    }
    #[cfg(unix)]
    {
        let peer_u32 = u32::from_be_bytes(peer_v4.octets());
        let (entries, _) = collect_unix_ipv4_ifaces_and_tun_state();
        let mut found: Option<(u8, std::net::Ipv4Addr, Option<u32>)> = None;
        for e in entries {
            if !e.is_p2p && !is_virtual_unix_iface_name(&e.name) && is_usable_lan_ipv4(e.ip) {
                let local_u32 = u32::from_be_bytes(e.ip.octets());
                let raw_mask = u32::from_be_bytes(e.mask.octets());
                let mask_u32 = if raw_mask == 0 { 0xFFFF_FF00 } else { raw_mask };
                if (local_u32 & mask_u32) == (peer_u32 & mask_u32) {
                    let rank = if e.name.starts_with("en")
                        || e.name.starts_with("eth")
                        || e.name.starts_with("wl")
                    {
                        0u8
                    } else {
                        1u8
                    };
                    if found.as_ref().is_none_or(|(r, _, _)| rank < *r) {
                        found = Some((rank, e.ip, e.if_idx));
                    }
                }
            }
        }
        found.map(|(_, ip, idx)| (ip, idx))
    }
    #[cfg(target_os = "windows")]
    {
        let peer_u32 = u32::from_be_bytes(peer_v4.octets());
        let mut best: Option<WinIpv4AdapterEntry> = None;
        for ad in collect_windows_ipv4_adapters() {
            if !ad.is_virtual && is_usable_lan_ipv4(ad.ip) {
                let local_u32 = u32::from_be_bytes(ad.ip.octets());
                let mask_u32 = u32::from_be_bytes(ad.mask.octets());
                if mask_u32 != 0 && (local_u32 & mask_u32) == (peer_u32 & mask_u32) {
                    let take = best.as_ref().is_none_or(|b| {
                        (!ad.has_gateway, ad.ipv4_metric) < (!b.has_gateway, b.ipv4_metric)
                    });
                    if take {
                        best = Some(ad);
                    }
                }
            }
        }
        best.map(|ad| (ad.ip, (ad.if_index > 0).then_some(ad.if_index)))
    }
    #[cfg(all(not(unix), not(target_os = "windows")))]
    {
        None
    }
}

/// Finds a matching **virtual / SD-WAN / VPN** NIC (`100.64.0.0/10` overlay mesh, virtual L2/L3 adapter,
/// or corporate `utun`/`Wintun`/`tun0`) on the same subnet as `peer_v4` so connections seamlessly fall
/// back to virtual-NIC P2P whenever physical-NIC direct reachability is unavailable.
pub fn find_local_virtual_nic_bind_v4(
    peer_v4: std::net::Ipv4Addr,
) -> Option<(std::net::Ipv4Addr, Option<u32>)> {
    if peer_v4.is_loopback() || (!peer_v4.is_private() && !is_cgnat_or_sdwan_ipv4(peer_v4)) {
        return None;
    }
    #[cfg(unix)]
    {
        let peer_u32 = u32::from_be_bytes(peer_v4.octets());
        let (entries, _) = collect_unix_ipv4_ifaces_and_tun_state();
        for e in entries {
            if (e.is_p2p || is_virtual_unix_iface_name(&e.name)) && is_usable_lan_ipv4(e.ip) {
                let local_u32 = u32::from_be_bytes(e.ip.octets());
                let raw_m = u32::from_be_bytes(e.mask.octets());
                let mask_u32 = if raw_m == 0 || (raw_m == 0xFFFF_FFFF && is_cgnat_or_sdwan_ipv4(e.ip)) {
                    if is_cgnat_or_sdwan_ipv4(e.ip) {
                        0xFFC0_0000 // RFC 6598 100.64.0.0/10 overlay point-to-point
                    } else {
                        0xFFFF_FF00
                    }
                } else {
                    raw_m
                };
                if mask_u32 != 0 && (local_u32 & mask_u32) == (peer_u32 & mask_u32) {
                    return Some((e.ip, e.if_idx));
                }
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let peer_u32 = u32::from_be_bytes(peer_v4.octets());
        for ad in collect_windows_ipv4_adapters() {
            if ad.is_virtual && !ad.is_tun_proxy && is_usable_lan_ipv4(ad.ip) {
                let local_u32 = u32::from_be_bytes(ad.ip.octets());
                let raw_mask = u32::from_be_bytes(ad.mask.octets());
                let mask_u32 = if raw_mask == 0xFFFF_FFFF && is_cgnat_or_sdwan_ipv4(ad.ip) {
                    0xFFC0_0000
                } else {
                    raw_mask
                };
                if mask_u32 != 0 && (local_u32 & mask_u32) == (peer_u32 & mask_u32) {
                    return Some((ad.ip, (ad.if_index > 0).then_some(ad.if_index)));
                }
            }
        }
        None
    }
    #[cfg(all(not(unix), not(target_os = "windows")))]
    {
        None
    }
}

fn is_usable_lan_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_multicast() {
        return false;
    }
    // Exclude RFC 2544 benchmarking / Fake-IP TUN proxy pool (198.18.0.0/15).
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return false;
    }
    true
}

pub fn is_cgnat_or_sdwan_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

/// Returns true when `ip` belongs to a virtual mesh overlay ULA (`fd7a:115c:a1e0::/48` or valid
/// non-FakeIP `fd00::/8` ULA).
pub fn is_overlay_ula_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if !is_usable_direct_ipv6(ip) {
        return false;
    }
    (ip.segments()[0] & 0xff00) == 0xfd00
}

/// Computes a deterministic, port-insensitive 64-bit FNV-1a fingerprint over normalized local NIC IPs.
/// Ephemeral port changes (`192.168.1.5:0` vs `192.168.1.5:51234`) produce the exact same hash,
/// while switching Wi-Fi, cellular, IPv6, or virtual overlay interfaces changes the hash immediately.
pub fn compute_local_nic_fingerprint(local_addrs: &[String]) -> u64 {
    let mut ips: Vec<String> = Vec::with_capacity(local_addrs.len());
    for raw in local_addrs {
        let trimmed = raw.trim().strip_prefix("udp://").unwrap_or(raw.trim());
        let ip_opt = if let Ok(sa) = trimmed.parse::<SocketAddr>() {
            Some(sa.ip().to_string())
        } else if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
            Some(ip.to_string())
        } else {
            None
        };
        if let Some(ip_str) = ip_opt
            && !ips.contains(&ip_str)
        {
            ips.push(ip_str);
        }
    }
    ips.sort_unstable();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for ip in &ips {
        for &b in ip.as_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= u64::from(b'|');
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Returns true when `ip` is a routable Global Unicast IPv6 (`2000::/3`, excluding documentation
/// `2001:db8::/32` and legacy 6to4/Teredo tunnels) or Unique Local IPv6 (`fc00::/7` virtual mesh ULA).
pub fn is_usable_direct_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.to_ipv4_mapped().is_some() {
        return false;
    }
    let segs = ip.segments();
    // Exclude link-local fe80::/10 (requires interface zone index, unroutable across peers)
    if (segs[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    // Exclude documentation 2001:db8::/32, Teredo 2001:0000::/32, and legacy 6to4 2002::/16
    if (segs[0] == 0x2001 && (segs[1] == 0x0db8 || segs[1] == 0x0000)) || segs[0] == 0x2002 {
        return false;
    }
    // Exclude Fake-IPv6 proxy pools (`fc00::/18`, commonly `fdfe:dcba:9876::/48` or `fc00::/64`)
    // while keeping overlay mesh ULA (`fd7a:115c:a1e0::/48`) and standard `fd00::/8` LAN ULA.
    if segs[0] == 0xfc00 || (segs[0] == 0xfdfe && segs[1] == 0xdcba) {
        return false;
    }
    let is_global = (segs[0] & 0xe000) == 0x2000;
    let is_ula = (segs[0] & 0xff00) == 0xfd00;
    is_global || is_ula
}

/// Returns true strictly for routable ISP Global Unicast IPv6 (`2000::/3`, excluding documentation
/// `2001:db8::/32`, Teredo `2001:0000::/32`, legacy 6to4 `2002::/16`, link-local, and ULA `fc00::/7`).
pub fn is_global_unicast_ipv6(ip: std::net::Ipv6Addr) -> bool {
    is_usable_direct_ipv6(ip) && (ip.segments()[0] & 0xe000) == 0x2000
}

const LOCAL_LAN_RAW_IPS_CACHE_TTL: Duration = Duration::from_millis(10_000);

#[allow(clippy::type_complexity)]
static LOCAL_LAN_RAW_IPS_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<(Instant, Vec<std::net::IpAddr>)>>,
> = std::sync::OnceLock::new();

#[allow(clippy::type_complexity)]
static LOCAL_GLOBAL_IPV6_PREFIXES_CACHE: std::sync::OnceLock<
    std::sync::RwLock<Option<(Instant, Vec<[u16; 4]>)>>,
> = std::sync::OnceLock::new();

/// Invalidates the process-wide `detect_local_lan_ips` raw IP cache, `/64` IPv6 prefix cache,
/// and physical egress NIC caches so interface transitions immediately re-query OS network adapters.
pub fn invalidate_local_lan_ip_cache() {
    if let Some(lock) = LOCAL_LAN_RAW_IPS_CACHE.get()
        && let Ok(mut g) = lock.lock()
    {
        *g = None;
    }
    if let Some(v6_lock) = LOCAL_GLOBAL_IPV6_PREFIXES_CACHE.get()
        && let Ok(mut w) = v6_lock.write()
    {
        *w = None;
    }
    if let Some(e4_lock) = PRIMARY_PHYS_EGRESS_V4_CACHE.get()
        && let Ok(mut g) = e4_lock.lock()
    {
        *g = None;
    }
    if let Some(e6_lock) = PRIMARY_PHYS_EGRESS_V6_CACHE.get()
        && let Ok(mut g) = e6_lock.lock()
    {
        *g = None;
    }
}

fn probe_udp_route_v4(target: SocketAddr) -> Option<std::net::Ipv4Addr> {
    let sock = std::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0))).ok()?;
    sock.connect(target).ok()?;
    match sock.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v4) if is_usable_lan_ipv4(v4) => Some(v4),
        _ => None,
    }
}

fn probe_udp_route_v6(target: SocketAddr) -> Option<std::net::Ipv6Addr> {
    let sock = std::net::UdpSocket::bind(SocketAddr::from(([0u16; 8], 0))).ok()?;
    sock.connect(target).ok()?;
    match sock.local_addr().ok()?.ip() {
        std::net::IpAddr::V6(v6) if is_usable_direct_ipv6(v6) => Some(v6),
        _ => None,
    }
}

fn probe_fallback_udp_routes(
    raw_ips: &mut Vec<std::net::IpAddr>,
    excluded_v4s: &[std::net::Ipv4Addr],
) {
    for probe in [
        SocketAddr::from(([192, 168, 255, 254], 1)),
        SocketAddr::from(([10, 255, 255, 254], 1)),
        SocketAddr::from(([223, 5, 5, 5], 80)),
        SocketAddr::from(([8, 8, 8, 8], 80)),
    ] {
        if let Some(v4) = probe_udp_route_v4(probe)
            && !excluded_v4s.contains(&v4)
        {
            let ip = std::net::IpAddr::V4(v4);
            if !raw_ips.contains(&ip) {
                raw_ips.push(ip);
            }
        }
    }

    for v6_probe in [
        SocketAddr::from(([0x2400, 0x3200, 0, 0, 0, 0, 0, 1], 53)),
        SocketAddr::from(([0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111], 53)),
    ] {
        if let Some(v6) = probe_udp_route_v6(v6_probe) {
            let ip = std::net::IpAddr::V6(v6);
            if !raw_ips.contains(&ip) {
                raw_ips.push(ip);
            }
        }
    }
}

#[cfg(unix)]
fn collect_unix_lan_raw_ips() -> Vec<std::net::IpAddr> {
    use std::ffi::CStr;
    let mut candidates: Vec<(u8, std::net::IpAddr)> = Vec::new();
    let (v4_entries, _) = collect_unix_ipv4_ifaces_and_tun_state();
    for e in v4_entries {
        let is_physical_iface = e.name.starts_with("en")
            || e.name.starts_with("eth")
            || e.name.starts_with("wlan")
            || e.name.starts_with("wl");
        let is_sdwan_iface = e.name.starts_with("tailscale")
            || e.name.starts_with("wg")
            || e.name.starts_with("zt")
            || e.name.starts_with("utun");
        if is_usable_lan_ipv4(e.ip) && (!e.is_p2p || (is_sdwan_iface && is_cgnat_or_sdwan_ipv4(e.ip))) {
            let prio = if e.is_p2p {
                2
            } else {
                match (e.ip.is_private(), is_physical_iface, e.name.starts_with("bridge")) {
                    (true, true, false) => 0,
                    (true, false, false) => 1,
                    (true, _, true) => 3,
                    (false, true, false) => 2,
                    (false, _, _) => 4,
                }
            };
            candidates.push((prio, std::net::IpAddr::V4(e.ip)));
        }
    }

    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    unsafe {
        if libc::getifaddrs(&mut ifap) == 0 && !ifap.is_null() {
            let mut cur = ifap;
            while !cur.is_null() {
                let ifa = &*cur;
                let flags = ifa.ifa_flags as i32;
                let is_up = (flags & libc::IFF_UP) != 0;
                let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
                let is_p2p = (flags & libc::IFF_POINTOPOINT) != 0;
                if is_up
                    && !is_loopback
                    && !ifa.ifa_addr.is_null()
                    && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET6
                {
                    let name = if ifa.ifa_name.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned()
                    };
                    let is_physical_iface = name.starts_with("en")
                        || name.starts_with("eth")
                        || name.starts_with("wlan")
                        || name.starts_with("wl");
                    let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    let v6 = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                    let is_overlay_v6 = v6.segments()[0] == 0xfd7a && v6.segments()[1] == 0x115c;
                    if sin6.sin6_scope_id == 0
                        && is_usable_direct_ipv6(v6)
                        && (!is_p2p || is_overlay_v6)
                    {
                        let prio = if is_physical_iface { 2 } else { 3 };
                        candidates.push((prio, std::net::IpAddr::V6(v6)));
                    }
                }
                cur = ifa.ifa_next;
            }
            libc::freeifaddrs(ifap);
        }
    }
    candidates.sort_by_key(|(prio, _)| *prio);
    let mut out = Vec::new();
    for (_, ip) in candidates {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    probe_fallback_udp_routes(&mut out, &[]);
    out
}

#[cfg(not(unix))]
fn resolve_hostname_fallback_ips(excluded_v4s: &[std::net::Ipv4Addr]) -> Vec<std::net::IpAddr> {
    use std::net::ToSocketAddrs;
    let mut win_candidates: Vec<(u8, u32, std::net::IpAddr)> = Vec::new();
    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        let clean = host.trim();
        if !clean.is_empty()
            && let Ok(resolved) = (clean, 0u16).to_socket_addrs()
        {
            for sa in resolved {
                match sa.ip() {
                    std::net::IpAddr::V4(v4)
                        if is_usable_lan_ipv4(v4) && !excluded_v4s.contains(&v4) =>
                    {
                        let o = v4.octets();
                        let is_virtual_bridge =
                            o[0] == 172 && (16..=31).contains(&o[1]) && o[3] == 1;
                        let prio = match (o[0], is_virtual_bridge) {
                            (192, false) => 1,
                            (10, false) => 2,
                            (172, false) => 3,
                            (100, false) if is_cgnat_or_sdwan_ipv4(v4) => 2,
                            (_, true) => 4,
                            _ => 3,
                        };
                        win_candidates.push((prio, 500, std::net::IpAddr::V4(v4)));
                    }
                    std::net::IpAddr::V6(v6) if is_usable_direct_ipv6(v6) => {
                        win_candidates.push((2, 500, std::net::IpAddr::V6(v6)));
                    }
                    _ => {}
                }
            }
        }
    }
    win_candidates.sort_by_key(|(p, m, _)| (*p, *m));
    let mut list = Vec::new();
    for (_, _, ip) in win_candidates {
        if !list.contains(&ip) {
            list.push(ip);
        }
    }
    list
}

#[cfg(target_os = "windows")]
fn collect_windows_lan_raw_ips() -> Vec<std::net::IpAddr> {
    let mut win_candidates: Vec<(u8, u32, std::net::IpAddr)> = Vec::new();
    let mut tun_proxy_v4s: Vec<std::net::Ipv4Addr> = Vec::new();
    let (v4_adapters, v6_adapters, any_tun_proxy) = collect_windows_adapters();
    for ad in v4_adapters {
        if ad.is_tun_proxy {
            tun_proxy_v4s.push(ad.ip);
            continue;
        }
        if is_usable_lan_ipv4(ad.ip) {
            let prio = match (!ad.is_virtual, ad.has_gateway) {
                (true, true) => 0u8,
                (true, false) => 1u8,
                (false, _) => 2u8,
            };
            win_candidates.push((prio, ad.ipv4_metric, std::net::IpAddr::V4(ad.ip)));
        }
    }
    for v6_ad in v6_adapters {
        let prio = if v6_ad.is_physical { 2u8 } else { 3u8 };
        win_candidates.push((prio, v6_ad.ipv6_metric, std::net::IpAddr::V6(v6_ad.ip)));
    }
    win_candidates.sort_by_key(|(p, m, _)| (*p, *m));
    let mut raw_ips = Vec::with_capacity(win_candidates.len());
    for (_, _, ip) in win_candidates {
        if !raw_ips.contains(&ip) {
            raw_ips.push(ip);
        }
    }

    if !raw_ips.is_empty() {
        // Fast path: adapters enumerated cleanly — skip blocking COMPUTERNAME DNS/LLMNR/NetBIOS
        // resolution and run at most 1 IPv4 route probe (+ 1 IPv6 probe only when IPv6 exists)
        // to promote the active primary egress IP.
        if let Some(v4) = probe_udp_route_v4(SocketAddr::from(([1, 1, 1, 1], 80)))
            && !tun_proxy_v4s.contains(&v4)
        {
            let target_ip = std::net::IpAddr::V4(v4);
            if let Some(pos) = raw_ips.iter().position(|&ip| ip == target_ip) {
                if pos > 0 {
                    let ip = raw_ips.remove(pos);
                    raw_ips.insert(0, ip);
                }
            } else if !any_tun_proxy {
                raw_ips.insert(0, target_ip);
            }
        }
        if raw_ips.iter().any(std::net::IpAddr::is_ipv6)
            && let Some(v6) = probe_udp_route_v6(SocketAddr::from((
                [0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111],
                80,
            )))
        {
            let target_ip = std::net::IpAddr::V6(v6);
            let first_v6_idx = raw_ips
                .iter()
                .position(std::net::IpAddr::is_ipv6)
                .unwrap_or(0);
            if let Some(pos) = raw_ips.iter().position(|&ip| ip == target_ip) {
                if pos > first_v6_idx {
                    let ip = raw_ips.remove(pos);
                    raw_ips.insert(first_v6_idx, ip);
                }
            } else if !any_tun_proxy {
                raw_ips.insert(first_v6_idx, target_ip);
            }
        }
        raw_ips
    } else {
        let mut fallback = resolve_hostname_fallback_ips(&tun_proxy_v4s);
        probe_fallback_udp_routes(&mut fallback, &tun_proxy_v4s);
        fallback
    }
}

#[cfg(all(not(unix), not(target_os = "windows")))]
fn collect_non_unix_fallback_lan_raw_ips() -> Vec<std::net::IpAddr> {
    let mut raw_ips = resolve_hostname_fallback_ips(&[]);
    probe_fallback_udp_routes(&mut raw_ips, &[]);
    raw_ips
}

fn cap_ipv6_ips_per_64_prefix(
    ips: Vec<std::net::IpAddr>,
    max_per_prefix: usize,
) -> Vec<std::net::IpAddr> {
    let limit = max_per_prefix.max(1);
    let mut counts: HashMap<[u16; 4], usize> = HashMap::new();
    let mut out = Vec::with_capacity(ips.len());
    for ip in ips {
        if let std::net::IpAddr::V6(v6) = ip {
            let segs = v6.segments();
            let prefix = [segs[0], segs[1], segs[2], segs[3]];
            let entry = counts.entry(prefix).or_insert(0);
            if *entry >= limit {
                continue;
            }
            *entry += 1;
        }
        out.push(ip);
    }
    out
}

fn detect_local_lan_raw_ips() -> Vec<std::net::IpAddr> {
    let lock = LOCAL_LAN_RAW_IPS_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some((cached_at, ref ips)) = *guard
        && !ips.is_empty()
        && cached_at.elapsed() < LOCAL_LAN_RAW_IPS_CACHE_TTL
    {
        return ips.clone();
    }

    #[cfg(unix)]
    let raw = collect_unix_lan_raw_ips();
    #[cfg(target_os = "windows")]
    let raw = collect_windows_lan_raw_ips();
    #[cfg(all(not(unix), not(target_os = "windows")))]
    let raw = collect_non_unix_fallback_lan_raw_ips();

    let capped = cap_ipv6_ips_per_64_prefix(raw, 2);
    if !capped.is_empty()
        && let Ok(mut guard) = lock.lock()
    {
        *guard = Some((Instant::now(), capped.clone()));
    }
    capped
}

/// Detects the machine's active non-loopback, non-FakeIP LAN IPv4 (`"{ip}:{krp_port}"`) and
/// routable Global/ULA IPv6 (`"[{ipv6}]:{krp_port}"`) addresses, prioritizing physical Wi-Fi/Ethernet
/// interfaces followed by native ISP IPv6 and virtual overlay P2P addresses.
pub fn detect_local_lan_ips(krp_port: u16) -> Vec<String> {
    detect_local_lan_raw_ips()
        .into_iter()
        .map(|ip| SocketAddr::new(ip, krp_port).to_string())
        .collect()
}

/// Caps IPv6 endpoint strings (`"[v6]:port"` or `"udp://[v6]:port"`) to at most `max_per_prefix`
/// addresses per `/64` prefix while leaving all IPv4 candidates untouched. Prevents macOS/Windows
/// SLAAC temporary privacy extensions (8+ rotating IPv6 addresses on the same `/64` LAN) from
/// exploding candidate lists and exhausting `KrpServer` pre-auth concurrency slots.
pub fn cap_ipv6_addrs_per_64_prefix(addrs: Vec<String>, max_per_prefix: usize) -> Vec<String> {
    let limit = max_per_prefix.max(1);
    let mut counts: HashMap<[u16; 4], usize> = HashMap::new();
    let mut out = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let stripped = addr.trim().strip_prefix("udp://").unwrap_or(addr.trim());
        if let Ok(sa) = stripped.parse::<SocketAddr>()
            && let std::net::IpAddr::V6(v6) = sa.ip()
        {
            let segs = v6.segments();
            let prefix = [segs[0], segs[1], segs[2], segs[3]];
            let entry = counts.entry(prefix).or_insert(0);
            if *entry >= limit {
                continue;
            }
            *entry += 1;
        }
        out.push(addr);
    }
    out
}

fn cached_local_global_ipv6_prefixes_64() -> Vec<[u16; 4]> {
    let lock = LOCAL_GLOBAL_IPV6_PREFIXES_CACHE.get_or_init(|| std::sync::RwLock::new(None));
    if let Ok(g) = lock.read()
        && let Some((cached_at, ref prefixes)) = *g
        && cached_at.elapsed() < Duration::from_secs(3)
    {
        return prefixes.clone();
    }
    let mut prefixes: Vec<[u16; 4]> = Vec::new();
    for ip in detect_local_lan_raw_ips() {
        if let std::net::IpAddr::V6(v6) = ip
            && is_usable_direct_ipv6(v6)
        {
            let s = v6.segments();
            let p = [s[0], s[1], s[2], s[3]];
            if !prefixes.contains(&p) {
                prefixes.push(p);
            }
        }
    }
    if let Ok(mut w) = lock.write() {
        *w = Some((Instant::now(), prefixes.clone()));
    }
    prefixes
}

/// Returns `true` when `endpoint` is a direct local LAN connection (RFC1918 private IPv4, loopback,
/// link-local, `.local` mDNS, LAN ULA `fd00::/8`, or same-`/64` on-link Global IPv6, including
/// `"udp://192.168.x.x:port"` and direct `"ws://192.168.x.x:port"`). Relay tunnels (`via_relay == true`
/// or `/v1/relay` WebSocket URLs) and `100.64.0.0/10` / `fd7a:115c::/32` SD-WAN overlays return `false`.
pub fn is_endpoint_on_local_lan(endpoint: &str, via_relay: bool) -> bool {
    if via_relay {
        return false;
    }
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("/v1/relay") || lower.contains("/v1/self-relay") {
        return false;
    }
    let without_scheme = lower
        .strip_prefix("udp://")
        .or_else(|| lower.strip_prefix("tcp://"))
        .or_else(|| lower.strip_prefix("ws://"))
        .or_else(|| lower.strip_prefix("wss://"))
        .or_else(|| lower.strip_prefix("http://"))
        .or_else(|| lower.strip_prefix("https://"))
        .unwrap_or(lower.as_str());
    let authority = without_scheme
        .split(['/', '?'])
        .next()
        .unwrap_or("")
        .trim();
    if authority.is_empty() {
        return false;
    }

    let ip_opt = if let Ok(sa) = authority.parse::<SocketAddr>() {
        Some(sa.ip())
    } else if authority.starts_with('[')
        && let Some(end) = authority.find(']')
    {
        let bracket_inner = authority[1..end].split('%').next().unwrap_or("");
        bracket_inner.parse::<std::net::IpAddr>().ok()
    } else if let Ok(ip) = authority.split('%').next().unwrap_or("").parse::<std::net::IpAddr>() {
        Some(ip)
    } else {
        let host_only = match authority.rsplit_once(':') {
            Some((h, _)) if !h.contains(':') => h,
            _ => authority,
        };
        if host_only == "localhost" || host_only.ends_with(".local") {
            return true;
        }
        host_only.parse::<std::net::IpAddr>().ok()
    };

    match ip_opt {
        Some(std::net::IpAddr::V4(v4)) => {
            if is_cgnat_or_sdwan_ipv4(v4) {
                false
            } else {
                v4.is_loopback() || v4.is_link_local() || v4.is_private()
            }
        }
        Some(std::net::IpAddr::V6(v6)) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return !is_cgnat_or_sdwan_ipv4(mapped_v4)
                    && (mapped_v4.is_loopback()
                        || mapped_v4.is_link_local()
                        || mapped_v4.is_private());
            }
            if v6.is_loopback() {
                return true;
            }
            let segs = v6.segments();
            if (segs[0] & 0xffc0) == 0xfe80 {
                return true;
            }
            if segs[0] == 0xfd7a && segs[1] == 0x115c {
                return false;
            }
            if (segs[0] & 0xff00) == 0xfd00 && is_usable_direct_ipv6(v6) {
                return true;
            }
            if is_usable_direct_ipv6(v6) {
                let prefix = [segs[0], segs[1], segs[2], segs[3]];
                return cached_local_global_ipv6_prefixes_64().contains(&prefix);
            }
            false
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn filters_fake_ip_and_link_local_addresses() {
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(198, 19, 12, 34)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(169, 254, 10, 5)));
        assert!(!is_usable_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(192, 168, 1, 7)));
        assert!(is_usable_lan_ipv4(Ipv4Addr::new(10, 0, 0, 12)));
    }

    #[test]
    fn validates_direct_global_and_overlay_ipv6_while_rejecting_link_local_and_fakeip() {
        assert!(is_usable_direct_ipv6("240e:390:1234:5678::10".parse::<Ipv6Addr>().unwrap()));
        assert!(is_usable_direct_ipv6("2606:4700:4700::1111".parse::<Ipv6Addr>().unwrap()));
        assert!(is_usable_direct_ipv6("fd7a:115c:a1e0::1234".parse::<Ipv6Addr>().unwrap()));
        assert!(is_global_unicast_ipv6("2408:8220:4a11:2233::99".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_global_unicast_ipv6("fd7a:115c:a1e0::1234".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_global_unicast_ipv6("2001:db8::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_global_unicast_ipv6("fe80::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_usable_direct_ipv6("::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_usable_direct_ipv6("fe80::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_usable_direct_ipv6("2001:db8::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_usable_direct_ipv6("fc00::1".parse::<Ipv6Addr>().unwrap()));
        assert!(!is_usable_direct_ipv6("fdfe:dcba:9876::1".parse::<Ipv6Addr>().unwrap()));
        if let Ok(s6) = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        ) {
            let sref = socket2::SockRef::from(&s6);
            bind_ipv6_socket_to_interface(&sref, None);
        }
    }

    #[test]
    fn windows_prefix_mask_and_adapter_classifier_handle_tuns_and_boosters() {
        assert_eq!(prefix_len_to_ipv4_mask(24), Ipv4Addr::new(255, 255, 255, 0));
        assert_eq!(prefix_len_to_ipv4_mask(16), Ipv4Addr::new(255, 255, 0, 0));
        assert_eq!(prefix_len_to_ipv4_mask(32), Ipv4Addr::new(255, 255, 255, 255));
        assert_eq!(prefix_len_to_ipv4_mask(0), Ipv4Addr::new(0, 0, 0, 0));

        assert_eq!(
            classify_windows_adapter_names(true, "intel(r) wi-fi 6e ax211", "wi-fi"),
            (false, false)
        );
        assert_eq!(
            classify_windows_adapter_names(false, "wintun userspace tunnel", "clash"),
            (true, true)
        );
        assert_eq!(
            classify_windows_adapter_names(true, "netease uubooster virtual adapter", "uu"),
            (true, true)
        );
        assert_eq!(
            classify_windows_adapter_names(true, "hyper-v virtual ethernet adapter", "vethernet (wsl)"),
            (true, false)
        );
    }

    #[test]
    fn subnet_broadcasts_and_ipv6_prefix_cap_prevent_temporary_v6_floods() {
        let bcasts_22 = subnet_broadcasts_v4(
            Ipv4Addr::new(192, 168, 1, 6),
            Ipv4Addr::new(255, 255, 252, 0),
        );
        assert_eq!(
            bcasts_22,
            vec![
                Ipv4Addr::new(192, 168, 3, 255),
                Ipv4Addr::new(192, 168, 1, 255),
            ]
        );

        let iface = PhysicalLanIfaceV4 {
            ip: Ipv4Addr::new(192, 168, 1, 2),
            mask: Ipv4Addr::new(255, 255, 255, 0),
            if_idx: Some(4),
        };
        assert!(is_valid_arp_neighbor_for_ifaces(
            Ipv4Addr::new(192, 168, 1, 6),
            &[iface]
        ));
        assert!(!is_valid_arp_neighbor_for_ifaces(
            Ipv4Addr::new(192, 168, 1, 2),
            &[iface]
        ));
        assert!(!is_valid_arp_neighbor_for_ifaces(
            Ipv4Addr::new(192, 168, 1, 255),
            &[iface]
        ));
        assert!(!is_valid_arp_neighbor_for_ifaces(
            Ipv4Addr::new(192, 168, 2, 6),
            &[iface]
        ));

        let raw = vec![
            "192.168.1.2:17582".to_owned(),
            "[2409:8a34:1f93:b90::1]:17582".to_owned(),
            "[2409:8a34:1f93:b90::2]:17582".to_owned(),
            "[2409:8a34:1f93:b90::3]:17582".to_owned(),
            "[2409:8a34:1f93:b90::4]:17582".to_owned(),
            "[fd7a:115c:a1e0::99]:17582".to_owned(),
        ];
        let capped = cap_ipv6_addrs_per_64_prefix(raw, 2);
        assert_eq!(
            capped,
            vec![
                "192.168.1.2:17582",
                "[2409:8a34:1f93:b90::1]:17582",
                "[2409:8a34:1f93:b90::2]:17582",
                "[fd7a:115c:a1e0::99]:17582",
            ]
        );

        assert!(is_endpoint_on_local_lan("192.168.1.6:17582", false));
        assert!(is_endpoint_on_local_lan("udp://192.168.1.6:17582", false));
        assert!(is_endpoint_on_local_lan("tcp://172.16.8.9:17582", false));
        assert!(is_endpoint_on_local_lan("ws://10.0.1.8:17582", false));
        assert!(is_endpoint_on_local_lan("[fe80::1%en0]:17582", false));
        assert!(is_endpoint_on_local_lan("[::ffff:192.168.3.4]:17582", false));
        assert!(is_endpoint_on_local_lan("mac-mini.local:17582", false));
        assert!(!is_endpoint_on_local_lan("192.168.1.6:17582", true));
        assert!(!is_endpoint_on_local_lan(
            "ws://192.168.1.50:17690/v1/self-relay?room=abc",
            false
        ));
        assert!(!is_endpoint_on_local_lan("100.81.12.3:17582", false));
        assert!(!is_endpoint_on_local_lan("[::ffff:100.81.12.3]:17582", false));
        assert!(!is_endpoint_on_local_lan("[fd7a:115c:a1e0::99]:17582", false));
        assert!(!is_endpoint_on_local_lan("udp://112.48.75.107:46204", false));
    }

    #[test]
    fn local_lan_ip_cache_remaps_ports_and_supports_invalidation() {
        invalidate_local_lan_ip_cache();
        let lock = LOCAL_LAN_RAW_IPS_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        *lock.lock().unwrap() = Some((
            Instant::now(),
            vec![
                std::net::IpAddr::V4(Ipv4Addr::new(192, 168, 31, 88)),
                std::net::IpAddr::V6("2409:8a34:1f93:b90::7".parse::<Ipv6Addr>().unwrap()),
            ],
        ));
        assert_eq!(
            detect_local_lan_ips(0),
            vec!["192.168.31.88:0", "[2409:8a34:1f93:b90::7]:0"]
        );
        assert_eq!(
            detect_local_lan_ips(17582),
            vec!["192.168.31.88:17582", "[2409:8a34:1f93:b90::7]:17582"]
        );
        invalidate_local_lan_ip_cache();
        assert!(lock.lock().unwrap().is_none());
    }
}
