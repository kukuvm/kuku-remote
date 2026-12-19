//! Pluggable `EmulatorFrameSource` abstraction decoupling video/audio/input capture backends.
//!
//! - Phase 1/2 Primary: `ScrcpyBridge` (zero-transcode H.264/HEVC + Android 11+ PCM->IMA-ADPCM audio + 10-point touch)
//! - Fallback: `WgcWindowFallback` (Windows Graphics Capture / PrintWindow when ADB is disabled)
//! - Reserved Extension Point: `MuMuIpcFrameSource` (optional Phase-2 MuMu shared-memory low-latency plugin)

use std::sync::Arc;

use kuku_proto::{KrpInputPacket, VideoFrameCodec};

#[derive(Debug, Clone)]
pub struct EncodedVideoFrame {
    pub codec: VideoFrameCodec,
    pub width: u32,
    pub height: u32,
    pub seq: u32,
    pub rotation_deg: u16,
    pub keyframe: bool,
    pub bytes: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct RgbaVideoFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u32,
    pub rotation_deg: u16,
    pub bytes: Arc<Vec<u8>>,
}

pub trait EmulatorFrameSource: Send + Sync {
    /// Capture backend label exposed in `capabilities.ext["emulator_capture_mode"]`.
    fn capture_mode(&self) -> &'static str;

    /// Returns `true` if the underlying stream/worker is still healthy.
    fn is_alive(&self) -> bool;

    /// Pre-encoded video frame (zero-transcode passthrough for `scrcpy-server`).
    fn latest_video_frame(&self, after_seq: u32) -> Option<EncodedVideoFrame>;

    /// Latest RGBA frame sequence (used only by raw-RGBA sources like WGC fallback / future MuMu IPC).
    fn latest_rgba_seq(&self) -> Option<u32>;

    /// Latest RGBA frame payload (used only by raw-RGBA sources).
    fn latest_rgba_frame(&self) -> Option<RgbaVideoFrame>;

    /// Independent emulator audio frame (`OP_AUDIO_FRAME` = `0x13`) isolated from host WASAPI.
    fn next_audio_frame(&self, after_seq: u32) -> Option<(u32, Arc<Vec<u8>>)>;

    /// Injects touch/key/nav/mouse/scroll events into this emulator instance.
    fn dispatch_input(&self, packet: &KrpInputPacket) -> Result<(), String>;

    /// Sets clipboard text inside the emulator if supported by this capture source.
    fn set_clipboard(&self, text: &str) -> Result<(), String>;

    /// Requests an immediate IDR keyframe / encoder reset.
    fn request_keyframe(&self);

    /// Current observed video dimensions `(w, h)`.
    fn dimensions(&self) -> Option<(u32, u32)>;

    /// Cleanly tears down sockets, worker threads, and remote capture processes without stopping the emulator itself.
    fn shutdown(&self);
}
