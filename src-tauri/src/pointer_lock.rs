//! Native OS-level pointer lock, cursor confinement, and unconditional emergency cursor restore
//! for desktop remote control & 3D/FPS relative-mouse sessions (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §5.3).
//!
//! Why native OS pointer lock instead of browser `Element.requestPointerLock()` alone:
//! - Browser DOM Pointer Lock requires a transient user activation gesture, shows intrusive
//!   repeated browser toast banners, and swallows `Escape` before the remote session can see it.
//! - Native OS pointer lock (`CoreGraphics` `CGAssociateMouseAndMouseCursorPosition` on macOS,
//!   Win32 `ClipCursor` + `SetCursorPos` on Windows, and Tauri window cursor grab on Linux)
//!   locks at an exact stage anchor `(fix_x_pct, fix_y_pct)`, keeps `CURSOR_HIDDEN` strictly
//!   balanced, and restores the user's original entry cursor position unconditionally on unlock,
//!   focus loss, session disconnect, or window close.

use std::sync::atomic::{AtomicBool, Ordering};

static POINTER_LOCKED: AtomicBool = AtomicBool::new(false);

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn clamp_anchor_pct(pct: f64) -> f64 {
    if pct.is_finite() {
        pct.clamp(0.1, 0.9)
    } else {
        0.5
    }
}

/// Evaluates whether the active Win32 foreground window (or its `GA_ROOT` top-level owner, covering
/// cross-process WebView2 child `HWND`s) still belongs to `my_pid` and is not minimized (`IsIconic`).
#[cfg(any(target_os = "windows", test))]
fn is_win32_foreground_owned_by_us(
    my_pid: u32,
    fg_pid: u32,
    root_pid: u32,
    is_iconic: bool,
) -> bool {
    my_pid != 0 && !is_iconic && (fg_pid == my_pid || root_pid == my_pid)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
        fn CGWarpMouseCursorPosition(new_cursor_position: CGPoint) -> i32;
        fn CGAssociateMouseAndMouseCursorPosition(connected: bool) -> i32;
        fn CGDisplayHideCursor(display: u32) -> i32;
        fn CGDisplayShowCursor(display: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
    static SAVED_ENTRY_POS: OnceLock<Mutex<Option<(f64, f64)>>> = OnceLock::new();

    fn saved_pos_slot() -> &'static Mutex<Option<(f64, f64)>> {
        SAVED_ENTRY_POS.get_or_init(|| Mutex::new(None))
    }

    fn current_quartz_mouse_pos() -> Option<(f64, f64)> {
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

    pub fn set_pointer_lock(
        window: &tauri::WebviewWindow,
        locked: bool,
        fix_x_pct: f64,
        fix_y_pct: f64,
    ) -> Result<bool, String> {
        if !locked {
            restore_unconditional();
            return Ok(false);
        }

        let fx = super::clamp_anchor_pct(fix_x_pct);
        let fy = super::clamp_anchor_pct(fix_y_pct);

        if !super::POINTER_LOCKED.load(Ordering::Acquire)
            && let Some(cur_pos) = current_quartz_mouse_pos()
            && let Ok(mut guard) = saved_pos_slot().lock()
        {
            *guard = Some(cur_pos);
        }

        let scale = window.scale_factor().unwrap_or(2.0).max(1.0);
        let pos = window
            .inner_position()
            .map_err(|e| format!("macOS inner_position failed: {e}"))?;
        let size = window
            .inner_size()
            .map_err(|e| format!("macOS inner_size failed: {e}"))?;

        let lx = (pos.x as f64) / scale;
        let ly = (pos.y as f64) / scale;
        let lw = ((size.width as f64) / scale).max(1.0);
        let lh = ((size.height as f64) / scale).max(1.0);
        let anchor_pt = CGPoint {
            x: lx + lw * fx,
            y: ly + lh * fy,
        };

        unsafe {
            let _ = CGWarpMouseCursorPosition(anchor_pt);
            let _ = CGAssociateMouseAndMouseCursorPosition(false);
            if !CURSOR_HIDDEN.swap(true, Ordering::AcqRel) {
                let _ = CGDisplayHideCursor(CGMainDisplayID());
            }
        }
        super::POINTER_LOCKED.store(true, Ordering::Release);
        Ok(true)
    }

    pub fn restore_unconditional() {
        super::POINTER_LOCKED.store(false, Ordering::Release);
        if cfg!(test) {
            CURSOR_HIDDEN.store(false, Ordering::Release);
            if let Ok(mut guard) = saved_pos_slot().lock() {
                let _ = guard.take();
            }
            return;
        }
        unsafe {
            let _ = CGAssociateMouseAndMouseCursorPosition(true);
            if CURSOR_HIDDEN.swap(false, Ordering::AcqRel) {
                let _ = CGDisplayShowCursor(CGMainDisplayID());
            }
        }
        let prev = saved_pos_slot().lock().ok().and_then(|mut g| g.take());
        if let Some((sx, sy)) = prev {
            unsafe {
                let _ = CGWarpMouseCursorPosition(CGPoint { x: sx, y: sy });
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::Duration;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(clippy::upper_case_acronyms)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(clippy::upper_case_acronyms)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    const GA_ROOT: u32 = 2;
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(lp_point: *mut POINT) -> i32;
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn ClipCursor(lp_rect: *const RECT) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetAncestor(hwnd: *mut c_void, ga_flags: u32) -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
        fn CloseDesktop(h_desktop: *mut c_void) -> i32;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ForegroundState {
        OwnedAndActive,
        TransientNull,
        LostToExternal,
    }

    static SAVED_ENTRY_POS: OnceLock<Mutex<Option<(i32, i32)>>> = OnceLock::new();
    static ACTIVE_LOCKED_WINDOW: OnceLock<Mutex<Option<tauri::WebviewWindow>>> = OnceLock::new();
    static WATCHDOG_WAKE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
    static WATCHDOG_STARTED: AtomicBool = AtomicBool::new(false);

    fn saved_pos_slot() -> &'static Mutex<Option<(i32, i32)>> {
        SAVED_ENTRY_POS.get_or_init(|| Mutex::new(None))
    }

    fn active_win_slot() -> &'static Mutex<Option<tauri::WebviewWindow>> {
        ACTIVE_LOCKED_WINDOW.get_or_init(|| Mutex::new(None))
    }

    fn watchdog_wake_pair() -> &'static (Mutex<bool>, Condvar) {
        WATCHDOG_WAKE.get_or_init(|| (Mutex::new(false), Condvar::new()))
    }

    fn check_foreground_ownership() -> ForegroundState {
        unsafe {
            // If Windows switched to UAC Secure Desktop or Lock Screen (`WinSta0\Winlogon`),
            // `OpenInputDesktop` fails for the user controller process — release immediately!
            let h_desk = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if h_desk.is_null() {
                return ForegroundState::LostToExternal;
            }
            let _ = CloseDesktop(h_desk);

            let fg = GetForegroundWindow();
            if fg.is_null() {
                return ForegroundState::TransientNull;
            }
            let mut fg_pid: u32 = 0;
            let _ = GetWindowThreadProcessId(fg, &mut fg_pid);
            let root = GetAncestor(fg, GA_ROOT);
            let top = if root.is_null() { fg } else { root };
            let mut root_pid: u32 = 0;
            let _ = GetWindowThreadProcessId(top, &mut root_pid);
            let is_iconic = IsIconic(top) != 0;
            if super::is_win32_foreground_owned_by_us(
                std::process::id(),
                fg_pid,
                root_pid,
                is_iconic,
            ) {
                ForegroundState::OwnedAndActive
            } else {
                ForegroundState::LostToExternal
            }
        }
    }

    /// Spawns a single 0%-idle foreground safety watchdog thread (`kuku-win-ptr-guard`) that
    /// unconditionally releases `ClipCursor` + cursor hiding within <=25ms whenever the user
    /// presses `Alt+Tab`, hits the `Win` key, opens Task Manager, triggers UAC, or minimizes,
    /// even if WebView2 swallows or delays Tauri's `WindowEvent::Focused(false)`.
    fn notify_and_ensure_foreground_watchdog() {
        if cfg!(test) {
            return;
        }
        if WATCHDOG_STARTED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let _ = std::thread::Builder::new()
                .name("kuku-win-ptr-guard".into())
                .spawn(|| {
                    let pair = watchdog_wake_pair();
                    let mut null_fg_streak: u8 = 0;
                    loop {
                        if !super::POINTER_LOCKED.load(Ordering::Acquire) {
                            null_fg_streak = 0;
                            let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
                            while !super::POINTER_LOCKED.load(Ordering::Acquire) && !*guard {
                                guard = pair.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                            *guard = false;
                            continue;
                        }

                        match check_foreground_ownership() {
                            ForegroundState::OwnedAndActive => {
                                null_fg_streak = 0;
                            }
                            ForegroundState::TransientNull => {
                                null_fg_streak = null_fg_streak.saturating_add(1);
                                if null_fg_streak >= 2 {
                                    null_fg_streak = 0;
                                    restore_unconditional();
                                    continue;
                                }
                            }
                            ForegroundState::LostToExternal => {
                                null_fg_streak = 0;
                                restore_unconditional();
                                continue;
                            }
                        }

                        let guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
                        let (mut next_guard, _) = pair
                            .1
                            .wait_timeout(guard, Duration::from_millis(25))
                            .unwrap_or_else(|e| e.into_inner());
                        *next_guard = false;
                    }
                });
        }
        let pair = watchdog_wake_pair();
        if let Ok(mut guard) = pair.0.lock() {
            *guard = true;
            pair.1.notify_all();
        }
    }

    pub fn set_pointer_lock(
        window: &tauri::WebviewWindow,
        locked: bool,
        fix_x_pct: f64,
        fix_y_pct: f64,
    ) -> Result<bool, String> {
        if !locked {
            restore_unconditional();
            let _ = window.set_cursor_grab(false);
            let _ = window.set_cursor_visible(true);
            return Ok(false);
        }

        // Refuse to trap the user's physical mouse if a delayed IPC request arrives after our
        // controller process has already lost foreground focus (e.g. `Alt+Tab` / `Win` / UAC).
        if !cfg!(test) && check_foreground_ownership() != ForegroundState::OwnedAndActive {
            restore_unconditional();
            let _ = window.set_cursor_grab(false);
            let _ = window.set_cursor_visible(true);
            return Ok(false);
        }

        let fx = super::clamp_anchor_pct(fix_x_pct);
        let fy = super::clamp_anchor_pct(fix_y_pct);

        if !super::POINTER_LOCKED.load(Ordering::Acquire) {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) } != 0
                && let Ok(mut guard) = saved_pos_slot().lock()
            {
                *guard = Some((pt.x, pt.y));
            }
        }

        let pos = window
            .inner_position()
            .map_err(|e| format!("Windows inner_position failed: {e}"))?;
        let size = window
            .inner_size()
            .map_err(|e| format!("Windows inner_size failed: {e}"))?;

        let w = (size.width.max(2)) as i32;
        let h = (size.height.max(2)) as i32;
        let rect = RECT {
            left: pos.x,
            top: pos.y,
            right: pos.x.saturating_add(w),
            bottom: pos.y.saturating_add(h),
        };
        let anchor_x = pos.x.saturating_add(((w as f64) * fx).round() as i32);
        let anchor_y = pos.y.saturating_add(((h as f64) * fy).round() as i32);

        if let Ok(mut guard) = active_win_slot().lock() {
            if let Some(prev) = guard.as_ref()
                && prev.label() != window.label()
            {
                let _ = prev.set_cursor_grab(false);
                let _ = prev.set_cursor_visible(true);
            }
            *guard = Some(window.clone());
        }

        unsafe {
            let _ = SetCursorPos(anchor_x, anchor_y);
            let _ = ClipCursor(&rect);
        }
        let _ = window.set_cursor_grab(true);
        let _ = window.set_cursor_visible(false);

        super::POINTER_LOCKED.store(true, Ordering::Release);
        notify_and_ensure_foreground_watchdog();
        Ok(true)
    }

    pub fn restore_unconditional() {
        super::POINTER_LOCKED.store(false, Ordering::Release);
        if cfg!(test) {
            if let Ok(mut guard) = active_win_slot().lock() {
                let _ = guard.take();
            }
            if let Ok(mut guard) = saved_pos_slot().lock() {
                let _ = guard.take();
            }
            return;
        }
        unsafe {
            let _ = ClipCursor(ptr::null());
        }
        let prev_win = active_win_slot().lock().ok().and_then(|mut g| g.take());
        if let Some(win) = prev_win {
            use tauri::Emitter;
            let _ = win.set_cursor_grab(false);
            let _ = win.set_cursor_visible(true);
            let _ = win.emit("native-pointer-lock-released", ());
        }
        // Second `ClipCursor(NULL)` after `set_cursor_grab(false)` guarantees neither our clip
        // rectangle nor Wry/Tao's internal grab clip survives focus loss or rapid unlock!
        unsafe {
            let _ = ClipCursor(ptr::null());
        }
        let prev_pos = saved_pos_slot().lock().ok().and_then(|mut g| g.take());
        if let Some((sx, sy)) = prev_pos {
            unsafe {
                let _ = SetCursorPos(sx, sy);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::Ordering;
    use std::sync::{Mutex, OnceLock};

    static ACTIVE_LOCKED_WINDOW: OnceLock<Mutex<Option<tauri::WebviewWindow>>> = OnceLock::new();

    fn active_win_slot() -> &'static Mutex<Option<tauri::WebviewWindow>> {
        ACTIVE_LOCKED_WINDOW.get_or_init(|| Mutex::new(None))
    }

    pub fn set_pointer_lock(
        window: &tauri::WebviewWindow,
        locked: bool,
        fix_x_pct: f64,
        fix_y_pct: f64,
    ) -> Result<bool, String> {
        if !locked {
            restore_unconditional();
            let _ = window.set_cursor_grab(false);
            let _ = window.set_cursor_visible(true);
            return Ok(false);
        }

        let fx = super::clamp_anchor_pct(fix_x_pct);
        let fy = super::clamp_anchor_pct(fix_y_pct);
        if let Ok(size) = window.inner_size() {
            let ax = ((size.width.max(2) as f64) * fx).round() as i32;
            let ay = ((size.height.max(2) as f64) * fy).round() as i32;
            let _ = window
                .set_cursor_position(tauri::Position::Physical(tauri::PhysicalPosition::new(ax, ay)));
        }
        let _ = window.set_cursor_grab(true);
        let _ = window.set_cursor_visible(false);
        if let Ok(mut guard) = active_win_slot().lock() {
            *guard = Some(window.clone());
        }
        super::POINTER_LOCKED.store(true, Ordering::Release);
        Ok(true)
    }

    pub fn restore_unconditional() {
        super::POINTER_LOCKED.store(false, Ordering::Release);
        let prev_win = active_win_slot().lock().ok().and_then(|mut g| g.take());
        if let Some(win) = prev_win {
            let _ = win.set_cursor_grab(false);
            let _ = win.set_cursor_visible(true);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod imp {
    use std::sync::atomic::Ordering;

    pub fn set_pointer_lock(
        window: &tauri::WebviewWindow,
        locked: bool,
        fix_x_pct: f64,
        fix_y_pct: f64,
    ) -> Result<bool, String> {
        let _ = (window, locked, fix_x_pct, fix_y_pct);
        super::POINTER_LOCKED.store(false, Ordering::Release);
        Ok(false)
    }

    pub fn restore_unconditional() {
        super::POINTER_LOCKED.store(false, Ordering::Release);
    }
}

/// Locks (`locked == true`) or unlocks (`locked == false`) the local OS mouse pointer inside
/// `window` around normalized client anchor `(fix_x_pct, fix_y_pct)` (`0.1..=0.9`), hiding the
/// local cursor while locked and restoring the original pre-lock position upon unlock.
pub fn set_pointer_lock(
    window: &tauri::WebviewWindow,
    locked: bool,
    fix_x_pct: f64,
    fix_y_pct: f64,
) -> Result<bool, String> {
    imp::set_pointer_lock(window, locked, fix_x_pct, fix_y_pct)
}

/// Unconditionally releases any active OS pointer lock, restores cursor association & visibility,
/// and warps the pointer back to its saved pre-lock entry position (`docs/08` §5.3).
pub fn restore_pointer_lock_unconditional() {
    imp::restore_unconditional();
}

/// Returns whether native OS pointer lock is currently engaged.
pub fn is_pointer_locked() -> bool {
    POINTER_LOCKED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconditional_restore_is_idempotent_when_unlocked() {
        assert!(!is_pointer_locked());
        restore_pointer_lock_unconditional();
        restore_pointer_lock_unconditional();
        assert!(!is_pointer_locked());
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    #[test]
    fn anchor_percentage_clamps_bounds_and_nan_cleanly() {
        assert_eq!(clamp_anchor_pct(0.0), 0.1);
        assert_eq!(clamp_anchor_pct(-5.0), 0.1);
        assert_eq!(clamp_anchor_pct(1.0), 0.9);
        assert_eq!(clamp_anchor_pct(f64::INFINITY), 0.5);
        assert_eq!(clamp_anchor_pct(f64::NEG_INFINITY), 0.5);
        assert_eq!(clamp_anchor_pct(0.5), 0.5);
        assert_eq!(clamp_anchor_pct(f64::NAN), 0.5);
    }

    #[test]
    fn win32_foreground_pid_classifier_accepts_webview2_child_and_rejects_alt_tab_or_iconic() {
        // Direct Tauri top-level HWND focused
        assert!(is_win32_foreground_owned_by_us(4200, 4200, 4200, false));
        // Embedded WebView2 child HWND (`msedgewebview2.exe` PID 9900 parented under root PID 4200)
        assert!(is_win32_foreground_owned_by_us(4200, 9900, 4200, false));
        // Minimized window must immediately release ClipCursor
        assert!(!is_win32_foreground_owned_by_us(4200, 4200, 4200, true));
        // External foreground window (`Alt+Tab`, `Win` Start menu, Task Manager, Explorer)
        assert!(!is_win32_foreground_owned_by_us(4200, 1804, 1804, false));
        assert!(!is_win32_foreground_owned_by_us(0, 0, 0, false));
    }
}
