//! Windows Pre-Login Service (`KuKuRemoteService`) and headless `Winlogon` host runtime.
//!
//! Mirrors `autostart::MacosPreloginStatus` so Windows hosts can accept remote connections at the
//! boot login screen before any user signs in, and cleanly hand off to the user's tray instance
//! once desktop sign-in completes.

use std::fs;
use std::path::{Path, PathBuf};

pub const WINDOWS_SERVICE_NAME: &str = "KuKuRemoteService";
pub const WINDOWS_SYSTEM_HOST_DATA_DIR: &str = r"C:\ProgramData\KuKuRemote\SystemHost";
pub const SOURCE_USER_DIR_FILE: &str = "source_user_data_dir.txt";

#[derive(Debug, Clone, serde::Serialize)]
pub struct WindowsPreloginStatus {
    pub supported: bool,
    pub service_installed: bool,
    pub service_running: bool,
    pub sas_enabled: bool,
}

fn copy_host_profile_files(src_dir: &Path, dst_dir: &Path) {
    let _ = fs::create_dir_all(dst_dir);
    let Ok(entries) = fs::read_dir(src_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname == SOURCE_USER_DIR_FILE || fname == "wake.signal" || fname == "prelogin_yield.signal" {
            continue;
        }
        if fname.ends_with(".json") || fname.ends_with(".txt") || fname.ends_with(".key") {
            let _ = fs::copy(&p, dst_dir.join(fname));
        }
    }
}

pub fn stage_windows_system_host_dir(user_data_dir: &Path) -> Result<PathBuf, String> {
    let sys_dir = PathBuf::from(WINDOWS_SYSTEM_HOST_DATA_DIR);
    fs::create_dir_all(&sys_dir)
        .map_err(|e| format!("unable to create SystemHost directory {}: {e}", sys_dir.display()))?;
    copy_host_profile_files(user_data_dir, &sys_dir);
    let _ = fs::write(
        sys_dir.join(SOURCE_USER_DIR_FILE),
        user_data_dir.to_string_lossy().as_bytes(),
    );

    let sec_path = sys_dir.join("host_security.json");
    let mut sec_json: serde_json::Value = fs::read_to_string(&sec_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = sec_json.as_object_mut() {
        obj.insert("hosting_remembered".into(), serde_json::Value::Bool(true));
        obj.insert("remember_hosting_state".into(), serde_json::Value::Bool(true));
        obj.insert("silent_autostart".into(), serde_json::Value::Bool(true));
    }
    if let Ok(serialized) = serde_json::to_string_pretty(&sec_json) {
        let _ = fs::write(&sec_path, serialized);
    }
    Ok(sys_dir)
}

pub fn sync_from_registered_user_dir_to_system() {
    let sys_dir = PathBuf::from(WINDOWS_SYSTEM_HOST_DATA_DIR);
    let src_marker = sys_dir.join(SOURCE_USER_DIR_FILE);
    let Ok(raw) = fs::read_to_string(&src_marker) else {
        return;
    };
    let user_dir = PathBuf::from(raw.trim());
    if user_dir.is_dir() && user_dir != sys_dir {
        let _ = stage_windows_system_host_dir(&user_dir);
    }
}

pub fn sync_cloud_session_back_to_user_dir(sys_dir: &Path) {
    let src_marker = sys_dir.join(SOURCE_USER_DIR_FILE);
    let Ok(raw) = fs::read_to_string(&src_marker) else {
        return;
    };
    let user_dir = PathBuf::from(raw.trim());
    if !user_dir.is_dir() || user_dir == sys_dir {
        return;
    }
    for fname in ["cloud_session.json", "account.json"] {
        let from = sys_dir.join(fname);
        if from.is_file() {
            let _ = fs::copy(&from, user_dir.join(fname));
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn get_windows_prelogin_status() -> WindowsPreloginStatus {
    WindowsPreloginStatus {
        supported: false,
        service_installed: false,
        service_running: false,
        sas_enabled: false,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn install_windows_prelogin_service(_user_data_dir: &Path) -> Result<WindowsPreloginStatus, String> {
    Err("Windows pre-login service is only supported on Windows".to_owned())
}

#[cfg(not(target_os = "windows"))]
pub fn uninstall_windows_prelogin_service() -> Result<WindowsPreloginStatus, String> {
    Err("Windows pre-login service is only supported on Windows".to_owned())
}

#[cfg(target_os = "windows")]
const HANDOFF_DIR: &str = r"C:\Users\Public\KuKuRemote";

#[cfg(target_os = "windows")]
pub fn notify_prelogin_agent_yield_on_windows() {
    let dir = PathBuf::from(HANDOFF_DIR);
    let prelogin_flag = dir.join("prelogin_listening.flag");
    if !prelogin_flag.exists() {
        return;
    }
    let _ = fs::create_dir_all(&dir);
    let yield_flag = dir.join("user_session_yield.flag");
    let _ = fs::write(&yield_flag, b"yield");
    for _ in 0..24 {
        if !prelogin_flag.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = fs::remove_file(&yield_flag);
}

#[cfg(target_os = "windows")]
fn query_sas_generation_enabled() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
            "/v",
            "SoftwareSASGeneration",
        ])
        .output()
        .ok()
        .is_some_and(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            o.status.success() && (s.contains("0x1") || s.contains("0x3"))
        })
}

#[cfg(target_os = "windows")]
pub fn get_windows_prelogin_status() -> WindowsPreloginStatus {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
        SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    };

    let mut installed = false;
    let mut running = false;
    let svc_name: Vec<u16> = WINDOWS_SERVICE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        if let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) {
            if let Ok(svc) = OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_QUERY_STATUS) {
                installed = true;
                let mut status = SERVICE_STATUS::default();
                if QueryServiceStatus(svc, &mut status).is_ok() {
                    running = status.dwCurrentState == SERVICE_RUNNING;
                }
                let _ = CloseServiceHandle(svc);
            }
            let _ = CloseServiceHandle(scm);
        }
    }
    WindowsPreloginStatus {
        supported: true,
        service_installed: installed,
        service_running: running,
        sas_enabled: query_sas_generation_enabled(),
    }
}

#[cfg(target_os = "windows")]
pub fn apply_windows_prelogin_install_elevated(user_data_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let exe_raw = std::env::current_exe()
        .map_err(|e| format!("unable to locate executable: {e}"))?;
    let exe_resolved = fs::canonicalize(&exe_raw).unwrap_or(exe_raw);
    let exe = crate::autostart::normalize_windows_exe_path(&exe_resolved.to_string_lossy());

    stage_windows_system_host_dir(user_data_dir)?;

    let _ = std::process::Command::new("reg")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "add",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
            "/v",
            "SoftwareSASGeneration",
            "/t",
            "REG_DWORD",
            "/d",
            "1",
            "/f",
        ])
        .output();

    let bin_arg = format!("binPath= \"\\\"{exe}\\\" --windows-service\"");
    let exists = get_windows_prelogin_status().service_installed;
    if exists {
        let _ = std::process::Command::new("sc")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["stop", WINDOWS_SERVICE_NAME])
            .output();
        std::thread::sleep(std::time::Duration::from_millis(350));
        let cfg_out = std::process::Command::new("sc")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "config",
                WINDOWS_SERVICE_NAME,
                &bin_arg,
                "start=",
                "auto",
                "obj=",
                "LocalSystem",
                "DisplayName=",
                "KuKu Remote Pre-Login Service",
            ])
            .output()
            .map_err(|e| format!("failed to invoke sc config: {e}"))?;
        if !cfg_out.status.success() {
            // Legacy note: `sc.exe` expects `binPath=` and value as separate args on Win10/11!
            let _ = std::process::Command::new("sc")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "config",
                    WINDOWS_SERVICE_NAME,
                    "binPath=",
                    &format!("\"{exe}\" --windows-service"),
                    "start=",
                    "auto",
                    "obj=",
                    "LocalSystem",
                    "DisplayName=",
                    "KuKu Remote Pre-Login Service",
                ])
                .output();
        }
    } else {
        let create_out = std::process::Command::new("sc")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "create",
                WINDOWS_SERVICE_NAME,
                "binPath=",
                &format!("\"{exe}\" --windows-service"),
                "start=",
                "auto",
                "obj=",
                "LocalSystem",
                "DisplayName=",
                "KuKu Remote Pre-Login Service",
            ])
            .output()
            .map_err(|e| format!("failed to invoke sc create: {e}"))?;
        if !create_out.status.success() {
            let msg = String::from_utf8_lossy(&create_out.stdout);
            return Err(format!("failed to register Windows service: {}", msg.trim()));
        }
    }

    let _ = std::process::Command::new("sc")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "description",
            WINDOWS_SERVICE_NAME,
            "Provides KuKu Remote pre-login screen and input access before Windows user sign-in.",
        ])
        .output();
    let _ = std::process::Command::new("sc")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "failure",
            WINDOWS_SERVICE_NAME,
            "reset=",
            "60",
            "actions=",
            "restart/3000/restart/5000/restart/10000",
        ])
        .output();
    let _ = std::process::Command::new("sc")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["start", WINDOWS_SERVICE_NAME])
        .output();

    Ok(())
}

#[cfg(target_os = "windows")]
pub fn apply_windows_prelogin_uninstall_elevated() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let _ = std::process::Command::new("sc")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["stop", WINDOWS_SERVICE_NAME])
        .output();
    std::thread::sleep(std::time::Duration::from_millis(400));
    let _ = std::process::Command::new("sc")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["delete", WINDOWS_SERVICE_NAME])
        .output();
    let _ = fs::remove_dir_all(r"C:\ProgramData\KuKuRemote");
    let _ = fs::remove_dir_all(HANDOFF_DIR);
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn install_windows_prelogin_service(user_data_dir: &Path) -> Result<WindowsPreloginStatus, String> {
    let _ = crate::autostart::set_autostart_enabled(true);
    let perm = crate::desktop_host::permission_status();
    if perm.is_elevated {
        apply_windows_prelogin_install_elevated(user_data_dir)?;
        for _ in 0..8 {
            let st = get_windows_prelogin_status();
            if st.service_running {
                return Ok(st);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        return Ok(get_windows_prelogin_status());
    }

    let exe_raw = std::env::current_exe()
        .map_err(|e| format!("unable to locate executable: {e}"))?;
    let exe_resolved = fs::canonicalize(&exe_raw).unwrap_or(exe_raw);
    let exe = crate::autostart::normalize_windows_exe_path(&exe_resolved.to_string_lossy());
    let arg_str = format!(
        "--install-windows-prelogin \"{}\"",
        user_data_dir.to_string_lossy().trim_end_matches('\\')
    );
    if !run_elevated_self_command(&exe, &arg_str) {
        return Err("UAC administrator authorization was declined or failed".to_owned());
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let st = get_windows_prelogin_status();
        if st.service_installed && st.service_running {
            return Ok(st);
        }
    }
    let st = get_windows_prelogin_status();
    if st.service_installed {
        Ok(st)
    } else {
        Err("Windows pre-login service did not finish starting in time".to_owned())
    }
}

#[cfg(target_os = "windows")]
pub fn uninstall_windows_prelogin_service() -> Result<WindowsPreloginStatus, String> {
    let perm = crate::desktop_host::permission_status();
    if perm.is_elevated {
        apply_windows_prelogin_uninstall_elevated()?;
        return Ok(get_windows_prelogin_status());
    }
    let exe_raw = std::env::current_exe()
        .map_err(|e| format!("unable to locate executable: {e}"))?;
    let exe_resolved = fs::canonicalize(&exe_raw).unwrap_or(exe_raw);
    let exe = crate::autostart::normalize_windows_exe_path(&exe_resolved.to_string_lossy());
    if !run_elevated_self_command(&exe, "--uninstall-windows-prelogin") {
        return Err("UAC administrator authorization was declined or failed".to_owned());
    }
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let st = get_windows_prelogin_status();
        if !st.service_installed {
            return Ok(st);
        }
    }
    Ok(get_windows_prelogin_status())
}

#[cfg(target_os = "windows")]
fn run_elevated_self_command(exe: &str, params: &str) -> bool {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = exe.encode_utf16().chain(std::iter::once(0)).collect();
    let args: Vec<u16> = params.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            std::ptr::null(),
            0,
        ) > 32
    }
}

#[cfg(target_os = "windows")]
fn is_console_session_user_logged_in(session_id: u32) -> bool {
    use windows::Win32::System::RemoteDesktop::{
        WTSActive, WTSConnectState, WTSFreeMemory, WTSQuerySessionInformationW,
        WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SERVER_HANDLE,
    };

    if session_id == 0 || session_id == 0xFFFF_FFFF {
        return false;
    }
    unsafe {
        let mut buf = windows::core::PWSTR::null();
        let mut bytes: u32 = 0;
        let ok = WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session_id,
            WTSConnectState,
            &mut buf,
            &mut bytes,
        )
        .is_ok();
        if !ok || buf.is_null() {
            return false;
        }
        let state = if bytes as usize >= std::mem::size_of::<WTS_CONNECTSTATE_CLASS>() {
            *(buf.0 as *const WTS_CONNECTSTATE_CLASS)
        } else {
            WTS_CONNECTSTATE_CLASS(-1)
        };
        WTSFreeMemory(buf.0 as *mut _);
        state == WTSActive
    }
}

/// Runs the pure headless KRP + KuKu Cloud Mesh host loop inside the Windows `Winlogon` console
/// session without initializing Edge WebView2 or any Win32 GUI window.
#[cfg(target_os = "windows")]
pub fn run_headless_loginwindow_agent() {
    crate::desktop_host::init_process_dpi_awareness();
    let sys_dir = PathBuf::from(WINDOWS_SYSTEM_HOST_DATA_DIR);
    let _ = fs::create_dir_all(&sys_dir);
    kuku_proto::init_diagnostic_logger(
        "kuku-remote-prelogin",
        kuku_proto::KUKU_APP_DISPLAY_VERSION,
        &sys_dir,
    );
    let handoff = PathBuf::from(HANDOFF_DIR);
    let _ = fs::create_dir_all(&handoff);
    let listening_flag = handoff.join("prelogin_listening.flag");
    let yield_flag = handoff.join("user_session_yield.flag");
    let _ = fs::write(&listening_flag, b"active");

    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        let _ = fs::remove_file(&listening_flag);
        return;
    };

    rt.block_on(async move {
        let state = crate::RemoteAppState::with_data_dir(sys_dir.clone());
        let boot_cloud_url = state
            .account
            .read()
            .ok()
            .and_then(|a| a.cloud_url.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| kuku_proto::DEFAULT_OFFICIAL_CLOUD_URL.to_owned());
        let _ = kuku_remote::refresh_network_profile_from_cloud(&boot_cloud_url).await;

        refresh_headless_session_if_needed(&state).await;
        crate::commands::force_start_loginwindow_hosting(&state);

        let mut last_lan_addrs = {
            #[cfg(feature = "role-agent")]
            {
                state.agent_backend.lan_addrs_if_listening()
            }
            #[cfg(not(feature = "role-agent"))]
            {
                Vec::<String>::new()
            }
        };

        let mut tick: u64 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(160)).await;
            tick = tick.wrapping_add(1);

            if yield_flag.exists() {
                break;
            }

            // Re-sync LAN addresses & Cloud Mesh when Ethernet/Wi-Fi finishes DHCP after reboot
            if tick.is_multiple_of(25) {
                #[cfg(feature = "role-agent")]
                {
                    let cur_addrs = state.agent_backend.lan_addrs_if_listening();
                    let need_rebind = state.agent_backend.krp_port() == 0 || cur_addrs != last_lan_addrs;
                    if need_rebind {
                        last_lan_addrs = cur_addrs;
                        refresh_headless_session_if_needed(&state).await;
                        crate::commands::force_start_loginwindow_hosting(&state);
                    }
                }
            }
        }

        sync_cloud_session_back_to_user_dir(&sys_dir);
        let _ = crate::commands::stop_all_agent_sessions_inner(&state, "user_session_takeover");
        let _ = fs::remove_file(&listening_flag);
        let _ = fs::remove_file(&yield_flag);
    });
}

#[cfg(target_os = "windows")]
async fn refresh_headless_session_if_needed(state: &crate::RemoteAppState) {
    let needs_refresh = state
        .account
        .read()
        .map(|a| !a.signed_in && a.refresh_token.is_some())
        .unwrap_or(false);
    if !needs_refresh {
        return;
    }
    let Some(persisted) = kuku_remote::load_cloud_session(&state.data_dir) else {
        return;
    };
    if persisted.refresh_token.trim().is_empty() {
        return;
    }
    let client = kuku_remote::CloudClient::new(&persisted.cloud_base_url);
    if let Ok(res) = client
        .refresh_session(&persisted.refresh_token, &state.device_id)
        .await
    {
        let updated = kuku_remote::PersistedCloudSession {
            cloud_base_url: persisted.cloud_base_url.clone(),
            access_token: res.access_token.clone(),
            refresh_token: res.refresh_token.clone(),
            lease: res.lease.clone(),
        };
        let _ = kuku_remote::save_cloud_session(&state.data_dir, &updated);
        if let Ok(mut acc) = state.account.write() {
            acc.signed_in = true;
            acc.email = Some(res.lease.email.clone());
            acc.display_name = Some(res.lease.display_name.clone());
            acc.cloud_url = Some(persisted.cloud_base_url);
            acc.device_id = state.device_id.clone();
            acc.access_token = Some(res.access_token);
            acc.refresh_token = Some(res.refresh_token);
            acc.lease = Some(res.lease);
            acc.policy = res.policy;
        }
        sync_cloud_session_back_to_user_dir(&state.data_dir);
    }
}

#[cfg(target_os = "windows")]
static SERVICE_STOP_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "windows")]
static SERVICE_STATUS_HANDLE_RAW: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);

#[cfg(target_os = "windows")]
pub fn run_windows_service_entry() {
    use windows::core::PWSTR;
    use windows::Win32::System::Services::{
        StartServiceCtrlDispatcherW, SERVICE_TABLE_ENTRYW,
    };

    let mut name_w: Vec<u16> = WINDOWS_SERVICE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_w.as_mut_ptr()),
            lpServiceProc: Some(kuku_service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn kuku_service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    use windows::Win32::Foundation::NO_ERROR;
    use windows::Win32::System::Services::{
        SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    };

    if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
        SERVICE_STOP_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
        let handoff = PathBuf::from(HANDOFF_DIR);
        let _ = fs::create_dir_all(&handoff);
        let _ = fs::write(handoff.join("user_session_yield.flag"), b"service_stop");
    } else if control == SERVICE_CONTROL_INTERROGATE {
        return NO_ERROR.0;
    }
    NO_ERROR.0
}

#[cfg(target_os = "windows")]
fn report_scm_state(
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    controls: u32,
) {
    use windows::Win32::Foundation::NO_ERROR;
    use windows::Win32::System::Services::{
        SetServiceStatus, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_WIN32_OWN_PROCESS,
    };

    let raw = SERVICE_STATUS_HANDLE_RAW.load(std::sync::atomic::Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let handle = SERVICE_STATUS_HANDLE(raw as *mut std::ffi::c_void);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls,
        dwWin32ExitCode: NO_ERROR.0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 2000,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
}

#[cfg(target_os = "windows")]
fn spawn_console_prelogin_worker(console_sid: u32) -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary,
        TokenSessionId, TOKEN_ALL_ACCESS,
    };
    use windows::Win32::System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW,
        PROCESS_INFORMATION, STARTUPINFOW,
    };

    let exe_raw = std::env::current_exe().ok()?;
    let exe_resolved = fs::canonicalize(&exe_raw).unwrap_or(exe_raw);
    let exe = crate::autostart::normalize_windows_exe_path(&exe_resolved.to_string_lossy());
    let mut cmd_w: Vec<u16> = format!("\"{exe}\" --autostart --loginwindow-agent")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut desktop_w: Vec<u16> = "winsta0\\default"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut cur_tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut cur_tok).is_err() {
            return None;
        }
        let mut dup_tok = HANDLE::default();
        let dup_ok = DuplicateTokenEx(
            cur_tok,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut dup_tok,
        )
        .is_ok();
        let _ = CloseHandle(cur_tok);
        if !dup_ok {
            return None;
        }
        let sid_bytes = console_sid;
        if SetTokenInformation(
            dup_tok,
            TokenSessionId,
            (&sid_bytes as *const u32) as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_err()
        {
            let _ = CloseHandle(dup_tok);
            return None;
        }

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_w.as_mut_ptr()),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let launched = CreateProcessAsUserW(
            Some(dup_tok),
            PCWSTR::null(),
            Some(PWSTR(cmd_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
        .is_ok();
        let _ = CloseHandle(dup_tok);
        if !launched {
            return None;
        }
        let _ = CloseHandle(pi.hThread);
        Some(pi.hProcess)
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn kuku_service_main(_argc: u32, _argv: *mut windows::core::PWSTR) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
    use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
    use windows::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN,
        SERVICE_ACCEPT_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOPPED,
        SERVICE_STOP_PENDING,
    };
    use windows::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};

    SERVICE_STOP_REQUESTED.store(false, std::sync::atomic::Ordering::SeqCst);
    let svc_name: Vec<u16> = WINDOWS_SERVICE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let Ok(status_handle) = (unsafe {
        RegisterServiceCtrlHandlerExW(
            PCWSTR(svc_name.as_ptr()),
            Some(kuku_service_ctrl_handler),
            None,
        )
    }) else {
        return;
    };
    SERVICE_STATUS_HANDLE_RAW.store(
        status_handle.0 as isize,
        std::sync::atomic::Ordering::SeqCst,
    );
    report_scm_state(SERVICE_START_PENDING, 0);
    report_scm_state(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE,
    );

    let handoff = PathBuf::from(HANDOFF_DIR);
    let _ = fs::create_dir_all(&handoff);
    let yield_flag = handoff.join("user_session_yield.flag");
    let _ = fs::remove_file(&yield_flag);

    let mut worker_proc: Option<(HANDLE, u32)> = None;
    let mut logged_in_ticks: u32 = 0;

    while !SERVICE_STOP_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) {
        if let Some((h, _sid)) = worker_proc {
            let alive = unsafe { WaitForSingleObject(h, 0) == WAIT_TIMEOUT };
            if !alive {
                unsafe {
                    let _ = CloseHandle(h);
                }
                worker_proc = None;
            }
        }

        let console_sid = unsafe { WTSGetActiveConsoleSessionId() };
        if console_sid != 0 && console_sid != 0xFFFF_FFFF {
            let user_logged_in = is_console_session_user_logged_in(console_sid);
            if !user_logged_in {
                logged_in_ticks = 0;
                let _ = fs::remove_file(&yield_flag);
                let wrong_session = worker_proc.is_some_and(|(_, sid)| sid != console_sid);
                if wrong_session
                    && let Some((h, _)) = worker_proc.take()
                {
                    unsafe {
                        let _ = TerminateProcess(h, 0);
                        let _ = CloseHandle(h);
                    }
                }
                if worker_proc.is_none() {
                    sync_from_registered_user_dir_to_system();
                    if let Some(child_h) = spawn_console_prelogin_worker(console_sid) {
                        worker_proc = Some((child_h, console_sid));
                    }
                }
            } else if worker_proc.is_some() {
                // Security & privacy guardrail: once an interactive user signs in, give at most
                // ~6s for graceful handoff via `user_session_yield.flag`, then unconditionally
                // terminate the headless SYSTEM pre-login worker so it NEVER lingers invisibly
                // inside another user's desktop session.
                logged_in_ticks = logged_in_ticks.saturating_add(1);
                if yield_flag.exists() || logged_in_ticks >= 7 {
                    let _ = fs::write(&yield_flag, b"user_logged_in");
                    sync_cloud_session_back_to_user_dir(&PathBuf::from(WINDOWS_SYSTEM_HOST_DATA_DIR));
                    if let Some((h, _)) = worker_proc.take() {
                        unsafe {
                            if WaitForSingleObject(h, 1200) == WAIT_TIMEOUT {
                                let _ = TerminateProcess(h, 0);
                            }
                            let _ = CloseHandle(h);
                        }
                    }
                }
            }
        }

        std::thread::sleep(std::time::Duration::from_millis(850));
    }

    report_scm_state(SERVICE_STOP_PENDING, 0);
    let _ = fs::write(&yield_flag, b"stop");
    if let Some((h, _)) = worker_proc.take() {
        unsafe {
            if WaitForSingleObject(h, 1500) == WAIT_TIMEOUT {
                let _ = TerminateProcess(h, 0);
            }
            let _ = CloseHandle(h);
        }
    }
    let _ = fs::remove_file(handoff.join("prelogin_listening.flag"));
    let _ = fs::remove_file(&yield_flag);
    report_scm_state(SERVICE_STOPPED, 0);
}
