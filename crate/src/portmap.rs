//! Zero-configuration automatic router port mapping (`NAT-PMP` RFC 6886, `PCP` RFC 6887, and
//! `UPnP-IGD` `WANIPConnection` / `WANPPPConnection`) for `KuKu Remote` Direct P2P.
//!
//! Maps the host's `krp_port` (both TCP & UDP) on consumer/SOHO routers in `<120ms` with zero user
//! setup, turning NAT-ed Wi-Fi/Ethernet hosts into 1-RTT direct-connectable peers even when the
//! remote controller is on Symmetric 5G cellular.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

const NAT_PMP_PORT: u16 = 5351;
const LEASE_LIFETIME_SECS: u32 = 3600;
const SSDP_MULTICAST_V4: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
    Ipv4Addr::new(239, 255, 255, 250),
    1900,
));

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PortMapSnapshot {
    pub external_ip: Option<Ipv4Addr>,
    pub external_tcp_port: Option<u16>,
    pub external_udp_port: Option<u16>,
    pub protocol: &'static str,
    pub updated_at: Option<Instant>,
}

impl PortMapSnapshot {
    pub fn advertised_wan_addrs(&self) -> Vec<String> {
        let Some(ip) = self.external_ip else {
            return Vec::new();
        };
        if !is_routable_wan_ipv4(ip) {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(2);
        if let Some(tp) = self.external_tcp_port.filter(|&p| p > 0) {
            out.push(SocketAddr::new(IpAddr::V4(ip), tp).to_string());
        }
        if let Some(up) = self.external_udp_port.filter(|&p| p > 0) {
            let u_str = format!("udp://{ip}:{up}");
            if !out.contains(&u_str) {
                out.push(u_str);
            }
        }
        out
    }
}

static PORTMAP_STATE: OnceLock<RwLock<PortMapSnapshot>> = OnceLock::new();

/// Returns currently active router-mapped WAN endpoints (`["ip:tcp_port", "udp://ip:udp_port"]`).
pub fn active_portmap_wan_addrs() -> Vec<String> {
    if !crate::net_profile::active_network_profile().enable_upnp_portmap {
        return Vec::new();
    }
    PORTMAP_STATE
        .get()
        .and_then(|lk| lk.read().ok())
        .filter(|snap| {
            snap.updated_at
                .is_some_and(|ts| ts.elapsed() < Duration::from_secs(45 * 60))
        })
        .map(|snap| snap.advertised_wan_addrs())
        .unwrap_or_default()
}

/// Non-blocking 0ms read of the active router-confirmed external public WAN IPv4 (if fresh).
pub fn active_portmap_external_ipv4() -> Option<Ipv4Addr> {
    if !crate::net_profile::active_network_profile().enable_upnp_portmap {
        return None;
    }
    PORTMAP_STATE
        .get()
        .and_then(|lk| lk.read().ok())
        .filter(|snap| {
            snap.updated_at
                .is_some_and(|ts| ts.elapsed() < Duration::from_secs(45 * 60))
        })
        .and_then(|snap| snap.external_ip)
        .filter(|&ip| is_routable_wan_ipv4(ip))
}

/// Clears cached router port-mapping state after an OS network switch so stale home-router WAN IPs
/// are never advertised or matched on a new network.
pub fn invalidate_portmap_cache() {
    if let Some(lk) = PORTMAP_STATE.get()
        && let Ok(mut g) = lk.write()
    {
        *g = PortMapSnapshot::default();
    }
}

/// Returns true only for publicly routable unicast IPv4 addresses (rejecting RFC1918, loopback,
/// link-local, CGNAT `100.64.0.0/10`, and Fake-IP `198.18.0.0/15` double-NAT WAN addresses).
pub fn is_routable_wan_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if ip.is_private()
        || ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
    {
        return false;
    }
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return false;
    }
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return false;
    }
    if o[0] >= 240 {
        return false;
    }
    true
}

fn is_strict_private_gateway_v4(ip: Ipv4Addr) -> bool {
    ip.is_private() && !crate::discovery::is_cgnat_or_sdwan_ipv4(ip)
}

/// Encodes a 12-byte RFC 6886 NAT-PMP port mapping request (`op = 1` UDP, `op = 2` TCP).
pub fn encode_nat_pmp_map_request(
    is_tcp: bool,
    internal_port: u16,
    suggested_ext_port: u16,
    lifetime_secs: u32,
) -> [u8; 12] {
    let mut pkt = [0u8; 12];
    pkt[0] = 0; // version 0
    pkt[1] = if is_tcp { 2 } else { 1 };
    pkt[4..6].copy_from_slice(&internal_port.to_be_bytes());
    pkt[6..8].copy_from_slice(&suggested_ext_port.to_be_bytes());
    pkt[8..12].copy_from_slice(&lifetime_secs.to_be_bytes());
    pkt
}

/// Parses a 12-byte RFC 6886 NAT-PMP external IPv4 response (`op = 128`).
pub fn parse_nat_pmp_external_ip_response(pkt: &[u8]) -> Option<Ipv4Addr> {
    if pkt.len() < 12 || pkt[0] != 0 || pkt[1] != 128 {
        return None;
    }
    let result_code = u16::from_be_bytes([pkt[2], pkt[3]]);
    if result_code != 0 {
        return None;
    }
    let ip = Ipv4Addr::new(pkt[8], pkt[9], pkt[10], pkt[11]);
    is_routable_wan_ipv4(ip).then_some(ip)
}

/// Parses a 16-byte RFC 6886 NAT-PMP mapping response (`op = 129` UDP, `op = 130` TCP).
pub fn parse_nat_pmp_map_response(
    pkt: &[u8],
    is_tcp: bool,
    expected_internal_port: u16,
) -> Option<u16> {
    let expected_op = if is_tcp { 130u8 } else { 129u8 };
    if pkt.len() < 16 || pkt[0] != 0 || pkt[1] != expected_op {
        return None;
    }
    let result_code = u16::from_be_bytes([pkt[2], pkt[3]]);
    let internal_port = u16::from_be_bytes([pkt[8], pkt[9]]);
    let ext_port = u16::from_be_bytes([pkt[10], pkt[11]]);
    let lifetime = u32::from_be_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
    if result_code != 0 || internal_port != expected_internal_port || ext_port == 0 || lifetime == 0 {
        return None;
    }
    Some(ext_port)
}

/// Encodes a 60-byte RFC 6887 PCP v2 `MAP` request (`opcode = 1`).
pub fn encode_pcp_map_request(
    local_ip: Ipv4Addr,
    nonce: &[u8; 12],
    is_tcp: bool,
    internal_port: u16,
    suggested_ext_port: u16,
    lifetime_secs: u32,
) -> [u8; 60] {
    let mut pkt = [0u8; 60];
    pkt[0] = 2; // PCP version 2
    pkt[1] = 1; // MAP opcode (R=0)
    pkt[4..8].copy_from_slice(&lifetime_secs.to_be_bytes());
    // Client IPv4-mapped IPv6 (`::ffff:a.b.c.d`) at bytes 8..24
    pkt[18] = 0xff;
    pkt[19] = 0xff;
    pkt[20..24].copy_from_slice(&local_ip.octets());
    // MAP Opcode-specific payload at bytes 24..60
    pkt[24..36].copy_from_slice(nonce);
    pkt[36] = if is_tcp { 6 } else { 17 }; // IANA TCP=6, UDP=17
    pkt[40..42].copy_from_slice(&internal_port.to_be_bytes());
    pkt[42..44].copy_from_slice(&suggested_ext_port.to_be_bytes());
    // Suggested External IP (`::ffff:0.0.0.0`)
    pkt[54] = 0xff;
    pkt[55] = 0xff;
    pkt
}

/// Parses a 60-byte RFC 6887 PCP v2 `MAP` response (`opcode = 0x81`, `result = 0`).
pub fn parse_pcp_map_response(
    pkt: &[u8],
    expected_nonce: &[u8; 12],
    is_tcp: bool,
    expected_internal_port: u16,
) -> Option<(Ipv4Addr, u16)> {
    if pkt.len() < 60 || pkt[0] != 2 || pkt[1] != 0x81 || pkt[3] != 0 {
        return None;
    }
    let expected_proto = if is_tcp { 6u8 } else { 17u8 };
    if &pkt[24..36] != expected_nonce || pkt[36] != expected_proto {
        return None;
    }
    let internal_port = u16::from_be_bytes([pkt[40], pkt[41]]);
    let assigned_port = u16::from_be_bytes([pkt[42], pkt[43]]);
    if internal_port != expected_internal_port || assigned_port == 0 {
        return None;
    }
    // Assigned External IPv4-mapped IPv6 (`::ffff:a.b.c.d`) at bytes 44..60
    if pkt[44..54] != [0u8; 10] || pkt[54] != 0xff || pkt[55] != 0xff {
        return None;
    }
    let ext_ip = Ipv4Addr::new(pkt[56], pkt[57], pkt[58], pkt[59]);
    is_routable_wan_ipv4(ext_ip).then_some((ext_ip, assigned_port))
}

fn discover_candidate_gateways_and_local_v4() -> (Option<Ipv4Addr>, Vec<Ipv4Addr>) {
    let mut gateways: Vec<Ipv4Addr> = Vec::new();
    let mut primary_local: Option<Ipv4Addr> = None;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(routes) = std::fs::read_to_string("/proc/net/route") {
        for line in routes.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 3
                && cols[1] == "00000000"
                && let Ok(gw_le) = u32::from_str_radix(cols[2], 16)
            {
                let b = gw_le.to_le_bytes();
                let gw = Ipv4Addr::new(b[0], b[1], b[2], b[3]);
                if is_strict_private_gateway_v4(gw) && !gateways.contains(&gw) {
                    gateways.push(gw);
                }
            }
        }
    }

    for addr_s in crate::discovery::detect_local_lan_ips(0) {
        let Ok(sa) = addr_s.parse::<SocketAddr>() else {
            continue;
        };
        let IpAddr::V4(v4) = sa.ip() else {
            continue;
        };
        if !is_strict_private_gateway_v4(v4) {
            continue;
        }
        if primary_local.is_none() {
            primary_local = Some(v4);
        }
        let o = v4.octets();
        for host_byte in [1u8, 254u8] {
            let cand = Ipv4Addr::new(o[0], o[1], o[2], host_byte);
            if cand != v4 && !gateways.contains(&cand) {
                gateways.push(cand);
            }
        }
    }

    (primary_local, gateways)
}

fn try_nat_pmp_or_pcp(local_v4: Ipv4Addr, gateway: Ipv4Addr, krp_port: u16) -> Option<PortMapSnapshot> {
    let sock = UdpSocket::bind((local_v4, 0)).ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(90)));
    let _ = sock.set_write_timeout(Some(Duration::from_millis(90)));
    let gw_addr = SocketAddr::new(IpAddr::V4(gateway), NAT_PMP_PORT);

    // 1. Try NAT-PMP (RFC 6886)
    let _ = sock.send_to(&[0u8, 0u8], gw_addr);
    let mut buf = [0u8; 128];
    if let Ok((n, src)) = sock.recv_from(&mut buf)
        && src.ip() == IpAddr::V4(gateway)
            && let Some(ext_ip) = parse_nat_pmp_external_ip_response(&buf[..n]) {
                let udp_req = encode_nat_pmp_map_request(false, krp_port, krp_port, LEASE_LIFETIME_SECS);
                let _ = sock.send_to(&udp_req, gw_addr);
                let ext_udp = sock
                    .recv_from(&mut buf)
                    .ok()
                    .and_then(|(rn, _)| parse_nat_pmp_map_response(&buf[..rn], false, krp_port));

                let tcp_req = encode_nat_pmp_map_request(true, krp_port, krp_port, LEASE_LIFETIME_SECS);
                let _ = sock.send_to(&tcp_req, gw_addr);
                let ext_tcp = sock
                    .recv_from(&mut buf)
                    .ok()
                    .and_then(|(rn, _)| parse_nat_pmp_map_response(&buf[..rn], true, krp_port));

                if ext_tcp.is_some() || ext_udp.is_some() {
                    return Some(PortMapSnapshot {
                        external_ip: Some(ext_ip),
                        external_tcp_port: ext_tcp,
                        external_udp_port: ext_udp,
                        protocol: "nat-pmp",
                        updated_at: Some(Instant::now()),
                    });
                }
            }

    // 2. Try PCP v2 (RFC 6887)
    let nonce_udp: [u8; 12] = rand::random();
    let pcp_udp = encode_pcp_map_request(local_v4, &nonce_udp, false, krp_port, krp_port, LEASE_LIFETIME_SECS);
    let _ = sock.send_to(&pcp_udp, gw_addr);
    let mut pcp_ip: Option<Ipv4Addr> = None;
    let mut pcp_ext_udp: Option<u16> = None;
    if let Ok((n, src)) = sock.recv_from(&mut buf)
        && src.ip() == IpAddr::V4(gateway)
            && let Some((ip, port)) = parse_pcp_map_response(&buf[..n], &nonce_udp, false, krp_port) {
                pcp_ip = Some(ip);
                pcp_ext_udp = Some(port);
            }
    let nonce_tcp: [u8; 12] = rand::random();
    let pcp_tcp = encode_pcp_map_request(local_v4, &nonce_tcp, true, krp_port, krp_port, LEASE_LIFETIME_SECS);
    let _ = sock.send_to(&pcp_tcp, gw_addr);
    let mut pcp_ext_tcp: Option<u16> = None;
    if let Ok((n, src)) = sock.recv_from(&mut buf)
        && src.ip() == IpAddr::V4(gateway)
            && let Some((ip, port)) = parse_pcp_map_response(&buf[..n], &nonce_tcp, true, krp_port) {
                pcp_ip = pcp_ip.or(Some(ip));
                pcp_ext_tcp = Some(port);
            }
    if let Some(ext_ip) = pcp_ip.filter(|_| pcp_ext_tcp.is_some() || pcp_ext_udp.is_some()) {
        return Some(PortMapSnapshot {
            external_ip: Some(ext_ip),
            external_tcp_port: pcp_ext_tcp,
            external_udp_port: pcp_ext_udp,
            protocol: "pcp",
            updated_at: Some(Instant::now()),
        });
    }
    None
}

fn parse_http_url_private_v4(raw_url: &str) -> Option<(SocketAddr, String, String)> {
    let rest = raw_url.trim().strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host_str, port) = match authority.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 80u16),
    };
    let ip: Ipv4Addr = host_str.parse().ok()?;
    if !is_strict_private_gateway_v4(ip) || port == 0 {
        return None;
    }
    Some((
        SocketAddr::new(IpAddr::V4(ip), port),
        authority.to_owned(),
        path.to_owned(),
    ))
}

fn tiny_lan_http_request(
    addr: SocketAddr,
    host_hdr: &str,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> Option<(u16, String)> {
    let IpAddr::V4(v4) = addr.ip() else {
        return None;
    };
    if !is_strict_private_gateway_v4(v4) {
        return None;
    }
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(220)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        req.push_str(k);
        req.push_str(": ");
        req.push_str(v);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp_bytes = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                resp_bytes.extend_from_slice(&chunk[..n]);
                if resp_bytes.len() >= 65_536 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&resp_bytes);
    let (hdr_part, body_part) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))?;
    let status = hdr_part
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    Some((status, body_part.to_owned()))
}

pub(crate) fn extract_xml_tag_value<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if let Some(start) = xml.find(&open) {
        let val_start = start + open.len();
        if let Some(end_rel) = xml[val_start..].find(&close) {
            return Some(xml[val_start..val_start + end_rel].trim());
        }
    }
    // Also match namespace-prefixed tags like `<u:NewExternalIPAddress>...</u:NewExternalIPAddress>`
    let suffix_open = format!(":{tag}>");
    let pos = xml.find(&suffix_open)?;
    let val_start = pos + suffix_open.len();
    let close_suffix = format!(":{tag}>");
    let end_tag = xml[val_start..].find(&close_suffix)?;
    let slash_pos = xml[val_start..val_start + end_tag].rfind("</")?;
    Some(xml[val_start..val_start + slash_pos].trim())
}

fn extract_upnp_service_control(desc_xml: &str, base_path: &str) -> Option<(&'static str, String)> {
    for svc in [
        "urn:schemas-upnp-org:service:WANIPConnection:2",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
    ] {
        if let Some(idx) = desc_xml.find(svc) {
            let tail = &desc_xml[idx..];
            let scope = match tail.find("</service>") {
                Some(end) => &tail[..end],
                None => tail,
            };
            if let Some(ctrl_raw) = extract_xml_tag_value(scope, "controlURL") {
                if ctrl_raw.starts_with("http://") {
                    if let Some((_, _, p)) = parse_http_url_private_v4(ctrl_raw) {
                        return Some((svc, p));
                    }
                } else if ctrl_raw.starts_with('/') {
                    return Some((svc, ctrl_raw.to_owned()));
                } else {
                    let prefix = match base_path.rfind('/') {
                        Some(slash) => &base_path[..=slash],
                        None => "/",
                    };
                    return Some((svc, format!("{prefix}{ctrl_raw}")));
                }
            }
        }
    }
    None
}

fn try_upnp_igd(local_v4: Ipv4Addr, krp_port: u16) -> Option<PortMapSnapshot> {
    let sock = UdpSocket::bind((local_v4, 0)).ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(160)));
    for st in [
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
    ] {
        let msearch = format!(
            "M-SEARCH * HTTP/1.1\r\n\
             HOST: 239.255.255.250:1900\r\n\
             MAN: \"ssdp:discover\"\r\n\
             MX: 1\r\n\
             ST: {st}\r\n\r\n"
        );
        let _ = sock.send_to(msearch.as_bytes(), SSDP_MULTICAST_V4);
    }

    let mut location_url: Option<String> = None;
    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_millis(180);
    while Instant::now() < deadline {
        let Ok((n, src)) = sock.recv_from(&mut buf) else {
            break;
        };
        let IpAddr::V4(src_v4) = src.ip() else {
            continue;
        };
        if !is_strict_private_gateway_v4(src_v4) {
            continue;
        }
        let resp = String::from_utf8_lossy(&buf[..n]);
        for line in resp.lines() {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("location") {
                    location_url = Some(v.trim().to_owned());
                    break;
                }
        }
        if location_url.is_some() {
            break;
        }
    }

    let loc = location_url?;
    let (igd_addr, host_hdr, desc_path) = parse_http_url_private_v4(&loc)?;
    let (status, desc_xml) = tiny_lan_http_request(igd_addr, &host_hdr, "GET", &desc_path, &[], "")?;
    if status != 200 {
        return None;
    }
    let (svc_type, ctrl_path) = extract_upnp_service_control(&desc_xml, &desc_path)?;

    // 1. Query external WAN IPv4
    let get_ip_soap = format!(
        "<?xml version=\"1.0\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:GetExternalIPAddress xmlns:u=\"{svc_type}\"></u:GetExternalIPAddress></s:Body>\
         </s:Envelope>"
    );
    let get_ip_action = format!("\"{svc_type}#GetExternalIPAddress\"");
    let (ip_status, ip_xml) = tiny_lan_http_request(
        igd_addr,
        &host_hdr,
        "POST",
        &ctrl_path,
        &[
            ("Content-Type", "text/xml; charset=\"utf-8\""),
            ("SOAPAction", &get_ip_action),
        ],
        &get_ip_soap,
    )?;
    if ip_status != 200 {
        return None;
    }
    let ext_ip: Ipv4Addr = extract_xml_tag_value(&ip_xml, "NewExternalIPAddress")?
        .parse()
        .ok()?;
    if !is_routable_wan_ipv4(ext_ip) {
        return None;
    }

    let map_proto = |proto: &str| -> Option<u16> {
        let soap = format!(
            "<?xml version=\"1.0\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
             <s:Body><u:AddPortMapping xmlns:u=\"{svc_type}\">\
             <NewRemoteHost></NewRemoteHost>\
             <NewExternalPort>{krp_port}</NewExternalPort>\
             <NewProtocol>{proto}</NewProtocol>\
             <NewInternalPort>{krp_port}</NewInternalPort>\
             <NewInternalClient>{local_v4}</NewInternalClient>\
             <NewEnabled>1</NewEnabled>\
             <NewPortMappingDescription>KuKu Remote P2P</NewPortMappingDescription>\
             <NewLeaseDuration>{LEASE_LIFETIME_SECS}</NewLeaseDuration>\
             </u:AddPortMapping></s:Body></s:Envelope>"
        );
        let action = format!("\"{svc_type}#AddPortMapping\"");
        let (st_code, _) = tiny_lan_http_request(
            igd_addr,
            &host_hdr,
            "POST",
            &ctrl_path,
            &[
                ("Content-Type", "text/xml; charset=\"utf-8\""),
                ("SOAPAction", &action),
            ],
            &soap,
        )?;
        (200..300).contains(&st_code).then_some(krp_port)
    };

    let mapped_udp = map_proto("UDP");
    let mapped_tcp = map_proto("TCP");
    if mapped_tcp.is_none() && mapped_udp.is_none() {
        return None;
    }
    Some(PortMapSnapshot {
        external_ip: Some(ext_ip),
        external_tcp_port: mapped_tcp,
        external_udp_port: mapped_udp,
        protocol: "upnp-igd",
        updated_at: Some(Instant::now()),
    })
}

/// Runs one bounded synchronous router port-mapping pass (`NAT-PMP` -> `PCP` -> `UPnP-IGD`).
pub fn refresh_router_port_mapping_blocking(krp_port: u16) -> Option<PortMapSnapshot> {
    if krp_port == 0 || !crate::net_profile::active_network_profile().enable_upnp_portmap {
        if let Some(lk) = PORTMAP_STATE.get()
            && let Ok(mut g) = lk.write()
        {
            *g = PortMapSnapshot::default();
        }
        return None;
    }
    let (Some(local_v4), gateways) = discover_candidate_gateways_and_local_v4() else {
        return None;
    };
    let mut winner: Option<PortMapSnapshot> = None;
    for gw in gateways.into_iter().take(2) {
        if let Some(snap) = try_nat_pmp_or_pcp(local_v4, gw, krp_port) {
            winner = Some(snap);
            break;
        }
    }
    if winner.is_none() {
        winner = try_upnp_igd(local_v4, krp_port);
    }
    if let Some(ref snap) = winner {
        let lock = PORTMAP_STATE.get_or_init(|| RwLock::new(PortMapSnapshot::default()));
        if let Ok(mut g) = lock.write() {
            *g = snap.clone();
        }
    }
    winner
}

/// Spawns a background router port-mapping lease maintainer (`NAT-PMP` / `PCP` / `UPnP-IGD`)
/// tied to the host server's `shutdown_rx` lifecycle.
pub fn spawn_router_port_mapper(
    krp_port: u16,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) {
    if krp_port == 0 {
        return;
    }
    crate::spawn_detached("kuku-portmap", async move {
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            let _ = tokio::task::spawn_blocking(move || refresh_router_port_mapping_blocking(krp_port))
                .await;
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(20 * 60)) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nat_pmp_and_pcp_wire_codecs_roundtrip_and_reject_private_wan_ips() {
        // 1. NAT-PMP External IP + Mapping response
        let mut ext_ip_resp = [0u8; 12];
        ext_ip_resp[0] = 0;
        ext_ip_resp[1] = 128;
        ext_ip_resp[8..12].copy_from_slice(&[203, 0, 113, 42]);
        assert_eq!(
            parse_nat_pmp_external_ip_response(&ext_ip_resp),
            Some(Ipv4Addr::new(203, 0, 113, 42))
        );
        // Double-NAT RFC1918 or CGNAT external IP must be rejected as non-routable WAN
        ext_ip_resp[8..12].copy_from_slice(&[100, 64, 12, 5]);
        assert_eq!(parse_nat_pmp_external_ip_response(&ext_ip_resp), None);

        let req = encode_nat_pmp_map_request(true, 17582, 17582, 3600);
        assert_eq!(req[0], 0);
        assert_eq!(req[1], 2);
        let mut map_resp = [0u8; 16];
        map_resp[0] = 0;
        map_resp[1] = 130;
        map_resp[8..10].copy_from_slice(&17582u16.to_be_bytes());
        map_resp[10..12].copy_from_slice(&27582u16.to_be_bytes());
        map_resp[12..16].copy_from_slice(&3600u32.to_be_bytes());
        assert_eq!(parse_nat_pmp_map_response(&map_resp, true, 17582), Some(27582));

        // 2. PCP v2 MAP request & response
        let nonce = [7u8; 12];
        let pcp_req = encode_pcp_map_request(
            Ipv4Addr::new(192, 168, 1, 20),
            &nonce,
            false,
            17582,
            17582,
            3600,
        );
        assert_eq!(pcp_req[0], 2);
        assert_eq!(pcp_req[1], 1);
        assert_eq!(pcp_req[36], 17);

        let mut pcp_resp = [0u8; 60];
        pcp_resp[0] = 2;
        pcp_resp[1] = 0x81;
        pcp_resp[24..36].copy_from_slice(&nonce);
        pcp_resp[36] = 17;
        pcp_resp[40..42].copy_from_slice(&17582u16.to_be_bytes());
        pcp_resp[42..44].copy_from_slice(&31000u16.to_be_bytes());
        pcp_resp[54] = 0xff;
        pcp_resp[55] = 0xff;
        pcp_resp[56..60].copy_from_slice(&[198, 51, 100, 99]);
        assert_eq!(
            parse_pcp_map_response(&pcp_resp, &nonce, false, 17582),
            Some((Ipv4Addr::new(198, 51, 100, 99), 31000))
        );

        // 3. UPnP XML extraction & advertised WAN formatting
        let xml = r#"<s:Body><u:GetExternalIPAddressResponse><NewExternalIPAddress>198.51.100.77</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body>"#;
        assert_eq!(
            extract_xml_tag_value(xml, "NewExternalIPAddress"),
            Some("198.51.100.77")
        );
        let snap = PortMapSnapshot {
            external_ip: Some(Ipv4Addr::new(198, 51, 100, 77)),
            external_tcp_port: Some(17582),
            external_udp_port: Some(17582),
            protocol: "upnp-igd",
            updated_at: Some(Instant::now()),
        };
        assert_eq!(
            snap.advertised_wan_addrs(),
            vec!["198.51.100.77:17582".to_owned(), "udp://198.51.100.77:17582".to_owned()]
        );
    }
}
