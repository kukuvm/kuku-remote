//! Windows window-capture fallback (`wgc_fallback`) used ONLY when a running emulator has ADB
//! disabled or unreachable, providing visible-window capture + window-relative mouse/key injection.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
#[cfg(target_os = "windows")]
use std::time::Duration;

use kuku_proto::KrpInputPacket;

use super::frame_source::{EmulatorFrameSource, EncodedVideoFrame, RgbaVideoFrame};

pub struct WgcWindowFallback {
    hwnd: isize,
    alive: Arc<AtomicBool>,
    seq: Arc<AtomicU32>,
    latest: Arc<RwLock<Option<RgbaVideoFrame>>>,
}

impl WgcWindowFallback {
    #[cfg(not(target_os = "windows"))]
    pub fn start(
        hwnd: isize,
        frame_notify: Arc<tokio::sync::Notify>,
    ) -> Result<Self, String> {
        let _ = (hwnd, frame_notify);
        Err("WGC window fallback is only supported on Windows".into())
    }

    #[cfg(target_os = "windows")]
    pub fn start(
        hwnd: isize,
        frame_notify: Arc<tokio::sync::Notify>,
    ) -> Result<Self, String> {
        if hwnd == 0 {
            return Err("cannot start WGC window fallback without a valid HWND".into());
        }
        let alive = Arc::new(AtomicBool::new(true));
        let seq = Arc::new(AtomicU32::new(0));
        let latest: Arc<RwLock<Option<RgbaVideoFrame>>> = Arc::new(RwLock::new(None));

        let alive_bg = Arc::clone(&alive);
        let seq_bg = Arc::clone(&seq);
        let latest_bg = Arc::clone(&latest);

        std::thread::Builder::new()
            .name(format!("kuku-emu-wgc-{hwnd}"))
            .spawn(move || {
                while alive_bg.load(Ordering::Relaxed) {
                    if let Some((w, h, rgba)) = capture_hwnd_rgba(hwnd) {
                        let next = seq_bg.fetch_add(1, Ordering::SeqCst).wrapping_add(1).max(1);
                        if let Ok(mut g) = latest_bg.write() {
                            *g = Some(RgbaVideoFrame {
                                width: w,
                                height: h,
                                seq: next,
                                rotation_deg: 0,
                                bytes: Arc::new(rgba),
                            });
                        }
                        frame_notify.notify_waiters();
                    }
                    std::thread::sleep(Duration::from_millis(33));
                }
            })
            .map_err(|e| format!("failed to spawn WGC fallback capture thread: {e}"))?;

        Ok(Self {
            hwnd,
            alive,
            seq,
            latest,
        })
    }
}

impl Drop for WgcWindowFallback {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

impl EmulatorFrameSource for WgcWindowFallback {
    fn capture_mode(&self) -> &'static str {
        "wgc_fallback"
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    fn latest_video_frame(&self, _after_seq: u32) -> Option<EncodedVideoFrame> {
        None
    }

    fn latest_rgba_seq(&self) -> Option<u32> {
        let s = self.seq.load(Ordering::SeqCst);
        if s > 0 { Some(s) } else { None }
    }

    fn latest_rgba_frame(&self) -> Option<RgbaVideoFrame> {
        self.latest.read().ok().and_then(|g| g.clone())
    }

    fn next_audio_frame(&self, _after_seq: u32) -> Option<(u32, Arc<Vec<u8>>)> {
        None
    }

    fn dispatch_input(&self, packet: &KrpInputPacket) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            dispatch_window_input_win32(self.hwnd, packet)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (self.hwnd, packet);
            Err("window fallback input is only supported on Windows".into())
        }
    }

    fn set_clipboard(&self, text: &str) -> Result<(), String> {
        crate::desktop_host::set_clipboard(text)
    }

    fn request_keyframe(&self) {}

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.latest
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|f| (f.width, f.height)))
    }

    fn shutdown(&self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

#[cfg(target_os = "windows")]
fn capture_hwnd_rgba(hwnd_raw: isize) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    };

    unsafe extern "system" {
        fn GetClientRect(hwnd: *mut std::ffi::c_void, lp_rect: *mut RECT) -> i32;
        fn IsWindow(hwnd: *mut std::ffi::c_void) -> i32;
        fn PrintWindow(hwnd: *mut std::ffi::c_void, hdc_blt: isize, n_flags: u32) -> i32;
    }

    const PW_CLIENTONLY: u32 = 0x0000_0001;
    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;

    let hwnd_ptr = hwnd_raw as *mut std::ffi::c_void;
    if unsafe { IsWindow(hwnd_ptr) } == 0 {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd_ptr, &mut rect) } == 0 {
        return None;
    }
    let w = (rect.right - rect.left).max(0) as u32;
    let h = (rect.bottom - rect.top).max(0) as u32;
    if w < 16 || h < 16 || w > 8192 || h > 8192 {
        return None;
    }

    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    let hdc_win = unsafe { GetDC(Some(hwnd)) };
    if hdc_win.is_invalid() {
        return None;
    }
    let hdc_mem = unsafe { CreateCompatibleDC(Some(hdc_win)) };
    let hbm = unsafe { CreateCompatibleBitmap(hdc_win, w as i32, h as i32) };
    if hdc_mem.is_invalid() || hbm.is_invalid() {
        if !hbm.is_invalid() {
            unsafe {
                let _ = DeleteObject(hbm.into());
            }
        }
        if !hdc_mem.is_invalid() {
            unsafe {
                let _ = DeleteDC(hdc_mem);
            }
        }
        unsafe {
            let _ = ReleaseDC(Some(hwnd), hdc_win);
        }
        return None;
    }

    let old_obj = unsafe { SelectObject(hdc_mem, hbm.into()) };
    let ok = unsafe {
        PrintWindow(
            hwnd_ptr,
            hdc_mem.0 as isize,
            PW_CLIENTONLY | PW_RENDERFULLCONTENT,
        )
    } != 0;

    let mut out = if ok {
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = unsafe {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                h,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines > 0 {
            for px in bgra.as_chunks_mut::<4>().0 {
                px.swap(0, 2); // BGRA -> RGBA
                px[3] = 255;
            }
            Some((w, h, bgra))
        } else {
            None
        }
    } else {
        None
    };

    unsafe {
        let _ = SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(Some(hwnd), hdc_win);
    }
    out.take()
}

#[cfg(target_os = "windows")]
fn dispatch_window_input_win32(hwnd_raw: isize, packet: &KrpInputPacket) -> Result<(), String> {
    use windows::Win32::Foundation::RECT;

    unsafe extern "system" {
        fn GetClientRect(hwnd: *mut std::ffi::c_void, lp_rect: *mut RECT) -> i32;
        fn PostMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const MK_LBUTTON: usize = 0x0001;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const VK_ESCAPE: usize = 0x1B;

    let hwnd_ptr = hwnd_raw as *mut std::ffi::c_void;
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd_ptr, &mut rect) } == 0 {
        return Err("emulator window is not available".into());
    }
    let w = (rect.right - rect.left).max(1) as f32;
    let h = (rect.bottom - rect.top).max(1) as f32;

    let pack_lparam = |x: i32, y: i32| -> isize {
        let lx = (x.clamp(0, 0x7FFF) as u32) & 0xFFFF;
        let ly = (y.clamp(0, 0x7FFF) as u32) & 0xFFFF;
        ((ly << 16) | lx) as isize
    };

    match packet {
        KrpInputPacket::Multitouch { slots, normalized } => {
            if let Some(s) = slots.first() {
                let x = if *normalized {
                    ((s.x.min(65_535) as f32 / 65_535.0) * w) as i32
                } else {
                    s.x.min(i32::MAX as u32) as i32
                };
                let y = if *normalized {
                    ((s.y.min(65_535) as f32 / 65_535.0) * h) as i32
                } else {
                    s.y.min(i32::MAX as u32) as i32
                };
                let lp = pack_lparam(x, y);
                let (msg, wp) = if s.tracking_id < 0 || s.pressure == 0 {
                    (WM_LBUTTONUP, 0)
                } else {
                    (WM_LBUTTONDOWN, MK_LBUTTON)
                };
                unsafe {
                    let _ = PostMessageW(hwnd_ptr, msg, wp, lp);
                }
            }
        }
        KrpInputPacket::PointerMouse {
            relative,
            buttons,
            x_or_dx,
            y_or_dy,
        } if !*relative => {
            let x = ((*x_or_dx as f32 / 65_535.0) * w) as i32;
            let y = ((*y_or_dy as f32 / 65_535.0) * h) as i32;
            let lp = pack_lparam(x, y);
            let msg = if (*buttons & 0x01) != 0 {
                WM_MOUSEMOVE
            } else {
                WM_LBUTTONUP
            };
            let wp = if (*buttons & 0x01) != 0 {
                MK_LBUTTON
            } else {
                0
            };
            unsafe {
                let _ = PostMessageW(hwnd_ptr, msg, wp, lp);
            }
        }
        KrpInputPacket::NavAction(kuku_proto::NavActionCode::Back) => unsafe {
            let _ = PostMessageW(hwnd_ptr, WM_KEYDOWN, VK_ESCAPE, 0);
            let _ = PostMessageW(hwnd_ptr, WM_KEYUP, VK_ESCAPE, 0);
        },
        _ => {}
    }
    Ok(())
}
