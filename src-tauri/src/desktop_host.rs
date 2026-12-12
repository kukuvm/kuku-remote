//! Native Desktop Host backend for **macOS** (`RemoteNodeKind::MacOsDesktop`) and **Windows**
//! (`RemoteNodeKind::WindowsDesktop`) inside `KuKu Remote` (`kuku-remote` ONLY — `KuKuVM` never
//! acts as a macOS desktop controlled host).
//!
//! Architecture overview:
//! - **macOS**:
//!   - Multi-monitor enumeration via `CoreGraphics` (`CGGetActiveDisplayList` + `CGDisplayBounds`).
//!   - Demand-driven GPU capture via Apple `ScreenCaptureKit` (`macos_capture.m` `SCStream`,
//!     0% CPU when no remote viewer is subscribed).
//!   - Mouse / Scroll / HID Keyboard / Unicode Text injection via `CoreGraphics` `CGEventPost`.
//!   - System clipboard (`pbpaste`/`pbcopy`) + Lock Screen + TCC permission helpers.
//! - **Windows**:
//!   - Per-Monitor V2 multi-monitor enumeration via Win32 `EnumDisplayMonitors` + `GetMonitorInfoW`
//!     with live `WM_DISPLAYCHANGE` / `WM_DPICHANGED` topology invalidation.
//!   - Dedicated HWND-free VBlank worker thread per active monitor (`IDXGIOutputDuplication`
//!     Tier-1 -> `Windows.Graphics.Capture` Tier-2 -> GDI DIB Tier-3, auto-idling after 3s).
//!   - Mouse / Wheel / Lock-Synced HID Keyboard / Unicode UTF-16 Text injection via `SendInput`.
//!   - Native Win32 Clipboard (`CF_UNICODETEXT`) + `LockWorkStation()`.

use kuku_proto::{CursorShapeSync, KrpInputPacket};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use kuku_proto::{CursorShapeKind, NavActionCode};

/// Virtual target ID representing all connected displays composited into a single combined desktop
/// (`"全部显示器合并同屏"`, `Issue #3-3 Mode B`).
pub const ALL_MONITORS_TARGET_ID: &str = "desktop-all";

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

/// Computes the global virtual-desktop bounding box across all connected physical/virtual displays
/// (`id != ALL_MONITORS_TARGET_ID`). Returns `None` when fewer than 2 displays are present.
pub fn compute_virtual_desktop_bounds(
    monitors: &[DesktopMonitorInfo],
) -> Option<DesktopMonitorInfo> {
    let mut count = 0usize;
    let mut min_x = i64::MAX;
    let mut min_y = i64::MAX;
    let mut max_x = i64::MIN;
    let mut max_y = i64::MIN;
    let mut max_hz = 0u32;

    for m in monitors {
        if m.id == ALL_MONITORS_TARGET_ID {
            continue;
        }
        let ox = i64::from(m.origin_x);
        let oy = i64::from(m.origin_y);
        let rx = ox + i64::from(m.width.max(1));
        let ry = oy + i64::from(m.height.max(1));
        min_x = min_x.min(ox);
        min_y = min_y.min(oy);
        max_x = max_x.max(rx);
        max_y = max_y.max(ry);
        max_hz = max_hz.max(m.refresh_rate);
        count += 1;
    }

    if count < 2 || max_x <= min_x || max_y <= min_y {
        return None;
    }

    let total_w = (max_x - min_x).clamp(1, 32_768) as u32;
    let total_h = (max_y - min_y).clamp(1, 32_768) as u32;
    let origin_x = min_x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let origin_y = min_y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;

    Some(DesktopMonitorInfo {
        id: ALL_MONITORS_TARGET_ID.to_owned(),
        name: "All Displays".to_owned(),
        width: total_w,
        height: total_h,
        origin_x,
        origin_y,
        refresh_rate: if max_hz > 0 { max_hz } else { 60 },
        is_primary: false,
        is_virtual: false,
        native_id: 0,
    })
}

/// Resolves a target `DesktopMonitorInfo` for `monitor_id` (`Some("desktop-all")` resolves to
/// `compute_virtual_desktop_bounds(monitors)`, falling back to the primary or first monitor).
pub fn resolve_target_monitor(
    monitors: &[DesktopMonitorInfo],
    monitor_id: Option<&str>,
) -> Option<DesktopMonitorInfo> {
    if let Some(tid) = monitor_id.map(str::trim).filter(|s| !s.is_empty()) {
        if tid == ALL_MONITORS_TARGET_ID {
            if let Some(all) = compute_virtual_desktop_bounds(monitors) {
                return Some(all);
            }
        } else if let Some(found) = monitors.iter().find(|m| m.id == tid) {
            return Some(found.clone());
        }
    }
    monitors
        .iter()
        .find(|m| m.id != ALL_MONITORS_TARGET_ID && m.is_primary)
        .or_else(|| monitors.iter().find(|m| m.id != ALL_MONITORS_TARGET_ID))
        .cloned()
}

/// Computes proportional even output dimensions `(canvas_w, canvas_h)` for a combined `"desktop-all"`
/// virtual desktop of size `(total_w, total_h)` bounded by `3840 × 2160` (and optional `max_short_edge`)
/// so Windows Media Foundation, macOS VideoToolbox, and WebCodecs hardware H.264/HEVC decoders never
/// overflow Level 5.1/5.2 macroblock limits.
pub fn compute_all_monitors_canvas_dims(
    total_w: u32,
    total_h: u32,
    max_short_edge: u32,
) -> (u32, u32) {
    const MAX_CANVAS_W: u32 = 3840;
    const MAX_CANVAS_H: u32 = 2160;
    let tw = total_w.max(16);
    let th = total_h.max(16);
    let mut scale = 1.0_f64;
    if tw > MAX_CANVAS_W {
        scale = scale.min(f64::from(MAX_CANVAS_W) / f64::from(tw));
    }
    if th > MAX_CANVAS_H {
        scale = scale.min(f64::from(MAX_CANVAS_H) / f64::from(th));
    }
    if max_short_edge > 0 {
        let eff_short = max_short_edge.clamp(360, MAX_CANVAS_H);
        let cur_short = (f64::from(tw.min(th)) * scale).round().max(1.0);
        if cur_short > f64::from(eff_short) {
            scale *= f64::from(eff_short) / cur_short;
        }
    }
    let dw = (((f64::from(tw) * scale).round() as u32) & !1).clamp(16, MAX_CANVAS_W);
    let dh = (((f64::from(th) * scale).round() as u32) & !1).clamp(16, MAX_CANVAS_H);
    (dw, dh)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) struct MonitorRgbaSource<'a> {
    pub monitor: &'a DesktopMonitorInfo,
    pub src_w: u32,
    pub src_h: u32,
    pub rgba: &'a [u8],
}

/// Composites multiple per-monitor RGBA framebuffers onto a single `(canvas_w, canvas_h)` virtual
/// desktop RGBA8888 canvas according to each monitor's placement inside `virtual_bounds`
/// (including negative `origin_x` / `origin_y` left/top secondary monitors and mixed-DPI setups).
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) fn composite_monitors_into_rgba_canvas(
    virtual_bounds: &DesktopMonitorInfo,
    canvas_w: u32,
    canvas_h: u32,
    sources: &[MonitorRgbaSource<'_>],
    out_rgba: &mut Vec<u8>,
) -> bool {
    if canvas_w == 0 || canvas_h == 0 || virtual_bounds.width == 0 || virtual_bounds.height == 0 {
        return false;
    }
    let Some(total_bytes) = (canvas_w as usize)
        .checked_mul(canvas_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return false;
    };
    out_rgba.resize(total_bytes, 0);
    // Initialize background (gaps between staggered-height monitors) to opaque black `[0, 0, 0, 255]`.
    out_rgba.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);

    let vw = u64::from(virtual_bounds.width.max(1));
    let vh = u64::from(virtual_bounds.height.max(1));
    let cw = u64::from(canvas_w);
    let ch = u64::from(canvas_h);
    let dst_stride = (canvas_w as usize) * 4;
    let mut painted_any = false;

    let sample_coord = |dst_idx: usize, src_len: usize, dst_len: usize| -> (usize, usize, u32) {
        if src_len <= 1 || dst_len == 0 {
            return (0, 0, 0);
        }
        let raw = (((2 * (dst_idx as u64) + 1) * (src_len as u64)) * 128) / (dst_len as u64);
        if raw <= 128 {
            return (0, 0, 0);
        }
        let pos = raw - 128;
        let max_idx = (src_len - 1) as u64;
        if (pos >> 8) >= max_idx {
            let last = src_len - 1;
            return (last, last, 0);
        }
        let s0 = (pos >> 8) as usize;
        let w = (pos & 0xFF) as u32;
        let s1 = if w == 0 { s0 } else { s0 + 1 };
        (s0, s1, w)
    };

    for item in sources {
        if item.src_w == 0 || item.src_h == 0 {
            continue;
        }
        let Some(expected_src) = (item.src_w as usize)
            .checked_mul(item.src_h as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            continue;
        };
        if item.rgba.len() < expected_src {
            continue;
        }

        let rel_x0 = (i64::from(item.monitor.origin_x) - i64::from(virtual_bounds.origin_x)).max(0) as u64;
        let rel_y0 = (i64::from(item.monitor.origin_y) - i64::from(virtual_bounds.origin_y)).max(0) as u64;
        let rel_x1 = (rel_x0 + u64::from(item.monitor.width)).min(vw);
        let rel_y1 = (rel_y0 + u64::from(item.monitor.height)).min(vh);
        if rel_x1 <= rel_x0 || rel_y1 <= rel_y0 {
            continue;
        }

        let dst_x0 = ((rel_x0 * cw + vw / 2) / vw).min(cw) as usize;
        let dst_y0 = ((rel_y0 * ch + vh / 2) / vh).min(ch) as usize;
        let dst_x1 = ((rel_x1 * cw + vw / 2) / vw).min(cw) as usize;
        let dst_y1 = ((rel_y1 * ch + vh / 2) / vh).min(ch) as usize;
        if dst_x1 <= dst_x0 || dst_y1 <= dst_y0 {
            continue;
        }

        let dst_w = dst_x1 - dst_x0;
        let dst_h = dst_y1 - dst_y0;
        let src_w = item.src_w as usize;
        let src_h = item.src_h as usize;
        let src_stride = src_w * 4;

        if dst_w == src_w && dst_h == src_h {
            let row_bytes = dst_w * 4;
            for sy in 0..src_h {
                let s_off = sy * src_stride;
                let d_off = (dst_y0 + sy) * dst_stride + dst_x0 * 4;
                out_rgba[d_off..d_off + row_bytes]
                    .copy_from_slice(&item.rgba[s_off..s_off + row_bytes]);
            }
            painted_any = true;
            continue;
        }

        let mut x_coords: Vec<(usize, usize, u32)> = Vec::with_capacity(dst_w);
        for dx in 0..dst_w {
            x_coords.push(sample_coord(dx, src_w, dst_w));
        }

        for dy in 0..dst_h {
            let (sy0, sy1, wy) = sample_coord(dy, src_h, dst_h);
            let row0 = &item.rgba[sy0 * src_stride..(sy0 + 1) * src_stride];
            let row1 = &item.rgba[sy1 * src_stride..(sy1 + 1) * src_stride];
            let d_row_start = (dst_y0 + dy) * dst_stride + dst_x0 * 4;
            let dst_row = &mut out_rgba[d_row_start..d_row_start + dst_w * 4];
            let inv_wy = 256 - wy;

            for (out_px, &(sx0, sx1, wx)) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(x_coords.iter()) {
                let o0 = sx0 * 4;
                let o1 = sx1 * 4;
                let inv_wx = 256 - wx;
                if wy == 0 {
                    out_px[0] = ((u32::from(row0[o0]) * inv_wx + u32::from(row0[o1]) * wx + 128) >> 8) as u8;
                    out_px[1] = ((u32::from(row0[o0 + 1]) * inv_wx + u32::from(row0[o1 + 1]) * wx + 128) >> 8) as u8;
                    out_px[2] = ((u32::from(row0[o0 + 2]) * inv_wx + u32::from(row0[o1 + 2]) * wx + 128) >> 8) as u8;
                } else {
                    let tr = u32::from(row0[o0]) * inv_wx + u32::from(row0[o1]) * wx;
                    let br = u32::from(row1[o0]) * inv_wx + u32::from(row1[o1]) * wx;
                    out_px[0] = ((tr * inv_wy + br * wy + 32_768) >> 16) as u8;

                    let tg = u32::from(row0[o0 + 1]) * inv_wx + u32::from(row0[o1 + 1]) * wx;
                    let bg = u32::from(row1[o0 + 1]) * inv_wx + u32::from(row1[o1 + 1]) * wx;
                    out_px[1] = ((tg * inv_wy + bg * wy + 32_768) >> 16) as u8;

                    let tb = u32::from(row0[o0 + 2]) * inv_wx + u32::from(row0[o1 + 2]) * wx;
                    let bb = u32::from(row1[o0 + 2]) * inv_wx + u32::from(row1[o1 + 2]) * wx;
                    out_px[2] = ((tb * inv_wy + bb * wy + 32_768) >> 16) as u8;
                }
                out_px[3] = 255;
            }
        }
        painted_any = true;
    }

    painted_any
}

pub fn score_display_mode_fit(req_w: u32, req_h: u32, mw: u32, mh: u32) -> f64 {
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
    pub seeded_abs: bool,
    pub last_rel_move_ms: u64,
    pub multitouch_down: bool,
    pub held_modifier_mask: u8,
    pub fn_globe_held: bool,
    pub pinch_zoom_accum: f32,
    pub last_left_down_ms: u64,
    pub last_left_down_x: f64,
    pub last_left_down_y: f64,
    pub left_click_count: i64,
    #[cfg(target_os = "windows")]
    pub pending_caps_sync: Option<(bool, u64)>,
    #[cfg(target_os = "windows")]
    pub pending_num_sync: Option<(bool, u64)>,
}

/// Translates a `KrpInputPacket::Multitouch` packet arriving at a desktop host (`macOS`, `Windows`,
/// `Linux`) into an optional `KrpInputPacket::PointerMouse` packet while tracking `state.multitouch_down`.
///
/// Lift-only packets (`tracking_id < 0 || pressure == 0`) when `!state.multitouch_down` (such as
/// defensive 10-slot release sweeps at `(0, 0)`) return `None` so a connected mobile controller
/// never warps or snaps the desktop host's physical mouse cursor back to `(0, 0)`.
pub fn translate_desktop_multitouch_packet(
    monitor: &DesktopMonitorInfo,
    state: &mut DesktopInputState,
    normalized: bool,
    slots: &[kuku_core::TouchSlotCommand],
) -> Option<kuku_proto::KrpInputPacket> {
    let map_coords = |slot: &kuku_core::TouchSlotCommand| -> (i32, i32) {
        if normalized {
            (slot.x as i32, slot.y as i32)
        } else {
            (
                ((u64::from(slot.x) * 65_535) / u64::from(monitor.width.saturating_sub(1).max(1)))
                    as i32,
                ((u64::from(slot.y) * 65_535) / u64::from(monitor.height.saturating_sub(1).max(1)))
                    as i32,
            )
        }
    };

    if let Some(active) = slots.iter().find(|s| s.tracking_id >= 0 && s.pressure > 0) {
        state.multitouch_down = true;
        let (nx, ny) = map_coords(active);
        return Some(kuku_proto::KrpInputPacket::PointerMouse {
            relative: false,
            buttons: state.last_buttons | 0x01,
            x_or_dx: nx,
            y_or_dy: ny,
        });
    }

    if !state.multitouch_down {
        return None;
    }
    state.multitouch_down = false;

    let is_bulk_or_zero_release = slots.len() > 1
        || slots
            .first()
            .is_none_or(|s| s.x == 0 && s.y == 0 && s.tracking_id < 0);
    if is_bulk_or_zero_release {
        return Some(kuku_proto::KrpInputPacket::PointerMouse {
            relative: true,
            buttons: state.last_buttons & !0x01,
            x_or_dx: 0,
            y_or_dy: 0,
        });
    }

    let slot = slots.first()?;
    let (nx, ny) = map_coords(slot);
    Some(kuku_proto::KrpInputPacket::PointerMouse {
        relative: false,
        buttons: state.last_buttons & !0x01,
        x_or_dx: nx,
        y_or_dy: ny,
    })
}

/// Computes a deterministic 64-bit FNV-1a signature over a monitor topology slice so hosts can
/// detect hotplug / resolution / DPI layout changes in `O(N)` without string allocations.
pub fn hash_monitor_topology(monitors: &[DesktopMonitorInfo]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = FNV_OFFSET ^ (monitors.len() as u64);
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(FNV_PRIME);
    };
    for m in monitors {
        mix(m.native_id);
        mix((u64::from(m.width) << 32) | u64::from(m.height));
        mix(((m.origin_x as i64 as u64) << 32) ^ (m.origin_y as i64 as u32 as u64));
        mix(
            u64::from(m.refresh_rate)
                | (u64::from(m.is_primary) << 16)
                | (u64::from(m.is_virtual) << 17),
        );
    }
    h.max(1)
}

/// Classifies a custom monochrome/ARGB cursor visibility mask (`vis.len() == w * h`) + hotspot
/// `(hx, hy)` into a `CursorShapeKind` (`Hidden` for 0-alpha blank cursors, `Text` for I-beams,
/// `EwResize`/`NsResize`/`NwseResize`/`NeswResize` for splitters/handles, `Crosshair`, `Pointer`,
/// `Grab`, or `Default`).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn classify_custom_cursor_mask(
    w: i32,
    h: i32,
    hx: i32,
    hy: i32,
    vis: &[bool],
) -> kuku_proto::CursorShapeKind {
    use kuku_proto::CursorShapeKind;
    if w <= 0 || h <= 0 || vis.len() < (w as usize) * (h as usize) {
        return CursorShapeKind::Default;
    }
    let wu = w as usize;
    let hu = h as usize;
    let mut min_x = w;
    let mut max_x = -1i32;
    let mut min_y = h;
    let mut max_y = -1i32;
    let mut vis_count = 0usize;

    for y in 0..hu {
        let row = &vis[y * wu..(y + 1) * wu];
        for (x, &on) in row.iter().enumerate() {
            if on {
                let xi = x as i32;
                let yi = y as i32;
                min_x = min_x.min(xi);
                max_x = max_x.max(xi);
                min_y = min_y.min(yi);
                max_y = max_y.max(yi);
                vis_count += 1;
            }
        }
    }
    if vis_count == 0 || max_x < min_x || max_y < min_y {
        // Blank 0-alpha cursor used by video players / games to hide the pointer cleanly
        return CursorShapeKind::Hidden;
    }

    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let cx = (min_x as f32 + max_x as f32) * 0.5;
    let cy = (min_y as f32 + max_y as f32) * 0.5;
    let fill = (vis_count as f32) / ((bw * bh).max(1) as f32);

    let row_span = |y: i32| -> i32 {
        let r = &vis[(y as usize) * wu..(y as usize + 1) * wu];
        let mut lx = w;
        let mut rx = -1i32;
        for x in min_x..=max_x {
            if r[x as usize] {
                lx = lx.min(x);
                rx = rx.max(x);
            }
        }
        if rx >= lx { rx - lx + 1 } else { 0 }
    };
    let col_span = |x: i32| -> i32 {
        let mut ty = h;
        let mut by = -1i32;
        for y in min_y..=max_y {
            if vis[(y as usize) * wu + (x as usize)] {
                ty = ty.min(y);
                by = by.max(y);
            }
        }
        if by >= ty { by - ty + 1 } else { 0 }
    };

    // 1. Top-edge tip cursors (arrow vs pointing index finger hand)
    if hy <= min_y + 3 {
        if hx <= min_x + 3 {
            return CursorShapeKind::Default;
        }
        if bw >= 8 && bh >= 10 && hx >= min_x + (bw / 5).max(2) && hx <= min_x + (bw * 4 / 5) {
            let q_h = (bh / 4).max(1);
            let mut top_sum = 0f32;
            for y in min_y..(min_y + q_h) {
                top_sum += row_span(y) as f32;
            }
            let top_avg = top_sum / (q_h as f32);
            let mid_start = min_y + bh / 2;
            let mid_cnt = (max_y - mid_start + 1).max(1);
            let mut low_sum = 0f32;
            for y in mid_start..=max_y {
                low_sum += row_span(y) as f32;
            }
            let low_avg = low_sum / (mid_cnt as f32);
            if low_avg > top_avg * 1.3 {
                return CursorShapeKind::Pointer;
            }
        }
    }

    // 2. Centered-hotspot tool/resize/text cursors
    let centered = (hx as f32 - cx).abs() <= (bw as f32 * 0.28).max(3.0)
        && (hy as f32 - cy).abs() <= (bh as f32 * 0.30).max(3.0);
    if centered {
        // I-Beam (`Text`): tall narrow stem in middle third
        if (bh >= 10 && bw <= 4) || (bh >= 11 && (bh as f32) >= (bw as f32) * 1.65) {
            let y0 = min_y + bh / 3;
            let y1 = (max_y - bh / 3).max(y0);
            let mut stem_sum = 0f32;
            let mut stem_n = 0f32;
            for y in y0..=y1 {
                stem_sum += row_span(y) as f32;
                stem_n += 1.0;
            }
            let stem_avg = stem_sum / stem_n.max(1.0);
            if stem_avg <= (bw as f32 * 0.42).max(3.2) {
                return CursorShapeKind::Text;
            }
        }

        // Crosshair (`Crosshair`): near-square sparse `+` with empty outer corners
        let aspect = (bw as f32) / (bh.max(1) as f32);
        if (0.75..=1.35).contains(&aspect) && bw >= 11 && bh >= 11 && fill < 0.32 {
            let cxi = cx.round() as i32;
            let cyi = cy.round() as i32;
            let h_bar = ((cxi - 1).max(min_x)..=(cxi + 1).min(max_x))
                .map(&col_span)
                .max()
                .unwrap_or(0);
            let w_bar = ((cyi - 1).max(min_y)..=(cyi + 1).min(max_y))
                .map(&row_span)
                .max()
                .unwrap_or(0);
            let cw = (bw / 3).max(2);
            let ch = (bh / 3).max(2);
            let corner_area = (cw * ch) as usize;
            let count_rect = |rx0: i32, ry0: i32| -> usize {
                let mut c = 0usize;
                for y in ry0..(ry0 + ch) {
                    for x in rx0..(rx0 + cw) {
                        if vis[(y as usize) * wu + (x as usize)] {
                            c += 1;
                        }
                    }
                }
                c
            };
            let max_corner = [
                count_rect(min_x, min_y),
                count_rect(max_x - cw + 1, min_y),
                count_rect(min_x, max_y - ch + 1),
                count_rect(max_x - cw + 1, max_y - ch + 1),
            ]
            .into_iter()
            .max()
            .unwrap_or(0);
            if (h_bar as f32) >= (bh as f32) * 0.78
                && (w_bar as f32) >= (bw as f32) * 0.78
                && (max_corner as f32) <= (corner_area as f32) * 0.12
            {
                return CursorShapeKind::Crosshair;
            }
        }

        // Horizontal Resize (`<->` or `<|>` splitter)
        if bw >= 10 && (bw as f32) >= (bh as f32) * 1.45 {
            return CursorShapeKind::EwResize;
        }
        if bw >= 12 && bh >= 12 {
            let qh = (bh / 4).max(1);
            let top_s = (min_y..min_y + qh).map(&row_span).max().unwrap_or(0) as f32;
            let bot_s = (max_y - qh + 1..=max_y).map(&row_span).max().unwrap_or(0) as f32;
            let mid_s = (min_y + bh / 3..=(max_y - bh / 3).max(min_y + bh / 3))
                .map(&row_span)
                .max()
                .unwrap_or(0) as f32;
            if mid_s >= (bw as f32) * 0.80
                && top_s <= (bw as f32 * 0.36).max(4.0)
                && bot_s <= (bw as f32 * 0.36).max(4.0)
            {
                return CursorShapeKind::EwResize;
            }
        }

        // Vertical Resize (`NS` or horizontal row splitter)
        if bh >= 10 && (bh as f32) >= (bw as f32) * 1.45 {
            return CursorShapeKind::NsResize;
        }
        if bw >= 12 && bh >= 12 {
            let qw = (bw / 4).max(1);
            let left_s = (min_x..min_x + qw).map(&col_span).max().unwrap_or(0) as f32;
            let right_s = (max_x - qw + 1..=max_x).map(&col_span).max().unwrap_or(0) as f32;
            let mid_s = (min_x + bw / 3..=(max_x - bw / 3).max(min_x + bw / 3))
                .map(&col_span)
                .max()
                .unwrap_or(0) as f32;
            if mid_s >= (bh as f32) * 0.80
                && left_s <= (bh as f32 * 0.36).max(4.0)
                && right_s <= (bh as f32 * 0.36).max(4.0)
            {
                return CursorShapeKind::NsResize;
            }
        }

        // Diagonal Resize (`NwseResize` vs `NeswResize`)
        if (0.72..=1.38).contains(&aspect) && bw >= 10 && bh >= 10 {
            let mut q_nw = 0usize;
            let mut q_ne = 0usize;
            let mut q_sw = 0usize;
            let mut q_se = 0usize;
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    if !vis[(y as usize) * wu + (x as usize)] {
                        continue;
                    }
                    let west = (x as f32) < cx - 0.5;
                    let east = (x as f32) > cx + 0.5;
                    let north = (y as f32) < cy - 0.5;
                    let south = (y as f32) > cy + 0.5;
                    if north && west {
                        q_nw += 1;
                    } else if north && east {
                        q_ne += 1;
                    } else if south && west {
                        q_sw += 1;
                    } else if south && east {
                        q_se += 1;
                    }
                }
            }
            let nwse = (q_nw + q_se) as f32;
            let nesw = (q_ne + q_sw) as f32;
            if nwse > (nesw * 2.2).max(6.0) {
                return CursorShapeKind::NwseResize;
            }
            if nesw > (nwse * 2.2).max(6.0) {
                return CursorShapeKind::NeswResize;
            }
        }

        // Open / Closed Hand (`Grab`)
        if (0.70..=1.42).contains(&aspect) && bw >= 12 && bh >= 12 && fill >= 0.38 {
            return CursorShapeKind::Grab;
        }
    }

    CursorShapeKind::Default
}

static CAPTURE_CURSOR_IN_VIDEO: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Dynamically toggles whether the controlled host composites its OS cursor into captured video
/// frames (`false` in local-cursor absolute mode to guarantee a single cursor; `true` in locked
/// relative mouse mode; `docs/08` §5.3).
pub fn set_cursor_capture_enabled(enabled: bool) {
    let prev = CAPTURE_CURSOR_IN_VIDEO.swap(enabled, std::sync::atomic::Ordering::AcqRel);
    if prev != enabled {
        platform::on_cursor_capture_changed(enabled);
    }
}

/// Returns whether the controlled host currently composites its OS cursor into captured video frames.
pub fn is_cursor_capture_enabled() -> bool {
    CAPTURE_CURSOR_IN_VIDEO.load(std::sync::atomic::Ordering::Acquire)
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
    #[serde(default)]
    pub virtual_display_ready: bool,
}

/// Fast 4-lane ILP 64-bit word hash over a raw BGRA/RGBA frame buffer for zero-waste static-screen detection.
pub fn fast_hash_frame_u64(bytes: &[u8]) -> u64 {
    const P0: u64 = 0x0000_0100_0000_01b3;
    const P1: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h0: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h1: u64 = 0x8422_2325_cbf2_9ce4;
    let mut h2: u64 = 0x517c_c1b7_2722_0a95;
    let mut h3: u64 = 0x2722_0a95_517c_c1b7;

    let (chunks32, rem32) = bytes.as_chunks::<32>();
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
    let (chunks8, rem) = rem32.as_chunks::<8>();
    for c in chunks8 {
        let w = u64::from_le_bytes(*c);
        h = (h ^ w).wrapping_mul(P0);
    }
    for &b in rem {
        h = (h ^ u64::from(b)).wrapping_mul(P0);
    }
    h ^ (bytes.len() as u64)
}

/// Fast 32-bit word BGRA -> RGBA swizzle (sets alpha = 255) for desktop framebuffer capture.
pub fn bgra_to_rgba_u32(src: &[u8], dst: &mut [u8]) {
    for (&s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()) {
        let px = u32::from_le_bytes(s);
        let rgba = ((px & 0x0000_00FF) << 16)
            | (px & 0x0000_FF00)
            | ((px >> 16) & 0x0000_00FF)
            | 0xFF00_0000;
        *d = rgba.to_le_bytes();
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
        0x53 => 0x47, // KeypadClear / NumLock
        0x54 => 0x4B, // KeypadDivide
        0x55 => 0x43, // KeypadMultiply
        0x56 => 0x4E, // KeypadMinus
        0x57 => 0x45, // KeypadPlus
        0x58 => 0x4C, // KeypadEnter
        0x59 => 0x53, // Keypad1
        0x5A => 0x54, // Keypad2
        0x5B => 0x55, // Keypad3
        0x5C => 0x56, // Keypad4
        0x5D => 0x57, // Keypad5
        0x5E => 0x58, // Keypad6
        0x5F => 0x59, // Keypad7
        0x60 => 0x5B, // Keypad8
        0x61 => 0x5C, // Keypad9
        0x62 => 0x52, // Keypad0
        0x63 => 0x41, // KeypadDecimal
        0x65 => 0x6E, // ContextualMenu
        0x67 => 0x51, // KeypadEquals (Apple Magic Keyboard with Numeric Keypad)
        0x68 => 0x69, // F13
        0x69 => 0x6B, // F14
        0x6A => 0x71, // F15
        0x6B => 0x6A, // F16
        0x6C => 0x40, // F17
        0x6D => 0x4F, // F18
        0x6E => 0x50, // F19
        0x6F => 0x5A, // F20
        0x7F => 0x4A, // Mute
        0x80 => 0x48, // VolumeUp
        0x81 => 0x49, // VolumeDown
        0xE0 => 0x3B, // LeftControl
        0xE1 => 0x38, // LeftShift
        0xE2 => 0x3A, // LeftAlt/Option
        0xE3 => 0x37, // LeftGUI/Command
        0xE4 => 0x3E, // RightControl
        0xE5 => 0x3C, // RightShift
        0xE6 => 0x3D, // RightAlt/Option
        0xE7 => 0x36, // RightGUI/Command
        0xEE => 0x3F, // Fn / Globe (kVK_Function on Apple Magic Keyboard)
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
        0x67 => 0xBB,                         // KeypadEquals -> VK_OEM_PLUS
        0x68..=0x73 => 0x7C + (usage - 0x68), // VK_F13..=VK_F24
        0x7F => 0xAD,                         // VK_VOLUME_MUTE
        0x80 => 0xAF,                         // VK_VOLUME_UP
        0x81 => 0xAE,                         // VK_VOLUME_DOWN
        0xE0 => 0xA2,                         // VK_LCONTROL
        0xE1 => 0xA0,                         // VK_LSHIFT
        0xE2 => 0xA4,                         // VK_LMENU
        0xE3 => 0x5B,                         // VK_LWIN
        0xE4 => 0xA3,                         // VK_RCONTROL
        0xE5 => 0xA1,                         // VK_RSHIFT
        0xE6 => 0xA5,                         // VK_RMENU
        0xE7 => 0x5C,                         // VK_RWIN
        0xE8 => 0xB3,                         // VK_MEDIA_PLAY_PAUSE
        0xE9 => 0xB0,                         // VK_MEDIA_NEXT_TRACK
        0xEA => 0xB1,                         // VK_MEDIA_PREV_TRACK
        _ => return None,
    };
    Some(vk)
}

/// Maps Apple Magic Keyboard media / consumer HID usages to IOKit `NX_KEYTYPE_*` codes
/// (`<IOKit/hidsystem/ev_keymap.h>`, injected via `NSEventTypeSystemDefined` subtype `8` on macOS).
pub fn macos_media_nx_keytype(usage: u16) -> Option<i32> {
    let nx = match usage {
        0x7F => 7,  // NX_KEYTYPE_MUTE
        0x80 => 0,  // NX_KEYTYPE_SOUND_UP
        0x81 => 1,  // NX_KEYTYPE_SOUND_DOWN
        0xE8 => 16, // NX_KEYTYPE_PLAY
        0xE9 => 17, // NX_KEYTYPE_NEXT
        0xEA => 18, // NX_KEYTYPE_PREVIOUS
        0xEB => 3,  // NX_KEYTYPE_BRIGHTNESS_DOWN
        0xEC => 2,  // NX_KEYTYPE_BRIGHTNESS_UP
        0xED => 14, // NX_KEYTYPE_EJECT
        _ => return None,
    };
    Some(nx)
}

/// Returns whether a Win32 Virtual-Key requires `KEYEVENTF_EXTENDEDKEY` (`0x0001`) so games,
/// DirectX/Unreal/Unity titles, terminals, and RDP distinguish navigation/right-hand keys from Numpad.
pub fn is_windows_extended_vk(vk: u16, hid_usage: u16) -> bool {
    if hid_usage == 0x58 || hid_usage == 0x54 {
        return true;
    }
    matches!(
        vk,
        0x21..=0x28
            | 0x2C
            | 0x2D
            | 0x2E
            | 0x5B
            | 0x5C
            | 0x5D
            | 0x6F
            | 0x90
            | 0xA3
            | 0xA5
            | 0xAD
            | 0xAE
            | 0xAF
            | 0xB0
            | 0xB1
            | 0xB3
    )
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalClipboardFileEntry {
    pub local_path: String,
    pub name: String,
    pub size_bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalClipboardBundle {
    pub kind: String, // "files" | "text" | "empty"
    pub text: String,
    pub files: Vec<LocalClipboardFileEntry>,
    pub seq: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalDropTargetHint {
    pub target_kind: String,
    pub target_dir: Option<String>,
    pub display_label: String,
    pub prefer_clipboard_paste: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) fn build_clipboard_file_entries(
    raw_paths: &[String],
    max_entries: usize,
) -> Vec<LocalClipboardFileEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
            continue;
        }
        let path = std::path::Path::new(trimmed);
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(trimmed)
            .to_owned();
        entries.push(LocalClipboardFileEntry {
            local_path: trimmed.to_owned(),
            name,
            size_bytes,
            is_dir,
        });
        if entries.len() >= max_entries {
            break;
        }
    }
    entries
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn percent_decode_uri_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
struct TestClipboardSlot {
    text: String,
    files: Vec<LocalClipboardFileEntry>,
    seq: u64,
    forced_err: Option<String>,
}

#[cfg(test)]
fn test_clipboard_store() -> &'static std::sync::Mutex<TestClipboardSlot> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<TestClipboardSlot>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        std::sync::Mutex::new(TestClipboardSlot {
            text: String::new(),
            files: Vec::new(),
            seq: 0,
            forced_err: None,
        })
    })
}

#[cfg(test)]
pub(crate) fn test_clipboard_get() -> Result<String, String> {
    let g = test_clipboard_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(ref err) = g.forced_err {
        return Err(err.clone());
    }
    Ok(g.text.clone())
}

#[cfg(test)]
pub(crate) fn test_clipboard_set(text: &str) -> Result<(), String> {
    let mut g = test_clipboard_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(ref err) = g.forced_err {
        return Err(err.clone());
    }
    g.text = text.to_owned();
    g.files.clear();
    g.seq = g.seq.saturating_add(1).max(1);
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_clipboard_get_bundle() -> Result<LocalClipboardBundle, String> {
    let g = test_clipboard_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(ref err) = g.forced_err {
        return Err(err.clone());
    }
    if !g.files.is_empty() {
        Ok(LocalClipboardBundle {
            kind: "files".into(),
            text: String::new(),
            files: g.files.clone(),
            seq: g.seq,
        })
    } else if !g.text.is_empty() {
        Ok(LocalClipboardBundle {
            kind: "text".into(),
            text: g.text.clone(),
            files: Vec::new(),
            seq: g.seq,
        })
    } else {
        Ok(LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: g.seq,
        })
    }
}

#[cfg(test)]
pub(crate) fn test_clipboard_set_files(paths: &[String]) -> Result<u64, String> {
    let mut g = test_clipboard_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(ref err) = g.forced_err {
        return Err(err.clone());
    }
    let entries = build_clipboard_file_entries(paths, 64);
    if entries.is_empty() {
        return Err("NO_VALID_CLIPBOARD_FILES: no existing local paths to stage".into());
    }
    g.files = entries;
    g.text.clear();
    g.seq = g.seq.saturating_add(1).max(1);
    Ok(g.seq)
}

#[cfg(all(test, feature = "role-agent"))]
pub(crate) fn set_test_clipboard_forced_error(err: Option<String>) {
    let mut g = test_clipboard_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    g.forced_err = err;
}

// ============================================================================
#[cfg(target_os = "macos")]
#[path = "desktop_host_macos.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "desktop_host_windows.rs"]
pub(crate) mod platform;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[path = "desktop_host_linux.rs"]
mod platform;

pub use platform::{
    core_capture_input_permissions, create_virtual_display, current_cursor_shape, dispatch_input,
    ensure_capture_started, get_clipboard, init_process_dpi_awareness, inspect_active_file_drag,
    inspect_ui_tree, is_virtual_display_ready, latest_capture_seq, latest_h264_seq,
    list_monitor_display_modes, list_monitors, monitor_topology_epoch, permission_status,
    query_session_lock_state, read_local_clipboard_bundle, release_all_modifiers,
    release_single_instance_mutex, remove_virtual_display, request_h264_keyframe,
    request_permission, resolve_drop_target_at, restore_all_display_resolutions, send_key_combo,
    set_capture_fps, set_clipboard, set_h264_bitrate, set_h264_mode, set_hevc_mode,
    set_host_cursor_hidden, set_max_height, set_monitor_display_resolution, set_privacy_blackout,
    start_native_outbound_file_drag, startup_recover_host_cursor_cloak, stop_capture,
    supports_host_cursor_cloak, sync_host_power_keepawake, take_captured_audio, take_captured_h264,
    take_captured_rgba, take_captured_video, try_acquire_single_instance_or_signal_existing,
    wake_capture, write_local_clipboard_files,
};

#[cfg(target_os = "macos")]
pub use platform::sync_controller_app_nap_keepawake;

#[cfg(target_os = "windows")]
pub use platform::{
    UacBoundCaptureState, UacHelperCaptureOutcome, bind_fresh_thread_to_active_input_desktop,
    capture_monitor_rgba_now, dispatch_input_on_bound_desktop,
    ensure_windows_firewall_rules_if_elevated, exclude_hwnd_from_capture,
    has_active_remote_session_flag, init_worker_dpi_and_timer, is_process_elevated,
    is_screen_off_virtual_takeover_active, last_capture_tenths_ms_for, latest_capture_seq_for,
    latest_captured_rgba_arc, mark_system_desktop_worker_mode, query_active_input_desktop_name,
    recycle_rgba_arc, register_frame_notify, restore_auto_virtual_display_if_active,
};

/// Enables cross-integrity (`Medium-IL explorer.exe` -> `High-IL requireAdministrator`) native file
/// drag-and-drop on a Win32 `HWND` via `ChangeWindowMessageFilterEx` + `DragAcceptFiles` +
/// `WM_DROPFILES` interception (`Issue #2`). Clean no-op on non-Windows targets.
pub fn enable_window_uipi_file_drop<F>(hwnd_isize: isize, on_files_dropped: F)
where
    F: Fn(Vec<String>, i32, i32) + Send + Sync + 'static,
{
    #[cfg(target_os = "windows")]
    {
        platform::enable_window_uipi_file_drop_impl(
            hwnd_isize,
            std::sync::Arc::new(on_files_dropped),
        );
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (hwnd_isize, on_files_dropped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_cursor_mask_classifier_distinguishes_blank_ibeam_resize_and_crosshair() {
        let blank = vec![false; 32 * 32];
        assert_eq!(
            classify_custom_cursor_mask(32, 32, 0, 0, &blank),
            kuku_proto::CursorShapeKind::Hidden
        );

        // Tall thin-stem I-beam (`32x32`, top/bottom serifs `x=11..=19`, vertical stem `x=15`, `y=6..=25`)
        let mut ibeam = vec![false; 32 * 32];
        for x in 11..=19 {
            ibeam[6 * 32 + x] = true;
            ibeam[25 * 32 + x] = true;
        }
        for y in 6..=25 {
            ibeam[y * 32 + 15] = true;
        }
        assert_eq!(
            classify_custom_cursor_mask(32, 32, 15, 15, &ibeam),
            kuku_proto::CursorShapeKind::Text
        );

        // Horizontal resize arrow (`<-->`, `x=6..=25`, `y=14..=17`)
        let mut ew = vec![false; 32 * 32];
        for y in 14..=17 {
            for x in 6..=25 {
                ew[y * 32 + x] = true;
            }
        }
        assert_eq!(
            classify_custom_cursor_mask(32, 32, 15, 15, &ew),
            kuku_proto::CursorShapeKind::EwResize
        );

        // Centered `+` crosshair (`x=8..=24` at `y=16`, `y=8..=24` at `x=16`)
        let mut cross = vec![false; 32 * 32];
        for k in 8..=24 {
            cross[16 * 32 + k] = true;
            cross[k * 32 + 16] = true;
        }
        assert_eq!(
            classify_custom_cursor_mask(32, 32, 16, 16, &cross),
            kuku_proto::CursorShapeKind::Crosshair
        );
    }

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
        assert_eq!(hid_usage_to_macos_keycode(0x58), Some(0x4C)); // KeypadEnter
        assert_eq!(hid_usage_to_macos_keycode(0x67), Some(0x51)); // KeypadEquals
        assert_eq!(hid_usage_to_macos_keycode(0x68), Some(0x69)); // F13
        assert_eq!(hid_usage_to_macos_keycode(0x6F), Some(0x5A)); // F20
        assert_eq!(hid_usage_to_macos_keycode(0xE3), Some(0x37)); // Left Command
        assert_eq!(hid_usage_to_macos_keycode(0xEE), Some(0x3F)); // Fn / Globe
        assert_eq!(macos_media_nx_keytype(0xE8), Some(16)); // Play/Pause
        assert_eq!(macos_media_nx_keytype(0x80), Some(0)); // Sound Up
        assert_eq!(hid_usage_to_windows_vk(0x04), Some(0x41)); // VK_A
        assert_eq!(hid_usage_to_windows_vk(0x28), Some(0x0D)); // VK_RETURN
        assert_eq!(hid_usage_to_windows_vk(0xE3), Some(0x5B)); // VK_LWIN
        assert_eq!(hid_usage_to_windows_vk(0xE8), Some(0xB3)); // VK_MEDIA_PLAY_PAUSE
        assert_eq!(hid_usage_to_windows_vk(0x58), Some(0x0D)); // Numpad Enter
        assert_eq!(hid_usage_to_windows_vk(0x59), Some(0x61)); // VK_NUMPAD1
        assert_eq!(hid_usage_to_windows_vk(0x65), Some(0x5D)); // VK_APPS
        assert_eq!(hid_usage_to_windows_vk(0x68), Some(0x7C)); // VK_F13
        assert_eq!(hid_usage_to_windows_vk(0x73), Some(0x87)); // VK_F24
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

    #[test]
    fn cursor_capture_toggle_and_release_all_reset_input_state() {
        assert!(!is_cursor_capture_enabled());
        set_cursor_capture_enabled(true);
        assert!(is_cursor_capture_enabled());
        set_cursor_capture_enabled(false);
        assert!(!is_cursor_capture_enabled());

        let mon = DesktopMonitorInfo {
            id: "display-0".into(),
            name: "Display 1".into(),
            width: 1920,
            height: 1080,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: true,
            is_virtual: false,
            native_id: 1,
        };
        let mut st = DesktopInputState {
            last_buttons: 0x03,
            multitouch_down: true,
            held_modifier_mask: 0x05,
            ..DesktopInputState::default()
        };
        dispatch_input(&mon, &mut st, &KrpInputPacket::ReleaseAll).unwrap();
        assert_eq!(st.last_buttons, 0);
        assert!(!st.multitouch_down);
        assert_eq!(st.held_modifier_mask, 0);
        assert!(send_key_combo("release_all_modifiers").is_ok());

        // Idle 10-slot Multitouch(0,0) release sweep MUST NOT synthesize a PointerMouse jump to (0,0)!
        let mut idle_st = DesktopInputState {
            last_abs_x: 1420.0,
            last_abs_y: 860.0,
            seeded_abs: true,
            ..DesktopInputState::default()
        };
        let sweep_slots: Vec<kuku_core::TouchSlotCommand> = (0..10u32)
            .map(|slot| kuku_core::TouchSlotCommand {
                slot,
                tracking_id: -1,
                x: 0,
                y: 0,
                pressure: 0,
            })
            .collect();
        assert!(
            translate_desktop_multitouch_packet(&mon, &mut idle_st, true, &sweep_slots).is_none()
        );
        dispatch_input(
            &mon,
            &mut idle_st,
            &KrpInputPacket::Multitouch {
                normalized: true,
                slots: sweep_slots.clone(),
            },
        )
        .unwrap();
        assert_eq!(idle_st.last_abs_x, 1420.0);
        assert_eq!(idle_st.last_abs_y, 860.0);

        // Active touch-down followed by a 10-slot (0,0) release sweep releases Left button in-place
        let down_pkt = translate_desktop_multitouch_packet(
            &mon,
            &mut idle_st,
            true,
            &[kuku_core::TouchSlotCommand {
                slot: 0,
                tracking_id: 1,
                x: 32_768,
                y: 32_768,
                pressure: 1024,
            }],
        )
        .expect("touch down translates to pointer down");
        assert!(idle_st.multitouch_down);
        assert_eq!(
            down_pkt,
            KrpInputPacket::PointerMouse {
                relative: false,
                buttons: 0x01,
                x_or_dx: 32_768,
                y_or_dy: 32_768,
            }
        );
        idle_st.last_buttons = 0x01;
        let up_pkt = translate_desktop_multitouch_packet(&mon, &mut idle_st, true, &sweep_slots)
            .expect("active touch sweep translates to in-place button up");
        assert!(!idle_st.multitouch_down);
        assert_eq!(
            up_pkt,
            KrpInputPacket::PointerMouse {
                relative: true,
                buttons: 0,
                x_or_dx: 0,
                y_or_dy: 0,
            }
        );
    }

    #[test]
    fn clipboard_bundle_entry_builder_and_uri_decoder_handle_files_dirs_and_percent_escapes() {
        let tmp = std::env::temp_dir().join(format!("kuku_clip_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let file_a = tmp.join("hello world.txt");
        let dir_b = tmp.join("sub dir");
        std::fs::write(&file_a, b"abcde").unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        let missing = tmp.join("does_not_exist.bin");
        let raw = vec![
            file_a.to_string_lossy().into_owned(),
            file_a.to_string_lossy().into_owned(),
            dir_b.to_string_lossy().into_owned(),
            missing.to_string_lossy().into_owned(),
        ];
        let entries = build_clipboard_file_entries(&raw, 64);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "hello world.txt");
        assert_eq!(entries[0].size_bytes, 5);
        assert!(!entries[0].is_dir);
        assert_eq!(entries[1].name, "sub dir");
        assert_eq!(entries[1].size_bytes, 0);
        assert!(entries[1].is_dir);

        assert_eq!(
            percent_decode_uri_path("/tmp/hello%20world%25test%231.txt"),
            "/tmp/hello world%test#1.txt"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compute_virtual_desktop_bounds_and_pointer_mapping_handle_negative_origins() {
        let single = vec![DesktopMonitorInfo {
            id: "display-0".into(),
            name: "Display 1 (Primary)".into(),
            width: 1920,
            height: 1080,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: true,
            is_virtual: false,
            native_id: 1,
        }];
        assert!(compute_virtual_desktop_bounds(&single).is_none());

        // Single physical monitor + already-present `"desktop-all"` entry must still return `None`.
        let mut with_existing = single.clone();
        with_existing.push(DesktopMonitorInfo {
            id: ALL_MONITORS_TARGET_ID.into(),
            name: "All Displays".into(),
            width: 1920,
            height: 1080,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: false,
            native_id: 0,
        });
        assert!(compute_virtual_desktop_bounds(&with_existing).is_none());

        // Dual monitor with secondary monitor arranged to the LEFT and ABOVE primary:
        // Monitor 2 (`-2560..-0`, `-360..1080` @ 144Hz), Monitor 1 (`0..1920`, `0..1080` @ 60Hz)
        // -> Combined bounding box `(-2560, -360)` with `width = 4480`, `height = 1440`, `refresh_rate = 144`.
        let monitors = vec![
            DesktopMonitorInfo {
                id: "display-0".into(),
                name: "Display 1 (Primary)".into(),
                width: 1920,
                height: 1080,
                origin_x: 0,
                origin_y: 0,
                refresh_rate: 60,
                is_primary: true,
                is_virtual: false,
                native_id: 1,
            },
            DesktopMonitorInfo {
                id: "display-1".into(),
                name: "Display 2".into(),
                width: 2560,
                height: 1440,
                origin_x: -2560,
                origin_y: -360,
                refresh_rate: 144,
                is_primary: false,
                is_virtual: false,
                native_id: 2,
            },
        ];

        let all = compute_virtual_desktop_bounds(&monitors).expect("2 monitors produce desktop-all");
        assert_eq!(all.id, ALL_MONITORS_TARGET_ID);
        assert_eq!(all.origin_x, -2560);
        assert_eq!(all.origin_y, -360);
        assert_eq!(all.width, 4480);
        assert_eq!(all.height, 1440);
        assert_eq!(all.refresh_rate, 144);
        assert!(!all.is_primary);
        assert!(!all.is_virtual);

        let resolved =
            resolve_target_monitor(&monitors, Some(ALL_MONITORS_TARGET_ID)).expect("resolves desktop-all");
        assert_eq!(resolved.id, ALL_MONITORS_TARGET_ID);
        assert_eq!((resolved.origin_x, resolved.origin_y), (-2560, -360));

        // Top-left corner `(0, 0)` maps to `(-2560, -360)` on negative-origin Monitor 2
        let (tl_x, tl_y) = map_pointer_to_monitor(&all, 0, 0);
        assert_eq!((tl_x.round() as i32, tl_y.round() as i32), (-2560, -360));

        // Bottom-right corner `(65535, 65535)` maps to `(1919, 1079)` on Monitor 1
        let (br_x, br_y) = map_pointer_to_monitor(&all, 65_535, 65_535);
        assert_eq!((br_x.round() as i32, br_y.round() as i32), (1919, 1079));

        // Exact boundary click inside Monitor 2 (`x = -1280, y = 360`) via normalized coords
        let norm_m2_x = (((-1280.0_f64 - (-2560.0_f64)) / 4479.0_f64) * 65_535.0_f64).round() as i32;
        let norm_m2_y = (((360.0_f64 - (-360.0_f64)) / 1439.0_f64) * 65_535.0_f64).round() as i32;
        let (m2_gx, m2_gy) = map_pointer_to_monitor(&all, norm_m2_x, norm_m2_y);
        assert_eq!((m2_gx.round() as i32, m2_gy.round() as i32), (-1280, 360));

        // Canvas sizing caps dual-4K (`7680x2160`) proportionally to `3840x1080` even dimensions
        assert_eq!(compute_all_monitors_canvas_dims(7680, 2160, 0), (3840, 1080));
        assert_eq!(compute_all_monitors_canvas_dims(3840, 1080, 0), (3840, 1080));
        assert_eq!(compute_all_monitors_canvas_dims(3840, 4320, 0), (1920, 2160));
        let (cw, ch) = compute_all_monitors_canvas_dims(4480, 1440, 0);
        assert_eq!(cw, 3840);
        assert_eq!(ch % 2, 0);
        assert!(ch <= 2160);

        // Compositor paints negative-origin left monitor (Red) and primary right monitor (Blue)
        let left_mon = DesktopMonitorInfo {
            id: "display-1".into(),
            name: "Left".into(),
            width: 1920,
            height: 1080,
            origin_x: -1920,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: false,
            native_id: 2,
        };
        let right_mon = DesktopMonitorInfo {
            id: "display-0".into(),
            name: "Right".into(),
            width: 1920,
            height: 1080,
            origin_x: 0,
            origin_y: 0,
            refresh_rate: 60,
            is_primary: true,
            is_virtual: false,
            native_id: 1,
        };
        let pair = [right_mon.clone(), left_mon.clone()];
        let vbounds = compute_virtual_desktop_bounds(&pair).unwrap();
        let red_rgba: Vec<u8> = [220u8, 20, 30, 255].repeat(40 * 20);
        let blue_rgba: Vec<u8> = [10u8, 80, 240, 255].repeat(40 * 20);
        let mut canvas = Vec::new();
        assert!(composite_monitors_into_rgba_canvas(
            &vbounds,
            80,
            20,
            &[
                MonitorRgbaSource {
                    monitor: &left_mon,
                    src_w: 40,
                    src_h: 20,
                    rgba: &red_rgba,
                },
                MonitorRgbaSource {
                    monitor: &right_mon,
                    src_w: 40,
                    src_h: 20,
                    rgba: &blue_rgba,
                },
            ],
            &mut canvas,
        ));
        assert_eq!(canvas.len(), 80 * 20 * 4);
        let left_px_off = (10 * 80 + 10) * 4;
        let right_px_off = (10 * 80 + 60) * 4;
        assert_eq!(&canvas[left_px_off..left_px_off + 4], &[220, 20, 30, 255]);
        assert_eq!(&canvas[right_px_off..right_px_off + 4], &[10, 80, 240, 255]);
    }
}
