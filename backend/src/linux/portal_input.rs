//! Wayland Portal Input Dispatcher:
//! - Tier 1a: `ConnectToEIS` (`dlopen("libei.so.1")`) ultra-low-latency binary input stream
//! - Tier 1b: `org.freedesktop.portal.RemoteDesktop.Notify*` over D-Bus (KDE 6 / GNOME fallback)
//!
//! Includes HiDPI-aware logical coordinate mapping so fractional scaling (125%/150%/175%)
//! on CachyOS KDE Plasma 6 / GNOME clicks accurately even when PipeWire buffer dimensions
//! represent physical pixels while Portal stream/EIS regions use logical coordinates.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::ffi::{CStr, c_char, c_double, c_int, c_void};
#[cfg(target_os = "linux")]
use std::os::fd::{IntoRawFd, OwnedFd};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use kuku_proto::KrpInputPacket;
#[cfg(target_os = "linux")]
use tokio::sync::mpsc;
#[cfg(target_os = "linux")]
use zbus::zvariant::Value;

use super::portal_dbus::{PORTAL_SOURCE_MONITOR, PortalStreamInfo};
#[cfg(target_os = "linux")]
use super::portal_dbus::{IFACE_REMOTE_DESKTOP, PORTAL_OBJECT_PATH, build_uncached_portal_proxy};
use crate::desktop_host::{DesktopMonitorInfo, map_pointer_to_monitor};
#[cfg(target_os = "linux")]
use crate::desktop_host::DesktopInputState;

#[cfg(target_os = "linux")]
pub const LINUX_BTN_LEFT: u32 = 0x110;
#[cfg(target_os = "linux")]
pub const LINUX_BTN_RIGHT: u32 = 0x111;
#[cfg(target_os = "linux")]
pub const LINUX_BTN_MIDDLE: u32 = 0x112;
#[cfg(target_os = "linux")]
pub const LINUX_BTN_SIDE: u32 = 0x113;
#[cfg(target_os = "linux")]
pub const LINUX_BTN_EXTRA: u32 = 0x114;

#[cfg(target_os = "linux")]
pub const PORTAL_MOUSE_BUTTON_MAP: [(u8, u32); 5] = [
    (0x01, LINUX_BTN_LEFT),
    (0x02, LINUX_BTN_RIGHT),
    (0x04, LINUX_BTN_MIDDLE),
    (0x08, LINUX_BTN_SIDE),
    (0x10, LINUX_BTN_EXTRA),
];

/// Maps normalized `[0..=65535]` KRP coordinates onto a Portal stream's
/// logical `(x, y)` dimensions (`0.0..=logical_w-1`, `0.0..=logical_h-1`).
pub fn map_monitor_point_to_portal_logical(
    stream: &PortalStreamInfo,
    raw_x: i32,
    raw_y: i32,
) -> (f64, f64) {
    let max_x = f64::from(stream.logical_w.saturating_sub(1));
    let max_y = f64::from(stream.logical_h.saturating_sub(1));
    let nx = f64::from(raw_x.clamp(0, 65_535)) / 65_535.0;
    let ny = f64::from(raw_y.clamp(0, 65_535)) / 65_535.0;
    let lx = (nx * max_x).clamp(0.0, max_x);
    let ly = (ny * max_y).clamp(0.0, max_y);
    (lx, ly)
}

pub(crate) fn extract_connector_from_monitor_name(name: &str) -> Option<&str> {
    let after_dot = name.split("·").nth(1)?.trim();
    let conn = after_dot.split_whitespace().next()?.trim();
    if conn.is_empty() || conn.eq_ignore_ascii_case("X11") || conn.eq_ignore_ascii_case("Wayland") {
        None
    } else {
        Some(conn)
    }
}

// Portal mapping IDs can be opaque (for example libei region names). Do not let a
// rectangle override an ID that explicitly names a different DRM connector.
fn is_drm_connector_mapping(mapping_id: &str) -> bool {
    [
        "DP-", "eDP-", "HDMI-A-", "HDMI-B-", "DVI-I-", "DVI-D-", "DVI-A-", "VGA-", "LVDS-",
        "DSI-", "DIN-", "TV-", "SVIDEO-", "Composite-", "Component-", "Writeback-", "SPI-",
        "USB-", "Virtual-", "HEADLESS-",
    ]
    .iter()
    .any(|p| {
        mapping_id.strip_prefix(p).is_some_and(|indices| {
            indices.split('-').all(|index| {
                !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
            })
        })
    })
}

/// Keep capture and input on the same portal stream. During niri startup a
/// selected connector can predate the PipeWire node assignment.
pub(super) fn select_portal_stream_for_monitor<'a>(
    streams: &'a [PortalStreamInfo],
    monitor: &DesktopMonitorInfo,
) -> Option<&'a PortalStreamInfo> {
    if !monitor.name.contains(" [niri]") {
        return streams
            .iter()
            .find(|s| u64::from(s.node_id) == monitor.native_id)
            .or_else(|| streams.first());
    }
    let connector = extract_connector_from_monitor_name(&monitor.name)?;
    let monitor_streams = || streams.iter().filter(|s| s.source_type == PORTAL_SOURCE_MONITOR);
    // The pre-Portal niri native_id is a connector hash, not a PipeWire node.
    let mut by_connector = monitor_streams().filter(|s| s.mapping_id.as_deref() == Some(connector));
    if let Some(stream) = by_connector.next() {
        return by_connector.next().is_none().then_some(stream);
    }
    let mut by_rect = monitor_streams().filter(|s| {
        !s.mapping_id.as_deref().is_some_and(is_drm_connector_mapping)
            && s.position_reported
            && s.size_reported
            && (s.logical_x, s.logical_y, s.logical_w, s.logical_h)
                == (monitor.origin_x, monitor.origin_y, monitor.width, monitor.height)
    });
    let stream = by_rect.next()?;
    by_rect.next().is_none().then_some(stream)
}

/// Maps normalized `[0..=65535]` KRP coordinates (single monitor or `"desktop-all"`) into the
/// matching `PortalStreamInfo` and its local logical `(x, y)`.
pub fn route_point_to_portal_stream<'a>(
    streams: &'a [PortalStreamInfo],
    monitor: &DesktopMonitorInfo,
    raw_x: i32,
    raw_y: i32,
) -> Option<(&'a PortalStreamInfo, f64, f64)> {
    if streams.is_empty() {
        return None;
    }
    if monitor.id != crate::desktop_host::ALL_MONITORS_TARGET_ID {
        let stream = select_portal_stream_for_monitor(streams, monitor)?;
        let (lx, ly) = map_monitor_point_to_portal_logical(stream, raw_x, raw_y);
        return Some((stream, lx, ly));
    }

    let (gx, gy) = map_pointer_to_monitor(monitor, raw_x, raw_y);
    let vx = gx.round() as i64;
    let vy = gy.round() as i64;

    let chosen = streams
        .iter()
        .find(|s| {
            let sx0 = i64::from(s.logical_x);
            let sy0 = i64::from(s.logical_y);
            let sx1 = sx0 + i64::from(s.logical_w.max(1));
            let sy1 = sy0 + i64::from(s.logical_h.max(1));
            vx >= sx0 && vx < sx1 && vy >= sy0 && vy < sy1
        })
        .unwrap_or(&streams[0]);

    let lx = (gx - f64::from(chosen.logical_x))
        .clamp(0.0, f64::from(chosen.logical_w.saturating_sub(1)));
    let ly = (gy - f64::from(chosen.logical_y))
        .clamp(0.0, f64::from(chosen.logical_h.saturating_sub(1)));
    Some((chosen, lx, ly))
}

// A monitor selected before Portal Start may still identify a node only
// by its original reported rectangle. Reuse that identity, not its old size.
#[cfg(any(target_os = "linux", test))]
pub(super) fn route_point_to_current_portal_stream<'a>(
    streams: &'a [PortalStreamInfo],
    original: &[PortalStreamInfo],
    monitor: &DesktopMonitorInfo,
    x: i32,
    y: i32,
) -> Option<(&'a PortalStreamInfo, f64, f64)> {
    if monitor.id == crate::desktop_host::ALL_MONITORS_TARGET_ID {
        return route_point_to_portal_stream(streams, monitor, x, y);
    }
    let selected = select_portal_stream_for_monitor(original, monitor)?;
    let stream = streams.iter().find(|s| s.node_id == selected.node_id)?;
    let (lx, ly) = map_monitor_point_to_portal_logical(stream, x, y);
    Some((stream, lx, ly))
}

// ============================================================================
// Dynamic `libei.so.1` Bindings (`#[cfg(target_os = "linux")]`)
// ============================================================================

#[cfg(target_os = "linux")]
const EI_DEVICE_CAP_POINTER: c_int = 1;
#[cfg(target_os = "linux")]
const EI_DEVICE_CAP_POINTER_ABSOLUTE: c_int = 2;
#[cfg(target_os = "linux")]
const EI_DEVICE_CAP_KEYBOARD: c_int = 3;
#[cfg(target_os = "linux")]
const EI_DEVICE_CAP_SCROLL: c_int = 5;
#[cfg(target_os = "linux")]
const EI_DEVICE_CAP_BUTTON: c_int = 6;

#[cfg(target_os = "linux")]
const EI_EVENT_CONNECT: c_int = 1;
#[cfg(target_os = "linux")]
const EI_EVENT_DISCONNECT: c_int = 2;
#[cfg(target_os = "linux")]
const EI_EVENT_SEAT_ADDED: c_int = 3;
#[cfg(target_os = "linux")]
const EI_EVENT_SEAT_REMOVED: c_int = 4;
#[cfg(target_os = "linux")]
const EI_EVENT_DEVICE_ADDED: c_int = 5;
#[cfg(target_os = "linux")]
const EI_EVENT_DEVICE_REMOVED: c_int = 6;
#[cfg(target_os = "linux")]
const EI_EVENT_DEVICE_PAUSED: c_int = 7;
#[cfg(target_os = "linux")]
const EI_EVENT_DEVICE_RESUMED: c_int = 8;

#[cfg(target_os = "linux")]
struct EiLib {
    ei_new_sender: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_setup_backend_fd: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    ei_get_fd: unsafe extern "C" fn(*mut c_void) -> c_int,
    ei_dispatch: unsafe extern "C" fn(*mut c_void),
    ei_get_event: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_event_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_event_get_type: unsafe extern "C" fn(*mut c_void) -> c_int,
    ei_event_get_seat: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_event_get_device: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_seat_ref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_seat_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_seat_bind_capabilities: unsafe extern "C" fn(*mut c_void, ...),
    ei_now: Option<unsafe extern "C" fn(*mut c_void) -> u64>,
    ei_device_ref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_device_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    ei_device_has_capability: unsafe extern "C" fn(*mut c_void, c_int) -> bool,
    ei_device_start_emulating: unsafe extern "C" fn(*mut c_void, u32),
    ei_device_stop_emulating: Option<unsafe extern "C" fn(*mut c_void)>,
    ei_device_frame: unsafe extern "C" fn(*mut c_void, u64),
    ei_device_pointer_motion: unsafe extern "C" fn(*mut c_void, c_double, c_double),
    ei_device_pointer_motion_absolute: unsafe extern "C" fn(*mut c_void, c_double, c_double),
    ei_device_button_button: unsafe extern "C" fn(*mut c_void, u32, bool),
    ei_device_scroll_discrete: Option<unsafe extern "C" fn(*mut c_void, i32, i32)>,
    ei_device_scroll_delta: Option<unsafe extern "C" fn(*mut c_void, c_double, c_double)>,
    ei_device_keyboard_key: unsafe extern "C" fn(*mut c_void, u32, bool),
    ei_device_get_region: Option<unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void>,
    ei_region_get_x: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    ei_region_get_y: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    ei_region_get_width: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    ei_region_get_height: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    ei_region_get_mapping_id: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
}

#[cfg(target_os = "linux")]
static EI_LIB: OnceLock<Option<EiLib>> = OnceLock::new();

#[cfg(target_os = "linux")]
impl EiLib {
    fn load() -> Option<&'static Self> {
        EI_LIB
            .get_or_init(|| unsafe {
                let h = super::sys_dl::open_any(&[c"libei.so.1", c"libei.so"]);
                if h.is_null() {
                    return None;
                }
                Some(Self {
                    ei_new_sender: super::sys_dl::load_sym(h, c"ei_new_sender")?,
                    ei_unref: super::sys_dl::load_sym(h, c"ei_unref")?,
                    ei_setup_backend_fd: super::sys_dl::load_sym(h, c"ei_setup_backend_fd")?,
                    ei_get_fd: super::sys_dl::load_sym(h, c"ei_get_fd")?,
                    ei_dispatch: super::sys_dl::load_sym(h, c"ei_dispatch")?,
                    ei_get_event: super::sys_dl::load_sym(h, c"ei_get_event")?,
                    ei_event_unref: super::sys_dl::load_sym(h, c"ei_event_unref")?,
                    ei_event_get_type: super::sys_dl::load_sym(h, c"ei_event_get_type")?,
                    ei_event_get_seat: super::sys_dl::load_sym(h, c"ei_event_get_seat")?,
                    ei_event_get_device: super::sys_dl::load_sym(h, c"ei_event_get_device")?,
                    ei_seat_ref: super::sys_dl::load_sym(h, c"ei_seat_ref")?,
                    ei_seat_unref: super::sys_dl::load_sym(h, c"ei_seat_unref")?,
                    ei_seat_bind_capabilities: super::sys_dl::load_sym(
                        h,
                        c"ei_seat_bind_capabilities",
                    )?,
                    ei_now: super::sys_dl::load_sym(h, c"ei_now"),
                    ei_device_ref: super::sys_dl::load_sym(h, c"ei_device_ref")?,
                    ei_device_unref: super::sys_dl::load_sym(h, c"ei_device_unref")?,
                    ei_device_has_capability: super::sys_dl::load_sym(
                        h,
                        c"ei_device_has_capability",
                    )?,
                    ei_device_start_emulating: super::sys_dl::load_sym(
                        h,
                        c"ei_device_start_emulating",
                    )?,
                    ei_device_stop_emulating: super::sys_dl::load_sym(
                        h,
                        c"ei_device_stop_emulating",
                    ),
                    ei_device_frame: super::sys_dl::load_sym(h, c"ei_device_frame")?,
                    ei_device_pointer_motion: super::sys_dl::load_sym(
                        h,
                        c"ei_device_pointer_motion",
                    )?,
                    ei_device_pointer_motion_absolute: super::sys_dl::load_sym(
                        h,
                        c"ei_device_pointer_motion_absolute",
                    )?,
                    ei_device_button_button: super::sys_dl::load_sym(
                        h,
                        c"ei_device_button_button",
                    )?,
                    ei_device_scroll_discrete: super::sys_dl::load_sym(
                        h,
                        c"ei_device_scroll_discrete",
                    ),
                    ei_device_scroll_delta: super::sys_dl::load_sym(h, c"ei_device_scroll_delta"),
                    ei_device_keyboard_key: super::sys_dl::load_sym(
                        h,
                        c"ei_device_keyboard_key",
                    )?,
                    ei_device_get_region: super::sys_dl::load_sym(h, c"ei_device_get_region"),
                    ei_region_get_x: super::sys_dl::load_sym(h, c"ei_region_get_x"),
                    ei_region_get_y: super::sys_dl::load_sym(h, c"ei_region_get_y"),
                    ei_region_get_width: super::sys_dl::load_sym(h, c"ei_region_get_width"),
                    ei_region_get_height: super::sys_dl::load_sym(h, c"ei_region_get_height"),
                    ei_region_get_mapping_id: super::sys_dl::load_sym(
                        h,
                        c"ei_region_get_mapping_id",
                    ),
                })
            })
            .as_ref()
    }
}

#[cfg(target_os = "linux")]
pub fn is_libei_available() -> bool {
    EiLib::load().is_some()
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct EiRegionBox {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    mapping_id: Option<String>,
}

#[cfg(target_os = "linux")]
struct EiDeviceEntry {
    ptr: *mut c_void,
    resumed: bool,
    emulating: bool,
    has_rel_ptr: bool,
    has_abs_ptr: bool,
    has_kbd: bool,
    has_btn: bool,
    has_scroll: bool,
    regions: Vec<EiRegionBox>,
}

#[cfg(target_os = "linux")]
unsafe impl Send for EiDeviceEntry {}

// A stale EIS region must never redirect a click to the first unrelated
// display after resize. Require a unique mapping ID or exact live geometry.
#[cfg(target_os = "linux")]
fn select_resized_eis_region<'a>(
    devices: &'a [EiDeviceEntry],
    stream: &PortalStreamInfo,
) -> Option<(*mut c_void, &'a EiRegionBox)> {
    let regions = || {
        devices
            .iter()
            .filter(|dev| dev.resumed && dev.has_abs_ptr)
            .flat_map(|dev| dev.regions.iter().map(move |reg| (dev.ptr, reg)))
    };
    if let Some(mapping_id) = stream.mapping_id.as_deref() {
        let mut matches = regions().filter(|(_, region)| region.mapping_id.as_deref() == Some(mapping_id));
        if let Some(found) = matches.next() {
            return matches.next().is_none().then_some(found);
        }
    }
    if !stream.position_reported {
        return None;
    }
    let mut matches = regions().filter(|(_, region)| {
        i64::from(region.x) == i64::from(stream.logical_x)
            && i64::from(region.y) == i64::from(stream.logical_y)
            && region.w == stream.logical_w
            && region.h == stream.logical_h
            && !matches!((&stream.mapping_id, &region.mapping_id), (Some(expected), Some(actual)) if expected != actual)
    });
    let found = matches.next()?;
    matches.next().is_none().then_some(found)
}

#[cfg(target_os = "linux")]
fn select_previously_proven_eis_region<'a>(
    devices: &'a [EiDeviceEntry],
    stream: &PortalStreamInfo,
    original: &PortalStreamInfo,
    proven: Option<&(*mut c_void, EiRegionBox)>,
) -> Option<(*mut c_void, &'a EiRegionBox)> {
    let (device, old_region) = proven?;
    // Mapping IDs must still be verified live; duplicate live rectangles
    // must not fall through to historical identity.
    if stream.mapping_id.is_some() || !original.position_reported || !original.size_reported {
        return None;
    }
    let geometry = |r: &EiRegionBox, s: &PortalStreamInfo| {
        i64::from(r.x) == i64::from(s.logical_x)
            && i64::from(r.y) == i64::from(s.logical_y)
            && (r.w, r.h) == (s.logical_w, s.logical_h)
    };
    if !geometry(old_region, original) {
        return None;
    }
    let regions = || devices.iter().filter(|d| d.resumed && d.has_abs_ptr)
        .flat_map(|d| d.regions.iter().map(move |r| (d.ptr, r)));
    if regions().any(|(_, r)| geometry(r, stream)) {
        return None;
    }
    let mut matches = regions().filter(|(_, r)| geometry(r, original));
    let (matched_device, region) = matches.next()?;
    (matches.next().is_none() && matched_device == *device
        && region.mapping_id == old_region.mapping_id)
        .then_some((matched_device, region))
}

#[cfg(target_os = "linux")]
struct EisClientInner {
    lib: &'static EiLib,
    ei: *mut c_void,
    connected: bool,
    disconnected: bool,
    seats: Vec<*mut c_void>,
    devices: Vec<EiDeviceEntry>,
    emulate_seq: u32,
    proven_abs_regions: std::collections::HashMap<u32, (*mut c_void, EiRegionBox)>,
}

#[cfg(target_os = "linux")]
unsafe impl Send for EisClientInner {}

#[cfg(target_os = "linux")]
impl Drop for EisClientInner {
    fn drop(&mut self) {
        unsafe {
            for dev in &mut self.devices {
                if dev.emulating
                    && let Some(stop_fn) = self.lib.ei_device_stop_emulating
                {
                    stop_fn(dev.ptr);
                }
                (self.lib.ei_device_unref)(dev.ptr);
            }
            for &seat in &self.seats {
                (self.lib.ei_seat_unref)(seat);
            }
            if !self.ei.is_null() {
                (self.lib.ei_unref)(self.ei);
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl EisClientInner {
    fn open(fd: OwnedFd) -> Option<Self> {
        let lib = EiLib::load()?;
        let ei = unsafe { (lib.ei_new_sender)(std::ptr::null_mut()) };
        if ei.is_null() {
            return None;
        }
        let raw_fd = fd.into_raw_fd();
        let rc = unsafe { (lib.ei_setup_backend_fd)(ei, raw_fd) };
        if rc != 0 {
            unsafe {
                let _ = libc::close(raw_fd);
                (lib.ei_unref)(ei);
            }
            return None;
        }
        let mut client = Self {
            lib,
            ei,
            connected: false,
            disconnected: false,
            seats: Vec::new(),
            devices: Vec::new(),
            emulate_seq: 1,
            proven_abs_regions: std::collections::HashMap::new(),
        };
        // Pump initial handshake events briefly (up to 250ms) so devices are ready immediately.
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline && !client.disconnected {
            client.pump_events(15);
            if client
                .devices
                .iter()
                .any(|d| d.resumed && (d.has_abs_ptr || d.has_kbd))
            {
                break;
            }
        }
        Some(client)
    }

    fn now_us(&self) -> u64 {
        if let Some(now_fn) = self.lib.ei_now {
            return unsafe { now_fn(self.ei) };
        }
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0 {
            (ts.tv_sec as u64)
                .saturating_mul(1_000_000)
                .saturating_add((ts.tv_nsec as u64) / 1_000)
        } else {
            1
        }
    }

    fn read_device_regions(&self, dev: *mut c_void) -> Vec<EiRegionBox> {
        let Some(get_reg) = self.lib.ei_device_get_region else {
            return Vec::new();
        };
        let (Some(gx), Some(gy), Some(gw), Some(gh)) = (
            self.lib.ei_region_get_x,
            self.lib.ei_region_get_y,
            self.lib.ei_region_get_width,
            self.lib.ei_region_get_height,
        ) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for idx in 0..16usize {
            let r = unsafe { get_reg(dev, idx) };
            if r.is_null() {
                break;
            }
            let mapping_id = self.lib.ei_region_get_mapping_id.and_then(|gmap| {
                let p = unsafe { gmap(r) };
                if p.is_null() {
                    None
                } else {
                    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
                }
            });
            out.push(EiRegionBox {
                x: unsafe { gx(r) },
                y: unsafe { gy(r) },
                w: unsafe { gw(r) }.max(1),
                h: unsafe { gh(r) }.max(1),
                mapping_id,
            });
        }
        out
    }

    fn pump_events(&mut self, poll_timeout_ms: c_int) {
        if self.disconnected {
            return;
        }
        unsafe {
            if poll_timeout_ms > 0 {
                let fd = (self.lib.ei_get_fd)(self.ei);
                if fd >= 0 {
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let _ = libc::poll(&mut pfd, 1, poll_timeout_ms);
                }
            }
            (self.lib.ei_dispatch)(self.ei);
            loop {
                let ev = (self.lib.ei_get_event)(self.ei);
                if ev.is_null() {
                    break;
                }
                let ety = (self.lib.ei_event_get_type)(ev);
                match ety {
                    EI_EVENT_CONNECT => {
                        self.connected = true;
                    }
                    EI_EVENT_DISCONNECT => {
                        self.proven_abs_regions.clear();
                        self.disconnected = true;
                    }
                    EI_EVENT_SEAT_ADDED => {
                        self.proven_abs_regions.clear();
                        let seat = (self.lib.ei_event_get_seat)(ev);
                        if !seat.is_null() {
                            (self.lib.ei_seat_ref)(seat);
                            (self.lib.ei_seat_bind_capabilities)(
                                seat,
                                EI_DEVICE_CAP_POINTER,
                                EI_DEVICE_CAP_POINTER_ABSOLUTE,
                                EI_DEVICE_CAP_KEYBOARD,
                                EI_DEVICE_CAP_SCROLL,
                                EI_DEVICE_CAP_BUTTON,
                                std::ptr::null::<c_void>(),
                            );
                            self.seats.push(seat);
                        }
                    }
                    EI_EVENT_SEAT_REMOVED => {
                        self.proven_abs_regions.clear();
                        let seat = (self.lib.ei_event_get_seat)(ev);
                        if let Some(pos) = self.seats.iter().position(|&s| s == seat) {
                            let s = self.seats.remove(pos);
                            (self.lib.ei_seat_unref)(s);
                        }
                    }
                    EI_EVENT_DEVICE_ADDED => {
                        self.proven_abs_regions.clear();
                        let dev = (self.lib.ei_event_get_device)(ev);
                        if !dev.is_null() {
                            (self.lib.ei_device_ref)(dev);
                            let entry = EiDeviceEntry {
                                ptr: dev,
                                resumed: false,
                                emulating: false,
                                has_rel_ptr: (self.lib.ei_device_has_capability)(
                                    dev,
                                    EI_DEVICE_CAP_POINTER,
                                ),
                                has_abs_ptr: (self.lib.ei_device_has_capability)(
                                    dev,
                                    EI_DEVICE_CAP_POINTER_ABSOLUTE,
                                ),
                                has_kbd: (self.lib.ei_device_has_capability)(
                                    dev,
                                    EI_DEVICE_CAP_KEYBOARD,
                                ),
                                has_btn: (self.lib.ei_device_has_capability)(
                                    dev,
                                    EI_DEVICE_CAP_BUTTON,
                                ),
                                has_scroll: (self.lib.ei_device_has_capability)(
                                    dev,
                                    EI_DEVICE_CAP_SCROLL,
                                ),
                                regions: self.read_device_regions(dev),
                            };
                            self.devices.push(entry);
                        }
                    }
                    EI_EVENT_DEVICE_REMOVED => {
                        self.proven_abs_regions.clear();
                        let dev = (self.lib.ei_event_get_device)(ev);
                        if let Some(pos) = self.devices.iter().position(|d| d.ptr == dev) {
                            let d = self.devices.remove(pos);
                            (self.lib.ei_device_unref)(d.ptr);
                        }
                    }
                    EI_EVENT_DEVICE_PAUSED => {
                        self.proven_abs_regions.clear();
                        let dev = (self.lib.ei_event_get_device)(ev);
                        if let Some(d) = self.devices.iter_mut().find(|d| d.ptr == dev) {
                            d.resumed = false;
                            d.emulating = false;
                        }
                    }
                    EI_EVENT_DEVICE_RESUMED => {
                        self.proven_abs_regions.clear();
                        let dev = (self.lib.ei_event_get_device)(ev);
                        if let Some(d) = self.devices.iter_mut().find(|d| d.ptr == dev) {
                            d.resumed = true;
                            if !d.emulating {
                                self.emulate_seq = self.emulate_seq.wrapping_add(1).max(1);
                                (self.lib.ei_device_start_emulating)(d.ptr, self.emulate_seq);
                                d.emulating = true;
                            }
                        }
                    }
                    _ => {}
                }
                (self.lib.ei_event_unref)(ev);
            }
        }
    }

    fn is_ready_for_pointer(&self) -> bool {
        !self.disconnected
            && self
                .devices
                .iter()
                .any(|d| d.resumed && (d.has_abs_ptr || d.has_rel_ptr))
    }

    fn is_ready_for_keyboard(&self) -> bool {
        !self.disconnected && self.devices.iter().any(|d| d.resumed && d.has_kbd)
    }

    fn find_abs_target(
        &mut self,
        stream: &PortalStreamInfo,
        original: Option<&PortalStreamInfo>,
        (lx, ly): (f64, f64),
    ) -> Option<(*mut c_void, f64, f64)> {
        let scale_to_region = |reg: &EiRegionBox| -> (f64, f64) {
            let rx =
                f64::from(reg.x) + (lx / f64::from(stream.logical_w.max(1))) * f64::from(reg.w);
            let ry =
                f64::from(reg.y) + (ly / f64::from(stream.logical_h.max(1))) * f64::from(reg.h);
            (rx, ry)
        };

        if let Some(original) = original
            && (original.logical_w, original.logical_h) != (stream.logical_w, stream.logical_h)
        {
            let (device, region) = select_resized_eis_region(&self.devices, stream).or_else(|| {
                select_previously_proven_eis_region(
                    &self.devices, stream, original, self.proven_abs_regions.get(&stream.node_id),
                )
            })?;
            let (x, y) = scale_to_region(region);
            return Some((device, x, y));
        }

        // Only verified matching counts as history, not the legacy
        // first-region fallback used by unchanged sessions.
        self.proven_abs_regions.remove(&stream.node_id);
        if let Some((device, region)) = select_resized_eis_region(&self.devices, stream)
            && stream.position_reported && stream.size_reported
        {
            self.proven_abs_regions.insert(stream.node_id, (device, region.clone()));
            let (x, y) = scale_to_region(region);
            return Some((device, x, y));
        }

        if let Some(ref map_id) = stream.mapping_id {
            for dev in self.devices.iter().filter(|d| d.resumed && d.has_abs_ptr) {
                if let Some(reg) = dev
                    .regions
                    .iter()
                    .find(|r| r.mapping_id.as_deref() == Some(map_id.as_str()))
                {
                    let (rx, ry) = scale_to_region(reg);
                    return Some((dev.ptr, rx, ry));
                }
            }
        }

        for dev in self.devices.iter().filter(|d| d.resumed && d.has_abs_ptr) {
            if let Some(reg) = dev.regions.iter().find(|r| {
                i64::from(r.x) == i64::from(stream.logical_x)
                    && i64::from(r.y) == i64::from(stream.logical_y)
                    && r.w == stream.logical_w
                    && r.h == stream.logical_h
            }) {
                let (rx, ry) = scale_to_region(reg);
                return Some((dev.ptr, rx, ry));
            }
        }

        let dev = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_abs_ptr)?;
        if let Some(reg) = dev.regions.first() {
            let (rx, ry) = scale_to_region(reg);
            return Some((dev.ptr, rx, ry));
        }
        Some((
            dev.ptr,
            f64::from(stream.logical_x) + lx,
            f64::from(stream.logical_y) + ly,
        ))
    }

    fn inject_abs_and_buttons(
        &mut self,
        stream: &PortalStreamInfo,
        original: Option<&PortalStreamInfo>,
        (lx, ly): (f64, f64),
        prev_btns: u8,
        cur_btns: u8,
    ) -> bool {
        self.pump_events(0);
        let Some((dev_ptr, ax, ay)) = self.find_abs_target(stream, original, (lx, ly)) else {
            return false;
        };
        let ts = self.now_us();
        unsafe {
            (self.lib.ei_device_pointer_motion_absolute)(dev_ptr, ax, ay);
            (self.lib.ei_device_frame)(dev_ptr, ts);
            if prev_btns != cur_btns {
                let btn_dev = self
                    .devices
                    .iter()
                    .find(|d| d.resumed && d.has_btn)
                    .map(|d| d.ptr)
                    .unwrap_or(dev_ptr);
                for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                    let was = (prev_btns & mask) != 0;
                    let now = (cur_btns & mask) != 0;
                    if was != now {
                        (self.lib.ei_device_button_button)(btn_dev, code, now);
                    }
                }
                if btn_dev != dev_ptr {
                    (self.lib.ei_device_frame)(btn_dev, ts);
                } else {
                    (self.lib.ei_device_frame)(dev_ptr, ts);
                }
            }
        }
        true
    }

    fn inject_rel_and_buttons(
        &mut self,
        dx: i32,
        dy: i32,
        prev_btns: u8,
        cur_btns: u8,
    ) -> bool {
        self.pump_events(0);
        let rel_dev = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_rel_ptr)
            .map(|d| d.ptr);
        let btn_dev = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_btn)
            .map(|d| d.ptr);

        if dx == 0 && dy == 0 {
            if prev_btns == cur_btns {
                return rel_dev.is_some() || btn_dev.is_some();
            }
            let Some(bdev) = btn_dev.or(rel_dev) else {
                return false;
            };
            let ts = self.now_us();
            unsafe {
                for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                    let was = (prev_btns & mask) != 0;
                    let now = (cur_btns & mask) != 0;
                    if was != now {
                        (self.lib.ei_device_button_button)(bdev, code, now);
                    }
                }
                (self.lib.ei_device_frame)(bdev, ts);
            }
            return true;
        }

        let Some(dev_ptr) = rel_dev else {
            return false;
        };
        let ts = self.now_us();
        unsafe {
            (self.lib.ei_device_pointer_motion)(dev_ptr, f64::from(dx), f64::from(dy));
            (self.lib.ei_device_frame)(dev_ptr, ts);
            if prev_btns != cur_btns {
                let bdev = btn_dev.unwrap_or(dev_ptr);
                for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                    let was = (prev_btns & mask) != 0;
                    let now = (cur_btns & mask) != 0;
                    if was != now {
                        (self.lib.ei_device_button_button)(bdev, code, now);
                    }
                }
                (self.lib.ei_device_frame)(bdev, ts);
            }
        }
        true
    }

    fn inject_wheel(&mut self, sx: i32, sy: i32) -> bool {
        self.pump_events(0);
        let Some(dev_ptr) = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_scroll)
            .map(|d| d.ptr)
        else {
            return false;
        };
        let ts = self.now_us();
        // KRP wheel_clicks: sy > 0 means scroll UP (X11/uinput convention);
        // in EIS/Wayland, negative Y scroll moves content up (wheel up), while positive X is right.
        let eis_dy = -sy * 120;
        let eis_dx = sx * 120;
        if let Some(disc_fn) = self.lib.ei_device_scroll_discrete {
            unsafe {
                disc_fn(dev_ptr, eis_dx, eis_dy);
                (self.lib.ei_device_frame)(dev_ptr, ts);
            }
            return true;
        }
        if let Some(delta_fn) = self.lib.ei_device_scroll_delta {
            unsafe {
                delta_fn(dev_ptr, f64::from(sx) * 15.0, f64::from(sy) * -15.0);
                (self.lib.ei_device_frame)(dev_ptr, ts);
            }
            return true;
        }
        false
    }

    fn inject_key(&mut self, evdev_keycode: u16, pressed: bool) -> bool {
        self.pump_events(0);
        let Some(dev_ptr) = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_kbd)
            .map(|d| d.ptr)
        else {
            return false;
        };
        let ts = self.now_us();
        unsafe {
            (self.lib.ei_device_keyboard_key)(dev_ptr, u32::from(evdev_keycode), pressed);
            (self.lib.ei_device_frame)(dev_ptr, ts);
        }
        true
    }

    fn release_buttons_and_modifiers(&mut self, held_buttons: u8) -> bool {
        self.pump_events(0);
        let mut did_any = false;
        let ts = self.now_us();
        if let Some(kbd_dev) = self
            .devices
            .iter()
            .find(|d| d.resumed && d.has_kbd)
            .map(|d| d.ptr)
        {
            const MOD_EVDEV_CODES: [u32; 8] = [29, 97, 42, 54, 56, 100, 125, 126];
            unsafe {
                for kc in MOD_EVDEV_CODES {
                    (self.lib.ei_device_keyboard_key)(kbd_dev, kc, false);
                }
                (self.lib.ei_device_frame)(kbd_dev, ts);
            }
            did_any = true;
        }
        if held_buttons != 0
            && let Some(bdev) = self
                .devices
                .iter()
                .find(|d| d.resumed && d.has_btn)
                .map(|d| d.ptr)
        {
            unsafe {
                for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                    if (held_buttons & mask) != 0 {
                        (self.lib.ei_device_button_button)(bdev, code, false);
                    }
                }
                (self.lib.ei_device_frame)(bdev, ts);
            }
            did_any = true;
        }
        did_any
    }
}

// ============================================================================
// Portal Input Dispatcher (`EIS` + Asynchronous `RemoteDesktop.Notify*` D-Bus Fallback)
// ============================================================================

#[cfg(target_os = "linux")]
enum PortalNotifyCmd {
    PointerAbs { node_id: u32, x: f64, y: f64 },
    PointerRel { dx: f64, dy: f64 },
    PointerButton { btn_code: i32, state: u32 },
    AxisDiscrete { axis: u32, steps: i32 },
    Keycode { kc: i32, state: u32 },
}

#[cfg(target_os = "linux")]
pub struct PortalInputDispatcher {
    streams: Vec<PortalStreamInfo>,
    eis_connected: bool,
    eis: Mutex<Option<EisClientInner>>,
    notify_tx: Option<mpsc::Sender<PortalNotifyCmd>>,
}

#[cfg(target_os = "linux")]
impl PortalInputDispatcher {
    pub fn new(
        conn: zbus::Connection,
        session_handle: String,
        streams: Vec<PortalStreamInfo>,
        eis_fd: Option<OwnedFd>,
        eis_connected: bool,
    ) -> Self {
        let eis = eis_fd.and_then(EisClientInner::open);
        if eis.is_some() {
            tracing::info!("Wayland ConnectToEIS low-latency input backend active");
        }
        let notify_tx = if !eis_connected {
            let (tx, mut rx) = mpsc::channel::<PortalNotifyCmd>(512);
            drop(crate::spawn_bg(async move {
                let Ok(proxy) =
                    build_uncached_portal_proxy(&conn, PORTAL_OBJECT_PATH, IFACE_REMOTE_DESKTOP)
                        .await
                else {
                    return;
                };
                let Ok(obj) = zbus::zvariant::OwnedObjectPath::try_from(session_handle.as_str())
                else {
                    return;
                };
                while let Some(cmd) = rx.recv().await {
                    let opts: HashMap<&str, Value<'_>> = HashMap::new();
                    let res = match cmd {
                        PortalNotifyCmd::PointerAbs { node_id, x, y } => {
                            proxy
                                .call_method(
                                    "NotifyPointerMotionAbsolute",
                                    &(obj.clone(), opts, node_id, x, y),
                                )
                                .await
                        }
                        PortalNotifyCmd::PointerRel { dx, dy } => {
                            proxy
                                .call_method("NotifyPointerMotion", &(obj.clone(), opts, dx, dy))
                                .await
                        }
                        PortalNotifyCmd::PointerButton { btn_code, state } => {
                            proxy
                                .call_method(
                                    "NotifyPointerButton",
                                    &(obj.clone(), opts, btn_code, state),
                                )
                                .await
                        }
                        PortalNotifyCmd::AxisDiscrete { axis, steps } => {
                            proxy
                                .call_method(
                                    "NotifyPointerAxisDiscrete",
                                    &(obj.clone(), opts, axis, steps),
                                )
                                .await
                        }
                        PortalNotifyCmd::Keycode { kc, state } => {
                            proxy
                                .call_method(
                                    "NotifyKeyboardKeycode",
                                    &(obj.clone(), opts, kc, state),
                                )
                                .await
                        }
                    };
                    if let Err(err) = res {
                        tracing::debug!(error = %err, "Portal RemoteDesktop.Notify* returned error");
                    }
                }
            }));
            Some(tx)
        } else {
            None
        };
        Self {
            streams,
            eis_connected,
            eis: Mutex::new(eis),
            notify_tx,
        }
    }

    pub fn backend_label(&self) -> &'static str {
        if let Ok(g) = self.eis.lock()
            && let Some(ref eis) = *g
            && (eis.is_ready_for_pointer() || eis.is_ready_for_keyboard())
        {
            return "wayland_eis";
        }
        if self.eis_connected {
            "wayland_eis"
        } else {
            "wayland_portal_notify"
        }
    }

    fn send_notify(&self, cmd: PortalNotifyCmd) -> bool {
        if self.eis_connected {
            return false;
        }
        self.notify_tx
            .as_ref()
            .is_some_and(|tx| tx.try_send(cmd).is_ok())
    }

    pub fn inject_key_evdev(&self, evdev_keycode: u16, pressed: bool) -> bool {
        if let Ok(mut g) = self.eis.lock()
            && let Some(ref mut eis) = *g
            && eis.inject_key(evdev_keycode, pressed)
        {
            return true;
        }
        self.send_notify(PortalNotifyCmd::Keycode {
            kc: i32::from(evdev_keycode),
            state: if pressed { 1 } else { 0 },
        })
    }

    pub fn release_all_modifiers_and_buttons(&self, held_buttons: u8) -> bool {
        if let Ok(mut g) = self.eis.lock()
            && let Some(ref mut eis) = *g
            && eis.release_buttons_and_modifiers(held_buttons)
        {
            return true;
        }
        if self.eis_connected {
            return false;
        }
        const MOD_EVDEV_CODES: [i32; 8] = [29, 97, 42, 54, 56, 100, 125, 126];
        let mut ok = true;
        for kc in MOD_EVDEV_CODES {
            ok &= self.send_notify(PortalNotifyCmd::Keycode { kc, state: 0 });
        }
        for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
            if (held_buttons & mask) != 0 {
                ok &= self.send_notify(PortalNotifyCmd::PointerButton {
                    btn_code: code as i32,
                    state: 0,
                });
            }
        }
        ok
    }

    pub fn dispatch_packet(
        &self,
        monitor: &DesktopMonitorInfo,
        current_streams: &[PortalStreamInfo],
        state: &mut DesktopInputState,
        packet: &KrpInputPacket,
        wheel_clicks: (i32, i32),
    ) -> bool {
        match packet {
            KrpInputPacket::PointerMouse {
                relative,
                buttons,
                x_or_dx,
                y_or_dy,
            } => {
                let prev_btns = state.last_buttons;
                let cur_btns = *buttons;
                if *relative {
                    let ok = if let Ok(mut g) = self.eis.lock()
                        && let Some(ref mut eis) = *g
                        && eis.inject_rel_and_buttons(*x_or_dx, *y_or_dy, prev_btns, cur_btns)
                    {
                        true
                    } else if self.eis_connected {
                        false
                    } else {
                        let mut ok = true;
                        if *x_or_dx != 0 || *y_or_dy != 0 {
                            ok &= self.send_notify(PortalNotifyCmd::PointerRel {
                                dx: f64::from(*x_or_dx),
                                dy: f64::from(*y_or_dy),
                            });
                        }
                        if prev_btns != cur_btns {
                            for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                                let was = (prev_btns & mask) != 0;
                                let now = (cur_btns & mask) != 0;
                                if was != now {
                                    ok &= self.send_notify(PortalNotifyCmd::PointerButton {
                                        btn_code: code as i32,
                                        state: if now { 1 } else { 0 },
                                    });
                                }
                            }
                        }
                        ok
                    };
                    if ok {
                        state.last_buttons = cur_btns;
                    }
                    ok
                } else {
                    let Some((stream, lx, ly)) = route_point_to_current_portal_stream(
                        current_streams, &self.streams, monitor, *x_or_dx, *y_or_dy,
                    ) else {
                        return false;
                    };
                    let original = self.streams.iter().find(|s| s.node_id == stream.node_id);
                    let ok = if let Ok(mut g) = self.eis.lock()
                        && let Some(ref mut eis) = *g
                        && eis.inject_abs_and_buttons(stream, original, (lx, ly), prev_btns, cur_btns)
                    {
                        true
                    } else if self.eis_connected {
                        false
                    } else {
                        let mut ok = self.send_notify(PortalNotifyCmd::PointerAbs {
                            node_id: stream.node_id,
                            x: lx,
                            y: ly,
                        });
                        if prev_btns != cur_btns {
                            for &(mask, code) in &PORTAL_MOUSE_BUTTON_MAP {
                                let was = (prev_btns & mask) != 0;
                                let now = (cur_btns & mask) != 0;
                                if was != now {
                                    ok &= self.send_notify(PortalNotifyCmd::PointerButton {
                                        btn_code: code as i32,
                                        state: if now { 1 } else { 0 },
                                    });
                                }
                            }
                        }
                        ok
                    };
                    if ok {
                        state.last_abs_x = f64::from(stream.logical_x) + lx;
                        state.last_abs_y = f64::from(stream.logical_y) + ly;
                        state.seeded_abs = true;
                        state.last_buttons = cur_btns;
                    }
                    ok
                }
            }
            KrpInputPacket::WheelScroll { .. } => {
                let (sx, sy) = wheel_clicks;
                if sx == 0 && sy == 0 {
                    return true;
                }
                if let Ok(mut g) = self.eis.lock()
                    && let Some(ref mut eis) = *g
                    && eis.inject_wheel(sx, sy)
                {
                    return true;
                }
                if self.eis_connected {
                    return false;
                }
                let mut ok = true;
                if sy != 0 {
                    ok &= self.send_notify(PortalNotifyCmd::AxisDiscrete {
                        axis: 0,
                        steps: -sy,
                    });
                }
                if sx != 0 {
                    ok &= self.send_notify(PortalNotifyCmd::AxisDiscrete {
                        axis: 1,
                        steps: sx,
                    });
                }
                ok
            }
            KrpInputPacket::HidKey {
                usb_hid_usage,
                pressed,
                modifiers,
                ..
            } => {
                let Some(ev_kc) =
                    crate::desktop_host::platform::hid_usage_to_linux_evdev_keycode(*usb_hid_usage)
                else {
                    return true;
                };
                let transient_mask = if *pressed && !(0xE0..=0xE7).contains(usb_hid_usage) {
                    *modifiers & !state.held_modifier_mask
                } else {
                    0
                };
                if transient_mask != 0 {
                    const EV_MODS: [(u8, u16); 8] = [
                        (0x01, 29),
                        (0x02, 42),
                        (0x04, 56),
                        (0x08, 125),
                        (0x10, 97),
                        (0x20, 54),
                        (0x40, 100),
                        (0x80, 126),
                    ];
                    let mut active = Vec::with_capacity(4);
                    for &(bit, mk) in &EV_MODS {
                        if (transient_mask & bit) != 0 {
                            active.push(mk);
                            let _ = self.inject_key_evdev(mk, true);
                        }
                    }
                    let ok = self.inject_key_evdev(ev_kc, true);
                    for &mk in active.iter().rev() {
                        let _ = self.inject_key_evdev(mk, false);
                    }
                    ok
                } else {
                    self.inject_key_evdev(ev_kc, *pressed)
                }
            }
            KrpInputPacket::TextCommit(text) => {
                if text.is_empty() {
                    return true;
                }
                if text
                    .chars()
                    .all(|c| crate::desktop_host::platform::ascii_char_to_linux_evdev(c).is_some())
                {
                    let mut ok = true;
                    for ch in text.chars() {
                        if let Some((kc, shift)) =
                            crate::desktop_host::platform::ascii_char_to_linux_evdev(ch)
                        {
                            if shift {
                                ok &= self.inject_key_evdev(42, true);
                            }
                            ok &= self.inject_key_evdev(kc, true);
                            ok &= self.inject_key_evdev(kc, false);
                            if shift {
                                ok &= self.inject_key_evdev(42, false);
                            }
                        }
                    }
                    return ok;
                }
                if crate::desktop_host::platform::set_clipboard(text).is_ok() {
                    let _ = self.inject_key_evdev(29, true);
                    let ok = self.inject_key_evdev(47, true) && self.inject_key_evdev(47, false);
                    let _ = self.inject_key_evdev(29, false);
                    return ok;
                }
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn resized_eis_stream_never_falls_back_to_an_unrelated_region() {
        use super::super::portal_dbus::build_portal_stream_info;
        let mut stream = build_portal_stream_info(
            77, Some((1920, 0)), Some((1280, 720)), None, Some("right".into()),
        );
        let region = |x, w, h, mapping: Option<&str>| EiRegionBox {
            x, y: 0, w, h, mapping_id: mapping.map(str::to_owned),
        };
        let mut devices = [EiDeviceEntry {
            ptr: std::ptr::null_mut(),
            resumed: true,
            emulating: true,
            has_rel_ptr: false,
            has_abs_ptr: true,
            has_kbd: false,
            has_btn: false,
            has_scroll: false,
            regions: vec![region(0, 1280, 720, Some("left")), region(1920, 1024, 600, None)],
        }];
        assert!(select_resized_eis_region(&devices, &stream).is_none());

        let mut original = stream.clone();
        original.logical_w = 1024;
        original.logical_h = 600;
        original.mapping_id = None;
        let no_id = PortalStreamInfo { mapping_id: None, ..stream.clone() };
        let evidence = (devices[0].ptr, devices[0].regions[1].clone());
        let resolve = |devices: &[EiDeviceEntry]| {
            select_previously_proven_eis_region(devices, &no_id, &original, Some(&evidence))
                .map(|(_, r)| r.x)
        };
        assert_eq!(resolve(&devices), Some(1920));
        assert!(select_previously_proven_eis_region(&devices, &no_id, &original, None).is_none());
        devices[0].resumed = false;
        assert_eq!(resolve(&devices), None);
        devices[0].resumed = true;
        devices[0].regions.push(evidence.1.clone());
        assert_eq!(resolve(&devices), None);
        devices[0].regions.pop();


        // A proven mapping remains usable while the EIS region is still old.
        devices[0].regions[1].mapping_id = Some("right".into());
        assert_eq!(select_resized_eis_region(&devices, &stream).unwrap().1.x, 1920);
        devices[0].regions[0].mapping_id = Some("right".into());
        assert!(select_resized_eis_region(&devices, &stream).is_none());

        // Without a mapping ID, only the unique current rectangle is safe.
        devices[0].regions[0].mapping_id = Some("left".into());
        devices[0].regions[1] = region(1920, 1280, 720, None);
        stream.mapping_id = None;
        assert_eq!(select_resized_eis_region(&devices, &stream).unwrap().1.x, 1920);
        let duplicate = devices[0].regions[1].clone();
        devices[0].regions.push(duplicate);
        assert!(select_resized_eis_region(&devices, &stream).is_none());
    }

    use super::*;

    #[test]
    fn hidpi_portal_logical_mapping_scales_normalized_krp_to_logical_stream() {
        // Suppose KDE Plasma 6 has a 3840x2160 monitor at 150% fractional scaling:
        // Portal stream logical size is 2560x1440. KRP center [32768, 32768] (~0.5) hits ~(1279.5, 719.5).
        let stream = PortalStreamInfo {
            node_id: 55,
            logical_x: 0,
            logical_y: 0,
            logical_w: 2560,
            logical_h: 1440,
            position_reported: true,
            size_reported: true,
            source_type: 1,
            mapping_id: Some("DP-1".into()),
        };
        let (lx, ly) = map_monitor_point_to_portal_logical(&stream, 32_768, 32_768);
        assert!((lx - 1279.5).abs() < 1.0);
        assert!((ly - 719.5).abs() < 1.0);

        // Edge clamp
        let (lx_end, ly_end) = map_monitor_point_to_portal_logical(&stream, 99999, 99999);
        assert!((lx_end - 2559.0).abs() < 0.01);
        assert!((ly_end - 1439.0).abs() < 0.01);
    }

    #[test]
    fn niri_capture_and_input_choose_the_matching_portal_stream() {
        use crate::linux::portal_dbus::build_portal_stream_info;
        let screen = DesktopMonitorInfo {
            id: "display-2".into(),
            name: "Display 3 · eDP-1 [niri]".into(),
            width: 1706,
            height: 1066,
            origin_x: 1200,
            origin_y: 1067,
            refresh_rate: 165,
            is_primary: false,
            is_virtual: false,
            native_id: u64::MAX,
        };
        let other = build_portal_stream_info(40, Some((0, 0)), Some((1200, 1920)), None, None);
        let selected = build_portal_stream_info(41, Some((1200, 1067)), Some((1706, 1066)), None, Some("opaque-eis-id".into()));
        let by_id = build_portal_stream_info(42, None, None, None, Some("eDP-1".into()));
        let mixed = [other.clone(), selected.clone(), by_id];
        assert_eq!(select_portal_stream_for_monitor(&mixed, &screen).unwrap().node_id, 42);
        let by_rectangle = [other.clone(), selected.clone()];
        let (stream, x, y) = route_point_to_portal_stream(&by_rectangle, &screen, 65_535, 65_535).unwrap();
        assert_eq!((stream.node_id, x, y), (41, 1705.0, 1065.0));
        assert!(select_portal_stream_for_monitor(std::slice::from_ref(&other), &screen).is_none());
        assert!(select_portal_stream_for_monitor(&[other, selected.clone(), selected], &screen).is_none());
    }

    #[test]
    fn niri_stale_target_does_not_retarget_to_single_unidentified_or_conflicting_stream() {
        use crate::linux::pipewire_capture::portal_streams_to_monitors;
        use crate::linux::portal_dbus::build_portal_stream_info;

        let screen = DesktopMonitorInfo {
            id: "display-0".into(),
            name: "Display 1 · eDP-1 [niri]".into(),
            width: 1706,
            height: 1066,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: true,
            is_virtual: false,
            native_id: u64::MAX,
        };
        let unidentified = build_portal_stream_info(70, None, None, None, None);
        let streams = std::slice::from_ref(&unidentified);
        assert!(select_portal_stream_for_monitor(streams, &screen).is_none());
        assert!(route_point_to_portal_stream(streams, &screen, 32768, 32768).is_none());

        // A fresh Portal target obtained after listing the authorized session
        // uses the actual node instead of guessing from an old display ordinal.
        let other = build_portal_stream_info(69, None, None, None, Some("DP-1".into()));
        let active_streams = [other, unidentified];
        let displays = portal_streams_to_monitors(&active_streams);
        assert_eq!(
            select_portal_stream_for_monitor(&active_streams, &displays[1])
                .unwrap()
                .node_id,
            70,
        );

        let conflicting = build_portal_stream_info(
            71,
            Some((0, 0)),
            Some((1706, 1066)),
            None,
            Some("DP-1".into()),
        );
        let streams = std::slice::from_ref(&conflicting);
        assert!(select_portal_stream_for_monitor(streams, &screen).is_none());
        assert!(route_point_to_portal_stream(streams, &screen, 32768, 32768).is_none());

        let window = build_portal_stream_info(
            72,
            Some((0, 0)),
            Some((1706, 1066)),
            Some(2),
            Some("eDP-1".into()),
        );
        assert!(select_portal_stream_for_monitor(&[window], &screen).is_none());
    }

    #[test]
    fn desktop_all_routes_normalized_krp_clicks_to_correct_portal_stream() {
        let streams = vec![
            PortalStreamInfo {
                node_id: 10,
                logical_x: 0,
                logical_y: 0,
                logical_w: 1920,
                logical_h: 1080,
                position_reported: true,
                size_reported: true,
                source_type: 1,
                mapping_id: None,
            },
            PortalStreamInfo {
                node_id: 20,
                logical_x: 1920,
                logical_y: 0,
                logical_w: 2560,
                logical_h: 1440,
                position_reported: true,
                size_reported: true,
                source_type: 1,
                mapping_id: None,
            },
        ];
        let monitor = DesktopMonitorInfo {
            id: crate::desktop_host::ALL_MONITORS_TARGET_ID.to_owned(),
            name: "All Displays".to_owned(),
            width: 4480,
            height: 1440,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: false,
            native_id: 0,
        };
        // Global x = 3200 out of 4479 -> raw_x ~= 46825; hits second monitor at lx ~= 1280.
        let (chosen, lx, ly) =
            route_point_to_portal_stream(&streams, &monitor, 46_825, 32_768).expect("stream hit");
        assert_eq!(chosen.node_id, 20);
        assert!((lx - 1280.0).abs() < 2.0);
        assert!((ly - 719.5).abs() < 2.0);
    }
}
