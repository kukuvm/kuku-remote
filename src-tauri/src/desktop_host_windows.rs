// Windows Desktop Host Implementation (`DXGI` + `WGC` + `GDI` + `SendInput`)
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
const KEYEVENTF_SCANCODE: u32 = 0x0008;
const DI_NORMAL: u32 = 0x0003;

#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(clippy::upper_case_acronyms)]
pub(crate) struct POINT {
    pub(crate) x: i32,
    pub(crate) y: i32,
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

#[repr(C)]
#[allow(clippy::upper_case_acronyms)]
struct BITMAP {
    bm_type: i32,
    bm_width: i32,
    bm_height: i32,
    bm_width_bytes: i32,
    bm_planes: u16,
    bm_bits_pixel: u16,
    bm_bits: *mut c_void,
}

#[repr(C)]
#[allow(clippy::upper_case_acronyms)]
struct GUITHREADINFO {
    cb_size: u32,
    flags: u32,
    hwnd_active: *mut c_void,
    hwnd_focus: *mut c_void,
    hwnd_capture: *mut c_void,
    hwnd_menu_owner: *mut c_void,
    hwnd_move_size: *mut c_void,
    hwnd_caret: *mut c_void,
    rc_caret: RECT,
}

pub(crate) fn query_gui_thread_active_and_focus_hwnds(tid: u32) -> (*mut c_void, *mut c_void) {
    unsafe {
        let mut gti: GUITHREADINFO = zeroed();
        gti.cb_size = size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gti) != 0 {
            (gti.hwnd_active, gti.hwnd_focus)
        } else {
            (ptr::null_mut(), ptr::null_mut())
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinLuid {
    low_part: u32,
    high_part: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinTokenPrivileges {
    privilege_count: u32,
    luid: WinLuid,
    attributes: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SystemPowerCapabilitiesRaw {
    power_button_present: u8,
    sleep_button_present: u8,
    lid_present: u8,
    system_s1: u8,
    system_s2: u8,
    system_s3: u8,
    system_s4: u8,
    system_s5: u8,
    hiber_file_present: u8,
    full_wake: u8,
    video_dim_present: u8,
    apm_present: u8,
    ups_present: u8,
    thermal_control: u8,
    processor_throttle: u8,
    processor_min_throttle: u8,
    processor_max_throttle: u8,
    fast_system_s4: u8,
    hiberboot: u8,
    wake_alarm_present: u8,
    ao_ac: u8,
    disk_spin_down: u8,
    hiber_file_type: u8,
    ao_ac_connectivity_supported: u8,
    _reserved_tail: [u8; 128],
}

const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;
const SRCCOPY: u32 = 0x00CC_0020;
const CAPTUREBLT: u32 = 0x4000_0000;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const GMEM_MOVEABLE: u32 = 0x0002;
const GMEM_ZEROINIT: u32 = 0x0040;
const IMAGE_CURSOR: u32 = 2;
const SPI_SETCURSORS: u32 = 0x0057;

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
    fn GetClipboardSequenceNumber() -> u32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetGUIThreadInfo(id_thread: u32, pgui: *mut GUITHREADINFO) -> i32;
    fn SendMessageTimeoutW(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
        fu_flags: u32,
        u_timeout: u32,
        lpdw_result: *mut usize,
    ) -> isize;
    fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
    fn CloseDesktop(h_desktop: *mut c_void) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn GetCursorInfo(pci: *mut CURSORINFO) -> i32;
    fn LoadCursorW(h_instance: *mut c_void, lp_cursor_name: usize) -> *mut c_void;
    fn CreateCursor(
        h_inst: *mut c_void,
        x_hot_spot: i32,
        y_hot_spot: i32,
        n_width: i32,
        n_height: i32,
        pv_and_plane: *const c_void,
        pv_xor_plane: *const c_void,
    ) -> *mut c_void;
    fn CopyImage(
        h: *mut c_void,
        typ: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> *mut c_void;
    fn SetSystemCursor(hcur: *mut c_void, id: u32) -> i32;
    fn DestroyCursor(h_cursor: *mut c_void) -> i32;
    fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
    fn GetIconInfo(h_icon: *mut c_void, p_icon_info: *mut ICONINFO) -> i32;
    fn SystemParametersInfoW(
        ui_action: u32,
        ui_param: u32,
        pv_param: *mut c_void,
        f_win_ini: u32,
    ) -> i32;
    fn DrawIconEx(
        hdc: *mut c_void,
        x_left: i32,
        y_top: i32,
        h_icon: *mut c_void,
        cx_width: i32,
        cy_width: i32,
        istep_if_ani_cur: u32,
        hbr_flicker_free_draw: *mut c_void,
        di_flags: u32,
    ) -> i32;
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
    fn SetDisplayConfig(
        num_path_array_elements: u32,
        path_array: *const c_void,
        num_mode_info_array_elements: u32,
        mode_info_array: *const c_void,
        flags: u32,
    ) -> i32;
    fn GetDisplayConfigBufferSizes(
        flags: u32,
        num_path_array_elements: *mut u32,
        num_mode_info_array_elements: *mut u32,
    ) -> i32;
    fn QueryDisplayConfig(
        flags: u32,
        num_path_array_elements: *mut u32,
        path_array: *mut c_void,
        num_mode_info_array_elements: *mut u32,
        mode_info_array: *mut c_void,
        current_topology_id: *mut c_void,
    ) -> i32;
    fn DisplayConfigGetDeviceInfo(request_packet: *mut c_void) -> i32;
    fn DisplayConfigSetDeviceInfo(set_packet: *const c_void) -> i32;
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
    fn GetWindowDisplayAffinity(hwnd: *mut c_void, pdw_affinity: *mut u32) -> i32;
    fn InvalidateRect(hwnd: *mut c_void, lp_rect: *const RECT, b_erase: i32) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        hwnd_insert_after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        u_flags: u32,
    ) -> i32;
    fn GetMessageW(
        lp_msg: *mut WINMSG,
        hwnd: *mut c_void,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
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
    fn GetKeyState(n_virt_key: i32) -> i16;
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
    fn SetWinEventHook(
        event_min: u32,
        event_max: u32,
        hmod_win_event_proc: *mut c_void,
        pfn_win_event_proc: WinEventProc,
        id_process: u32,
        id_thread: u32,
        dw_flags: u32,
    ) -> *mut c_void;
    fn UnhookWinEvent(h_win_event_hook: *mut c_void) -> i32;
    fn SendNotifyMessageW(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> i32;
    fn RegisterPowerSettingNotification(
        h_recipient: *mut c_void,
        power_setting_guid: *const windows::core::GUID,
        flags: u32,
    ) -> *mut c_void;
    fn UnregisterPowerSettingNotification(handle: *mut c_void) -> i32;
    fn WindowFromPoint(point: POINT) -> *mut c_void;
    fn GetAncestor(hwnd: *mut c_void, ga_flags: u32) -> *mut c_void;
    fn GetCursorPos(lp_point: *mut POINT) -> i32;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
    fn IsWindow(hwnd: *mut c_void) -> i32;
    fn ChangeWindowMessageFilterEx(
        hwnd: *mut c_void,
        message: u32,
        action: u32,
        p_change_filter_struct: *mut c_void,
    ) -> i32;
    #[cfg(target_pointer_width = "64")]
    fn SetWindowLongPtrW(hwnd: *mut c_void, n_index: i32, dw_new_long: isize) -> isize;
    #[cfg(target_pointer_width = "32")]
    fn SetWindowLongW(hwnd: *mut c_void, n_index: i32, dw_new_long: i32) -> i32;
    fn CallWindowProcW(
        lp_prev_wnd_func: isize,
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
}

type WinEventProc = unsafe extern "system" fn(
    h_win_event_hook: *mut c_void,
    event: u32,
    hwnd: *mut c_void,
    id_object: i32,
    id_child: i32,
    id_event_thread: u32,
    dwms_event_time: u32,
);

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(u_period: u32) -> u32;
    fn timeEndPeriod(u_period: u32) -> u32;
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
    fn GetObjectW(h: *mut c_void, c: i32, pv: *mut c_void) -> i32;
    fn GetDIBits(
        hdc: *mut c_void,
        hbm: *mut c_void,
        start: u32,
        c_lines: u32,
        lpv_bits: *mut c_void,
        lpbmi: *mut BITMAPINFO,
        usage: u32,
    ) -> i32;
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
    fn GlobalSize(h_mem: *mut c_void) -> usize;
    fn GlobalUnlock(h_mem: *mut c_void) -> i32;
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const std::ffi::c_char) -> *const c_void;
    fn GetCurrentProcess() -> *mut c_void;
    fn OpenProcess(
        dw_desired_access: u32,
        b_inherit_handle: i32,
        dw_process_id: u32,
    ) -> *mut c_void;
    fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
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
    fn SetConsoleCtrlHandler(
        handler_routine: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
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
    fn RegQueryValueExW(
        hkey: *mut c_void,
        lp_value_name: *const u16,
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
    fn DragQueryFileW(
        h_drop: *mut c_void,
        i_file: u32,
        lpsz_file: *mut u16,
        cch: u32,
    ) -> u32;
    fn DragAcceptFiles(hwnd: *mut c_void, f_accept: i32);
    fn DragQueryPoint(h_drop: *mut c_void, ppt: *mut POINT) -> i32;
    fn DragFinish(h_drop: *mut c_void);
    fn SHGetKnownFolderPath(
        rfid: *const windows::core::GUID,
        dw_flags: u32,
        h_token: *mut c_void,
        ppsz_path: *mut *mut u16,
    ) -> i32;
    fn SHGetPathFromIDListW(pidl: *const c_void, psz_path: *mut u16) -> i32;
    fn SHParseDisplayName(
        psz_name: *const u16,
        pbc: *mut c_void,
        ppidl: *mut *mut c_void,
        sfgao_in: u32,
        psfgao_out: *mut u32,
    ) -> i32;
    fn SHCreateDataObject(
        pidl_folder: *const c_void,
        cidl: u32,
        apidl: *const *const c_void,
        pdt_inner: *mut c_void,
        riid: *const windows::core::GUID,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn SHDoDragDrop(
        hwnd: *mut c_void,
        pdata: *mut c_void,
        pdsrc: *mut c_void,
        dw_effect: u32,
        pdw_effect: *mut u32,
    ) -> i32;
    fn ILFree(pidl: *mut c_void);
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        rclsid: *const windows::core::GUID,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const windows::core::GUID,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn CoUninitialize();
    fn ReleaseStgMedium(pmedium: *mut WinStgMedium);
}

static WIN_DRAG_LEFT_HELD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_DRAG_DOWN_X: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static WIN_DRAG_DOWN_Y: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

static WIN_CAPTURE_SEQ: AtomicU32 = AtomicU32::new(0);
static WIN_LAST_INPUT_AT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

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

static WIN_CURSOR_PATCH_CACHE: std::sync::OnceLock<std::sync::Mutex<WinGdiCaptureCache>> =
    std::sync::OnceLock::new();
static LAST_CAPTURE_EMBEDDED_CURSOR: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

static WIN_TARGET_MAX_HEIGHT: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
static WIN_TARGET_CAPTURE_FPS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(60);
static WIN_CURSOR_CONFIG_EPOCH: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(1);
static WIN_FORCE_KEYFRAME_EPOCH: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(1);
static WIN_CAPTURE_RESET_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
static WIN_TOPOLOGY_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
static WIN_RGBA_POOL: std::sync::OnceLock<std::sync::Mutex<Vec<Vec<u8>>>> =
    std::sync::OnceLock::new();
static WIN_FRAME_NOTIFY: std::sync::OnceLock<
    std::sync::RwLock<Option<std::sync::Weak<tokio::sync::Notify>>>,
> = std::sync::OnceLock::new();
static WIN_CAPTURE_TIER_LOGGED: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0); // 1=DXGI, 2=WGC, 3=GDI

const WIN_RGBA_POOL_CAP: usize = 8;

#[inline]
fn compute_win_capture_max_h(w: u32, h: u32, raw_max_h: u32) -> u32 {
    if raw_max_h == 0 {
        return 0;
    }
    let max_w = (raw_max_h.saturating_mul(16) / 9).max(1920);
    if h > raw_max_h || w > max_w {
        raw_max_h
    } else {
        0
    }
}

pub fn register_frame_notify(notify: &std::sync::Arc<tokio::sync::Notify>) {
    let cell = WIN_FRAME_NOTIFY.get_or_init(|| std::sync::RwLock::new(None));
    if let Ok(guard) = cell.read()
        && guard
            .as_ref()
            .is_some_and(|w| w.ptr_eq(&std::sync::Arc::downgrade(notify)))
    {
        return;
    }
    if let Ok(mut guard) = cell.write() {
        *guard = Some(std::sync::Arc::downgrade(notify));
    }
}

fn notify_win_frame_waiters() {
    if let Some(cell) = WIN_FRAME_NOTIFY.get()
        && let Ok(guard) = cell.read()
        && let Some(ref weak) = *guard
        && let Some(notify) = weak.upgrade()
    {
        notify.notify_waiters();
    }
}

pub(super) fn on_cursor_capture_changed(enabled: bool) {
    if enabled {
        LAST_CAPTURE_EMBEDDED_CURSOR.store(false, Ordering::Release);
    }
    WIN_CURSOR_CONFIG_EPOCH.fetch_add(1, Ordering::AcqRel);
    wake_all_win_vblank_workers(true);
}

fn log_win_capture_tier_once(tier: u8, detail: &str) {
    if WIN_CAPTURE_TIER_LOGGED.swap(tier, Ordering::Relaxed) != tier {
        kuku_proto::record_diag(kuku_proto::DiagLevel::Info, "video.capture", detail);
    }
}

fn take_pooled_rgba_vec(len: usize) -> Vec<u8> {
    let pool =
        WIN_RGBA_POOL.get_or_init(|| std::sync::Mutex::new(Vec::with_capacity(WIN_RGBA_POOL_CAP)));
    if let Ok(mut guard) = pool.lock() {
        if let Some(pos) = guard.iter().position(|v| v.capacity() >= len) {
            let mut buf = guard.swap_remove(pos);
            if buf.len() >= len {
                // O(1) length trim with zero `memset`: every caller overwrites `0..len` before returning.
                buf.truncate(len);
            } else {
                buf.resize(len, 255);
            }
            return buf;
        }
        if let Some(mut buf) = guard.pop() {
            if buf.len() >= len {
                buf.truncate(len);
            } else {
                buf.resize(len, 255);
            }
            return buf;
        }
    }
    vec![255u8; len]
}

fn return_pooled_rgba_vec(buf: Vec<u8>) {
    if buf.capacity() >= 640 * 360 * 4 && buf.capacity() <= 7680 * 4320 * 4 {
        let pool = WIN_RGBA_POOL
            .get_or_init(|| std::sync::Mutex::new(Vec::with_capacity(WIN_RGBA_POOL_CAP)));
        if let Ok(mut guard) = pool.lock()
            && guard.len() < WIN_RGBA_POOL_CAP
        {
            guard.push(buf);
        }
    }
}

pub fn recycle_rgba_arc(arc: std::sync::Arc<Vec<u8>>) {
    if let Ok(buf) = std::sync::Arc::try_unwrap(arc)
        && buf.capacity() >= 640 * 360 * 4
        && buf.capacity() <= 7680 * 4320 * 4
    {
        let pool = WIN_RGBA_POOL
            .get_or_init(|| std::sync::Mutex::new(Vec::with_capacity(WIN_RGBA_POOL_CAP)));
        if let Ok(mut guard) = pool.lock()
            && guard.len() < WIN_RGBA_POOL_CAP
        {
            guard.push(buf);
        }
    }
}

fn trim_rgba_pool_to(keep: usize) {
    if let Some(pool) = WIN_RGBA_POOL.get()
        && let Ok(mut guard) = pool.lock()
    {
        guard.truncate(keep);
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

    let is_bgra8 = format == DXGI_FORMAT_B8G8R8A8_UNORM || format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
    let is_rgba8 = format == DXGI_FORMAT_R8G8B8A8_UNORM || format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
    let is_rgb10 = format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let is_fp16 = format == DXGI_FORMAT_R16G16B16A16_FLOAT;
    if !is_bgra8 && !is_rgba8 && !is_rgb10 && !is_fp16 {
        return None;
    }
    let mut rgba = take_pooled_rgba_vec(total_bytes);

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

    // Stream each distinct needed source scanline out of mapped GPU USWC memory AT MOST ONCE into
    // an L1-cached 2-row RGBA8 center-aligned bilinear / 2x2 area-box filter (`RgbaBilinearRowScaler`),
    // preserving 1px ClearType & CJK font strokes with zero per-frame heap allocations!
    struct ReadbackScratch {
        row_copy_buf: Vec<u8>,
        scaler: kuku_remote::h264_vt::RgbaBilinearRowScaler,
    }
    thread_local! {
        static TLS_READBACK_SCRATCH: std::cell::RefCell<ReadbackScratch> = const {
            std::cell::RefCell::new(ReadbackScratch {
                row_copy_buf: Vec::new(),
                scaler: kuku_remote::h264_vt::RgbaBilinearRowScaler::new(),
            })
        };
    }
    let lut = if is_fp16 {
        Some(scrgb_f16_to_srgb_lut())
    } else {
        None
    };

    TLS_READBACK_SCRATCH.with(|cell| {
        let mut sc = cell.borrow_mut();
        if sc.row_copy_buf.len() < src_row_bytes {
            sc.row_copy_buf.resize(src_row_bytes, 0);
        }
        let ReadbackScratch {
            ref mut row_copy_buf,
            ref mut scaler,
        } = *sc;
        let raw_buf = &mut row_copy_buf[..src_row_bytes];

        scaler.scale_rows_into(
            (src_w, src_h),
            (dst_w, dst_h),
            &mut rgba[..total_bytes],
            |sy, out_rgba_row| {
                let row_ptr = unsafe { base.add(sy * pitch) };
                if is_bgra8 {
                    #[cfg(target_arch = "x86_64")]
                    if has_sse41 {
                        unsafe { stream_bgra_to_rgba_row_sse41(row_ptr, out_rgba_row) };
                        return;
                    }
                    let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                    raw_buf.copy_from_slice(src_row);
                    super::bgra_to_rgba_u32(raw_buf, out_rgba_row);
                    return;
                }
                if is_rgba8 {
                    #[cfg(target_arch = "x86_64")]
                    if has_sse41 {
                        unsafe { stream_copy_uswc_row_sse41(row_ptr, out_rgba_row) };
                        return;
                    }
                    let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                    out_rgba_row.copy_from_slice(src_row);
                    return;
                }

                #[cfg(target_arch = "x86_64")]
                if has_sse41 {
                    unsafe { stream_copy_uswc_row_sse41(row_ptr, raw_buf) };
                } else {
                    let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                    raw_buf.copy_from_slice(src_row);
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    let src_row = unsafe { std::slice::from_raw_parts(row_ptr, src_row_bytes) };
                    raw_buf.copy_from_slice(src_row);
                }

                if is_rgb10 {
                    for (src_px, dst_px) in raw_buf
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(out_rgba_row.as_chunks_mut::<4>().0.iter_mut())
                    {
                        let px = u32::from_le_bytes(*src_px);
                        dst_px[0] = ((px & 0x3ff) >> 2) as u8;
                        dst_px[1] = (((px >> 10) & 0x3ff) >> 2) as u8;
                        dst_px[2] = (((px >> 20) & 0x3ff) >> 2) as u8;
                        dst_px[3] = 255;
                    }
                } else if let Some(table) = lut {
                    for (src_px, dst_px) in raw_buf
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .zip(out_rgba_row.as_chunks_mut::<4>().0.iter_mut())
                    {
                        let r16 = u16::from_le_bytes([src_px[0], src_px[1]]) as usize;
                        let g16 = u16::from_le_bytes([src_px[2], src_px[3]]) as usize;
                        let b16 = u16::from_le_bytes([src_px[4], src_px[5]]) as usize;
                        dst_px[0] = table[r16];
                        dst_px[1] = table[g16];
                        dst_px[2] = table[b16];
                        dst_px[3] = 255;
                    }
                }
            },
        );
    });
    Some((dst_w, dst_h, rgba))
}

fn is_indirect_or_virtual_adapter_name(ad_name: &str) -> bool {
    const SUBSTRINGS: &[&str] = &[
        "virtual",
        "indirect",
        "usb mobile",
        "usb display",
        "iddcx",
        "idd",
        "mttvdd",
        "parsec",
        "sudovda",
        "kuku",
        "headless",
        "dummy",
        "mirror",
        "hyper-v",
        "remote display",
        "basic display",
    ];
    SUBSTRINGS.iter().any(|pat| ad_name.contains(pat))
}

fn is_indirect_or_virtual_adapter_desc(
    ad_desc: &windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1,
) -> bool {
    // `DXGI_ADAPTER_FLAG_SOFTWARE (2)` or Microsoft Basic Render Driver (`0x1414:0x008c`)
    if (ad_desc.Flags & 2) != 0 || (ad_desc.VendorId == 0x1414 && ad_desc.DeviceId == 0x008c) {
        return true;
    }
    // Root-enumerated UMDF `IddCx` virtual display adapters carry `VendorId == 0` or non-PCI
    // synthetic vendor IDs with 0 bytes of dedicated video memory.
    let known_hw_gpu_vendor = matches!(
        ad_desc.VendorId,
        0x10DE | 0x1002 | 0x8086 | 0x5143 | 0x4D4F_4351
    );
    if ad_desc.VendorId == 0 || (ad_desc.DedicatedVideoMemory == 0 && !known_hw_gpu_vendor) {
        return true;
    }
    let desc_end = ad_desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(ad_desc.Description.len());
    let ad_name =
        String::from_utf16_lossy(&ad_desc.Description[..desc_end]).to_ascii_lowercase();
    is_indirect_or_virtual_adapter_name(&ad_name)
}

fn query_win32_cursor_on_monitor(monitor: &DesktopMonitorInfo) -> (bool, i32, i32) {
    unsafe {
        let mut ci = CURSORINFO {
            cb_size: size_of::<CURSORINFO>() as u32,
            flags: 0,
            h_cursor: ptr::null_mut(),
            pt_screen_pos: POINT { x: 0, y: 0 },
        };
        if GetCursorInfo(&mut ci) == 0
            || (ci.flags & 0x0000_0001) == 0
            || ci.h_cursor.is_null()
        {
            return (false, 0, 0);
        }
        let rx = i64::from(ci.pt_screen_pos.x) - i64::from(monitor.origin_x);
        let ry = i64::from(ci.pt_screen_pos.y) - i64::from(monitor.origin_y);
        let on_mon = rx >= -128
            && ry >= -128
            && rx <= i64::from(monitor.width) + 128
            && ry <= i64::from(monitor.height) + 128;
        (on_mon, ci.pt_screen_pos.x, ci.pt_screen_pos.y)
    }
}

fn is_windows_software_cursor_likely() -> bool {
    static CACHE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static CACHE_VAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    let now = win_monotonic_ms();
    let prev = CACHE_MS.load(Ordering::Relaxed);
    if prev > 0 && now.saturating_sub(prev) < 3_000 {
        return CACHE_VAL.load(Ordering::Relaxed);
    }

    const SPI_GETMOUSETRAILS: u32 = 0x005E;
    const SPI_GETMOUSSHADOW: u32 = 0x101A;
    const HKEY_CURRENT_USER: *mut c_void = 0x8000_0001usize as *mut c_void;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const REG_DWORD: u32 = 4;

    let mut sw = false;
    unsafe {
        let mut shadow: i32 = 0;
        if SystemParametersInfoW(
            SPI_GETMOUSSHADOW,
            0,
            (&mut shadow as *mut i32).cast(),
            0,
        ) != 0
            && shadow != 0
        {
            sw = true;
        }
        let mut trails: i32 = 0;
        if !sw
            && SystemParametersInfoW(
                SPI_GETMOUSETRAILS,
                0,
                (&mut trails as *mut i32).cast(),
                0,
            ) != 0
            && trails > 1
        {
            sw = true;
        }
        if !sw {
            let subkey = wide_z(r"Software\Microsoft\Accessibility");
            let mut hkey: *mut c_void = ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            ) == 0
                && !hkey.is_null()
            {
                let read_dword = |val_name: &str| -> Option<u32> {
                    let wname = wide_z(val_name);
                    let mut rtype: u32 = 0;
                    let mut val: u32 = 0;
                    let mut cb: u32 = size_of::<u32>() as u32;
                    if RegQueryValueExW(
                        hkey,
                        wname.as_ptr(),
                        ptr::null_mut(),
                        &mut rtype,
                        (&mut val as *mut u32).cast(),
                        &mut cb,
                    ) == 0
                        && rtype == REG_DWORD
                    {
                        Some(val)
                    } else {
                        None
                    }
                };
                if read_dword("CursorType").is_some_and(|v| v > 0)
                    || read_dword("CursorSize").is_some_and(|v| v > 1)
                    || read_dword("CursorIndicator").is_some_and(|v| v > 0)
                {
                    sw = true;
                }
                let _ = RegCloseKey(hkey);
            }
        }
    }
    CACHE_VAL.store(sw, Ordering::Relaxed);
    CACHE_MS.store(now.max(1), Ordering::Relaxed);
    sw
}

unsafe fn draw_cursor_on_hdc(
    hdc: *mut c_void,
    mon_origin_x: i32,
    mon_origin_y: i32,
    mon_w: i32,
    mon_h: i32,
) {
    if hdc.is_null() {
        return;
    }
    unsafe {
        let mut ci = CURSORINFO {
            cb_size: size_of::<CURSORINFO>() as u32,
            flags: 0,
            h_cursor: ptr::null_mut(),
            pt_screen_pos: POINT { x: 0, y: 0 },
        };
        if GetCursorInfo(&mut ci) == 0
            || (ci.flags & 0x0000_0001) == 0
            || ci.h_cursor.is_null()
        {
            return;
        }
        let (hx, hy) = cursor_hotspot_win32(ci.h_cursor);
        let draw_x64 =
            i64::from(ci.pt_screen_pos.x) - i64::from(mon_origin_x) - i64::from(hx);
        let draw_y64 =
            i64::from(ci.pt_screen_pos.y) - i64::from(mon_origin_y) - i64::from(hy);
        if draw_x64 >= i64::from(mon_w)
            || draw_y64 >= i64::from(mon_h)
            || draw_x64 <= -256
            || draw_y64 <= -256
        {
            return;
        }
        let _ = DrawIconEx(
            hdc,
            draw_x64 as i32,
            draw_y64 as i32,
            ci.h_cursor,
            0,
            0,
            0,
            ptr::null_mut(),
            DI_NORMAL,
        );
    }
}

/// Computes `(draw_x, draw_y, draw_w, draw_h)` in output-frame pixels (`out_w x out_h`) for a
/// Win32 cursor at virtual-desktop `pt_screen` over `monitor` (including negative `origin_x` /
/// `origin_y` monitors and proportionally downscaled 4K / ultrawide capture frames).
fn compute_scaled_cursor_draw_params(
    pt_screen_x: i32,
    pt_screen_y: i32,
    monitor: &DesktopMonitorInfo,
    out_w: u32,
    out_h: u32,
    hot_and_dims: (i32, i32, i32, i32),
    patch_dim: i32,
) -> Option<(i32, i32, i32, i32)> {
    let (hx, hy, cur_w, cur_h) = hot_and_dims;
    let tip_mon_x = i64::from(pt_screen_x) - i64::from(monitor.origin_x);
    let tip_mon_y = i64::from(pt_screen_y) - i64::from(monitor.origin_y);
    let mon_w = i64::from(monitor.width.max(1));
    let mon_h = i64::from(monitor.height.max(1));
    if tip_mon_x < -256 || tip_mon_y < -256 || tip_mon_x > mon_w + 256 || tip_mon_y > mon_h + 256
    {
        return None;
    }

    let unscaled = out_w == monitor.width && out_h == monitor.height;
    let tip_out_x = if unscaled {
        tip_mon_x
    } else {
        (tip_mon_x * i64::from(out_w) + mon_w / 2).div_euclid(mon_w)
    };
    let tip_out_y = if unscaled {
        tip_mon_y
    } else {
        (tip_mon_y * i64::from(out_h) + mon_h / 2).div_euclid(mon_h)
    };

    let (draw_w, draw_h, eff_hx, eff_hy) = if !unscaled && cur_w > 0 && cur_h > 0 {
        let dw = (((i64::from(cur_w) * i64::from(out_w) + mon_w / 2) / mon_w) as i32)
            .clamp(12, patch_dim);
        let dh = (((i64::from(cur_h) * i64::from(out_h) + mon_h / 2) / mon_h) as i32)
            .clamp(12, patch_dim);
        let shx = ((i64::from(hx.max(0)) * i64::from(dw) + i64::from(cur_w) / 2)
            / i64::from(cur_w)) as i32;
        let shy = ((i64::from(hy.max(0)) * i64::from(dh) + i64::from(cur_h) / 2)
            / i64::from(cur_h)) as i32;
        (dw, dh, shx, shy)
    } else {
        (0, 0, hx.max(0), hy.max(0))
    };

    let draw_x64 = tip_out_x - i64::from(eff_hx);
    let draw_y64 = tip_out_y - i64::from(eff_hy);
    if draw_x64 >= i64::from(out_w)
        || draw_y64 >= i64::from(out_h)
        || draw_x64 <= -i64::from(patch_dim)
        || draw_y64 <= -i64::from(patch_dim)
    {
        return None;
    }
    Some((draw_x64 as i32, draw_y64 as i32, draw_w, draw_h))
}

fn draw_cursor_onto_rgba(
    monitor: &DesktopMonitorInfo,
    out_w: u32,
    out_h: u32,
    rgba: &mut [u8],
) {
    const PATCH_DIM: i32 = 128;
    if out_w < 16 || out_h < 16 {
        return;
    }
    let Some(expected) = (out_w as usize)
        .checked_mul(out_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return;
    };
    if rgba.len() < expected {
        return;
    }
    unsafe {
        let mut ci = CURSORINFO {
            cb_size: size_of::<CURSORINFO>() as u32,
            flags: 0,
            h_cursor: ptr::null_mut(),
            pt_screen_pos: POINT { x: 0, y: 0 },
        };
        if GetCursorInfo(&mut ci) == 0
            || (ci.flags & 0x0000_0001) == 0
            || ci.h_cursor.is_null()
        {
            return;
        }
        // Reject cursors on distant monitors in 64-bit space BEFORE querying ICONINFO or locking GDI!
        let tip_dx = i64::from(ci.pt_screen_pos.x) - i64::from(monitor.origin_x);
        let tip_dy = i64::from(ci.pt_screen_pos.y) - i64::from(monitor.origin_y);
        if tip_dx < -256
            || tip_dy < -256
            || tip_dx > i64::from(monitor.width) + 256
            || tip_dy > i64::from(monitor.height) + 256
        {
            return;
        }
        thread_local! {
            static TLS_CURSOR_HOT_DIMS: std::cell::Cell<(usize, (i32, i32, i32, i32))> =
                const { std::cell::Cell::new((0, (0, 0, 32, 32))) };
        }
        let hcur_key = ci.h_cursor as usize;
        let hot_and_dims = TLS_CURSOR_HOT_DIMS.with(|c| {
            let (cached_h, cached_v) = c.get();
            if cached_h == hcur_key && cached_h != 0 {
                cached_v
            } else {
                let fresh = cursor_hotspot_and_dims_win32(ci.h_cursor);
                c.set((hcur_key, fresh));
                fresh
            }
        });
        let Some((draw_x, draw_y, draw_w, draw_h)) = compute_scaled_cursor_draw_params(
            ci.pt_screen_pos.x,
            ci.pt_screen_pos.y,
            monitor,
            out_w,
            out_h,
            hot_and_dims,
            PATCH_DIM,
        ) else {
            return;
        };

        let px0 = draw_x.max(0);
        let py0 = draw_y.max(0);
        let px1 = draw_x.saturating_add(PATCH_DIM).min(out_w as i32);
        let py1 = draw_y.saturating_add(PATCH_DIM).min(out_h as i32);
        if px1 <= px0 || py1 <= py0 {
            return;
        }
        let copy_w = (px1 - px0).min(PATCH_DIM) as usize;
        let copy_h = (py1 - py0).min(PATCH_DIM) as usize;

        let patch_lock = WIN_CURSOR_PATCH_CACHE
            .get_or_init(|| std::sync::Mutex::new(WinGdiCaptureCache::empty()));
        let Ok(mut patch) = patch_lock.lock() else {
            return;
        };
        let screen_dc = GetDC(ptr::null_mut());
        if screen_dc.is_null() {
            return;
        }
        let surf_ok = patch.ensure_surface(screen_dc, PATCH_DIM, PATCH_DIM);
        let _ = ReleaseDC(ptr::null_mut(), screen_dc);
        if !surf_ok || patch.bits.is_null() {
            return;
        }

        let patch_bytes = std::slice::from_raw_parts_mut(
            patch.bits as *mut u8,
            (PATCH_DIM as usize) * (PATCH_DIM as usize) * 4,
        );
        let out_stride = (out_w as usize) * 4;
        let patch_stride = (PATCH_DIM as usize) * 4;
        for row in 0..copy_h {
            let src_off = ((py0 as usize) + row) * out_stride + (px0 as usize) * 4;
            let dst_off = row * patch_stride;
            super::bgra_to_rgba_u32(
                &rgba[src_off..src_off + copy_w * 4],
                &mut patch_bytes[dst_off..dst_off + copy_w * 4],
            );
        }
        let _ = DrawIconEx(
            patch.mem_dc,
            draw_x - px0,
            draw_y - py0,
            ci.h_cursor,
            draw_w,
            draw_h,
            0,
            ptr::null_mut(),
            DI_NORMAL,
        );
        for row in 0..copy_h {
            let src_off = row * patch_stride;
            let dst_off = ((py0 as usize) + row) * out_stride + (px0 as usize) * 4;
            super::bgra_to_rgba_u32(
                &patch_bytes[src_off..src_off + copy_w * 4],
                &mut rgba[dst_off..dst_off + copy_w * 4],
            );
        }
    }
}

// ========================================================================
// Tier-1 Windows DXGI Desktop Duplication (<0.5ms GPU flip-queue capture
// up to 144Hz+, zero CPU on static desktop, with hardware-cursor vs DWM
// software-cursor auto-detection so controllers NEVER show two cursors!)
// ========================================================================
enum DxgiCaptureOutcome {
    Frame(u32, u32, Vec<u8>),
    Unchanged,
    FallbackGdi,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DxgiLossReason {
    None,
    ModeOrTopologyChanged,
    DesktopSwitched,
    TransientError,
}

struct DxgiFrameReleaseGuard<'a>(&'a windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication);
impl Drop for DxgiFrameReleaseGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct D3d11StagingMapGuard<'a> {
    context: &'a windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    texture: &'a windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    subresource: u32,
}
impl Drop for D3d11StagingMapGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.context.Unmap(self.texture, self.subresource);
        }
    }
}

struct WinDxgiDuplicator {
    monitor_id: String,
    native_id: u64,
    origin_x: i32,
    origin_y: i32,
    width: u32,
    height: u32,
    factory: windows::Win32::Graphics::Dxgi::IDXGIFactory1,
    output: windows::Win32::Graphics::Dxgi::IDXGIOutput,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    duplication: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    staging_w: u32,
    staging_h: u32,
    cross_adapter_used: bool,
    hw_pointer_visible: bool,
    saw_hw_pointer: bool,
    last_cursor_pt: (i32, i32),
    sw_cursor_motion_streak: u8,
    last_want_cursor: bool,
    emitted_initial: bool,
}

// SAFETY: Exclusively owned by a single VBlank worker thread or UAC helper thread.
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

        let target_dev_name = resolve_win_monitor_device(monitor)
            .map(|(_, k)| k)
            .filter(|s| !s.is_empty());
        let allow_fallback_output0 = target_dev_name.is_none()
            && monitor.native_id == 0
            && monitor.is_primary
            && monitor.origin_x == 0
            && monitor.origin_y == 0;

        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut matched_pair: Option<(
                windows::Win32::Graphics::Dxgi::IDXGIAdapter1,
                windows::Win32::Graphics::Dxgi::IDXGIOutput,
            )> = None;
            let mut fallback_match: Option<(
                windows::Win32::Graphics::Dxgi::IDXGIAdapter1,
                windows::Win32::Graphics::Dxgi::IDXGIOutput,
            )> = None;
            let mut adapter_idx = 0u32;
            'adapter_loop: while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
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
                    let dev_end = desc
                        .DeviceName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.DeviceName.len());
                    let out_dev_name = String::from_utf16_lossy(&desc.DeviceName[..dev_end]);
                    let mon_handle = desc.Monitor.0 as usize as u64;
                    let exact_match = (monitor.native_id != 0 && mon_handle == monitor.native_id)
                        || target_dev_name
                            .as_deref()
                            .is_some_and(|td| out_dev_name.eq_ignore_ascii_case(td))
                        || (target_dev_name.is_none()
                            && desc.DesktopCoordinates.left == monitor.origin_x
                            && desc.DesktopCoordinates.top == monitor.origin_y);
                    if exact_match {
                        matched_pair = Some((adapter.clone(), output));
                        break 'adapter_loop;
                    }
                    if allow_fallback_output0 && fallback_match.is_none() {
                        fallback_match = Some((adapter.clone(), output));
                    }
                }
            }
            let (adapter, output) = matched_pair.or(fallback_match)?;
            if !allow_cross_adapter_idd
                && let Ok(ad_desc) = adapter.GetDesc1()
                && is_indirect_or_virtual_adapter_desc(&ad_desc)
            {
                return None;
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

            let mut cross_adapter_used = false;
            let mut dup_triple = try_dup_with(Some(&adapter_base), D3D_DRIVER_TYPE_UNKNOWN);
            if dup_triple.is_none() && allow_cross_adapter_idd {
                cross_adapter_used = true;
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
            let init_hw_pointer = !cross_adapter_used && !is_windows_software_cursor_likely();
            let init_want_cursor = super::is_cursor_capture_enabled();
            Some(Self {
                monitor_id: monitor.id.clone(),
                native_id: monitor.native_id,
                origin_x: monitor.origin_x,
                origin_y: monitor.origin_y,
                width: monitor.width,
                height: monitor.height,
                factory,
                output,
                device,
                context,
                duplication,
                staging: None,
                staging_w: 0,
                staging_h: 0,
                cross_adapter_used,
                hw_pointer_visible: init_hw_pointer,
                saw_hw_pointer: false,
                last_cursor_pt: (i32::MIN, i32::MIN),
                sw_cursor_motion_streak: 0,
                last_want_cursor: init_want_cursor,
                emitted_initial: false,
            })
        }
    }

    fn matches_monitor(&self, monitor: &DesktopMonitorInfo) -> bool {
        self.monitor_id == monitor.id
            && self.native_id == monitor.native_id
            && self.origin_x == monitor.origin_x
            && self.origin_y == monitor.origin_y
            && self.width == monitor.width
            && self.height == monitor.height
    }

    fn has_topology_or_bounds_changed(&self) -> bool {
        unsafe {
            if !self.factory.IsCurrent().as_bool() {
                return true;
            }
            let Ok(desc) = self.output.GetDesc() else {
                return true;
            };
            if !desc.AttachedToDesktop.as_bool() {
                return true;
            }
            let w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(0) as u32;
            let h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(0) as u32;
            desc.DesktopCoordinates.left != self.origin_x
                || desc.DesktopCoordinates.top != self.origin_y
                || w != self.width
                || h != self.height
        }
    }

    fn capture_rgba(
        &mut self,
        monitor: &DesktopMonitorInfo,
        want_cursor: bool,
        wait_ms: u32,
        force_seed: bool,
    ) -> (DxgiCaptureOutcome, DxgiLossReason, u16) {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::Graphics::Dxgi::{
            DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_MODE_CHANGE_IN_PROGRESS,
            DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIResource,
        };

        let eff_wait_ms = if force_seed {
            0
        } else if !self.emitted_initial {
            wait_ms.min(8)
        } else {
            wait_ms
        };

        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res_opt: Option<IDXGIResource> = None;
            match self
                .duplication
                .AcquireNextFrame(eff_wait_ms, &mut frame_info, &mut res_opt)
            {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if self.has_topology_or_bounds_changed() {
                        return (
                            DxgiCaptureOutcome::Unchanged,
                            DxgiLossReason::ModeOrTopologyChanged,
                            0,
                        );
                    }
                    if force_seed || !self.emitted_initial {
                        self.emitted_initial = true;
                        return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0);
                    }
                    return (DxgiCaptureOutcome::Unchanged, DxgiLossReason::None, 0);
                }
                Err(e)
                    if e.code() == DXGI_ERROR_ACCESS_LOST
                        || e.code() == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS =>
                {
                    let loss = if e.code() == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS
                        || self.has_topology_or_bounds_changed()
                    {
                        DxgiLossReason::ModeOrTopologyChanged
                    } else if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
                        && is_secure_desktop_active()
                    {
                        DxgiLossReason::DesktopSwitched
                    } else {
                        DxgiLossReason::TransientError
                    };
                    return (DxgiCaptureOutcome::FallbackGdi, loss, 0);
                }
                Err(_) => {
                    return (
                        DxgiCaptureOutcome::FallbackGdi,
                        DxgiLossReason::TransientError,
                        0,
                    );
                }
            }

            // Measure true GPU staging + SIMD swizzle duration AFTER VBlank kernel wait returns.
            let t_readback = std::time::Instant::now();
            let release_frame_guard = DxgiFrameReleaseGuard(&self.duplication);

            let (cursor_showing, cur_x, cur_y) = query_win32_cursor_on_monitor(monitor);
            if frame_info.LastMouseUpdateTime != 0 {
                if frame_info.PointerPosition.Visible.as_bool() {
                    self.saw_hw_pointer = true;
                    self.hw_pointer_visible = true;
                    self.sw_cursor_motion_streak = 0;
                } else if !self.saw_hw_pointer && cursor_showing {
                    self.hw_pointer_visible = false;
                }
            } else if (frame_info.LastPresentTime != 0 || frame_info.AccumulatedFrames > 0)
                && !self.saw_hw_pointer
                && cursor_showing
            {
                if self.last_cursor_pt != (i32::MIN, i32::MIN)
                    && (cur_x != self.last_cursor_pt.0 || cur_y != self.last_cursor_pt.1)
                {
                    self.sw_cursor_motion_streak =
                        self.sw_cursor_motion_streak.saturating_add(1);
                    if self.sw_cursor_motion_streak >= 2 {
                        self.hw_pointer_visible = false;
                    }
                }
            } else if !self.saw_hw_pointer && is_windows_software_cursor_likely() {
                self.hw_pointer_visible = false;
            }
            if cursor_showing {
                self.last_cursor_pt = (cur_x, cur_y);
            }
            let cursor_baked_in_tex =
                self.cross_adapter_used || (cursor_showing && !self.hw_pointer_visible);
            LAST_CAPTURE_EMBEDDED_CURSOR
                .store(!want_cursor && cursor_baked_in_tex, Ordering::Release);

            let cursor_mode_toggled = want_cursor != self.last_want_cursor;
            self.last_want_cursor = want_cursor;

            // Exact no-desktop-present check: skip GPU CopyResource when neither LastPresentTime
            // nor AccumulatedFrames indicates a desktop composition update.
            let no_desktop_present =
                frame_info.LastPresentTime == 0 && frame_info.AccumulatedFrames == 0;
            if no_desktop_present {
                let need_cursor_recomposite = !cursor_baked_in_tex
                    && ((want_cursor && cursor_showing && frame_info.LastMouseUpdateTime != 0)
                        || cursor_mode_toggled);
                if need_cursor_recomposite && let Some(ref staging) = self.staging {
                    let mut st_desc = D3D11_TEXTURE2D_DESC::default();
                    staging.GetDesc(&mut st_desc);
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    let re_frame = if self
                        .context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .is_ok()
                    {
                        let _map_guard = D3d11StagingMapGuard {
                            context: &self.context,
                            texture: staging,
                            subresource: 0,
                        };
                        let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
                        let max_h = compute_win_capture_max_h(st_desc.Width, st_desc.Height, raw_max_h);
                        read_d3d11_mapped_to_rgba(
                            mapped.pData as *const u8,
                            mapped.RowPitch as usize,
                            st_desc.Width,
                            st_desc.Height,
                            st_desc.Format,
                            max_h,
                        )
                        // `_map_guard` drops HERE -> `Unmap(staging, 0)` strictly precedes `ReleaseFrame()`!
                    } else {
                        None
                    };
                    if let Some((out_w, out_h, mut rgba)) = re_frame {
                        drop(res_opt);
                        drop(release_frame_guard);
                        if want_cursor && cursor_showing {
                            draw_cursor_onto_rgba(monitor, out_w, out_h, &mut rgba);
                        }
                        let tenths =
                            (t_readback.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
                        return (
                            DxgiCaptureOutcome::Frame(out_w, out_h, rgba),
                            DxgiLossReason::None,
                            tenths,
                        );
                    }
                }
                drop(res_opt);
                drop(release_frame_guard);
                if force_seed || !self.emitted_initial {
                    self.emitted_initial = true;
                    return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0);
                }
                return (DxgiCaptureOutcome::Unchanged, DxgiLossReason::None, 0);
            }

            let readback_opt = (|| -> Option<(u32, u32, Vec<u8>, i32)> {
                let res = res_opt.take()?;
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
                drop(src_tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .ok()?;
                let res_frame = {
                    let _map_guard = D3d11StagingMapGuard {
                        context: &self.context,
                        texture: staging,
                        subresource: 0,
                    };
                    let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
                    let max_h = compute_win_capture_max_h(w, h, raw_max_h);
                    read_d3d11_mapped_to_rgba(
                        mapped.pData as *const u8,
                        mapped.RowPitch as usize,
                        w,
                        h,
                        desc.Format,
                        max_h,
                    )
                    // `_map_guard` drops HERE -> `Unmap(staging, 0)` strictly precedes `ReleaseFrame()`!
                };
                res_frame.map(|(ow, oh, buf)| (ow, oh, buf, desc.Format.0))
            })();

            drop(res_opt);
            drop(release_frame_guard);

            match readback_opt {
                Some((out_w, out_h, mut rgba, fmt_raw)) => {
                    if want_cursor && cursor_showing && !cursor_baked_in_tex {
                        draw_cursor_onto_rgba(monitor, out_w, out_h, &mut rgba);
                    }
                    self.emitted_initial = true;
                    log_win_capture_tier_once(
                        1,
                        &format!(
                            "windows vblank capture active tier=DXGI src={}x{} out={out_w}x{out_h} fmt={fmt_raw} sw_cursor={cursor_baked_in_tex}",
                            self.staging_w, self.staging_h
                        ),
                    );
                    let tenths =
                        (t_readback.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
                    (
                        DxgiCaptureOutcome::Frame(out_w, out_h, rgba),
                        DxgiLossReason::None,
                        tenths,
                    )
                }
                None => (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0),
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
    last_frame_ms: u64,
    last_stall_probe_ms: u64,
    silent_stall_streak: u8,
}

// ========================================================================
// Tier-2 Windows Graphics Capture (WGC, Win10 1903+ / Win11):
// DWM GPU capture fallback for IddCx virtual/indirect displays, Optimus
// cross-GPU topologies, or DXGI 4-instance limits, with an explicit
// `FrameArrived` event pump and 450ms active-input stall watchdog that
// seamlessly hands back to DXGI/GDI if a driver ever stalls `TryGetNextFrame`!
// ========================================================================
enum WgcCaptureResult {
    Outcome(DxgiCaptureOutcome),
    Stalled,
}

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
    frame_arrived_token: i64,
    pool_w: i32,
    pool_h: i32,
    staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    staging_w: u32,
    staging_h: u32,
    cursor_capture_supported: bool,
    last_cursor_enabled: bool,
    created_ms: u64,
    last_frame_ms: u64,
    emitted_frames: u64,
    last_hash: u64,
    has_hash: bool,
}

// SAFETY: Exclusively accessed behind `WIN_WGC_CACHE` global mutex.
unsafe impl Send for WinWgcCapturer {}

impl Drop for WinWgcCapturer {
    fn drop(&mut self) {
        let _ = self.frame_pool.RemoveFrameArrived(self.frame_arrived_token);
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();
    }
}

impl WinWgcCapturer {
    fn try_create(
        monitor: &DesktopMonitorInfo,
        want_cursor: bool,
        wake_signal: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    ) -> Option<Self> {
        use windows::core::Interface;
        use windows::Foundation::TypedEventHandler;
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
            // Subscribe a live `FrameArrived` handler that wakes our VBlank worker thread
            // immediately whenever DWM composites a new frame into `CreateFreeThreaded`!
            let arrived_handler = TypedEventHandler::<
                Direct3D11CaptureFramePool,
                windows::core::IInspectable,
            >::new(move |_pool, _args| {
                if let Ok(mut ready) = wake_signal.0.lock() {
                    *ready = true;
                    wake_signal.1.notify_all();
                }
                Ok(())
            });
            let frame_arrived_token = frame_pool.FrameArrived(&arrived_handler).ok()?;
            let session = frame_pool.CreateCaptureSession(&item).ok()?;
            let cursor_capture_supported = session.SetIsCursorCaptureEnabled(want_cursor).is_ok();
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture().ok()?;
            let now_ms = win_monotonic_ms();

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
                frame_arrived_token,
                pool_w: size.Width,
                pool_h: size.Height,
                staging: None,
                staging_w: 0,
                staging_h: 0,
                cursor_capture_supported,
                last_cursor_enabled: want_cursor,
                created_ms: now_ms,
                last_frame_ms: now_ms,
                emitted_frames: 0,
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

    fn capture_rgba(&mut self, want_cursor: bool) -> WgcCaptureResult {
        use windows::core::Interface;
        use windows::Graphics::DirectX::DirectXPixelFormat;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

        if want_cursor != self.last_cursor_enabled {
            if self.cursor_capture_supported {
                let _ = self.session.SetIsCursorCaptureEnabled(want_cursor);
            }
            self.last_cursor_enabled = want_cursor;
            self.has_hash = false;
        }

        let mut latest = self.frame_pool.TryGetNextFrame().ok();
        if latest.is_none() && !self.has_hash {
            for _ in 0..5 {
                std::thread::sleep(std::time::Duration::from_millis(4));
                latest = self.frame_pool.TryGetNextFrame().ok();
                if latest.is_some() {
                    break;
                }
            }
        }
        while let Ok(newer) = self.frame_pool.TryGetNextFrame() {
            if let Some(old) = latest.replace(newer) {
                let _ = old.Close();
            }
        }
        let now_ms = win_monotonic_ms();
        let Some(frame) = latest else {
            let last_input = WIN_LAST_INPUT_AT_MS.load(Ordering::Relaxed);
            let input_active = last_input > 0 && now_ms.saturating_sub(last_input) <= 450;
            let init_wedge =
                self.emitted_frames <= 1 && now_ms.saturating_sub(self.created_ms) >= 800;
            let active_stall =
                input_active && now_ms.saturating_sub(self.last_frame_ms) >= 450;
            if init_wedge || active_stall {
                return WgcCaptureResult::Stalled;
            }
            if self.has_hash {
                LAST_CAPTURE_EMBEDDED_CURSOR
                    .store(!want_cursor && !self.cursor_capture_supported, Ordering::Release);
                return WgcCaptureResult::Outcome(DxgiCaptureOutcome::Unchanged);
            }
            return WgcCaptureResult::Outcome(DxgiCaptureOutcome::FallbackGdi);
        };
        self.last_frame_ms = now_ms;
        self.emitted_frames = self.emitted_frames.saturating_add(1);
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
                let max_h = compute_win_capture_max_h(w, h, raw_max_h);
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
                LAST_CAPTURE_EMBEDDED_CURSOR
                    .store(!want_cursor && !self.cursor_capture_supported, Ordering::Release);
                let hash = super::fast_hash_frame_u64(&rgba);
                if self.has_hash && self.last_hash == hash {
                    return_pooled_rgba_vec(rgba);
                    return WgcCaptureResult::Outcome(DxgiCaptureOutcome::Unchanged);
                }
                self.last_hash = hash;
                self.has_hash = true;
                log_win_capture_tier_once(
                    2,
                    &format!(
                        "windows capture active tier=WGC src_pool={}x{} out={out_w}x{out_h} cursor_api={}",
                        self.pool_w, self.pool_h, self.cursor_capture_supported
                    ),
                );
                WgcCaptureResult::Outcome(DxgiCaptureOutcome::Frame(out_w, out_h, rgba))
            }
            None => WgcCaptureResult::Outcome(DxgiCaptureOutcome::FallbackGdi),
        }
    }
}

struct WinWgcState {
    capturer: Option<WinWgcCapturer>,
    last_init_fail: Option<std::time::Instant>,
    stalled_monitor: Option<(String, std::time::Instant)>,
}

extern "system" fn monitor_enum_cb(
    hmonitor: *mut c_void,
    _hdc: *mut c_void,
    _lprect: *mut RECT,
    lparam: isize,
) -> i32 {
    let list = unsafe { &mut *(lparam as *mut Vec<(DesktopMonitorInfo, String)>) };
    let mut info: MONITORINFOEXW = unsafe { zeroed() };
    info.cb_size = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmonitor, &mut info) } != 0 {
        // Under PerMonitorV2, `info.rc_monitor` is the authoritative physical virtual-desktop
        // bounding box matching `SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN` and `SendInput`!
        // Query `EnumDisplaySettingsW` strictly for refresh rate (`hz`) and degenerate fallback.
        let rc_w = info.rc_monitor.right - info.rc_monitor.left;
        let rc_h = info.rc_monitor.bottom - info.rc_monitor.top;
        let mut w = rc_w.max(320) as u32;
        let mut h = rc_h.max(240) as u32;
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
                if (rc_w < 320 || rc_h < 240)
                    && dm.dmPelsWidth >= 320
                    && dm.dmPelsHeight >= 240
                {
                    w = dm.dmPelsWidth;
                    h = dm.dmPelsHeight;
                    ox = dm.Anonymous1.Anonymous2.dmPosition.x;
                    oy = dm.Anonymous1.Anonymous2.dmPosition.y;
                }
            }
        }
        let is_primary = (info.dw_flags & 1) != 0;
        let end_dev = info
            .sz_device
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.sz_device.len());
        let dev_str = String::from_utf16_lossy(&info.sz_device[..end_dev]);
        let is_virtual = is_win_output_virtual(&dev_str);
        list.push((
            DesktopMonitorInfo {
                id: String::new(),
                name: String::new(),
                width: w,
                height: h,
                origin_x: ox,
                origin_y: oy,
                refresh_rate: hz,
                is_primary,
                is_virtual,
                native_id: hmonitor as usize as u64,
            },
            dev_str,
        ));
    }
    1
}

fn enumerate_sorted_monitors_win32() -> Vec<DesktopMonitorInfo> {
    let mut raw_list: Vec<(DesktopMonitorInfo, String)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            monitor_enum_cb,
            (&mut raw_list as *mut Vec<(DesktopMonitorInfo, String)>) as isize,
        );
    }
    // Sort deterministically (Primary first, then left-to-right, top-to-bottom, device name)
    // so `display-0` and `display-1` NEVER swap across DPI / HDR / hotplug transitions!
    raw_list.sort_by(|a, b| {
        b.0.is_primary
            .cmp(&a.0.is_primary)
            .then_with(|| a.0.origin_x.cmp(&b.0.origin_x))
            .then_with(|| a.0.origin_y.cmp(&b.0.origin_y))
            .then_with(|| a.1.cmp(&b.1))
    });
    raw_list
        .into_iter()
        .enumerate()
        .map(|(idx, (mut m, _))| {
            m.id = format!("display-{idx}");
            m.name = if m.is_virtual {
                format!("Display {} (Virtual)", idx + 1)
            } else if m.is_primary {
                format!("Display {} (Primary)", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            };
            m
        })
        .collect()
}

fn query_virtual_screen_bounds_win32() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

type WinMonitorCacheEntry = Option<(
    std::time::Instant,
    u64,
    (i32, i32, i32, i32),
    u64,
    Vec<DesktopMonitorInfo>,
)>;
static WIN_MONITOR_CACHE: std::sync::OnceLock<std::sync::Mutex<WinMonitorCacheEntry>> =
    std::sync::OnceLock::new();

static WIN_TOPOLOGY_WATCHER_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_DISPLAY_POWER_OFF: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_DISPLAY_POWER_OFF_AT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static WIN_HAS_REMOTE_CONTROLLER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_EMPTY_MONITORS_SINCE_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
type WinLastLiveMonitor = (u32, u32, u32, Option<String>);
static WIN_LAST_LIVE_PHYSICAL_MONITOR: std::sync::OnceLock<std::sync::Mutex<WinLastLiveMonitor>> =
    std::sync::OnceLock::new();
static WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_AUTO_VIRTUAL_DISPLAY_STATE: std::sync::OnceLock<
    std::sync::Mutex<(Option<String>, Option<String>)>,
> = std::sync::OnceLock::new();
static WIN_AUTO_VIRTUAL_DISPLAY_LAST_ATTEMPT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static WIN_AUTO_VD_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
static WIN_VDD_MISSING_WARNED_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

const GUID_CONSOLE_DISPLAY_STATE: windows::core::GUID =
    windows::core::GUID::from_u128(0x6FE69556_704A_47A0_8F24_C28D936FDA47);
const AUTO_VIRTUAL_DISPLAY_MARKER: &str = "auto_virtual_display.json";

pub fn is_screen_off_virtual_takeover_active() -> bool {
    WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire)
}

fn on_win_display_topology_changed() {
    if let Some(mc) = WIN_MONITOR_CACHE.get()
        && let Ok(mut g) = mc.lock()
    {
        *g = None;
    }
    WIN_CAPTURE_RESET_EPOCH.fetch_add(1, Ordering::AcqRel);
    WIN_TOPOLOGY_EPOCH.fetch_add(1, Ordering::AcqRel);
    wake_all_win_vblank_workers(true);
    notify_win_frame_waiters();
}

extern "system" fn topology_watch_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const WM_DISPLAYCHANGE: u32 = 0x007E;
    const WM_DEVICECHANGE: u32 = 0x0219;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const WM_DPICHANGED: u32 = 0x02E0;
    const SPI_SETWORKAREA: usize = 0x002F;
    const DBT_DEVNODES_CHANGED: usize = 0x0007;
    const PBT_APMRESUMESUSPEND: usize = 0x0007;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
    const PBT_POWERSETTINGCHANGE: usize = 0x8013;

    if msg == WM_POWERBROADCAST {
        if wparam == PBT_APMRESUMESUSPEND || wparam == PBT_APMRESUMEAUTOMATIC {
            WIN_DISPLAY_POWER_OFF.store(false, Ordering::Release);
            WIN_EMPTY_MONITORS_SINCE_MS.store(0, Ordering::Release);
            WIN_SCREEN_OFF_BLACK_STREAK.store(0, Ordering::Release);
            std::thread::Builder::new()
                .name("kuku-win-netwake".into())
                .spawn(|| {
                    kuku_remote::cloud::trigger_signal_reconnect_on_network_change();
                })
                .ok();
            on_win_display_topology_changed();
        } else if wparam == PBT_POWERSETTINGCHANGE && lparam != 0 {
            let p = lparam as *const u8;
            unsafe {
                let setting_guid = std::ptr::read_unaligned(p.cast::<windows::core::GUID>());
                let data_len = u32::from_le_bytes(std::ptr::read_unaligned(
                    p.add(16).cast::<[u8; 4]>(),
                ));
                if setting_guid == GUID_CONSOLE_DISPLAY_STATE && data_len >= 4 {
                    let state = u32::from_le_bytes(std::ptr::read_unaligned(
                        p.add(20).cast::<[u8; 4]>(),
                    ));
                    if state == 0 {
                        WIN_DISPLAY_POWER_OFF.store(true, Ordering::Release);
                        WIN_DISPLAY_POWER_OFF_AT_MS
                            .store(win_monotonic_ms().max(1), Ordering::Release);
                        on_win_display_topology_changed();
                        if WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire) {
                            spawn_screen_off_virtual_display_takeover_debounced();
                        }
                    } else {
                        WIN_DISPLAY_POWER_OFF.store(false, Ordering::Release);
                        WIN_EMPTY_MONITORS_SINCE_MS.store(0, Ordering::Release);
                        WIN_SCREEN_OFF_BLACK_STREAK.store(0, Ordering::Release);
                        if WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
                            std::thread::Builder::new()
                                .name("kuku-win-vdrestore".into())
                                .spawn(|| {
                                    restore_auto_virtual_display_if_active();
                                    on_win_display_topology_changed();
                                })
                                .ok();
                        } else {
                            on_win_display_topology_changed();
                        }
                    }
                }
            }
        }
    } else if msg == WM_DISPLAYCHANGE
        || msg == WM_DPICHANGED
        || (msg == WM_DEVICECHANGE && wparam == DBT_DEVNODES_CHANGED)
        || (msg == WM_SETTINGCHANGE && wparam == SPI_SETWORKAREA)
    {
        if msg == WM_DEVICECHANGE && wparam == DBT_DEVNODES_CHANGED {
            WIN_VDD_UNAVAILABLE_UNTIL_MS.store(0, Ordering::Release);
        }
        on_win_display_topology_changed();
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn win_desktop_switch_event_proc(
    _h_win_event_hook: *mut c_void,
    _event: u32,
    _hwnd: *mut c_void,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    // Invalidate the 16ms desktop cache immediately on `EVENT_SYSTEM_DESKTOPSWITCH` (`0x0020`)
    // and wake all VBlank capture threads in `<1ms` when Windows switches `Default <-> Winlogon`!
    WIN_SECURE_DESK_CACHE_MS.store(0, Ordering::Release);
    wake_all_win_vblank_workers(true);
    notify_win_frame_waiters();
}

/// Spawns a dedicated 0% CPU hidden top-level `WS_POPUP` watcher thread (`KuKuTopologyWatchWnd`)
/// so Windows broadcast display/DPI/hotplug notifications (`WM_DISPLAYCHANGE`, `WM_DPICHANGED`)
/// and `EVENT_SYSTEM_DESKTOPSWITCH` (`Default <-> Winlogon`) wake VBlank capture threads in `<1ms`
/// while keeping VBlank capture threads 100% HWND-free!
fn ensure_win_display_topology_watcher() {
    if cfg!(test) {
        return;
    }
    if WIN_TOPOLOGY_WATCHER_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuku-win-topo".into())
        .spawn(|| {
            enter_per_monitor_dpi_v2_thread();
            unsafe {
                const WS_POPUP: u32 = 0x8000_0000;
                const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
                const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
                const EVENT_SYSTEM_DESKTOPSWITCH: u32 = 0x0020;
                const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
                let h_inst = GetModuleHandleW(ptr::null());
                let class_name: Vec<u16> = "KuKuTopologyWatchWnd\0".encode_utf16().collect();
                let title: Vec<u16> = "KuKuTopologyWatch\0".encode_utf16().collect();
                let wc = WNDCLASSEXW {
                    cb_size: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: topology_watch_wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: h_inst,
                    h_icon: ptr::null_mut(),
                    h_cursor: ptr::null_mut(),
                    hbr_background: ptr::null_mut(),
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: class_name.as_ptr(),
                    h_icon_sm: ptr::null_mut(),
                };
                let _ = RegisterClassExW(&wc);
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP, // intentionally NOT WS_VISIBLE
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(), // top-level window receives broadcast WM_DISPLAYCHANGE
                    ptr::null_mut(),
                    h_inst,
                    ptr::null_mut(),
                );
                if hwnd.is_null() {
                    WIN_TOPOLOGY_WATCHER_STARTED.store(false, Ordering::Release);
                    return;
                }
                let pwr_notify = RegisterPowerSettingNotification(
                    hwnd,
                    &GUID_CONSOLE_DISPLAY_STATE,
                    0, // DEVICE_NOTIFY_WINDOW_HANDLE
                );
                let desk_hook = SetWinEventHook(
                    EVENT_SYSTEM_DESKTOPSWITCH,
                    EVENT_SYSTEM_DESKTOPSWITCH,
                    ptr::null_mut(),
                    win_desktop_switch_event_proc,
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                let mut msg: WINMSG = zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
                if !pwr_notify.is_null() {
                    let _ = UnregisterPowerSettingNotification(pwr_notify);
                }
                if !desk_hook.is_null() {
                    let _ = UnhookWinEvent(desk_hook);
                }
                let _ = DestroyWindow(hwnd);
            }
        });
}

pub fn monitor_topology_epoch() -> u64 {
    ensure_win_display_topology_watcher();
    WIN_TOPOLOGY_EPOCH.load(Ordering::Acquire)
}

pub fn list_monitors() -> Vec<DesktopMonitorInfo> {
    enter_per_monitor_dpi_v2_thread();
    ensure_win_display_topology_watcher();
    let cur_epoch = WIN_TOPOLOGY_EPOCH.load(Ordering::Acquire);
    let cur_vrect = query_virtual_screen_bounds_win32();
    let cache = WIN_MONITOR_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let mut prev_real: Option<Vec<DesktopMonitorInfo>> = None;
    let mut prev_sig: u64 = 0;
    if let Ok(guard) = cache.lock()
        && let Some((ref ts, cached_ep, cached_vr, cached_sig, ref cached)) = *guard
        && !cached.is_empty()
    {
        prev_sig = cached_sig;
        if cached_ep == cur_epoch
            && cached_vr == cur_vrect
            && ts.elapsed() < std::time::Duration::from_millis(30_000)
        {
            return cached.clone();
        }
        if cached.iter().any(|m| m.native_id != 0) {
            prev_real = Some(cached.clone());
        }
    }
    let mut list = enumerate_sorted_monitors_win32();
    let now_ms = win_monotonic_ms().max(1);
    if !list.is_empty() {
        WIN_EMPTY_MONITORS_SINCE_MS.store(0, Ordering::Release);
        if let Some(phys) = list.iter().find(|m| !m.is_virtual && m.native_id != 0) {
            let dev_opt = resolve_win_monitor_device(phys).map(|(_, k)| k);
            let slot = WIN_LAST_LIVE_PHYSICAL_MONITOR
                .get_or_init(|| std::sync::Mutex::new((1920, 1080, 60, None)));
            if let Ok(mut g) = slot.lock() {
                *g = (
                    phys.width.clamp(800, 3840),
                    phys.height.clamp(600, 2160),
                    phys.refresh_rate.clamp(30, 144),
                    dev_opt,
                );
            }
        }
    } else {
        let empty_since = WIN_EMPTY_MONITORS_SINCE_MS.load(Ordering::Acquire);
        if empty_since == 0 {
            WIN_EMPTY_MONITORS_SINCE_MS.store(now_ms, Ordering::Release);
        }
        let elapsed_empty = if empty_since == 0 {
            0
        } else {
            now_ms.saturating_sub(empty_since)
        };
        let power_off = WIN_DISPLAY_POWER_OFF.load(Ordering::Acquire);
        if !power_off
            && elapsed_empty < 350
            && let Some(real_mons) = prev_real
        {
            return real_mons;
        }
        if (power_off || elapsed_empty >= 350 || prev_real.is_none())
            && ensure_auto_virtual_display_for_screen_off("empty_monitors")
        {
            list = enumerate_sorted_monitors_win32();
        }
        if list.is_empty() {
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
    }
    let new_sig = super::hash_monitor_topology(&list);
    if prev_sig != 0 && new_sig != prev_sig {
        WIN_TOPOLOGY_EPOCH.fetch_add(1, Ordering::AcqRel);
        notify_win_frame_waiters();
    }
    let post_epoch = WIN_TOPOLOGY_EPOCH.load(Ordering::Acquire);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((
            std::time::Instant::now(),
            post_epoch,
            cur_vrect,
            new_sig,
            list.clone(),
        ));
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

fn is_win_output_virtual(dev_name: &str) -> bool {
    if WIN_ATTACHED_VIRTUAL_OUTPUTS
        .get()
        .and_then(|lk| lk.lock().ok())
        .is_some_and(|set| set.contains(dev_name))
    {
        return true;
    }
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    unsafe {
        for dev_idx in 0..32u32 {
            let mut dd = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(windows::core::PCWSTR::null(), dev_idx, &mut dd, 0).as_bool() {
                break;
            }
            let end = dd.DeviceName.iter().position(|&c| c == 0).unwrap_or(dd.DeviceName.len());
            let name = String::from_utf16_lossy(&dd.DeviceName[..end]);
            if name.eq_ignore_ascii_case(dev_name) {
                let s_end = dd
                    .DeviceString
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(dd.DeviceString.len());
                let desc = String::from_utf16_lossy(&dd.DeviceString[..s_end]).to_ascii_lowercase();
                return !desc.contains("basic display")
                    && !desc.contains("basic render")
                    && is_indirect_or_virtual_adapter_name(&desc);
            }
        }
    }
    false
}

fn find_windows_idd_installer() -> Option<std::path::PathBuf> {
    let mut helpers = Vec::new();
    if let Some(custom) = std::env::var_os("KUKU_IDD_INSTALLER") {
        helpers.push(std::path::PathBuf::from(custom));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        helpers.push(dir.join("vdd").join("deviceinstaller64.exe"));
        helpers.push(dir.join("VirtualDisplayDriver").join("deviceinstaller64.exe"));
    }
    helpers.push(std::path::PathBuf::from(
        r"C:\ProgramData\KuKuRemote\vdd\deviceinstaller64.exe",
    ));
    helpers.push(std::path::PathBuf::from(
        r"C:\Program Files\VirtualDisplayDriver\deviceinstaller64.exe",
    ));
    helpers.push(std::path::PathBuf::from(
        r"C:\VirtualDisplayDriver\deviceinstaller64.exe",
    ));
    helpers.push(std::path::PathBuf::from(
        r"C:\IddSampleDriver\deviceinstaller64.exe",
    ));
    helpers.into_iter().find(|p| p.is_file())
}

fn find_windows_idd_inf() -> Option<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.join("vdd"));
        dirs.push(dir.join("VirtualDisplayDriver"));
    }
    dirs.push(std::path::PathBuf::from(r"C:\ProgramData\KuKuRemote\vdd"));
    dirs.push(std::path::PathBuf::from(
        r"C:\ProgramData\KuKuRemote\vdd\driver\x64",
    ));
    dirs.push(std::path::PathBuf::from(
        r"C:\ProgramData\KuKuRemote\vdd\driver\arm64",
    ));
    dirs.push(std::path::PathBuf::from(
        r"C:\Program Files\VirtualDisplayDriver",
    ));
    dirs.push(std::path::PathBuf::from(r"C:\VirtualDisplayDriver"));
    dirs.push(std::path::PathBuf::from(r"C:\Program Files\Parsec\vdd"));
    dirs.push(std::path::PathBuf::from(r"C:\Program Files\SudoVDA"));
    for d in dirs {
        for inf in [
            "MttVDD.inf",
            "vdd.inf",
            "IddSampleDriver.inf",
            "ParsecVDA.inf",
            "SudoVDA.inf",
            "mm.inf",
        ] {
            let p = d.join(inf);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn run_windows_idd_toggle(enable: bool) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Some(helper) = find_windows_idd_installer() {
        let ok = std::process::Command::new(helper)
            .creation_flags(CREATE_NO_WINDOW)
            .args(["enableidd", if enable { "1" } else { "0" }])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            invalidate_windows_vdd_cache();
        }
        return ok;
    }
    if enable
        && is_process_elevated_win32()
        && let Some(inf) = find_windows_idd_inf()
    {
        let ok = std::process::Command::new("pnputil")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/add-driver", &inf.to_string_lossy(), "/install"])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            invalidate_windows_vdd_cache();
        }
        return ok;
    }
    false
}

const WIN_VDD_CACHE_TTL_MS: u64 = 60_000;
// 0 = uncached/invalidated, 1 = cached false, 2 = cached true
static WIN_VDD_CACHE_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static WIN_VDD_CACHE_TS_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WIN_VDD_CACHE_TOPOLOGY_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn invalidate_windows_vdd_cache() {
    WIN_VDD_CACHE_STATE.store(0, Ordering::Release);
}

fn probe_windows_virtual_display_driver_uncached() -> bool {
    if crate::win_vdd::is_mtt_vdd_wudf_registered()
        || find_windows_idd_installer().is_some()
        || find_windows_idd_inf().is_some()
    {
        return true;
    }
    const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_WOW64_64KEY: u32 = 0x0100;
    unsafe {
        for svc in [
            r"SYSTEM\CurrentControlSet\Services\MttVDD",
            r"SYSTEM\CurrentControlSet\Services\IddSampleDriver",
            r"SYSTEM\CurrentControlSet\Services\ParsecVDA",
            r"SYSTEM\CurrentControlSet\Services\SudoVDA",
            r"SYSTEM\CurrentControlSet\Services\usbmmidd",
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\MttVDD",
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\IddSampleDriver",
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\SudoVDA",
        ] {
            let sub = wide_z(svc);
            let mut hkey: *mut c_void = ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                sub.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
                &mut hkey,
            ) == 0
                && !hkey.is_null()
            {
                RegCloseKey(hkey);
                return true;
            }
        }
    }
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    unsafe {
        for dev_idx in 0..32u32 {
            let mut dd = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(windows::core::PCWSTR::null(), dev_idx, &mut dd, 0).as_bool() {
                break;
            }
            let s_end = dd
                .DeviceString
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(dd.DeviceString.len());
            let desc = String::from_utf16_lossy(&dd.DeviceString[..s_end]).to_ascii_lowercase();
            if !desc.contains("basic display")
                && !desc.contains("basic render")
                && is_indirect_or_virtual_adapter_name(&desc)
            {
                return true;
            }
        }
    }
    false
}

fn has_windows_virtual_display_driver() -> bool {
    let cur_epoch = WIN_TOPOLOGY_EPOCH.load(Ordering::Acquire);
    let now_ms = win_monotonic_ms();
    let state = WIN_VDD_CACHE_STATE.load(Ordering::Acquire);
    if (state == 1 || state == 2)
        && WIN_VDD_CACHE_TOPOLOGY_EPOCH.load(Ordering::Acquire) == cur_epoch
        && now_ms.saturating_sub(WIN_VDD_CACHE_TS_MS.load(Ordering::Acquire)) < WIN_VDD_CACHE_TTL_MS
    {
        return state == 2;
    }
    let detected = probe_windows_virtual_display_driver_uncached();
    WIN_VDD_CACHE_TOPOLOGY_EPOCH.store(cur_epoch, Ordering::Release);
    WIN_VDD_CACHE_TS_MS.store(now_ms, Ordering::Release);
    WIN_VDD_CACHE_STATE.store(if detected { 2 } else { 1 }, Ordering::Release);
    detected
}

fn apply_mode_to_windows_display_device(
    dev_name_w: *const u16,
    target_w: u32,
    target_h: u32,
    target_hz: u32,
    pos_x: i32,
) -> bool {
    use windows::Win32::Graphics::Gdi::{DEVMODEW, DEVMODE_FIELD_FLAGS};
    const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
    const CDS_NORESET: u32 = 0x1000_0000;
    const DM_POSITION: u32 = 0x0000_0020;
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;
    const DM_BITSPERPEL: u32 = 0x0004_0000;
    const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

    for candidate_hz in [Some(target_hz), Some(60), None] {
        let mut fields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL;
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmBitsPerPel: 32,
            dmPelsWidth: target_w,
            dmPelsHeight: target_h,
            ..Default::default()
        };
        if let Some(hz) = candidate_hz {
            dm.dmDisplayFrequency = hz;
            fields |= DM_DISPLAYFREQUENCY;
        }
        dm.dmFields = DEVMODE_FIELD_FLAGS(fields);
        dm.Anonymous1.Anonymous2.dmPosition.x = pos_x;
        dm.Anonymous1.Anonymous2.dmPosition.y = 0;

        unsafe {
            let staged = ChangeDisplaySettingsExW(
                dev_name_w,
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
                    return true;
                }
            }
        }
    }
    false
}

/// Enumerates `(device_name, is_attached_to_desktop, looks_virtual)` across active GDI display slots.
fn enumerate_win_display_adapters_state() -> Vec<(String, bool, bool)> {
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    const DISPLAY_DEVICE_ATTACHED_TO_DESKTOP: u32 = 0x0000_0001;
    const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;

    let mut out = Vec::new();
    unsafe {
        for dev_idx in 0..32u32 {
            let mut dd = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(windows::core::PCWSTR::null(), dev_idx, &mut dd, 0).as_bool() {
                break;
            }
            if (dd.StateFlags.0 & DISPLAY_DEVICE_MIRRORING_DRIVER) != 0 {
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
            let s_end = dd
                .DeviceString
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(dd.DeviceString.len());
            let dev_str = String::from_utf16_lossy(&dd.DeviceString[..s_end]).to_ascii_lowercase();
            let looks_virtual = !dev_str.contains("basic display")
                && !dev_str.contains("basic render")
                && is_indirect_or_virtual_adapter_name(&dev_str);
            let attached = (dd.StateFlags.0 & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0;
            out.push((dev_name, attached, looks_virtual));
        }
    }
    out
}

fn try_attach_idle_windows_output(
    target_w: u32,
    target_h: u32,
    target_hz: u32,
    pos_x: i32,
    prefer_virtual_only: bool,
) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    const DISPLAY_DEVICE_ATTACHED_TO_DESKTOP: u32 = 0x0000_0001;
    const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;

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
            let s_end = dd
                .DeviceString
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(dd.DeviceString.len());
            let dev_str = String::from_utf16_lossy(&dd.DeviceString[..s_end]).to_ascii_lowercase();
            let looks_virtual = !dev_str.contains("basic display")
                && !dev_str.contains("basic render")
                && is_indirect_or_virtual_adapter_name(&dev_str);
            if prefer_virtual_only && !looks_virtual {
                continue;
            }
            if !prefer_virtual_only
                && (dev_str.contains("basic render") || dev_str.contains("basic display"))
            {
                continue;
            }

            if apply_mode_to_windows_display_device(
                dd.DeviceName.as_ptr(),
                target_w,
                target_h,
                target_hz,
                pos_x,
            ) {
                return Some(dev_name);
            }
        }
    }
    None
}

/// Adopts an `IddCx` (`MttVDD` / `ParsecVDA` / `SudoVDA`) virtual output that Windows PnP
/// automatically attached to the desktop upon hotplug, switching Duplicate/Clone topology to
/// Extended Desktop when needed and applying the requested `(target_w, target_h, target_hz)` mode.
fn try_adopt_attached_virtual_windows_output(
    target_w: u32,
    target_h: u32,
    target_hz: u32,
    pos_x: i32,
    before_attached_virtual: &std::collections::HashSet<String>,
    already_tracked: &std::collections::HashSet<String>,
) -> Option<String> {
    const SDC_TOPOLOGY_EXTEND: u32 = 0x0000_0004;
    const SDC_APPLY: u32 = 0x0000_0080;

    let mut adapters = enumerate_win_display_adapters_state();
    let attached_total = adapters.iter().filter(|(_, att, _)| *att).count();
    let has_physical = adapters
        .iter()
        .any(|(_, att, virt)| *att && !*virt);
    let has_virtual = adapters
        .iter()
        .any(|(_, att, virt)| *att && *virt);

    // If Windows defaulted a newly hotplugged virtual monitor to Duplicate/Clone mode with the
    // physical display, `EnumDisplayMonitors` sees fewer independent monitors than attached GDI
    // adapters (or both sit at `(0, 0)`). Switch topology to Extend first!
    if has_physical && has_virtual {
        let live_mons = enumerate_sorted_monitors_win32();
        let overlapping_origins = live_mons.len() >= 2
            && live_mons
                .iter()
                .filter(|m| m.origin_x == 0 && m.origin_y == 0)
                .count()
                >= 2;
        if live_mons.len() < attached_total || overlapping_origins {
            unsafe {
                let _ = SetDisplayConfig(
                    0,
                    ptr::null(),
                    0,
                    ptr::null(),
                    SDC_APPLY | SDC_TOPOLOGY_EXTEND,
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
            adapters = enumerate_win_display_adapters_state();
        }
    }

    // Prefer a freshly hotplugged virtual output (`!before_attached_virtual.contains`), falling
    // back to any attached virtual output not yet claimed in `WIN_ATTACHED_VIRTUAL_OUTPUTS`.
    let candidate = adapters
        .iter()
        .find(|(name, att, virt)| {
            *att && *virt
                && !before_attached_virtual.contains(name)
                && !already_tracked.contains(name)
        })
        .or_else(|| {
            adapters
                .iter()
                .find(|(name, att, virt)| *att && *virt && !already_tracked.contains(name))
        })
        .map(|(name, _, _)| name.clone())?;

    let effective_x = if has_physical {
        unsafe {
            (GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN)).max(pos_x)
        }
    } else {
        0
    };
    let dev_w = wide_z(&candidate);
    let _ = apply_mode_to_windows_display_device(
        dev_w.as_ptr(),
        target_w,
        target_h,
        target_hz,
        effective_x,
    );
    Some(candidate)
}

fn set_windows_primary_display_device(dev_name: &str) -> bool {
    use windows::Win32::Graphics::Gdi::{
        DEVMODEW, DEVMODE_FIELD_FLAGS, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    };
    const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
    const CDS_SET_PRIMARY: u32 = 0x0000_0010;
    const CDS_NORESET: u32 = 0x1000_0000;
    const DM_POSITION: u32 = 0x0000_0020;

    let dev_w = wide_z(dev_name);
    unsafe {
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !EnumDisplaySettingsW(
            windows::core::PCWSTR(dev_w.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut dm,
        )
        .as_bool()
        {
            return false;
        }
        dm.Anonymous1.Anonymous2.dmPosition.x = 0;
        dm.Anonymous1.Anonymous2.dmPosition.y = 0;
        dm.dmFields |= DEVMODE_FIELD_FLAGS(DM_POSITION);
        let staged = ChangeDisplaySettingsExW(
            dev_w.as_ptr(),
            &dm,
            ptr::null_mut(),
            CDS_SET_PRIMARY | CDS_UPDATEREGISTRY | CDS_NORESET,
            ptr::null_mut(),
        );
        if staged != 0 {
            return false;
        }
        ChangeDisplaySettingsExW(ptr::null(), ptr::null(), ptr::null_mut(), 0, ptr::null_mut()) == 0
    }
}

fn write_auto_virtual_display_marker(virt_dev: &str, prev_primary: Option<&str>) {
    let Some(dir) = WIN_USER_DATA_DIR.get() else {
        return;
    };
    let payload = serde_json::json!({
        "virtual_device": virt_dev,
        "prev_primary": prev_primary,
    });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(AUTO_VIRTUAL_DISPLAY_MARKER), bytes);
    }
}

static WIN_SCREEN_OFF_BLACK_STREAK: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);
static WIN_VDD_UNAVAILABLE_UNTIL_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn record_win_frame_for_screen_off_detector(is_virtual: bool, rgba: &[u8]) {
    if is_virtual || !WIN_DISPLAY_POWER_OFF.load(Ordering::Acquire) {
        WIN_SCREEN_OFF_BLACK_STREAK.store(0, Ordering::Release);
        return;
    }
    let off_at = WIN_DISPLAY_POWER_OFF_AT_MS.load(Ordering::Acquire);
    if off_at > 0 && win_monotonic_ms().saturating_sub(off_at) < 900 {
        return;
    }
    if !is_sampled_rgba_all_black(rgba) {
        WIN_SCREEN_OFF_BLACK_STREAK.store(0, Ordering::Release);
        return;
    }
    let streak = WIN_SCREEN_OFF_BLACK_STREAK
        .fetch_add(1, Ordering::AcqRel)
        .saturating_add(1);
    if streak >= 2 {
        spawn_screen_off_virtual_display_takeover_debounced();
    }
}

fn ensure_auto_virtual_display_for_screen_off(reason: &str) -> bool {
    if cfg!(test) {
        return false;
    }
    if WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
        return true;
    }
    let now_ms = win_monotonic_ms().max(1);
    let last_attempt = WIN_AUTO_VIRTUAL_DISPLAY_LAST_ATTEMPT_MS.load(Ordering::Acquire);
    let backoff_until = WIN_VDD_UNAVAILABLE_UNTIL_MS.load(Ordering::Acquire);
    if (last_attempt > 0 && now_ms.saturating_sub(last_attempt) < 4_000) || now_ms < backoff_until {
        return false;
    }
    let op_lock = WIN_AUTO_VD_LOCK.get_or_init(|| std::sync::Mutex::new(()));
    let Ok(_guard) = op_lock.lock() else {
        return false;
    };
    if WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
        return true;
    }
    WIN_AUTO_VIRTUAL_DISPLAY_LAST_ATTEMPT_MS.store(now_ms, Ordering::Release);

    let (w, h, hz, prev_primary_dev) = WIN_LAST_LIVE_PHYSICAL_MONITOR
        .get()
        .and_then(|lk| lk.lock().ok())
        .map(|g| (g.0, g.1, g.2, g.3.clone()))
        .unwrap_or((1920, 1080, 60, None));

    match create_virtual_display_internal(w, h, hz, false, Some("KuKu-VirtualDisplay"), false) {
        Ok(created_id) => {
            WIN_VDD_UNAVAILABLE_UNTIL_MS.store(0, Ordering::Release);
            let mons = enumerate_sorted_monitors_win32();
            let virt_dev_opt = mons
                .iter()
                .find(|m| m.id == created_id || m.is_virtual)
                .and_then(|m| resolve_win_monitor_device(m).map(|(_, k)| k))
                .or_else(|| {
                    WIN_ATTACHED_VIRTUAL_OUTPUTS
                        .get()
                        .and_then(|lk| lk.lock().ok())
                        .and_then(|s| s.iter().next().cloned())
                });
            if let Some(ref virt_dev) = virt_dev_opt {
                if WIN_DISPLAY_POWER_OFF.load(Ordering::Acquire) {
                    let _ = set_windows_primary_display_device(virt_dev);
                }
                let st_lock = WIN_AUTO_VIRTUAL_DISPLAY_STATE
                    .get_or_init(|| std::sync::Mutex::new((None, None)));
                if let Ok(mut sg) = st_lock.lock() {
                    *sg = (Some(virt_dev.clone()), prev_primary_dev.clone());
                }
                write_auto_virtual_display_marker(virt_dev, prev_primary_dev.as_deref());
            }
            WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.store(true, Ordering::Release);
            reset_win_capture_caches();
            kuku_proto::record_diag(
                kuku_proto::DiagLevel::Info,
                "video.virtual_display",
                &format!(
                    "Windows screen-off virtual display takeover active ({reason}): {created_id} ({w}x{h}@{hz}Hz)"
                ),
            );
            true
        }
        Err(err) => {
            WIN_VDD_UNAVAILABLE_UNTIL_MS.store(now_ms.saturating_add(30_000), Ordering::Release);
            let prev_warn = WIN_VDD_MISSING_WARNED_MS.load(Ordering::Relaxed);
            if now_ms.saturating_sub(prev_warn) >= 30_000
                && WIN_VDD_MISSING_WARNED_MS
                    .compare_exchange(prev_warn, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Warn,
                    "video.virtual_display",
                    &format!("screen-off virtual display takeover unavailable ({reason}): {err}"),
                );
            }
            false
        }
    }
}

pub fn restore_auto_virtual_display_if_active() {
    if cfg!(test) || !WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let op_lock = WIN_AUTO_VD_LOCK.get_or_init(|| std::sync::Mutex::new(()));
    let Ok(_guard) = op_lock.lock() else {
        return;
    };
    if !WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let (virt_dev_opt, prev_primary_opt) = WIN_AUTO_VIRTUAL_DISPLAY_STATE
        .get()
        .and_then(|lk| lk.lock().ok())
        .map(|g| (g.0.clone(), g.1.clone()))
        .unwrap_or((None, None));

    // Wait briefly on display wake for the physical monitor to finish hotplugging/reattaching so we
    // never leave Windows with 0 active displays when detaching the temporary virtual head.
    let mut restored_primary = false;
    let mut has_live_physical = false;
    for attempt in 0..4u8 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let mons = enumerate_sorted_monitors_win32();
        has_live_physical = mons.iter().any(|m| !m.is_virtual);
        if has_live_physical {
            if let Some(ref prev_primary) = prev_primary_opt {
                restored_primary = set_windows_primary_display_device(prev_primary);
                if restored_primary {
                    break;
                }
            }
            if let Some(phys_mon) = mons.iter().find(|m| !m.is_virtual)
                && let Some((_, phys_dev)) = resolve_win_monitor_device(phys_mon)
                && set_windows_primary_display_device(&phys_dev)
            {
                restored_primary = true;
                break;
            }
        }
    }

    if !has_live_physical
        && prev_primary_opt.is_some()
        && WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire)
    {
        return;
    }

    if let Some(st_lock) = WIN_AUTO_VIRTUAL_DISPLAY_STATE.get()
        && let Ok(mut g) = st_lock.lock()
    {
        g.0 = None;
        g.1 = None;
    }
    WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.store(false, Ordering::Release);
    WIN_SCREEN_OFF_BLACK_STREAK.store(0, Ordering::Release);
    let _ = restored_primary;
    if let Some(virt_dev) = virt_dev_opt {
        let _ = detach_windows_virtual_output_by_name(&virt_dev);
    }
    if let Some(dir) = WIN_USER_DATA_DIR.get() {
        let _ = std::fs::remove_file(dir.join(AUTO_VIRTUAL_DISPLAY_MARKER));
    }
    reset_win_capture_caches();
    kuku_proto::record_diag(
        kuku_proto::DiagLevel::Info,
        "video.virtual_display",
        "restored physical display and detached temporary screen-off virtual display",
    );
}

fn spawn_screen_off_virtual_display_takeover_debounced() {
    static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire)
        || !WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire)
    {
        return;
    }
    let now_ms = win_monotonic_ms().max(1);
    let last_attempt = WIN_AUTO_VIRTUAL_DISPLAY_LAST_ATTEMPT_MS.load(Ordering::Acquire);
    let backoff_until = WIN_VDD_UNAVAILABLE_UNTIL_MS.load(Ordering::Acquire);
    if (last_attempt > 0 && now_ms.saturating_sub(last_attempt) < 4_000) || now_ms < backoff_until {
        return;
    }
    if PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuku-win-vdtakeover".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(380));
            PENDING.store(false, Ordering::Release);
            if WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire)
                && (WIN_DISPLAY_POWER_OFF.load(Ordering::Acquire)
                    || enumerate_sorted_monitors_win32().is_empty())
            {
                let _ = ensure_auto_virtual_display_for_screen_off("console_display_off");
            }
        });
}

fn detach_windows_virtual_output_by_name(dev_name: &str) -> Result<(), String> {
    const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
    const CDS_NORESET: u32 = 0x1000_0000;
    const DM_POSITION: u32 = 0x0000_0020;
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;

    let remaining = if let Some(lk) = WIN_ATTACHED_VIRTUAL_OUTPUTS.get()
        && let Ok(mut g) = lk.lock()
    {
        g.remove(dev_name);
        g.len() as u32
    } else {
        0
    };

    if crate::win_vdd::is_mtt_vdd_pipe_reachable()
        && (crate::win_vdd::is_kuku_managed_mtt_vdd() || remaining > 0)
        && crate::win_vdd::set_mtt_vdd_display_count(remaining)
    {
        std::thread::sleep(std::time::Duration::from_millis(120));
        reset_win_capture_caches();
        return Ok(());
    }

    unsafe {
        let dev_w = wide_z(dev_name);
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
        let _ = ChangeDisplaySettingsExW(ptr::null(), ptr::null(), ptr::null_mut(), 0, ptr::null_mut());
    }
    if remaining == 0 {
        let _ = run_windows_idd_toggle(false);
    }
    reset_win_capture_caches();
    Ok(())
}

pub fn create_virtual_display(
    width: u32,
    height: u32,
    refresh_rate: u32,
    hi_dpi: bool,
    name: Option<&str>,
) -> Result<String, String> {
    create_virtual_display_internal(width, height, refresh_rate, hi_dpi, name, true)
}

fn create_virtual_display_internal(
    width: u32,
    height: u32,
    refresh_rate: u32,
    hi_dpi: bool,
    _name: Option<&str>,
    allow_auto_install: bool,
) -> Result<String, String> {
    let target_w = width.clamp(800, 3840);
    let target_h = height.clamp(600, 2160);
    let target_hz = refresh_rate.clamp(30, 144);

    let already_tracked: std::collections::HashSet<String> = WIN_ATTACHED_VIRTUAL_OUTPUTS
        .get()
        .and_then(|lk| lk.lock().ok())
        .map(|g| g.clone())
        .unwrap_or_default();
    let before_adapters = enumerate_win_display_adapters_state();
    let before_attached_virtual: std::collections::HashSet<String> = before_adapters
        .iter()
        .filter(|(_, att, virt)| *att && *virt)
        .map(|(n, _, _)| n.clone())
        .collect();
    let has_unclaimed_virtual = before_attached_virtual
        .iter()
        .any(|d| !already_tracked.contains(d));
    let desired_mtt_count = if has_unclaimed_virtual {
        (before_attached_virtual.len() as u32).max(1)
    } else {
        ((before_attached_virtual.len() + 1) as u32).clamp(1, 4)
    };

    let mut provisioned_mtt = false;
    if !has_windows_virtual_display_driver() {
        if !allow_auto_install {
            return Err("VIRTUAL_DISPLAY_IDD_MISSING: no Windows Virtual Display Driver (MttVDD / IddSampleDriver / ParsecVDD / SudoVDA) installed on the host".into());
        }
        crate::win_vdd::ensure_windows_vdd_provisioned_and_active(
            target_w,
            target_h,
            target_hz,
            desired_mtt_count,
        )?;
        invalidate_windows_vdd_cache();
        provisioned_mtt = true;
    } else {
        if crate::win_vdd::is_mtt_vdd_wudf_registered() {
            let _ = crate::win_vdd::ensure_windows_vdd_provisioned_and_active(
                target_w,
                target_h,
                target_hz,
                desired_mtt_count,
            );
            invalidate_windows_vdd_cache();
            provisioned_mtt = true;
        }
        let _ = run_windows_idd_toggle(true);
    }

    for pass in 0..2u8 {
        if pass == 1 {
            if !allow_auto_install || provisioned_mtt {
                break;
            }
            // Stale third-party registry remnants produced 0 virtual outputs; auto-provision MttVDD!
            crate::win_vdd::ensure_windows_vdd_provisioned_and_active(
                target_w,
                target_h,
                target_hz,
                desired_mtt_count,
            )?;
            invalidate_windows_vdd_cache();
        }

        let max_attempts = if allow_auto_install { 24u8 } else { 6u8 };
        for attempt in 0..max_attempts {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(140));
            }
            let has_attached = !enumerate_sorted_monitors_win32().is_empty();
            let pos_x = if has_attached {
                unsafe {
                    (GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN))
                        .max(1920)
                }
            } else {
                0
            };

            let acquired = try_attach_idle_windows_output(target_w, target_h, target_hz, pos_x, true)
                .or_else(|| {
                    try_adopt_attached_virtual_windows_output(
                        target_w,
                        target_h,
                        target_hz,
                        pos_x,
                        &before_attached_virtual,
                        &already_tracked,
                    )
                });

            if let Some(dev_name) = acquired {
                let set = WIN_ATTACHED_VIRTUAL_OUTPUTS
                    .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
                if let Ok(mut g) = set.lock() {
                    g.insert(dev_name.clone());
                }
                if hi_dpi {
                    let _ = apply_windows_monitor_hidpi_scale(
                        &dev_name,
                        target_w,
                        target_h,
                        true,
                        false,
                    );
                }
                WIN_VDD_UNAVAILABLE_UNTIL_MS.store(0, Ordering::Release);
                reset_win_capture_caches();
                let mons = enumerate_sorted_monitors_win32();
                let new_id = mons
                    .iter()
                    .find(|m| {
                        m.is_virtual
                            && resolve_win_monitor_device(m)
                                .is_some_and(|(_, k)| k.eq_ignore_ascii_case(&dev_name))
                    })
                    .or_else(|| mons.iter().rev().find(|m| m.is_virtual))
                    .or_else(|| mons.last())
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| "display-1".into());
                return Ok(new_id);
            }
        }
    }

    Err("VIRTUAL_DISPLAY_IDD_MISSING: no idle Windows virtual display output found after driver initialization".into())
}

pub fn remove_virtual_display(target_id: &str) -> Result<(), String> {
    const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;
    const CDS_NORESET: u32 = 0x1000_0000;
    const DM_POSITION: u32 = 0x0000_0020;
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;

    let trimmed = target_id.trim();
    if trimmed == super::ALL_MONITORS_TARGET_ID {
        return Err(
            "VIRTUAL_DISPLAY_PHYSICAL_PROTECTED: combined desktop target cannot be removed".into(),
        );
    }
    let remove_all = trimmed.eq_ignore_ascii_case("all") || trimmed.is_empty();
    let to_detach: Vec<String> = if remove_all {
        WIN_ATTACHED_VIRTUAL_OUTPUTS
            .get()
            .and_then(|lk| lk.lock().ok())
            .map(|mut g| g.drain().collect())
            .unwrap_or_default()
    } else {
        let mons = enumerate_sorted_monitors_win32();
        let mon = mons
            .iter()
            .find(|m| m.id == target_id && m.is_virtual)
            .or_else(|| mons.iter().rev().find(|m| m.is_virtual))
            .ok_or_else(|| "VIRTUAL_DISPLAY_NOT_FOUND: no virtual display found".to_owned())?;
        let (_, dev_key) = resolve_win_monitor_device(mon).ok_or_else(|| {
            "VIRTUAL_DISPLAY_REMOVE_FAILED: unable to resolve virtual display device".to_owned()
        })?;
        if let Some(lk) = WIN_ATTACHED_VIRTUAL_OUTPUTS.get()
            && let Ok(mut g) = lk.lock()
        {
            g.remove(&dev_key);
        }
        vec![dev_key]
    };

    let remaining_tracked = WIN_ATTACHED_VIRTUAL_OUTPUTS
        .get()
        .and_then(|lk| lk.lock().ok())
        .map(|g| g.len() as u32)
        .unwrap_or(0);

    if crate::win_vdd::is_mtt_vdd_pipe_reachable() {
        let desired_remaining = if remove_all {
            0
        } else {
            let live_virt_count = enumerate_win_display_adapters_state()
                .iter()
                .filter(|(_, att, virt)| *att && *virt)
                .count() as u32;
            remaining_tracked.max(live_virt_count.saturating_sub(to_detach.len() as u32))
        };
        if (crate::win_vdd::is_kuku_managed_mtt_vdd() || !to_detach.is_empty())
            && crate::win_vdd::set_mtt_vdd_display_count(desired_remaining)
        {
            std::thread::sleep(std::time::Duration::from_millis(120));
            reset_win_capture_caches();
            return Ok(());
        }
    }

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
        let _ =
            ChangeDisplaySettingsExW(ptr::null(), ptr::null(), ptr::null_mut(), 0, ptr::null_mut());
    }
    if remaining_tracked == 0 {
        let _ = run_windows_idd_toggle(false);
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
    let cls = read_hwnd_class(hwnd);
    if cls == "KuKuPrivacyCurtainWnd" || cls == "KuKuTopologyWatchWnd" {
        return 1;
    }
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        return 1;
    }
    let w64 = i64::from(r.right) - i64::from(r.left);
    let h64 = i64::from(r.bottom) - i64::from(r.top);
    if w64 < 4 || h64 < 4 {
        return 1;
    }
    let lx64 = i64::from(r.left) - i64::from(ctx.mon_x);
    let ly64 = i64::from(r.top) - i64::from(ctx.mon_y);
    let mon_w64 = i64::from(ctx.mon_w);
    let mon_h64 = i64::from(ctx.mon_h);
    let ix0 = lx64.max(0);
    let iy0 = ly64.max(0);
    let ix1 = (lx64 + w64).min(mon_w64);
    let iy1 = (ly64 + h64).min(mon_h64);
    if ix1 - ix0 < 2 || iy1 - iy0 < 2 {
        return 1;
    }
    let lx = ix0 as i32;
    let ly = iy0 as i32;
    let w = (ix1 - ix0) as i32;
    let h = (iy1 - iy0) as i32;
    const GWL_STYLE: i32 = -16;
    const ES_PASSWORD: i32 = 0x0020;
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

extern "system" fn enum_top_level_with_children_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
    let ctx = unsafe { &mut *(lparam as *mut WinUiWalkCtx) };
    if ctx.nodes.len() >= ctx.max_nodes {
        ctx.truncated = true;
        return 0;
    }
    let prev_len = ctx.nodes.len();
    ctx.depth = 0;
    let cont = enum_win_ui_cb(hwnd, lparam);
    if cont == 0 {
        return 0;
    }
    if ctx.nodes.len() > prev_len && !ctx.truncated {
        ctx.depth = 1;
        unsafe {
            EnumChildWindows(hwnd, enum_win_ui_cb, lparam);
        }
        ctx.depth = 0;
    }
    if ctx.nodes.len() >= ctx.max_nodes {
        ctx.truncated = true;
        0
    } else {
        1
    }
}

pub fn inspect_ui_tree(
    monitor: &DesktopMonitorInfo,
    max_depth: u8,
    max_nodes: u16,
    clickable_only: bool,
) -> Result<(String, u32, u32, Vec<kuku_proto::UiNodeSummary>, bool), String> {
    enter_per_monitor_dpi_v2_thread();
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
        mon_w: monitor.width.max(1) as i32,
        mon_h: monitor.height.max(1) as i32,
        max_nodes: max_nodes.clamp(8, 256) as usize,
        clickable_only,
        focused_hwnd: if focused.is_null() { fg } else { focused },
        depth: 0,
        truncated: false,
        nodes: Vec::with_capacity(64),
    };
    if !fg.is_null() {
        let _ = enum_win_ui_cb(fg, (&mut ctx as *mut WinUiWalkCtx) as isize);
        if !ctx.nodes.is_empty() && max_depth > 0 {
            ctx.depth = 1;
            unsafe {
                EnumChildWindows(fg, enum_win_ui_cb, (&mut ctx as *mut WinUiWalkCtx) as isize);
            }
        }
    }
    if ctx.nodes.is_empty() {
        ctx.depth = 0;
        let walk_cb: extern "system" fn(*mut c_void, isize) -> i32 = if max_depth > 0 {
            enum_top_level_with_children_cb
        } else {
            enum_win_ui_cb
        };
        unsafe {
            EnumWindows(walk_cb, (&mut ctx as *mut WinUiWalkCtx) as isize);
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
    LAST_CAPTURE_EMBEDDED_CURSOR.store(false, Ordering::Release);
    if let Some(mc) = WIN_MONITOR_CACHE.get()
        && let Ok(mut g) = mc.lock()
    {
        *g = None;
    }
    if let Some(patch) = WIN_CURSOR_PATCH_CACHE.get()
        && let Ok(mut g) = patch.lock()
    {
        g.release_resources();
    }
    WIN_CAPTURE_RESET_EPOCH.fetch_add(1, Ordering::AcqRel);
    WIN_TOPOLOGY_EPOCH.fetch_add(1, Ordering::AcqRel);
    wake_all_win_vblank_workers(true);
    notify_win_frame_waiters();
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

const WIN_CCD_DPI_PERCENT_STEPS: [u32; 12] =
    [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdPathSourceInfo {
    adapter_low: u32,
    adapter_high: i32,
    id: u32,
    mode_info_idx: u32,
    status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdPathTargetInfo {
    adapter_low: u32,
    adapter_high: i32,
    id: u32,
    mode_info_idx: u32,
    output_technology: u32,
    rotation: u32,
    scaling: u32,
    refresh_num: u32,
    refresh_den: u32,
    scan_line_ordering: u32,
    target_available: i32,
    status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdPathInfo {
    source_info: WinCcdPathSourceInfo,
    target_info: WinCcdPathTargetInfo,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdModeInfo {
    info_type: u32,
    id: u32,
    adapter_low: u32,
    adapter_high: i32,
    payload: [u64; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdDeviceInfoHeader {
    info_type: i32,
    size: u32,
    adapter_low: u32,
    adapter_high: i32,
    id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WinCcdSourceDeviceName {
    header: WinCcdDeviceInfoHeader,
    view_gdi_device_name: [u16; 32],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdDpiScaleGet {
    header: WinCcdDeviceInfoHeader,
    min_scale_rel: i32,
    cur_scale_rel: i32,
    max_scale_rel: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinCcdDpiScaleSet {
    header: WinCcdDeviceInfoHeader,
    scale_rel: i32,
}

struct WinCcdMonitorDpiInfo {
    cur_percent: u32,
    min_rel: i32,
    cur_rel: i32,
    max_rel: i32,
    adapter_low: u32,
    adapter_high: i32,
    source_id: u32,
}

static WIN_SAVED_DPI_SCALES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, i32>>,
> = std::sync::OnceLock::new();

fn query_windows_monitor_dpi_scale(dev_key: &str) -> Option<WinCcdMonitorDpiInfo> {
    const QDC_ONLY_ACTIVE_PATHS: u32 = 0x0000_0002;
    const DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME: i32 = 1;
    const DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE: i32 = -3;

    unsafe {
        let mut num_paths = 0u32;
        let mut num_modes = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes) != 0
            || num_paths == 0
        {
            return None;
        }
        let mut paths = vec![WinCcdPathInfo::default(); num_paths as usize];
        let mut modes = vec![WinCcdModeInfo::default(); num_modes as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut num_paths,
            paths.as_mut_ptr().cast(),
            &mut num_modes,
            modes.as_mut_ptr().cast(),
            ptr::null_mut(),
        ) != 0
        {
            return None;
        }
        paths.truncate(num_paths as usize);
        for p in &paths {
            let mut src_name = WinCcdSourceDeviceName {
                header: WinCcdDeviceInfoHeader {
                    info_type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<WinCcdSourceDeviceName>() as u32,
                    adapter_low: p.source_info.adapter_low,
                    adapter_high: p.source_info.adapter_high,
                    id: p.source_info.id,
                },
                view_gdi_device_name: [0u16; 32],
            };
            if DisplayConfigGetDeviceInfo((&mut src_name as *mut WinCcdSourceDeviceName).cast()) != 0
            {
                continue;
            }
            let len = src_name
                .view_gdi_device_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(src_name.view_gdi_device_name.len());
            let name = String::from_utf16_lossy(&src_name.view_gdi_device_name[..len]);
            if !name.eq_ignore_ascii_case(dev_key) {
                continue;
            }
            let mut dpi_get = WinCcdDpiScaleGet {
                header: WinCcdDeviceInfoHeader {
                    info_type: DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE,
                    size: size_of::<WinCcdDpiScaleGet>() as u32,
                    adapter_low: p.source_info.adapter_low,
                    adapter_high: p.source_info.adapter_high,
                    id: p.source_info.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo((&mut dpi_get as *mut WinCcdDpiScaleGet).cast()) != 0 {
                return None;
            }
            let rec_idx = (-dpi_get.min_scale_rel).clamp(0, 11) as usize;
            let cur_idx = ((rec_idx as i32) + dpi_get.cur_scale_rel).clamp(0, 11) as usize;
            return Some(WinCcdMonitorDpiInfo {
                cur_percent: WIN_CCD_DPI_PERCENT_STEPS[cur_idx],
                min_rel: dpi_get.min_scale_rel,
                cur_rel: dpi_get.cur_scale_rel,
                max_rel: dpi_get.max_scale_rel,
                adapter_low: p.source_info.adapter_low,
                adapter_high: p.source_info.adapter_high,
                source_id: p.source_info.id,
            });
        }
    }
    None
}

fn set_windows_monitor_dpi_rel(info: &WinCcdMonitorDpiInfo, target_rel: i32) -> bool {
    const DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE: i32 = -4;
    let clamped = target_rel.clamp(info.min_rel, info.max_rel);
    let pkt = WinCcdDpiScaleSet {
        header: WinCcdDeviceInfoHeader {
            info_type: DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE,
            size: size_of::<WinCcdDpiScaleSet>() as u32,
            adapter_low: info.adapter_low,
            adapter_high: info.adapter_high,
            id: info.source_id,
        },
        scale_rel: clamped,
    };
    unsafe { DisplayConfigSetDeviceInfo((&pkt as *const WinCcdDpiScaleSet).cast()) == 0 }
}

fn apply_windows_monitor_hidpi_scale(
    dev_key: &str,
    width: u32,
    height: u32,
    enable_hi_dpi: bool,
    save_for_restore: bool,
) -> bool {
    let Some(info) = query_windows_monitor_dpi_scale(dev_key) else {
        return false;
    };
    if info.max_rel <= info.min_rel {
        return info.cur_percent > 100;
    }
    if save_for_restore {
        let lk = WIN_SAVED_DPI_SCALES
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        if let Ok(mut g) = lk.lock() {
            g.entry(dev_key.to_owned()).or_insert(info.cur_rel);
        }
    }
    let desired_rel = if enable_hi_dpi {
        let desired_pct: u32 = if width >= 3200 || height >= 1800 {
            200
        } else if width >= 1920 || height >= 1080 {
            150
        } else {
            125
        };
        let target_idx = WIN_CCD_DPI_PERCENT_STEPS
            .iter()
            .position(|&p| p >= desired_pct)
            .unwrap_or(2) as i32;
        let rec_idx = (-info.min_rel).clamp(0, 11);
        let candidate_rel = (target_idx - rec_idx).clamp(info.min_rel, info.max_rel);
        if candidate_rel <= info.min_rel && info.max_rel > info.min_rel {
            info.min_rel + 1
        } else {
            candidate_rel
        }
    } else {
        info.min_rel
    };
    if desired_rel != info.cur_rel {
        let _ = set_windows_monitor_dpi_rel(&info, desired_rel);
    }
    query_windows_monitor_dpi_scale(dev_key)
        .map(|fresh| fresh.cur_percent > 100)
        .unwrap_or(enable_hi_dpi)
}

fn restore_windows_monitor_dpi_scale(dev_key: &str) {
    let saved_rel = WIN_SAVED_DPI_SCALES
        .get()
        .and_then(|lk| lk.lock().ok())
        .and_then(|mut g| g.remove(dev_key));
    if let Some(rel) = saved_rel
        && let Some(info) = query_windows_monitor_dpi_scale(dev_key)
    {
        let _ = set_windows_monitor_dpi_rel(&info, rel);
    }
}

fn restore_all_windows_dpi_scales() {
    let drained: Vec<(String, i32)> = WIN_SAVED_DPI_SCALES
        .get()
        .and_then(|lk| lk.lock().ok())
        .map(|mut g| g.drain().collect())
        .unwrap_or_default();
    for (dev_key, rel) in drained {
        if let Some(info) = query_windows_monitor_dpi_scale(&dev_key) {
            let _ = set_windows_monitor_dpi_rel(&info, rel);
        }
    }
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
    let Some((sz_dev, dev_key)) = resolve_win_monitor_device(monitor) else {
        let cur = (monitor.width, monitor.height);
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
    };

    let dpi_info = query_windows_monitor_dpi_scale(&dev_key);
    let current_hi_dpi = dpi_info.as_ref().is_some_and(|d| d.cur_percent > 100);
    let supports_hi_dpi = dpi_info
        .as_ref()
        .is_some_and(|d| d.max_rel > d.min_rel)
        || current_hi_dpi;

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
    unique.sort_by_key(|a| std::cmp::Reverse(a.0 as u64 * a.1 as u64));
    let modes = unique
        .into_iter()
        .take(40)
        .map(|(w, h)| kuku_proto::DisplayResolutionOption {
            width: w,
            height: h,
            is_native: (w, h) == orig,
            has_hi_dpi: supports_hi_dpi && w >= 1280 && h >= 720,
            has_lo_dpi: true,
        })
        .collect();
    Ok(kuku_proto::DisplayModesSnapshot {
        current: cur,
        original: orig,
        modes,
        current_hi_dpi,
        supports_hi_dpi,
    })
}

static WIN_USER_DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

const ACTIVE_DISPLAY_OVERRIDE_MARKER: &str = "active_display_override.json";

fn sync_display_override_crash_marker(
    saved_map: &std::collections::HashMap<String, WinSavedDisplayMode>,
) {
    let Some(dir) = WIN_USER_DATA_DIR.get() else {
        return;
    };
    let marker_path = dir.join(ACTIVE_DISPLAY_OVERRIDE_MARKER);
    if saved_map.is_empty() {
        let _ = std::fs::remove_file(marker_path);
        return;
    }
    let keys: Vec<&str> = saved_map.keys().map(String::as_str).collect();
    if let Ok(bytes) = serde_json::to_vec(&keys) {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(marker_path, bytes);
    }
}

fn recover_crashed_display_overrides_from_marker(data_dir: &std::path::Path) {
    let vd_marker = data_dir.join(AUTO_VIRTUAL_DISPLAY_MARKER);
    if let Ok(vd_raw) = std::fs::read_to_string(&vd_marker) {
        let _ = std::fs::remove_file(&vd_marker);
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&vd_raw) {
            if let Some(prev_primary) = v.get("prev_primary").and_then(|x| x.as_str())
                && !prev_primary.trim().is_empty()
            {
                let _ = set_windows_primary_display_device(prev_primary);
            }
            if let Some(virt_dev) = v.get("virtual_device").and_then(|x| x.as_str())
                && !virt_dev.trim().is_empty()
            {
                let _ = detach_windows_virtual_output_by_name(virt_dev);
            }
        }
    }
    let marker_path = data_dir.join(ACTIVE_DISPLAY_OVERRIDE_MARKER);
    let Ok(raw) = std::fs::read_to_string(&marker_path) else {
        return;
    };
    let _ = std::fs::remove_file(&marker_path);
    let Ok(devs) = serde_json::from_str::<Vec<String>>(&raw) else {
        return;
    };
    let mut restored_any = false;
    unsafe {
        for dev in devs {
            if dev.trim().is_empty() {
                continue;
            }
            let dev_w = wide_z(&dev);
            // `lp_dev_mode = NULL, dwflags = 0` instructs win32k to snap the output directly back
            // to the user's untouched Windows Registry display mode!
            if ChangeDisplaySettingsExW(
                dev_w.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
            ) == 0
            {
                restored_any = true;
            }
        }
    }
    if restored_any {
        reset_win_capture_caches();
    }
}

unsafe fn restore_single_saved_display_mode(saved: &WinSavedDisplayMode) {
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;
    const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;

    unsafe {
        let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
            dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
            dmPelsWidth: saved.width,
            dmPelsHeight: saved.height,
            dmDisplayFrequency: saved.frequency,
            dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
            ),
            ..Default::default()
        };
        // Dynamic non-registry mode (`dwFlags = 0`, NEVER `CDS_UPDATEREGISTRY`) so power loss,
        // hard kill, or reboot never alters the user's permanent Windows Registry display mode.
        let mut rc = ChangeDisplaySettingsExW(
            saved.device_w.as_ptr(),
            &dm,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
        );
        if rc != 0 {
            dm.dmFields =
                windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(DM_PELSWIDTH | DM_PELSHEIGHT);
            rc = ChangeDisplaySettingsExW(
                saved.device_w.as_ptr(),
                &dm,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
            );
        }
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

pub fn set_monitor_display_resolution(
    monitor: &DesktopMonitorInfo,
    width: u32,
    height: u32,
    hi_dpi: Option<bool>,
    permanent: bool,
) -> Result<kuku_proto::AppliedDisplayResolution, String> {
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;
    const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;
    const ENUM_REGISTRY_MODE: u32 = 0xFFFF_FFFE;
    const CDS_UPDATEREGISTRY: u32 = 0x0000_0001;

    if monitor.id == super::ALL_MONITORS_TARGET_ID {
        return Err(
            "COMBINED_DESKTOP_FIXED_TOPOLOGY: display resolution cannot be changed on combined All Displays view"
                .into(),
        );
    }
    let (sz_dev, dev_key) = resolve_win_monitor_device(monitor)
        .ok_or_else(|| "找不到指定的 Windows 显示器句柄".to_owned())?;
    let saved_lock =
        WIN_SAVED_MODES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let persist_os = permanent && !monitor.is_virtual;

    if (width == 0 || height == 0) && hi_dpi.is_none() {
        restore_windows_monitor_dpi_scale(&dev_key);
        let saved_opt = saved_lock.lock().ok().and_then(|mut g| {
            let removed = g.remove(&dev_key);
            sync_display_override_crash_marker(&g);
            removed
        });
        unsafe {
            if let Some(saved) = saved_opt {
                if persist_os {
                    let mut dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                        dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                        dmPelsWidth: saved.width,
                        dmPelsHeight: saved.height,
                        dmDisplayFrequency: saved.frequency,
                        dmFields: windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                            DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
                        ),
                        ..Default::default()
                    };
                    if ChangeDisplaySettingsExW(
                        saved.device_w.as_ptr(),
                        &dm,
                        ptr::null_mut(),
                        CDS_UPDATEREGISTRY,
                        ptr::null_mut(),
                    ) != 0
                    {
                        dm.dmFields = windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                            DM_PELSWIDTH | DM_PELSHEIGHT,
                        );
                        if ChangeDisplaySettingsExW(
                            saved.device_w.as_ptr(),
                            &dm,
                            ptr::null_mut(),
                            CDS_UPDATEREGISTRY,
                            ptr::null_mut(),
                        ) != 0
                        {
                            restore_single_saved_display_mode(&saved);
                        }
                    }
                } else {
                    restore_single_saved_display_mode(&saved);
                }
                reset_win_capture_caches();
                let hi_now = query_windows_monitor_dpi_scale(&dev_key)
                    .is_some_and(|d| d.cur_percent > 100);
                return Ok(kuku_proto::AppliedDisplayResolution {
                    logical: (saved.width, saved.height),
                    pixel: (saved.width, saved.height),
                    hi_dpi: hi_now,
                });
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
        let hi_now =
            query_windows_monitor_dpi_scale(&dev_key).is_some_and(|d| d.cur_percent > 100);
        return Ok(kuku_proto::AppliedDisplayResolution {
            logical: (monitor.width, monitor.height),
            pixel: (monitor.width, monitor.height),
            hi_dpi: hi_now,
        });
    }

    // Pure live HiDPI DPI-scale toggle without changing pixel resolution:
    let mut cur_pels = (monitor.width.max(800), monitor.height.max(600));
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
            cur_pels = (dm.dmPelsWidth, dm.dmPelsHeight);
        }
    }
    if ((width == 0 || height == 0) || (width == cur_pels.0 && height == cur_pels.1))
        && let Some(explicit_hi) = hi_dpi
    {
        if persist_os
            && let Some(lk) = WIN_SAVED_DPI_SCALES.get()
            && let Ok(mut g) = lk.lock()
        {
            g.remove(&dev_key);
        }
        let hi_now = apply_windows_monitor_hidpi_scale(
            &dev_key,
            cur_pels.0,
            cur_pels.1,
            explicit_hi,
            !monitor.is_virtual && !persist_os,
        );
        if persist_os && let Ok(mut guard) = saved_lock.lock() {
            guard.remove(&dev_key);
            sync_display_override_crash_marker(&guard);
        }
        reset_win_capture_caches();
        return Ok(kuku_proto::AppliedDisplayResolution {
            logical: cur_pels,
            pixel: cur_pels,
            hi_dpi: hi_now,
        });
    }

    // Save current native/registry baseline mode before first temporary resolution change (`!persist_os`)
    let mut newly_saved = false;
    if !persist_os
        && !monitor.is_virtual
        && let Ok(mut guard) = saved_lock.lock()
        && !guard.contains_key(&dev_key)
    {
        unsafe {
            let mut cur_dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                ..Default::default()
            };
            let got_cur = windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                windows::core::PCWSTR(sz_dev.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
                &mut cur_dm,
            )
            .as_bool()
                && cur_dm.dmPelsWidth >= 320
                && cur_dm.dmPelsHeight >= 240;
            let mut reg_dm = windows::Win32::Graphics::Gdi::DEVMODEW {
                dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
                ..Default::default()
            };
            let got_reg = windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                windows::core::PCWSTR(sz_dev.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(ENUM_REGISTRY_MODE),
                &mut reg_dm,
            )
            .as_bool()
                && reg_dm.dmPelsWidth >= 320
                && reg_dm.dmPelsHeight >= 240;
            let base_dm = if got_cur {
                Some(cur_dm)
            } else if got_reg {
                Some(reg_dm)
            } else {
                None
            };
            if let Some(dm) = base_dm {
                guard.insert(
                    dev_key.clone(),
                    WinSavedDisplayMode {
                        device_w: sz_dev,
                        width: dm.dmPelsWidth,
                        height: dm.dmPelsHeight,
                        frequency: dm.dmDisplayFrequency.max(60),
                    },
                );
                sync_display_override_crash_marker(&guard);
                newly_saved = true;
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

        // Temporary changes use `dwflags = 0` (session-only, never touching Windows Registry);
        // explicit permanent changes (`persist_os == true`) use `CDS_UPDATEREGISTRY` (with `0`
        // fallback) and clear `WIN_SAVED_MODES` so disconnecting will NOT revert the resolution.
        let primary_flags = if persist_os { CDS_UPDATEREGISTRY } else { 0 };
        let mut rc = ChangeDisplaySettingsExW(
            sz_dev.as_ptr(),
            &target_dm,
            ptr::null_mut(),
            primary_flags,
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
                primary_flags,
                ptr::null_mut(),
            );
        }
        if rc != 0 && persist_os {
            // Fallback to live mode switch if Registry write is restricted in the current session
            target_dm.dmFields = windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(fields);
            rc = ChangeDisplaySettingsExW(
                sz_dev.as_ptr(),
                &target_dm,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
            );
            if rc != 0 && best_hz >= 50 {
                target_dm.dmFields = windows::Win32::Graphics::Gdi::DEVMODE_FIELD_FLAGS(
                    DM_PELSWIDTH | DM_PELSHEIGHT,
                );
                rc = ChangeDisplaySettingsExW(
                    sz_dev.as_ptr(),
                    &target_dm,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                );
            }
        }
        if rc != 0 {
            if newly_saved && let Ok(mut guard) = saved_lock.lock() {
                guard.remove(&dev_key);
                sync_display_override_crash_marker(&guard);
            }
            return Err(format!(
                "Windows 显示器不支持切换至 {chosen_w}×{chosen_h} (代码 {rc})"
            ));
        }
    }
    if persist_os {
        if let Ok(mut guard) = saved_lock.lock() {
            guard.remove(&dev_key);
            sync_display_override_crash_marker(&guard);
        }
        if let Some(lk) = WIN_SAVED_DPI_SCALES.get()
            && let Ok(mut g) = lk.lock()
        {
            g.remove(&dev_key);
        }
    }
    let hi_now = if let Some(explicit_hi) = hi_dpi {
        apply_windows_monitor_hidpi_scale(
            &dev_key,
            chosen_w,
            chosen_h,
            explicit_hi,
            !monitor.is_virtual && !persist_os,
        )
    } else {
        query_windows_monitor_dpi_scale(&dev_key).is_some_and(|d| d.cur_percent > 100)
    };
    reset_win_capture_caches();
    Ok(kuku_proto::AppliedDisplayResolution {
        logical: (chosen_w, chosen_h),
        pixel: (chosen_w, chosen_h),
        hi_dpi: hi_now,
    })
}

pub fn restore_all_display_resolutions() {
    let _ = set_host_cursor_hidden("all", false);
    restore_all_windows_dpi_scales();
    restore_auto_virtual_display_if_active();
    let _ = remove_virtual_display("all");
    let Some(lock) = WIN_SAVED_MODES.get() else {
        if let Some(dir) = WIN_USER_DATA_DIR.get() {
            let _ = std::fs::remove_file(dir.join(ACTIVE_DISPLAY_OVERRIDE_MARKER));
        }
        return;
    };
    let drained: Vec<(String, WinSavedDisplayMode)> = match lock.lock() {
        Ok(mut g) => {
            let items: Vec<_> = g.drain().collect();
            sync_display_override_crash_marker(&g);
            items
        }
        Err(_) => return,
    };
    if drained.is_empty() {
        return;
    }
    unsafe {
        for (_, saved) in drained {
            restore_single_saved_display_mode(&saved);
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

unsafe extern "system" fn win_console_ctrl_cleanup_handler(ctrl_type: u32) -> i32 {
    // `CTRL_C_EVENT (0)`, `CTRL_BREAK_EVENT (1)`, `CTRL_CLOSE_EVENT (2)`,
    // `CTRL_LOGOFF_EVENT (5)`, `CTRL_SHUTDOWN_EVENT (6)`
    if matches!(ctrl_type, 0 | 1 | 2 | 5 | 6) {
        let _ = set_host_cursor_hidden("all", false);
        set_privacy_blackout(false);
        restore_all_display_resolutions();
        release_all_modifiers();
    }
    0
}

const WIN_ACTIVE_SESSION_FLAG_PATH: &str = r"C:\ProgramData\KuKuRemote\SystemHost\active_session.flag";

static WIN_HIGH_RES_TIMER_LOCK: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Dynamically acquires or releases the 1ms OS timer quantum (`timeBeginPeriod(1)` /
/// `timeEndPeriod(1)`), `ABOVE_NORMAL_PRIORITY_CLASS`, and Windows 11 `ProcessPowerThrottling`
/// execution-speed exemption so idle / controller-only processes keep default EcoQoS and deep CPU
/// C-states (15.625ms ticks) while active 60–144fps DXGI host screen capture runs unthrottled.
fn set_win_high_res_timer_active(active: bool) {
    if cfg!(test) {
        return;
    }
    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
    let Ok(mut guard) = WIN_HIGH_RES_TIMER_LOCK.lock() else {
        return;
    };
    if *guard == active {
        return;
    }
    *guard = active;
    unsafe {
        let cur_proc = GetCurrentProcess();
        if active {
            let _ = timeBeginPeriod(1);
            let _ = SetPriorityClass(cur_proc, ABOVE_NORMAL_PRIORITY_CLASS);
        } else {
            let _ = timeEndPeriod(1);
            let _ = SetPriorityClass(cur_proc, NORMAL_PRIORITY_CLASS);
        }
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
                    control_mask: if active {
                        PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                    } else {
                        0
                    },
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
}

pub fn has_active_remote_session_flag() -> bool {
    WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire)
        || std::path::Path::new(WIN_ACTIVE_SESSION_FLAG_PATH).exists()
}

/// Excludes a local UI window (e.g. `host-guard-banner`) from DXGI Desktop Duplication / WGC
/// capture on Windows 10 2004+ (`WDA_EXCLUDEFROMCAPTURE = 0x11`) so the security banner stays
/// visible on the physical monitor without covering the remote desktop stream or self-dirtying
/// DWM every second. Reverts to `WDA_NONE (0)` on RDP or pre-2004 drivers so it never renders black.
pub fn exclude_hwnd_from_capture(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = hwnd_raw as *mut c_void;
    unsafe {
        const SM_REMOTESESSION: i32 = 0x1000;
        const WDA_NONE: u32 = 0x0000_0000;
        const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
        if GetSystemMetrics(SM_REMOTESESSION) != 0 {
            return false;
        }
        let ok = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0;
        let mut verified: u32 = 0;
        if ok
            && GetWindowDisplayAffinity(hwnd, &mut verified) != 0
            && verified == WDA_EXCLUDEFROMCAPTURE
        {
            true
        } else {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
            false
        }
    }
}

/// Lightweight DPI setup for background `SYSTEM` helper/worker processes without probing
/// `GetDC(NULL)` on `Default`, spawning `netsh` firewall checks, or holding `timeBeginPeriod(1)` while idle.
pub fn init_worker_dpi_and_timer() {
    unsafe {
        let user32 = wide_z("user32.dll");
        let hmod = GetModuleHandleW(user32.as_ptr());
        if !hmod.is_null() {
            let proc = GetProcAddress(hmod, c"SetProcessDpiAwarenessContext".as_ptr());
            if !proc.is_null() {
                let set_ctx: unsafe extern "system" fn(isize) -> i32 =
                    std::mem::transmute(proc);
                if set_ctx(-4) != 0 || set_ctx(-3) != 0 {
                    enter_per_monitor_dpi_v2_thread();
                    return;
                }
            }
        }
        let _ = SetProcessDPIAware();
    }
    enter_per_monitor_dpi_v2_thread();
}

pub fn init_process_dpi_awareness() {
    static CTRL_HANDLER_REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    let _ = CTRL_HANDLER_REGISTERED.get_or_init(|| unsafe {
        let _ = SetConsoleCtrlHandler(Some(win_console_ctrl_cleanup_handler), 1);
    });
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
static WIN_POWER_WORKER: std::sync::OnceLock<
    std::sync::Arc<(std::sync::Mutex<u32>, std::sync::Condvar)>,
> = std::sync::OnceLock::new();
static WIN_SINGLE_INSTANCE_MUTEX: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn wake_sleeping_windows_display() {
    if cfg!(test) {
        return;
    }
    const HWND_BROADCAST: *mut c_void = 0xFFFF as *mut c_void;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const SC_MONITORPOWER: usize = 0xF170;
    unsafe {
        // Power on DPMS-sleeping monitors (`lparam = -1`) without blocking if any top-level HWND is hung.
        let _ = SendNotifyMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, -1);
        if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) && !is_secure_desktop_active_cached()
        {
            // Zero-delta relative mouse pulse wakes Windows 10/11 Modern Standby / DPMS display pipeline
            // without shifting the cursor by even 1 pixel.
            let pulse = INPUT {
                r#type: INPUT_MOUSE,
                u: INPUT_UNION {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouse_data: 0,
                        dw_flags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            };
            let _ = SendInput(1, &pulse, size_of::<INPUT>() as i32);
        }
    }
}

/// Applies Win32 `SetThreadExecutionState` on a dedicated immortal OS thread (`kuku-win-power`).
///
/// NOTE: `SetThreadExecutionState` is strictly per-thread in Win32 — calling it from short-lived
/// Tokio/IPC worker threads causes Windows to drop `ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED` as
/// soon as that worker thread exits, allowing background hosts to enter DPMS display sleep and
/// freeze DXGI duplication!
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
    let has_ctrl = active_controllers > 0;
    let prev_ctrl = WIN_HAS_REMOTE_CONTROLLER.swap(has_ctrl, Ordering::AcqRel);
    if has_ctrl {
        set_win_high_res_timer_active(true);
    } else if !any_win_vblank_slot_active(win_monotonic_ms()) {
        set_win_high_res_timer_active(false);
    }
    if has_ctrl != prev_ctrl && !cfg!(test) {
        let flag_path = std::path::Path::new(WIN_ACTIVE_SESSION_FLAG_PATH);
        if has_ctrl {
            if let Some(parent) = flag_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(flag_path, b"1");
        } else {
            let _ = std::fs::remove_file(flag_path);
        }
    }
    if active_controllers == 0 && WIN_AUTO_VIRTUAL_DISPLAY_ACTIVE.load(Ordering::Acquire) {
        std::thread::spawn(|| {
            restore_auto_virtual_display_if_active();
        });
    }
    let prev = WIN_POWER_MASK.swap(desired, std::sync::atomic::Ordering::AcqRel);
    if cfg!(test) {
        return;
    }
    let need_display_wake =
        (desired & ES_DISPLAY_REQUIRED) != 0 && (prev & ES_DISPLAY_REQUIRED) == 0;
    let pair = WIN_POWER_WORKER.get_or_init(|| {
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(desired),
            std::sync::Condvar::new(),
        ));
        let worker_shared = std::sync::Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("kuku-win-power".into())
            .spawn(move || {
                #[repr(C)]
                struct ReasonContextRaw {
                    version: u32,
                    flags: u32,
                    simple_reason_string: *const u16,
                }
                type PowerCreateReqFn = unsafe extern "system" fn(*const ReasonContextRaw) -> *mut c_void;
                type PowerReqOpFn = unsafe extern "system" fn(*mut c_void, i32) -> i32;
                const POWER_REQUEST_CONTEXT_VERSION: u32 = 0;
                const POWER_REQUEST_CONTEXT_SIMPLE_STRING: u32 = 0x0000_0001;
                const POWER_REQUEST_DISPLAY_REQUIRED: i32 = 0;
                const POWER_REQUEST_SYSTEM_REQUIRED: i32 = 1;

                let (pwr_req, set_req_fn, clear_req_fn): (
                    *mut c_void,
                    Option<PowerReqOpFn>,
                    Option<PowerReqOpFn>,
                ) = unsafe {
                    let k32 = wide_z("kernel32.dll");
                    let hk32 = GetModuleHandleW(k32.as_ptr());
                    if !hk32.is_null() {
                        let p_create = GetProcAddress(hk32, c"PowerCreateRequest".as_ptr());
                        let p_set = GetProcAddress(hk32, c"PowerSetRequest".as_ptr());
                        let p_clear = GetProcAddress(hk32, c"PowerClearRequest".as_ptr());
                        if !p_create.is_null() && !p_set.is_null() && !p_clear.is_null() {
                            let create_fn: PowerCreateReqFn = std::mem::transmute(p_create);
                            let set_fn: PowerReqOpFn = std::mem::transmute(p_set);
                            let clear_fn: PowerReqOpFn = std::mem::transmute(p_clear);
                            let reason = wide_z("KuKu Remote active remote control session");
                            let ctx = ReasonContextRaw {
                                version: POWER_REQUEST_CONTEXT_VERSION,
                                flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                                simple_reason_string: reason.as_ptr(),
                            };
                            let h = create_fn(&ctx);
                            if !h.is_null() && h as isize != -1 {
                                (h, Some(set_fn), Some(clear_fn))
                            } else {
                                (ptr::null_mut(), None, None)
                            }
                        } else {
                            (ptr::null_mut(), None, None)
                        }
                    } else {
                        (ptr::null_mut(), None, None)
                    }
                };
                let mut req_sys_held = false;
                let mut req_disp_held = false;
                let mut applied: u32 = 0;
                loop {
                    let next_mask = {
                        let guard = worker_shared
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if *guard != applied {
                            *guard
                        } else {
                            let wait_dur = if (applied & (ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED))
                                != 0
                            {
                                std::time::Duration::from_secs(45)
                            } else {
                                std::time::Duration::from_secs(3600)
                            };
                            let (ng, _) = worker_shared
                                .1
                                .wait_timeout(guard, wait_dur)
                                .unwrap_or_else(|e| e.into_inner());
                            *ng
                        }
                    };
                    applied = next_mask;
                    unsafe {
                        let _ = SetThreadExecutionState(applied);
                        if !pwr_req.is_null()
                            && let (Some(set_fn), Some(clear_fn)) = (set_req_fn, clear_req_fn)
                        {
                            let want_sys = (applied & ES_SYSTEM_REQUIRED) != 0;
                            let want_disp = (applied & ES_DISPLAY_REQUIRED) != 0;
                            if want_sys && !req_sys_held {
                                req_sys_held = set_fn(pwr_req, POWER_REQUEST_SYSTEM_REQUIRED) != 0;
                            } else if !want_sys && req_sys_held {
                                let _ = clear_fn(pwr_req, POWER_REQUEST_SYSTEM_REQUIRED);
                                req_sys_held = false;
                            }
                            if want_disp && !req_disp_held {
                                req_disp_held = set_fn(pwr_req, POWER_REQUEST_DISPLAY_REQUIRED) != 0;
                            } else if !want_disp && req_disp_held {
                                let _ = clear_fn(pwr_req, POWER_REQUEST_DISPLAY_REQUIRED);
                                req_disp_held = false;
                            }
                        }
                    }
                }
            });
        shared
    });
    if prev != desired
        && let Ok(mut g) = pair.0.lock()
    {
        *g = desired;
        pair.1.notify_all();
    }
    if need_display_wake {
        wake_sleeping_windows_display();
        wake_capture(WIN_TARGET_CAPTURE_FPS.load(Ordering::Relaxed));
    }
}

pub fn try_acquire_single_instance_or_signal_existing(
    data_dir: &std::path::Path,
    allow_multi: bool,
) -> bool {
    let _ = WIN_USER_DATA_DIR.get_or_init(|| data_dir.to_path_buf());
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
                let _ = std::fs::remove_file(
                    data_dir
                        .join("crash_guard")
                        .join(format!("active_{old_pid}.json")),
                );
                // Never pass /T when terminating an older/leftover PID: during `--ota-relaunch`,
                // `old_pid` may be this child's parent/ancestor and `/T` would kill `self`.
                let _ = std::process::Command::new("taskkill")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/F", "/PID", &old_pid.to_string()])
                    .output();
                std::thread::sleep(std::time::Duration::from_millis(250));
            } else {
                let cur_active_name = format!("active_{}.json", std::process::id());
                if let Ok(entries) = std::fs::read_dir(data_dir.join("crash_guard")) {
                    for entry in entries.flatten() {
                        if let Some(fname) = entry.file_name().to_str()
                            && fname.starts_with("active_")
                            && fname.ends_with(".json")
                            && fname != cur_active_name
                        {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
                let protected_pids = crate::win_service::uac_protected_pids();
                let mut tk_args = vec![
                    "/F".to_owned(),
                    "/FI".to_owned(),
                    format!("PID ne {}", std::process::id()),
                    "/FI".to_owned(),
                    "SERVICES eq N/A".to_owned(),
                    "/FI".to_owned(),
                    "USERNAME ne SYSTEM".to_owned(),
                ];
                for hp in protected_pids {
                    if hp > 0 && hp != std::process::id() {
                        tk_args.push("/FI".to_owned());
                        tk_args.push(format!("PID ne {hp}"));
                    }
                }
                tk_args.push("/IM".to_owned());
                tk_args.push("kuku-remote-app.exe".to_owned());
                let _ = std::process::Command::new("taskkill")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(&tk_args)
                    .output();
                std::thread::sleep(std::time::Duration::from_millis(250));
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
            recover_crashed_display_overrides_from_marker(data_dir);
            write_meta();
            return true;
        }
        WIN_SINGLE_INSTANCE_MUTEX
            .store(h as usize, std::sync::atomic::Ordering::SeqCst);
        recover_crashed_display_overrides_from_marker(data_dir);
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

struct IconInfoGuard(ICONINFO);
impl Drop for IconInfoGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.0.hbm_mask.is_null() {
                let _ = DeleteObject(self.0.hbm_mask);
            }
            if !self.0.hbm_color.is_null() {
                let _ = DeleteObject(self.0.hbm_color);
            }
        }
    }
}

fn inspect_custom_cursor_win32(
    h_cursor: *mut c_void,
) -> Option<(CursorShapeKind, i32, i32)> {
    if h_cursor.is_null() {
        return None;
    }
    unsafe {
        let mut ii: ICONINFO = zeroed();
        if GetIconInfo(h_cursor, &mut ii) == 0 {
            return None;
        }
        let guard = IconInfoGuard(ii);
        let screen_dc = GetDC(ptr::null_mut());
        if screen_dc.is_null() {
            return None;
        }

        let read_topdown_u32 = |hbm: *mut c_void, w: i32, h: i32| -> Option<Vec<u32>> {
            if hbm.is_null() || w <= 0 || h <= 0 || w > 128 || h > 256 {
                return None;
            }
            let mut bmi = BITMAPINFO {
                bmi_header: BITMAPINFOHEADER {
                    bi_size: size_of::<BITMAPINFOHEADER>() as u32,
                    bi_width: w,
                    bi_height: -h,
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
            let mut px = vec![0u32; (w as usize) * (h as usize)];
            let ok = GetDIBits(
                screen_dc,
                hbm,
                0,
                h as u32,
                px.as_mut_ptr().cast(),
                &mut bmi,
                0,
            );
            (ok > 0).then_some(px)
        };

        let parsed: Option<(i32, i32, Vec<bool>)> = if !guard.0.hbm_color.is_null() {
            let mut bm: BITMAP = zeroed();
            if GetObjectW(
                guard.0.hbm_color,
                size_of::<BITMAP>() as i32,
                (&mut bm as *mut BITMAP).cast(),
            ) > 0
            {
                let w = bm.bm_width;
                let h = bm.bm_height.abs();
                if let Some(color_px) = read_topdown_u32(guard.0.hbm_color, w, h) {
                    let has_alpha = color_px.iter().any(|&p| (p >> 24) != 0);
                    let vis = if has_alpha {
                        color_px.iter().map(|&p| (p >> 24) >= 24).collect()
                    } else if let Some(mask_px) = read_topdown_u32(guard.0.hbm_mask, w, h) {
                        color_px
                            .iter()
                            .zip(mask_px.iter())
                            .map(|(&c, &m)| (m & 0x00FF_FFFF) == 0 || (c & 0x00FF_FFFF) != 0)
                            .collect()
                    } else {
                        color_px.iter().map(|&c| (c & 0x00FF_FFFF) != 0).collect()
                    };
                    Some((w, h, vis))
                } else {
                    None
                }
            } else {
                None
            }
        } else if !guard.0.hbm_mask.is_null() {
            let mut bm: BITMAP = zeroed();
            if GetObjectW(
                guard.0.hbm_mask,
                size_of::<BITMAP>() as i32,
                (&mut bm as *mut BITMAP).cast(),
            ) > 0
            {
                let w = bm.bm_width;
                let total_h = bm.bm_height.abs();
                let h = total_h / 2;
                if h >= 1
                    && let Some(stacked) = read_topdown_u32(guard.0.hbm_mask, w, h * 2)
                {
                    let plane_len = (w as usize) * (h as usize);
                    let (and_plane, xor_plane) = stacked.split_at(plane_len);
                    let vis = and_plane
                        .iter()
                        .zip(xor_plane.iter())
                        .map(|(&a, &x)| (a & 0x00FF_FFFF) == 0 || (x & 0x00FF_FFFF) != 0)
                        .collect();
                    Some((w, h, vis))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let _ = ReleaseDC(ptr::null_mut(), screen_dc);

        let (w, h, vis) = parsed?;
        let (hx, hy) = if guard.0.f_icon != 0 {
            (w / 2, h / 2)
        } else {
            (guard.0.x_hotspot as i32, guard.0.y_hotspot as i32)
        };
        let shape = super::classify_custom_cursor_mask(w, h, hx, hy, &vis);
        Some((shape, hx, hy))
    }
}

fn cursor_hotspot_and_dims_win32(h_cursor: *mut c_void) -> (i32, i32, i32, i32) {
    if h_cursor.is_null() {
        return (0, 0, 0, 0);
    }
    unsafe {
        let mut ii: ICONINFO = zeroed();
        if GetIconInfo(h_cursor, &mut ii) == 0 {
            return (0, 0, 0, 0);
        }
        let guard = IconInfoGuard(ii);
        let mut cur_w = 0i32;
        let mut cur_h = 0i32;
        if !guard.0.hbm_color.is_null() {
            let mut bm: BITMAP = zeroed();
            if GetObjectW(
                guard.0.hbm_color,
                size_of::<BITMAP>() as i32,
                (&mut bm as *mut BITMAP).cast(),
            ) > 0
            {
                cur_w = bm.bm_width.max(0);
                cur_h = bm.bm_height.abs();
            }
        } else if !guard.0.hbm_mask.is_null() {
            let mut bm: BITMAP = zeroed();
            if GetObjectW(
                guard.0.hbm_mask,
                size_of::<BITMAP>() as i32,
                (&mut bm as *mut BITMAP).cast(),
            ) > 0
            {
                cur_w = bm.bm_width.max(0);
                cur_h = (bm.bm_height.abs() / 2).max(0);
            }
        }
        let (hx, hy) = if guard.0.f_icon != 0 && cur_w > 0 && cur_h > 0 {
            (cur_w / 2, cur_h / 2)
        } else {
            (guard.0.x_hotspot as i32, guard.0.y_hotspot as i32)
        };
        (hx, hy, cur_w, cur_h)
    }
}

fn cursor_hotspot_win32(h_cursor: *mut c_void) -> (i32, i32) {
    let (hx, hy, _, _) = cursor_hotspot_and_dims_win32(h_cursor);
    (hx, hy)
}

fn current_windows_exe_clean() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
    let raw = resolved.to_string_lossy().into_owned();
    Some(raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned())
}

fn is_process_elevated_win32() -> bool {
    static ELEVATED_CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ELEVATED_CACHE.get_or_init(|| {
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
    })
}

static WIN_LAST_DESKTOP_NAME: std::sync::OnceLock<std::sync::Mutex<String>> =
    std::sync::OnceLock::new();
static IS_SYSTEM_DESKTOP_WORKER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_INPUT_WAS_SECURE_DESKTOP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn mark_system_desktop_worker_mode() {
    IS_SYSTEM_DESKTOP_WORKER.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn is_process_elevated() -> bool {
    is_process_elevated_win32()
}

pub fn is_secure_desktop_active() -> bool {
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
    let active = unsafe {
        let h = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP | DESKTOP_READOBJECTS);
        if h.is_null() {
            true
        } else {
            let name = query_desktop_name_win32(h).unwrap_or_default();
            let _ = CloseDesktop(h);
            !name.is_empty() && !name.eq_ignore_ascii_case("Default")
        }
    };
    WIN_SECURE_DESK_CACHE_VAL.store(active, Ordering::Release);
    WIN_SECURE_DESK_CACHE_MS.store(win_monotonic_ms().max(1), Ordering::Release);
    active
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
    enter_per_monitor_dpi_v2_thread();
    let live = enumerate_sorted_monitors_win32();
    if req_mon.id == super::ALL_MONITORS_TARGET_ID
        && let Some(vb) = super::compute_virtual_desktop_bounds(&live)
    {
        return vb;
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

static UAC_DWM_ANCHOR_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

extern "system" fn uac_dwm_anchor_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const WM_NCHITTEST: u32 = 0x0084;
    const HTTRANSPARENT: isize = -1;
    const MA_NOACTIVATE: isize = 3;
    match msg {
        WM_NCHITTEST => return HTTRANSPARENT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE,
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Ensures a `1x1` click-through, non-activating (`alpha = 1`) layered tool window exists on the
/// worker process's bound desktop (`WinSta0\Winlogon`) once capture becomes active so DWM keeps
/// compositing the desktop surface and `IDXGIOutputDuplication` avoids exclusive-scanout resets.
fn ensure_uac_dwm_composition_anchor_window() {
    if cfg!(test) {
        return;
    }
    if UAC_DWM_ANCHOR_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuku-uac-dwm".into())
        .spawn(|| {
            let _ = bind_fresh_thread_to_active_input_desktop();
            unsafe {
                const WS_POPUP: u32 = 0x8000_0000;
                const WS_EX_TOPMOST: u32 = 0x0000_0008;
                const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
                const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
                const WS_EX_LAYERED: u32 = 0x0008_0000;
                const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
                const LWA_ALPHA: u32 = 0x0000_0002;
                const SW_SHOWNOACTIVATE: i32 = 4;

                let h_inst = GetModuleHandleW(ptr::null());
                let class_name: Vec<u16> = "KuKuUacDwmAnchorWnd\0".encode_utf16().collect();
                let title: Vec<u16> = "KuKuUacDwmAnchor\0".encode_utf16().collect();
                let wc = WNDCLASSEXW {
                    cb_size: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: uac_dwm_anchor_wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: h_inst,
                    h_icon: ptr::null_mut(),
                    h_cursor: ptr::null_mut(),
                    hbr_background: ptr::null_mut(),
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: class_name.as_ptr(),
                    h_icon_sm: ptr::null_mut(),
                };
                let _ = RegisterClassExW(&wc);
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    h_inst,
                    ptr::null_mut(),
                );
                if hwnd.is_null() {
                    UAC_DWM_ANCHOR_STARTED.store(false, Ordering::Release);
                    return;
                }
                let _ = SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let mut msg: WINMSG = zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(hwnd);
            }
        });
}

pub struct UacBoundCaptureState {
    dxgi: Option<WinDxgiDuplicator>,
    next_dxgi_retry_at: Option<std::time::Instant>,
    dxgi_emitted_any: bool,
    last_want_cursor: bool,
    last_out_hash: u64,
    has_out_hash: bool,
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
            next_dxgi_retry_at: None,
            dxgi_emitted_any: false,
            last_want_cursor: false,
            last_out_hash: 0,
            has_out_hash: false,
            gdi: WinGdiCaptureCache::empty(),
        }
    }

    pub fn capture(
        &mut self,
        req_mon: &DesktopMonitorInfo,
        want_cursor: bool,
        force_full: bool,
    ) -> UacHelperCaptureOutcome {
        ensure_uac_dwm_composition_anchor_window();
        let _ = sync_calling_thread_to_input_desktop();
        let mon = resolve_live_monitor_on_current_desktop(req_mon);
        let is_all_monitors = mon.id == super::ALL_MONITORS_TARGET_ID;
        let w = mon.width.clamp(320, if is_all_monitors { 15_360 } else { 7680 }) as i32;
        let h = mon.height.clamp(240, if is_all_monitors { 8640 } else { 4320 }) as i32;
        if want_cursor != self.last_want_cursor {
            self.last_want_cursor = want_cursor;
            self.has_out_hash = false;
        }
        let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
        let max_h = if is_all_monitors {
            let (cw, ch) =
                super::compute_all_monitors_canvas_dims(w as u32, h as u32, raw_max_h);
            cw.min(ch)
        } else if h > 1440 || w > 2560 {
            if raw_max_h > 0 {
                raw_max_h.min(1440)
            } else {
                1080
            }
        } else {
            raw_max_h
        };

        // 1. Primary path inside `WinSta0\Winlogon`: DXGI `IDXGIOutputDuplication` captures the
        //    DWM-composited desktop output (including Windows 10/11 XAML / DirectComposition
        //    `Credential Dialog Xaml Host` UAC & Windows Hello dialogs). On `DXGI_ERROR_ACCESS_LOST`
        //    during desktop switch transitions, back off for 220ms before rebuilding `DuplicateOutput`
        //    while seamlessly serving `BitBlt(SRCCOPY | CAPTUREBLT)` frames in the meantime.
        let now = std::time::Instant::now();
        let dxgi_allowed = !is_all_monitors
            && (self.dxgi.is_some()
                || self.next_dxgi_retry_at.is_none_or(|dl| now >= dl));
        if dxgi_allowed {
            let needs_init = match self.dxgi.as_ref() {
                Some(d) => !d.matches_monitor(&mon),
                None => true,
            };
            if needs_init {
                self.dxgi_emitted_any = false;
                self.dxgi = WinDxgiDuplicator::try_create(&mon, true);
                if self.dxgi.is_none() {
                    self.next_dxgi_retry_at =
                        Some(now + std::time::Duration::from_millis(220));
                } else {
                    self.next_dxgi_retry_at = None;
                }
            }
            if let Some(ref mut dup) = self.dxgi {
                let wait_ms = if !self.dxgi_emitted_any || force_full {
                    14
                } else {
                    6
                };
                let (outcome, loss, _) = dup.capture_rgba(&mon, want_cursor, wait_ms, false);
                if loss != DxgiLossReason::None {
                    self.dxgi = None;
                    self.dxgi_emitted_any = false;
                    self.next_dxgi_retry_at =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(220));
                } else {
                    match outcome {
                        DxgiCaptureOutcome::Frame(fw, fh, rgba) => {
                            self.dxgi_emitted_any = true;
                            let hash = super::fast_hash_frame_u64(&rgba);
                            if !force_full && self.has_out_hash && self.last_out_hash == hash {
                                return UacHelperCaptureOutcome::Unchanged;
                            }
                            self.last_out_hash = hash;
                            self.has_out_hash = true;
                            return UacHelperCaptureOutcome::Frame(fw, fh, rgba);
                        }
                        DxgiCaptureOutcome::Unchanged => {
                            if self.dxgi_emitted_any && !force_full && self.has_out_hash {
                                return UacHelperCaptureOutcome::Unchanged;
                            }
                        }
                        DxgiCaptureOutcome::FallbackGdi => {}
                    }
                }
            }
        }

        // 2. Instant Frame-1 seed & `DXGI_ERROR_ACCESS_LOST` rebuild-window fallback:
        //    GDI `BitBlt(SRCCOPY | CAPTUREBLT)` captures layered surfaces on `WinSta0\Winlogon`.
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if !screen_dc.is_null() {
                let surface_ok = self.gdi.ensure_surface(screen_dc, w, h);
                let blt_ok = if surface_ok {
                    BitBlt(
                        self.gdi.mem_dc,
                        0,
                        0,
                        w,
                        h,
                        screen_dc,
                        mon.origin_x,
                        mon.origin_y,
                        SRCCOPY | CAPTUREBLT,
                    ) != 0
                } else {
                    false
                };
                ReleaseDC(ptr::null_mut(), screen_dc);
                if blt_ok {
                    if want_cursor {
                        draw_cursor_on_hdc(self.gdi.mem_dc, mon.origin_x, mon.origin_y, w, h);
                    }
                    let total = (w as usize) * (h as usize) * 4;
                    let src = std::slice::from_raw_parts(self.gdi.bits as *const u8, total);
                    let hash = super::fast_hash_frame_u64(src);
                    if !force_full && self.has_out_hash && self.last_out_hash == hash {
                        return UacHelperCaptureOutcome::Unchanged;
                    }
                    self.last_out_hash = hash;
                    self.has_out_hash = true;
                    if let Some((out_w, out_h, rgba)) = read_d3d11_mapped_to_rgba(
                        self.gdi.bits as *const u8,
                        (w as usize) * 4,
                        w as u32,
                        h as u32,
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        max_h,
                    ) {
                        return UacHelperCaptureOutcome::Frame(out_w, out_h, rgba);
                    }
                    let mut rgba = vec![255u8; total];
                    super::bgra_to_rgba_u32(src, &mut rgba);
                    return UacHelperCaptureOutcome::Frame(w as u32, h as u32, rgba);
                }
            }
        }
        UacHelperCaptureOutcome::Unavailable
    }
}

pub fn dispatch_input_on_bound_desktop(
    req_mon: &DesktopMonitorInfo,
    state: &mut DesktopInputState,
    packet: &KrpInputPacket,
) -> Result<(), String> {
    let _ = sync_calling_thread_to_input_desktop();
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
            release_all_modifiers_with_state(None);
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
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    const DESKTOP_HOOKCONTROL: u32 = 0x0008;
    const DESKTOP_WRITEOBJECTS: u32 = 0x0080;
    unsafe {
        let hdesk = OpenInputDesktop(
            0,
            0,
            DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_HOOKCONTROL,
        );
        if hdesk.is_null() {
            return false;
        }
        let _ = CloseDesktop(hdesk);
        true
    }
}

fn firewall_rule_matches_exe(rule_str: &str, name_tag: &str, exe_lower: Option<&str>) -> bool {
    let expected_name = name_tag
        .strip_prefix("Name=")
        .unwrap_or(name_tag)
        .trim_matches('\0')
        .trim();
    let expected_proto = if expected_name.ends_with("-TCP") {
        Some("6")
    } else if expected_name.ends_with("-UDP") {
        Some("17")
    } else {
        None
    };

    let mut has_name = false;
    let mut has_allow = false;
    let mut has_active = false;
    let mut has_dir_in = false;
    let mut has_proto = expected_proto.is_none();
    let mut rule_app_lower: Option<String> = None;

    for raw_part in rule_str.trim_end_matches('\0').split('|') {
        let part = raw_part.trim();
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let kl = k.trim();
        let vt = v.trim();
        if kl.eq_ignore_ascii_case("name") {
            has_name = vt.eq_ignore_ascii_case(expected_name);
        } else if kl.eq_ignore_ascii_case("action") {
            has_allow = vt.eq_ignore_ascii_case("allow");
        } else if kl.eq_ignore_ascii_case("active") {
            has_active = vt.eq_ignore_ascii_case("true");
        } else if kl.eq_ignore_ascii_case("dir") {
            has_dir_in = vt.eq_ignore_ascii_case("in");
        } else if kl.eq_ignore_ascii_case("protocol")
            && let Some(exp) = expected_proto
        {
            has_proto = vt.eq_ignore_ascii_case(exp);
        } else if kl.eq_ignore_ascii_case("app") {
            let trimmed = vt.trim_end_matches('\0').trim();
            if !trimmed.is_empty() {
                rule_app_lower = Some(trimmed.to_ascii_lowercase());
            }
        }
    }

    if !has_name || !has_allow || !has_active || !has_dir_in || !has_proto {
        return false;
    }
    match (exe_lower, rule_app_lower.as_deref()) {
        (Some(target_exe), Some(rule_app)) => rule_app == target_exe,
        _ => true,
    }
}

fn query_firewall_rule_in_registry() -> bool {
    const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_MORE_DATA: i32 = 234;
    const ERROR_NO_MORE_ITEMS: i32 = 259;
    const REG_SZ: u32 = 1;

    let exe_lower = current_windows_exe_clean().map(|s| s.to_ascii_lowercase());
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
        let mut found_tcp = false;
        let mut found_udp = false;
        for idx in 0..16_384u32 {
            let mut name_len = name_buf.len() as u32;
            let mut reg_type: u32 = 0;
            let mut cb_data = (data_buf.len() * 2) as u32;
            let mut st = RegEnumValueW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                ptr::null_mut(),
                &mut reg_type,
                data_buf.as_mut_ptr() as *mut u8,
                &mut cb_data,
            );
            if st == ERROR_MORE_DATA && cb_data > 0 && cb_data <= 65_536 {
                let needed_u16 = (cb_data as usize).div_ceil(2) + 2;
                data_buf.resize(needed_u16, 0);
                name_len = name_buf.len() as u32;
                cb_data = (data_buf.len() * 2) as u32;
                st = RegEnumValueW(
                    hkey,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    ptr::null_mut(),
                    &mut reg_type,
                    data_buf.as_mut_ptr() as *mut u8,
                    &mut cb_data,
                );
            }
            if st == ERROR_NO_MORE_ITEMS {
                break;
            }
            if st == ERROR_SUCCESS && reg_type == REG_SZ && cb_data > 4 {
                let u16_len = (cb_data as usize / 2).min(data_buf.len());
                let raw_s = String::from_utf16_lossy(&data_buf[..u16_len]);
                let s = raw_s.trim_end_matches('\0');
                if firewall_rule_matches_exe(s, "Name=KuKuRemote-In-TCP", exe_lower.as_deref()) {
                    found_tcp = true;
                } else if firewall_rule_matches_exe(
                    s,
                    "Name=KuKuRemote-In-UDP",
                    exe_lower.as_deref(),
                ) {
                    found_udp = true;
                }
                if found_tcp && found_udp {
                    break;
                }
            }
        }
        let _ = RegCloseKey(hkey);
        found_tcp && found_udp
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

pub fn ensure_windows_firewall_rules_if_elevated() {
    if !is_process_elevated_win32() || check_firewall_ready(false) {
        return;
    }
    if let Some(exe) = current_windows_exe_clean() {
        apply_firewall_rules_elevated_direct(&exe);
    }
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

/// Fast `(screen_capture_granted, input_control_granted)` check without VDD disk/registry/display
/// enumeration or firewall registry scans.
pub fn core_capture_input_permissions() -> (bool, bool) {
    let elevated = is_process_elevated_win32();
    let secure_with_svc = elevated
        && !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
        && is_secure_desktop_active_cached()
        && crate::win_service::get_windows_prelogin_status().service_running;
    if secure_with_svc {
        (true, true)
    } else {
        (probe_screen_capture_win32(false), probe_input_desktop_win32())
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
        std::thread::Builder::new()
            .name("kuku-win-fw-apply".into())
            .spawn(move || {
                apply_firewall_rules_elevated_direct(&exe);
                if !check_firewall_ready(false) {
                    WIN_FIREWALL_AUTO_APPLIED.store(false, std::sync::atomic::Ordering::Relaxed);
                }
            })
            .ok();
    }
    let (screen_capture_granted, input_control_granted) = core_capture_input_permissions();
    DesktopPermissionStatus {
        supported: true,
        platform: "windows".into(),
        screen_capture_granted,
        input_control_granted,
        is_elevated: elevated,
        firewall_ready: fw_ready,
        virtual_display_ready: has_windows_virtual_display_driver(),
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
        "vdd" | "virtual_display" => {
            invalidate_windows_vdd_cache();
            if has_windows_virtual_display_driver() && run_windows_idd_toggle(true) {
                invalidate_windows_vdd_cache();
                return true;
            }
            if crate::win_vdd::ensure_windows_vdd_provisioned_and_active(1920, 1080, 60, 0).is_ok()
            {
                invalidate_windows_vdd_cache();
                return true;
            }
            if let Some(inf) = find_windows_idd_inf() {
                if is_process_elevated_win32() {
                    let ok = run_windows_idd_toggle(true);
                    invalidate_windows_vdd_cache();
                    return ok;
                }
                let cmd = format!("/c pnputil /add-driver \"{}\" /install", inf.to_string_lossy());
                let launched = shell_execute_w(Some("runas"), "cmd.exe", Some(&cmd), 0) > 32;
                invalidate_windows_vdd_cache();
                return launched;
            }
            invalidate_windows_vdd_cache();
            has_windows_virtual_display_driver()
        }
        _ => false,
    }
}

fn is_sampled_rgba_all_black(rgba: &[u8]) -> bool {
    let px_count = rgba.len() / 4;
    if px_count == 0 {
        return true;
    }
    let step = (px_count / 64).max(1);
    let mut i = 0usize;
    while i < px_count {
        let off = i * 4;
        if rgba[off] != 0 || rgba[off + 1] != 0 || rgba[off + 2] != 0 {
            return false;
        }
        i += step;
    }
    true
}

const WIN_CAPTURE_IDLE_TIMEOUT_MS: u64 = 3_000;

struct WinCapturedFrame {
    width: u32,
    height: u32,
    seq: u32,
    rgba: std::sync::Arc<Vec<u8>>,
}

struct WinMonitorVblankSlot {
    monitor: std::sync::RwLock<DesktopMonitorInfo>,
    latest: std::sync::Mutex<Option<WinCapturedFrame>>,
    ready_cv: std::sync::Condvar,
    latest_seq: AtomicU32,
    last_capture_tenths_ms: std::sync::atomic::AtomicU16,
    last_poll_ms: std::sync::atomic::AtomicU64,
    wake_pair: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    worker_started: std::sync::atomic::AtomicBool,
}

static WIN_VBLANK_SLOTS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<WinMonitorVblankSlot>>>,
> = std::sync::OnceLock::new();

fn win_monotonic_us() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

fn lookup_win_vblank_slot(monitor_id: &str) -> Option<std::sync::Arc<WinMonitorVblankSlot>> {
    WIN_VBLANK_SLOTS
        .get()?
        .lock()
        .ok()?
        .get(monitor_id)
        .cloned()
}

fn wake_all_win_vblank_workers(notify: bool) {
    if let Some(map_lk) = WIN_VBLANK_SLOTS.get()
        && let Ok(map) = map_lk.lock()
    {
        for slot in map.values() {
            if let Ok(mut ready) = slot.wake_pair.0.lock() {
                *ready = true;
                if notify {
                    slot.wake_pair.1.notify_all();
                }
            }
        }
    }
}

fn any_win_vblank_slot_active(now_ms: u64) -> bool {
    if let Some(map_lk) = WIN_VBLANK_SLOTS.get()
        && let Ok(map) = map_lk.lock()
    {
        return map.values().any(|s| {
            let p = s.last_poll_ms.load(Ordering::Relaxed);
            p > 0 && now_ms.saturating_sub(p) <= WIN_CAPTURE_IDLE_TIMEOUT_MS
        });
    }
    false
}

enum WinStepResult {
    Frame {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        capture_tenths_ms: u16,
    },
    TopologyChanged,
    Unchanged {
        blocked_in_dxgi: bool,
    },
}

struct WinThreadLocalCaptureEngine {
    dxgi: WinDxgiState,
    wgc: WinWgcState,
    gdi: WinGdiCaptureCache,
    observed_reset_epoch: u64,
    observed_cursor_epoch: u32,
    observed_keyframe_epoch: u32,
    was_secure_desktop: bool,
    uac_frame_delivered: bool,
    post_desktop_switch_until: Option<std::time::Instant>,
}

impl WinThreadLocalCaptureEngine {
    fn release_all(&mut self) {
        self.dxgi.duplicator = None;
        self.dxgi.last_init_fail = None;
        self.dxgi.loss_streak = 0;
        self.dxgi.loss_monitor_id.clear();
        self.dxgi.prefer_wgc_monitor_id = None;
        self.dxgi.last_frame_ms = 0;
        self.dxgi.last_stall_probe_ms = 0;
        self.dxgi.silent_stall_streak = 0;
        self.wgc.capturer = None;
        self.wgc.last_init_fail = None;
        self.wgc.stalled_monitor = None;
        self.uac_frame_delivered = false;
        self.gdi.release_resources();
    }

    fn is_in_desktop_switch_grace(&self) -> bool {
        self.post_desktop_switch_until
            .is_some_and(|dl| std::time::Instant::now() < dl)
    }

    fn is_wgc_stalled_for(&self, monitor_id: &str) -> bool {
        self.wgc
            .stalled_monitor
            .as_ref()
            .is_some_and(|(id, ts)| {
                id == monitor_id && ts.elapsed() < std::time::Duration::from_secs(120)
            })
    }

    fn try_dxgi(
        &mut self,
        monitor: &DesktopMonitorInfo,
        allow_cross_adapter_idd: bool,
        want_cursor: bool,
        wait_ms: u32,
        force_seed: bool,
    ) -> (DxgiCaptureOutcome, DxgiLossReason, u16, bool) {
        if !allow_cross_adapter_idd
            && (monitor.is_virtual
                || self.dxgi.prefer_wgc_monitor_id.as_deref() == Some(monitor.id.as_str()))
        {
            self.dxgi.duplicator = None;
            return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0, false);
        }
        let needs_init = match self.dxgi.duplicator.as_ref() {
            Some(d) => !d.matches_monitor(monitor),
            None => true,
        };
        if needs_init {
            let in_switch_grace = self.is_in_desktop_switch_grace();
            let fail_backoff = if in_switch_grace {
                std::time::Duration::from_millis(35)
            } else {
                std::time::Duration::from_secs(2)
            };
            if self
                .dxgi
                .last_init_fail
                .is_some_and(|t| t.elapsed() < fail_backoff)
            {
                return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0, false);
            }
            self.dxgi.duplicator =
                WinDxgiDuplicator::try_create(monitor, allow_cross_adapter_idd);
            if self.dxgi.duplicator.is_none() {
                let switched_to_secure =
                    !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) && is_secure_desktop_active();
                if switched_to_secure {
                    self.dxgi.last_init_fail = None;
                    return (
                        DxgiCaptureOutcome::FallbackGdi,
                        DxgiLossReason::DesktopSwitched,
                        0,
                        false,
                    );
                }
                self.dxgi.last_init_fail = Some(std::time::Instant::now());
                if !allow_cross_adapter_idd && !in_switch_grace {
                    self.dxgi.prefer_wgc_monitor_id = Some(monitor.id.clone());
                }
                return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0, false);
            }
            self.dxgi.last_init_fail = None;
            self.dxgi.last_frame_ms = win_monotonic_ms();
            self.dxgi.last_stall_probe_ms = 0;
            self.gdi.has_hash = false;
        }
        let Some(ref mut dup) = self.dxgi.duplicator else {
            return (DxgiCaptureOutcome::FallbackGdi, DxgiLossReason::None, 0, false);
        };
        let had_emitted = dup.emitted_initial && !force_seed;
        let (outcome, loss, tenths) = dup.capture_rgba(monitor, want_cursor, wait_ms, force_seed);
        match loss {
            DxgiLossReason::None => {
                if matches!(outcome, DxgiCaptureOutcome::Frame(..)) {
                    self.dxgi.last_frame_ms = win_monotonic_ms();
                    self.dxgi.silent_stall_streak = 0;
                    self.gdi.has_hash = false;
                }
                let blocked = had_emitted && matches!(outcome, DxgiCaptureOutcome::Unchanged);
                (outcome, DxgiLossReason::None, tenths, blocked)
            }
            DxgiLossReason::ModeOrTopologyChanged => {
                // Resolution/DPI/hotplug mode switch: 0ms backoff & never penalize `loss_streak`!
                self.dxgi.duplicator = None;
                self.dxgi.last_init_fail = None;
                (outcome, DxgiLossReason::ModeOrTopologyChanged, 0, false)
            }
            DxgiLossReason::DesktopSwitched => {
                // UAC / Lock-Screen desktop switch: tear down cleanly with 0 penalty so DXGI
                // recovers in <16ms the instant Windows returns to `WinSta0\Default`!
                self.dxgi.duplicator = None;
                self.dxgi.last_init_fail = None;
                (outcome, DxgiLossReason::DesktopSwitched, 0, false)
            }
            DxgiLossReason::TransientError => {
                self.dxgi.duplicator = None;
                let in_switch_grace = self.is_in_desktop_switch_grace();
                self.dxgi.last_init_fail = Some(std::time::Instant::now());
                if !in_switch_grace {
                    if self.dxgi.loss_monitor_id == monitor.id {
                        self.dxgi.loss_streak = self.dxgi.loss_streak.saturating_add(1);
                    } else {
                        self.dxgi.loss_monitor_id = monitor.id.clone();
                        self.dxgi.loss_streak = 1;
                    }
                    if !allow_cross_adapter_idd && self.dxgi.loss_streak >= 2 {
                        self.dxgi.prefer_wgc_monitor_id = Some(monitor.id.clone());
                    }
                }
                (outcome, DxgiLossReason::TransientError, 0, false)
            }
        }
    }

    fn try_wgc(
        &mut self,
        monitor: &DesktopMonitorInfo,
        want_cursor: bool,
        wake_pair: &std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    ) -> DxgiCaptureOutcome {
        if self.is_wgc_stalled_for(&monitor.id) {
            return DxgiCaptureOutcome::FallbackGdi;
        }
        let needs_init = match self.wgc.capturer.as_ref() {
            Some(c) => !c.matches_monitor(monitor),
            None => true,
        };
        if needs_init {
            if self
                .wgc
                .last_init_fail
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5))
            {
                return DxgiCaptureOutcome::FallbackGdi;
            }
            self.wgc.capturer =
                WinWgcCapturer::try_create(monitor, want_cursor, std::sync::Arc::clone(wake_pair));
            if self.wgc.capturer.is_none() {
                self.wgc.last_init_fail = Some(std::time::Instant::now());
                return DxgiCaptureOutcome::FallbackGdi;
            }
            self.wgc.last_init_fail = None;
        }
        let Some(ref mut cap) = self.wgc.capturer else {
            return DxgiCaptureOutcome::FallbackGdi;
        };
        match cap.capture_rgba(want_cursor) {
            WgcCaptureResult::Outcome(out) => out,
            WgcCaptureResult::Stalled => {
                self.wgc.capturer = None;
                self.wgc.stalled_monitor =
                    Some((monitor.id.clone(), std::time::Instant::now()));
                if self.dxgi.prefer_wgc_monitor_id.as_deref() == Some(monitor.id.as_str()) {
                    self.dxgi.prefer_wgc_monitor_id = None;
                    self.dxgi.loss_streak = 0;
                }
                kuku_proto::record_diag(
                    kuku_proto::DiagLevel::Warn,
                    "video.capture",
                    &format!("windows WGC stalled on {}; switching to DXGI", monitor.id),
                );
                DxgiCaptureOutcome::FallbackGdi
            }
        }
    }

    fn capture_gdi_rgba_seed_or_diff(
        &mut self,
        monitor: &DesktopMonitorInfo,
        want_cursor: bool,
        force_emit: bool,
    ) -> Option<(u32, u32, Vec<u8>, u16)> {
        let t_gdi = std::time::Instant::now();
        let w = monitor.width.clamp(320, 7680) as i32;
        let h = monitor.height.clamp(240, 4320) as i32;
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                return None;
            }
            if !self.gdi.ensure_surface(screen_dc, w, h) {
                ReleaseDC(ptr::null_mut(), screen_dc);
                return None;
            }
            let _ = CAPTUREBLT;
            let blt_ok = BitBlt(
                self.gdi.mem_dc,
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
            if self.dxgi.duplicator.is_none() {
                LAST_CAPTURE_EMBEDDED_CURSOR.store(false, Ordering::Release);
            }
            let total = (w as usize) * (h as usize) * 4;
            let hash = {
                let raw_bgra = std::slice::from_raw_parts(self.gdi.bits as *const u8, total);
                super::fast_hash_frame_u64(raw_bgra)
            };
            if !force_emit {
                if !self.gdi.has_hash {
                    self.gdi.last_hash = hash;
                    self.gdi.has_hash = true;
                    return None;
                }
                if self.gdi.last_hash == hash {
                    return None;
                }
            }
            self.gdi.last_hash = hash;
            self.gdi.has_hash = true;
            if want_cursor {
                draw_cursor_on_hdc(self.gdi.mem_dc, monitor.origin_x, monitor.origin_y, w, h);
            }
            let src = std::slice::from_raw_parts(self.gdi.bits as *const u8, total);
            let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
            let max_h = compute_win_capture_max_h(w as u32, h as u32, raw_max_h);
            let (out_w, out_h, rgba) = if let Some(scaled) = read_d3d11_mapped_to_rgba(
                self.gdi.bits as *const u8,
                (w as usize) * 4,
                w as u32,
                h as u32,
                windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                max_h,
            ) {
                scaled
            } else {
                let mut buf = take_pooled_rgba_vec(total);
                super::bgra_to_rgba_u32(src, &mut buf);
                (w as u32, h as u32, buf)
            };
            if self.dxgi.duplicator.is_none() && !force_emit {
                log_win_capture_tier_once(
                    3,
                    &format!("windows vblank capture active tier=GDI out={out_w}x{out_h}"),
                );
            }
            let tenths = (t_gdi.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
            Some((out_w, out_h, rgba, tenths))
        }
    }

    fn capture_via_uac_bridge(
        monitor: &DesktopMonitorInfo,
        want_cursor: bool,
        force_full: bool,
    ) -> WinStepResult {
        LAST_CAPTURE_EMBEDDED_CURSOR.store(want_cursor, Ordering::Release);
        let t_uac = std::time::Instant::now();
        match crate::win_service::uac_bridge_capture_monitor(monitor, want_cursor, force_full) {
            Some(UacHelperCaptureOutcome::Frame(w, h, rgba)) => {
                let tenths = (t_uac.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
                WinStepResult::Frame {
                    width: w,
                    height: h,
                    rgba,
                    capture_tenths_ms: tenths,
                }
            }
            Some(UacHelperCaptureOutcome::Unchanged) => WinStepResult::Unchanged {
                blocked_in_dxgi: false,
            },
            _ => {
                crate::win_service::nudge_ensure_uac_service_async();
                WinStepResult::Unchanged {
                    blocked_in_dxgi: false,
                }
            }
        }
    }

    fn capture_step(
        &mut self,
        monitor: &DesktopMonitorInfo,
        vblank_wait_ms: u32,
        wake_pair: &std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        has_live_frame: bool,
    ) -> WinStepResult {
        let want_cursor = super::is_cursor_capture_enabled();
        let is_system_worker = IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed);
        let mut returned_from_secure = false;
        if !is_system_worker {
            let secure_now = is_secure_desktop_active_cached();
            let was_secure = std::mem::replace(&mut self.was_secure_desktop, secure_now);
            if secure_now != was_secure {
                self.release_all();
                self.post_desktop_switch_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
                if let Some(mc) = WIN_MONITOR_CACHE.get()
                    && let Ok(mut g) = mc.lock()
                {
                    *g = None;
                }
                if !secure_now {
                    returned_from_secure = true;
                }
            }
            if secure_now {
                let res = Self::capture_via_uac_bridge(
                    monitor,
                    want_cursor,
                    !self.uac_frame_delivered || !has_live_frame,
                );
                if matches!(res, WinStepResult::Frame { .. }) {
                    self.uac_frame_delivered = true;
                }
                return res;
            }
            self.uac_frame_delivered = false;
        }

        // Dedicated VBlank thread owns zero HWNDs -> `SetThreadDesktop` never hits ERROR_BUSY!
        // Throttle redundant `OpenInputDesktop` kernel handle churn when a live frame is already active.
        thread_local! {
            static TLS_LAST_DESK_SYNC_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        let now_desk_ms = win_monotonic_ms();
        let should_sync_desk = !has_live_frame
            || returned_from_secure
            || TLS_LAST_DESK_SYNC_MS.with(|c| now_desk_ms.saturating_sub(c.get()) >= 120);
        let desktop_switched = if should_sync_desk {
            TLS_LAST_DESK_SYNC_MS.with(|c| c.set(now_desk_ms));
            sync_calling_thread_to_input_desktop().1
        } else {
            false
        };
        if desktop_switched {
            self.release_all();
            self.post_desktop_switch_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
            if let Some(mc) = WIN_MONITOR_CACHE.get()
                && let Ok(mut g) = mc.lock()
            {
                *g = None;
            }
        }

        let force_seed = !has_live_frame || returned_from_secure || desktop_switched;

        // Deterministic <5ms static-screen seed: whenever `slot.latest` is empty (initial connect,
        // reconnect after `stop_capture()`, or return from UAC/Lock-Screen) and DXGI/WGC has not
        // warmed up yet, emit an immediate GDI DIB frame BEFORE `D3D11CreateDevice` so controllers
        // NEVER wait for GPU wake or screen motion!
        if force_seed
            && self.dxgi.duplicator.is_none()
            && self.wgc.capturer.is_none()
            && let Some((w, h, rgba, tenths)) =
                self.capture_gdi_rgba_seed_or_diff(monitor, want_cursor, true)
        {
            return WinStepResult::Frame {
                width: w,
                height: h,
                rgba,
                capture_tenths_ms: tenths,
            };
        }

        // Tier 1: DXGI Desktop Duplication (`AcquireNextFrame(8..12ms)` kernel VBlank wait)
        let allow_cross_first = is_system_worker || self.is_wgc_stalled_for(&monitor.id);
        let (dxgi_out, dxgi_loss, dxgi_tenths, blocked_in_dxgi) =
            self.try_dxgi(monitor, allow_cross_first, want_cursor, vblank_wait_ms, force_seed);
        if dxgi_loss == DxgiLossReason::ModeOrTopologyChanged {
            return WinStepResult::TopologyChanged;
        }
        if dxgi_loss == DxgiLossReason::DesktopSwitched && !is_system_worker {
            self.was_secure_desktop = true;
            self.uac_frame_delivered = false;
            self.post_desktop_switch_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(600));
            let res = Self::capture_via_uac_bridge(monitor, want_cursor, true);
            if matches!(res, WinStepResult::Frame { .. }) {
                self.uac_frame_delivered = true;
            }
            return res;
        }
        match dxgi_out {
            DxgiCaptureOutcome::Frame(w, h, rgba) => {
                return WinStepResult::Frame {
                    width: w,
                    height: h,
                    rgba,
                    capture_tenths_ms: dxgi_tenths,
                };
            }
            DxgiCaptureOutcome::Unchanged => {
                if !force_seed {
                    // Self-heal silently wedged DXGI sessions (e.g. after long background DPMS
                    // monitor sleep, Modern Standby, or GPU driver power state transition where
                    // `AcquireNextFrame` returns `DXGI_ERROR_WAIT_TIMEOUT` indefinitely even while
                    // the desktop is actively changing):
                    // - Fast probe (`>=360ms` without DXGI frame, throttled to `220ms`) during user input.
                    // - Background liveness probe (`>=2000ms` without DXGI frame, throttled to `1500ms`).
                    let now_ms = win_monotonic_ms();
                    let last_input = WIN_LAST_INPUT_AT_MS.load(Ordering::Relaxed);
                    let input_recent = last_input > 0 && now_ms.saturating_sub(last_input) <= 900;
                    let since_dxgi_frame = now_ms.saturating_sub(self.dxgi.last_frame_ms);
                    let since_probe = now_ms.saturating_sub(self.dxgi.last_stall_probe_ms);
                    let should_probe_gdi = (input_recent
                        && since_dxgi_frame >= 360
                        && since_probe >= 220)
                        || (since_dxgi_frame >= 15_000 && since_probe >= 15_000);
                    if should_probe_gdi {
                        self.dxgi.last_stall_probe_ms = now_ms;
                        if let Some((out_w, out_h, rgba, tenths)) =
                            self.capture_gdi_rgba_seed_or_diff(monitor, want_cursor, false)
                        {
                            record_win_frame_for_screen_off_detector(monitor.is_virtual, &rgba);
                            self.dxgi.duplicator = None;
                            self.dxgi.last_init_fail = None;
                            if self.dxgi.loss_monitor_id == monitor.id {
                                self.dxgi.silent_stall_streak =
                                    self.dxgi.silent_stall_streak.saturating_add(1);
                            } else {
                                self.dxgi.loss_monitor_id = monitor.id.clone();
                                self.dxgi.silent_stall_streak = 1;
                            }
                            if !allow_cross_first && self.dxgi.silent_stall_streak >= 2 {
                                self.dxgi.prefer_wgc_monitor_id = Some(monitor.id.clone());
                            }
                            kuku_proto::record_diag(
                                kuku_proto::DiagLevel::Warn,
                                "video.capture",
                                &format!(
                                    "windows DXGI silent stall on {} (idle={}ms streak={}); recovered via GDI diff + rebind",
                                    monitor.id, since_dxgi_frame, self.dxgi.silent_stall_streak
                                ),
                            );
                            return WinStepResult::Frame {
                                width: out_w,
                                height: out_h,
                                rgba,
                                capture_tenths_ms: tenths,
                            };
                        }
                    }
                    return WinStepResult::Unchanged { blocked_in_dxgi };
                }
            }
            DxgiCaptureOutcome::FallbackGdi => {
                // Only attempt Tier-2 WGC when DXGI itself is unavailable (`self.dxgi.duplicator.is_none()`),
                // NOT when healthy DXGI simply requested a one-shot initial static desktop frame!
                if self.dxgi.duplicator.is_none() {
                    let mut wgc_active = false;
                    if !is_system_worker && monitor.native_id != 0 {
                        let t_wgc = std::time::Instant::now();
                        match self.try_wgc(monitor, want_cursor, wake_pair) {
                            DxgiCaptureOutcome::Frame(w, h, rgba) => {
                                let tenths = (t_wgc.elapsed().as_micros() / 100)
                                    .min(u16::MAX as u128)
                                    as u16;
                                return WinStepResult::Frame {
                                    width: w,
                                    height: h,
                                    rgba,
                                    capture_tenths_ms: tenths,
                                };
                            }
                            DxgiCaptureOutcome::Unchanged => {
                                wgc_active = true;
                                if !force_seed {
                                    return WinStepResult::Unchanged {
                                        blocked_in_dxgi: false,
                                    };
                                }
                            }
                            DxgiCaptureOutcome::FallbackGdi => {}
                        }
                    }
                    if !wgc_active
                        && !allow_cross_first
                        && self.wgc.capturer.is_none()
                        && (self.wgc.last_init_fail.is_some()
                            || self.wgc.stalled_monitor.is_some())
                    {
                        let (c_out, c_loss, c_tenths, c_blocked) =
                            self.try_dxgi(monitor, true, want_cursor, vblank_wait_ms, force_seed);
                        if c_loss == DxgiLossReason::ModeOrTopologyChanged {
                            return WinStepResult::TopologyChanged;
                        }
                        if c_loss == DxgiLossReason::DesktopSwitched && !is_system_worker {
                            self.was_secure_desktop = true;
                            self.uac_frame_delivered = false;
                            self.post_desktop_switch_until = Some(
                                std::time::Instant::now() + std::time::Duration::from_millis(600),
                            );
                            let res = Self::capture_via_uac_bridge(monitor, want_cursor, true);
                            if matches!(res, WinStepResult::Frame { .. }) {
                                self.uac_frame_delivered = true;
                            }
                            return res;
                        }
                        match c_out {
                            DxgiCaptureOutcome::Frame(w, h, rgba) => {
                                return WinStepResult::Frame {
                                    width: w,
                                    height: h,
                                    rgba,
                                    capture_tenths_ms: c_tenths,
                                };
                            }
                            DxgiCaptureOutcome::Unchanged => {
                                if !force_seed {
                                    return WinStepResult::Unchanged {
                                        blocked_in_dxgi: c_blocked,
                                    };
                                }
                            }
                            DxgiCaptureOutcome::FallbackGdi => {}
                        }
                    }
                }
            }
        }

        // Tier 3: Cached GDI DIB `BitBlt(SRCCOPY)` fallback (guarantees immediate static-screen seed
        // whenever `force_seed` is true, and serves Frame 1 on completely idle DXGI screens)
        if let Some((out_w, out_h, rgba, tenths)) =
            self.capture_gdi_rgba_seed_or_diff(monitor, want_cursor, force_seed)
        {
            record_win_frame_for_screen_off_detector(monitor.is_virtual, &rgba);
            WinStepResult::Frame {
                width: out_w,
                height: out_h,
                rgba,
                capture_tenths_ms: tenths,
            }
        } else {
            if !monitor.is_virtual
                && WIN_DISPLAY_POWER_OFF.load(Ordering::Acquire)
                && force_seed
                && self.dxgi.last_init_fail.is_some()
            {
                let streak = WIN_SCREEN_OFF_BLACK_STREAK
                    .fetch_add(1, Ordering::AcqRel)
                    .saturating_add(1);
                if streak >= 2 {
                    spawn_screen_off_virtual_display_takeover_debounced();
                }
            }
            WinStepResult::Unchanged {
                blocked_in_dxgi: false,
            }
        }
    }
}

fn run_win_monitor_vblank_loop(slot: std::sync::Arc<WinMonitorVblankSlot>) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };

    ensure_win_timer_1ms_once();
    enter_per_monitor_dpi_v2_thread();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }

    let mut eng = WinThreadLocalCaptureEngine {
        dxgi: WinDxgiState {
            duplicator: None,
            last_init_fail: None,
            loss_streak: 0,
            loss_monitor_id: String::new(),
            prefer_wgc_monitor_id: None,
            last_frame_ms: 0,
            last_stall_probe_ms: 0,
            silent_stall_streak: 0,
        },
        wgc: WinWgcState {
            capturer: None,
            last_init_fail: None,
            stalled_monitor: None,
        },
        gdi: WinGdiCaptureCache::empty(),
        observed_reset_epoch: WIN_CAPTURE_RESET_EPOCH.load(Ordering::Acquire),
        observed_cursor_epoch: WIN_CURSOR_CONFIG_EPOCH.load(Ordering::Acquire),
        observed_keyframe_epoch: WIN_FORCE_KEYFRAME_EPOCH.load(Ordering::Acquire),
        was_secure_desktop: false,
        uac_frame_delivered: false,
        post_desktop_switch_until: None,
    };
    let mut last_emit_us: u64 = 0;

    loop {
        // 1. Auto-idle (> 3,000 ms unpolled): release DXGI/D3D11/WGC/GDI handles so Optimus
        //    dGPUs enter D3cold sleep, recycle the held depth-1 buffer, and park at 0.00% CPU!
        let now_ms = win_monotonic_ms();
        let last_poll = slot.last_poll_ms.load(Ordering::Acquire);
        if last_poll == 0 || now_ms.saturating_sub(last_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS {
            eng.release_all();
            let evicted = {
                let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                let recheck_poll = slot.last_poll_ms.load(Ordering::Acquire);
                let now2 = win_monotonic_ms();
                if recheck_poll == 0
                    || now2.saturating_sub(recheck_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS
                {
                    slot.latest_seq.store(0, Ordering::Release);
                    g.take()
                } else {
                    None
                }
            };
            if let Some(old) = evicted {
                recycle_rgba_arc(old.rgba);
            }
            if !any_win_vblank_slot_active(win_monotonic_ms()) {
                trim_rgba_pool_to(1);
                if !WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire) {
                    set_win_high_res_timer_active(false);
                }
            }

            let mut guard = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
            while {
                let poll_now = slot.last_poll_ms.load(Ordering::Acquire);
                poll_now == 0
                    || win_monotonic_ms().saturating_sub(poll_now) > WIN_CAPTURE_IDLE_TIMEOUT_MS
            } {
                guard = slot.wake_pair.1.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            *guard = false;
            drop(guard);
            set_win_high_res_timer_active(true);
            last_emit_us = 0;
            continue;
        }

        // 2. Lock-free reset / cursor-toggle epoch checks
        let cur_reset = WIN_CAPTURE_RESET_EPOCH.load(Ordering::Acquire);
        if cur_reset != eng.observed_reset_epoch {
            eng.observed_reset_epoch = cur_reset;
            eng.release_all();
            let evicted = {
                let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                slot.latest_seq.store(0, Ordering::Release);
                g.take()
            };
            if let Some(old) = evicted {
                recycle_rgba_arc(old.rgba);
            }
            last_emit_us = 0;
        }
        let cur_cursor_ep = WIN_CURSOR_CONFIG_EPOCH.load(Ordering::Acquire);
        if cur_cursor_ep != eng.observed_cursor_epoch {
            eng.observed_cursor_epoch = cur_cursor_ep;
            if let Some(ref mut wgc) = eng.wgc.capturer {
                wgc.has_hash = false;
            }
            eng.gdi.has_hash = false;
        }

        let mon = slot
            .monitor
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        let target_fps = WIN_TARGET_CAPTURE_FPS.load(Ordering::Relaxed).clamp(8, 144);
        let mon_hz = mon.refresh_rate.clamp(30, 240);

        let has_live_frame = slot.latest_seq.load(Ordering::Acquire) > 0
            && slot
                .latest
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false);
        let cur_kf_ep = WIN_FORCE_KEYFRAME_EPOCH.load(Ordering::Acquire);
        let kf_requested = cur_kf_ep != eng.observed_keyframe_epoch;
        if kf_requested {
            eng.observed_keyframe_epoch = cur_kf_ep;
            if let Some(ref mut wgc) = eng.wgc.capturer {
                wgc.has_hash = false;
            }
            eng.gdi.has_hash = false;
        }
        let effective_has_live = has_live_frame && !kf_requested;

        // 3. When QoS target_fps < monitor refresh rate (and a live frame is already seeded),
        //    sleep until 1.5ms before due time (interruptible in 0µs by `wake_capture`), then
        //    snap cleanly to hardware VBlank!
        if effective_has_live && last_emit_us > 0 && target_fps + 5 < mon_hz {
            let min_gap_us = (1_000_000u64 / u64::from(target_fps)).saturating_sub(1_500);
            let elapsed_us = win_monotonic_us().saturating_sub(last_emit_us);
            if elapsed_us < min_gap_us {
                let wait_us = min_gap_us - elapsed_us;
                let mut g = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
                if !*g {
                    let (ng, _) = slot
                        .wake_pair
                        .1
                        .wait_timeout(g, std::time::Duration::from_micros(wait_us))
                        .unwrap_or_else(|e| e.into_inner());
                    g = ng;
                }
                *g = false;
            }
        }

        // 4. VBlank wait ceiling in 8..=12ms (8ms @ >=100Hz, 10ms @ 75..99Hz, 12ms @ 60Hz)
        let vblank_wait_ms: u32 = if mon_hz >= 100 {
            8
        } else if mon_hz >= 75 {
            10
        } else {
            12
        };

        let t_step = std::time::Instant::now();
        match eng.capture_step(&mon, vblank_wait_ms, &slot.wake_pair, effective_has_live) {
            WinStepResult::Frame {
                width,
                height,
                rgba,
                capture_tenths_ms,
            } => {
                last_emit_us = win_monotonic_us();
                let seq = WIN_CAPTURE_SEQ
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1)
                    .max(1);
                let new_frame = WinCapturedFrame {
                    width,
                    height,
                    seq,
                    rgba: std::sync::Arc::new(rgba),
                };
                // Depth-1 Overwrite: evict any unconsumed older frame, wake cold/async consumers!
                let evicted = {
                    let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                    let old = g.replace(new_frame);
                    slot.last_capture_tenths_ms
                        .store(capture_tenths_ms, Ordering::Relaxed);
                    slot.latest_seq.store(seq, Ordering::Release);
                    slot.ready_cv.notify_all();
                    old
                };
                notify_win_frame_waiters();
                if let Some(old) = evicted {
                    recycle_rgba_arc(old.rgba);
                }
            }
            WinStepResult::TopologyChanged => {
                on_win_display_topology_changed();
                if let Some(fresh) = list_monitors()
                    .into_iter()
                    .find(|m| m.id == mon.id)
                    && let Ok(mut mg) = slot.monitor.write()
                {
                    *mg = fresh;
                }
            }
            WinStepResult::Unchanged { blocked_in_dxgi } => {
                if !blocked_in_dxgi {
                    let rem_ms =
                        vblank_wait_ms.saturating_sub(t_step.elapsed().as_millis() as u32);
                    if rem_ms > 0 {
                        let mut g = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
                        if !*g {
                            let (ng, _) = slot
                                .wake_pair
                                .1
                                .wait_timeout(
                                    g,
                                    std::time::Duration::from_millis(u64::from(rem_ms)),
                                )
                                .unwrap_or_else(|e| e.into_inner());
                            g = ng;
                        }
                        *g = false;
                    }
                }
            }
        }
    }
}

fn run_win_all_monitors_compositor_loop(slot: std::sync::Arc<WinMonitorVblankSlot>) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };

    ensure_win_timer_1ms_once();
    enter_per_monitor_dpi_v2_thread();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }

    let mut observed_reset_epoch = WIN_CAPTURE_RESET_EPOCH.load(Ordering::Acquire);
    let mut observed_cursor_epoch = WIN_CURSOR_CONFIG_EPOCH.load(Ordering::Acquire);
    let mut observed_keyframe_epoch = WIN_FORCE_KEYFRAME_EPOCH.load(Ordering::Acquire);
    let mut last_child_seqs: std::collections::HashMap<String, u32> =
        std::collections::HashMap::with_capacity(6);
    let mut last_topo_sig = 0u64;
    let mut last_canvas_dims = (0u32, 0u32);
    let mut last_emit_us = 0u64;
    let mut was_secure_desktop = false;
    let mut uac_frame_delivered = false;

    loop {
        let now_ms = win_monotonic_ms();
        let last_poll = slot.last_poll_ms.load(Ordering::Acquire);
        if last_poll == 0 || now_ms.saturating_sub(last_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS {
            last_child_seqs.clear();
            last_topo_sig = 0;
            last_canvas_dims = (0, 0);
            let evicted = {
                let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                let recheck_poll = slot.last_poll_ms.load(Ordering::Acquire);
                let now2 = win_monotonic_ms();
                if recheck_poll == 0
                    || now2.saturating_sub(recheck_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS
                {
                    slot.latest_seq.store(0, Ordering::Release);
                    g.take()
                } else {
                    None
                }
            };
            if let Some(old) = evicted {
                recycle_rgba_arc(old.rgba);
            }
            if !any_win_vblank_slot_active(win_monotonic_ms()) {
                trim_rgba_pool_to(1);
                if !WIN_HAS_REMOTE_CONTROLLER.load(Ordering::Acquire) {
                    set_win_high_res_timer_active(false);
                }
            }

            let mut guard = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
            while {
                let poll_now = slot.last_poll_ms.load(Ordering::Acquire);
                poll_now == 0
                    || win_monotonic_ms().saturating_sub(poll_now) > WIN_CAPTURE_IDLE_TIMEOUT_MS
            } {
                guard = slot.wake_pair.1.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            *guard = false;
            drop(guard);
            set_win_high_res_timer_active(true);
            last_emit_us = 0;
            continue;
        }

        let cur_reset = WIN_CAPTURE_RESET_EPOCH.load(Ordering::Acquire);
        if cur_reset != observed_reset_epoch {
            observed_reset_epoch = cur_reset;
            last_child_seqs.clear();
            last_topo_sig = 0;
            let evicted = {
                let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                slot.latest_seq.store(0, Ordering::Release);
                g.take()
            };
            if let Some(old) = evicted {
                recycle_rgba_arc(old.rgba);
            }
            last_emit_us = 0;
        }

        let cur_cursor_ep = WIN_CURSOR_CONFIG_EPOCH.load(Ordering::Acquire);
        let mut force_recomposite = false;
        if cur_cursor_ep != observed_cursor_epoch {
            observed_cursor_epoch = cur_cursor_ep;
            force_recomposite = true;
        }
        let cur_kf_ep = WIN_FORCE_KEYFRAME_EPOCH.load(Ordering::Acquire);
        if cur_kf_ep != observed_keyframe_epoch {
            observed_keyframe_epoch = cur_kf_ep;
            force_recomposite = true;
        }

        let has_live_frame = slot.latest_seq.load(Ordering::Acquire) > 0
            && slot
                .latest
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false);
        let target_fps = WIN_TARGET_CAPTURE_FPS.load(Ordering::Relaxed).clamp(8, 60);

        if has_live_frame && !force_recomposite && last_emit_us > 0 {
            let min_gap_us = (1_000_000u64 / u64::from(target_fps)).saturating_sub(1_000);
            let elapsed_us = win_monotonic_us().saturating_sub(last_emit_us);
            if elapsed_us < min_gap_us {
                let wait_us = min_gap_us - elapsed_us;
                let mut g = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
                if !*g {
                    let (ng, _) = slot
                        .wake_pair
                        .1
                        .wait_timeout(g, std::time::Duration::from_micros(wait_us))
                        .unwrap_or_else(|e| e.into_inner());
                    g = ng;
                }
                *g = false;
            }
        }

        let t_step = std::time::Instant::now();
        let is_system_worker = IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed);
        if !is_system_worker {
            let secure_now = is_secure_desktop_active_cached();
            if secure_now != was_secure_desktop {
                was_secure_desktop = secure_now;
                uac_frame_delivered = false;
                last_child_seqs.clear();
                force_recomposite = true;
            }
            if secure_now {
                let mon_snapshot = slot
                    .monitor
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_else(|e| e.into_inner().clone());
                let want_cursor = super::is_cursor_capture_enabled();
                match WinThreadLocalCaptureEngine::capture_via_uac_bridge(
                    &mon_snapshot,
                    want_cursor,
                    !uac_frame_delivered || !has_live_frame || force_recomposite,
                ) {
                    WinStepResult::Frame {
                        width,
                        height,
                        rgba,
                        capture_tenths_ms,
                    } => {
                        uac_frame_delivered = true;
                        last_emit_us = win_monotonic_us();
                        let seq = WIN_CAPTURE_SEQ
                            .fetch_add(1, Ordering::Relaxed)
                            .wrapping_add(1)
                            .max(1);
                        let new_frame = WinCapturedFrame {
                            width,
                            height,
                            seq,
                            rgba: std::sync::Arc::new(rgba),
                        };
                        let evicted = {
                            let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                            let old = g.replace(new_frame);
                            slot.last_capture_tenths_ms
                                .store(capture_tenths_ms, Ordering::Relaxed);
                            slot.latest_seq.store(seq, Ordering::Release);
                            slot.ready_cv.notify_all();
                            old
                        };
                        notify_win_frame_waiters();
                        if let Some(old) = evicted {
                            recycle_rgba_arc(old.rgba);
                        }
                        continue;
                    }
                    _ => {
                        std::thread::sleep(std::time::Duration::from_millis(12));
                        continue;
                    }
                }
            }
        }

        let mons: Vec<DesktopMonitorInfo> = list_monitors()
            .into_iter()
            .filter(|m| m.id != super::ALL_MONITORS_TARGET_ID)
            .take(6)
            .collect();

        if mons.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        }

        if mons.len() == 1 {
            let single = &mons[0];
            if let Some((sw, sh, cseq, _rot, arc_rgba)) =
                latest_captured_rgba_arc(single, target_fps)
            {
                let prev_cseq = last_child_seqs.get(&single.id).copied().unwrap_or(0);
                if cseq != prev_cseq || !has_live_frame || force_recomposite {
                    last_child_seqs.clear();
                    last_child_seqs.insert(single.id.clone(), cseq);
                    last_emit_us = win_monotonic_us();
                    let seq = WIN_CAPTURE_SEQ
                        .fetch_add(1, Ordering::Relaxed)
                        .wrapping_add(1)
                        .max(1);
                    let tenths = (t_step.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
                    let new_frame = WinCapturedFrame {
                        width: sw,
                        height: sh,
                        seq,
                        rgba: arc_rgba,
                    };
                    let evicted = {
                        let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                        let old = g.replace(new_frame);
                        slot.last_capture_tenths_ms.store(tenths, Ordering::Relaxed);
                        slot.latest_seq.store(seq, Ordering::Release);
                        slot.ready_cv.notify_all();
                        old
                    };
                    notify_win_frame_waiters();
                    if let Some(old) = evicted {
                        recycle_rgba_arc(old.rgba);
                    }
                    continue;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }

        let Some(vbounds) = super::compute_virtual_desktop_bounds(&mons) else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };

        if let Ok(mut mg) = slot.monitor.write()
            && (mg.width != vbounds.width
                || mg.height != vbounds.height
                || mg.origin_x != vbounds.origin_x
                || mg.origin_y != vbounds.origin_y
                || mg.refresh_rate != vbounds.refresh_rate)
        {
            *mg = vbounds.clone();
        }

        let topo_sig = super::hash_monitor_topology(&mons);
        let raw_max_h = WIN_TARGET_MAX_HEIGHT.load(Ordering::Relaxed);
        let (canvas_w, canvas_h) =
            super::compute_all_monitors_canvas_dims(vbounds.width, vbounds.height, raw_max_h);
        let mut any_dirty = force_recomposite
            || !has_live_frame
            || topo_sig != last_topo_sig
            || (canvas_w, canvas_h) != last_canvas_dims;
        last_topo_sig = topo_sig;
        last_canvas_dims = (canvas_w, canvas_h);
        last_child_seqs.retain(|id, _| mons.iter().any(|m| &m.id == id));

        let child_poll_now = win_monotonic_ms().max(1);
        let mut child_frames: Vec<(usize, u32, u32, std::sync::Arc<Vec<u8>>)> =
            Vec::with_capacity(mons.len());

        for (idx, m) in mons.iter().enumerate() {
            let child_slot = get_or_spawn_win_vblank_slot(m);
            let prev_child_poll = child_slot.last_poll_ms.swap(child_poll_now, Ordering::AcqRel);
            if (prev_child_poll == 0
                || child_poll_now.saturating_sub(prev_child_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS
                || child_slot.latest_seq.load(Ordering::Acquire) == 0)
                && let Ok(mut ready) = child_slot.wake_pair.0.lock()
            {
                *ready = true;
                child_slot.wake_pair.1.notify_all();
            }
            let mut cg = child_slot.latest.lock().unwrap_or_else(|e| e.into_inner());
            if cg.is_none() && !has_live_frame {
                let wait_dl =
                    std::time::Instant::now() + std::time::Duration::from_millis(60);
                while cg.is_none() {
                    let now_i = std::time::Instant::now();
                    if now_i >= wait_dl {
                        break;
                    }
                    let (ng, tr) = child_slot
                        .ready_cv
                        .wait_timeout(cg, wait_dl - now_i)
                        .unwrap_or_else(|e| e.into_inner());
                    cg = ng;
                    if tr.timed_out() {
                        break;
                    }
                }
            }
            if let Some(cf) = cg.as_ref() {
                let prev_seq = last_child_seqs.get(&m.id).copied().unwrap_or(0);
                if cf.seq != prev_seq {
                    last_child_seqs.insert(m.id.clone(), cf.seq);
                    any_dirty = true;
                }
                child_frames.push((idx, cf.width, cf.height, std::sync::Arc::clone(&cf.rgba)));
            }
        }

        if any_dirty && !child_frames.is_empty() {
            let mut sources = Vec::with_capacity(child_frames.len());
            for (idx, cw, ch, rgba_arc) in &child_frames {
                sources.push(super::MonitorRgbaSource {
                    monitor: &mons[*idx],
                    src_w: *cw,
                    src_h: *ch,
                    rgba: rgba_arc.as_slice(),
                });
            }
            let needed_bytes = (canvas_w as usize) * (canvas_h as usize) * 4;
            let mut out_rgba = take_pooled_rgba_vec(needed_bytes);
            if super::composite_monitors_into_rgba_canvas(
                &vbounds,
                canvas_w,
                canvas_h,
                &sources,
                &mut out_rgba,
            ) {
                last_emit_us = win_monotonic_us();
                let seq = WIN_CAPTURE_SEQ
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1)
                    .max(1);
                let tenths = (t_step.elapsed().as_micros() / 100).min(u16::MAX as u128) as u16;
                let new_frame = WinCapturedFrame {
                    width: canvas_w,
                    height: canvas_h,
                    seq,
                    rgba: std::sync::Arc::new(out_rgba),
                };
                let evicted = {
                    let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
                    let old = g.replace(new_frame);
                    slot.last_capture_tenths_ms.store(tenths, Ordering::Relaxed);
                    slot.latest_seq.store(seq, Ordering::Release);
                    slot.ready_cv.notify_all();
                    old
                };
                notify_win_frame_waiters();
                if let Some(old) = evicted {
                    recycle_rgba_arc(old.rgba);
                }
                continue;
            }
            return_pooled_rgba_vec(out_rgba);
        }

        let rem_ms = 8u32.saturating_sub(t_step.elapsed().as_millis() as u32);
        if rem_ms > 0 {
            let mut g = slot.wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
            if !*g {
                let (ng, _) = slot
                    .wake_pair
                    .1
                    .wait_timeout(g, std::time::Duration::from_millis(u64::from(rem_ms)))
                    .unwrap_or_else(|e| e.into_inner());
                g = ng;
            }
            *g = false;
        }
    }
}

fn get_or_spawn_win_vblank_slot(
    monitor: &DesktopMonitorInfo,
) -> std::sync::Arc<WinMonitorVblankSlot> {
    let map_lk =
        WIN_VBLANK_SLOTS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let slot = {
        let mut map = map_lk.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(monitor.id.clone())
            .or_insert_with(|| {
                std::sync::Arc::new(WinMonitorVblankSlot {
                    monitor: std::sync::RwLock::new(monitor.clone()),
                    latest: std::sync::Mutex::new(None),
                    ready_cv: std::sync::Condvar::new(),
                    latest_seq: AtomicU32::new(0),
                    last_capture_tenths_ms: std::sync::atomic::AtomicU16::new(0),
                    last_poll_ms: std::sync::atomic::AtomicU64::new(0),
                    wake_pair: std::sync::Arc::new((
                        std::sync::Mutex::new(false),
                        std::sync::Condvar::new(),
                    )),
                    worker_started: std::sync::atomic::AtomicBool::new(false),
                })
            })
            .clone()
    };
    if slot
        .worker_started
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let worker_slot = std::sync::Arc::clone(&slot);
        let is_all = monitor.id == super::ALL_MONITORS_TARGET_ID;
        let tname = format!("kuku-vblank-{}", monitor.id);
        let _ = std::thread::Builder::new().name(tname).spawn(move || {
            if is_all {
                run_win_all_monitors_compositor_loop(worker_slot);
            } else {
                run_win_monitor_vblank_loop(worker_slot);
            }
        });
    }
    slot
}

pub fn ensure_capture_started(monitor: &DesktopMonitorInfo, fps: u32) -> bool {
    if cfg!(test) {
        return true;
    }
    set_win_high_res_timer_active(true);
    ensure_win_display_topology_watcher();
    WIN_TARGET_CAPTURE_FPS.store(fps.clamp(8, 144), Ordering::Relaxed);
    let slot = get_or_spawn_win_vblank_slot(monitor);
    let now_ms = win_monotonic_ms().max(1);
    let prev_poll = slot.last_poll_ms.swap(now_ms, Ordering::AcqRel);
    let mut geom_changed = false;
    if let Ok(mut mg) = slot.monitor.write()
        && (mg.native_id != monitor.native_id
            || mg.width != monitor.width
            || mg.height != monitor.height
            || mg.origin_x != monitor.origin_x
            || mg.origin_y != monitor.origin_y
            || mg.refresh_rate != monitor.refresh_rate)
    {
        geom_changed = mg.native_id != monitor.native_id
            || mg.width != monitor.width
            || mg.height != monitor.height
            || mg.origin_x != monitor.origin_x
            || mg.origin_y != monitor.origin_y;
        *mg = monitor.clone();
    }
    if geom_changed {
        let evicted = {
            let mut g = slot.latest.lock().unwrap_or_else(|e| e.into_inner());
            slot.latest_seq.store(0, Ordering::Release);
            g.take()
        };
        if let Some(old) = evicted {
            recycle_rgba_arc(old.rgba);
        }
    }
    let has_live_frame = slot.latest_seq.load(Ordering::Acquire) > 0
        && slot
            .latest
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false);
    let need_wake = !has_live_frame
        || prev_poll == 0
        || now_ms.saturating_sub(prev_poll) > WIN_CAPTURE_IDLE_TIMEOUT_MS;
    if need_wake
        && let Ok(mut ready) = slot.wake_pair.0.lock()
    {
        *ready = true;
        slot.wake_pair.1.notify_all();
    }
    true
}

pub fn stop_capture() {
    LAST_CAPTURE_EMBEDDED_CURSOR.store(false, Ordering::Release);
    WIN_CAPTURE_RESET_EPOCH.fetch_add(1, Ordering::AcqRel);
    let mut to_recycle: Vec<std::sync::Arc<Vec<u8>>> = Vec::new();
    if let Some(map_lk) = WIN_VBLANK_SLOTS.get()
        && let Ok(map) = map_lk.lock()
    {
        for slot in map.values() {
            slot.last_poll_ms.store(0, Ordering::Release);
            if let Ok(mut g) = slot.latest.lock() {
                slot.latest_seq.store(0, Ordering::Release);
                if let Some(old) = g.take() {
                    to_recycle.push(old.rgba);
                }
            }
            if let Ok(mut ready) = slot.wake_pair.0.lock() {
                *ready = true;
                slot.wake_pair.1.notify_all();
            }
        }
    }
    for arc in to_recycle {
        recycle_rgba_arc(arc);
    }
    if let Some(lock) = WIN_CURSOR_PATCH_CACHE.get()
        && let Ok(mut patch) = lock.lock()
    {
        patch.release_resources();
    }
}

pub fn set_h264_mode(_enabled: bool) {}
pub fn set_hevc_mode(_enabled: bool) {}
pub fn set_h264_bitrate(_bitrate_bps: u32) {}
pub fn set_max_height(max_h: u32) {
    WIN_TARGET_MAX_HEIGHT.store(max_h, Ordering::Relaxed);
}
pub fn set_capture_fps(fps: u32) {
    WIN_TARGET_CAPTURE_FPS.store(fps.clamp(8, 144), Ordering::Relaxed);
}
pub fn request_h264_keyframe() {
    WIN_FORCE_KEYFRAME_EPOCH.fetch_add(1, Ordering::AcqRel);
    let now_ms = win_monotonic_ms().max(1);
    if let Some(map_lk) = WIN_VBLANK_SLOTS.get()
        && let Ok(map) = map_lk.lock()
    {
        for slot in map.values() {
            if slot.last_poll_ms.load(Ordering::Acquire) != 0 {
                slot.last_poll_ms.store(now_ms, Ordering::Release);
            }
            if let Ok(mut ready) = slot.wake_pair.0.lock() {
                *ready = true;
                slot.wake_pair.1.notify_all();
            }
        }
    }
}
pub fn wake_capture(wake_fps: u32) {
    WIN_TARGET_CAPTURE_FPS.store(wake_fps.clamp(15, 144), Ordering::Relaxed);
    let now_ms = win_monotonic_ms().max(1);
    if let Some(map_lk) = WIN_VBLANK_SLOTS.get()
        && let Ok(map) = map_lk.lock()
    {
        for slot in map.values() {
            let missing_frame = slot.latest_seq.load(Ordering::Acquire) == 0
                || slot
                    .latest
                    .lock()
                    .map(|g| g.is_none())
                    .unwrap_or(true);
            let prev_poll = slot.last_poll_ms.load(Ordering::Acquire);
            if missing_frame && prev_poll != 0 {
                slot.last_poll_ms.store(now_ms, Ordering::Release);
            }
            if (missing_frame || prev_poll != 0)
                && let Ok(mut ready) = slot.wake_pair.0.lock()
            {
                *ready = true;
                slot.wake_pair.1.notify_all();
            }
        }
    }
}
pub fn take_captured_video(_after_seq: u32) -> Option<(bool, u32, u32, u32, bool, Vec<u8>)> {
    None
}
pub fn take_captured_h264(_after_seq: u32) -> Option<(u32, u32, u32, bool, Vec<u8>)> {
    None
}

pub fn latest_capture_seq_for(monitor: &DesktopMonitorInfo, fps: u32) -> u32 {
    ensure_capture_started(monitor, fps);
    lookup_win_vblank_slot(&monitor.id)
        .map(|s| s.latest_seq.load(Ordering::Acquire))
        .unwrap_or(0)
}

#[allow(clippy::type_complexity)]
pub fn latest_captured_rgba_arc(
    monitor: &DesktopMonitorInfo,
    fps: u32,
) -> Option<(u32, u32, u32, u16, std::sync::Arc<Vec<u8>>)> {
    ensure_capture_started(monitor, fps);
    let slot = get_or_spawn_win_vblank_slot(monitor);
    slot.last_poll_ms
        .store(win_monotonic_ms().max(1), Ordering::Release);
    let mut guard = slot.latest.lock().ok()?;
    if guard.is_none() && !cfg!(test) {
        if let Ok(mut ready) = slot.wake_pair.0.lock() {
            *ready = true;
            slot.wake_pair.1.notify_all();
        }
        let wait_ms: u64 = if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
            && is_secure_desktop_active_cached()
            && !crate::win_service::is_uac_bridge_available_fast()
        {
            20
        } else {
            320
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
        while guard.is_none() {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let (ng, timeout_res) = slot
                .ready_cv
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .ok()?;
            guard = ng;
            if timeout_res.timed_out() {
                break;
            }
        }
    }
    let f = guard.as_ref()?;
    Some((f.width, f.height, f.seq, 0, std::sync::Arc::clone(&f.rgba)))
}

pub fn last_capture_tenths_ms_for(monitor_id: &str) -> Option<u16> {
    lookup_win_vblank_slot(monitor_id)
        .map(|s| s.last_capture_tenths_ms.load(Ordering::Relaxed))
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

unsafe fn query_mmdevice_id_string(
    device: &windows::Win32::Media::Audio::IMMDevice,
) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    unsafe {
        let raw = device.GetId().ok()?;
        if raw.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *raw.0.add(len) != 0 && len < 512 {
            len += 1;
        }
        let id = String::from_utf16_lossy(std::slice::from_raw_parts(raw.0, len));
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        Some(id)
    }
}

fn ensure_win_wasapi_loopback_worker() {
    if WIN_AUDIO_WORKER_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuku-win-wasapi".into())
        .spawn(|| {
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
            let ring_lock = WIN_AUDIO_RING.get_or_init(|| {
                std::sync::Mutex::new(std::collections::VecDeque::with_capacity(32))
            });

            // Keep `ImaAdpcmStereoEncoder` across endpoint hotplugs & idle pauses so its 32-bit
            // packet `seq` header stays strictly monotonic and `take_captured_audio(after_seq)`
            // never drops audio after plugging/unplugging Bluetooth or USB headphones!
            let mut encoder = kuku_proto::ImaAdpcmStereoEncoder::new(24_000);
            let mut accum: Vec<i16> = Vec::with_capacity(1920);
            let mut enumerator_opt: Option<IMMDeviceEnumerator> = None;
            let mut open_fail_streak: u8 = 0;

            loop {
                if win_monotonic_ms()
                    .saturating_sub(WIN_AUDIO_LAST_POLL_MS.load(Ordering::Relaxed))
                    > 4_000
                {
                    open_fail_streak = 0;
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    continue;
                }

                if enumerator_opt.is_none() {
                    enumerator_opt = unsafe {
                        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
                    };
                }
                let Some(ref enumerator) = enumerator_opt else {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    continue;
                };

                let init_res: Result<(IAudioClient, IAudioCaptureClient, String), ()> = unsafe {
                    (|| {
                        let device = enumerator
                            .GetDefaultAudioEndpoint(eRender, eConsole)
                            .map_err(|_| ())?;
                        let dev_id = query_mmdevice_id_string(&device).unwrap_or_default();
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
                        Ok((audio_client, cap_client, dev_id))
                    })()
                };

                let Ok((audio_client, cap_client, active_dev_id)) = init_res else {
                    open_fail_streak = open_fail_streak.saturating_add(1);
                    if open_fail_streak >= 4 {
                        enumerator_opt = None;
                    }
                    let backoff_ms = match open_fail_streak {
                        1 => 40,
                        2 => 120,
                        _ => 450,
                    };
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                    continue;
                };
                open_fail_streak = 0;
                accum.clear();
                let mut silent_frame_streak: u32 = 0;

                let mut last_default_check_ms = win_monotonic_ms();
                loop {
                    let now_ms = win_monotonic_ms();
                    if now_ms.saturating_sub(WIN_AUDIO_LAST_POLL_MS.load(Ordering::Relaxed)) > 4_000
                    {
                        unsafe {
                            let _ = audio_client.Stop();
                        }
                        break;
                    }

                    // Live hotplug check (every 250ms): detect when Windows switches the default
                    // render endpoint (e.g. connecting Bluetooth/USB headphones while motherboard
                    // speakers stay valid and silent) and switch immediately with 0ms gap!
                    if !active_dev_id.is_empty()
                        && now_ms.saturating_sub(last_default_check_ms) >= 250
                    {
                        last_default_check_ms = now_ms;
                        let switched = unsafe {
                            enumerator
                                .GetDefaultAudioEndpoint(eRender, eConsole)
                                .ok()
                                .and_then(|d| query_mmdevice_id_string(&d))
                                .is_some_and(|cur_id| !cur_id.is_empty() && cur_id != active_dev_id)
                        };
                        if switched {
                            unsafe {
                                let _ = audio_client.Stop();
                            }
                            break;
                        }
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
                        if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                            || data_ptr.is_null()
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
                            let is_digital_silence = frame_slice.iter().all(|&s| s == 0);
                            if is_digital_silence {
                                silent_frame_streak = silent_frame_streak.saturating_add(1);
                            } else {
                                silent_frame_streak = 0;
                            }
                            // Gate pure digital silence after a 200ms (10 × 20ms) tail so idle
                            // desktops stop encoding & sending 50 silent ADPCM packets/sec.
                            if silent_frame_streak <= 10
                                && let Some(pkt) = encoder.encode_frame(frame_slice)
                            {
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
                        // `AUDCLNT_E_DEVICE_INVALIDATED` / endpoint unplugged: stop cleanly and
                        // re-open the new default render endpoint after a brief 25ms settle.
                        unsafe {
                            let _ = audio_client.Stop();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(25));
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
    set_win_high_res_timer_active(true);
}

/// Returns the latest VBlank-captured RGBA8888 frame for `monitor` (waking the monitor's
/// dedicated VBlank worker if idle).
pub fn capture_monitor_rgba_now(
    monitor: &DesktopMonitorInfo,
) -> Option<(u32, u32, u32, Vec<u8>)> {
    let (w, h, seq, _rot, rgba_arc) = latest_captured_rgba_arc(monitor, 60)?;
    Some((w, h, seq, (*rgba_arc).clone()))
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
    let prev_ms = WIN_SECURE_DESK_CACHE_MS.load(Ordering::Acquire);
    if prev_ms > 0 && now_ms.saturating_sub(prev_ms) < 48 {
        return WIN_SECURE_DESK_CACHE_VAL.load(Ordering::Acquire);
    }
    is_secure_desktop_active()
}

fn send_inputs(inputs: &[INPUT]) -> bool {
    if inputs.is_empty() || cfg!(test) {
        return true;
    }
    unsafe {
        let sent = SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        );
        if sent == 0 && IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
            let _ = sync_calling_thread_to_input_desktop();
            return SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            ) > 0;
        }
        sent > 0
    }
}

pub fn dispatch_input(
    monitor: &DesktopMonitorInfo,
    state: &mut DesktopInputState,
    packet: &KrpInputPacket,
) -> Result<(), String> {
    enter_per_monitor_dpi_v2_thread();
    if !matches!(packet, KrpInputPacket::ReleaseAll) {
        WIN_LAST_INPUT_AT_MS.store(win_monotonic_ms(), Ordering::Relaxed);
    }
    if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
        if is_secure_desktop_active_cached() {
            if !WIN_INPUT_WAS_SECURE_DESKTOP.swap(true, Ordering::SeqCst) {
                let _ = release_all_modifiers_with_state(None);
            }
            state.last_buttons = 0;
            state.held_modifier_mask = 0;
            if !crate::win_service::uac_bridge_dispatch_input(monitor, packet) {
                crate::win_service::nudge_ensure_uac_service_async();
            }
            return Ok(());
        } else if WIN_INPUT_WAS_SECURE_DESKTOP.swap(false, Ordering::SeqCst) {
            reset_win_capture_caches();
            let _ = release_all_modifiers_with_state(None);
            state.last_buttons = 0;
            state.held_modifier_mask = 0;
        }
    }
    let mut send_blocked = false;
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
                let resolve_rect = |mon: &DesktopMonitorInfo| -> Option<RECT> {
                    if mon.native_id == 0 {
                        return None;
                    }
                    let mut mi: MONITORINFOEXW = unsafe { zeroed() };
                    mi.cb_size = size_of::<MONITORINFOEXW>() as u32;
                    let hmon = mon.native_id as usize as *mut c_void;
                    (unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0).then_some(mi.rc_monitor)
                };
                let rc = if monitor.id == super::ALL_MONITORS_TARGET_ID {
                    let vb = super::compute_virtual_desktop_bounds(&list_monitors())
                        .unwrap_or_else(|| monitor.clone());
                    RECT {
                        left: vb.origin_x,
                        top: vb.origin_y,
                        right: vb.origin_x + (vb.width as i32),
                        bottom: vb.origin_y + (vb.height as i32),
                    }
                } else {
                    resolve_rect(monitor)
                        .or_else(|| {
                            // Stale HMONITOR after hotplug / DPI / mode switch: refresh immediately
                            if let Some(mc) = WIN_MONITOR_CACHE.get()
                                && let Ok(mut g) = mc.lock()
                            {
                                *g = None;
                            }
                            let refreshed = list_monitors();
                            refreshed
                                .iter()
                                .find(|m| m.id == monitor.id)
                                .or_else(|| refreshed.first())
                                .map(|m| RECT {
                                    left: m.origin_x,
                                    top: m.origin_y,
                                    right: m.origin_x + (m.width as i32),
                                    bottom: m.origin_y + (m.height as i32),
                                })
                        })
                        .unwrap_or(RECT {
                            left: monitor.origin_x,
                            top: monitor.origin_y,
                            right: monitor.origin_x + (monitor.width as i32),
                            bottom: monitor.origin_y + (monitor.height as i32),
                        })
                };
                let mw = (rc.right - rc.left).max(1) as f64;
                let mh = (rc.bottom - rc.top).max(1) as f64;
                let nx = (*x_or_dx).clamp(0, 65_535) as f64 / 65_535.0;
                let ny = (*y_or_dy).clamp(0, 65_535) as f64 / 65_535.0;
                let target_x = ((rc.left as f64) + nx * (mw - 1.0).max(0.0)).round() as i64;
                let target_y = ((rc.top as f64) + ny * (mh - 1.0).max(0.0)).round() as i64;

                let vx = i64::from(unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) });
                let vy = i64::from(unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) });
                let vw = i64::from((unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }).max(1));
                let vh = i64::from((unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }).max(1));
                let rel_x = (target_x - vx).clamp(0, vw - 1);
                let rel_y = (target_y - vy).clamp(0, vh - 1);
                // Exact 64-bit integer pixel-center inverse of win32k's `vx + (ax * vw) / 65536`
                let ax = (((rel_x * 65_536) + 32_768 + (vw - 1)) / vw).clamp(0, 65_535) as i32;
                let ay = (((rel_y * 65_536) + 32_768 + (vh - 1)) / vh).clamp(0, 65_535) as i32;
                flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
                (ax, ay)
            };
            let prev = state.last_buttons;
            let cur = *buttons;
            let changed = prev ^ cur;
            let mut btn_flags = 0u32;
            if (changed & 0x01) != 0 {
                if (cur & 0x01) != 0 {
                    btn_flags |= MOUSEEVENTF_LEFTDOWN;
                    if !cfg!(test) {
                        let down_pt = if !*relative {
                            let (mx, my) =
                                super::map_pointer_to_monitor(monitor, *x_or_dx, *y_or_dy);
                            POINT {
                                x: mx.round() as i32,
                                y: my.round() as i32,
                            }
                        } else {
                            let mut pt = POINT { x: 0, y: 0 };
                            unsafe {
                                let _ = GetCursorPos(&mut pt);
                            }
                            pt
                        };
                        WIN_DRAG_DOWN_X.store(down_pt.x, Ordering::Relaxed);
                        WIN_DRAG_DOWN_Y.store(down_pt.y, Ordering::Relaxed);
                        WIN_DRAG_LEFT_HELD.store(true, Ordering::Relaxed);
                    }
                } else {
                    btn_flags |= MOUSEEVENTF_LEFTUP;
                    WIN_DRAG_LEFT_HELD.store(false, Ordering::Relaxed);
                }
            }
            if (changed & 0x02) != 0 {
                btn_flags |= if (cur & 0x02) != 0 {
                    MOUSEEVENTF_RIGHTDOWN
                } else {
                    MOUSEEVENTF_RIGHTUP
                };
            }
            if (changed & 0x04) != 0 {
                btn_flags |= if (cur & 0x04) != 0 {
                    MOUSEEVENTF_MIDDLEDOWN
                } else {
                    MOUSEEVENTF_MIDDLEUP
                };
            }
            state.last_buttons = cur;
            let mut batch = Vec::with_capacity(4);
            if !*relative && btn_flags != 0 {
                // Separate absolute pointer positioning from button down/up so XAML / WinUI
                // controls (such as `consent.exe` UAC prompts) update hover hit-testing before click!
                batch.push(INPUT {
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
                });
                batch.push(INPUT {
                    r#type: INPUT_MOUSE,
                    u: INPUT_UNION {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouse_data: 0,
                            dw_flags: MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | btn_flags,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                });
            } else {
                batch.push(INPUT {
                    r#type: INPUT_MOUSE,
                    u: INPUT_UNION {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouse_data: 0,
                            dw_flags: flags | btn_flags,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                });
            }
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
            if !send_inputs(&batch) {
                send_blocked = true;
            }
        }
        KrpInputPacket::Multitouch { normalized, slots } => {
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
            ..
        } => {
            let (v_opt, h_opt) = compute_windows_wheel_deltas(*line_units, *dx, *dy);
            let mut batch = Vec::with_capacity(2);
            if let Some(v) = v_opt {
                batch.push(INPUT {
                    r#type: INPUT_MOUSE,
                    u: INPUT_UNION {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouse_data: v as u32,
                            dw_flags: MOUSEEVENTF_WHEEL,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                });
            }
            if let Some(h) = h_opt {
                batch.push(INPUT {
                    r#type: INPUT_MOUSE,
                    u: INPUT_UNION {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouse_data: h as u32,
                            dw_flags: MOUSEEVENTF_HWHEEL,
                            time: 0,
                            dw_extra_info: 0,
                        },
                    },
                });
            }
            if !send_inputs(&batch) {
                send_blocked = true;
            }
        }
        KrpInputPacket::TrackpadGesture {
            kind,
            phase,
            value,
            ..
        } => {
            use kuku_proto::{TrackpadGestureKind, TrackpadGesturePhase};
            match kind {
                TrackpadGestureKind::Magnify => {
                    match phase {
                        TrackpadGesturePhase::Began => {
                            state.pinch_zoom_accum = *value;
                        }
                        TrackpadGesturePhase::Changed | TrackpadGesturePhase::None => {
                            state.pinch_zoom_accum += *value;
                        }
                        TrackpadGesturePhase::Ended | TrackpadGesturePhase::Cancelled => {
                            state.pinch_zoom_accum += *value;
                        }
                        TrackpadGesturePhase::MayBegin => {}
                    }
                    if state.pinch_zoom_accum.abs() >= 0.015 {
                        let wheel_delta =
                            (state.pinch_zoom_accum * 480.0).round().clamp(-960.0, 960.0) as i32;
                        state.pinch_zoom_accum = 0.0;
                        if wheel_delta != 0 && !cfg!(test) {
                            let need_ctrl = (state.held_modifier_mask & 0x11) == 0;
                            let mut batch = Vec::with_capacity(3);
                            if need_ctrl {
                                batch.push(make_vk_input(0xA2, 0xE0, true));
                            }
                            batch.push(INPUT {
                                r#type: INPUT_MOUSE,
                                u: INPUT_UNION {
                                    mi: MOUSEINPUT {
                                        dx: 0,
                                        dy: 0,
                                        mouse_data: wheel_delta as u32,
                                        dw_flags: MOUSEEVENTF_WHEEL,
                                        time: 0,
                                        dw_extra_info: 0,
                                    },
                                },
                            });
                            if need_ctrl {
                                batch.push(make_vk_input(0xA2, 0xE0, false));
                            }
                            if !send_inputs(&batch) {
                                send_blocked = true;
                            }
                        }
                    }
                    if matches!(
                        phase,
                        TrackpadGesturePhase::Ended | TrackpadGesturePhase::Cancelled
                    ) {
                        state.pinch_zoom_accum = 0.0;
                    }
                }
                TrackpadGestureKind::Rotate => {}
                TrackpadGestureKind::SmartMagnify => {
                    if !send_vk_chord(&[0x11, 0x30]) {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::SwipeNav => {
                    if (*value < -0.05 && !send_vk_tap(0xA6))
                        || (*value > 0.05 && !send_vk_tap(0xA7))
                    {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::MissionControl | TrackpadGestureKind::AppExpose => {
                    if !send_vk_chord(&[0x5B, 0x09]) {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::SwitchSpace => {
                    if (*value < -0.05 && !send_vk_chord(&[0x11, 0x5B, 0x25]))
                        || (*value > 0.05 && !send_vk_chord(&[0x11, 0x5B, 0x27]))
                    {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::Launchpad => {
                    if !send_vk_tap(0x5B) {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::ShowDesktop => {
                    if !send_vk_chord(&[0x5B, 0x44]) {
                        send_blocked = true;
                    }
                }
                TrackpadGestureKind::LookupQuickLook => {
                    if !send_vk_tap(0x20) {
                        send_blocked = true;
                    }
                }
            }
        }
        KrpInputPacket::HidKey {
            usb_hid_usage,
            pressed,
            modifiers,
            lock_flags,
        } => {
            let reconcile_lock_key = |vk: u16,
                                      hid: u16,
                                      want_on: bool,
                                      now_ms: u64,
                                      slot: &mut Option<(bool, u64)>,
                                      out: &mut Vec<INPUT>| {
                if cfg!(test) {
                    return;
                }
                let os_on = (unsafe { GetKeyState(i32::from(vk)) } & 1) != 0;
                if let Some((pend_want, ts_ms)) = *slot {
                    if os_on == pend_want {
                        *slot = None;
                    } else if pend_want == want_on && now_ms.saturating_sub(ts_ms) < 250 {
                        return;
                    }
                }
                if os_on != want_on {
                    out.push(make_vk_input(vk, hid, true));
                    out.push(make_vk_input(vk, hid, false));
                    *slot = Some((want_on, now_ms));
                }
            };

            if *usb_hid_usage == 0x39
                && (*lock_flags & kuku_proto::HID_LOCK_FLAG_CAPS_SYNC) != 0
            {
                let want_on = (*lock_flags & kuku_proto::HID_LOCK_FLAG_CAPS_ON) != 0;
                let mut batch = Vec::with_capacity(2);
                reconcile_lock_key(
                    0x14,
                    0x39,
                    want_on,
                    win_monotonic_ms(),
                    &mut state.pending_caps_sync,
                    &mut batch,
                );
                if !batch.is_empty() && !send_inputs(&batch) {
                    send_blocked = true;
                }
            } else if *usb_hid_usage == 0x53
                && (*lock_flags & kuku_proto::HID_LOCK_FLAG_NUM_SYNC) != 0
            {
                let want_on = (*lock_flags & kuku_proto::HID_LOCK_FLAG_NUM_ON) != 0;
                let mut batch = Vec::with_capacity(2);
                reconcile_lock_key(
                    0x90,
                    0x53,
                    want_on,
                    win_monotonic_ms(),
                    &mut state.pending_num_sync,
                    &mut batch,
                );
                if !batch.is_empty() && !send_inputs(&batch) {
                    send_blocked = true;
                }
            } else if (0xE0..=0xE7).contains(usb_hid_usage) {
                let bit = 1u8 << (*usb_hid_usage - 0xE0);
                if *pressed {
                    state.held_modifier_mask |= bit;
                } else {
                    state.held_modifier_mask &= !bit;
                }
                if let Some(vk) = hid_usage_to_windows_vk(*usb_hid_usage)
                    && !send_inputs(&[make_vk_input(vk, *usb_hid_usage, *pressed)])
                {
                    send_blocked = true;
                }
            } else if let Some(vk) = hid_usage_to_windows_vk(*usb_hid_usage) {
                let mut batch: Vec<INPUT> = Vec::with_capacity(8);
                if *pressed && *lock_flags != 0 {
                    let now_ms = win_monotonic_ms();
                    if (0x04..=0x1D).contains(usb_hid_usage)
                        && (*modifiers & 0xDD) == 0
                        && (*lock_flags & kuku_proto::HID_LOCK_FLAG_CAPS_SYNC) != 0
                    {
                        reconcile_lock_key(
                            0x14,
                            0x39,
                            (*lock_flags & kuku_proto::HID_LOCK_FLAG_CAPS_ON) != 0,
                            now_ms,
                            &mut state.pending_caps_sync,
                            &mut batch,
                        );
                    }
                    if (0x59..=0x63).contains(usb_hid_usage)
                        && (*lock_flags & kuku_proto::HID_LOCK_FLAG_NUM_SYNC) != 0
                    {
                        reconcile_lock_key(
                            0x90,
                            0x53,
                            (*lock_flags & kuku_proto::HID_LOCK_FLAG_NUM_ON) != 0,
                            now_ms,
                            &mut state.pending_num_sync,
                            &mut batch,
                        );
                    }
                }
                let ok = if *pressed && *modifiers != 0 {
                    const MOD_TABLE: [(u8, u8, u16, u16); 8] = [
                        (0x01, 0x01 | 0x10, 0xA2, 0xE0), // LCtrl
                        (0x02, 0x02 | 0x20, 0xA0, 0xE1), // LShift
                        (0x04, 0x04 | 0x40, 0xA4, 0xE2), // LAlt
                        (0x08, 0x08 | 0x80, 0x5B, 0xE3), // LWin
                        (0x10, 0x10, 0xA3, 0xE4),        // RCtrl
                        (0x20, 0x20, 0xA1, 0xE5),        // RShift
                        (0x40, 0x40, 0xA5, 0xE6),        // RAlt
                        (0x80, 0x80, 0x5C, 0xE7),        // RWin
                    ];
                    let mut transient: Vec<(u16, u16)> = Vec::new();
                    for &(req_bit, sat_mask, mod_vk, mod_hid) in &MOD_TABLE {
                        if (*modifiers & req_bit) != 0
                            && (state.held_modifier_mask & sat_mask) == 0
                        {
                            transient.push((mod_vk, mod_hid));
                        }
                    }
                    for &(mod_vk, mod_hid) in &transient {
                        batch.push(make_vk_input(mod_vk, mod_hid, true));
                    }
                    batch.push(make_vk_input(vk, *usb_hid_usage, true));
                    for &(mod_vk, mod_hid) in transient.iter().rev() {
                        batch.push(make_vk_input(mod_vk, mod_hid, false));
                    }
                    send_inputs(&batch)
                } else if !batch.is_empty() {
                    batch.push(make_vk_input(vk, *usb_hid_usage, *pressed));
                    send_inputs(&batch)
                } else {
                    send_inputs(&[make_vk_input(vk, *usb_hid_usage, *pressed)])
                };
                if !ok {
                    send_blocked = true;
                }
            }
        }
        KrpInputPacket::TextCommit(text) => {
            if text.is_empty() {
                return Ok(());
            }
            let (total_u16, has_ctrl_vk, chunks) = build_win_text_commit_chunks(text);
            if chunks.is_empty() {
                return Ok(());
            }
            if cfg!(test) {
                return Ok(());
            }

            // 1. Temporarily release any held/stuck Ctrl/Alt/Shift/Win modifiers so `KEYEVENTF_UNICODE`
            //    and `VK_RETURN` / `VK_TAB` / `VK_BACK` are never misinterpreted as Ctrl+Enter / shortcuts.
            const HELD_MOD_VKS: [(u8, u16, u16); 8] = [
                (0x01, 0xA2, 0xE0), // LCtrl
                (0x02, 0xA0, 0xE1), // LShift
                (0x04, 0xA4, 0xE2), // LAlt
                (0x08, 0x5B, 0xE3), // LWin
                (0x10, 0xA3, 0xE4), // RCtrl
                (0x20, 0xA1, 0xE5), // RShift
                (0x40, 0xA5, 0xE6), // RAlt
                (0x80, 0x5C, 0xE7), // RWin
            ];
            let saved_mask = state.held_modifier_mask;
            let mut mod_release = Vec::new();
            for &(bit, vk, hid) in &HELD_MOD_VKS {
                if (saved_mask & bit) != 0 {
                    mod_release.push(make_vk_input(vk, hid, false));
                }
            }
            if saved_mask == 0 {
                for &(vk, hid) in &[
                    (0xA2u16, 0xE0u16),
                    (0xA3, 0xE4),
                    (0xA4, 0xE2),
                    (0xA5, 0xE6),
                    (0x5B, 0xE3),
                    (0x5C, 0xE7),
                ] {
                    if (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0 {
                        mod_release.push(make_vk_input(vk, hid, false));
                    }
                }
            }
            let mut local_uipi_blocked =
                !mod_release.is_empty() && !send_inputs(&mod_release);

            if !local_uipi_blocked {
                // 2. Cancel active IME composition window when emitting VK_RETURN / VK_TAB / VK_BACK
                //    and check if the target window (`mstsc.exe`, `conhost`, `WindowsTerminal`) requires pacing.
                let (focus_hwnd, is_paced_wnd) = inspect_foreground_for_text_commit();
                let _ime_guard = if has_ctrl_vk {
                    ScopedWinImeSuspend::try_suspend(focus_hwnd)
                } else {
                    None
                };

                // 3. Chunked & paced `SendInput` (`<= 16` UTF-16 units / `<= 32` `INPUT`s per call, `3ms` sleep
                //    when `total_u16 > 20` or targeting nested RDP `TscShellContainerClass` / Console hosts).
                let pace = total_u16 > 20 || is_paced_wnd;
                for (idx, chunk) in chunks.iter().enumerate() {
                    if idx > 0 && pace {
                        std::thread::sleep(std::time::Duration::from_millis(3));
                    }
                    if !send_inputs(chunk) {
                        if idx == 0 {
                            local_uipi_blocked = true;
                        } else {
                            WIN_SECURE_DESK_CACHE_MS.store(0, Ordering::Relaxed);
                        }
                        break;
                    }
                }

                // 4. Restore intentionally held modifiers in `state.held_modifier_mask`, if any.
                if !local_uipi_blocked && saved_mask != 0 {
                    let mut mod_restore = Vec::new();
                    for &(bit, vk, hid) in &HELD_MOD_VKS {
                        if (saved_mask & bit) != 0 {
                            mod_restore.push(make_vk_input(vk, hid, true));
                        }
                    }
                    if !mod_restore.is_empty() {
                        let _ = send_inputs(&mod_restore);
                    }
                }
            }
            if local_uipi_blocked {
                send_blocked = true;
            }
        }
        KrpInputPacket::NavAction(NavActionCode::LockScreen) => {
            unsafe {
                LockWorkStation();
            }
        }
        KrpInputPacket::NavAction(NavActionCode::Back) => {
            send_blocked |= !send_vk_tap(0x1B);
        }
        KrpInputPacket::ReleaseAll => {
            send_blocked |= !release_all_modifiers_with_state(Some(state));
        }
        _ => {}
    }
    if send_blocked && !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
        WIN_SECURE_DESK_CACHE_MS.store(0, Ordering::Relaxed);
        if !crate::win_service::uac_bridge_dispatch_input(monitor, packet) {
            crate::win_service::nudge_ensure_uac_service_async();
        }
    }
    Ok(())
}

fn release_all_modifiers_with_state(state: Option<&mut DesktopInputState>) -> bool {
    if cfg!(test) {
        if let Some(st) = state {
            st.last_buttons = 0;
            st.multitouch_down = false;
            st.held_modifier_mask = 0;
            st.fn_globe_held = false;
            st.pinch_zoom_accum = 0.0;
        }
        return true;
    }
    const SPECIFIC_MOD_VKS: [(u16, u16); 8] = [
        (0xA2, 0xE0), // VK_LCONTROL
        (0xA3, 0xE4), // VK_RCONTROL
        (0xA0, 0xE1), // VK_LSHIFT
        (0xA1, 0xE5), // VK_RSHIFT
        (0xA4, 0xE2), // VK_LMENU
        (0xA5, 0xE6), // VK_RMENU
        (0x5B, 0xE3), // VK_LWIN
        (0x5C, 0xE7), // VK_RWIN
    ];
    const GENERIC_MOD_VKS: [u16; 3] = [
        0x11, // VK_CONTROL
        0x10, // VK_SHIFT
        0x12, // VK_MENU
    ];
    let mut batch = Vec::with_capacity(24);
    for &(vk, hid) in &SPECIFIC_MOD_VKS {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), 0) } as u16;
        let ext = if super::is_windows_extended_vk(vk, hid) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        if scan != 0 {
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                u: INPUT_UNION {
                    ki: KEYBDINPUT {
                        w_vk: 0,
                        w_scan: scan,
                        dw_flags: KEYEVENTF_KEYUP | KEYEVENTF_SCANCODE | ext,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            });
        }
        batch.push(INPUT {
            r#type: INPUT_KEYBOARD,
            u: INPUT_UNION {
                ki: KEYBDINPUT {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: KEYEVENTF_KEYUP | ext,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }
    for &vk in &GENERIC_MOD_VKS {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), 0) } as u16;
        batch.push(INPUT {
            r#type: INPUT_KEYBOARD,
            u: INPUT_UNION {
                ki: KEYBDINPUT {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: KEYEVENTF_KEYUP,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }

    const MOUSEEVENTF_XUP: u32 = 0x0100;
    let held_btns = if let Some(st) = state {
        let b = st.last_buttons;
        st.last_buttons = 0;
        st.multitouch_down = false;
        st.held_modifier_mask = 0;
        st.fn_globe_held = false;
        st.pinch_zoom_accum = 0.0;
        b
    } else {
        let mut b = 0u8;
        unsafe {
            if (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 {
                b |= 0x01;
            }
            if (GetAsyncKeyState(0x02) as u16 & 0x8000) != 0 {
                b |= 0x02;
            }
            if (GetAsyncKeyState(0x04) as u16 & 0x8000) != 0 {
                b |= 0x04;
            }
            if (GetAsyncKeyState(0x05) as u16 & 0x8000) != 0 {
                b |= 0x08;
            }
            if (GetAsyncKeyState(0x06) as u16 & 0x8000) != 0 {
                b |= 0x10;
            }
        }
        b
    };
    let mut mouse_up_flags = 0u32;
    if (held_btns & 0x01) != 0 {
        mouse_up_flags |= MOUSEEVENTF_LEFTUP;
    }
    if (held_btns & 0x02) != 0 {
        mouse_up_flags |= MOUSEEVENTF_RIGHTUP;
    }
    if (held_btns & 0x04) != 0 {
        mouse_up_flags |= MOUSEEVENTF_MIDDLEUP;
    }
    if mouse_up_flags != 0 {
        batch.push(INPUT {
            r#type: INPUT_MOUSE,
            u: INPUT_UNION {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouse_data: 0,
                    dw_flags: mouse_up_flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }
    if (held_btns & 0x08) != 0 {
        batch.push(INPUT {
            r#type: INPUT_MOUSE,
            u: INPUT_UNION {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouse_data: 1,
                    dw_flags: MOUSEEVENTF_XUP,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }
    if (held_btns & 0x10) != 0 {
        batch.push(INPUT {
            r#type: INPUT_MOUSE,
            u: INPUT_UNION {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouse_data: 2,
                    dw_flags: MOUSEEVENTF_XUP,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }
    send_inputs(&batch)
}

/// Unconditionally releases all held Win32 keyboard modifiers (`Ctrl`, `Shift`, `Alt`, `Win`)
/// and mouse buttons (`docs/11` §8.4).
pub fn release_all_modifiers() {
    enter_per_monitor_dpi_v2_thread();
    if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) && is_secure_desktop_active_cached() {
        if let Some(mon) = list_monitors().into_iter().next() {
            let _ =
                crate::win_service::uac_bridge_dispatch_input(&mon, &KrpInputPacket::ReleaseAll);
        }
        let _ = release_all_modifiers_with_state(None);
        return;
    }
    if !release_all_modifiers_with_state(None) && !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
    {
        WIN_SECURE_DESK_CACHE_MS.store(0, Ordering::Relaxed);
        if let Some(mon) = list_monitors().into_iter().next()
            && !crate::win_service::uac_bridge_dispatch_input(&mon, &KrpInputPacket::ReleaseAll)
        {
            crate::win_service::nudge_ensure_uac_service_async();
        }
    }
}

/// Converts KRP wheel scroll deltas into Win32 `MOUSEEVENTF_WHEEL` / `MOUSEEVENTF_HWHEEL` `mouseData`:
/// - `line_units == true`: `1.0` line = `120` (`WHEEL_DELTA`),
/// - `line_units == false`: `1.0` pixel/detent unit = `1` (`dy = -120.0` -> `-120` = 1 notch down,
///   eliminating the previous 3x vertical over-amplification),
/// - Negates `dx` for `MOUSEEVENTF_HWHEEL` because Win32 `MOUSEEVENTF_HWHEEL > 0` scrolls RIGHT
///   whereas KRP wire `dx` uses `-deltaX` (`dx < 0` = scroll RIGHT).
fn compute_windows_wheel_deltas(
    line_units: bool,
    dx: f32,
    dy: f32,
) -> (Option<i32>, Option<i32>) {
    let scale = if line_units { 120.0_f32 } else { 1.0_f32 };
    let v_delta = if dy.is_finite() && dy.abs() > 0.01 {
        let r = (dy * scale).round() as i32;
        Some(if r != 0 {
            r
        } else if dy > 0.0 {
            1
        } else {
            -1
        })
    } else {
        None
    };
    let h_delta = if dx.is_finite() && dx.abs() > 0.01 {
        let neg_dx = -dx;
        let r = (neg_dx * scale).round() as i32;
        Some(if r != 0 {
            r
        } else if neg_dx > 0.0 {
            1
        } else {
            -1
        })
    } else {
        None
    };
    (v_delta, h_delta)
}

fn make_unicode_input(unit: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        u: INPUT_UNION {
            ki: KEYBDINPUT {
                w_vk: 0,
                w_scan: unit,
                dw_flags: if key_up {
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                } else {
                    KEYEVENTF_UNICODE
                },
                time: 0,
                dw_extra_info: 0,
            },
        },
    }
}

/// Segments `TextCommit` text into `SendInput` chunks of at most `16` UTF-16 code units (`<= 32`
/// `INPUT` structs per chunk), preserving surrogate pairs intact in `[hi_down, lo_down, lo_up, hi_up]`
/// order and isolating `VK_RETURN` (`\n`), `VK_TAB` (`\t`), and `VK_BACK` (`\x08` / `\x7f`).
fn build_win_text_commit_chunks(text: &str) -> (usize, bool, Vec<Vec<INPUT>>) {
    const MAX_CHUNK_UTF16_UNITS: usize = 16;
    let mut chunks: Vec<Vec<INPUT>> = Vec::new();
    let mut cur_chunk: Vec<INPUT> = Vec::with_capacity(MAX_CHUNK_UTF16_UNITS * 2);
    let mut cur_units = 0usize;
    let mut total_units = 0usize;
    let mut has_ctrl_vk = false;

    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' && chars.peek() == Some(&'\n') {
            let _ = chars.next();
        }
        let ctrl_vk = match ch {
            '\r' | '\n' => Some((0x0Du16, 0x28u16)), // VK_RETURN
            '\t' => Some((0x09, 0x2B)),              // VK_TAB
            '\x08' | '\x7f' => Some((0x08, 0x2A)),   // VK_BACK
            _ => None,
        };
        if let Some((vk, hid)) = ctrl_vk {
            has_ctrl_vk = true;
            if !cur_chunk.is_empty() {
                chunks.push(std::mem::take(&mut cur_chunk));
                cur_units = 0;
            }
            total_units += 1;
            chunks.push(vec![
                make_vk_input(vk, hid, true),
                make_vk_input(vk, hid, false),
            ]);
            continue;
        }

        let mut u16_buf = [0u16; 2];
        let encoded = ch.encode_utf16(&mut u16_buf);
        if cur_units + encoded.len() > MAX_CHUNK_UTF16_UNITS && !cur_chunk.is_empty() {
            chunks.push(std::mem::take(&mut cur_chunk));
            cur_units = 0;
        }
        if encoded.len() == 2 {
            let (hi, lo) = (encoded[0], encoded[1]);
            cur_chunk.push(make_unicode_input(hi, false));
            cur_chunk.push(make_unicode_input(lo, false));
            cur_chunk.push(make_unicode_input(lo, true));
            cur_chunk.push(make_unicode_input(hi, true));
        } else {
            let u = encoded[0];
            cur_chunk.push(make_unicode_input(u, false));
            cur_chunk.push(make_unicode_input(u, true));
        }
        cur_units += encoded.len();
        total_units += encoded.len();
    }
    if !cur_chunk.is_empty() {
        chunks.push(cur_chunk);
    }
    (total_units, has_ctrl_vk, chunks)
}

fn hwnd_class_requires_text_pacing(hwnd: *mut c_void) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let mut buf = [0u16; 96];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len as usize]);
    cls.eq_ignore_ascii_case("TscShellContainerClass")
        || cls.eq_ignore_ascii_case("InputCaptureWindow")
        || cls.eq_ignore_ascii_case("ConsoleWindowClass")
        || cls.eq_ignore_ascii_case("CASCADIA_HOSTING_WINDOW_CLASS")
}

fn inspect_foreground_for_text_commit() -> (*mut c_void, bool) {
    unsafe {
        let fg = GetForegroundWindow();
        let mut gti: GUITHREADINFO = zeroed();
        gti.cb_size = size_of::<GUITHREADINFO>() as u32;
        let focus = if GetGUIThreadInfo(0, &mut gti) != 0 && !gti.hwnd_focus.is_null() {
            gti.hwnd_focus
        } else {
            fg
        };
        let paced = hwnd_class_requires_text_pacing(fg)
            || (focus != fg && hwnd_class_requires_text_pacing(focus));
        (focus, paced)
    }
}

struct ScopedWinImeSuspend {
    ime_wnd: *mut c_void,
}

impl ScopedWinImeSuspend {
    fn try_suspend(focus_hwnd: *mut c_void) -> Option<Self> {
        if focus_hwnd.is_null() {
            return None;
        }
        type ImmGetDefaultImeWndFn = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
        static IMM_DEFAULT_WND_FN: std::sync::OnceLock<Option<ImmGetDefaultImeWndFn>> =
            std::sync::OnceLock::new();
        let get_ime_wnd = (*IMM_DEFAULT_WND_FN.get_or_init(|| unsafe {
            let dll = wide_z("imm32.dll");
            let hmod = LoadLibraryW(dll.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let proc = GetProcAddress(hmod, c"ImmGetDefaultIMEWnd".as_ptr());
            if proc.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*const c_void, ImmGetDefaultImeWndFn>(proc))
            }
        }))?;

        const WM_IME_CONTROL: u32 = 0x0283;
        const IMC_GETOPENSTATUS: usize = 0x0005;
        const IMC_SETOPENSTATUS: usize = 0x0006;
        const SMTO_ABORTIFHUNG: u32 = 0x0002;

        unsafe {
            let ime_wnd = get_ime_wnd(focus_hwnd);
            if ime_wnd.is_null() {
                return None;
            }
            let mut is_open: usize = 0;
            if SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                IMC_GETOPENSTATUS,
                0,
                SMTO_ABORTIFHUNG,
                40,
                &mut is_open,
            ) == 0
                || is_open == 0
            {
                return None;
            }
            let mut dummy: usize = 0;
            let _ = SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                IMC_SETOPENSTATUS,
                0,
                SMTO_ABORTIFHUNG,
                40,
                &mut dummy,
            );
            Some(Self { ime_wnd })
        }
    }
}

impl Drop for ScopedWinImeSuspend {
    fn drop(&mut self) {
        const WM_IME_CONTROL: u32 = 0x0283;
        const IMC_SETOPENSTATUS: usize = 0x0006;
        const SMTO_ABORTIFHUNG: u32 = 0x0002;
        let mut dummy: usize = 0;
        unsafe {
            let _ = SendMessageTimeoutW(
                self.ime_wnd,
                WM_IME_CONTROL,
                IMC_SETOPENSTATUS,
                1,
                SMTO_ABORTIFHUNG,
                40,
                &mut dummy,
            );
        }
    }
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

fn send_vk_tap(vk: u16) -> bool {
    if cfg!(test) {
        return true;
    }
    send_inputs(&[make_vk_input(vk, 0, true), make_vk_input(vk, 0, false)])
}

fn send_vk_chord(vks: &[u16]) -> bool {
    if cfg!(test) {
        return true;
    }
    let mut batch = Vec::with_capacity(vks.len() * 2);
    for &vk in vks {
        batch.push(make_vk_input(vk, 0, true));
    }
    for &vk in vks.iter().rev() {
        batch.push(make_vk_input(vk, 0, false));
    }
    send_inputs(&batch)
}

static WIN_STD_CURSORS: std::sync::OnceLock<[(usize, CursorShapeKind); 25]> =
    std::sync::OnceLock::new();
type WinCursorLru = std::collections::VecDeque<(usize, CursorShapeSync)>;
static WIN_LAST_CURSOR_CACHE: std::sync::OnceLock<std::sync::Mutex<WinCursorLru>> =
    std::sync::OnceLock::new();

fn win_std_cursors() -> &'static [(usize, CursorShapeKind); 25] {
    WIN_STD_CURSORS.get_or_init(|| unsafe {
        [
            (LoadCursorW(ptr::null_mut(), 32512) as usize, CursorShapeKind::Default),    // IDC_ARROW
            (LoadCursorW(ptr::null_mut(), 32649) as usize, CursorShapeKind::Pointer),    // IDC_HAND
            (LoadCursorW(ptr::null_mut(), 32513) as usize, CursorShapeKind::Text),       // IDC_IBEAM
            (LoadCursorW(ptr::null_mut(), 32515) as usize, CursorShapeKind::Crosshair),  // IDC_CROSS
            (LoadCursorW(ptr::null_mut(), 32646) as usize, CursorShapeKind::Grab),       // IDC_SIZEALL
            (LoadCursorW(ptr::null_mut(), 32640) as usize, CursorShapeKind::Grab),       // IDC_SIZE
            (LoadCursorW(ptr::null_mut(), 32644) as usize, CursorShapeKind::EwResize),   // IDC_SIZEWE
            (LoadCursorW(ptr::null_mut(), 32645) as usize, CursorShapeKind::NsResize),   // IDC_SIZENS
            (LoadCursorW(ptr::null_mut(), 32642) as usize, CursorShapeKind::NwseResize), // IDC_SIZENWSE
            (LoadCursorW(ptr::null_mut(), 32643) as usize, CursorShapeKind::NeswResize), // IDC_SIZENESW
            (LoadCursorW(ptr::null_mut(), 32648) as usize, CursorShapeKind::NotAllowed), // IDC_NO
            (LoadCursorW(ptr::null_mut(), 32514) as usize, CursorShapeKind::Wait),       // IDC_WAIT
            (LoadCursorW(ptr::null_mut(), 32650) as usize, CursorShapeKind::Wait),       // IDC_APPSTARTING
            (LoadCursorW(ptr::null_mut(), 32651) as usize, CursorShapeKind::Pointer),    // IDC_HELP
            (LoadCursorW(ptr::null_mut(), 32516) as usize, CursorShapeKind::NsResize),   // IDC_UPARROW
            (LoadCursorW(ptr::null_mut(), 32671) as usize, CursorShapeKind::Pointer),    // IDC_PIN
            (LoadCursorW(ptr::null_mut(), 32672) as usize, CursorShapeKind::Pointer),    // IDC_PERSON
            (LoadCursorW(ptr::null_mut(), 32652) as usize, CursorShapeKind::NsResize),   // Autoscroll NS
            (LoadCursorW(ptr::null_mut(), 32653) as usize, CursorShapeKind::EwResize),   // Autoscroll WE
            (LoadCursorW(ptr::null_mut(), 32654) as usize, CursorShapeKind::Grab),       // Autoscroll 4-way
            (LoadCursorW(ptr::null_mut(), 32655) as usize, CursorShapeKind::NsResize),   // Autoscroll N
            (LoadCursorW(ptr::null_mut(), 32656) as usize, CursorShapeKind::NsResize),   // Autoscroll S
            (LoadCursorW(ptr::null_mut(), 32657) as usize, CursorShapeKind::EwResize),   // Autoscroll W
            (LoadCursorW(ptr::null_mut(), 32658) as usize, CursorShapeKind::EwResize),   // Autoscroll E
            (LoadCursorW(ptr::null_mut(), 32663) as usize, CursorShapeKind::Grabbing),   // OLE Drag Hand
        ]
    })
}

const WIN_OCR_SLOTS: [u32; 16] = [
    32512, 32513, 32514, 32515, 32516, 32642, 32643, 32644, 32645, 32646, 32648, 32649, 32650,
    32651, 32631, 32640,
];

static WIN_BLANK_CURSOR_MASTER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static WIN_CURSOR_CLOAKED: std::sync::OnceLock<std::sync::Mutex<bool>> = std::sync::OnceLock::new();
static WIN_CURSOR_WATCHDOG_CHILD: std::sync::OnceLock<std::sync::Mutex<Option<std::process::Child>>> =
    std::sync::OnceLock::new();

fn win_cursor_cloak_lock_path() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| WIN_USER_DATA_DIR.get().cloned())
        .unwrap_or_else(std::env::temp_dir);
    base.join("KuKuRemote").join("cursor_cloak.lock")
}

fn is_windows_pid_alive(pid: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE
    }
}

fn kill_win_cursor_cloak_watchdog() {
    if let Some(lk) = WIN_CURSOR_WATCHDOG_CHILD.get()
        && let Ok(mut g) = lk.lock()
        && let Some(mut child) = g.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn spawn_win_cursor_cloak_watchdog(lock_path: &std::path::Path, pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let store = WIN_CURSOR_WATCHDOG_CHILD.get_or_init(|| std::sync::Mutex::new(None));
    let Ok(mut g) = store.lock() else {
        return;
    };
    if let Some(ref mut existing) = *g
        && matches!(existing.try_wait(), Ok(None))
    {
        return;
    }
    let escaped_lock = lock_path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$p=Get-Process -Id {pid} -ErrorAction SilentlyContinue;if($p){{$p.WaitForExit()}};if(Test-Path -LiteralPath '{escaped_lock}'){{$c=Get-Content -LiteralPath '{escaped_lock}' -Raw -ErrorAction SilentlyContinue;if($c -match '^{pid}:'){{Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public class K{{[DllImport(\"user32.dll\")]public static extern bool SystemParametersInfo(uint a,uint b,IntPtr c,uint d);}}';[K]::SystemParametersInfo(0x0057,0,[IntPtr]::Zero,0)|Out-Null;Remove-Item -LiteralPath '{escaped_lock}' -Force -ErrorAction SilentlyContinue}}}}"
    );
    if let Ok(child) = std::process::Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        *g = Some(child);
    }
}

pub fn supports_host_cursor_cloak() -> bool {
    true
}

pub fn is_virtual_display_ready() -> bool {
    has_windows_virtual_display_driver()
}

pub fn startup_recover_host_cursor_cloak() {
    if cfg!(test) {
        return;
    }
    let lock_path = win_cursor_cloak_lock_path();
    let Ok(raw) = std::fs::read_to_string(&lock_path) else {
        return;
    };
    let pid = raw
        .trim()
        .split(':')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let cur_pid = std::process::id();
    if pid != cur_pid && !is_windows_pid_alive(pid) {
        unsafe {
            let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, ptr::null_mut(), 0);
        }
        let _ = std::fs::remove_file(&lock_path);
    }
}

pub fn set_host_cursor_hidden(_target_id: &str, hidden: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    // CRITICAL SAFETY: cache default system cursor handles BEFORE any SetSystemCursor override!
    let _ = win_std_cursors();

    let state = WIN_CURSOR_CLOAKED.get_or_init(|| std::sync::Mutex::new(false));
    let mut cloaked = state.lock().unwrap_or_else(|e| e.into_inner());
    let lock_path = win_cursor_cloak_lock_path();

    if hidden {
        if *cloaked {
            return Ok(());
        }
        let master_usize = *WIN_BLANK_CURSOR_MASTER.get_or_init(|| unsafe {
            let and_mask = [0xFFu8; 4];
            let xor_mask = [0x00u8; 4];
            CreateCursor(
                ptr::null_mut(),
                0,
                0,
                1,
                1,
                and_mask.as_ptr().cast(),
                xor_mask.as_ptr().cast(),
            ) as usize
        });
        let master = master_usize as *mut c_void;
        if master.is_null() {
            return Err(format!(
                "WIN_CURSOR_CLOAK_FAILED: CreateCursor failed (err={})",
                unsafe { GetLastError() }
            ));
        }

        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let pid = std::process::id();
        let ts_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let _ = std::fs::write(&lock_path, format!("{pid}:{ts_ms}"));
        spawn_win_cursor_cloak_watchdog(&lock_path, pid);

        let mut applied = 0usize;
        unsafe {
            for ocr_id in WIN_OCR_SLOTS {
                let copy = CopyImage(master, IMAGE_CURSOR, 0, 0, 0);
                if copy.is_null() {
                    continue;
                }
                if SetSystemCursor(copy, ocr_id) != 0 {
                    applied += 1;
                } else {
                    let _ = DestroyCursor(copy);
                }
            }
        }
        if applied == 0 {
            let _ = std::fs::remove_file(&lock_path);
            kill_win_cursor_cloak_watchdog();
            return Err("WIN_CURSOR_CLOAK_FAILED: SetSystemCursor failed for all OCR slots".into());
        }
        *cloaked = true;
    } else {
        if *cloaked || lock_path.exists() {
            unsafe {
                let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, ptr::null_mut(), 0);
            }
            let _ = std::fs::remove_file(&lock_path);
        }
        kill_win_cursor_cloak_watchdog();
        *cloaked = false;
    }
    Ok(())
}

pub fn current_cursor_shape() -> CursorShapeSync {
    let want_video_cursor = super::is_cursor_capture_enabled();
    if want_video_cursor {
        return CursorShapeSync {
            shape: CursorShapeKind::EmbeddedInVideo,
            visible: true,
            hot_x: 0,
            hot_y: 0,
        };
    }
    if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) && is_secure_desktop_active_cached() {
        return CursorShapeSync::default();
    }
    let embedded = want_video_cursor || LAST_CAPTURE_EMBEDDED_CURSOR.load(Ordering::Acquire);
    unsafe {
        let mut ci = CURSORINFO {
            cb_size: size_of::<CURSORINFO>() as u32,
            flags: 0,
            h_cursor: ptr::null_mut(),
            pt_screen_pos: POINT { x: 0, y: 0 },
        };
        if GetCursorInfo(&mut ci) == 0 {
            if embedded {
                return CursorShapeSync {
                    shape: CursorShapeKind::EmbeddedInVideo,
                    visible: true,
                    hot_x: 0,
                    hot_y: 0,
                };
            }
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
        if embedded {
            return CursorShapeSync {
                shape: CursorShapeKind::EmbeddedInVideo,
                visible: true,
                hot_x: 0,
                hot_y: 0,
            };
        }
        let hc = ci.h_cursor;
        let hc_key = hc as usize;
        let finalize_shape = |mut sync: CursorShapeSync| -> CursorShapeSync {
            if sync.shape == CursorShapeKind::Grab
                && (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0
            {
                sync.shape = CursorShapeKind::Grabbing;
            }
            sync
        };

        let cache = WIN_LAST_CURSOR_CACHE
            .get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::with_capacity(64)));
        if hc_key != 0
            && let Ok(mut q) = cache.lock()
            && let Some(pos) = q.iter().position(|(k, _)| *k == hc_key)
        {
            let pair = q.remove(pos).unwrap_or((hc_key, CursorShapeSync::default()));
            let base = pair.1;
            q.push_front(pair);
            return finalize_shape(base);
        }

        let std_table = win_std_cursors();

        let base_sync = if let Some(std_shape) = std_table
            .iter()
            .find_map(|&(k, s)| (k != 0 && k == hc_key).then_some(s))
        {
            let (hx, hy) = cursor_hotspot_win32(hc);
            CursorShapeSync {
                shape: std_shape,
                visible: true,
                hot_x: hx.clamp(0, 255) as u16,
                hot_y: hy.clamp(0, 255) as u16,
            }
        } else if let Some((custom_shape, hx, hy)) = inspect_custom_cursor_win32(hc) {
            CursorShapeSync {
                shape: custom_shape,
                visible: custom_shape != CursorShapeKind::Hidden,
                hot_x: hx.clamp(0, 255) as u16,
                hot_y: hy.clamp(0, 255) as u16,
            }
        } else {
            let (hx, hy) = cursor_hotspot_win32(hc);
            CursorShapeSync {
                shape: CursorShapeKind::Default,
                visible: true,
                hot_x: hx.clamp(0, 255) as u16,
                hot_y: hy.clamp(0, 255) as u16,
            }
        };

        if hc_key != 0
            && let Ok(mut q) = cache.lock()
        {
            while q.len() >= 64 {
                q.pop_back();
            }
            q.push_front((hc_key, base_sync));
        }
        finalize_shape(base_sync)
    }
}

fn validate_windows_power_caps(
    caps: &SystemPowerCapabilitiesRaw,
    hibernate: bool,
) -> Result<(), String> {
    if hibernate {
        if caps.system_s4 == 0 || caps.hiber_file_present == 0 {
            return Err(
                "CAPABILITY_UNSUPPORTED: system hibernation (S4) is not enabled on this Windows host (run 'powercfg /h on')"
                    .into(),
            );
        }
    } else if caps.system_s1 == 0
        && caps.system_s2 == 0
        && caps.system_s3 == 0
        && caps.ao_ac == 0
    {
        return Err(
            "CAPABILITY_UNSUPPORTED: system sleep (S1-S3 / Modern Standby S0ix) is not supported on this Windows host"
                .into(),
        );
    }
    Ok(())
}

fn enable_windows_shutdown_privilege() {
    const TOKEN_ADJUST_PRIVILEGES: u32 = 0x0020;
    const TOKEN_QUERY: u32 = 0x0008;
    const SE_PRIVILEGE_ENABLED: u32 = 0x0000_0002;

    unsafe {
        let mut h_tok: *mut c_void = ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut h_tok,
        ) == 0
            || h_tok.is_null()
        {
            return;
        }
        type LookupPrivilegeValueWFn =
            unsafe extern "system" fn(*const u16, *const u16, *mut WinLuid) -> i32;
        type AdjustTokenPrivilegesFn = unsafe extern "system" fn(
            *mut c_void,
            i32,
            *const WinTokenPrivileges,
            u32,
            *mut c_void,
            *mut u32,
        ) -> i32;

        static ADVAPI_SHUTDOWN_FNS: std::sync::OnceLock<
            Option<(LookupPrivilegeValueWFn, AdjustTokenPrivilegesFn)>,
        > = std::sync::OnceLock::new();

        if let Some((lookup_fn, adjust_fn)) = *ADVAPI_SHUTDOWN_FNS.get_or_init(|| {
            let dll = wide_z("advapi32.dll");
            let mut adv = GetModuleHandleW(dll.as_ptr());
            if adv.is_null() {
                adv = LoadLibraryW(dll.as_ptr());
            }
            if adv.is_null() {
                return None;
            }
            let p_lookup = GetProcAddress(adv, c"LookupPrivilegeValueW".as_ptr());
            let p_adjust = GetProcAddress(adv, c"AdjustTokenPrivileges".as_ptr());
            if p_lookup.is_null() || p_adjust.is_null() {
                None
            } else {
                Some((
                    std::mem::transmute::<*const c_void, LookupPrivilegeValueWFn>(p_lookup),
                    std::mem::transmute::<*const c_void, AdjustTokenPrivilegesFn>(p_adjust),
                ))
            }
        }) {
            let priv_name = wide_z("SeShutdownPrivilege");
            let mut luid = WinLuid::default();
            if lookup_fn(ptr::null(), priv_name.as_ptr(), &mut luid) != 0 {
                let tp = WinTokenPrivileges {
                    privilege_count: 1,
                    luid,
                    attributes: SE_PRIVILEGE_ENABLED,
                };
                let _ = adjust_fn(
                    h_tok,
                    0,
                    &tp,
                    size_of::<WinTokenPrivileges>() as u32,
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
            }
        }
        let _ = CloseHandle(h_tok);
    }
}

fn schedule_windows_power_suspend(hibernate: bool) -> Result<String, String> {
    type GetPwrCapabilitiesFn =
        unsafe extern "system" fn(*mut SystemPowerCapabilitiesRaw) -> u8;
    type SetSuspendStateFn = unsafe extern "system" fn(u8, u8, u8) -> u8;

    static POWRPROF_FNS: std::sync::OnceLock<
        Option<(GetPwrCapabilitiesFn, SetSuspendStateFn)>,
    > = std::sync::OnceLock::new();

    let (get_pwr_caps, set_suspend_state) = (*POWRPROF_FNS.get_or_init(|| unsafe {
        let dll = wide_z("PowrProf.dll");
        let hmod = LoadLibraryW(dll.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let p_caps = GetProcAddress(hmod, c"GetPwrCapabilities".as_ptr());
        let p_susp = GetProcAddress(hmod, c"SetSuspendState".as_ptr());
        if p_caps.is_null() || p_susp.is_null() {
            None
        } else {
            Some((
                std::mem::transmute::<*const c_void, GetPwrCapabilitiesFn>(p_caps),
                std::mem::transmute::<*const c_void, SetSuspendStateFn>(p_susp),
            ))
        }
    }))
    .ok_or_else(|| "CAPABILITY_UNSUPPORTED: PowrProf.dll power APIs are unavailable".to_owned())?;

    let mut caps: SystemPowerCapabilitiesRaw = unsafe { zeroed() };
    if unsafe { get_pwr_caps(&mut caps) } != 0 {
        validate_windows_power_caps(&caps, hibernate)?;
    }

    if cfg!(test) {
        return Ok(format!(
            "validated Windows {} preflight",
            if hibernate { "hibernate" } else { "sleep" }
        ));
    }

    enable_windows_shutdown_privilege();
    sync_host_power_keepawake(false, 0);

    let is_hib = u8::from(hibernate);
    let _ = std::thread::Builder::new()
        .name("kuku-win-suspend".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(800));
            unsafe {
                let _ = SetThreadExecutionState(0x8000_0000); // ES_CONTINUOUS
                let _ = set_suspend_state(is_hib, 0, 0);
            }
        });

    Ok(format!(
        "scheduled Windows {} (800ms flush delay)",
        if hibernate { "hibernate" } else { "sleep" }
    ))
}

pub fn send_key_combo(combo: &str) -> Result<String, String> {
    use kuku_proto::ParsedKeyAction;

    let parsed = kuku_proto::parse_key_chord(combo, &[])
        .map_err(|e| format!("INVALID_ARGUMENT: {e}"))?;

    if !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed)
        && !matches!(parsed, ParsedKeyAction::SystemMacro("sleep" | "hibernate"))
        && (matches!(parsed, ParsedKeyAction::SystemMacro("ctrl_alt_del"))
            || is_secure_desktop_active())
        && let Some(res) = crate::win_service::uac_bridge_send_key_combo(combo)
    {
        return res;
    }

    let mut send_blocked = false;
    let res = match parsed {
        ParsedKeyAction::SystemMacro(macro_name) => match macro_name {
            "lock_screen" => {
                if !cfg!(test) {
                    unsafe {
                        LockWorkStation();
                    }
                }
                Ok("locked Windows workstation".into())
            }
            "mission_control" | "app_expose" => {
                if !send_vk_chord(&[0x5B, 0x09]) {
                    send_blocked = true;
                }
                Ok("sent Win+Tab".into())
            }
            "launchpad" => {
                if !send_vk_tap(0x5B) {
                    send_blocked = true;
                }
                Ok("sent Windows Start".into())
            }
            "space_left" => {
                if !send_vk_chord(&[0x11, 0x5B, 0x25]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Win+Left".into())
            }
            "space_right" => {
                if !send_vk_chord(&[0x11, 0x5B, 0x27]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Win+Right".into())
            }
            "input_source_switch" => {
                if !send_vk_chord(&[0x5B, 0x20]) {
                    send_blocked = true;
                }
                Ok("sent Win+Space".into())
            }
            "emoji_picker" => {
                if !send_vk_chord(&[0x5B, 0xBE]) {
                    send_blocked = true;
                }
                Ok("sent Win+.".into())
            }
            "lookup_quicklook" => {
                if !send_vk_tap(0x20) {
                    send_blocked = true;
                }
                Ok("sent Space".into())
            }
            "show_desktop" => {
                if !send_vk_chord(&[0x5B, 0x44]) {
                    send_blocked = true;
                }
                Ok("sent Win+D".into())
            }
            "ctrl_alt_del" => {
                if cfg!(test) {
                    return Ok("sent Ctrl+Alt+Del (test)".into());
                }
                type SendSasFn = unsafe extern "system" fn(i32);
                static SEND_SAS_FN: std::sync::OnceLock<Option<SendSasFn>> =
                    std::sync::OnceLock::new();
                let send_sas_opt = *SEND_SAS_FN.get_or_init(|| unsafe {
                    let sas_dll = wide_z("sas.dll");
                    let hmod = LoadLibraryW(sas_dll.as_ptr());
                    if hmod.is_null() {
                        return None;
                    }
                    let proc = GetProcAddress(hmod, c"SendSAS".as_ptr());
                    if proc.is_null() {
                        None
                    } else {
                        Some(std::mem::transmute::<*const c_void, SendSasFn>(proc))
                    }
                });
                if let Some(send_sas) = send_sas_opt {
                    unsafe {
                        send_sas(0);
                    }
                    return Ok("sent Windows Secure Attention Sequence (Ctrl+Alt+Del)".into());
                }
                if !send_vk_chord(&[0x11, 0x10, 0x1B]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Shift+Esc fallback".into())
            }
            "task_manager" => {
                if !send_vk_chord(&[0x11, 0x10, 0x1B]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Shift+Esc (Task Manager)".into())
            }
            "start_menu" => {
                if !send_vk_tap(0x5B) {
                    send_blocked = true;
                }
                Ok("sent Windows Start".into())
            }
            "copy" => {
                if !send_vk_chord(&[0x11, 0x43]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+C".into())
            }
            "cut" => {
                if !send_vk_chord(&[0x11, 0x58]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+X".into())
            }
            "paste" => {
                if !send_vk_chord(&[0x11, 0x56]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+V".into())
            }
            "select_all" => {
                if !send_vk_chord(&[0x11, 0x41]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+A".into())
            }
            "undo" => {
                if !send_vk_chord(&[0x11, 0x5A]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Z".into())
            }
            "redo" => {
                if !send_vk_chord(&[0x11, 0x59]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+Y".into())
            }
            "save" => {
                if !send_vk_chord(&[0x11, 0x53]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+S".into())
            }
            "find" => {
                if !send_vk_chord(&[0x11, 0x46]) {
                    send_blocked = true;
                }
                Ok("sent Ctrl+F".into())
            }
            "close_window" => {
                if !send_vk_chord(&[0x12, 0x73]) {
                    send_blocked = true;
                }
                Ok("sent Alt+F4".into())
            }
            "minimize_window" => {
                if !send_vk_chord(&[0x5B, 0x28]) {
                    send_blocked = true;
                }
                Ok("sent Win+Down".into())
            }
            "screenshot" => {
                if !send_vk_chord(&[0x5B, 0x10, 0x53]) {
                    send_blocked = true;
                }
                Ok("sent Win+Shift+S".into())
            }
            "notifications" => {
                if !send_vk_chord(&[0x5B, 0x4E]) {
                    send_blocked = true;
                }
                Ok("sent Win+N (Notification Center)".into())
            }
            "host_mute_on" => {
                if !cfg!(test) && !set_windows_endpoint_mute(true) && !send_vk_tap(0xAD) {
                    send_blocked = true;
                }
                Ok("muted Windows host output".into())
            }
            "host_mute_off" => {
                if !cfg!(test) && !set_windows_endpoint_mute(false) && !send_vk_tap(0xAD) {
                    send_blocked = true;
                }
                Ok("unmuted Windows host output".into())
            }
            "wake_screen" => {
                if !send_vk_tap(0x10) {
                    send_blocked = true;
                }
                Ok("woke Windows display".into())
            }
            "release_all_modifiers" => {
                release_all_modifiers();
                Ok("released all Windows modifiers".into())
            }
            "sleep" => schedule_windows_power_suspend(false),
            "hibernate" => schedule_windows_power_suspend(true),
            other => Err(format!(
                "CAPABILITY_UNSUPPORTED: system macro '{other}' is unavailable on Windows"
            )),
        },
        ParsedKeyAction::HidChord {
            modifiers,
            usb_hid_usage,
            canonical,
        } => {
            let Some(vk) = super::hid_usage_to_windows_vk(usb_hid_usage) else {
                return Err(format!(
                    "INVALID_ARGUMENT: key '{canonical}' (HID 0x{usb_hid_usage:02X}) has no Win32 virtual-key mapping"
                ));
            };
            const MOD_TABLE: [(u8, u16, u16); 8] = [
                (kuku_proto::HID_MOD_LCTRL, 0xA2, 0xE0),
                (kuku_proto::HID_MOD_LSHIFT, 0xA0, 0xE1),
                (kuku_proto::HID_MOD_LALT, 0xA4, 0xE2),
                (kuku_proto::HID_MOD_LMETA, 0x5B, 0xE3),
                (kuku_proto::HID_MOD_RCTRL, 0xA3, 0xE4),
                (kuku_proto::HID_MOD_RSHIFT, 0xA1, 0xE5),
                (kuku_proto::HID_MOD_RALT, 0xA5, 0xE6),
                (kuku_proto::HID_MOD_RMETA, 0x5C, 0xE7),
            ];
            let mut active_mods: Vec<(u16, u16)> = Vec::with_capacity(4);
            for &(bit, mod_vk, mod_hid) in &MOD_TABLE {
                if (modifiers & bit) != 0 && mod_hid != usb_hid_usage {
                    active_mods.push((mod_vk, mod_hid));
                }
            }
            let mut batch = Vec::with_capacity(active_mods.len() * 2 + 2);
            for &(mod_vk, mod_hid) in &active_mods {
                batch.push(make_vk_input(mod_vk, mod_hid, true));
            }
            batch.push(make_vk_input(vk, usb_hid_usage, true));
            batch.push(make_vk_input(vk, usb_hid_usage, false));
            for &(mod_vk, mod_hid) in active_mods.iter().rev() {
                batch.push(make_vk_input(mod_vk, mod_hid, false));
            }
            if !cfg!(test) && !send_inputs(&batch) {
                send_blocked = true;
            }
            Ok(format!("sent {canonical}"))
        }
    };
    if send_blocked && !IS_SYSTEM_DESKTOP_WORKER.load(Ordering::Relaxed) {
        WIN_SECURE_DESK_CACHE_MS.store(0, Ordering::Relaxed);
        if let Some(uac_res) = crate::win_service::uac_bridge_send_key_combo(combo) {
            return uac_res;
        }
        crate::win_service::nudge_ensure_uac_service_async();
    }
    res
}

fn open_clipboard_with_retry() -> bool {
    for attempt in 0..25 {
        if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
            return true;
        }
        if attempt < 24 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    false
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn get_clipboard() -> Result<String, String> {
    #[cfg(test)]
    {
        return super::test_clipboard_get();
    }
    unsafe {
        if !open_clipboard_with_retry() {
            return Err(format!(
                "OpenClipboard failed after 200ms retry (win32 err={})",
                GetLastError()
            ));
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            CloseClipboard();
            return Ok(String::new());
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        if h.is_null() {
            let err = GetLastError();
            CloseClipboard();
            return Err(format!("GetClipboardData(CF_UNICODETEXT) failed (win32 err={err})"));
        }
        let ptr_u16 = GlobalLock(h) as *const u16;
        if ptr_u16.is_null() {
            let err = GetLastError();
            CloseClipboard();
            return Err(format!("GlobalLock on clipboard handle failed (win32 err={err})"));
        }
        let max_u16 = (GlobalSize(h) / std::mem::size_of::<u16>()).min(1_048_576);
        let mut len = 0usize;
        while len < max_u16 && *ptr_u16.add(len) != 0 {
            len += 1;
        }
        let out = if len == 0 {
            String::new()
        } else {
            let slice = std::slice::from_raw_parts(ptr_u16, len);
            String::from_utf16_lossy(slice)
        };
        GlobalUnlock(h);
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
#[derive(Clone, Copy, Default)]
#[allow(clippy::upper_case_acronyms)]
pub(crate) struct WINMSG {
    pub(crate) hwnd: *mut c_void,
    pub(crate) message: u32,
    pub(crate) w_param: usize,
    pub(crate) l_param: isize,
    pub(crate) time: u32,
    pub(crate) pt: POINT,
}

#[cfg_attr(test, allow(unreachable_code))]
pub fn set_clipboard(text: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        return super::test_clipboard_set(text);
    }
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * 2;
    unsafe {
        if !open_clipboard_with_retry() {
            return Err(format!(
                "OpenClipboard failed after 200ms retry (win32 err={})",
                GetLastError()
            ));
        }
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if h.is_null() {
            let err = GetLastError();
            CloseClipboard();
            return Err(format!("GlobalAlloc({bytes}) failed (win32 err={err})"));
        }
        let dst = GlobalLock(h) as *mut u16;
        if dst.is_null() {
            let err = GetLastError();
            GlobalFree(h);
            CloseClipboard();
            return Err(format!("GlobalLock failed (win32 err={err})"));
        }
        ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
        GlobalUnlock(h);

        let seq_before = GetClipboardSequenceNumber();
        if EmptyClipboard() == 0 {
            let err = GetLastError();
            GlobalFree(h);
            CloseClipboard();
            return Err(format!("EmptyClipboard failed (win32 err={err})"));
        }
        if SetClipboardData(CF_UNICODETEXT, h).is_null() {
            let err = GetLastError();
            GlobalFree(h);
            CloseClipboard();
            return Err(format!("SetClipboardData failed (win32 err={err})"));
        }
        CloseClipboard();
        let seq_after = GetClipboardSequenceNumber();
        if seq_before != 0 && seq_after == seq_before {
            return Err(
                "Windows clipboard sequence number did not advance after SetClipboardData"
                    .into(),
            );
        }
    }
    Ok(())
}

#[repr(C)]
#[allow(clippy::upper_case_acronyms)]
struct WIN_DROPFILES {
    p_files: u32,
    pt: POINT,
    f_nc: i32,
    f_wide: i32,
}

static WIN_CLIPBOARD_BUNDLE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<Option<(u64, super::LocalClipboardBundle)>>,
> = std::sync::OnceLock::new();

#[cfg_attr(test, allow(unreachable_code))]
pub fn read_local_clipboard_bundle() -> Result<super::LocalClipboardBundle, String> {
    #[cfg(test)]
    {
        return super::test_clipboard_get_bundle();
    }
    unsafe {
        let seq = u64::from(GetClipboardSequenceNumber());
        let cache = WIN_CLIPBOARD_BUNDLE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        if seq != 0
            && let Ok(guard) = cache.lock()
            && let Some((cached_seq, ref cached_bundle)) = *guard
            && cached_seq == seq
        {
            return Ok(cached_bundle.clone());
        }
        if !open_clipboard_with_retry() {
            return Err(format!(
                "OpenClipboard failed after 200ms retry (win32 err={})",
                GetLastError()
            ));
        }

        let mut raw_paths: Vec<String> = Vec::new();
        if IsClipboardFormatAvailable(CF_HDROP) != 0 {
            let mut is_move_only = false;
            let drop_eff_name = wide_z("Preferred DropEffect");
            let cf_drop_eff = RegisterClipboardFormatW(drop_eff_name.as_ptr());
            if cf_drop_eff != 0 && IsClipboardFormatAvailable(cf_drop_eff) != 0 {
                let h_eff = GetClipboardData(cf_drop_eff);
                if !h_eff.is_null() {
                    let p_eff = GlobalLock(h_eff) as *const u32;
                    if !p_eff.is_null() {
                        if GlobalSize(h_eff) >= 4 {
                            let eff = *p_eff;
                            // DROPEFFECT_COPY = 1, DROPEFFECT_MOVE = 2: ignore pure move/cut
                            if (eff & 0x0002) != 0 && (eff & 0x0001) == 0 {
                                is_move_only = true;
                            }
                        }
                        GlobalUnlock(h_eff);
                    }
                }
            }

            if !is_move_only {
                let h_drop = GetClipboardData(CF_HDROP);
                if !h_drop.is_null() {
                    let count = DragQueryFileW(h_drop, 0xFFFF_FFFF, ptr::null_mut(), 0);
                    let capped = count.min(64);
                    for i in 0..capped {
                        let req_len = DragQueryFileW(h_drop, i, ptr::null_mut(), 0);
                        if req_len == 0 || req_len > 32_768 {
                            continue;
                        }
                        let mut buf = vec![0u16; (req_len as usize) + 1];
                        let copied = DragQueryFileW(h_drop, i, buf.as_mut_ptr(), req_len + 1);
                        if copied > 0 {
                            raw_paths.push(String::from_utf16_lossy(&buf[..copied as usize]));
                        }
                    }
                }
            }
        }

        let bundle = if !raw_paths.is_empty() {
            CloseClipboard();
            let files = super::build_clipboard_file_entries(&raw_paths, 64);
            if !files.is_empty() {
                super::LocalClipboardBundle {
                    kind: "files".into(),
                    text: String::new(),
                    files,
                    seq,
                }
            } else {
                super::LocalClipboardBundle {
                    kind: "empty".into(),
                    text: String::new(),
                    files: Vec::new(),
                    seq,
                }
            }
        } else {
            let mut text = String::new();
            if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
                let h = GetClipboardData(CF_UNICODETEXT);
                if !h.is_null() {
                    let ptr_u16 = GlobalLock(h) as *const u16;
                    if !ptr_u16.is_null() {
                        let max_u16 = (GlobalSize(h) / std::mem::size_of::<u16>()).min(1_048_576);
                        let mut len = 0usize;
                        while len < max_u16 && *ptr_u16.add(len) != 0 {
                            len += 1;
                        }
                        if len > 0 {
                            let slice = std::slice::from_raw_parts(ptr_u16, len);
                            text = String::from_utf16_lossy(slice);
                        }
                        GlobalUnlock(h);
                    }
                }
            }
            CloseClipboard();

            if !text.is_empty() {
                super::LocalClipboardBundle {
                    kind: "text".into(),
                    text,
                    files: Vec::new(),
                    seq,
                }
            } else {
                super::LocalClipboardBundle {
                    kind: "empty".into(),
                    text: String::new(),
                    files: Vec::new(),
                    seq,
                }
            }
        };
        if seq != 0
            && let Ok(mut guard) = cache.lock()
        {
            *guard = Some((seq, bundle.clone()));
        }
        Ok(bundle)
    }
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
    let mut utf16: Vec<u16> = Vec::new();
    for entry in &entries {
        utf16.extend(entry.local_path.encode_utf16());
        utf16.push(0);
    }
    utf16.push(0);

    let drop_hdr_size = size_of::<WIN_DROPFILES>();
    let total_bytes = drop_hdr_size + utf16.len() * std::mem::size_of::<u16>();

    unsafe {
        if !open_clipboard_with_retry() {
            return Err(format!(
                "OpenClipboard failed after 200ms retry (win32 err={})",
                GetLastError()
            ));
        }
        let h_drop = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes);
        if h_drop.is_null() {
            let err = GetLastError();
            CloseClipboard();
            return Err(format!("GlobalAlloc({total_bytes}) failed (win32 err={err})"));
        }
        let p_drop = GlobalLock(h_drop) as *mut u8;
        if p_drop.is_null() {
            let err = GetLastError();
            GlobalFree(h_drop);
            CloseClipboard();
            return Err(format!("GlobalLock(CF_HDROP) failed (win32 err={err})"));
        }
        let header = WIN_DROPFILES {
            p_files: drop_hdr_size as u32,
            pt: POINT { x: 0, y: 0 },
            f_nc: 0,
            f_wide: 1,
        };
        ptr::write_unaligned(p_drop.cast::<WIN_DROPFILES>(), header);
        ptr::copy_nonoverlapping(
            utf16.as_ptr().cast::<u8>(),
            p_drop.add(drop_hdr_size),
            utf16.len() * std::mem::size_of::<u16>(),
        );
        GlobalUnlock(h_drop);

        let drop_eff_name = wide_z("Preferred DropEffect");
        let cf_drop_eff = RegisterClipboardFormatW(drop_eff_name.as_ptr());
        let h_eff = if cf_drop_eff != 0 {
            let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4);
            if !h.is_null() {
                let p = GlobalLock(h) as *mut u32;
                if !p.is_null() {
                    *p = 1; // DROPEFFECT_COPY
                    GlobalUnlock(h);
                    h
                } else {
                    GlobalFree(h);
                    ptr::null_mut()
                }
            } else {
                ptr::null_mut()
            }
        } else {
            ptr::null_mut()
        };

        if EmptyClipboard() == 0 {
            let err = GetLastError();
            GlobalFree(h_drop);
            if !h_eff.is_null() {
                GlobalFree(h_eff);
            }
            CloseClipboard();
            return Err(format!("EmptyClipboard failed (win32 err={err})"));
        }
        if SetClipboardData(CF_HDROP, h_drop).is_null() {
            let err = GetLastError();
            GlobalFree(h_drop);
            if !h_eff.is_null() {
                GlobalFree(h_eff);
            }
            CloseClipboard();
            return Err(format!("SetClipboardData(CF_HDROP) failed (win32 err={err})"));
        }
        if !h_eff.is_null() && SetClipboardData(cf_drop_eff, h_eff).is_null() {
            GlobalFree(h_eff);
        }
        CloseClipboard();
        Ok(u64::from(GetClipboardSequenceNumber()))
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WinComVariant {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    l_val: i64,
    pad: i64,
}

impl WinComVariant {
    const fn empty() -> Self {
        Self {
            vt: 0, // VT_EMPTY
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            l_val: 0,
            pad: 0,
        }
    }

    const fn i4(v: i32) -> Self {
        Self {
            vt: 3, // VT_I4
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            l_val: v as i64,
            pad: 0,
        }
    }
}

#[repr(C)]
struct WinFormatEtc {
    cf_format: u16,
    ptd: *mut c_void,
    dw_aspect: u32,
    lindex: i32,
    tymed: u32,
}

#[repr(C)]
struct WinStgMedium {
    tymed: u32,
    u: *mut c_void,
    p_unk_for_release: *mut c_void,
}

const CLSID_SHELL_WINDOWS: windows::core::GUID =
    windows::core::GUID::from_u128(0x9BA05972_F6A8_11CF_A442_00A0C90A8F39);
const IID_ISHELL_WINDOWS: windows::core::GUID =
    windows::core::GUID::from_u128(0x85CB6900_4D95_11CF_960C_0080C7F4EE85);
const IID_ISERVICE_PROVIDER: windows::core::GUID =
    windows::core::GUID::from_u128(0x6D5140C1_7436_11CE_8034_00AA006009FA);
const SID_STOP_LEVEL_BROWSER: windows::core::GUID =
    windows::core::GUID::from_u128(0x4C96BE40_915C_11CF_99D3_00AA004AE837);
const IID_ISHELL_BROWSER: windows::core::GUID =
    windows::core::GUID::from_u128(0x000214E2_0000_0000_C000_000000000046);
const IID_IFOLDER_VIEW: windows::core::GUID =
    windows::core::GUID::from_u128(0xCDE725B0_CCC9_4519_917E_325D72FAB4CE);
const IID_IPERSIST_FOLDER2: windows::core::GUID =
    windows::core::GUID::from_u128(0x1AC3D9F0_175C_11D1_95BE_00609797EA4F);
const IID_IDATA_OBJECT: windows::core::GUID =
    windows::core::GUID::from_u128(0x0000010E_0000_0000_C000_000000000046);
const FOLDERID_DESKTOP_GUID: windows::core::GUID =
    windows::core::GUID::from_u128(0xB4BFCC3A_DB2C_424C_B029_7FE99A87C641);

unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        unsafe {
            let vtbl = *(ptr as *const *const usize);
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));
            let _ = release(ptr);
        }
    }
}

unsafe fn com_query_interface(
    ptr: *mut c_void,
    riid: &windows::core::GUID,
) -> Option<*mut c_void> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let vtbl = *(ptr as *const *const usize);
        let qi: unsafe extern "system" fn(
            *mut c_void,
            *const windows::core::GUID,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*vtbl);
        let mut out: *mut c_void = ptr::null_mut();
        if qi(ptr, riid, &mut out) >= 0 && !out.is_null() {
            Some(out)
        } else {
            None
        }
    }
}

fn win_hwnd_class_name(hwnd: *mut c_void) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn resolve_windows_desktop_dir() -> Option<String> {
    unsafe {
        let mut psz: *mut u16 = ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_DESKTOP_GUID, 0, ptr::null_mut(), &mut psz) >= 0
            && !psz.is_null()
        {
            let mut len = 0usize;
            while len < 4096 && *psz.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(psz, len));
            windows::Win32::System::Com::CoTaskMemFree(Some(psz.cast()));
            if !s.is_empty() && std::path::Path::new(&s).is_dir() {
                return Some(s);
            }
        }
    }
    std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .map(|p| p.join("Desktop"))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
}

unsafe fn shell_browser_from_dispatch(p_disp: *mut c_void) -> Option<*mut c_void> {
    unsafe {
        let p_sp = com_query_interface(p_disp, &IID_ISERVICE_PROVIDER)?;
        let vtbl = *(p_sp as *const *const usize);
        let query_service: unsafe extern "system" fn(
            *mut c_void,
            *const windows::core::GUID,
            *const windows::core::GUID,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*vtbl.add(3));
        let mut p_sb: *mut c_void = ptr::null_mut();
        let hr = query_service(p_sp, &SID_STOP_LEVEL_BROWSER, &IID_ISHELL_BROWSER, &mut p_sb);
        com_release(p_sp);
        if hr >= 0 && !p_sb.is_null() {
            Some(p_sb)
        } else {
            None
        }
    }
}

unsafe fn active_shell_view_for_explorer_root(
    p_sw: *mut c_void,
    target_root_hwnd: usize,
) -> Option<*mut c_void> {
    const GA_ROOT: u32 = 2;
    unsafe {
        let sw_vtbl = *(p_sw as *const *const usize);
        let get_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
            std::mem::transmute(*sw_vtbl.add(7));
        let item_fn: unsafe extern "system" fn(
            *mut c_void,
            WinComVariant,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*sw_vtbl.add(8));

        let mut count: i32 = 0;
        if get_count(p_sw, &mut count) < 0 || count <= 0 {
            return None;
        }
        let mut fallback_sb: *mut c_void = ptr::null_mut();
        let mut active_sb: *mut c_void = ptr::null_mut();
        for idx in 0..count.min(64) {
            let mut p_disp: *mut c_void = ptr::null_mut();
            if item_fn(p_sw, WinComVariant::i4(idx), &mut p_disp) < 0 || p_disp.is_null() {
                continue;
            }
            let Some(p_sb) = shell_browser_from_dispatch(p_disp) else {
                com_release(p_disp);
                continue;
            };
            com_release(p_disp);

            let sb_vtbl = *(p_sb as *const *const usize);
            let get_window: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(*sb_vtbl.add(3));
            let mut tab_hwnd: *mut c_void = ptr::null_mut();
            if get_window(p_sb, &mut tab_hwnd) < 0 || tab_hwnd.is_null() {
                com_release(p_sb);
                continue;
            }
            let root = GetAncestor(tab_hwnd, GA_ROOT);
            let matches_root = (root as usize == target_root_hwnd)
                || (tab_hwnd as usize == target_root_hwnd);
            if !matches_root {
                com_release(p_sb);
                continue;
            }
            if IsWindowVisible(tab_hwnd) != 0 {
                if !fallback_sb.is_null() {
                    com_release(fallback_sb);
                }
                active_sb = p_sb;
                break;
            }
            if fallback_sb.is_null() {
                fallback_sb = p_sb;
            } else {
                com_release(p_sb);
            }
        }

        let chosen_sb = if !active_sb.is_null() {
            active_sb
        } else {
            fallback_sb
        };
        if chosen_sb.is_null() {
            return None;
        }
        let sb_vtbl = *(chosen_sb as *const *const usize);
        let query_active_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(*sb_vtbl.add(15));
        let mut p_sv: *mut c_void = ptr::null_mut();
        let hr = query_active_view(chosen_sb, &mut p_sv);
        com_release(chosen_sb);
        if hr >= 0 && !p_sv.is_null() {
            Some(p_sv)
        } else {
            None
        }
    }
}

unsafe fn desktop_shell_view(p_sw: *mut c_void) -> Option<*mut c_void> {
    const SWC_DESKTOP: i32 = 8;
    const SWFO_NEEDDISPATCH: i32 = 1;
    unsafe {
        let sw_vtbl = *(p_sw as *const *const usize);
        let find_window_sw: unsafe extern "system" fn(
            *mut c_void,
            *const WinComVariant,
            *const WinComVariant,
            i32,
            *mut i32,
            i32,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*sw_vtbl.add(15));
        let empty = WinComVariant::empty();
        let mut desk_hwnd: i32 = 0;
        let mut p_disp: *mut c_void = ptr::null_mut();
        if find_window_sw(
            p_sw,
            &empty,
            &empty,
            SWC_DESKTOP,
            &mut desk_hwnd,
            SWFO_NEEDDISPATCH,
            &mut p_disp,
        ) < 0
            || p_disp.is_null()
        {
            return None;
        }
        let p_sb = shell_browser_from_dispatch(p_disp);
        com_release(p_disp);
        let p_sb = p_sb?;
        let sb_vtbl = *(p_sb as *const *const usize);
        let query_active_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(*sb_vtbl.add(15));
        let mut p_sv: *mut c_void = ptr::null_mut();
        let hr = query_active_view(p_sb, &mut p_sv);
        com_release(p_sb);
        if hr >= 0 && !p_sv.is_null() {
            Some(p_sv)
        } else {
            None
        }
    }
}

unsafe fn extract_folder_path_from_shell_view(p_sv: *mut c_void) -> Option<String> {
    unsafe {
        let p_fv = com_query_interface(p_sv, &IID_IFOLDER_VIEW)?;
        let fv_vtbl = *(p_fv as *const *const usize);
        let get_folder: unsafe extern "system" fn(
            *mut c_void,
            *const windows::core::GUID,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*fv_vtbl.add(5));
        let mut p_pf2: *mut c_void = ptr::null_mut();
        let hr_pf = get_folder(p_fv, &IID_IPERSIST_FOLDER2, &mut p_pf2);
        com_release(p_fv);
        if hr_pf < 0 || p_pf2.is_null() {
            return None;
        }
        let pf_vtbl = *(p_pf2 as *const *const usize);
        let get_cur_folder: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(*pf_vtbl.add(5));
        let mut pidl: *mut c_void = ptr::null_mut();
        let hr_pidl = get_cur_folder(p_pf2, &mut pidl);
        com_release(p_pf2);
        if hr_pidl < 0 || pidl.is_null() {
            return None;
        }
        let mut path_buf = [0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl));
        if ok == 0 {
            return None;
        }
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
        if len == 0 {
            return None;
        }
        let dir = String::from_utf16_lossy(&path_buf[..len]);
        if std::path::Path::new(&dir).is_dir() {
            Some(dir)
        } else {
            None
        }
    }
}

unsafe fn extract_selected_paths_from_shell_view(p_sv: *mut c_void) -> Vec<String> {
    const SVGIO_SELECTION: u32 = 0x0000_0001;
    const DVASPECT_CONTENT: u32 = 1;
    const TYMED_HGLOBAL: u32 = 1;
    let mut out = Vec::new();
    unsafe {
        let sv_vtbl = *(p_sv as *const *const usize);
        let get_item_obj: unsafe extern "system" fn(
            *mut c_void,
            u32,
            *const windows::core::GUID,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*sv_vtbl.add(15));
        let mut p_do: *mut c_void = ptr::null_mut();
        if get_item_obj(p_sv, SVGIO_SELECTION, &IID_IDATA_OBJECT, &mut p_do) < 0 || p_do.is_null() {
            return out;
        }
        let do_vtbl = *(p_do as *const *const usize);
        let get_data: unsafe extern "system" fn(
            *mut c_void,
            *const WinFormatEtc,
            *mut WinStgMedium,
        ) -> i32 = std::mem::transmute(*do_vtbl.add(3));
        let fmt = WinFormatEtc {
            cf_format: CF_HDROP as u16,
            ptd: ptr::null_mut(),
            dw_aspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL,
        };
        let mut stg = WinStgMedium {
            tymed: 0,
            u: ptr::null_mut(),
            p_unk_for_release: ptr::null_mut(),
        };
        if get_data(p_do, &fmt, &mut stg) >= 0 && !stg.u.is_null() {
            let count = DragQueryFileW(stg.u, 0xFFFF_FFFF, ptr::null_mut(), 0).min(64);
            for i in 0..count {
                let req_len = DragQueryFileW(stg.u, i, ptr::null_mut(), 0);
                if req_len > 0 && req_len <= 32_768 {
                    let mut buf = vec![0u16; (req_len as usize) + 1];
                    let copied = DragQueryFileW(stg.u, i, buf.as_mut_ptr(), req_len + 1);
                    if copied > 0 {
                        out.push(String::from_utf16_lossy(&buf[..copied as usize]));
                    }
                }
            }
            ReleaseStgMedium(&mut stg);
        }
        com_release(p_do);
    }
    out
}

fn run_on_sta_shell_windows<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce(*mut c_void) -> Option<T> + Send + 'static,
{
    const CLSCTX_ALL_SHELL: u32 = 0x1 | 0x4; // CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("kuku-win-shell-sta".into())
        .spawn(move || unsafe {
            let hr = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
            let should_uninit = hr.is_ok();
            let mut p_sw: *mut c_void = ptr::null_mut();
            let res = if CoCreateInstance(
                &CLSID_SHELL_WINDOWS,
                ptr::null_mut(),
                CLSCTX_ALL_SHELL,
                &IID_ISHELL_WINDOWS,
                &mut p_sw,
            ) >= 0
                && !p_sw.is_null()
            {
                let r = f(p_sw);
                com_release(p_sw);
                r
            } else {
                None
            };
            if should_uninit {
                CoUninitialize();
            }
            let _ = tx.send(res);
        });
    rx.recv_timeout(std::time::Duration::from_millis(320))
        .ok()
        .flatten()
}

pub fn resolve_drop_target_at(
    monitor: &DesktopMonitorInfo,
    norm_x: u16,
    norm_y: u16,
) -> super::LocalDropTargetHint {
    if cfg!(test) {
        return super::LocalDropTargetHint {
            target_kind: "desktop".into(),
            target_dir: Some("@desktop".into()),
            display_label: "Desktop".into(),
            prefer_clipboard_paste: false,
        };
    }
    const GA_ROOT: u32 = 2;
    let (mx, my) = super::map_pointer_to_monitor(monitor, i32::from(norm_x), i32::from(norm_y));
    let pt = POINT {
        x: mx.round() as i32,
        y: my.round() as i32,
    };
    let hwnd = unsafe { WindowFromPoint(pt) };
    if hwnd.is_null() {
        if let Some(desk) = resolve_windows_desktop_dir() {
            return super::LocalDropTargetHint {
                target_kind: "desktop".into(),
                target_dir: Some(desk),
                display_label: "Desktop".into(),
                prefer_clipboard_paste: false,
            };
        }
        return super::LocalDropTargetHint {
            target_kind: "fallback".into(),
            target_dir: None,
            display_label: String::new(),
            prefer_clipboard_paste: false,
        };
    }
    let child_cls = win_hwnd_class_name(hwnd);
    let root_hwnd = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let eff_root = if root_hwnd.is_null() { hwnd } else { root_hwnd };
    let root_cls = win_hwnd_class_name(eff_root);

    if (matches!(root_cls.as_str(), "Progman" | "WorkerW")
        || matches!(child_cls.as_str(), "Progman" | "WorkerW"))
        && let Some(desk) = resolve_windows_desktop_dir()
    {
        return super::LocalDropTargetHint {
            target_kind: "desktop".into(),
            target_dir: Some(desk),
            display_label: "Desktop".into(),
            prefer_clipboard_paste: false,
        };
    }

    if matches!(root_cls.as_str(), "CabinetWClass" | "ExploreWClass") {
        let root_addr = eff_root as usize;
        if let Some(folder_dir) = run_on_sta_shell_windows(move |p_sw| unsafe {
            let p_sv = active_shell_view_for_explorer_root(p_sw, root_addr)?;
            let dir = extract_folder_path_from_shell_view(p_sv);
            com_release(p_sv);
            dir
        }) {
            let label = std::path::Path::new(&folder_dir)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&folder_dir)
                .to_owned();
            return super::LocalDropTargetHint {
                target_kind: "explorer".into(),
                target_dir: Some(folder_dir),
                display_label: label,
                prefer_clipboard_paste: false,
            };
        }
        return super::LocalDropTargetHint {
            target_kind: "explorer".into(),
            target_dir: None,
            display_label: "Explorer".into(),
            prefer_clipboard_paste: true,
        };
    }

    super::LocalDropTargetHint {
        target_kind: "app_window".into(),
        target_dir: None,
        display_label: root_cls,
        prefer_clipboard_paste: true,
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
    const VK_LBUTTON: i32 = 0x01;
    const GA_ROOT: u32 = 2;
    const GUI_INMOVESIZE: u32 = 0x0000_0002;
    const WM_NCHITTEST: u32 = 0x0084;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    const HTCAPTION: usize = 2;

    let remote_held = WIN_DRAG_LEFT_HELD.load(Ordering::Relaxed);
    let hw_held = (unsafe { GetAsyncKeyState(VK_LBUTTON) } as u16 & 0x8000) != 0;
    if !remote_held && !hw_held {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }

    let mut cur_pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut cur_pt) } == 0 {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }
    let down_x = WIN_DRAG_DOWN_X.load(Ordering::Relaxed);
    let down_y = WIN_DRAG_DOWN_Y.load(Ordering::Relaxed);
    if remote_held {
        let dx = (cur_pt.x - down_x) as f64;
        let dy = (cur_pt.y - down_y) as f64;
        if dx.hypot(dy) < 12.0 {
            return super::LocalClipboardBundle {
                kind: "empty".into(),
                text: String::new(),
                files: Vec::new(),
                seq: 0,
            };
        }
    }

    let origin_pt = if remote_held {
        POINT {
            x: down_x,
            y: down_y,
        }
    } else {
        cur_pt
    };
    let down_hwnd = unsafe { WindowFromPoint(origin_pt) };
    if down_hwnd.is_null() {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }

    let tid = unsafe { GetWindowThreadProcessId(down_hwnd, ptr::null_mut()) };
    if tid != 0 {
        let mut gti: GUITHREADINFO = unsafe { zeroed() };
        gti.cb_size = size_of::<GUITHREADINFO>() as u32;
        if unsafe { GetGUIThreadInfo(tid, &mut gti) } != 0 && (gti.flags & GUI_INMOVESIZE) != 0 {
            return super::LocalClipboardBundle {
                kind: "empty".into(),
                text: String::new(),
                files: Vec::new(),
                seq: 0,
            };
        }
    }

    let child_cls = win_hwnd_class_name(down_hwnd);
    let root_hwnd = unsafe { GetAncestor(down_hwnd, GA_ROOT) };
    let eff_root = if root_hwnd.is_null() {
        down_hwnd
    } else {
        root_hwnd
    };
    let root_cls = win_hwnd_class_name(eff_root);

    let is_desktop = matches!(root_cls.as_str(), "Progman" | "WorkerW")
        || matches!(child_cls.as_str(), "Progman" | "WorkerW");
    let is_explorer_file_canvas = matches!(root_cls.as_str(), "CabinetWClass" | "ExploreWClass")
        && matches!(
            child_cls.as_str(),
            "DirectUIHWND" | "SysListView32" | "SHELLDLL_DefView"
        );

    if !is_desktop && !is_explorer_file_canvas {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }

    if !is_desktop {
        let mut hit: usize = 0;
        let lparam = ((origin_pt.y as i16 as u16 as usize) << 16)
            | (origin_pt.x as i16 as u16 as usize);
        if unsafe {
            SendMessageTimeoutW(
                eff_root,
                WM_NCHITTEST,
                0,
                lparam as isize,
                SMTO_ABORTIFHUNG,
                50,
                &mut hit,
            )
        } != 0
            && (hit == HTCAPTION || (10..=17).contains(&hit))
        {
            return super::LocalClipboardBundle {
                kind: "empty".into(),
                text: String::new(),
                files: Vec::new(),
                seq: 0,
            };
        }
    }

    let root_addr = eff_root as usize;
    let raw_paths = run_on_sta_shell_windows(move |p_sw| unsafe {
        let p_sv = if is_desktop {
            desktop_shell_view(p_sw)?
        } else {
            active_shell_view_for_explorer_root(p_sw, root_addr)?
        };
        let paths = extract_selected_paths_from_shell_view(p_sv);
        com_release(p_sv);
        Some(paths)
    })
    .unwrap_or_default();

    let files = super::build_clipboard_file_entries(&raw_paths, 64);
    if files.is_empty() {
        return super::LocalClipboardBundle {
            kind: "empty".into(),
            text: String::new(),
            files: Vec::new(),
            seq: 0,
        };
    }
    let fp = files
        .iter()
        .map(|f| f.local_path.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let seq = super::fast_hash_frame_u64(fp.as_bytes()).max(1);
    super::LocalClipboardBundle {
        kind: "files".into(),
        text: String::new(),
        files,
        seq,
    }
}

pub fn start_native_outbound_file_drag(
    hwnd_raw: usize,
    paths: &[String],
) -> Result<bool, String> {
    if cfg!(test) {
        return Ok(false);
    }
    const DROPEFFECT_COPY: u32 = 1;
    let entries = super::build_clipboard_file_entries(paths, 64);
    if entries.is_empty() {
        return Err("NO_VALID_DRAG_FILES: no existing local files to drag".into());
    }
    unsafe {
        let mut pidls: Vec<*mut c_void> = Vec::with_capacity(entries.len());
        for entry in &entries {
            let wide = wide_z(&entry.local_path);
            let mut pidl: *mut c_void = ptr::null_mut();
            if SHParseDisplayName(wide.as_ptr(), ptr::null_mut(), &mut pidl, 0, ptr::null_mut())
                >= 0
                && !pidl.is_null()
            {
                pidls.push(pidl);
            }
        }
        if pidls.is_empty() {
            return Err("WIN_OUTBOUND_DRAG_PIDL_FAILED: could not parse file PIDLs".into());
        }
        let const_pidls: Vec<*const c_void> = pidls.iter().map(|&p| p as *const c_void).collect();
        let mut p_do: *mut c_void = ptr::null_mut();
        let hr_do = SHCreateDataObject(
            ptr::null(),
            const_pidls.len() as u32,
            const_pidls.as_ptr(),
            ptr::null_mut(),
            &IID_IDATA_OBJECT,
            &mut p_do,
        );
        for pidl in pidls {
            ILFree(pidl);
        }
        if hr_do < 0 || p_do.is_null() {
            return Err(format!("SHCreateDataObject failed (hr=0x{hr_do:08x})"));
        }
        let mut effect: u32 = 0;
        let hr_drag = SHDoDragDrop(
            hwnd_raw as *mut c_void,
            p_do,
            ptr::null_mut(),
            DROPEFFECT_COPY,
            &mut effect,
        );
        com_release(p_do);
        Ok(hr_drag >= 0)
    }
}

static WIN_BLACKOUT_WANTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static WIN_BLACKOUT_THREAD_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

const BLACKOUT_SWP_FLAGS: u32 = 0x0010 | 0x0040 | 0x0400; // SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSENDCHANGING

unsafe fn sync_blackout_curtain_to_virtual_screen(hwnd: *mut c_void) -> (i32, i32, i32, i32) {
    let hwnd_topmost = (-1isize) as *mut c_void;
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(480);
        let _ = SetWindowPos(hwnd, hwnd_topmost, vx, vy, vw, vh, BLACKOUT_SWP_FLAGS);
        let _ = InvalidateRect(hwnd, ptr::null(), 1);
        (vx, vy, vw, vh)
    }
}

extern "system" fn blackout_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const WM_DISPLAYCHANGE: u32 = 0x007E;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_DPICHANGED: u32 = 0x02E0;
    const HTTRANSPARENT: isize = -1;
    const MA_NOACTIVATE: isize = 3;

    match msg {
        // Belt-and-suspenders click-through guarantee alongside `WS_EX_LAYERED | WS_EX_TRANSPARENT`.
        WM_NCHITTEST => return HTTRANSPARENT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE,
        // Reposition synchronously (<1ms) across the full multi-monitor virtual desktop
        // (including negative secondary-monitor coordinates) on resolution / DPI / hotplug changes!
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => unsafe {
            let _ = sync_blackout_curtain_to_virtual_screen(hwnd);
        },
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Windows 10 (2004+) / Windows 11 Privacy Screen Blackout:
/// Spawns a topmost click-through (`WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT |
/// WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) solid `#000000` curtain across the entire virtual
/// desktop (`SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN`) with `WDA_EXCLUDEFROMCAPTURE (0x11)` so
/// physical monitors turn pitch-black while DXGI/WGC/BitBlt screen capture and `SendInput`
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
    let _ = std::thread::Builder::new()
        .name("kuku-win-blackout".into())
        .spawn(|| {
            enter_per_monitor_dpi_v2_thread();
            loop {
                if !WIN_BLACKOUT_WANTED.load(Ordering::SeqCst) {
                    WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                    if !WIN_BLACKOUT_WANTED.load(Ordering::SeqCst)
                        || WIN_BLACKOUT_THREAD_RUNNING
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
                            .is_err()
                    {
                        break;
                    }
                }
                unsafe {
                    const SM_REMOTESESSION: i32 = 0x1000;
                    // Inside a Windows RDP session there is no local physical monitor to shield,
                    // and RDP mirror GDI drivers may ignore `WDA_EXCLUDEFROMCAPTURE` and black out
                    // the remote stream itself. Fail safe without creating a curtain.
                    if GetSystemMetrics(SM_REMOTESESSION) != 0 {
                        kuku_proto::record_diag(
                            kuku_proto::DiagLevel::Warn,
                            "video.privacy",
                            "privacy blackout skipped inside RDP remote session",
                        );
                        WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                        WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                        break;
                    }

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
                    const WS_EX_TOPMOST: u32 = 0x0000_0008;
                    const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
                    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
                    const WS_EX_LAYERED: u32 = 0x0008_0000;
                    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
                    const LWA_ALPHA: u32 = 0x0000_0002;
                    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
                    const PM_REMOVE: u32 = 0x0001;
                    let hwnd_topmost = (-1isize) as *mut c_void;

                    // Create initially HIDDEN (`WS_POPUP` without `WS_VISIBLE`) so we verify
                    // both `SetLayeredWindowAttributes` (click-through) and `WDA_EXCLUDEFROMCAPTURE`
                    // BEFORE DWM ever composites a single frame onto the captured stream!
                    let hwnd = CreateWindowExW(
                        WS_EX_TOPMOST
                            | WS_EX_LAYERED
                            | WS_EX_TRANSPARENT
                            | WS_EX_TOOLWINDOW
                            | WS_EX_NOACTIVATE,
                        class_name.as_ptr(),
                        title.as_ptr(),
                        WS_POPUP,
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
                        WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                        WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                        break;
                    }

                    let layered_ok = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0;
                    let affinity_set =
                        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0;
                    let mut verified_affinity: u32 = 0;
                    let affinity_verified = affinity_set
                        && GetWindowDisplayAffinity(hwnd, &mut verified_affinity) != 0
                        && verified_affinity == WDA_EXCLUDEFROMCAPTURE;

                    if !layered_ok || !affinity_verified {
                        // Older pre-2004 build or unsupported display driver cannot exclude the
                        // curtain from capture or guarantee layered click-through; destroy the
                        // still-hidden HWND immediately so the remote stream is NEVER blinded.
                        let _ = DestroyWindow(hwnd);
                        if !black_brush.is_null() {
                            let _ = DeleteObject(black_brush);
                        }
                        kuku_proto::record_diag(
                            kuku_proto::DiagLevel::Warn,
                            "video.privacy",
                            &format!(
                                "privacy blackout unsupported on host (layered_ok={layered_ok} affinity_verified={affinity_verified})"
                            ),
                        );
                        WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                        WIN_BLACKOUT_THREAD_RUNNING.store(false, Ordering::SeqCst);
                        break;
                    }

                    (vx, vy, vw, vh) = sync_blackout_curtain_to_virtual_screen(hwnd);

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
                            let mut cur_aff: u32 = 0;
                            if (GetWindowDisplayAffinity(hwnd, &mut cur_aff) == 0
                                || cur_aff != WDA_EXCLUDEFROMCAPTURE)
                                && SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0
                            {
                                // GPU TDR / session change dropped capture exclusion: abort
                                // blackout immediately rather than blinding the remote viewer!
                                WIN_BLACKOUT_WANTED.store(false, Ordering::SeqCst);
                                break;
                            }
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
                                BLACKOUT_SWP_FLAGS,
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
                if !WIN_BLACKOUT_WANTED.load(Ordering::SeqCst)
                    || WIN_BLACKOUT_THREAD_RUNNING
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
                        .is_err()
                {
                    break;
                }
            }
        });
}

type WinUipiFilesDroppedCb = std::sync::Arc<dyn Fn(Vec<String>, i32, i32) + Send + Sync>;

struct WinUipiDropHookEntry {
    prev_wndproc: isize,
    on_drop: WinUipiFilesDroppedCb,
}

static WIN_UIPI_DROP_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<isize, WinUipiDropHookEntry>>,
> = std::sync::OnceLock::new();

const WM_DROPFILES_MSG: u32 = 0x0233;
const WM_COPYDATA_MSG: u32 = 0x004A;
const WM_COPYGLOBALDATA_MSG: u32 = 0x0049;
const WM_NCDESTROY_MSG: u32 = 0x0082;
const MSGFLT_ALLOW_ACTION: u32 = 1;
const GWLP_WNDPROC_INDEX: i32 = -4;
const KUKU_UIPI_DROP_SUBCLASS_ID: usize = 0x4B55_4B55_4452_5031;

type WinSubclassProcFn = unsafe extern "system" fn(
    hwnd: *mut c_void,
    u_msg: u32,
    w_param: usize,
    l_param: isize,
    u_id_subclass: usize,
    dw_ref_data: usize,
) -> isize;

type SetWindowSubclassFn = unsafe extern "system" fn(
    hwnd: *mut c_void,
    pfn_subclass: WinSubclassProcFn,
    u_id_subclass: usize,
    dw_ref_data: usize,
) -> i32;

type DefSubclassProcFn = unsafe extern "system" fn(
    hwnd: *mut c_void,
    u_msg: u32,
    w_param: usize,
    l_param: isize,
) -> isize;

type RemoveWindowSubclassFn = unsafe extern "system" fn(
    hwnd: *mut c_void,
    pfn_subclass: WinSubclassProcFn,
    u_id_subclass: usize,
) -> i32;

#[derive(Clone, Copy)]
struct ComctlSubclassFns {
    set_subclass: SetWindowSubclassFn,
    def_subclass: DefSubclassProcFn,
    remove_subclass: RemoveWindowSubclassFn,
}

fn comctl_subclass_fns() -> Option<ComctlSubclassFns> {
    static FNS: std::sync::OnceLock<Option<ComctlSubclassFns>> = std::sync::OnceLock::new();
    *FNS.get_or_init(|| unsafe {
        let dll = wide_z("comctl32.dll");
        let mut hmod = GetModuleHandleW(dll.as_ptr());
        if hmod.is_null() {
            hmod = LoadLibraryW(dll.as_ptr());
        }
        if hmod.is_null() {
            return None;
        }
        let p_set = GetProcAddress(hmod, c"SetWindowSubclass".as_ptr());
        let p_def = GetProcAddress(hmod, c"DefSubclassProc".as_ptr());
        let p_rem = GetProcAddress(hmod, c"RemoveWindowSubclass".as_ptr());
        if p_set.is_null() || p_def.is_null() || p_rem.is_null() {
            return None;
        }
        Some(ComctlSubclassFns {
            set_subclass: std::mem::transmute::<*const c_void, SetWindowSubclassFn>(p_set),
            def_subclass: std::mem::transmute::<*const c_void, DefSubclassProcFn>(p_def),
            remove_subclass: std::mem::transmute::<*const c_void, RemoveWindowSubclassFn>(p_rem),
        })
    })
}

fn win_uipi_hooks_map()
-> &'static std::sync::Mutex<std::collections::HashMap<isize, WinUipiDropHookEntry>> {
    WIN_UIPI_DROP_HOOKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

unsafe fn set_window_wndproc_ptr(hwnd: *mut c_void, new_proc: isize) -> isize {
    #[cfg(target_pointer_width = "64")]
    {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC_INDEX, new_proc) }
    }
    #[cfg(target_pointer_width = "32")]
    {
        unsafe { SetWindowLongW(hwnd, GWLP_WNDPROC_INDEX, new_proc as i32) as isize }
    }
}

unsafe fn allow_uipi_drop_messages_on_hwnd(hwnd: *mut c_void) {
    unsafe {
        let _ =
            ChangeWindowMessageFilterEx(hwnd, WM_DROPFILES_MSG, MSGFLT_ALLOW_ACTION, ptr::null_mut());
        let _ =
            ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA_MSG, MSGFLT_ALLOW_ACTION, ptr::null_mut());
        let _ = ChangeWindowMessageFilterEx(
            hwnd,
            WM_COPYGLOBALDATA_MSG,
            MSGFLT_ALLOW_ACTION,
            ptr::null_mut(),
        );
        DragAcceptFiles(hwnd, 1);
    }
}

fn dispatch_uipi_wm_dropfiles(hwnd_key: isize, hdrop: *mut c_void) {
    if hdrop.is_null() {
        return;
    }
    let mut paths = Vec::new();
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, ptr::null_mut(), 0).min(512);
        paths.reserve(count as usize);
        for i in 0..count {
            let cch = DragQueryFileW(hdrop, i, ptr::null_mut(), 0);
            if cch == 0 {
                continue;
            }
            let mut buf = vec![0u16; (cch as usize) + 1];
            let copied = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), cch + 1);
            if copied > 0 {
                let s = String::from_utf16_lossy(&buf[..copied as usize]);
                if !s.trim().is_empty() {
                    paths.push(s);
                }
            }
        }
        let _ = DragQueryPoint(hdrop, &mut pt);
        DragFinish(hdrop);
    }

    if paths.is_empty() {
        return;
    }
    let cb_opt = win_uipi_hooks_map()
        .lock()
        .ok()
        .and_then(|g| g.get(&hwnd_key).map(|e| std::sync::Arc::clone(&e.on_drop)));
    if let Some(cb) = cb_opt {
        cb(paths, pt.x, pt.y);
    }
}

unsafe extern "system" fn win_uipi_drop_subclass_proc(
    hwnd: *mut c_void,
    u_msg: u32,
    w_param: usize,
    l_param: isize,
    u_id_subclass: usize,
    _dw_ref_data: usize,
) -> isize {
    let hwnd_key = hwnd as isize;
    if u_msg == WM_DROPFILES_MSG {
        dispatch_uipi_wm_dropfiles(hwnd_key, w_param as *mut c_void);
        return 0;
    }
    if u_msg == WM_NCDESTROY_MSG {
        if let Ok(mut g) = win_uipi_hooks_map().lock() {
            g.remove(&hwnd_key);
        }
        if let Some(fns) = comctl_subclass_fns() {
            unsafe {
                let _ = (fns.remove_subclass)(hwnd, win_uipi_drop_subclass_proc, u_id_subclass);
                return (fns.def_subclass)(hwnd, u_msg, w_param, l_param);
            }
        }
        return unsafe { DefWindowProcW(hwnd, u_msg, w_param, l_param) };
    }
    if let Some(fns) = comctl_subclass_fns() {
        unsafe { (fns.def_subclass)(hwnd, u_msg, w_param, l_param) }
    } else {
        unsafe { DefWindowProcW(hwnd, u_msg, w_param, l_param) }
    }
}

unsafe extern "system" fn win_uipi_drop_wnd_proc(
    hwnd: *mut c_void,
    u_msg: u32,
    w_param: usize,
    l_param: isize,
) -> isize {
    let hwnd_key = hwnd as isize;
    if u_msg == WM_DROPFILES_MSG {
        dispatch_uipi_wm_dropfiles(hwnd_key, w_param as *mut c_void);
        return 0;
    }
    let prev_proc = if u_msg == WM_NCDESTROY_MSG {
        win_uipi_hooks_map()
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&hwnd_key).map(|e| e.prev_wndproc))
            .unwrap_or(0)
    } else {
        win_uipi_hooks_map()
            .lock()
            .ok()
            .and_then(|g| g.get(&hwnd_key).map(|e| e.prev_wndproc))
            .unwrap_or(0)
    };
    let self_proc = win_uipi_drop_wnd_proc as *const () as usize as isize;
    if prev_proc != 0 && prev_proc != self_proc {
        unsafe { CallWindowProcW(prev_proc, hwnd, u_msg, w_param, l_param) }
    } else {
        unsafe { DefWindowProcW(hwnd, u_msg, w_param, l_param) }
    }
}

pub(super) fn enable_window_uipi_file_drop_impl(
    hwnd_isize: isize,
    on_files_dropped: WinUipiFilesDroppedCb,
) {
    if cfg!(test) || hwnd_isize == 0 {
        return;
    }
    let hwnd = hwnd_isize as *mut c_void;
    if unsafe { IsWindow(hwnd) == 0 } {
        return;
    }
    unsafe {
        allow_uipi_drop_messages_on_hwnd(hwnd);
    }

    {
        let mut map = win_uipi_hooks_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get_mut(&hwnd_isize) {
            existing.on_drop = on_files_dropped;
            return;
        }
        map.insert(
            hwnd_isize,
            WinUipiDropHookEntry {
                prev_wndproc: 0,
                on_drop: on_files_dropped,
            },
        );
    }

    let wnd_tid = unsafe { GetWindowThreadProcessId(hwnd, ptr::null_mut()) };
    let cur_tid = unsafe { GetCurrentThreadId() };
    if wnd_tid != 0
        && wnd_tid == cur_tid
        && let Some(fns) = comctl_subclass_fns()
        && unsafe {
            (fns.set_subclass)(
                hwnd,
                win_uipi_drop_subclass_proc,
                KUKU_UIPI_DROP_SUBCLASS_ID,
                0,
            ) != 0
        }
    {
        return;
    }

    let new_proc = win_uipi_drop_wnd_proc as *const () as usize as isize;
    let prev = unsafe { set_window_wndproc_ptr(hwnd, new_proc) };
    let mut map = win_uipi_hooks_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if prev == 0 || prev == new_proc {
        map.remove(&hwnd_isize);
    } else if let Some(entry) = map.get_mut(&hwnd_isize) {
        entry.prev_wndproc = prev;
    }
}

#[cfg(test)]
mod win_unit_tests {
    use super::*;

    #[test]
    fn scaled_cursor_draw_handles_negative_origin_monitors_and_4k_downscale_hotspot() {
        let neg_4k_mon = DesktopMonitorInfo {
            id: "display-1".into(),
            name: "Display 2".into(),
            width: 3840,
            height: 2160,
            origin_x: -3840,
            origin_y: -1080,
            refresh_rate: 120,
            is_primary: false,
            is_virtual: false,
            native_id: 2,
        };
        // Centered 64x64 cursor (hotspot 32,32) at exact center of negative-origin 4K monitor
        // `(-1920, 0)` downscaled 2x to `1920x1080` -> output tip `(960, 540)`, scaled icon `32x32`
        // with scaled hotspot `(16, 16)` -> top-left draw origin `(944, 524)`.
        let (dx, dy, dw, dh) = compute_scaled_cursor_draw_params(
            -1920,
            0,
            &neg_4k_mon,
            1920,
            1080,
            (32, 32, 64, 64),
            128,
        )
        .expect("cursor at center of negative-origin monitor must be visible");
        assert_eq!((dx, dy, dw, dh), (944, 524, 32, 32));

        // Unscaled 1:1 capture preserves native `0x0` DrawIconEx size and exact hotspot
        let (ux, uy, uw, uh) = compute_scaled_cursor_draw_params(
            -3840 + 10,
            -1080 + 5,
            &neg_4k_mon,
            3840,
            2160,
            (16, 16, 32, 32),
            128,
        )
        .expect("partially overlapping top-left cursor must still draw");
        assert_eq!((ux, uy, uw, uh), (-6, -11, 0, 0));

        // Cursor on primary monitor `(1000, 500)` far outside `display-1` is rejected early
        assert!(
            compute_scaled_cursor_draw_params(
                1000,
                500,
                &neg_4k_mon,
                1920,
                1080,
                (0, 0, 32, 32),
                128,
            )
            .is_none()
        );
    }

    #[test]
    fn windows_wheel_text_commit_surrogates_and_power_preflight_behave_deterministically() {
        // 1. Wheel scaling (`line_units = false` is 1:1, `dx` is negated for `MOUSEEVENTF_HWHEEL`)
        assert_eq!(
            compute_windows_wheel_deltas(false, 0.0, -120.0),
            (Some(-120), None)
        );
        assert_eq!(
            compute_windows_wheel_deltas(true, 0.0, -1.0),
            (Some(-120), None)
        );
        assert_eq!(
            compute_windows_wheel_deltas(false, -120.0, 0.0),
            (None, Some(120))
        );
        assert_eq!(
            compute_windows_wheel_deltas(false, 120.0, 0.0),
            (None, Some(-120))
        );

        // 2. Surrogate pair `[hi_down, lo_down, lo_up, hi_up]` + 16-UTF16-unit chunking
        let (units, has_ctrl, chunks) = build_win_text_commit_chunks("😀\n");
        assert_eq!(units, 3);
        assert!(has_ctrl);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 4);
        unsafe {
            assert_eq!(chunks[0][0].u.ki.dw_flags, KEYEVENTF_UNICODE);
            assert_eq!(chunks[0][1].u.ki.dw_flags, KEYEVENTF_UNICODE);
            assert_eq!(
                chunks[0][2].u.ki.dw_flags,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            );
            assert_eq!(
                chunks[0][3].u.ki.dw_flags,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            );
            assert_eq!(chunks[0][0].u.ki.w_scan, chunks[0][3].u.ki.w_scan);
            assert_eq!(chunks[0][1].u.ki.w_scan, chunks[0][2].u.ki.w_scan);
            assert_eq!(chunks[1][0].u.ki.w_vk, 0x0D);
        }

        let (long_units, _, long_chunks) =
            build_win_text_commit_chunks("0123456789abcdef0123456789");
        assert_eq!(long_units, 26);
        assert_eq!(long_chunks.len(), 2);
        assert!(long_chunks.iter().all(|c| c.len() <= 32));

        // 3. Hibernate preflight rejects when S4 or hiberfil.sys is missing
        let mut caps: SystemPowerCapabilitiesRaw = unsafe { zeroed() };
        caps.system_s3 = 1;
        assert!(validate_windows_power_caps(&caps, false).is_ok());
        assert!(
            validate_windows_power_caps(&caps, true)
                .unwrap_err()
                .starts_with("CAPABILITY_UNSUPPORTED:")
        );
        caps.system_s4 = 1;
        caps.hiber_file_present = 1;
        assert!(validate_windows_power_caps(&caps, true).is_ok());

        // 4. Universal `send_key_combo`
        assert_eq!(send_key_combo("ctrl_m").unwrap(), "sent ctrl+m");
        assert_eq!(send_key_combo("F24").unwrap(), "sent f24");
        assert_eq!(send_key_combo("redo").unwrap(), "sent Ctrl+Y");
        assert!(
            send_key_combo("invalid_bogus_key")
                .unwrap_err()
                .starts_with("INVALID_ARGUMENT:")
        );
    }

    #[test]
    fn windows_firewall_rule_matcher_and_black_frame_detector_behave_accurately() {
        let exe = r"c:\program files\kuku remote\kuku-remote-app.exe";
        let good_tcp = "v2.31|Action=Allow|Active=TRUE|Dir=In|Protocol=6|App=C:\\Program Files\\KuKu Remote\\kuku-remote-app.exe|Name=KuKuRemote-In-TCP|\0";
        let wrong_dir = r"v2.31|Action=Allow|Active=TRUE|Dir=Out|Protocol=6|App=C:\Program Files\KuKu Remote\kuku-remote-app.exe|Name=KuKuRemote-In-TCP|";
        let bak_name = r"v2.31|Action=Allow|Active=TRUE|Dir=In|Protocol=6|App=C:\Program Files\KuKu Remote\kuku-remote-app.exe|Name=KuKuRemote-In-TCP.bak|";
        let wrong_proto = r"v2.31|Action=Allow|Active=TRUE|Dir=In|Protocol=6|App=C:\Program Files\KuKu Remote\kuku-remote-app.exe|Name=KuKuRemote-In-UDP|";
        let stale_udp = r"v2.31|Action=Allow|Active=TRUE|Dir=In|Protocol=17|App=C:\Users\me\AppData\Local\KuKu Remote\kuku-remote-app.exe|Name=KuKuRemote-In-UDP|";
        assert!(firewall_rule_matches_exe(
            good_tcp,
            "Name=KuKuRemote-In-TCP",
            Some(exe)
        ));
        assert!(!firewall_rule_matches_exe(
            wrong_dir,
            "Name=KuKuRemote-In-TCP",
            Some(exe)
        ));
        assert!(!firewall_rule_matches_exe(
            bak_name,
            "Name=KuKuRemote-In-TCP",
            Some(exe)
        ));
        assert!(!firewall_rule_matches_exe(
            wrong_proto,
            "Name=KuKuRemote-In-UDP",
            Some(exe)
        ));
        assert!(!firewall_rule_matches_exe(
            stale_udp,
            "Name=KuKuRemote-In-UDP",
            Some(exe)
        ));

        let black = vec![0u8; 64 * 64 * 4];
        assert!(is_sampled_rgba_all_black(&black));
        let mut lit = black;
        lit[0] = 12;
        assert!(!is_sampled_rgba_all_black(&lit));
    }

    #[test]
    fn d3d11_mapped_bilinear_downscale_preserves_1px_strokes_at_1080p_and_2k() {
        const SRC_W: usize = 3840;
        const SRC_H: usize = 2160;
        let mut bgra_4k = vec![0u8; SRC_W * SRC_H * 4];
        let vx = 1921usize;
        let hy = 1081usize;
        for y in 0..SRC_H {
            let row_start = y * SRC_W * 4;
            if y == hy {
                bgra_4k[row_start..row_start + SRC_W * 4].fill(255);
            } else {
                let p = row_start + vx * 4;
                bgra_4k[p..p + 4].fill(255);
            }
        }

        for &(max_h, exp_w, exp_h) in &[(1080u32, 1920u32, 1080u32), (1440u32, 2560u32, 1440u32)] {
            let (out_w, out_h, rgba) = unsafe {
                read_d3d11_mapped_to_rgba(
                    bgra_4k.as_ptr(),
                    SRC_W * 4,
                    SRC_W as u32,
                    SRC_H as u32,
                    windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    max_h,
                )
            }
            .expect("read_d3d11_mapped_to_rgba must succeed");
            assert_eq!((out_w, out_h), (exp_w, exp_h));
            for row in rgba.chunks_exact((out_w as usize) * 4) {
                let row_max = row.as_chunks::<4>().0.iter().map(|px| px[0]).max().unwrap_or(0);
                assert!(row_max >= 64, "1px vertical stroke dropped out at max_h={max_h}");
            }
            let best_h = rgba
                .chunks_exact((out_w as usize) * 4)
                .map(|row| row.as_chunks::<4>().0.iter().map(|px| px[0]).min().unwrap_or(0))
                .max()
                .unwrap_or(0);
            assert!(best_h >= 64, "1px horizontal stroke dropped out at max_h={max_h}");
        }
    }
}
