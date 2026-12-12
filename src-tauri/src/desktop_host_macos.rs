// macOS Desktop Host Implementation (`ScreenCaptureKit` + `CoreGraphics`)
use super::*;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::ptr;

fn spawn_reaped_macos_child(mut cmd: Command) {
    if let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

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
const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
const K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS: u32 = 88;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1: u32 = 96;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2: u32 = 97;
const K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE: u32 = 99;
const K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE: u32 = 123;

const K_CG_EVENT_FLAG_ALPHA_SHIFT: u64 = 0x0001_0000;
const K_CG_EVENT_FLAG_SHIFT: u64 = 0x0002_0000;
const K_CG_EVENT_FLAG_CONTROL: u64 = 0x0004_0000;
const K_CG_EVENT_FLAG_ALTERNATE: u64 = 0x0008_0000;
const K_CG_EVENT_FLAG_COMMAND: u64 = 0x0010_0000;
const K_CG_EVENT_FLAG_SECONDARY_FN: u64 = 0x0080_0000;
/// Explicit modifier bits controlled by `modifiers_to_cg_flags`; intrinsic non-modifier key bits
/// (`kCGEventFlagMaskNumericPad = 0x0020_0000`, `kCGEventFlagMaskSecondaryFn = 0x0080_0000`)
/// initialized by `CGEventCreateKeyboardEvent` on Arrow / Function / Navigation keys MUST be preserved
/// so WindowServer Symbolic HotKeys (`⌃+←/→/↑/↓` Space switch & Mission Control) match physical Magic Keyboards.
const K_CG_EXPLICIT_MODIFIER_CLEAR_MASK: u64 = K_CG_EVENT_FLAG_ALPHA_SHIFT
    | K_CG_EVENT_FLAG_SHIFT
    | K_CG_EVENT_FLAG_CONTROL
    | K_CG_EVENT_FLAG_ALTERNATE
    | K_CG_EVENT_FLAG_COMMAND;
const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
const KUKU_SYNTHETIC_EVENT_MAGIC: i64 = 0x4B55_4B55_524D_5431;
const RTLD_LAZY: i32 = 0x1;

static LAST_CAPTURE_SPEC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

unsafe extern "C" {
    // From `src/macos_capture.m` (`ScreenCaptureKit` + TCC helpers)
    fn kuku_macos_preflight_screen_capture() -> i32;
    fn kuku_macos_probe_screen_capture_live() -> i32;
    fn kuku_macos_request_screen_capture() -> i32;
    fn kuku_macos_is_accessibility_trusted() -> i32;
    fn kuku_macos_prompt_accessibility() -> i32;
    fn kuku_macos_capture_start_ex(
        display_id: u32,
        max_w: u32,
        max_h: u32,
        fps: u32,
        mark_primary: i32,
    ) -> i32;
    fn kuku_macos_capture_stop();
    fn kuku_macos_capture_is_active() -> i32;
    fn kuku_macos_capture_is_active_for_display(display_id: u32) -> i32;
    fn kuku_macos_capture_set_h264_mode(enabled: i32);
    fn kuku_macos_capture_set_hevc_mode(enabled: i32);
    fn kuku_macos_capture_set_h264_bitrate(bitrate_bps: u32);
    fn kuku_macos_capture_set_max_height(max_h: u32);
    fn kuku_macos_capture_set_fps(fps: u32);
    fn kuku_macos_set_shows_cursor(show: bool);
    fn kuku_macos_capture_request_h264_keyframe();
    fn kuku_macos_capture_request_h264_keyframe_for_display(display_id: u32);
    fn kuku_macos_capture_wake(wake_fps: u32);
    fn kuku_macos_capture_take_video_for_display(
        display_id: u32,
        after_seq: u32,
        out_w: *mut u32,
        out_h: *mut u32,
        out_seq: *mut u32,
        out_is_key: *mut u8,
        out_is_hevc: *mut u8,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    fn kuku_macos_capture_take_audio_pcm24k(
        after_seq: u32,
        out_seq: *mut u32,
        out_pcm960: *mut i16,
    ) -> i32;
    fn kuku_macos_capture_latest_seq_for_display(display_id: u32) -> u32;
    fn kuku_macos_capture_latest_h264_seq_for_display(display_id: u32) -> u32;
    fn kuku_macos_capture_take_rgba_for_display(
        display_id: u32,
        since_seq: u32,
        out_w: *mut u32,
        out_h: *mut u32,
        out_seq: *mut u32,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    fn kuku_macos_free_buffer(ptr: *mut u8);
    fn kuku_macos_query_cursor_state(
        out_kind: *mut u8,
        out_hot_x: *mut u16,
        out_hot_y: *mut u16,
        out_mask32: *mut u8,
        out_mask_hx: *mut i32,
        out_mask_hy: *mut i32,
    ) -> i32;
    fn kuku_macos_cache_custom_cursor_kind(classified_kind: u8);
    fn kuku_macos_sync_power_assertion(listening: i32, active_controllers: i32);
    fn kuku_macos_set_controller_app_nap_disabled(active: i32);
    fn kuku_macos_trigger_dock_action(kind: i32) -> i32;
    fn kuku_macos_post_media_key(nx_key_type: i32, is_down: i32);
    fn kuku_macos_post_trackpad_gesture(
        kind: u8,
        phase: u8,
        val: f32,
        aux: f32,
        qx: f64,
        qy: f64,
        cg_flags: u64,
    );
    fn kuku_macos_set_privacy_blackout(enabled: i32);
    fn kuku_macos_capture_notify_display_resized(display_id: u32);
    fn kuku_macos_copy_all_display_modes(display_id: u32) -> *const c_void;
    fn kuku_macos_is_virtual_display(display_id: u32) -> i32;
    fn kuku_macos_update_virtual_display_hidpi(
        display_id: u32,
        width: u32,
        height: u32,
        refresh_rate: u32,
        hi_dpi: i32,
    ) -> i32;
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
    fn kuku_macos_set_host_cursor_hidden(hidden: i32) -> i32;
    fn kuku_macos_read_clipboard_bundle_json() -> *mut u8;
    fn kuku_macos_write_clipboard_files(
        paths: *const *const std::ffi::c_char,
        count: usize,
        out_seq: *mut u64,
    ) -> i32;
    fn kuku_macos_notify_left_button_state(pressed: i32);
    fn kuku_macos_read_active_drag_bundle_json() -> *mut u8;
    fn kuku_macos_resolve_drop_target_json(qx: f64, qy: f64) -> *mut u8;
    fn kuku_macos_start_outbound_file_drag(
        ns_window_ptr: *mut c_void,
        paths: *const *const std::ffi::c_char,
        count: usize,
    ) -> i32;

    // From CoreGraphics & CoreFoundation
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
    fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetHeight(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    fn CGDisplayModeGetRefreshRate(mode: *const c_void) -> f64;
    fn CGDisplayModeGetIOFlags(mode: *const c_void) -> u32;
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
    fn CGRestorePermanentDisplayConfiguration();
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
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    fn CGEventSetType(event: *mut c_void, event_type: u32);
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
    fn CGEventGetFlags(event: *const c_void) -> u64;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: *mut c_void, field: u32, value: f64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CFRelease(cf: *const c_void);
    fn dlopen(filename: *const std::ffi::c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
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
            invalidate_monitor_topology_cache();
            let mons = list_monitors();
            if let Some(created_mon) = mons.iter().find(|m| m.native_id == u64::from(out_did)) {
                if hi_dpi {
                    // Explicitly engage the `2x` Retina HiDPI CGDisplayMode immediately on creation
                    // (for 2K `2560x1440` / 4K `3840x2160` requests with HiDPI ON, `1280x720 @ 2x` /
                    // `1920x1080 @ 2x` delivers exact physical Retina pixels instead of 5K `5120x2880`).
                    let (target_logical_w, target_logical_h) = if width >= 2000 || height >= 1200 {
                        ((width / 2) & !1, (height / 2) & !1)
                    } else {
                        (width.clamp(800, 3840), height.clamp(600, 2160))
                    };
                    let _ = set_monitor_display_resolution(
                        created_mon,
                        target_logical_w,
                        target_logical_h,
                        Some(true),
                        false,
                    );
                    invalidate_monitor_topology_cache();
                }
                return Ok(created_mon.id.clone());
            }
            let found_id = format!("display-{}", mons.len().saturating_sub(1));
            Ok(found_id)
        }
        -1 => Err("VIRTUAL_DISPLAY_OS_UNSUPPORTED: CGVirtualDisplay is unavailable on this macOS version".into()),
        -2 => Err("VIRTUAL_DISPLAY_LIMIT_REACHED: maximum of 4 virtual displays reached".into()),
        _ => Err("VIRTUAL_DISPLAY_CREATE_FAILED: failed to create macOS virtual display".into()),
    }
}

pub fn remove_virtual_display(target_id: &str) -> Result<(), String> {
    let trimmed = target_id.trim();
    if trimmed == super::ALL_MONITORS_TARGET_ID {
        return Err(
            "VIRTUAL_DISPLAY_PHYSICAL_PROTECTED: combined desktop target cannot be removed".into(),
        );
    }
    if trimmed.eq_ignore_ascii_case("all") || trimmed.is_empty() {
        let _ = unsafe { kuku_macos_remove_virtual_display(0) };
        invalidate_monitor_topology_cache();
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
        invalidate_monitor_topology_cache();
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
    let eff_mon = if !cfg!(test) && monitor.id == super::ALL_MONITORS_TARGET_ID {
        super::compute_virtual_desktop_bounds(&list_monitors())
            .unwrap_or_else(|| monitor.clone())
    } else {
        monitor.clone()
    };
    let ptr = unsafe {
        kuku_macos_inspect_ui_tree_json(
            eff_mon.origin_x,
            eff_mon.origin_y,
            eff_mon.width,
            eff_mon.height,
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
        eff_mon.width,
        eff_mon.height,
        parsed.nodes,
        parsed.truncated,
    ))
}

const K_CG_CONFIGURE_FOR_APP_ONLY: u32 = 0;
const K_CG_CONFIGURE_FOR_SESSION: u32 = 1;
const K_CG_CONFIGURE_PERMANENTLY: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MacDisplayModeSpec {
    width: u32,
    height: u32,
    pixel_width: u32,
    pixel_height: u32,
    refresh_rate_milli: u32,
    io_flags: u32,
}

impl MacDisplayModeSpec {
    #[inline]
    fn is_hidpi(self) -> bool {
        self.pixel_width > self.width || self.pixel_height > self.height
    }
}

struct MacSavedDisplayMode {
    mode_ref: usize,
    spec: MacDisplayModeSpec,
}

static MAC_SAVED_MODES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<u32, MacSavedDisplayMode>>,
> = std::sync::OnceLock::new();

unsafe fn read_cg_mode_spec(mode: *const c_void) -> Option<MacDisplayModeSpec> {
    if mode.is_null() {
        return None;
    }
    let w = unsafe { CGDisplayModeGetWidth(mode) } as u32;
    let h = unsafe { CGDisplayModeGetHeight(mode) } as u32;
    if w == 0 || h == 0 {
        return None;
    }
    let px_w = (unsafe { CGDisplayModeGetPixelWidth(mode) } as u32).max(w);
    let px_h = (unsafe { CGDisplayModeGetPixelHeight(mode) } as u32).max(h);
    let hz = unsafe { CGDisplayModeGetRefreshRate(mode) };
    let refresh_rate_milli = if hz >= 10.0 {
        (hz * 1000.0).round() as u32
    } else {
        60_000
    };
    let io_flags = unsafe { CGDisplayModeGetIOFlags(mode) };
    Some(MacDisplayModeSpec {
        width: w,
        height: h,
        pixel_width: px_w,
        pixel_height: px_h,
        refresh_rate_milli,
        io_flags,
    })
}

/// Selects the best candidate index to restore `saved` cleanly without ever leaving a Retina
/// HiDPI display in blurry `1x` (`pixel_width == width`) low-DPI mode:
/// - Tier 4: Exact logical `width × height` + exact Retina `pixel_width × pixel_height` + exact `io_flags`.
/// - Tier 3: Exact logical `width × height` + exact Retina `pixel_width × pixel_height`.
/// - Tier 2: Exact logical `width × height` + matching `is_hidpi()` scaling class.
/// - Tier 1: Exact logical `width × height` (only when no matching DPI class exists).
fn select_best_restore_mode_index(
    saved: &MacDisplayModeSpec,
    candidates: &[MacDisplayModeSpec],
) -> Option<usize> {
    let mut best_idx: Option<usize> = None;
    let mut best_key: (u8, u64, u64, u32) = (0, 0, 0, 0);

    for (idx, c) in candidates.iter().enumerate() {
        if c.width != saved.width || c.height != saved.height {
            continue;
        }
        let tier: u8 = if c.pixel_width == saved.pixel_width
            && c.pixel_height == saved.pixel_height
            && c.io_flags == saved.io_flags
        {
            4
        } else if c.pixel_width == saved.pixel_width && c.pixel_height == saved.pixel_height {
            3
        } else if c.is_hidpi() == saved.is_hidpi() {
            2
        } else {
            1
        };
        let hz_diff = c.refresh_rate_milli.abs_diff(saved.refresh_rate_milli);
        let hz_closeness = u64::from(u32::MAX - hz_diff);
        let px_area = u64::from(c.pixel_width) * u64::from(c.pixel_height);
        let key = (tier, hz_closeness, px_area, c.refresh_rate_milli);
        if best_idx.is_none() || key > best_key {
            best_idx = Some(idx);
            best_key = key;
        }
    }
    best_idx
}

/// Selects the best candidate index for a requested `(req_w, req_h)` resolution and `hi_dpi_pref`:
/// - `Some(true)`: Strictly prefers `2x` Retina HiDPI modes (`pixel_width > width`); if `(req_w, req_h)`
///   only exists as a high-res `1x` pixel mode (e.g. `3840×2160` 1x on a 4K monitor/dummy plug),
///   automatically converts to the pixel-equivalent `(req_w / 2, req_h / 2)` `2x` HiDPI mode
///   (`1920×1080` @ `3840×2160` backing pixels) just like RustDesk!
/// - `Some(false)`: Strictly prefers unscaled `1x` Low-DPI modes (`pixel_width == width`).
/// - `None`: Auto-prefers `2x` Retina HiDPI modes whenever available.
fn select_best_target_mode_index(
    req_w: u32,
    req_h: u32,
    hi_dpi_pref: Option<bool>,
    candidates: &[MacDisplayModeSpec],
) -> Option<usize> {
    let want_hidpi = hi_dpi_pref.unwrap_or(true);
    let strict_mode = hi_dpi_pref.is_some();

    let mut best_exact: Option<(usize, u64)> = None;
    for (idx, c) in candidates.iter().enumerate() {
        if c.width == req_w && c.height == req_h {
            let hidpi_match = if want_hidpi {
                c.is_hidpi()
            } else {
                !c.is_hidpi()
            };
            if strict_mode && !hidpi_match {
                continue;
            }
            let hidpi_bonus: u64 = if hidpi_match {
                20_000_000
            } else if c.is_hidpi() {
                10_000_000
            } else {
                0
            };
            let px_bonus =
                ((u64::from(c.pixel_width) * u64::from(c.pixel_height)) / 1024).min(5_000_000);
            let hz_bonus = u64::from(c.refresh_rate_milli.clamp(30_000, 240_000));
            let score = hidpi_bonus + px_bonus + hz_bonus;
            if best_exact.is_none_or(|(_, b)| score > b) {
                best_exact = Some((idx, score));
            }
        }
    }
    if let Some((idx, _)) = best_exact {
        return Some(idx);
    }

    // RustDesk-style automatic Retina pixel conversion when user explicitly enables HiDPI on a
    // 1x 2K/4K display (e.g. `3840×2160` 1x -> `1920×1080` 2x HiDPI @ `3840×2160` native pixels):
    if hi_dpi_pref == Some(true) && req_w >= 1600 && req_h >= 1200 {
        let half_w = req_w / 2;
        let half_h = req_h / 2;
        let mut best_half_hidpi: Option<(usize, u64)> = None;
        for (idx, c) in candidates.iter().enumerate() {
            if c.is_hidpi()
                && ((c.width == half_w && c.height == half_h)
                    || (c.pixel_width == req_w && c.pixel_height == req_h))
            {
                let px_bonus =
                    ((u64::from(c.pixel_width) * u64::from(c.pixel_height)) / 1024).min(5_000_000);
                let hz_bonus = u64::from(c.refresh_rate_milli.clamp(30_000, 240_000));
                let score = 20_000_000 + px_bonus + hz_bonus;
                if best_half_hidpi.is_none_or(|(_, b)| score > b) {
                    best_half_hidpi = Some((idx, score));
                }
            }
        }
        if let Some((idx, _)) = best_half_hidpi {
            return Some(idx);
        }
    }

    // Conversely, when explicitly disabling HiDPI (`Some(false)`) and `(req_w, req_h)` only had a
    // HiDPI mode (or no exact 1x mode), check if `(req_w * 2, req_h * 2)` exists as a native 1x mode
    // before falling back to closest 1x fit:
    let mut best_fit: Option<(usize, f64)> = None;
    for pass in 0..2u8 {
        for (idx, c) in candidates.iter().enumerate() {
            if !(800..=3840).contains(&c.width) || !(600..=2400).contains(&c.height) {
                continue;
            }
            if pass == 0 && strict_mode && c.is_hidpi() != want_hidpi {
                continue;
            }
            let hz = (f64::from(c.refresh_rate_milli) / 1000.0).clamp(30.0, 144.0);
            let hidpi_adj = if c.is_hidpi() == want_hidpi {
                0.25
            } else if c.is_hidpi() {
                0.04
            } else {
                0.0
            };
            let pen = super::score_display_mode_fit(req_w, req_h, c.width, c.height)
                - hidpi_adj
                - (hz * 0.0001);
            if best_fit.is_none_or(|(_, b)| pen < b) {
                best_fit = Some((idx, pen));
            }
        }
        if best_fit.is_some() {
            break;
        }
    }
    best_fit.map(|(idx, _)| idx)
}

unsafe fn apply_cg_display_mode_with_option(
    did: u32,
    mode_ptr: *const c_void,
    option: u32,
) -> Result<(), i32> {
    if mode_ptr.is_null() {
        return Err(-1);
    }
    let mut cfg: *mut c_void = ptr::null_mut();
    let begin_rc = unsafe { CGBeginDisplayConfiguration(&mut cfg) };
    if begin_rc != 0 || cfg.is_null() {
        return Err(begin_rc);
    }
    let cfg_rc = unsafe { CGConfigureDisplayWithDisplayMode(cfg, did, mode_ptr, ptr::null()) };
    if cfg_rc != 0 {
        let _ = unsafe { CGCancelDisplayConfiguration(cfg) };
        return Err(cfg_rc);
    }
    let done_rc = unsafe { CGCompleteDisplayConfiguration(cfg, option) };
    if done_rc != 0 {
        return Err(done_rc);
    }
    Ok(())
}

unsafe fn apply_cg_display_mode(
    did: u32,
    mode_ptr: *const c_void,
    permanent: bool,
) -> Result<(), i32> {
    if permanent {
        // Commit permanently (`kCGConfigurePermanently = 2`) so the user's chosen display resolution
        // persists across session disconnect and host restarts; fall back to login-session scope (`1`)
        // if permanent WindowServer plist write is restricted.
        if let Ok(()) =
            unsafe { apply_cg_display_mode_with_option(did, mode_ptr, K_CG_CONFIGURE_PERMANENTLY) }
        {
            return Ok(());
        }
        return unsafe {
            apply_cg_display_mode_with_option(did, mode_ptr, K_CG_CONFIGURE_FOR_SESSION)
        };
    }
    // Use `kCGConfigureForAppOnly` (`0`) for temporary/session changes so macOS WindowServer
    // automatically reverts even if the host process is force-killed (`SIGKILL`)!
    unsafe { apply_cg_display_mode_with_option(did, mode_ptr, K_CG_CONFIGURE_FOR_APP_ONLY) }
}

unsafe fn apply_cg_display_mode_for_app(did: u32, mode_ptr: *const c_void) -> Result<(), i32> {
    unsafe { apply_cg_display_mode(did, mode_ptr, false) }
}

unsafe fn verify_display_restored_to_saved(did: u32, saved: &MacDisplayModeSpec) -> bool {
    let cur = unsafe { CGDisplayCopyDisplayMode(did) };
    if cur.is_null() {
        return false;
    }
    let cur_spec = unsafe { read_cg_mode_spec(cur) };
    unsafe { CGDisplayModeRelease(cur) };
    let Some(cs) = cur_spec else {
        return false;
    };
    if cs.width != saved.width || cs.height != saved.height {
        return false;
    }
    if saved.is_hidpi() && (!cs.is_hidpi() || cs.pixel_width < saved.pixel_width) {
        return false;
    }
    true
}

unsafe fn restore_single_macos_display(did: u32, saved: &MacSavedDisplayMode) -> bool {
    let direct_ptr = saved.mode_ref as *const c_void;
    let direct_ok = unsafe { apply_cg_display_mode_for_app(did, direct_ptr).is_ok() }
        && unsafe { verify_display_restored_to_saved(did, &saved.spec) };
    if direct_ok {
        return true;
    }

    // Fallback when a cached `CGDisplayModeRef` handle became stale across sleep/wake/hotplug or
    // failed to engage HiDPI backing: re-enumerate all modes (with duplicate HiDPI modes enabled!)
    // and match exact `pixel_width × pixel_height × width × height × refresh_rate`.
    let arr = unsafe { kuku_macos_copy_all_display_modes(did) };
    if arr.is_null() {
        return false;
    }
    let n = unsafe { CFArrayGetCount(arr) };
    let mut ptrs: Vec<*const c_void> = Vec::new();
    let mut specs: Vec<MacDisplayModeSpec> = Vec::new();
    for i in 0..n {
        let m = unsafe { CFArrayGetValueAtIndex(arr, i) };
        if m.is_null() || !unsafe { CGDisplayModeIsUsableForDesktopGUI(m) } {
            continue;
        }
        if let Some(sp) = unsafe { read_cg_mode_spec(m) } {
            ptrs.push(m);
            specs.push(sp);
        }
    }
    let mut fallback_ok = false;
    if let Some(best_idx) = select_best_restore_mode_index(&saved.spec, &specs) {
        let retained = unsafe { CGDisplayModeRetain(ptrs[best_idx]) };
        unsafe { CFRelease(arr) };
        if !retained.is_null() {
            fallback_ok = unsafe { apply_cg_display_mode_for_app(did, retained).is_ok() }
                && unsafe { verify_display_restored_to_saved(did, &saved.spec) };
            unsafe { CGDisplayModeRelease(retained) };
        }
    } else {
        unsafe { CFRelease(arr) };
    }
    fallback_ok
}

pub fn list_monitor_display_modes(
    monitor: &DesktopMonitorInfo,
) -> Result<kuku_proto::DisplayModesSnapshot, String> {
    if monitor.id == super::ALL_MONITORS_TARGET_ID {
        let vb = super::compute_virtual_desktop_bounds(&list_monitors())
            .unwrap_or_else(|| monitor.clone());
        let cur = (vb.width.max(320), vb.height.max(240));
        return Ok(kuku_proto::DisplayModesSnapshot {
            current: cur,
            original: cur,
            modes: vec![kuku_proto::DisplayResolutionOption {
                width: cur.0,
                height: cur.1,
                is_native: true,
                has_hi_dpi: false,
                has_lo_dpi: true,
            }],
            current_hi_dpi: false,
            supports_hi_dpi: false,
        });
    }
    let did = monitor.native_id as u32;
    let cur_bounds = unsafe { CGDisplayBounds(did) };
    let mut cur = (
        (cur_bounds.size.width.round().max(320.0)) as u32,
        (cur_bounds.size.height.round().max(240.0)) as u32,
    );
    let mut current_hi_dpi = false;
    unsafe {
        let cur_mode = CGDisplayCopyDisplayMode(did);
        if !cur_mode.is_null() {
            if let Some(sp) = read_cg_mode_spec(cur_mode) {
                cur = (sp.width, sp.height);
                current_hi_dpi = sp.is_hidpi();
            }
            CGDisplayModeRelease(cur_mode);
        }
    }
    let orig = MAC_SAVED_MODES
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .ok()
        .and_then(|g| g.get(&did).map(|m| (m.spec.width, m.spec.height)))
        .unwrap_or(cur);

    let mut mode_caps: std::collections::HashMap<(u32, u32), (bool, bool)> =
        std::collections::HashMap::new();
    let mut any_hi_dpi = false;
    unsafe {
        let arr = kuku_macos_copy_all_display_modes(did);
        if !arr.is_null() {
            let n = CFArrayGetCount(arr);
            for i in 0..n {
                let m = CFArrayGetValueAtIndex(arr, i);
                if m.is_null() || !CGDisplayModeIsUsableForDesktopGUI(m) {
                    continue;
                }
                if let Some(sp) = read_cg_mode_spec(m)
                    && sp.width >= 800
                    && sp.height >= 600
                {
                    let entry = mode_caps.entry((sp.width, sp.height)).or_insert((false, false));
                    if sp.is_hidpi() {
                        entry.0 = true;
                        any_hi_dpi = true;
                    } else {
                        entry.1 = true;
                    }
                }
            }
            CFRelease(arr);
        }
    }
    mode_caps
        .entry(orig)
        .or_insert((current_hi_dpi, !current_hi_dpi));
    let cur_entry = mode_caps.entry(cur).or_insert((false, false));
    if current_hi_dpi {
        cur_entry.0 = true;
    } else {
        cur_entry.1 = true;
    }

    let mut unique: Vec<((u32, u32), (bool, bool))> = mode_caps.into_iter().collect();
    unique.sort_by_key(|(dims, _)| std::cmp::Reverse(u64::from(dims.0) * u64::from(dims.1)));
    let modes = unique
        .into_iter()
        .take(40)
        .map(|((w, h), (has_hi_dpi, has_lo_dpi))| kuku_proto::DisplayResolutionOption {
            width: w,
            height: h,
            is_native: (w, h) == orig,
            has_hi_dpi,
            has_lo_dpi,
        })
        .collect();
    Ok(kuku_proto::DisplayModesSnapshot {
        current: cur,
        original: orig,
        modes,
        current_hi_dpi,
        supports_hi_dpi: any_hi_dpi || current_hi_dpi || monitor.is_virtual,
    })
}

pub fn set_monitor_display_resolution(
    monitor: &DesktopMonitorInfo,
    width: u32,
    height: u32,
    hi_dpi: Option<bool>,
    permanent: bool,
) -> Result<kuku_proto::AppliedDisplayResolution, String> {
    if monitor.id == super::ALL_MONITORS_TARGET_ID {
        return Err(
            "COMBINED_DESKTOP_FIXED_TOPOLOGY: display resolution cannot be changed on combined All Displays view"
                .into(),
        );
    }
    let did = monitor.native_id as u32;
    let saved_lock =
        MAC_SAVED_MODES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    if (width == 0 || height == 0) && hi_dpi.is_none() {
        let saved_opt = saved_lock.lock().ok().and_then(|mut g| g.remove(&did));
        if let Some(saved) = saved_opt {
            unsafe {
                let restored = if permanent {
                    apply_cg_display_mode(did, saved.mode_ref as *const c_void, true).is_ok()
                        && verify_display_restored_to_saved(did, &saved.spec)
                        || restore_single_macos_display(did, &saved)
                } else {
                    restore_single_macos_display(did, &saved)
                };
                if !restored {
                    CGRestorePermanentDisplayConfiguration();
                }
                CGDisplayModeRelease(saved.mode_ref as *const c_void);
                invalidate_monitor_topology_cache();
                kuku_macos_capture_notify_display_resized(did);
            }
            return Ok(kuku_proto::AppliedDisplayResolution {
                logical: (saved.spec.width, saved.spec.height),
                pixel: (saved.spec.pixel_width, saved.spec.pixel_height),
                hi_dpi: saved.spec.is_hidpi(),
            });
        }
        let b = unsafe { CGDisplayBounds(did) };
        let lw = b.size.width.round() as u32;
        let lh = b.size.height.round() as u32;
        return Ok(kuku_proto::AppliedDisplayResolution {
            logical: (lw, lh),
            pixel: (lw, lh),
            hi_dpi: false,
        });
    }

    let cur_bounds = unsafe { CGDisplayBounds(did) };
    let req_w = if width > 0 {
        width
    } else {
        (cur_bounds.size.width.round().max(800.0)) as u32
    };
    let req_h = if height > 0 {
        height
    } else {
        (cur_bounds.size.height.round().max(600.0)) as u32
    };

    // Save exact original CGDisplayModeRef + Retina pixel/refresh/flag fingerprint before first
    // temporary switch on physical monitors (`!permanent`). When `permanent` is true, skip recording
    // rollback state and discard any prior temporary rollback entry once applied.
    let mut prefer_hidpi = false;
    if !monitor.is_virtual
        && let Ok(mut guard) = saved_lock.lock()
    {
        if let Some(existing) = guard.get(&did) {
            prefer_hidpi = existing.spec.is_hidpi();
        } else {
            unsafe {
                let cur_mode = CGDisplayCopyDisplayMode(did);
                if !cur_mode.is_null() {
                    if let Some(spec) = read_cg_mode_spec(cur_mode) {
                        prefer_hidpi = spec.is_hidpi();
                        if !permanent {
                            guard.insert(
                                did,
                                MacSavedDisplayMode {
                                    mode_ref: cur_mode as usize,
                                    spec,
                                },
                            );
                        } else {
                            CGDisplayModeRelease(cur_mode);
                        }
                    } else {
                        CGDisplayModeRelease(cur_mode);
                    }
                }
            }
        }
    }

    // If this is a live `CGVirtualDisplay` and the user explicitly toggled HiDPI ON/OFF,
    // dynamically update `CGVirtualDisplaySettings` (`setHiDPI:` + `2x` backing modes) in-place!
    if monitor.is_virtual
        && let Some(explicit_hi) = hi_dpi
    {
        unsafe {
            let _ = kuku_macos_update_virtual_display_hidpi(
                did,
                req_w,
                req_h,
                monitor.refresh_rate.clamp(30, 144),
                i32::from(explicit_hi),
            );
        }
    }

    let chosen_spec: MacDisplayModeSpec;
    unsafe {
        let arr = kuku_macos_copy_all_display_modes(did);
        if arr.is_null() {
            return Err("无法枚举 macOS 显示器分辨率列表".into());
        }
        let n = CFArrayGetCount(arr);
        let mut mode_ptrs: Vec<*const c_void> = Vec::new();
        let mut mode_specs: Vec<MacDisplayModeSpec> = Vec::new();
        let mut any_hidpi_available = false;
        for i in 0..n {
            let m = CFArrayGetValueAtIndex(arr, i);
            if m.is_null() || !CGDisplayModeIsUsableForDesktopGUI(m) {
                continue;
            }
            if let Some(sp) = read_cg_mode_spec(m) {
                if sp.is_hidpi() {
                    any_hidpi_available = true;
                }
                mode_ptrs.push(m);
                mode_specs.push(sp);
            }
        }
        let eff_pref = match hi_dpi {
            Some(v) => Some(v),
            None => {
                if prefer_hidpi || any_hidpi_available {
                    None
                } else {
                    Some(false)
                }
            }
        };
        let Some(best_idx) = select_best_target_mode_index(req_w, req_h, eff_pref, &mode_specs)
        else {
            CFRelease(arr);
            return Err(format!("当前显示器不支持 {req_w}×{req_h} 分辨率"));
        };
        chosen_spec = mode_specs[best_idx];
        let retained = CGDisplayModeRetain(mode_ptrs[best_idx]);
        CFRelease(arr);

        let apply_res = apply_cg_display_mode(did, retained, permanent && !monitor.is_virtual);
        CGDisplayModeRelease(retained);
        if let Err(rc) = apply_res {
            return Err(format!("切换分辨率失败 (CGError {rc})"));
        }
        if permanent
            && !monitor.is_virtual
            && let Ok(mut guard) = saved_lock.lock()
            && let Some(prev_saved) = guard.remove(&did)
        {
            CGDisplayModeRelease(prev_saved.mode_ref as *const c_void);
        }
        invalidate_monitor_topology_cache();
        kuku_macos_capture_notify_display_resized(did);
    }
    Ok(kuku_proto::AppliedDisplayResolution {
        logical: (chosen_spec.width, chosen_spec.height),
        pixel: (chosen_spec.pixel_width, chosen_spec.pixel_height),
        hi_dpi: chosen_spec.is_hidpi(),
    })
}

pub fn restore_all_display_resolutions() {
    let _ = set_host_cursor_hidden("all", false);
    let removed_vd = unsafe { kuku_macos_remove_virtual_display(0) == 0 };
    if removed_vd {
        invalidate_monitor_topology_cache();
    }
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
        let mut all_verified = true;
        for (did, saved) in &drained {
            if !restore_single_macos_display(*did, saved) {
                all_verified = false;
            }
        }
        if !all_verified {
            CGRestorePermanentDisplayConfiguration();
        }
        for (_, saved) in drained {
            CGDisplayModeRelease(saved.mode_ref as *const c_void);
        }
        invalidate_monitor_topology_cache();
        kuku_macos_capture_notify_display_resized(0);
    }
}

pub fn init_process_dpi_awareness() {}

pub fn sync_host_power_keepawake(listening: bool, active_controllers: usize) {
    if cfg!(test) {
        return;
    }
    let active_i32 = active_controllers.min(i32::MAX as usize) as i32;
    unsafe {
        kuku_macos_sync_power_assertion(i32::from(listening), active_i32);
    }
}

pub fn sync_controller_app_nap_keepawake(active: bool) {
    if cfg!(test) {
        return;
    }
    unsafe {
        kuku_macos_set_controller_app_nap_disabled(i32::from(active));
    }
}

static MONITOR_TOPOLOGY_CACHE: std::sync::OnceLock<std::sync::Mutex<(std::time::Instant, u64)>> =
    std::sync::OnceLock::new();

fn invalidate_monitor_topology_cache() {
    if let Some(lk) = MONITOR_TOPOLOGY_CACHE.get()
        && let Ok(mut g) = lk.lock()
    {
        g.0 = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(10))
            .unwrap_or_else(std::time::Instant::now);
    }
}

pub fn monitor_topology_epoch() -> u64 {
    let lk = MONITOR_TOPOLOGY_CACHE.get_or_init(|| {
        let init_sig = super::hash_monitor_topology(&list_monitors());
        std::sync::Mutex::new((std::time::Instant::now(), init_sig))
    });
    if let Ok(mut g) = lk.lock() {
        if g.0.elapsed() >= std::time::Duration::from_millis(1200) {
            g.0 = std::time::Instant::now();
            g.1 = super::hash_monitor_topology(&list_monitors());
        }
        return g.1;
    }
    1
}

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
    let is_relaunch = std::env::args()
        .any(|a| a == "--ota-relaunch" || a == "--relaunch-elevated" || a == "--handoff");
    let attempts = if is_relaunch { 40 } else { 1 };
    let mut locked = false;
    for i in 0..attempts {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 } {
            locked = true;
            break;
        }
    }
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

pub fn core_capture_input_permissions() -> (bool, bool) {
    (
        unsafe { kuku_macos_preflight_screen_capture() != 0 },
        unsafe { kuku_macos_is_accessibility_trusted() != 0 },
    )
}

pub fn permission_status() -> DesktopPermissionStatus {
    let (screen_capture_granted, input_control_granted) = core_capture_input_permissions();
    DesktopPermissionStatus {
        supported: true,
        platform: "macos".into(),
        screen_capture_granted,
        input_control_granted,
        is_elevated: true,
        firewall_ready: true,
        virtual_display_ready: true,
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
                let mut cmd = Command::new("open");
                cmd.arg(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                );
                spawn_reaped_macos_child(cmd);
            }
            ok
        }
        "accessibility" | "input" => {
            if unsafe { kuku_macos_is_accessibility_trusted() != 0 } {
                return true;
            }
            let ok = unsafe { kuku_macos_prompt_accessibility() != 0 };
            if !ok {
                let mut cmd = Command::new("open");
                cmd.arg(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                );
                spawn_reaped_macos_child(cmd);
            }
            ok
        }
        _ => false,
    }
}

const MAC_TARGET_ALL_DISPLAYS: u64 = u64::MAX;
const MAC_ALL_COMP_RING_CAP: usize = 96;
const MAC_ALL_COMP_IDLE_TIMEOUT_MS: u64 = 3_500;
const MAC_MAX_CONCURRENT_DISPLAYS: usize = 4;

static GLOBAL_MAC_ACTIVE_TARGET: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static GLOBAL_MAC_TARGET_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

std::thread_local! {
    static TLS_MAC_ACTIVE_TARGET: std::cell::Cell<(u64, u64, u64)> =
        const { std::cell::Cell::new((0, 0, 0)) };
}

fn mac_mono_micros() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

fn set_active_mac_target(target_code: u64) {
    use std::sync::atomic::Ordering;
    let prev = GLOBAL_MAC_ACTIVE_TARGET.swap(target_code, Ordering::AcqRel);
    let ep = if prev != target_code {
        GLOBAL_MAC_TARGET_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
    } else {
        GLOBAL_MAC_TARGET_EPOCH.load(Ordering::Acquire)
    };
    let now_us = mac_mono_micros();
    TLS_MAC_ACTIVE_TARGET.with(|c| c.set((target_code, ep, now_us)));
}

fn current_active_mac_target() -> u64 {
    use std::sync::atomic::Ordering;
    let (tls_target, tls_ep, tls_us) = TLS_MAC_ACTIVE_TARGET.with(|c| c.get());
    let g_ep = GLOBAL_MAC_TARGET_EPOCH.load(Ordering::Acquire);
    let g_target = GLOBAL_MAC_ACTIVE_TARGET.load(Ordering::Acquire);
    if tls_target != 0
        && (tls_ep == g_ep || mac_mono_micros().saturating_sub(tls_us) <= 3_000)
    {
        return tls_target;
    }
    g_target
}

#[derive(Clone)]
struct MacEncodedVideoSlot {
    seq: u32,
    width: u32,
    height: u32,
    is_key: bool,
    is_hevc: bool,
    data: Vec<u8>,
}

struct MacAllCompProtected {
    rgba_frame: Option<(u32, u32, u32, Vec<u8>)>,
    video_ring: std::collections::VecDeque<MacEncodedVideoSlot>,
}

struct MacAllCompShared {
    prefer_h264: std::sync::atomic::AtomicBool,
    prefer_hevc: std::sync::atomic::AtomicBool,
    bitrate_bps: std::sync::atomic::AtomicU32,
    max_short_edge: std::sync::atomic::AtomicU32,
    target_fps: std::sync::atomic::AtomicU32,
    force_keyframe: std::sync::atomic::AtomicBool,
    stop_requested: std::sync::atomic::AtomicBool,
    worker_alive: std::sync::atomic::AtomicBool,
    last_poll_ms: std::sync::atomic::AtomicU64,
    latest_rgba_seq: std::sync::atomic::AtomicU32,
    latest_h264_seq: std::sync::atomic::AtomicU32,
    mu: std::sync::Mutex<MacAllCompProtected>,
    cv: std::sync::Condvar,
}

static MAC_ALL_COMP: std::sync::OnceLock<std::sync::Arc<MacAllCompShared>> =
    std::sync::OnceLock::new();

fn mac_all_comp() -> &'static std::sync::Arc<MacAllCompShared> {
    MAC_ALL_COMP.get_or_init(|| {
        std::sync::Arc::new(MacAllCompShared {
            prefer_h264: std::sync::atomic::AtomicBool::new(true),
            prefer_hevc: std::sync::atomic::AtomicBool::new(false),
            bitrate_bps: std::sync::atomic::AtomicU32::new(8_000_000),
            max_short_edge: std::sync::atomic::AtomicU32::new(0),
            target_fps: std::sync::atomic::AtomicU32::new(60),
            force_keyframe: std::sync::atomic::AtomicBool::new(true),
            stop_requested: std::sync::atomic::AtomicBool::new(false),
            worker_alive: std::sync::atomic::AtomicBool::new(false),
            last_poll_ms: std::sync::atomic::AtomicU64::new(0),
            latest_rgba_seq: std::sync::atomic::AtomicU32::new(0),
            latest_h264_seq: std::sync::atomic::AtomicU32::new(0),
            mu: std::sync::Mutex::new(MacAllCompProtected {
                rgba_frame: None,
                video_ring: std::collections::VecDeque::with_capacity(MAC_ALL_COMP_RING_CAP),
            }),
            cv: std::sync::Condvar::new(),
        })
    })
}

fn run_mac_all_displays_compositor(shared: std::sync::Arc<MacAllCompShared>) {
    use std::sync::atomic::Ordering;

    struct WorkerAliveGuard<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for WorkerAliveGuard<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _alive_guard = WorkerAliveGuard(&shared.worker_alive);

    let mut per_display_cache: std::collections::HashMap<u32, (u32, u32, u32, Vec<u8>)> =
        std::collections::HashMap::with_capacity(MAC_MAX_CONCURRENT_DISPLAYS);
    let mut canvas_rgba: Vec<u8> = Vec::new();
    let mut encoder: Option<(bool, kuku_remote::h264_vt::VideoToolboxH264Encoder)> = None;
    let mut last_topo_sig = 0u64;
    let mut last_canvas_dims = (0u32, 0u32);
    let mut last_encode_at = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(5))
        .unwrap_or_else(std::time::Instant::now);

    loop {
        if shared.stop_requested.load(Ordering::Acquire) {
            break;
        }
        let now_ms = now_monotonic_ms();
        let last_poll = shared.last_poll_ms.load(Ordering::Acquire);
        if last_poll > 0 && now_ms.saturating_sub(last_poll) > MAC_ALL_COMP_IDLE_TIMEOUT_MS {
            break;
        }

        let tick_started = std::time::Instant::now();
        let fps = shared.target_fps.load(Ordering::Acquire).clamp(15, 60);
        let mons = list_monitors();
        let active_mons: Vec<DesktopMonitorInfo> = mons
            .into_iter()
            .filter(|m| m.id != super::ALL_MONITORS_TARGET_ID && m.native_id != 0)
            .take(MAC_MAX_CONCURRENT_DISPLAYS)
            .collect();

        let Some(vbounds) = super::compute_virtual_desktop_bounds(&active_mons) else {
            std::thread::sleep(std::time::Duration::from_millis(40));
            continue;
        };

        let topo_sig = super::hash_monitor_topology(&active_mons);
        let mut any_dirty = topo_sig != last_topo_sig;
        last_topo_sig = topo_sig;

        per_display_cache.retain(|did, _| active_mons.iter().any(|m| m.native_id as u32 == *did));

        for m in &active_mons {
            let did = m.native_id as u32;
            unsafe {
                if kuku_macos_capture_is_active_for_display(did) == 0 {
                    let _ = kuku_macos_capture_start_ex(
                        did,
                        1920,
                        1200,
                        fps,
                        i32::from(m.is_primary),
                    );
                }
            }
            let prev_seq = per_display_cache.get(&did).map_or(0, |e| e.2);
            let mut w = 0u32;
            let mut h = 0u32;
            let mut seq = 0u32;
            let mut ptr_out: *mut u8 = ptr::null_mut();
            let mut len_out: usize = 0;
            let got = unsafe {
                kuku_macos_capture_take_rgba_for_display(
                    did,
                    prev_seq,
                    &mut w,
                    &mut h,
                    &mut seq,
                    &mut ptr_out,
                    &mut len_out,
                )
            };
            if got == 1 && !ptr_out.is_null() && len_out > 0 {
                let data = unsafe { std::slice::from_raw_parts(ptr_out, len_out).to_vec() };
                unsafe { kuku_macos_free_buffer(ptr_out) };
                per_display_cache.insert(did, (w, h, seq, data));
                any_dirty = true;
            }
        }

        let max_short = shared.max_short_edge.load(Ordering::Acquire);
        let (canvas_w, canvas_h) =
            super::compute_all_monitors_canvas_dims(vbounds.width, vbounds.height, max_short);
        if (canvas_w, canvas_h) != last_canvas_dims {
            last_canvas_dims = (canvas_w, canvas_h);
            any_dirty = true;
            shared.force_keyframe.store(true, Ordering::Release);
        }

        let want_h264 = shared.prefer_h264.load(Ordering::Acquire);
        let want_hevc = shared.prefer_hevc.load(Ordering::Acquire);
        if want_h264
            && let Some((cur_want_hevc, _)) = &encoder
            && *cur_want_hevc != want_hevc
        {
            encoder = None;
            any_dirty = true;
            shared.force_keyframe.store(true, Ordering::Release);
        }

        let force_kf = shared.force_keyframe.swap(false, Ordering::AcqRel);
        let keepalive_due =
            shared.latest_h264_seq.load(Ordering::Acquire) == 0
                || last_encode_at.elapsed() >= std::time::Duration::from_millis(1_000);

        if (any_dirty || force_kf || keepalive_due) && !per_display_cache.is_empty() {
            let mut sources = Vec::with_capacity(active_mons.len());
            for m in &active_mons {
                let did = m.native_id as u32;
                if let Some((sw, sh, _, buf)) = per_display_cache.get(&did) {
                    sources.push(super::MonitorRgbaSource {
                        monitor: m,
                        src_w: *sw,
                        src_h: *sh,
                        rgba: buf,
                    });
                }
            }
            if !sources.is_empty()
                && super::composite_monitors_into_rgba_canvas(
                    &vbounds,
                    canvas_w,
                    canvas_h,
                    &sources,
                    &mut canvas_rgba,
                )
            {
                let mut next_rgba_seq = 0u32;
                if any_dirty || shared.latest_rgba_seq.load(Ordering::Acquire) == 0 {
                    next_rgba_seq = shared
                        .latest_rgba_seq
                        .fetch_add(1, Ordering::AcqRel)
                        .wrapping_add(1);
                    if next_rgba_seq == 0 {
                        next_rgba_seq = shared
                            .latest_rgba_seq
                            .fetch_add(1, Ordering::AcqRel)
                            .wrapping_add(1);
                    }
                }

                let mut encoded_slot: Option<MacEncodedVideoSlot> = None;
                if want_h264 {
                    let bps = shared
                        .bitrate_bps
                        .load(Ordering::Acquire)
                        .clamp(100_000, 60_000_000);
                    let need_new_enc = match &encoder {
                        None => true,
                        Some((_, enc)) => enc.dimensions() != (canvas_w, canvas_h),
                    };
                    if need_new_enc {
                        encoder = kuku_remote::h264_vt::VideoToolboxH264Encoder::new_with_codec(
                            canvas_w, canvas_h, fps, bps, want_hevc,
                        )
                        .ok()
                        .map(|e| (want_hevc, e));
                    }
                    if let Some((_, enc)) = &mut encoder {
                        enc.set_bitrate(bps);
                        enc.set_fps(fps);
                        let req_kf =
                            force_kf || need_new_enc || shared.latest_h264_seq.load(Ordering::Acquire) == 0;
                        if let Ok((annex_b, is_key, ew, eh)) =
                            enc.encode_rgba(&canvas_rgba, canvas_w, canvas_h, req_kf)
                            && !annex_b.is_empty()
                        {
                            let mut hseq = shared
                                .latest_h264_seq
                                .fetch_add(1, Ordering::AcqRel)
                                .wrapping_add(1);
                            if hseq == 0 {
                                hseq = shared
                                    .latest_h264_seq
                                    .fetch_add(1, Ordering::AcqRel)
                                    .wrapping_add(1);
                            }
                            last_encode_at = std::time::Instant::now();
                            encoded_slot = Some(MacEncodedVideoSlot {
                                seq: hseq,
                                width: ew,
                                height: eh,
                                is_key,
                                is_hevc: enc.is_hevc(),
                                data: annex_b,
                            });
                        }
                    }
                }

                if (next_rgba_seq != 0 || encoded_slot.is_some())
                    && let Ok(mut g) = shared.mu.lock()
                {
                    if next_rgba_seq != 0 {
                        g.rgba_frame = Some((canvas_w, canvas_h, next_rgba_seq, canvas_rgba.clone()));
                    }
                    if let Some(slot) = encoded_slot {
                        while g.video_ring.len() >= MAC_ALL_COMP_RING_CAP {
                            g.video_ring.pop_front();
                        }
                        g.video_ring.push_back(slot);
                    }
                    shared.cv.notify_all();
                }
            }
        }

        let frame_budget = std::time::Duration::from_micros((1_000_000 / u64::from(fps)).max(8_000));
        let elapsed = tick_started.elapsed();
        if elapsed < frame_budget
            && let Ok(g) = shared.mu.lock()
        {
            let _ = shared.cv.wait_timeout(g, frame_budget - elapsed);
        }
    }
}

fn ensure_mac_all_displays_compositor_started(fps: u32) -> bool {
    use std::sync::atomic::Ordering;
    let mons = list_monitors();
    let active_mons: Vec<DesktopMonitorInfo> = mons
        .into_iter()
        .filter(|m| m.id != super::ALL_MONITORS_TARGET_ID && m.native_id != 0)
        .take(MAC_MAX_CONCURRENT_DISPLAYS)
        .collect();
    if active_mons.len() < 2 {
        return false;
    }

    let comp_fps = fps.clamp(15, 60);
    let mut started_any = false;
    for m in &active_mons {
        let did = m.native_id as u32;
        let rc = unsafe {
            kuku_macos_capture_start_ex(did, 1920, 1200, comp_fps, i32::from(m.is_primary))
        };
        if rc == 0 {
            started_any = true;
        }
    }
    if !started_any {
        return false;
    }

    let shared = mac_all_comp();
    shared.stop_requested.store(false, Ordering::Release);
    shared.target_fps.store(comp_fps, Ordering::Release);
    shared.last_poll_ms.store(now_monotonic_ms(), Ordering::Release);

    if !shared.worker_alive.swap(true, Ordering::AcqRel) {
        let worker_shared = std::sync::Arc::clone(shared);
        if std::thread::Builder::new()
            .name("kuku-mac-all-comp".into())
            .spawn(move || run_mac_all_displays_compositor(worker_shared))
            .is_err()
        {
            shared.worker_alive.store(false, Ordering::Release);
            return false;
        }
    } else {
        shared.cv.notify_all();
    }

    // On cold start (`latest_h264_seq == 0 && latest_rgba_seq == 0`), wait up to 75ms for frame #1
    // so `has_native_h264_ring("desktop-all")` and `take_captured_video(0)` succeed on tick #1.
    if shared.latest_h264_seq.load(Ordering::Acquire) == 0
        && shared.latest_rgba_seq.load(Ordering::Acquire) == 0
        && let Ok(mut g) = shared.mu.lock()
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(75);
        while g.video_ring.is_empty() && g.rgba_frame.is_none() {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let Ok((ng, _)) = shared.cv.wait_timeout(g, deadline - now) else {
                break;
            };
            g = ng;
        }
    }
    true
}

fn take_mac_all_comp_video(after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
    use std::sync::atomic::Ordering;
    let shared = mac_all_comp();
    shared.last_poll_ms.store(now_monotonic_ms(), Ordering::Release);
    if !shared.worker_alive.load(Ordering::Acquire) {
        let fps = shared.target_fps.load(Ordering::Acquire).clamp(15, 60);
        let _ = ensure_mac_all_displays_compositor_started(fps);
    }

    let guard = shared.mu.lock().ok()?;
    if guard.video_ring.is_empty() {
        drop(guard);
        if after_seq == 0 {
            shared.force_keyframe.store(true, Ordering::Release);
            shared.cv.notify_all();
        }
        return None;
    }

    let chosen = if after_seq == 0 {
        guard
            .video_ring
            .iter()
            .rev()
            .find(|s| s.is_key && !s.data.is_empty())
            .cloned()
    } else {
        let gap_detected = guard
            .video_ring
            .front()
            .is_some_and(|oldest| (oldest.seq.wrapping_sub(after_seq) as i32) > 1);
        let newer_idr = guard
            .video_ring
            .iter()
            .rev()
            .find(|s| (s.seq.wrapping_sub(after_seq) as i32) > 0 && s.is_key && !s.data.is_empty())
            .cloned();
        if newer_idr.is_some() {
            newer_idr
        } else if gap_detected {
            drop(guard);
            shared.force_keyframe.store(true, Ordering::Release);
            shared.cv.notify_all();
            return None;
        } else {
            guard
                .video_ring
                .iter()
                .find(|s| (s.seq.wrapping_sub(after_seq) as i32) > 0 && !s.data.is_empty())
                .cloned()
        }
    };
    drop(guard);

    let Some(slot) = chosen else {
        if after_seq == 0 {
            shared.force_keyframe.store(true, Ordering::Release);
            shared.cv.notify_all();
        }
        return None;
    };
    Some((
        slot.is_hevc,
        slot.width,
        slot.height,
        slot.seq,
        slot.is_key,
        slot.data,
    ))
}

fn take_mac_all_comp_rgba(since_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
    use std::sync::atomic::Ordering;
    let shared = mac_all_comp();
    shared.last_poll_ms.store(now_monotonic_ms(), Ordering::Release);
    if !shared.worker_alive.load(Ordering::Acquire) {
        let fps = shared.target_fps.load(Ordering::Acquire).clamp(15, 60);
        let _ = ensure_mac_all_displays_compositor_started(fps);
    }
    let guard = shared.mu.lock().ok()?;
    let (w, h, seq, ref rgba) = *guard.rgba_frame.as_ref()?;
    if seq == 0 || seq == since_seq {
        return None;
    }
    Some((w, h, seq, rgba.clone()))
}

pub(super) fn on_cursor_capture_changed(enabled: bool) {
    unsafe { kuku_macos_set_shows_cursor(enabled) };
    if let Some(shared) = MAC_ALL_COMP.get() {
        shared
            .force_keyframe
            .store(true, std::sync::atomic::Ordering::Release);
        shared.cv.notify_all();
    }
}

fn ensure_capture_alive_if_permitted() {
    if cfg!(test) {
        return;
    }
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        unsafe {
            if kuku_macos_preflight_screen_capture() == 0 {
                return;
            }
            kuku_macos_set_shows_cursor(super::is_cursor_capture_enabled());
        }
        let fps = mac_all_comp()
            .target_fps
            .load(std::sync::atomic::Ordering::Acquire)
            .clamp(15, 60);
        let _ = ensure_mac_all_displays_compositor_started(fps);
        return;
    }
    unsafe {
        let target_did = active_target as u32;
        if target_did != 0 {
            if kuku_macos_capture_is_active_for_display(target_did) != 0
                || kuku_macos_preflight_screen_capture() == 0
            {
                return;
            }
            kuku_macos_set_shows_cursor(super::is_cursor_capture_enabled());
            let packed = LAST_CAPTURE_SPEC.load(std::sync::atomic::Ordering::Acquire);
            let fps = if packed != 0 {
                ((packed & 0xFFFF_FFFF) as u32).clamp(30, 144)
            } else {
                60
            };
            let _ = kuku_macos_capture_start_ex(target_did, 1920, 1200, fps, 1);
            return;
        }
        if kuku_macos_capture_is_active() != 0 || kuku_macos_preflight_screen_capture() == 0 {
            return;
        }
        kuku_macos_set_shows_cursor(super::is_cursor_capture_enabled());
        let packed = LAST_CAPTURE_SPEC.load(std::sync::atomic::Ordering::Acquire);
        let (did, fps) = if packed != 0 {
            let d = (packed >> 32) as u32;
            let f = (packed & 0xFFFF_FFFF) as u32;
            (
                if d != 0 { d } else { CGMainDisplayID() },
                f.clamp(30, 144),
            )
        } else {
            (CGMainDisplayID(), 60)
        };
        let _ = kuku_macos_capture_start_ex(did, 1920, 1200, fps, 1);
    }
}

pub fn ensure_capture_started(monitor: &DesktopMonitorInfo, fps: u32) -> bool {
    if cfg!(test) {
        return false;
    }
    unsafe { kuku_macos_set_shows_cursor(super::is_cursor_capture_enabled()) };
    let desired_fps = fps.max(monitor.refresh_rate.clamp(30, 144)).clamp(30, 144);
    if monitor.id == super::ALL_MONITORS_TARGET_ID {
        if ensure_mac_all_displays_compositor_started(desired_fps) {
            set_active_mac_target(MAC_TARGET_ALL_DISPLAYS);
            return true;
        }
        let mons = list_monitors();
        if let Some(first) = mons
            .iter()
            .find(|m| m.id != super::ALL_MONITORS_TARGET_ID && m.native_id != 0)
        {
            let did = first.native_id as u32;
            set_active_mac_target(u64::from(did));
            LAST_CAPTURE_SPEC.store(
                (u64::from(did) << 32) | u64::from(desired_fps),
                std::sync::atomic::Ordering::Release,
            );
            return unsafe { kuku_macos_capture_start_ex(did, 1920, 1200, desired_fps, 1) == 0 };
        }
        return false;
    }

    let did = if monitor.native_id != 0 {
        monitor.native_id as u32
    } else {
        unsafe { CGMainDisplayID() }
    };
    set_active_mac_target(u64::from(did));
    LAST_CAPTURE_SPEC.store(
        (u64::from(did) << 32) | u64::from(desired_fps),
        std::sync::atomic::Ordering::Release,
    );
    let rc = unsafe { kuku_macos_capture_start_ex(did, 1920, 1200, desired_fps, 1) };
    rc == 0
}

pub fn stop_capture() {
    use std::sync::atomic::Ordering;
    set_active_mac_target(0);
    if let Some(shared) = MAC_ALL_COMP.get() {
        shared.stop_requested.store(true, Ordering::Release);
        shared.latest_rgba_seq.store(0, Ordering::Release);
        shared.latest_h264_seq.store(0, Ordering::Release);
        if let Ok(mut g) = shared.mu.lock() {
            g.rgba_frame = None;
            g.video_ring.clear();
        }
        shared.cv.notify_all();
    }
    unsafe { kuku_macos_capture_stop() };
}

pub fn set_h264_mode(enabled: bool) {
    use std::sync::atomic::Ordering;
    let shared = mac_all_comp();
    let prev = shared.prefer_h264.swap(enabled, Ordering::AcqRel);
    if prev != enabled {
        shared.force_keyframe.store(true, Ordering::Release);
        if !enabled {
            shared.latest_h264_seq.store(0, Ordering::Release);
            if let Ok(mut g) = shared.mu.lock() {
                g.video_ring.clear();
            }
        }
        shared.cv.notify_all();
    }
    unsafe { kuku_macos_capture_set_h264_mode(i32::from(enabled)) };
}

pub fn set_hevc_mode(enabled: bool) {
    use std::sync::atomic::Ordering;
    let shared = mac_all_comp();
    let prev = shared.prefer_hevc.swap(enabled, Ordering::AcqRel);
    if prev != enabled {
        shared.force_keyframe.store(true, Ordering::Release);
        shared.latest_h264_seq.store(0, Ordering::Release);
        if let Ok(mut g) = shared.mu.lock() {
            g.video_ring.clear();
        }
        shared.cv.notify_all();
    }
    unsafe { kuku_macos_capture_set_hevc_mode(i32::from(enabled)) };
}

pub fn set_h264_bitrate(bitrate_bps: u32) {
    mac_all_comp().bitrate_bps.store(
        bitrate_bps.clamp(100_000, 60_000_000),
        std::sync::atomic::Ordering::Release,
    );
    unsafe { kuku_macos_capture_set_h264_bitrate(bitrate_bps) };
}

pub fn set_max_height(max_h: u32) {
    use std::sync::atomic::Ordering;
    let norm = if max_h > 0 && max_h < 720 { 720 } else { max_h };
    let shared = mac_all_comp();
    if shared.max_short_edge.swap(norm, Ordering::AcqRel) != norm {
        shared.force_keyframe.store(true, Ordering::Release);
        shared.cv.notify_all();
    }
    unsafe { kuku_macos_capture_set_max_height(max_h) };
}

pub fn set_capture_fps(fps: u32) {
    let shared = mac_all_comp();
    shared
        .target_fps
        .store(fps.clamp(15, 60), std::sync::atomic::Ordering::Release);
    shared.cv.notify_all();
    unsafe { kuku_macos_capture_set_fps(fps) };
}

pub fn request_h264_keyframe() {
    ensure_capture_alive_if_permitted();
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        let shared = mac_all_comp();
        shared
            .force_keyframe
            .store(true, std::sync::atomic::Ordering::Release);
        shared.cv.notify_all();
        return;
    }
    let did = active_target as u32;
    if did != 0 {
        unsafe { kuku_macos_capture_request_h264_keyframe_for_display(did) };
    } else {
        unsafe { kuku_macos_capture_request_h264_keyframe() };
    }
}

pub fn wake_capture(wake_fps: u32) {
    if let Some(shared) = MAC_ALL_COMP.get() {
        let cur = shared.target_fps.load(std::sync::atomic::Ordering::Acquire);
        let next = wake_fps.clamp(15, 60);
        if next > cur {
            shared
                .target_fps
                .store(next, std::sync::atomic::Ordering::Release);
        }
        shared.cv.notify_all();
    }
    unsafe { kuku_macos_capture_wake(wake_fps) };
}

pub fn take_captured_video(after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
    ensure_capture_alive_if_permitted();
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        return take_mac_all_comp_video(after_seq);
    }
    let did = active_target as u32;
    let mut w = 0u32;
    let mut h = 0u32;
    let mut seq = 0u32;
    let mut is_key = 0u8;
    let mut is_hevc = 0u8;
    let mut ptr_out: *mut u8 = ptr::null_mut();
    let mut len_out: usize = 0;
    let ok = unsafe {
        kuku_macos_capture_take_video_for_display(
            did,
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
    take_captured_video(after_seq).map(|(_, w, h, seq, is_key, data)| (w, h, seq, is_key, data))
}

pub fn latest_capture_seq() -> u32 {
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        let shared = mac_all_comp();
        shared
            .last_poll_ms
            .store(now_monotonic_ms(), std::sync::atomic::Ordering::Release);
        return shared
            .latest_rgba_seq
            .load(std::sync::atomic::Ordering::Acquire);
    }
    unsafe { kuku_macos_capture_latest_seq_for_display(active_target as u32) }
}

pub fn latest_h264_seq() -> u32 {
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        let shared = mac_all_comp();
        shared
            .last_poll_ms
            .store(now_monotonic_ms(), std::sync::atomic::Ordering::Release);
        return shared
            .latest_h264_seq
            .load(std::sync::atomic::Ordering::Acquire);
    }
    unsafe { kuku_macos_capture_latest_h264_seq_for_display(active_target as u32) }
}

pub fn take_captured_rgba(since_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
    ensure_capture_alive_if_permitted();
    let active_target = current_active_mac_target();
    if active_target == MAC_TARGET_ALL_DISPLAYS {
        return take_mac_all_comp_rgba(since_seq);
    }
    let did = active_target as u32;
    let mut w = 0u32;
    let mut h = 0u32;
    let mut seq = 0u32;
    let mut ptr_out: *mut u8 = ptr::null_mut();
    let mut len_out: usize = 0;
    let ok = unsafe {
        kuku_macos_capture_take_rgba_for_display(
            did,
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

/// Maps KRP `WHEEL_PHASE_*` & `WHEEL_MOMENTUM_*` nibbles from `WheelScroll::phase_flags` into
/// Quartz `(CGScrollPhase, CGMomentumScrollPhase)` values for `kCGScrollWheelEventScrollPhase (99)`
/// and `kCGScrollWheelEventMomentumPhase (123)`.
fn decode_macos_cg_wheel_phases(phase_flags: u8) -> (i64, i64) {
    let (sp, mp) = kuku_proto::unpack_wheel_phase_flags(phase_flags);
    let cg_scroll_phase = match sp {
        kuku_proto::WHEEL_PHASE_BEGAN => 1,
        kuku_proto::WHEEL_PHASE_CHANGED => 2,
        kuku_proto::WHEEL_PHASE_ENDED => 4,
        kuku_proto::WHEEL_PHASE_CANCELLED => 8,
        kuku_proto::WHEEL_PHASE_MAY_BEGIN => 128,
        _ => 0,
    };
    let cg_momentum_phase = match mp {
        kuku_proto::WHEEL_MOMENTUM_BEGIN => 1,
        kuku_proto::WHEEL_MOMENTUM_CONTINUE => 2,
        kuku_proto::WHEEL_MOMENTUM_END => 3,
        _ => 0,
    };
    (cg_scroll_phase, cg_momentum_phase)
}

/// Converts KRP wheel scroll deltas into Quartz `CGEventCreateScrollWheelEvent2` parameters
/// `(units, wheel1_y, wheel2_x, is_continuous, precise_dy, precise_dx)`:
/// - `line_units = true`: discrete notched mouse wheel (`kCGScrollEventUnitLine`, `is_continuous = false`),
///   preserving small fractional notches (`|d| >= 0.05` -> `±1` line) without rounding to `0`.
/// - `line_units = false`: smooth pixel-accurate trackpad / 2-finger gesture (`kCGScrollEventUnitPixel`,
///   `is_continuous = true`), preserving exact sub-pixel `f64` `PointDeltaAxis1/2` values so gentle
///   `< 0.5px` trackpad glides never stall in a rounding deadzone and never invert direction.
/// - When `has_phase_boundary` is `true` (`Began` / `Ended` / `Cancelled` / `MayBegin` / `MomentumEnd`),
///   zero-delta `(0.0, 0.0)` phase packets are preserved so Safari/Finder/NSScrollView finish swipe-back,
///   rubber-band, and page-snap animations cleanly.
fn quantize_macos_scroll_wheel_with_phase(
    line_units: bool,
    dx: f32,
    dy: f32,
    has_phase_boundary: bool,
) -> Option<(u32, i32, i32, bool, f64, f64)> {
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    if dx.abs() < 0.005 && dy.abs() < 0.005 {
        if has_phase_boundary && !line_units {
            return Some((K_CG_SCROLL_UNIT_PIXEL, 0, 0, true, 0.0, 0.0));
        }
        return None;
    }
    if line_units {
        let quantize_line = |v: f32| -> i32 {
            if v.abs() < 0.05 {
                0
            } else {
                let r = v.round().clamp(-120.0, 120.0) as i32;
                if r != 0 {
                    r
                } else if v > 0.0 {
                    1
                } else {
                    -1
                }
            }
        };
        let wy = quantize_line(dy);
        let wx = quantize_line(dx);
        if wy == 0 && wx == 0 {
            return None;
        }
        Some((
            K_CG_SCROLL_UNIT_LINE,
            wy,
            wx,
            false,
            f64::from(wy),
            f64::from(wx),
        ))
    } else {
        let py = f64::from(dy).clamp(-2400.0, 2400.0);
        let px = f64::from(dx).clamp(-2400.0, 2400.0);
        let quantize_px = |v: f64| -> i32 {
            if v.abs() < 0.05 {
                0
            } else {
                let r = v.round() as i32;
                if r != 0 {
                    r
                } else if v > 0.0 {
                    1
                } else {
                    -1
                }
            }
        };
        let wy = quantize_px(py);
        let wx = quantize_px(px);
        if wy == 0 && wx == 0 && py.abs() < 0.05 && px.abs() < 0.05 && !has_phase_boundary {
            return None;
        }
        Some((K_CG_SCROLL_UNIT_PIXEL, wy, wx, true, py, px))
    }
}

#[cfg(test)]
fn quantize_macos_scroll_wheel(
    line_units: bool,
    dx: f32,
    dy: f32,
) -> Option<(u32, i32, i32, bool, f64, f64)> {
    quantize_macos_scroll_wheel_with_phase(line_units, dx, dy, false)
}

#[inline]
unsafe fn apply_cg_keyboard_flags(ev: *mut c_void, explicit_mod_flags: u64, fn_globe_held: bool) {
    let intrinsic = unsafe { CGEventGetFlags(ev.cast()) } & !K_CG_EXPLICIT_MODIFIER_CLEAR_MASK;
    let fn_bit = if fn_globe_held {
        K_CG_EVENT_FLAG_SECONDARY_FN
    } else {
        0
    };
    unsafe {
        CGEventSetFlags(ev, intrinsic | explicit_mod_flags | fn_bit);
        CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, KUKU_SYNTHETIC_EVENT_MAGIC);
    }
}

fn post_mouse_event_with_flags(
    ev_type: u32,
    pt: CGPoint,
    button: u32,
    click_state: Option<i64>,
    rel_delta: Option<(i64, i64)>,
    cg_flags: u64,
) {
    if cfg!(test) {
        return;
    }
    unsafe {
        let src = CGEventSourceCreate(1);
        let ev = CGEventCreateMouseEvent(src, ev_type, pt, button);
        if !ev.is_null() {
            CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, KUKU_SYNTHETIC_EVENT_MAGIC);
            if let Some(cs) = click_state {
                CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_CLICK_STATE, cs);
            }
            if let Some((dx, dy)) = rel_delta {
                CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_X, dx);
                CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_Y, dy);
            }
            if cg_flags != 0 {
                CGEventSetFlags(ev, cg_flags);
            }
            CGEventPost(K_CG_HID_EVENT_TAP, ev);
            CFRelease(ev.cast());
        }
        if !src.is_null() {
            CFRelease(src);
        }
    }
}

/// Resolves live global Quartz point bounds `(origin_x, origin_y, width, height)` for `monitor`,
/// preserving negative `origin_x` / `origin_y` when an external display is arranged to the left
/// of or above the primary display in macOS System Settings -> Displays.
fn resolve_live_monitor_bounds_f64(monitor: &DesktopMonitorInfo) -> (f64, f64, f64, f64) {
    if !cfg!(test) {
        if monitor.id == super::ALL_MONITORS_TARGET_ID {
            if let Some(vb) = super::compute_virtual_desktop_bounds(&list_monitors()) {
                return (
                    f64::from(vb.origin_x),
                    f64::from(vb.origin_y),
                    f64::from(vb.width.max(1)),
                    f64::from(vb.height.max(1)),
                );
            }
        } else if monitor.native_id != 0 {
            let b = unsafe { CGDisplayBounds(monitor.native_id as u32) };
            if b.size.width >= 64.0
                && b.size.height >= 64.0
                && b.origin.x.is_finite()
                && b.origin.y.is_finite()
            {
                return (b.origin.x, b.origin.y, b.size.width, b.size.height);
            }
        }
    }
    (
        f64::from(monitor.origin_x),
        f64::from(monitor.origin_y),
        f64::from(monitor.width.max(1)),
        f64::from(monitor.height.max(1)),
    )
}

/// Maps absolute (`0..=65535`) or relative (`dx, dy`) KRP pointer coordinates onto global Quartz
/// display space `[origin_x, origin_x + width - 1] × [origin_y, origin_y + height - 1]` with zero
/// clamping to `>= 0.0` so monitors arranged left of or above `CGMainDisplayID()` are pixel-exact.
#[allow(clippy::too_many_arguments)]
fn compute_macos_pointer_target(
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    relative: bool,
    x_or_dx: i32,
    y_or_dy: i32,
    state: &mut DesktopInputState,
    live_cursor: Option<(f64, f64)>,
) -> (f64, f64) {
    let span_x = (width - 1.0).max(0.0);
    let span_y = (height - 1.0).max(0.0);
    let max_x = origin_x + span_x;
    let max_y = origin_y + span_y;

    let (gx, gy) = if relative {
        let out_of_target_bounds = !state.seeded_abs
            || state.last_abs_x < origin_x
            || state.last_abs_x > max_x
            || state.last_abs_y < origin_y
            || state.last_abs_y > max_y;
        if out_of_target_bounds {
            if let Some((cx, cy)) = live_cursor
                && cx >= origin_x
                && cx <= max_x
                && cy >= origin_y
                && cy <= max_y
            {
                state.last_abs_x = cx;
                state.last_abs_y = cy;
            } else {
                state.last_abs_x = (origin_x + width * 0.5).clamp(origin_x, max_x);
                state.last_abs_y = (origin_y + height * 0.5).clamp(origin_y, max_y);
            }
            state.seeded_abs = true;
        }
        (
            (state.last_abs_x + f64::from(x_or_dx)).clamp(origin_x, max_x),
            (state.last_abs_y + f64::from(y_or_dy)).clamp(origin_y, max_y),
        )
    } else {
        let nx = f64::from(x_or_dx.clamp(0, 65_535)) / 65_535.0;
        let ny = f64::from(y_or_dy.clamp(0, 65_535)) / 65_535.0;
        (origin_x + nx * span_x, origin_y + ny * span_y)
    };
    state.last_abs_x = gx;
    state.last_abs_y = gy;
    state.seeded_abs = true;
    (gx, gy)
}

fn post_mouse_event_ex(
    ev_type: u32,
    pt: CGPoint,
    button: u32,
    click_state: Option<i64>,
    rel_delta: Option<(i64, i64)>,
) {
    post_mouse_event_with_flags(ev_type, pt, button, click_state, rel_delta, 0);
}

fn modifiers_to_cg_flags(modifiers: u8) -> u64 {
    let mut f = 0u64;
    if (modifiers & (0x01 | 0x10)) != 0 {
        f |= K_CG_EVENT_FLAG_CONTROL;
    }
    if (modifiers & (0x02 | 0x20)) != 0 {
        f |= K_CG_EVENT_FLAG_SHIFT;
    }
    if (modifiers & (0x04 | 0x40)) != 0 {
        f |= K_CG_EVENT_FLAG_ALTERNATE;
    }
    if (modifiers & (0x08 | 0x80)) != 0 {
        f |= K_CG_EVENT_FLAG_COMMAND;
    }
    f
}

fn current_quartz_cursor_pos() -> Option<(f64, f64)> {
    unsafe {
        let ev = CGEventCreate(ptr::null());
        if ev.is_null() {
            return None;
        }
        let pt = CGEventGetLocation(ev);
        CFRelease(ev.cast());
        Some((pt.x, pt.y))
    }
}

/// Unconditionally releases all held macOS modifier keys (`Cmd`, `Shift`, `Option`, `Control`)
/// and clears global HID modifier flags (`kCGEventFlagsChanged` = `0`; `docs/11` §8.4).
pub fn release_all_modifiers() {
    if cfg!(test) {
        return;
    }
    unsafe {
        let src = CGEventSourceCreate(1);
        for kc in [55u16, 54, 56, 60, 58, 61, 59, 62, 63] {
            let ev = CGEventCreateKeyboardEvent(src, kc, false);
            if !ev.is_null() {
                CGEventSetFlags(ev, 0);
                CGEventSetIntegerValueField(
                    ev,
                    K_CG_EVENT_SOURCE_USER_DATA,
                    KUKU_SYNTHETIC_EVENT_MAGIC,
                );
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev.cast());
            }
        }
        let flags_ev = CGEventCreateKeyboardEvent(src, 55, false);
        if !flags_ev.is_null() {
            CGEventSetType(flags_ev, K_CG_EVENT_FLAGS_CHANGED);
            CGEventSetFlags(flags_ev, 0);
            CGEventSetIntegerValueField(
                flags_ev,
                K_CG_EVENT_SOURCE_USER_DATA,
                KUKU_SYNTHETIC_EVENT_MAGIC,
            );
            CGEventPost(K_CG_HID_EVENT_TAP, flags_ev);
            CFRelease(flags_ev.cast());
        }
        if !src.is_null() {
            CFRelease(src);
        }
    }
}

/// Computes the integer `CGEvent` mouse delta `(K_CG_MOUSE_EVENT_DELTA_X, K_CG_MOUSE_EVENT_DELTA_Y)`
/// for both relative and absolute pointer packets so macOS WindowServer reliably clears
/// `[NSCursor setHiddenUntilMouseMoves:YES]` and updates hover cursor shapes in Controller Cursor mode.
fn compute_macos_mouse_event_delta(
    relative: bool,
    raw_xy: (i32, i32),
    prev_abs: Option<(f64, f64)>,
    target_pt: (f64, f64),
) -> Option<(i64, i64)> {
    if relative {
        Some((i64::from(raw_xy.0), i64::from(raw_xy.1)))
    } else {
        let (dx, dy) = if let Some((prev_x, prev_y)) = prev_abs {
            (
                (target_pt.0 - prev_x).round() as i64,
                (target_pt.1 - prev_y).round() as i64,
            )
        } else {
            (1, 0)
        };
        if dx != 0 || dy != 0 {
            Some((dx, dy))
        } else {
            None
        }
    }
}

/// Posts a zero-displacement `kCGEventMouseMoved` with non-zero `K_CG_MOUSE_EVENT_DELTA_X = 1`
/// at the exact current Quartz cursor position so macOS WindowServer immediately clears
/// `[NSCursor setHiddenUntilMouseMoves:YES]` after synthetic keystrokes in Locked Mouse mode
/// (`showsCursor = YES`) without moving the cursor by even a single pixel.
fn unobscure_cursor_after_keystroke_if_captured(
    monitor: &DesktopMonitorInfo,
    state: &DesktopInputState,
) {
    if cfg!(test) || !super::is_cursor_capture_enabled() || state.last_buttons != 0 {
        return;
    }
    let (px, py) = if state.seeded_abs {
        (state.last_abs_x, state.last_abs_y)
    } else if let Some(cur) = current_quartz_cursor_pos() {
        cur
    } else {
        let (ox, oy, mw, mh) = resolve_live_monitor_bounds_f64(monitor);
        (ox + mw * 0.5, oy + mh * 0.5)
    };
    post_mouse_event_with_flags(
        K_CG_EVENT_MOUSE_MOVED,
        CGPoint { x: px, y: py },
        K_CG_MOUSE_BUTTON_LEFT,
        None,
        Some((1, 0)),
        modifiers_to_cg_flags(state.held_modifier_mask),
    );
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
            if *relative && *x_or_dx == 0 && *y_or_dy == 0 && state.last_buttons == *buttons {
                return Ok(());
            }
            let (ox, oy, mw, mh) = resolve_live_monitor_bounds_f64(monitor);
            let now_ms = now_monotonic_ms();
            let live_cur = if *relative && !cfg!(test) {
                current_quartz_cursor_pos()
            } else {
                None
            };
            if *relative
                && let Some((cx, cy)) = live_cur
                && (!state.seeded_abs || now_ms.saturating_sub(state.last_rel_move_ms) > 120)
            {
                state.last_abs_x = cx;
                state.last_abs_y = cy;
                state.seeded_abs = true;
            }
            let prev_abs = state.seeded_abs.then_some((state.last_abs_x, state.last_abs_y));
            let (gx, gy) = compute_macos_pointer_target(
                ox,
                oy,
                mw,
                mh,
                *relative,
                *x_or_dx,
                *y_or_dy,
                state,
                live_cur,
            );
            if *relative && (*x_or_dx != 0 || *y_or_dy != 0) {
                state.last_rel_move_ms = now_ms;
            }
            let pt = CGPoint { x: gx, y: gy };
            let prev = state.last_buttons;
            let cur = *buttons;
            let changed = prev ^ cur;

            let rel_delta =
                compute_macos_mouse_event_delta(*relative, (*x_or_dx, *y_or_dy), prev_abs, (gx, gy));
            let cg_flags = modifiers_to_cg_flags(state.held_modifier_mask);

            if (changed & 0x01) != 0 {
                if !cfg!(test) {
                    unsafe {
                        kuku_macos_notify_left_button_state(i32::from((cur & 0x01) != 0));
                    }
                }
                if (cur & 0x01) != 0 {
                    let now_ms = now_monotonic_ms();
                    let dist = (gx - state.last_left_down_x).hypot(gy - state.last_left_down_y);
                    if state.last_left_down_ms > 0
                        && now_ms.saturating_sub(state.last_left_down_ms) <= 460
                        && dist <= 8.0
                    {
                        state.left_click_count = (state.left_click_count + 1).min(3);
                    } else {
                        state.left_click_count = 1;
                    }
                    state.last_left_down_ms = now_ms;
                    state.last_left_down_x = gx;
                    state.last_left_down_y = gy;
                    post_mouse_event_with_flags(
                        K_CG_EVENT_LEFT_MOUSE_DOWN,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                        Some(state.left_click_count),
                        rel_delta,
                        cg_flags,
                    );
                } else {
                    let cs = state.left_click_count.max(1);
                    post_mouse_event_with_flags(
                        K_CG_EVENT_LEFT_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                        Some(cs),
                        rel_delta,
                        cg_flags,
                    );
                }
            }
            if (changed & 0x02) != 0 {
                let ev = if (cur & 0x02) != 0 {
                    K_CG_EVENT_RIGHT_MOUSE_DOWN
                } else {
                    K_CG_EVENT_RIGHT_MOUSE_UP
                };
                post_mouse_event_with_flags(ev, pt, K_CG_MOUSE_BUTTON_RIGHT, Some(1), rel_delta, cg_flags);
            }
            if (changed & 0x04) != 0 {
                let ev = if (cur & 0x04) != 0 {
                    K_CG_EVENT_OTHER_MOUSE_DOWN
                } else {
                    K_CG_EVENT_OTHER_MOUSE_UP
                };
                post_mouse_event_with_flags(ev, pt, K_CG_MOUSE_BUTTON_CENTER, Some(1), rel_delta, cg_flags);
            }
            if (changed & 0x08) != 0 {
                let ev = if (cur & 0x08) != 0 {
                    K_CG_EVENT_OTHER_MOUSE_DOWN
                } else {
                    K_CG_EVENT_OTHER_MOUSE_UP
                };
                post_mouse_event_with_flags(ev, pt, K_CG_MOUSE_BUTTON_X1, Some(1), rel_delta, cg_flags);
            }
            if (changed & 0x10) != 0 {
                let ev = if (cur & 0x10) != 0 {
                    K_CG_EVENT_OTHER_MOUSE_DOWN
                } else {
                    K_CG_EVENT_OTHER_MOUSE_UP
                };
                post_mouse_event_with_flags(ev, pt, K_CG_MOUSE_BUTTON_X2, Some(1), rel_delta, cg_flags);
            }
            if changed == 0 {
                if (cur & 0x01) != 0 {
                    post_mouse_event_with_flags(
                        K_CG_EVENT_LEFT_MOUSE_DRAGGED,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                        Some(state.left_click_count.max(1)),
                        rel_delta,
                        cg_flags,
                    );
                } else if (cur & 0x02) != 0 {
                    post_mouse_event_with_flags(
                        K_CG_EVENT_RIGHT_MOUSE_DRAGGED,
                        pt,
                        K_CG_MOUSE_BUTTON_RIGHT,
                        None,
                        rel_delta,
                        cg_flags,
                    );
                } else if (cur & 0x04) != 0 {
                    post_mouse_event_with_flags(
                        K_CG_EVENT_OTHER_MOUSE_DRAGGED,
                        pt,
                        K_CG_MOUSE_BUTTON_CENTER,
                        None,
                        rel_delta,
                        cg_flags,
                    );
                } else {
                    post_mouse_event_with_flags(
                        K_CG_EVENT_MOUSE_MOVED,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                        None,
                        rel_delta,
                        cg_flags,
                    );
                }
            }
            state.last_buttons = cur;
        }
        KrpInputPacket::Multitouch { normalized, slots } => {
            // Mobile phone controlling a macOS desktop: map active primary finger to Left Mouse,
            // while ignoring idle `(0, 0)` touch-release sweeps so the Mac's physical mouse is never reset.
            if let Some(synthetic) =
                super::translate_desktop_multitouch_packet(monitor, state, *normalized, slots)
            {
                return dispatch_input(monitor, state, &synthetic);
            }
        }
        KrpInputPacket::WheelScroll {
            line_units,
            dx,
            dy,
            phase_flags,
        } => {
            let (cg_scroll_phase, cg_momentum_phase) = decode_macos_cg_wheel_phases(*phase_flags);
            let has_phase = cg_scroll_phase != 0 || cg_momentum_phase != 0;
            if let Some((unit, wy, wx, is_continuous, py, px)) =
                quantize_macos_scroll_wheel_with_phase(*line_units, *dx, *dy, has_phase)
                && !cfg!(test)
            {
                let flags = modifiers_to_cg_flags(state.held_modifier_mask);
                unsafe {
                    let src = CGEventSourceCreate(1);
                    let ev = CGEventCreateScrollWheelEvent2(src, unit, 2, wy, wx, 0);
                    if !ev.is_null() {
                        CGEventSetIntegerValueField(
                            ev,
                            K_CG_EVENT_SOURCE_USER_DATA,
                            KUKU_SYNTHETIC_EVENT_MAGIC,
                        );
                        CGEventSetIntegerValueField(
                            ev,
                            K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS,
                            i64::from(is_continuous),
                        );
                        if is_continuous {
                            CGEventSetDoubleValueField(
                                ev,
                                K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                                py,
                            );
                            CGEventSetDoubleValueField(
                                ev,
                                K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
                                px,
                            );
                        }
                        if cg_scroll_phase != 0 {
                            CGEventSetIntegerValueField(
                                ev,
                                K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE,
                                cg_scroll_phase,
                            );
                        }
                        if cg_momentum_phase != 0 || cg_scroll_phase != 0 {
                            CGEventSetIntegerValueField(
                                ev,
                                K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE,
                                cg_momentum_phase,
                            );
                        }
                        if flags != 0 {
                            CGEventSetFlags(ev, flags);
                        }
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev.cast());
                    }
                    if !src.is_null() {
                        CFRelease(src);
                    }
                }
            }
        }
        KrpInputPacket::TrackpadGesture {
            kind,
            phase,
            value,
            aux_value,
        } => {
            use kuku_proto::TrackpadGestureKind;
            match kind {
                TrackpadGestureKind::Magnify
                | TrackpadGestureKind::Rotate
                | TrackpadGestureKind::SmartMagnify
                | TrackpadGestureKind::SwipeNav => {
                    if !cfg!(test) {
                        let (gx, gy) = if state.seeded_abs {
                            (state.last_abs_x, state.last_abs_y)
                        } else if let Some(cur) = current_quartz_cursor_pos() {
                            cur
                        } else {
                            let (ox, oy, mw, mh) = resolve_live_monitor_bounds_f64(monitor);
                            (ox + mw * 0.5, oy + mh * 0.5)
                        };
                        let cg_flags = modifiers_to_cg_flags(state.held_modifier_mask);
                        unsafe {
                            kuku_macos_post_trackpad_gesture(
                                *kind as u8,
                                *phase as u8,
                                *value,
                                *aux_value,
                                gx,
                                gy,
                                cg_flags,
                            );
                        }
                    }
                }
                TrackpadGestureKind::MissionControl => {
                    if !cfg!(test) {
                        unsafe {
                            let _ = kuku_macos_trigger_dock_action(1);
                        }
                    }
                }
                TrackpadGestureKind::AppExpose => {
                    if !cfg!(test) {
                        unsafe {
                            let _ = kuku_macos_trigger_dock_action(3);
                        }
                    }
                }
                TrackpadGestureKind::Launchpad => {
                    if !cfg!(test) {
                        unsafe {
                            let _ = kuku_macos_trigger_dock_action(4);
                        }
                    }
                }
                TrackpadGestureKind::ShowDesktop => {
                    if !cfg!(test) {
                        unsafe {
                            let _ = kuku_macos_trigger_dock_action(2);
                        }
                    }
                }
                TrackpadGestureKind::SwitchSpace => {
                    if *value < -0.05 {
                        tap_macos_combo(0x7B, K_CG_EVENT_FLAG_CONTROL);
                    } else if *value > 0.05 {
                        tap_macos_combo(0x7C, K_CG_EVENT_FLAG_CONTROL);
                    }
                }
                TrackpadGestureKind::LookupQuickLook => {
                    tap_macos_combo(0x02, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_CONTROL);
                }
            }
        }
        KrpInputPacket::HidKey {
            usb_hid_usage,
            pressed,
            modifiers,
            ..
        } => {
            if let Some(nx_media) = super::macos_media_nx_keytype(*usb_hid_usage) {
                if !cfg!(test) {
                    unsafe {
                        kuku_macos_post_media_key(nx_media, i32::from(*pressed));
                    }
                }
                return Ok(());
            }
            if *usb_hid_usage == 0xEE {
                // Apple Magic Keyboard `Fn / Globe` (`kVK_Function = 0x3F`): emits `kCGEventFlagsChanged`
                // with `kCGEventFlagMaskSecondaryFn` so `Globe+E` (Emoji), `Globe+F` (Fullscreen),
                // `Globe+C` (Control Center), and single-tap Globe IME switch work natively!
                state.fn_globe_held = *pressed;
                if !cfg!(test) {
                    let flags = modifiers_to_cg_flags(*modifiers | state.held_modifier_mask)
                        | if *pressed {
                            K_CG_EVENT_FLAG_SECONDARY_FN
                        } else {
                            0
                        };
                    unsafe {
                        let src = CGEventSourceCreate(1);
                        let ev = CGEventCreateKeyboardEvent(src, 0x3F, *pressed);
                        if !ev.is_null() {
                            CGEventSetType(ev, K_CG_EVENT_FLAGS_CHANGED);
                            CGEventSetFlags(ev, flags);
                            CGEventSetIntegerValueField(
                                ev,
                                K_CG_EVENT_SOURCE_USER_DATA,
                                KUKU_SYNTHETIC_EVENT_MAGIC,
                            );
                            CGEventPost(K_CG_HID_EVENT_TAP, ev);
                            CFRelease(ev.cast());
                        }
                        if !src.is_null() {
                            CFRelease(src);
                        }
                    }
                }
                return Ok(());
            }
            if (0xE0..=0xE7).contains(usb_hid_usage) {
                let bit = 1u8 << (*usb_hid_usage - 0xE0);
                if *pressed {
                    state.held_modifier_mask |= bit;
                } else {
                    state.held_modifier_mask &= !bit;
                }
            }
            if let Some(kc) = hid_usage_to_macos_keycode(*usb_hid_usage) {
                let flags = modifiers_to_cg_flags(*modifiers | state.held_modifier_mask);
                if !cfg!(test) {
                    unsafe {
                        // kCGEventSourceStateHIDSystemState = 1 ensures clean delivery without inheriting
                        // stale host modifier state across AppKit, Electron, and terminal apps, while
                        // `apply_cg_keyboard_flags` preserves intrinsic Arrow/F-key SecondaryFn/NumericPad flags.
                        let src = CGEventSourceCreate(1);
                        let ev = CGEventCreateKeyboardEvent(src, kc, *pressed);
                        if !ev.is_null() {
                            apply_cg_keyboard_flags(ev, flags, state.fn_globe_held);
                            CGEventPost(K_CG_HID_EVENT_TAP, ev);
                            CFRelease(ev.cast());
                        }
                        if !src.is_null() {
                            CFRelease(src);
                        }
                    }
                }
                unobscure_cursor_after_keystroke_if_captured(monitor, state);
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
                            CGEventSetIntegerValueField(
                                down,
                                K_CG_EVENT_SOURCE_USER_DATA,
                                KUKU_SYNTHETIC_EVENT_MAGIC,
                            );
                            CGEventKeyboardSetUnicodeString(down, chunk.len(), chunk.as_ptr());
                            CGEventPost(K_CG_HID_EVENT_TAP, down);
                            CFRelease(down.cast());
                        }
                        let up = CGEventCreateKeyboardEvent(src, 0, false);
                        if !up.is_null() {
                            CGEventSetFlags(up, 0);
                            CGEventSetIntegerValueField(
                                up,
                                K_CG_EVENT_SOURCE_USER_DATA,
                                KUKU_SYNTHETIC_EVENT_MAGIC,
                            );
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
                        apply_cg_keyboard_flags(down, 0, false);
                        CGEventPost(K_CG_HID_EVENT_TAP, down);
                        CFRelease(down.cast());
                    }
                    let up = CGEventCreateKeyboardEvent(src, keycode, false);
                    if !up.is_null() {
                        apply_cg_keyboard_flags(up, 0, false);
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
            if !text.is_empty() {
                unobscure_cursor_after_keystroke_if_captured(monitor, state);
            }
        }
        KrpInputPacket::NavAction(code) => match code {
            NavActionCode::LockScreen => {
                lock_macos_screen_immediate();
            }
            NavActionCode::WakeScreen => {
                let mut cmd = Command::new("caffeinate");
                cmd.args(["-u", "-t", "2"]);
                spawn_reaped_macos_child(cmd);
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
                        lock_flags: 0,
                    },
                );
                let _ = dispatch_input(
                    monitor,
                    state,
                    &KrpInputPacket::HidKey {
                        usb_hid_usage: 0x29,
                        pressed: false,
                        modifiers: 0,
                        lock_flags: 0,
                    },
                );
            }
            _ => {}
        },
        KrpInputPacket::Gamepad { .. } => {}
        KrpInputPacket::ReleaseAll => {
            release_all_modifiers();
            state.held_modifier_mask = 0;
            state.fn_globe_held = false;
            state.pinch_zoom_accum = 0.0;
            state.multitouch_down = false;
            let held_btns = state.last_buttons;
            state.last_buttons = 0;
            if held_btns != 0 && !cfg!(test) {
                let (rx, ry) = if state.seeded_abs {
                    (state.last_abs_x, state.last_abs_y)
                } else {
                    current_quartz_cursor_pos().unwrap_or((
                        (monitor.origin_x as f64) + (monitor.width as f64) * 0.5,
                        (monitor.origin_y as f64) + (monitor.height as f64) * 0.5,
                    ))
                };
                let pt = CGPoint { x: rx, y: ry };
                if (held_btns & 0x01) != 0 {
                    post_mouse_event_ex(
                        K_CG_EVENT_LEFT_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                        Some(1),
                        None,
                    );
                }
                if (held_btns & 0x02) != 0 {
                    post_mouse_event_ex(
                        K_CG_EVENT_RIGHT_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_RIGHT,
                        Some(1),
                        None,
                    );
                }
                if (held_btns & 0x04) != 0 {
                    post_mouse_event_ex(
                        K_CG_EVENT_OTHER_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_CENTER,
                        Some(1),
                        None,
                    );
                }
                if (held_btns & 0x08) != 0 {
                    post_mouse_event_ex(
                        K_CG_EVENT_OTHER_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_X1,
                        Some(1),
                        None,
                    );
                }
                if (held_btns & 0x10) != 0 {
                    post_mouse_event_ex(
                        K_CG_EVENT_OTHER_MOUSE_UP,
                        pt,
                        K_CG_MOUSE_BUTTON_X2,
                        Some(1),
                        None,
                    );
                }
            }
        }
        KrpInputPacket::TargetBind { .. } => {}
    }
    Ok(())
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn get_clipboard() -> Result<String, String> {
    #[cfg(test)]
    {
        return super::test_clipboard_get();
    }
    const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;
    let mut child = Command::new("pbpaste")
        .env("LANG", "en_US.UTF-8")
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pbpaste failed: {e}"))?;
    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.take()
        && let Err(e) = stdout
            .take((MAX_CLIPBOARD_BYTES + 1) as u64)
            .read_to_end(&mut buf)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("pbpaste stdout read failed: {e}"));
    }
    if buf.len() > MAX_CLIPBOARD_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        buf.truncate(MAX_CLIPBOARD_BYTES);
        let text = match std::str::from_utf8(&buf) {
            Ok(s) => s.to_owned(),
            Err(e) if e.error_len().is_none() => {
                String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned()
            }
            Err(_) => String::from_utf8_lossy(&buf).into_owned(),
        };
        return Ok(text);
    }
    let status = child
        .wait()
        .map_err(|e| format!("pbpaste wait failed: {e}"))?;
    if !status.success() {
        return Err(format!("pbpaste exited with status {status}"));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn set_clipboard(text: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        return super::test_clipboard_set(text);
    }
    let mut child = Command::new("pbcopy")
        .env("LANG", "en_US.UTF-8")
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pbcopy failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(text.as_bytes())
    {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("pbcopy stdin write failed: {e}"));
    }
    let status = child
        .wait()
        .map_err(|e| format!("pbcopy wait failed: {e}"))?;
    if !status.success() {
        return Err(format!("pbcopy exited with status {status}"));
    }
    Ok(())
}

pub fn supports_host_cursor_cloak() -> bool {
    true
}

pub fn is_virtual_display_ready() -> bool {
    true
}

pub fn startup_recover_host_cursor_cloak() {
    if cfg!(test) {
        return;
    }
    unsafe {
        let _ = kuku_macos_set_host_cursor_hidden(0);
    }
}

pub fn set_host_cursor_hidden(_target_id: &str, hidden: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let rc = unsafe { kuku_macos_set_host_cursor_hidden(i32::from(hidden)) };
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("MACOS_CURSOR_CLOAK_FAILED: CoreGraphics error {rc}"))
    }
}

#[derive(serde::Deserialize)]
struct MacClipboardBundleJson {
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    text: String,
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn read_local_clipboard_bundle() -> Result<super::LocalClipboardBundle, String> {
    #[cfg(test)]
    {
        return super::test_clipboard_get_bundle();
    }
    let ptr = unsafe { kuku_macos_read_clipboard_bundle_json() };
    if ptr.is_null() {
        return Err("MACOS_CLIPBOARD_READ_FAILED: NSPasteboard returned null".into());
    }
    let json_str = unsafe {
        let cstr = std::ffi::CStr::from_ptr(ptr.cast());
        let s = cstr.to_string_lossy().into_owned();
        kuku_macos_free_buffer(ptr);
        s
    };
    let parsed: MacClipboardBundleJson = serde_json::from_str(&json_str)
        .map_err(|e| format!("MACOS_CLIPBOARD_PARSE_FAILED: {e}"))?;
    let files = super::build_clipboard_file_entries(&parsed.paths, 64);
    if !files.is_empty() {
        return Ok(super::LocalClipboardBundle {
            kind: "files".into(),
            text: String::new(),
            files,
            seq: parsed.seq,
        });
    }
    if !parsed.text.is_empty() {
        return Ok(super::LocalClipboardBundle {
            kind: "text".into(),
            text: parsed.text,
            files: Vec::new(),
            seq: parsed.seq,
        });
    }
    Ok(super::LocalClipboardBundle {
        kind: "empty".into(),
        text: String::new(),
        files: Vec::new(),
        seq: parsed.seq,
    })
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn write_local_clipboard_files(paths: &[String]) -> Result<u64, String> {
    #[cfg(test)]
    {
        return super::test_clipboard_set_files(paths);
    }
    let entries = super::build_clipboard_file_entries(paths, 64);
    if entries.is_empty() {
        return Err("NO_VALID_CLIPBOARD_FILES: no existing local paths to stage".into());
    }
    let mut cstrings = Vec::with_capacity(entries.len());
    for entry in &entries {
        if let Ok(cs) = std::ffi::CString::new(entry.local_path.as_str()) {
            cstrings.push(cs);
        }
    }
    if cstrings.is_empty() {
        return Err("NO_VALID_CLIPBOARD_FILES: paths contain invalid NUL bytes".into());
    }
    let ptrs: Vec<*const std::ffi::c_char> = cstrings.iter().map(|c| c.as_ptr()).collect();
    let mut seq = 0u64;
    let rc = unsafe { kuku_macos_write_clipboard_files(ptrs.as_ptr(), ptrs.len(), &mut seq) };
    match rc {
        0 => Ok(seq),
        -2 => Err("NO_VALID_CLIPBOARD_FILES: no existing local paths to stage".into()),
        other => Err(format!("MACOS_CLIPBOARD_WRITE_FAILED: NSPasteboard error {other}")),
    }
}

#[derive(serde::Deserialize)]
struct MacActiveDragJson {
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(serde::Deserialize)]
struct MacResolvedDropJson {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    prefer_paste: bool,
    #[serde(default)]
    win_x: i32,
    #[serde(default)]
    win_y: i32,
}

fn query_finder_window_target_dir_bounded(win_x: i32, win_y: i32) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    let script = format!(
        r#"tell application "Finder"
if (count of Finder windows) is 0 then return ""
repeat with w in Finder windows
    try
        set b to bounds of w
        set dx to ((item 1 of b) - {win_x})
        if dx < 0 then set dx to -dx
        set dy to ((item 2 of b) - {win_y})
        if dy < 0 then set dy to -dy
        if dx < 28 and dy < 64 then
            return POSIX path of (target of w as alias)
        end if
    end try
end repeat
try
    return POSIX path of (target of Finder window 1 as alias)
end try
return ""
end tell"#
    );
    let mut child = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(&script)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(280);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let out = child.wait_with_output().ok()?;
                let path_str = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !path_str.is_empty() && std::path::Path::new(&path_str).is_dir() {
                    return Some(path_str);
                }
                return None;
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(12));
            }
            Err(_) => return None,
        }
    }
}

pub fn resolve_drop_target_at(
    monitor: &DesktopMonitorInfo,
    norm_x: u16,
    norm_y: u16,
) -> super::LocalDropTargetHint {
    let (ox, oy, mw, mh) = resolve_live_monitor_bounds_f64(monitor);
    let qx = ox + (f64::from(norm_x) / 65_535.0) * (mw - 1.0).max(0.0);
    let qy = oy + (f64::from(norm_y) / 65_535.0) * (mh - 1.0).max(0.0);
    if cfg!(test) {
        return super::LocalDropTargetHint {
            target_kind: "desktop".into(),
            target_dir: Some("@desktop".into()),
            display_label: "Desktop".into(),
            prefer_clipboard_paste: false,
        };
    }
    let ptr = unsafe { kuku_macos_resolve_drop_target_json(qx, qy) };
    if ptr.is_null() {
        return super::LocalDropTargetHint {
            target_kind: "fallback".into(),
            target_dir: None,
            display_label: String::new(),
            prefer_clipboard_paste: false,
        };
    }
    let json_str = unsafe {
        let cstr = std::ffi::CStr::from_ptr(ptr.cast());
        let s = cstr.to_string_lossy().into_owned();
        kuku_macos_free_buffer(ptr);
        s
    };
    let Ok(parsed) = serde_json::from_str::<MacResolvedDropJson>(&json_str) else {
        return super::LocalDropTargetHint {
            target_kind: "fallback".into(),
            target_dir: None,
            display_label: String::new(),
            prefer_clipboard_paste: false,
        };
    };

    if parsed.kind == "desktop" && !parsed.dir.is_empty() && std::path::Path::new(&parsed.dir).is_dir()
    {
        return super::LocalDropTargetHint {
            target_kind: "desktop".into(),
            target_dir: Some(parsed.dir),
            display_label: "Desktop".into(),
            prefer_clipboard_paste: false,
        };
    }
    if parsed.kind == "finder" {
        if let Some(finder_dir) = query_finder_window_target_dir_bounded(parsed.win_x, parsed.win_y)
        {
            let trimmed = finder_dir.trim_end_matches('/');
            let label = std::path::Path::new(if trimmed.is_empty() { "/" } else { trimmed })
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Finder")
                .to_owned();
            return super::LocalDropTargetHint {
                target_kind: "finder".into(),
                target_dir: Some(if trimmed.is_empty() {
                    "/".to_owned()
                } else {
                    trimmed.to_owned()
                }),
                display_label: label,
                prefer_clipboard_paste: false,
            };
        }
        // Automation TCC not granted or virtual Finder window (e.g. Recents/AirDrop):
        // stage onto NSPasteboard + focus/paste directly into Finder!
        return super::LocalDropTargetHint {
            target_kind: "finder".into(),
            target_dir: None,
            display_label: "Finder".into(),
            prefer_clipboard_paste: true,
        };
    }
    super::LocalDropTargetHint {
        target_kind: if parsed.kind.is_empty() {
            "app_window".into()
        } else {
            parsed.kind
        },
        target_dir: None,
        display_label: parsed.label,
        prefer_clipboard_paste: parsed.prefer_paste,
    }
}

pub fn inspect_active_file_drag() -> super::LocalClipboardBundle {
    if cfg!(test) {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }
    let ptr = unsafe { kuku_macos_read_active_drag_bundle_json() };
    if ptr.is_null() {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }
    let json_str = unsafe {
        let cstr = std::ffi::CStr::from_ptr(ptr.cast());
        let s = cstr.to_string_lossy().into_owned();
        kuku_macos_free_buffer(ptr);
        s
    };
    let Ok(parsed) = serde_json::from_str::<MacActiveDragJson>(&json_str) else {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    };
    let files = super::build_clipboard_file_entries(&parsed.paths, 64);
    if files.is_empty() {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: parsed.seq,
        };
    }
    super::LocalClipboardBundle {
        kind: "files".into(),
        text: String::new(),
        files,
        seq: parsed.seq,
    }
}

pub fn start_native_outbound_file_drag(
    ns_window_ptr: usize,
    paths: &[String],
) -> Result<bool, String> {
    if cfg!(test) || ns_window_ptr == 0 {
        return Ok(false);
    }
    let entries = super::build_clipboard_file_entries(paths, 64);
    if entries.is_empty() {
        return Err("NO_VALID_DRAG_FILES: no existing local files to drag".into());
    }
    let mut cstrings = Vec::with_capacity(entries.len());
    for entry in &entries {
        if let Ok(cs) = std::ffi::CString::new(entry.local_path.as_str()) {
            cstrings.push(cs);
        }
    }
    if cstrings.is_empty() {
        return Ok(false);
    }
    let ptrs: Vec<*const std::ffi::c_char> = cstrings.iter().map(|c| c.as_ptr()).collect();
    let rc = unsafe {
        kuku_macos_start_outbound_file_drag(
            ns_window_ptr as *mut c_void,
            ptrs.as_ptr(),
            ptrs.len(),
        )
    };
    if rc == 0 {
        Ok(true)
    } else {
        Err(format!("MACOS_OUTBOUND_DRAG_FAILED: rc={rc}"))
    }
}

pub fn current_cursor_shape() -> CursorShapeSync {
    if super::is_cursor_capture_enabled() {
        return CursorShapeSync {
            shape: CursorShapeKind::EmbeddedInVideo,
            visible: true,
            hot_x: 0,
            hot_y: 0,
        };
    }
    let mut raw_kind = 0u8;
    let mut hot_x = 0u16;
    let mut hot_y = 0u16;
    let mut mask_u8 = [0u8; 32 * 32];
    let mut mask_hx = 0i32;
    let mut mask_hy = 0i32;
    let rc = unsafe {
        kuku_macos_query_cursor_state(
            &mut raw_kind,
            &mut hot_x,
            &mut hot_y,
            mask_u8.as_mut_ptr(),
            &mut mask_hx,
            &mut mask_hy,
        )
    };
    let shape = if rc == 2 {
        let mut vis = [false; 32 * 32];
        for (dst, &src) in vis.iter_mut().zip(mask_u8.iter()) {
            *dst = src != 0;
        }
        let classified = super::classify_custom_cursor_mask(32, 32, mask_hx, mask_hy, &vis);
        unsafe {
            kuku_macos_cache_custom_cursor_kind(classified as u8);
        }
        classified
    } else {
        CursorShapeKind::from_u8(raw_kind).unwrap_or(CursorShapeKind::Default)
    };
    CursorShapeSync {
        shape,
        visible: shape != CursorShapeKind::Hidden,
        hot_x,
        hot_y,
    }
}

fn tap_macos_combo_with_up_flags(keycode: u16, down_flags: u64, up_flags: u64) {
    if cfg!(test) {
        return;
    }
    unsafe {
        let src = CGEventSourceCreate(1);
        let down = CGEventCreateKeyboardEvent(src, keycode, true);
        if !down.is_null() {
            apply_cg_keyboard_flags(down, down_flags, false);
            CGEventPost(K_CG_HID_EVENT_TAP, down);
            CFRelease(down.cast());
        }
        let up = CGEventCreateKeyboardEvent(src, keycode, false);
        if !up.is_null() {
            apply_cg_keyboard_flags(up, up_flags, false);
            CGEventPost(K_CG_HID_EVENT_TAP, up);
            CFRelease(up.cast());
        }
        if !src.is_null() {
            CFRelease(src);
        }
    }
}

fn tap_macos_combo(keycode: u16, flags: u64) {
    tap_macos_combo_with_up_flags(keycode, flags, flags);
}

/// Immediately locks the macOS interactive login session via `login.framework`'s
/// `SACLockScreenImmediate` (which locks regardless of screen-saver password delay), falling back
/// to `Ctrl+Cmd+Q` (`0x0C`) if the private framework symbol is unavailable.
fn lock_macos_screen_immediate() {
    if cfg!(test) {
        return;
    }
    type SacLockFn = unsafe extern "C" fn();
    static SAC_LOCK_FN: std::sync::OnceLock<Option<SacLockFn>> = std::sync::OnceLock::new();
    let lock_fn_opt = *SAC_LOCK_FN.get_or_init(|| unsafe {
        let handle = dlopen(
            c"/System/Library/PrivateFrameworks/login.framework/Versions/A/login".as_ptr(),
            RTLD_LAZY,
        );
        if handle.is_null() {
            return None;
        }
        let sym = dlsym(handle, c"SACLockScreenImmediate".as_ptr());
        if sym.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*mut c_void, SacLockFn>(sym))
        }
    });
    if let Some(sac_lock) = lock_fn_opt {
        unsafe {
            sac_lock();
        }
    } else {
        tap_macos_combo(0x0C, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_CONTROL);
    }
}

pub fn send_key_combo(combo: &str) -> Result<String, String> {
    use kuku_proto::ParsedKeyAction;

    let parsed = kuku_proto::parse_key_chord(combo, &[])
        .map_err(|e| format!("INVALID_ARGUMENT: {e}"))?;
    match parsed {
        ParsedKeyAction::SystemMacro(macro_name) => match macro_name {
            "lock_screen" => {
                lock_macos_screen_immediate();
                Ok("locked macOS screen".into())
            }
            "wake_screen" => {
                if !cfg!(test) {
                    let mut cmd = Command::new("caffeinate");
                    cmd.args(["-u", "-t", "2"]);
                    spawn_reaped_macos_child(cmd);
                }
                Ok("woke macOS display".into())
            }
            "host_mute_on" => {
                if !cfg!(test) {
                    let mut cmd = Command::new("osascript");
                    cmd.args(["-e", "set volume with output muted"]);
                    spawn_reaped_macos_child(cmd);
                }
                Ok("muted macOS host output".into())
            }
            "host_mute_off" => {
                if !cfg!(test) {
                    let mut cmd = Command::new("osascript");
                    cmd.args(["-e", "set volume without output muted"]);
                    spawn_reaped_macos_child(cmd);
                }
                Ok("unmuted macOS host output".into())
            }
            "screenshot" => {
                tap_macos_combo(0x14, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_SHIFT);
                Ok("captured macOS screenshot".into())
            }
            "start_menu" => {
                tap_macos_combo(0x31, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+Space (Spotlight)".into())
            }
            "mission_control" => {
                if !cfg!(test) {
                    unsafe {
                        let _ = kuku_macos_trigger_dock_action(1);
                    }
                }
                Ok("triggered macOS Mission Control".into())
            }
            "app_expose" => {
                if !cfg!(test) {
                    unsafe {
                        let _ = kuku_macos_trigger_dock_action(3);
                    }
                }
                Ok("triggered macOS App Expose".into())
            }
            "launchpad" => {
                if !cfg!(test) {
                    unsafe {
                        let _ = kuku_macos_trigger_dock_action(4);
                    }
                }
                Ok("triggered macOS Launchpad".into())
            }
            "space_left" => {
                tap_macos_combo(0x7B, K_CG_EVENT_FLAG_CONTROL);
                Ok("switched to previous macOS Space".into())
            }
            "space_right" => {
                tap_macos_combo(0x7C, K_CG_EVENT_FLAG_CONTROL);
                Ok("switched to next macOS Space".into())
            }
            "input_source_switch" => {
                tap_macos_combo(0x31, K_CG_EVENT_FLAG_CONTROL);
                Ok("sent Ctrl+Space (macOS Input Source switch)".into())
            }
            "emoji_picker" => {
                tap_macos_combo(0x31, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_CONTROL);
                Ok("sent Ctrl+Cmd+Space (macOS Emoji picker)".into())
            }
            "lookup_quicklook" => {
                tap_macos_combo(0x02, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_CONTROL);
                Ok("sent Ctrl+Cmd+D (macOS Look Up)".into())
            }
            "show_desktop" => {
                if !cfg!(test) {
                    unsafe {
                        let _ = kuku_macos_trigger_dock_action(2);
                    }
                }
                Ok("triggered macOS Show Desktop".into())
            }
            "task_manager" | "ctrl_alt_del" => {
                tap_macos_combo(0x35, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_ALTERNATE);
                Ok("sent Force Quit (Cmd+Option+Esc)".into())
            }
            "copy" => {
                tap_macos_combo(0x08, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+C".into())
            }
            "cut" => {
                tap_macos_combo(0x07, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+X".into())
            }
            "paste" => {
                tap_macos_combo(0x09, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+V".into())
            }
            "select_all" => {
                tap_macos_combo(0x00, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+A".into())
            }
            "undo" => {
                tap_macos_combo(0x06, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+Z".into())
            }
            "redo" => {
                tap_macos_combo(0x06, K_CG_EVENT_FLAG_COMMAND | K_CG_EVENT_FLAG_SHIFT);
                Ok("sent Cmd+Shift+Z".into())
            }
            "save" => {
                tap_macos_combo(0x01, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+S".into())
            }
            "find" => {
                tap_macos_combo(0x03, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+F".into())
            }
            "close_window" => {
                tap_macos_combo(0x0D, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+W".into())
            }
            "minimize_window" => {
                tap_macos_combo(0x2E, K_CG_EVENT_FLAG_COMMAND);
                Ok("sent Cmd+M".into())
            }
            "notifications" => {
                if !cfg!(test) {
                    let mut cmd = Command::new("open");
                    cmd.arg("/System/Library/CoreServices/NotificationCenter.app");
                    spawn_reaped_macos_child(cmd);
                }
                Ok("opened macOS Notification Center".into())
            }
            "release_all_modifiers" => {
                release_all_modifiers();
                Ok("released all macOS modifiers".into())
            }
            "hibernate" => Err(
                "CAPABILITY_UNSUPPORTED: macOS manages unified sleep/safe-sleep automatically; use action='sleep'"
                    .into(),
            ),
            "sleep" => {
                sync_host_power_keepawake(false, 0);
                if !cfg!(test) {
                    let _ = std::thread::Builder::new()
                        .name("kuku-mac-sleep".into())
                        .spawn(|| {
                            std::thread::sleep(std::time::Duration::from_millis(800));
                            let _ = Command::new("pmset").arg("sleepnow").status();
                        });
                }
                Ok("scheduled macOS system sleep (800ms flush delay)".into())
            }
            other => Err(format!(
                "CAPABILITY_UNSUPPORTED: system macro '{other}' is unavailable on macOS"
            )),
        },
        ParsedKeyAction::HidChord {
            modifiers,
            usb_hid_usage,
            canonical,
        } => {
            if let Some(nx_media) = super::macos_media_nx_keytype(usb_hid_usage) {
                if !cfg!(test) {
                    unsafe {
                        kuku_macos_post_media_key(nx_media, 1);
                        kuku_macos_post_media_key(nx_media, 0);
                    }
                }
                return Ok(format!("sent {canonical}"));
            }
            let Some(kc) = super::hid_usage_to_macos_keycode(usb_hid_usage) else {
                return Err(format!(
                    "INVALID_ARGUMENT: key '{canonical}' (HID 0x{usb_hid_usage:02X}) has no macOS CGKeyCode mapping"
                ));
            };
            if (0xE0..=0xE7).contains(&usb_hid_usage) {
                let self_bit = 1u8 << (usb_hid_usage - 0xE0);
                let down_flags = modifiers_to_cg_flags(modifiers | self_bit);
                let up_flags = modifiers_to_cg_flags(modifiers & !self_bit);
                tap_macos_combo_with_up_flags(kc, down_flags, up_flags);
            } else {
                tap_macos_combo(kc, modifiers_to_cg_flags(modifiers));
            }
            Ok(format!("sent {canonical}"))
        }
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

#[cfg(test)]
mod macos_host_tests {
    use super::*;

    #[test]
    fn macos_scroll_quantizer_distinguishes_line_wheel_and_subpixel_trackpad_deltas() {
        assert!(quantize_macos_scroll_wheel(false, 0.0, 0.0).is_none());
        assert!(quantize_macos_scroll_wheel(true, 0.01, -0.01).is_none());

        // Gentle trackpad glide (`dy = -0.35` px) must NOT round to 0; must set `is_continuous = true`
        // and preserve exact floating-point `precise_dy = -0.35`.
        let (unit, wy, wx, cont, py, px) =
            quantize_macos_scroll_wheel(false, 0.0, -0.35).expect("sub-pixel trackpad glide");
        assert_eq!(unit, K_CG_SCROLL_UNIT_PIXEL);
        assert_eq!((wy, wx), (-1, 0));
        assert!(cont);
        assert!((py + 0.35).abs() < 1e-5);
        assert!(px.abs() < 1e-6);

        // Discrete mouse wheel notch (`line_units = true`, `dy = -2.5` lines) must set `is_continuous = false`
        let (l_unit, l_wy, l_wx, l_cont, _, _) =
            quantize_macos_scroll_wheel(true, 0.4, -2.5).expect("discrete wheel notch");
        assert_eq!(l_unit, K_CG_SCROLL_UNIT_LINE);
        assert_eq!((l_wy, l_wx), (-3, 1));
        assert!(!l_cont);
    }

    #[test]
    fn macos_cursor_shape_query_and_scroll_dispatch_succeed_cleanly() {
        let sync = current_cursor_shape();
        if sync.shape == CursorShapeKind::Hidden {
            assert!(!sync.visible);
        } else {
            assert!(sync.visible);
        }

        let mon = DesktopMonitorInfo {
            id: "display-0".into(),
            name: "Display 1".into(),
            width: 1920,
            height: 1200,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 120,
            is_primary: true,
            is_virtual: false,
            native_id: 1,
        };
        let mut st = DesktopInputState::default();
        assert!(
            dispatch_input(
                &mon,
                &mut st,
                &KrpInputPacket::WheelScroll {
                    line_units: false,
                    dx: 1.25,
                    dy: -18.5,
                    phase_flags: kuku_proto::pack_wheel_phase_flags(
                        kuku_proto::WHEEL_PHASE_CHANGED,
                        kuku_proto::WHEEL_MOMENTUM_NONE,
                    ),
                }
            )
            .is_ok()
        );
        // Zero-delta phase-end packet MUST preserve continuous pixel scroll parameters (`(0, 0)`)
        let (end_unit, end_wy, end_wx, end_cont, end_py, end_px) =
            quantize_macos_scroll_wheel_with_phase(false, 0.0, 0.0, true)
                .expect("zero-delta phase-end boundary");
        assert_eq!(end_unit, K_CG_SCROLL_UNIT_PIXEL);
        assert_eq!((end_wy, end_wx), (0, 0));
        assert!(end_cont);
        assert_eq!((end_py, end_px), (0.0, 0.0));
        assert_eq!(
            decode_macos_cg_wheel_phases(kuku_proto::pack_wheel_phase_flags(
                kuku_proto::WHEEL_PHASE_ENDED,
                kuku_proto::WHEEL_MOMENTUM_BEGIN,
            )),
            (4, 1)
        );
        assert!(
            dispatch_input(
                &mon,
                &mut st,
                &KrpInputPacket::WheelScroll {
                    line_units: true,
                    dx: 0.0,
                    dy: 3.0,
                    phase_flags: 0,
                }
            )
            .is_ok()
        );
        assert!(
            dispatch_input(
                &mon,
                &mut st,
                &KrpInputPacket::TrackpadGesture {
                    kind: kuku_proto::TrackpadGestureKind::Magnify,
                    phase: kuku_proto::TrackpadGesturePhase::Changed,
                    value: 0.06,
                    aux_value: 0.0,
                }
            )
            .is_ok()
        );
        assert!(
            dispatch_input(
                &mon,
                &mut st,
                &KrpInputPacket::TrackpadGesture {
                    kind: kuku_proto::TrackpadGestureKind::SwitchSpace,
                    phase: kuku_proto::TrackpadGesturePhase::None,
                    value: -1.0,
                    aux_value: 0.0,
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn macos_pointer_dispatch_preserves_negative_origin_secondary_monitors_abs_and_rel() {
        // Secondary external monitor arranged to the LEFT of and ABOVE Primary Display `(0, 0)`
        let neg_mon = DesktopMonitorInfo {
            id: "display-1".into(),
            name: "Display 2 (Left-Top)".into(),
            width: 2560,
            height: 1440,
            origin_x: -2560,
            origin_y: -1440,
            refresh_rate: 120,
            is_primary: false,
            is_virtual: false,
            native_id: 2,
        };
        let mut st = DesktopInputState::default();

        // 1. Absolute top-left `(0, 0)` -> exact `(-2560.0, -1440.0)` with zero `>= 0.0` clamping
        dispatch_input(
            &neg_mon,
            &mut st,
            &KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0,
                x_or_dx: 0,
                y_or_dy: 0,
            },
        )
        .unwrap();
        assert_eq!((st.last_abs_x.round() as i32, st.last_abs_y.round() as i32), (-2560, -1440));

        // 2. Absolute bottom-right `(65535, 65535)` -> exact `(-1.0, -1.0)` adjacent to primary `(0, 0)`
        dispatch_input(
            &neg_mon,
            &mut st,
            &KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0x01,
                x_or_dx: 65_535,
                y_or_dy: 65_535,
            },
        )
        .unwrap();
        assert_eq!((st.last_abs_x.round() as i32, st.last_abs_y.round() as i32), (-1, -1));
        assert_eq!(st.left_click_count, 1);

        // 3. Relative trackpad seeding when switching from Primary `(800, 500)` to negative monitor:
        // must re-seed at negative monitor's center `(-1280, -720)` instead of snapping to `(-1, -1)`!
        let mut rel_st = DesktopInputState {
            seeded_abs: true,
            last_abs_x: 800.0,
            last_abs_y: 500.0,
            ..DesktopInputState::default()
        };
        let (rx, ry) = compute_macos_pointer_target(
            -2560.0,
            -1440.0,
            2560.0,
            1440.0,
            true,
            -20,
            15,
            &mut rel_st,
            Some((800.0, 500.0)),
        );
        assert_eq!((rx.round() as i32, ry.round() as i32), (-1280 - 20, -720 + 15));

        // 4. Relative motion stays bounded within `[-2560..-1, -1440..-1]` without clamping to `0`
        let (bx, by) = compute_macos_pointer_target(
            -2560.0,
            -1440.0,
            2560.0,
            1440.0,
            true,
            -5000,
            5000,
            &mut rel_st,
            None,
        );
        assert_eq!((bx.round() as i32, by.round() as i32), (-2560, -1));
    }

    #[test]
    fn macos_abs_pointer_delta_clears_hidden_until_mouse_moves_and_tracks_motion() {
        let mut st = DesktopInputState::default();
        assert!(!st.seeded_abs);

        // First unseeded absolute event emits `(1, 0)` so WindowServer clears `setHiddenUntilMouseMoves`
        let prev0 = st.seeded_abs.then_some((st.last_abs_x, st.last_abs_y));
        let (gx0, gy0) =
            compute_macos_pointer_target(0.0, 0.0, 1920.0, 1080.0, false, 32_768, 32_768, &mut st, None);
        assert_eq!(
            compute_macos_mouse_event_delta(false, (32_768, 32_768), prev0, (gx0, gy0)),
            Some((1, 0))
        );

        // Subsequent stationary click at the exact same target emits `None` (`dx == 0 && dy == 0`)
        let prev1 = st.seeded_abs.then_some((st.last_abs_x, st.last_abs_y));
        let (gx1, gy1) =
            compute_macos_pointer_target(0.0, 0.0, 1920.0, 1080.0, false, 32_768, 32_768, &mut st, None);
        assert_eq!(
            compute_macos_mouse_event_delta(false, (32_768, 32_768), prev1, (gx1, gy1)),
            None
        );

        // Moving to bottom-right `(65535, 65535)` -> `(1919, 1079)` emits exact integer delta
        let prev2 = st.seeded_abs.then_some((st.last_abs_x, st.last_abs_y));
        let (gx2, gy2) =
            compute_macos_pointer_target(0.0, 0.0, 1920.0, 1080.0, false, 65_535, 65_535, &mut st, None);
        let (px2, py2) = prev2.expect("seeded");
        let expected_dx = (gx2 - px2).round() as i64;
        let expected_dy = (gy2 - py2).round() as i64;
        assert!(expected_dx > 0 && expected_dy > 0);
        assert_eq!(
            compute_macos_mouse_event_delta(false, (65_535, 65_535), prev2, (gx2, gy2)),
            Some((expected_dx, expected_dy))
        );

        // Relative mode always preserves explicit `(dx, dy)`
        assert_eq!(
            compute_macos_mouse_event_delta(true, (-7, 13), Some((gx2, gy2)), (gx2 - 7.0, gy2 + 13.0)),
            Some((-7, 13))
        );
    }

    #[test]
    fn macos_hidpi_mode_selection_and_restore_never_downgrade_retina_to_1x() {
        let saved_retina = MacDisplayModeSpec {
            width: 1512,
            height: 982,
            pixel_width: 3024,
            pixel_height: 1964,
            refresh_rate_milli: 120_000,
            io_flags: 0x07,
        };
        let candidates = [
            // Blurry 1x mode with identical logical width x height
            MacDisplayModeSpec {
                width: 1512,
                height: 982,
                pixel_width: 1512,
                pixel_height: 982,
                refresh_rate_milli: 120_000,
                io_flags: 0x07,
            },
            // 60Hz 2x HiDPI mode
            MacDisplayModeSpec {
                width: 1512,
                height: 982,
                pixel_width: 3024,
                pixel_height: 1964,
                refresh_rate_milli: 60_000,
                io_flags: 0x07,
            },
            // Exact 120Hz ProMotion 2x HiDPI mode
            saved_retina,
            // 1280x720 1x vs 2x HiDPI
            MacDisplayModeSpec {
                width: 1280,
                height: 720,
                pixel_width: 1280,
                pixel_height: 720,
                refresh_rate_milli: 120_000,
                io_flags: 0x07,
            },
            MacDisplayModeSpec {
                width: 1280,
                height: 720,
                pixel_width: 2560,
                pixel_height: 1440,
                refresh_rate_milli: 120_000,
                io_flags: 0x07,
            },
        ];

        assert_eq!(select_best_restore_mode_index(&saved_retina, &candidates), Some(2));
        assert_eq!(
            select_best_target_mode_index(1280, 720, Some(true), &candidates),
            Some(4)
        );
        assert_eq!(
            select_best_target_mode_index(1280, 720, Some(false), &candidates),
            Some(3)
        );
        assert_eq!(
            select_best_target_mode_index(1280, 720, None, &candidates),
            Some(4)
        );
        // RustDesk-style 1x high-res -> 2x Retina pixel-equivalent conversion (`2560x1440` 1x -> `1280x720` @ 2560x1440 HiDPI)
        assert_eq!(
            select_best_target_mode_index(2560, 1440, Some(true), &candidates),
            Some(4)
        );

        // Live display mode enumeration smoke check (read-only)
        let mons = list_monitors();
        assert!(!mons.is_empty());
        let snap = list_monitor_display_modes(&mons[0]).expect("enumerate macOS modes");
        assert!(!snap.modes.is_empty());
    }

    #[test]
    fn macos_send_key_combo_executes_chords_macros_and_prefixes_invalid_argument() {
        assert_eq!(send_key_combo("enter").unwrap(), "sent enter");
        assert_eq!(send_key_combo("Escape").unwrap(), "sent escape");
        assert_eq!(send_key_combo("ctrl_m").unwrap(), "sent ctrl+m");
        assert_eq!(
            send_key_combo("Control+Shift+I").unwrap(),
            "sent ctrl+shift+i"
        );
        assert_eq!(send_key_combo("F13").unwrap(), "sent f13");
        assert_eq!(send_key_combo("copy").unwrap(), "sent Cmd+C");
        assert_eq!(send_key_combo("redo").unwrap(), "sent Cmd+Shift+Z");
        assert!(send_key_combo("task_view").unwrap().contains("Mission Control"));
        assert!(send_key_combo("app_expose").unwrap().contains("App Expose"));
        assert!(send_key_combo("launchpad").unwrap().contains("Launchpad"));
        assert!(send_key_combo("space_left").unwrap().contains("Space"));
        assert!(send_key_combo("space_right").unwrap().contains("Space"));
        assert!(send_key_combo("MediaPlayPause").is_ok());
        assert!(send_key_combo("lock_screen").is_ok());
        assert!(send_key_combo("sleep").is_ok());

        let hib_err = send_key_combo("hibernate").unwrap_err();
        assert!(hib_err.starts_with("CAPABILITY_UNSUPPORTED:"));

        let bad_err = send_key_combo("bogus_nonexistent_chord").unwrap_err();
        assert!(bad_err.starts_with("INVALID_ARGUMENT:"));
    }
}
