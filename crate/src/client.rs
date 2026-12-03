//! KRP v1 Client (`KrpRemoteClient`, `docs/08` §5 & §6).
//!
//! Connects to one or multiple `KuKuVM` Mac hosts or `kuku-remote` Android phone agents,
//! maintains a zero-blocking `LatestRemoteFrameStore` for 60–144Hz rendering, dispatches 16-byte
//! binary multitouch frames, and streams `.apk`/`.apks` packages with 256 KiB chunking + SHA-256
//! instant deduplication.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use flate2::read::ZlibDecoder;
use kuku_apk::sha256_file_hex;
use kuku_core::TouchSlotCommand;
use kuku_proto::{
    APK_UPLOAD_CHUNK_BYTES, CursorShapeSync, DEFAULT_TERM_WINDOW_BYTES, EntitlementPolicy,
    InputAckPacket, KrpInputPacket, KrpRpcMessage, KrpRpcRequest, NavActionCode, OP_AUDIO_FRAME,
    OP_CURSOR_SHAPE_SYNC, OP_INPUT_ACK, OP_INPUT_POINTER_MOUSE, OP_QOS_TELEMETRY, OP_TERM_DATA,
    OP_VIDEO_FRAME, QosPipelineTelemetry, RemoteAppEntry, RemoteFilesListing,
    RemoteSystemTelemetry, RemoteTargetSummary, RemoteTerminalSummary, StreamQualityPreset,
    TermAckPacket, TermResizePacket, TermSignalCode, TermSignalPacket, TransportPathKind,
    VIDEO_ACK_FLAG_FEC_RECOVERED, VIDEO_ACK_FLAG_REQUEST_KEYFRAME, VIDEO_ACK_FLAG_UDP_LOSS_HINT,
    VideoFrameAck, VideoFrameCodec, VideoFrameHeader, decode_term_data, encode_term_data,
};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot, watch};

use crate::ws::{
    WsFrame, base64_decode, base64_encode, client_ws_connect_with_caps,
    try_pop_ws_frame_stateful, write_ws_frame,
};

/// Little-Endian magic `"H264"` (`0x34363248`) prefixed to localhost `frame_ws` hardware-decoded
/// H.264 Annex-B packets: `[magic(4B), width(4B), height(4B), seq(4B), flags(4B), annex_b...]`.
pub const LIVE_H264_PACKET_MAGIC: u32 = 0x3436_3248;

#[derive(Debug, Clone)]
pub struct DecodedRemoteFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u32,
    pub rotation_deg: u16,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct EncodedH264Frame {
    pub width: u32,
    pub height: u32,
    pub seq: u32,
    pub rotation_deg: u16,
    pub keyframe: bool,
    pub is_hevc: bool,
    pub annex_b: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct RemoteCapturedSnapshot {
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub frame_seq: u32,
    pub dhash64: Option<u64>,
    pub png_base64: String,
}

/// Grace window (`160ms`, ~3× typical WAN RTT) allowing an earlier P-frame (`expected_seq`)
/// traveling on a sibling striped TCP media lane to finish arriving (even across TCP retransmits)
/// before declaring a genuine sequence gap / requesting an IDR keyframe.
const STRIPED_REORDER_GRACE: Duration = Duration::from_millis(160);

/// Shared lock-free-seq latest frame buffer consumed by UI canvas or `RemotePhoneVmControl`.
///
/// Supports both decoded RGBA frames (single latest slot) and ordered H.264 Annex-B access units
/// (bounded sorted reorder queue preserving P-frame dependencies across striped parallel TCP lanes).
pub struct LatestRemoteFrameStore {
    inner: RwLock<Option<DecodedRemoteFrame>>,
    h264_queue: Mutex<VecDeque<(EncodedH264Frame, Instant)>>,
    last_delivered_h264_seq: AtomicU32,
    last_pli_gap: Mutex<Option<(u32, Instant)>>,
    last_arrival_ms: AtomicU64,
    recent_intervals_ms: Mutex<VecDeque<u64>>,
    seq_tx: tokio::sync::watch::Sender<u32>,
}

impl Default for LatestRemoteFrameStore {
    fn default() -> Self {
        let (seq_tx, _) = tokio::sync::watch::channel(0u32);
        Self {
            inner: RwLock::new(None),
            h264_queue: Mutex::new(VecDeque::with_capacity(64)),
            last_delivered_h264_seq: AtomicU32::new(0),
            last_pli_gap: Mutex::new(None),
            last_arrival_ms: AtomicU64::new(0),
            recent_intervals_ms: Mutex::new(VecDeque::with_capacity(32)),
            seq_tx,
        }
    }
}

impl LatestRemoteFrameStore {
    fn record_arrival_now(&self) {
        let now_ms = crate::cloud::now_epoch_ms();
        let prev_ms = self.last_arrival_ms.swap(now_ms, Ordering::Relaxed);
        if prev_ms > 0 && now_ms > prev_ms {
            let dt = now_ms - prev_ms;
            if dt <= 10_000
                && let Ok(mut q) = self.recent_intervals_ms.lock() {
                    if q.len() >= 32 {
                        q.pop_front();
                    }
                    q.push_back(dt);
                }
        }
    }

    /// Resets the live stream frame arrival timestamp (called on `unsubscribe_stream()` so
    /// zero-video on-demand MCP snapshots never suffer stale-stream `FRAME_STALE` deadlocks).
    pub fn reset_arrival(&self) {
        self.last_arrival_ms.store(0, Ordering::Relaxed);
        if let Ok(mut q) = self.recent_intervals_ms.lock() {
            q.clear();
        }
    }

    /// Returns `(current_frame_age_ms, p95_inter_frame_interval_ms)` when at least one video frame
    /// has arrived on this stream (`docs/11` §8.1.4 adaptive `FRAME_STALE` gate).
    pub fn frame_age_and_p95_interval_ms(&self) -> Option<(u64, u64)> {
        let last_ms = self.last_arrival_ms.load(Ordering::Relaxed);
        if last_ms == 0 {
            return None;
        }
        let age_ms = crate::cloud::now_epoch_ms().saturating_sub(last_ms);
        let p95 = self
            .recent_intervals_ms
            .lock()
            .ok()
            .and_then(|q| {
                if q.is_empty() {
                    None
                } else {
                    let mut sorted: Vec<u64> = q.iter().copied().collect();
                    sorted.sort_unstable();
                    let idx = ((sorted.len() * 95) / 100).min(sorted.len() - 1);
                    Some(sorted[idx])
                }
            })
            .unwrap_or(33);
        Some((age_ms, p95))
    }

    pub fn subscribe_seq(&self) -> tokio::sync::watch::Receiver<u32> {
        self.seq_tx.subscribe()
    }

    pub fn store(&self, frame: DecodedRemoteFrame) {
        self.record_arrival_now();
        if let Ok(mut hq) = self.h264_queue.lock() {
            hq.clear();
        }
        self.last_delivered_h264_seq.store(0, Ordering::Relaxed);
        if let Ok(mut g) = self.last_pli_gap.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.inner.write() {
            *g = Some(frame);
        }
        self.seq_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn store_h264(&self, frame: EncodedH264Frame) {
        self.record_arrival_now();
        let delivered = self.last_delivered_h264_seq.load(Ordering::Relaxed);
        if delivered > 0 && frame.seq <= delivered && !frame.keyframe {
            return;
        }
        let is_keyframe = frame.keyframe;
        let now = Instant::now();
        if let Ok(mut hq) = self.h264_queue.lock() {
            if is_keyframe {
                // Drop stale frames strictly older than this IDR keyframe while preserving any
                // follow-up P-frames (`seq > frame.seq`) that arrived 1–3ms earlier on a parallel lane!
                let kf_seq = frame.seq;
                hq.retain(|(existing, _)| existing.seq >= kf_seq);
            }
            if hq.iter().any(|(existing, _)| existing.seq == frame.seq) {
                return;
            }
            if hq.len() >= 96 {
                hq.pop_front();
            }
            let insert_pos = hq
                .iter()
                .position(|(existing, _)| existing.seq > frame.seq)
                .unwrap_or(hq.len());
            hq.insert(insert_pos, (frame, now));
        }
        if is_keyframe && let Ok(mut g) = self.last_pli_gap.lock() {
            *g = None;
        }
        self.seq_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn has_h264_frames(&self) -> bool {
        if self.last_delivered_h264_seq.load(Ordering::Relaxed) > 0 {
            return true;
        }
        self.h264_queue.lock().map(|g| !g.is_empty()).unwrap_or(false)
    }

    pub fn clear_h264(&self) {
        if let Ok(mut hq) = self.h264_queue.lock() {
            hq.clear();
        }
        self.last_delivered_h264_seq.store(0, Ordering::Relaxed);
        if let Ok(mut g) = self.last_pli_gap.lock() {
            *g = None;
        }
    }

    /// Returns the next queued H.264 Annex-B packet strictly after `last_seq` (or starting at the
    /// latest IDR keyframe when `last_seq == 0`), encoded with [`LIVE_H264_PACKET_MAGIC`], and pops
    /// consumed frames so the reorder buffer only holds future unrendered frames.
    pub fn encode_next_h264_packet(&self, last_seq: u32) -> (Vec<u8>, u32, bool) {
        let Ok(mut hq) = self.h264_queue.lock() else {
            return (Vec::new(), last_seq, false);
        };
        if last_seq > 0 {
            hq.retain(|(existing, _)| existing.seq > last_seq);
        }
        if hq.is_empty() {
            return (Vec::new(), last_seq, false);
        }
        let chosen_idx = if last_seq == 0 {
            hq.iter().rposition(|(f, _)| f.keyframe)
        } else {
            hq.iter()
                .rposition(|(f, _)| f.seq > last_seq && f.keyframe)
                .or_else(|| {
                    let expected = last_seq.wrapping_add(1);
                    hq.iter().position(|(f, _)| f.seq == expected)
                })
        };
        let Some(idx) = chosen_idx else {
            let expired = hq
                .front()
                .is_some_and(|(_, arrived_at)| arrived_at.elapsed() >= STRIPED_REORDER_GRACE);
            let gap_marker = last_seq.max(1);
            let should_pli = if expired {
                if let Ok(mut guard) = self.last_pli_gap.lock() {
                    let due = match *guard {
                        Some((prev_seq, prev_at)) => {
                            prev_seq != gap_marker || prev_at.elapsed() >= Duration::from_millis(200)
                        }
                        None => true,
                    };
                    if due {
                        *guard = Some((gap_marker, Instant::now()));
                    }
                    due
                } else {
                    false
                }
            } else {
                false
            };
            return (Vec::new(), last_seq, should_pli);
        };
        let (out, delivered_seq) = {
            let f = &hq[idx].0;
            let mut buf = Vec::with_capacity(20 + f.annex_b.len());
            let pkt_flags = u32::from(f.keyframe) | (u32::from(f.is_hevc) << 1);
            buf.extend_from_slice(&LIVE_H264_PACKET_MAGIC.to_le_bytes());
            buf.extend_from_slice(&f.width.to_le_bytes());
            buf.extend_from_slice(&f.height.to_le_bytes());
            buf.extend_from_slice(&f.seq.to_le_bytes());
            buf.extend_from_slice(&pkt_flags.to_le_bytes());
            buf.extend_from_slice(&f.annex_b);
            (buf, f.seq)
        };
        hq.drain(0..=idx);
        self.last_delivered_h264_seq
            .store(delivered_seq, Ordering::Relaxed);
        if let Ok(mut guard) = self.last_pli_gap.lock() {
            *guard = None;
        }
        (out, delivered_seq, false)
    }

    pub fn latest_seq(&self) -> Option<u32> {
        if let Ok(hq) = self.h264_queue.lock()
            && let Some((last, _)) = hq.back() {
                return Some(last.seq);
            }
        self.inner.read().ok()?.as_ref().map(|f| f.seq)
    }

    pub fn latest(&self) -> Option<DecodedRemoteFrame> {
        self.inner.read().ok()?.clone()
    }

    /// Encodes `[width_le(4B), height_le(4B), seq_le(4B), rgba...]` matching `poll_live_frame`,
    /// or a [`LIVE_H264_PACKET_MAGIC`] H.264 Annex-B packet when hardware H.264 streaming is active.
    pub fn encode_live_packet(&self, last_seq: u32) -> Vec<u8> {
        if self.has_h264_frames() {
            let (pkt, _, _) = self.encode_next_h264_packet(last_seq);
            return pkt;
        }
        let Ok(guard) = self.inner.read() else {
            return Vec::new();
        };
        let Some(ref f) = *guard else {
            return Vec::new();
        };
        if f.seq == last_seq || f.rgba.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(12 + f.rgba.len());
        out.extend_from_slice(&f.width.to_le_bytes());
        out.extend_from_slice(&f.height.to_le_bytes());
        out.extend_from_slice(&f.seq.to_le_bytes());
        out.extend_from_slice(&f.rgba);
        out
    }
}

enum OutboundItem {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// Coalesces back-to-back queued `OP_INPUT_POINTER_MOUSE` move packets with identical mode (`relative`)
/// and button mask so 250–1000Hz mouse sweeps never build cursor lag under WAN congestion, while
/// strictly preserving every click, release, drag start/end, and FPS relative delta sum.
pub(crate) fn try_coalesce_pointer_mouse(base: &mut [u8], next: &[u8]) -> bool {
    if base.len() != 11
        || next.len() != 11
        || base[0] != OP_INPUT_POINTER_MOUSE
        || next[0] != OP_INPUT_POINTER_MOUSE
    {
        return false;
    }
    // Never merge across relative/absolute mode switches or button press/release transitions!
    if base[1] != next[1] || base[2] != next[2] {
        return false;
    }
    if base[1] == 0 {
        // Absolute pointer: keep newest (x, y)
        base[3..11].copy_from_slice(&next[3..11]);
    } else {
        // Relative FPS mouse: accumulate (dx, dy) without losing motion
        let bx = i32::from_le_bytes([base[3], base[4], base[5], base[6]]);
        let by = i32::from_le_bytes([base[7], base[8], base[9], base[10]]);
        let nx = i32::from_le_bytes([next[3], next[4], next[5], next[6]]);
        let ny = i32::from_le_bytes([next[7], next[8], next[9], next[10]]);
        base[3..7].copy_from_slice(&bx.saturating_add(nx).to_le_bytes());
        base[7..11].copy_from_slice(&by.saturating_add(ny).to_le_bytes());
    }
    true
}

/// Live end-to-end 4-stage media pipeline & FEC/QoS telemetry snapshot on a connected controller.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientPipelineTelemetry {
    pub capture_ms: f32,
    pub encode_ms: f32,
    pub pacer_ms: f32,
    pub decode_ms: f32,
    pub quality_tier: u8,
    pub fec_active: bool,
    pub fec_group_size: u8,
    pub fec_recovered: u64,
    pub degraded: bool,
    pub still_mode: bool,
    pub rtx_debt_kb: u16,
}

#[derive(Debug)]
struct ClientRxArrivalStats {
    last_arrival: Option<Instant>,
    last_gap_ms: f64,
    jitter_ewma_ms: f64,
    window_start: Instant,
    window_bytes: usize,
    last_kbps_div8: u16,
}

impl Default for ClientRxArrivalStats {
    fn default() -> Self {
        Self {
            last_arrival: None,
            last_gap_ms: 0.0,
            jitter_ewma_ms: 0.0,
            window_start: Instant::now(),
            window_bytes: 0,
            last_kbps_div8: 0,
        }
    }
}

struct UdpFastEndpoint {
    sock: RwLock<Arc<tokio::net::UdpSocket>>,
    cipher: Arc<crate::udp_fast::KrpUdpCipher>,
    peer_addr: std::net::SocketAddr,
    rebind_tx: watch::Sender<u64>,
}

static RECONNECT_TICKET_CACHE: std::sync::OnceLock<RwLock<HashMap<String, (String, Instant)>>> =
    std::sync::OnceLock::new();

fn lookup_cached_reconnect_ticket(host_key: &str) -> Option<String> {
    let lock = RECONNECT_TICKET_CACHE.get()?;
    let guard = lock.read().ok()?;
    let (tok, ts) = guard.get(host_key)?;
    if ts.elapsed() < Duration::from_secs(14 * 60) {
        Some(tok.clone())
    } else {
        None
    }
}

fn store_cached_reconnect_ticket(endpoint: &str, host_id: &str, ticket: &str) {
    if ticket.trim().is_empty() {
        return;
    }
    let lock = RECONNECT_TICKET_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(mut g) = lock.write() {
        if g.len() > 256 {
            g.retain(|_, (_, ts)| ts.elapsed() < Duration::from_secs(15 * 60));
        }
        let now = Instant::now();
        g.insert(format!("ep:{endpoint}"), (ticket.to_owned(), now));
        if !host_id.trim().is_empty() {
            g.insert(format!("hid:{host_id}"), (ticket.to_owned(), now));
        }
    }
}

/// Connected session to a single `KuKuVM` host or `kuku-remote` Android phone agent.
fn clear_cached_reconnect_ticket(endpoint: &str, host_id: &str) {
    if let Some(lock) = RECONNECT_TICKET_CACHE.get()
        && let Ok(mut g) = lock.write() {
            g.remove(&format!("ep:{endpoint}"));
            if !host_id.trim().is_empty() {
                g.remove(&format!("hid:{host_id}"));
            }
        }
}

pub struct KrpRemoteClient {
    pub addr: String,
    pub via_relay: bool,
    pub e2ee_active: bool,
    pub transport_kind: TransportPathKind,
    pub handshake_rtt_ms: u32,
    live_rtt_ms: AtomicU32,
    udp_active: Arc<AtomicBool>,
    viewer_sends_acks: Arc<AtomicBool>,
    udp_fast_tx: Option<Arc<UdpFastEndpoint>>,
    pub host_id: String,
    pub host_name: String,
    pub host_platform: String,
    pub host_identity_pubkey_hex: Option<String>,
    pub trusted_device_enrolled: bool,
    pub policy: RwLock<EntitlementPolicy>,
    pub targets: RwLock<Vec<RemoteTargetSummary>>,
    pub terminals: RwLock<Vec<RemoteTerminalSummary>>,
    #[allow(clippy::type_complexity)]
    term_rx_buffers: Mutex<HashMap<u16, VecDeque<(u64, Vec<u8>)>>>,
    term_exits: Mutex<HashMap<u16, (Option<i32>, String)>>,
    term_notify: watch::Sender<u64>,
    audio_rx_ring: Mutex<VecDeque<(u32, Arc<Vec<u8>>)>>,
    audio_notify: watch::Sender<u64>,
    loopback_tunnel_rx: Mutex<HashMap<String, Vec<u8>>>,
    last_input_ack: RwLock<Option<(u64, InputAckPacket)>>,
    pub frames: Arc<LatestRemoteFrameStore>,
    latest_cursor: RwLock<CursorShapeSync>,
    pushed_clipboard: RwLock<(u64, String)>,
    connected: Arc<AtomicBool>,
    kicked_by_host: AtomicBool,
    kicked_reason: RwLock<Option<String>>,
    dead_tx: watch::Sender<bool>,
    pending_ack_flags: AtomicU8,
    fec_recovered_count: AtomicU64,
    decode_tenths_ms: AtomicU16,
    latest_qos_telemetry: RwLock<QosPipelineTelemetry>,
    rx_arrival_stats: Mutex<ClientRxArrivalStats>,
    high_tx: mpsc::UnboundedSender<OutboundItem>,
    tx: mpsc::UnboundedSender<OutboundItem>,
    rpc_waiters: Arc<Mutex<HashMap<u64, oneshot::Sender<KrpRpcMessage>>>>,
    next_req_id: AtomicU64,
    prev_rgb565: Mutex<Option<(u32, u32, Vec<u8>)>>,
    active_stream_sub: Mutex<Option<(String, u32, Vec<VideoFrameCodec>)>>,
    #[allow(clippy::type_complexity)]
    active_quality: Mutex<Option<(String, StreamQualityPreset, Option<u32>, Option<u32>, Option<u32>)>>,
    auto_clipboard_enabled: AtomicBool,
}

impl KrpRemoteClient {
    pub async fn connect(
        addr: &str,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
    ) -> Result<Arc<Self>, String> {
        Self::connect_with_account(
            addr,
            client_name,
            client_platform,
            security_pin,
            account_token,
            None,
        )
        .await
    }

    pub async fn connect_with_account(
        addr: &str,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
        account_user_id: Option<String>,
    ) -> Result<Arc<Self>, String> {
        Self::connect_internal(
            addr,
            false,
            TransportPathKind::DirectP2p,
            client_name,
            client_platform,
            security_pin,
            account_token,
            account_user_id,
        )
        .await
    }

    pub async fn connect_with_pinned_host_key(
        addr: &str,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
        expected_host_pubkey_hex: Option<&str>,
    ) -> Result<Arc<Self>, String> {
        let cli = Self::connect(addr, client_name, client_platform, security_pin, account_token).await?;
        if let Some(expected) = expected_host_pubkey_hex {
            let trimmed = expected.trim();
            if !trimmed.is_empty()
                && let Err(err) = cli.verify_pinned_host_identity(trimmed) {
                    cli.disconnect();
                    return Err(err);
                }
        }
        Ok(cli)
    }

    pub fn verify_pinned_host_identity(&self, expected_pubkey_hex: &str) -> Result<(), String> {
        let expected = expected_pubkey_hex.trim().to_ascii_lowercase();
        if expected.is_empty() {
            return Ok(());
        }
        match self.host_identity_pubkey_hex.as_deref() {
            Some(actual) if actual.trim().eq_ignore_ascii_case(&expected) => Ok(()),
            Some(actual) => Err(format!(
                "HOST_IDENTITY_MISMATCH: expected pinned host key {expected}, got {actual}"
            )),
            None => Err(
                "HOST_IDENTITY_MISMATCH: host did not present an Ed25519 identity signature".into(),
            ),
        }
    }

    /// Connects through a `KuKu Cloud` or self-hosted relay WebSocket URL (`ws://host:port/v1/relay/{id}?role=controller&token=...`).
    pub async fn connect_via_relay(
        relay_ws_url: &str,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
    ) -> Result<Arc<Self>, String> {
        Self::connect_via_relay_with_kind(
            relay_ws_url,
            TransportPathKind::OfficialRelay,
            client_name,
            client_platform,
            security_pin,
            account_token,
        )
        .await
    }

    pub async fn connect_via_relay_with_kind(
        relay_ws_url: &str,
        transport_kind: TransportPathKind,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
    ) -> Result<Arc<Self>, String> {
        Self::connect_via_relay_with_account(
            relay_ws_url,
            transport_kind,
            client_name,
            client_platform,
            security_pin,
            account_token,
            None,
        )
        .await
    }

    pub async fn connect_via_relay_with_account(
        relay_ws_url: &str,
        transport_kind: TransportPathKind,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
        account_user_id: Option<String>,
    ) -> Result<Arc<Self>, String> {
        Self::connect_internal(
            relay_ws_url,
            true,
            transport_kind,
            client_name,
            client_platform,
            security_pin,
            account_token,
            account_user_id,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn connect_internal(
        endpoint: &str,
        via_relay: bool,
        transport_kind: TransportPathKind,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
        account_user_id: Option<String>,
    ) -> Result<Arc<Self>, String> {
        // Heap-box the full KRP WebSocket + X25519 E2EE + RPC handshake state machine so
        // callers (`smart_connect_mesh_node`, relay failover, and Android's 1 MiB IPC thread)
        // never materialize large nested futures on the stack.
        Box::pin(Self::connect_internal_unboxed(
            endpoint,
            via_relay,
            transport_kind,
            client_name,
            client_platform,
            security_pin,
            account_token,
            account_user_id,
        ))
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn connect_internal_unboxed(
        endpoint: &str,
        via_relay: bool,
        transport_kind: TransportPathKind,
        client_name: &str,
        client_platform: &str,
        security_pin: Option<String>,
        account_token: Option<String>,
        account_user_id: Option<String>,
    ) -> Result<Arc<Self>, String> {
        let (stream, leftover, relay_caps) = client_ws_connect_with_caps(endpoint, "/krp")
            .await
            .map_err(|err| format!("failed to connect to {endpoint}: {err}"))?;
        let shared_udp_transport = stream.shared_client_udp();
        let (mut reader, mut writer) = tokio::io::split(stream);

        let mut rx_buf = leftover;
        let mut rx_frag: Option<(u8, Vec<u8>)> = None;
        let mut chunk = vec![0u8; 65_536];
        let mut security_pin = security_pin;
        let t_hello = std::time::Instant::now();

        // E2EE (`X25519 + HKDF-SHA256 + ChaCha20-Poly1305`):
        // - Over ALL Relays (`via_relay == true`): 100% mandatory (`15s` handshake budget, zero plaintext fallback).
        // - Over DirectP2p (`!via_relay`): negotiated with `>= v0.1.8.0017` hosts in 1 RTT (`<3ms` LAN),
        //   with generous `450ms` LAN / `1200ms` WAN headroom (`docs/11` §4.1) so modern peers reliably
        //   complete X25519 E2EE negotiation even under packet jitter, while falling back on the same
        //   open socket only if a legacy `<= v0.1.8.0016` screen-only host ignores `0x7E`.
        let is_lan_endpoint = !via_relay && {
            let host_str = endpoint
                .trim()
                .trim_start_matches("ws://")
                .trim_start_matches("wss://")
                .trim_start_matches("udp://")
                .split('/')
                .next()
                .unwrap_or("");
            host_str
                .parse::<std::net::SocketAddr>()
                .ok()
                .is_some_and(|sa| match sa.ip() {
                    std::net::IpAddr::V4(v4) => {
                        v4.is_loopback() || crate::ws::is_private_lan_ip(&std::net::IpAddr::V4(v4))
                    }
                    std::net::IpAddr::V6(v6) => v6.is_loopback(),
                })
        };
        let e2ee_wait = if via_relay {
            Duration::from_secs(15)
        } else if is_lan_endpoint {
            Duration::from_secs(4)
        } else {
            Duration::from_secs(8)
        };
        let (mut e2ee_tx, mut e2ee_rx, e2ee_tid, tid_val) = {
            let (hs, init_frame) = crate::e2ee::E2eeClientHandshake::start()?;
            write_ws_frame(&mut writer, 0x2, &init_frame, true)
                .await
                .map_err(|e| format!("E2EE handshake init send error: {e}"))?;
            let wait_res = tokio::time::timeout(e2ee_wait, async {
                loop {
                    while let Some(frame) =
                        try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag).map_err(|e| e.to_string())?
                    {
                        match frame {
                            WsFrame::Binary(b) => return Ok::<Vec<u8>, String>(b),
                            WsFrame::Ping(p) => {
                                let _ = write_ws_frame(&mut writer, 0xA, &p, true).await;
                            }
                            WsFrame::Close => {
                                return Err("peer closed before E2EE handshake completed".into());
                            }
                            _ => {}
                        }
                    }
                    let n = reader.read(&mut chunk).await.map_err(|e| e.to_string())?;
                    if n == 0 {
                        return Err("connection closed during E2EE handshake".into());
                    }
                    rx_buf.extend_from_slice(&chunk[..n]);
                }
            })
            .await;
            match wait_res {
                Ok(Ok(host_accept)) => {
                    let (tx_c, rx_c, tid) = hs.finish(&host_accept)?;
                    (Some(tx_c), Some(rx_c), Some(tid), tid)
                }
                Ok(Err(err)) => {
                    if let Some(ref mut raw_secret) = security_pin {
                        crate::e2ee::zeroize_string(raw_secret);
                    }
                    return Err(err);
                }
                Err(_) => {
                    if let Some(ref mut raw_secret) = security_pin {
                        crate::e2ee::zeroize_string(raw_secret);
                    }
                    return Err(
                        "E2EE handshake timed out (plaintext KRP fallback is strictly forbidden)"
                            .to_owned(),
                    );
                }
            }
        };

        let wire_account_token = if !via_relay && endpoint.trim().starts_with("wss://") {
            account_token
        } else {
            // Never transmit long-lived Cloud bearer tokens over LAN ws:// or across relay servers.
            None
        };
        let pin_channel_binding_hex = security_pin
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| crate::e2ee::compute_pin_channel_binding(&tid_val, s));
        if let Some(ref mut raw_secret) = security_pin {
            crate::e2ee::zeroize_string(raw_secret);
        }
        let cached_reconn = crate::cloud::current_expected_target_host_id()
            .and_then(|hid| lookup_cached_reconnect_ticket(&format!("hid:{hid}")))
            .or_else(|| lookup_cached_reconnect_ticket(&format!("ep:{endpoint}")));
        let wire_reconnect_ticket = cached_reconn.map(|raw_t| {
            let bound = crate::e2ee::compute_pin_channel_binding(&tid_val, &raw_t);
            format!("{raw_t}:{bound}")
        });
        let client_id = uuid::Uuid::new_v4().to_string();
        let ctrl_kp = crate::e2ee::active_controller_identity();
        let controller_pubkey_hex = Some(ctrl_kp.pubkey_hex());
        let controller_transcript_sig_hex = Some(ctrl_kp.sign_transcript(&tid_val, &client_id));
        let account_lease = account_user_id.as_deref().and_then(|uid| {
            crate::cloud::active_cloud_lease()
                .filter(|l| l.user_id == uid)
                .map(Box::new)
        });
        let hello = KrpRpcRequest::Hello {
            client_id,
            client_name: client_name.to_owned(),
            client_platform: client_platform.to_owned(),
            // Plaintext `security_pin` is NEVER transmitted over any KRP link; only `pin_channel_binding_hex` is sent.
            security_pin: None,
            account_token: wire_account_token,
            account_user_id,
            pin_channel_binding_hex,
            reconnect_ticket: wire_reconnect_ticket,
            controller_pubkey_hex,
            controller_transcript_sig_hex,
            trust_this_device: Some(true),
            account_lease,
        };
        let hello_json = serde_json::to_string(&hello).map_err(|e| e.to_string())?;
        if let Some(ref mut cipher) = e2ee_tx {
            let sealed = cipher.seal(crate::e2ee::E2EE_INNER_TEXT, hello_json.as_bytes())?;
            write_ws_frame(&mut writer, 0x2, &sealed, true)
                .await
                .map_err(|e| format!("encrypted handshake send error: {e}"))?;
        } else {
            write_ws_frame(&mut writer, 0x1, hello_json.as_bytes(), true)
                .await
                .map_err(|e| format!("handshake send error: {e}"))?;
        }

        let welcome_msg = tokio::time::timeout(Duration::from_secs(34), async {
            loop {
                while let Some(frame) =
                    try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag).map_err(|e| e.to_string())?
                {
                    match frame {
                        WsFrame::Ping(p) => {
                            let _ = write_ws_frame(&mut writer, 0xA, &p, true).await;
                        }
                        WsFrame::Close => {
                            return Err("connection closed by host during handshake".into());
                        }
                        WsFrame::Binary(b) if e2ee_rx.is_some() => {
                            let (inner_op, plain) = e2ee_rx
                                .as_mut()
                                .expect("e2ee_rx present")
                                .open(&b)?;
                            if inner_op == crate::e2ee::E2EE_INNER_TEXT {
                                let t = String::from_utf8(plain).map_err(|e| e.to_string())?;
                                let parsed: KrpRpcMessage =
                                    serde_json::from_str(&t).map_err(|e| e.to_string())?;
                                return Ok::<KrpRpcMessage, String>(parsed);
                            }
                        }
                        WsFrame::Text(t) if e2ee_rx.is_none() => {
                            let parsed: KrpRpcMessage =
                                serde_json::from_str(&t).map_err(|e| e.to_string())?;
                            return Ok::<KrpRpcMessage, String>(parsed);
                        }
                        WsFrame::Text(_) if e2ee_rx.is_some() => {
                            return Err("rejected unencrypted text frame on E2EE relay session".into());
                        }
                        _ => {}
                    }
                }
                let n = reader.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("connection closed during handshake".into());
                }
                rx_buf.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .map_err(|_| "KRP handshake timed out".to_owned())??;
        let handshake_rtt_ms = t_hello.elapsed().as_millis().min(u32::MAX as u128) as u32;

        let (
            host_id,
            host_name,
            host_platform,
            policy,
            targets,
            welcome_udp_port,
            welcome_udp_key,
            welcome_reconn_ticket,
            welcome_net_profile,
            welcome_host_pubkey,
            welcome_host_sig,
            welcome_trusted_enrolled,
        ) = match welcome_msg {
            KrpRpcMessage::Welcome {
                host_id,
                host_name,
                host_platform,
                policy,
                targets,
                udp_port,
                udp_key_hex,
                reconnect_ticket,
                network_profile,
                host_identity_pubkey_hex,
                host_transcript_sig_hex,
                trusted_device_enrolled,
                ..
            } => (
                host_id,
                host_name,
                host_platform,
                policy,
                targets,
                udp_port,
                udp_key_hex,
                reconnect_ticket,
                network_profile,
                host_identity_pubkey_hex,
                host_transcript_sig_hex,
                trusted_device_enrolled,
            ),
            KrpRpcMessage::Error { message, .. } => return Err(message),
            other => return Err(format!("unexpected handshake message: {other:?}")),
        };
        let (Some(pk_hex), Some(sig_hex)) =
            (welcome_host_pubkey.as_deref(), welcome_host_sig.as_deref())
        else {
            return Err(
                "AUTH_HOST_KEY_MISMATCH: host did not provide a signed Ed25519 transcript attestation"
                    .to_owned(),
            );
        };
        if !crate::e2ee::verify_host_transcript_signature(pk_hex, &tid_val, sig_hex) {
            return Err(
                "AUTH_HOST_KEY_MISMATCH: Ed25519 host transcript signature verification failed"
                    .to_owned(),
            );
        }
        crate::e2ee::verify_or_pin_global_host_key(&host_id, pk_hex, None)?;
        if let Some(prof) = welcome_net_profile {
            let _ = crate::net_profile::apply_network_profile(prof, false);
        }
        if let Some(ref rtok) = welcome_reconn_ticket {
            store_cached_reconnect_ticket(endpoint, &host_id, rtok);
        }

        let (high_tx, mut high_rx) = mpsc::unbounded_channel::<OutboundItem>();
        let (tx, mut rx) = mpsc::unbounded_channel::<OutboundItem>();
        let frames = Arc::new(LatestRemoteFrameStore::default());
        let connected = Arc::new(AtomicBool::new(true));
        let rpc_waiters: Arc<Mutex<HashMap<u64, oneshot::Sender<KrpRpcMessage>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (dead_tx, mut dead_rx_w) = watch::channel(false);
        let dead_rx_r = dead_tx.subscribe();
        let session_started_at = Instant::now();
        let last_rx_ms = Arc::new(AtomicU64::new(0));

        let connected_w = Arc::clone(&connected);
        let waiters_w = Arc::clone(&rpc_waiters);
        let dead_tx_w = dead_tx.clone();
        let last_rx_w = Arc::clone(&last_rx_ms);
        tokio::spawn(async move {
            const PING_INTERVAL: Duration = Duration::from_secs(2);
            const HEARTBEAT_TIMEOUT_MS: u64 = 5_500;
            let mut ping_interval = tokio::time::interval(PING_INTERVAL);
            ping_interval.tick().await;
            let mut stashed_high: Option<OutboundItem> = None;
            loop {
                let next_item = if let Some(item) = stashed_high.take() {
                    Some(item)
                } else {
                    tokio::select! {
                        biased;
                        _ = dead_rx_w.changed() => {
                            if *dead_rx_w.borrow() {
                                break;
                            }
                            None
                        }
                        hi = high_rx.recv() => match hi {
                            Some(item) => Some(item),
                            None => break,
                        },
                        lo = rx.recv() => match lo {
                            Some(item) => Some(item),
                            None => break,
                        },
                        _ = ping_interval.tick() => {
                            let elapsed_ms = session_started_at.elapsed().as_millis() as u64;
                            let seen_ms = last_rx_w.load(Ordering::Relaxed);
                            if elapsed_ms.saturating_sub(seen_ms) >= HEARTBEAT_TIMEOUT_MS {
                                break;
                            }
                            if write_ws_frame(&mut writer, 0x9, b"kp", true).await.is_err() {
                                break;
                            }
                            None
                        }
                    }
                };
                if let Some(item) = next_item {
                    let item = match item {
                        OutboundItem::Binary(mut b)
                            if b.len() == 11 && b[0] == OP_INPUT_POINTER_MOUSE =>
                        {
                            while let Ok(more) = high_rx.try_recv() {
                                match more {
                                    OutboundItem::Binary(ref next_b)
                                        if try_coalesce_pointer_mouse(&mut b, next_b) => {}
                                    other => {
                                        stashed_high = Some(other);
                                        break;
                                    }
                                }
                            }
                            OutboundItem::Binary(b)
                        }
                        other => other,
                    };
                    let res = match item {
                        OutboundItem::Text(s) => {
                            if let Some(ref mut cipher) = e2ee_tx {
                                match cipher.seal(crate::e2ee::E2EE_INNER_TEXT, s.as_bytes()) {
                                    Ok(sealed) => write_ws_frame(&mut writer, 0x2, &sealed, true).await,
                                    Err(_) => break,
                                }
                            } else {
                                write_ws_frame(&mut writer, 0x1, s.as_bytes(), true).await
                            }
                        }
                        OutboundItem::Binary(b) => {
                            if let Some(ref mut cipher) = e2ee_tx {
                                match cipher.seal(crate::e2ee::E2EE_INNER_BINARY, &b) {
                                    Ok(sealed) => write_ws_frame(&mut writer, 0x2, &sealed, true).await,
                                    Err(_) => break,
                                }
                            } else {
                                write_ws_frame(&mut writer, 0x2, &b, true).await
                            }
                        }
                        OutboundItem::Pong(p) => write_ws_frame(&mut writer, 0xA, &p, true).await,
                        OutboundItem::Close => {
                            let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                            break;
                        }
                    };
                    if res.is_err() {
                        break;
                    }
                }
            }
            connected_w.store(false, Ordering::SeqCst);
            if let Ok(mut q) = waiters_w.lock() {
                q.clear();
            }
            let _ = dead_tx_w.send(true);
        });

        let udp_active = Arc::new(AtomicBool::new(false));
        let viewer_sends_acks = Arc::new(AtomicBool::new(false));
        let mut udp_fast_tx: Option<Arc<UdpFastEndpoint>> = None;
        let relay_ctrl_bind_mac: Option<[u8; 16]> = if via_relay {
            crate::udp_fast::parse_relay_ws_info(endpoint).map(|(rsid, _, ctok)| {
                crate::udp_fast::derive_relay_udp_bind_mac(false, &rsid, &ctok)
            })
        } else {
            None
        };
        let mut udp_used_physical_bind = false;
        let mut udp_initial_allowed = false;
        let mut shared_udp_fast_rx: Option<mpsc::UnboundedReceiver<Vec<u8>>> = None;
        if let (Some(uport), Some(ukey_hex)) = (welcome_udp_port.filter(|&p| p > 0), welcome_udp_key.as_deref())
            && let Some((ukey, _)) = crate::udp_fast::parse_udp_session_key(ukey_hex)
                && let Ok(ucipher) = crate::udp_fast::KrpUdpCipher::new(&ukey) {
                    if let Some(ref su) = shared_udp_transport {
                        udp_initial_allowed = true;
                        shared_udp_fast_rx = su.take_fast_rx();
                        let (rebind_tx, _) = watch::channel(0u64);
                        udp_fast_tx = Some(Arc::new(UdpFastEndpoint {
                            sock: RwLock::new(Arc::clone(&su.socket)),
                            cipher: Arc::new(ucipher),
                            peer_addr: su.peer_addr,
                            rebind_tx,
                        }));
                    } else if let Some(peer_sock) = crate::udp_fast::resolve_udp_endpoint_addr(endpoint, uport) {
                        udp_initial_allowed = crate::preflight::execute_udp_preflight().allows_peer(peer_sock);
                        if let Some((tok_udp, used_phys)) =
                            bind_connected_client_udp_socket_with_mode(peer_sock, !via_relay)
                        {
                            udp_used_physical_bind = used_phys;
                            let (rebind_tx, _) = watch::channel(0u64);
                            udp_fast_tx = Some(Arc::new(UdpFastEndpoint {
                                sock: RwLock::new(Arc::new(tok_udp)),
                                cipher: Arc::new(ucipher),
                                peer_addr: peer_sock,
                                rebind_tx,
                            }));
                        }
                    }
                }

        let (term_notify_tx, _) = watch::channel(0u64);
        let client = Arc::new(Self {
            addr: endpoint.to_owned(),
            via_relay,
            e2ee_active: e2ee_tid.is_some(),
            transport_kind,
            handshake_rtt_ms,
            live_rtt_ms: AtomicU32::new(handshake_rtt_ms),
            udp_active: Arc::clone(&udp_active),
            viewer_sends_acks: Arc::clone(&viewer_sends_acks),
            udp_fast_tx: udp_fast_tx.clone(),
            host_id,
            host_name,
            host_platform,
            host_identity_pubkey_hex: welcome_host_pubkey,
            trusted_device_enrolled: welcome_trusted_enrolled,
            policy: RwLock::new(policy),
            targets: RwLock::new(targets),
            terminals: RwLock::new(Vec::new()),
            term_rx_buffers: Mutex::new(HashMap::new()),
            term_exits: Mutex::new(HashMap::new()),
            term_notify: term_notify_tx,
            audio_rx_ring: Mutex::new(VecDeque::with_capacity(24)),
            audio_notify: watch::channel(0u64).0,
            loopback_tunnel_rx: Mutex::new(HashMap::new()),
            last_input_ack: RwLock::new(None),
            frames: Arc::clone(&frames),
            latest_cursor: RwLock::new(CursorShapeSync::default()),
            pushed_clipboard: RwLock::new((0, String::new())),
            connected: Arc::clone(&connected),
            kicked_by_host: AtomicBool::new(false),
            kicked_reason: RwLock::new(None),
            dead_tx: dead_tx.clone(),
            pending_ack_flags: AtomicU8::new(0),
            fec_recovered_count: AtomicU64::new(0),
            decode_tenths_ms: AtomicU16::new(0),
            latest_qos_telemetry: RwLock::new(QosPipelineTelemetry::default()),
            rx_arrival_stats: Mutex::new(ClientRxArrivalStats::default()),
            high_tx: high_tx.clone(),
            tx: tx.clone(),
            rpc_waiters: Arc::clone(&rpc_waiters),
            next_req_id: AtomicU64::new(1),
            prev_rgb565: Mutex::new(None),
            active_stream_sub: Mutex::new(None),
            active_quality: Mutex::new(None),
            auto_clipboard_enabled: AtomicBool::new(false),
        });

        if let Some(ref udp_ep) = udp_fast_tx {
            let cli_bh = Arc::clone(&client);
            let mut dead_rx_bh = dead_tx.subscribe();
            tokio::spawn(async move {
                // Asymmetric One-Way UDP Blackhole Breaker (e.g. Android VPN `tun0` capturing Host->Client UDP
                // while Client->Host UDP reaches `HostUdpMux`): if subscribed for >=320ms with 0 frames and
                // `udp_active == false`, emit 4 spaced `VIDEO_ACK_FLAG_UDP_LOSS_HINT` PLIs so legacy hosts
                // immediately demote UDP to TCP WebSocket!
                let mut strikes_for_sub = 0u8;
                let mut last_sub_target: Option<String> = None;
                let mut check_tick = tokio::time::interval(Duration::from_millis(330));
                check_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                check_tick.tick().await;
                loop {
                    tokio::select! {
                        _ = dead_rx_bh.changed() => break,
                        _ = check_tick.tick() => {
                            if !cli_bh.is_connected() {
                                break;
                            }
                            let cur_sub = cli_bh
                                .active_stream_sub
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().map(|(t, _, _)| t.clone()));
                            if cur_sub != last_sub_target {
                                last_sub_target = cur_sub.clone();
                                strikes_for_sub = 0;
                                continue;
                            }
                            if cur_sub.is_none()
                                || cli_bh.udp_active.load(Ordering::Relaxed)
                                || cli_bh.frames.has_h264_frames()
                                || cli_bh.frames.latest().is_some()
                            {
                                continue;
                            }
                            if strikes_for_sub < 5 {
                                strikes_for_sub += 1;
                                let _ = cli_bh.request_keyframe_with_loss_hint();
                            }
                        }
                    }
                }
            });
            let cli_udp = Arc::clone(&client);
            let ep_rx = Arc::clone(udp_ep);
            let mut rebind_rx_reader = udp_ep.rebind_tx.subscribe();
            let mut dead_rx_udp = dead_tx.subscribe();
            let ep_probe = Arc::clone(udp_ep);
            let mut rebind_rx_probe = udp_ep.rebind_tx.subscribe();
            let cli_probe = Arc::clone(&client);
            let mut dead_rx_probe = dead_tx.subscribe();
            tokio::spawn(async move {
                let mut bind_seq = 1u64;
                if udp_initial_allowed {
                    for fast_ms in [0u64, 140, 420] {
                        if fast_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(fast_ms)).await;
                        }
                        if !cli_probe.is_connected() {
                            return;
                        }
                        let cur_sock = ep_probe.sock.read().ok().map(|g| Arc::clone(&g));
                        let Some(sock_probe) = cur_sock else {
                            return;
                        };
                        if let Some(ref bmac) = relay_ctrl_bind_mac {
                            let bpkt = crate::udp_fast::build_relay_bind_datagram(
                                false,
                                ep_probe.cipher.session_id,
                                bind_seq,
                                bmac,
                            );
                            bind_seq = bind_seq.wrapping_add(1);
                            let _ = sock_probe.send(&bpkt).await;
                        }
                        let now_ms = session_started_at.elapsed().as_millis() as u64;
                        let rx_ok = cli_probe.udp_active.load(Ordering::Relaxed);
                        if let Ok(probe) = crate::udp_fast::seal_client_probe_with_rx_state(
                            &ep_probe.cipher,
                            now_ms,
                            rx_ok,
                        ) {
                            let _ = sock_probe.send(&probe).await;
                        }
                    }
                    // Automatic Virtual-NIC Fallback: if initial physical-NIC KRP-UDP probe did not
                    // activate within 220ms after the 3-burst handshake, seamlessly fall back to the
                    // virtual NIC / OS routing table so SD-WAN/VPN routes also achieve KRP-UDP P2P!
                    if udp_used_physical_bind && !cli_probe.udp_active.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(220)).await;
                        if cli_probe.is_connected() && !cli_probe.udp_active.load(Ordering::Relaxed)
                            && let Some((fb_sock, _)) =
                                bind_connected_client_udp_socket_with_mode(ep_probe.peer_addr, false)
                                && let Ok(mut g) = ep_probe.sock.write() {
                                    *g = Arc::new(fb_sock);
                                    ep_probe.rebind_tx.send_modify(|v| *v = v.wrapping_add(1));
                                }
                    }
                }
                let mut unactivated_ticks = 0u32;
                let mut ticker = tokio::time::interval(Duration::from_millis(1600));
                ticker.tick().await;
                loop {
                    tokio::select! {
                        _ = dead_rx_probe.changed() => break,
                        changed = rebind_rx_probe.changed() => {
                            if changed.is_err() || !cli_probe.is_connected() {
                                break;
                            }
                            let _ = rebind_rx_probe.borrow_and_update();
                            // Immediate 2-burst active migration bind + probe on new OS route (<10ms roaming!)
                            if let Some(sock_probe) = ep_probe.sock.read().ok().map(|g| Arc::clone(&g)) {
                                for burst_ms in [0u64, 65] {
                                    if burst_ms > 0 {
                                        tokio::time::sleep(Duration::from_millis(burst_ms)).await;
                                    }
                                    if let Some(ref bmac) = relay_ctrl_bind_mac {
                                        let bpkt = crate::udp_fast::build_relay_bind_datagram(
                                            false,
                                            ep_probe.cipher.session_id,
                                            bind_seq,
                                            bmac,
                                        );
                                        bind_seq = bind_seq.wrapping_add(1);
                                        let _ = sock_probe.send(&bpkt).await;
                                    }
                                    let now_ms = session_started_at.elapsed().as_millis() as u64;
                                    let rx_ok = cli_probe.udp_active.load(Ordering::Relaxed);
                                    if let Ok(probe) = crate::udp_fast::seal_client_probe_with_rx_state(
                                        &ep_probe.cipher,
                                        now_ms,
                                        rx_ok,
                                    ) {
                                        let _ = sock_probe.send(&probe).await;
                                    }
                                }
                            }
                        }
                        _ = ticker.tick() => {
                            if !cli_probe.is_connected() {
                                break;
                            }
                            let rx_ok = cli_probe.udp_active.load(Ordering::Relaxed);
                            if rx_ok {
                                unactivated_ticks = 0;
                            } else {
                                unactivated_ticks = unactivated_ticks.saturating_add(1);
                                // Silently retry rebinding onto fresh physical/virtual NIC routes every ~6.4s
                                // when KRP-UDP has not yet activated — and DO NOT spam Client->Host probes every
                                // 1.6s when Host->Client UDP is blackholed (lets legacy 5s Host `peer_addr` expire!).
                                if unactivated_ticks.is_multiple_of(4) {
                                    let prefer_phys = !cli_probe.via_relay && ((unactivated_ticks / 4) % 2 == 1);
                                    let _ = cli_probe.rebind_udp_fast_path_with_mode(prefer_phys);
                                }
                                continue;
                            }
                            let Some(sock_probe) = ep_probe.sock.read().ok().map(|g| Arc::clone(&g)) else {
                                break;
                            };
                            if let Some(ref bmac) = relay_ctrl_bind_mac {
                                let bpkt = crate::udp_fast::build_relay_bind_datagram(
                                    false,
                                    ep_probe.cipher.session_id,
                                    bind_seq,
                                    bmac,
                                );
                                bind_seq = bind_seq.wrapping_add(1);
                                if sock_probe.send(&bpkt).await.is_err() {
                                    cli_probe.rebind_udp_fast_path();
                                    continue;
                                }
                            }
                            let now_ms = session_started_at.elapsed().as_millis() as u64;
                            if let Ok(probe) = crate::udp_fast::seal_client_probe_with_rx_state(
                                &ep_probe.cipher,
                                now_ms,
                                true,
                            )
                                && sock_probe.send(&probe).await.is_err() {
                                    cli_probe.rebind_udp_fast_path();
                                }
                        }
                    }
                }
            });
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                let mut reasm = crate::udp_fast::UdpVideoReassembler::default();
                let mut last_udp_rx = Instant::now();
                let mut last_pli_at = Instant::now() - Duration::from_secs(2);
                let mut tlp_tick = tokio::time::interval(Duration::from_millis(14));
                tlp_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut cur_sock = match ep_rx.sock.read().ok() {
                    Some(g) => Arc::clone(&g),
                    None => return,
                };
                let process_one_fast_pkt = |pkt: &mut [u8],
                                                reasm: &mut crate::udp_fast::UdpVideoReassembler,
                                                last_udp_rx: &mut Instant,
                                                last_pli_at: &mut Instant,
                                                cur_sock: &Arc<tokio::net::UdpSocket>| {
                    let n = pkt.len();
                    if n >= 20
                        && pkt[0..2] == crate::udp_fast::KRP_UDP_MAGIC
                        && pkt[2] == crate::udp_fast::UDP_PKT_RELAY_BIND_ACK
                    {
                        return;
                    }
                    let Some((kind, plain)) =
                        crate::udp_fast::open_host_datagram_in_place(&ep_rx.cipher, pkt)
                    else {
                        return;
                    };
                    *last_udp_rx = Instant::now();
                    let newly_activated = !cli_udp.udp_active.swap(true, Ordering::Relaxed);
                    if newly_activated {
                        let confirm_ms = session_started_at.elapsed().as_millis() as u64;
                        if let Ok(confirm_pkt) = crate::udp_fast::seal_client_probe_with_rx_state(
                            &ep_rx.cipher,
                            confirm_ms,
                            true,
                        ) {
                            let _ = cur_sock.try_send(&confirm_pkt);
                        }
                    }
                    match kind {
                        crate::udp_fast::UDP_PKT_PROBE_ACK if plain.len() >= 8 => {
                            if let Ok(raw8) = plain[..8].try_into() {
                                let sent_ms = u64::from_le_bytes(raw8);
                                let cur_ms = session_started_at.elapsed().as_millis() as u64;
                                if cur_ms >= sent_ms {
                                    let rtt = (cur_ms - sent_ms).clamp(1, 5000) as u32;
                                    cli_udp.live_rtt_ms.store(rtt, Ordering::Relaxed);
                                }
                            }
                        }
                        crate::udp_fast::UDP_PKT_AUDIO_FRAME => {
                            ingest_inbound_audio_packet(&cli_udp, plain);
                        }
                        crate::udp_fast::UDP_PKT_VIDEO_FRAG
                        | crate::udp_fast::UDP_PKT_VIDEO_RTX
                        | crate::udp_fast::UDP_PKT_VIDEO_FEC_PARITY => {
                            let outcome = reasm.push_datagram(kind, plain, Instant::now());
                            for (nack_seq, missing_idxs) in outcome.nack_requests {
                                if let Ok(nack_pkt) = crate::udp_fast::seal_client_video_nack(
                                    &ep_rx.cipher,
                                    nack_seq,
                                    &missing_idxs,
                                ) {
                                    let _ = cur_sock.try_send(&nack_pkt);
                                }
                            }
                            if outcome.fec_recovered || outcome.rtx_recovered {
                                cli_udp.fec_recovered_count.fetch_add(1, Ordering::Relaxed);
                                cli_udp
                                    .pending_ack_flags
                                    .fetch_or(VIDEO_ACK_FLAG_FEC_RECOVERED, Ordering::Relaxed);
                            }
                            if outcome.loss_detected {
                                cli_udp
                                    .pending_ack_flags
                                    .fetch_or(VIDEO_ACK_FLAG_UDP_LOSS_HINT, Ordering::Relaxed);
                                if last_pli_at.elapsed() >= Duration::from_millis(450) {
                                    *last_pli_at = Instant::now();
                                    let _ = cli_udp.request_keyframe_with_loss_hint();
                                }
                            }
                            if let Some(full_pkt) = outcome.completed_frame {
                                ingest_inbound_video_packet(&cli_udp, &full_pkt);
                            }
                        }
                        _ => {}
                    }
                };

                loop {
                    tokio::select! {
                        _ = dead_rx_udp.changed() => break,
                        changed = rebind_rx_reader.changed() => {
                            if changed.is_err() {
                                break;
                            }
                            let _ = rebind_rx_reader.borrow_and_update();
                            if let Ok(g) = ep_rx.sock.read() {
                                cur_sock = Arc::clone(&g);
                            }
                        }
                        _ = tlp_tick.tick(), if reasm.has_inflight() => {
                            let rtt = cli_udp.live_rtt_ms.load(Ordering::Relaxed);
                            let tlp_nacks = reasm.poll_tail_loss_nacks(Instant::now(), rtt);
                            for (nack_seq, missing_idxs) in tlp_nacks {
                                if let Ok(nack_pkt) = crate::udp_fast::seal_client_video_nack(
                                    &ep_rx.cipher,
                                    nack_seq,
                                    &missing_idxs,
                                ) {
                                    let _ = cur_sock.try_send(&nack_pkt);
                                }
                            }
                        }
                        shared_pkt = async {
                            match shared_udp_fast_rx.as_mut() {
                                Some(rx) => rx.recv().await,
                                None => std::future::pending().await,
                            }
                        }, if shared_udp_fast_rx.is_some() => {
                            let Some(mut first_pkt) = shared_pkt else {
                                break;
                            };
                            process_one_fast_pkt(&mut first_pkt, &mut reasm, &mut last_udp_rx, &mut last_pli_at, &cur_sock);
                            if let Some(ref mut rx) = shared_udp_fast_rx {
                                for _ in 0..31 {
                                    let Ok(mut next_pkt) = rx.try_recv() else {
                                        break;
                                    };
                                    process_one_fast_pkt(&mut next_pkt, &mut reasm, &mut last_udp_rx, &mut last_pli_at, &cur_sock);
                                }
                            }
                        }
                        res = tokio::time::timeout(Duration::from_secs(2), cur_sock.recv(&mut buf)), if shared_udp_fast_rx.is_none() => {
                            match res {
                                Ok(Ok(mut n)) if n > 0 => {
                                    for batch_i in 0..32usize {
                                        if batch_i > 0 {
                                            match cur_sock.try_recv(&mut buf) {
                                                Ok(next_n) if next_n > 0 => n = next_n,
                                                _ => break,
                                            }
                                        }
                                        process_one_fast_pkt(&mut buf[..n], &mut reasm, &mut last_udp_rx, &mut last_pli_at, &cur_sock);
                                    }
                                }
                                Ok(Err(e))
                                    if e.kind() == std::io::ErrorKind::ConnectionReset
                                        || e.raw_os_error() == Some(10054) =>
                                {
                                    // Transient Windows Winsock ICMP Port Unreachable: ignore without tearing down fast-path
                                }
                                Ok(Err(_)) => {
                                    // OS interface switch invalidated previous UDP socket: self-heal onto new route!
                                    cli_udp.udp_active.store(false, Ordering::Relaxed);
                                    if !cli_udp.rebind_udp_fast_path() {
                                        break;
                                    }
                                }
                                _ => {
                                    if last_udp_rx.elapsed() >= Duration::from_millis(4500) {
                                        cli_udp.udp_active.store(false, Ordering::Relaxed);
                                        let _ = cli_udp.rebind_udp_fast_path();
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }

        let client_reader = Arc::clone(&client);
        let high_tx_reader = high_tx.clone();
        let dead_tx_r = dead_tx.clone();
        let mut dead_rx_r = dead_rx_r;
        let last_rx_r = Arc::clone(&last_rx_ms);

        // Adaptive Multi-Lane Striped Relay Media Pool:
        // - `v0.1.9+` relays advertise `X-KuKu-Relay-Caps` (`protocol_version >= 2`, `max_parallel_lanes`):
        //   pairs `N` concurrent `4 MiB`-buffered TCP WebSockets (`/v1/relay/{sid}__media`, `__media_1`..)
        //   so cross-ISP / BGP video frames stripe across independent TCP congestion windows & CPU cores
        //   with zero single-flow head-of-line blocking!
        // - Legacy `v0.1.8` relays (`relay_caps.is_none()`) gracefully open lane `0` (`__media`) only.
        if via_relay
            && let Some(tid) = e2ee_tid
        {
            let desired_lanes = crate::net_profile::active_network_profile()
                .relay_parallel_lanes
                .clamp(1, 8);
            let effective_lanes = match relay_caps.as_ref() {
                Some(caps) if caps.protocol_version >= 2 => {
                    desired_lanes.min(caps.max_parallel_lanes.clamp(1, 8))
                }
                _ => 1,
            };
            for lane_idx in 0..effective_lanes {
                let Some(media_url) =
                    crate::e2ee::derive_media_relay_lane_ws_url(endpoint, lane_idx)
                else {
                    continue;
                };
                let Ok((cbind, expected_hbind, _, mut media_rx_cipher)) =
                    crate::e2ee::derive_media_lane_ciphers(&tid, lane_idx)
                else {
                    continue;
                };
                let cli_media = Arc::clone(&client);
                let mut dead_rx_media = dead_tx.subscribe();
                let last_rx_media = Arc::clone(&last_rx_ms);
                tokio::spawn(async move {
                    let Ok(Ok((m_stream, mut m_rx_buf, _))) = tokio::time::timeout(
                        Duration::from_secs(6),
                        client_ws_connect_with_caps(&media_url, "/krp"),
                    )
                    .await
                    else {
                        return;
                    };
                    let (mut m_reader, mut m_writer) = tokio::io::split(m_stream);
                    if write_ws_frame(&mut m_writer, 0x2, &cbind, true)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let mut m_frag: Option<(u8, Vec<u8>)> = None;
                    let mut m_chunk = vec![0u8; 65_536];
                    let verified = tokio::time::timeout(Duration::from_secs(8), async {
                        loop {
                            while let Ok(Some(f)) =
                                try_pop_ws_frame_stateful(&mut m_rx_buf, &mut m_frag)
                            {
                                match f {
                                    WsFrame::Binary(b) => {
                                        return crate::e2ee::constant_time_eq_34(
                                            &b,
                                            &expected_hbind,
                                        );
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

                    loop {
                        while let Ok(Some(raw_f)) =
                            try_pop_ws_frame_stateful(&mut m_rx_buf, &mut m_frag)
                        {
                            last_rx_media.store(
                                session_started_at.elapsed().as_millis() as u64,
                                Ordering::Relaxed,
                            );
                            match raw_f {
                                WsFrame::Close => return,
                                WsFrame::Ping(p) => {
                                    let _ = write_ws_frame(&mut m_writer, 0xA, &p, true).await;
                                }
                                WsFrame::Binary(sealed) => {
                                    let Ok((inner_op, plain)) = media_rx_cipher.open(&sealed)
                                    else {
                                        return;
                                    };
                                    if inner_op == crate::e2ee::E2EE_INNER_BINARY
                                        && plain.first() == Some(&OP_VIDEO_FRAME)
                                    {
                                        ingest_inbound_video_packet(&cli_media, &plain);
                                    }
                                }
                                _ => {}
                            }
                        }
                        tokio::select! {
                            biased;
                            _ = dead_rx_media.changed() => {
                                if *dead_rx_media.borrow() {
                                    let _ = write_ws_frame(&mut m_writer, 0x8, &[], true).await;
                                    break;
                                }
                            }
                            r = m_reader.read(&mut m_chunk) => {
                                match r {
                                    Ok(n) if n > 0 => {
                                        m_rx_buf.extend_from_slice(&m_chunk[..n]);
                                    }
                                    _ => break,
                                }
                            }
                        }
                    }
                });
            }
        }
        tokio::spawn(async move {
            loop {
                while let Ok(Some(raw_ws_frame)) = try_pop_ws_frame_stateful(&mut rx_buf, &mut rx_frag) {
                    last_rx_r.store(session_started_at.elapsed().as_millis() as u64, Ordering::Relaxed);
                    let ws_frame = match raw_ws_frame {
                        WsFrame::Close => {
                            client_reader.connected.store(false, Ordering::SeqCst);
                            if let Ok(mut q) = client_reader.rpc_waiters.lock() {
                                q.clear();
                            }
                            let _ = dead_tx_r.send(true);
                            return;
                        }
                        WsFrame::Ping(p) => {
                            let _ = high_tx_reader.send(OutboundItem::Pong(p));
                            continue;
                        }
                        WsFrame::Pong(_) => continue,
                        other => {
                            if let Some(ref mut cipher) = e2ee_rx {
                                let WsFrame::Binary(sealed) = other else {
                                    client_reader.connected.store(false, Ordering::SeqCst);
                                    if let Ok(mut q) = client_reader.rpc_waiters.lock() {
                                        q.clear();
                                    }
                                    let _ = dead_tx_r.send(true);
                                    return;
                                };
                                let Ok((inner_op, plain)) = cipher.open(&sealed) else {
                                    client_reader.connected.store(false, Ordering::SeqCst);
                                    if let Ok(mut q) = client_reader.rpc_waiters.lock() {
                                        q.clear();
                                    }
                                    let _ = dead_tx_r.send(true);
                                    return;
                                };
                                match inner_op {
                                    crate::e2ee::E2EE_INNER_TEXT => match String::from_utf8(plain) {
                                        Ok(s) => WsFrame::Text(s),
                                        Err(_) => continue,
                                    },
                                    crate::e2ee::E2EE_INNER_BINARY => WsFrame::Binary(plain),
                                    _ => continue,
                                }
                            } else {
                                other
                            }
                        }
                    };
                    match ws_frame {
                        WsFrame::Close | WsFrame::Ping(_) => {}
                        WsFrame::Binary(bin) => {
                            if bin.first() == Some(&OP_CURSOR_SHAPE_SYNC) {
                                if let Ok(cur) = CursorShapeSync::decode(&bin)
                                    && let Ok(mut g) = client_reader.latest_cursor.write() {
                                        *g = cur;
                                    }
                            } else if bin.first() == Some(&OP_INPUT_ACK) {
                                if let Ok(ack) = InputAckPacket::decode(&bin)
                                    && let Ok(mut g) = client_reader.last_input_ack.write() {
                                        let next_gen = g.map(|(n, _)| n + 1).unwrap_or(1);
                                        *g = Some((next_gen, ack));
                                    }
                            } else if bin.first() == Some(&OP_TERM_DATA) {
                                if let Ok((term_num, stream_offset, raw)) = decode_term_data(&bin) {
                                    if let Ok(mut map) = client_reader.term_rx_buffers.lock() {
                                        let q = map.entry(term_num).or_default();
                                        if q.len() >= 1024 {
                                            q.pop_front();
                                        }
                                        q.push_back((stream_offset, raw.to_vec()));
                                    }
                                    client_reader
                                        .term_notify
                                        .send_modify(|v| *v = v.wrapping_add(1));
                                }
                            } else if bin.first() == Some(&OP_QOS_TELEMETRY) {
                                if let Ok(telem) = QosPipelineTelemetry::decode(&bin)
                                    && let Ok(mut g) = client_reader.latest_qos_telemetry.write() {
                                        *g = telem;
                                    }
                            } else if bin.first() == Some(&OP_AUDIO_FRAME) {
                                ingest_inbound_audio_packet(&client_reader, &bin);
                            } else if bin.first() == Some(&OP_VIDEO_FRAME) {
                                ingest_inbound_video_packet(&client_reader, &bin);
                            }
                        }
                        WsFrame::Text(txt) => {
                            let resp_id = serde_json::from_str::<serde_json::Value>(&txt)
                                .ok()
                                .and_then(|v| v.get("req_id").and_then(|n| n.as_u64()));
                            if let Ok(msg) = serde_json::from_str::<KrpRpcMessage>(&txt) {
                                if let KrpRpcMessage::SessionKicked { message, .. } = msg {
                                    clear_cached_reconnect_ticket(
                                        &client_reader.addr,
                                        &client_reader.host_id,
                                    );
                                    client_reader.kicked_by_host.store(true, Ordering::SeqCst);
                                    if let Ok(mut g) = client_reader.kicked_reason.write() {
                                        *g = Some(message);
                                    }
                                    client_reader.connected.store(false, Ordering::SeqCst);
                                    if let Ok(mut q) = client_reader.rpc_waiters.lock() {
                                        q.clear();
                                    }
                                    let _ = dead_tx_r.send(true);
                                    return;
                                }
                                if let KrpRpcMessage::TargetsSnapshot { ref targets } = msg
                                    && let Ok(mut g) = client_reader.targets.write() {
                                        *g = targets.clone();
                                    }
                                if let KrpRpcMessage::TerminalsSnapshot { ref sessions, .. } = msg {
                                    if let Ok(mut g) = client_reader.terminals.write() {
                                        *g = sessions.clone();
                                    }
                                    client_reader
                                        .term_notify
                                        .send_modify(|v| *v = v.wrapping_add(1));
                                }
                                if let KrpRpcMessage::TerminalExited {
                                    term_num,
                                    exit_code,
                                    ref reason,
                                    ..
                                } = msg
                                {
                                    if let Ok(mut g) = client_reader.term_exits.lock() {
                                        g.insert(term_num, (exit_code, reason.clone()));
                                    }
                                    client_reader
                                        .term_notify
                                        .send_modify(|v| *v = v.wrapping_add(1));
                                }
                                if let KrpRpcMessage::LoopbackTunnelData {
                                    ref tunnel_id,
                                    ref data_base64,
                                    ..
                                } = msg
                                    && let Some(bytes) = base64_decode(data_base64)
                                        && !bytes.is_empty()
                                            && let Ok(mut g) = client_reader.loopback_tunnel_rx.lock() {
                                                let entry = g.entry(tunnel_id.clone()).or_default();
                                                if entry.len() + bytes.len() <= 1024 * 1024 {
                                                    entry.extend_from_slice(&bytes);
                                                }
                                            }
                                if resp_id.is_none() {
                                    if matches!(
                                        msg,
                                        KrpRpcMessage::TerminalsSnapshot { .. }
                                            | KrpRpcMessage::TerminalExited { .. }
                                            | KrpRpcMessage::LoopbackTunnelData { .. }
                                            | KrpRpcMessage::LoopbackTunnelClosed { .. }
                                    ) {
                                        continue;
                                    }
                                    if let KrpRpcMessage::ClipboardData { ref text, .. } = msg {
                                        if let Ok(mut g) = client_reader.pushed_clipboard.write()
                                            && g.1 != *text {
                                                g.0 = g.0.saturating_add(1);
                                                g.1 = text.clone();
                                            }
                                        continue;
                                    }
                                }
                                // Intermediate `AppLaunchProgress` stages (< 100%) are informational;
                                // resolve RPC waiter on terminal message.
                                let is_intermediate = matches!(
                                    msg,
                                    KrpRpcMessage::AppLaunchProgress { progress_pct, .. } if progress_pct < 100
                                );
                                if !is_intermediate
                                    && let Ok(mut q) = client_reader.rpc_waiters.lock() {
                                        let matched = if let Some(id) = resp_id {
                                            q.remove(&id)
                                        } else if !matches!(msg, KrpRpcMessage::TargetsSnapshot { .. })
                                            && q.len() == 1
                                        {
                                            q.keys().next().copied().and_then(|k| q.remove(&k))
                                        } else {
                                            None
                                        };
                                        if let Some(waiter) = matched {
                                            let _ = waiter.send(msg);
                                        }
                                    }
                            }
                        }
                        WsFrame::Pong(_) => {}
                    }
                }

                let read_step = tokio::select! {
                    biased;
                    _ = dead_rx_r.changed() => {
                        if *dead_rx_r.borrow() {
                            Err(())
                        } else {
                            Ok(None)
                        }
                    }
                    r = tokio::time::timeout(Duration::from_secs(6), reader.read(&mut chunk)) => {
                        match r {
                            Ok(Ok(n)) if n > 0 => Ok(Some(n)),
                            _ => Err(()),
                        }
                    }
                };
                match read_step {
                    Ok(Some(n)) => {
                        last_rx_r.store(
                            session_started_at.elapsed().as_millis() as u64,
                            Ordering::Relaxed,
                        );
                        rx_buf.extend_from_slice(&chunk[..n]);
                    }
                    Ok(None) => {}
                    Err(()) => {
                        client_reader.connected.store(false, Ordering::SeqCst);
                        if let Ok(mut q) = client_reader.rpc_waiters.lock() {
                            q.clear();
                        }
                        let _ = dead_tx_r.send(true);
                        let _ = high_tx_reader.send(OutboundItem::Close);
                        break;
                    }
                }
            }
        });

        Ok(client)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Returns `true` if this KRP session completed X25519 + ChaCha20-Poly1305 E2EE negotiation.
    pub fn is_e2ee(&self) -> bool {
        self.e2ee_active
    }

    pub fn live_rtt_ms(&self) -> u32 {
        let r = self.live_rtt_ms.load(Ordering::Relaxed);
        if r > 0 { r } else { self.handshake_rtt_ms }
    }

    pub fn is_udp_active(&self) -> bool {
        self.udp_active.load(Ordering::Relaxed)
    }

    pub fn pipeline_telemetry(&self) -> ClientPipelineTelemetry {
        let host_telem = self
            .latest_qos_telemetry
            .read()
            .map(|g| *g)
            .unwrap_or_default();
        let dec_tenths = self.decode_tenths_ms.load(Ordering::Relaxed);
        ClientPipelineTelemetry {
            capture_ms: f32::from(host_telem.capture_tenths_ms) / 10.0,
            encode_ms: f32::from(host_telem.encode_tenths_ms) / 10.0,
            pacer_ms: f32::from(host_telem.pacer_tenths_ms) / 10.0,
            decode_ms: f32::from(dec_tenths) / 10.0,
            quality_tier: host_telem.quality_tier,
            fec_active: host_telem.fec_active(),
            fec_group_size: host_telem.fec_group_size,
            fec_recovered: self.fec_recovered_count.load(Ordering::Relaxed),
            degraded: host_telem.is_degraded(),
            still_mode: host_telem.is_still_mode(),
            rtx_debt_kb: host_telem.rtx_debt_kb,
        }
    }

    fn enrich_ack(&self, mut ack: VideoFrameAck) -> VideoFrameAck {
        ack.flags |= self.pending_ack_flags.swap(0, Ordering::Relaxed);
        if ack.jitter_ms == 0 && ack.rx_kbps_div8 == 0
            && let Ok(stats) = self.rx_arrival_stats.lock() {
                ack.jitter_ms = stats.jitter_ewma_ms.round().clamp(0.0, 65_535.0) as u16;
                ack.rx_kbps_div8 = stats.last_kbps_div8;
            }
        ack
    }

    fn record_inbound_arrival(&self, byte_len: usize, now: Instant) {
        let Ok(mut stats) = self.rx_arrival_stats.lock() else {
            return;
        };
        if let Some(prev_at) = stats.last_arrival {
            let gap_ms = now.saturating_duration_since(prev_at).as_secs_f64() * 1000.0;
            // Only measure inter-packet arrival jitter inside an active motion burst (`<= 75ms`).
            // Larger gaps represent intentional 0 KB/s static-screen skips followed by mouse movement!
            if gap_ms <= 75.0 && stats.last_gap_ms > 0.0 && stats.last_gap_ms <= 75.0 {
                let diff = (gap_ms - stats.last_gap_ms).abs();
                stats.jitter_ewma_ms = stats.jitter_ewma_ms * 0.85 + diff * 0.15;
            } else if gap_ms > 75.0 {
                stats.jitter_ewma_ms *= 0.85;
            }
            stats.last_gap_ms = gap_ms;
        }
        stats.last_arrival = Some(now);
        stats.window_bytes = stats.window_bytes.saturating_add(byte_len);
        let win_secs = now.saturating_duration_since(stats.window_start).as_secs_f64();
        if win_secs >= 0.45 {
            let kbps = ((stats.window_bytes as f64) * 8.0 / 1000.0) / win_secs;
            stats.last_kbps_div8 = ((kbps / 8.0).round().clamp(1.0, 65_535.0)) as u16;
            stats.window_start = now;
            stats.window_bytes = 0;
        }
    }

    pub fn cached_targets(&self) -> Vec<RemoteTargetSummary> {
        self.targets.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn cached_policy(&self) -> EntitlementPolicy {
        self.policy.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Rebinds the `KRP-UDP` socket onto the newly active OS network route (e.g. Wi-Fi <-> 5G
    /// switch) and triggers an immediate `UDP_PKT_RELAY_BIND` + `UDP_PKT_PROBE` migration burst.
    pub fn rebind_udp_fast_path(&self) -> bool {
        self.rebind_udp_fast_path_with_mode(!self.via_relay)
    }

    pub fn rebind_udp_fast_path_with_mode(&self, prefer_physical_nic: bool) -> bool {
        if !self.is_connected() {
            return false;
        }
        let Some(ref ep) = self.udp_fast_tx else {
            return false;
        };
        if self.addr.trim().starts_with("udp://") {
            ep.rebind_tx.send_modify(|v| *v = v.wrapping_add(1));
            return true;
        }
        crate::preflight::invalidate_udp_preflight_cache();
        if !crate::preflight::execute_udp_preflight().allows_peer(ep.peer_addr) {
            return false;
        }
        let Some((next_sock, _)) =
            bind_connected_client_udp_socket_with_mode(ep.peer_addr, prefer_physical_nic)
        else {
            return false;
        };
        if let Ok(mut g) = ep.sock.write() {
            *g = Arc::new(next_sock);
        } else {
            return false;
        }
        ep.rebind_tx.send_modify(|v| *v = v.wrapping_add(1));
        true
    }

    fn try_send_udp_ctrl_now(&self, raw: &[u8]) -> bool {
        if !self.udp_active.load(Ordering::Relaxed) {
            return false;
        }
        let Some(ref ep) = self.udp_fast_tx else {
            return false;
        };
        let Ok(dgram) = crate::udp_fast::seal_client_input_or_ack(&ep.cipher, raw) else {
            return false;
        };
        let Ok(sock) = ep.sock.read() else {
            return false;
        };
        sock.try_send(&dgram).is_ok()
    }

    /// Non-blocking binary input dispatch (`< 0.05ms` hot path; prefers zero-HOL `KRP-UDP` when active).
    pub fn send_input_now(&self, packet: &KrpInputPacket) -> Result<(), String> {
        if !self.is_connected() {
            return Err("remote peer disconnected".into());
        }
        let encoded = packet.encode();
        if self.try_send_udp_ctrl_now(&encoded) {
            return Ok(());
        }
        self.high_tx
            .send(OutboundItem::Binary(encoded))
            .map_err(|_| "remote send channel closed".to_owned())
    }

    pub fn send_multitouch(&self, slots: &[TouchSlotCommand], normalized: bool) -> Result<(), String> {
        self.send_input_now(&KrpInputPacket::Multitouch {
            normalized,
            slots: slots.to_vec(),
        })
    }

    pub fn send_nav_action(&self, code: NavActionCode) -> Result<(), String> {
        self.send_input_now(&KrpInputPacket::NavAction(code))
    }

    pub async fn call_rpc(&self, req: KrpRpcRequest, timeout_secs: u64) -> Result<KrpRpcMessage, String> {
        if !self.is_connected() {
            return Err("remote peer disconnected".to_owned());
        }
        let req_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        let mut val = serde_json::to_value(&req).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("req_id".to_owned(), serde_json::json!(req_id));
        }
        let json = serde_json::to_string(&val).map_err(|e| e.to_string())?;
        let (wait_tx, wait_rx) = oneshot::channel();
        {
            let mut q = self
                .rpc_waiters
                .lock()
                .map_err(|_| "rpc_waiters poisoned".to_owned())?;
            q.insert(req_id, wait_tx);
        }
        if self.tx.send(OutboundItem::Text(json)).is_err() {
            if let Ok(mut q) = self.rpc_waiters.lock() {
                q.remove(&req_id);
            }
            return Err("remote connection closed".to_owned());
        }

        let wait_result = tokio::time::timeout(Duration::from_secs(timeout_secs.max(1)), wait_rx).await;
        let msg = match wait_result {
            Ok(Ok(m)) => m,
            Ok(Err(_)) => return Err("remote connection closed while awaiting RPC".to_owned()),
            Err(_) => {
                if let Ok(mut q) = self.rpc_waiters.lock() {
                    q.remove(&req_id);
                }
                return Err("remote RPC timed out".to_owned());
            }
        };

        if let KrpRpcMessage::Error { message, .. } = msg {
            return Err(message);
        }
        Ok(msg)
    }

    pub async fn refresh_targets(&self) -> Result<Vec<RemoteTargetSummary>, String> {
        match self.call_rpc(KrpRpcRequest::ListTargets, 10).await? {
            KrpRpcMessage::TargetsSnapshot { targets } => Ok(targets),
            other => Err(format!("unexpected response: {other:?}")),
        }
    }

    pub async fn subscribe_stream(&self, target_id: &str, max_fps: u32) -> Result<(), String> {
        self.subscribe_stream_with_codecs(target_id, max_fps, Vec::new())
            .await
    }

    pub async fn subscribe_stream_with_codecs(
        &self,
        target_id: &str,
        max_fps: u32,
        accepted_codecs: Vec<VideoFrameCodec>,
    ) -> Result<(), String> {
        if let Ok(mut sub) = self.active_stream_sub.lock() {
            *sub = Some((target_id.to_owned(), max_fps, accepted_codecs.clone()));
        }
        self.frames.clear_h264();
        let clamped_fps = self.cached_policy().effective_fps(max_fps, !self.via_relay);
        let _ = self
            .call_rpc(
                KrpRpcRequest::SubscribeStream {
                    target_id: target_id.to_owned(),
                    max_fps: clamped_fps,
                    accepted_codecs,
                },
                10,
            )
            .await?;
        Ok(())
    }

    /// Returns `true` while a continuous video stream subscription is active on this connection.
    pub fn is_stream_subscribed(&self) -> bool {
        self.active_stream_sub
            .lock()
            .ok()
            .is_some_and(|sub| sub.is_some())
    }

    /// Returns `(current_frame_age_ms, p95_interval_ms)` ONLY when a continuous video stream is
    /// actively subscribed; returns `None` in zero-video on-demand snapshot mode (`docs/11` §14 T4).
    pub fn live_stream_frame_age_and_p95_ms(&self) -> Option<(u64, u64)> {
        if self.is_stream_subscribed() {
            self.frames.frame_age_and_p95_interval_ms()
        } else {
            None
        }
    }

    /// Pauses live frame transmission while keeping the authenticated KRP session warm in the
    /// background (`0 KB/s` idle traffic, `0ms` instant re-entry on next `subscribe_stream`).
    pub async fn unsubscribe_stream(&self) -> Result<(), String> {
        if let Ok(mut sub) = self.active_stream_sub.lock() {
            *sub = None;
        }
        self.frames.clear_h264();
        self.frames.reset_arrival();
        let _ = self.call_rpc(KrpRpcRequest::UnsubscribeStream, 5).await?;
        Ok(())
    }

    pub fn send_video_ack(&self, ack: VideoFrameAck) -> Result<(), String> {
        if !self.is_connected() {
            return Err("remote peer disconnected".into());
        }
        self.viewer_sends_acks.store(true, Ordering::Relaxed);
        self.decode_tenths_ms
            .store(ack.render_delay_ms.saturating_mul(10), Ordering::Relaxed);
        let enriched = self.enrich_ack(ack);
        let raw = enriched.encode_auto();
        if self.try_send_udp_ctrl_now(&raw) {
            return Ok(());
        }
        self.high_tx
            .send(OutboundItem::Binary(raw))
            .map_err(|_| "remote send channel closed".to_owned())
    }

    /// Sends a compact 8-byte `OP_VIDEO_ACK` with `VIDEO_ACK_FLAG_REQUEST_KEYFRAME` so the host
    /// emits a fresh IDR/keyframe immediately (zero RPC latency).
    pub fn request_keyframe(&self) -> Result<(), String> {
        self.request_keyframe_with_flags(0)
    }

    pub fn request_keyframe_with_loss_hint(&self) -> Result<(), String> {
        self.request_keyframe_with_flags(VIDEO_ACK_FLAG_UDP_LOSS_HINT)
    }

    fn request_keyframe_with_flags(&self, extra_flags: u8) -> Result<(), String> {
        if !self.is_connected() {
            return Err("remote peer disconnected".into());
        }
        let ack = VideoFrameAck {
            acked_seq: 0,
            flags: VIDEO_ACK_FLAG_REQUEST_KEYFRAME | extra_flags,
            render_delay_ms: 0,
            ..Default::default()
        };
        let raw = ack.encode().to_vec();
        let _ = self.try_send_udp_ctrl_now(&raw);
        self.high_tx
            .send(OutboundItem::Binary(raw))
            .map_err(|_| "remote send channel closed".to_owned())
    }

    pub async fn list_apps(&self, target_id: &str) -> Result<Vec<RemoteAppEntry>, String> {
        match self
            .call_rpc(
                KrpRpcRequest::ListApps {
                    target_id: target_id.to_owned(),
                },
                30,
            )
            .await?
        {
            KrpRpcMessage::AppsList { apps, .. } => Ok(apps),
            other => Err(format!("unexpected response: {other:?}")),
        }
    }

    pub async fn ensure_app_ready(
        &self,
        target_id: &str,
        package_name: &str,
        orientation: Option<String>,
    ) -> Result<(), String> {
        let _ = self
            .call_rpc(
                KrpRpcRequest::EnsureAppReady {
                    target_id: target_id.to_owned(),
                    package_name: package_name.to_owned(),
                    orientation,
                },
                90,
            )
            .await?;
        Ok(())
    }

    /// Streams a local `.apk` or `.apks` file in 256 KiB chunks with SHA-256 instant deduplication
    /// (`docs/08` §5.2) and installs it on `target_id`.
    pub async fn upload_and_install_package(
        &self,
        package_path: &Path,
        target_id: &str,
        auto_launch: bool,
    ) -> Result<(Option<String>, String, bool), String> {
        self.upload_chunked_internal(package_path, target_id, auto_launch, None, None)
            .await
    }

    /// Remotely signs out a desktop host's account (permitted only from a same-account mobile client).
    pub async fn sign_out_host_account(&self) -> Result<(), String> {
        match self.call_rpc(KrpRpcRequest::SignOutHostAccount, 8).await? {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected signout reply: {other:?}")),
        }
    }

    pub fn was_kicked_by_host(&self) -> bool {
        self.kicked_by_host.load(Ordering::SeqCst)
    }

    pub fn kicked_by_host_reason(&self) -> Option<String> {
        self.kicked_reason.read().ok().and_then(|g| g.clone())
    }

    /// Queries supported OS display modes `(current, original, modes)` for `target_id`.
    pub async fn list_display_modes(
        &self,
        target_id: &str,
    ) -> Result<((u32, u32), (u32, u32), Vec<kuku_proto::DisplayResolutionOption>), String> {
        match self
            .call_rpc(
                KrpRpcRequest::ListDisplayModes {
                    target_id: target_id.to_owned(),
                },
                6,
            )
            .await?
        {
            KrpRpcMessage::DisplayModes {
                current,
                original,
                modes,
                ..
            } => Ok((current, original, modes)),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected display modes reply: {other:?}")),
        }
    }

    /// Switches the controlled host's physical/virtual display resolution (`0, 0` = restore original).
    pub async fn set_display_resolution(
        &self,
        target_id: &str,
        width: u32,
        height: u32,
    ) -> Result<String, String> {
        match self
            .call_rpc(
                KrpRpcRequest::SetDisplayResolution {
                    target_id: target_id.to_owned(),
                    width,
                    height,
                },
                10,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { detail, .. } => Ok(detail),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected set display resolution reply: {other:?}")),
        }
    }

    /// Streams any local file in 256 KiB chunks with SHA-256 deduplication to `target_id`'s
    /// shared directory (`/sdcard/Download/KukuShare/` on VMs, `Download/KuKuShare` on Android).
    pub async fn upload_and_push_file(
        &self,
        file_path: &Path,
        target_id: &str,
    ) -> Result<(String, bool), String> {
        self.upload_and_push_file_to(file_path, target_id, None)
            .await
    }

    /// Streams any local file in 256 KiB chunks with SHA-256 deduplication into a specific
    /// `dest_dir` on `target_id` (falling back to the default shared directory when `None`).
    pub async fn upload_and_push_file_to(
        &self,
        file_path: &Path,
        target_id: &str,
        dest_dir: Option<&str>,
    ) -> Result<(String, bool), String> {
        let (_pkg, detail, dedup) = self
            .upload_chunked_internal(file_path, target_id, false, Some("file"), dest_dir)
            .await?;
        Ok((detail, dedup))
    }

    async fn upload_chunked_internal(
        &self,
        package_path: &Path,
        target_id: &str,
        auto_launch: bool,
        transfer_kind: Option<&str>,
        dest_dir: Option<&str>,
    ) -> Result<(Option<String>, String, bool), String> {
        Box::pin(self.upload_chunked_internal_unboxed(
            package_path,
            target_id,
            auto_launch,
            transfer_kind,
            dest_dir,
        ))
        .await
    }

    async fn upload_chunked_internal_unboxed(
        &self,
        package_path: &Path,
        target_id: &str,
        auto_launch: bool,
        transfer_kind: Option<&str>,
        dest_dir: Option<&str>,
    ) -> Result<(Option<String>, String, bool), String> {
        let meta = fs::metadata(package_path)
            .map_err(|e| format!("unable to stat {}: {e}", package_path.display()))?;
        let total_bytes = meta.len();
        let file_name = package_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "upload.bin".to_owned());
        let path_owned = package_path.to_path_buf();
        let sha256 = tokio::task::spawn_blocking(move || sha256_file_hex(&path_owned))
            .await
            .map_err(|e| format!("hashing task failed: {e}"))?
            .map_err(|e| format!("unable to read {}: {e}", package_path.display()))?;
        let upload_id = uuid::Uuid::new_v4().to_string();

        let init_resp = self
            .call_rpc(
                KrpRpcRequest::UploadPackageInit {
                    upload_id: upload_id.clone(),
                    target_id: target_id.to_owned(),
                    file_name,
                    total_bytes,
                    sha256,
                    auto_launch,
                    transfer_kind: transfer_kind.map(str::to_owned),
                    dest_dir: dest_dir.map(str::to_owned),
                },
                15,
            )
            .await?;

        let dedup_hit = match init_resp {
            KrpRpcMessage::UploadReady {
                instant_dedup_hit, ..
            } => instant_dedup_hit,
            other => return Err(format!("unexpected UploadPackageInit reply: {other:?}")),
        };

        if !dedup_hit {
            let mut file = fs::File::open(package_path)
                .map_err(|e| format!("unable to open {}: {e}", package_path.display()))?;
            let mut buf = vec![0u8; APK_UPLOAD_CHUNK_BYTES];
            let mut offset = 0u64;
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| format!("chunk read failed: {e}"))?;
                if n == 0 {
                    break;
                }
                let b64 = base64_encode(&buf[..n]);
                let _ = self
                    .call_rpc(
                        KrpRpcRequest::UploadPackageChunk {
                            upload_id: upload_id.clone(),
                            offset,
                            data_base64: b64,
                        },
                        30,
                    )
                    .await?;
                offset = offset.saturating_add(n as u64);
            }
        }

        match self
            .call_rpc(KrpRpcRequest::UploadPackageCommit { upload_id }, 120)
            .await?
        {
            KrpRpcMessage::InstallStatus {
                package_name,
                status,
                detail,
                ..
            } => {
                if status == "succeeded" || status == "user_confirm_required" {
                    Ok((package_name, detail, dedup_hit))
                } else {
                    Err(detail)
                }
            }
            other => Err(format!("unexpected commit reply: {other:?}")),
        }
    }

    pub fn disconnect(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.udp_active.store(false, Ordering::Relaxed);
        if let Ok(mut q) = self.rpc_waiters.lock() {
            q.clear();
        }
        let _ = self.high_tx.send(OutboundItem::Close);
        let _ = self.dead_tx.send(true);
    }

    pub fn subscribe_disconnect(&self) -> watch::Receiver<bool> {
        self.dead_tx.subscribe()
    }

    pub fn send_hid_key_with_modifiers(
        &self,
        usb_hid_usage: u16,
        pressed: bool,
        modifiers: u8,
    ) -> Result<(), String> {
        let encoded = KrpInputPacket::HidKey {
            usb_hid_usage,
            pressed,
            modifiers,
        }
        .encode();
        self.high_tx
            .send(OutboundItem::Binary(encoded))
            .map_err(|_| "remote connection closed".to_owned())
    }

    pub fn send_hid_key(&self, usb_hid_usage: u16, pressed: bool) -> Result<(), String> {
        self.send_hid_key_with_modifiers(usb_hid_usage, pressed, 0)
    }

    pub fn send_pointer_mouse(
        &self,
        relative: bool,
        buttons: u8,
        x_or_dx: i32,
        y_or_dy: i32,
    ) -> Result<(), String> {
        self.send_input_now(&KrpInputPacket::PointerMouse {
            relative,
            buttons,
            x_or_dx,
            y_or_dy,
        })
    }

    pub fn send_wheel_scroll(&self, line_units: bool, dx: f32, dy: f32) -> Result<(), String> {
        self.send_input_now(&KrpInputPacket::WheelScroll {
            line_units,
            dx,
            dy,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_gamepad(
        &self,
        buttons: u32,
        lx: i16,
        ly: i16,
        rx: i16,
        ry: i16,
        lt: u16,
        rt: u16,
    ) -> Result<(), String> {
        self.send_input_now(&KrpInputPacket::Gamepad {
            buttons,
            lx,
            ly,
            rx,
            ry,
            lt,
            rt,
        })
    }

    pub fn latest_cursor_shape(&self) -> CursorShapeSync {
        self.latest_cursor
            .read()
            .map(|g| *g)
            .unwrap_or_default()
    }

    pub fn subscribe_audio(&self) -> watch::Receiver<u64> {
        self.audio_notify.subscribe()
    }

    pub fn drain_audio_packets(&self, after_seq: u32) -> (u32, Vec<Arc<Vec<u8>>>) {
        let Ok(mut q) = self.audio_rx_ring.lock() else {
            return (after_seq, Vec::new());
        };
        if q.is_empty() {
            return (after_seq, Vec::new());
        }
        let mut cur_seq = after_seq;
        let mut out = Vec::new();
        while let Some((seq, pkt)) = q.pop_front() {
            if cur_seq == 0 || seq.wrapping_sub(cur_seq) < 0x8000_0000 && seq != cur_seq {
                cur_seq = seq;
                out.push(pkt);
            }
        }
        (cur_seq, out)
    }

    pub fn pushed_clipboard_since(&self, since_seq: u64) -> Option<(u64, String)> {
        let guard = self.pushed_clipboard.read().ok()?;
        if guard.0 > since_seq && !guard.1.is_empty() {
            Some((guard.0, guard.1.clone()))
        } else {
            None
        }
    }

    pub async fn set_stream_quality(
        &self,
        target_id: &str,
        preset: StreamQualityPreset,
        max_fps: Option<u32>,
        max_height_px: Option<u32>,
        bitrate_kbps: Option<u32>,
    ) -> Result<(), String> {
        if let Ok(mut q) = self.active_quality.lock() {
            *q = Some((target_id.to_owned(), preset, max_fps, max_height_px, bitrate_kbps));
        }
        let clamped_fps = max_fps.map(|f| self.cached_policy().effective_fps(f, !self.via_relay));
        match self
            .call_rpc(
                KrpRpcRequest::SetStreamQuality {
                    target_id: target_id.to_owned(),
                    preset,
                    max_fps: clamped_fps,
                    max_height_px,
                    bitrate_kbps,
                },
                5,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected SetStreamQuality reply: {other:?}")),
        }
    }

    /// Clones active stream subscription, quality settings, and clipboard sync from `prev` onto `self`
    /// and pre-warms the first keyframe so hot-swapping from Relay to Direct P2P has 0ms black screen!
    pub async fn clone_stream_state_from(&self, prev: &KrpRemoteClient) {
        if prev.auto_clipboard_enabled.load(Ordering::Relaxed) {
            let _ = self.set_auto_clipboard(true).await;
        }
        let sub_opt = prev.active_stream_sub.lock().ok().and_then(|g| g.clone());
        if let Some((tid, max_fps, codecs)) = sub_opt
            && self
                .subscribe_stream_with_codecs(&tid, max_fps, codecs)
                .await
                .is_ok()
            {
                if let Some((q_tid, preset, q_fps, q_h, q_br)) =
                    prev.active_quality.lock().ok().and_then(|g| g.clone())
                    && q_tid == tid {
                        let _ = self.set_stream_quality(&tid, preset, q_fps, q_h, q_br).await;
                    }
                let _ = self.request_keyframe();
                let deadline = Instant::now() + Duration::from_millis(420);
                while Instant::now() < deadline {
                    if self.frames.latest_seq().is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            }
    }

    pub async fn send_key_combo(&self, target_id: &str, combo: &str) -> Result<String, String> {
        match self
            .call_rpc(
                KrpRpcRequest::SendKeyCombo {
                    target_id: target_id.to_owned(),
                    combo: combo.to_owned(),
                },
                5,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { detail, .. } => Ok(detail),
            other => Err(format!("unexpected SendKeyCombo reply: {other:?}")),
        }
    }

    pub async fn set_auto_clipboard(&self, enabled: bool) -> Result<(), String> {
        self.auto_clipboard_enabled.store(enabled, Ordering::Relaxed);
        match self
            .call_rpc(KrpRpcRequest::SetAutoClipboard { enabled }, 5)
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected SetAutoClipboard reply: {other:?}")),
        }
    }

    pub fn send_text_commit(&self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let encoded = KrpInputPacket::TextCommit(text.to_owned()).encode();
        self.high_tx
            .send(OutboundItem::Binary(encoded))
            .map_err(|_| "remote connection closed".to_owned())
    }

    pub async fn get_clipboard(&self, target_id: &str) -> Result<String, String> {
        match self
            .call_rpc(
                KrpRpcRequest::GetClipboard {
                    target_id: target_id.to_owned(),
                },
                5,
            )
            .await?
        {
            KrpRpcMessage::ClipboardData { text, .. } => Ok(text),
            other => Err(format!("unexpected GetClipboard reply: {other:?}")),
        }
    }

    pub async fn set_clipboard(&self, target_id: &str, text: &str) -> Result<(), String> {
        match self
            .call_rpc(
                KrpRpcRequest::SetClipboard {
                    target_id: target_id.to_owned(),
                    text: text.to_owned(),
                },
                5,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected SetClipboard reply: {other:?}")),
        }
    }

    pub async fn set_blackout_keepawake(&self, target_id: &str, enabled: bool) -> Result<(), String> {
        match self
            .call_rpc(
                KrpRpcRequest::SetBlackoutKeepAwake {
                    target_id: target_id.to_owned(),
                    enabled,
                },
                5,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected SetBlackoutKeepAwake reply: {other:?}")),
        }
    }

    pub async fn capture_thumbnail(&self, target_id: &str, max_width: u32) -> Result<String, String> {
        let (_, _, png_base64) = self.capture_snapshot_png(target_id, max_width).await?;
        Ok(format!("data:image/png;base64,{png_base64}"))
    }

    /// Captures an on-demand PNG snapshot directly on the remote host (`120..=2560` px width) and
    /// returns `(snapshot_width, snapshot_height, png_base64)` without starting continuous 60fps streaming.
    pub async fn capture_snapshot_png(
        &self,
        target_id: &str,
        max_width: u32,
    ) -> Result<(u32, u32, String), String> {
        let snap = self
            .capture_snapshot_png_ex(target_id, max_width, None, false)
            .await?;
        Ok((snap.width, snap.height, snap.png_base64))
    }

    /// Extended on-demand snapshot capture supporting region-of-interest `crop`, `mcp_origin` permission
    /// enforcement, exact `(source_width, source_height)`, `frame_seq`, and 64-bit perceptual `dhash64`.
    pub async fn capture_snapshot_png_ex(
        &self,
        target_id: &str,
        max_width: u32,
        crop: Option<kuku_proto::CropRect>,
        mcp_origin: bool,
    ) -> Result<RemoteCapturedSnapshot, String> {
        match self
            .call_rpc(
                KrpRpcRequest::CaptureThumbnail {
                    target_id: target_id.to_owned(),
                    max_width,
                    crop,
                    mcp_origin,
                },
                8,
            )
            .await?
        {
            KrpRpcMessage::ThumbnailFrame {
                width,
                height,
                png_base64,
                source_width,
                source_height,
                frame_seq,
                dhash64,
                ..
            } => Ok(RemoteCapturedSnapshot {
                width,
                height,
                source_width: if source_width > 0 { source_width } else { width },
                source_height: if source_height > 0 { source_height } else { height },
                frame_seq,
                dhash64,
                png_base64,
            }),
            KrpRpcMessage::Error { code, message } => Err(format!("{code}: {message}")),
            other => Err(format!("unexpected CaptureThumbnail reply: {other:?}")),
        }
    }

    /// Queries the semantic accessibility / window UI tree (`kuku_ui_tree`, `docs/11` §10.1 & §14 `T4`).
    pub async fn inspect_ui_tree(
        &self,
        target_id: &str,
        max_depth: u8,
        max_nodes: u16,
        clickable_only: bool,
        mcp_origin: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        match self
            .call_rpc(
                KrpRpcRequest::InspectUiTree {
                    target_id: target_id.to_owned(),
                    max_depth,
                    max_nodes,
                    clickable_only,
                    mcp_origin,
                },
                8,
            )
            .await?
        {
            KrpRpcMessage::UiTreeSnapshot {
                root_window,
                monitor_width,
                monitor_height,
                nodes,
                truncated,
                ..
            } => Ok((root_window, monitor_width, monitor_height, nodes, truncated)),
            KrpRpcMessage::Error { code, message } => Err(format!("{code}: {message}")),
            other => Err(format!("unexpected InspectUiTree reply: {other:?}")),
        }
    }

    /// Releases any pressed mouse buttons, modifier keys, and touch slots immediately (`docs/11` §8.4).
    pub fn release_held_inputs_now(&self) {
        let _ = self.send_input_now(&KrpInputPacket::PointerMouse {
            relative: true,
            buttons: 0,
            x_or_dx: 0,
            y_or_dy: 0,
        });
        for modifier_usage in [0xE0u16, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7] {
            let _ = self.send_input_now(&KrpInputPacket::HidKey {
                usb_hid_usage: modifier_usage,
                pressed: false,
                modifiers: 0,
            });
        }
        let mut release_slots = Vec::with_capacity(10);
        for slot in 0..10u32 {
            release_slots.push(TouchSlotCommand {
                slot,
                tracking_id: -1,
                x: 0,
                y: 0,
                pressure: 0,
            });
        }
        let _ = self.send_input_now(&KrpInputPacket::Multitouch {
            normalized: true,
            slots: release_slots,
        });
    }

    pub async fn list_files(
        &self,
        target_id: &str,
        path: Option<&str>,
    ) -> Result<RemoteFilesListing, String> {
        match self
            .call_rpc(
                KrpRpcRequest::ListFiles {
                    target_id: target_id.to_owned(),
                    path: path.map(str::to_owned),
                },
                15,
            )
            .await?
        {
            KrpRpcMessage::FilesList {
                target_id,
                current_path,
                parent_path,
                entries,
            } => Ok(RemoteFilesListing {
                target_id,
                current_path,
                parent_path,
                entries,
            }),
            other => Err(format!("unexpected ListFiles reply: {other:?}")),
        }
    }

    pub async fn create_dir(&self, target_id: &str, path: &str) -> Result<(), String> {
        match self
            .call_rpc(
                KrpRpcRequest::CreateDir {
                    target_id: target_id.to_owned(),
                    path: path.to_owned(),
                },
                15,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected CreateDir reply: {other:?}")),
        }
    }

    pub async fn delete_file(&self, target_id: &str, path: &str) -> Result<(), String> {
        match self
            .call_rpc(
                KrpRpcRequest::DeleteFile {
                    target_id: target_id.to_owned(),
                    path: path.to_owned(),
                },
                15,
            )
            .await?
        {
            KrpRpcMessage::ActionOk { .. } => Ok(()),
            other => Err(format!("unexpected DeleteFile reply: {other:?}")),
        }
    }

    /// Downloads a remote file in 256 KiB chunks to `local_dir/<remote_file_name>` and verifies SHA-256.
    pub async fn download_remote_file_to_dir(
        &self,
        target_id: &str,
        remote_path: &str,
        local_dir: &Path,
    ) -> Result<(String, u64), String> {
        Box::pin(self.download_remote_file_to_dir_unboxed(target_id, remote_path, local_dir)).await
    }

    async fn download_remote_file_to_dir_unboxed(
        &self,
        target_id: &str,
        remote_path: &str,
        local_dir: &Path,
    ) -> Result<(String, u64), String> {
        let transfer_id = uuid::Uuid::new_v4().to_string();
        let init_resp = self
            .call_rpc(
                KrpRpcRequest::DownloadFileInit {
                    transfer_id: transfer_id.clone(),
                    target_id: target_id.to_owned(),
                    remote_path: remote_path.to_owned(),
                },
                60,
            )
            .await?;

        let (file_name, total_bytes, expected_sha) = match init_resp {
            KrpRpcMessage::DownloadReady {
                file_name,
                total_bytes,
                sha256,
                ..
            } => (file_name, total_bytes, sha256),
            other => return Err(format!("unexpected DownloadFileInit reply: {other:?}")),
        };

        const MAX_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024;
        if total_bytes > MAX_DOWNLOAD_BYTES {
            let _ = self
                .call_rpc(KrpRpcRequest::DownloadFileClose { transfer_id }, 5)
                .await;
            return Err("remote file exceeds 16 GiB safety limit".into());
        }

        let safe_name = Path::new(&file_name)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| {
                s.chars()
                    .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c })
                    .collect::<String>()
            })
            .map(|s| s.trim().trim_matches('.').to_owned())
            .filter(|s| !s.is_empty() && s != "." && s != "..")
            .unwrap_or_else(|| "download.bin".to_owned());
        if let Err(e) = fs::create_dir_all(local_dir) {
            let _ = self
                .call_rpc(KrpRpcRequest::DownloadFileClose { transfer_id }, 5)
                .await;
            return Err(format!("cannot create local directory: {e}"));
        }
        let final_dest = local_dir.join(&safe_name);
        let temp_dest = local_dir.join(format!(".{safe_name}.{transfer_id}.part"));

        let res = async {
            let mut out = fs::File::create(&temp_dest)
                .map_err(|e| format!("unable to create local file {}: {e}", temp_dest.display()))?;
            let mut offset = 0u64;
            while offset < total_bytes {
                let len = ((total_bytes - offset).min(APK_UPLOAD_CHUNK_BYTES as u64)) as u32;
                let msg = self
                    .call_rpc(
                        KrpRpcRequest::DownloadFileChunk {
                            transfer_id: transfer_id.clone(),
                            offset,
                            length: len,
                        },
                        30,
                    )
                    .await?;
                match msg {
                    KrpRpcMessage::DownloadChunk {
                        eof,
                        data_base64,
                        ..
                    } => {
                        let bytes = base64_decode(&data_base64)
                            .ok_or_else(|| "invalid base64 in download chunk".to_owned())?;
                        if !bytes.is_empty() {
                            out.write_all(&bytes)
                                .map_err(|e| format!("local write failed: {e}"))?;
                            offset = offset.saturating_add(bytes.len() as u64);
                        }
                        if eof || bytes.is_empty() {
                            break;
                        }
                    }
                    other => return Err(format!("unexpected DownloadFileChunk reply: {other:?}")),
                }
            }
            drop(out);
            let temp_check = temp_dest.clone();
            let actual_sha = tokio::task::spawn_blocking(move || sha256_file_hex(&temp_check))
                .await
                .map_err(|e| format!("hashing failed: {e}"))?
                .map_err(|e| format!("unable to read downloaded file: {e}"))?;
            if actual_sha != expected_sha {
                return Err(format!(
                    "SHA-256 mismatch (expected {expected_sha}, got {actual_sha})"
                ));
            }
            fs::rename(&temp_dest, &final_dest)
                .map_err(|e| format!("unable to save {}: {e}", final_dest.display()))?;
            Ok((final_dest.to_string_lossy().into_owned(), total_bytes))
        }
        .await;

        if res.is_err() {
            let _ = fs::remove_file(&temp_dest);
        }
        let _ = self
            .call_rpc(KrpRpcRequest::DownloadFileClose { transfer_id }, 5)
            .await;
        res
    }

    pub fn cached_terminals(&self) -> Vec<RemoteTerminalSummary> {
        self.terminals
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn subscribe_terminal_events(&self) -> watch::Receiver<u64> {
        self.term_notify.subscribe()
    }

    pub fn latest_input_ack(&self) -> Option<(u64, InputAckPacket)> {
        self.last_input_ack.read().ok().and_then(|g| *g)
    }

    pub async fn list_terminals(&self, target_id: &str) -> Result<Vec<RemoteTerminalSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::ListTerminals {
                    target_id: target_id.to_owned(),
                },
                10,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalsSnapshot { sessions, .. } => {
                if let Ok(mut g) = self.terminals.write() {
                    *g = sessions.clone();
                }
                Ok(sessions)
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected list_terminals reply: {other:?}")),
        }
    }

    pub async fn check_terminal_environment(&self, target_id: &str) -> Result<KrpRpcMessage, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::CheckTerminalEnvironment {
                    target_id: target_id.to_owned(),
                },
                10,
            )
            .await?;
        match resp {
            env @ KrpRpcMessage::TerminalEnvironment { .. } => Ok(env),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected check_terminal_environment reply: {other:?}")),
        }
    }

    pub async fn verify_terminal_access(
        &self,
        target_id: &str,
        credential: &str,
        unlock_desktop: bool,
    ) -> Result<(bool, u8, u8, String), String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::VerifyTerminalAccess {
                    target_id: target_id.to_owned(),
                    credential: credential.to_owned(),
                    unlock_desktop,
                },
                12,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalAccessResult {
                verified,
                attempts_used,
                max_attempts,
                message,
                ..
            } => Ok((verified, attempts_used, max_attempts, message)),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected verify_terminal_access reply: {other:?}")),
        }
    }

    pub async fn open_local_terminal_co_view(
        &self,
        target_id: &str,
        term_id: &str,
    ) -> Result<String, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::OpenLocalTerminalCoView {
                    target_id: target_id.to_owned(),
                    term_id: term_id.to_owned(),
                },
                12,
            )
            .await?;
        match resp {
            KrpRpcMessage::ActionOk { detail, .. } => Ok(detail),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected open_local_terminal_co_view reply: {other:?}")),
        }
    }

    pub async fn create_virtual_display(
        &self,
        width: u32,
        height: u32,
        refresh_rate: u32,
        hi_dpi: bool,
        name: Option<String>,
    ) -> Result<Vec<RemoteTargetSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::CreateVirtualDisplay {
                    width,
                    height,
                    refresh_rate,
                    hi_dpi,
                    name,
                },
                15,
            )
            .await?;
        match resp {
            KrpRpcMessage::TargetsSnapshot { targets } => {
                if let Ok(mut g) = self.targets.write() {
                    *g = targets.clone();
                }
                Ok(targets)
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected create_virtual_display reply: {other:?}")),
        }
    }

    pub async fn remove_virtual_display(
        &self,
        target_id: &str,
    ) -> Result<Vec<RemoteTargetSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::RemoveVirtualDisplay {
                    target_id: target_id.to_owned(),
                },
                12,
            )
            .await?;
        match resp {
            KrpRpcMessage::TargetsSnapshot { targets } => {
                if let Ok(mut g) = self.targets.write() {
                    *g = targets.clone();
                }
                Ok(targets)
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected remove_virtual_display reply: {other:?}")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_terminal(
        &self,
        target_id: &str,
        custom_title: Option<String>,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        persistent: bool,
        mcp_origin: bool,
    ) -> Result<(RemoteTerminalSummary, u16, String, Vec<u8>), String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::OpenTerminal {
                    target_id: target_id.to_owned(),
                    custom_title,
                    shell,
                    cols,
                    rows,
                    cwd,
                    env: HashMap::new(),
                    persistent,
                    mcp_origin,
                },
                15,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalAttached {
                summary,
                term_num,
                hydrate_mode,
                payload_base64,
                ..
            } => {
                let payload = base64_decode(&payload_base64).unwrap_or_default();
                if let Ok(mut g) = self.terminals.write() {
                    if let Some(existing) = g.iter_mut().find(|s| s.term_id == summary.term_id) {
                        *existing = summary.clone();
                    } else {
                        g.push(summary.clone());
                    }
                }
                Ok((summary, term_num, hydrate_mode, payload))
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected open_terminal reply: {other:?}")),
        }
    }

    pub async fn attach_terminal(
        &self,
        target_id: &str,
        term_id: &str,
        cols: u16,
        rows: u16,
        known_offset: Option<u64>,
    ) -> Result<(RemoteTerminalSummary, u16, String, Vec<u8>), String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::AttachTerminal {
                    target_id: target_id.to_owned(),
                    term_id: term_id.to_owned(),
                    cols,
                    rows,
                    known_offset,
                },
                15,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalAttached {
                summary,
                term_num,
                hydrate_mode,
                payload_base64,
                ..
            } => {
                let payload = base64_decode(&payload_base64).unwrap_or_default();
                if let Ok(mut g) = self.terminals.write() {
                    if let Some(existing) = g.iter_mut().find(|s| s.term_id == summary.term_id) {
                        *existing = summary.clone();
                    } else {
                        g.push(summary.clone());
                    }
                }
                Ok((summary, term_num, hydrate_mode, payload))
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected attach_terminal reply: {other:?}")),
        }
    }

    pub async fn detach_terminal(
        &self,
        target_id: &str,
        term_id: &str,
    ) -> Result<Vec<RemoteTerminalSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::DetachTerminal {
                    target_id: target_id.to_owned(),
                    term_id: term_id.to_owned(),
                },
                10,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalsSnapshot { sessions, .. } => {
                if let Ok(mut g) = self.terminals.write() {
                    *g = sessions.clone();
                }
                Ok(sessions)
            }
            KrpRpcMessage::ActionOk { .. } => Ok(self.cached_terminals()),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected detach_terminal reply: {other:?}")),
        }
    }

    pub async fn rename_terminal(
        &self,
        target_id: &str,
        term_id: &str,
        custom_title: Option<String>,
    ) -> Result<Vec<RemoteTerminalSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::RenameTerminal {
                    target_id: target_id.to_owned(),
                    term_id: term_id.to_owned(),
                    custom_title,
                },
                10,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalsSnapshot { sessions, .. } => {
                if let Ok(mut g) = self.terminals.write() {
                    *g = sessions.clone();
                }
                Ok(sessions)
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected rename_terminal reply: {other:?}")),
        }
    }

    pub async fn close_terminal(
        &self,
        target_id: &str,
        term_id: &str,
        force_kill: bool,
    ) -> Result<Vec<RemoteTerminalSummary>, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::CloseTerminal {
                    target_id: target_id.to_owned(),
                    term_id: term_id.to_owned(),
                    force_kill,
                },
                10,
            )
            .await?;
        match resp {
            KrpRpcMessage::TerminalsSnapshot { sessions, .. } => {
                if let Ok(mut g) = self.terminals.write() {
                    *g = sessions.clone();
                }
                Ok(sessions)
            }
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected close_terminal reply: {other:?}")),
        }
    }

    pub fn send_terminal_input(&self, term_num: u16, data: &[u8]) -> Result<(), String> {
        if !self.is_connected() {
            return Err("disconnected".into());
        }
        let mut offset = 0usize;
        while offset < data.len() {
            let end = (offset + kuku_proto::MAX_TERM_DATA_CHUNK).min(data.len());
            let pkt = encode_term_data(term_num, 0, &data[offset..end]);
            self.high_tx
                .send(OutboundItem::Binary(pkt))
                .map_err(|_| "disconnected".to_owned())?;
            offset = end;
        }
        Ok(())
    }

    pub fn send_terminal_resize(
        &self,
        term_num: u16,
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> Result<(), String> {
        if !self.is_connected() {
            return Err("disconnected".into());
        }
        let pkt = TermResizePacket {
            term_num,
            cols,
            rows,
            pixel_width,
            pixel_height,
        };
        self.high_tx
            .send(OutboundItem::Binary(pkt.encode().to_vec()))
            .map_err(|_| "disconnected".to_owned())
    }

    pub fn send_terminal_ack(
        &self,
        term_num: u16,
        consumed_offset: u64,
        window_bytes: u32,
    ) -> Result<(), String> {
        if !self.is_connected() {
            return Err("disconnected".into());
        }
        let pkt = TermAckPacket {
            term_num,
            consumed_offset,
            window_bytes,
        };
        self.high_tx
            .send(OutboundItem::Binary(pkt.encode().to_vec()))
            .map_err(|_| "disconnected".to_owned())
    }

    pub fn send_terminal_signal(&self, term_num: u16, signal: TermSignalCode) -> Result<(), String> {
        if !self.is_connected() {
            return Err("disconnected".into());
        }
        let pkt = TermSignalPacket { term_num, signal };
        self.high_tx
            .send(OutboundItem::Binary(pkt.encode().to_vec()))
            .map_err(|_| "disconnected".to_owned())
    }

    /// Drains queued PTY output for `term_num`, automatically emitting an `OP_TERM_ACK` (`256 KiB` window)
    /// when bytes are consumed so credit-based flow control stays smooth!
    #[allow(clippy::type_complexity)]
    pub fn drain_terminal_output(
        &self,
        term_num: u16,
    ) -> (Vec<u8>, Option<u64>, Option<(Option<i32>, String)>) {
        let mut combined = Vec::new();
        let mut latest_end_offset = None;
        if let Ok(mut map) = self.term_rx_buffers.lock()
            && let Some(q) = map.get_mut(&term_num) {
                while let Some((off, bytes)) = q.pop_front() {
                    latest_end_offset = Some(off.saturating_add(bytes.len() as u64));
                    combined.extend_from_slice(&bytes);
                }
            }
        if let Some(consumed) = latest_end_offset {
            let _ = self.send_terminal_ack(term_num, consumed, DEFAULT_TERM_WINDOW_BYTES);
        }
        let exit_info = self
            .term_exits
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&term_num));
        (combined, latest_end_offset, exit_info)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn exec_command(
        &self,
        target_id: &str,
        command: &str,
        shell: Option<String>,
        cwd: Option<String>,
        env: HashMap<String, String>,
        timeout_ms: Option<u64>,
        max_output_bytes: Option<u32>,
        mcp_origin: bool,
    ) -> Result<crate::pty::ExecCommandOutcome, String> {
        let req_tag = uuid::Uuid::new_v4().simple().to_string();
        let wait_secs = (timeout_ms.unwrap_or(30_000) / 1000).saturating_add(8).clamp(10, 310);
        let resp = self
            .call_rpc(
                KrpRpcRequest::ExecCommand {
                    req_tag,
                    target_id: target_id.to_owned(),
                    command: command.to_owned(),
                    shell,
                    cwd,
                    env,
                    timeout_ms,
                    max_output_bytes,
                    mcp_origin,
                },
                wait_secs,
            )
            .await?;
        match resp {
            KrpRpcMessage::ExecCommandResult {
                exit_code,
                timed_out,
                stdout,
                stderr,
                truncated,
                duration_ms,
                ..
            } => Ok(crate::pty::ExecCommandOutcome {
                exit_code,
                timed_out,
                stdout,
                stderr,
                truncated,
                duration_ms,
            }),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected exec_command reply: {other:?}")),
        }
    }

    pub async fn get_system_telemetry(&self, target_id: &str) -> Result<RemoteSystemTelemetry, String> {
        let resp = self
            .call_rpc(
                KrpRpcRequest::GetSystemTelemetry {
                    target_id: target_id.to_owned(),
                },
                10,
            )
            .await?;
        match resp {
            KrpRpcMessage::SystemTelemetry { telemetry, .. } => Ok(telemetry),
            KrpRpcMessage::Error { message, .. } => Err(message),
            other => Err(format!("unexpected telemetry reply: {other:?}")),
        }
    }

    /// Forwards an OAuth browser callback request (`http://localhost:<port>/callback?...`) across the E2EE KRP tunnel
    /// into the remote host's `127.0.0.1:<port>` listener and returns the HTTP response bytes (`docs/11` §6.4.1).
    pub async fn forward_oauth_callback_once(
        &self,
        target_id: &str,
        remote_loopback_port: u16,
        http_request_bytes: &[u8],
    ) -> Result<Vec<u8>, String> {
        let tunnel_id = format!("tun-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let open_resp = self
            .call_rpc(
                KrpRpcRequest::OpenLoopbackTunnel {
                    tunnel_id: tunnel_id.clone(),
                    target_id: target_id.to_owned(),
                    remote_loopback_port,
                    ttl_secs: Some(30),
                },
                8,
            )
            .await?;
        if let KrpRpcMessage::Error { message, .. } = open_resp {
            return Err(message);
        }
        let _ = self
            .call_rpc(
                KrpRpcRequest::LoopbackTunnelWrite {
                    tunnel_id: tunnel_id.clone(),
                    data_base64: base64_encode(http_request_bytes),
                    eof: true,
                },
                8,
            )
            .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
        while tokio::time::Instant::now() < deadline {
            if let Ok(g) = self.loopback_tunnel_rx.lock()
                && let Some(buf) = g.get(&tunnel_id)
                    && !buf.is_empty() {
                        break;
                    }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let resp_bytes = self
            .loopback_tunnel_rx
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&tunnel_id))
            .unwrap_or_else(|| {
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 32\r\n\r\nKuKu Remote OAuth callback sent.".to_vec()
            });
        let _ = self
            .call_rpc(
                KrpRpcRequest::CloseLoopbackTunnel {
                    tunnel_id,
                },
                4,
            )
            .await;
        Ok(resp_bytes)
    }
}

fn bind_connected_client_udp_socket_with_mode(
    peer_sock: std::net::SocketAddr,
    prefer_physical_nic: bool,
) -> Option<(tokio::net::UdpSocket, bool)> {
    let try_build = |nic_bind: Option<(std::net::Ipv4Addr, Option<u32>)>| -> Option<std::net::UdpSocket> {
        let domain = if peer_sock.is_ipv6() {
            socket2::Domain::IPV6
        } else {
            socket2::Domain::IPV4
        };
        let raw_sock = socket2::Socket::new(
            domain,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )
        .ok()?;
        let sref = socket2::SockRef::from(&raw_sock);
        crate::discovery::disable_windows_udp_connreset_raw(&sref);
        let _ = sref.set_send_buffer_size(4 * 1024 * 1024);
        let _ = sref.set_recv_buffer_size(4 * 1024 * 1024);
        if let Some((local_v4, if_idx)) = nic_bind {
            crate::discovery::bind_ipv4_socket_to_interface(&sref, if_idx);
            let bind_sa = std::net::SocketAddr::from((local_v4, 0));
            raw_sock.bind(&bind_sa.into()).ok()?;
        } else {
            let bind_any: std::net::SocketAddr = if peer_sock.is_ipv6() {
                ([0u16; 8], 0).into()
            } else {
                ([0, 0, 0, 0], 0).into()
            };
            raw_sock.bind(&bind_any.into()).ok()?;
        }
        let std_udp: std::net::UdpSocket = raw_sock.into();
        let _ = std_udp.set_nonblocking(true);
        std_udp.connect(peer_sock).ok()?;
        Some(std_udp)
    };

    let (std_udp, used_phys) = match peer_sock.ip() {
        std::net::IpAddr::V4(v4) if prefer_physical_nic => {
            let phys_cand = crate::discovery::find_local_physical_lan_bind_v4(v4).or_else(|| {
                if crate::ws::is_public_unicast_ipv4(v4) {
                    crate::discovery::find_primary_physical_egress_v4_if_tun_active()
                } else {
                    None
                }
            });
            if let Some(phys_bind) = phys_cand {
                if let Some(u) = try_build(Some(phys_bind)) {
                    (u, true)
                } else {
                    let virt = crate::discovery::find_local_virtual_nic_bind_v4(v4);
                    let u = virt.and_then(|vb| try_build(Some(vb))).or_else(|| try_build(None))?;
                    (u, false)
                }
            } else {
                let virt = crate::discovery::find_local_virtual_nic_bind_v4(v4);
                let u = virt.and_then(|vb| try_build(Some(vb))).or_else(|| try_build(None))?;
                (u, false)
            }
        }
        std::net::IpAddr::V4(v4) => {
            let virt = crate::discovery::find_local_virtual_nic_bind_v4(v4);
            let u = virt.and_then(|vb| try_build(Some(vb))).or_else(|| try_build(None))?;
            (u, false)
        }
        std::net::IpAddr::V6(_) => (try_build(None)?, false),
    };

    let tok_sock = if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let _enter = handle.enter();
        tokio::net::UdpSocket::from_std(std_udp).ok()?
    } else {
        tokio::net::UdpSocket::from_std(std_udp).ok()?
    };
    Some((tok_sock, used_phys))
}

#[allow(dead_code)]
fn resolve_udp_peer_addr(endpoint: &str, udp_port: u16) -> Option<std::net::SocketAddr> {
    crate::udp_fast::resolve_udp_endpoint_addr(endpoint, udp_port)
}

fn ingest_inbound_audio_packet(client: &KrpRemoteClient, bin: &[u8]) {
    let Ok(hdr) = kuku_proto::AudioFrameHeader::decode(bin) else {
        return;
    };
    let total_len = kuku_proto::AUDIO_HEADER_LEN + usize::from(hdr.payload_len);
    let Some(trimmed) = bin.get(..total_len) else {
        return;
    };
    if let Ok(mut q) = client.audio_rx_ring.lock() {
        if q.iter().any(|(s, _)| *s == hdr.seq) {
            return;
        }
        while q.len() >= 18 {
            q.pop_front();
        }
        q.push_back((hdr.seq, Arc::new(trimmed.to_vec())));
    }
    client.audio_notify.send_modify(|v| *v = v.wrapping_add(1));
}

fn ingest_inbound_video_packet(client: &KrpRemoteClient, bin: &[u8]) {
    let t_dec = Instant::now();
    client.record_inbound_arrival(bin.len(), t_dec);
    let Ok((hdr, body)) = VideoFrameHeader::decode_packet(bin) else {
        return;
    };
    if matches!(hdr.codec, VideoFrameCodec::H264AnnexB | VideoFrameCodec::HevcAnnexB) {
        let is_hevc = hdr.codec == VideoFrameCodec::HevcAnnexB;
        client.frames.store_h264(EncodedH264Frame {
            width: hdr.width,
            height: hdr.height,
            seq: hdr.seq,
            rotation_deg: hdr.rotation_deg,
            keyframe: hdr.keyframe,
            is_hevc,
            annex_b: Arc::new(body.to_vec()),
        });
        // Only emit fallback socket-level ACKs if no WebCodecs viewer (`frame_ws`) is actively
        // sending real post-decode ACKs (prevents premature 0ms ACKs from masking render backlog!).
        if !client.viewer_sends_acks.load(Ordering::Relaxed) && (hdr.keyframe || hdr.seq % 2 == 0) {
            let dec_tenths = (t_dec.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
            client.decode_tenths_ms.store(dec_tenths, Ordering::Relaxed);
            let ack = client.enrich_ack(VideoFrameAck {
                acked_seq: hdr.seq,
                flags: 0,
                render_delay_ms: t_dec.elapsed().as_millis().min(u16::MAX as u128) as u16,
                ..Default::default()
            });
            let raw = ack.encode_auto();
            if !client.try_send_udp_ctrl_now(&raw) {
                let _ = client.high_tx.send(OutboundItem::Binary(raw));
            }
        }
    } else if let Some(decoded) = decode_video_packet_with_state(bin, Some(&client.prev_rgb565)) {
        let dec_tenths = (t_dec.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
        client.decode_tenths_ms.store(dec_tenths, Ordering::Relaxed);
        client.frames.store(decoded);
        let ack = client.enrich_ack(VideoFrameAck {
            acked_seq: hdr.seq,
            flags: 0,
            render_delay_ms: t_dec.elapsed().as_millis().min(u16::MAX as u128) as u16,
            ..Default::default()
        });
        let raw = ack.encode_auto();
        if !client.try_send_udp_ctrl_now(&raw) {
            let _ = client.high_tx.send(OutboundItem::Binary(raw));
        }
    } else if matches!(
        hdr.codec,
        VideoFrameCodec::ZlibRgb565Delta | VideoFrameCodec::ZlibRgb565 | VideoFrameCodec::ZlibRgba
    ) {
        let ack = client.enrich_ack(VideoFrameAck {
            acked_seq: hdr.seq,
            flags: VIDEO_ACK_FLAG_REQUEST_KEYFRAME,
            render_delay_ms: 0,
            ..Default::default()
        });
        let raw = ack.encode_auto();
        let _ = client.try_send_udp_ctrl_now(&raw);
        let _ = client.high_tx.send(OutboundItem::Binary(raw));
    }
}

fn rgb565_to_rgba(rgb565: &[u8], expected_rgba_len: usize) -> Option<Vec<u8>> {
    if rgb565.len() * 2 != expected_rgba_len {
        return None;
    }
    let mut out = vec![0u8; expected_rgba_len];
    for (pair, dst) in rgb565.chunks_exact(2).zip(out.chunks_exact_mut(4)) {
        let px = u16::from_le_bytes([pair[0], pair[1]]);
        let r5 = ((px >> 11) & 0x1f) as u8;
        let g6 = ((px >> 5) & 0x3f) as u8;
        let b5 = (px & 0x1f) as u8;
        let r = u32::from((r5 << 3) | (r5 >> 2));
        let g = u32::from((g6 << 2) | (g6 >> 4));
        let b = u32::from((b5 << 3) | (b5 >> 2));
        let rgba32 = r | (g << 8) | (b << 16) | 0xFF00_0000;
        dst.copy_from_slice(&rgba32.to_le_bytes());
    }
    Some(out)
}

#[allow(clippy::type_complexity)]
pub(crate) fn decode_video_packet_with_state(
    packet: &[u8],
    prev_rgb565_state: Option<&Mutex<Option<(u32, u32, Vec<u8>)>>>,
) -> Option<DecodedRemoteFrame> {
    let (hdr, body) = VideoFrameHeader::decode_packet(packet).ok()?;
    if hdr.width == 0 || hdr.height == 0 || hdr.width > 8192 || hdr.height > 8192 {
        return None;
    }
    let expected_len = (hdr.width as usize)
        .checked_mul(hdr.height as usize)?
        .checked_mul(4)?;
    let rgba = match hdr.codec {
        VideoFrameCodec::RawRgba => {
            if body.len() < expected_len {
                return None;
            }
            body[..expected_len].to_vec()
        }
        VideoFrameCodec::ZlibRgba => {
            let mut out = Vec::with_capacity(expected_len);
            ZlibDecoder::new(body)
                .take((expected_len as u64) + 1)
                .read_to_end(&mut out)
                .ok()?;
            if out.len() != expected_len {
                return None;
            }
            out
        }
        VideoFrameCodec::ZlibRgb565 => {
            let expected_565 = expected_len / 2;
            let mut buf565 = Vec::with_capacity(expected_565);
            ZlibDecoder::new(body)
                .take((expected_565 as u64) + 1)
                .read_to_end(&mut buf565)
                .ok()?;
            if buf565.len() != expected_565 {
                return None;
            }
            let rgba = rgb565_to_rgba(&buf565, expected_len)?;
            if let Some(mtx) = prev_rgb565_state
                && let Ok(mut g) = mtx.lock() {
                    *g = Some((hdr.width, hdr.height, buf565));
                }
            rgba
        }
        VideoFrameCodec::ZlibRgb565Delta => {
            let expected_565 = expected_len / 2;
            let mut delta = Vec::with_capacity(expected_565);
            ZlibDecoder::new(body)
                .take((expected_565 as u64) + 1)
                .read_to_end(&mut delta)
                .ok()?;
            if delta.len() != expected_565 {
                return None;
            }
            let mtx = prev_rgb565_state?;
            let mut g = mtx.lock().ok()?;
            let (pw, ph, prev) = g.as_mut()?;
            if *pw != hdr.width || *ph != hdr.height || prev.len() != delta.len() {
                return None;
            }
            let mut prev_chunks = prev.chunks_exact_mut(8);
            let delta_chunks = delta.chunks_exact(8);
            let delta_rem = delta_chunks.remainder();
            for (p, d) in (&mut prev_chunks).zip(delta_chunks) {
                let vp = u64::from_ne_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
                let vd = u64::from_ne_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]);
                p.copy_from_slice(&(vp ^ vd).to_ne_bytes());
            }
            for (dst, &d) in prev_chunks.into_remainder().iter_mut().zip(delta_rem.iter()) {
                *dst ^= d;
            }
            rgb565_to_rgba(prev, expected_len)?
        }
        _ => return None,
    };

    Some(DecodedRemoteFrame {
        width: hdr.width,
        height: hdr.height,
        seq: hdr.seq,
        rotation_deg: hdr.rotation_deg,
        rgba: Arc::new(rgba),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_same_mode_same_button_mouse_moves_without_dropping_clicks() {
        // Absolute moves with same button mask -> keep latest (x, y)
        let mut abs_a = KrpInputPacket::PointerMouse {
            relative: false,
            buttons: 0x00,
            x_or_dx: 1000,
            y_or_dy: 2000,
        }
        .encode();
        let abs_b = KrpInputPacket::PointerMouse {
            relative: false,
            buttons: 0x00,
            x_or_dx: 3456,
            y_or_dy: 7890,
        }
        .encode();
        assert!(try_coalesce_pointer_mouse(&mut abs_a, &abs_b));
        assert_eq!(
            KrpInputPacket::decode(&abs_a).unwrap(),
            KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0x00,
                x_or_dx: 3456,
                y_or_dy: 7890,
            }
        );

        // Button press change MUST NOT coalesce
        let abs_click = KrpInputPacket::PointerMouse {
            relative: false,
            buttons: 0x01,
            x_or_dx: 3456,
            y_or_dy: 7890,
        }
        .encode();
        assert!(!try_coalesce_pointer_mouse(&mut abs_a, &abs_click));

        // Relative FPS moves with same button mask -> accumulate (dx, dy)
        let mut rel_a = KrpInputPacket::PointerMouse {
            relative: true,
            buttons: 0x01,
            x_or_dx: 12,
            y_or_dy: -5,
        }
        .encode();
        let rel_b = KrpInputPacket::PointerMouse {
            relative: true,
            buttons: 0x01,
            x_or_dx: -4,
            y_or_dy: 19,
        }
        .encode();
        assert!(try_coalesce_pointer_mouse(&mut rel_a, &rel_b));
        assert_eq!(
            KrpInputPacket::decode(&rel_a).unwrap(),
            KrpInputPacket::PointerMouse {
                relative: true,
                buttons: 0x01,
                x_or_dx: 8,
                y_or_dy: 14,
            }
        );

        // Mode switch (relative vs absolute) MUST NOT coalesce
        assert!(!try_coalesce_pointer_mouse(&mut rel_a, &abs_click));
    }

    #[test]
    fn h264_store_jumps_to_newest_idr_when_consumer_falls_behind() {
        let store = LatestRemoteFrameStore::default();
        store.store_h264(EncodedH264Frame {
            width: 1280,
            height: 720,
            seq: 1,
            rotation_deg: 0,
            keyframe: true,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x65]),
        });
        store.store_h264(EncodedH264Frame {
            width: 1280,
            height: 720,
            seq: 2,
            rotation_deg: 0,
            keyframe: false,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x41]),
        });
        store.store_h264(EncodedH264Frame {
            width: 1280,
            height: 720,
            seq: 3,
            rotation_deg: 0,
            keyframe: true,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x65, 0xaa]),
        });
        store.store_h264(EncodedH264Frame {
            width: 1280,
            height: 720,
            seq: 4,
            rotation_deg: 0,
            keyframe: false,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x41, 0xbb]),
        });

        let (pkt, seq, needs_kf) = store.encode_next_h264_packet(1);
        assert!(!needs_kf);
        assert_eq!(seq, 3, "must jump directly to newer IDR seq=3 instead of stale seq=2");
        assert!(!pkt.is_empty());

        let (_, next_seq, _) = store.encode_next_h264_packet(3);
        assert_eq!(next_seq, 4);
    }

    #[test]
    fn h264_store_retries_pli_after_cooldown_instead_of_permanently_deadlocking() {
        let store = LatestRemoteFrameStore::default();
        store.store_h264(EncodedH264Frame {
            width: 1920,
            height: 1080,
            seq: 10,
            rotation_deg: 0,
            keyframe: true,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x65]),
        });
        let (_, delivered, _) = store.encode_next_h264_packet(0);
        assert_eq!(delivered, 10);

        // seq=11 dropped; seq=12 P-frame arrives and ages past STRIPED_REORDER_GRACE
        store.store_h264(EncodedH264Frame {
            width: 1920,
            height: 1080,
            seq: 12,
            rotation_deg: 0,
            keyframe: false,
            is_hevc: false,
            annex_b: Arc::new(vec![0, 0, 0, 1, 0x41]),
        });
        if let Ok(mut hq) = store.h264_queue.lock()
            && let Some(front) = hq.front_mut()
        {
            front.1 = Instant::now() - Duration::from_millis(300);
        }

        let (pkt1, seq1, pli1) = store.encode_next_h264_packet(10);
        assert!(pkt1.is_empty());
        assert_eq!(seq1, 10);
        assert!(pli1, "first expired gap must emit PLI");

        // Immediate follow-up within 200ms cooldown does not spam PLI
        let (_, _, pli2) = store.encode_next_h264_packet(10);
        assert!(!pli2, "immediate follow-up within 200ms should be rate-limited");

        // Backdate last_pli_gap past 200ms -> MUST re-emit PLI so stream can never deadlock!
        if let Ok(mut g) = store.last_pli_gap.lock() {
            *g = Some((10, Instant::now() - Duration::from_millis(250)));
        }
        let (_, _, pli3) = store.encode_next_h264_packet(10);
        assert!(pli3, "persistent gap after 200ms MUST retry PLI instead of deadlocking");
    }
}
