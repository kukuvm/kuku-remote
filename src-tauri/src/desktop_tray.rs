//! Desktop System Tray resident daemon + Always-On-Top Active Remote Control Guard Banner.
//!
//! Ensures desktop `KuKu Remote` (`macOS`, `Windows`, `Linux`):
//! 1. Minimizes cleanly to the OS System Tray / Menu Bar when closing the main window (`X`),
//!    preserving background KRP LAN / Cloud / Private Cloud controlled standby.
//! 2. Displays an unmistakable, non-focus-stealing Always-On-Top floating security banner
//!    (`host-guard-banner`) whenever ≥1 remote controller is connected, showing live controller
//!    identity, elapsed time, real-time behavior, and a 1-click Disconnect button.

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(mobile))]
use std::sync::atomic::AtomicU64;
use tauri::AppHandle;
#[cfg(not(mobile))]
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

static ALLOW_APP_EXIT: AtomicBool = AtomicBool::new(false);
#[cfg(not(mobile))]
static WAS_GUARD_VISIBLE: AtomicBool = AtomicBool::new(false);
#[cfg(not(mobile))]
static GUARD_SPAWNING: AtomicBool = AtomicBool::new(false);
#[cfg(not(mobile))]
static LAST_GUARD_WORK_HASH: AtomicU64 = AtomicU64::new(0);
#[cfg(not(mobile))]
static LAST_TRAY_MENU_HASH: AtomicU64 = AtomicU64::new(0);

#[cfg(not(mobile))]
fn invalidate_tray_menu_cache() {
    LAST_TRAY_MENU_HASH.store(0, Ordering::SeqCst);
}

pub const MAIN_TRAY_ID: &str = "kuku-main-tray";
pub const HOST_GUARD_WINDOW_LABEL: &str = "host-guard-banner";

pub fn is_quitting() -> bool {
    ALLOW_APP_EXIT.load(Ordering::SeqCst)
}

pub fn mark_quitting() {
    ALLOW_APP_EXIT.store(true, Ordering::SeqCst);
}

pub fn request_app_quit(app: &AppHandle) {
    ALLOW_APP_EXIT.store(true, Ordering::SeqCst);
    #[cfg(not(mobile))]
    if let Some(st) = app.try_state::<crate::RemoteAppState>() {
        kuku_proto::mark_clean_process_exit(&st.data_dir);
    }
    app.exit(0);
}

pub fn show_main_window(app: &AppHandle, navigate_section: Option<&str>) {
    #[cfg(mobile)]
    {
        let _ = (app, navigate_section);
    }
    #[cfg(not(mobile))]
    {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
        if let Some(sec) = navigate_section {
            let _ = app.emit("navigate-main-section", sec);
        }
    }
}

#[cfg(not(mobile))]
fn build_tray_menu(
    app: &AppHandle,
) -> Result<(tauri::menu::Menu<tauri::Wry>, String), tauri::Error> {
    use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder};

    let (listening, active_count, first_peer, close_to_tray) = app
        .try_state::<crate::RemoteAppState>()
        .map(|st| {
            #[cfg(feature = "role-agent")]
            {
                let view = st.agent_backend.status_view();
                let first = view
                    .active_controllers
                    .first()
                    .map(|c| format!("{} ({})", c.client_name, c.client_platform))
                    .unwrap_or_default();
                (
                    view.listening,
                    view.active_controllers.len(),
                    first,
                    view.close_to_tray,
                )
            }
            #[cfg(not(feature = "role-agent"))]
            {
                let _ = st;
                (false, 0usize, String::new(), true)
            }
        })
        .unwrap_or((false, 0, String::new(), true));

    let autostart_on = crate::autostart::is_autostart_enabled();

    let (status_label, tooltip) = if active_count > 0 {
        (
            format!("正在被远控中 ({active_count} 台连接 · {first_peer})"),
            format!("KuKu 远程 · 正在被 {first_peer} 远控"),
        )
    } else if listening {
        (
            "状态：本机被控已开启（后台待命）".to_owned(),
            "KuKu 远程 · 本机被控后台待命中".to_owned(),
        )
    } else {
        (
            "状态：本机被控未开启".to_owned(),
            "KuKu 远程 · 未开启本机被控".to_owned(),
        )
    };

    let status_item = MenuItemBuilder::with_id("tray_status", status_label)
        .enabled(false)
        .build(app)?;
    let open_item = MenuItemBuilder::with_id("tray_open", "打开 KuKu 远程主界面").build(app)?;
    let disconnect_item = MenuItemBuilder::with_id("tray_disconnect", "立即断开当前远控连接")
        .enabled(active_count > 0)
        .build(app)?;
    let toggle_host_label = if listening {
        "关闭本机被控"
    } else {
        "开启本机被控"
    };
    let toggle_host_item =
        MenuItemBuilder::with_id("tray_toggle_host", toggle_host_label).build(app)?;
    let settings_item = MenuItemBuilder::with_id("tray_settings", "安全与后台自启设置...").build(app)?;

    let autostart_item = CheckMenuItemBuilder::with_id("tray_autostart", "开机自动启动")
        .checked(autostart_on)
        .build(app)?;
    let close_tray_item =
        CheckMenuItemBuilder::with_id("tray_close_to_tray", "关闭窗口时驻留后台托盘")
            .checked(close_to_tray)
            .build(app)?;
    let quit_item = MenuItemBuilder::with_id("tray_quit", "完全退出 KuKu 远程").build(app)?;

    let menu = MenuBuilder::new(app)
        .item(&status_item)
        .separator()
        .item(&open_item)
        .item(&disconnect_item)
        .item(&toggle_host_item)
        .item(&settings_item)
        .separator()
        .item(&autostart_item)
        .item(&close_tray_item)
        .separator()
        .item(&quit_item)
        .build()?;

    Ok((menu, tooltip))
}

pub fn setup_desktop_tray(app: &AppHandle) {
    #[cfg(mobile)]
    {
        let _ = app;
    }
    #[cfg(not(mobile))]
    {
        use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        let Ok((menu, tooltip)) = build_tray_menu(app) else {
            return;
        };
        let mut builder = TrayIconBuilder::with_id(MAIN_TRAY_ID)
            .menu(&menu)
            .tooltip(tooltip)
            .show_menu_on_left_click(cfg!(target_os = "macos"))
            .on_menu_event(|app_handle, event| match event.id().as_ref() {
                "tray_open" => {
                    show_main_window(app_handle, None);
                }
                "tray_settings" => {
                    let h = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::spawn_settings_window(&h, "设置与安全");
                    });
                }
                "tray_disconnect" => {
                    if let Some(st) = app_handle.try_state::<crate::RemoteAppState>() {
                        let _ = crate::commands::disconnect_active_agent_sessions_inner(
                            &st,
                            "tray_manual_disconnect",
                        );
                    }
                    refresh_desktop_tray_and_guard(app_handle);
                }
                "tray_toggle_host" => {
                    #[allow(unused_mut)]
                    let mut need_open_settings = false;
                    if let Some(_st) = app_handle.try_state::<crate::RemoteAppState>() {
                        #[cfg(feature = "role-agent")]
                        {
                            if _st.agent_backend.status_view().listening {
                                let _ = crate::commands::stop_all_agent_sessions_inner(
                                    &_st,
                                    "tray_pause_hosting",
                                );
                            } else if crate::commands::resume_agent_hosting_inner(&_st).is_err() {
                                need_open_settings = true;
                            }
                        }
                    }
                    refresh_desktop_tray_and_guard(app_handle);
                    if need_open_settings {
                        let h = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = crate::spawn_settings_window(&h, "设置与安全");
                        });
                    }
                }
                "tray_autostart" => {
                    let next = !crate::autostart::is_autostart_enabled();
                    let _ = crate::autostart::set_autostart_enabled(next);
                    invalidate_tray_menu_cache();
                    refresh_desktop_tray_and_guard(app_handle);
                    let _ = app_handle.emit("agent-host-guard-updated", ());
                }
                "tray_close_to_tray" => {
                    if let Some(_st) = app_handle.try_state::<crate::RemoteAppState>() {
                        #[cfg(feature = "role-agent")]
                        {
                            let next = !_st.agent_backend.close_to_tray();
                            _st.agent_backend.set_host_preferences(None, Some(next), None);
                        }
                    }
                    invalidate_tray_menu_cache();
                    refresh_desktop_tray_and_guard(app_handle);
                    let _ = app_handle.emit("agent-host-guard-updated", ());
                }
                "tray_quit" => {
                    request_app_quit(app_handle);
                }
                _ => {}
            })
            .on_tray_icon_event(|tray, event| {
                if !cfg!(target_os = "macos")
                    && let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle(), None);
                    }
            });

        if let Some(icon) = app.default_window_icon().cloned() {
            builder = builder.icon(icon);
        }
        let _ = builder.build(app);
    }
}

pub fn refresh_desktop_tray_and_guard(app: &AppHandle) {
    #[cfg(mobile)]
    {
        let _ = app;
    }
    #[cfg(not(mobile))]
    {
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            let (listening, active_count, first_peer, close_to_tray) = app_clone
                .try_state::<crate::RemoteAppState>()
                .map(|st| {
                    #[cfg(feature = "role-agent")]
                    {
                        let view = st.agent_backend.status_view();
                        let first = view
                            .active_controllers
                            .first()
                            .map(|c| format!("{} ({})", c.client_name, c.client_platform))
                            .unwrap_or_default();
                        (
                            !st.agent_backend.is_shield_paused()
                                && st.agent_backend.krp_port() > 0,
                            view.active_controllers.len(),
                            first,
                            view.close_to_tray,
                        )
                    }
                    #[cfg(not(feature = "role-agent"))]
                    {
                        let _ = st;
                        (false, 0usize, String::new(), true)
                    }
                })
                .unwrap_or((false, 0, String::new(), true));

            let tray_hash = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                listening.hash(&mut h);
                active_count.hash(&mut h);
                first_peer.hash(&mut h);
                close_to_tray.hash(&mut h);
                h.finish().max(1)
            };
            let prev_tray_hash = LAST_TRAY_MENU_HASH.swap(tray_hash, Ordering::SeqCst);
            if prev_tray_hash != tray_hash
                && let Some(tray) = app_clone.tray_by_id(MAIN_TRAY_ID)
                && let Ok((menu, tooltip)) = build_tray_menu(&app_clone)
            {
                let _ = tray.set_menu(Some(menu));
                let _ = tray.set_tooltip(Some(tooltip));
            }

            crate::desktop_host::sync_host_power_keepawake(listening, active_count);
            let _ = app_clone.emit("agent-host-guard-updated", ());

            if active_count > 0 {
                let cur_work_hash = current_primary_work_hash(&app_clone);
                let session_just_started = !WAS_GUARD_VISIBLE.swap(true, Ordering::SeqCst);
                let display_changed =
                    LAST_GUARD_WORK_HASH.swap(cur_work_hash, Ordering::SeqCst) != cur_work_hash;

                if let Some(win) = app_clone.get_webview_window(HOST_GUARD_WINDOW_LABEL) {
                    // Only reposition/show when a session just started or display bounds changed;
                    // calling `win.show()` / `set_always_on_top` on routine mouse-click activity
                    // updates steals Win32 activation (`WM_CAPTURECHANGED`) and aborts window drags!
                    if session_just_started || display_changed {
                        anchor_guard_window_top_right(&app_clone, &win, 440.0);
                        let _ = win.set_always_on_top(true);
                        let _ = win.show();
                    }
                } else if !GUARD_SPAWNING.swap(true, Ordering::SeqCst) {
                    // CRITICAL: Never call `WebviewWindowBuilder::build()` synchronously on the
                    // Windows STA main thread — Tauri's `create_webview` sends to the main event
                    // loop and blocks on `rx.recv()`, which deadlocks WebView2 on Windows!
                    let spawn_app = app_clone.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Some(existing) = spawn_app.get_webview_window(HOST_GUARD_WINDOW_LABEL)
                        {
                            GUARD_SPAWNING.store(false, Ordering::SeqCst);
                            anchor_guard_window_top_right(&spawn_app, &existing, 440.0);
                            let _ = existing.set_always_on_top(true);
                            let _ = existing.show();
                            return;
                        }
                        let built = WebviewWindowBuilder::new(
                            &spawn_app,
                            HOST_GUARD_WINDOW_LABEL,
                            WebviewUrl::App("index.html?view=host-guard".into()),
                        )
                        .title("KuKu 远程安全提示")
                        .inner_size(440.0, 48.0)
                        .decorations(false)
                        .shadow(true)
                        .transparent(false)
                        .background_color(tauri::window::Color(255, 255, 255, 255))
                        .always_on_top(true)
                        .resizable(false)
                        .skip_taskbar(true)
                        .focused(false)
                        .focusable(false)
                        .visible_on_all_workspaces(true)
                        .build();
                        GUARD_SPAWNING.store(false, Ordering::SeqCst);
                        if let Ok(win) = built {
                            anchor_guard_window_top_right(&spawn_app, &win, 440.0);
                            let _ = win.set_always_on_top(true);
                            let _ = win.show();
                        }
                    });
                }
            } else {
                WAS_GUARD_VISIBLE.store(false, Ordering::SeqCst);
                if let Some(win) = app_clone.get_webview_window(HOST_GUARD_WINDOW_LABEL) {
                    let _ = win.hide();
                }
            }
        });
    }
}

#[cfg(not(mobile))]
fn resolve_target_monitor(app: &AppHandle) -> Option<tauri::Monitor> {
    app.primary_monitor()
        .ok()
        .flatten()
        .or_else(|| app.available_monitors().ok().and_then(|v| v.into_iter().next()))
}

#[cfg(not(mobile))]
fn current_primary_work_hash(app: &AppHandle) -> u64 {
    let Some(m) = resolve_target_monitor(app) else {
        return 0;
    };
    let w = m.work_area();
    ((w.size.width as u64) << 32)
        ^ ((w.size.height as u64) << 16)
        ^ ((w.position.x as i64 as u64) & 0xFFFF)
}

#[cfg(not(mobile))]
pub fn anchor_guard_window_top_right(
    app: &AppHandle,
    win: &tauri::WebviewWindow,
    fallback_logical_w: f64,
) {
    let Some(m) = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| resolve_target_monitor(app))
    else {
        return;
    };
    let work = m.work_area();
    let scale = m.scale_factor();
    let win_w = win
        .outer_size()
        .ok()
        .filter(|s| s.width >= 80)
        .map(|s| s.width as i32)
        .unwrap_or_else(|| (fallback_logical_w * scale).round() as i32);
    let margin_right = (16.0 * scale).round() as i32;
    let margin_top = (8.0 * scale).round() as i32;
    let target_x = (work.position.x + (work.size.width as i32) - win_w - margin_right)
        .max(work.position.x + 8);
    let target_y = work.position.y + margin_top;
    let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
        target_x, target_y,
    )));
}

pub fn set_guard_window_collapsed(app: &AppHandle, collapsed: bool) {
    #[cfg(mobile)]
    {
        let _ = (app, collapsed);
    }
    #[cfg(not(mobile))]
    {
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(win) = app_clone.get_webview_window(HOST_GUARD_WINDOW_LABEL) else {
                return;
            };
            let (next_w, next_h) = if collapsed {
                (172.0, 36.0)
            } else {
                (440.0, 48.0)
            };
            let monitor = win
                .current_monitor()
                .ok()
                .flatten()
                .or_else(|| resolve_target_monitor(&app_clone));
            let scale = monitor.as_ref().map_or(1.0, |m| m.scale_factor());
            let prev_right_edge = win
                .outer_position()
                .ok()
                .zip(win.outer_size().ok())
                .map(|(pos, sz)| (pos.x + (sz.width as i32), pos.y));

            let _ = win.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
                next_w, next_h,
            )));

            let next_phys_w = (next_w * scale).round() as i32;
            if let Some((right_x, cur_y)) = prev_right_edge {
                let mut next_x = right_x - next_phys_w;
                if let Some(m) = monitor {
                    let work = m.work_area();
                    let min_x = work.position.x + 8;
                    let max_x =
                        (work.position.x + (work.size.width as i32) - next_phys_w - 8).max(min_x);
                    next_x = next_x.clamp(min_x, max_x);
                }
                let _ = win.set_position(tauri::Position::Physical(
                    tauri::PhysicalPosition::new(next_x, cur_y),
                ));
            } else {
                anchor_guard_window_top_right(&app_clone, &win, next_w);
            }
        });
    }
}
