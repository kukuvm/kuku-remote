//! Control-Center Unified Browser SSO & OAuth Handoff (`docs/18-CONTROL-CENTER-UNIFIED-APP-SSO-ARCHITECTURE.md`).
//!
//! Launches `https://control-remote.kukuvm.com/sso?ticket=...` in the system browser so the user
//! can reuse an existing Control Center web session in 1 click or sign in via OAuth (GitHub /
//! Linux.do / Google / OIDC), simultaneously logging into `control-remote` and returning a
//! PKCE-verified `CloudLoginResponse` to `KuKu Remote` with zero tokens ever exposed in URLs.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kuku_proto::{
    CloudAppSsoPollRequest, CloudAppSsoStartRequest, DEFAULT_OFFICIAL_CLOUD_URL, DeviceTrustMode,
    PublicOAuthProviderBrief, hex_encode, resolve_control_center_origin_for_product,
    sha256_hex_str,
};
use kuku_remote::{CloudClient, now_epoch_ms};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(mobile))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(not(mobile))]
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::{
    AccountSessionView, RemoteAppState, active_apk_flavor, current_os_label,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSsoChallengeView {
    pub ticket_id: String,
    pub verification_code: String,
    pub authorize_url: String,
    pub control_origin: String,
    pub expires_at_ms: u64,
    /// `"pending" | "approved" | "expired" | "cancelled"`
    pub status: String,
    pub approved_email: Option<String>,
    pub approved_name: Option<String>,
    pub trust_mode: String,
    pub idle_timeout_mins: u32,
    pub session: Option<AccountSessionView>,
    pub oauth_providers: Vec<PublicOAuthProviderBrief>,
}

struct ActiveAppSsoFlow {
    ticket_id: String,
    verification_code: String,
    authorize_url: String,
    control_origin: String,
    mesh_cloud_url: String,
    code_verifier: String,
    expires_at_ms: u64,
    oauth_providers: Vec<PublicOAuthProviderBrief>,
    shutdown_tx: watch::Sender<bool>,
}

impl Drop for ActiveAppSsoFlow {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        kuku_remote::e2ee::zeroize_string(&mut self.code_verifier);
    }
}

enum AppSsoSlotState {
    Pending(ActiveAppSsoFlow),
    Completed(Box<AppSsoChallengeView>),
}

fn sso_slot() -> &'static Mutex<Option<AppSsoSlotState>> {
    static SLOT: OnceLock<Mutex<Option<AppSsoSlotState>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn sso_poll_lock() -> &'static tokio::sync::Mutex<()> {
    static POLL_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    POLL_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn resolve_mesh_and_control_urls(
    state: &RemoteAppState,
    explicit_cloud_url: Option<&str>,
    auth_scope_override: Option<&str>,
) -> (String, String) {
    let configured = explicit_cloud_url
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            state
                .account
                .read()
                .ok()
                .and_then(|a| a.cloud_url.clone())
                .map(|s| s.trim().trim_end_matches('/').to_owned())
                .filter(|s| !s.is_empty())
        });
    let mesh_url = configured
        .clone()
        .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned());
    let target_scope = auth_scope_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("kuku-remote");
    let control_origin =
        resolve_control_center_origin_for_product(target_scope, configured.as_deref());
    (mesh_url, control_origin)
}

#[cfg(not(mobile))]
fn focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

#[cfg(not(mobile))]
async fn spawn_desktop_wakeup_listener(
    app: AppHandle,
    mut shutdown_rx: watch::Receiver<bool>,
    expires_at_ms: u64,
) -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let port = listener.local_addr().ok()?.port();
    let remain_ms = expires_at_ms.saturating_sub(now_epoch_ms()).max(5_000);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(remain_ms);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep_until(deadline) => break,
                acc = listener.accept() => {
                    let Ok((mut sock, _)) = acc else { continue; };
                    let app_clone = app.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 2048];
                        let _ = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut buf)).await;
                        let body = r#"{"ok":true}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.flush().await;
                        focus_main_window(&app_clone);
                        let _ = app_clone.emit("app-sso-wakeup", ());
                    });
                }
            }
        }
    });
    Some(port)
}

pub async fn list_oauth_providers(
    state: &RemoteAppState,
    cloud_url: Option<String>,
) -> Result<Vec<PublicOAuthProviderBrief>, String> {
    let (_mesh_url, control_origin) =
        resolve_mesh_and_control_urls(state, cloud_url.as_deref(), None);
    CloudClient::new(&control_origin)
        .fetch_public_oauth_providers("kuku-remote")
        .await
}

pub async fn start_app_sso_flow(
    app: &AppHandle,
    state: &RemoteAppState,
    provider_hint: Option<String>,
    cloud_url: Option<String>,
    auth_scope: Option<String>,
) -> Result<AppSsoChallengeView, String> {
    if let Ok(mut guard) = sso_slot().lock() {
        let _ = guard.take();
    }

    let clean_auth_scope = auth_scope
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let (mesh_cloud_url, control_origin) =
        resolve_mesh_and_control_urls(state, cloud_url.as_deref(), clean_auth_scope.as_deref());

    let mut verifier_bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut verifier_bytes);
    let code_verifier = hex_encode(&verifier_bytes);
    let code_challenge_sha256 = sha256_hex_str(&code_verifier);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let est_expiry = now_epoch_ms() + 300_000;

    let bg_shutdown_rx = shutdown_rx.clone();
    #[cfg(not(mobile))]
    let loopback_port =
        spawn_desktop_wakeup_listener(app.clone(), shutdown_rx, est_expiry).await;
    #[cfg(mobile)]
    let loopback_port: Option<u16> = {
        let _ = (shutdown_rx, est_expiry);
        None
    };

    let req = CloudAppSsoStartRequest {
        product: "kuku-remote".to_owned(),
        auth_scope: clean_auth_scope,
        code_challenge_sha256,
        device_id: state.device_id.clone(),
        device_name: crate::resolve_local_device_name(&state.data_dir),
        os_platform: current_os_label().to_owned(),
        node_kind: crate::commands::current_node_kind(),
        apk_flavor: Some(active_apk_flavor()),
        public_key_hex: state.device_pubkey_hex.clone(),
        provider_hint: provider_hint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        loopback_port,
    };

    let start_res = CloudClient::new(&control_origin)
        .app_sso_start(&req)
        .await?;

    crate::commands::open_platform_external_url(app, &start_res.authorize_url)?;

    let view = AppSsoChallengeView {
        ticket_id: start_res.ticket_id.clone(),
        verification_code: start_res.verification_code.clone(),
        authorize_url: start_res.authorize_url.clone(),
        control_origin: start_res.control_origin.clone(),
        expires_at_ms: start_res.expires_at_ms,
        status: "pending".into(),
        approved_email: None,
        approved_name: None,
        trust_mode: "trusted".into(),
        idle_timeout_mins: 30,
        session: None,
        oauth_providers: start_res.oauth_providers.clone(),
    };

    let bg_ticket_id = start_res.ticket_id.clone();
    let bg_expires_at = start_res.expires_at_ms;
    if let Ok(mut guard) = sso_slot().lock() {
        *guard = Some(AppSsoSlotState::Pending(ActiveAppSsoFlow {
            ticket_id: start_res.ticket_id,
            verification_code: start_res.verification_code,
            authorize_url: start_res.authorize_url,
            control_origin: start_res.control_origin,
            mesh_cloud_url,
            code_verifier,
            expires_at_ms: start_res.expires_at_ms,
            oauth_providers: start_res.oauth_providers,
            shutdown_tx,
        }));
    }

    spawn_background_sso_poller(app.clone(), bg_ticket_id, bg_shutdown_rx, bg_expires_at);

    Ok(view)
}

fn spawn_background_sso_poller(
    app: AppHandle,
    ticket_id: String,
    mut shutdown_rx: watch::Receiver<bool>,
    expires_at_ms: u64,
) {
    let remain_ms = expires_at_ms.saturating_sub(now_epoch_ms()).max(5_000);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(remain_ms + 2_000);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(1400));
        // Skip the immediate 0ms tick so the browser has time to open first.
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep_until(deadline) => break,
                _ = ticker.tick() => {
                    let state = app.state::<RemoteAppState>();
                    if let Ok(res) = poll_app_sso_flow(&app, &state, &ticket_id).await
                        && res.status != "pending"
                    {
                        break;
                    }
                }
            }
        }
    });
}

pub async fn poll_app_sso_flow(
    app: &AppHandle,
    state: &RemoteAppState,
    ticket_id: &str,
) -> Result<AppSsoChallengeView, String> {
    let _poll_guard = sso_poll_lock().lock().await;
    let clean_ticket = ticket_id.trim();
    let now = now_epoch_ms();
    let snapshot = {
        let Ok(mut guard) = sso_slot().lock() else {
            return Err("sso lock poisoned".into());
        };
        match guard.as_ref() {
            Some(AppSsoSlotState::Completed(done)) if done.ticket_id == clean_ticket => {
                return Ok((**done).clone());
            }
            None | Some(AppSsoSlotState::Completed(_)) => {
                return Ok(AppSsoChallengeView {
                    ticket_id: ticket_id.to_owned(),
                    verification_code: String::new(),
                    authorize_url: String::new(),
                    control_origin: String::new(),
                    expires_at_ms: 0,
                    status: "cancelled".into(),
                    approved_email: None,
                    approved_name: None,
                    trust_mode: "trusted".into(),
                    idle_timeout_mins: 30,
                    session: None,
                    oauth_providers: Vec::new(),
                });
            }
            Some(AppSsoSlotState::Pending(flow)) => {
                if flow.ticket_id != clean_ticket || flow.expires_at_ms <= now {
                    let expired_view = AppSsoChallengeView {
                        ticket_id: ticket_id.to_owned(),
                        verification_code: flow.verification_code.clone(),
                        authorize_url: flow.authorize_url.clone(),
                        control_origin: flow.control_origin.clone(),
                        expires_at_ms: flow.expires_at_ms,
                        status: "expired".into(),
                        approved_email: None,
                        approved_name: None,
                        trust_mode: "trusted".into(),
                        idle_timeout_mins: 30,
                        session: None,
                        oauth_providers: Vec::new(),
                    };
                    if flow.ticket_id == clean_ticket && flow.expires_at_ms <= now {
                        *guard = Some(AppSsoSlotState::Completed(Box::new(expired_view.clone())));
                    }
                    return Ok(expired_view);
                }
                (
                    flow.verification_code.clone(),
                    flow.authorize_url.clone(),
                    flow.control_origin.clone(),
                    flow.mesh_cloud_url.clone(),
                    flow.code_verifier.clone(),
                    flow.expires_at_ms,
                    flow.oauth_providers.clone(),
                )
            }
        }
    };

    let (
        verification_code,
        authorize_url,
        control_origin,
        mesh_cloud_url,
        mut verifier_copy,
        expires_at_ms,
        oauth_providers,
    ) = snapshot;

    let poll_req = CloudAppSsoPollRequest {
        code_verifier: verifier_copy.clone(),
        device_id: state.device_id.clone(),
    };
    kuku_remote::e2ee::zeroize_string(&mut verifier_copy);

    let poll_res = CloudClient::new(&control_origin)
        .app_sso_poll(clean_ticket, &poll_req)
        .await?;

    let tm_str = match poll_res.trust_mode {
        DeviceTrustMode::Temporary => "temporary",
        DeviceTrustMode::Trusted => "trusted",
    }
    .to_owned();

    if poll_res.status == "approved"
        && let Some(login_resp) = poll_res.login
    {
        let session = crate::commands::activate_logged_in_session(
            state,
            login_resp,
            Some(mesh_cloud_url),
            poll_res.trust_mode,
            poll_res.idle_timeout_mins.clamp(5, 720),
        );
        let approved_view = AppSsoChallengeView {
            ticket_id: clean_ticket.to_owned(),
            verification_code,
            authorize_url,
            control_origin,
            expires_at_ms,
            status: "approved".into(),
            approved_email: poll_res.approved_email,
            approved_name: poll_res.approved_name,
            trust_mode: tm_str,
            idle_timeout_mins: poll_res.idle_timeout_mins,
            session: Some(session),
            oauth_providers,
        };
        if let Ok(mut guard) = sso_slot().lock()
            && matches!(
                guard.as_ref(),
                Some(AppSsoSlotState::Pending(f)) if f.ticket_id == clean_ticket
            )
        {
            *guard = Some(AppSsoSlotState::Completed(Box::new(approved_view.clone())));
        }
        #[cfg(not(mobile))]
        focus_main_window(app);
        let _ = app.emit("account-sso-approved", &approved_view);
        return Ok(approved_view);
    }

    let next_view = AppSsoChallengeView {
        ticket_id: clean_ticket.to_owned(),
        verification_code,
        authorize_url,
        control_origin,
        expires_at_ms,
        status: poll_res.status.clone(),
        approved_email: poll_res.approved_email,
        approved_name: poll_res.approved_name,
        trust_mode: tm_str,
        idle_timeout_mins: poll_res.idle_timeout_mins,
        session: None,
        oauth_providers,
    };

    if (poll_res.status == "expired" || poll_res.status == "cancelled")
        && let Ok(mut guard) = sso_slot().lock()
        && matches!(
            guard.as_ref(),
            Some(AppSsoSlotState::Pending(f)) if f.ticket_id == clean_ticket
        )
    {
        *guard = Some(AppSsoSlotState::Completed(Box::new(next_view.clone())));
    }

    Ok(next_view)
}

pub fn cancel_app_sso_flow() {
    if let Ok(mut guard) = sso_slot().lock()
        && matches!(*guard, Some(AppSsoSlotState::Pending(_)))
    {
        let _ = guard.take();
    }
}
