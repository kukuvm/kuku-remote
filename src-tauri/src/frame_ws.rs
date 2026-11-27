//! Localhost RFC 6455 binary WebSocket frame pusher for `KuKu Remote`.
//!
//! Eliminates per-frame Tauri IPC serialization copies by pushing `[width_le, height_le, seq_le, rgba...]`
//! binary frames directly to WebView `<canvas>` WebGL renderers whenever `LatestRemoteFrameStore` updates.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuku_remote::KrpRemoteClient;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const WS_MAGIC_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub type ClientsMap = Arc<Mutex<HashMap<String, Arc<KrpRemoteClient>>>>;

/// Spawns the localhost binary WebSocket frame server on `127.0.0.1:0` and returns the bound port.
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

    let mut frame_rx = client.frames.subscribe_seq();
    let mut raw_read = reader.into_inner();
    let mut rx_buf = Vec::with_capacity(1024);
    let mut chunk_buf = [0u8; 512];
    let mut last_seq = 0u32;
    let mut last_kf_req = std::time::Instant::now() - Duration::from_secs(5);

    loop {
        if !client.is_connected() {
            if let Ok(guard) = clients.lock() {
                if let Some(newer) = guard.get(&host_id).filter(|c| !Arc::ptr_eq(c, &client) && c.is_connected()) {
                    client = Arc::clone(newer);
                    frame_rx = client.frames.subscribe_seq();
                    last_seq = 0;
                }
            }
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
            Ok(()) = frame_rx.changed() => {}
            read_res = raw_read.read(&mut chunk_buf) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        rx_buf.extend_from_slice(&chunk_buf[..n]);
                        if rx_buf.iter().any(|&b| (b & 0x0f) == 0x8) {
                            break;
                        }
                        if rx_buf.len() > 4096 {
                            rx_buf.clear();
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
    }
    let _ = WS_MAGIC_GUID;
    Ok(())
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
    if len <= 256 * 1024 {
        let mut combined = Vec::with_capacity(hdr_len + len);
        combined.extend_from_slice(&hdr[..hdr_len]);
        combined.extend_from_slice(payload);
        writer.write_all(&combined).await?;
    } else {
        writer.write_all(&hdr[..hdr_len]).await?;
        writer.write_all(payload).await?;
    }
    Ok(())
}
