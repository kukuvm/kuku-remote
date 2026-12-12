//! NAT-Traversed Reliable Ordered UDP Stream (`udp://host:port`, `WsStream::Udp`) + Shared-Socket
//! Demultiplexer (`ClientUdpSocketMux` & `HostUdpStreamAcceptor`).
//!
//! Enables 100% Direct P2P `KuKu Remote` sessions (KRP handshake, mandatory X25519 + ChaCha20-Poly1305
//! E2EE, RPCs, Terminal, MCP, AND zero-HOL `KRP-UDP` 144Hz H.264/HEVC video) across consumer/mobile
//! NAT routers that drop inbound TCP `SYN` while permitting UDP Cone / Port-Stride hole-punching!

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use rand::RngCore;
use ring::digest::{SHA256, digest};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::UdpSocket;
use tokio::sync::{Notify, mpsc};

use crate::udp_fast::KRP_UDP_MAGIC;

pub const UDP_PKT_STREAM_SYN: u8 = 0x10;
pub const UDP_PKT_STREAM_SYN_ACK: u8 = 0x11;
pub const UDP_PKT_STREAM_DATA: u8 = 0x12;
pub const UDP_PKT_STREAM_ACK: u8 = 0x13;
pub const UDP_PKT_STREAM_FIN: u8 = 0x14;
pub const UDP_PKT_HOLE_PUNCH: u8 = 0x15;

const DIR_C2H: u8 = 0;
const DIR_H2C: u8 = 1;

const SYN_WIRE_LEN: usize = 28;
const DATA_HDR_LEN: usize = 24;
const FIN_WIRE_LEN: usize = 16;
const MAX_SEG_PAYLOAD: usize = 1080;
const MAX_INBOUND_SEG_PAYLOAD: usize = MAX_SEG_PAYLOAD * 2;
const MAX_IN_FLIGHT_SEGS: usize = 64;
const MAX_TX_BUF_BYTES: usize = 512 * 1024;
const MAX_RX_BUF_BYTES: usize = 4 * 1024 * 1024;
const MAX_OOO_SEGS: usize = 96;
const MAX_HOST_UDP_STREAMS: usize = 64;
const IDLE_DEAD_TIMEOUT: Duration = Duration::from_secs(35);
const UNACKED_ABORT_TIMEOUT: Duration = Duration::from_secs(10);

#[inline]
fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

#[inline]
fn seq_le(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) <= 0
}

#[inline]
pub fn is_udp_stream_packet_kind(kind: u8) -> bool {
    matches!(
        kind,
        UDP_PKT_STREAM_SYN
            | UDP_PKT_STREAM_SYN_ACK
            | UDP_PKT_STREAM_DATA
            | UDP_PKT_STREAM_ACK
            | UDP_PKT_STREAM_FIN
            | UDP_PKT_HOLE_PUNCH
    )
}

/// Builds a 20-byte `UDP_PKT_HOLE_PUNCH` datagram (`[b'K', b'U', 0x15, 0, nonce(8B), pad(8B)]`)
/// sent from `HostUdpMux` or controller punch sockets to open stateful NAT firewall pinholes.
pub fn build_hole_punch_probe(nonce: u64) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    pkt[2] = UDP_PKT_HOLE_PUNCH;
    pkt[3] = 0;
    pkt[4..12].copy_from_slice(&nonce.to_le_bytes());
    pkt
}

/// Ephemeral pool of pre-punched controller UDP sockets keyed by peer `SocketAddr` (`TTL = 12s`).
/// When `cloud.rs` punches a NAT pinhole from `ctrl_punch_sock` towards `host_pub_ip:host_pub_port`
/// and then `KrpRemoteClient::connect("udp://host_pub_ip:host_pub_port")` dials, it claims that
/// exact `ctrl_punch_sock` so Port-Restricted / Symmetric NAT pinholes match 100% of the 4-tuple!
#[allow(clippy::type_complexity)]
static PUNCHED_CLIENT_SOCKETS: OnceLock<Mutex<Vec<(SocketAddr, Arc<UdpSocket>, Instant)>>> =
    OnceLock::new();

pub fn stash_punched_client_socket(peer: SocketAddr, sock: Arc<UdpSocket>) {
    let pool = PUNCHED_CLIENT_SOCKETS.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut g) = pool.lock() {
        g.retain(|(p, _, ts)| *p != peer && ts.elapsed() < Duration::from_secs(12));
        if g.len() >= 32 {
            g.remove(0);
        }
        g.push((peer, sock, Instant::now()));
    }
}

pub fn take_punched_client_socket(peer: SocketAddr) -> Option<Arc<UdpSocket>> {
    let pool = PUNCHED_CLIENT_SOCKETS.get()?;
    let mut g = pool.lock().ok()?;
    g.retain(|(_, _, ts)| ts.elapsed() < Duration::from_secs(12));
    let pos = g
        .iter()
        .position(|(p, _, _)| *p == peer)
        .or_else(|| g.iter().position(|(p, _, _)| p.ip() == peer.ip()))?;
    let taken = g.remove(pos).1;
    // Never hand the same underlying kernel UDP socket to two concurrent stream dialers
    // (e.g. primary STUN port + stride prediction), preventing a secondary task from overwriting
    // `UdpSocket::connect(peer_addr)` on the primary task's live socket.
    g.retain(|(_, s, _)| !Arc::ptr_eq(s, &taken));
    Some(taken)
}

/// Shared UDP socket demultiplexer for a `udp://` client session: routes `0x10..=0x14` stream
/// packets to `UdpReliableStream` AND `0x01..=0x0B` `KRP-UDP` media/input/probe datagrams to
/// `KrpRemoteClient`'s zero-HOL fast-path over the **exact same NAT-punched UDP 4-tuple**!
pub struct SharedClientUdpTransport {
    pub socket: Arc<UdpSocket>,
    pub peer_addr: SocketAddr,
    fast_rx: Mutex<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl SharedClientUdpTransport {
    pub fn take_fast_rx(&self) -> Option<mpsc::UnboundedReceiver<Vec<u8>>> {
        self.fast_rx.lock().ok()?.take()
    }
}

struct StreamIoShared {
    rx_buf: VecDeque<u8>,
    tx_buf: VecDeque<u8>,
    peer_eof: bool,
    local_fin: bool,
    closed: bool,
    error: Option<String>,
    read_waker: Option<Waker>,
    write_waker: Option<Waker>,
}

impl StreamIoShared {
    fn new() -> Self {
        Self {
            rx_buf: VecDeque::with_capacity(16 * 1024),
            tx_buf: VecDeque::with_capacity(16 * 1024),
            peer_eof: false,
            local_fin: false,
            closed: false,
            error: None,
            read_waker: None,
            write_waker: None,
        }
    }

    fn wake_all(&mut self) {
        if let Some(w) = self.read_waker.take() {
            w.wake();
        }
        if let Some(w) = self.write_waker.take() {
            w.wake();
        }
    }
}

/// In-order reliable byte stream multiplexed over a single UDP port (`AsyncRead + AsyncWrite`).
pub struct UdpReliableStream {
    io: Arc<Mutex<StreamIoShared>>,
    driver_wake: Arc<Notify>,
    pub peer_addr: SocketAddr,
    shared_client_udp: Option<Arc<SharedClientUdpTransport>>,
}

impl UdpReliableStream {
    pub fn shared_client_udp(&self) -> Option<Arc<SharedClientUdpTransport>> {
        self.shared_client_udp.as_ref().map(Arc::clone)
    }
}

impl Drop for UdpReliableStream {
    fn drop(&mut self) {
        if let Ok(mut g) = self.io.lock() {
            g.local_fin = true;
            g.closed = true;
        }
        self.driver_wake.notify_waiters();
    }
}

impl AsyncRead for UdpReliableStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let Ok(mut g) = self.io.lock() else {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "UDP stream lock poisoned")));
        };
        if !g.rx_buf.is_empty() {
            let n = buf.remaining().min(g.rx_buf.len());
            let (s1, s2) = g.rx_buf.as_slices();
            if n <= s1.len() {
                buf.put_slice(&s1[..n]);
            } else {
                buf.put_slice(s1);
                buf.put_slice(&s2[..n - s1.len()]);
            }
            g.rx_buf.drain(..n);
            return Poll::Ready(Ok(()));
        }
        if let Some(ref msg) = g.error {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionReset, msg.clone())));
        }
        if g.peer_eof || g.closed {
            return Poll::Ready(Ok(()));
        }
        g.read_waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl AsyncWrite for UdpReliableStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let Ok(mut g) = self.io.lock() else {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "UDP stream lock poisoned")));
        };
        if let Some(ref msg) = g.error {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionReset, msg.clone())));
        }
        if g.closed || g.local_fin {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "UDP stream closed")));
        }
        if g.tx_buf.len() >= MAX_TX_BUF_BYTES {
            g.write_waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let room = (MAX_TX_BUF_BYTES - g.tx_buf.len()).min(data.len());
        g.tx_buf.extend(&data[..room]);
        drop(g);
        self.driver_wake.notify_one();
        Poll::Ready(Ok(room))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.driver_wake.notify_one();
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Ok(mut g) = self.io.lock() {
            g.local_fin = true;
        }
        self.driver_wake.notify_one();
        Poll::Ready(Ok(()))
    }
}

struct SentSeg {
    seq: u32,
    payload: Vec<u8>,
    first_sent_at: Instant,
    last_sent_at: Instant,
    retries: u8,
    sacked: bool,
    sacked_after_count: u8,
}

#[derive(Debug)]
enum InboundSegEvent {
    Data {
        seq: u32,
        ack: u32,
        sack_bits: u32,
        payload: Vec<u8>,
    },
    Ack {
        ack: u32,
        sack_bits: u32,
    },
    Fin {
        fin_seq: u32,
    },
}

fn encode_syn_packet(conn_id: u64, cookie: Option<&[u8; 12]>) -> [u8; SYN_WIRE_LEN] {
    let mut out = [0u8; SYN_WIRE_LEN];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_STREAM_SYN;
    out[3] = DIR_C2H;
    out[4..12].copy_from_slice(&conn_id.to_le_bytes());
    if let Some(c) = cookie {
        out[12] = 12;
        out[16..28].copy_from_slice(c);
    }
    out
}

fn encode_syn_ack_packet(conn_id: u64, established: bool, cookie: &[u8; 12]) -> [u8; SYN_WIRE_LEN] {
    let mut out = [0u8; SYN_WIRE_LEN];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_STREAM_SYN_ACK;
    out[3] = DIR_H2C;
    out[4..12].copy_from_slice(&conn_id.to_le_bytes());
    out[12] = if established { 2 } else { 1 };
    out[16..28].copy_from_slice(cookie);
    out
}

fn encode_data_packet(
    dir: u8,
    conn_id: u64,
    seq: u32,
    ack: u32,
    sack_bits: u32,
    payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(DATA_HDR_LEN + payload.len());
    out.extend_from_slice(&KRP_UDP_MAGIC);
    out.push(UDP_PKT_STREAM_DATA);
    out.push(dir);
    out.extend_from_slice(&conn_id.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&ack.to_le_bytes());
    out.extend_from_slice(&sack_bits.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn encode_ack_packet(dir: u8, conn_id: u64, seq: u32, ack: u32, sack_bits: u32) -> [u8; DATA_HDR_LEN] {
    let mut out = [0u8; DATA_HDR_LEN];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_STREAM_ACK;
    out[3] = dir;
    out[4..12].copy_from_slice(&conn_id.to_le_bytes());
    out[12..16].copy_from_slice(&seq.to_le_bytes());
    out[16..20].copy_from_slice(&ack.to_le_bytes());
    out[20..24].copy_from_slice(&sack_bits.to_le_bytes());
    out
}

fn encode_fin_packet(dir: u8, conn_id: u64, fin_seq: u32) -> [u8; FIN_WIRE_LEN] {
    let mut out = [0u8; FIN_WIRE_LEN];
    out[0..2].copy_from_slice(&KRP_UDP_MAGIC);
    out[2] = UDP_PKT_STREAM_FIN;
    out[3] = dir;
    out[4..12].copy_from_slice(&conn_id.to_le_bytes());
    out[12..16].copy_from_slice(&fin_seq.to_le_bytes());
    out
}

fn parse_inbound_seg_event(pkt: &[u8], expected_dir: u8, expected_conn_id: u64) -> Option<InboundSegEvent> {
    if pkt.len() < FIN_WIRE_LEN || pkt[0..2] != KRP_UDP_MAGIC || pkt[3] != expected_dir {
        return None;
    }
    let cid = u64::from_le_bytes(pkt[4..12].try_into().ok()?);
    if cid != expected_conn_id {
        return None;
    }
    match pkt[2] {
        UDP_PKT_STREAM_DATA
            if pkt.len() > DATA_HDR_LEN
                && pkt.len() - DATA_HDR_LEN <= MAX_INBOUND_SEG_PAYLOAD =>
        {
            let seq = u32::from_le_bytes(pkt[12..16].try_into().ok()?);
            let ack = u32::from_le_bytes(pkt[16..20].try_into().ok()?);
            let sack_bits = u32::from_le_bytes(pkt[20..24].try_into().ok()?);
            Some(InboundSegEvent::Data {
                seq,
                ack,
                sack_bits,
                payload: pkt[DATA_HDR_LEN..].to_vec(),
            })
        }
        UDP_PKT_STREAM_ACK if pkt.len() >= DATA_HDR_LEN => {
            let ack = u32::from_le_bytes(pkt[16..20].try_into().ok()?);
            let sack_bits = u32::from_le_bytes(pkt[20..24].try_into().ok()?);
            Some(InboundSegEvent::Ack { ack, sack_bits })
        }
        UDP_PKT_STREAM_FIN => {
            let fin_seq = u32::from_le_bytes(pkt[12..16].try_into().ok()?);
            Some(InboundSegEvent::Fin { fin_seq })
        }
        _ => None,
    }
}

fn compute_sack_bits(rcv_nxt: u32, ooo: &BTreeMap<u32, Vec<u8>>) -> u32 {
    let mut bits = 0u32;
    for b in 0..32u32 {
        let target = rcv_nxt.wrapping_add(1 + b);
        if ooo.contains_key(&target) {
            bits |= 1u32 << b;
        }
    }
    bits
}

#[allow(clippy::too_many_arguments)]
fn spawn_stream_driver(
    conn_id: u64,
    outbound_dir: u8,
    is_connected_sock: bool,
    sock: Arc<UdpSocket>,
    peer_state: Arc<Mutex<SocketAddr>>,
    route_hook: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
    io: Arc<Mutex<StreamIoShared>>,
    driver_wake: Arc<Notify>,
    mut pkt_rx: mpsc::UnboundedReceiver<(SocketAddr, InboundSegEvent)>,
    on_done: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    tokio::spawn(async move {
        let mut snd_nxt: u32 = 0;
        let mut rcv_nxt: u32 = 0;
        let mut peer_fin_seq: Option<u32> = None;
        let mut fin_sent = false;
        let mut unacked: VecDeque<SentSeg> = VecDeque::with_capacity(MAX_IN_FLIGHT_SEGS);
        let mut ooo: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        const FAST_RTO_TICK: Duration = Duration::from_millis(20);
        const IDLE_KEEPALIVE_TICK: Duration = Duration::from_millis(5_000);

        let mut last_rx_at = Instant::now();
        let mut last_tx_at = Instant::now();
        let mut dirty_ack = false;
        let mut was_fast_tick = false;
        let mut timer_fired = false;
        let mut next_timer_at = tokio::time::Instant::now() + IDLE_KEEPALIVE_TICK;
        let timer = tokio::time::sleep_until(next_timer_at);
        tokio::pin!(timer);

        let send_raw = |bytes: &[u8], peer_st: &Mutex<SocketAddr>| {
            if is_connected_sock {
                let _ = sock.try_send(bytes);
            } else if let Ok(g) = peer_st.lock() {
                let dst = *g;
                drop(g);
                if let Some(ref hook) = route_hook {
                    hook(dst);
                }
                if sock.try_send_to(bytes, dst).is_err() {
                    let _ = sock.try_send(bytes);
                }
            }
        };

        let apply_ack = |ack: u32,
                         sack_bits: u32,
                         snd_nxt_cur: u32,
                         unacked: &mut VecDeque<SentSeg>,
                         rcv_nxt: u32,
                         ooo: &BTreeMap<u32, Vec<u8>>| {
            // Reject bogus future ACKs beyond `snd_nxt_cur` in RFC 1982 serial space.
            if !seq_le(ack, snd_nxt_cur) {
                return;
            }
            while let Some(front) = unacked.front() {
                if seq_lt(front.seq, ack) {
                    unacked.pop_front();
                } else {
                    break;
                }
            }
            let mut highest_sacked: Option<u32> = None;
            for seg in unacked.iter_mut() {
                let delta = seg.seq.wrapping_sub(ack);
                if (1..=32).contains(&delta) && (sack_bits & (1u32 << (delta - 1))) != 0 {
                    seg.sacked = true;
                    highest_sacked = Some(match highest_sacked {
                        Some(h) if seq_lt(seg.seq, h) => h,
                        _ => seg.seq,
                    });
                }
            }
            if let Some(hi) = highest_sacked {
                let now = Instant::now();
                for seg in unacked.iter_mut() {
                    if !seg.sacked && seq_lt(seg.seq, hi) {
                        seg.sacked_after_count = seg.sacked_after_count.saturating_add(1);
                        if seg.sacked_after_count >= 2
                            && now.saturating_duration_since(seg.last_sent_at)
                                >= Duration::from_millis(12)
                        {
                            let dgram = encode_data_packet(
                                outbound_dir,
                                conn_id,
                                seg.seq,
                                rcv_nxt,
                                compute_sack_bits(rcv_nxt, ooo),
                                &seg.payload,
                            );
                            send_raw(&dgram, &peer_state);
                            seg.last_sent_at = now;
                            seg.sacked_after_count = 0;
                        }
                    }
                }
            }
        };

        let mut fail_reason: Option<String> = None;
        loop {
            // 1. Drain outbound write buffer into MTU-safe segments within window
            {
                let mut woke_writer = false;
                if let Ok(mut g) = io.lock() {
                    while unacked.len() < MAX_IN_FLIGHT_SEGS && !g.tx_buf.is_empty() {
                        let take_n = g.tx_buf.len().min(MAX_SEG_PAYLOAD);
                        let payload: Vec<u8> = g.tx_buf.drain(..take_n).collect();
                        woke_writer = true;
                        let seq = snd_nxt;
                        snd_nxt = snd_nxt.wrapping_add(1);
                        let now = Instant::now();
                        let sack = compute_sack_bits(rcv_nxt, &ooo);
                        let dgram = encode_data_packet(outbound_dir, conn_id, seq, rcv_nxt, sack, &payload);
                        send_raw(&dgram, &peer_state);
                        last_tx_at = now;
                        dirty_ack = false;
                        unacked.push_back(SentSeg {
                            seq,
                            payload,
                            first_sent_at: now,
                            last_sent_at: now,
                            retries: 0,
                            sacked: false,
                            sacked_after_count: 0,
                        });
                    }
                    if woke_writer
                        && let Some(w) = g.write_waker.take() {
                            w.wake();
                        }
                    if g.local_fin && g.tx_buf.is_empty() && unacked.is_empty() && !fin_sent {
                        fin_sent = true;
                        let fin_pkt = encode_fin_packet(outbound_dir, conn_id, snd_nxt);
                        send_raw(&fin_pkt, &peer_state);
                    }
                    if g.closed && g.tx_buf.is_empty() {
                        if !fin_sent {
                            let fin_pkt = encode_fin_packet(outbound_dir, conn_id, snd_nxt);
                            send_raw(&fin_pkt, &peer_state);
                        }
                        break;
                    }
                }
            }

            if dirty_ack {
                dirty_ack = false;
                let sack = compute_sack_bits(rcv_nxt, &ooo);
                let ack_pkt = encode_ack_packet(outbound_dir, conn_id, snd_nxt, rcv_nxt, sack);
                send_raw(&ack_pkt, &peer_state);
                last_tx_at = Instant::now();
            }

            if fin_sent && unacked.is_empty() && peer_fin_seq.is_some_and(|fs| seq_le(fs, rcv_nxt)) {
                break;
            }

            let now_tok = tokio::time::Instant::now();
            let needs_fast_tick = !unacked.is_empty() || dirty_ack;
            if timer_fired || now_tok >= next_timer_at {
                timer_fired = false;
                let now = Instant::now();
                if now.saturating_duration_since(last_rx_at) >= IDLE_DEAD_TIMEOUT {
                    fail_reason = Some("UDP reliable stream timed out".into());
                    break;
                }
                // Retransmit un-SACKed segments past adaptive RTO (`32ms * 2^retries`, capped at 360ms)
                let mut aborted = false;
                let sack = compute_sack_bits(rcv_nxt, &ooo);
                for seg in &mut unacked {
                    if seg.sacked {
                        continue;
                    }
                    if now.saturating_duration_since(seg.first_sent_at) >= UNACKED_ABORT_TIMEOUT {
                        aborted = true;
                        break;
                    }
                    let shift = seg.retries.min(4);
                    let rto_ms = (32u64 << shift).min(360);
                    if now.saturating_duration_since(seg.last_sent_at)
                        >= Duration::from_millis(rto_ms)
                    {
                        let dgram = encode_data_packet(
                            outbound_dir,
                            conn_id,
                            seg.seq,
                            rcv_nxt,
                            sack,
                            &seg.payload,
                        );
                        send_raw(&dgram, &peer_state);
                        seg.last_sent_at = now;
                        seg.retries = seg.retries.saturating_add(1);
                        last_tx_at = now;
                    }
                }
                if aborted {
                    fail_reason = Some("UDP reliable stream retransmit limit exceeded".into());
                    break;
                }
                // Keep NAT pinhole warm every 8s when idle
                if now.saturating_duration_since(last_tx_at) >= Duration::from_secs(8) {
                    let ka = encode_ack_packet(outbound_dir, conn_id, snd_nxt, rcv_nxt, sack);
                    send_raw(&ka, &peer_state);
                    last_tx_at = now;
                }
                let period = if needs_fast_tick {
                    FAST_RTO_TICK
                } else {
                    IDLE_KEEPALIVE_TICK
                };
                next_timer_at = now_tok + period;
                was_fast_tick = needs_fast_tick;
                timer.as_mut().reset(next_timer_at);
            } else if needs_fast_tick
                && (!was_fast_tick || next_timer_at > now_tok + FAST_RTO_TICK)
            {
                next_timer_at = now_tok + FAST_RTO_TICK;
                was_fast_tick = true;
                timer.as_mut().reset(next_timer_at);
            } else if !needs_fast_tick && was_fast_tick {
                next_timer_at = now_tok + IDLE_KEEPALIVE_TICK;
                was_fast_tick = false;
                timer.as_mut().reset(next_timer_at);
            }

            tokio::select! {
                biased;
                ev_opt = pkt_rx.recv() => {
                    let Some((src_peer, ev)) = ev_opt else {
                        break;
                    };
                    last_rx_at = Instant::now();
                    match ev {
                        InboundSegEvent::Ack { ack, sack_bits } => {
                            if seq_le(ack, snd_nxt) && !is_connected_sock
                                && let Ok(mut p) = peer_state.lock()
                            {
                                *p = src_peer;
                            }
                            apply_ack(ack, sack_bits, snd_nxt, &mut unacked, rcv_nxt, &ooo);
                        }
                        InboundSegEvent::Data { seq, ack, sack_bits, payload } => {
                            apply_ack(ack, sack_bits, snd_nxt, &mut unacked, rcv_nxt, &ooo);
                            dirty_ack = true;
                            if seq == rcv_nxt {
                                if !is_connected_sock
                                    && let Ok(mut p) = peer_state.lock()
                                {
                                    *p = src_peer;
                                }
                                if let Ok(mut g) = io.lock()
                                    && g.rx_buf.len().saturating_add(payload.len()) <= MAX_RX_BUF_BYTES
                                {
                                    rcv_nxt = rcv_nxt.wrapping_add(1);
                                    g.rx_buf.extend(&payload);
                                    while let Some(peek_len) = ooo.get(&rcv_nxt).map(Vec::len) {
                                        if g.rx_buf.len().saturating_add(peek_len) > MAX_RX_BUF_BYTES {
                                            break;
                                        }
                                        if let Some(next_chunk) = ooo.remove(&rcv_nxt) {
                                            g.rx_buf.extend(&next_chunk);
                                            rcv_nxt = rcv_nxt.wrapping_add(1);
                                        }
                                    }
                                    if peer_fin_seq.is_some_and(|fs| seq_le(fs, rcv_nxt)) {
                                        g.peer_eof = true;
                                    }
                                    if let Some(w) = g.read_waker.take() {
                                        w.wake();
                                    }
                                }
                            } else {
                                let ahead = seq.wrapping_sub(rcv_nxt);
                                if (1..=(MAX_OOO_SEGS as u32)).contains(&ahead)
                                    && ooo.len() < MAX_OOO_SEGS
                                {
                                    if !is_connected_sock
                                        && let Ok(mut p) = peer_state.lock()
                                    {
                                        *p = src_peer;
                                    }
                                    ooo.entry(seq).or_insert(payload);
                                }
                            }
                        }
                        InboundSegEvent::Fin { fin_seq } => {
                            peer_fin_seq = Some(fin_seq);
                            dirty_ack = true;
                            if seq_le(fin_seq, rcv_nxt)
                                && let Ok(mut g) = io.lock() {
                                    g.peer_eof = true;
                                    if let Some(w) = g.read_waker.take() {
                                        w.wake();
                                    }
                                }
                        }
                    }
                }
                _ = driver_wake.notified() => {}
                _ = &mut timer => {
                    timer_fired = true;
                }
            }
        }

        if let Ok(mut g) = io.lock() {
            g.peer_eof = true;
            if let Some(err) = fail_reason {
                g.error = Some(err);
            }
            g.wake_all();
        }
        if let Some(done_cb) = on_done {
            done_cb();
        }
    });
}

struct HostActiveStreamSlot {
    tx: mpsc::UnboundedSender<(SocketAddr, InboundSegEvent)>,
}

/// Host-side stateless-cookie-guarded `UdpReliableStream` acceptor attached to `HostUdpMux`.
pub struct HostUdpStreamAcceptor {
    cookie_secret: [u8; 32],
    streams: Arc<Mutex<HashMap<u64, HostActiveStreamSlot>>>,
    accept_tx: mpsc::Sender<(UdpReliableStream, SocketAddr)>,
    route_hook: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
}

impl HostUdpStreamAcceptor {
    pub fn new() -> (Arc<Self>, mpsc::Receiver<(UdpReliableStream, SocketAddr)>) {
        Self::new_with_route_hook(None)
    }

    pub fn new_with_route_hook(
        route_hook: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
    ) -> (Arc<Self>, mpsc::Receiver<(UdpReliableStream, SocketAddr)>) {
        let mut secret = [0u8; 32];
        rand::rng().fill_bytes(&mut secret);
        let (accept_tx, accept_rx) = mpsc::channel(64);
        (
            Arc::new(Self {
                cookie_secret: secret,
                streams: Arc::new(Mutex::new(HashMap::new())),
                accept_tx,
                route_hook,
            }),
            accept_rx,
        )
    }

    fn compute_syn_cookie(&self, peer: SocketAddr, conn_id: u64) -> [u8; 12] {
        let mut msg = Vec::with_capacity(64);
        msg.extend_from_slice(&self.cookie_secret);
        msg.extend_from_slice(&conn_id.to_le_bytes());
        msg.extend_from_slice(&peer.port().to_le_bytes());
        match peer.ip() {
            std::net::IpAddr::V4(v4) => msg.extend_from_slice(&v4.octets()),
            std::net::IpAddr::V6(v6) => msg.extend_from_slice(&v6.octets()),
        }
        let d = digest(&SHA256, &msg);
        d.as_ref()[0..12].try_into().unwrap()
    }

    pub fn handle_datagram(self: &Arc<Self>, pkt: &[u8], peer: SocketAddr, rx_sock: &Arc<UdpSocket>) {
        if pkt.len() < FIN_WIRE_LEN || pkt[0..2] != KRP_UDP_MAGIC {
            return;
        }
        let kind = pkt[2];
        if kind == UDP_PKT_HOLE_PUNCH {
            return;
        }
        if kind == UDP_PKT_STREAM_SYN {
            if pkt.len() < SYN_WIRE_LEN || pkt[3] != DIR_C2H {
                return;
            }
            let Ok(cid_bytes) = <[u8; 8]>::try_from(&pkt[4..12]) else {
                return;
            };
            let conn_id = u64::from_le_bytes(cid_bytes);
            if conn_id == 0 {
                return;
            }
            let expected_cookie = self.compute_syn_cookie(peer, conn_id);
            let cookie_len = pkt[12] as usize;
            if cookie_len != 12 || pkt[16..28] != expected_cookie {
                let challenge = encode_syn_ack_packet(conn_id, false, &expected_cookie);
                if let Some(ref hook) = self.route_hook {
                    hook(peer);
                }
                let _ = rx_sock.try_send_to(&challenge, peer);
                return;
            }
            // Verified stateless SYN cookie! Check if already established (retransmitted SYN-with-cookie)
            let already = self
                .streams
                .lock()
                .ok()
                .is_some_and(|m| m.contains_key(&conn_id));
            let ack = encode_syn_ack_packet(conn_id, true, &expected_cookie);
            if let Some(ref hook) = self.route_hook {
                hook(peer);
            }
            let _ = rx_sock.try_send_to(&ack, peer);
            if already {
                return;
            }
            let can_insert = self
                .streams
                .lock()
                .ok()
                .is_some_and(|m| m.len() < MAX_HOST_UDP_STREAMS);
            if !can_insert {
                return;
            }

            let io = Arc::new(Mutex::new(StreamIoShared::new()));
            let wake = Arc::new(Notify::new());
            let peer_state = Arc::new(Mutex::new(peer));
            let (seg_tx, seg_rx) = mpsc::unbounded_channel();
            if let Ok(mut map) = self.streams.lock() {
                map.insert(conn_id, HostActiveStreamSlot { tx: seg_tx });
            }
            let streams_cleanup = Arc::clone(&self.streams);
            spawn_stream_driver(
                conn_id,
                DIR_H2C,
                false,
                Arc::clone(rx_sock),
                peer_state,
                self.route_hook.clone(),
                Arc::clone(&io),
                Arc::clone(&wake),
                seg_rx,
                Some(Box::new(move || {
                    if let Ok(mut m) = streams_cleanup.lock() {
                        m.remove(&conn_id);
                    }
                })),
            );
            let stream = UdpReliableStream {
                io,
                driver_wake: wake,
                peer_addr: peer,
                shared_client_udp: None,
            };
            let _ = self.accept_tx.try_send((stream, peer));
            return;
        }

        let Ok(cid_bytes) = <[u8; 8]>::try_from(&pkt[4..12]) else {
            return;
        };
        let conn_id = u64::from_le_bytes(cid_bytes);
        let tx_opt = self
            .streams
            .lock()
            .ok()
            .and_then(|m| m.get(&conn_id).map(|s| s.tx.clone()));
        let Some(tx) = tx_opt else {
            return;
        };
        if let Some(ev) = parse_inbound_seg_event(pkt, DIR_C2H, conn_id) {
            let _ = tx.send((peer, ev));
        }
    }
}

/// Dials a cookie-authenticated `UdpReliableStream` to `peer_addr` (automatically claiming any
/// pre-punched socket from [`PUNCHED_CLIENT_SOCKETS`] so Port-Restricted/Symmetric NAT pinholes match!)
/// and spawns the shared socket demultiplexer for both control frames and `KRP-UDP` media datagrams.
pub async fn connect_udp_reliable_stream(
    peer_addr: SocketAddr,
    timeout: Duration,
) -> io::Result<UdpReliableStream> {
    let (sock, used_punched_sock) = if let Some(punched) = take_punched_client_socket(peer_addr) {
        // Keep stashed punched sockets UNCONNECTED (`is_connected_sock = false`) so the OS kernel
        // never drops incoming `UDP_PKT_HOLE_PUNCH` / `SYN-ACK` packets from port-stride `prflx`
        // NAT ports and `send_to` can probe `+1/-1/+2` neighbor ports from the exact punched port!
        (punched, true)
    } else {
        let domain = if peer_addr.is_ipv6() {
            socket2::Domain::IPV6
        } else {
            socket2::Domain::IPV4
        };
        let s2 = socket2::Socket::new(domain, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
        let _ = s2.set_reuse_address(true);
        #[cfg(unix)]
        let _ = s2.set_reuse_port(true);
        if peer_addr.is_ipv4() {
            let _ = s2.set_tos_v4(0x88); // DSCP AF41 low-latency video/interactive WMM priority
        }
        let bind_any: SocketAddr = if peer_addr.is_ipv6() {
            ([0u16; 8], 0).into()
        } else {
            ([0, 0, 0, 0], 0).into()
        };
        let mut bound_phys = false;
        if let std::net::IpAddr::V4(v4) = peer_addr.ip() {
            let phys_cand = crate::discovery::find_local_physical_lan_bind_v4(v4).or_else(|| {
                if crate::ws::is_public_unicast_ipv4(v4) {
                    crate::discovery::find_primary_physical_egress_v4_if_tun_active()
                } else {
                    None
                }
            });
            if let Some((local_v4, if_idx)) = phys_cand {
                let sref = socket2::SockRef::from(&s2);
                crate::discovery::bind_ipv4_socket_to_interface(&sref, if_idx);
                let bind_sa = SocketAddr::from((local_v4, 0));
                if s2.bind(&bind_sa.into()).is_ok() {
                    bound_phys = true;
                } else {
                    crate::discovery::bind_ipv4_socket_to_interface(&sref, None);
                }
            }
        } else if let std::net::IpAddr::V6(v6) = peer_addr.ip()
            && crate::discovery::is_global_unicast_ipv6(v6)
            && let Some((local_v6, if_idx)) =
                crate::discovery::find_primary_physical_egress_v6_if_tun_active()
        {
            let sref = socket2::SockRef::from(&s2);
            crate::discovery::bind_ipv6_socket_to_interface(&sref, if_idx);
            let bind_sa = SocketAddr::from((local_v6, 0));
            if s2.bind(&bind_sa.into()).is_ok() {
                bound_phys = true;
            } else {
                crate::discovery::bind_ipv6_socket_to_interface(&sref, None);
            }
        }
        if !bound_phys {
            s2.bind(&bind_any.into())?;
        }
        let std_udp: std::net::UdpSocket = s2.into();
        crate::udp_fast::tune_udp_socket_buffers(&std_udp);
        std_udp.set_nonblocking(true)?;
        let tok_udp = UdpSocket::from_std(std_udp)?;
        (Arc::new(tok_udp), false)
    };

    let mut conn_id = rand::random::<u64>();
    if conn_id == 0 {
        conn_id = 1;
    }

    let deadline = tokio::time::Instant::now() + timeout;
    let mut cookie: Option<[u8; 12]> = None;
    let mut buf = [0u8; 2048];
    let mut pre_established_pkts: Vec<Vec<u8>> = Vec::new();
    let mut established = false;
    let mut latched_peer = peer_addr;
    let mut prflx_latched = false;
    let allow_stride_probes = match peer_addr.ip() {
        std::net::IpAddr::V4(v4) => used_punched_sock || crate::ws::is_public_unicast_ipv4(v4),
        std::net::IpAddr::V6(_) => false,
    };

    while tokio::time::Instant::now() < deadline && !established {
        let syn = encode_syn_packet(conn_id, cookie.as_ref());
        if sock.send_to(&syn, latched_peer).await.is_err() {
            let _ = sock.send(&syn).await;
        }
        // Probe immediate port-stride neighbors (`+1, -1, +2`) from the exact same punched socket
        // until a live `prflx` responder port latches!
        if allow_stride_probes && !prflx_latched && cookie.is_none() {
            let punch_probe = build_hole_punch_probe(conn_id);
            for delta in [1i32, -1i32, 2i32] {
                let cand_port = i32::from(peer_addr.port()) + delta;
                if (1024..=65535).contains(&cand_port) {
                    let neighbor = SocketAddr::new(peer_addr.ip(), cand_port as u16);
                    let _ = sock.send_to(&punch_probe, neighbor).await;
                    let _ = sock.send_to(&syn, neighbor).await;
                }
            }
        }
        let step_wait = Duration::from_millis(if cookie.is_some() { 55 } else { 45 })
            .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
        if step_wait.is_zero() {
            break;
        }
        let step_end = tokio::time::Instant::now() + step_wait;
        while tokio::time::Instant::now() < step_end {
            let rem = step_end.saturating_duration_since(tokio::time::Instant::now());
            let (n, src) = match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
                Ok(Ok(pair)) => pair,
                Ok(Err(e))
                    if e.kind() == std::io::ErrorKind::ConnectionReset
                        || e.raw_os_error() == Some(10054) =>
                {
                    continue;
                }
                _ => break,
            };
            if src.ip() != peer_addr.ip() || src.port() == 0 {
                continue;
            }
            let is_krp_magic = n >= FIN_WIRE_LEN && buf[0..2] == KRP_UDP_MAGIC;
            if !is_krp_magic || buf[2] == UDP_PKT_HOLE_PUNCH {
                // Peer-reflexive (`prflx`) port discovery: incoming Host hole-punch probe reveals
                // the Host NAT's true external source port; latch and fire `SYN` directly to it!
                if !prflx_latched || latched_peer != src {
                    if latched_peer != src {
                        cookie = None;
                    }
                    latched_peer = src;
                    prflx_latched = true;
                    let syn_now = encode_syn_packet(conn_id, cookie.as_ref());
                    let _ = sock.send_to(&syn_now, latched_peer).await;
                }
                continue;
            }
            if buf[2] == UDP_PKT_STREAM_SYN_ACK && n >= SYN_WIRE_LEN && buf[3] == DIR_H2C {
                let got_cid = u64::from_le_bytes(buf[4..12].try_into().unwrap());
                if got_cid != conn_id {
                    continue;
                }
                latched_peer = src;
                prflx_latched = true;
                if buf[12] == 1 {
                    let mut c = [0u8; 12];
                    c.copy_from_slice(&buf[16..28]);
                    cookie = Some(c);
                    break; // Immediately send cookie-bearing SYN to `latched_peer` in 0ms!
                } else if buf[12] == 2 {
                    let ack0 = encode_ack_packet(DIR_C2H, conn_id, 0, 0, 0);
                    let _ = sock.send_to(&ack0, latched_peer).await;
                    established = true;
                    break;
                }
            } else if buf[2] == UDP_PKT_STREAM_DATA {
                latched_peer = src;
                prflx_latched = true;
                pre_established_pkts.push(buf[..n].to_vec());
                established = true;
                break;
            }
        }
    }

    if !established {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("UDP P2P stream handshake timed out ({peer_addr})"),
        ));
    }

    // Lock the unconnected punch socket onto the verified `prflx` `latched_peer` 4-tuple now that
    // the SYN/SYN-ACK handshake succeeded so `SharedClientUdpTransport` (`send` / `try_send`)
    // operates seamlessly across KRP-UDP fast video/audio/input lanes.
    let is_connected_sock = sock.connect(latched_peer).await.is_ok();

    let io = Arc::new(Mutex::new(StreamIoShared::new()));
    let wake = Arc::new(Notify::new());
    let peer_state = Arc::new(Mutex::new(latched_peer));
    let (seg_tx, seg_rx) = mpsc::unbounded_channel();
    let (fast_tx, fast_rx) = mpsc::unbounded_channel();

    for early in pre_established_pkts {
        if let Some(ev) = parse_inbound_seg_event(&early, DIR_H2C, conn_id) {
            let _ = seg_tx.send((latched_peer, ev));
        }
    }

    let rx_sock = Arc::clone(&sock);
    let io_for_rx = Arc::clone(&io);
    let expected_peer_ip = latched_peer.ip();
    tokio::spawn(async move {
        let mut rbuf = vec![0u8; 2048];
        loop {
            if io_for_rx.lock().ok().is_some_and(|g| g.closed) {
                break;
            }
            let (mut n, mut src) = if is_connected_sock {
                let Ok(Ok(len)) =
                    tokio::time::timeout(Duration::from_millis(500), rx_sock.recv(&mut rbuf)).await
                else {
                    continue;
                };
                (len, latched_peer)
            } else {
                let Ok(Ok(pair)) =
                    tokio::time::timeout(Duration::from_millis(500), rx_sock.recv_from(&mut rbuf))
                        .await
                else {
                    continue;
                };
                pair
            };
            for batch_i in 0..32usize {
                if batch_i > 0 {
                    if is_connected_sock {
                        match rx_sock.try_recv(&mut rbuf) {
                            Ok(next_n) => {
                                n = next_n;
                                src = latched_peer;
                            }
                            Err(_) => break,
                        }
                    } else {
                        match rx_sock.try_recv_from(&mut rbuf) {
                            Ok((next_n, next_src)) => {
                                n = next_n;
                                src = next_src;
                            }
                            Err(_) => break,
                        }
                    }
                }
                if src.ip() != expected_peer_ip || n < 16 || rbuf[0..2] != KRP_UDP_MAGIC {
                    continue;
                }
                let kind = rbuf[2];
                if is_udp_stream_packet_kind(kind) {
                    if let Some(ev) = parse_inbound_seg_event(&rbuf[..n], DIR_H2C, conn_id) {
                        let _ = seg_tx.send((src, ev));
                    }
                } else {
                    let _ = fast_tx.send(rbuf[..n].to_vec());
                }
            }
        }
    });

    spawn_stream_driver(
        conn_id,
        DIR_C2H,
        is_connected_sock,
        Arc::clone(&sock),
        peer_state,
        None,
        Arc::clone(&io),
        Arc::clone(&wake),
        seg_rx,
        None,
    );

    let shared_udp = Arc::new(SharedClientUdpTransport {
        socket: sock,
        peer_addr: latched_peer,
        fast_rx: Mutex::new(Some(fast_rx)),
    });

    Ok(UdpReliableStream {
        io,
        driver_wake: wake,
        peer_addr: latched_peer,
        shared_client_udp: Some(shared_udp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn udp_reliable_stream_handshakes_with_cookie_and_transfers_large_bidirectional_payloads() {
        let host_std = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let host_addr = host_std.local_addr().unwrap();
        host_std.set_nonblocking(true).unwrap();
        let host_sock = Arc::new(UdpSocket::from_std(host_std).unwrap());

        let (acceptor, mut accept_rx) = HostUdpStreamAcceptor::new();
        let acc_clone = Arc::clone(&acceptor);
        let sock_clone = Arc::clone(&host_sock);
        let rx_task = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = sock_clone.recv_from(&mut buf).await {
                acc_clone.handle_datagram(&buf[..n], peer, &sock_clone);
            }
        });

        let host_task = tokio::spawn(async move {
            let (mut h_stream, _) = accept_rx.recv().await.expect("accept UDP stream");
            let mut got = vec![0u8; 96 * 1024];
            h_stream.read_exact(&mut got).await.unwrap();
            // Echo reversed payload back across 90+ MTU segments
            got.reverse();
            h_stream.write_all(&got).await.unwrap();
            h_stream.shutdown().await.unwrap();
            got
        });

        let mut c_stream = connect_udp_reliable_stream(host_addr, Duration::from_secs(2))
            .await
            .expect("client UDP stream connected");
        let orig: Vec<u8> = (0..(96 * 1024)).map(|i| ((i * 19 + 7) & 0xff) as u8).collect();
        c_stream.write_all(&orig).await.unwrap();
        c_stream.shutdown().await.unwrap();

        let mut reply = Vec::new();
        c_stream.read_to_end(&mut reply).await.unwrap();
        let expected_reply = host_task.await.unwrap();
        assert_eq!(reply.len(), expected_reply.len());
        assert_eq!(reply, expected_reply);

        rx_task.abort();
    }

    #[tokio::test]
    async fn udp_reliable_stream_rearms_20ms_rto_from_5s_idle_sleep_on_dropped_packet() {
        let host_std = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let host_addr = host_std.local_addr().unwrap();
        host_std.set_nonblocking(true).unwrap();
        let host_sock = Arc::new(UdpSocket::from_std(host_std).unwrap());

        let drop_next_data = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (acceptor, mut accept_rx) = HostUdpStreamAcceptor::new();
        let acc_clone = Arc::clone(&acceptor);
        let sock_clone = Arc::clone(&host_sock);
        let drop_flag = Arc::clone(&drop_next_data);
        let rx_task = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = sock_clone.recv_from(&mut buf).await {
                if n > DATA_HDR_LEN
                    && buf[2] == UDP_PKT_STREAM_DATA
                    && drop_flag.swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    continue;
                }
                acc_clone.handle_datagram(&buf[..n], peer, &sock_clone);
            }
        });

        let mut c_stream = connect_udp_reliable_stream(host_addr, Duration::from_secs(2))
            .await
            .expect("client UDP stream connected");
        let (mut h_stream, _) = accept_rx.recv().await.expect("accept UDP stream");

        // Let both drivers settle cleanly into their 5,000ms idle sleep (`unacked.is_empty() && !dirty_ack`).
        tokio::time::sleep(Duration::from_millis(35)).await;

        // Drop the first data datagram after idle; re-armed 20ms RTO must retransmit in << 300ms (never 5,000ms!).
        drop_next_data.store(true, std::sync::atomic::Ordering::SeqCst);
        let t0 = Instant::now();
        c_stream.write_all(b"wake-from-idle-rto").await.unwrap();
        let mut got = [0u8; 18];
        tokio::time::timeout(Duration::from_millis(400), h_stream.read_exact(&mut got))
            .await
            .expect("20ms RTO must recover dropped packet without waiting 5s idle sleep")
            .unwrap();
        assert_eq!(&got, b"wake-from-idle-rto");
        assert!(t0.elapsed() < Duration::from_millis(300));

        drop(c_stream);
        drop(h_stream);
        rx_task.abort();
    }

    #[tokio::test]
    async fn unconnected_punched_socket_latches_prflx_port_stride_and_hole_punch_probe() {
        // Part A: Neighbor `+1` port-stride discovery (`P_actual = P_expected + 1`, silent `P_expected`)
        let (_silent_expected_sock, expected_addr, host_sock, actual_addr) = loop {
            let s_exp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let a_exp = s_exp.local_addr().unwrap();
            if a_exp.port() >= 65530 {
                continue;
            }
            let cand_actual = SocketAddr::new(a_exp.ip(), a_exp.port() + 1);
            if let Ok(s_act) = std::net::UdpSocket::bind(cand_actual) {
                s_act.set_nonblocking(true).unwrap();
                let tok_act = Arc::new(UdpSocket::from_std(s_act).unwrap());
                break (s_exp, a_exp, tok_act, cand_actual);
            }
        };

        let (acceptor, mut accept_rx) = HostUdpStreamAcceptor::new();
        let acc_c = Arc::clone(&acceptor);
        let h_sock_c = Arc::clone(&host_sock);
        let rx_task_a = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = h_sock_c.recv_from(&mut buf).await {
                acc_c.handle_datagram(&buf[..n], peer, &h_sock_c);
            }
        });

        let client_punch_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let client_local_port_a = client_punch_a.local_addr().unwrap().port();
        stash_punched_client_socket(expected_addr, Arc::clone(&client_punch_a));

        let mut c_stream_a = connect_udp_reliable_stream(expected_addr, Duration::from_secs(2))
            .await
            .expect("unconnected punched socket must discover P_expected + 1 stride port");
        assert_eq!(c_stream_a.peer_addr, actual_addr);
        assert_eq!(
            c_stream_a.shared_client_udp().unwrap().peer_addr,
            actual_addr
        );
        let (mut h_stream_a, accepted_peer_a) = accept_rx.recv().await.expect("accept stride stream");
        assert_eq!(accepted_peer_a.port(), client_local_port_a);

        c_stream_a.write_all(b"stride-c2h-ok").await.unwrap();
        let mut got_a = [0u8; 13];
        h_stream_a.read_exact(&mut got_a).await.unwrap();
        assert_eq!(&got_a, b"stride-c2h-ok");
        h_stream_a.write_all(b"stride-h2c-ok").await.unwrap();
        h_stream_a.shutdown().await.unwrap();
        let mut reply_a = Vec::new();
        c_stream_a.read_to_end(&mut reply_a).await.unwrap();
        assert_eq!(reply_a, b"stride-h2c-ok");
        drop(c_stream_a);
        drop(h_stream_a);
        rx_task_a.abort();

        // Part B: Arbitrary port jump (`|P_actual - P_expected| > 10`) learned via incoming `0x15` `UDP_PKT_HOLE_PUNCH` `prflx`!
        let silent_b = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let expected_b = silent_b.local_addr().unwrap();
        let mut spacers = Vec::new();
        let host_sock_b = loop {
            let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let p = s.local_addr().unwrap().port();
            if (i32::from(p) - i32::from(expected_b.port())).abs() > 10 {
                s.set_nonblocking(true).unwrap();
                break Arc::new(UdpSocket::from_std(s).unwrap());
            }
            spacers.push(s);
        };
        drop(spacers);
        let actual_b = host_sock_b.local_addr().unwrap();

        let (acceptor_b, mut accept_rx_b) = HostUdpStreamAcceptor::new();
        let acc_b = Arc::clone(&acceptor_b);
        let h_sock_b = Arc::clone(&host_sock_b);
        let rx_task_b = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = h_sock_b.recv_from(&mut buf).await {
                acc_b.handle_datagram(&buf[..n], peer, &h_sock_b);
            }
        });

        let client_punch_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let client_addr_b = client_punch_b.local_addr().unwrap();
        stash_punched_client_socket(expected_b, Arc::clone(&client_punch_b));

        // Simulate Host sending `UDP_PKT_HOLE_PUNCH` (`0x15`) from `actual_b` to `client_addr_b`
        let h_punch_sender = Arc::clone(&host_sock_b);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let pkt = build_hole_punch_probe(0xCAFE_BABE_1234_5678);
            let _ = h_punch_sender.send_to(&pkt, client_addr_b).await;
        });

        let mut c_stream_b = connect_udp_reliable_stream(expected_b, Duration::from_secs(2))
            .await
            .expect("client must learn prflx port from incoming 0x15 hole-punch packet");
        assert_eq!(c_stream_b.peer_addr, actual_b);
        let (mut h_stream_b, accepted_peer_b) = accept_rx_b.recv().await.expect("accept prflx stream");
        assert_eq!(accepted_peer_b, client_addr_b);

        c_stream_b.write_all(b"prflx-ping").await.unwrap();
        let mut got_b = [0u8; 10];
        h_stream_b.read_exact(&mut got_b).await.unwrap();
        assert_eq!(&got_b, b"prflx-ping");
        h_stream_b.write_all(b"prflx-pong").await.unwrap();
        h_stream_b.shutdown().await.unwrap();
        let mut reply_b = Vec::new();
        c_stream_b.read_to_end(&mut reply_b).await.unwrap();
        assert_eq!(reply_b, b"prflx-pong");

        drop(silent_b);
        drop(c_stream_b);
        drop(h_stream_b);
        rx_task_b.abort();
    }
}
