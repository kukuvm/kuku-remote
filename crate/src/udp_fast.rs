//! Low-latency `KRP-UDP` ChaCha20-Poly1305 Encrypted Datagram Fast-Path (`docs/08` §5.2).
//!
//! Eliminates TCP head-of-line (HOL) retransmit stalls for real-time video (`OP_VIDEO_FRAME`),
//! sub-millisecond input (`OP_INPUT_*`), and congestion ACKs (`OP_VIDEO_ACK`) whenever direct or
//! NAT-mapped UDP reachability exists between controller and host, seamlessly falling back to
//! KRP WebSocket/TCP when carrier firewalls block UDP.
//!
//! Security invariants:
//! - Every datagram is AEAD-authenticated with per-session 256-bit `ChaCha20-Poly1305` keys
//!   exchanged inside the authenticated `Welcome` handshake (`Aad` binds header + `session_id` +
//!   direction bit + monotonic 64-bit `nonce_seq`).
//! - Unauthenticated or replayed UDP packets are silently dropped in O(1) without allocating or
//!   amplifying traffic (zero reflection/RCE surface).

use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rand::RngCore;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::digest::{SHA256, digest};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

pub const KRP_UDP_MAGIC: [u8; 2] = *b"KU";
pub const UDP_PKT_PROBE: u8 = 0x01;
pub const UDP_PKT_PROBE_ACK: u8 = 0x02;
pub const UDP_PKT_CTRL_INPUT: u8 = 0x03;
pub const UDP_PKT_VIDEO_FRAG: u8 = 0x04;
pub const UDP_PKT_RELAY_BIND: u8 = 0x05;
pub const UDP_PKT_RELAY_BIND_ACK: u8 = 0x06;
pub const UDP_PKT_VIDEO_FEC_PARITY: u8 = 0x07;
pub const UDP_PKT_VIDEO_NACK: u8 = 0x08;
pub const UDP_PKT_VIDEO_RTX: u8 = 0x09;
pub const UDP_PKT_EDGE_ECHO_REQ: u8 = 0x0A;
pub const UDP_PKT_EDGE_ECHO_RESP: u8 = 0x0B;
pub const UDP_PKT_AUDIO_FRAME: u8 = 0x0C;

/// Reason recorded whenever [`FecSuppressionController`] toggles parity redundancy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FecSuppressionReason {
    SafeHeadroom,
    PacketLossDetected,
    SustainedOveruse,
    Reset,
}

/// Adaptive FEC suppressor: keeps parity redundancy at `0%` (`group_size = 0`) when the link has
/// clean headroom so 100% of bitrate goes to sharp video, and activates block parity (`1/6` or `1/4`)
/// immediately upon packet loss or sustained queueing overuse.
#[derive(Debug, Clone)]
pub struct FecSuppressionController {
    group_size: u8,
    clean_acks: u16,
    last_reason: FecSuppressionReason,
}

impl Default for FecSuppressionController {
    fn default() -> Self {
        Self {
            group_size: 0,
            clean_acks: 0,
            last_reason: FecSuppressionReason::SafeHeadroom,
        }
    }
}

impl FecSuppressionController {
    pub fn reset(&mut self) {
        self.group_size = 0;
        self.clean_acks = 0;
        self.last_reason = FecSuppressionReason::Reset;
    }

    /// Active parity block size (`0` = FEC suppressed; `4` = 25% parity; `6` = 16.7% parity).
    pub fn active_group_size(&self) -> u8 {
        self.group_size
    }

    pub fn is_active(&self) -> bool {
        self.group_size >= 2
    }

    pub fn last_reason(&self) -> FecSuppressionReason {
        self.last_reason
    }

    pub fn on_packet_loss(&mut self, severe: bool) {
        self.clean_acks = 0;
        self.group_size = if severe || self.group_size == 6 { 4 } else { 6 };
        self.last_reason = FecSuppressionReason::PacketLossDetected;
    }

    pub fn on_sustained_overuse(&mut self) {
        self.clean_acks = 0;
        if self.group_size == 0 {
            self.group_size = 6;
        }
        self.last_reason = FecSuppressionReason::SustainedOveruse;
    }

    pub fn on_clean_delivery(&mut self) {
        if self.group_size == 0 {
            return;
        }
        self.clean_acks = self.clean_acks.saturating_add(1);
        if self.clean_acks >= 28 {
            self.clean_acks = 0;
            self.group_size = match self.group_size {
                4 => 6,
                _ => {
                    self.last_reason = FecSuppressionReason::SafeHeadroom;
                    0
                }
            };
        }
    }
}

/// Conservative MTU-safe fragment payload size (`1120` bytes plaintext + `34` bytes header/tag = `1154` bytes UDP payload),
/// avoiding IP fragmentation across PPPoE, 4G/5G GTP tunnels, and virtual overlay links.
pub const MAX_UDP_VIDEO_CHUNK: usize = 1120;
const WIRE_HDR_LEN: usize = 20; // [b'K', b'U', kind, dir, session_id(8B LE), pkt_seq(8B LE)]
const TAG_LEN: usize = 16;
const MAX_VIDEO_FRAGS_PER_FRAME: u16 = 1024; // caps reassembly at ~1.14 MiB so large 2K/4K IDRs never fall back to TCP control

const DIR_CLIENT_TO_HOST: u8 = 0;
const DIR_HOST_TO_CLIENT: u8 = 1;

pub fn generate_udp_session_key() -> ([u8; 32], u64, String) {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let sid = session_id_from_key(&key);
    let hex = kuku_proto::hex_encode(&key);
    (key, sid, hex)
}

/// Derives the deterministic 64-bit `KRP-UDP` routing tag for an authenticated `kuku-relay` session.
pub fn derive_relay_udp_session_id(relay_session_id: &str) -> u64 {
    let d = digest(
        &SHA256,
        format!("kuku-relay-udp-sid-v1:{}", relay_session_id.trim()).as_bytes(),
    );
    u64::from_le_bytes(d.as_ref()[0..8].try_into().unwrap())
}

/// Derives a 128-bit role-bound proof from the peer's secret WebSocket ticket/access token so
/// only the genuine authenticated WebSocket endpoints can bind UDP addresses on `kuku-relay`.
pub fn derive_relay_udp_bind_mac(is_host: bool, relay_session_id: &str, ws_token: &str) -> [u8; 16] {
    let role = if is_host { "host" } else { "controller" };
    let d = digest(
        &SHA256,
        format!(
            "kuku-relay-udp-bind-v1:{role}:{}:{}",
            relay_session_id.trim(),
            ws_token.trim()
        )
        .as_bytes(),
    );
    d.as_ref()[0..16].try_into().unwrap()
}

/// Builds a 36-byte `UDP_PKT_RELAY_BIND` datagram (`[b'K', b'U', 0x05, dir, sid(8B), seq(8B), mac(16B)]`).
pub fn build_relay_bind_datagram(
    is_host: bool,
    udp_sid: u64,
    seq: u64,
    bind_mac: &[u8; 16],
) -> [u8; 36] {
    let mut out = [0u8; 36];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_RELAY_BIND;
    out[3] = if is_host {
        DIR_HOST_TO_CLIENT
    } else {
        DIR_CLIENT_TO_HOST
    };
    out[4..12].copy_from_slice(&udp_sid.to_le_bytes());
    out[12..20].copy_from_slice(&seq.to_le_bytes());
    out[20..36].copy_from_slice(bind_mac);
    out
}

/// Builds a 36-byte stateless `UDP_PKT_EDGE_ECHO_REQ` datagram (`[b'K', b'U', 0x0A, 0, nonce(8B), ts_ms(8B), pad(16B)]`)
/// for sub-50ms relay UDP reachability, RTT, and STUN-like NAT mapping discovery.
pub fn build_edge_echo_request(nonce: u64, ts_ms: u64) -> [u8; 36] {
    let mut out = [0u8; 36];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_EDGE_ECHO_REQ;
    out[3] = 0;
    out[4..12].copy_from_slice(&nonce.to_le_bytes());
    out[12..20].copy_from_slice(&ts_ms.to_le_bytes());
    out
}

/// Encodes a 28-byte non-amplifying `UDP_PKT_EDGE_ECHO_RESP` (`28 <= 36` request bytes) carrying
/// the caller's echoed `nonce`, `ts_ms`, and externally observed `SocketAddr` (for NAT classification).
pub fn build_edge_echo_response(req_pkt: &[u8], observed: SocketAddr) -> Option<[u8; 28]> {
    if req_pkt.len() < 36 || req_pkt[0..2] != KRP_UDP_MAGIC || req_pkt[2] != UDP_PKT_EDGE_ECHO_REQ {
        return None;
    }
    let mut out = [0u8; 28];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_EDGE_ECHO_RESP;
    out[4..20].copy_from_slice(&req_pkt[4..20]); // nonce(8B) + ts_ms(8B)
    out[20..22].copy_from_slice(&observed.port().to_le_bytes());
    match observed.ip() {
        std::net::IpAddr::V4(v4) => {
            out[3] = 1;
            let oct = v4.octets();
            // XOR with magic constant so middleboxes/NAT ALGs never rewrite the payload IP!
            out[22] = oct[0] ^ 0x4B;
            out[23] = oct[1] ^ 0x55;
            out[24] = oct[2] ^ 0xA5;
            out[25] = oct[3] ^ 0x5A;
        }
        std::net::IpAddr::V6(v6) => {
            out[3] = 2;
            let seg = v6.octets();
            for i in 0..6 {
                out[22 + i] = seg[i] ^ seg[10 + i] ^ 0x5A;
            }
        }
    }
    Some(out)
}

/// Parses a 28-byte `UDP_PKT_EDGE_ECHO_RESP` matching `expected_nonce`, returning `(echoed_ts_ms, reflex_v4_addr)`.
pub fn parse_edge_echo_response(
    pkt: &[u8],
    expected_nonce: u64,
) -> Option<(u64, Option<SocketAddr>)> {
    if pkt.len() < 28 || pkt[0..2] != KRP_UDP_MAGIC || pkt[2] != UDP_PKT_EDGE_ECHO_RESP {
        return None;
    }
    let got_nonce = u64::from_le_bytes(pkt[4..12].try_into().ok()?);
    if got_nonce != expected_nonce {
        return None;
    }
    let ts_ms = u64::from_le_bytes(pkt[12..20].try_into().ok()?);
    let port = u16::from_le_bytes([pkt[20], pkt[21]]);
    let reflex = match pkt[3] {
        1 if port > 0 => {
            let ip = std::net::Ipv4Addr::new(
                pkt[22] ^ 0x4B,
                pkt[23] ^ 0x55,
                pkt[24] ^ 0xA5,
                pkt[25] ^ 0x5A,
            );
            Some(SocketAddr::new(std::net::IpAddr::V4(ip), port))
        }
        _ => None,
    };
    Some((ts_ms, reflex))
}

/// Generates an end-to-end 256-bit `ChaCha20-Poly1305` key whose first 8 bytes match the relay's
/// deterministic `udp_sid` while keeping 192 bits of CSPRNG key material completely unknown to the relay.
pub fn generate_relay_udp_session_key(relay_session_id: &str) -> ([u8; 32], u64, String) {
    let sid = derive_relay_udp_session_id(relay_session_id);
    let mut key = [0u8; 32];
    key[0..8].copy_from_slice(&sid.to_le_bytes());
    rand::rng().fill_bytes(&mut key[8..32]);
    let hex = kuku_proto::hex_encode(&key);
    (key, sid, hex)
}

/// Parses `(relay_session_id, relay_port, decoded_ws_token)` from a relay WebSocket URL
/// (`ws://host:17690/v1/relay/{sid}?role=host&token=...`).
pub fn parse_relay_ws_info(relay_ws_url: &str) -> Option<(String, u16, String)> {
    let trimmed = relay_ws_url.trim();
    let (default_port, rest) = if let Some(r) = trimmed.strip_prefix("wss://") {
        (443u16, r)
    } else if let Some(r) = trimmed.strip_prefix("ws://") {
        (80u16, r)
    } else {
        (17690u16, trimmed)
    };
    let (host_port, path_query) = rest.split_once('/')?;
    let port = if let Ok(sock) = host_port.parse::<SocketAddr>() {
        sock.port()
    } else if let Some((_, p_str)) = host_port.rsplit_once(':') {
        p_str.parse::<u16>().ok().unwrap_or(default_port)
    } else {
        default_port
    };
    let (path_only, query) = match path_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_query, ""),
    };
    let sid = path_only
        .strip_prefix("v1/relay/")
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let mut token = String::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k.trim() == "token" {
                token = kuku_proto::percent_decode(v.trim());
                break;
            }
    }
    Some((sid, port, token))
}

/// Resolves an IP or DNS WebSocket endpoint + explicit UDP port into a `SocketAddr`.
pub fn resolve_udp_endpoint_addr(endpoint: &str, udp_port: u16) -> Option<SocketAddr> {
    if udp_port == 0 {
        return None;
    }
    let trimmed = endpoint
        .trim()
        .strip_prefix("ws://")
        .or_else(|| endpoint.trim().strip_prefix("wss://"))
        .or_else(|| endpoint.trim().strip_prefix("udp://"))
        .unwrap_or(endpoint.trim());
    let host_port = trimmed.split('/').next().unwrap_or(trimmed);
    if let Ok(mut sock) = host_port.parse::<SocketAddr>() {
        sock.set_port(udp_port);
        return Some(sock);
    }
    let host_only = if host_port.starts_with('[') {
        host_port
            .split_once(']')
            .map(|(h, _)| h.trim_start_matches('['))
            .unwrap_or(host_port)
    } else {
        host_port
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port)
    };
    if let Ok(ip) = host_only.parse::<std::net::IpAddr>() {
        return Some(SocketAddr::new(ip, udp_port));
    }
    (host_only, udp_port).to_socket_addrs().ok()?.next()
}

pub fn parse_udp_session_key(hex: &str) -> Option<([u8; 32], u64)> {
    let raw = kuku_proto::hex_decode_vec(hex.trim()).ok()?;
    if raw.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw);
    let sid = session_id_from_key(&key);
    Some((key, sid))
}

fn session_id_from_key(key: &[u8; 32]) -> u64 {
    u64::from_le_bytes([
        key[0], key[1], key[2], key[3], key[4], key[5], key[6], key[7],
    ])
}

fn build_nonce(dir: u8, session_id: u64, pkt_seq: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[0] = dir;
    n[1..4].copy_from_slice(&session_id.to_le_bytes()[..3]);
    n[4..12].copy_from_slice(&pkt_seq.to_le_bytes());
    Nonce::assume_unique_for_key(n)
}

pub struct KrpUdpCipher {
    aead: LessSafeKey,
    pub session_id: u64,
    tx_seq: AtomicU64,
    replay_guard: Mutex<ReplayWindow>,
}

#[derive(Default)]
struct ReplayWindow {
    highest_seq: u64,
    words: [u64; 8], // 512-packet sliding anti-replay window
    initialized: bool,
}

impl ReplayWindow {
    /// Validates `seq` against the 512-packet sliding anti-replay bitmap.
    /// Returns `Some(true)` when `seq` strictly advances `highest_seq` (`seq > prev_highest_seq`),
    /// `Some(false)` when `seq` is an unseen out-of-order packet within the window, or `None` on replay/stale.
    fn check_and_accept_detailed(&mut self, seq: u64) -> Option<bool> {
        if !self.initialized {
            self.initialized = true;
            self.highest_seq = seq;
            self.words = [0; 8];
            self.words[0] = 1;
            return Some(true);
        }
        if seq > self.highest_seq {
            let shift = seq - self.highest_seq;
            if shift >= 512 {
                self.words = [0; 8];
                self.words[0] = 1;
            } else {
                let word_shift = (shift / 64) as usize;
                let bit_shift = (shift % 64) as u32;
                let mut next = [0u64; 8];
                for (dst_i, dst_word) in next.iter_mut().enumerate().skip(word_shift) {
                    let src_i = dst_i - word_shift;
                    *dst_word = self.words[src_i] << bit_shift;
                    if bit_shift > 0 && src_i > 0 {
                        *dst_word |= self.words[src_i - 1] >> (64 - bit_shift);
                    }
                }
                next[0] |= 1;
                self.words = next;
            }
            self.highest_seq = seq;
            Some(true)
        } else {
            let diff = self.highest_seq - seq;
            if diff >= 512 {
                return None;
            }
            let wi = (diff / 64) as usize;
            let mask = 1u64 << (diff % 64);
            if (self.words[wi] & mask) != 0 {
                return None;
            }
            self.words[wi] |= mask;
            Some(false)
        }
    }
}

impl KrpUdpCipher {
    pub fn new(key: &[u8; 32]) -> Result<Self, String> {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, key)
            .map_err(|_| "failed to init ChaCha20-Poly1305 UDP key".to_owned())?;
        Ok(Self {
            aead: LessSafeKey::new(unbound),
            session_id: session_id_from_key(key),
            tx_seq: AtomicU64::new(1),
            replay_guard: Mutex::new(ReplayWindow::default()),
        })
    }

    pub fn seal_datagram(&self, kind: u8, dir: u8, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let seq = crate::atomic_u64_update(
            &self.tx_seq,
            Ordering::Relaxed,
            Ordering::Relaxed,
            |cur| (cur < u64::MAX).then_some(cur + 1),
        )
        .map_err(|_| "UDP AEAD sequence counter exhausted".to_owned())?;
        let mut out = Vec::with_capacity(WIRE_HDR_LEN + plaintext.len() + TAG_LEN);
        out.extend_from_slice(&KRP_UDP_MAGIC);
        out.push(kind);
        out.push(dir);
        out.extend_from_slice(&self.session_id.to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());
        let hdr_copy: [u8; WIRE_HDR_LEN] = out[..WIRE_HDR_LEN].try_into().unwrap();
        out.extend_from_slice(plaintext);
        let nonce = build_nonce(dir, self.session_id, seq);
        let tag = self
            .aead
            .seal_in_place_separate_tag(nonce, Aad::from(&hdr_copy), &mut out[WIRE_HDR_LEN..])
            .map_err(|_| "UDP AEAD seal error".to_owned())?;
        out.extend_from_slice(tag.as_ref());
        Ok(out)
    }

    pub fn open_datagram(&self, expected_dir: u8, packet: &[u8]) -> Option<(u8, Vec<u8>)> {
        let mut buf = packet.to_vec();
        let (kind, plain) = self.open_datagram_in_place(expected_dir, &mut buf)?;
        Some((kind, plain.to_vec()))
    }

    /// Zero-allocation in-place ChaCha20-Poly1305 datagram opener: authenticates and decrypts
    /// directly inside the caller's reusable receive buffer.
    pub fn open_datagram_in_place<'a>(
        &self,
        expected_dir: u8,
        packet: &'a mut [u8],
    ) -> Option<(u8, &'a [u8])> {
        self.open_datagram_in_place_detailed(expected_dir, packet)
            .map(|(kind, plain, _, _)| (kind, plain))
    }

    /// Authenticates and decrypts `packet` in place, returning `(kind, plaintext, wire_seq, is_newest_seq)`
    /// where `is_newest_seq == true` iff `wire_seq` strictly advanced the anti-replay high-water mark.
    pub fn open_datagram_in_place_detailed<'a>(
        &self,
        expected_dir: u8,
        packet: &'a mut [u8],
    ) -> Option<(u8, &'a [u8], u64, bool)> {
        if packet.len() < WIRE_HDR_LEN + TAG_LEN {
            return None;
        }
        if packet[0..2] != KRP_UDP_MAGIC || packet[3] != expected_dir {
            return None;
        }
        let kind = packet[2];
        let sid = u64::from_le_bytes(packet[4..12].try_into().ok()?);
        if sid != self.session_id {
            return None;
        }
        let seq = u64::from_le_bytes(packet[12..20].try_into().ok()?);
        let hdr: [u8; WIRE_HDR_LEN] = packet[..WIRE_HDR_LEN].try_into().ok()?;
        let nonce = build_nonce(expected_dir, sid, seq);
        let plain_len = self
            .aead
            .open_in_place(nonce, Aad::from(&hdr), &mut packet[WIRE_HDR_LEN..])
            .ok()?
            .len();
        let is_newest_seq = match self.replay_guard.lock() {
            Ok(mut rw) => rw.check_and_accept_detailed(seq)?,
            Err(_) => return None,
        };
        Some((
            kind,
            &packet[WIRE_HDR_LEN..WIRE_HDR_LEN + plain_len],
            seq,
            is_newest_seq,
        ))
    }
}

pub fn peek_datagram_session_id(packet: &[u8]) -> Option<u64> {
    if packet.len() < WIRE_HDR_LEN + TAG_LEN || packet[0..2] != KRP_UDP_MAGIC {
        return None;
    }
    u64::from_le_bytes(packet[4..12].try_into().ok()?).into()
}

/// Fragments a full `OP_VIDEO_FRAME` byte buffer into MTU-safe encrypted `UDP_PKT_VIDEO_FRAG` datagrams.
pub fn fragment_and_seal_video_frame(
    cipher: &KrpUdpCipher,
    frame_seq: u32,
    encoded_frame: &[u8],
) -> Option<Vec<Vec<u8>>> {
    fragment_and_seal_video_frame_with_fec(cipher, frame_seq, encoded_frame, 0)
}

/// Fragments `encoded_frame` into `UDP_PKT_VIDEO_FRAG` datagrams and optionally appends per-block
/// `UDP_PKT_VIDEO_FEC_PARITY` XOR parity datagrams (`fec_group_size` in `2..=8`) so any single
/// lost UDP packet per block is reconstructed in 0ms on the receiver without waiting for an IDR.
pub fn fragment_and_seal_video_frame_with_fec(
    cipher: &KrpUdpCipher,
    frame_seq: u32,
    encoded_frame: &[u8],
    fec_group_size: u8,
) -> Option<Vec<Vec<u8>>> {
    if encoded_frame.is_empty() {
        return None;
    }
    let total_chunks = encoded_frame.len().div_ceil(MAX_UDP_VIDEO_CHUNK);
    if total_chunks == 0 || total_chunks > MAX_VIDEO_FRAGS_PER_FRAME as usize {
        return None;
    }
    let frag_total = total_chunks as u16;
    let group_sz = if fec_group_size >= 2 && total_chunks >= 2 {
        (fec_group_size as usize).clamp(2, 8)
    } else {
        0
    };
    let parity_count = if group_sz > 0 {
        total_chunks.div_ceil(group_sz)
    } else {
        0
    };
    let mut out = Vec::with_capacity(total_chunks + parity_count);
    let mut plain = Vec::with_capacity(12 + MAX_UDP_VIDEO_CHUNK);
    let raw_chunks: Vec<&[u8]> = encoded_frame.chunks(MAX_UDP_VIDEO_CHUNK).collect();

    for (idx, &chunk) in raw_chunks.iter().enumerate() {
        plain.clear();
        plain.extend_from_slice(&frame_seq.to_le_bytes());
        plain.extend_from_slice(&(idx as u16).to_le_bytes());
        plain.extend_from_slice(&frag_total.to_le_bytes());
        plain.extend_from_slice(chunk);
        let dgram = cipher
            .seal_datagram(UDP_PKT_VIDEO_FRAG, DIR_HOST_TO_CLIENT, &plain)
            .ok()?;
        out.push(dgram);
    }

    if group_sz > 0 {
        let mut xor_buf = [0u8; MAX_UDP_VIDEO_CHUNK];
        let mut g_start = 0usize;
        while g_start < total_chunks {
            let g_end = (g_start + group_sz).min(total_chunks);
            let g_count = g_end - g_start;
            if g_count >= 2 {
                let mut max_len = 0usize;
                let mut len_xor = 0u16;
                xor_buf.fill(0);
                for &ch in &raw_chunks[g_start..g_end] {
                    max_len = max_len.max(ch.len());
                    len_xor ^= ch.len() as u16;
                    for (dst, &src) in xor_buf[..ch.len()].iter_mut().zip(ch.iter()) {
                        *dst ^= src;
                    }
                }
                plain.clear();
                plain.extend_from_slice(&frame_seq.to_le_bytes());
                plain.extend_from_slice(&(g_start as u16).to_le_bytes());
                plain.extend_from_slice(&frag_total.to_le_bytes());
                plain.push(g_count as u8);
                plain.push(0); // reserved
                plain.extend_from_slice(&len_xor.to_le_bytes());
                plain.extend_from_slice(&xor_buf[..max_len]);
                if let Ok(parity_dgram) =
                    cipher.seal_datagram(UDP_PKT_VIDEO_FEC_PARITY, DIR_HOST_TO_CLIENT, &plain)
                {
                    out.push(parity_dgram);
                }
            }
            g_start = g_end;
        }
    }
    Some(out)
}

#[derive(Clone)]
struct FecParityRecord {
    group_start: u16,
    group_count: u8,
    len_xor: u16,
    xor_payload: Vec<u8>,
}

struct PartialUdpFrame {
    started_at: Instant,
    last_pkt_at: Instant,
    frag_total: u16,
    received_count: u16,
    fec_recovered: bool,
    rtx_recovered: bool,
    highest_seen_idx: u16,
    nack_count: Vec<u8>,
    last_nack_at: Vec<Option<Instant>>,
    chunks: Vec<Option<Vec<u8>>>,
    parities: Vec<FecParityRecord>,
}

impl PartialUdpFrame {
    fn collect_unrecoverable_gap_nacks(&mut self, upto_idx: u16, now: Instant) -> Vec<u16> {
        let limit = (upto_idx as usize).min(self.chunks.len());
        let mut out = Vec::new();
        for idx in 0..limit {
            if self.chunks[idx].is_none() && self.nack_count[idx] == 0 {
                self.nack_count[idx] = 1;
                self.last_nack_at[idx] = Some(now);
                out.push(idx as u16);
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }

    fn collect_tail_or_retry_nacks(&mut self, retry_delay: Duration, now: Instant) -> Vec<u16> {
        let mut out = Vec::new();
        for idx in 0..self.chunks.len() {
            if self.chunks[idx].is_some() {
                continue;
            }
            let due = match self.nack_count[idx] {
                0 => true,
                1 => self.last_nack_at[idx]
                    .is_some_and(|prev| now.saturating_duration_since(prev) >= retry_delay),
                _ => false,
            };
            if due {
                self.nack_count[idx] = self.nack_count[idx].saturating_add(1);
                self.last_nack_at[idx] = Some(now);
                out.push(idx as u16);
                if out.len() >= 8 {
                    break;
                }
            }
        }
        out
    }

    fn try_apply_parity(&mut self, p: &FecParityRecord) -> bool {
        let g_start = p.group_start as usize;
        let g_end = g_start.saturating_add(p.group_count as usize);
        if p.group_count < 2 || g_end > self.chunks.len() {
            return false;
        }
        let mut missing_idx: Option<usize> = None;
        let mut known_len_xor = 0u16;
        for (idx, chunk) in self.chunks[g_start..g_end].iter().enumerate() {
            match chunk {
                Some(data) => {
                    known_len_xor ^= data.len() as u16;
                }
                None => {
                    if missing_idx.is_some() {
                        // >= 2 chunks still missing in this block; wait for more data chunks
                        return false;
                    }
                    missing_idx = Some(g_start + idx);
                }
            }
        }
        let Some(target_idx) = missing_idx else {
            return false; // All chunks in this block already arrived
        };
        let recovered_len = (p.len_xor ^ known_len_xor) as usize;
        if recovered_len == 0
            || recovered_len > MAX_UDP_VIDEO_CHUNK
            || recovered_len > p.xor_payload.len()
        {
            return false;
        }
        let mut recovered = p.xor_payload.clone();
        for (idx, chunk) in self.chunks[g_start..g_end].iter().enumerate() {
            if g_start + idx != target_idx
                && let Some(data) = chunk {
                    let n = data.len().min(recovered.len());
                    for (dst, &src) in recovered[..n].iter_mut().zip(data[..n].iter()) {
                        *dst ^= src;
                    }
                }
        }
        recovered.truncate(recovered_len);
        self.chunks[target_idx] = Some(recovered);
        self.received_count += 1;
        self.fec_recovered = true;
        true
    }
}

/// Outcome of feeding a video data, RTX, or parity datagram into [`UdpVideoReassembler`].
#[derive(Debug, Default)]
pub struct UdpReassemblyOutcome {
    pub completed_frame: Option<Vec<u8>>,
    pub loss_detected: bool,
    pub fec_recovered: bool,
    pub rtx_recovered: bool,
    /// Selective `(frame_seq, missing_frag_indices)` NACKs to request immediate 1-KB fragment RTX.
    pub nack_requests: Vec<(u32, Vec<u16>)>,
}

/// Client-side zero-HOL-blocking UDP video frame reassembler with 0ms block XOR parity recovery
/// and selective 1-RTT fragment NACK/RTX retransmission.
#[derive(Default)]
pub struct UdpVideoReassembler {
    watermark_initialized: bool,
    last_completed_seq: u32,
    completed_bitmap: u64,
    last_accept_at: Option<Instant>,
    in_flight: HashMap<u32, PartialUdpFrame>,
}

impl UdpVideoReassembler {
    const OOO_RECOVERY_GRACE: Duration = Duration::from_millis(220);

    /// Resets completion watermarks and in-flight fragments when the stream subscription restarts
    /// (e.g. returning from background `UnsubscribeStream` -> `SubscribeStream` or target switch)
    /// so a restarted host `frame_seq` (`1, 2, ...`) is never dropped as an already-completed duplicate.
    pub fn reset(&mut self) {
        self.watermark_initialized = false;
        self.last_completed_seq = 0;
        self.completed_bitmap = 0;
        self.last_accept_at = None;
        self.in_flight.clear();
    }

    fn maybe_reset_for_restarted_sequence(&mut self, frame_seq: u32, is_rtx: bool, now: Instant) {
        if is_rtx
            || frame_seq == 0
            || self.last_completed_seq <= 16
            || frame_seq >= self.last_completed_seq
        {
            return;
        }
        let idle_gap = self
            .last_accept_at
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(750));
        if frame_seq <= 32
            || (idle_gap && self.last_completed_seq.saturating_sub(frame_seq) > 64)
        {
            self.reset();
        }
    }

    pub fn has_inflight(&self) -> bool {
        !self.in_flight.is_empty()
    }

    /// Returns the lowest incomplete `frame_seq` currently undergoing multi-fragment reassembly
    /// (`0` when no multi-fragment frame is in flight).
    pub fn oldest_inflight_seq(&self) -> u32 {
        self.in_flight.keys().copied().min().unwrap_or(0)
    }

    fn is_already_completed(&self, frame_seq: u32) -> bool {
        if self.last_completed_seq > 0 && frame_seq <= self.last_completed_seq {
            return true;
        }
        if (self.watermark_initialized || self.last_completed_seq > 0)
            && frame_seq > self.last_completed_seq
        {
            let diff = frame_seq - self.last_completed_seq;
            if (1..=64).contains(&diff) && (self.completed_bitmap & (1u64 << (diff - 1))) != 0 {
                return true;
            }
        }
        false
    }

    fn advance_completed_watermark(&mut self, completed_seq: u32, min_inflight_older: Option<u32>) {
        self.watermark_initialized = true;
        let target_floor = match min_inflight_older {
            Some(oldest_incomplete) => oldest_incomplete.saturating_sub(1),
            None => completed_seq,
        };
        if completed_seq > self.last_completed_seq {
            let diff = completed_seq - self.last_completed_seq;
            if (1..=64).contains(&diff) {
                self.completed_bitmap |= 1u64 << (diff - 1);
            } else if diff > 64 {
                self.last_completed_seq = completed_seq.saturating_sub(64);
                self.completed_bitmap = 1u64 << 63;
            }
        }
        if target_floor > self.last_completed_seq {
            let shift = target_floor - self.last_completed_seq;
            if shift >= 64 {
                self.completed_bitmap = 0;
            } else {
                self.completed_bitmap >>= shift;
            }
            self.last_completed_seq = target_floor;
        }
        while (self.completed_bitmap & 1) != 0 {
            let next_seq = self.last_completed_seq.wrapping_add(1);
            if self.in_flight.contains_key(&next_seq) {
                break;
            }
            self.last_completed_seq = next_seq;
            self.completed_bitmap >>= 1;
        }
    }

    fn collect_older_frame_nacks(
        &mut self,
        frame_seq: u32,
        now: Instant,
        out: &mut Vec<(u32, Vec<u16>)>,
    ) {
        for back in 1..=3u32 {
            let prev_seq = frame_seq.wrapping_sub(back);
            if let Some(prev_entry) = self.in_flight.get_mut(&prev_seq)
                && now.saturating_duration_since(prev_entry.started_at) < Duration::from_millis(380)
                && prev_entry.frag_total.saturating_sub(prev_entry.received_count) <= 24
            {
                let missing = prev_entry.collect_unrecoverable_gap_nacks(prev_entry.frag_total, now);
                if !missing.is_empty() {
                    out.push((prev_seq, missing));
                }
            }
        }
    }

    /// RFC 8985-inspired Tail-Loss Probe (TLP) & 2nd-chance retry NACK scanner:
    /// Fires when an incomplete frame receives no datagrams for `clamp(rtt/2, 10, 24)ms` (recovering
    /// dropped trailing fragments in 1 RTT without waiting for the next video frame!) and allows one
    /// bounded retry NACK after `clamp(rtt, 30, 85)ms` if the initial NACK/RTX packet dropped.
    pub fn poll_tail_loss_nacks(&mut self, now: Instant, rtt_ms: u32) -> Vec<(u32, Vec<u16>)> {
        if self.in_flight.is_empty() {
            return Vec::new();
        }
        let eff_rtt = if rtt_ms == 0 { 28 } else { rtt_ms };
        let tlp_silence = Duration::from_millis(u64::from((eff_rtt / 2).clamp(10, 24)));
        let retry_delay = Duration::from_millis(u64::from(eff_rtt.clamp(30, 85)));
        let mut out = Vec::new();
        let mut seqs: Vec<u32> = self.in_flight.keys().copied().collect();
        seqs.sort_unstable();
        for seq in seqs {
            let Some(entry) = self.in_flight.get_mut(&seq) else {
                continue;
            };
            if now.saturating_duration_since(entry.started_at) >= Duration::from_millis(360)
                || entry.frag_total.saturating_sub(entry.received_count) > 24
                || now.saturating_duration_since(entry.last_pkt_at) < tlp_silence
            {
                continue;
            }
            let missing = entry.collect_tail_or_retry_nacks(retry_delay, now);
            if !missing.is_empty() {
                out.push((seq, missing));
            }
        }
        out
    }

    pub fn push_fragment(&mut self, plain: &[u8], now: Instant) -> (Option<Vec<u8>>, bool) {
        let out = self.push_datagram(UDP_PKT_VIDEO_FRAG, plain, now);
        (out.completed_frame, out.loss_detected)
    }

    pub fn push_datagram(
        &mut self,
        kind: u8,
        plain: &[u8],
        now: Instant,
    ) -> UdpReassemblyOutcome {
        match kind {
            UDP_PKT_VIDEO_FRAG => self.push_data_fragment(plain, false, now),
            UDP_PKT_VIDEO_RTX => self.push_data_fragment(plain, true, now),
            UDP_PKT_VIDEO_FEC_PARITY => self.push_fec_parity(plain, now),
            _ => UdpReassemblyOutcome::default(),
        }
    }

    fn evict_stale(&mut self, frame_seq: u32, now: Instant) -> bool {
        let mut loss_detected = false;
        self.in_flight.retain(|&s, f| {
            let max_seq_gap = if f.frag_total >= 16 { 48 } else { 32 };
            let expired = now.saturating_duration_since(f.started_at) >= Duration::from_millis(650)
                || frame_seq.saturating_sub(s) >= max_seq_gap;
            if expired {
                loss_detected = true;
            }
            !expired
        });
        while self.in_flight.len() >= 16 && !self.in_flight.contains_key(&frame_seq) {
            let Some(&oldest_seq) = self.in_flight.keys().min() else {
                break;
            };
            self.in_flight.remove(&oldest_seq);
            loss_detected = true;
        }
        loss_detected
    }

    fn finalize_if_complete(
        &mut self,
        frame_seq: u32,
        mut loss_detected: bool,
        nack_requests: Vec<(u32, Vec<u16>)>,
        now: Instant,
    ) -> UdpReassemblyOutcome {
        let is_done = self
            .in_flight
            .get(&frame_seq)
            .is_some_and(|e| e.received_count == e.frag_total);
        if !is_done {
            return UdpReassemblyOutcome {
                completed_frame: None,
                loss_detected,
                fec_recovered: false,
                rtx_recovered: false,
                nack_requests,
            };
        }
        let finished = self.in_flight.remove(&frame_seq).unwrap();
        let fec_recovered = finished.fec_recovered;
        let rtx_recovered = finished.rtx_recovered;
        let total_bytes: usize = finished
            .chunks
            .iter()
            .map(|c| c.as_ref().map_or(0, Vec::len))
            .sum();
        let mut full = Vec::with_capacity(total_bytes);
        for part in finished.chunks.into_iter().flatten() {
            full.extend_from_slice(&part);
        }
        self.in_flight.retain(|&s, f| {
            if s >= frame_seq {
                now.saturating_duration_since(f.started_at) < Duration::from_millis(650)
            } else {
                // Keep young (<220ms) incomplete older frames alive so 1-RTT NACK/RTX + Parity FEC
                // finish recovering out-of-order packets instead of firing premature PLI storms!
                let keep = now.saturating_duration_since(f.started_at) < Self::OOO_RECOVERY_GRACE;
                if !keep {
                    loss_detected = true;
                }
                keep
            }
        });
        let min_inflight_older = self
            .in_flight
            .keys()
            .copied()
            .filter(|&s| s < frame_seq)
            .min();
        self.advance_completed_watermark(frame_seq, min_inflight_older);
        UdpReassemblyOutcome {
            completed_frame: Some(full),
            loss_detected,
            fec_recovered,
            rtx_recovered,
            nack_requests,
        }
    }

    fn push_data_fragment(
        &mut self,
        plain: &[u8],
        is_rtx: bool,
        now: Instant,
    ) -> UdpReassemblyOutcome {
        if plain.len() <= 8 {
            return UdpReassemblyOutcome::default();
        }
        let frame_seq = u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]);
        let frag_idx = u16::from_le_bytes([plain[4], plain[5]]);
        let frag_total = u16::from_le_bytes([plain[6], plain[7]]);
        let payload = &plain[8..];

        if frag_total == 0
            || frag_idx >= frag_total
            || frag_total > MAX_VIDEO_FRAGS_PER_FRAME
            || (frag_total > 1 && payload.len() > MAX_UDP_VIDEO_CHUNK)
            || payload.len() > 2048
        {
            return UdpReassemblyOutcome::default();
        }
        self.maybe_reset_for_restarted_sequence(frame_seq, is_rtx, now);
        if self.is_already_completed(frame_seq) {
            return UdpReassemblyOutcome::default();
        }
        self.last_accept_at = Some(now);

        // Single-datagram fast path (typical P-frames are 400–1100 bytes -> 1 UDP packet!)
        if frag_total == 1 {
            let mut nack_requests = Vec::new();
            if !is_rtx {
                self.collect_older_frame_nacks(frame_seq, now, &mut nack_requests);
            }
            let mut expired_older_loss = false;
            self.in_flight.retain(|&s, f| {
                if s >= frame_seq {
                    now.saturating_duration_since(f.started_at) < Duration::from_millis(650)
                } else {
                    let keep = now.saturating_duration_since(f.started_at) < Self::OOO_RECOVERY_GRACE;
                    if !keep {
                        expired_older_loss = true;
                    }
                    keep
                }
            });
            let min_inflight_older = self
                .in_flight
                .keys()
                .copied()
                .filter(|&s| s < frame_seq)
                .min();
            self.advance_completed_watermark(frame_seq, min_inflight_older);
            return UdpReassemblyOutcome {
                completed_frame: Some(payload.to_vec()),
                loss_detected: expired_older_loss,
                fec_recovered: false,
                rtx_recovered: is_rtx,
                nack_requests,
            };
        }

        let loss_detected = self.evict_stale(frame_seq, now);
        let mut nack_requests: Vec<(u32, Vec<u16>)> = Vec::new();
        if !is_rtx {
            self.collect_older_frame_nacks(frame_seq, now, &mut nack_requests);
        }

        let entry = self
            .in_flight
            .entry(frame_seq)
            .or_insert_with(|| PartialUdpFrame {
                started_at: now,
                last_pkt_at: now,
                frag_total,
                received_count: 0,
                fec_recovered: false,
                rtx_recovered: false,
                highest_seen_idx: 0,
                nack_count: vec![0u8; frag_total as usize],
                last_nack_at: vec![None; frag_total as usize],
                chunks: vec![None; frag_total as usize],
                parities: Vec::new(),
            });
        entry.last_pkt_at = now;
        if entry.frag_total != frag_total {
            self.in_flight.remove(&frame_seq);
            return UdpReassemblyOutcome {
                completed_frame: None,
                loss_detected: true,
                fec_recovered: false,
                rtx_recovered: false,
                nack_requests,
            };
        }
        let slot = &mut entry.chunks[frag_idx as usize];
        if slot.is_none() {
            *slot = Some(payload.to_vec());
            entry.received_count += 1;
            if is_rtx {
                entry.rtx_recovered = true;
            }
            if frag_idx > entry.highest_seen_idx {
                entry.highest_seen_idx = frag_idx;
            }
            if !entry.parities.is_empty() && entry.received_count < entry.frag_total {
                let stashed = entry.parities.clone();
                for p in &stashed {
                    let _ = entry.try_apply_parity(p);
                }
            }
            // Selective gap NACK: when at least 2 slots precede `frag_idx` (tolerating 1-packet
            // network reorder) and any earlier slot is still missing after parity application,
            // emit a one-shot NACK immediately so 1-KB RTX arrives within 1 RTT!
            if !is_rtx && frag_idx >= 2 && entry.received_count < entry.frag_total {
                let gap_upto = frag_idx.saturating_sub(1);
                let missing = entry.collect_unrecoverable_gap_nacks(gap_upto, now);
                if !missing.is_empty() {
                    nack_requests.push((frame_seq, missing));
                }
            }
        }
        self.finalize_if_complete(frame_seq, loss_detected, nack_requests, now)
    }

    fn push_fec_parity(&mut self, plain: &[u8], now: Instant) -> UdpReassemblyOutcome {
        if plain.len() <= 12 {
            return UdpReassemblyOutcome::default();
        }
        let frame_seq = u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]);
        let group_start = u16::from_le_bytes([plain[4], plain[5]]);
        let frag_total = u16::from_le_bytes([plain[6], plain[7]]);
        let group_count = plain[8];
        let len_xor = u16::from_le_bytes([plain[10], plain[11]]);
        let xor_payload = &plain[12..];

        if !(2..=MAX_VIDEO_FRAGS_PER_FRAME).contains(&frag_total)
            || !(2..=8).contains(&group_count)
            || group_start.saturating_add(u16::from(group_count)) > frag_total
            || xor_payload.len() > MAX_UDP_VIDEO_CHUNK
        {
            return UdpReassemblyOutcome::default();
        }
        self.maybe_reset_for_restarted_sequence(frame_seq, false, now);
        if self.is_already_completed(frame_seq) {
            return UdpReassemblyOutcome::default();
        }
        self.last_accept_at = Some(now);

        let loss_detected = self.evict_stale(frame_seq, now);
        let entry = self
            .in_flight
            .entry(frame_seq)
            .or_insert_with(|| PartialUdpFrame {
                started_at: now,
                last_pkt_at: now,
                frag_total,
                received_count: 0,
                fec_recovered: false,
                rtx_recovered: false,
                highest_seen_idx: 0,
                nack_count: vec![0u8; frag_total as usize],
                last_nack_at: vec![None; frag_total as usize],
                chunks: vec![None; frag_total as usize],
                parities: Vec::new(),
            });
        entry.last_pkt_at = now;
        if entry.frag_total != frag_total {
            self.in_flight.remove(&frame_seq);
            return UdpReassemblyOutcome {
                completed_frame: None,
                loss_detected: true,
                fec_recovered: false,
                rtx_recovered: false,
                nack_requests: Vec::new(),
            };
        }
        let rec = FecParityRecord {
            group_start,
            group_count,
            len_xor,
            xor_payload: xor_payload.to_vec(),
        };
        let mut nack_requests = Vec::new();
        if !entry.try_apply_parity(&rec) {
            if entry.parities.len() < 128 {
                entry.parities.push(rec);
            }
            // Parity arrived at end of block `[group_start .. group_end]` and >= 2 chunks are still
            // missing in that block: immediately NACK the missing slots in that block!
            let g_end = group_start.saturating_add(u16::from(group_count));
            let missing = entry.collect_unrecoverable_gap_nacks(g_end, now);
            if !missing.is_empty() {
                nack_requests.push((frame_seq, missing));
            }
        }
        self.finalize_if_complete(frame_seq, loss_detected, nack_requests, now)
    }
}

const RTX_FRAME_RING_CAP: usize = 32;
const RTX_MAX_AGE: Duration = Duration::from_millis(650);

struct CachedSentVideoFrame {
    frame_seq: u32,
    frag_total: u16,
    sent_at: Instant,
    payload: Arc<[u8]>,
}

/// Zero-fragment-clone 32-frame sent ring + token-bucket RTX bandwidth cap (`rtx_cap_bps`) and
/// 650ms late-packet rejection guard. Stores 1 `Arc<[u8]>` per frame instead of 80+ fragment `Vec`s,
/// slicing out individual 1180-byte chunks lazily only when a NACK actually arrives!
struct UdpRtxSentCache {
    ring: std::collections::VecDeque<CachedSentVideoFrame>,
    cap_bytes_per_sec: f64,
    tokens_bytes: f64,
    last_refill: Instant,
    pub late_rejected_count: u64,
    pub budget_rejected_count: u64,
}

impl UdpRtxSentCache {
    fn new(now: Instant) -> Self {
        Self {
            ring: std::collections::VecDeque::with_capacity(RTX_FRAME_RING_CAP),
            cap_bytes_per_sec: 512.0 * 1024.0,
            tokens_bytes: 256.0 * 1024.0,
            last_refill: now,
            late_rejected_count: 0,
            budget_rejected_count: 0,
        }
    }

    fn set_target_bitrate_bps(&mut self, target_bps: u32) {
        let cap = ((target_bps as f64) / 8.0 * 0.35).clamp(128.0 * 1024.0, 3.0 * 1024.0 * 1024.0);
        self.cap_bytes_per_sec = cap;
    }

    fn record_sent_frame(&mut self, frame_seq: u32, encoded_frame: Arc<[u8]>, now: Instant) {
        if encoded_frame.is_empty() {
            return;
        }
        let total_chunks = encoded_frame.len().div_ceil(MAX_UDP_VIDEO_CHUNK);
        if total_chunks == 0 || total_chunks > MAX_VIDEO_FRAGS_PER_FRAME as usize {
            return;
        }
        if self.ring.len() >= RTX_FRAME_RING_CAP {
            self.ring.pop_front();
        }
        self.ring.push_back(CachedSentVideoFrame {
            frame_seq,
            frag_total: total_chunks as u16,
            sent_at: now,
            payload: encoded_frame,
        });
    }

    fn fetch_for_rtx(&mut self, frame_seq: u32, frag_idx: u16, now: Instant) -> Option<Vec<u8>> {
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        let max_burst = (self.cap_bytes_per_sec * 0.75).max(128.0 * 1024.0);
        self.tokens_bytes = (self.tokens_bytes + elapsed * self.cap_bytes_per_sec).min(max_burst);

        let found = self.ring.iter().rev().find(|c| c.frame_seq == frame_seq)?;
        if frag_idx >= found.frag_total {
            return None;
        }
        if now.saturating_duration_since(found.sent_at) > RTX_MAX_AGE {
            self.late_rejected_count = self.late_rejected_count.saturating_add(1);
            return None;
        }
        let start = (frag_idx as usize) * MAX_UDP_VIDEO_CHUNK;
        if start >= found.payload.len() {
            return None;
        }
        let end = (start + MAX_UDP_VIDEO_CHUNK).min(found.payload.len());
        let slice = &found.payload[start..end];
        let cost = (8 + slice.len()) as f64;
        if self.tokens_bytes < cost {
            self.budget_rejected_count = self.budget_rejected_count.saturating_add(1);
            return None;
        }
        self.tokens_bytes -= cost;
        let mut plain = Vec::with_capacity(8 + slice.len());
        plain.extend_from_slice(&frame_seq.to_le_bytes());
        plain.extend_from_slice(&frag_idx.to_le_bytes());
        plain.extend_from_slice(&found.frag_total.to_le_bytes());
        plain.extend_from_slice(slice);
        Some(plain)
    }
}

/// Idempotent `KRP-UDP` probe & rebind gate ensuring:
/// 1. Triggering a probe/rebind while UDP media is actively flowing (`last_rx_age < stall_timeout`)
///    is safely ignored unless the OS route fingerprint genuinely changed,
/// 2. Concurrent probe triggers coalesce onto an already in-flight probe,
/// 3. Failed probes honor `failure_cooldown` instead of hammering sockets in tight loops.
#[derive(Debug, Clone)]
pub struct UdpFastProbeCoordinator {
    stall_timeout: Duration,
    failure_cooldown: Duration,
    probe_in_flight: bool,
    probe_started_at: Option<Instant>,
    last_failed_at: Option<Instant>,
    route_fingerprint: u64,
}

impl Default for UdpFastProbeCoordinator {
    fn default() -> Self {
        Self::new(Duration::from_millis(2500), Duration::from_secs(4))
    }
}

impl UdpFastProbeCoordinator {
    pub fn new(stall_timeout: Duration, failure_cooldown: Duration) -> Self {
        Self {
            stall_timeout,
            failure_cooldown,
            probe_in_flight: false,
            probe_started_at: None,
            last_failed_at: None,
            route_fingerprint: 0,
        }
    }

    pub fn try_begin_probe(
        &mut self,
        channel_active: bool,
        last_rx_age: Duration,
        route_fingerprint: u64,
        now: Instant,
    ) -> bool {
        let route_changed =
            self.route_fingerprint != 0 && route_fingerprint != 0 && route_fingerprint != self.route_fingerprint;
        if route_fingerprint != 0 {
            self.route_fingerprint = route_fingerprint;
        }
        if route_changed {
            self.last_failed_at = None;
            self.probe_in_flight = true;
            self.probe_started_at = Some(now);
            return true;
        }
        if channel_active && last_rx_age < self.stall_timeout {
            return false;
        }
        if self.probe_in_flight
            && self
                .probe_started_at
                .is_some_and(|started| now.saturating_duration_since(started) < Duration::from_millis(1200))
        {
            return false;
        }
        if self
            .last_failed_at
            .is_some_and(|failed| now.saturating_duration_since(failed) < self.failure_cooldown)
        {
            return false;
        }
        self.probe_in_flight = true;
        self.probe_started_at = Some(now);
        true
    }

    pub fn finish_probe(&mut self, succeeded: bool, now: Instant) {
        self.probe_in_flight = false;
        self.probe_started_at = None;
        if succeeded {
            self.last_failed_at = None;
        } else {
            self.last_failed_at = Some(now);
        }
    }
}

const NEVER_SEEN_NS: u64 = u64::MAX;

struct HostUdpSessionSlot {
    created_at: Instant,
    cipher: Arc<KrpUdpCipher>,
    peer_addr: std::sync::RwLock<Option<SocketAddr>>,
    last_rx_elapsed_ns: AtomicU64,
    max_rx_seq: AtomicU64,
    rx_confirmed: std::sync::atomic::AtomicBool,
    inbound_tx: mpsc::UnboundedSender<Vec<u8>>,
    rtx_cache: Mutex<UdpRtxSentCache>,
    target_bps: std::sync::atomic::AtomicU32,
}

impl HostUdpSessionSlot {
    #[inline]
    fn now_elapsed_ns(&self) -> u64 {
        self.created_at
            .elapsed()
            .as_nanos()
            .min((NEVER_SEEN_NS - 1) as u128) as u64
    }

    #[inline]
    fn has_recent_rx(&self, max_age: Duration) -> bool {
        let last_ns = self.last_rx_elapsed_ns.load(Ordering::Relaxed);
        if last_ns == NEVER_SEEN_NS {
            return false;
        }
        let cur_ns = self.now_elapsed_ns();
        Duration::from_nanos(cur_ns.saturating_sub(last_ns)) < max_age
    }

    #[inline]
    fn active_peer_addr(&self) -> Option<SocketAddr> {
        if !self.has_recent_rx(Duration::from_secs(5)) {
            return None;
        }
        self.peer_addr.read().ok().and_then(|g| *g)
    }

    /// Atomically updates `peer_addr` in `O(1)` upon receiving an AEAD-authenticated datagram:
    /// - Only a strictly monotonic `seq > max_rx_seq` (`is_newest_seq == true`) can migrate
    ///   `peer_addr` to a new NAT `SocketAddr`, preventing delayed out-of-order packets from an
    ///   old network path from rolling back a live cellular/Wi-Fi NAT rebind!
    /// - Steady-state packets from the unchanged `SocketAddr` update `last_rx_elapsed_ns` via a
    ///   single lock-free `AtomicU64::store` without acquiring any write lock.
    #[inline]
    fn record_authenticated_rx(&self, peer: SocketAddr, seq: u64, is_newest_seq: bool) {
        self.max_rx_seq.fetch_max(seq, Ordering::Relaxed);
        if is_newest_seq {
            self.last_rx_elapsed_ns
                .store(self.now_elapsed_ns(), Ordering::Relaxed);
            let same_addr = self
                .peer_addr
                .read()
                .ok()
                .is_some_and(|g| *g == Some(peer));
            if !same_addr
                && let Ok(mut w) = self.peer_addr.write()
            {
                *w = Some(peer);
            }
        } else if self
            .peer_addr
            .read()
            .ok()
            .is_some_and(|g| *g == Some(peer))
        {
            self.last_rx_elapsed_ns
                .store(self.now_elapsed_ns(), Ordering::Relaxed);
        }
    }
}

static ACTIVE_HOST_UDP_MUX: std::sync::OnceLock<std::sync::RwLock<Option<Weak<HostUdpMux>>>> =
    std::sync::OnceLock::new();

/// Non-blocking 0ms read of the active `HostUdpMux`'s cached public WAN IPv4 (if any).
pub fn cached_host_wan_ipv4() -> Option<std::net::Ipv4Addr> {
    let mux = ACTIVE_HOST_UDP_MUX
        .get()
        .and_then(|lk| lk.read().ok())
        .and_then(|g| g.as_ref().and_then(Weak::upgrade))?;
    let guard = mux.cached_wan_udp.lock().ok()?;
    let (list, ts) = guard.as_ref()?;
    if ts.elapsed() >= Duration::from_secs(180) {
        return None;
    }
    list.iter().find_map(|u| {
        let body = u.strip_prefix("udp://").unwrap_or(u.as_str());
        match body.parse::<SocketAddr>().ok()?.ip() {
            std::net::IpAddr::V4(v4) if crate::portmap::is_routable_wan_ipv4(v4) => Some(v4),
            _ => None,
        }
    })
}

/// Queries the Host's REAL listening `HostUdpMux` socket via multi-server RFC 5389 STUN,
/// returning `udp://public_ip:mapped_port` plus sequential port-stride predictions (`+delta`, `+2*delta`)
/// when the host sits behind a predictable-stride Symmetric NAT!
pub async fn active_host_discover_wan_udp_addrs(force_fresh: bool, timeout: Duration) -> Vec<String> {
    active_host_discover_wan_udp_addrs_with_extra(force_fresh, None, timeout).await
}

/// Queries the Host's REAL listening `HostUdpMux` socket via multi-server RFC 5389 STUN plus an
/// optional self-hosted `kuku-relay` built-in STUN endpoint (`extra_stun_server`).
pub async fn active_host_discover_wan_udp_addrs_with_extra(
    force_fresh: bool,
    extra_stun_server: Option<&str>,
    timeout: Duration,
) -> Vec<String> {
    let mux = ACTIVE_HOST_UDP_MUX
        .get()
        .and_then(|lk| lk.read().ok())
        .and_then(|g| g.as_ref().and_then(Weak::upgrade));
    let Some(mux) = mux else {
        return Vec::new();
    };
    mux.discover_live_wan_udp_addrs_with_extra(force_fresh, extra_stun_server, timeout)
        .await
}

/// Fires staggered outbound NAT pinhole bursts (`0ms, 30ms, 75ms, 150ms, 280ms`) **directly from
/// the Host's active `HostUdpMux` socket** towards `peer_addrs` (plus `+1/-1/+2` stride neighbors),
/// opening the router's stateful UDP firewall pinhole straight into `HostUdpMux`!
pub fn active_host_punch_towards(peer_addrs: &[String]) {
    active_host_punch_towards_with_options(peer_addrs, false);
}

pub fn active_host_punch_towards_with_options(peer_addrs: &[String], allow_loopback: bool) {
    let mux = ACTIVE_HOST_UDP_MUX
        .get()
        .and_then(|lk| lk.read().ok())
        .and_then(|g| g.as_ref().and_then(Weak::upgrade));
    if let Some(mux) = mux {
        mux.punch_towards_peer_addrs_with_options(peer_addrs, allow_loopback);
    }
}

/// Shared UDP listener multiplexor bound alongside `KrpHostServer` on LAN or outbound to `kuku-relay`.
pub struct HostUdpMux {
    socket: Arc<UdpSocket>,
    socket_v6: Option<Arc<UdpSocket>>,
    is_wildcard_listener: bool,
    pinned_v4_if: Arc<Mutex<Option<u32>>>,
    pinned_v6_if: Arc<Mutex<Option<u32>>>,
    pub local_port: u16,
    pub relay_info: Option<(String, u16)>,
    relay_bind_target: Option<(SocketAddr, [u8; 16])>,
    relay_meter: Option<Arc<crate::ws::RelayByteMeter>>,
    sessions: Mutex<HashMap<u64, Arc<HostUdpSessionSlot>>>,
    stream_acceptor: Option<Arc<crate::udp_stream::HostUdpStreamAcceptor>>,
    stun_waiters: Mutex<Vec<([u8; 12], tokio::sync::oneshot::Sender<SocketAddr>)>>,
    cached_wan_udp: Mutex<Option<(Vec<String>, Instant)>>,
    wan_probe_singleflight: tokio::sync::Mutex<()>,
}

pub struct HostUdpSessionHandle {
    mux: Arc<HostUdpMux>,
    slot: Arc<HostUdpSessionSlot>,
}

impl Drop for HostUdpSessionHandle {
    fn drop(&mut self) {
        if let Ok(mut map) = self.mux.sessions.lock() {
            map.remove(&self.slot.cipher.session_id);
        }
    }
}

impl HostUdpSessionHandle {
    pub fn preconfirm_peer(&self, peer: SocketAddr) {
        if let Ok(mut g) = self.slot.peer_addr.write() {
            *g = Some(peer);
        }
        self.slot
            .last_rx_elapsed_ns
            .store(self.slot.now_elapsed_ns(), Ordering::Relaxed);
        self.slot.rx_confirmed.store(true, Ordering::Relaxed);
    }

    /// Returns the currently authenticated peer `SocketAddr` if the session is active.
    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.slot.active_peer_addr()
    }

    pub fn is_active(&self) -> bool {
        if !self.slot.rx_confirmed.load(Ordering::Relaxed) {
            return false;
        }
        self.slot.active_peer_addr().is_some()
    }

    pub fn update_rtx_bitrate_bps(&self, target_bps: u32) {
        self.slot
            .target_bps
            .store(target_bps, Ordering::Relaxed);
        if let Ok(mut c) = self.slot.rtx_cache.lock() {
            c.set_target_bitrate_bps(target_bps);
        }
    }

    pub async fn try_send_video_frame(&self, frame_seq: u32, encoded: &[u8]) -> bool {
        self.try_send_video_frame_with_fec(frame_seq, encoded, 0).await
    }

    /// Sends a single unfragmented low-latency `OP_AUDIO_FRAME` datagram (`<= 1120` bytes) over
    /// the dedicated `UDP_PKT_AUDIO_FRAME` lane, completely bypassing video queues and micro-pacing.
    pub async fn try_send_audio_frame(&self, encoded_audio: &[u8]) -> bool {
        if encoded_audio.is_empty() || encoded_audio.len() > MAX_UDP_VIDEO_CHUNK {
            return false;
        }
        if !self.slot.rx_confirmed.load(Ordering::Relaxed) {
            return false;
        }
        let Some(addr) = self.slot.active_peer_addr() else {
            return false;
        };
        let Ok(dgram) = self
            .slot
            .cipher
            .seal_datagram(UDP_PKT_AUDIO_FRAME, DIR_HOST_TO_CLIENT, encoded_audio)
        else {
            return false;
        };
        self.mux.send_datagram(&dgram, addr).await.is_ok()
    }

    /// Fragments, caches recent slices for 1-RTT selective RTX, optionally computes off-thread block
    /// parity FEC, seals, and transmits a video frame with smooth WAN sub-frame micro-pacing.
    pub async fn try_send_video_frame_with_fec(
        &self,
        frame_seq: u32,
        encoded: &[u8],
        fec_group_size: u8,
    ) -> bool {
        if !self.slot.rx_confirmed.load(Ordering::Relaxed) {
            return false;
        }
        let Some(initial_addr) = self.slot.active_peer_addr() else {
            return false;
        };
        let is_lan_peer = crate::ws::is_private_lan_ip(&initial_addr.ip());
        // Proactively attach Parity FEC on BOTH LAN and WAN multi-chunk frames (`>= 4` chunks ->
        // 12.5% parity; `>= 28` chunks large P/IDR frames -> 25% parity `group_size = 4`) so Wi-Fi
        // and VPN `utun` burst drops reconstruct in 0 RTT without stalling the H.264 stream!
        let effective_fec = if crate::net_profile::active_network_profile().fec_enabled {
            if encoded.len() >= MAX_UDP_VIDEO_CHUNK * 28 {
                if (2..=4).contains(&fec_group_size) {
                    fec_group_size
                } else {
                    4
                }
            } else if encoded.len() >= MAX_UDP_VIDEO_CHUNK * 4 {
                if fec_group_size >= 2 {
                    fec_group_size
                } else {
                    8
                }
            } else {
                fec_group_size
            }
        } else {
            fec_group_size
        };

        let shared_encoded: Arc<[u8]> = Arc::from(encoded);
        if let Ok(mut rtx) = self.slot.rtx_cache.lock() {
            rtx.record_sent_frame(frame_seq, Arc::clone(&shared_encoded), Instant::now());
        }
        // Offload multi-block parity XOR + AEAD sealing onto the dedicated blocking worker pool
        // so large keyframes never stall the async network I/O thread.
        let dgrams_opt = if effective_fec >= 2 && encoded.len() > MAX_UDP_VIDEO_CHUNK * 6 {
            let cipher_clone = Arc::clone(&self.slot.cipher);
            let payload_owned = Arc::clone(&shared_encoded);
            tokio::task::spawn_blocking(move || {
                fragment_and_seal_video_frame_with_fec(
                    &cipher_clone,
                    frame_seq,
                    &payload_owned,
                    effective_fec,
                )
            })
            .await
            .ok()
            .flatten()
        } else {
            fragment_and_seal_video_frame_with_fec(
                &self.slot.cipher,
                frame_seq,
                &shared_encoded,
                effective_fec,
            )
        };
        let Some(dgrams) = dgrams_opt else {
            return false;
        };
        let total_dgrams = dgrams.len();
        if total_dgrams <= 20 {
            let mut cur_addr = self.slot.active_peer_addr().unwrap_or(initial_addr);
            for (idx, dgram) in dgrams.into_iter().enumerate() {
                if idx > 0 && idx % 16 == 0 {
                    tokio::task::yield_now().await;
                    if let Some(updated) = self.slot.active_peer_addr() {
                        cur_addr = updated;
                    }
                }
                if self.mux.send_datagram(&dgram, cur_addr).await.is_err() {
                    return false;
                }
            }
        } else {
            // Smooth Sub-Frame Micro-Pacing for ANY large burst (`> 20` chunks / ~22 KB), INCLUDING
            // on LAN, so 80–300 packet window-drag / IDR bursts never overflow Wi-Fi or macOS VPN
            // `utun` socket buffers! Capped strictly at `<= 5ms` total wall-clock.
            let cur_bps = self.slot.target_bps.load(Ordering::Relaxed);
            let pace_bps = if is_lan_peer {
                96_000_000u64
            } else {
                (u64::from(cur_bps) * 2).clamp(20_000_000, 96_000_000)
            };
            let burst_bits: u64 = 16 * 1160 * 8;
            let pace_us = ((burst_bits * 1_000_000) / pace_bps).clamp(250, 900);
            let pace_started = Instant::now();
            let mut cur_addr = self.slot.active_peer_addr().unwrap_or(initial_addr);
            for (idx, dgram) in dgrams.into_iter().enumerate() {
                if idx > 0 && idx % 16 == 0 && pace_started.elapsed() < Duration::from_millis(5) {
                    tokio::time::sleep(Duration::from_micros(pace_us)).await;
                    if let Some(updated) = self.slot.active_peer_addr() {
                        cur_addr = updated;
                    }
                }
                if self.mux.send_datagram(&dgram, cur_addr).await.is_err() {
                    return false;
                }
            }
        }
        true
    }
}

pub(crate) fn tune_udp_socket_buffers(sock: &std::net::UdpSocket) {
    let sock_ref = socket2::SockRef::from(sock);
    crate::discovery::disable_windows_udp_connreset_raw(&sock_ref);
    let _ = sock_ref.set_send_buffer_size(4 * 1024 * 1024);
    let _ = sock_ref.set_recv_buffer_size(4 * 1024 * 1024);
    // Mark DSCP AF41 (`0x88`) so OS & Wi-Fi 802.11e WMM place KuKu media in the low-latency `AC_VI` queue
    let _ = sock_ref.set_tos_v4(0x88);
}

fn bind_companion_ipv6_udp_socket(local_port: u16) -> Option<Arc<UdpSocket>> {
    let s6 = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .ok()?;
    let _ = s6.set_only_v6(true);
    let _ = s6.set_reuse_address(true);
    let v6_addr = SocketAddr::from(([0u16; 8], local_port));
    s6.bind(&v6_addr.into()).ok()?;
    let std_v6: std::net::UdpSocket = s6.into();
    tune_udp_socket_buffers(&std_v6);
    std_v6.set_nonblocking(true).ok()?;
    let tok_v6 = UdpSocket::from_std(std_v6).ok()?;
    Some(Arc::new(tok_v6))
}

fn route_wildcard_v4_socket_for_dest(
    sock: &UdpSocket,
    pinned_v4_if: &Mutex<Option<u32>>,
    dst_v4: std::net::Ipv4Addr,
) {
    let desired = if crate::ws::is_public_unicast_ipv4(dst_v4) {
        crate::discovery::find_primary_physical_egress_v4_if_tun_active()
            .and_then(|(_, idx)| idx)
    } else {
        None
    };
    if let Ok(mut g) = pinned_v4_if.lock()
        && *g != desired
    {
        let sref = socket2::SockRef::from(sock);
        crate::discovery::bind_ipv4_socket_to_interface(&sref, desired);
        *g = desired;
    }
}

fn route_wildcard_v6_socket_for_dest(
    sock: &UdpSocket,
    pinned_v6_if: &Mutex<Option<u32>>,
    dst_v6: std::net::Ipv6Addr,
) {
    let desired = if crate::discovery::is_global_unicast_ipv6(dst_v6) {
        crate::discovery::find_primary_physical_egress_v6_if_tun_active()
            .and_then(|(_, idx)| idx)
    } else {
        None
    };
    if let Ok(mut g) = pinned_v6_if.lock()
        && *g != desired
    {
        let sref = socket2::SockRef::from(sock);
        crate::discovery::bind_ipv6_socket_to_interface(&sref, desired);
        *g = desired;
    }
}

impl HostUdpMux {
    fn prepare_outbound_route(&self, dst: SocketAddr) {
        if !self.is_wildcard_listener {
            return;
        }
        match dst.ip() {
            std::net::IpAddr::V4(v4) => {
                route_wildcard_v4_socket_for_dest(&self.socket, &self.pinned_v4_if, v4);
            }
            std::net::IpAddr::V6(v6) => {
                if let Some(ref s6) = self.socket_v6 {
                    route_wildcard_v6_socket_for_dest(s6, &self.pinned_v6_if, v6);
                }
            }
        }
    }

    async fn send_datagram(&self, dgram: &[u8], addr: SocketAddr) -> std::io::Result<usize> {
        self.prepare_outbound_route(addr);
        let sock = if addr.is_ipv6() {
            self.socket_v6.as_ref().unwrap_or(&self.socket)
        } else {
            &self.socket
        };
        let res = match sock.try_send_to(dgram, addr) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => sock.send_to(dgram, addr).await,
            Err(e) => Err(e),
        };
        if let Ok(n) = res
            && n > 0
            && let Some(ref m) = self.relay_meter
        {
            m.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
        }
        res
    }

    pub fn bind_matching(tcp_bind_ip: std::net::IpAddr, preferred_port: u16) -> Option<Arc<Self>> {
        Self::bind_matching_with_streams(tcp_bind_ip, preferred_port).map(|(m, _)| m)
    }

    #[allow(clippy::type_complexity)]
    pub fn bind_matching_with_streams(
        tcp_bind_ip: std::net::IpAddr,
        preferred_port: u16,
    ) -> Option<(
        Arc<Self>,
        tokio::sync::mpsc::Receiver<(crate::udp_stream::UdpReliableStream, SocketAddr)>,
    )> {
        let std_sock = std::net::UdpSocket::bind((tcp_bind_ip, preferred_port))
            .or_else(|_| std::net::UdpSocket::bind((tcp_bind_ip, 0)))
            .ok()?;
        tune_udp_socket_buffers(&std_sock);
        let local_port = std_sock.local_addr().ok()?.port();
        std_sock.set_nonblocking(true).ok()?;
        let sock = Arc::new(UdpSocket::from_std(std_sock).ok()?);
        let socket_v6 = if tcp_bind_ip == std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) {
            bind_companion_ipv6_udp_socket(local_port)
        } else {
            None
        };
        let is_wildcard_listener = tcp_bind_ip.is_unspecified();
        let pinned_v4_if = Arc::new(Mutex::new(None));
        let pinned_v6_if = Arc::new(Mutex::new(None));
        let route_hook: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>> = if is_wildcard_listener {
            let s4_hook = Arc::clone(&sock);
            let s6_hook = socket_v6.clone();
            let p4_hook = Arc::clone(&pinned_v4_if);
            let p6_hook = Arc::clone(&pinned_v6_if);
            Some(Arc::new(move |dst: SocketAddr| match dst.ip() {
                std::net::IpAddr::V4(v4) => {
                    route_wildcard_v4_socket_for_dest(&s4_hook, &p4_hook, v4);
                }
                std::net::IpAddr::V6(v6) => {
                    if let Some(ref s6) = s6_hook {
                        route_wildcard_v6_socket_for_dest(s6, &p6_hook, v6);
                    }
                }
            }))
        } else {
            None
        };
        let (acceptor, accept_rx) =
            crate::udp_stream::HostUdpStreamAcceptor::new_with_route_hook(route_hook);
        let mux = Arc::new(Self {
            socket: sock,
            socket_v6,
            is_wildcard_listener,
            pinned_v4_if,
            pinned_v6_if,
            local_port,
            relay_info: None,
            relay_bind_target: None,
            relay_meter: None,
            sessions: Mutex::new(HashMap::new()),
            stream_acceptor: Some(acceptor),
            stun_waiters: Mutex::new(Vec::new()),
            cached_wan_udp: Mutex::new(None),
            wan_probe_singleflight: tokio::sync::Mutex::new(()),
        });
        Self::spawn_rx_loop_on_socket(&mux, Arc::clone(&mux.socket));
        if let Some(ref v6) = mux.socket_v6 {
            Self::spawn_rx_loop_on_socket(&mux, Arc::clone(v6));
        }
        if !tcp_bind_ip.is_loopback() {
            let lock = ACTIVE_HOST_UDP_MUX.get_or_init(|| std::sync::RwLock::new(None));
            if let Ok(mut g) = lock.write() {
                *g = Some(Arc::downgrade(&mux));
            }
            // Background NAT pinhole keepalive (every 22s) so the Host's STUN-mapped UDP port on
            // `HostUdpMux.socket` stays open across residential NATs with 30s UDP timeouts!
            let weak_ka = Arc::downgrade(&mux);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(22)).await;
                    let Some(live) = weak_ka.upgrade() else {
                        break;
                    };
                    let _ = live
                        .discover_live_wan_udp_addrs(true, Duration::from_millis(95))
                        .await;
                }
            });
        }
        Some((mux, accept_rx))
    }

    pub async fn discover_live_wan_udp_addrs(
        &self,
        force_fresh: bool,
        timeout: Duration,
    ) -> Vec<String> {
        self.discover_live_wan_udp_addrs_with_extra(force_fresh, None, timeout)
            .await
    }

    pub async fn discover_live_wan_udp_addrs_with_extra(
        &self,
        force_fresh: bool,
        extra_stun_server: Option<&str>,
        timeout: Duration,
    ) -> Vec<String> {
        let prof = crate::net_profile::active_network_profile();
        if (!prof.enable_stun_discovery && extra_stun_server.is_none())
            || !crate::preflight::execute_udp_preflight()
                .allows_punch_with_intranet(extra_stun_server.is_some())
        {
            return Vec::new();
        }

        let mut extra_resolved: Option<SocketAddr> = None;
        if let Some(ext) = extra_stun_server.map(str::trim).filter(|s| !s.is_empty()) {
            extra_resolved = crate::preflight::resolve_extra_stun_server_addr(ext).await;
        }
        let allow_loopback = extra_resolved.is_some_and(|sa| sa.ip().is_loopback());
        let allow_private_intranet = extra_resolved.is_some_and(|sa| match sa.ip() {
            std::net::IpAddr::V4(v4) => !crate::portmap::is_routable_wan_ipv4(v4),
            std::net::IpAddr::V6(_) => false,
        });
        let bypass_public_cache = allow_loopback || allow_private_intranet;

        let check_cached = |allow_fresh_forced: bool| -> Option<Vec<String>> {
            if bypass_public_cache {
                return None;
            }
            let g = self.cached_wan_udp.lock().ok()?;
            let (list, ts) = g.as_ref()?;
            let ttl = if list.is_empty() {
                Duration::from_secs(5)
            } else if allow_fresh_forced {
                Duration::from_secs(2)
            } else {
                Duration::from_secs(20)
            };
            (ts.elapsed() < ttl).then(|| list.clone())
        };
        if !force_fresh
            && let Some(cached) = check_cached(false)
        {
            return cached;
        }

        let _flight_guard = self.wan_probe_singleflight.lock().await;
        if let Some(cached) = check_cached(force_fresh) {
            return cached;
        }

        let mut stun_targets: Vec<SocketAddr> = Vec::new();
        if allow_loopback {
            if let Some(ext_sa) = extra_resolved {
                stun_targets.push(ext_sa);
            }
        } else {
            if let Some(ext_sa) = extra_resolved {
                stun_targets.push(ext_sa);
            }
            let mut candidate_hosts: Vec<String> = crate::preflight::registered_self_hosted_stun_servers();
            if prof.enable_stun_discovery {
                for s in prof.stun_servers.into_iter().take(4) {
                    if !candidate_hosts.contains(&s) {
                        candidate_hosts.push(s);
                    }
                }
            }
            for addr in crate::preflight::resolve_stun_server_addrs(&candidate_hosts)
                .await
                .into_iter()
                .take(4)
            {
                if !stun_targets.iter().any(|a| a.ip() == addr.ip()) {
                    stun_targets.push(addr);
                }
            }
        }
        if stun_targets.is_empty() {
            if !bypass_public_cache
                && let Ok(mut g) = self.cached_wan_udp.lock()
            {
                *g = Some((Vec::new(), Instant::now()));
            }
            return Vec::new();
        }

        let mut rx_chans = Vec::with_capacity(stun_targets.len());
        for target in &stun_targets {
            let txid: [u8; 12] = rand::random();
            let req = crate::preflight::build_stun_binding_request(&txid);
            let (tx, rx) = tokio::sync::oneshot::channel();
            if let Ok(mut w) = self.stun_waiters.lock() {
                if w.len() >= 32 {
                    w.remove(0);
                }
                w.push((txid, tx));
            }
            self.prepare_outbound_route(*target);
            if self.socket.send_to(&req, *target).await.is_ok() {
                rx_chans.push((txid, rx));
            }
        }

        let mut waiter_set = tokio::task::JoinSet::new();
        for (_, rx) in rx_chans {
            let wait_dur = timeout.clamp(Duration::from_millis(55), Duration::from_millis(250));
            waiter_set.spawn(async move { tokio::time::timeout(wait_dur, rx).await.ok()?.ok() });
        }
        let mut observed: Vec<SocketAddr> = Vec::new();
        while let Some(joined) = waiter_set.join_next().await {
            if let Ok(Some(mapped)) = joined
                && let std::net::IpAddr::V4(v4) = mapped.ip()
                && mapped.port() > 0
                && !crate::ws::is_fake_tun_ipv4(mapped.ip())
                && (crate::portmap::is_routable_wan_ipv4(v4)
                    || (allow_private_intranet && !v4.is_unspecified() && (!v4.is_loopback() || allow_loopback)))
            {
                observed.push(mapped);
            }
        }
        if let Ok(mut w) = self.stun_waiters.lock() {
            w.retain(|(_, tx)| !tx.is_closed());
        }
        if observed.is_empty() {
            if !bypass_public_cache
                && let Ok(mut g) = self.cached_wan_udp.lock()
            {
                *g = Some((Vec::new(), Instant::now()));
            }
            return Vec::new();
        }

        let mut out: Vec<String> = Vec::new();
        for addr in &observed {
            let u = format!("udp://{addr}");
            if !out.contains(&u) {
                out.push(u);
            }
        }
        // Sequential Port-Stride Prediction for predictable-stride Symmetric NATs:
        // When >= 2 distinct STUN servers observe the same public IPv4 with sequential port stride
        // `1 <= |delta| <= 16`, predict the next 2 external ports (`last + delta`, `last + 2*delta`)!
        if observed.len() >= 2 && observed[0].ip() == observed[1].ip() {
            let p0 = i32::from(observed[0].port());
            let p1 = i32::from(observed[1].port());
            let delta = p1 - p0;
            if delta != 0 && delta.abs() <= 16 {
                let ip = observed[1].ip();
                let base_p = i32::from(observed.last().unwrap().port());
                for step in [1i32, 2i32] {
                    let pred = base_p + delta * step;
                    if (1024..=65535).contains(&pred) {
                        let cand = format!("udp://{ip}:{pred}");
                        if !out.contains(&cand) {
                            out.push(cand);
                        }
                    }
                }
            }
        }

        if !bypass_public_cache
            && let Ok(mut g) = self.cached_wan_udp.lock()
        {
            *g = Some((out.clone(), Instant::now()));
        }
        out
    }

    pub fn punch_towards_peer_addrs(&self, peer_addrs: &[String]) {
        self.punch_towards_peer_addrs_with_options(peer_addrs, false);
    }

    pub fn punch_towards_peer_addrs_with_options(
        &self,
        peer_addrs: &[String],
        allow_loopback: bool,
    ) {
        let mut targets: Vec<SocketAddr> = Vec::new();
        for raw in peer_addrs.iter().take(12) {
            let stripped = raw.trim().strip_prefix("udp://").unwrap_or(raw.trim());
            let Ok(sa) = stripped.parse::<SocketAddr>() else {
                continue;
            };
            if sa.port() == 0 || (sa.ip().is_loopback() && !allow_loopback) {
                continue;
            }
            if !targets.contains(&sa) {
                targets.push(sa);
            }
            // Also probe immediate neighbor ports (`+1, -1, +2`) for sequential-stride Symmetric NAT peers!
            if let std::net::IpAddr::V4(v4) = sa.ip()
                && crate::portmap::is_routable_wan_ipv4(v4) {
                    for delta in [1i32, -1i32, 2i32, 3i32, 4i32] {
                        let p = i32::from(sa.port()) + delta;
                        if (1024..=65535).contains(&p) {
                            let neighbor = SocketAddr::new(std::net::IpAddr::V4(v4), p as u16);
                            if targets.len() < 24 && !targets.contains(&neighbor) {
                                targets.push(neighbor);
                            }
                        }
                    }
                }
        }
        if targets.is_empty() {
            return;
        }
        let sock4 = Arc::clone(&self.socket);
        let sock6 = self.socket_v6.clone();
        let is_wildcard = self.is_wildcard_listener;
        let pinned_v4 = Arc::clone(&self.pinned_v4_if);
        let pinned_v6 = Arc::clone(&self.pinned_v6_if);
        tokio::spawn(async move {
            let base_nonce = rand::random::<u64>();
            for (wave, delay_ms) in [0u64, 30, 75, 150, 280].into_iter().enumerate() {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let pkt = crate::udp_stream::build_hole_punch_probe(
                    base_nonce.wrapping_add(wave as u64),
                );
                for &dst in &targets {
                    match dst.ip() {
                        std::net::IpAddr::V6(v6) => {
                            if let Some(ref s6) = sock6 {
                                if is_wildcard {
                                    route_wildcard_v6_socket_for_dest(s6, &pinned_v6, v6);
                                }
                                let _ = s6.send_to(&pkt, dst).await;
                            }
                        }
                        std::net::IpAddr::V4(v4) => {
                            if is_wildcard {
                                route_wildcard_v4_socket_for_dest(&sock4, &pinned_v4, v4);
                            }
                            let _ = sock4.send_to(&pkt, dst).await;
                        }
                    }
                }
            }
        });
    }

    /// Creates an outbound UDP fast-path socket towards a `kuku-relay` server (`17690/udp`),
    /// allowing NAT-ed hosts and controllers to exchange ChaCha20-Poly1305 datagrams through the
    /// relay with zero TCP head-of-line blocking!
    pub fn connect_relay_outbound(relay_ws_url: &str) -> Option<Arc<Self>> {
        Self::connect_relay_outbound_with_caps(relay_ws_url, None)
    }

    /// Same as [`Self::connect_relay_outbound`], honoring `X-KuKu-Relay-Caps` (`supports_udp_fast`
    /// and explicit `udp_port`, e.g. `17690/udp` behind a `:443` `wss://` Caddy/Nginx proxy).
    pub fn connect_relay_outbound_with_caps(
        relay_ws_url: &str,
        relay_caps: Option<&kuku_proto::RelayTransportCapabilities>,
    ) -> Option<Arc<Self>> {
        if relay_caps.is_some_and(|c| !c.supports_udp_fast) {
            return None;
        }
        let (relay_sid, parsed_port, host_token) = parse_relay_ws_info(relay_ws_url)?;
        let relay_port = match relay_caps.and_then(|c| c.udp_port).filter(|&p| p > 0) {
            Some(explicit_udp_port) => explicit_udp_port,
            None => {
                // Built-in `KuKu Cloud` fallback (`/v1/relay/{sid}` behind `wss://...:443`) omits
                // `X-KuKu-Relay-Caps` and has no UDP listener on port 443; skip blackhole UDP bind.
                if relay_caps.is_none()
                    && relay_ws_url.trim().starts_with("wss://")
                    && parsed_port == 443
                {
                    return None;
                }
                parsed_port
            }
        };
        let relay_addr = resolve_udp_endpoint_addr(relay_ws_url, relay_port)?;
        let std_sock = if let std::net::IpAddr::V4(v4) = relay_addr.ip() {
            let phys_cand = crate::discovery::find_local_physical_lan_bind_v4(v4).or_else(|| {
                if crate::ws::is_public_unicast_ipv4(v4) {
                    crate::discovery::find_primary_physical_egress_v4_if_tun_active()
                } else {
                    None
                }
            });
            let built_phys = phys_cand.and_then(|(local_v4, if_idx)| {
                let s2 = socket2::Socket::new(
                    socket2::Domain::IPV4,
                    socket2::Type::DGRAM,
                    Some(socket2::Protocol::UDP),
                )
                .ok()?;
                let sref = socket2::SockRef::from(&s2);
                crate::discovery::bind_ipv4_socket_to_interface(&sref, if_idx);
                let bind_sa = SocketAddr::from((local_v4, 0));
                s2.bind(&bind_sa.into()).ok()?;
                Some(std::net::UdpSocket::from(s2))
            });
            match built_phys {
                Some(s) => s,
                None => std::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0))).ok()?,
            }
        } else {
            let built_phys_v6 = match relay_addr.ip() {
                std::net::IpAddr::V6(v6) if crate::discovery::is_global_unicast_ipv6(v6) => {
                    crate::discovery::find_primary_physical_egress_v6_if_tun_active().and_then(
                        |(local_v6, if_idx)| {
                            let s6 = socket2::Socket::new(
                                socket2::Domain::IPV6,
                                socket2::Type::DGRAM,
                                Some(socket2::Protocol::UDP),
                            )
                            .ok()?;
                            let sref = socket2::SockRef::from(&s6);
                            crate::discovery::bind_ipv6_socket_to_interface(&sref, if_idx);
                            let bind_sa = SocketAddr::from((local_v6, 0));
                            s6.bind(&bind_sa.into()).ok()?;
                            Some(std::net::UdpSocket::from(s6))
                        },
                    )
                }
                _ => None,
            };
            match built_phys_v6 {
                Some(s) => s,
                None => {
                    let bind_v6: SocketAddr = ([0u16; 8], 0).into();
                    std::net::UdpSocket::bind(bind_v6).ok()?
                }
            }
        };
        tune_udp_socket_buffers(&std_sock);
        let local_port = std_sock.local_addr().ok()?.port();
        std_sock.set_nonblocking(true).ok()?;
        let sock = UdpSocket::from_std(std_sock).ok()?;
        let host_mac = derive_relay_udp_bind_mac(true, &relay_sid, &host_token);
        let prebind_sid = derive_relay_udp_session_id(&relay_sid);
        let (base_sid, _) = kuku_proto::split_relay_substream_sid(&relay_sid);
        let relay_meter = crate::ws::lookup_relay_byte_meter(base_sid, "host");
        let mux = Arc::new(Self {
            socket: Arc::new(sock),
            socket_v6: None,
            is_wildcard_listener: false,
            pinned_v4_if: Arc::new(Mutex::new(None)),
            pinned_v6_if: Arc::new(Mutex::new(None)),
            local_port,
            relay_info: Some((relay_sid, relay_port)),
            relay_bind_target: Some((relay_addr, host_mac)),
            relay_meter,
            sessions: Mutex::new(HashMap::new()),
            stream_acceptor: None,
            stun_waiters: Mutex::new(Vec::new()),
            cached_wan_udp: Mutex::new(None),
            wan_probe_singleflight: tokio::sync::Mutex::new(()),
        });
        // Pre-bind `host_addr` on `kuku-relay` immediately (before `Hello` even arrives!) so the
        // controller's very first t=0ms `UDP_PKT_PROBE` is routed with zero race drop!
        let prebind_sock = Arc::clone(&mux.socket);
        let weak_mux = Arc::downgrade(&mux);
        tokio::spawn(async move {
            let mut seq = 1_000_000u64;
            for delay_ms in [0u64, 75, 200, 450] {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                if weak_mux.upgrade().is_none() {
                    return;
                }
                let pkt = build_relay_bind_datagram(true, prebind_sid, seq, &host_mac);
                seq = seq.wrapping_add(1);
                let _ = prebind_sock.send_to(&pkt, relay_addr).await;
            }
        });
        Self::spawn_rx_loop_on_socket(&mux, Arc::clone(&mux.socket));
        Some(mux)
    }

    fn spawn_rx_loop_on_socket(mux: &Arc<Self>, rx_sock: Arc<UdpSocket>) {
        let mux_rx = Arc::clone(mux);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let (mut n, mut peer) = match rx_sock.recv_from(&mut buf).await {
                    Ok(pair) => pair,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::ConnectionReset
                            || e.raw_os_error() == Some(10054) =>
                    {
                        continue;
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    }
                };
                for batch_i in 0..32usize {
                    if batch_i > 0 {
                        match rx_sock.try_recv_from(&mut buf) {
                            Ok((next_n, next_peer)) => {
                                n = next_n;
                                peer = next_peer;
                            }
                            Err(_) => break,
                        }
                    }
                    let pkt = &mut buf[..n];
                    // 1. Intercept RFC 5389 STUN Binding Success Responses on shared HostUdpMux socket
                    if pkt.len() >= 20
                        && pkt[0..2] == [0x01, 0x01]
                        && pkt[4..8] == [0x21, 0x12, 0xA4, 0x42]
                    {
                        if let Ok(txid) = <[u8; 12]>::try_from(&pkt[8..20]) {
                            let waiter_opt = mux_rx.stun_waiters.lock().ok().and_then(|mut w| {
                                let pos = w.iter().position(|(id, _)| *id == txid)?;
                                Some(w.remove(pos).1)
                            });
                            if let Some(tx) = waiter_opt
                                && let Some(mapped) =
                                    crate::preflight::parse_stun_binding_response(pkt, &txid)
                                {
                                    let _ = tx.send(mapped);
                                }
                        }
                        continue;
                    }
                    // 2. Dispatch NAT-traversed `UdpReliableStream` (`udp://`) & hole-punch datagrams
                    if pkt.len() >= 16
                        && pkt[0..2] == KRP_UDP_MAGIC
                        && crate::udp_stream::is_udp_stream_packet_kind(pkt[2])
                    {
                        if let Some(ref acc) = mux_rx.stream_acceptor {
                            mux_rx.prepare_outbound_route(peer);
                            acc.handle_datagram(pkt, peer, &rx_sock);
                        }
                        continue;
                    }
                    if pkt.len() >= 20
                        && pkt[0..2] == KRP_UDP_MAGIC
                        && pkt[2] == UDP_PKT_RELAY_BIND_ACK
                    {
                        continue;
                    }
                    let Some(sid) = peek_datagram_session_id(pkt) else {
                        continue;
                    };
                    let slot = mux_rx
                        .sessions
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&sid).cloned());
                    let Some(slot) = slot else {
                        continue;
                    };
                    let Some((kind, plain, wire_seq, is_newest_seq)) =
                        slot.cipher.open_datagram_in_place_detailed(DIR_CLIENT_TO_HOST, pkt)
                    else {
                        continue;
                    };
                    if let Some(ref m) = mux_rx.relay_meter {
                        m.rx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    let had_recent_flow = slot.has_recent_rx(Duration::from_millis(2500));
                    slot.record_authenticated_rx(peer, wire_seq, is_newest_seq);
                    match kind {
                        UDP_PKT_PROBE => {
                            if plain.len() >= 9 {
                                if plain[8] != 0 {
                                    slot.rx_confirmed.store(true, Ordering::Relaxed);
                                } else if is_newest_seq && !had_recent_flow {
                                    // Only clear `rx_confirmed` when the channel has genuinely stalled;
                                    // never tear down a live UDP stream on reordered or duplicate probes!
                                    slot.rx_confirmed.store(false, Ordering::Relaxed);
                                }
                            } else {
                                // Legacy 8-byte probe client
                                slot.rx_confirmed.store(true, Ordering::Relaxed);
                            }
                            if let Ok(ack) = slot
                                .cipher
                                .seal_datagram(UDP_PKT_PROBE_ACK, DIR_HOST_TO_CLIENT, plain)
                            {
                                mux_rx.prepare_outbound_route(peer);
                                if rx_sock.try_send_to(&ack, peer).is_err() {
                                    let _ = rx_sock.send_to(&ack, peer).await;
                                }
                            }
                        }
                        UDP_PKT_CTRL_INPUT => {
                            slot.rx_confirmed.store(true, Ordering::Relaxed);
                            let _ = slot.inbound_tx.send(plain.to_vec());
                        }
                        UDP_PKT_VIDEO_NACK => {
                            slot.rx_confirmed.store(true, Ordering::Relaxed);
                            if let Some((fseq, indices)) = decode_video_nack_payload(plain) {
                                let now = Instant::now();
                                let mut rtx_pkts: Vec<Vec<u8>> = Vec::with_capacity(indices.len());
                                if let Ok(mut cache) = slot.rtx_cache.lock() {
                                    for idx in indices {
                                        if let Some(frag_plain) = cache.fetch_for_rtx(fseq, idx, now)
                                            && let Ok(dgram) = slot.cipher.seal_datagram(
                                                UDP_PKT_VIDEO_RTX,
                                                DIR_HOST_TO_CLIENT,
                                                &frag_plain,
                                            ) {
                                                rtx_pkts.push(dgram);
                                            }
                                    }
                                }
                                if !rtx_pkts.is_empty() {
                                    mux_rx.prepare_outbound_route(peer);
                                }
                                for dgram in rtx_pkts {
                                    if rx_sock.try_send_to(&dgram, peer).is_err() {
                                        let _ = rx_sock.send_to(&dgram, peer).await;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        });
    }

    pub fn register_session(
        self: &Arc<Self>,
        key: &[u8; 32],
    ) -> Result<(HostUdpSessionHandle, mpsc::UnboundedReceiver<Vec<u8>>), String> {
        let cipher = Arc::new(KrpUdpCipher::new(key)?);
        let sid = cipher.session_id;
        let (tx, rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let slot = Arc::new(HostUdpSessionSlot {
            created_at: now,
            cipher,
            peer_addr: std::sync::RwLock::new(None),
            last_rx_elapsed_ns: AtomicU64::new(NEVER_SEEN_NS),
            max_rx_seq: AtomicU64::new(0),
            rx_confirmed: std::sync::atomic::AtomicBool::new(false),
            inbound_tx: tx,
            rtx_cache: Mutex::new(UdpRtxSentCache::new(now)),
            target_bps: std::sync::atomic::AtomicU32::new(12_000_000),
        });
        if let Ok(mut map) = self.sessions.lock() {
            if map.len() >= 128 {
                map.retain(|_, existing| !existing.inbound_tx.is_closed());
            }
            map.insert(sid, Arc::clone(&slot));
        }
        if let Some((relay_addr, host_mac)) = self.relay_bind_target {
            let sock = Arc::clone(&self.socket);
            let weak_slot: Weak<HostUdpSessionSlot> = Arc::downgrade(&slot);
            tokio::spawn(async move {
                let mut seq = 1u64;
                for fast_delay_ms in [0u64, 60, 180, 400] {
                    if fast_delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(fast_delay_ms)).await;
                    }
                    if weak_slot.upgrade().is_none() {
                        return;
                    }
                    let pkt = build_relay_bind_datagram(true, sid, seq, &host_mac);
                    seq = seq.wrapping_add(1);
                    let _ = sock.send_to(&pkt, relay_addr).await;
                }
                loop {
                    let Some(live) = weak_slot.upgrade() else {
                        break;
                    };
                    let active = live.active_peer_addr().is_some();
                    drop(live);
                    tokio::time::sleep(if active {
                        Duration::from_secs(8)
                    } else {
                        Duration::from_millis(650)
                    })
                    .await;
                    if weak_slot.upgrade().is_none() {
                        break;
                    }
                    let pkt = build_relay_bind_datagram(true, sid, seq, &host_mac);
                    seq = seq.wrapping_add(1);
                    let _ = sock.send_to(&pkt, relay_addr).await;
                }
            });
        }
        Ok((
            HostUdpSessionHandle {
                mux: Arc::clone(self),
                slot,
            },
            rx,
        ))
    }
}

pub fn seal_client_probe(cipher: &KrpUdpCipher, ts_ms: u64) -> Result<Vec<u8>, String> {
    cipher.seal_datagram(UDP_PKT_PROBE, DIR_CLIENT_TO_HOST, &ts_ms.to_le_bytes())
}

pub fn seal_client_probe_with_rx_state(
    cipher: &KrpUdpCipher,
    ts_ms: u64,
    rx_confirmed: bool,
) -> Result<Vec<u8>, String> {
    let mut plain = [0u8; 9];
    plain[0..8].copy_from_slice(&ts_ms.to_le_bytes());
    plain[8] = u8::from(rx_confirmed);
    cipher.seal_datagram(UDP_PKT_PROBE, DIR_CLIENT_TO_HOST, &plain)
}

pub fn seal_client_input_or_ack(cipher: &KrpUdpCipher, payload: &[u8]) -> Result<Vec<u8>, String> {
    cipher.seal_datagram(UDP_PKT_CTRL_INPUT, DIR_CLIENT_TO_HOST, payload)
}

/// Seals a compact selective fragment NACK (`[frame_seq(4B), count(1B), idx_0(2B), ...]`, max 8 indices).
pub fn seal_client_video_nack(
    cipher: &KrpUdpCipher,
    frame_seq: u32,
    missing_indices: &[u16],
) -> Result<Vec<u8>, String> {
    let count = missing_indices.len().min(8);
    if count == 0 {
        return Err("empty NACK index list".into());
    }
    let mut plain = Vec::with_capacity(5 + count * 2);
    plain.extend_from_slice(&frame_seq.to_le_bytes());
    plain.push(count as u8);
    for &idx in &missing_indices[..count] {
        plain.extend_from_slice(&idx.to_le_bytes());
    }
    cipher.seal_datagram(UDP_PKT_VIDEO_NACK, DIR_CLIENT_TO_HOST, &plain)
}

pub fn decode_video_nack_payload(plain: &[u8]) -> Option<(u32, Vec<u16>)> {
    if plain.len() < 7 {
        return None;
    }
    let frame_seq = u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]);
    let count = (plain[4] as usize).clamp(1, 8);
    if plain.len() < 5 + count * 2 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = 5 + i * 2;
        out.push(u16::from_le_bytes([plain[off], plain[off + 1]]));
    }
    Some((frame_seq, out))
}

pub fn open_host_datagram(cipher: &KrpUdpCipher, packet: &[u8]) -> Option<(u8, Vec<u8>)> {
    cipher.open_datagram(DIR_HOST_TO_CLIENT, packet)
}

pub fn open_host_datagram_in_place<'a>(
    cipher: &KrpUdpCipher,
    packet: &'a mut [u8],
) -> Option<(u8, &'a [u8])> {
    cipher.open_datagram_in_place(DIR_HOST_TO_CLIENT, packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn krp_udp_cipher_fragments_reassembles_and_blocks_replay_or_tamper() {
        let (key, _sid, hex) = generate_udp_session_key();
        let (parsed_key, _) = parse_udp_session_key(&hex).unwrap();
        let host_cipher = KrpUdpCipher::new(&key).unwrap();
        let client_cipher = KrpUdpCipher::new(&parsed_key).unwrap();

        // Multi-fragment video frame (~3.6 KB -> 4 MTU-safe datagrams)
        let orig_frame: Vec<u8> = (0..3600).map(|i| ((i * 7 + 13) & 0xff) as u8).collect();
        let mut dgrams = fragment_and_seal_video_frame(&host_cipher, 42, &orig_frame).unwrap();
        assert_eq!(dgrams.len(), 4);

        // Tampered datagram is rejected cleanly
        let mut tampered = dgrams[0].clone();
        let last_idx = tampered.len() - 1;
        tampered[last_idx] ^= 0x55;
        assert!(open_host_datagram(&client_cipher, &tampered).is_none());

        // Out-of-order delivery reassembles accurately without HOL stall
        dgrams.swap(1, 2);
        let mut reasm = UdpVideoReassembler::default();
        let now = Instant::now();
        let replay_copy = dgrams[0].clone();

        for (idx, dg) in dgrams.iter().enumerate() {
            let (kind, plain) = open_host_datagram(&client_cipher, dg).expect("decrypt valid dgram");
            assert_eq!(kind, UDP_PKT_VIDEO_FRAG);
            let (done, loss) = reasm.push_fragment(&plain, now);
            assert!(!loss);
            if idx < 3 {
                assert!(done.is_none());
            } else {
                assert_eq!(done.unwrap(), orig_frame);
            }
        }

        // Exact replay is rejected by sliding anti-replay bitmap
        assert!(open_host_datagram(&client_cipher, &replay_copy).is_none());
    }

    #[test]
    fn adaptive_fec_recovers_dropped_middle_or_trailing_fragment_in_zero_rtt_and_suppresses_when_clean() {
        let mut fec_ctrl = FecSuppressionController::default();
        assert_eq!(fec_ctrl.active_group_size(), 0);
        assert_eq!(fec_ctrl.last_reason(), FecSuppressionReason::SafeHeadroom);

        // Loss activates 1/6 parity, repeated/severe loss steps to 1/4 parity, clean streak suppresses back to 0!
        fec_ctrl.on_packet_loss(false);
        assert_eq!(fec_ctrl.active_group_size(), 6);
        fec_ctrl.on_packet_loss(true);
        assert_eq!(fec_ctrl.active_group_size(), 4);
        for _ in 0..56 {
            fec_ctrl.on_clean_delivery();
        }
        assert_eq!(fec_ctrl.active_group_size(), 0);
        assert_eq!(fec_ctrl.last_reason(), FecSuppressionReason::SafeHeadroom);

        // Build a 5-chunk frame with an uneven 317-byte trailing chunk (`4 * 1120 + 317 = 4797` bytes)
        // and group_size = 4 -> Group 0 covers [0,1,2,3] (+1 parity), chunk 4 is standalone.
        // Also test a 6-chunk frame (`5 * 1120 + 317 = 5917` bytes) with group_size = 4 where the
        // uneven trailing chunk 5 is LOST and recovered from Group 1 [4, 5] parity!
        let (key, _, _) = generate_udp_session_key();
        let host_cipher = KrpUdpCipher::new(&key).unwrap();
        let client_cipher = KrpUdpCipher::new(&key).unwrap();

        let orig_frame: Vec<u8> = (0..5917).map(|i| ((i * 31 + 17) & 0xff) as u8).collect();
        let dgrams =
            fragment_and_seal_video_frame_with_fec(&host_cipher, 77, &orig_frame, 4).unwrap();
        // 6 data chunks + 2 parity chunks (for [0..4] and [4..6]) = 8 datagrams
        assert_eq!(dgrams.len(), 8);

        // Drop data chunk #1 (middle of Group 0) AND data chunk #5 (uneven 317B tail of Group 1)!
        let mut reasm = UdpVideoReassembler::default();
        let now = Instant::now();
        let mut recovered_frame = None;
        let mut recovered_flag = false;
        for (idx, dg) in dgrams.iter().enumerate() {
            if idx == 1 || idx == 5 {
                continue; // Simulate 25% random UDP packet loss (1 lost per parity block)
            }
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, now);
            assert!(!out.loss_detected, "single-chunk-per-block loss must be masked by FEC");
            if out.fec_recovered {
                recovered_flag = true;
            }
            if let Some(done) = out.completed_frame {
                recovered_frame = Some(done);
            }
        }
        assert!(recovered_flag, "reassembler must report fec_recovered = true");
        assert_eq!(
            recovered_frame.expect("frame must complete with 2 lost chunks across 2 blocks"),
            orig_frame
        );
    }

    #[test]
    fn selective_nack_and_rtx_recover_missing_fragments_and_reject_stale_retransmits() {
        let (key, _, _) = generate_udp_session_key();
        let host_cipher = KrpUdpCipher::new(&key).unwrap();
        let client_cipher = KrpUdpCipher::new(&key).unwrap();

        // 5-chunk video frame (~5.2 KB) sent with FEC=0 (clean-link suppressed mode)
        let orig_frame: Vec<u8> = (0..5200).map(|i| ((i * 19 + 7) & 0xff) as u8).collect();
        let now = Instant::now();
        let mut rtx_cache = UdpRtxSentCache::new(now);
        rtx_cache.record_sent_frame(12, Arc::from(orig_frame.as_slice()), now);
        let dgrams = fragment_and_seal_video_frame_with_fec(&host_cipher, 12, &orig_frame, 0).unwrap();
        assert_eq!(dgrams.len(), 5);

        // Drop chunk #1; deliver chunks 0, 2, 3, 4 -> chunk #3 triggers selective NACK for #1!
        let mut reasm = UdpVideoReassembler::default();
        let mut requested_nacks: Vec<(u32, Vec<u16>)> = Vec::new();
        for (idx, dg) in dgrams.iter().enumerate() {
            if idx == 1 {
                continue;
            }
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, now);
            assert!(out.completed_frame.is_none());
            requested_nacks.extend(out.nack_requests);
        }
        assert_eq!(requested_nacks, vec![(12, vec![1])]);

        // Seal NACK on client -> decode on host -> fetch from RTX cache -> seal RTX -> complete frame!
        let nack_dgram = seal_client_video_nack(&client_cipher, 12, &[1]).unwrap();
        let (nack_kind, nack_plain) = host_cipher.open_datagram(DIR_CLIENT_TO_HOST, &nack_dgram).unwrap();
        assert_eq!(nack_kind, UDP_PKT_VIDEO_NACK);
        let (nack_seq, nack_idxs) = decode_video_nack_payload(&nack_plain).unwrap();
        assert_eq!((nack_seq, nack_idxs.as_slice()), (12, &[1u16][..]));

        let rtx_plain = rtx_cache
            .fetch_for_rtx(12, 1, now + Duration::from_millis(25))
            .expect("fresh fragment within 120ms and budget must be served");
        let rtx_dgram = host_cipher
            .seal_datagram(UDP_PKT_VIDEO_RTX, DIR_HOST_TO_CLIENT, &rtx_plain)
            .unwrap();
        let (rtx_kind, rtx_opened) = open_host_datagram(&client_cipher, &rtx_dgram).unwrap();
        assert_eq!(rtx_kind, UDP_PKT_VIDEO_RTX);
        let final_out = reasm.push_datagram(rtx_kind, &rtx_opened, now + Duration::from_millis(26));
        assert!(final_out.rtx_recovered);
        assert_eq!(final_out.completed_frame.unwrap(), orig_frame);

        // WAN RTT NACK (150ms <= 650ms) succeeds, whereas stale NACK (> 650ms) is rejected!
        assert!(
            rtx_cache
                .fetch_for_rtx(12, 0, now + Duration::from_millis(150))
                .is_some()
        );
        assert!(
            rtx_cache
                .fetch_for_rtx(12, 2, now + Duration::from_millis(700))
                .is_none()
        );
        assert_eq!(rtx_cache.late_rejected_count, 1);

        // Stateless Edge Echo response is strictly non-amplifying (28B <= 36B) and round-trips reflex IP:port
        let echo_req = build_edge_echo_request(0xDEAD_BEEF_CAFE_1234, 9876);
        assert_eq!(echo_req.len(), 36);
        let obs: SocketAddr = "198.51.100.44:61234".parse().unwrap();
        let echo_resp = build_edge_echo_response(&echo_req, obs).unwrap();
        assert_eq!(echo_resp.len(), 28);
        assert!(echo_resp.len() <= echo_req.len());
        let (ts, parsed_obs) = parse_edge_echo_response(&echo_resp, 0xDEAD_BEEF_CAFE_1234).unwrap();
        assert_eq!(ts, 9876);
        assert_eq!(parsed_obs, Some(obs));
    }

    #[test]
    fn tail_loss_probe_recovers_dropped_final_fragment_and_retries_lost_nack() {
        let (key, _, _) = generate_udp_session_key();
        let host_cipher = KrpUdpCipher::new(&key).unwrap();
        let client_cipher = KrpUdpCipher::new(&key).unwrap();

        // 4-chunk frame where ONLY the final trailing chunk (#3) is dropped by a router buffer tail-drop
        let orig_frame: Vec<u8> = (0..4000).map(|i| ((i * 31 + 11) & 0xff) as u8).collect();
        let t0 = Instant::now();
        let mut rtx_cache = UdpRtxSentCache::new(t0);
        rtx_cache.record_sent_frame(77, Arc::from(orig_frame.as_slice()), t0);
        let dgrams = fragment_and_seal_video_frame_with_fec(&host_cipher, 77, &orig_frame, 0).unwrap();
        assert_eq!(dgrams.len(), 4);

        let mut reasm = UdpVideoReassembler::default();
        for dg in &dgrams[..3] {
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, t0);
            assert!(out.completed_frame.is_none());
            assert!(
                out.nack_requests.is_empty(),
                "trailing chunk #3 has no higher-numbered sibling to trigger gap NACK"
            );
        }
        assert!(reasm.has_inflight());

        // Too early (5ms < 18ms TLP window at 36ms RTT): no premature NACK
        assert!(
            reasm
                .poll_tail_loss_nacks(t0 + Duration::from_millis(5), 36)
                .is_empty()
        );

        // At +20ms (>= 18ms TLP window): emits immediate Tail-Loss Probe NACK for chunk #3 without waiting for frame 78!
        let tlp1 = reasm.poll_tail_loss_nacks(t0 + Duration::from_millis(20), 36);
        assert_eq!(tlp1, vec![(77, vec![3])]);

        // If the first NACK datagram itself was lost on Wi-Fi, 2nd-chance retry fires after RTT (~36ms)
        assert!(
            reasm
                .poll_tail_loss_nacks(t0 + Duration::from_millis(35), 36)
                .is_empty()
        );
        let tlp2 = reasm.poll_tail_loss_nacks(t0 + Duration::from_millis(62), 36);
        assert_eq!(tlp2, vec![(77, vec![3])]);

        // Deliver RTX chunk #3 and verify zero-loss frame completion
        let rtx_plain = rtx_cache
            .fetch_for_rtx(77, 3, t0 + Duration::from_millis(65))
            .unwrap();
        let rtx_dgram = host_cipher
            .seal_datagram(UDP_PKT_VIDEO_RTX, DIR_HOST_TO_CLIENT, &rtx_plain)
            .unwrap();
        let (rtx_kind, rtx_opened) = open_host_datagram(&client_cipher, &rtx_dgram).unwrap();
        let done = reasm.push_datagram(rtx_kind, &rtx_opened, t0 + Duration::from_millis(66));
        assert!(done.rtx_recovered);
        assert_eq!(done.completed_frame.unwrap(), orig_frame);
        assert!(!reasm.has_inflight());
    }

    #[tokio::test]
    async fn one_way_udp_probe_never_activates_blackhole_until_rx_confirmed() {
        let mux = HostUdpMux::bind_matching(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0)
            .expect("bind loopback HostUdpMux");
        let (key, _, _) = generate_udp_session_key();
        let (handle, _urx) = mux.register_session(&key).expect("register_session");
        let client_cipher = KrpUdpCipher::new(&key).unwrap();
        let cli_sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let host_addr = SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            mux.local_port,
        );

        // 1. Client sends unconfirmed probe (`rx_confirmed = false`): Host MUST echo `PROBE_ACK`
        //    yet keep `handle.is_active() == false` so video never blackholes on asymmetric VPNs!
        let probe0 = seal_client_probe_with_rx_state(&client_cipher, 100, false).unwrap();
        cli_sock.send_to(&probe0, host_addr).await.unwrap();
        let mut ack_buf = [0u8; 256];
        let (n, _) = tokio::time::timeout(Duration::from_secs(1), cli_sock.recv_from(&mut ack_buf))
            .await
            .unwrap()
            .unwrap();
        let (kind, plain) = open_host_datagram(&client_cipher, &ack_buf[..n]).unwrap();
        assert_eq!(kind, UDP_PKT_PROBE_ACK);
        assert_eq!(u64::from_le_bytes(plain[..8].try_into().unwrap()), 100);
        assert!(
            !handle.is_active(),
            "one-way unconfirmed UDP probe must NOT hijack TCP video into a UDP blackhole"
        );

        // 2. Once Client confirms it received `PROBE_ACK` (`rx_confirmed = true`), Host activates UDP!
        let probe1 = seal_client_probe_with_rx_state(&client_cipher, 105, true).unwrap();
        cli_sock.send_to(&probe1, host_addr).await.unwrap();
        let (n2, _) = tokio::time::timeout(Duration::from_secs(1), cli_sock.recv_from(&mut ack_buf))
            .await
            .unwrap()
            .unwrap();
        let (kind2, _) = open_host_datagram(&client_cipher, &ack_buf[..n2]).unwrap();
        assert_eq!(kind2, UDP_PKT_PROBE_ACK);
        assert!(handle.is_active(), "bidirectional confirmation must activate HostUdpSessionHandle");
    }

    #[test]
    fn out_of_order_multichunk_wan_frames_complete_rtx_without_false_loss_or_pli() {
        let (key, _, _) = generate_udp_session_key();
        let host_cipher = KrpUdpCipher::new(&key).unwrap();
        let client_cipher = KrpUdpCipher::new(&key).unwrap();

        let t0 = Instant::now();
        let f100: Vec<u8> = (0..4200).map(|i| ((i * 13 + 3) & 0xff) as u8).collect();
        let f101: Vec<u8> = (0..3100).map(|i| ((i * 17 + 5) & 0xff) as u8).collect();
        let f102: Vec<u8> = (0..2100).map(|i| ((i * 23 + 9) & 0xff) as u8).collect();

        let mut rtx_cache = UdpRtxSentCache::new(t0);
        rtx_cache.record_sent_frame(100, Arc::from(f100.as_slice()), t0);
        let d100 = fragment_and_seal_video_frame_with_fec(&host_cipher, 100, &f100, 0).unwrap();
        let d101 = fragment_and_seal_video_frame_with_fec(&host_cipher, 101, &f101, 0).unwrap();
        let d102 = fragment_and_seal_video_frame_with_fec(&host_cipher, 102, &f102, 0).unwrap();
        assert_eq!(d100.len(), 4);
        assert_eq!(d101.len(), 3);
        assert_eq!(d102.len(), 2);

        let mut reasm = UdpVideoReassembler::default();
        // Deliver frame 100 missing chunk #1 -> emits NACK (100, [1])
        let mut nacks = Vec::new();
        for (idx, dg) in d100.iter().enumerate() {
            if idx == 1 {
                continue;
            }
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, t0);
            assert!(!out.loss_detected);
            nacks.extend(out.nack_requests);
        }
        assert_eq!(nacks, vec![(100, vec![1])]);

        // At +7ms and +14ms (144 FPS), multi-chunk frames 101 and 102 arrive intact BEFORE 35ms WAN RTX!
        let mut got101 = None;
        for dg in &d101 {
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, t0 + Duration::from_millis(7));
            assert!(!out.loss_detected, "young in-flight frame 100 must NOT be evicted by frame 101");
            if let Some(f) = out.completed_frame {
                got101 = Some(f);
            }
        }
        assert_eq!(got101.unwrap(), f101);

        let mut got102 = None;
        for dg in &d102 {
            let (kind, plain) = open_host_datagram(&client_cipher, dg).unwrap();
            let out = reasm.push_datagram(kind, &plain, t0 + Duration::from_millis(14));
            assert!(!out.loss_detected, "young in-flight frame 100 must NOT be evicted by frame 102");
            if let Some(f) = out.completed_frame {
                got102 = Some(f);
            }
        }
        assert_eq!(got102.unwrap(), f102);

        // At +35ms (1 WAN RTT), RTX chunk (100, #1) arrives and completes frame 100 cleanly!
        let rtx_plain = rtx_cache
            .fetch_for_rtx(100, 1, t0 + Duration::from_millis(34))
            .unwrap();
        let rtx_dg = host_cipher
            .seal_datagram(UDP_PKT_VIDEO_RTX, DIR_HOST_TO_CLIENT, &rtx_plain)
            .unwrap();
        let (rtx_kind, rtx_opened) = open_host_datagram(&client_cipher, &rtx_dg).unwrap();
        let done100 = reasm.push_datagram(rtx_kind, &rtx_opened, t0 + Duration::from_millis(35));
        assert!(done100.rtx_recovered);
        assert!(!done100.loss_detected);
        assert_eq!(done100.completed_frame.unwrap(), f100);
        assert_eq!(reasm.last_completed_seq, 102);
        assert!(!reasm.has_inflight());
    }

    #[tokio::test]
    async fn host_udp_mux_migrates_peer_addr_on_authenticated_monotonic_nat_rebind_with_zero_interruption() {
        let mux = HostUdpMux::bind_matching(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0)
            .expect("bind loopback HostUdpMux");
        let (key, _, _) = generate_udp_session_key();
        let (handle, mut inbound_rx) = mux.register_session(&key).expect("register_session");
        let client_cipher = KrpUdpCipher::new(&key).unwrap();
        let host_addr = SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            mux.local_port,
        );

        let sock_old = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr_old = sock_old.local_addr().unwrap();
        let sock_new = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr_new = sock_new.local_addr().unwrap();
        let sock_spoof = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();

        // 1. Activate session from `sock_old` (`seq = 1`).
        let p_init = seal_client_probe_with_rx_state(&client_cipher, 50, true).unwrap();
        sock_old.send_to(&p_init, host_addr).await.unwrap();
        let mut rx_buf = [0u8; 2048];
        let _ = tokio::time::timeout(Duration::from_secs(1), sock_old.recv_from(&mut rx_buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(handle.peer_addr(), Some(addr_old));
        assert!(handle.is_active());

        // Pre-seal `seq = 2` (simulating a delayed packet stuck on the old Wi-Fi queue) BEFORE
        // sealing `seq = 3` (which arrives first over the newly rebound cellular NAT mapping!).
        let delayed_old_pkt = seal_client_input_or_ack(&client_cipher, &[0x01, 0xAA]).unwrap();
        let migrated_new_pkt = seal_client_input_or_ack(&client_cipher, &[0x01, 0xBB]).unwrap();

        // 2. Forged/spoofed datagram from `sock_spoof` MUST be ignored without touching `peer_addr`.
        let mut forged = migrated_new_pkt.clone();
        let last = forged.len() - 1;
        forged[last] ^= 0xFF;
        sock_spoof.send_to(&forged, host_addr).await.unwrap();

        // 3. Authenticated datagram with monotonic `seq = 3 > max_rx_seq` from `sock_new` migrates
        //    `peer_addr` to `addr_new` atomically in 0ms!
        sock_new.send_to(&migrated_new_pkt, host_addr).await.unwrap();
        let got1 = tokio::time::timeout(Duration::from_secs(1), inbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got1, vec![0x01, 0xBB]);
        assert_eq!(handle.peer_addr(), Some(addr_new));
        assert!(handle.is_active());

        // 4. Late out-of-order `seq = 2 < max_rx_seq` arriving from `sock_old` is still delivered
        //    within the anti-replay window, yet MUST NOT roll `peer_addr` back to `addr_old`!
        sock_old.send_to(&delayed_old_pkt, host_addr).await.unwrap();
        let got2 = tokio::time::timeout(Duration::from_secs(1), inbound_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got2, vec![0x01, 0xAA]);
        assert_eq!(
            handle.peer_addr(),
            Some(addr_new),
            "out-of-order older packet from previous NAT port must never revert migrated peer_addr"
        );

        // 5. Non-stalled unconfirmed probe (`rx_confirmed = false`) while packets are actively
        //    flowing MUST NOT tear down the live UDP channel!
        let probe_unconfirmed = seal_client_probe_with_rx_state(&client_cipher, 90, false).unwrap();
        sock_new.send_to(&probe_unconfirmed, host_addr).await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(1), sock_new.recv_from(&mut rx_buf))
            .await
            .unwrap()
            .unwrap();
        assert!(
            handle.is_active(),
            "background unconfirmed probe on healthy active link must not disrupt KRP-UDP"
        );

        // 6. Subsequent video & audio frames flow straight to `sock_new` with 0ms interruption!
        assert!(handle.try_send_video_frame(1, &[0x10, 1, 2, 3, 4]).await);
        let (vn, _) = tokio::time::timeout(Duration::from_secs(1), sock_new.recv_from(&mut rx_buf))
            .await
            .unwrap()
            .unwrap();
        let (vkind, _) = open_host_datagram(&client_cipher, &rx_buf[..vn]).unwrap();
        assert_eq!(vkind, UDP_PKT_VIDEO_FRAG);

        assert!(handle.try_send_audio_frame(&[0x13, 9, 8, 7]).await);
        let (an, _) = tokio::time::timeout(Duration::from_secs(1), sock_new.recv_from(&mut rx_buf))
            .await
            .unwrap()
            .unwrap();
        let (akind, aplain) = open_host_datagram(&client_cipher, &rx_buf[..an]).unwrap();
        assert_eq!(akind, UDP_PKT_AUDIO_FRAME);
        assert_eq!(aplain, vec![0x13, 9, 8, 7]);
    }

    #[test]
    fn udp_fast_probe_coordinator_protects_live_channel_and_enforces_cooldown() {
        let mut coord =
            UdpFastProbeCoordinator::new(Duration::from_millis(2500), Duration::from_secs(4));
        let t0 = Instant::now();

        // Healthy active channel (`last_rx_age = 120ms < 2500ms`) refuses disruptive rebind
        assert!(!coord.try_begin_probe(true, Duration::from_millis(120), 0xAA01, t0));

        // Stalled or inactive channel starts probe; concurrent trigger while in-flight is deduplicated
        assert!(coord.try_begin_probe(false, Duration::from_secs(3), 0xAA01, t0));
        assert!(!coord.try_begin_probe(
            false,
            Duration::from_secs(3),
            0xAA01,
            t0 + Duration::from_millis(200),
        ));

        // Failed probe enters 4s cooldown unless OS route fingerprint changes
        coord.finish_probe(false, t0 + Duration::from_millis(300));
        assert!(!coord.try_begin_probe(
            false,
            Duration::from_secs(4),
            0xAA01,
            t0 + Duration::from_secs(2),
        ));
        assert!(
            coord.try_begin_probe(
                true,
                Duration::from_millis(50),
                0xBB02,
                t0 + Duration::from_secs(2),
            ),
            "OS NIC fingerprint transition must bypass cooldown immediately"
        );
        coord.finish_probe(true, t0 + Duration::from_millis(2100));
    }

    #[test]
    fn reassembler_accepts_restarted_sequence_after_background_pause_without_dropping_frames() {
        let mut reasm = UdpVideoReassembler::default();
        let t0 = Instant::now();

        let make_single_frag = |seq: u32, marker: u8| -> Vec<u8> {
            let mut plain = Vec::with_capacity(12);
            plain.extend_from_slice(&seq.to_le_bytes());
            plain.extend_from_slice(&0u16.to_le_bytes());
            plain.extend_from_slice(&1u16.to_le_bytes());
            plain.extend_from_slice(&[0xAA, 0xBB, marker, (seq & 0xFF) as u8]);
            plain
        };

        // 1. Advance active foreground stream to high sequence watermark `15_000`
        for seq in [14_998u32, 14_999, 15_000] {
            let pkt = make_single_frag(seq, 1);
            let out = reasm.push_datagram(UDP_PKT_VIDEO_FRAG, &pkt, t0);
            assert_eq!(
                out.completed_frame.as_deref(),
                Some(&[0xAA, 0xBB, 1, (seq & 0xFF) as u8][..])
            );
        }

        // Duplicate of `15_000` during active streaming is still dropped
        let dup = make_single_frag(15_000, 1);
        assert!(
            reasm
                .push_datagram(UDP_PKT_VIDEO_FRAG, &dup, t0 + Duration::from_millis(5))
                .completed_frame
                .is_none()
        );

        // 2. Host restarts stream sequence (`1, 2, 3`) after background UnsubscribeStream -> SubscribeStream
        //    (even before explicit `reset()`, sequence-restart detection MUST accept `seq = 1..=3`!)
        let t_resume = t0 + Duration::from_secs(120);
        for seq in [1u32, 2, 3] {
            let pkt = make_single_frag(seq, 2);
            let out = reasm.push_datagram(UDP_PKT_VIDEO_FRAG, &pkt, t_resume);
            assert_eq!(
                out.completed_frame.as_deref(),
                Some(&[0xAA, 0xBB, 2, seq as u8][..]),
                "restarted post-background sequence {seq} must never be dropped as duplicate of 15000"
            );
        }

        // 3. Explicit `reset()` also resets watermarks cleanly even from small sequences (`seq = 3 -> 1`)
        reasm.reset();
        let pkt1 = make_single_frag(1, 3);
        let out1 = reasm.push_datagram(
            UDP_PKT_VIDEO_FRAG,
            &pkt1,
            t_resume + Duration::from_millis(20),
        );
        assert_eq!(out1.completed_frame.as_deref(), Some(&[0xAA, 0xBB, 3, 1][..]));
    }
}
