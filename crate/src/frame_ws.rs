//! Localhost full-duplex RFC 6455 binary WebSocket channel for `KuKu Remote`
//! (`docs/11` §8.6 & `docs/12` §2.2, shared across Tauri 5-OS and HarmonyOS `ArkWeb`).
//!
//! Security & Backpressure Guarantees:
//! - **Loopback DNS-Rebinding & CSWSH Defense**: Validates `Host: 127.0.0.1(:port)` and restricts
//!   `Origin` to trusted local Tauri / HarmonyOS `ArkWeb` / loopback origins (`403 Forbidden` on
//!   external web origins).
//! - **Zero-URL-Secret Single-Use Ticket**: WebView obtains a 24-byte (`32`-char `base64url`),
//!   15-second single-use ticket via host IPC (`issue_remote_frame_ws_ticket`) and sends it as
//!   the **first WebSocket text message** (`{"op":"auth","ticket":"..."}`) within 5 seconds.
//! - **Viewer Backpressure Cap**: Caps per-burst H.264 drain to `<= 8 frames / <= 1 MiB` and jumps
//!   to newest IDR (`encode_next_h264_packet`) when a slow viewer falls behind.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kuku_proto::{CursorShapeSync, KrpInputPacket, OP_VIDEO_ACK, VideoFrameAck};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::KrpRemoteClient;

const WS_MAGIC_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_CLIENT_FRAME_BYTES: usize = 256 * 1024;
const TICKET_TTL: Duration = Duration::from_secs(15);
const MAX_ACTIVE_TICKETS: usize = 64;
const MAX_DOWNSTREAM_BURST_FRAMES: usize = 8;
const MAX_DOWNSTREAM_BURST_BYTES: usize = 1024 * 1024;

pub type ClientsMap = Arc<Mutex<HashMap<String, Arc<KrpRemoteClient>>>>;

#[derive(Clone, Default)]
pub struct FrameWsTicketStore {
    inner: Arc<Mutex<HashMap<String, (String, Instant)>>>,
}

impl FrameWsTicketStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Issues a 24-byte (`32`-char URL-safe `base64url`, no padding) single-use ticket valid for 15s.
    pub fn issue(&self, host_id: &str) -> String {
        let mut raw = [0u8; 24];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut raw);
        let ticket = base64url_encode_24(&raw);
        let now = Instant::now();
        if let Ok(mut map) = self.inner.lock() {
            map.retain(|_, (_, exp)| *exp > now);
            if map.len() >= MAX_ACTIVE_TICKETS {
                if let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, (_, exp))| *exp)
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest_key);
                }
            }
            map.insert(ticket.clone(), (host_id.to_owned(), now + TICKET_TTL));
        }
        ticket
    }

    /// Atomically consumes a single-use ticket and returns its bound `host_id` if valid and unexpired.
    pub fn consume(&self, ticket: &str) -> Option<String> {
        let trimmed = ticket.trim();
        if trimmed.len() != 32 {
            return None;
        }
        let mut map = self.inner.lock().ok()?;
        let now = Instant::now();
        map.retain(|_, (_, exp)| *exp > now);
        let (host_id, expires_at) = map.remove(trimmed)?;
        if expires_at > now {
            Some(host_id)
        } else {
            None
        }
    }
}

fn base64url_encode_24(bytes: &[u8; 24]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(32);
    for chunk in bytes.chunks_exact(3) {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    out
}

pub fn is_valid_loopback_host_header(host_hdr: Option<&str>, expected_port: u16) -> bool {
    let Some(raw) = host_hdr.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    if lower == "127.0.0.1" || lower == "localhost" {
        return true;
    }
    if expected_port > 0 {
        return lower == format!("127.0.0.1:{expected_port}")
            || lower == format!("localhost:{expected_port}");
    }
    lower.starts_with("127.0.0.1:") || lower.starts_with("localhost:")
}

pub fn is_trusted_local_origin(origin_hdr: Option<&str>) -> bool {
    let Some(raw) = origin_hdr.map(str::trim).filter(|s| !s.is_empty()) else {
        // Non-browser native clients (and rawfile:// ArkWeb loads that omit/null Origin) may omit Origin;
        // external browser cross-site WebSockets ALWAYS send an explicit http(s) Origin.
        return true;
    };
    let lower = raw.to_ascii_lowercase();
    lower == "null"
        || lower == "tauri://localhost"
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
        || lower == "resource://rawfile"
        || lower.starts_with("resource://rawfile/")
        || lower == "app://kuku.localhost"
        || lower == "https://kuku.localhost"
        || lower == "arkweb://localhost"
        || lower == "http://127.0.0.1"
        || lower.starts_with("http://127.0.0.1:")
        || lower == "http://localhost"
        || lower.starts_with("http://localhost:")
}

/// Spawns the localhost binary WebSocket frame & input server on `127.0.0.1:0` using the supplied
/// Tokio runtime handle and returns the bound port (`0` on failure).
pub fn spawn_frame_ws_server_on_handle(
    rt_handle: &tokio::runtime::Handle,
    clients: ClientsMap,
    tickets: FrameWsTicketStore,
) -> u16 {
    let Ok(std_listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
        return 0;
    };
    let port = std_listener.local_addr().map(|a| a.port()).unwrap_or(0);
    if port == 0 || std_listener.set_nonblocking(true).is_err() {
        return 0;
    }

    let inner_handle = rt_handle.clone();
    rt_handle.spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        loop {
            match listener.accept().await {
                Ok((stream, peer_addr)) => {
                    if !peer_addr.ip().is_loopback() {
                        continue;
                    }
                    let map = Arc::clone(&clients);
                    let ticket_store = tickets.clone();
                    inner_handle.spawn(async move {
                        let _ = handle_ws_client(stream, port, map, ticket_store).await;
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });

    port
}

async fn handle_ws_client(
    stream: TcpStream,
    bound_port: u16,
    clients: ClientsMap,
    tickets: FrameWsTicketStore,
) -> std::io::Result<()> {
    crate::ws::tune_loopback_frame_socket(&stream);
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let target_path = request_line.split_whitespace().nth(1).unwrap_or("/");
    if target_path.contains("ticket=") || target_path.contains("token=") {
        write_half
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    }

    let mut ws_key: Option<String> = None;
    let mut host_hdr: Option<String> = None;
    let mut origin_hdr: Option<String> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let trimmed_name = name.trim();
            let trimmed_val = value.trim();
            if trimmed_name.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(trimmed_val.to_owned());
            } else if trimmed_name.eq_ignore_ascii_case("host") {
                host_hdr = Some(trimmed_val.to_owned());
            } else if trimmed_name.eq_ignore_ascii_case("origin") {
                origin_hdr = Some(trimmed_val.to_owned());
            }
        }
    }

    if !is_valid_loopback_host_header(host_hdr.as_deref(), bound_port)
        || !is_trusted_local_origin(origin_hdr.as_deref())
    {
        write_half
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    }

    let Some(key) = ws_key else {
        write_half
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    };

    let accept = crate::ws::compute_ws_accept_key_compat(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    write_half.write_all(resp.as_bytes()).await?;
    write_half.flush().await?;

    let mut raw_read = reader.into_inner();
    let mut rx_buf = Vec::with_capacity(4096);

    // First WebSocket message within 5s MUST be `{"op":"auth","ticket":"<32-char-base64url>"}`.
    let host_id = match authenticate_first_ws_message(&mut raw_read, &mut rx_buf, &tickets).await {
        Some(hid) => hid,
        None => {
            let _ = write_half.write_all(&[0x88, 0x00]).await;
            return Ok(());
        }
    };

    let client = {
        let Ok(guard) = clients.lock() else {
            return Ok(());
        };
        guard.get(&host_id).cloned()
    };
    let Some(mut client) = client else {
        let _ = write_half.write_all(&[0x88, 0x00]).await;
        return Ok(());
    };

    let (ctrl_frame_tx, mut ctrl_frame_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (close_tx, mut close_rx) = tokio::sync::watch::channel(false);

    let reader_clients = Arc::clone(&clients);
    let reader_host_id = host_id.clone();
    let mut reader_client = Arc::clone(&client);
    let reader_task = tokio::spawn(async move {
        let mut chunk_buf = [0u8; 2048];
        let mut swap_counter = 0u8;
        if !rx_buf.is_empty()
            && !drain_decoded_client_frames(&mut rx_buf, &reader_client, &ctrl_frame_tx)
        {
            let _ = close_tx.send(true);
            return;
        }
        loop {
            match raw_read.read(&mut chunk_buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    swap_counter = swap_counter.wrapping_add(1);
                    if !reader_client.is_connected() || swap_counter.is_multiple_of(8) {
                        if let Ok(guard) = reader_clients.lock() {
                            if let Some(newer) = guard
                                .get(&reader_host_id)
                                .filter(|c| !Arc::ptr_eq(c, &reader_client) && c.is_connected())
                            {
                                reader_client = Arc::clone(newer);
                            }
                        }
                    }
                    rx_buf.extend_from_slice(&chunk_buf[..n]);
                    if !drain_decoded_client_frames(&mut rx_buf, &reader_client, &ctrl_frame_tx)
                        || rx_buf.len() > MAX_CLIENT_FRAME_BYTES * 2
                    {
                        break;
                    }
                }
            }
        }
        let _ = close_tx.send(true);
    });

    let mut frame_rx = client.frames.subscribe_seq();
    let mut audio_rx = client.subscribe_audio();
    let mut last_seq = 0u32;
    let mut last_audio_seq = 0u32;
    let mut last_sent_cursor: Option<CursorShapeSync> = None;
    let mut last_kf_req = std::time::Instant::now() - Duration::from_secs(5);
    let mut writer_swap_ticks = 0u8;

    loop {
        if *close_rx.borrow() {
            break;
        }
        while let Ok(raw_ctrl) = ctrl_frame_rx.try_recv() {
            if write_half.write_all(&raw_ctrl).await.is_err() || raw_ctrl.first() == Some(&0x88) {
                reader_task.abort();
                return Ok(());
            }
        }
        writer_swap_ticks = writer_swap_ticks.wrapping_add(1);
        if !client.is_connected() || writer_swap_ticks.is_multiple_of(8) {
            if let Ok(guard) = clients.lock() {
                if let Some(newer) = guard
                    .get(&host_id)
                    .filter(|c| !Arc::ptr_eq(c, &client) && c.is_connected())
                {
                    client = Arc::clone(newer);
                    frame_rx = client.frames.subscribe_seq();
                    audio_rx = client.subscribe_audio();
                    last_seq = 0;
                    last_audio_seq = 0;
                    last_sent_cursor = None;
                }
            }
        }

        {
            let (next_aseq, audio_pkts) = client.drain_audio_packets(last_audio_seq);
            last_audio_seq = next_aseq;
            let mut audio_write_err = false;
            for apkt in audio_pkts {
                if send_binary_ws_frame(&mut write_half, &apkt).await.is_err() {
                    audio_write_err = true;
                    break;
                }
            }
            if audio_write_err {
                break;
            }
        }

        let cur_shape = client.latest_cursor_shape();
        if last_sent_cursor != Some(cur_shape) {
            let cur_pkt = cur_shape.encode();
            if send_binary_ws_frame(&mut write_half, &cur_pkt).await.is_err() {
                break;
            }
            last_sent_cursor = Some(cur_shape);
        }

        if client.frames.has_h264_frames() {
            let mut write_failed = false;
            let mut burst_bytes = 0usize;
            for _ in 0..MAX_DOWNSTREAM_BURST_FRAMES {
                let (pkt, next_seq, needs_kf) = client.frames.encode_next_h264_packet(last_seq);
                if needs_kf {
                    if last_kf_req.elapsed() >= Duration::from_millis(500) {
                        let _ = client.request_keyframe();
                        last_kf_req = std::time::Instant::now();
                    }
                    break;
                }
                if pkt.is_empty() {
                    break;
                }
                burst_bytes = burst_bytes.saturating_add(pkt.len());
                if send_binary_ws_frame(&mut write_half, &pkt).await.is_err() {
                    write_failed = true;
                    break;
                }
                last_seq = next_seq;
                if burst_bytes >= MAX_DOWNSTREAM_BURST_BYTES {
                    break;
                }
            }
            if write_failed {
                break;
            }
        } else {
            let pkt = client.frames.encode_live_packet(last_seq);
            if pkt.len() >= 12 {
                let pkt_seq = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                if send_binary_ws_frame(&mut write_half, &pkt).await.is_err() {
                    break;
                }
                last_seq = pkt_seq;
            }
        }

        tokio::select! {
            biased;
            _ = close_rx.changed() => {
                if *close_rx.borrow() {
                    break;
                }
            }
            Some(raw_ctrl) = ctrl_frame_rx.recv() => {
                if write_half.write_all(&raw_ctrl).await.is_err() || raw_ctrl.first() == Some(&0x88) {
                    break;
                }
            }
            Ok(()) = audio_rx.changed() => {}
            Ok(()) = frame_rx.changed() => {}
            _ = tokio::time::sleep(Duration::from_millis(24)) => {}
        }
    }
    reader_task.abort();
    let _ = WS_MAGIC_GUID;
    Ok(())
}

async fn authenticate_first_ws_message<R: AsyncReadExt + Unpin>(
    reader: &mut R,
    rx_buf: &mut Vec<u8>,
    tickets: &FrameWsTicketStore,
) -> Option<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some((opcode, payload)) = try_decode_client_ws_frame(rx_buf) {
            if opcode != 0x1 || payload.len() > 512 {
                return None;
            }
            let parsed: serde_json::Value = serde_json::from_slice(&payload).ok()?;
            if parsed.get("op").and_then(|v| v.as_str()) != Some("auth") {
                return None;
            }
            let ticket = parsed.get("ticket").and_then(|v| v.as_str())?;
            return tickets.consume(ticket);
        }
        if rx_buf.len() > 2048 || tokio::time::Instant::now() >= deadline {
            return None;
        }
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(rem, reader.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => rx_buf.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
}

fn drain_decoded_client_frames(
    rx_buf: &mut Vec<u8>,
    reader_client: &Arc<KrpRemoteClient>,
    ctrl_frame_tx: &tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
) -> bool {
    while let Some((opcode, payload)) = try_decode_client_ws_frame(rx_buf) {
        match opcode {
            0x2 => {
                if payload.first() == Some(&OP_VIDEO_ACK) {
                    if let Ok(ack) = VideoFrameAck::decode(&payload) {
                        let _ = reader_client.send_video_ack(ack);
                    }
                } else if let Ok(input_pkt) = KrpInputPacket::decode(&payload) {
                    let _ = reader_client.send_input_now(&input_pkt);
                }
            }
            0x8 => {
                let _ = ctrl_frame_tx.send(vec![0x88, 0x00]);
                return false;
            }
            0x9 => {
                let pong_len = payload.len().min(125);
                let mut pong = Vec::with_capacity(2 + pong_len);
                pong.push(0x8A);
                pong.push(pong_len as u8);
                pong.extend_from_slice(&payload[..pong_len]);
                if ctrl_frame_tx.send(pong).is_err() {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

pub fn try_decode_client_ws_frame(buf: &mut Vec<u8>) -> Option<(u8, Vec<u8>)> {
    if buf.len() < 2 {
        return None;
    }
    let opcode = buf[0] & 0x0f;
    let masked = (buf[1] & 0x80) != 0;
    let mut payload_len = (buf[1] & 0x7f) as usize;
    let mut offset = 2usize;

    if payload_len == 126 {
        if buf.len() < 4 {
            return None;
        }
        payload_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
        offset = 4;
    } else if payload_len == 127 {
        if buf.len() < 10 {
            return None;
        }
        let len64 = u64::from_be_bytes([
            buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
        ]);
        if len64 > MAX_CLIENT_FRAME_BYTES as u64 {
            buf.clear();
            return Some((0x8, Vec::new()));
        }
        payload_len = len64 as usize;
        offset = 10;
    }

    if payload_len > MAX_CLIENT_FRAME_BYTES {
        buf.clear();
        return Some((0x8, Vec::new()));
    }

    let mask_len = if masked { 4 } else { 0 };
    let total = offset.checked_add(mask_len)?.checked_add(payload_len)?;
    if buf.len() < total {
        return None;
    }

    let mut payload = vec![0u8; payload_len];
    if masked {
        let mask = [buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]];
        let start = offset + 4;
        payload.copy_from_slice(&buf[start..start + payload_len]);
        let mask64 = u64::from_ne_bytes([
            mask[0], mask[1], mask[2], mask[3], mask[0], mask[1], mask[2], mask[3],
        ]);
        let mut chunks = payload.chunks_exact_mut(8);
        for c in &mut chunks {
            let w = u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            c.copy_from_slice(&(w ^ mask64).to_ne_bytes());
        }
        for (i, b) in chunks.into_remainder().iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    } else {
        payload.copy_from_slice(&buf[offset..offset + payload_len]);
    }
    buf.drain(..total);
    Some((opcode, payload))
}

async fn send_binary_ws_frame<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> std::io::Result<()> {
    let len = payload.len();
    let mut hdr = [0u8; 10];
    let hdr_len = if len < 126 {
        hdr[0] = 0x82;
        hdr[1] = len as u8;
        2
    } else if len <= u16::MAX as usize {
        hdr[0] = 0x82;
        hdr[1] = 126;
        hdr[2..4].copy_from_slice(&(len as u16).to_be_bytes());
        4
    } else {
        hdr[0] = 0x82;
        hdr[1] = 127;
        hdr[2..10].copy_from_slice(&(len as u64).to_be_bytes());
        10
    };
    let mut h_off = 0usize;
    let mut p_off = 0usize;
    while h_off < hdr_len || p_off < len {
        let write_fut = async {
            if h_off < hdr_len {
                let slices = [
                    std::io::IoSlice::new(&hdr[h_off..hdr_len]),
                    std::io::IoSlice::new(&payload[p_off..]),
                ];
                writer.write_vectored(&slices).await
            } else {
                writer.write(&payload[p_off..]).await
            }
        };
        let n = tokio::time::timeout(Duration::from_secs(4), write_fut)
            .await
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "ws loopback write timeout")
            })??;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "ws write_vectored returned 0",
            ));
        }
        let h_rem = hdr_len - h_off;
        if n <= h_rem {
            h_off += n;
        } else {
            h_off = hdr_len;
            p_off += n - h_rem;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_masked_binary_pointer_and_wheel_ws_frames() {
        let orig = KrpInputPacket::PointerMouse {
            relative: false,
            buttons: 0x01,
            x_or_dx: 32_768,
            y_or_dy: 16_384,
        }
        .encode();
        let mask = [0x9a, 0x42, 0xc7, 0x15];
        let mut ws = vec![0x82, 0x80 | (orig.len() as u8)];
        ws.extend_from_slice(&mask);
        for (i, b) in orig.iter().enumerate() {
            ws.push(b ^ mask[i & 3]);
        }

        let (op, decoded) = try_decode_client_ws_frame(&mut ws).expect("decode masked ws frame");
        assert_eq!(op, 0x2);
        assert!(ws.is_empty());
        assert_eq!(
            KrpInputPacket::decode(&decoded).unwrap(),
            KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0x01,
                x_or_dx: 32_768,
                y_or_dy: 16_384,
            }
        );
    }

    #[test]
    fn ticket_store_enforces_single_use_and_tauri_plus_arkweb_origin_validation() {
        let store = FrameWsTicketStore::new();
        let t1 = store.issue("host-alpha");
        assert_eq!(t1.len(), 32);
        assert!(!t1.contains('=') && !t1.contains('+') && !t1.contains('/'));
        assert_eq!(store.consume(&t1).as_deref(), Some("host-alpha"));
        assert!(
            store.consume(&t1).is_none(),
            "replayed ticket MUST be rejected"
        );

        assert!(is_valid_loopback_host_header(Some("127.0.0.1:51234"), 51234));
        assert!(!is_valid_loopback_host_header(
            Some("evil-rebind.example:51234"),
            51234
        ));
        assert!(is_trusted_local_origin(Some("tauri://localhost")));
        assert!(is_trusted_local_origin(Some("resource://rawfile")));
        assert!(is_trusted_local_origin(Some("app://kuku.localhost")));
        assert!(is_trusted_local_origin(Some("http://localhost:1420")));
        assert!(!is_trusted_local_origin(Some("https://evil.example")));
    }
}
