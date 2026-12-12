//! Native Windows Low-Level Keyboard Hook (`SetWindowsHookExW(WH_KEYBOARD_LL, ...)`) for seamless
//! remote desktop system-shortcut passthrough (`Win`, `Win+D`, `Win+E`, `Win+R`, `Win+Tab`,
//! `Alt+Tab`, `Alt+Shift+Tab`, `Alt+Esc`, `Alt+F4`, `Alt+Space`, `Ctrl+Esc`, `Ctrl+Shift+Esc`,
//! `PrintScreen`).
//!
//! Safety & Zero-Overhead Invariants:
//! 1. **Zero idle OS hook**: `WH_KEYBOARD_LL` is installed ONLY while at least one remote desktop
//!    stage window has `captureSystemShortcuts` enabled, and is immediately removed via
//!    `UnhookWindowsHookEx` when leaving the stage, toggling capture off, or closing the window.
//! 2. **Zero lock inside `WH_KEYBOARD_LL`**: The Win32 hook callback executes exclusively on the
//!    dedicated `"kuku-win-kbd-hook"` message-pump thread, reads only lock-free atomics
//!    (`ARMED_COUNT` / `ARMED_TOP_HWNDS`), verifies foreground ownership (`GetForegroundWindow` +
//!    `GetAncestor(GA_ROOT)` + `!IsIconic` + `OpenInputDesktop`), and forwards intercepted events
//!    over a non-blocking bounded `SyncSender::try_send` so Windows `LowLevelHooksTimeout` is never hit.
//! 3. **Loopback anti-feedback**: Any event with `LLKHF_INJECTED` (`0x10`) or
//!    `LLKHF_LOWER_IL_INJECTED` (`0x02`) from `SendInput` is passed straight to `CallNextHookEx`.
//! 4. **Strict 1-to-1 key-up pairing**: A 256-bit `swallowed_vks` bitmap guarantees that every key
//!    whose `keydown` was swallowed by `WH_KEYBOARD_LL` also has its matching `keyup` swallowed and
//!    routed through the exact same FIFO event channel — even if `Win` or `Alt` is released before
//!    the chord key or if window focus changes mid-keystroke.

#[cfg(any(target_os = "windows", test))]
pub(crate) const LLKHF_EXTENDED: u32 = 0x01;
#[cfg(any(target_os = "windows", test))]
pub(crate) const LLKHF_LOWER_IL_INJECTED: u32 = 0x02;
#[cfg(any(target_os = "windows", test))]
pub(crate) const LLKHF_INJECTED: u32 = 0x10;

#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_LCTRL: u8 = 1 << 0;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_RCTRL: u8 = 1 << 1;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_LSHIFT: u8 = 1 << 2;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_RSHIFT: u8 = 1 << 3;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_LALT: u8 = 1 << 4;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_RALT: u8 = 1 << 5;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_LWIN: u8 = 1 << 6;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub(crate) const MOD_RWIN: u8 = 1 << 7;

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSystemKeyPayload {
    pub window_label: String,
    pub code: &'static str,
    pub down: bool,
    pub repeat: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeTrackpadGesturePayload {
    pub window_label: String,
    /// `0` = continuous scroll phase enrichment, `1..=10` = `TrackpadGestureKind`.
    pub kind: u8,
    /// Packed `WheelScroll.phase_flags` when `kind == 0`, else `TrackpadGesturePhase as u8`.
    pub phase: u8,
    pub value: f32,
    pub aux_value: f32,
    pub alt_key: bool,
    pub client_x: f64,
    pub client_y: f64,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn modifier_bit_for_vk(vk_code: u32, scan_code: u32, flags: u32) -> u8 {
    let ext = (flags & LLKHF_EXTENDED) != 0;
    match vk_code {
        0xA2 => MOD_LCTRL,
        0xA3 => MOD_RCTRL,
        0x11 => {
            if ext {
                MOD_RCTRL
            } else {
                MOD_LCTRL
            }
        }
        0xA0 => MOD_LSHIFT,
        0xA1 => MOD_RSHIFT,
        0x10 => {
            if (scan_code & 0xFF) == 0x36 {
                MOD_RSHIFT
            } else {
                MOD_LSHIFT
            }
        }
        0xA4 => MOD_LALT,
        0xA5 => MOD_RALT,
        0x12 => {
            if ext {
                MOD_RALT
            } else {
                MOD_LALT
            }
        }
        0x5B => MOD_LWIN,
        0x5C => MOD_RWIN,
        _ => 0,
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn win32_vk_to_dom_code(
    vk_code: u32,
    scan_code: u32,
    flags: u32,
) -> Option<&'static str> {
    let ext = (flags & LLKHF_EXTENDED) != 0;
    let code = match vk_code {
        0x41 => "KeyA",
        0x42 => "KeyB",
        0x43 => "KeyC",
        0x44 => "KeyD",
        0x45 => "KeyE",
        0x46 => "KeyF",
        0x47 => "KeyG",
        0x48 => "KeyH",
        0x49 => "KeyI",
        0x4A => "KeyJ",
        0x4B => "KeyK",
        0x4C => "KeyL",
        0x4D => "KeyM",
        0x4E => "KeyN",
        0x4F => "KeyO",
        0x50 => "KeyP",
        0x51 => "KeyQ",
        0x52 => "KeyR",
        0x53 => "KeyS",
        0x54 => "KeyT",
        0x55 => "KeyU",
        0x56 => "KeyV",
        0x57 => "KeyW",
        0x58 => "KeyX",
        0x59 => "KeyY",
        0x5A => "KeyZ",
        0x30 => "Digit0",
        0x31 => "Digit1",
        0x32 => "Digit2",
        0x33 => "Digit3",
        0x34 => "Digit4",
        0x35 => "Digit5",
        0x36 => "Digit6",
        0x37 => "Digit7",
        0x38 => "Digit8",
        0x39 => "Digit9",
        0x0D => {
            if ext {
                "NumpadEnter"
            } else {
                "Enter"
            }
        }
        0x1B => "Escape",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x20 => "Space",
        0xBD => "Minus",
        0xBB => "Equal",
        0xDB => "BracketLeft",
        0xDD => "BracketRight",
        0xDC => "Backslash",
        0xBA => "Semicolon",
        0xDE => "Quote",
        0xC0 => "Backquote",
        0xBC => "Comma",
        0xBE => "Period",
        0xBF => "Slash",
        0xE2 => "IntlBackslash",
        0x14 => "CapsLock",
        0x70 => "F1",
        0x71 => "F2",
        0x72 => "F3",
        0x73 => "F4",
        0x74 => "F5",
        0x75 => "F6",
        0x76 => "F7",
        0x77 => "F8",
        0x78 => "F9",
        0x79 => "F10",
        0x7A => "F11",
        0x7B => "F12",
        0x2C => "PrintScreen",
        0x91 => "ScrollLock",
        0x13 => "Pause",
        0x2D => "Insert",
        0x24 => "Home",
        0x21 => "PageUp",
        0x2E => "Delete",
        0x23 => "End",
        0x22 => "PageDown",
        0x27 => "ArrowRight",
        0x25 => "ArrowLeft",
        0x28 => "ArrowDown",
        0x26 => "ArrowUp",
        0x90 => "NumLock",
        0x6F => "NumpadDivide",
        0x6A => "NumpadMultiply",
        0x6D => "NumpadSubtract",
        0x6B => "NumpadAdd",
        0x60 => "Numpad0",
        0x61 => "Numpad1",
        0x62 => "Numpad2",
        0x63 => "Numpad3",
        0x64 => "Numpad4",
        0x65 => "Numpad5",
        0x66 => "Numpad6",
        0x67 => "Numpad7",
        0x68 => "Numpad8",
        0x69 => "Numpad9",
        0x6E => "NumpadDecimal",
        0x5D => "ContextMenu",
        0xA2 => "ControlLeft",
        0xA3 => "ControlRight",
        0x11 => {
            if ext {
                "ControlRight"
            } else {
                "ControlLeft"
            }
        }
        0xA0 => "ShiftLeft",
        0xA1 => "ShiftRight",
        0x10 => {
            if (scan_code & 0xFF) == 0x36 {
                "ShiftRight"
            } else {
                "ShiftLeft"
            }
        }
        0xA4 => "AltLeft",
        0xA5 => "AltRight",
        0x12 => {
            if ext {
                "AltRight"
            } else {
                "AltLeft"
            }
        }
        0x5B => "MetaLeft",
        0x5C => "MetaRight",
        _ => return None,
    };
    Some(code)
}

#[cfg(any(target_os = "windows", test))]
#[derive(Default)]
pub(crate) struct WinSystemKeyFilter {
    pub(crate) phys_mods: u8,
    swallowed_vks: [u64; 4],
    held_vks: [u64; 4],
}

#[cfg(any(target_os = "windows", test))]
impl WinSystemKeyFilter {
    pub(crate) const fn new() -> Self {
        Self {
            phys_mods: 0,
            swallowed_vks: [0; 4],
            held_vks: [0; 4],
        }
    }

    pub(crate) fn reset(&mut self) {
        self.phys_mods = 0;
        self.swallowed_vks = [0; 4];
        self.held_vks = [0; 4];
    }

    pub(crate) fn has_any_swallowed(&self) -> bool {
        (self.swallowed_vks[0]
            | self.swallowed_vks[1]
            | self.swallowed_vks[2]
            | self.swallowed_vks[3])
            != 0
    }

    #[inline]
    fn is_bit_set(words: &[u64; 4], vk: usize) -> bool {
        (words[vk >> 6] & (1u64 << (vk & 63))) != 0
    }

    #[inline]
    fn set_bit(words: &mut [u64; 4], vk: usize) {
        words[vk >> 6] |= 1u64 << (vk & 63);
    }

    #[inline]
    fn clear_bit(words: &mut [u64; 4], vk: usize) -> bool {
        let mask = 1u64 << (vk & 63);
        let word = &mut words[vk >> 6];
        let was = (*word & mask) != 0;
        *word &= !mask;
        was
    }

    /// Evaluates an incoming `WH_KEYBOARD_LL` event and returns:
    /// `(should_swallow, Option<(dom_code, is_repeat, current_phys_mods)>)`.
    pub(crate) fn process_key(
        &mut self,
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        is_down: bool,
        stage_focused: bool,
    ) -> (bool, Option<(&'static str, bool, u8)>) {
        if (flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED)) != 0
            || vk_code == 0
            || vk_code >= 256
        {
            return (false, None);
        }

        let vk = vk_code as usize;
        let mod_bit = modifier_bit_for_vk(vk_code, scan_code, flags);
        let was_held = Self::is_bit_set(&self.held_vks, vk);
        if is_down {
            Self::set_bit(&mut self.held_vks, vk);
        } else {
            Self::clear_bit(&mut self.held_vks, vk);
        }

        let next_mods = if is_down {
            self.phys_mods | mod_bit
        } else {
            self.phys_mods & !mod_bit
        };

        if !is_down {
            self.phys_mods = next_mods;
            if Self::clear_bit(&mut self.swallowed_vks, vk) {
                let emit = win32_vk_to_dom_code(vk_code, scan_code, flags)
                    .map(|code| (code, false, self.phys_mods));
                return (true, emit);
            }
            return (false, None);
        }

        if !stage_focused {
            self.phys_mods = next_mods;
            return (false, None);
        }

        let Some(code) = win32_vk_to_dom_code(vk_code, scan_code, flags) else {
            self.phys_mods = next_mods;
            return (false, None);
        };

        let any_win = (next_mods & (MOD_LWIN | MOD_RWIN)) != 0;
        let any_alt = (next_mods & (MOD_LALT | MOD_RALT)) != 0;
        let any_ctrl = (next_mods & (MOD_LCTRL | MOD_RCTRL)) != 0;

        let should_swallow = Self::is_bit_set(&self.swallowed_vks, vk)
            || matches!(vk_code, 0x5B | 0x5C | 0xA4 | 0xA5 | 0x12 | 0x2C)
            || any_win
            || any_alt
            || (vk_code == 0x1B && any_ctrl);

        self.phys_mods = next_mods;
        if should_swallow {
            Self::set_bit(&mut self.swallowed_vks, vk);
            (true, Some((code, was_held, self.phys_mods)))
        } else {
            (false, None)
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, SyncSender};
    use std::sync::{Condvar, Mutex, OnceLock};

    use tauri::Emitter;

    use super::{
        MOD_LALT, MOD_LCTRL, MOD_LSHIFT, MOD_LWIN, MOD_RALT, MOD_RCTRL, MOD_RSHIFT, MOD_RWIN,
        NativeSystemKeyPayload, WinSystemKeyFilter,
    };
    use crate::desktop_host::platform::WINMSG;

    const WH_KEYBOARD_LL: i32 = 13;
    const HC_ACTION: i32 = 0;
    const GA_ROOT: u32 = 2;
    const GA_ROOTOWNER: u32 = 3;
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
    const WM_KEYDOWN: usize = 0x0100;
    const WM_KEYUP: usize = 0x0101;
    const WM_SYSKEYDOWN: usize = 0x0104;
    const WM_SYSKEYUP: usize = 0x0105;
    const WM_APP_SYNC_HOOK: u32 = 0x804B;
    const PM_NOREMOVE: u32 = 0x0000;
    const MAX_ARMED_WINDOWS: usize = 16;

    type HookProc = unsafe extern "system" fn(n_code: i32, w_param: usize, l_param: isize) -> isize;

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct KBDLLHOOKSTRUCT {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: HookProc,
            hmod: *mut c_void,
            dw_thread_id: u32,
        ) -> *mut c_void;
        fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
        fn CallNextHookEx(
            hhk: *mut c_void,
            n_code: i32,
            w_param: usize,
            l_param: isize,
        ) -> isize;
        fn GetMessageW(
            lp_msg: *mut WINMSG,
            h_wnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn PeekMessageW(
            lp_msg: *mut WINMSG,
            h_wnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const WINMSG) -> i32;
        fn DispatchMessageW(lp_msg: *const WINMSG) -> isize;
        fn PostThreadMessageW(
            id_thread: u32,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetAncestor(hwnd: *mut c_void, ga_flags: u32) -> *mut c_void;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
        fn CloseDesktop(h_desktop: *mut c_void) -> i32;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn GetAsyncKeyState(v_key: i32) -> i16;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    struct HookEmitEvent {
        target_top_hwnd: isize,
        code: &'static str,
        down: bool,
        repeat: bool,
        mods: u8,
        caps_lock: bool,
        num_lock: bool,
    }

    static ARMED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static LAST_ACTIVE_TOP_HWND: AtomicIsize = AtomicIsize::new(0);
    static ARMED_TOP_HWNDS: [AtomicIsize; MAX_ARMED_WINDOWS] = [
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
        AtomicIsize::new(0),
    ];

    static ARMED_WINDOWS: OnceLock<Mutex<HashMap<String, (isize, tauri::WebviewWindow)>>> =
        OnceLock::new();
    static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
    static HOOK_INSTALLED_LOGGED_ONCE: AtomicBool = AtomicBool::new(false);
    static EMIT_TX: OnceLock<SyncSender<HookEmitEvent>> = OnceLock::new();

    // Accessed exclusively on the single `"kuku-win-kbd-hook"` thread (zero cross-thread contention).
    static mut THREAD_LOCAL_FILTER: WinSystemKeyFilter = WinSystemKeyFilter::new();

    fn armed_windows_map() -> &'static Mutex<HashMap<String, (isize, tauri::WebviewWindow)>> {
        ARMED_WINDOWS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn resolve_top_hwnd(window: &tauri::WebviewWindow) -> Option<isize> {
        let raw = window.hwnd().ok()?.0;
        if raw.is_null() {
            return None;
        }
        let root = unsafe { GetAncestor(raw, GA_ROOT) };
        let top = if !root.is_null() {
            root
        } else {
            let owner_root = unsafe { GetAncestor(raw, GA_ROOTOWNER) };
            if !owner_root.is_null() {
                owner_root
            } else {
                raw
            }
        };
        Some(top as isize)
    }

    #[inline]
    fn current_input_desktop_is_default() -> bool {
        unsafe {
            let h_desk = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if h_desk.is_null() {
                return false;
            }
            let _ = CloseDesktop(h_desk);
            true
        }
    }

    #[inline]
    fn find_non_iconic_armed_slot(candidate: *mut c_void) -> Option<isize> {
        if candidate.is_null() {
            return None;
        }
        let val = candidate as isize;
        for slot in &ARMED_TOP_HWNDS {
            let cur = slot.load(Ordering::Acquire);
            if cur != 0 && cur == val {
                if unsafe { IsIconic(cur as *mut c_void) } == 0 {
                    return Some(cur);
                }
                return None;
            }
        }
        None
    }

    #[inline]
    fn match_armed_hwnd_chain(hwnd: *mut c_void) -> Option<isize> {
        if hwnd.is_null() {
            return None;
        }
        if let Some(m) = find_non_iconic_armed_slot(hwnd) {
            return Some(m);
        }
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        if !root.is_null()
            && root != hwnd
            && let Some(m) = find_non_iconic_armed_slot(root)
        {
            return Some(m);
        }
        let root_owner = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
        if !root_owner.is_null()
            && root_owner != hwnd
            && root_owner != root
            && let Some(m) = find_non_iconic_armed_slot(root_owner)
        {
            return Some(m);
        }
        None
    }

    fn active_armed_foreground_hwnd() -> Option<isize> {
        let armed_count = ARMED_COUNT.load(Ordering::Acquire);
        if armed_count == 0 {
            return None;
        }
        unsafe {
            let fg = GetForegroundWindow();
            let mut matched = if !fg.is_null() {
                match_armed_hwnd_chain(fg)
            } else {
                None
            };

            if matched.is_none() {
                let (hwnd_active, hwnd_focus) =
                    crate::desktop_host::platform::query_gui_thread_active_and_focus_hwnds(0);
                if !hwnd_active.is_null() || !hwnd_focus.is_null() {
                    matched = match_armed_hwnd_chain(hwnd_active)
                        .or_else(|| match_armed_hwnd_chain(hwnd_focus));
                }
            }

            if matched.is_none() && armed_count == 1 && !fg.is_null() && IsIconic(fg) == 0 {
                let mut pid: u32 = 0;
                let _ = GetWindowThreadProcessId(fg, &mut pid);
                if pid != 0 && pid == std::process::id() {
                    for slot in &ARMED_TOP_HWNDS {
                        let cur = slot.load(Ordering::Acquire);
                        if cur != 0 {
                            if IsIconic(cur as *mut c_void) == 0 {
                                matched = Some(cur);
                            }
                            break;
                        }
                    }
                }
            }

            let top_val = matched?;
            if !current_input_desktop_is_default() {
                return None;
            }
            LAST_ACTIVE_TOP_HWND.store(top_val, Ordering::Release);
            Some(top_val)
        }
    }

    fn sync_unswallowed_os_modifiers(filter: &mut WinSystemKeyFilter) {
        if filter.has_any_swallowed() {
            return;
        }
        unsafe {
            let mut m = 0u8;
            if (GetAsyncKeyState(0xA2) as u16 & 0x8000) != 0 {
                m |= MOD_LCTRL;
            }
            if (GetAsyncKeyState(0xA3) as u16 & 0x8000) != 0 {
                m |= MOD_RCTRL;
            }
            if (GetAsyncKeyState(0xA0) as u16 & 0x8000) != 0 {
                m |= MOD_LSHIFT;
            }
            if (GetAsyncKeyState(0xA1) as u16 & 0x8000) != 0 {
                m |= MOD_RSHIFT;
            }
            if (GetAsyncKeyState(0xA4) as u16 & 0x8000) != 0 {
                m |= MOD_LALT;
            }
            if (GetAsyncKeyState(0xA5) as u16 & 0x8000) != 0 {
                m |= MOD_RALT;
            }
            if (GetAsyncKeyState(0x5B) as u16 & 0x8000) != 0 {
                m |= MOD_LWIN;
            }
            if (GetAsyncKeyState(0x5C) as u16 & 0x8000) != 0 {
                m |= MOD_RWIN;
            }
            filter.phys_mods = m;
        }
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        n_code: i32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if n_code != HC_ACTION || l_param == 0 {
            return unsafe { CallNextHookEx(ptr::null_mut(), n_code, w_param, l_param) };
        }
        let is_down = match w_param {
            WM_KEYDOWN | WM_SYSKEYDOWN => true,
            WM_KEYUP | WM_SYSKEYUP => false,
            _ => return unsafe { CallNextHookEx(ptr::null_mut(), n_code, w_param, l_param) },
        };

        let kb = unsafe { *(l_param as *const KBDLLHOOKSTRUCT) };
        let fg_hwnd = active_armed_foreground_hwnd();
        let stage_focused = fg_hwnd.is_some();

        let (swallow, emit_opt) = unsafe {
            let filter = &mut *ptr::addr_of_mut!(THREAD_LOCAL_FILTER);
            if stage_focused {
                sync_unswallowed_os_modifiers(filter);
            }
            filter.process_key(kb.vk_code, kb.scan_code, kb.flags, is_down, stage_focused)
        };

        if let Some((code, repeat, mods)) = emit_opt {
            let target_hwnd = fg_hwnd.unwrap_or_else(|| LAST_ACTIVE_TOP_HWND.load(Ordering::Acquire));
            if target_hwnd != 0
                && let Some(tx) = EMIT_TX.get()
            {
                let caps_lock = unsafe { (GetKeyState(0x14) & 1) != 0 };
                let num_lock = unsafe { (GetKeyState(0x90) & 1) != 0 };
                let _ = tx.try_send(HookEmitEvent {
                    target_top_hwnd: target_hwnd,
                    code,
                    down: is_down,
                    repeat,
                    mods,
                    caps_lock,
                    num_lock,
                });
            }
        }

        if swallow {
            1
        } else {
            unsafe { CallNextHookEx(ptr::null_mut(), n_code, w_param, l_param) }
        }
    }

    fn ensure_hook_workers_started() -> u32 {
        let existing_tid = HOOK_THREAD_ID.load(Ordering::Acquire);
        if existing_tid != 0 {
            return existing_tid;
        }

        let _ = EMIT_TX.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<HookEmitEvent>(256);
            let _ = std::thread::Builder::new()
                .name("kuku-win-kbd-emit".into())
                .spawn(move || {
                    while let Ok(ev) = rx.recv() {
                        let win_opt = armed_windows_map().lock().ok().and_then(|map| {
                            map.values()
                                .find(|(hwnd, _)| *hwnd == ev.target_top_hwnd)
                                .map(|(_, w)| w.clone())
                        });
                        if let Some(win) = win_opt {
                            let label = win.label().to_owned();
                            let payload = NativeSystemKeyPayload {
                                window_label: label.clone(),
                                code: ev.code,
                                down: ev.down,
                                repeat: ev.repeat,
                                ctrl: (ev.mods & (MOD_LCTRL | MOD_RCTRL)) != 0,
                                shift: (ev.mods & (MOD_LSHIFT | MOD_RSHIFT)) != 0,
                                alt: (ev.mods & (MOD_LALT | MOD_RALT)) != 0,
                                meta: (ev.mods & (MOD_LWIN | MOD_RWIN)) != 0,
                                caps_lock: ev.caps_lock,
                                num_lock: ev.num_lock,
                            };
                            let _ = win.emit_to(
                                tauri::EventTarget::webview_window(&label),
                                "native-system-key-event",
                                payload,
                            );
                        }
                    }
                });
            tx
        });

        static START_LOCK: OnceLock<(Mutex<u32>, Condvar)> = OnceLock::new();
        let pair = START_LOCK.get_or_init(|| (Mutex::new(0), Condvar::new()));
        let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != 0 {
            return *guard;
        }

        let pair_ref = pair;
        let spawn_res = std::thread::Builder::new()
            .name("kuku-win-kbd-hook".into())
            .spawn(move || unsafe {
                let mut init_msg = WINMSG::default();
                let _ = PeekMessageW(&mut init_msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let tid = GetCurrentThreadId();
                HOOK_THREAD_ID.store(tid, Ordering::Release);
                if let Ok(mut g) = pair_ref.0.lock() {
                    *g = tid;
                    pair_ref.1.notify_all();
                }

                let mut active_hook: *mut c_void = ptr::null_mut();
                if ARMED_COUNT.load(Ordering::Acquire) > 0 {
                    active_hook = try_install_low_level_keyboard_hook();
                }

                let mut msg = WINMSG::default();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_APP_SYNC_HOOK {
                        let want = ARMED_COUNT.load(Ordering::Acquire) > 0;
                        if want && active_hook.is_null() {
                            (*ptr::addr_of_mut!(THREAD_LOCAL_FILTER)).reset();
                            active_hook = try_install_low_level_keyboard_hook();
                        } else if !want && !active_hook.is_null() {
                            let _ = UnhookWindowsHookEx(active_hook);
                            active_hook = ptr::null_mut();
                            (*ptr::addr_of_mut!(THREAD_LOCAL_FILTER)).reset();
                        }
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }

                if !active_hook.is_null() {
                    let _ = UnhookWindowsHookEx(active_hook);
                }
            });
        if let Err(e) = spawn_res {
            kuku_proto::record_diag(
                kuku_proto::DiagLevel::Warn,
                "input.keyhook",
                &format!("WH_KEYBOARD_LL worker thread spawn failed: {e}"),
            );
            return 0;
        }

        while *guard == 0 {
            guard = pair.1.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        *guard
    }

    fn try_install_low_level_keyboard_hook() -> *mut c_void {
        unsafe {
            let hmod = GetModuleHandleW(ptr::null());
            let mut hook = SetWindowsHookExW(WH_KEYBOARD_LL, low_level_keyboard_proc, hmod, 0);
            if hook.is_null() && !hmod.is_null() {
                hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    low_level_keyboard_proc,
                    ptr::null_mut(),
                    0,
                );
            }
            if hook.is_null() {
                let err = GetLastError();
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Warn,
                    "input.keyhook",
                    &format!("WH_KEYBOARD_LL install failed err={err}"),
                );
            } else if !HOOK_INSTALLED_LOGGED_ONCE.swap(true, Ordering::Relaxed) {
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Info,
                    "input.keyhook",
                    &format!(
                        "WH_KEYBOARD_LL active (armed_windows={})",
                        ARMED_COUNT.load(Ordering::Acquire)
                    ),
                );
            }
            hook
        }
    }

    fn refresh_atomic_armed_hwnds_locked(
        map: &HashMap<String, (isize, tauri::WebviewWindow)>,
    ) -> usize {
        let mut idx = 0usize;
        for &(hwnd, _) in map.values() {
            if hwnd != 0 && idx < MAX_ARMED_WINDOWS {
                ARMED_TOP_HWNDS[idx].store(hwnd, Ordering::Release);
                idx += 1;
            }
        }
        for slot in &ARMED_TOP_HWNDS[idx..] {
            slot.store(0, Ordering::Release);
        }
        ARMED_COUNT.store(idx, Ordering::Release);
        idx
    }

    pub fn set_system_key_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        if cfg!(test) {
            return Ok(enabled);
        }
        let label = window.label().to_owned();
        let count = {
            let mut map = armed_windows_map()
                .lock()
                .map_err(|_| "armed_windows_map poisoned".to_owned())?;
            if enabled {
                let Some(top_hwnd) = resolve_top_hwnd(window) else {
                    kuku_proto::record_diag(
                        kuku_proto::DiagLevel::Warn,
                        "input.keyhook",
                        &format!("WH_KEYBOARD_LL resolve_top_hwnd failed for window={label}"),
                    );
                    return Ok(false);
                };
                map.insert(label, (top_hwnd, window.clone()));
            } else {
                map.remove(&label);
            }
            refresh_atomic_armed_hwnds_locked(&map)
        };

        if count > 0 || HOOK_THREAD_ID.load(Ordering::Acquire) != 0 {
            let tid = ensure_hook_workers_started();
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_APP_SYNC_HOOK, usize::from(count > 0), 0);
                }
            }
        }
        Ok(enabled && count > 0)
    }

    pub fn set_trackpad_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        let _ = (window, enabled);
        Ok(false)
    }

    pub fn clear_window_capture(window_label: &str) {
        if cfg!(test) {
            return;
        }
        let trimmed = window_label.trim();
        if trimmed.is_empty() {
            return;
        }
        let (removed, count) = {
            let Ok(mut map) = armed_windows_map().lock() else {
                return;
            };
            let existed = map.remove(trimmed).is_some();
            let c = refresh_atomic_armed_hwnds_locked(&map);
            (existed, c)
        };
        if removed {
            let tid = HOOK_THREAD_ID.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_APP_SYNC_HOOK, usize::from(count > 0), 0);
                }
            }
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn modifier_bit_for_macos_keycode(keycode: u16) -> u8 {
    match keycode {
        0x3B => MOD_LCTRL,
        0x3E => MOD_RCTRL,
        0x38 => MOD_LSHIFT,
        0x3C => MOD_RSHIFT,
        0x3A => MOD_LALT,
        0x3D => MOD_RALT,
        0x37 => MOD_LWIN,
        0x36 => MOD_RWIN,
        _ => 0,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_keycode_to_dom_code(keycode: u16) -> Option<&'static str> {
    let code = match keycode {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0A => "IntlBackslash",
        0x0B => "KeyB",
        0x0C => "KeyQ",
        0x0D => "KeyW",
        0x0E => "KeyE",
        0x0F => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1A => "Digit7",
        0x1B => "Minus",
        0x1C => "Digit8",
        0x1D => "Digit0",
        0x1E => "BracketRight",
        0x1F => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x24 => "Enter",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2A => "Backslash",
        0x2B => "Comma",
        0x2C => "Slash",
        0x2D => "KeyN",
        0x2E => "KeyM",
        0x2F => "Period",
        0x30 => "Tab",
        0x31 => "Space",
        0x32 => "Backquote",
        0x33 => "Backspace",
        0x35 => "Escape",
        0x36 => "MetaRight",
        0x37 => "MetaLeft",
        0x38 => "ShiftLeft",
        0x39 => "CapsLock",
        0x3A => "AltLeft",
        0x3B => "ControlLeft",
        0x3C => "ShiftRight",
        0x3D => "AltRight",
        0x3E => "ControlRight",
        0x3F => "Fn",
        0x40 => "F17",
        0x41 => "NumpadDecimal",
        0x43 => "NumpadMultiply",
        0x45 => "NumpadAdd",
        0x47 => "NumLock",
        0x48 => "AudioVolumeUp",
        0x49 => "AudioVolumeDown",
        0x4A => "AudioVolumeMute",
        0x4B => "NumpadDivide",
        0x4C => "NumpadEnter",
        0x4E => "NumpadSubtract",
        0x4F => "F18",
        0x50 => "F19",
        0x51 => "NumpadEqual",
        0x52 => "Numpad0",
        0x53 => "Numpad1",
        0x54 => "Numpad2",
        0x55 => "Numpad3",
        0x56 => "Numpad4",
        0x57 => "Numpad5",
        0x58 => "Numpad6",
        0x59 => "Numpad7",
        0x5A => "F20",
        0x5B => "Numpad8",
        0x5C => "Numpad9",
        0x5F => "Comma",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x63 => "F3",
        0x64 => "F8",
        0x65 => "F9",
        0x67 => "F11",
        0x69 => "F13",
        0x6A => "F16",
        0x6B => "F14",
        0x6D => "F10",
        0x6E => "ContextMenu",
        0x6F => "F12",
        0x71 => "F15",
        0x72 => "Insert",
        0x73 => "Home",
        0x74 => "PageUp",
        0x75 => "Delete",
        0x76 => "F4",
        0x77 => "End",
        0x78 => "F2",
        0x79 => "PageDown",
        0x7A => "F1",
        0x7B => "ArrowLeft",
        0x7C => "ArrowRight",
        0x7D => "ArrowDown",
        0x7E => "ArrowUp",
        _ => return None,
    };
    Some(code)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_nx_media_key_to_dom_code(nx_key_type: i32) -> Option<&'static str> {
    match nx_key_type {
        0 => Some("AudioVolumeUp"),
        1 => Some("AudioVolumeDown"),
        2 => Some("BrightnessUp"),
        3 => Some("BrightnessDown"),
        7 => Some("AudioVolumeMute"),
        14 => Some("Eject"),
        16 => Some("MediaPlayPause"),
        17 | 19 => Some("MediaTrackNext"),
        18 | 20 => Some("MediaTrackPrevious"),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub(crate) struct MacSystemKeyFilter {
    pub(crate) phys_mods: u8,
    swallowed_kcs: [u64; 4],
    held_kcs: [u64; 4],
}

#[cfg(any(target_os = "macos", test))]
impl MacSystemKeyFilter {
    pub(crate) const fn new() -> Self {
        Self {
            phys_mods: 0,
            swallowed_kcs: [0; 4],
            held_kcs: [0; 4],
        }
    }

    #[cfg(test)]
    pub(crate) fn reset(&mut self) {
        self.phys_mods = 0;
        self.swallowed_kcs = [0; 4];
        self.held_kcs = [0; 4];
    }

    #[cfg(test)]
    pub(crate) fn has_any_swallowed(&self) -> bool {
        (self.swallowed_kcs[0]
            | self.swallowed_kcs[1]
            | self.swallowed_kcs[2]
            | self.swallowed_kcs[3])
            != 0
    }

    #[inline]
    fn is_bit_set(words: &[u64; 4], kc: usize) -> bool {
        (words[kc >> 6] & (1u64 << (kc & 63))) != 0
    }

    #[inline]
    fn set_bit(words: &mut [u64; 4], kc: usize) {
        words[kc >> 6] |= 1u64 << (kc & 63);
    }

    #[inline]
    fn clear_bit(words: &mut [u64; 4], kc: usize) -> bool {
        let mask = 1u64 << (kc & 63);
        let word = &mut words[kc >> 6];
        let was = (*word & mask) != 0;
        *word &= !mask;
        was
    }

    /// Reconciles `phys_mods` against live `CGEventFlags` so modifiers pressed before our window
    /// gained focus are reflected accurately when evaluating `Cmd+Tab` / `Ctrl+Arrow` chords.
    fn sync_mods_from_cg_flags(base: u8, cg_flags: u64) -> u8 {
        let mut m = base;
        if (cg_flags & 0x0004_0000) == 0 {
            m &= !(MOD_LCTRL | MOD_RCTRL);
        } else if (m & (MOD_LCTRL | MOD_RCTRL)) == 0 {
            m |= MOD_LCTRL;
        }
        if (cg_flags & 0x0002_0000) == 0 {
            m &= !(MOD_LSHIFT | MOD_RSHIFT);
        } else if (m & (MOD_LSHIFT | MOD_RSHIFT)) == 0 {
            m |= MOD_LSHIFT;
        }
        if (cg_flags & 0x0008_0000) == 0 {
            m &= !(MOD_LALT | MOD_RALT);
        } else if (m & (MOD_LALT | MOD_RALT)) == 0 {
            m |= MOD_LALT;
        }
        if (cg_flags & 0x0010_0000) == 0 {
            m &= !(MOD_LMETA_ALIAS | MOD_RMETA_ALIAS);
        } else if (m & (MOD_LMETA_ALIAS | MOD_RMETA_ALIAS)) == 0 {
            m |= MOD_LMETA_ALIAS;
        }
        m
    }

    pub(crate) fn process_key(
        &mut self,
        keycode: u16,
        cg_flags: u64,
        is_down: bool,
        is_autorepeat: bool,
        stage_focused: bool,
    ) -> (bool, Option<(&'static str, bool, u8)>) {
        if keycode >= 256 {
            return (false, None);
        }
        let kc = keycode as usize;
        let mod_bit = modifier_bit_for_macos_keycode(keycode);
        let was_held = Self::is_bit_set(&self.held_kcs, kc);
        if is_down {
            Self::set_bit(&mut self.held_kcs, kc);
        } else {
            Self::clear_bit(&mut self.held_kcs, kc);
        }

        let raw_next_mods = if is_down {
            self.phys_mods | mod_bit
        } else {
            self.phys_mods & !mod_bit
        };
        let next_mods = if cg_flags != 0 || mod_bit == 0 {
            Self::sync_mods_from_cg_flags(raw_next_mods, cg_flags)
        } else {
            raw_next_mods
        };

        if !is_down {
            self.phys_mods = next_mods;
            if Self::clear_bit(&mut self.swallowed_kcs, kc) {
                let emit =
                    macos_keycode_to_dom_code(keycode).map(|code| (code, false, self.phys_mods));
                return (true, emit);
            }
            return (false, None);
        }

        if !stage_focused {
            self.phys_mods = next_mods;
            return (false, None);
        }

        let Some(code) = macos_keycode_to_dom_code(keycode) else {
            self.phys_mods = next_mods;
            return (false, None);
        };

        let any_cmd = (next_mods & (MOD_LMETA_ALIAS | MOD_RMETA_ALIAS)) != 0;
        let any_ctrl = (next_mods & (MOD_LCTRL | MOD_RCTRL)) != 0;
        let any_alt = (next_mods & (MOD_LALT | MOD_RALT)) != 0;

        let should_swallow = Self::is_bit_set(&self.swallowed_kcs, kc)
            || matches!(
                keycode,
                0x3F
                    | 0x40
                    | 0x48..=0x4A
                    | 0x4F..=0x51
                    | 0x5A
                    | 0x60
                    | 0x61
                    | 0x63
                    | 0x67
                    | 0x69..=0x6B
                    | 0x6F
                    | 0x71
                    | 0x76
            )
            || (any_cmd
                && matches!(
                    keycode,
                    0x30 | 0x31 | 0x0C | 0x0D | 0x04 | 0x2E | 0x2B | 0x32
                ))
            || (any_cmd && any_alt && keycode == 0x35)
            || (any_cmd && any_ctrl && matches!(keycode, 0x03 | 0x0C | 0x31))
            || (any_ctrl && !any_cmd && (keycode == 0x31 || matches!(keycode, 0x7B..=0x7E)))
            || (any_ctrl && !any_alt && !any_cmd && keycode == 0x30);

        self.phys_mods = next_mods;
        if should_swallow {
            Self::set_bit(&mut self.swallowed_kcs, kc);
            let repeat = is_autorepeat || was_held;
            (true, Some((code, repeat, self.phys_mods)))
        } else {
            (false, None)
        }
    }
}

#[cfg(any(target_os = "macos", test))]
const MOD_LMETA_ALIAS: u8 = MOD_LWIN;
#[cfg(any(target_os = "macos", test))]
const MOD_RMETA_ALIAS: u8 = MOD_RWIN;

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, SyncSender};
    use std::sync::{Mutex, OnceLock};

    use tauri::Emitter;

    use super::{
        MOD_LALT, MOD_LCTRL, MOD_LSHIFT, MOD_LWIN, MOD_RALT, MOD_RCTRL, MOD_RSHIFT, MOD_RWIN,
        MacSystemKeyFilter, NativeSystemKeyPayload, NativeTrackpadGesturePayload,
        macos_nx_media_key_to_dom_code,
    };

    type KukuMacKeyHookCb = extern "C" fn(usize, u16, i32, i32, u64, i32) -> i32;
    type KukuMacMediaKeyHookCb = extern "C" fn(usize, i32, i32);
    type KukuMacTrackpadHookCb = extern "C" fn(usize, u8, u8, f32, f32, i32, f64, f64);

    unsafe extern "C" {
        fn kuku_macos_register_controller_input_callbacks(
            key_cb: KukuMacKeyHookCb,
            media_cb: KukuMacMediaKeyHookCb,
            trackpad_cb: KukuMacTrackpadHookCb,
        );
        fn kuku_macos_set_window_input_capture(
            ns_window_ptr: usize,
            system_keys_enabled: i32,
            trackpad_enabled: i32,
        );
        fn kuku_macos_clear_window_input_capture(ns_window_ptr: usize);
    }

    struct MacWindowCaptureEntry {
        ns_win: usize,
        window: tauri::WebviewWindow,
        sys_keys: bool,
        trackpad: bool,
    }

    enum MacEmitEvent {
        Key {
            ns_win: usize,
            code: &'static str,
            down: bool,
            repeat: bool,
            mods: u8,
            caps_lock: bool,
        },
        Trackpad {
            ns_win: usize,
            kind: u8,
            phase: u8,
            value: f32,
            aux_value: f32,
            alt_key: bool,
            client_x: f64,
            client_y: f64,
        },
    }

    static MAC_WINDOWS: OnceLock<Mutex<HashMap<String, MacWindowCaptureEntry>>> = OnceLock::new();
    static MAC_KEY_FILTER: OnceLock<Mutex<MacSystemKeyFilter>> = OnceLock::new();
    static MAC_EMIT_TX: OnceLock<SyncSender<MacEmitEvent>> = OnceLock::new();

    fn mac_windows_map() -> &'static Mutex<HashMap<String, MacWindowCaptureEntry>> {
        MAC_WINDOWS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn mac_key_filter() -> &'static Mutex<MacSystemKeyFilter> {
        MAC_KEY_FILTER.get_or_init(|| Mutex::new(MacSystemKeyFilter::new()))
    }

    extern "C" fn on_mac_key_hook(
        ns_window_ptr: usize,
        mac_keycode: u16,
        is_down: i32,
        is_repeat: i32,
        cg_modifier_flags: u64,
        _from_cgevent_tap: i32,
    ) -> i32 {
        let Ok(mut filter) = mac_key_filter().lock() else {
            return 0;
        };
        let stage_focused = ns_window_ptr != 0;
        let (swallow, emit_opt) = filter.process_key(
            mac_keycode,
            cg_modifier_flags,
            is_down != 0,
            is_repeat != 0,
            stage_focused,
        );
        drop(filter);

        if let Some((code, repeat, mods)) = emit_opt
            && ns_window_ptr != 0
            && let Some(tx) = MAC_EMIT_TX.get()
        {
            let caps_lock = (cg_modifier_flags & 0x0001_0000) != 0;
            let _ = tx.try_send(MacEmitEvent::Key {
                ns_win: ns_window_ptr,
                code,
                down: is_down != 0,
                repeat,
                mods,
                caps_lock,
            });
        }
        i32::from(swallow)
    }

    extern "C" fn on_mac_media_key_hook(ns_window_ptr: usize, nx_key_type: i32, is_down: i32) {
        if ns_window_ptr == 0 {
            return;
        }
        let Some(code) = macos_nx_media_key_to_dom_code(nx_key_type) else {
            return;
        };
        let mods = mac_key_filter().lock().map(|f| f.phys_mods).unwrap_or(0);
        if let Some(tx) = MAC_EMIT_TX.get() {
            let _ = tx.try_send(MacEmitEvent::Key {
                ns_win: ns_window_ptr,
                code,
                down: is_down != 0,
                repeat: false,
                mods,
                caps_lock: false,
            });
        }
    }

    extern "C" fn on_mac_trackpad_hook(
        ns_window_ptr: usize,
        kind: u8,
        phase_or_flags: u8,
        value: f32,
        aux_value: f32,
        alt_held: i32,
        client_x: f64,
        client_y: f64,
    ) {
        if ns_window_ptr == 0 {
            return;
        }
        if let Some(tx) = MAC_EMIT_TX.get() {
            let _ = tx.try_send(MacEmitEvent::Trackpad {
                ns_win: ns_window_ptr,
                kind,
                phase: phase_or_flags,
                value,
                aux_value,
                alt_key: alt_held != 0,
                client_x,
                client_y,
            });
        }
    }

    fn ensure_mac_input_bridge_started() {
        static INIT: OnceLock<()> = OnceLock::new();
        INIT.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<MacEmitEvent>(512);
            let _ = MAC_EMIT_TX.set(tx);
            let _ = std::thread::Builder::new()
                .name("kuku-mac-input-emit".into())
                .spawn(move || {
                    while let Ok(ev) = rx.recv() {
                        match ev {
                            MacEmitEvent::Key {
                                ns_win,
                                code,
                                down,
                                repeat,
                                mods,
                                caps_lock,
                            } => {
                                let target = mac_windows_map().lock().ok().and_then(|map| {
                                    map.iter().find_map(|(lbl, entry)| {
                                        (entry.ns_win == ns_win)
                                            .then(|| (lbl.clone(), entry.window.clone()))
                                    })
                                });
                                if let Some((label, win)) = target {
                                    let payload = NativeSystemKeyPayload {
                                        window_label: label,
                                        code,
                                        down,
                                        repeat,
                                        ctrl: (mods & (MOD_LCTRL | MOD_RCTRL)) != 0,
                                        shift: (mods & (MOD_LSHIFT | MOD_RSHIFT)) != 0,
                                        alt: (mods & (MOD_LALT | MOD_RALT)) != 0,
                                        meta: (mods & (MOD_LWIN | MOD_RWIN)) != 0,
                                        caps_lock,
                                        num_lock: true,
                                    };
                                    let _ = win.emit("native-system-key-event", payload);
                                }
                            }
                            MacEmitEvent::Trackpad {
                                ns_win,
                                kind,
                                phase,
                                value,
                                aux_value,
                                alt_key,
                                client_x,
                                client_y,
                            } => {
                                let target = mac_windows_map().lock().ok().and_then(|map| {
                                    map.iter().find_map(|(lbl, entry)| {
                                        (entry.ns_win == ns_win)
                                            .then(|| (lbl.clone(), entry.window.clone()))
                                    })
                                });
                                if let Some((label, win)) = target {
                                    let payload = NativeTrackpadGesturePayload {
                                        window_label: label,
                                        kind,
                                        phase,
                                        value,
                                        aux_value,
                                        alt_key,
                                        client_x,
                                        client_y,
                                    };
                                    let _ = win.emit("native-trackpad-gesture-event", payload);
                                }
                            }
                        }
                    }
                });

            unsafe {
                kuku_macos_register_controller_input_callbacks(
                    on_mac_key_hook,
                    on_mac_media_key_hook,
                    on_mac_trackpad_hook,
                );
            }
        });
    }

    fn update_window_flags(
        window: &tauri::WebviewWindow,
        sys_keys_patch: Option<bool>,
        trackpad_patch: Option<bool>,
    ) -> Result<bool, String> {
        if cfg!(test) {
            return Ok(sys_keys_patch.or(trackpad_patch).unwrap_or(false));
        }
        let ns_win = window.ns_window().map_err(|e| e.to_string())? as usize;
        if ns_win == 0 {
            return Ok(false);
        }
        ensure_mac_input_bridge_started();

        let label = window.label().to_owned();
        let (sys_keys, trackpad) = {
            let mut map = mac_windows_map()
                .lock()
                .map_err(|_| "mac_windows_map poisoned".to_owned())?;
            let cur_sys = map.get(&label).is_some_and(|e| e.sys_keys);
            let cur_tp = map.get(&label).is_some_and(|e| e.trackpad);
            let next_sys = sys_keys_patch.unwrap_or(cur_sys);
            let next_tp = trackpad_patch.unwrap_or(cur_tp);
            if !next_sys && !next_tp {
                map.remove(&label);
            } else {
                map.insert(
                    label,
                    MacWindowCaptureEntry {
                        ns_win,
                        window: window.clone(),
                        sys_keys: next_sys,
                        trackpad: next_tp,
                    },
                );
            }
            (next_sys, next_tp)
        };

        unsafe {
            kuku_macos_set_window_input_capture(ns_win, i32::from(sys_keys), i32::from(trackpad));
        }
        Ok(sys_keys_patch
            .map(|_| sys_keys)
            .or(trackpad_patch.map(|_| trackpad))
            .unwrap_or(false))
    }

    pub fn set_system_key_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        update_window_flags(window, Some(enabled), None)
    }

    pub fn set_trackpad_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        update_window_flags(window, None, Some(enabled))
    }

    pub fn clear_window_capture(window_label: &str) {
        if cfg!(test) {
            return;
        }
        let trimmed = window_label.trim();
        if trimmed.is_empty() {
            return;
        }
        let removed_ptr = mac_windows_map()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(trimmed).map(|e| e.ns_win));
        if let Some(ns_win) = removed_ptr
            && ns_win != 0
        {
            unsafe {
                kuku_macos_clear_window_input_capture(ns_win);
            }
        }
    }
}

#[cfg(target_os = "ios")]
mod imp {
    unsafe extern "C" {
        fn kuku_ios_set_hardware_key_capture(enabled: bool);
        fn kuku_ios_set_trackpad_gesture_capture(enabled: bool);
    }

    pub fn set_system_key_capture(
        _window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        if !cfg!(test) {
            unsafe {
                kuku_ios_set_hardware_key_capture(enabled);
            }
        }
        Ok(enabled)
    }

    pub fn set_trackpad_capture(
        _window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        if !cfg!(test) {
            unsafe {
                kuku_ios_set_trackpad_gesture_capture(enabled);
            }
        }
        Ok(enabled)
    }

    pub fn clear_window_capture(_window_label: &str) {
        if !cfg!(test) {
            unsafe {
                kuku_ios_set_hardware_key_capture(false);
                kuku_ios_set_trackpad_gesture_capture(false);
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "ios")))]
mod imp {
    pub fn set_system_key_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        let _ = (window, enabled);
        Ok(false)
    }

    pub fn set_trackpad_capture(
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<bool, String> {
        let _ = (window, enabled);
        Ok(false)
    }

    pub fn clear_window_capture(window_label: &str) {
        let _ = window_label;
    }
}

/// Arms (`enabled == true`) or disarms (`enabled == false`) OS-level system shortcut capture
/// (`WH_KEYBOARD_LL` on Windows, `CGEventTap` + AppKit `NSEvent` monitor on macOS, `UIPress`
/// Magic Keyboard responder bridge on iPadOS) for `window` while it is the active foreground window.
pub fn set_system_key_capture(
    window: &tauri::WebviewWindow,
    enabled: bool,
) -> Result<bool, String> {
    imp::set_system_key_capture(window, enabled)
}

/// Arms (`enabled == true`) or disarms (`enabled == false`) native trackpad multi-touch gesture &
/// continuous scroll-phase capture (`NSEvent` + indirect `NSTouch` on macOS, indirect trackpad
/// gesture recognizers on iPadOS) for `window`.
pub fn set_trackpad_capture(window: &tauri::WebviewWindow, enabled: bool) -> Result<bool, String> {
    imp::set_trackpad_capture(window, enabled)
}

/// Removes `window_label` from the armed system-shortcut capture set on window close/destroy.
pub fn clear_window_capture(window_label: &str) {
    imp::clear_window_capture(window_label);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_tap_swallowed_both_down_and_up_preventing_local_start_menu() {
        let mut f = WinSystemKeyFilter::new();
        let (sw_down, ev_down) = f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, true, true);
        assert!(sw_down);
        assert_eq!(ev_down, Some(("MetaLeft", false, MOD_LWIN)));

        let (sw_up, ev_up) = f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, false, true);
        assert!(sw_up);
        assert_eq!(ev_up, Some(("MetaLeft", false, 0)));
        assert!(!f.has_any_swallowed());
    }

    #[test]
    fn win_plus_d_and_win_released_before_d_never_leaks_keyup() {
        let mut f = WinSystemKeyFilter::new();
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, true, true),
            (true, Some(("MetaLeft", false, MOD_LWIN)))
        );
        assert_eq!(
            f.process_key(0x44, 0x20, 0, true, true),
            (true, Some(("KeyD", false, MOD_LWIN)))
        );
        // User releases Left Win BEFORE releasing D:
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, false, true),
            (true, Some(("MetaLeft", false, 0)))
        );
        // D keyup MUST still be swallowed and emitted via the same channel!
        assert_eq!(
            f.process_key(0x44, 0x20, 0, false, true),
            (true, Some(("KeyD", false, 0)))
        );
        assert!(!f.has_any_swallowed());
    }

    #[test]
    fn alt_plus_tab_multi_cycle_and_shift_before_alt_stay_paired() {
        let mut f = WinSystemKeyFilter::new();
        // Shift pressed first -> goes to WebView2 (not swallowed), tracked passively
        assert_eq!(f.process_key(0xA0, 0x2A, 0, true, true), (false, None));
        // Alt pressed -> swallowed
        assert_eq!(
            f.process_key(0xA4, 0x38, 0, true, true),
            (true, Some(("AltLeft", false, MOD_LSHIFT | MOD_LALT)))
        );
        // First Tab press + auto-repeat + release -> swallowed
        assert_eq!(
            f.process_key(0x09, 0x0F, 0, true, true),
            (true, Some(("Tab", false, MOD_LSHIFT | MOD_LALT)))
        );
        assert_eq!(
            f.process_key(0x09, 0x0F, 0, true, true),
            (true, Some(("Tab", true, MOD_LSHIFT | MOD_LALT)))
        );
        assert_eq!(
            f.process_key(0x09, 0x0F, 0, false, true),
            (true, Some(("Tab", false, MOD_LSHIFT | MOD_LALT)))
        );
        // Alt released -> swallowed
        assert_eq!(
            f.process_key(0xA4, 0x38, 0, false, true),
            (true, Some(("AltLeft", false, MOD_LSHIFT)))
        );
        // Shift released -> goes to WebView2 (not swallowed) so WebView2 keydown/keyup stay paired!
        assert_eq!(f.process_key(0xA0, 0x2A, 0, false, true), (false, None));
        assert_eq!(f.phys_mods, 0);
    }

    #[test]
    fn ctrl_esc_and_ctrl_shift_esc_swallowed_while_plain_esc_and_ctrl_v_pass_through() {
        let mut f = WinSystemKeyFilter::new();
        // Plain Esc passes through so Double-Tap Esc works natively
        assert_eq!(f.process_key(0x1B, 0x01, 0, true, true), (false, None));
        assert_eq!(f.process_key(0x1B, 0x01, 0, false, true), (false, None));

        // Ctrl+V passes through so clipboard pre-sync works natively
        assert_eq!(f.process_key(0xA2, 0x1D, 0, true, true), (false, None));
        assert_eq!(f.process_key(0x56, 0x2F, 0, true, true), (false, None));
        assert_eq!(f.process_key(0x56, 0x2F, 0, false, true), (false, None));

        // Adding Shift + Esc while Ctrl is held -> swallowed for remote Task Manager!
        assert_eq!(f.process_key(0xA0, 0x2A, 0, true, true), (false, None));
        assert_eq!(
            f.process_key(0x1B, 0x01, 0, true, true),
            (true, Some(("Escape", false, MOD_LCTRL | MOD_LSHIFT)))
        );
        assert_eq!(
            f.process_key(0x1B, 0x01, 0, false, true),
            (true, Some(("Escape", false, MOD_LCTRL | MOD_LSHIFT)))
        );
        assert_eq!(f.process_key(0xA0, 0x2A, 0, false, true), (false, None));
        assert_eq!(f.process_key(0xA2, 0x1D, 0, false, true), (false, None));
    }

    #[test]
    fn injected_sendinput_events_and_orphan_keyup_after_focus_loss_behave_safely() {
        let mut f = WinSystemKeyFilter::new();
        // Self-injected SendInput Win key must NEVER be re-captured
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED | LLKHF_INJECTED, true, true),
            (false, None)
        );
        // Physical Win down while focused -> swallowed
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, true, true),
            (true, Some(("MetaLeft", false, MOD_LWIN)))
        );
        // Focus moves away (`stage_focused == false`) before user lifts finger off Win ->
        // orphan keyup is STILL swallowed so local Explorer does not pop Start Menu!
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, false, false),
            (true, Some(("MetaLeft", false, 0)))
        );
        // Subsequent Win tap while unfocused passes straight to local Windows OS
        assert_eq!(
            f.process_key(0x5B, 0x5B, LLKHF_EXTENDED, true, false),
            (false, None)
        );
        f.reset();
        assert_eq!(f.phys_mods, 0);
        assert!(!f.has_any_swallowed());
    }

    #[test]
    fn mac_magic_keyboard_cmd_tab_cmd_q_ctrl_arrows_and_globe_swallowed_cleanly() {
        let mut f = MacSystemKeyFilter::new();
        // 1. Left Command (`0x37`) passes through to WebKit, tracked passively in `phys_mods`
        assert_eq!(
            f.process_key(0x37, 0x0010_0008, true, false, true),
            (false, None)
        );
        assert_eq!(f.phys_mods, MOD_LWIN);

        // 2. `Cmd + Tab` (`0x30`) is swallowed for remote Mac App Switcher!
        assert_eq!(
            f.process_key(0x30, 0x0010_0008, true, false, true),
            (true, Some(("Tab", false, MOD_LWIN)))
        );
        assert_eq!(
            f.process_key(0x30, 0x0010_0008, false, false, true),
            (true, Some(("Tab", false, MOD_LWIN)))
        );

        // 3. `Cmd + Q` (`0x0C`) is swallowed so local `KuKu Remote.app` never quits accidentally!
        assert_eq!(
            f.process_key(0x0C, 0x0010_0008, true, false, true),
            (true, Some(("KeyQ", false, MOD_LWIN)))
        );
        // Even if Command is released before `Q`, `Q` keyUp is still swallowed 1-to-1:
        assert_eq!(f.process_key(0x37, 0, false, false, true), (false, None));
        assert_eq!(
            f.process_key(0x0C, 0, false, false, true),
            (true, Some(("KeyQ", false, 0)))
        );
        assert!(!f.has_any_swallowed());

        // 4. `Cmd + V` (`0x09`) passes through to WebKit `onKeyDown` so clipboard pre-sync runs!
        assert_eq!(
            f.process_key(0x37, 0x0010_0008, true, false, true),
            (false, None)
        );
        assert_eq!(
            f.process_key(0x09, 0x0010_0008, true, false, true),
            (false, None)
        );
        assert_eq!(
            f.process_key(0x09, 0x0010_0008, false, false, true),
            (false, None)
        );
        assert_eq!(f.process_key(0x37, 0, false, false, true), (false, None));

        // 5. `Ctrl + Right` (`0x7C`) and Magic Keyboard `Fn/Globe` (`0x3F`) + `NumpadEqual` (`0x51`)
        assert_eq!(
            f.process_key(0x3B, 0x0004_0001, true, false, true),
            (false, None)
        );
        assert_eq!(
            f.process_key(0x7C, 0x0084_0001, true, false, true),
            (true, Some(("ArrowRight", false, MOD_LCTRL)))
        );
        assert_eq!(
            f.process_key(0x7C, 0x0084_0001, false, false, true),
            (true, Some(("ArrowRight", false, MOD_LCTRL)))
        );
        assert_eq!(f.process_key(0x3B, 0, false, false, true), (false, None));

        assert_eq!(
            f.process_key(0x3F, 0x0080_0000, true, false, true),
            (true, Some(("Fn", false, 0)))
        );
        assert_eq!(
            f.process_key(0x3F, 0, false, false, true),
            (true, Some(("Fn", false, 0)))
        );
        assert_eq!(
            f.process_key(0x51, 0x0020_0000, true, false, true),
            (true, Some(("NumpadEqual", false, 0)))
        );
        assert_eq!(
            f.process_key(0x51, 0x0020_0000, false, false, true),
            (true, Some(("NumpadEqual", false, 0)))
        );

        assert_eq!(macos_nx_media_key_to_dom_code(16), Some("MediaPlayPause"));
        assert_eq!(macos_nx_media_key_to_dom_code(2), Some("BrightnessUp"));
        f.reset();
        assert!(!f.has_any_swallowed());
    }
}
