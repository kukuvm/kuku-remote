//! Desktop System Tray resident daemon + Always-On-Top Active Remote Control Guard Banner.
//!
//! Ensures desktop `KuKu Remote` (`macOS`, `Windows`, `Linux`):
//! 1. Minimizes cleanly to the OS System Tray / Menu Bar when closing the main window (`X`),
//!    preserving background KRP LAN / Cloud / Private Cloud controlled standby.
//! 2. Displays an unmistakable, non-focus-stealing Always-On-Top floating security banner
//!    (`host-guard-banner`) whenever ≥1 remote controller is connected, showing live controller
//!    identity, elapsed time, real-time behavior, and a 1-click Disconnect button.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::AppHandle;
#[cfg(not(mobile))]
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

static ALLOW_APP_EXIT: AtomicBool = AtomicBool::new(false);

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
                    show_main_window(app_handle, Some("settings"));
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
                        show_main_window(app_handle, Some("settings"));
                    }
                }
                "tray_autostart" => {
                    let next = !crate::autostart::is_autostart_enabled();
                    let _ = crate::autostart::set_autostart_enabled(next);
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
                    refresh_desktop_tray_and_guard(app_handle);
                    let _ = app_handle.emit("agent-host-guard-updated", ());
                }
                "tray_quit" => {
                    request_app_quit(app_handle);
                }
                _ => {}
            })
            .on_tray_icon_event(|tray, event| {
                if !cfg!(target_os = "macos") {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle(), None);
                    }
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
            if let Some(tray) = app_clone.tray_by_id(MAIN_TRAY_ID) {
                if let Ok((menu, tooltip)) = build_tray_menu(&app_clone) {
                    let _ = tray.set_menu(Some(menu));
                    let _ = tray.set_tooltip(Some(tooltip));
                }
            }

            let active_count = app_clone
                .try_state::<crate::RemoteAppState>()
                .map(|st| {
                    #[cfg(feature = "role-agent")]
                    {
                        st.agent_backend.active_controller_count()
                    }
                    #[cfg(not(feature = "role-agent"))]
                    {
                        let _ = st;
                        0usize
                    }
                })
                .unwrap_or(0);

            let _ = app_clone.emit("agent-host-guard-updated", ());

            if active_count > 0 {
                if let Some(win) = app_clone.get_webview_window(HOST_GUARD_WINDOW_LABEL) {
                    let _ = win.set_always_on_top(true);
                    let _ = win.show();
                } else {
                    let monitors = crate::desktop_host::list_monitors();
                    let primary = monitors
                        .iter()
                        .find(|m| m.is_primary)
                        .or_else(|| monitors.first());
                    let (pos_x, pos_y) = match primary {
                        Some(m) => (
                            f64::from(m.origin_x) + (f64::from(m.width) - 468.0).max(20.0),
                            f64::from(m.origin_y) + 38.0,
                        ),
                        None => (820.0, 38.0),
                    };
                    if let Ok(win) = WebviewWindowBuilder::new(
                        &app_clone,
                        HOST_GUARD_WINDOW_LABEL,
                        WebviewUrl::App("index.html?view=host-guard".into()),
                    )
                    .title("KuKu 远程安全提示")
                    .inner_size(448.0, 56.0)
                    .position(pos_x, pos_y)
                    .decorations(false)
                    .transparent(true)
                    .always_on_top(true)
                    .resizable(false)
                    .skip_taskbar(true)
                    .focused(false)
                    .visible_on_all_workspaces(true)
                    .build()
                    {
                        let _ = win.set_always_on_top(true);
                        let _ = win.show();
                    }
                }
            } else if let Some(win) = app_clone.get_webview_window(HOST_GUARD_WINDOW_LABEL) {
                let _ = win.hide();
            }
        });
    }
}
