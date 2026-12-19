//! Zero-transcode `scrcpy-server` v3.3.4 bridge over local ADB loopback.
//!
//! - Embeds the official Apache-2.0 `scrcpy-server` v3.3.4 JAR (`backend/assets/scrcpy-server.jar`)
//!   and enforces SHA-256 verification before deployment to `/data/local/tmp/kuku-scrcpy-server.jar`.
//! - Video socket: passes Annex-B H.264/HEVC frames zero-transcode into KRP `latest_video_frame`,
//!   prepending cached SPS/PPS config bytes onto IDR keyframes so reconnecting controllers render
//!   instantly on frame 1.
//! - Audio socket: requests `audio_codec=raw` (48 kHz stereo PCM16LE), downsamples 2:1 to 24 kHz
//!   stereo, and encodes 20 ms `OP_AUDIO_FRAME` (`0x13`) packets via `kuku_proto::ImaAdpcmStereoEncoder`.
//!   Gracefully degrades to video-only on older Android < 11 emulators when server returns codec id 0.
//! - Control socket: translates `KrpInputPacket` (10-point multitouch, Android nav, HID keys, mouse,
//!   wheel scroll, UTF-8 text commit, clipboard) directly into scrcpy v3.3.4 big-endian control frames.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kuku_proto::{KrpInputPacket, NavActionCode, VideoFrameCodec};
use rand::Rng;
#[cfg(any(target_os = "windows", test))]
use sha2::{Digest, Sha256};

use super::adb_client::AdbClient;
use super::frame_source::{EmulatorFrameSource, EncodedVideoFrame, RgbaVideoFrame};
use super::types::now_epoch_ms;

pub const SCRCPY_SERVER_VERSION: &str = "3.3.4";
pub const SCRCPY_SERVER_SHA256: &str =
    "8588238c9a5a00aa542906b6ec7e6d5541d9ffb9b5d0f6e1bc0e365e2303079e";
pub const SCRCPY_REMOTE_JAR_PATH: &str = "/data/local/tmp/kuku-scrcpy-server.jar";

#[cfg(any(target_os = "windows", test))]
static SCRCPY_SERVER_JAR_BYTES: &[u8] = include_bytes!("../../assets/scrcpy-server.jar");

type AudioRingQueue = Arc<Mutex<VecDeque<(u32, Arc<Vec<u8>>)>>>;

const PACKET_FLAG_CONFIG: u64 = 1u64 << 63;
const PACKET_FLAG_KEY_FRAME: u64 = 1u64 << 62;
const CODEC_ID_H264: u32 = 0x6832_3634; // "h264"
const CODEC_ID_H265: u32 = 0x6832_3635; // "h265"
const CODEC_ID_RAW_AUDIO: u32 = 0x0072_6177; // "\0raw"
const MAX_VIDEO_PACKET_BYTES: usize = 16 * 1024 * 1024;
const MAX_AUDIO_PACKET_BYTES: usize = 512 * 1024;

// scrcpy v3.3.4 ControlMessage opcodes
const CTRL_TYPE_INJECT_KEYCODE: u8 = 0;
const CTRL_TYPE_INJECT_TEXT: u8 = 1;
const CTRL_TYPE_INJECT_TOUCH_EVENT: u8 = 2;
const CTRL_TYPE_INJECT_SCROLL_EVENT: u8 = 3;
const CTRL_TYPE_SET_CLIPBOARD: u8 = 9;
const CTRL_TYPE_SET_DISPLAY_POWER: u8 = 10;
const CTRL_TYPE_ROTATE_DEVICE: u8 = 11;
const CTRL_TYPE_RESET_VIDEO: u8 = 17;

// Android MotionEvent / KeyEvent constants
const AMOTION_EVENT_ACTION_DOWN: u8 = 0;
const AMOTION_EVENT_ACTION_UP: u8 = 1;
const AMOTION_EVENT_ACTION_MOVE: u8 = 2;
const AKEY_EVENT_ACTION_DOWN: u8 = 0;
const AKEY_EVENT_ACTION_UP: u8 = 1;

const AKEYCODE_HOME: i32 = 3;
const AKEYCODE_BACK: i32 = 4;
const AKEYCODE_VOLUME_UP: i32 = 24;
const AKEYCODE_VOLUME_DOWN: i32 = 25;
const AKEYCODE_POWER: i32 = 26;
const AKEYCODE_APP_SWITCH: i32 = 187;
const AKEYCODE_WAKEUP: i32 = 224;
const AKEYCODE_SLEEP: i32 = 223;

#[cfg(any(target_os = "windows", test))]
pub fn verify_embedded_scrcpy_jar() -> Result<&'static [u8], String> {
    let mut hasher = Sha256::new();
    hasher.update(SCRCPY_SERVER_JAR_BYTES);
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != SCRCPY_SERVER_SHA256 {
        return Err(format!(
            "SECURITY_ERROR: embedded scrcpy-server.jar SHA-256 mismatch (got {actual})"
        ));
    }
    Ok(SCRCPY_SERVER_JAR_BYTES)
}

#[cfg(not(any(target_os = "windows", test)))]
pub fn verify_embedded_scrcpy_jar() -> Result<&'static [u8], String> {
    Err("UNSUPPORTED_PLATFORM: bundled scrcpy-server.jar is only compiled into Windows host builds".into())
}

pub struct ScrcpyBridge {
    alive: Arc<AtomicBool>,
    dimensions: Arc<RwLock<(u32, u32)>>,
    video_ring: Arc<Mutex<VecDeque<EncodedVideoFrame>>>,
    latest_idr: Arc<Mutex<Option<EncodedVideoFrame>>>,
    audio_ring: AudioRingQueue,
    last_audio_push_ms: Arc<AtomicU64>,
    last_reset_video_ms: AtomicU64,
    control_tx: Arc<Mutex<Option<TcpStream>>>,
    shell_stream: Mutex<Option<TcpStream>>,
    active_touch_slots: Mutex<HashMap<u32, (i32, i32, i32)>>, // slot -> (tracking_id, last_x, last_y)
    last_mouse_norm: Mutex<(f32, f32)>,
    clipboard_seq: AtomicU64,
}

impl ScrcpyBridge {
    pub fn start(
        adb: &AdbClient,
        serial: &str,
        frame_notify: Arc<tokio::sync::Notify>,
    ) -> Result<Self, String> {
        let jar_bytes = verify_embedded_scrcpy_jar()?;
        if !adb.remote_file_matches_sha256(serial, SCRCPY_REMOTE_JAR_PATH, SCRCPY_SERVER_SHA256) {
            adb.push_bytes(serial, jar_bytes, SCRCPY_REMOTE_JAR_PATH, 0o644)?;
        }

        // Generate unique 31-bit random SCID to isolate concurrent multi-instance sockets.
        let scid: u32 = rand::rng().random::<u32>() & 0x7FFF_FFFF;
        let socket_name = format!("scrcpy_{scid:08x}");

        let launch_cmd = format!(
            "CLASSPATH={SCRCPY_REMOTE_JAR_PATH} app_process / com.genymobile.scrcpy.Server {SCRCPY_SERVER_VERSION} \
             scid={scid:08x} tunnel_forward=true send_device_meta=false send_codec_meta=true \
             send_frame_meta=true send_dummy_byte=true video=true video_codec=h264 max_fps=60 \
             video_bit_rate=4000000 video_codec_options=i-frame-interval=2 audio=true audio_codec=raw control=true \
             clipboard_autosync=false power_off_on_close=false cleanup=false"
        );
        let shell_stream = adb.open_shell_stream(serial, &launch_cmd)?;

        let local_port = adb.forward_tcp_to_localabstract(serial, 0, &socket_name)?;
        let connect_res = Self::connect_tri_sockets(local_port);
        // Immediately remove port-forward once sockets are accepted (or on error) to minimize local exposure.
        let _ = adb.kill_forward_tcp(serial, local_port);

        let (mut video_sock, audio_sock, control_sock) = match connect_res {
            Ok(sockets) => sockets,
            Err(e) => {
                drop(shell_stream);
                return Err(e);
            }
        };

        // Read 12-byte video codec header (`codec_id: u32, width: u32, height: u32`).
        let mut vhdr = [0u8; 12];
        video_sock
            .read_exact(&mut vhdr)
            .map_err(|e| format!("scrcpy video header read failed: {e}"))?;
        let vcodec_id = u32::from_be_bytes([vhdr[0], vhdr[1], vhdr[2], vhdr[3]]);
        let init_w = u32::from_be_bytes([vhdr[4], vhdr[5], vhdr[6], vhdr[7]]).max(160);
        let init_h = u32::from_be_bytes([vhdr[8], vhdr[9], vhdr[10], vhdr[11]]).max(160);
        let video_codec = match vcodec_id {
            CODEC_ID_H265 => VideoFrameCodec::HevcAnnexB,
            CODEC_ID_H264 => VideoFrameCodec::H264AnnexB,
            _ => VideoFrameCodec::H264AnnexB,
        };

        let alive = Arc::new(AtomicBool::new(true));
        let dimensions = Arc::new(RwLock::new((init_w, init_h)));
        let video_ring: Arc<Mutex<VecDeque<EncodedVideoFrame>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(48)));
        let latest_idr: Arc<Mutex<Option<EncodedVideoFrame>>> = Arc::new(Mutex::new(None));
        let audio_ring: AudioRingQueue =
            Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let last_audio_push_ms = Arc::new(AtomicU64::new(0));
        let control_tx = Arc::new(Mutex::new(Some(control_sock)));

        // Spawn video reader thread
        {
            let alive_v = Arc::clone(&alive);
            let dims_v = Arc::clone(&dimensions);
            let ring_v = Arc::clone(&video_ring);
            let idr_v = Arc::clone(&latest_idr);
            let notify_v = Arc::clone(&frame_notify);
            let serial_label = serial.to_owned();
            std::thread::Builder::new()
                .name(format!("kuku-scrcpy-vid-{scid:08x}"))
                .spawn(move || {
                    Self::run_video_loop(
                        video_sock,
                        video_codec,
                        alive_v,
                        dims_v,
                        ring_v,
                        idr_v,
                        notify_v,
                        &serial_label,
                    );
                })
                .map_err(|e| format!("failed to spawn scrcpy video thread: {e}"))?;
        }

        // Spawn audio reader thread
        {
            let alive_a = Arc::clone(&alive);
            let ring_a = Arc::clone(&audio_ring);
            let last_a = Arc::clone(&last_audio_push_ms);
            let notify_a = Arc::clone(&frame_notify);
            std::thread::Builder::new()
                .name(format!("kuku-scrcpy-aud-{scid:08x}"))
                .spawn(move || {
                    Self::run_audio_loop(audio_sock, alive_a, ring_a, last_a, notify_a);
                })
                .map_err(|e| format!("failed to spawn scrcpy audio thread: {e}"))?;
        }

        // Keep shell_stream drained in background so scrcpy-server stdout never blocks its pipe.
        let shell_for_drain = shell_stream.try_clone().ok();
        if let Some(mut s) = shell_for_drain {
            let alive_s = Arc::clone(&alive);
            let _ = std::thread::Builder::new()
                .name(format!("kuku-scrcpy-log-{scid:08x}"))
                .spawn(move || {
                    let mut sink = [0u8; 1024];
                    while alive_s.load(Ordering::Relaxed) {
                        match s.read(&mut sink) {
                            Ok(0) => break,
                            Ok(_) => {}
                            Err(ref e)
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut => {}
                            Err(_) => break,
                        }
                    }
                    alive_s.store(false, Ordering::SeqCst);
                });
        }

        Ok(Self {
            alive,
            dimensions,
            video_ring,
            latest_idr,
            audio_ring,
            last_audio_push_ms,
            last_reset_video_ms: AtomicU64::new(0),
            control_tx,
            shell_stream: Mutex::new(Some(shell_stream)),
            active_touch_slots: Mutex::new(HashMap::new()),
            last_mouse_norm: Mutex::new((0.5, 0.5)),
            clipboard_seq: AtomicU64::new(1),
        })
    }

    fn connect_tri_sockets(local_port: u16) -> Result<(TcpStream, TcpStream, TcpStream), String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], local_port));
        let deadline = Instant::now() + Duration::from_secs(8);
        let video_sock = loop {
            if let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
                // In `tunnel_forward=true` + `send_dummy_byte=true`, server writes 1 byte `0x00`
                // on the very first accepted socket (video) once LocalServerSocket is ready.
                let mut dummy = [0u8; 1];
                if s.read_exact(&mut dummy).is_ok() {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                    break s;
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "timed out waiting for scrcpy-server video socket on 127.0.0.1:{local_port}"
                ));
            }
            std::thread::sleep(Duration::from_millis(80));
        };

        let audio_sock = TcpStream::connect_timeout(&addr, Duration::from_secs(4))
            .map_err(|e| format!("scrcpy audio socket connect failed: {e}"))?;
        let _ = audio_sock.set_nodelay(true);
        let _ = audio_sock.set_read_timeout(Some(Duration::from_secs(10)));

        let control_sock = TcpStream::connect_timeout(&addr, Duration::from_secs(4))
            .map_err(|e| format!("scrcpy control socket connect failed: {e}"))?;
        let _ = control_sock.set_nodelay(true);
        let _ = control_sock.set_write_timeout(Some(Duration::from_secs(3)));

        Ok((video_sock, audio_sock, control_sock))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_video_loop(
        mut sock: TcpStream,
        codec: VideoFrameCodec,
        alive: Arc<AtomicBool>,
        dimensions: Arc<RwLock<(u32, u32)>>,
        video_ring: Arc<Mutex<VecDeque<EncodedVideoFrame>>>,
        latest_idr: Arc<Mutex<Option<EncodedVideoFrame>>>,
        frame_notify: Arc<tokio::sync::Notify>,
        serial: &str,
    ) {
        let seq_counter = AtomicU32::new(0);
        let mut cached_config: Vec<u8> = Vec::new();
        let mut hdr = [0u8; 12];

        while alive.load(Ordering::Relaxed) {
            if let Err(e) = sock.read_exact(&mut hdr) {
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock
                {
                    continue;
                }
                tracing::debug!(serial = %serial, err = %e, "scrcpy video stream ended");
                break;
            }
            let pts_flags = u64::from_be_bytes([
                hdr[0], hdr[1], hdr[2], hdr[3], hdr[4], hdr[5], hdr[6], hdr[7],
            ]);
            let pkt_size = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
            if pkt_size == 0 || pkt_size > MAX_VIDEO_PACKET_BYTES {
                tracing::warn!(serial = %serial, pkt_size, "scrcpy video packet size invalid");
                break;
            }
            let mut payload = vec![0u8; pkt_size];
            if sock.read_exact(&mut payload).is_err() {
                break;
            }

            let is_config = (pts_flags & PACKET_FLAG_CONFIG) != 0;
            let is_keyframe = (pts_flags & PACKET_FLAG_KEY_FRAME) != 0;

            if is_config {
                if codec == VideoFrameCodec::H264AnnexB
                    && let Some((new_w, new_h)) = parse_h264_sps_dimensions(&payload)
                    && let Ok(mut dims) = dimensions.write()
                    && *dims != (new_w, new_h)
                {
                    tracing::info!(
                        serial = %serial,
                        old_w = dims.0,
                        old_h = dims.1,
                        new_w,
                        new_h,
                        "scrcpy emulator orientation/resolution updated from H.264 SPS"
                    );
                    *dims = (new_w, new_h);
                }
                cached_config = payload;
                continue;
            }

            let final_bytes = if is_keyframe && !cached_config.is_empty() {
                let mut combined = Vec::with_capacity(cached_config.len() + payload.len());
                combined.extend_from_slice(&cached_config);
                combined.extend_from_slice(&payload);
                Arc::new(combined)
            } else {
                Arc::new(payload)
            };

            let (w, h) = dimensions.read().map(|g| *g).unwrap_or((1280, 720));
            let seq = seq_counter
                .fetch_add(1, Ordering::SeqCst)
                .wrapping_add(1)
                .max(1);

            let frame = EncodedVideoFrame {
                codec,
                width: w,
                height: h,
                seq,
                rotation_deg: 0,
                keyframe: is_keyframe,
                bytes: final_bytes,
            };

            if is_keyframe
                && let Ok(mut idr_g) = latest_idr.lock()
            {
                *idr_g = Some(frame.clone());
            }
            if let Ok(mut q) = video_ring.lock() {
                while q.len() >= 48 {
                    q.pop_front();
                }
                q.push_back(frame);
            }
            frame_notify.notify_waiters();
        }
        alive.store(false, Ordering::SeqCst);
    }

    fn run_audio_loop(
        mut sock: TcpStream,
        alive: Arc<AtomicBool>,
        audio_ring: AudioRingQueue,
        last_audio_push_ms: Arc<AtomicU64>,
        frame_notify: Arc<tokio::sync::Notify>,
    ) {
        let mut codec_hdr = [0u8; 4];
        if sock.read_exact(&mut codec_hdr).is_err() {
            return;
        }
        let codec_id = u32::from_be_bytes(codec_hdr);
        if codec_id != CODEC_ID_RAW_AUDIO {
            // 0 = audio disabled (e.g. Android < 11 emulator), 1 = config error; video continues normally.
            tracing::info!(codec_id, "scrcpy audio stream unavailable on emulator; continuing video-only");
            return;
        }

        // scrcpy `audio_codec=raw` delivers 48 kHz 16-bit stereo LE PCM.
        // Downsample 2:1 to 24 kHz stereo and encode 20 ms (480 stereo frames = 960 i16) IMA-ADPCM packets.
        let mut encoder = kuku_proto::ImaAdpcmStereoEncoder::new(24_000);
        let mut pcm24k_acc: Vec<i16> = Vec::with_capacity(1920);
        let mut hdr = [0u8; 12];

        while alive.load(Ordering::Relaxed) {
            if let Err(e) = sock.read_exact(&mut hdr) {
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock
                {
                    continue;
                }
                break;
            }
            let pts_flags = u64::from_be_bytes([
                hdr[0], hdr[1], hdr[2], hdr[3], hdr[4], hdr[5], hdr[6], hdr[7],
            ]);
            let pkt_size = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
            if pkt_size == 0 || pkt_size > MAX_AUDIO_PACKET_BYTES {
                break;
            }
            let mut raw = vec![0u8; pkt_size];
            if sock.read_exact(&mut raw).is_err() {
                break;
            }
            if (pts_flags & PACKET_FLAG_CONFIG) != 0 {
                continue;
            }

            // 8 bytes = 2 stereo frames at 48 kHz -> 1 averaged stereo frame at 24 kHz
            for pair in raw.as_chunks::<8>().0 {
                let l0 = i16::from_le_bytes([pair[0], pair[1]]) as i32;
                let r0 = i16::from_le_bytes([pair[2], pair[3]]) as i32;
                let l1 = i16::from_le_bytes([pair[4], pair[5]]) as i32;
                let r1 = i16::from_le_bytes([pair[6], pair[7]]) as i32;
                pcm24k_acc.push(((l0 + l1) / 2) as i16);
                pcm24k_acc.push(((r0 + r1) / 2) as i16);
            }

            // Emit 20ms stereo frames (480 samples/ch = 960 interleaved i16)
            const CHUNK_SAMPLES: usize = 960;
            while pcm24k_acc.len() >= CHUNK_SAMPLES {
                let chunk: Vec<i16> = pcm24k_acc.drain(..CHUNK_SAMPLES).collect();
                if let Some(pkt) = encoder.encode_frame(&chunk) {
                    let seq = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                    last_audio_push_ms.store(now_epoch_ms(), Ordering::Relaxed);
                    if let Ok(mut q) = audio_ring.lock() {
                        while q.len() >= 28 {
                            q.pop_front();
                        }
                        q.push_back((seq, Arc::new(pkt)));
                    }
                    frame_notify.notify_waiters();
                }
            }
        }
    }

    fn write_control_msg(&self, msg: &[u8]) -> Result<(), String> {
        let mut guard = self
            .control_tx
            .lock()
            .map_err(|_| "control mutex poisoned".to_owned())?;
        let Some(ref mut sock) = *guard else {
            return Err("scrcpy control channel closed".into());
        };
        sock.write_all(msg)
            .map_err(|e| format!("scrcpy control write failed: {e}"))
    }

    fn send_touch_event(
        &self,
        action: u8,
        pointer_id: i64,
        pos: (i32, i32),
        screen: (u16, u16),
        pressure_u16: u16,
    ) -> Result<(), String> {
        let (x, y) = pos;
        let (screen_w, screen_h) = screen;
        let mut buf = [0u8; 32];
        buf[0] = CTRL_TYPE_INJECT_TOUCH_EVENT;
        buf[1] = action;
        buf[2..10].copy_from_slice(&pointer_id.to_be_bytes());
        buf[10..14].copy_from_slice(&x.to_be_bytes());
        buf[14..18].copy_from_slice(&y.to_be_bytes());
        buf[18..20].copy_from_slice(&screen_w.to_be_bytes());
        buf[20..22].copy_from_slice(&screen_h.to_be_bytes());
        buf[22..24].copy_from_slice(&pressure_u16.to_be_bytes());
        // actionButton = 0, buttons = 0 for touchscreen fingers
        buf[24..28].copy_from_slice(&0i32.to_be_bytes());
        buf[28..32].copy_from_slice(&0i32.to_be_bytes());
        self.write_control_msg(&buf)
    }

    fn send_keycode(&self, action: u8, keycode: i32, repeat: i32, meta_state: i32) -> Result<(), String> {
        let mut buf = [0u8; 14];
        buf[0] = CTRL_TYPE_INJECT_KEYCODE;
        buf[1] = action;
        buf[2..6].copy_from_slice(&keycode.to_be_bytes());
        buf[6..10].copy_from_slice(&repeat.to_be_bytes());
        buf[10..14].copy_from_slice(&meta_state.to_be_bytes());
        self.write_control_msg(&buf)
    }

    fn tap_keycode(&self, keycode: i32) -> Result<(), String> {
        self.send_keycode(AKEY_EVENT_ACTION_DOWN, keycode, 0, 0)?;
        self.send_keycode(AKEY_EVENT_ACTION_UP, keycode, 0, 0)
    }

    fn send_set_clipboard(&self, text: &str, paste: bool) -> Result<(), String> {
        let bytes = text.as_bytes();
        let max_len = 200_000usize;
        let clamped = &bytes[..bytes.len().min(max_len)];
        let seq = self.clipboard_seq.fetch_add(1, Ordering::Relaxed) as i64;
        let mut buf = Vec::with_capacity(14 + clamped.len());
        buf.push(CTRL_TYPE_SET_CLIPBOARD);
        buf.extend_from_slice(&seq.to_be_bytes());
        buf.push(u8::from(paste));
        buf.extend_from_slice(&(clamped.len() as u32).to_be_bytes());
        buf.extend_from_slice(clamped);
        self.write_control_msg(&buf)
    }

    fn send_inject_text(&self, text: &str) -> Result<(), String> {
        if text.is_ascii() && text.len() <= 280 {
            let bytes = text.as_bytes();
            let mut buf = Vec::with_capacity(5 + bytes.len());
            buf.push(CTRL_TYPE_INJECT_TEXT);
            buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            buf.extend_from_slice(bytes);
            self.write_control_msg(&buf)
        } else {
            // Non-ASCII (CJK / emoji) works reliably across all Android versions via clipboard+paste.
            self.send_set_clipboard(text, true)
        }
    }

    fn send_scroll(&self, x: i32, y: i32, w: u16, h: u16, hscroll: f32, vscroll: f32) -> Result<(), String> {
        let enc_i16 = |v: f32| -> i16 {
            let norm = (v / 16.0).clamp(-1.0, 1.0);
            if norm >= 1.0 {
                i16::MAX
            } else if norm <= -1.0 {
                i16::MIN
            } else {
                (norm * 32767.0) as i16
            }
        };
        let mut buf = [0u8; 21];
        buf[0] = CTRL_TYPE_INJECT_SCROLL_EVENT;
        buf[1..5].copy_from_slice(&x.to_be_bytes());
        buf[5..9].copy_from_slice(&y.to_be_bytes());
        buf[9..11].copy_from_slice(&w.to_be_bytes());
        buf[11..13].copy_from_slice(&h.to_be_bytes());
        buf[13..15].copy_from_slice(&enc_i16(hscroll).to_be_bytes());
        buf[15..17].copy_from_slice(&enc_i16(vscroll).to_be_bytes());
        buf[17..21].copy_from_slice(&0i32.to_be_bytes());
        self.write_control_msg(&buf)
    }
}

impl Drop for ScrcpyBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl EmulatorFrameSource for ScrcpyBridge {
    fn capture_mode(&self) -> &'static str {
        "scrcpy"
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    fn latest_video_frame(&self, after_seq: u32) -> Option<EncodedVideoFrame> {
        if !self.is_alive() {
            return None;
        }
        if after_seq == 0
            && let Ok(idr) = self.latest_idr.lock()
            && let Some(ref f) = *idr
        {
            return Some(f.clone());
        }
        let q = self.video_ring.lock().ok()?;
        if after_seq == 0 {
            return q.back().cloned();
        }
        q.iter()
            .find(|f| f.seq.wrapping_sub(after_seq) < 0x8000_0000 && f.seq != after_seq)
            .cloned()
    }

    fn latest_rgba_seq(&self) -> Option<u32> {
        // Zero-transcode H.264/HEVC is active; never force RGBA fallback while scrcpy is alive.
        None
    }

    fn latest_rgba_frame(&self) -> Option<RgbaVideoFrame> {
        None
    }

    fn next_audio_frame(&self, after_seq: u32) -> Option<(u32, Arc<Vec<u8>>)> {
        let mut q = self.audio_ring.lock().ok()?;
        if q.is_empty() {
            return None;
        }
        if after_seq == 0 {
            let last_ms = self.last_audio_push_ms.load(Ordering::Relaxed);
            if last_ms > 0 && now_epoch_ms().saturating_sub(last_ms) > 500 {
                q.clear();
                return None;
            }
            return q.back().cloned();
        }
        q.iter()
            .find(|(s, _)| s.wrapping_sub(after_seq) < 0x8000_0000 && *s != after_seq)
            .cloned()
    }

    fn dispatch_input(&self, packet: &KrpInputPacket) -> Result<(), String> {
        let (dw, dh) = self.dimensions.read().map(|g| *g).unwrap_or((1280, 720));
        let sw = (dw.min(u16::MAX as u32).max(1)) as u16;
        let sh = (dh.min(u16::MAX as u32).max(1)) as u16;

        match packet {
            KrpInputPacket::Multitouch { slots, normalized } => {
                for slot in slots {
                    let px = if *normalized {
                        (((slot.x.min(65_535) as f32) / 65_535.0) * (sw as f32)).round() as i32
                    } else {
                        slot.x.min(sw as u32) as i32
                    };
                    let py = if *normalized {
                        (((slot.y.min(65_535) as f32) / 65_535.0) * (sh as f32)).round() as i32
                    } else {
                        slot.y.min(sh as u32) as i32
                    };

                    let action = {
                        let mut map = self
                            .active_touch_slots
                            .lock()
                            .map_err(|_| "touch slot mutex poisoned".to_owned())?;
                        if slot.tracking_id < 0 || slot.pressure == 0 {
                            if map.remove(&slot.slot).is_none() {
                                continue;
                            }
                            AMOTION_EVENT_ACTION_UP
                        } else if map
                            .get(&slot.slot)
                            .is_some_and(|(tid, _, _)| *tid == slot.tracking_id)
                        {
                            map.insert(slot.slot, (slot.tracking_id, px, py));
                            AMOTION_EVENT_ACTION_MOVE
                        } else {
                            map.insert(slot.slot, (slot.tracking_id, px, py));
                            AMOTION_EVENT_ACTION_DOWN
                        }
                    };
                    let pressure_u16 = if action == AMOTION_EVENT_ACTION_UP {
                        0u16
                    } else {
                        u16::MAX
                    };
                    self.send_touch_event(
                        action,
                        slot.slot as i64,
                        (px, py),
                        (sw, sh),
                        pressure_u16,
                    )?;
                }
            }
            KrpInputPacket::PointerMouse {
                relative,
                buttons,
                x_or_dx,
                y_or_dy,
            } if !*relative => {
                let nx = ((*x_or_dx).clamp(0, 65_535) as f32) / 65_535.0;
                let ny = ((*y_or_dy).clamp(0, 65_535) as f32) / 65_535.0;
                if let Ok(mut g) = self.last_mouse_norm.lock() {
                    *g = (nx, ny);
                }
                let px = (nx * sw as f32).round() as i32;
                let py = (ny * sh as f32).round() as i32;
                if (*buttons & 0x02) != 0 {
                    self.tap_keycode(AKEYCODE_BACK)?;
                } else {
                    let prev_down = self
                        .active_touch_slots
                        .lock()
                        .ok()
                        .is_some_and(|m| m.contains_key(&0));
                    if (*buttons & 0x01) != 0 {
                        let action = if prev_down {
                            AMOTION_EVENT_ACTION_MOVE
                        } else {
                            AMOTION_EVENT_ACTION_DOWN
                        };
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.insert(0, (99, px, py));
                        }
                        self.send_touch_event(action, 0, (px, py), (sw, sh), u16::MAX)?;
                    } else if prev_down {
                        if let Ok(mut m) = self.active_touch_slots.lock() {
                            m.remove(&0);
                        }
                        self.send_touch_event(AMOTION_EVENT_ACTION_UP, 0, (px, py), (sw, sh), 0)?;
                    }
                }
            }
            KrpInputPacket::WheelScroll {
                line_units, dx, dy, ..
            } => {
                let (nx, ny) = self
                    .last_mouse_norm
                    .lock()
                    .map(|g| *g)
                    .unwrap_or((0.5, 0.5));
                let px = (nx * sw as f32).round() as i32;
                let py = (ny * sh as f32).round() as i32;
                let scale = if *line_units { 1.0_f32 } else { 0.05_f32 };
                self.send_scroll(px, py, sw, sh, dx * scale, -dy * scale)?;
            }
            KrpInputPacket::NavAction(nav) => match nav {
                NavActionCode::Back => self.tap_keycode(AKEYCODE_BACK)?,
                NavActionCode::Home => self.tap_keycode(AKEYCODE_HOME)?,
                NavActionCode::Recents => self.tap_keycode(AKEYCODE_APP_SWITCH)?,
                NavActionCode::VolumeUp => self.tap_keycode(AKEYCODE_VOLUME_UP)?,
                NavActionCode::VolumeDown => self.tap_keycode(AKEYCODE_VOLUME_DOWN)?,
                NavActionCode::LockScreen => self.tap_keycode(AKEYCODE_SLEEP)?,
                NavActionCode::WakeScreen => {
                    let _ = self.write_control_msg(&[CTRL_TYPE_SET_DISPLAY_POWER, 1]);
                    self.tap_keycode(AKEYCODE_WAKEUP)?;
                }
                NavActionCode::RotateScreen => {
                    self.write_control_msg(&[CTRL_TYPE_ROTATE_DEVICE])?;
                }
            },
            KrpInputPacket::TextCommit(text) => {
                if !text.is_empty() {
                    self.send_inject_text(text)?;
                }
            }
            KrpInputPacket::HidKey {
                usb_hid_usage,
                pressed,
                ..
            } => {
                if let Some(kc) = usb_hid_to_android_keycode(*usb_hid_usage) {
                    let act = if *pressed {
                        AKEY_EVENT_ACTION_DOWN
                    } else {
                        AKEY_EVENT_ACTION_UP
                    };
                    self.send_keycode(act, kc, 0, 0)?;
                }
            }
            KrpInputPacket::ReleaseAll => {
                let held: Vec<(u32, i32, i32)> = self
                    .active_touch_slots
                    .lock()
                    .map(|mut m| m.drain().map(|(s, (_, x, y))| (s, x, y)).collect())
                    .unwrap_or_default();
                for (slot, x, y) in held {
                    let _ = self.send_touch_event(
                        AMOTION_EVENT_ACTION_UP,
                        slot as i64,
                        (x, y),
                        (sw, sh),
                        0,
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn set_clipboard(&self, text: &str) -> Result<(), String> {
        self.send_set_clipboard(text, false)
    }

    fn request_keyframe(&self) {
        // Debounce `CTRL_TYPE_RESET_VIDEO` (which restarts Android MediaCodec) to avoid PLI reset
        // stutter storms while still allowing fast recovery when genuinely needed.
        const MIN_RESET_INTERVAL_MS: u64 = 1800;
        let now = now_epoch_ms();
        let prev = self.last_reset_video_ms.load(Ordering::Relaxed);
        if prev > 0 && now.saturating_sub(prev) < MIN_RESET_INTERVAL_MS {
            return;
        }
        if self
            .last_reset_video_ms
            .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
        {
            let _ = self.write_control_msg(&[CTRL_TYPE_RESET_VIDEO]);
        }
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.dimensions.read().ok().map(|g| *g)
    }

    fn shutdown(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut c) = self.control_tx.lock()
            && let Some(sock) = c.take()
        {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
        if let Ok(mut sh) = self.shell_stream.lock()
            && let Some(sock) = sh.take()
        {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Maps common USB HID keyboard usages to Android `KeyEvent.KEYCODE_*`.
fn usb_hid_to_android_keycode(usage: u16) -> Option<i32> {
    match usage {
        0x04..=0x1D => Some(29 + (usage as i32 - 0x04)), // A..Z -> KEYCODE_A(29)..KEYCODE_Z(54)
        0x1E..=0x26 => Some(8 + (usage as i32 - 0x1E)),  // 1..9 -> KEYCODE_1(8)..KEYCODE_9(16)
        0x27 => Some(7),                                  // 0 -> KEYCODE_0
        0x28 => Some(66),                                 // Enter -> KEYCODE_ENTER
        0x29 => Some(AKEYCODE_BACK),                      // Escape -> KEYCODE_BACK
        0x2A => Some(67),                                 // Backspace -> KEYCODE_DEL
        0x2B => Some(61),                                 // Tab -> KEYCODE_TAB
        0x2C => Some(62),                                 // Space -> KEYCODE_SPACE
        0x2D => Some(69),                                 // Minus
        0x2E => Some(70),                                 // Equals
        0x36 => Some(55),                                 // Comma
        0x37 => Some(56),                                 // Period
        0x38 => Some(76),                                 // Slash
        0x4A => Some(AKEYCODE_HOME),                      // Home
        0x4C => Some(112),                                // Forward Delete
        0x4F => Some(22),                                 // Right Arrow -> DPAD_RIGHT
        0x50 => Some(21),                                 // Left Arrow -> DPAD_LEFT
        0x51 => Some(20),                                 // Down Arrow -> DPAD_DOWN
        0x52 => Some(19),                                 // Up Arrow -> DPAD_UP
        0x65 => Some(AKEYCODE_POWER),                     // Menu/Power
        _ => None,
    }
}

/// Parses `(width, height)` from an H.264 Annex-B byte buffer containing an SPS NAL unit (type 7).
///
/// Used to track dynamic portrait↔landscape emulator rotations in real time so both KRP video
/// headers and `INJECT_TOUCH_EVENT` coordinate scaling stay pixel-accurate after screen rotation.
pub(crate) fn parse_h264_sps_dimensions(annex_b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 0usize;
    while i + 4 < annex_b.len() {
        let sc_len = if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
            3
        } else if annex_b[i] == 0
            && annex_b[i + 1] == 0
            && annex_b[i + 2] == 0
            && annex_b[i + 3] == 1
        {
            4
        } else {
            i += 1;
            continue;
        };
        let nal_start = i + sc_len;
        if nal_start >= annex_b.len() {
            break;
        }
        let mut nal_end = annex_b.len();
        let mut j = nal_start + 1;
        while j + 3 <= annex_b.len() {
            if annex_b[j] == 0
                && annex_b[j + 1] == 0
                && (annex_b[j + 2] == 1 || (j + 3 < annex_b.len() && annex_b[j + 2] == 0 && annex_b[j + 3] == 1))
            {
                nal_end = j;
                break;
            }
            j += 1;
        }
        let nal_type = annex_b[nal_start] & 0x1F;
        if nal_type == 7
            && let Some(dims) = parse_h264_sps_nal(&annex_b[nal_start + 1..nal_end])
        {
            return Some(dims);
        }
        i = nal_end;
    }
    None
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte_idx = self.bit_pos / 8;
        if byte_idx >= self.data.len() {
            return None;
        }
        let shift = 7 - (self.bit_pos % 8);
        self.bit_pos += 1;
        Some(((self.data[byte_idx] >> shift) & 1) as u32)
    }

    fn read_bits(&mut self, n: usize) -> Option<u32> {
        if n > 32 {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Some(val)
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        if zeros == 0 {
            return Some(0);
        }
        let suffix = self.read_bits(zeros)?;
        ((1u32 << zeros) - 1).checked_add(suffix)
    }

    fn read_se(&mut self) -> Option<i32> {
        let code = self.read_ue()?;
        let mag = code.div_ceil(2);
        if code % 2 == 1 {
            Some(mag as i32)
        } else {
            Some(-(mag as i32))
        }
    }
}

fn skip_scaling_list(br: &mut BitReader<'_>, size: usize) -> Option<()> {
    let mut last_scale = 8i32;
    let mut next_scale = 8i32;
    for _ in 0..size {
        if next_scale != 0 {
            let delta = br.read_se()?;
            next_scale = (last_scale + delta + 256) % 256;
        }
        last_scale = if next_scale == 0 { last_scale } else { next_scale };
    }
    Some(())
}

fn parse_h264_sps_nal(nal_body: &[u8]) -> Option<(u32, u32)> {
    // Strip H.264 emulation prevention bytes (`00 00 03` -> `00 00`).
    let mut rbsp = Vec::with_capacity(nal_body.len());
    let mut k = 0usize;
    while k < nal_body.len() {
        if k + 2 < nal_body.len()
            && nal_body[k] == 0
            && nal_body[k + 1] == 0
            && nal_body[k + 2] == 3
        {
            rbsp.push(0);
            rbsp.push(0);
            k += 3;
        } else {
            rbsp.push(nal_body[k]);
            k += 1;
        }
    }

    let mut br = BitReader::new(&rbsp);
    let profile_idc = br.read_bits(8)?;
    let _constraint_flags = br.read_bits(8)?;
    let _level_idc = br.read_bits(8)?;
    let _sps_id = br.read_ue()?;

    let mut chroma_format_idc = 1u32;
    let mut separate_colour_plane_flag = 0u32;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = br.read_ue()?;
        if chroma_format_idc == 3 {
            separate_colour_plane_flag = br.read_bit()?;
        }
        let _bit_depth_luma_minus8 = br.read_ue()?;
        let _bit_depth_chroma_minus8 = br.read_ue()?;
        let _qpprime_y_zero_transform_bypass = br.read_bit()?;
        let seq_scaling_matrix_present = br.read_bit()?;
        if seq_scaling_matrix_present != 0 {
            let count = if chroma_format_idc != 3 { 8 } else { 12 };
            for idx in 0..count {
                if br.read_bit()? != 0 {
                    skip_scaling_list(&mut br, if idx < 6 { 16 } else { 64 })?;
                }
            }
        }
    }

    let _log2_max_frame_num_minus4 = br.read_ue()?;
    let pic_order_cnt_type = br.read_ue()?;
    if pic_order_cnt_type == 0 {
        let _log2_max_pic_order_cnt_lsb_minus4 = br.read_ue()?;
    } else if pic_order_cnt_type == 1 {
        let _delta_pic_order_always_zero = br.read_bit()?;
        let _offset_for_non_ref_pic = br.read_se()?;
        let _offset_for_top_to_bottom_field = br.read_se()?;
        let num_ref_frames_in_poc = br.read_ue()?.min(256);
        for _ in 0..num_ref_frames_in_poc {
            let _ = br.read_se()?;
        }
    }

    let _max_num_ref_frames = br.read_ue()?;
    let _gaps_in_frame_num_allowed = br.read_bit()?;
    let pic_width_in_mbs_minus1 = br.read_ue()?;
    let pic_height_in_map_units_minus1 = br.read_ue()?;
    let frame_mbs_only_flag = br.read_bit()?;
    if frame_mbs_only_flag == 0 {
        let _mb_adaptive_frame_field = br.read_bit()?;
    }
    let _direct_8x8_inference = br.read_bit()?;
    let frame_cropping_flag = br.read_bit()?;
    let (crop_left, crop_right, crop_top, crop_bottom) = if frame_cropping_flag != 0 {
        (br.read_ue()?, br.read_ue()?, br.read_ue()?, br.read_ue()?)
    } else {
        (0, 0, 0, 0)
    };

    let (crop_unit_x, crop_unit_y) = if separate_colour_plane_flag != 0 || chroma_format_idc == 0 {
        (1u32, 2u32 - frame_mbs_only_flag)
    } else {
        let sub_width_c = if chroma_format_idc == 1 || chroma_format_idc == 2 { 2 } else { 1 };
        let sub_height_c = if chroma_format_idc == 1 { 2 } else { 1 };
        (sub_width_c, sub_height_c * (2u32 - frame_mbs_only_flag))
    };

    let raw_w = pic_width_in_mbs_minus1.checked_add(1)?.checked_mul(16)?;
    let raw_h = pic_height_in_map_units_minus1
        .checked_add(1)?
        .checked_mul(16)?
        .checked_mul(2u32 - frame_mbs_only_flag)?;

    let width = raw_w.checked_sub(crop_left.checked_add(crop_right)?.checked_mul(crop_unit_x)?)?;
    let height = raw_h.checked_sub(crop_top.checked_add(crop_bottom)?.checked_mul(crop_unit_y)?)?;
    if (160..=8192).contains(&width) && (160..=8192).contains(&height) {
        Some((width, height))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to synthesize a minimal valid Baseline H.264 Annex-B SPS for unit testing.
    fn build_test_sps_annex_b(w: u32, h: u32) -> Vec<u8> {
        struct BitWriter {
            bytes: Vec<u8>,
            cur: u8,
            bits: u8,
        }
        impl BitWriter {
            fn new() -> Self { Self { bytes: Vec::new(), cur: 0, bits: 0 } }
            fn write_bit(&mut self, b: u32) {
                self.cur = (self.cur << 1) | ((b & 1) as u8);
                self.bits += 1;
                if self.bits == 8 {
                    self.bytes.push(self.cur);
                    self.cur = 0;
                    self.bits = 0;
                }
            }
            fn write_bits(&mut self, val: u32, n: u8) {
                for shift in (0..n).rev() {
                    self.write_bit((val >> shift) & 1);
                }
            }
            fn write_ue(&mut self, v: u32) {
                let code = v + 1;
                let leading_zeros = 31 - code.leading_zeros();
                for _ in 0..leading_zeros {
                    self.write_bit(0);
                }
                self.write_bits(code, (leading_zeros + 1) as u8);
            }
            fn finish(mut self) -> Vec<u8> {
                if self.bits > 0 {
                    self.cur <<= 8 - self.bits;
                    self.bytes.push(self.cur);
                }
                self.bytes
            }
        }

        let mb_w = w.div_ceil(16);
        let mb_h = h.div_ceil(16);
        let crop_r = (mb_w * 16 - w) / 2;
        let crop_b = (mb_h * 16 - h) / 2;

        let mut bw = BitWriter::new();
        bw.write_bits(66, 8); // Baseline profile_idc
        bw.write_bits(0xC0, 8); // constraint flags
        bw.write_bits(40, 8); // level 4.0
        bw.write_ue(0); // sps_id
        bw.write_ue(0); // log2_max_frame_num_minus4
        bw.write_ue(0); // pic_order_cnt_type
        bw.write_ue(0); // log2_max_pic_order_cnt_lsb_minus4
        bw.write_ue(1); // max_num_ref_frames
        bw.write_bit(0); // gaps_in_frame_num_allowed
        bw.write_ue(mb_w - 1);
        bw.write_ue(mb_h - 1);
        bw.write_bit(1); // frame_mbs_only_flag
        bw.write_bit(1); // direct_8x8_inference_flag
        if crop_r > 0 || crop_b > 0 {
            bw.write_bit(1);
            bw.write_ue(0);
            bw.write_ue(crop_r);
            bw.write_ue(0);
            bw.write_ue(crop_b);
        } else {
            bw.write_bit(0);
        }
        bw.write_bit(0); // vui_parameters_present_flag
        let body = bw.finish();

        let mut out = vec![0x00, 0x00, 0x00, 0x01, 0x67];
        // Escape `00 00 00/01/02/03` just like real H.264 Annex-B encoders
        let mut zeros = 0usize;
        for b in body {
            if zeros == 2 && b <= 3 {
                out.push(0x03);
                zeros = 0;
            }
            out.push(b);
            if b == 0 { zeros += 1; } else { zeros = 0; }
        }
        out
    }

    #[test]
    fn parses_h264_sps_dimensions_across_orientations_and_cropping() {
        assert_eq!(parse_h264_sps_dimensions(&build_test_sps_annex_b(1280, 720)), Some((1280, 720)));
        assert_eq!(parse_h264_sps_dimensions(&build_test_sps_annex_b(720, 1280)), Some((720, 1280)));
        assert_eq!(parse_h264_sps_dimensions(&build_test_sps_annex_b(1080, 1920)), Some((1080, 1920)));
        assert_eq!(parse_h264_sps_dimensions(&build_test_sps_annex_b(1920, 1080)), Some((1920, 1080)));
        assert_eq!(parse_h264_sps_dimensions(&[0, 0, 0, 1, 0x68, 0xEE, 0x3C]), None); // PPS only
        assert_eq!(parse_h264_sps_dimensions(&[0, 0, 0, 1, 0x67]), None); // truncated SPS
    }

    #[test]
    fn embedded_scrcpy_jar_sha256_matches_official_release() {
        let bytes = verify_embedded_scrcpy_jar().expect("embedded scrcpy-server.jar must match pinned SHA-256");
        assert!(bytes.len() > 40_000);
    }

    #[test]
    fn hid_keycode_mapping_sanity() {
        assert_eq!(usb_hid_to_android_keycode(0x04), Some(29)); // A
        assert_eq!(usb_hid_to_android_keycode(0x28), Some(66)); // Enter
        assert_eq!(usb_hid_to_android_keycode(0x29), Some(AKEYCODE_BACK));
    }
}
