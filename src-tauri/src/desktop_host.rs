//! Native Desktop Host backend for **macOS** (`RemoteNodeKind::MacOsDesktop`) and **Windows**
//! (`RemoteNodeKind::WindowsDesktop`) inside `KuKu Remote` (`kuku-remote` ONLY — `KuKuVM` never
//! acts as a macOS desktop controlled host).
//!
//! Architecture inspired by RustDesk:
//! - **macOS**:
//!   - Multi-monitor enumeration via `CoreGraphics` (`CGGetActiveDisplayList` + `CGDisplayBounds`).
//!   - Demand-driven 60 FPS GPU capture via Apple `ScreenCaptureKit` (`macos_capture.m` `SCStream`,
//!     including live cursor; 0% CPU when no remote viewer is subscribed).
//!   - Mouse / Scroll / HID Keyboard / Unicode Text injection via `CoreGraphics` `CGEventPost`.
//!   - System clipboard (`pbpaste`/`pbcopy`) + Lock Screen + TCC permission helpers.
//! - **Windows**:
//!   - Multi-monitor enumeration via Win32 `EnumDisplayMonitors` + `GetMonitorInfoW`.
//!   - Per-monitor screen capture via Win32 `BitBlt(SRCCOPY | CAPTUREBLT)` + top-down 32-bit DIB.
//!   - Mouse / Wheel / HID Keyboard / Unicode UTF-16 Text injection via Win32 `SendInput`.
//!   - Native Win32 Clipboard (`CF_UNICODETEXT`) + `LockWorkStation()`.

use kuku_proto::{CursorShapeSync, KrpInputPacket};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use kuku_proto::{CursorShapeKind, NavActionCode};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DesktopMonitorInfo {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub refresh_rate: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
    pub native_id: u64,
}

pub(crate) fn score_display_mode_fit(req_w: u32, req_h: u32, mw: u32, mh: u32) -> f64 {
    let rw = (req_w.max(320)) as f64;
    let rh = (req_h.max(240)) as f64;
    let cw = (mw.max(320)) as f64;
    let ch = (mh.max(240)) as f64;
    let req_aspect = rw / rh;
    let mode_aspect = cw / ch;
    let aspect_err = (mode_aspect.ln() - req_aspect.ln()).abs();
    let size_err = ((cw / rw).ln().abs() + (ch / rh).ln().abs()) * 0.5;
    let undershoot_penalty = if cw < rw * 0.92 || ch < rh * 0.92 {
        0.08
    } else {
        0.0
    };
    aspect_err * 4.0 + size_err + undershoot_penalty
}

#[derive(Debug, Clone, Default)]
pub struct DesktopInputState {
    pub last_buttons: u8,
    pub last_abs_x: f64,
    pub last_abs_y: f64,
    pub last_left_down_ms: u64,
    pub last_left_down_x: f64,
    pub last_left_down_y: f64,
    pub left_click_count: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DesktopPermissionStatus {
    pub supported: bool,
    pub platform: String,
    pub screen_capture_granted: bool,
    pub input_control_granted: bool,
    #[serde(default)]
    pub is_elevated: bool,
    #[serde(default)]
    pub firewall_ready: bool,
}

/// Fast 4-lane ILP 64-bit word hash over a raw BGRA/RGBA frame buffer for zero-waste static-screen detection.
pub fn fast_hash_frame_u64(bytes: &[u8]) -> u64 {
    const P0: u64 = 0x0000_0100_0000_01b3;
    const P1: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h0: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h1: u64 = 0x8422_2325_cbf2_9ce4;
    let mut h2: u64 = 0x517c_c1b7_2722_0a95;
    let mut h3: u64 = 0x2722_0a95_517c_c1b7;

    let chunks32 = bytes.chunks_exact(32);
    let rem32 = chunks32.remainder();
    for c in chunks32 {
        let w0 = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        let w1 = u64::from_le_bytes([c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15]]);
        let w2 = u64::from_le_bytes([c[16], c[17], c[18], c[19], c[20], c[21], c[22], c[23]]);
        let w3 = u64::from_le_bytes([c[24], c[25], c[26], c[27], c[28], c[29], c[30], c[31]]);
        h0 = (h0 ^ w0).wrapping_mul(P0);
        h1 = (h1 ^ w1).wrapping_mul(P1);
        h2 = (h2 ^ w2).wrapping_mul(P0);
        h3 = (h3 ^ w3).wrapping_mul(P1);
    }

    let mut h = h0
        .rotate_left(5)
        ^ h1.rotate_left(17)
        ^ h2.rotate_left(31)
        ^ h3.rotate_left(47);
    let chunks8 = rem32.chunks_exact(8);
    let rem = chunks8.remainder();
    for c in chunks8 {
        let w = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        h = (h ^ w).wrapping_mul(P0);
    }
    for &b in rem {
        h = (h ^ u64::from(b)).wrapping_mul(P0);
    }
    h ^ (bytes.len() as u64)
}

/// Fast 32-bit word BGRA -> RGBA swizzle (sets alpha = 255) for desktop framebuffer capture.
pub fn bgra_to_rgba_u32(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let px = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let rgba = ((px & 0x0000_00FF) << 16)
            | (px & 0x0000_FF00)
            | ((px >> 16) & 0x0000_00FF)
            | 0xFF00_0000;
        d.copy_from_slice(&rgba.to_le_bytes());
    }
}

/// Fast 2x2-averaged RGBA downscaler when `max_short_edge > 0` and the source exceeds it.
#[allow(dead_code)]
pub fn downscale_rgba_short_edge(
    w: u32,
    h: u32,
    rgba: &[u8],
    max_short_edge: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if max_short_edge == 0 || w == 0 || h == 0 {
        return None;
    }
    let short_edge = w.min(h);
    if short_edge <= max_short_edge {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    let scale = f64::from(max_short_edge) / f64::from(short_edge);
    let dst_w = (((f64::from(w) * scale).round() as u32) & !1).max(160);
    let dst_h = (((f64::from(h) * scale).round() as u32) & !1).max(160);
    if dst_w >= w && dst_h >= h {
        return None;
    }
    let mut out = vec![255u8; (dst_w as usize) * (dst_h as usize) * 4];
    let src_stride = (w as usize) * 4;
    let dst_stride = (dst_w as usize) * 4;
    for dy in 0..dst_h {
        let sy0 = ((u64::from(dy) * u64::from(h)) / u64::from(dst_h)).min(u64::from(h - 1)) as usize;
        let sy1 = (sy0 + 1).min((h - 1) as usize);
        let row0 = &rgba[sy0 * src_stride..(sy0 + 1) * src_stride];
        let row1 = &rgba[sy1 * src_stride..(sy1 + 1) * src_stride];
        let dst_row = &mut out[(dy as usize) * dst_stride..(dy as usize + 1) * dst_stride];
        for dx in 0..dst_w {
            let sx0 = ((u64::from(dx) * u64::from(w)) / u64::from(dst_w)).min(u64::from(w - 1)) as usize;
            let sx1 = (sx0 + 1).min((w - 1) as usize);
            let o00 = sx0 * 4;
            let o10 = sx1 * 4;
            let d = (dx as usize) * 4;
            for c in 0..3 {
                let sum = u16::from(row0[o00 + c])
                    + u16::from(row0[o10 + c])
                    + u16::from(row1[o00 + c])
                    + u16::from(row1[o10 + c]);
                dst_row[d + c] = ((sum + 2) >> 2) as u8;
            }
            dst_row[d + 3] = 255;
        }
    }
    Some((dst_w, dst_h, out))
}

/// Maps normalized `0..=65535` (or raw pixel) desktop pointer coords onto a monitor's global bounds.
pub fn map_pointer_to_monitor(
    monitor: &DesktopMonitorInfo,
    x_or_dx: i32,
    y_or_dy: i32,
) -> (f64, f64) {
    let nx = (x_or_dx.clamp(0, 65_535) as f64) / 65_535.0;
    let ny = (y_or_dy.clamp(0, 65_535) as f64) / 65_535.0;
    let gx = (monitor.origin_x as f64) + nx * (monitor.width.saturating_sub(1).max(1) as f64);
    let gy = (monitor.origin_y as f64) + ny * (monitor.height.saturating_sub(1).max(1) as f64);
    (gx, gy)
}

/// Maps USB HID Usage Page `0x07` key codes to macOS virtual `CGKeyCode`s.
pub fn hid_usage_to_macos_keycode(usage: u16) -> Option<u16> {
    let code = match usage {
        0x04 => 0x00, // A
        0x05 => 0x0B, // B
        0x06 => 0x08, // C
        0x07 => 0x02, // D
        0x08 => 0x0E, // E
        0x09 => 0x03, // F
        0x0A => 0x05, // G
        0x0B => 0x04, // H
        0x0C => 0x22, // I
        0x0D => 0x26, // J
        0x0E => 0x28, // K
        0x0F => 0x25, // L
        0x10 => 0x2E, // M
        0x11 => 0x2D, // N
        0x12 => 0x1F, // O
        0x13 => 0x23, // P
        0x14 => 0x0C, // Q
        0x15 => 0x0F, // R
        0x16 => 0x01, // S
        0x17 => 0x11, // T
        0x18 => 0x20, // U
        0x19 => 0x09, // V
        0x1A => 0x0D, // W
        0x1B => 0x07, // X
        0x1C => 0x10, // Y
        0x1D => 0x06, // Z
        0x1E => 0x12, // 1
        0x1F => 0x13, // 2
        0x20 => 0x14, // 3
        0x21 => 0x15, // 4
        0x22 => 0x17, // 5
        0x23 => 0x16, // 6
        0x24 => 0x1A, // 7
        0x25 => 0x1C, // 8
        0x26 => 0x19, // 9
        0x27 => 0x1D, // 0
        0x28 => 0x24, // Return
        0x29 => 0x35, // Escape
        0x2A => 0x33, // Backspace
        0x2B => 0x30, // Tab
        0x2C => 0x31, // Space
        0x2D => 0x1B, // -
        0x2E => 0x18, // =
        0x2F => 0x21, // [
        0x30 => 0x1E, // ]
        0x31 => 0x2A, // \
        0x33 => 0x29, // ;
        0x34 => 0x27, // '
        0x35 => 0x32, // `
        0x36 => 0x2B, // ,
        0x37 => 0x2F, // .
        0x38 => 0x2C, // /
        0x39 => 0x39, // CapsLock
        0x3A => 0x7A, // F1
        0x3B => 0x78, // F2
        0x3C => 0x63, // F3
        0x3D => 0x76, // F4
        0x3E => 0x60, // F5
        0x3F => 0x61, // F6
        0x40 => 0x62, // F7
        0x41 => 0x64, // F8
        0x42 => 0x65, // F9
        0x43 => 0x6D, // F10
        0x44 => 0x67, // F11
        0x45 => 0x6F, // F12
        0x46 => 0x69, // PrintScreen -> F13
        0x47 => 0x6B, // ScrollLock -> F14
        0x48 => 0x71, // Pause -> F15
        0x49 => 0x72, // Insert -> Help/Insert
        0x4A => 0x73, // Home
        0x4B => 0x74, // PageUp
        0x4C => 0x75, // ForwardDelete
        0x4D => 0x77, // End
        0x4E => 0x79, // PageDown
        0x4F => 0x7C, // RightArrow
        0x50 => 0x7B, // LeftArrow
        0x51 => 0x7D, // DownArrow
        0x52 => 0x7E, // UpArrow
        0xE0 => 0x3B, // LeftControl
        0xE1 => 0x38, // LeftShift
        0xE2 => 0x3A, // LeftAlt/Option
        0xE3 => 0x37, // LeftGUI/Command
        0xE4 => 0x3E, // RightControl
        0xE5 => 0x3C, // RightShift
        0xE6 => 0x3D, // RightAlt/Option
        0xE7 => 0x36, // RightGUI/Command
        _ => return None,
    };
    Some(code)
}

/// Maps USB HID Usage Page `0x07` key codes to Win32 Virtual-Key (`VK_*`) codes.
pub fn hid_usage_to_windows_vk(usage: u16) -> Option<u16> {
    let vk = match usage {
        0x04..=0x1D => 0x41 + (usage - 0x04), // A-Z
        0x1E..=0x26 => 0x31 + (usage - 0x1E), // 1-9
        0x27 => 0x30,                         // 0
        0x28 => 0x0D,                         // VK_RETURN
        0x29 => 0x1B,                         // VK_ESCAPE
        0x2A => 0x08,                         // VK_BACK
        0x2B => 0x09,                         // VK_TAB
        0x2C => 0x20,                         // VK_SPACE
        0x2D => 0xBD,                         // VK_OEM_MINUS
        0x2E => 0xBB,                         // VK_OEM_PLUS
        0x2F => 0xDB,                         // VK_OEM_4 '['
        0x30 => 0xDD,                         // VK_OEM_6 ']'
        0x31 | 0x32 => 0xDC,                  // VK_OEM_5 '\' / Non-US '#'
        0x33 => 0xBA,                         // VK_OEM_1 ';'
        0x34 => 0xDE,                         // VK_OEM_7 '\''
        0x35 => 0xC0,                         // VK_OEM_3 '`'
        0x36 => 0xBC,                         // VK_OEM_COMMA
        0x37 => 0xBE,                         // VK_OEM_PERIOD
        0x38 => 0xBF,                         // VK_OEM_2 '/'
        0x39 => 0x14,                         // VK_CAPITAL
        0x3A..=0x45 => 0x70 + (usage - 0x3A), // F1-F12
        0x46 => 0x2C,                         // VK_SNAPSHOT (PrintScreen)
        0x47 => 0x91,                         // VK_SCROLL (ScrollLock)
        0x48 => 0x13,                         // VK_PAUSE
        0x49 => 0x2D,                         // VK_INSERT
        0x4A => 0x24,                         // VK_HOME
        0x4B => 0x21,                         // VK_PRIOR (PageUp)
        0x4C => 0x2E,                         // VK_DELETE
        0x4D => 0x23,                         // VK_END
        0x4E => 0x22,                         // VK_NEXT (PageDown)
        0x4F => 0x27,                         // VK_RIGHT
        0x50 => 0x25,                         // VK_LEFT
        0x51 => 0x28,                         // VK_DOWN
        0x52 => 0x26,                         // VK_UP
        0x53 => 0x90,                         // VK_NUMLOCK
        0x54 => 0x6F,                         // VK_DIVIDE
        0x55 => 0x6A,                         // VK_MULTIPLY
        0x56 => 0x6D,                         // VK_SUBTRACT
        0x57 => 0x6B,                         // VK_ADD
        0x58 => 0x0D,                         // Numpad Enter (VK_RETURN + extended)
        0x59..=0x61 => 0x61 + (usage - 0x59), // VK_NUMPAD1..=VK_NUMPAD9
        0x62 => 0x60,                         // VK_NUMPAD0
        0x63 => 0x6E,                         // VK_DECIMAL
        0x64 => 0xE2,                         // VK_OEM_102
        0x65 => 0x5D,                         // VK_APPS (Context Menu)
        0xE0 => 0xA2,                         // VK_LCONTROL
        0xE1 => 0xA0,                         // VK_LSHIFT
        0xE2 => 0xA4,                         // VK_LMENU
        0xE3 => 0x5B,                         // VK_LWIN
        0xE4 => 0xA3,                         // VK_RCONTROL
        0xE5 => 0xA1,                         // VK_RSHIFT
        0xE6 => 0xA5,                         // VK_RMENU
        0xE7 => 0x5C,                         // VK_RWIN
        _ => return None,
    };
    Some(vk)
}

/// Returns whether a Win32 Virtual-Key requires `KEYEVENTF_EXTENDEDKEY` (`0x0001`) so games,
/// DirectX/Unreal/Unity titles, terminals, and RDP distinguish navigation/right-hand keys from Numpad.
pub fn is_windows_extended_vk(vk: u16, hid_usage: u16) -> bool {
    if hid_usage == 0x58 || hid_usage == 0x54 {
        return true;
    }
    matches!(
        vk,
        0x21..=0x28 | 0x2C | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0x6F | 0x90 | 0xA3 | 0xA5
    )
}

// ============================================================================
// macOS Desktop Host Implementation (`ScreenCaptureKit` + `CoreGraphics`)
// ============================================================================
#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
    const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
    const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
    const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
    const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
    const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
    const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
    const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;

    const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
    const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
    const K_CG_MOUSE_BUTTON_CENTER: u32 = 2;
    const K_CG_MOUSE_BUTTON_X1: u32 = 3;
    const K_CG_MOUSE_BUTTON_X2: u32 = 4;

    const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;
    const K_CG_MOUSE_EVENT_DELTA_X: u32 = 4;
    const K_CG_MOUSE_EVENT_DELTA_Y: u32 = 5;

    const K_CG_SCROLL_UNIT_PIXEL: u32 = 0;
    const K_CG_SCROLL_UNIT_LINE: u32 = 1;

    const K_CG_EVENT_FLAG_SHIFT: u64 = 0x0002_0000;
    const K_CG_EVENT_FLAG_CONTROL: u64 = 0x0004_0000;
    const K_CG_EVENT_FLAG_ALTERNATE: u64 = 0x0008_0000;
    const K_CG_EVENT_FLAG_COMMAND: u64 = 0x0010_0000;

    unsafe extern "C" {
        // From `src/macos_capture.m` (`ScreenCaptureKit` + TCC helpers)
        fn kuku_macos_preflight_screen_capture() -> i32;
        fn kuku_macos_probe_screen_capture_live() -> i32;
        fn kuku_macos_request_screen_capture() -> i32;
        fn kuku_macos_is_accessibility_trusted() -> i32;
        fn kuku_macos_prompt_accessibility() -> i32;
        fn kuku_macos_capture_start(display_id: u32, max_w: u32, max_h: u32, fps: u32) -> i32;
        fn kuku_macos_capture_stop();
        fn kuku_macos_capture_set_h264_mode(enabled: i32);
        fn kuku_macos_capture_set_hevc_mode(enabled: i32);
        fn kuku_macos_capture_set_h264_bitrate(bitrate_bps: u32);
        fn kuku_macos_capture_set_max_height(max_h: u32);
        fn kuku_macos_capture_set_fps(fps: u32);
        fn kuku_macos_capture_request_h264_keyframe();
        fn kuku_macos_capture_wake(wake_fps: u32);
        fn kuku_macos_capture_take_video(
            after_seq: u32,
            out_w: *mut u32,
            out_h: *mut u32,
            out_seq: *mut u32,
            out_is_key: *mut u8,
            out_is_hevc: *mut u8,
            out_ptr: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32;
        fn kuku_macos_capture_take_h264(
            after_seq: u32,
            out_w: *mut u32,
            out_h: *mut u32,
            out_seq: *mut u32,
            out_is_key: *mut u8,
            out_ptr: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32;
        fn kuku_macos_capture_take_audio_pcm24k(
            after_seq: u32,
            out_seq: *mut u32,
            out_pcm960: *mut i16,
        ) -> i32;
        fn kuku_macos_capture_latest_seq() -> u32;
        fn kuku_macos_capture_latest_h264_seq() -> u32;
        fn kuku_macos_capture_take_rgba(
            since_seq: u32,
            out_w: *mut u32,
            out_h: *mut u32,
            out_seq: *mut u32,
            out_ptr: *mut *mut u8,
            out_len: *mut usize,
        ) -> i32;
        fn kuku_macos_free_buffer(ptr: *mut u8);
        fn kuku_macos_current_cursor_shape() -> u8;
        fn kuku_macos_trigger_dock_action(kind: i32) -> i32;
        fn kuku_macos_set_privacy_blackout(enabled: i32);
        fn kuku_macos_is_virtual_display(display_id: u32) -> i32;
        fn kuku_macos_create_virtual_display(
            width: u32,
            height: u32,
            refresh_rate: u32,
            hi_dpi: i32,
            custom_name: *const i8,
            out_display_id: *mut u32,
        ) -> i32;
        fn kuku_macos_remove_virtual_display(display_id: u32) -> i32;
        fn kuku_macos_query_session_lock_state(
            out_logged_in: *mut i32,
            out_screen_locked: *mut i32,
        ) -> i32;
        fn kuku_macos_inspect_ui_tree_json(
            mon_origin_x: i32,
            mon_origin_y: i32,
            mon_w: u32,
            mon_h: u32,
            max_depth: u8,
            max_nodes: u16,
            clickable_only: u8,
        ) -> *mut u8;

        // From CoreGraphics & CoreFoundation
        fn CGGetActiveDisplayList(
            max_displays: u32,
            active_displays: *mut u32,
            display_count: *mut u32,
        ) -> i32;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
        fn CGDisplayCopyAllDisplayModes(display: u32, options: *const c_void) -> *const c_void;
        fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeGetHeight(mode: *const c_void) -> usize;
        fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeGetRefreshRate(mode: *const c_void) -> f64;
        fn CGDisplayModeIsUsableForDesktopGUI(mode: *const c_void) -> bool;
        fn CGDisplayModeRetain(mode: *const c_void) -> *const c_void;
        fn CGDisplayModeRelease(mode: *const c_void);
        fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
        fn CGConfigureDisplayWithDisplayMode(
            config: *mut c_void,
            display: u32,
            mode: *const c_void,
            options: *const c_void,
        ) -> i32;
        fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
        fn CGCancelDisplayConfiguration(config: *mut c_void) -> i32;
        fn CFArrayGetCount(the_array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
        fn CGEventCreateMouseEvent(
            source: *const c_void,
            mouse_type: u32,
            mouse_cursor_position: CGPoint,
            mouse_button: u32,
        ) -> *mut c_void;
        fn CGEventCreateScrollWheelEvent2(
            source: *const c_void,
            units: u32,
            wheel_count: u32,
            wheel1: i32,
            wheel2: i32,
            wheel3: i32,
        ) -> *mut c_void;
        fn CGEventSourceCreate(state_id: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventKeyboardSetUnicodeString(
            event: *mut c_void,
            string_length: usize,
            unicode_string: *const u16,
        );
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(cf: *const c_void);
    }

    pub fn list_monitors() -> Vec<DesktopMonitorInfo> {
        let mut ids = [0u32; 16];
        let mut count = 0u32;
        let st = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if st != 0 || count == 0 {
            return vec![DesktopMonitorInfo {
                id: "display-0".into(),
                name: "macOS Display 1".into(),
                width: 1440,
                height: 900,
                origin_x: 0,
                origin_y: 0,
                refresh_rate: 60,
                is_primary: true,
                is_virtual: false,
                native_id: unsafe { CGMainDisplayID() } as u64,
            }];
        }
        let main_id = unsafe { CGMainDisplayID() };
        let mut out = Vec::with_capacity(count as usize);
        for (idx, &did) in ids.iter().take(count as usize).enumerate() {
            let bounds = unsafe { CGDisplayBounds(did) };
            let hz = unsafe {
                let mode = CGDisplayCopyDisplayMode(did);
                if !mode.is_null() {
                    let rate = CGDisplayModeGetRefreshRate(mode);
                    CGDisplayModeRelease(mode);
                    if rate >= 30.0 {
                        (rate.round() as u32).clamp(30, 144)
                    } else {
                        60
                    }
                } else {
                    60
                }
            };
            let is_primary = did == main_id;
            let is_virtual = unsafe { kuku_macos_is_virtual_display(did) != 0 };
            out.push(DesktopMonitorInfo {
                id: format!("display-{idx}"),
                name: if is_virtual {
                    format!("Display {} (Virtual)", idx + 1)
                } else if is_primary {
                    format!("Display {} (Primary)", idx + 1)
                } else {
                    format!("Display {}", idx + 1)
                },
                width: (bounds.size.width.round().max(320.0)) as u32,
                height: (bounds.size.height.round().max(240.0)) as u32,
                origin_x: bounds.origin.x.round() as i32,
                origin_y: bounds.origin.y.round() as i32,
                refresh_rate: hz,
                is_primary,
                is_virtual,
                native_id: did as u64,
            });
        }
        out
    }

    pub fn create_virtual_display(
        width: u32,
        height: u32,
        refresh_rate: u32,
        hi_dpi: bool,
        name: Option<&str>,
    ) -> Result<String, String> {
        let cname = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| std::ffi::CString::new(s).ok());
        let name_ptr = cname.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let mut out_did = 0u32;
        let rc = unsafe {
            kuku_macos_create_virtual_display(
                width.clamp(800, 3840),
                height.clamp(600, 2160),
                refresh_rate.clamp(30, 144),
                if hi_dpi { 1 } else { 0 },
                name_ptr,
                &mut out_did,
            )
        };
        match rc {
            0 if out_did != 0 => {
                let mons = list_monitors();
                let found_id = mons
                    .iter()
                    .find(|m| m.native_id == u64::from(out_did))
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| format!("display-{}", mons.len().saturating_sub(1)));
                Ok(found_id)
            }
            -1 => Err("VIRTUAL_DISPLAY_OS_UNSUPPORTED: CGVirtualDisplay is unavailable on this macOS version".into()),
            -2 => Err("VIRTUAL_DISPLAY_LIMIT_REACHED: maximum of 4 virtual displays reached".into()),
            _ => Err("VIRTUAL_DISPLAY_CREATE_FAILED: failed to create macOS virtual display".into()),
        }
    }

    pub fn remove_virtual_display(target_id: &str) -> Result<(), String> {
        if target_id.trim().eq_ignore_ascii_case("all") || target_id.trim().is_empty() {
            let _ = unsafe { kuku_macos_remove_virtual_display(0) };
            return Ok(());
        }
        let mons = list_monitors();
        let target = mons
            .iter()
            .find(|m| m.id == target_id)
            .or_else(|| mons.iter().rev().find(|m| m.is_virtual))
            .ok_or_else(|| "VIRTUAL_DISPLAY_NOT_FOUND: no virtual display found".to_owned())?;
        if !target.is_virtual {
            return Err("VIRTUAL_DISPLAY_PHYSICAL_PROTECTED: physical displays cannot be removed".into());
        }
        let rc = unsafe { kuku_macos_remove_virtual_display(target.native_id as u32) };
        if rc == 0 {
            Ok(())
        } else {
            Err("VIRTUAL_DISPLAY_REMOVE_FAILED: failed to remove virtual display".into())
        }
    }

    pub fn query_session_lock_state() -> (bool, bool) {
        let mut logged_in = 1i32;
        let mut locked = 0i32;
        unsafe {
            let _ = kuku_macos_query_session_lock_state(&mut logged_in, &mut locked);
        }
        (logged_in != 0, locked != 0)
    }

    #[derive(serde::Deserialize)]
    struct MacUiTreeJson {
        root_window: String,
        #[serde(default)]
        truncated: bool,
        #[serde(default)]
        nodes: Vec<kuku_proto::UiNodeSummary>,
    }

    pub fn inspect_ui_tree(
        monitor: &DesktopMonitorInfo,
        max_depth: u8,
        max_nodes: u16,
        clickable_only: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        let ptr = unsafe {
            kuku_macos_inspect_ui_tree_json(
                monitor.origin_x,
                monitor.origin_y,
                monitor.width,
                monitor.height,
                max_depth.clamp(1, 12),
                max_nodes.clamp(8, 256),
                u8::from(clickable_only),
            )
        };
        if ptr.is_null() {
            return Err("CAPABILITY_UNSUPPORTED: macOS Accessibility permission is not granted for UI tree inspection".into());
        }
        let json_str = unsafe {
            let cstr = std::ffi::CStr::from_ptr(ptr.cast());
            let s = cstr.to_string_lossy().into_owned();
            kuku_macos_free_buffer(ptr);
            s
        };
        let parsed: MacUiTreeJson = serde_json::from_str(&json_str)
            .map_err(|e| format!("failed to parse macOS AX UI tree: {e}"))?;
        Ok((
            parsed.root_window,
            monitor.width,
            monitor.height,
            parsed.nodes,
            parsed.truncated,
        ))
    }

    struct MacSavedDisplayMode {
        mode_ref: usize,
        width: u32,
        height: u32,
    }

    static MAC_SAVED_MODES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u32, MacSavedDisplayMode>>,
    > = std::sync::OnceLock::new();

    #[allow(clippy::type_complexity)]
    pub fn list_monitor_display_modes(
        monitor: &DesktopMonitorInfo,
    ) -> Result<((u32, u32), (u32, u32), Vec<kuku_proto::DisplayResolutionOption>), String> {
        let did = monitor.native_id as u32;
        let cur_bounds = unsafe { CGDisplayBounds(did) };
        let cur = (
            (cur_bounds.size.width.round().max(320.0)) as u32,
            (cur_bounds.size.height.round().max(240.0)) as u32,
        );
        let orig = MAC_SAVED_MODES
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .ok()
            .and_then(|g| g.get(&did).map(|m| (m.width, m.height)))
            .unwrap_or(cur);

        let mut unique: Vec<(u32, u32)> = Vec::new();
        unsafe {
            let arr = CGDisplayCopyAllDisplayModes(did, ptr::null());
            if !arr.is_null() {
                let n = CFArrayGetCount(arr);
                for i in 0..n {
                    let m = CFArrayGetValueAtIndex(arr, i);
                    if m.is_null() || !CGDisplayModeIsUsableForDesktopGUI(m) {
                        continue;
                    }
                    let w = CGDisplayModeGetWidth(m) as u32;
                    let h = CGDisplayModeGetHeight(m) as u32;
                    if w >= 800 && h >= 600 && !unique.contains(&(w, h)) {
                        unique.push((w, h));
                    }
                }
                CFRelease(arr);
            }
        }
        if !unique.contains(&orig) {
            unique.push(orig);
        }
        if !unique.contains(&cur) {
            unique.push(cur);
        }
        unique.sort_by(|a, b| (b.0 as u64 * b.1 as u64).cmp(&(a.0 as u64 * a.1 as u64)));
        let modes = unique
            .into_iter()
            .take(40)
            .map(|(w, h)| kuku_proto::DisplayResolutionOption {
                width: w,
                height: h,
                is_native: (w, h) == orig,
            })
            .collect();
        Ok((cur, orig, modes))
    }

    pub fn set_monitor_display_resolution(
        monitor: &DesktopMonitorInfo,
        width: u32,
        height: u32,
    ) -> Result<(u32, u32), String> {
        let did = monitor.native_id as u32;
        let saved_lock =
            MAC_SAVED_MODES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));

        if width == 0 || height == 0 {
            let saved_opt = saved_lock.lock().ok().and_then(|mut g| g.remove(&did));
            if let Some(saved) = saved_opt {
                unsafe {
                    let mode_ptr = saved.mode_ref as *const c_void;
                    let mut cfg: *mut c_void = ptr::null_mut();
                    if CGBeginDisplayConfiguration(&mut cfg) == 0 && !cfg.is_null() {
                        if CGConfigureDisplayWithDisplayMode(cfg, did, mode_ptr, ptr::null()) == 0 {
                            let _ = CGCompleteDisplayConfiguration(cfg, 1); // kCGConfigureForSession
                        } else {
                            let _ = CGCancelDisplayConfiguration(cfg);
                        }
                    }
                    CGDisplayModeRelease(mode_ptr);
                }
                return Ok((saved.width, saved.height));
            }
            let b = unsafe { CGDisplayBounds(did) };
            return Ok((b.size.width.round() as u32, b.size.height.round() as u32));
        }

        // Save original mode before first switch
        if let Ok(mut guard) = saved_lock.lock()
            && let std::collections::hash_map::Entry::Vacant(e) = guard.entry(did) {
                unsafe {
                    let cur_mode = CGDisplayCopyDisplayMode(did);
                    if !cur_mode.is_null() {
                        let cw = CGDisplayModeGetWidth(cur_mode) as u32;
                        let ch = CGDisplayModeGetHeight(cur_mode) as u32;
                        e.insert(MacSavedDisplayMode {
                                mode_ref: cur_mode as usize,
                                width: cw,
                                height: ch,
                            });
                    }
                }
            }

        let mut chosen_w = width;
        let mut chosen_h = height;
        unsafe {
            let arr = CGDisplayCopyAllDisplayModes(did, ptr::null());
            if arr.is_null() {
                return Err("无法枚举 macOS 显示器分辨率列表".into());
            }
            let n = CFArrayGetCount(arr);
            let mut best_mode: *const c_void = ptr::null();
            let mut best_score: u64 = 0;
            for i in 0..n {
                let m = CFArrayGetValueAtIndex(arr, i);
                if m.is_null() || !CGDisplayModeIsUsableForDesktopGUI(m) {
                    continue;
                }
                let w = CGDisplayModeGetWidth(m) as u32;
                let h = CGDisplayModeGetHeight(m) as u32;
                if w == width && h == height {
                    let px_w = CGDisplayModeGetPixelWidth(m) as u64;
                    let hz = (CGDisplayModeGetRefreshRate(m).round().max(60.0)) as u64;
                    // Prefer HiDPI Retina backing + highest refresh rate
                    let hidpi_bonus = if px_w > (w as u64) { 1_000_000 } else { 0 };
                    let score = hidpi_bonus + hz;
                    if best_mode.is_null() || score > best_score {
                        best_mode = m;
                        best_score = score;
                        chosen_w = w;
                        chosen_h = h;
                    }
                }
            }
            if best_mode.is_null() {
                let mut best_pen = f64::INFINITY;
                for i in 0..n {
                    let m = CFArrayGetValueAtIndex(arr, i);
                    if m.is_null() || !CGDisplayModeIsUsableForDesktopGUI(m) {
                        continue;
                    }
                    let w = CGDisplayModeGetWidth(m) as u32;
                    let h = CGDisplayModeGetHeight(m) as u32;
                    if !(800..=3840).contains(&w) || !(600..=2400).contains(&h) {
                        continue;
                    }
                    let px_w = CGDisplayModeGetPixelWidth(m) as u64;
                    let hz = (CGDisplayModeGetRefreshRate(m).round().max(60.0)) as u64;
                    let pen = super::score_display_mode_fit(width, height, w, h)
                        - if px_w > (w as u64) { 0.02 } else { 0.0 }
                        - ((hz.min(144) as f64) * 0.0001);
                    if pen < best_pen {
                        best_pen = pen;
                        best_mode = m;
                        chosen_w = w;
                        chosen_h = h;
                    }
                }
            }
            if best_mode.is_null() {
                CFRelease(arr);
                return Err(format!("当前显示器不支持 {width}×{height} 分辨率"));
            }
            let retained = CGDisplayModeRetain(best_mode);
            CFRelease(arr);

            let mut cfg: *mut c_void = ptr::null_mut();
            if CGBeginDisplayConfiguration(&mut cfg) != 0 || cfg.is_null() {
                CGDisplayModeRelease(retained);
                return Err("无法开始 macOS 显示器配置事务".into());
            }
            let rc = CGConfigureDisplayWithDisplayMode(cfg, did, retained, ptr::null());
            if rc != 0 {
                let _ = CGCancelDisplayConfiguration(cfg);
                CGDisplayModeRelease(retained);
                return Err(format!("切换分辨率失败 (CGError {rc})"));
            }
            let done = CGCompleteDisplayConfiguration(cfg, 1); // kCGConfigureForSession
            CGDisplayModeRelease(retained);
            if done != 0 {
                return Err(format!("提交分辨率变更失败 (CGError {done})"));
            }
        }
        Ok((chosen_w, chosen_h))
    }

    pub fn restore_all_display_resolutions() {
        let _ = unsafe { kuku_macos_remove_virtual_display(0) };
        let Some(lock) = MAC_SAVED_MODES.get() else {
            return;
        };
        let drained: Vec<(u32, MacSavedDisplayMode)> = match lock.lock() {
            Ok(mut g) => g.drain().collect(),
            Err(_) => return,
        };
        if drained.is_empty() {
            return;
        }
        unsafe {
            let mut cfg: *mut c_void = ptr::null_mut();
            let has_tx = CGBeginDisplayConfiguration(&mut cfg) == 0 && !cfg.is_null();
            let mut any_ok = false;
            for (did, saved) in &drained {
                let mode_ptr = saved.mode_ref as *const c_void;
                if has_tx && CGConfigureDisplayWithDisplayMode(cfg, *did, mode_ptr, ptr::null()) == 0 {
                    any_ok = true;
                }
            }
            if has_tx {
                if any_ok {
                    let _ = CGCompleteDisplayConfiguration(cfg, 1);
                } else {
                    let _ = CGCancelDisplayConfiguration(cfg);
                }
            }
            for (_, saved) in drained {
                CGDisplayModeRelease(saved.mode_ref as *const c_void);
            }
        }
    }

    pub fn init_process_dpi_awareness() {}
    pub fn sync_host_power_keepawake(_listening: bool, _active_controllers: usize) {}

    static MAC_SINGLE_INSTANCE_LOCK: std::sync::OnceLock<std::sync::Mutex<Option<std::fs::File>>> =
        std::sync::OnceLock::new();

    pub fn try_acquire_single_instance_or_signal_existing(
        data_dir: &std::path::Path,
        allow_multi: bool,
    ) -> bool {
        if allow_multi {
            return true;
        }
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;

        let _ = std::fs::create_dir_all(data_dir);
        let is_loginwindow = std::env::args().any(|a| a == "--loginwindow-agent");
        let is_autostart = std::env::args().any(|a| a == "--autostart");
        let lock_name = if is_loginwindow {
            "kuku-remote-loginwindow.lock"
        } else {
            "kuku-remote-instance.lock"
        };
        let lock_path = data_dir.join(lock_name);
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
        else {
            return true;
        };
        let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 };
        if !locked {
            if !is_autostart && !is_loginwindow {
                let _ = std::fs::write(data_dir.join("wake.signal"), b"wake");
            }
            return false;
        }
        let store = MAC_SINGLE_INSTANCE_LOCK.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut g) = store.lock() {
            *g = Some(file);
        }
        true
    }

    pub fn release_single_instance_mutex() {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_UN: i32 = 8;
        if let Some(store) = MAC_SINGLE_INSTANCE_LOCK.get()
            && let Ok(mut g) = store.lock()
                && let Some(file) = g.take() {
                    unsafe {
                        let _ = flock(file.as_raw_fd(), LOCK_UN);
                    }
                }
    }

    pub fn permission_status() -> DesktopPermissionStatus {
        DesktopPermissionStatus {
            supported: true,
            platform: "macos".into(),
            screen_capture_granted: unsafe { kuku_macos_preflight_screen_capture() != 0 },
            input_control_granted: unsafe { kuku_macos_is_accessibility_trusted() != 0 },
            is_elevated: true,
            firewall_ready: true,
        }
    }

    pub fn request_permission(kind: &str) -> bool {
        match kind {
            "screen" | "capture" => {
                if unsafe { kuku_macos_probe_screen_capture_live() != 0 } {
                    return true;
                }
                // Never call `tccutil reset` here: resetting TCC wipes existing user grants!
                let ok = unsafe { kuku_macos_request_screen_capture() != 0 };
                if !ok {
                    let _ = Command::new("open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
                        .spawn();
                }
                ok
            }
            "accessibility" | "input" => {
                if unsafe { kuku_macos_is_accessibility_trusted() != 0 } {
                    return true;
                }
                let ok = unsafe { kuku_macos_prompt_accessibility() != 0 };
                if !ok {
                    let _ = Command::new("open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                        .spawn();
                }
                ok
            }
            _ => false,
        }
    }

    pub fn ensure_capture_started(monitor: &DesktopMonitorInfo, fps: u32) -> bool {
        let desired_fps = fps.max(monitor.refresh_rate.clamp(30, 144)).clamp(30, 144);
        let rc = unsafe { kuku_macos_capture_start(monitor.native_id as u32, 1920, 1200, desired_fps) };
        rc == 0
    }

    pub fn stop_capture() {
        unsafe { kuku_macos_capture_stop() };
    }

    pub fn set_h264_mode(enabled: bool) {
        unsafe { kuku_macos_capture_set_h264_mode(i32::from(enabled)) };
    }

    pub fn set_hevc_mode(enabled: bool) {
        unsafe { kuku_macos_capture_set_hevc_mode(i32::from(enabled)) };
    }

    pub fn set_h264_bitrate(bitrate_bps: u32) {
        unsafe { kuku_macos_capture_set_h264_bitrate(bitrate_bps) };
    }

    pub fn set_max_height(max_h: u32) {
        unsafe { kuku_macos_capture_set_max_height(max_h) };
    }

    pub fn set_capture_fps(fps: u32) {
        unsafe { kuku_macos_capture_set_fps(fps) };
    }

    pub fn request_h264_keyframe() {
        unsafe { kuku_macos_capture_request_h264_keyframe() };
    }

    pub fn wake_capture(wake_fps: u32) {
        unsafe { kuku_macos_capture_wake(wake_fps) };
    }

    pub fn take_captured_video(after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
        let mut w = 0u32;
        let mut h = 0u32;
        let mut seq = 0u32;
        let mut is_key = 0u8;
        let mut is_hevc = 0u8;
        let mut ptr_out: *mut u8 = ptr::null_mut();
        let mut len_out: usize = 0;
        let ok = unsafe {
            kuku_macos_capture_take_video(
                after_seq,
                &mut w,
                &mut h,
                &mut seq,
                &mut is_key,
                &mut is_hevc,
                &mut ptr_out,
                &mut len_out,
            )
        };
        if ok != 1 || ptr_out.is_null() || len_out == 0 {
            return None;
        }
        let data = unsafe { std::slice::from_raw_parts(ptr_out, len_out).to_vec() };
        unsafe { kuku_macos_free_buffer(ptr_out) };
        Some((is_hevc != 0, w, h, seq, is_key != 0, data))
    }

    struct MacEncodedAudioState {
        last_raw_seq: u32,
        encoder: kuku_proto::ImaAdpcmStereoEncoder,
        ring: std::collections::VecDeque<(u32, std::sync::Arc<Vec<u8>>)>,
    }

    static MAC_AUDIO_STATE: std::sync::OnceLock<std::sync::Mutex<MacEncodedAudioState>> =
        std::sync::OnceLock::new();

    pub fn take_captured_audio(after_seq: u32) -> Option<(u32, std::sync::Arc<Vec<u8>>)> {
        let lock = MAC_AUDIO_STATE.get_or_init(|| {
            std::sync::Mutex::new(MacEncodedAudioState {
                last_raw_seq: 0,
                encoder: kuku_proto::ImaAdpcmStereoEncoder::new(24_000),
                ring: std::collections::VecDeque::with_capacity(32),
            })
        });
        let mut st = lock.lock().ok()?;
        let mut pcm = [0i16; 960];
        for _ in 0..8 {
            let mut raw_seq = 0u32;
            let ok = unsafe {
                kuku_macos_capture_take_audio_pcm24k(
                    st.last_raw_seq,
                    &mut raw_seq,
                    pcm.as_mut_ptr(),
                )
            };
            if ok != 1 || raw_seq == 0 {
                break;
            }
            st.last_raw_seq = raw_seq;
            if let Some(pkt) = st.encoder.encode_frame(&pcm) {
                let enc_seq = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                while st.ring.len() >= 28 {
                    st.ring.pop_front();
                }
                st.ring.push_back((enc_seq, std::sync::Arc::new(pkt)));
            }
        }
        if st.ring.is_empty() {
            return None;
        }
        if after_seq == 0 {
            return st.ring.back().cloned();
        }
        st.ring
            .iter()
            .find(|(s, _)| s.wrapping_sub(after_seq) < 0x8000_0000 && *s != after_seq)
            .cloned()
    }

    pub fn take_captured_h264(after_seq: u32) -> Option<(u32, u32, u32, bool, Vec<u8>)> {
        let mut w = 0u32;
        let mut h = 0u32;
        let mut seq = 0u32;
        let mut is_key = 0u8;
        let mut ptr_out: *mut u8 = ptr::null_mut();
        let mut len_out: usize = 0;
        let ok = unsafe {
            kuku_macos_capture_take_h264(
                after_seq,
                &mut w,
                &mut h,
                &mut seq,
                &mut is_key,
                &mut ptr_out,
                &mut len_out,
            )
        };
        if ok != 1 || ptr_out.is_null() || len_out == 0 {
            return None;
        }
        let data = unsafe { std::slice::from_raw_parts(ptr_out, len_out).to_vec() };
        unsafe { kuku_macos_free_buffer(ptr_out) };
        Some((w, h, seq, is_key != 0, data))
    }

    pub fn latest_capture_seq() -> u32 {
        unsafe { kuku_macos_capture_latest_seq() }
    }

    pub fn latest_h264_seq() -> u32 {
        unsafe { kuku_macos_capture_latest_h264_seq() }
    }

    pub fn take_captured_rgba(since_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
        let mut w = 0u32;
        let mut h = 0u32;
        let mut seq = 0u32;
        let mut ptr_out: *mut u8 = ptr::null_mut();
        let mut len_out: usize = 0;
        let ok = unsafe {
            kuku_macos_capture_take_rgba(
                since_seq,
                &mut w,
                &mut h,
                &mut seq,
                &mut ptr_out,
                &mut len_out,
            )
        };
        if ok != 1 || ptr_out.is_null() || len_out == 0 {
            return None;
        }
        let data = unsafe { std::slice::from_raw_parts(ptr_out, len_out).to_vec() };
        unsafe { kuku_macos_free_buffer(ptr_out) };
        Some((w, h, seq, data))
    }

    fn now_monotonic_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn post_mouse_event_ex(
        ev_type: u32,
        pt: CGPoint,
        button: u32,
        click_state: Option<i64>,
        rel_delta: Option<(i64, i64)>,
    ) {
        unsafe {
            let ev = CGEventCreateMouseEvent(ptr::null(), ev_type, pt, button);
            if !ev.is_null() {
                if let Some(cs) = click_state {
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_CLICK_STATE, cs);
                }
                if let Some((dx, dy)) = rel_delta {
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_X, dx);
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_Y, dy);
                }
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev.cast());
            }
        }
    }

    fn modifiers_to_cg_flags(modifiers: u8) -> u64 {
        let mut f = 0u64;
        if (modifiers & 0x01) != 0 {
            f |= K_CG_EVENT_FLAG_CONTROL;
        }
        if (modifiers & 0x02) != 0 {
            f |= K_CG_EVENT_FLAG_SHIFT;
        }
        if (modifiers & 0x04) != 0 {
            f |= K_CG_EVENT_FLAG_ALTERNATE;
        }
        if (modifiers & 0x08) != 0 {
            f |= K_CG_EVENT_FLAG_COMMAND;
        }
        f
    }

    pub fn dispatch_input(
        monitor: &DesktopMonitorInfo,
        state: &mut DesktopInputState,
        packet: &KrpInputPacket,
    ) -> Result<(), String> {
        match packet {
            KrpInputPacket::PointerMouse {
                relative,
                buttons,
                x_or_dx,
                y_or_dy,
            } => {
                let (gx, gy) = if *relative {
                    (
                        (state.last_abs_x + f64::from(*x_or_dx)).clamp(
                            monitor.origin_x as f64,
                            (monitor.origin_x as f64) + (monitor.width as f64),
                        ),
                        (state.last_abs_y + f64::from(*y_or_dy)).clamp(
                            monitor.origin_y as f64,
                            (monitor.origin_y as f64) + (monitor.height as f64),
                        ),
                    )
                } else {
                    map_pointer_to_monitor(monitor, *x_or_dx, *y_or_dy)
                };
                state.last_abs_x = gx;
                state.last_abs_y = gy;
                let pt = CGPoint { x: gx, y: gy };
                let prev = state.last_buttons;
                let cur = *buttons;
                let changed = prev ^ cur;

                let rel_delta = if *relative {
                    Some((i64::from(*x_or_dx), i64::from(*y_or_dy)))
                } else {
                    None
                };

                if (changed & 0x01) != 0 {
                    if (cur & 0x01) != 0 {
                        let now_ms = now_monotonic_ms();
                        let dist = (gx - state.last_left_down_x).hypot(gy - state.last_left_down_y);
                        if now_ms.saturating_sub(state.last_left_down_ms) <= 460 && dist <= 8.0 {
                            state.left_click_count = (state.left_click_count + 1).min(3);
                        } else {
                            state.left_click_count = 1;
                        }
                        state.last_left_down_ms = now_ms;
                        state.last_left_down_x = gx;
                        state.last_left_down_y = gy;
                        post_mouse_event_ex(
                            K_CG_EVENT_LEFT_MOUSE_DOWN,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                            Some(state.left_click_count),
                            rel_delta,
                        );
                    } else {
                        let cs = state.left_click_count.max(1);
                        post_mouse_event_ex(
                            K_CG_EVENT_LEFT_MOUSE_UP,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                            Some(cs),
                            rel_delta,
                        );
                    }
                }
                if (changed & 0x02) != 0 {
                    let ev = if (cur & 0x02) != 0 {
                        K_CG_EVENT_RIGHT_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_RIGHT_MOUSE_UP
                    };
                    post_mouse_event_ex(ev, pt, K_CG_MOUSE_BUTTON_RIGHT, Some(1), rel_delta);
                }
                if (changed & 0x04) != 0 {
                    let ev = if (cur & 0x04) != 0 {
                        K_CG_EVENT_OTHER_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_OTHER_MOUSE_UP
                    };
                    post_mouse_event_ex(ev, pt, K_CG_MOUSE_BUTTON_CENTER, Some(1), rel_delta);
                }
                if (changed & 0x08) != 0 {
                    let ev = if (cur & 0x08) != 0 {
                        K_CG_EVENT_OTHER_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_OTHER_MOUSE_UP
                    };
                    post_mouse_event_ex(ev, pt, K_CG_MOUSE_BUTTON_X1, Some(1), rel_delta);
                }
                if (changed & 0x10) != 0 {
                    let ev = if (cur & 0x10) != 0 {
                        K_CG_EVENT_OTHER_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_OTHER_MOUSE_UP
                    };
                    post_mouse_event_ex(ev, pt, K_CG_MOUSE_BUTTON_X2, Some(1), rel_delta);
                }
                if changed == 0 {
                    if (cur & 0x01) != 0 {
                        post_mouse_event_ex(
                            K_CG_EVENT_LEFT_MOUSE_DRAGGED,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                            Some(state.left_click_count.max(1)),
                            rel_delta,
                        );
                    } else if (cur & 0x02) != 0 {
                        post_mouse_event_ex(
                            K_CG_EVENT_RIGHT_MOUSE_DRAGGED,
                            pt,
                            K_CG_MOUSE_BUTTON_RIGHT,
                            None,
                            rel_delta,
                        );
                    } else if (cur & 0x04) != 0 {
                        post_mouse_event_ex(
                            K_CG_EVENT_OTHER_MOUSE_DRAGGED,
                            pt,
                            K_CG_MOUSE_BUTTON_CENTER,
                            None,
                            rel_delta,
                        );
                    } else {
                        post_mouse_event_ex(
                            K_CG_EVENT_MOUSE_MOVED,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                            None,
                            rel_delta,
                        );
                    }
                }
                state.last_buttons = cur;
            }
            KrpInputPacket::Multitouch { normalized, slots } => {
                // Mobile phone controlling a macOS desktop: map primary finger to Left Mouse.
                if let Some(slot) = slots.first() {
                    let (nx, ny) = if *normalized {
                        (slot.x as i32, slot.y as i32)
                    } else {
                        (
                            ((slot.x as u64 * 65_535) / u64::from(monitor.width.max(1))) as i32,
                            ((slot.y as u64 * 65_535) / u64::from(monitor.height.max(1))) as i32,
                        )
                    };
                    let buttons = if slot.tracking_id < 0 || slot.pressure == 0 {
                        0u8
                    } else {
                        0x01u8
                    };
                    let synthetic = KrpInputPacket::PointerMouse {
                        relative: false,
                        buttons,
                        x_or_dx: nx,
                        y_or_dy: ny,
                    };
                    return dispatch_input(monitor, state, &synthetic);
                }
            }
            KrpInputPacket::WheelScroll { line_units, dx, dy } => {
                let unit = if *line_units {
                    K_CG_SCROLL_UNIT_LINE
                } else {
                    K_CG_SCROLL_UNIT_PIXEL
                };
                let wy = dy.round().clamp(-1000.0, 1000.0) as i32;
                let wx = dx.round().clamp(-1000.0, 1000.0) as i32;
                unsafe {
                    let ev = CGEventCreateScrollWheelEvent2(ptr::null(), unit, 2, wy, wx, 0);
                    if !ev.is_null() {
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev.cast());
                    }
                }
            }
            KrpInputPacket::HidKey {
                usb_hid_usage,
                pressed,
                modifiers,
            } => {
                if let Some(kc) = hid_usage_to_macos_keycode(*usb_hid_usage) {
                    let flags = modifiers_to_cg_flags(*modifiers);
                    unsafe {
                        // kCGEventSourceStateHIDSystemState = 1 ensures clean delivery without inheriting
                        // stale host modifier state across AppKit, Electron, and terminal apps.
                        let src = CGEventSourceCreate(1);
                        let ev = CGEventCreateKeyboardEvent(src, kc, *pressed);
                        if !ev.is_null() {
                            CGEventSetFlags(ev, flags);
                            CGEventPost(K_CG_HID_EVENT_TAP, ev);
                            CFRelease(ev.cast());
                        }
                        if !src.is_null() {
                            CFRelease(src);
                        }
                    }
                }
            }
            KrpInputPacket::TextCommit(text) => {
                unsafe {
                    let src = CGEventSourceCreate(1);
                    let mut utf16_run: Vec<u16> = Vec::new();
                    let flush_run = |buf: &mut Vec<u16>| {
                        if buf.is_empty() {
                            return;
                        }
                        for chunk in buf.chunks(16) {
                            let down = CGEventCreateKeyboardEvent(src, 0, true);
                            if !down.is_null() {
                                CGEventSetFlags(down, 0);
                                CGEventKeyboardSetUnicodeString(down, chunk.len(), chunk.as_ptr());
                                CGEventPost(K_CG_HID_EVENT_TAP, down);
                                CFRelease(down.cast());
                            }
                            let up = CGEventCreateKeyboardEvent(src, 0, false);
                            if !up.is_null() {
                                CGEventSetFlags(up, 0);
                                CGEventKeyboardSetUnicodeString(up, chunk.len(), chunk.as_ptr());
                                CGEventPost(K_CG_HID_EVENT_TAP, up);
                                CFRelease(up.cast());
                            }
                        }
                        buf.clear();
                    };
                    let tap_key = |keycode: u16| {
                        let down = CGEventCreateKeyboardEvent(src, keycode, true);
                        if !down.is_null() {
                            CGEventSetFlags(down, 0);
                            CGEventPost(K_CG_HID_EVENT_TAP, down);
                            CFRelease(down.cast());
                        }
                        let up = CGEventCreateKeyboardEvent(src, keycode, false);
                        if !up.is_null() {
                            CGEventSetFlags(up, 0);
                            CGEventPost(K_CG_HID_EVENT_TAP, up);
                            CFRelease(up.cast());
                        }
                    };
                    let mut chars = text.chars().peekable();
                    while let Some(ch) = chars.next() {
                        match ch {
                            '\r' => {
                                if chars.peek() == Some(&'\n') {
                                    let _ = chars.next();
                                }
                                flush_run(&mut utf16_run);
                                tap_key(0x24); // Return
                            }
                            '\n' => {
                                flush_run(&mut utf16_run);
                                tap_key(0x24); // Return
                            }
                            '\t' => {
                                flush_run(&mut utf16_run);
                                tap_key(0x30); // Tab
                            }
                            '\x08' | '\x7f' => {
                                flush_run(&mut utf16_run);
                                tap_key(0x33); // Backspace
                            }
                            _ => {
                                let mut tmp = [0u16; 2];
                                utf16_run.extend_from_slice(ch.encode_utf16(&mut tmp));
                            }
                        }
                    }
                    flush_run(&mut utf16_run);
                    if !src.is_null() {
                        CFRelease(src);
                    }
                }
            }
            KrpInputPacket::NavAction(code) => match code {
                NavActionCode::LockScreen => {
                    let _ = Command::new("pmset").arg("displaysleepnow").spawn();
                }
                NavActionCode::WakeScreen => {
                    let _ = Command::new("caffeinate").args(["-u", "-t", "2"]).spawn();
                }
                NavActionCode::Back => {
                    // Escape key
                    let _ = dispatch_input(
                        monitor,
                        state,
                        &KrpInputPacket::HidKey {
                            usb_hid_usage: 0x29,
                            pressed: true,
                            modifiers: 0,
                        },
                    );
                    let _ = dispatch_input(
                        monitor,
                        state,
                        &KrpInputPacket::HidKey {
                            usb_hid_usage: 0x29,
                            pressed: false,
                            modifiers: 0,
                        },
                    );
                }
                _ => {}
            },
            KrpInputPacket::Gamepad { .. } => {}
        }
        Ok(())
    }

    pub fn get_clipboard() -> Result<String, String> {
        let out = Command::new("pbpaste")
            .output()
            .map_err(|e| format!("pbpaste failed: {e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn set_clipboard(text: &str) -> Result<(), String> {
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("pbcopy failed: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
        Ok(())
    }

    pub fn current_cursor_shape() -> CursorShapeSync {
        let raw = unsafe { kuku_macos_current_cursor_shape() };
        CursorShapeSync {
            shape: CursorShapeKind::from_u8(raw).unwrap_or(CursorShapeKind::Default),
            visible: raw != 12,
            hot_x: 0,
            hot_y: 0,
        }
    }

    fn tap_macos_combo(keycode: u16, flags: u64) {
        unsafe {
            let src = CGEventSourceCreate(1);
            let down = CGEventCreateKeyboardEvent(src, keycode, true);
            if !down.is_null() {
                CGEventSetFlags(down, flags);
                CGEventPost(K_CG_HID_EVENT_TAP, down);
                CFRelease(down.cast());
            }
            let up = CGEventCreateKeyboardEvent(src, keycode, false);
            if !up.is_null() {
                CGEventSetFlags(up, flags);
                CGEventPost(K_CG_HID_EVENT_TAP, up);
                CFRelease(up.cast());
            }
            if !src.is_null() {
                CFRelease(src);
            }
        }
    }

    pub fn send_key_combo(combo: &str) -> Result<String, String> {
        match combo.trim().to_ascii_lowercase().as_str() {
            "lock_screen" | "win_l" => {
                let _ = Command::new("pmset").arg("displaysleepnow").spawn();
                Ok("locked macOS display".into())
            }
            "wake_screen" => {
                let _ = Command::new("caffeinate").args(["-u", "-t", "2"]).spawn();
                Ok("woke macOS display".into())
            }
            "host_mute_on" => {
                let _ = Command::new("osascript")
                    .args(["-e", "set volume with output muted"])
                    .spawn();
                Ok("muted macOS host output".into())
            }
            "host_mute_off" => {
                let _ = Command::new("osascript")
                    .args(["-e", "set volume without output muted"])
                    .spawn();
                Ok("unmuted macOS host output".into())
            }
            "screenshot" => {
                tap_macos_combo(0x14, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_SHIFT); // Cmd+Shift+3
                Ok("captured macOS screenshot".into())
            }
            "alt_tab" | "cmd_tab" => {
                tap_macos_combo(0x30, K_CG_EVENT_FLAG_COMMAND); // Cmd+Tab
                Ok("sent Cmd+Tab".into())
            }
            "cmd_space" | "spotlight" => {
                tap_macos_combo(0x31, K_CG_EVENT_FLAG_COMMAND); // Cmd+Space
                Ok("sent Cmd+Space".into())
            }
            "mission_control" | "win_tab" => {
                unsafe {
                    let _ = kuku_macos_trigger_dock_action(1);
                }
                Ok("triggered macOS Mission Control".into())
            }
            "win_d" | "show_desktop" => {
                unsafe {
                    let _ = kuku_macos_trigger_dock_action(2);
                }
                Ok("triggered macOS Show Desktop".into())
            }
            "task_manager" | "ctrl_alt_del" | "force_quit" => {
                // Cmd+Option+Esc opens macOS Force Quit Applications window
                tap_macos_combo(0x35, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_ALTERNATE);
                Ok("sent Force Quit (Cmd+Option+Esc)".into())
            }
            "ctrl_c" | "cmd_c" | "copy" => {
                tap_macos_combo(0x08, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+C".into())
            }
            "ctrl_x" | "cmd_x" | "cut" => {
                tap_macos_combo(0x07, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+X".into())
            }
            "ctrl_v" | "cmd_v" | "paste" => {
                tap_macos_combo(0x09, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+V".into())
            }
            "ctrl_a" | "cmd_a" | "select_all" => {
                tap_macos_combo(0x00, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+A".into())
            }
            "ctrl_z" | "cmd_z" | "undo" => {
                tap_macos_combo(0x06, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+Z".into())
            }
            "ctrl_y" | "cmd_shift_z" | "redo" => {
                tap_macos_combo(0x06, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_SHIFT);
                Ok("sent Cmd+Shift+Z".into())
            }
            "ctrl_s" | "cmd_s" | "save" => {
                tap_macos_combo(0x01, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+S".into())
            }
            "ctrl_f" | "cmd_f" | "find" => {
                tap_macos_combo(0x03, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+F".into())
            }
            "close_window" | "cmd_w" | "alt_f4" => {
                tap_macos_combo(0x0D, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+W".into())
            }
            "minimize_window" | "cmd_m" => {
                tap_macos_combo(0x2E, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+M".into())
            }
            other => Err(format!("unsupported macOS key combo '{other}'")),
        }
    }

    pub fn set_privacy_blackout(enabled: bool) {
        if cfg!(test) {
            return;
        }
        unsafe {
            kuku_macos_set_privacy_blackout(if enabled { 1 } else { 0 });
        }
    }
}

// ============================================================================
// Windows Desktop Host Implementation (Native Win32 GDI + SendInput)
// ============================================================================
#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(clippy::upper_case_acronyms)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct MONITORINFOEXW {
        cb_size: u32,
        rc_monitor: RECT,
        rc_work: RECT,
        dw_flags: u32,
        sz_device: [u16; 32],
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct BITMAPINFOHEADER {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct BITMAPINFO {
        bmi_header: BITMAPINFOHEADER,
        bmi_colors: [u32; 1],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct MOUSEINPUT {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct KEYBDINPUT {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union INPUT_UNION {
        mi: MOUSEINPUT,
        ki: KEYBDINPUT,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct INPUT {
        r#type: u32,
        u: INPUT_UNION,
    }

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x01000;
    const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(clippy::upper_case_acronyms)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct CURSORINFO {
        cb_size: u32,
        flags: u32,
        h_cursor: *mut c_void,
        pt_screen_pos: POINT,
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct ICONINFO {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut c_void,
        hbm_color: *mut c_void,
    }

    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    type MonitorEnumProc =
        extern "system" fn(hmonitor: *mut c_void, hdc: *mut c_void, lprect: *mut RECT, lparam: isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(
            hdc: *mut c_void,
            lprc_clip: *const RECT,
            lpfn_enum: MonitorEnumProc,
            dw_data: isize,
        ) -> i32;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MONITORINFOEXW) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
        fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
        fn LockWorkStation() -> i32;
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
        fn CloseDesktop(h_desktop: *mut c_void) -> i32;
        fn SetProcessDPIAware() -> i32;
        fn GetCursorInfo(pci: *mut CURSORINFO) -> i32;
        fn LoadCursorW(h_instance: *mut c_void, lp_cursor_name: usize) -> *mut c_void;
        fn GetIconInfo(h_icon: *mut c_void, p_icon_info: *mut ICONINFO) -> i32;
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> *mut c_void;
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn ChangeDisplaySettingsExW(
            lpsz_device_name: *const u16,
            lp_dev_mode: *const windows::Win32::Graphics::Gdi::DEVMODEW,
            hwnd: *mut c_void,
            dwflags: u32,
            lparam: *mut c_void,
        ) -> i32;
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: *mut c_void,
            h_menu: *mut c_void,
            h_instance: *mut c_void,
            lp_param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(
            hwnd: *mut c_void,
            msg: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn SetLayeredWindowAttributes(
            hwnd: *mut c_void,
            cr_key: u32,
            b_alpha: u8,
            dw_flags: u32,
        ) -> i32;
        fn SetWindowDisplayAffinity(hwnd: *mut c_void, dw_affinity: u32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            hwnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn PeekMessageW(
            lp_msg: *mut WINMSG,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const WINMSG) -> i32;
        fn DispatchMessageW(lp_msg: *const WINMSG) -> isize;
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetFocus() -> *mut c_void;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsWindowEnabled(hwnd: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, lprect: *mut RECT) -> i32;
        fn GetWindowTextW(hwnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetClassNameW(hwnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowLongW(hwnd: *mut c_void, n_index: i32) -> i32;
        fn EnumChildWindows(
            hwnd_parent: *mut c_void,
            lp_enum_func: extern "system" fn(hwnd: *mut c_void, lparam: isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn EnumWindows(
            lp_enum_func: extern "system" fn(hwnd: *mut c_void, lparam: isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn SetThreadDesktop(h_desktop: *mut c_void) -> i32;
        fn GetThreadDesktop(dw_thread_id: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h_obj: *mut c_void,
            n_index: i32,
            pv_info: *mut c_void,
            n_length: u32,
            lpn_length_needed: *mut u32,
        ) -> i32;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(u_period: u32) -> u32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn CreateDIBSection(
            hdc: *mut c_void,
            pbmi: *const BITMAPINFO,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
        fn DeleteObject(ho: *mut c_void) -> i32;
        fn CreateSolidBrush(color: u32) -> *mut c_void;
        fn BitBlt(
            hdc: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: *mut c_void,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const std::ffi::c_char) -> *const c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThreadId() -> u32;
        fn SetPriorityClass(h_process: *mut c_void, dw_priority_class: u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn CreateMutexW(
            lp_mutex_attributes: *mut c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn GetLastError() -> u32;
        fn SetThreadExecutionState(es_flags: u32) -> u32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: *mut c_void,
            desired_access: u32,
            token_handle: *mut *mut c_void,
        ) -> i32;
        fn GetTokenInformation(
            token_handle: *mut c_void,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            hkey: *mut c_void,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut *mut c_void,
        ) -> i32;
        fn RegEnumValueW(
            hkey: *mut c_void,
            dw_index: u32,
            lp_value_name: *mut u16,
            lpcch_value_name: *mut u32,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: *mut c_void) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    static WIN_CAPTURE_SEQ: AtomicU32 = AtomicU32::new(0);

    struct WinGdiCaptureCache {
        mem_dc: *mut c_void,
        dib: *mut c_void,
        old_obj: *mut c_void,
        bits: *mut c_void,
        width: i32,
        height: i32,
        last_hash: u64,
        has_hash: bool,
    }

    // SAFETY: GDI capture cache is exclusively accessed behind a global `Mutex`.
    unsafe impl Send for WinGdiCaptureCache {}

    impl WinGdiCaptureCache {
        fn empty() -> Self {
            Self {
                mem_dc: ptr::null_mut(),
                dib: ptr::null_mut(),
                old_obj: ptr::null_mut(),
                bits: ptr::null_mut(),
                width: 0,
                height: 0,
                last_hash: 0,
                has_hash: false,
            }
        }

        fn release_resources(&mut self) {
            unsafe {
                if !self.mem_dc.is_null() && !self.old_obj.is_null() {
                    SelectObject(self.mem_dc, self.old_obj);
                    self.old_obj = ptr::null_mut();
                }
                if !self.dib.is_null() {
                    DeleteObject(self.dib);
                    self.dib = ptr::null_mut();
                }
                if !self.mem_dc.is_null() {
                    DeleteDC(self.mem_dc);
                    self.mem_dc = ptr::null_mut();
                }
            }
            self.bits = ptr::null_mut();
            self.width = 0;
            self.height = 0;
            self.has_hash = false;
        }

        fn ensure_surface(&mut self, screen_dc: *mut c_void, w: i32, h: i32) -> bool {
            if !self.mem_dc.is_null()
                && !self.dib.is_null()
                && !self.bits.is_null()
                && self.width == w
                && self.height == h
            {
                return true;
            }
            self.release_resources();
            unsafe {
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    return false;
                }
                let bmi = BITMAPINFO {
                    bmi_header: BITMAPINFOHEADER {
                        bi_size: size_of::<BITMAPINFOHEADER>() as u32,
                        bi_width: w,
                        bi_height: -h, // top-down DIB
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: 0,
                        bi_size_image: 0,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    },
                    bmi_colors: [0],
                };
                let mut bits: *mut c_void = ptr::null_mut();
                let dib = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, ptr::null_mut(), 0);
                if dib.is_null() || bits.is_null() {
                    DeleteDC(mem_dc);
                    return false;
                }
                let old_obj = SelectObject(mem_dc, dib);
                self.mem_dc = mem_dc;
                self.dib = dib;
                self.old_obj = old_obj;
                self.bits = bits;
                self.width = w;
                self.height = h;
                self.has_hash = false;
                true
            }
        }
    }

    impl Drop for WinGdiCaptureCache {
        fn drop(&mut self) {
            self.release_resources();
        }
    }

    static WIN_GDI_CACHE: std::sync::OnceLock<std::sync::Mutex<WinGdiCaptureCache>> =
        std::sync::OnceLock::new();

    static WIN_TARGET_MAX_HEIGHT: std::sync::atomic::AtomicU32 =
        std::sync::atomic::AtomicU32::new(1080);
    static WIN_RGBA_POOL: std::sync::OnceLock<std::sync::Mutex<Vec<Vec<u8>>>> =
        std::sync::OnceLock::new();
    static WIN_CAPTURE_TIER_LOGGED: std::sync::atomic::AtomicU8 =
        std::sync::atomic::AtomicU8::new(0); // 1=DXGI, 2=WGC, 3=GDI

    fn log_win_capture_tier_once(tier: u8, detail: &str) {
        if WIN_CAPTURE_TIER_LOGGED.swap(tier, Ordering::Relaxed) != tier {
            kuku_proto::record_diag(kuku_proto::DiagLevel::Info, "video.capture", detail);
        }
    }

    fn take_pooled_rgba_vec(len: usize) -> Vec<u8> {
        let pool = WIN_RGBA_POOL.get_or_init(|| std::sync::Mutex::new(Vec::with_capacity(4)));
        if let Ok(mut guard) = pool.lock() {
            if let Some(pos) = guard.iter().position(|v| v.capacity() >= len) {
                let mut buf = guard.swap_remove(pos);
                buf.resize(len, 255);
                return buf;
            }
            if let Some(mut buf) = guard.pop() {
                buf.resize(len, 255);
                return buf;
            }
        }
        vec![255u8; len]
    }

    pub fn recycle_rgba_arc(arc: std::sync::Arc<Vec<u8>>) {
        if let Ok(buf) = std::sync::Arc::try_unwrap(arc)
            && buf.capacity() >= 640 * 360 * 4
            && buf.capacity() <= 3840 * 2160 * 4
        {
            let pool = WIN_RGBA_POOL.get_or_init(|| std::sync::Mutex::new(Vec::with_capacity(4)));
            if let Ok(mut guard) = pool.lock()
                && guard.len() < 4
            {
                guard.push(buf);
            }
        }
    }

    fn f16_bits_to_f32(bits: u16) -> f32 {
        let sign = ((bits >> 15) & 1) as u32;
        let exp = ((bits >> 10) & 0x1f) as u32;
        let frac = (bits & 0x03ff) as u32;
        if exp == 0 {
            if frac == 0 {
                return f32::from_bits(sign << 31);
            }
            let val = (frac as f32) * (1.0 / 16_777_216.0);
            return if sign != 0 { -val } else { val };
        }
        if exp == 31 {
            return if sign != 0 { -65504.0 } else { 65504.0 };
        }
        let f_exp = exp + 112;
        let f_bits = (sign << 31) | (f_exp << 23) | (frac << 13);
        f32::from_bits(f_bits)
    }

    fn scrgb_f16_to_srgb_lut() -> &'static [u8; 65536] {
        static LUT: std::sync::OnceLock<Box<[u8; 65536]>> = std::sync::OnceLock::new();
        LUT.get_or_init(|| {
            let mut table = Box::new([0u8; 65536]);
            for i in 0..65536usize {
                let lin = f16_bits_to_f32(i as u16).clamp(0.0, 1.0);
                let srgb = if lin <= 0.003_130_8 {
                    lin * 12.92
                } else {
                    1.055 * lin.powf(1.0 / 2.4) - 0.055
                };
                table[i] = (srgb * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
            table
        })
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse4.1")]
    unsafe fn stream_copy_uswc_row_sse41(src: *const u8, dst: &mut [u8]) {
        use std::arch::x86_64::{_mm_storeu_si128, _mm_stream_load_si128, __m128i};
        let len = dst.len();
        let mut i = 0usize;
        let align_rem = (src as usize) & 15;
        if align_rem != 0 {
            let head = (16 - align_rem).min(len);
            unsafe {
                std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), head);
            }
            i = head;
        }
        while i + 16 <= len {
            let v = unsafe { _mm_stream_load_si128(src.add(i) as *const __m128i) };
            unsafe { _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, v) };
            i += 16;
        }
        if i < len {
            unsafe {
                std::ptr::copy_nonoverlapping(src.add(i), dst.as_mut_ptr().add(i), len - i);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse4.1")]
    unsafe fn stream_bgra_to_rgba_row_sse41(src: *const u8, dst: &mut [u8]) {
        use std::arch::x86_64::{
            _mm_or_si128, _mm_set1_epi32, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
            _mm_stream_load_si128, __m128i,
        };
        let len = dst.len();
        let mut i = 0usize;
        if ((src as usize) & 15) == 0 {
            let shuf = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
            let alpha = _mm_set1_epi32(0xFF00_0000u32 as i32);
            while i + 16 <= len {
                let v = unsafe { _mm_stream_load_si128(src.add(i) as *const __m128i) };
                let swizzled = _mm_or_si128(_mm_shuffle_epi8(v, shuf), alpha);
                unsafe { _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, swizzled) };
                i += 16;
            }
        }
        if i < len {
            let tail_src = unsafe { std::slice::from_raw_parts(src.add(i), len - i) };
            super::bgra_to_rgba_u32(tail_src, &mut dst[i..]);
        }
    }

    unsafe fn read_d3d11_mapped_to_rgba(
        base: *const u8,
        pitch: usize,
        src_w: u32,
        src_h: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
        max_h: u32,
    ) -> Option<(u32, u32, Vec<u8>)> {
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        };
        if base.is_null() || src_w < 16 || src_h < 16 {
            return None;
        }
        let bpp: usize = if format == DXGI_FORMAT_R16G16B16A16_FLOAT { 8 } else { 4 };
        let src_row_bytes = (src_w as usize).checked_mul(bpp)?;
        if pitch < src_row_bytes {
            return None;
        }
        let (dst_w, dst_h) = kuku_remote::h264_vt::compute_scaled_even_dims(src_w, src_h, max_h);
        let dst_row_bytes = (dst_w as usize).checked_mul(4)?;
        let total_bytes = dst_row_bytes.checked_mul(dst_h as usize)?;
        let mut rgba = take_pooled_rgba_vec(total_bytes);

        let is_bgra8 = format == DXGI_FORMAT_B8G8R8A8_UNORM || format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
        let is_rgba8 = format == DXGI_FORMAT_R8G8B8A8_UNORM || format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
        let is_rgb10 = format == DXGI_FORMAT_R10G10B10A2_UNORM;
        let is_fp16 = format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        if !is_bgra8 && !is_rgba8 && !is_rgb10 && !is_fp16 {
            return None;
        }

        #[cfg(target_arch = "x86_64")]
        let has_sse41 = std::arch::is_x86_feature_detected!("sse4.1");

        let unscaled = dst_w == src_w && dst_h == src_h;
        if unscaled && is_bgra8 {
            for y in 0..(dst_h as usize) {
                let row_ptr = unsafe { base.add(y * pitch) };
                let dst_row = &mut rgba[y * dst_row_bytes..(y + 1) * dst_row_bytes];
                #[cfg(target_arch = "x86_64")]
                if has_sse41 {
                    unsafe { stream_bgra_to_rgba_row_sse41(row_ptr, dst_row) };
                    continue;
                }
                let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                super::bgra_to_rgba_u32(src_row, dst_row);
            }
            return Some((dst_w, dst_h, rgba));
        }

        if unscaled && is_rgba8 {
            for y in 0..(dst_h as usize) {
                let row_ptr = unsafe { base.add(y * pitch) };
                let dst_row = &mut rgba[y * dst_row_bytes..(y + 1) * dst_row_bytes];
                #[cfg(target_arch = "x86_64")]
                if has_sse41 {
                    unsafe { stream_copy_uswc_row_sse41(row_ptr, dst_row) };
                    continue;
                }
                let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                dst_row.copy_from_slice(src_row);
            }
            return Some((dst_w, dst_h, rgba));
        }

        // Stream only the `dst_h` required source scanlines out of USWC memory into a cached L1
        // scratch row, then gather `dst_w` pixels into the pooled output buffer!
        let mut row_scratch = vec![0u8; src_row_bytes];
        let x_map: Vec<usize> = (0..(dst_w as usize))
            .map(|dx| (((dx as u64) * (src_w as u64)) / (dst_w as u64)).min((src_w - 1) as u64) as usize)
            .collect();
        let lut = if is_fp16 {
            Some(scrgb_f16_to_srgb_lut())
        } else {
            None
        };

        for dy in 0..(dst_h as usize) {
            let sy = (((dy as u64) * (src_h as u64)) / (dst_h as u64)).min((src_h - 1) as u64) as usize;
            let row_ptr = unsafe { base.add(sy * pitch) };
            #[cfg(target_arch = "x86_64")]
            if has_sse41 {
                unsafe { stream_copy_uswc_row_sse41(row_ptr, &mut row_scratch) };
            } else {
                let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                row_scratch.copy_from_slice(src_row);
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                row_scratch.copy_from_slice(src_row);
            }
            let dst_row = &mut rgba[dy * dst_row_bytes..(dy + 1) * dst_row_bytes];
            if is_bgra8 {
                for (dx, &sx) in x_map.iter().enumerate() {
                    let s = sx * 4;
                    let d = dx * 4;
                    dst_row[d] = row_scratch[s + 2];
                    dst_row[d + 1] = row_scratch[s + 1];
                    dst_row[d + 2] = row_scratch[s];
                    dst_row[d + 3] = 255;
                }
            } else if is_rgba8 {
                for (dx, &sx) in x_map.iter().enumerate() {
                    let s = sx * 4;
                    let d = dx * 4;
                    dst_row[d] = row_scratch[s];
                    dst_row[d + 1] = row_scratch[s + 1];
                    dst_row[d + 2] = row_scratch[s + 2];
                    dst_row[d + 3] = 255;
                }
            } else if is_rgb10 {
                for (dx, &sx) in x_map.iter().enumerate() {
                    let s = sx * 4;
                    let d = dx * 4;
                    let px = u32::from_le_bytes([
                        row_scratch[s],
                        row_scratch[s + 1],
                        row_scratch[s + 2],
                        row_scratch[s + 3],
                    ]);
                    dst_row[d] = ((px & 0x3ff) >> 2) as u8;
                    dst_row[d + 1] = (((px >> 10) & 0x3ff) >> 2) as u8;
                    dst_row[d + 2] = (((px >> 20) & 0x3ff) >> 2) as u8;
                    dst_row[d + 3] = 255;
                }
            } else if let Some(table) = lut {
                for (dx, &sx) in x_map.iter().enumerate() {
                    let s = sx * 8;
                    let d = dx * 4;
                    let r16 = u16::from_le_bytes([row_scratch[s], row_scratch[s + 1]]) as usize;
                    let g16 = u16::from_le_bytes([row_scratch[s + 2], row_scratch[s + 3]]) as usize;
                    let b16 = u16::from_le_bytes([row_scratch[s + 4], row_scratch[s + 5]]) as usize;
                    dst_row[d] = table[r16];
                    dst_row[d + 1] = table[g16];
                    dst_row[d + 2] = table[b16];
                    dst_row[d + 3] = 255;
                }
            }
        }
        Some((dst_w, dst_h, rgba))
    }

    // ========================================================================
    // Windows DXGI Desktop Duplication (60-120fps GPU capture, <1ms, zero-CPU
    // on static desktop via DXGI_ERROR_WAIT_TIMEOUT) with automatic GDI fallback
    // ========================================================================
    enum DxgiCaptureOutcome {
        Frame(u32, u32, Vec<u8>),
        Unchanged,
        FallbackGdi,
    }

    struct WinDxgiDuplicator {
        monitor_id: String,
        native_id: u64,
        origin_x: i32,
        origin_y: i32,
        device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        duplication: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
        staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
        staging_w: u32,
        staging_h: u32,
        emitted_initial: bool,
    }

    // SAFETY: Accessed exclusively behind `WIN_DXGI_CACHE` global mutex.
    unsafe impl Send for WinDxgiDuplicator {}

    impl WinDxgiDuplicator {
        fn try_create(monitor: &DesktopMonitorInfo, allow_cross_adapter_idd: bool) -> Option<Self> {
            use windows::core::Interface;
            use windows::Win32::Foundation::HMODULE;
            use windows::Win32::Graphics::Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN,
            };
            use windows::Win32::Graphics::Direct3D11::{
                D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
                ID3D11Device, ID3D11DeviceContext,
            };
            use windows::Win32::Graphics::Dxgi::{
                CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1,
                IDXGIOutputDuplication,
            };

            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
                let mut fallback_match: Option<(
                    windows::Win32::Graphics::Dxgi::IDXGIAdapter1,
                    windows::Win32::Graphics::Dxgi::IDXGIOutput,
                )> = None;
                let mut adapter_idx = 0u32;
                while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                    adapter_idx += 1;
                    let mut out_idx = 0u32;
                    while let Ok(output) = adapter.EnumOutputs(out_idx) {
                        out_idx += 1;
                        let Ok(desc) = output.GetDesc() else {
                            continue;
                        };
                        if !desc.AttachedToDesktop.as_bool() {
                            continue;
                        }
                        let mon_handle = desc.Monitor.0 as usize as u64;
                        let exact_match = (monitor.native_id != 0 && mon_handle == monitor.native_id)
                            || (desc.DesktopCoordinates.left == monitor.origin_x
                                && desc.DesktopCoordinates.top == monitor.origin_y);
                        if exact_match {
                            fallback_match = Some((adapter.clone(), output));
                            break;
                        }
                        if fallback_match.is_none() {
                            fallback_match = Some((adapter.clone(), output));
                        }
                    }
                    if fallback_match.is_some()
                        && monitor.native_id != 0
                        && fallback_match
                            .as_ref()
                            .and_then(|(_, o)| o.GetDesc().ok())
                            .is_some_and(|d| {
                                (d.Monitor.0 as usize as u64) == monitor.native_id
                                    || (d.DesktopCoordinates.left == monitor.origin_x
                                        && d.DesktopCoordinates.top == monitor.origin_y)
                            })
                    {
                        break;
                    }
                }
                let (adapter, output) = fallback_match?;
                // Software / render-less DXGI adapters (`DXGI_ADAPTER_FLAG_SOFTWARE = 2` or zero
                // dedicated VRAM indirect displays like GameViewer / USBMMIDD / Parsec VDD) lack a
                // hardware cursor plane: cross-adapter `DuplicateOutput1` composites the Windows
                // cursor into the frame (`双鼠标`) and periodically drops with `DXGI_ERROR_ACCESS_LOST`.
                // Prefer WinRT `WGC` (`SetIsCursorCaptureEnabled(false)`) unless caller explicitly
                // requests cross-adapter fallback (e.g. Winlogon UAC helper or pre-1903 OS).
                if !allow_cross_adapter_idd
                    && let Ok(ad_desc) = adapter.GetDesc1()
                {
                    let is_software_flag = (ad_desc.Flags & 2) != 0;
                    let desc_end = ad_desc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(ad_desc.Description.len());
                    let ad_name = String::from_utf16_lossy(&ad_desc.Description[..desc_end])
                        .to_ascii_lowercase();
                    if is_software_flag
                        || ad_name.contains("virtual")
                        || ad_name.contains("gameviewer")
                        || ad_name.contains("indirect")
                        || ad_name.contains("usb mobile")
                        || ad_name.contains("idd")
                    {
                        return None;
                    }
                }
                let adapter_base: IDXGIAdapter = adapter.cast().ok()?;
                let output1: IDXGIOutput1 = output.cast().ok()?;

                let try_dup_with = |opt_adapter: Option<&IDXGIAdapter>,
                                    driver_type: D3D_DRIVER_TYPE|
                 -> Option<(ID3D11Device, ID3D11DeviceContext, IDXGIOutputDuplication)> {
                    let mut device_opt: Option<ID3D11Device> = None;
                    let mut context_opt: Option<ID3D11DeviceContext> = None;
                    D3D11CreateDevice(
                        opt_adapter,
                        driver_type,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device_opt),
                        None,
                        Some(&mut context_opt),
                    )
                    .ok()?;
                    let device = device_opt?;
                    let context = context_opt?;
                    let dup_formats = [
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM,
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT,
                    ];
                    let duplication = output
                        .cast::<windows::Win32::Graphics::Dxgi::IDXGIOutput5>()
                        .ok()
                        .and_then(|out5| out5.DuplicateOutput1(&device, 0, &dup_formats).ok())
                        .or_else(|| output1.DuplicateOutput(&device).ok())?;
                    Some((device, context, duplication))
                };

                // 1. Standard physical GPU output (`adapter_base`).
                // 2. Cross-adapter hardware GPU fallback ONLY when `allow_cross_adapter_idd` is enabled
                //    (on interactive user desktops, `WinWgcCapturer` handles IddCx displays cleanly
                //    without cursor-in-frame or 2-second `DXGI_ERROR_ACCESS_LOST` resets).
                let mut dup_triple = try_dup_with(Some(&adapter_base), D3D_DRIVER_TYPE_UNKNOWN);
                if dup_triple.is_none() && allow_cross_adapter_idd {
                    dup_triple = try_dup_with(None, D3D_DRIVER_TYPE_HARDWARE);
                    if dup_triple.is_none() {
                        for cand_idx in 0..8u32 {
                            let Ok(cand) = factory.EnumAdapters1(cand_idx) else {
                                break;
                            };
                            if cand
                                .GetDesc1()
                                .is_ok_and(|d| d.VendorId == 0x1414 && d.DeviceId == 0x008c)
                            {
                                continue;
                            }
                            if let Ok(cand_base) = cand.cast::<IDXGIAdapter>()
                                && let Some(triple) =
                                    try_dup_with(Some(&cand_base), D3D_DRIVER_TYPE_UNKNOWN)
                            {
                                dup_triple = Some(triple);
                                break;
                            }
                        }
                    }
                }
                let (device, context, duplication) = dup_triple?;
                Some(Self {
                    monitor_id: monitor.id.clone(),
                    native_id: monitor.native_id,
                    origin_x: monitor.origin_x,
                    origin_y: monitor.origin_y,
                    device,
                    context,
                    duplication,
                    staging: None,
                    staging_w: 0,
                    staging_h: 0,
                    emitted_initial: false,
                })
            }
        }

        fn matches_monitor(&self, monitor: &DesktopMonitorInfo) -> bool {
            self.monitor_id == monitor.id
                && self.native_id == monitor.native_id
                && self.origin_x == monitor.origin_x
                && self.origin_y == monitor.origin_y
        }

        fn capture_rgba(&mut self) -> (DxgiCaptureOutcome, bool) {
            use windows::core::Interface;
            use windows::Win32::Graphics::Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
            };
            use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
            use windows::Win32::Graphics::Dxgi::{
                DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
                IDXGIResource,
            };

            unsafe {
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut res_opt: Option<IDXGIResource> = None;
                match self
                    .duplication
                    .AcquireNextFrame(0, &mut frame_info, &mut res_opt)
                {
                    Ok(()) => {}
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                        if !self.emitted_initial {
                            self.emitted_initial = true;
                            return (DxgiCaptureOutcome::FallbackGdi, false);
                        }
                        return (DxgiCaptureOutcome::Unchanged, false);
                    }
                    Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                        return (DxgiCaptureOutcome::FallbackGdi, true);
                    }
                    Err(_) => {
                        return (DxgiCaptureOutcome::FallbackGdi, true);
                    }
                }

                // Hardware cursor-only DXGI notification (`AccumulatedFrames == 0`): desktop
                // pixels are unchanged and host cursor is intentionally excluded (`showsCursor=NO`)
                // so the controller displays a single zero-latency cursor without double-cursor lag.
                if frame_info.AccumulatedFrames == 0 {
                    let _ = self.duplication.ReleaseFrame();
                    if !self.emitted_initial {
                        self.emitted_initial = true;
                        return (DxgiCaptureOutcome::FallbackGdi, false);
                    }
                    return (DxgiCaptureOutcome::Unchanged, false);
                }

                let outcome = (|| -> Option<(u32, u32, Vec<u8>)> {
                    let res = res_opt?;
                    let src_tex: ID3D11Texture2D = res.cast().ok()?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    src_tex.GetDesc(&mut desc);
                    let w = desc.Width;
                    let h = desc.Height;
                    if w == 0 || h == 0 {
                        return None;
                    }
                    if self.staging.is_none() || self.staging_w != w || self.staging_h != h {
                        let staging_desc = D3D11_TEXTURE2D_DESC {
                            Width: w,
                            Height: h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: desc.Format,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut st_opt: Option<ID3D11Texture2D> = None;
                        self.device
                            .CreateTexture2D(&staging_desc, None, Some(&mut st_opt))
                            .ok()?;
                        self.staging = st_opt;
                        self.staging_w = w;
                        self.staging_h = h;
                    }
                    let staging = self.staging.as_ref()?;
                    self.context.CopyResource(staging, &src_tex);

                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    self.context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .ok()?;
                    let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
                    // Keep <= 1600p displays (1080p, 2772x1280, 1440p) unscaled during GPU readback
                    // so `read_d3d11_mapped_to_rgba` takes the SSE4.1 SIMD path and `Nv12WorkerPool`
                    // performs single-pass 4-thread bilinear scaling directly into NV12.
                    let max_h = if h > 1600 { raw_max_h } else { 0 };
                    let res_frame = read_d3d11_mapped_to_rgba(
                        mapped.pData as *const u8,
                        mapped.RowPitch as usize,
                        w,
                        h,
                        desc.Format,
                        max_h,
                    );
                    self.context.Unmap(staging, 0);
                    if let Some((out_w, out_h, rgba)) = res_frame {
                        self.emitted_initial = true;
                        log_win_capture_tier_once(
                            1,
                            &format!(
                                "windows capture active tier=DXGI src={w}x{h} out={out_w}x{out_h} fmt={}",
                                desc.Format.0
                            ),
                        );
                        Some((out_w, out_h, rgba))
                    } else {
                        None
                    }
                })();

                let _ = self.duplication.ReleaseFrame();
                match outcome {
                    Some((w, h, rgba)) => (DxgiCaptureOutcome::Frame(w, h, rgba), false),
                    None => (DxgiCaptureOutcome::FallbackGdi, false),
                }
            }
        }
    }

    struct WinDxgiState {
        duplicator: Option<WinDxgiDuplicator>,
        last_init_fail: Option<std::time::Instant>,
        loss_streak: u8,
        loss_monitor_id: String,
        prefer_wgc_monitor_id: Option<String>,
    }

    static WIN_DXGI_CACHE: std::sync::OnceLock<std::sync::Mutex<WinDxgiState>> =
        std::sync::OnceLock::new();

    // ========================================================================
    // Tier-2 Windows Graphics Capture (WGC, Win10 1903+ / Win11):
    // Hardware DWM GPU capture fallback whenever DXGI Desktop Duplication is
    // unavailable (4-instance OS cap, hybrid Optimus GPU, or indirect display).
    // ========================================================================
    struct WinWgcCapturer {
        monitor_id: String,
        native_id: u64,
        origin_x: i32,
        origin_y: i32,
        device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        d3d_winrt_dev: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
        frame_pool: windows::Graphics::Capture::Direct3D11CaptureFramePool,
        session: windows::Graphics::Capture::GraphicsCaptureSession,
        pool_w: i32,
        pool_h: i32,
        staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
        staging_w: u32,
        staging_h: u32,
        last_hash: u64,
        has_hash: bool,
    }

    // SAFETY: Exclusively accessed behind `WIN_WGC_CACHE` global mutex.
    unsafe impl Send for WinWgcCapturer {}

    impl Drop for WinWgcCapturer {
        fn drop(&mut self) {
            let _ = self.session.Close();
            let _ = self.frame_pool.Close();
        }
    }

    impl WinWgcCapturer {
        fn try_create(monitor: &DesktopMonitorInfo) -> Option<Self> {
            use windows::core::Interface;
            use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
            use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
            use windows::Graphics::DirectX::DirectXPixelFormat;
            use windows::Win32::Foundation::HMODULE;
            use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
            use windows::Win32::Graphics::Direct3D11::{
                D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
                ID3D11Device, ID3D11DeviceContext,
            };
            use windows::Win32::Graphics::Dxgi::IDXGIDevice;
            use windows::Win32::Graphics::Gdi::HMONITOR;
            use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
            use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
            use windows::Win32::System::WinRT::{
                RO_INIT_MULTITHREADED, RoGetActivationFactory, RoInitialize,
            };

            if monitor.native_id == 0 {
                return None;
            }
            unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
                let mut device_opt: Option<ID3D11Device> = None;
                let mut context_opt: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device_opt),
                    None,
                    Some(&mut context_opt),
                )
                .ok()?;
                let device = device_opt?;
                let context = context_opt?;
                let dxgi_dev: IDXGIDevice = device.cast().ok()?;
                let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev).ok()?;
                let d3d_winrt_dev: IDirect3DDevice = inspectable.cast().ok()?;

                let interop: IGraphicsCaptureItemInterop = RoGetActivationFactory(
                    windows::core::h!("Windows.Graphics.Capture.GraphicsCaptureItem"),
                )
                .ok()?;
                let hmon = HMONITOR(monitor.native_id as usize as *mut c_void);
                let item: GraphicsCaptureItem = interop.CreateForMonitor(hmon).ok()?;
                let size = item.Size().ok()?;
                if size.Width <= 0 || size.Height <= 0 {
                    return None;
                }
                let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                    &d3d_winrt_dev,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    3,
                    size,
                )
                .ok()?;
                let session = frame_pool.CreateCaptureSession(&item).ok()?;
                let _ = session.SetIsCursorCaptureEnabled(false);
                let _ = session.SetIsBorderRequired(false);
                session.StartCapture().ok()?;

                Some(Self {
                    monitor_id: monitor.id.clone(),
                    native_id: monitor.native_id,
                    origin_x: monitor.origin_x,
                    origin_y: monitor.origin_y,
                    device,
                    context,
                    d3d_winrt_dev,
                    frame_pool,
                    session,
                    pool_w: size.Width,
                    pool_h: size.Height,
                    staging: None,
                    staging_w: 0,
                    staging_h: 0,
                    last_hash: 0,
                    has_hash: false,
                })
            }
        }

        fn matches_monitor(&self, monitor: &DesktopMonitorInfo) -> bool {
            self.monitor_id == monitor.id
                && self.native_id == monitor.native_id
                && self.origin_x == monitor.origin_x
                && self.origin_y == monitor.origin_y
        }

        fn capture_rgba(&mut self) -> DxgiCaptureOutcome {
            use windows::core::Interface;
            use windows::Graphics::DirectX::DirectXPixelFormat;
            use windows::Win32::Graphics::Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
            };
            use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
            use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

            let mut latest = self.frame_pool.TryGetNextFrame().ok();
            while let Ok(newer) = self.frame_pool.TryGetNextFrame() {
                if let Some(old) = latest.replace(newer) {
                    let _ = old.Close();
                }
            }
            let Some(frame) = latest else {
                if self.has_hash {
                    return DxgiCaptureOutcome::Unchanged;
                }
                return DxgiCaptureOutcome::FallbackGdi;
            };
            if let Ok(csz) = frame.ContentSize()
                && csz.Width > 16
                && csz.Height > 16
                && (csz.Width != self.pool_w || csz.Height != self.pool_h)
            {
                let _ = self.frame_pool.Recreate(
                    &self.d3d_winrt_dev,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    3,
                    csz,
                );
                self.pool_w = csz.Width;
                self.pool_h = csz.Height;
            }
            let outcome = unsafe {
                (|| -> Option<(u32, u32, Vec<u8>)> {
                    let surface = frame.Surface().ok()?;
                    let access: IDirect3DDxgiInterfaceAccess = surface.cast().ok()?;
                    let src_tex: ID3D11Texture2D = access.GetInterface().ok()?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    src_tex.GetDesc(&mut desc);
                    let w = desc.Width;
                    let h = desc.Height;
                    if w < 16 || h < 16 {
                        return None;
                    }
                    if self.staging.is_none() || self.staging_w != w || self.staging_h != h {
                        let staging_desc = D3D11_TEXTURE2D_DESC {
                            Width: w,
                            Height: h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: desc.Format,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut st_opt: Option<ID3D11Texture2D> = None;
                        self.device
                            .CreateTexture2D(&staging_desc, None, Some(&mut st_opt))
                            .ok()?;
                        self.staging = st_opt;
                        self.staging_w = w;
                        self.staging_h = h;
                    }
                    let staging = self.staging.as_ref()?;
                    self.context.CopyResource(staging, &src_tex);
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    self.context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .ok()?;
                    let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
                    let max_h = if h > 1600 { raw_max_h } else { 0 };
                    let res = read_d3d11_mapped_to_rgba(
                        mapped.pData as *const u8,
                        mapped.RowPitch as usize,
                        w,
                        h,
                        desc.Format,
                        max_h,
                    );
                    self.context.Unmap(staging, 0);
                    res
                })()
            };
            let _ = frame.Close();
            match outcome {
                Some((out_w, out_h, rgba)) => {
                    let hash = super::fast_hash_frame_u64(&rgba);
                    if self.has_hash && self.last_hash == hash {
                        return DxgiCaptureOutcome::Unchanged;
                    }
                    self.last_hash = hash;
                    self.has_hash = true;
                    log_win_capture_tier_once(
                        2,
                        &format!("windows capture active tier=WGC src_pool={}x{} out={out_w}x{out_h}", self.pool_w, self.pool_h),
                    );
                    DxgiCaptureOutcome::Frame(out_w, out_h, rgba)
                }
                None => DxgiCaptureOutcome::FallbackGdi,
            }
        }
    }

    struct WinWgcState {
        capturer: Option<WinWgcCapturer>,
        last_init_fail: Option<std::time::Instant>,
    }

    static WIN_WGC_CACHE: std::sync::OnceLock<std::sync::Mutex<WinWgcState>> =
        std::sync::OnceLock::new();

    fn try_capture_monitor_wgc(monitor: &DesktopMonitorInfo) -> DxgiCaptureOutcome {
        let lock = WIN_WGC_CACHE.get_or_init(|| {
            std::sync::Mutex::new(WinWgcState {
                capturer: None,
                last_init_fail: None,
            })
        });
        let Ok(mut state) = lock.lock() else {
            return DxgiCaptureOutcome::FallbackGdi;
        };
        let needs_init = match state.capturer.as_ref() {
            Some(c) => !c.matches_monitor(monitor),
            None => true,
        };
        if needs_init {
            if state
                .last_init_fail
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5))
            {
                return DxgiCaptureOutcome::FallbackGdi;
            }
            state.capturer = WinWgcCapturer::try_create(monitor);
            if state.capturer.is_none() {
                state.last_init_fail = Some(std::time::Instant::now());
                return DxgiCaptureOutcome::FallbackGdi;
            }
            state.last_init_fail = None;
        }
        let Some(ref mut cap) = state.capturer else {
            return DxgiCaptureOutcome::FallbackGdi;
        };
        cap.capture_rgba()
    }

    extern "system" fn monitor_enum_cb(
        hmonitor: *mut c_void,
        _hdc: *mut c_void,
        _lprect: *mut RECT,
        lparam: isize,
    ) -> i32 {
        let list = unsafe { &mut *(lparam as *mut Vec<DesktopMonitorInfo>) };
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.cb_size = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmonitor, &mut info) } != 0 {
            let mut w = (info.rc_monitor.right - info.rc_monitor.left).max(320) as u32;
            let mut h = (info.rc_monitor.bottom - info.rc_monitor.top).max(240) as u32;
            let mut ox = info.rc_monitor.left;
            let mut oy = info.rc_monitor.top;
            let mut hz = 60u32;
            unsafe {
                let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    ..Default::default()
                };
                if windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                    windows::core::PCWSTR(info.sz_device.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
                    &mut dm,
                )
                .as_bool()
                {
                    if (24..=500).contains(&dm.dmDisplayFrequency) {
                        hz = dm.dmDisplayFrequency;
                    }
                    if dm.dmPelsWidth >= 320 && dm.dmPelsHeight >= 240 {
                        w = dm.dmPelsWidth;
                        h = dm.dmPelsHeight;
                        ox = dm.Anonymous1.Anonymous2.dmPosition.x;
                        oy = dm.Anonymous1.Anonymous2.dmPosition.y;
                    }
                }
            }
            let idx = list.len();
            let is_primary = (info.dw_flags & 1) != 0;
            let end_dev = info
                .sz_device
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.sz_device.len());
            let dev_str = String::from_utf16_lossy(&info.sz_device[..end_dev]);
            let is_virtual = WIN_ATTACHED_VIRTUAL_OUTPUTS
                .get()
                .and_then(|lk| lk.lock().ok())
                .is_some_and(|set| set.contains(&dev_str));
            list.push(DesktopMonitorInfo {
                id: format!("display-{idx}"),
                name: if is_virtual {
                    format!("Display {} (Virtual)", idx + 1)
                } else if is_primary {
                    format!("Display {} (Primary)", idx + 1)
                } else {
                    format!("Display {}", idx + 1)
                },
                width: w,
                height: h,
                origin_x: ox,
                origin_y: oy,
                refresh_rate: hz,
                is_primary,
                is_virtual,
                native_id: hmonitor as usize as u64,
            });
        }
        1
    }

    type WinMonitorCacheEntry = Option<(std::time::Instant, Vec<DesktopMonitorInfo>)>;
    static WIN_MONITOR_CACHE: std::sync::OnceLock<std::sync::Mutex<WinMonitorCacheEntry>> =
        std::sync::OnceLock::new();

    pub fn list_monitors() -> Vec<DesktopMonitorInfo> {
        enter_per_monitor_dpi_v2_thread();
        let cache = WIN_MONITOR_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        let mut prev_real: Option<Vec<DesktopMonitorInfo>> = None;
        if let Ok(guard) = cache.lock()
            && let Some((ref ts, ref cached)) = *guard
            && !cached.is_empty()
        {
            if ts.elapsed() < std::time::Duration::from_millis(5000) {
                return cached.clone();
            }
            if cached.iter().any(|m| m.native_id != 0) {
                prev_real = Some(cached.clone());
            }
        }
        let mut list: Vec<DesktopMonitorInfo> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                monitor_enum_cb,
                (&mut list as *mut Vec<DesktopMonitorInfo>) as isize,
            );
        }
        if list.is_empty() {
            if let Some(real_mons) = prev_real {
                return real_mons;
            }
            list.push(DesktopMonitorInfo {
                id: "display-0".into(),
                name: "Display 1 (Primary)".into(),
                width: 1920,
                height: 1080,
                origin_x: 0,
                origin_y: 0,
                refresh_rate: 60,
                is_primary: true,
                is_virtual: false,
                native_id: 0,
            });
        }
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((std::time::Instant::now(), list.clone()));
        }
        list
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[derive(Clone)]
    struct WinSavedDisplayMode {
        device_w: [u16; 32],
        width: u32,
        height: u32,
        frequency: u32,
    }

    static WIN_SAVED_MODES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, WinSavedDisplayMode>>,
    > = std::sync::OnceLock::new();
    static WIN_ATTACHED_VIRTUAL_OUTPUTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<String>>,
    > = std::sync::OnceLock::new();

    pub fn create_virtual_display(
        width: u32,
        height: u32,
        refresh_rate: u32,
        _hi_dpi: bool,
        _name: Option<&str>,
    ) -> Result<String, String> {
        use windows::Win32::Graphics::Gdi::{
            DEVMODEW, DEVMODE_FIELD_FLAGS, DISPLAY_DEVICEW, EnumDisplayDevicesW,
        };
        const DISPLAY_DEVICE_ATTACHED_TO_DESKTOP: u32 = 0x0000_0001;
        const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;
        const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
        const CDS_NORESET: u32 = 0x1000_0000;
        const DM_POSITION: u32 = 0x0000_0020;
        const DM_PELSWIDTH: u32 = 0x0008_0000;
        const DM_PELSHEIGHT: u32 = 0x0010_0000;
        const DM_BITSPERPEL: u32 = 0x0004_0000;
        const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

        // If USBMMIDD / VirtualDisplayDriver CLI is installed, request 1 extra IDD head first
        for helper in [
            r"C:\usbmmidd_v2\deviceinstaller64.exe",
            r"C:\Program Files\VirtualDisplayDriver\deviceinstaller64.exe",
        ] {
            if std::path::Path::new(helper).is_file() {
                let _ = std::process::Command::new(helper)
                    .args(["enableidd", "1"])
                    .output();
                break;
            }
        }

        let target_w = width.clamp(800, 3840);
        let target_h = height.clamp(600, 2160);
        let target_hz = refresh_rate.clamp(30, 144);
        let right_edge = unsafe {
            (GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN)).max(1920)
        };

        unsafe {
            for dev_idx in 0..32u32 {
                let mut dd = DISPLAY_DEVICEW {
                    cb: size_of::<DISPLAY_DEVICEW>() as u32,
                    ..Default::default()
                };
                if !EnumDisplayDevicesW(windows::core::PCWSTR::null(), dev_idx, &mut dd, 0).as_bool() {
                    break;
                }
                if (dd.StateFlags.0 & DISPLAY_DEVICE_MIRRORING_DRIVER) != 0
                    || (dd.StateFlags.0 & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0
                {
                    continue;
                }
                let end = dd
                    .DeviceName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(dd.DeviceName.len());
                let dev_name = String::from_utf16_lossy(&dd.DeviceName[..end]);
                if dev_name.is_empty() {
                    continue;
                }

                let mut dm = DEVMODEW {
                    dmSize: size_of::<DEVMODEW>() as u16,
                    dmBitsPerPel: 32,
                    dmPelsWidth: target_w,
                    dmPelsHeight: target_h,
                    dmDisplayFrequency: target_hz,
                    dmFields: DEVMODE_FIELD_FLAGS(
                        DM_POSITION
                            | DM_PELSWIDTH
                            | DM_PELSHEIGHT
                            | DM_BITSPERPEL
                            | DM_DISPLAYFREQUENCY,
                    ),
                    ..Default::default()
                };
                dm.Anonymous1.Anonymous2.dmPosition.x = right_edge;
                dm.Anonymous1.Anonymous2.dmPosition.y = 0;

                let staged = ChangeDisplaySettingsExW(
                    dd.DeviceName.as_ptr(),
                    &dm,
                    ptr::null_mut(),
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    ptr::null_mut(),
                );
                if staged == 0 {
                    let applied = ChangeDisplaySettingsExW(
                        ptr::null(),
                        ptr::null(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                    );
                    if applied == 0 {
                        let set = WIN_ATTACHED_VIRTUAL_OUTPUTS
                            .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
                        if let Ok(mut g) = set.lock() {
                            g.insert(dev_name);
                        }
                        reset_win_capture_caches();
                        let mons = list_monitors();
                        let new_id = mons
                            .iter()
                            .rev()
                            .find(|m| m.is_virtual)
                            .or_else(|| mons.last())
                            .map(|m| m.id.clone())
                            .unwrap_or_else(|| "display-1".into());
                        return Ok(new_id);
                    }
                }
            }
        }
        Err("VIRTUAL_DISPLAY_IDD_MISSING: no idle Windows virtual display output found (install Virtual-Display-Driver / IDD on the host)".into())
    }

    pub fn remove_virtual_display(target_id: &str) -> Result<(), String> {
        const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
        const CDS_NORESET: u32 = 0x1000_0000;
        const DM_POSITION: u32 = 0x0000_0020;
        const DM_PELSWIDTH: u32 = 0x0008_0000;
        const DM_PELSHEIGHT: u32 = 0x0010_0000;

        let to_detach: Vec<String> = if target_id.trim().eq_ignore_ascii_case("all")
            || target_id.trim().is_empty()
        {
            WIN_ATTACHED_VIRTUAL_OUTPUTS
                .get()
                .and_then(|lk| lk.lock().ok())
                .map(|mut g| g.drain().collect())
                .unwrap_or_default()
        } else {
            let mons = list_monitors();
            let mon = mons
                .iter()
                .find(|m| m.id == target_id && m.is_virtual)
                .or_else(|| mons.iter().rev().find(|m| m.is_virtual))
                .ok_or_else(|| "VIRTUAL_DISPLAY_NOT_FOUND: no virtual display found".to_owned())?;
            let (_, dev_key) = resolve_win_monitor_device(mon)
                .ok_or_else(|| "VIRTUAL_DISPLAY_REMOVE_FAILED: unable to resolve virtual display device".to_owned())?;
            if let Some(lk) = WIN_ATTACHED_VIRTUAL_OUTPUTS.get()
                && let Ok(mut g) = lk.lock()
            {
                g.remove(&dev_key);
            }
            vec![dev_key]
        };

        if to_detach.is_empty() {
            return Ok(());
        }
        unsafe {
            for dev in &to_detach {
                let dev_w = wide_z(dev);
                let dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    dmPelsWidth: 0,
                    dmPelsHeight: 0,
                    dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                        DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT,
                    ),
                    ..Default::default()
                };
                let _ = ChangeDisplaySettingsExW(
                    dev_w.as_ptr(),
                    &dm,
                    ptr::null_mut(),
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    ptr::null_mut(),
                );
            }
            let _ = ChangeDisplaySettingsExW(ptr::null(), ptr::null(), ptr::null_mut(), 0, ptr::null_mut());
        }
        for helper in [
            r"C:\usbmmidd_v2\deviceinstaller64.exe",
            r"C:\Program Files\VirtualDisplayDriver\deviceinstaller64.exe",
        ] {
            if std::path::Path::new(helper).is_file() {
                let _ = std::process::Command::new(helper)
                    .args(["enableidd", "0"])
                    .output();
                break;
            }
        }
        reset_win_capture_caches();
        Ok(())
    }

    pub fn query_session_lock_state() -> (bool, bool) {
        const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
        unsafe {
            let h_desk = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if h_desk.is_null() {
                return (true, true);
            }
            let _ = CloseDesktop(h_desk);
        }
        (true, false)
    }

    struct WinUiWalkCtx {
        mon_x: i32,
        mon_y: i32,
        mon_w: i32,
        mon_h: i32,
        max_nodes: usize,
        clickable_only: bool,
        focused_hwnd: *mut c_void,
        depth: u8,
        truncated: bool,
        nodes: Vec<kuku_proto::UiNodeSummary>,
    }

    fn read_hwnd_text_bounded(hwnd: *mut c_void) -> String {
        let mut buf = [0u16; 192];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            .trim()
            .chars()
            .take(160)
            .collect()
    }

    fn read_hwnd_class(hwnd: *mut c_void) -> String {
        let mut buf = [0u16; 96];
        let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len <= 0 {
            return "Window".into();
        }
        String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            .trim()
            .to_owned()
    }

    fn map_win32_class_role(cls: &str, is_password: bool) -> (&'static str, bool) {
        if is_password {
            return ("PasswordField", true);
        }
        let lower = cls.to_ascii_lowercase();
        if lower.contains("button") {
            ("Button", true)
        } else if lower.contains("edit") || lower.contains("richedit") {
            ("TextField", true)
        } else if lower.contains("combobox") {
            ("ComboBox", true)
        } else if lower.contains("syslistview") || lower.contains("listbox") {
            ("List", true)
        } else if lower.contains("systreeview") {
            ("Tree", true)
        } else if lower.contains("systabcontrol") {
            ("TabGroup", true)
        } else if lower.contains("toolbar") {
            ("Toolbar", true)
        } else if lower.contains("static") {
            ("StaticText", false)
        } else {
            ("Window", true)
        }
    }

    extern "system" fn enum_win_ui_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
        let ctx = unsafe { &mut *(lparam as *mut WinUiWalkCtx) };
        if ctx.nodes.len() >= ctx.max_nodes {
            ctx.truncated = true;
            return 0;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
            return 1;
        }
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w < 4 || h < 4 {
            return 1;
        }
        let lx = r.left - ctx.mon_x;
        let ly = r.top - ctx.mon_y;
        if lx + w <= 0 || ly + h <= 0 || lx >= ctx.mon_w || ly >= ctx.mon_h {
            return 1;
        }
        const GWL_STYLE: i32 = -16;
        const ES_PASSWORD: i32 = 0x0020;
        let cls = read_hwnd_class(hwnd);
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
        let is_password = cls.to_ascii_lowercase().contains("edit") && (style & ES_PASSWORD) != 0;
        let (role, clickable) = map_win32_class_role(&cls, is_password);
        let raw_txt = if is_password {
            String::new()
        } else {
            read_hwnd_text_bounded(hwnd)
        };
        if ctx.clickable_only && !clickable && raw_txt.is_empty() && !is_password {
            return 1;
        }
        let id = format!("hwnd_{}", ctx.nodes.len());
        ctx.nodes.push(kuku_proto::UiNodeSummary {
            id,
            role: role.into(),
            title: if role == "TextField" || role == "PasswordField" {
                cls
            } else {
                raw_txt.clone()
            },
            value: if is_password {
                "[REDACTED]".into()
            } else if role == "TextField" {
                raw_txt
            } else {
                String::new()
            },
            bounds: [lx, ly, w, h],
            enabled: unsafe { IsWindowEnabled(hwnd) != 0 },
            focused: hwnd == ctx.focused_hwnd,
            clickable,
            depth: ctx.depth,
        });
        1
    }

    pub fn inspect_ui_tree(
        monitor: &DesktopMonitorInfo,
        max_depth: u8,
        max_nodes: u16,
        clickable_only: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        let _ = max_depth;
        let fg = unsafe { GetForegroundWindow() };
        let focused = unsafe { GetFocus() };
        let root_title = if !fg.is_null() {
            let t = read_hwnd_text_bounded(fg);
            if t.is_empty() {
                read_hwnd_class(fg)
            } else {
                t
            }
        } else {
            "Windows Desktop".into()
        };
        let mut ctx = WinUiWalkCtx {
            mon_x: monitor.origin_x,
            mon_y: monitor.origin_y,
            mon_w: monitor.width as i32,
            mon_h: monitor.height as i32,
            max_nodes: max_nodes.clamp(8, 256) as usize,
            clickable_only,
            focused_hwnd: if focused.is_null() { fg } else { focused },
            depth: 0,
            truncated: false,
            nodes: Vec::with_capacity(64),
        };
        if !fg.is_null() {
            let _ = enum_win_ui_cb(fg, (&mut ctx as *mut WinUiWalkCtx) as isize);
            ctx.depth = 1;
            unsafe {
                EnumChildWindows(fg, enum_win_ui_cb, (&mut ctx as *mut WinUiWalkCtx) as isize);
            }
        }
        if ctx.nodes.is_empty() {
            ctx.depth = 0;
            unsafe {
                EnumWindows(enum_win_ui_cb, (&mut ctx as *mut WinUiWalkCtx) as isize);
            }
        }
        Ok((
            root_title,
            monitor.width,
            monitor.height,
            ctx.nodes,
            ctx.truncated,
        ))
    }

    fn reset_win_capture_caches() {
        if let Some(mc) = WIN_MONITOR_CACHE.get()
            && let Ok(mut g) = mc.lock()
        {
            *g = None;
        }
        if let Some(dxgi) = WIN_DXGI_CACHE.get()
            && let Ok(mut g) = dxgi.lock()
        {
            g.duplicator = None;
            g.last_init_fail = None;
            g.loss_streak = 0;
            g.loss_monitor_id.clear();
            g.prefer_wgc_monitor_id = None;
        }
        if let Some(wgc) = WIN_WGC_CACHE.get()
            && let Ok(mut g) = wgc.lock()
        {
            g.capturer = None;
            g.last_init_fail = None;
        }
        if let Some(gdi) = WIN_GDI_CACHE.get()
            && let Ok(mut g) = gdi.lock()
        {
            g.release_resources();
        }
    }

    fn resolve_win_monitor_device(monitor: &DesktopMonitorInfo) -> Option<([u16; 32], String)> {
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.cb_size = size_of::<MONITORINFOEXW>() as u32;
        let hmon = monitor.native_id as usize as *mut c_void;
        if !hmon.is_null() && unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
            let end = info
                .sz_device
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.sz_device.len());
            let key = String::from_utf16_lossy(&info.sz_device[..end]);
            if !key.is_empty() {
                return Some((info.sz_device, key));
            }
        }
        None
    }

    #[allow(clippy::type_complexity)]
    pub fn list_monitor_display_modes(
        monitor: &DesktopMonitorInfo,
    ) -> Result<((u32, u32), (u32, u32), Vec<kuku_proto::DisplayResolutionOption>), String> {
        let Some((sz_dev, dev_key)) = resolve_win_monitor_device(monitor) else {
            let cur = (monitor.width, monitor.height);
            return Ok((
                cur,
                cur,
                vec![kuku_proto::DisplayResolutionOption {
                    width: cur.0,
                    height: cur.1,
                    is_native: true,
                }],
            ));
        };

        let mut cur = (monitor.width, monitor.height);
        unsafe {
            let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                ..Default::default()
            };
            if windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                windows::core::PCWSTR(sz_dev.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
                &mut dm,
            )
            .as_bool()
                && dm.dmPelsWidth >= 320
                && dm.dmPelsHeight >= 240
            {
                cur = (dm.dmPelsWidth, dm.dmPelsHeight);
            }
        }

        let orig = WIN_SAVED_MODES
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .ok()
            .and_then(|g| g.get(&dev_key).map(|m| (m.width, m.height)))
            .unwrap_or(cur);

        let mut unique: Vec<(u32, u32)> = Vec::new();
        unsafe {
            for idx in 0..2048u32 {
                let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    ..Default::default()
                };
                if !windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                    windows::core::PCWSTR(sz_dev.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(idx),
                    &mut dm,
                )
                .as_bool()
                {
                    break;
                }
                if dm.dmBitsPerPel >= 24 && dm.dmPelsWidth >= 800 && dm.dmPelsHeight >= 600 {
                    let pair = (dm.dmPelsWidth, dm.dmPelsHeight);
                    if !unique.contains(&pair) {
                        unique.push(pair);
                    }
                }
            }
        }
        if !unique.contains(&orig) {
            unique.push(orig);
        }
        if !unique.contains(&cur) {
            unique.push(cur);
        }
        unique.sort_by(|a, b| (b.0 as u64 * b.1 as u64).cmp(&(a.0 as u64 * a.1 as u64)));
        let modes = unique
            .into_iter()
            .take(40)
            .map(|(w, h)| kuku_proto::DisplayResolutionOption {
                width: w,
                height: h,
                is_native: (w, h) == orig,
            })
            .collect();
        Ok((cur, orig, modes))
    }

    pub fn set_monitor_display_resolution(
        monitor: &DesktopMonitorInfo,
        width: u32,
        height: u32,
    ) -> Result<(u32, u32), String> {
        const CDS_FULLSCREEN: u32 = 0x0000_0004;
        const DM_PELSWIDTH: u32 = 0x0008_0000;
        const DM_PELSHEIGHT: u32 = 0x0010_0000;
        const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

        let (sz_dev, dev_key) = resolve_win_monitor_device(monitor)
            .ok_or_else(|| "找不到指定的 Windows 显示器句柄".to_owned())?;
        let saved_lock =
            WIN_SAVED_MODES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));

        if width == 0 || height == 0 {
            let saved_opt = saved_lock.lock().ok().and_then(|mut g| g.remove(&dev_key));
            unsafe {
                if let Some(saved) = saved_opt {
                    let dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                        dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                        dmPelsWidth: saved.width,
                        dmPelsHeight: saved.height,
                        dmDisplayFrequency: saved.frequency,
                        dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                            DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                        ),
                        ..Default::default()
                    };
                    let rc = ChangeDisplaySettingsExW(
                        saved.device_w.as_ptr(),
                        &dm,
                        ptr::null_mut(),
                        CDS_FULLSCREEN,
                        ptr::null_mut(),
                    );
                    if rc != 0 {
                        let _ = ChangeDisplaySettingsExW(
                            saved.device_w.as_ptr(),
                            ptr::null(),
                            ptr::null_mut(),
                            0,
                            ptr::null_mut(),
                        );
                    }
                    reset_win_capture_caches();
                    return Ok((saved.width, saved.height));
                }
                let _ = ChangeDisplaySettingsExW(
                    sz_dev.as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                );
            }
            reset_win_capture_caches();
            return Ok((monitor.width, monitor.height));
        }

        // Save current native mode before first resolution change
        if let Ok(mut guard) = saved_lock.lock()
            && !guard.contains_key(&dev_key)
        {
            unsafe {
                let mut cur_dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    ..Default::default()
                };
                if windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                    windows::core::PCWSTR(sz_dev.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
                    &mut cur_dm,
                )
                .as_bool()
                    && cur_dm.dmPelsWidth >= 320
                    && cur_dm.dmPelsHeight >= 240
                {
                    guard.insert(
                        dev_key.clone(),
                        WinSavedDisplayMode {
                            device_w: sz_dev,
                            width: cur_dm.dmPelsWidth,
                            height: cur_dm.dmPelsHeight,
                            frequency: cur_dm.dmDisplayFrequency.max(60),
                        },
                    );
                }
            }
        }

        // Pick best matching mode + refresh rate (up to 144Hz+) for target `(width, height)`.
        // If `(width, height)` is not an exact DEVMODEW (e.g. from Fit-Window mode), automatically
        // snap to the closest usable aspect-ratio & pixel-density display mode.
        let mut chosen_w = width;
        let mut chosen_h = height;
        unsafe {
            let mut exact_hz: u32 = 0;
            let mut candidates: Vec<(u32, u32, u32)> = Vec::new();
            for idx in 0..2048u32 {
                let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    ..Default::default()
                };
                if !windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                    windows::core::PCWSTR(sz_dev.as_ptr()),
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(idx),
                    &mut dm,
                )
                .as_bool()
                {
                    break;
                }
                if dm.dmBitsPerPel >= 24 && dm.dmPelsWidth >= 800 && dm.dmPelsHeight >= 600 {
                    if dm.dmPelsWidth == width && dm.dmPelsHeight == height {
                        exact_hz = exact_hz.max(dm.dmDisplayFrequency);
                    }
                    candidates.push((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
                }
            }

            let mut best_hz: u32 = exact_hz;
            if exact_hz == 0 && !candidates.is_empty() {
                let mut best_pen = f64::INFINITY;
                for (mw, mh, mhz) in candidates {
                    let pen = super::score_display_mode_fit(width, height, mw, mh)
                        - ((mhz.min(144) as f64) * 0.0001);
                    if pen < best_pen {
                        best_pen = pen;
                        chosen_w = mw;
                        chosen_h = mh;
                        best_hz = mhz;
                    }
                }
            }

            let (freq, fields) = if best_hz >= 50 {
                (best_hz, DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY)
            } else {
                (0, DM_PELSWIDTH | DM_PELSHEIGHT)
            };
            let mut target_dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                dmPelsWidth: chosen_w,
                dmPelsHeight: chosen_h,
                dmDisplayFrequency: freq,
                dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(fields),
                ..Default::default()
            };

            let mut rc = ChangeDisplaySettingsExW(
                sz_dev.as_ptr(),
                &target_dm,
                ptr::null_mut(),
                CDS_FULLSCREEN,
                ptr::null_mut(),
            );
            if rc != 0 && best_hz >= 50 {
                // Retry without forcing refresh rate if monitor prefers 60Hz at this resolution
                target_dm.dmFields =
                    windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(DM_PELSWIDTH | DM_PELSHEIGHT);
                rc = ChangeDisplaySettingsExW(
                    sz_dev.as_ptr(),
                    &target_dm,
                    ptr::null_mut(),
                    CDS_FULLSCREEN,
                    ptr::null_mut(),
                );
            }
            if rc != 0 {
                return Err(format!(
                    "Windows 显示器不支持切换至 {chosen_w}×{chosen_h} (代码 {rc})"
                ));
            }
        }
        reset_win_capture_caches();
        Ok((chosen_w, chosen_h))
    }

    pub fn restore_all_display_resolutions() {
        let _ = remove_virtual_display("all");
        const CDS_FULLSCREEN: u32 = 0x0000_0004;
        const DM_PELSWIDTH: u32 = 0x0008_0000;
        const DM_PELSHEIGHT: u32 = 0x0010_0000;
        const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

        let Some(lock) = WIN_SAVED_MODES.get() else {
            return;
        };
        let drained: Vec<(String, WinSavedDisplayMode)> = match lock.lock() {
            Ok(mut g) => g.drain().collect(),
            Err(_) => return,
        };
        if drained.is_empty() {
            return;
        }
        unsafe {
            for (_, saved) in drained {
                let dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                    dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                    dmPelsWidth: saved.width,
                    dmPelsHeight: saved.height,
                    dmDisplayFrequency: saved.frequency,
                    dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                        DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                    ),
                    ..Default::default()
                };
                let rc = ChangeDisplaySettingsExW(
                    saved.device_w.as_ptr(),
                    &dm,
                    ptr::null_mut(),
                    CDS_FULLSCREEN,
                    ptr::null_mut(),
                );
                if rc != 0 {
                    let _ = ChangeDisplaySettingsExW(
                        saved.device_w.as_ptr(),
                        ptr::null(),
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                    );
                }
            }
        }
        reset_win_capture_caches();
    }

    fn enter_per_monitor_dpi_v2_thread() {
        type SetThreadDpiAwarenessContextFn = unsafe extern "system" fn(isize) -> isize;
        static SET_THREAD_DPI_FN: std::sync::OnceLock<Option<SetThreadDpiAwarenessContextFn>> =
            std::sync::OnceLock::new();
        let func = *SET_THREAD_DPI_FN.get_or_init(|| unsafe {
            let user32 = wide_z("user32.dll");
            let hmod = GetModuleHandleW(user32.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let proc = GetProcAddress(hmod, c"SetThreadDpiAwarenessContext".as_ptr());
            if proc.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*const c_void, SetThreadDpiAwarenessContextFn>(proc))
            }
        });
        if let Some(set_thread_ctx) = func {
            unsafe {
                // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4, V1 = -3
                if set_thread_ctx(-4) == 0 {
                    let _ = set_thread_ctx(-3);
                }
            }
        }
    }

    pub fn init_process_dpi_awareness() {
        #[repr(C)]
        struct ProcessPowerThrottlingState {
            version: u32,
            control_mask: u32,
            state_mask: u32,
        }
        const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
        const PROCESS_POWER_THROTTLING: u32 = 4;
        const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

        // Request 1ms high-resolution OS timer quantum + disable Windows 11 EcoQoS throttling so
        // 60–144Hz frame pacing, UDP micro-pacers, and WebView2 IPC never stall on 15.625ms ticks!
        unsafe {
            let _ = timeBeginPeriod(1);
            let cur_proc = GetCurrentProcess();
            let _ = SetPriorityClass(cur_proc, ABOVE_NORMAL_PRIORITY_CLASS);
            let k32 = wide_z("kernel32.dll");
            let hk32 = GetModuleHandleW(k32.as_ptr());
            if !hk32.is_null() {
                let proc = GetProcAddress(hk32, c"SetProcessInformation".as_ptr());
                if !proc.is_null() {
                    let set_info: unsafe extern "system" fn(
                        *mut c_void,
                        u32,
                        *const ProcessPowerThrottlingState,
                        u32,
                    ) -> i32 = std::mem::transmute(proc);
                    let state = ProcessPowerThrottlingState {
                        version: 1,
                        control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                        state_mask: 0,
                    };
                    let _ = set_info(
                        cur_proc,
                        PROCESS_POWER_THROTTLING,
                        &state,
                        size_of::<ProcessPowerThrottlingState>() as u32,
                    );
                }
            }
        }
        // Warm up Windows Defender Firewall inbound rules off the Win32 main UI thread.
        std::thread::spawn(|| {
            let _ = permission_status();
        });
        unsafe {
            let user32 = wide_z("user32.dll");
            let hmod = GetModuleHandleW(user32.as_ptr());
            if !hmod.is_null() {
                let proc = GetProcAddress(hmod, c"SetProcessDpiAwarenessContext".as_ptr());
                if !proc.is_null() {
                    let set_ctx: unsafe extern "system" fn(isize) -> i32 =
                        std::mem::transmute(proc);
                    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4, V1 = -3
                    if set_ctx(-4) != 0 || set_ctx(-3) != 0 {
                        return;
                    }
                }
            }
            let _ = SetProcessDPIAware();
        }
    }

    static WIN_POWER_MASK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static WIN_SINGLE_INSTANCE_MUTEX: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    pub fn sync_host_power_keepawake(listening: bool, active_controllers: usize) {
        const ES_CONTINUOUS: u32 = 0x8000_0000;
        const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
        const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;

        let desired = if active_controllers > 0 {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        } else if listening {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        if WIN_POWER_MASK.swap(desired, std::sync::atomic::Ordering::Relaxed) != desired {
            unsafe {
                let _ = SetThreadExecutionState(desired);
            }
        }
    }

    pub fn try_acquire_single_instance_or_signal_existing(
        data_dir: &std::path::Path,
        allow_multi: bool,
    ) -> bool {
        if allow_multi {
            return true;
        }
        use std::os::windows::process::CommandExt;
        const ERROR_ALREADY_EXISTS: u32 = 183;
        const SW_RESTORE: i32 = 9;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let cur_ver = kuku_proto::native_build_version();
        let cur_exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta_path = data_dir.join("running_instance.json");
        let write_meta = || {
            let _ = std::fs::create_dir_all(data_dir);
            let payload = serde_json::json!({
                "pid": std::process::id(),
                "version": cur_ver,
                "exe": cur_exe,
            });
            if let Ok(bytes) = serde_json::to_vec(&payload) {
                let _ = std::fs::write(&meta_path, bytes);
            }
        };

        let name = wide_z(r"Local\KuKuRemoteSingleInstanceMutex");
        unsafe {
            let mut h = CreateMutexW(ptr::null_mut(), 0, name.as_ptr());
            if h.is_null() {
                return true;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // Check if the running instance is the exact same version & executable path.
                // If it's an older version (e.g. legacy <=0.1.8.0012 in %LOCALAPPDATA% with no
                // running_instance.json), terminate the stale process and take over cleanly!
                let existing_meta = std::fs::read_to_string(&meta_path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
                let same_instance = existing_meta.as_ref().is_some_and(|v| {
                    let v_ver = v.get("version").and_then(|x| x.as_str()).unwrap_or("");
                    let v_exe = v.get("exe").and_then(|x| x.as_str()).unwrap_or("");
                    v_ver == cur_ver
                        && !cur_exe.is_empty()
                        && v_exe.eq_ignore_ascii_case(&cur_exe)
                });
                if same_instance {
                    let _ = CloseHandle(h);
                    let _ = std::fs::write(data_dir.join("wake.signal"), b"wake");
                    let win_title = wide_z("KuKu Remote");
                    let hwnd = FindWindowW(ptr::null(), win_title.as_ptr());
                    if !hwnd.is_null() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                    return false;
                }
                let _ = CloseHandle(h);
                let old_pid = existing_meta
                    .as_ref()
                    .and_then(|v| v.get("pid").and_then(|x| x.as_u64()))
                    .unwrap_or(0) as u32;
                if old_pid > 0 && old_pid != std::process::id() {
                    let _ = std::process::Command::new("taskkill")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args(["/F", "/PID", &old_pid.to_string()])
                        .output();
                } else {
                    let helper_pid = crate::win_service::uac_helper_pid_if_known().unwrap_or(0);
                    let mut tk_args = vec![
                        "/F".to_owned(),
                        "/FI".to_owned(),
                        format!("PID ne {}", std::process::id()),
                        "/FI".to_owned(),
                        "SERVICES eq N/A".to_owned(),
                    ];
                    if helper_pid > 0 && helper_pid != std::process::id() {
                        tk_args.push("/FI".to_owned());
                        tk_args.push(format!("PID ne {helper_pid}"));
                    }
                    tk_args.push("/IM".to_owned());
                    tk_args.push("kuku-remote-app.exe".to_owned());
                    let _ = std::process::Command::new("taskkill")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args(&tk_args)
                        .output();
                }
                let mut acquired = false;
                for _ in 0..15 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    h = CreateMutexW(ptr::null_mut(), 0, name.as_ptr());
                    if h.is_null() {
                        acquired = true;
                        break;
                    }
                    if GetLastError() != ERROR_ALREADY_EXISTS {
                        WIN_SINGLE_INSTANCE_MUTEX
                            .store(h as usize, std::sync::atomic::Ordering::SeqCst);
                        acquired = true;
                        break;
                    }
                    let _ = CloseHandle(h);
                }
                if !acquired {
                    return false;
                }
                write_meta();
                return true;
            }
            WIN_SINGLE_INSTANCE_MUTEX
                .store(h as usize, std::sync::atomic::Ordering::SeqCst);
            write_meta();
            true
        }
    }

    pub fn release_single_instance_mutex() {
        let prev =
            WIN_SINGLE_INSTANCE_MUTEX.swap(0, std::sync::atomic::Ordering::SeqCst);
        if prev != 0 {
            unsafe {
                let _ = CloseHandle(prev as *mut c_void);
            }
        }
    }

    fn cursor_hotspot_win32(h_cursor: *mut c_void) -> (i32, i32) {
        if h_cursor.is_null() {
            return (0, 0);
        }
        unsafe {
            let mut ii: ICONINFO = zeroed();
            if GetIconInfo(h_cursor, &mut ii) == 0 {
                return (0, 0);
            }
            if !ii.hbm_mask.is_null() {
                let _ = DeleteObject(ii.hbm_mask);
            }
            if !ii.hbm_color.is_null() {
                let _ = DeleteObject(ii.hbm_color);
            }
            (ii.x_hotspot as i32, ii.y_hotspot as i32)
        }
    }

    fn current_windows_exe_clean() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
        let raw = resolved.to_string_lossy().into_owned();
        Some(raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned())
    }

    fn is_process_elevated_win32() -> bool {
        const TOKEN_QUERY: u32 = 0x0008;
        const TOKEN_ELEVATION_CLASS: u32 = 20;
        unsafe {
            let mut token: *mut c_void = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0
                || token.is_null()
            {
                return false;
            }
            let mut elevation: u32 = 0;
            let mut ret_len: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                (&mut elevation as *mut u32) as *mut c_void,
                size_of::<u32>() as u32,
                &mut ret_len,
            );
            let _ = CloseHandle(token);
            ok != 0 && elevation != 0
        }
    }

    static WIN_LAST_DESKTOP_NAME: std::sync::OnceLock<std::sync::Mutex<String>> =
        std::sync::OnceLock::new();
    static IS_SYSTEM_DESKTOP_WORKER: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static WIN_WAS_SECURE_DESKTOP: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    pub fn mark_system_desktop_worker_mode() {
        IS_SYSTEM_DESKTOP_WORKER.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_process_elevated() -> bool {
        is_process_elevated_win32()
    }

    pub fn is_secure_desktop_active() -> bool {
        const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
        unsafe {
            let h = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if h.is_null() {
                return true;
            }
            let name = query_desktop_name_win32(h).unwrap_or_default();
            let _ = CloseDesktop(h);
            !name.is_empty() && !name.eq_ignore_ascii_case("Default")
        }
    }

    pub fn query_active_input_desktop_name() -> Option<String> {
        const GENERIC_ALL_ACCESS: u32 = 0x1000_0000;
        const DESKTOP_ALL_STD: u32 = 0x01FF;
        unsafe {
            let mut h = OpenInputDesktop(0, 0, GENERIC_ALL_ACCESS);
            if h.is_null() {
                h = OpenInputDesktop(0, 0, DESKTOP_ALL_STD);
            }
            if h.is_null() {
                return None;
            }
            let name = query_desktop_name_win32(h);
            let _ = CloseDesktop(h);
            name
        }
    }

    /// Binds a freshly spawned OS thread (zero HWNDs / zero hooks, immune to `ERROR_BUSY 170`)
    /// to the active Windows input desktop (`WinSta0\Default` or `WinSta0\Winlogon`).
    pub fn bind_fresh_thread_to_active_input_desktop() -> Option<String> {
        const GENERIC_ALL_ACCESS: u32 = 0x1000_0000;
        const DESKTOP_ALL_STD: u32 = 0x01FF;
        let name = unsafe {
            let mut h = OpenInputDesktop(0, 0, GENERIC_ALL_ACCESS);
            if h.is_null() {
                h = OpenInputDesktop(0, 0, DESKTOP_ALL_STD);
            }
            if h.is_null() {
                return None;
            }
            let name = query_desktop_name_win32(h);
            let ok = SetThreadDesktop(h) != 0;
            let _ = CloseDesktop(h);
            if !ok {
                return None;
            }
            name
        };
        enter_per_monitor_dpi_v2_thread();
        Some(name.unwrap_or_else(|| "Active".to_owned()))
    }

    fn resolve_live_monitor_on_current_desktop(req_mon: &DesktopMonitorInfo) -> DesktopMonitorInfo {
        let mut live: Vec<DesktopMonitorInfo> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                monitor_enum_cb,
                (&mut live as *mut Vec<DesktopMonitorInfo>) as isize,
            );
        }
        live.iter()
            .find(|m| m.id == req_mon.id)
            .or_else(|| {
                live.iter()
                    .find(|m| m.origin_x == req_mon.origin_x && m.origin_y == req_mon.origin_y)
            })
            .or_else(|| live.first())
            .cloned()
            .unwrap_or_else(|| req_mon.clone())
    }

    pub enum UacHelperCaptureOutcome {
        Frame(u32, u32, Vec<u8>),
        Unchanged,
        Unavailable,
    }

    pub struct UacBoundCaptureState {
        dxgi: Option<WinDxgiDuplicator>,
        gdi: WinGdiCaptureCache,
    }

    impl Default for UacBoundCaptureState {
        fn default() -> Self {
            Self::new()
        }
    }

    impl UacBoundCaptureState {
        pub fn new() -> Self {
            Self {
                dxgi: None,
                gdi: WinGdiCaptureCache::empty(),
            }
        }

        pub fn capture(
            &mut self,
            req_mon: &DesktopMonitorInfo,
            force_full: bool,
        ) -> UacHelperCaptureOutcome {
            let mon = resolve_live_monitor_on_current_desktop(req_mon);
            let needs_init = match self.dxgi.as_ref() {
                Some(d) => !d.matches_monitor(&mon),
                None => true,
            };
            if needs_init {
                self.dxgi = WinDxgiDuplicator::try_create(&mon, true);
            }
            if let Some(ref mut dup) = self.dxgi {
                let (outcome, lost) = dup.capture_rgba();
                if lost {
                    self.dxgi = None;
                }
                match outcome {
                    DxgiCaptureOutcome::Frame(w, h, rgba) => {
                        let hash = super::fast_hash_frame_u64(&rgba);
                        if !force_full && self.gdi.has_hash && self.gdi.last_hash == hash {
                            return UacHelperCaptureOutcome::Unchanged;
                        }
                        self.gdi.last_hash = hash;
                        self.gdi.has_hash = true;
                        return UacHelperCaptureOutcome::Frame(w, h, rgba);
                    }
                    DxgiCaptureOutcome::Unchanged => {
                        if !force_full && self.gdi.has_hash {
                            return UacHelperCaptureOutcome::Unchanged;
                        }
                    }
                    DxgiCaptureOutcome::FallbackGdi => {}
                }
            }

            let w = mon.width.clamp(320, 3840) as i32;
            let h = mon.height.clamp(240, 2160) as i32;
            unsafe {
                let screen_dc = GetDC(ptr::null_mut());
                if screen_dc.is_null() {
                    return UacHelperCaptureOutcome::Unavailable;
                }
                if !self.gdi.ensure_surface(screen_dc, w, h) {
                    ReleaseDC(ptr::null_mut(), screen_dc);
                    return UacHelperCaptureOutcome::Unavailable;
                }
                // Use `SRCCOPY` (Win10/11 DWM already composites layered UAC/security windows
                // cleanly, whereas `CAPTUREBLT` stalls DWM composition for 15–35ms).
                let blt_ok = BitBlt(
                    self.gdi.mem_dc,
                    0,
                    0,
                    w,
                    h,
                    screen_dc,
                    mon.origin_x,
                    mon.origin_y,
                    SRCCOPY,
                );
                ReleaseDC(ptr::null_mut(), screen_dc);
                if blt_ok == 0 {
                    return UacHelperCaptureOutcome::Unavailable;
                }
                let total = (w as usize) * (h as usize) * 4;
                let src = std::slice::from_raw_parts(self.gdi.bits as *const u8, total);
                let hash = super::fast_hash_frame_u64(src);
                if !force_full && self.gdi.has_hash && self.gdi.last_hash == hash {
                    return UacHelperCaptureOutcome::Unchanged;
                }
                self.gdi.last_hash = hash;
                self.gdi.has_hash = true;
                let mut rgba = vec![255u8; total];
                super::bgra_to_rgba_u32(src, &mut rgba);
                UacHelperCaptureOutcome::Frame(w as u32, h as u32, rgba)
            }
        }
    }

    pub fn dispatch_input_on_bound_desktop(
        req_mon: &DesktopMonitorInfo,
        state: &mut DesktopInputState,
        packet: &KrpInputPacket,
    ) -> Result<(), String> {
        let mon = resolve_live_monitor_on_current_desktop(req_mon);
        dispatch_input(&mon, state, packet)
    }

    fn query_desktop_name_win32(hdesk: *mut c_void) -> Option<String> {
        const UOI_NAME: i32 = 2;
        if hdesk.is_null() {
            return None;
        }
        unsafe {
            let mut buf = [0u16; 128];
            let mut needed: u32 = 0;
            if GetUserObjectInformationW(
                hdesk,
                UOI_NAME,
                buf.as_mut_ptr() as *mut c_void,
                (buf.len() * 2) as u32,
                &mut needed,
            ) == 0
            {
                return None;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        }
    }

    /// Rebinds the calling worker thread to the currently active Windows input desktop
    /// (`WinSta0\Default` <-> `WinSta0\Winlogon`) when running as `SYSTEM` pre-login agent or
    /// across desktop transitions. Returns `(can_access_input_desktop, desktop_switched)`.
    fn sync_calling_thread_to_input_desktop() -> (bool, bool) {
        const GENERIC_ALL_ACCESS: u32 = 0x1000_0000;
        const DESKTOP_ALL_STD: u32 = 0x01FF;
        unsafe {
            let mut h_input = OpenInputDesktop(0, 0, GENERIC_ALL_ACCESS);
            if h_input.is_null() {
                h_input = OpenInputDesktop(0, 0, DESKTOP_ALL_STD);
            }
            if h_input.is_null() {
                return (false, false);
            }
            let input_name = query_desktop_name_win32(h_input).unwrap_or_default();
            let cur_desk = GetThreadDesktop(GetCurrentThreadId());
            let cur_name = query_desktop_name_win32(cur_desk).unwrap_or_default();
            if !input_name.is_empty() && !input_name.eq_ignore_ascii_case(&cur_name) {
                let _ = SetThreadDesktop(h_input);
            }
            let _ = CloseDesktop(h_input);

            let mut global_switched = false;
            if !input_name.is_empty() {
                let lock =
                    WIN_LAST_DESKTOP_NAME.get_or_init(|| std::sync::Mutex::new(String::new()));
                if let Ok(mut prev) = lock.lock() {
                    if !prev.is_empty() && !prev.eq_ignore_ascii_case(&input_name) {
                        global_switched = true;
                    }
                    if !prev.eq_ignore_ascii_case(&input_name) {
                        *prev = input_name;
                    }
                }
            }
            (true, global_switched)
        }
    }

    fn probe_screen_capture_raw() -> bool {
        let _ = sync_calling_thread_to_input_desktop();
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                return false;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                let _ = ReleaseDC(ptr::null_mut(), screen_dc);
                return false;
            }
            let bmi = BITMAPINFO {
                bmi_header: BITMAPINFOHEADER {
                    bi_size: size_of::<BITMAPINFOHEADER>() as u32,
                    bi_width: 1,
                    bi_height: -1,
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: 0,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };
            let mut bits: *mut c_void = ptr::null_mut();
            let dib = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, ptr::null_mut(), 0);
            if dib.is_null() || bits.is_null() {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(ptr::null_mut(), screen_dc);
                return false;
            }
            let old_obj = SelectObject(mem_dc, dib);
            let ok = BitBlt(mem_dc, 0, 0, 1, 1, screen_dc, 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_obj);
            let _ = DeleteObject(dib);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(ptr::null_mut(), screen_dc);
            ok != 0
        }
    }

    static WIN_SCREEN_PROBE_CACHE: std::sync::OnceLock<
        std::sync::Mutex<Option<(bool, std::time::Instant)>>,
    > = std::sync::OnceLock::new();

    fn probe_screen_capture_win32(force: bool) -> bool {
        let lock = WIN_SCREEN_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        if !force
            && let Ok(g) = lock.lock()
            && let Some((val, ts)) = *g
        {
            let ttl = if val {
                std::time::Duration::from_secs(60)
            } else {
                std::time::Duration::from_secs(5)
            };
            if ts.elapsed() < ttl {
                return val && probe_input_desktop_win32();
            }
        }
        let val = probe_screen_capture_raw();
        if let Ok(mut g) = lock.lock() {
            *g = Some((val, std::time::Instant::now()));
        }
        val
    }

    fn probe_input_desktop_win32() -> bool {
        const DESKTOP_INTERACTIVE_ACCESS: u32 = 0x0081;
        let (synced_ok, _) = sync_calling_thread_to_input_desktop();
        if synced_ok {
            return true;
        }
        unsafe {
            let hdesk = OpenInputDesktop(0, 0, DESKTOP_INTERACTIVE_ACCESS);
            if hdesk.is_null() {
                return false;
            }
            let _ = CloseDesktop(hdesk);
            true
        }
    }

    fn query_firewall_rule_in_registry() -> bool {
        const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;
        const KEY_QUERY_VALUE: u32 = 0x0001;
        const ERROR_SUCCESS: i32 = 0;
        const ERROR_NO_MORE_ITEMS: i32 = 259;
        const REG_SZ: u32 = 1;

        let subkey = wide_z(
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
        );
        unsafe {
            let mut hkey: *mut c_void = ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            ) != ERROR_SUCCESS
            {
                return false;
            }
            let mut name_buf = vec![0u16; 260];
            let mut data_buf = vec![0u16; 2048];
            let mut found = false;
            for idx in 0..16_384u32 {
                let mut name_len = name_buf.len() as u32;
                let mut reg_type: u32 = 0;
                let mut cb_data = (data_buf.len() * 2) as u32;
                let st = RegEnumValueW(
                    hkey,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    ptr::null_mut(),
                    &mut reg_type,
                    data_buf.as_mut_ptr() as *mut u8,
                    &mut cb_data,
                );
                if st == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if st == ERROR_SUCCESS && reg_type == REG_SZ && cb_data > 4 {
                    let u16_len = (cb_data as usize / 2).min(data_buf.len());
                    let s = String::from_utf16_lossy(&data_buf[..u16_len]);
                    if s.contains("Name=KuKuRemote-In-TCP")
                        && s.contains("Action=Allow")
                        && s.contains("Active=TRUE")
                    {
                        found = true;
                        break;
                    }
                }
            }
            let _ = RegCloseKey(hkey);
            found
        }
    }

    static WIN_FIREWALL_CACHE: std::sync::OnceLock<
        std::sync::Mutex<Option<(bool, std::time::Instant)>>,
    > = std::sync::OnceLock::new();
    static WIN_FIREWALL_AUTO_APPLIED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn check_firewall_ready(force: bool) -> bool {
        let lock = WIN_FIREWALL_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        if !force
            && let Ok(g) = lock.lock()
            && let Some((val, ts)) = *g
        {
            let ttl = if val {
                std::time::Duration::from_secs(300)
            } else {
                std::time::Duration::from_secs(60)
            };
            if ts.elapsed() < ttl {
                return val;
            }
        }
        let val = query_firewall_rule_in_registry();
        if let Ok(mut g) = lock.lock() {
            *g = Some((val, std::time::Instant::now()));
        }
        val
    }

    fn apply_firewall_rules_elevated_direct(exe: &str) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        for (name, proto) in [("KuKuRemote-In-TCP", "TCP"), ("KuKuRemote-In-UDP", "UDP")] {
            let _ = std::process::Command::new("netsh")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    &format!("name={name}"),
                ])
                .output();
            let _ = std::process::Command::new("netsh")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "advfirewall",
                    "firewall",
                    "add",
                    "rule",
                    &format!("name={name}"),
                    "dir=in",
                    "action=allow",
                    &format!("program={exe}"),
                    "enable=yes",
                    "profile=any",
                    &format!("protocol={proto}"),
                ])
                .output();
        }
        let _ = check_firewall_ready(true);
    }

    fn shell_execute_w(
        verb: Option<&str>,
        file: &str,
        params: Option<&str>,
        show_cmd: i32,
    ) -> isize {
        let verb_w = verb.map(wide_z);
        let file_w = wide_z(file);
        let params_w = params.map(wide_z);
        unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb_w.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
                file_w.as_ptr(),
                params_w.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
                ptr::null(),
                show_cmd,
            )
        }
    }

    pub fn permission_status() -> DesktopPermissionStatus {
        let elevated = is_process_elevated_win32();
        let fw_ready = check_firewall_ready(false);
        if elevated
            && !fw_ready
            && !WIN_FIREWALL_AUTO_APPLIED.swap(true, std::sync::atomic::Ordering::Relaxed)
            && let Some(exe) = current_windows_exe_clean()
        {
            std::thread::spawn(move || {
                apply_firewall_rules_elevated_direct(&exe);
            });
        }
        let secure_with_svc = elevated
            && !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
            && is_secure_desktop_active()
            && crate::win_service::get_windows_prelogin_status().service_running;
        DesktopPermissionStatus {
            supported: true,
            platform: "windows".into(),
            screen_capture_granted: if secure_with_svc {
                true
            } else {
                probe_screen_capture_win32(false)
            },
            input_control_granted: if secure_with_svc {
                true
            } else {
                probe_input_desktop_win32()
            },
            is_elevated: elevated,
            firewall_ready: fw_ready,
        }
    }

    pub fn request_permission(kind: &str) -> bool {
        match kind {
            "screen" | "capture" => {
                if probe_screen_capture_win32(true) {
                    return true;
                }
                let _ = shell_execute_w(Some("open"), "ms-settings:display", None, 1);
                probe_screen_capture_win32(true)
            }
            "accessibility" | "input" => {
                if probe_input_desktop_win32() {
                    return true;
                }
                let _ = shell_execute_w(Some("open"), "ms-settings:easeofaccess", None, 1);
                probe_input_desktop_win32()
            }
            "firewall" => {
                let Some(exe) = current_windows_exe_clean() else {
                    return false;
                };
                if is_process_elevated_win32() {
                    apply_firewall_rules_elevated_direct(&exe);
                    return check_firewall_ready(true);
                }
                let cmd_line = format!(
                    "/c netsh advfirewall firewall delete rule name=\"KuKuRemote-In-TCP\" >nul 2>&1 & netsh advfirewall firewall delete rule name=\"KuKuRemote-In-UDP\" >nul 2>&1 & netsh advfirewall firewall add rule name=\"KuKuRemote-In-TCP\" dir=in action=allow program=\"{exe}\" enable=yes profile=any protocol=TCP & netsh advfirewall firewall add rule name=\"KuKuRemote-In-UDP\" dir=in action=allow program=\"{exe}\" enable=yes profile=any protocol=UDP"
                );
                let ret = shell_execute_w(Some("runas"), "cmd.exe", Some(&cmd_line), 0);
                if ret <= 32 {
                    return false;
                }
                for _ in 0..6 {
                    std::thread::sleep(std::time::Duration::from_millis(320));
                    if check_firewall_ready(true) {
                        return true;
                    }
                }
                check_firewall_ready(true)
            }
            "admin" => {
                if is_process_elevated_win32() {
                    return false;
                }
                let Some(exe) = current_windows_exe_clean() else {
                    return false;
                };
                shell_execute_w(Some("runas"), &exe, Some("--relaunch-elevated"), 1) > 32
            }
            _ => false,
        }
    }

    pub fn ensure_capture_started(_monitor: &DesktopMonitorInfo, _fps: u32) -> bool {
        true
    }

    pub fn stop_capture() {
        if let Some(lock) = WIN_DXGI_CACHE.get()
            && let Ok(mut dxgi) = lock.lock()
        {
            dxgi.duplicator = None;
            dxgi.last_init_fail = None;
            dxgi.loss_streak = 0;
            dxgi.loss_monitor_id.clear();
            dxgi.prefer_wgc_monitor_id = None;
        }
        if let Some(lock) = WIN_WGC_CACHE.get()
            && let Ok(mut wgc) = lock.lock()
        {
            wgc.capturer = None;
            wgc.last_init_fail = None;
        }
        if let Some(lock) = WIN_GDI_CACHE.get()
            && let Ok(mut cache) = lock.lock()
        {
            cache.release_resources();
        }
    }

    pub fn set_h264_mode(_enabled: bool) {}
    pub fn set_hevc_mode(_enabled: bool) {}
    pub fn set_h264_bitrate(_bitrate_bps: u32) {}
    pub fn set_max_height(max_h: u32) {
        WIN_TARGET_MAX_HEIGHT.store(max_h, Ordering::Relaxed);
    }
    pub fn set_capture_fps(_fps: u32) {}
    pub fn request_h264_keyframe() {}
    pub fn wake_capture(_wake_fps: u32) {}
    pub fn take_captured_video(_after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
        None
    }
    pub fn take_captured_h264(_after_seq: u32) -> Option<(u32, u32, u32, bool, Vec<u8>)> {
        None
    }

    static WIN_AUDIO_LAST_POLL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static WIN_AUDIO_WORKER_STARTED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    type WinAudioRingBuf = std::collections::VecDeque<(u32, std::sync::Arc<Vec<u8>>)>;
    static WIN_AUDIO_RING: std::sync::OnceLock<std::sync::Mutex<WinAudioRingBuf>> =
        std::sync::OnceLock::new();

    fn win_monotonic_ms() -> u64 {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
    }

    fn ensure_win_wasapi_loopback_worker() {
        if WIN_AUDIO_WORKER_STARTED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        std::thread::spawn(|| {
            use windows::Win32::Media::Audio::{
                AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
                AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
                IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole,
                eRender,
            };
            use windows::Win32::System::Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            };

            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let ring_lock = WIN_AUDIO_RING
                .get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::with_capacity(32)));

            loop {
                if win_monotonic_ms().saturating_sub(WIN_AUDIO_LAST_POLL_MS.load(Ordering::Relaxed))
                    > 4_000
                {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    continue;
                }

                let init_res: Result<(IAudioClient, IAudioCaptureClient), ()> = unsafe {
                    (|| {
                        let enumerator: IMMDeviceEnumerator =
                            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                                .map_err(|_| ())?;
                        let device = enumerator
                            .GetDefaultAudioEndpoint(eRender, eConsole)
                            .map_err(|_| ())?;
                        let audio_client: IAudioClient =
                            device.Activate(CLSCTX_ALL, None).map_err(|_| ())?;
                        let wfx = WAVEFORMATEX {
                            wFormatTag: WAVE_FORMAT_PCM as u16,
                            nChannels: 2,
                            nSamplesPerSec: 24_000,
                            nAvgBytesPerSec: 24_000 * 4,
                            nBlockAlign: 4,
                            wBitsPerSample: 16,
                            cbSize: 0,
                        };
                        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
                            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                        audio_client
                            .Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                flags,
                                400_000, // 40ms buffer in 100ns units
                                0,
                                &wfx,
                                None,
                            )
                            .map_err(|_| ())?;
                        let cap_client: IAudioCaptureClient =
                            audio_client.GetService().map_err(|_| ())?;
                        audio_client.Start().map_err(|_| ())?;
                        Ok((audio_client, cap_client))
                    })()
                };

                let Ok((audio_client, cap_client)) = init_res else {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    continue;
                };

                let mut encoder = kuku_proto::ImaAdpcmStereoEncoder::new(24_000);
                let mut accum: Vec<i16> = Vec::with_capacity(1920);
                loop {
                    if win_monotonic_ms()
                        .saturating_sub(WIN_AUDIO_LAST_POLL_MS.load(Ordering::Relaxed))
                        > 4_000
                    {
                        unsafe {
                            let _ = audio_client.Stop();
                        }
                        break;
                    }
                    let mut got_any = false;
                    let mut stream_broken = false;
                    loop {
                        let next_frames = match unsafe { cap_client.GetNextPacketSize() } {
                            Ok(n) => n,
                            Err(_) => {
                                stream_broken = true;
                                break;
                            }
                        };
                        if next_frames == 0 {
                            break;
                        }
                        got_any = true;
                        let mut data_ptr: *mut u8 = std::ptr::null_mut();
                        let mut num_frames = 0u32;
                        let mut flags = 0u32;
                        if unsafe {
                            cap_client.GetBuffer(
                                &mut data_ptr,
                                &mut num_frames,
                                &mut flags,
                                None,
                                None,
                            )
                        }
                        .is_err()
                        {
                            stream_broken = true;
                            break;
                        }
                        let sample_count = (num_frames as usize) * 2;
                        if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null()
                        {
                            accum.resize(accum.len() + sample_count, 0);
                        } else {
                            let slice = unsafe {
                                std::slice::from_raw_parts(data_ptr as *const i16, sample_count)
                            };
                            accum.extend_from_slice(slice);
                        }
                        let _ = unsafe { cap_client.ReleaseBuffer(num_frames) };

                        while accum.len() >= 960 {
                            let frame_slice = &accum[..960];
                            if let Some(pkt) = encoder.encode_frame(frame_slice) {
                                let seq = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                                if let Ok(mut q) = ring_lock.lock() {
                                    while q.len() >= 28 {
                                        q.pop_front();
                                    }
                                    q.push_back((seq, std::sync::Arc::new(pkt)));
                                }
                            }
                            accum.drain(..960);
                        }
                    }
                    if stream_broken {
                        unsafe {
                            let _ = audio_client.Stop();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        break;
                    }
                    if !got_any {
                        std::thread::sleep(std::time::Duration::from_millis(8));
                    }
                }
            }
        });
    }

    pub fn take_captured_audio(after_seq: u32) -> Option<(u32, std::sync::Arc<Vec<u8>>)> {
        WIN_AUDIO_LAST_POLL_MS.store(win_monotonic_ms(), Ordering::Relaxed);
        ensure_win_wasapi_loopback_worker();
        let q = WIN_AUDIO_RING.get()?.lock().ok()?;
        if q.is_empty() {
            return None;
        }
        if after_seq == 0 {
            return q.back().cloned();
        }
        q.iter()
            .find(|(s, _)| s.wrapping_sub(after_seq) < 0x8000_0000 && *s != after_seq)
            .cloned()
    }

    fn set_windows_endpoint_mute(mute: bool) -> bool {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
        };
        use windows::Win32::System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return false;
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return false;
            };
            let Ok(ep_vol): Result<IAudioEndpointVolume, _> = device.Activate(CLSCTX_ALL, None)
            else {
                return false;
            };
            ep_vol.SetMute(mute, std::ptr::null()).is_ok()
        }
    }

    pub fn latest_capture_seq() -> u32 {
        WIN_CAPTURE_SEQ.load(Ordering::Relaxed)
    }

    pub fn latest_h264_seq() -> u32 {
        0
    }

    fn ensure_win_timer_1ms_once() {
        static TIMER_INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let _ = TIMER_INIT.get_or_init(|| unsafe {
            let _ = timeBeginPeriod(1);
        });
    }

    fn try_capture_monitor_dxgi(
        monitor: &DesktopMonitorInfo,
        allow_cross_adapter_idd: bool,
    ) -> DxgiCaptureOutcome {
        let lock = WIN_DXGI_CACHE.get_or_init(|| {
            std::sync::Mutex::new(WinDxgiState {
                duplicator: None,
                last_init_fail: None,
                loss_streak: 0,
                loss_monitor_id: String::new(),
                prefer_wgc_monitor_id: None,
            })
        });
        let Ok(mut state) = lock.lock() else {
            return DxgiCaptureOutcome::FallbackGdi;
        };
        if !allow_cross_adapter_idd
            && (monitor.is_virtual
                || state.prefer_wgc_monitor_id.as_deref() == Some(monitor.id.as_str()))
        {
            state.duplicator = None;
            return DxgiCaptureOutcome::FallbackGdi;
        }
        let needs_init = match state.duplicator.as_ref() {
            Some(d) => !d.matches_monitor(monitor),
            None => true,
        };
        if needs_init {
            if let Some(gdi_lock) = WIN_GDI_CACHE.get()
                && let Ok(mut gdi) = gdi_lock.lock()
            {
                gdi.has_hash = false;
            }
            if state
                .last_init_fail
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
            {
                return DxgiCaptureOutcome::FallbackGdi;
            }
            state.duplicator = WinDxgiDuplicator::try_create(monitor, allow_cross_adapter_idd);
            if state.duplicator.is_none() {
                state.last_init_fail = Some(std::time::Instant::now());
                if !allow_cross_adapter_idd {
                    // Render-less IddCx virtual display (e.g. GameViewer / USBMMIDD / Parsec VDD):
                    // pin this monitor to WGC (`SetIsCursorCaptureEnabled(false)`) so we never
                    // retry DXGI every 2s or composite the Windows cursor into the video stream!
                    state.prefer_wgc_monitor_id = Some(monitor.id.clone());
                }
                return DxgiCaptureOutcome::FallbackGdi;
            }
            state.last_init_fail = None;
        }
        let Some(ref mut dup) = state.duplicator else {
            return DxgiCaptureOutcome::FallbackGdi;
        };
        let (outcome, lost) = dup.capture_rgba();
        if lost {
            state.duplicator = None;
            state.last_init_fail = Some(std::time::Instant::now());
            if state.loss_monitor_id == monitor.id {
                state.loss_streak = state.loss_streak.saturating_add(1);
            } else {
                state.loss_monitor_id = monitor.id.clone();
                state.loss_streak = 1;
            }
            if !allow_cross_adapter_idd && state.loss_streak >= 2 {
                state.prefer_wgc_monitor_id = Some(monitor.id.clone());
            }
        }
        outcome
    }

    /// Captures a monitor using **DXGI Desktop Duplication** (`<1ms` GPU capture, up to 144fps,
    /// zero CPU/bandwidth on static screens via `DXGI_ERROR_WAIT_TIMEOUT`) for physical GPU outputs,
    /// pinning **Windows Graphics Capture (`WGC`, `SetIsCursorCaptureEnabled(false)`)** on IddCx
    /// indirect virtual displays or hybrid GPUs, and falling back to cached GDI DIB only when needed.
    pub fn capture_monitor_rgba_now(monitor: &DesktopMonitorInfo) -> Option<(u32, u32, u32, Vec<u8>)> {
        ensure_win_timer_1ms_once();
        enter_per_monitor_dpi_v2_thread();
        if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
            let secure_now = is_secure_desktop_active();
            let was_secure = WIN_WAS_SECURE_DESKTOP.swap(secure_now, Ordering::SeqCst);
            if secure_now != was_secure {
                reset_win_capture_caches();
            }
            if secure_now {
                match crate::win_service::uac_bridge_capture_monitor(monitor, !was_secure) {
                    Some(UacHelperCaptureOutcome::Frame(w, h, rgba)) => {
                        let seq = WIN_CAPTURE_SEQ
                            .fetch_add(1, Ordering::Relaxed)
                            .wrapping_add(1)
                            .max(1);
                        return Some((w, h, seq, rgba));
                    }
                    Some(UacHelperCaptureOutcome::Unchanged) => return None,
                    _ => {
                        crate::win_service::nudge_ensure_uac_service_async();
                        return None;
                    }
                }
            }
        }
        let (_, desktop_switched) = sync_calling_thread_to_input_desktop();
        if desktop_switched {
            reset_win_capture_caches();
        }
        match try_capture_monitor_dxgi(monitor, false) {
            DxgiCaptureOutcome::Frame(w, h, rgba) => {
                let seq = WIN_CAPTURE_SEQ
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1)
                    .max(1);
                return Some((w, h, seq, rgba));
            }
            DxgiCaptureOutcome::Unchanged => {
                if WIN_CAPTURE_SEQ.load(Ordering::Relaxed) > 0 {
                    return None;
                }
                // First frame right after connect before DWM repaints: grab 1 initial snapshot via GDI.
            }
            DxgiCaptureOutcome::FallbackGdi => {
                let mut wgc_supported = false;
                if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) && monitor.native_id != 0 {
                    match try_capture_monitor_wgc(monitor) {
                        DxgiCaptureOutcome::Frame(w, h, rgba) => {
                            let seq = WIN_CAPTURE_SEQ
                                .fetch_add(1, Ordering::Relaxed)
                                .wrapping_add(1)
                                .max(1);
                            return Some((w, h, seq, rgba));
                        }
                        DxgiCaptureOutcome::Unchanged => {
                            wgc_supported = true;
                            if WIN_CAPTURE_SEQ.load(Ordering::Relaxed) > 0 {
                                return None;
                            }
                        }
                        DxgiCaptureOutcome::FallbackGdi => {}
                    }
                }
                // Pre-1903 Windows without WGC on an indirect display: allow cross-adapter DXGI fallback
                if !wgc_supported
                    && WIN_WGC_CACHE
                        .get()
                        .and_then(|lk| lk.lock().ok())
                        .is_some_and(|st| st.capturer.is_none() && st.last_init_fail.is_some())
                {
                    match try_capture_monitor_dxgi(monitor, true) {
                        DxgiCaptureOutcome::Frame(w, h, rgba) => {
                            let seq = WIN_CAPTURE_SEQ
                                .fetch_add(1, Ordering::Relaxed)
                                .wrapping_add(1)
                                .max(1);
                            return Some((w, h, seq, rgba));
                        }
                        DxgiCaptureOutcome::Unchanged => {
                            if WIN_CAPTURE_SEQ.load(Ordering::Relaxed) > 0 {
                                return None;
                            }
                        }
                        DxgiCaptureOutcome::FallbackGdi => {}
                    }
                }
            }
        }

        let w = monitor.width.clamp(320, 3840) as i32;
        let h = monitor.height.clamp(240, 2160) as i32;
        let cache_lock = WIN_GDI_CACHE.get_or_init(|| std::sync::Mutex::new(WinGdiCaptureCache::empty()));
        let mut cache = cache_lock.lock().ok()?;
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                return None;
            }
            if !cache.ensure_surface(screen_dc, w, h) {
                ReleaseDC(ptr::null_mut(), screen_dc);
                return None;
            }
            // Note: Omit `CAPTUREBLT` on Win10/11 DWM — `SRCCOPY` already captures layered windows
            // cleanly whereas `CAPTUREBLT` stalls DWM composition for 15–35ms and flickers the cursor!
            let _ = CAPTUREBLT;
            let blt_ok = BitBlt(
                cache.mem_dc,
                0,
                0,
                w,
                h,
                screen_dc,
                monitor.origin_x,
                monitor.origin_y,
                SRCCOPY,
            );
            ReleaseDC(ptr::null_mut(), screen_dc);
            if blt_ok == 0 {
                return None;
            }
            let total = (w as usize) * (h as usize) * 4;
            let src = std::slice::from_raw_parts(cache.bits as *const u8, total);
            let hash = super::fast_hash_frame_u64(src);
            if cache.has_hash && cache.last_hash == hash && WIN_CAPTURE_SEQ.load(Ordering::Relaxed) > 0 {
                return None;
            }
            cache.last_hash = hash;
            cache.has_hash = true;
            let mut rgba = take_pooled_rgba_vec(total);
            super::bgra_to_rgba_u32(src, &mut rgba);
            log_win_capture_tier_once(3, &format!("windows capture active tier=GDI out={w}x{h}"));
            let seq = WIN_CAPTURE_SEQ
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1)
                .max(1);
            Some((w as u32, h as u32, seq, rgba))
        }
    }

    pub fn take_captured_rgba(_since_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
        let mon = list_monitors().into_iter().next()?;
        capture_monitor_rgba_now(&mon)
    }

    static WIN_SECURE_DESK_CACHE_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static WIN_SECURE_DESK_CACHE_VAL: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn is_secure_desktop_active_cached() -> bool {
        let now_ms = win_monotonic_ms();
        let prev_ms = WIN_SECURE_DESK_CACHE_MS.load(Ordering::Relaxed);
        if prev_ms > 0 && now_ms.saturating_sub(prev_ms) < 120 {
            return WIN_SECURE_DESK_CACHE_VAL.load(Ordering::Relaxed);
        }
        let active = is_secure_desktop_active();
        WIN_SECURE_DESK_CACHE_VAL.store(active, Ordering::Relaxed);
        WIN_SECURE_DESK_CACHE_MS.store(now_ms, Ordering::Relaxed);
        active
    }

    fn send_inputs(inputs: &[INPUT]) {
        if inputs.is_empty() {
            return;
        }
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            );
        }
    }

    pub fn dispatch_input(
        monitor: &DesktopMonitorInfo,
        state: &mut DesktopInputState,
        packet: &KrpInputPacket,
    ) -> Result<(), String> {
        enter_per_monitor_dpi_v2_thread();
        if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
            if is_secure_desktop_active_cached() {
                WIN_WAS_SECURE_DESKTOP.store(true, Ordering::SeqCst);
                state.last_buttons = 0;
                if !crate::win_service::uac_bridge_dispatch_input(monitor, packet) {
                    crate::win_service::nudge_ensure_uac_service_async();
                }
                return Ok(());
            } else if WIN_WAS_SECURE_DESKTOP.swap(false, Ordering::SeqCst) {
                reset_win_capture_caches();
                state.last_buttons = 0;
            }
        }
        match packet {
            KrpInputPacket::PointerMouse {
                relative,
                buttons,
                x_or_dx,
                y_or_dy,
            } => {
                let mut flags = 0u32;
                let (dx, dy) = if *relative {
                    flags |= MOUSEEVENTF_MOVE;
                    (*x_or_dx, *y_or_dy)
                } else {
                    let (gx, gy) = if monitor.native_id != 0 {
                        let mut mi: MONITORINFOEXW = unsafe { zeroed() };
                        mi.cb_size = size_of::<MONITORINFOEXW>() as u32;
                        let hmon = monitor.native_id as usize as *mut c_void;
                        if unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0 {
                            let mw = (mi.rc_monitor.right - mi.rc_monitor.left).max(1) as f64;
                            let mh = (mi.rc_monitor.bottom - mi.rc_monitor.top).max(1) as f64;
                            let nx = (*x_or_dx).clamp(0, 65_535) as f64 / 65_535.0;
                            let ny = (*y_or_dy).clamp(0, 65_535) as f64 / 65_535.0;
                            (
                                (mi.rc_monitor.left as f64) + nx * (mw - 1.0).max(0.0),
                                (mi.rc_monitor.top as f64) + ny * (mh - 1.0).max(0.0),
                            )
                        } else {
                            map_pointer_to_monitor(monitor, *x_or_dx, *y_or_dy)
                        }
                    } else {
                        map_pointer_to_monitor(monitor, *x_or_dx, *y_or_dy)
                    };
                    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) } as f64;
                    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) } as f64;
                    let vw = (unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }).max(1) as f64;
                    let vh = (unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }).max(1) as f64;
                    // Pixel-center mapping ensures rightmost/bottommost pixels reach 65535 accurately
                    let ax = (((gx - vx + 0.5) * 65_536.0) / vw).floor().clamp(0.0, 65_535.0) as i32;
                    let ay = (((gy - vy + 0.5) * 65_536.0) / vh).floor().clamp(0.0, 65_535.0) as i32;
                    flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
                    (ax, ay)
                };
                let prev = state.last_buttons;
                let cur = *buttons;
                let changed = prev ^ cur;
                if (changed & 0x01) != 0 {
                    flags |= if (cur & 0x01) != 0 {
                        MOUSEEVENTF_LEFTDOWN
                    } else {
                        MOUSEEVENTF_LEFTUP
                    };
                }
                if (changed & 0x02) != 0 {
                    flags |= if (cur & 0x02) != 0 {
                        MOUSEEVENTF_RIGHTDOWN
                    } else {
                        MOUSEEVENTF_RIGHTUP
                    };
                }
                if (changed & 0x04) != 0 {
                    flags |= if (cur & 0x04) != 0 {
                        MOUSEEVENTF_MIDDLEDOWN
                    } else {
                        MOUSEEVENTF_MIDDLEUP
                    };
                }
                state.last_buttons = cur;
                let mut batch = vec![INPUT {
                    r#type: INPUT_MOUSE,
                    u: INPUT_UNION {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouse_data: 0,
                            dw_flags: flags,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                }];
                const MOUSEEVENTF_XDOWN: u32 = 0x0080;
                const MOUSEEVENTF_XUP: u32 = 0x0100;
                if (changed & 0x08) != 0 {
                    batch.push(INPUT {
                        r#type: INPUT_MOUSE,
                        u: INPUT_UNION {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouse_data: 1, // XBUTTON1 (Back)
                                dw_flags: if (cur & 0x08) != 0 { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP },
                                time: 0,
                                dw_extra_info: 0,
                            },
                        },
                    });
                }
                if (changed & 0x10) != 0 {
                    batch.push(INPUT {
                        r#type: INPUT_MOUSE,
                        u: INPUT_UNION {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouse_data: 2, // XBUTTON2 (Forward)
                                dw_flags: if (cur & 0x10) != 0 { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP },
                                time: 0,
                                dw_extra_info: 0,
                            },
                        },
                    });
                }
                send_inputs(&batch);
            }
            KrpInputPacket::Multitouch { normalized, slots } => {
                if let Some(slot) = slots.first() {
                    let (nx, ny) = if *normalized {
                        (slot.x as i32, slot.y as i32)
                    } else {
                        (
                            ((slot.x as u64 * 65_535) / u64::from(monitor.width.max(1))) as i32,
                            ((slot.y as u64 * 65_535) / u64::from(monitor.height.max(1))) as i32,
                        )
                    };
                    let buttons = if slot.tracking_id < 0 || slot.pressure == 0 {
                        0u8
                    } else {
                        0x01u8
                    };
                    let synthetic = KrpInputPacket::PointerMouse {
                        relative: false,
                        buttons,
                        x_or_dx: nx,
                        y_or_dy: ny,
                    };
                    return dispatch_input(monitor, state, &synthetic);
                }
            }
            KrpInputPacket::WheelScroll { line_units, dx, dy } => {
                let scale = if *line_units { 120.0 } else { 3.0 };
                let mut batch = Vec::new();
                if dy.abs() > 0.01 {
                    batch.push(INPUT {
                        r#type: INPUT_MOUSE,
                        u: INPUT_UNION {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouse_data: (dy * scale).round() as i32 as u32,
                                dw_flags: MOUSEEVENTF_WHEEL,
                                time: 0,
                                dw_extra_info: 0,
                            },
                        },
                    });
                }
                if dx.abs() > 0.01 {
                    batch.push(INPUT {
                        r#type: INPUT_MOUSE,
                        u: INPUT_UNION {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouse_data: (dx * scale).round() as i32 as u32,
                                dw_flags: MOUSEEVENTF_HWHEEL,
                                time: 0,
                                dw_extra_info: 0,
                            },
                        },
                    });
                }
                send_inputs(&batch);
            }
            KrpInputPacket::HidKey {
                usb_hid_usage,
                pressed,
                ..
            } => {
                if let Some(vk) = hid_usage_to_windows_vk(*usb_hid_usage) {
                    send_inputs(&[make_vk_input(vk, *usb_hid_usage, *pressed)]);
                }
            }
            KrpInputPacket::TextCommit(text) => {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                let mut batch = Vec::new();
                for ch in normalized.chars() {
                    if ch == '\n' {
                        batch.push(make_vk_input(0x0D, 0x28, true)); // VK_RETURN
                        batch.push(make_vk_input(0x0D, 0x28, false));
                        continue;
                    }
                    if ch == '\t' {
                        batch.push(make_vk_input(0x09, 0x2B, true)); // VK_TAB
                        batch.push(make_vk_input(0x09, 0x2B, false));
                        continue;
                    }
                    let mut u16_buf = [0u16; 2];
                    for u in ch.encode_utf16(&mut u16_buf).iter().copied() {
                        batch.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            u: INPUT_UNION {
                                ki: KEYBDINPUT {
                                    w_vk: 0,
                                    w_scan: u,
                                    dw_flags: KEYEVENTF_UNICODE,
                                    time: 0,
                                    dw_extra_info: 0,
                                },
                            },
                        });
                        batch.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            u: INPUT_UNION {
                                ki: KEYBDINPUT {
                                    w_vk: 0,
                                    w_scan: u,
                                    dw_flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                                    time: 0,
                                    dw_extra_info: 0,
                                },
                            },
                        });
                    }
                }
                send_inputs(&batch);
            }
            KrpInputPacket::NavAction(NavActionCode::LockScreen) => {
                unsafe {
                    LockWorkStation();
                }
            }
            KrpInputPacket::NavAction(NavActionCode::Back) => {
                send_vk_tap(0x1B); // VK_ESCAPE
            }
            _ => {}
        }
        Ok(())
    }

    fn make_vk_input(vk: u16, hid_usage: u16, pressed: bool) -> INPUT {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), 0) } as u16;
        let mut flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
        if super::is_windows_extended_vk(vk, hid_usage) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            u: INPUT_UNION {
                ki: KEYBDINPUT {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn send_vk_tap(vk: u16) {
        send_inputs(&[make_vk_input(vk, 0, true), make_vk_input(vk, 0, false)]);
    }

    fn send_vk_chord(vks: &[u16]) {
        let mut batch = Vec::with_capacity(vks.len() * 2);
        for &vk in vks {
            batch.push(make_vk_input(vk, 0, true));
        }
        for &vk in vks.iter().rev() {
            batch.push(make_vk_input(vk, 0, false));
        }
        send_inputs(&batch);
    }

    static WIN_STD_CURSORS: std::sync::OnceLock<[(usize, CursorShapeKind); 10]> =
        std::sync::OnceLock::new();
    static WIN_LAST_CURSOR_CACHE: std::sync::OnceLock<
        std::sync::Mutex<(usize, u32, CursorShapeSync)>,
    > = std::sync::OnceLock::new();

    pub fn current_cursor_shape() -> CursorShapeSync {
        unsafe {
            let mut ci = CURSORINFO {
                cb_size: size_of::<CURSORINFO>() as u32,
                flags: 0,
                h_cursor: ptr::null_mut(),
                pt_screen_pos: POINT { x: 0, y: 0 },
            };
            if GetCursorInfo(&mut ci) == 0 {
                return CursorShapeSync::default();
            }
            if (ci.flags & 0x0000_0001) == 0 {
                return CursorShapeSync {
                    shape: CursorShapeKind::Hidden,
                    visible: false,
                    hot_x: 0,
                    hot_y: 0,
                };
            }
            let hc = ci.h_cursor;
            let hc_key = hc as usize;
            let cache =
                WIN_LAST_CURSOR_CACHE.get_or_init(|| std::sync::Mutex::new((0, 0, CursorShapeSync::default())));
            if let Ok(g) = cache.lock()
                && g.0 == hc_key
                && g.1 == ci.flags
                && hc_key != 0
            {
                return g.2;
            }
            let std_table = WIN_STD_CURSORS.get_or_init(|| {
                [
                    (LoadCursorW(ptr::null_mut(), 32649) as usize, CursorShapeKind::Pointer),
                    (LoadCursorW(ptr::null_mut(), 32513) as usize, CursorShapeKind::Text),
                    (LoadCursorW(ptr::null_mut(), 32515) as usize, CursorShapeKind::Crosshair),
                    (LoadCursorW(ptr::null_mut(), 32644) as usize, CursorShapeKind::EwResize),
                    (LoadCursorW(ptr::null_mut(), 32645) as usize, CursorShapeKind::NsResize),
                    (LoadCursorW(ptr::null_mut(), 32642) as usize, CursorShapeKind::NwseResize),
                    (LoadCursorW(ptr::null_mut(), 32643) as usize, CursorShapeKind::NeswResize),
                    (LoadCursorW(ptr::null_mut(), 32648) as usize, CursorShapeKind::NotAllowed),
                    (LoadCursorW(ptr::null_mut(), 32514) as usize, CursorShapeKind::Wait),
                    (LoadCursorW(ptr::null_mut(), 32650) as usize, CursorShapeKind::Wait),
                ]
            });
            let (hx, hy) = cursor_hotspot_win32(hc);
            let shape = std_table
                .iter()
                .find_map(|&(k, s)| (k != 0 && k == hc_key).then_some(s))
                .unwrap_or(CursorShapeKind::Default);
            let resolved = CursorShapeSync {
                shape,
                visible: true,
                hot_x: hx.clamp(0, 255) as u16,
                hot_y: hy.clamp(0, 255) as u16,
            };
            if let Ok(mut g) = cache.lock() {
                *g = (hc_key, ci.flags, resolved);
            }
            resolved
        }
    }

    pub fn send_key_combo(combo: &str) -> Result<String, String> {
        if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
            && (combo.trim().eq_ignore_ascii_case("ctrl_alt_del") || is_secure_desktop_active())
            && let Some(res) = crate::win_service::uac_bridge_send_key_combo(combo)
        {
            return res;
        }
        match combo.trim().to_ascii_lowercase().as_str() {
            "lock_screen" | "win_l" => {
                unsafe {
                    LockWorkStation();
                }
                Ok("locked Windows workstation".into())
            }
            "alt_tab" | "cmd_tab" => {
                send_vk_chord(&[0x12, 0x09]); // Alt+Tab
                Ok("sent Alt+Tab".into())
            }
            "mission_control" | "win_tab" => {
                send_vk_chord(&[0x5B, 0x09]); // Win+Tab (Windows Task View)
                Ok("sent Win+Tab".into())
            }
            "win_d" | "show_desktop" => {
                send_vk_chord(&[0x5B, 0x44]); // Win+D
                Ok("sent Win+D".into())
            }
            "ctrl_alt_del" => {
                unsafe {
                    let sas_dll = wide_z("sas.dll");
                    let hmod = LoadLibraryW(sas_dll.as_ptr());
                    if !hmod.is_null() {
                        let proc = GetProcAddress(hmod, c"SendSAS".as_ptr());
                        if !proc.is_null() {
                            let send_sas: unsafe extern "system" fn(i32) =
                                std::mem::transmute(proc);
                            send_sas(0);
                            return Ok("sent Windows Secure Attention Sequence (Ctrl+Alt+Del)".into());
                        }
                    }
                }
                send_vk_chord(&[0x11, 0x10, 0x1B]);
                Ok("sent Ctrl+Shift+Esc fallback".into())
            }
            "task_manager" | "force_quit" => {
                send_vk_chord(&[0x11, 0x10, 0x1B]); // Ctrl+Shift+Esc
                Ok("sent Ctrl+Shift+Esc (Task Manager)".into())
            }
            "cmd_space" | "spotlight" | "start_menu" => {
                send_vk_tap(0x5B); // LWIN
                Ok("sent Windows Start".into())
            }
            "ctrl_c" | "cmd_c" | "copy" => {
                send_vk_chord(&[0x11, 0x43]);
                Ok("sent Ctrl+C".into())
            }
            "ctrl_x" | "cmd_x" | "cut" => {
                send_vk_chord(&[0x11, 0x58]);
                Ok("sent Ctrl+X".into())
            }
            "ctrl_v" | "cmd_v" | "paste" => {
                send_vk_chord(&[0x11, 0x56]);
                Ok("sent Ctrl+V".into())
            }
            "ctrl_a" | "cmd_a" | "select_all" => {
                send_vk_chord(&[0x11, 0x41]);
                Ok("sent Ctrl+A".into())
            }
            "ctrl_z" | "cmd_z" | "undo" => {
                send_vk_chord(&[0x11, 0x5A]);
                Ok("sent Ctrl+Z".into())
            }
            "ctrl_y" | "cmd_shift_z" | "redo" => {
                send_vk_chord(&[0x11, 0x59]);
                Ok("sent Ctrl+Y".into())
            }
            "ctrl_s" | "cmd_s" | "save" => {
                send_vk_chord(&[0x11, 0x53]);
                Ok("sent Ctrl+S".into())
            }
            "ctrl_f" | "cmd_f" | "find" => {
                send_vk_chord(&[0x11, 0x46]);
                Ok("sent Ctrl+F".into())
            }
            "close_window" | "cmd_w" | "alt_f4" => {
                send_vk_chord(&[0x12, 0x73]); // Alt+F4
                Ok("sent Alt+F4".into())
            }
            "minimize_window" | "cmd_m" => {
                send_vk_chord(&[0x5B, 0x28]); // Win+Down
                Ok("sent Win+Down".into())
            }
            "screenshot" => {
                send_vk_chord(&[0x5B, 0x10, 0x53]); // Win+Shift+S
                Ok("sent Win+Shift+S".into())
            }
            "host_mute_on" => {
                if !set_windows_endpoint_mute(true) {
                    send_vk_tap(0xAD);
                }
                Ok("muted Windows host output".into())
            }
            "host_mute_off" => {
                if !set_windows_endpoint_mute(false) {
                    send_vk_tap(0xAD);
                }
                Ok("unmuted Windows host output".into())
            }
            "wake_screen" => {
                send_vk_tap(0x10); // benign Shift tap wakes display
                Ok("woke Windows display".into())
            }
            other => Err(format!("unsupported Windows key combo '{other}'")),
        }
    }

    fn open_clipboard_with_retry() -> bool {
        for attempt in 0..5 {
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return true;
            }
            if attempt < 4 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        false
    }

    pub fn get_clipboard() -> Result<String, String> {
        unsafe {
            if !open_clipboard_with_retry() {
                return Ok(String::new());
            }
            let h = GetClipboardData(CF_UNICODETEXT);
            let mut out = String::new();
            if !h.is_null() {
                let ptr_u16 = GlobalLock(h) as *const u16;
                if !ptr_u16.is_null() {
                    let mut len = 0usize;
                    while *ptr_u16.add(len) != 0 && len < 1_048_576 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr_u16, len);
                    out = String::from_utf16_lossy(slice);
                    GlobalUnlock(h);
                }
            }
            CloseClipboard();
            Ok(out)
        }
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct WNDCLASSEXW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct WINMSG {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: POINT,
    }

    pub fn set_clipboard(text: &str) -> Result<(), String> {
        let mut utf16: Vec<u16> = text.encode_utf16().collect();
        utf16.push(0);
        let bytes = utf16.len() * 2;
        unsafe {
            if !open_clipboard_with_retry() {
                return Err("OpenClipboard failed".into());
            }
            EmptyClipboard();
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if !h.is_null() {
                let dst = GlobalLock(h) as *mut u16;
                if !dst.is_null() {
                    ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
                    GlobalUnlock(h);
                    if SetClipboardData(CF_UNICODETEXT, h).is_null() {
                        GlobalFree(h);
                    }
                } else {
                    GlobalFree(h);
                }
            }
            CloseClipboard();
        }
        Ok(())
    }

    static WIN_BLACKOUT_WANTED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static WIN_BLACKOUT_THREAD_RUNNING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    extern "system" fn blackout_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Windows 10 (2004+) / Windows 11 Privacy Screen Blackout:
    /// Spawns a topmost click-through (`WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT |
    /// WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) solid `#000000` curtain across the entire virtual
    /// desktop (`SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN`) with `WDA_EXCLUDEFROMCAPTURE (0x11)` so
    /// physical monitors turn pitch-black while DXGI/BitBlt screen capture and `SendInput`
    /// continue operating on the real desktop windows underneath!
    pub fn set_privacy_blackout(enabled: bool) {
        if cfg!(test) {
            return;
        }
        WIN_BLACKOUT_WANTED.store(enabled, Ordering::SeqCst);
        if !enabled {
            return;
        }
        if WIN_BLACKOUT_THREAD_RUNNING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        std::thread::spawn(|| {
            unsafe {
                let h_inst = GetModuleHandleW(ptr::null());
                let class_name: Vec<u16> = "KuKuPrivacyCurtainWnd\0".encode_utf16().collect();
                let title: Vec<u16> = "KuKuPrivacyCurtain\0".encode_utf16().collect();
                let black_brush = CreateSolidBrush(0x0000_0000);
                let wc = WNDCLASSEXW {
                    cb_size: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: blackout_wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: h_inst,
                    h_icon: ptr::null_mut(),
                    h_cursor: ptr::null_mut(),
                    hbr_background: black_brush,
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: class_name.as_ptr(),
                    h_icon_sm: ptr::null_mut(),
                };
                let _ = RegisterClassExW(&wc);

                let mut vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let mut vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let mut vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
                let mut vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(480);

                const WS_POPUP: u32 = 0x8000_0000;
                const WS_VISIBLE: u32 = 0x1000_0000;
                const WS_EX_TOPMOST: u32 = 0x0000_0008;
                const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
                const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
                const WS_EX_LAYERED: u32 = 0x0008_0000;
                const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
                const LWA_ALPHA: u32 = 0x0000_0002;
                const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
                const PM_REMOVE: u32 = 0x0001;
                const SWP_NOACTIVATE: u32 = 0x0010;
                const SWP_SHOWWINDOW: u32 = 0x0040;
                let hwnd_topmost = (-1isize) as *mut c_void;

                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    vx,
                    vy,
                    vw,
                    vh,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    h_inst,
                    ptr::null_mut(),
                );
                if hwnd.is_null() {
                    if !black_brush.is_null() {
                        let _ = DeleteObject(black_brush);
                    }
                    WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                    return;
                }
                let _ = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                    // Older pre-2004 build cannot exclude curtain from DXGI/BitBlt capture;
                    // tear down cleanly rather than blinding the remote controller's stream.
                    let _ = DestroyWindow(hwnd);
                    if !black_brush.is_null() {
                        let _ = DeleteObject(black_brush);
                    }
                    WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                    WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                    return;
                }
                let _ = SetWindowPos(
                    hwnd,
                    hwnd_topmost,
                    vx,
                    vy,
                    vw,
                    vh,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );

                let mut msg: WINMSG = zeroed();
                let mut tick: u32 = 0;
                while WIN_BLACKOUT_WANTED.load(Ordering::SeqCst) {
                    while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                    // Local physical emergency failsafe: Ctrl + Alt + Shift + B
                    let ctrl = (GetAsyncKeyState(0x11) as u16 & 0x8000) != 0;
                    let alt = (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0;
                    let shift = (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0;
                    let key_b = (GetAsyncKeyState(0x42) as u16 & 0x8000) != 0;
                    if ctrl && alt && shift && key_b {
                        WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                        break;
                    }
                    tick = tick.wrapping_add(1);
                    if tick.is_multiple_of(20) {
                        let nx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                        let ny = GetSystemMetrics(SM_YVIRTUALSCREEN);
                        let nw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
                        let nh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(480);
                        if nx != vx || ny != vy || nw != vw || nh != vh {
                            vx = nx;
                            vy = ny;
                            vw = nw;
                            vh = nh;
                        }
                        let _ = SetWindowPos(
                            hwnd,
                            hwnd_topmost,
                            vx,
                            vy,
                            vw,
                            vh,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }

                let _ = DestroyWindow(hwnd);
                if !black_brush.is_null() {
                    let _ = DeleteObject(black_brush);
                }
            }
            WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
        });
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::*;

    pub fn list_monitors() -> Vec<DesktopMonitorInfo> {
        Vec::new()
    }

    pub fn init_process_dpi_awareness() {}
    pub fn sync_host_power_keepawake(_listening: bool, _active_controllers: usize) {}

    #[cfg(target_os = "linux")]
    static LINUX_SINGLE_INSTANCE_LOCK: std::sync::OnceLock<std::sync::Mutex<Option<std::fs::File>>> =
        std::sync::OnceLock::new();

    #[cfg(target_os = "linux")]
    pub fn try_acquire_single_instance_or_signal_existing(
        data_dir: &std::path::Path,
        allow_multi: bool,
    ) -> bool {
        if allow_multi {
            return true;
        }
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;

        let _ = std::fs::create_dir_all(data_dir);
        let is_autostart = std::env::args().any(|a| a == "--autostart");
        let lock_path = data_dir.join("kuku-remote-instance.lock");
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
        else {
            return true;
        };
        let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 };
        if !locked {
            if !is_autostart {
                let _ = std::fs::write(data_dir.join("wake.signal"), b"wake");
            }
            return false;
        }
        let store = LINUX_SINGLE_INSTANCE_LOCK.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut g) = store.lock() {
            *g = Some(file);
        }
        true
    }

    #[cfg(not(target_os = "linux"))]
    pub fn try_acquire_single_instance_or_signal_existing(
        _data_dir: &std::path::Path,
        _allow_multi: bool,
    ) -> bool {
        true
    }

    #[cfg(target_os = "linux")]
    pub fn release_single_instance_mutex() {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_UN: i32 = 8;
        if let Some(store) = LINUX_SINGLE_INSTANCE_LOCK.get()
            && let Ok(mut g) = store.lock()
            && let Some(file) = g.take()
        {
            unsafe {
                let _ = flock(file.as_raw_fd(), LOCK_UN);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn release_single_instance_mutex() {}

    pub fn permission_status() -> DesktopPermissionStatus {
        DesktopPermissionStatus {
            supported: false,
            platform: std::env::consts::OS.to_owned(),
            screen_capture_granted: false,
            input_control_granted: false,
            is_elevated: false,
            firewall_ready: false,
        }
    }

    pub fn request_permission(_kind: &str) -> bool {
        false
    }

    pub fn ensure_capture_started(_monitor: &DesktopMonitorInfo, _fps: u32) -> bool {
        false
    }

    pub fn stop_capture() {}

    pub fn set_h264_mode(_enabled: bool) {}
    pub fn set_hevc_mode(_enabled: bool) {}
    pub fn set_h264_bitrate(_bitrate_bps: u32) {}
    pub fn set_max_height(_max_h: u32) {}
    pub fn set_capture_fps(_fps: u32) {}
    pub fn request_h264_keyframe() {}
    pub fn wake_capture(_wake_fps: u32) {}
    pub fn take_captured_video(_after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
        None
    }
    pub fn take_captured_h264(_after_seq: u32) -> Option<(u32, u32, u32, bool, Vec<u8>)> {
        None
    }

    pub fn take_captured_audio(_after_seq: u32) -> Option<(u32, std::sync::Arc<Vec<u8>>)> {
        None
    }

    pub fn latest_capture_seq() -> u32 {
        0
    }

    pub fn latest_h264_seq() -> u32 {
        0
    }

    pub fn take_captured_rgba(_since_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
        None
    }

    pub fn dispatch_input(
        _monitor: &DesktopMonitorInfo,
        _state: &mut DesktopInputState,
        _packet: &KrpInputPacket,
    ) -> Result<(), String> {
        Err("CAPABILITY_UNSUPPORTED: Linux desktop GUI input injection unavailable; use Remote Terminal".into())
    }

    pub fn get_clipboard() -> Result<String, String> {
        #[cfg(target_os = "linux")]
        {
            let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                &[
                    ("wl-paste", &["--no-newline"]),
                    ("xclip", &["-selection", "clipboard", "-o"]),
                    ("xsel", &["--clipboard", "--output"]),
                ]
            } else {
                &[
                    ("xclip", &["-selection", "clipboard", "-o"]),
                    ("xsel", &["--clipboard", "--output"]),
                    ("wl-paste", &["--no-newline"]),
                ]
            };
            for &(bin, args) in candidates {
                if let Ok(out) = std::process::Command::new(bin).args(args).output()
                    && out.status.success()
                {
                    return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
                }
            }
            Err("CAPABILITY_UNSUPPORTED: install wl-clipboard or xclip to read Linux clipboard".into())
        }
        #[cfg(not(target_os = "linux"))]
        Ok(String::new())
    }

    pub fn set_clipboard(text: &str) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            use std::process::Stdio;
            let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                &[
                    ("wl-copy", &[]),
                    ("xclip", &["-selection", "clipboard", "-i"]),
                    ("xsel", &["--clipboard", "--input"]),
                ]
            } else {
                &[
                    ("xclip", &["-selection", "clipboard", "-i"]),
                    ("xsel", &["--clipboard", "--input"]),
                    ("wl-copy", &[]),
                ]
            };
            for &(bin, args) in candidates {
                if let Ok(mut child) = std::process::Command::new(bin)
                    .args(args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    if child.wait().is_ok_and(|s| s.success()) {
                        return Ok(());
                    }
                }
            }
            Err("CAPABILITY_UNSUPPORTED: install wl-clipboard or xclip to write Linux clipboard".into())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = text;
            Ok(())
        }
    }

    pub fn current_cursor_shape() -> CursorShapeSync {
        CursorShapeSync::default()
    }

    pub fn send_key_combo(_combo: &str) -> Result<String, String> {
        Err("desktop_key_combo_unsupported".into())
    }

    static LINUX_SAVED_MODES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (u32, u32)>>,
    > = std::sync::OnceLock::new();

    #[allow(clippy::type_complexity)]
    fn query_xrandr_output_modes(
        monitor: &DesktopMonitorInfo,
    ) -> Option<(String, (u32, u32), Vec<(u32, u32)>)> {
        let out = std::process::Command::new("xrandr").arg("--query").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut parsed: Vec<(String, bool, (u32, u32), Vec<(u32, u32)>)> = Vec::new();
        let mut cur_name: Option<String> = None;
        let mut cur_primary = false;
        let mut cur_active: (u32, u32) = (0, 0);
        let mut cur_modes: Vec<(u32, u32)> = Vec::new();

        for line in txt.lines() {
            if !line.starts_with(' ') && !line.starts_with('\t') {
                if let Some(name) = cur_name.take() {
                    parsed.push((name, cur_primary, cur_active, std::mem::take(&mut cur_modes)));
                }
                if line.contains(" connected") {
                    let mut it = line.split_whitespace();
                    if let Some(name) = it.next() {
                        cur_name = Some(name.to_owned());
                        cur_primary = line.contains(" primary ");
                        cur_active = (0, 0);
                    }
                }
            } else if cur_name.is_some() {
                let trimmed = line.trim();
                if let Some(res_tok) = trimmed.split_whitespace().next()
                    && let Some((ws, hs)) = res_tok.split_once('x')
                    && let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>())
                {
                    if trimmed.contains('*') {
                        cur_active = (w, h);
                    }
                    if w >= 800 && h >= 600 && !cur_modes.contains(&(w, h)) {
                        cur_modes.push((w, h));
                    }
                }
            }
        }
        if let Some(name) = cur_name.take() {
            parsed.push((name, cur_primary, cur_active, cur_modes));
        }
        if parsed.is_empty() {
            return None;
        }
        let selected = parsed
            .iter()
            .find(|(_, _, active, _)| *active == (monitor.width, monitor.height))
            .or_else(|| parsed.iter().find(|(_, is_pri, _, _)| *is_pri))
            .or_else(|| parsed.first())?;
        let active = if selected.2.0 >= 320 && selected.2.1 >= 240 {
            selected.2
        } else {
            (monitor.width, monitor.height)
        };
        Some((selected.0.clone(), active, selected.3.clone()))
    }

    #[allow(clippy::type_complexity)]
    pub fn list_monitor_display_modes(
        monitor: &DesktopMonitorInfo,
    ) -> Result<((u32, u32), (u32, u32), Vec<kuku_proto::DisplayResolutionOption>), String> {
        let Some((out_name, cur, mut unique)) = query_xrandr_output_modes(monitor) else {
            let cur = (monitor.width, monitor.height);
            return Ok((
                cur,
                cur,
                vec![kuku_proto::DisplayResolutionOption {
                    width: cur.0,
                    height: cur.1,
                    is_native: true,
                }],
            ));
        };
        let orig = LINUX_SAVED_MODES
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .ok()
            .and_then(|g| g.get(&out_name).copied())
            .unwrap_or(cur);
        if !unique.contains(&orig) {
            unique.push(orig);
        }
        if !unique.contains(&cur) {
            unique.push(cur);
        }
        unique.sort_by(|a, b| (b.0 as u64 * b.1 as u64).cmp(&(a.0 as u64 * a.1 as u64)));
        let modes = unique
            .into_iter()
            .take(40)
            .map(|(w, h)| kuku_proto::DisplayResolutionOption {
                width: w,
                height: h,
                is_native: (w, h) == orig,
            })
            .collect();
        Ok((cur, orig, modes))
    }

    pub fn set_monitor_display_resolution(
        monitor: &DesktopMonitorInfo,
        width: u32,
        height: u32,
    ) -> Result<(u32, u32), String> {
        let Some((out_name, cur, modes)) = query_xrandr_output_modes(monitor) else {
            return Err("当前系统暂不支持远程切换物理屏幕分辨率".into());
        };
        let saved_lock =
            LINUX_SAVED_MODES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        if width == 0 || height == 0 {
            let saved = saved_lock
                .lock()
                .ok()
                .and_then(|mut g| g.remove(&out_name))
                .unwrap_or(cur);
            let mode_arg = format!("{}x{}", saved.0, saved.1);
            let status = std::process::Command::new("xrandr")
                .args(["--output", &out_name, "--mode", &mode_arg])
                .status()
                .map_err(|e| format!("xrandr 恢复分辨率失败: {e}"))?;
            if !status.success() {
                return Err(format!("xrandr 恢复分辨率 {mode_arg} 失败"));
            }
            return Ok(saved);
        }

        if let Ok(mut g) = saved_lock.lock() {
            g.entry(out_name.clone()).or_insert(cur);
        }

        let (chosen_w, chosen_h) = if modes.contains(&(width, height)) {
            (width, height)
        } else if let Some(&(bw, bh)) = modes.iter().min_by(|a, b| {
            let pa = super::score_display_mode_fit(width, height, a.0, a.1);
            let pb = super::score_display_mode_fit(width, height, b.0, b.1);
            pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
        }) {
            (bw, bh)
        } else {
            (width, height)
        };

        let mode_arg = format!("{chosen_w}x{chosen_h}");
        let status = std::process::Command::new("xrandr")
            .args(["--output", &out_name, "--mode", &mode_arg])
            .status()
            .map_err(|e| format!("xrandr 切换分辨率失败: {e}"))?;
        if !status.success() {
            return Err(format!("xrandr 不支持切换至 {chosen_w}×{chosen_h}"));
        }
        Ok((chosen_w, chosen_h))
    }

    pub fn restore_all_display_resolutions() {
        if let Some(lock) = LINUX_SAVED_MODES.get()
            && let Ok(mut g) = lock.lock()
        {
            for (out_name, (w, h)) in g.drain() {
                let mode_arg = format!("{w}x{h}");
                let _ = std::process::Command::new("xrandr")
                    .args(["--output", &out_name, "--mode", &mode_arg])
                    .status();
            }
        }
        let _ = remove_virtual_display("all");
    }

    static LINUX_VIRTUAL_OUTPUTS: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> =
        std::sync::OnceLock::new();

    pub fn create_virtual_display(
        width: u32,
        height: u32,
        refresh_rate: u32,
        _hi_dpi: bool,
        _name: Option<&str>,
    ) -> Result<String, String> {
        if list_monitors().is_empty() {
            return Err("CAPABILITY_UNSUPPORTED: Linux desktop screen capture is inactive".into());
        }
        let w = width.clamp(800, 3840);
        let h = height.clamp(600, 2160);
        let hz = refresh_rate.clamp(30, 144);
        let Ok(out) = std::process::Command::new("xrandr").arg("--query").output() else {
            return Err("VIRTUAL_DISPLAY_XRANDR_MISSING: xrandr is unavailable or host is headless".into());
        };
        if !out.status.success() {
            return Err("VIRTUAL_DISPLAY_X11_UNAVAILABLE: unable to query X11 display outputs".into());
        }
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut primary_out: Option<String> = None;
        let mut disconnected_virt: Option<String> = None;
        for line in txt.lines() {
            let trimmed = line.trim();
            if trimmed.contains(" connected") && primary_out.is_none() {
                primary_out = trimmed.split_whitespace().next().map(str::to_owned);
            } else if trimmed.contains(" disconnected")
                && let Some(name) = trimmed.split_whitespace().next() {
                    let up = name.to_ascii_uppercase();
                    if up.starts_with("VIRTUAL") || up.starts_with("DUMMY") || up.starts_with("HEADLESS") {
                        disconnected_virt = Some(name.to_owned());
                        break;
                    }
                }
        }
        let Some(vout) = disconnected_virt else {
            return Err("VIRTUAL_DISPLAY_NO_FREE_OUTPUT: no disconnected VIRTUAL output exposed by X11 driver".into());
        };
        let mode_name = format!("KuKu_{w}x{h}_{hz}");
        if let Ok(cvt) = std::process::Command::new("cvt")
            .args([w.to_string(), h.to_string(), hz.to_string()])
            .output()
        {
            let cvt_txt = String::from_utf8_lossy(&cvt.stdout);
            if let Some(modeline) = cvt_txt.lines().find(|l| l.trim_start().starts_with("Modeline")) {
                let parts: Vec<&str> = modeline.split_whitespace().skip(2).collect();
                if !parts.is_empty() {
                    let mut newmode_args = vec!["--newmode", &mode_name];
                    newmode_args.extend(parts);
                    let _ = std::process::Command::new("xrandr").args(&newmode_args).status();
                }
            }
        }
        let _ = std::process::Command::new("xrandr")
            .args(["--addmode", &vout, &mode_name])
            .status();
        let mut enable_args = vec!["--output".to_owned(), vout.clone(), "--mode".to_owned(), mode_name];
        if let Some(p) = primary_out {
            enable_args.push("--right-of".into());
            enable_args.push(p);
        }
        let ok = std::process::Command::new("xrandr")
            .args(&enable_args)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err(format!("VIRTUAL_DISPLAY_ENABLE_FAILED: failed to enable virtual output {vout}"));
        }
        let store = LINUX_VIRTUAL_OUTPUTS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        let idx = if let Ok(mut g) = store.lock() {
            if !g.contains(&vout) {
                g.push(vout);
            }
            g.len()
        } else {
            1
        };
        Ok(format!("display-{idx}"))
    }

    pub fn remove_virtual_display(_target_id: &str) -> Result<(), String> {
        let outputs = LINUX_VIRTUAL_OUTPUTS
            .get()
            .and_then(|lk| lk.lock().ok())
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        for name in outputs {
            let _ = std::process::Command::new("xrandr")
                .args(["--output", &name, "--off"])
                .status();
        }
        Ok(())
    }

    pub fn query_session_lock_state() -> (bool, bool) {
        if let Ok(out) = std::process::Command::new("loginctl")
            .args(["show-session", "auto", "-p", "LockedHint", "--value"])
            .output()
            && out.status.success() {
                let locked = String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .eq_ignore_ascii_case("yes");
                return (true, locked);
            }
        (true, false)
    }

    pub fn inspect_ui_tree(
        _monitor: &DesktopMonitorInfo,
        _max_depth: u8,
        _max_nodes: u16,
        _clickable_only: bool,
    ) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
        Err("CAPABILITY_UNSUPPORTED: semantic UI tree is not exposed on this desktop environment".into())
    }

    static LINUX_DIMMED_OUTPUTS: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> =
        std::sync::OnceLock::new();

    /// Linux X11 Privacy Screen Blackout via hardware CRTC LUT brightness (`xrandr --brightness 0.0`):
    /// Dims physical connected outputs to pure black while keeping the X11/PipeWire framebuffer
    /// 100% visible to remote capture and mouse/keyboard input completely unaffected.
    pub fn set_privacy_blackout(enabled: bool) {
        if cfg!(test) {
            return;
        }
        // Never dim physical monitors when Linux screen capture is inactive (prevents blinding user).
        if enabled && list_monitors().is_empty() {
            return;
        }
        let store = LINUX_DIMMED_OUTPUTS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        if enabled {
            let mut dimmed = Vec::new();
            if let Ok(out) = std::process::Command::new("xrandr").arg("--query").output()
                && out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    for line in txt.lines() {
                        if line.contains(" connected")
                            && let Some(name) = line.split_whitespace().next()
                                && std::process::Command::new("xrandr")
                                    .args(["--output", name, "--brightness", "0.0"])
                                    .status()
                                    .is_ok_and(|s| s.success())
                                {
                                    dimmed.push(name.to_owned());
                                }
                    }
                }
            if let Ok(mut g) = store.lock() {
                *g = dimmed;
            }
        } else {
            let prev = store
                .lock()
                .ok()
                .map(|mut g| std::mem::take(&mut *g))
                .unwrap_or_default();
            if !prev.is_empty() {
                for name in prev {
                    let _ = std::process::Command::new("xrandr")
                        .args(["--output", &name, "--brightness", "1.0"])
                        .status();
                }
            } else if let Ok(out) = std::process::Command::new("xrandr").arg("--query").output()
                && out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    for line in txt.lines() {
                        if line.contains(" connected")
                            && let Some(name) = line.split_whitespace().next() {
                                let _ = std::process::Command::new("xrandr")
                                    .args(["--output", name, "--brightness", "1.0"])
                                    .status();
                            }
                    }
                }
        }
    }
}

pub use platform::{
    create_virtual_display, current_cursor_shape, dispatch_input, ensure_capture_started,
    get_clipboard, init_process_dpi_awareness, inspect_ui_tree, latest_capture_seq,
    latest_h264_seq, list_monitor_display_modes, list_monitors, permission_status,
    query_session_lock_state, release_single_instance_mutex, remove_virtual_display,
    request_h264_keyframe, request_permission, restore_all_display_resolutions, send_key_combo,
    set_capture_fps, set_clipboard, set_h264_bitrate, set_h264_mode, set_hevc_mode, set_max_height,
    set_monitor_display_resolution, set_privacy_blackout, stop_capture, sync_host_power_keepawake,
    take_captured_audio, take_captured_h264, take_captured_rgba, take_captured_video,
    try_acquire_single_instance_or_signal_existing, wake_capture,
};

#[cfg(target_os = "windows")]
pub use platform::{
    UacBoundCaptureState, UacHelperCaptureOutcome, bind_fresh_thread_to_active_input_desktop,
    capture_monitor_rgba_now, dispatch_input_on_bound_desktop, is_process_elevated,
    mark_system_desktop_worker_mode, query_active_input_desktop_name, recycle_rgba_arc,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_normalized_desktop_pointer_to_secondary_monitor_bounds() {
        let mon = DesktopMonitorInfo {
            id: "display-1".into(),
            name: "Display 2".into(),
            width: 2560,
            height: 1440,
            origin_x: 1920,
            origin_y: -200,
            refresh_rate: 120,
            is_primary: false,
            is_virtual: false,
            native_id: 2,
        };
        let (x0, y0) = map_pointer_to_monitor(&mon, 0, 0);
        assert_eq!((x0.round() as i32, y0.round() as i32), (1920, -200));

        let (x1, y1) = map_pointer_to_monitor(&mon, 65_535, 65_535);
        assert_eq!((x1.round() as i32, y1.round() as i32), (1920 + 2559, -200 + 1439));
    }

    #[test]
    fn hid_usage_tables_map_letters_arrows_and_modifiers_on_macos_and_windows() {
        assert_eq!(hid_usage_to_macos_keycode(0x04), Some(0x00)); // A
        assert_eq!(hid_usage_to_macos_keycode(0x28), Some(0x24)); // Enter
        assert_eq!(hid_usage_to_macos_keycode(0xE3), Some(0x37)); // Left Command
        assert_eq!(hid_usage_to_windows_vk(0x04), Some(0x41)); // VK_A
        assert_eq!(hid_usage_to_windows_vk(0x28), Some(0x0D)); // VK_RETURN
        assert_eq!(hid_usage_to_windows_vk(0xE3), Some(0x5B)); // VK_LWIN
        assert_eq!(hid_usage_to_windows_vk(0x58), Some(0x0D)); // Numpad Enter
        assert_eq!(hid_usage_to_windows_vk(0x59), Some(0x61)); // VK_NUMPAD1
        assert_eq!(hid_usage_to_windows_vk(0x65), Some(0x5D)); // VK_APPS
        assert!(is_windows_extended_vk(0x25, 0x50)); // VK_LEFT
        assert!(is_windows_extended_vk(0x2E, 0x4C)); // VK_DELETE
        assert!(is_windows_extended_vk(0x0D, 0x58)); // Numpad Enter is extended
        assert!(!is_windows_extended_vk(0x0D, 0x28)); // Main Enter is NOT extended
    }

    #[test]
    fn bgra_u32_swizzle_and_dirty_frame_hash_are_exact() {
        let mut bgra = vec![10u8, 20, 30, 0, 200, 150, 100, 128];
        let mut rgba = vec![0u8; bgra.len()];
        bgra_to_rgba_u32(&bgra, &mut rgba);
        assert_eq!(rgba, vec![30, 20, 10, 255, 100, 150, 200, 255]);

        let h1 = fast_hash_frame_u64(&bgra);
        let h2 = fast_hash_frame_u64(&bgra);
        assert_eq!(h1, h2);
        bgra[5] ^= 1;
        let h3 = fast_hash_frame_u64(&bgra);
        assert_ne!(h1, h3);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn enumerates_live_macos_displays_without_panicking() {
        let mons = list_monitors();
        assert!(!mons.is_empty(), "macOS host must report at least one display");
        assert!(mons[0].width >= 320 && mons[0].height >= 240);
    }
}
