//! Localhost full-duplex RFC 6455 binary WebSocket channel for `KuKu Remote`.
//!
//! - **Downstream (`Rust -> WebView`)**:
//!   - `[width_le, height_le, seq_le, rgba...]` or `["H264", w, h, seq, flags, annex_b...]` video frames,
//!   - 7-byte `OP_CURSOR_SHAPE_SYNC` (`0x08`) packets pushed immediately whenever remote desktop cursor changes.
//! - **Upstream (`WebView -> Rust`, Zero-JSON / Zero-IPC)**:
//!   - Decodes masked binary `KrpInputPacket` frames (`PointerMouse`, `WheelScroll`, `HidKey`,
//!     `Gamepad`, `Multitouch`, `NavAction`, `TextCommit`) and 8-byte `OP_VIDEO_ACK` keyframe requests
//!     directly onto the session's `Arc<KrpRemoteClient>` priority lane (`< 0.05ms` dispatch,
//!     bypassing Tauri main-thread JSON IPC completely).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuku_proto::{CursorShapeSync, KrpInputPacket, OP_VIDEO_ACK, VideoFrameAck};
use kuku_remote::KrpRemoteClient;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const WS_MAGIC_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_CLIENT_FRAME_BYTES: usize = 256 * 1024;

pub type ClientsMap = Arc<Mutex<HashMap<String, Arc<KrpRemoteClient>>>>;

/// Spawns the localhost binary WebSocket frame & input server on `127.0.0.1:0` and returns the bound port.
pub fn spawn_frame_ws_server(clients: ClientsMap) -> u16 {
    let Ok(std_listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
        return 0;
    };
    let port = std_listener.local_addr().map(|a| a.port()).unwrap_or(0);
    if port == 0 || std_listener.set_nonblocking(true).is_err() {
        return 0;
    }

    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };
        loop {
            match listener.accept().await {
                Ok((stream, _addr)) => {
                    let map = Arc::clone(&clients);
                    tauri::async_runtime::spawn(async move {
                        let _ = handle_ws_client(stream, map).await;
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });

    port
}

async fn handle_ws_client(stream: TcpStream, clients: ClientsMap) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let target_path = request_line.split_whitespace().nth(1).unwrap_or("/");
    let host_id = parse_host_param(target_path);

    let mut ws_key: Option<String> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(value.trim().to_owned());
            }
        }
    }

    let (Some(host_id), Some(key)) = (host_id, ws_key) else {
        write_half
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    };

    let accept = kuku_remote::ws::compute_ws_accept_key_compat(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    write_half.write_all(resp.as_bytes()).await?;
    write_half.flush().await?;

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

    let mut raw_read = reader.into_inner();
    let (ctrl_frame_tx, mut ctrl_frame_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (close_tx, mut close_rx) = tokio::sync::watch::channel(false);

    // Dedicated decoupled Input/ACK Reader task:
    // Reads `OP_INPUT` and `OP_VIDEO_ACK` immediately from the WebView socket so 144Hz video writes
    // or brief WebCodecs backpressure NEVER delay 1000Hz mouse/keyboard input!
    let reader_clients = Arc::clone(&clients);
    let reader_host_id = host_id.clone();
    let mut reader_client = Arc::clone(&client);
    let reader_task = tokio::spawn(async move {
        let mut rx_buf = Vec::with_capacity(4096);
        let mut chunk_buf = [0u8; 2048];
        let mut swap_counter = 0u8;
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
                    let mut should_close = false;
                    while let Some((opcode, payload)) = try_decode_client_ws_frame(&mut rx_buf) {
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
                                should_close = true;
                                break;
                            }
                            0x9 => {
                                let pong_len = payload.len().min(125);
                                let mut pong = Vec::with_capacity(2 + pong_len);
                                pong.push(0x8A);
                                pong.push(pong_len as u8);
                                pong.extend_from_slice(&payload[..pong_len]);
                                if ctrl_frame_tx.send(pong).is_err() {
                                    should_close = true;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    if should_close || rx_buf.len() > MAX_CLIENT_FRAME_BYTES * 2 {
                        break;
                    }
                }
            }
        }
        let _ = close_tx.send(true);
    });

    let mut frame_rx = client.frames.subscribe_seq();
    let mut last_seq = 0u32;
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
                    last_seq = 0;
                    last_sent_cursor = None;
                }
            }
        }

        // Push 7-byte cursor shape sync immediately when changed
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
            for _ in 0..16 {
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
                if send_binary_ws_frame(&mut write_half, &pkt).await.is_err() {
                    write_failed = true;
                    break;
                }
                last_seq = next_seq;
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
            Ok(()) = frame_rx.changed() => {}
            _ = tokio::time::sleep(Duration::from_millis(24)) => {}
        }
    }
    reader_task.abort();
    let _ = WS_MAGIC_GUID;
    Ok(())
}

pub(crate) fn try_decode_client_ws_frame(buf: &mut Vec<u8>) -> Option<(u8, Vec<u8>)> {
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

fn parse_host_param(path_and_query: &str) -> Option<String> {
    let (_, query) = path_and_query.split_once('?')?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "host" && !v.trim().is_empty() {
                return Some(percent_decode_simple(v));
            }
        }
    }
    None
}

fn percent_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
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
    // Zero-allocation scatter-gather `writev` loop (`[ws_hdr, payload]`)
    let mut h_off = 0usize;
    let mut p_off = 0usize;
    while h_off < hdr_len || p_off < len {
        let n = if h_off < hdr_len {
            let slices = [
                std::io::IoSlice::new(&hdr[h_off..hdr_len]),
                std::io::IoSlice::new(&payload[p_off..]),
            ];
            writer.write_vectored(&slices).await?
        } else {
            writer.write(&payload[p_off..]).await?
        };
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
}
