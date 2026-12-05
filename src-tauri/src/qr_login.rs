//! Cross-platform QR Code Login (`扫码登录`) with Dual-Transport (Cloud `/v1/auth/qr/*` + Local LAN
//! Direct Challenge) and Trusted vs Temporary Device session modes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuku_proto::{
    CloudLoginResponse, CloudQrConfirmRequest, CloudQrCreateRequest, CloudQrStatusResponse,
    DEFAULT_OFFICIAL_CLOUD_URL, DeviceMeshLease, DeviceTrustMode, EntitlementPolicy,
    MeshDeviceRegistration, RemoteNodeKind, percent_decode, percent_encode,
};
use kuku_remote::{CloudClient, detect_local_lan_ips, now_epoch_ms};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::{
    AccountSessionView, RemoteAppState, active_apk_flavor, current_os_label,
    detect_local_device_name,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopQrLoginChallengeView {
    pub qr_id: String,
    pub qr_uri: String,
    pub expires_at_ms: u64,
    /// `"pending" | "scanned" | "confirmed" | "expired"`
    pub status: String,
    pub scanner_email: Option<String>,
    pub scanner_name: Option<String>,
    pub trust_mode: String,
    pub idle_timeout_mins: u32,
    pub session: Option<AccountSessionView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedQrLoginInfo {
    pub qr_uri: String,
    pub qr_id: String,
    pub desktop_device_id: String,
    pub desktop_name: String,
    pub os_platform: String,
    pub lan_addrs: Vec<String>,
    pub cloud_qr_id: Option<String>,
    pub cloud_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LanQrScanBody {
    id: String,
    nonce: String,
    scanner_email: Option<String>,
    scanner_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LanQrConfirmBody {
    id: String,
    nonce: String,
    trust_mode: DeviceTrustMode,
    idle_timeout_mins: u32,
    login: CloudLoginResponse,
    cloud_url: Option<String>,
}

pub struct ActiveDesktopQrChallenge {
    pub qr_id: String,
    pub nonce: String,
    pub qr_uri: String,
    pub expires_at_ms: u64,
    pub cloud_url: String,
    pub cloud_qr_id: Option<String>,
    pub cloud_secret: Option<String>,
    pub status: String,
    pub scanner_email: Option<String>,
    pub scanner_name: Option<String>,
    pub trust_mode: DeviceTrustMode,
    pub idle_timeout_mins: u32,
    pub confirmed_login: Option<(CloudLoginResponse, Option<String>)>,
    pub shutdown_tx: watch::Sender<bool>,
}

fn parse_query_map(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(percent_decode(k), percent_decode(v));
        }
    }
    map
}

pub fn parse_qr_login_uri(raw: &str) -> Result<(ScannedQrLoginInfo, String, String), String> {
    let trimmed = raw.trim();
    let query = if let Some((_, q)) = trimmed.split_once("qrlogin?") {
        q
    } else if trimmed.contains("id=") && trimmed.contains("dev=") {
        trimmed.trim_start_matches('?')
    } else {
        return Err("无效的 KuKu 远程登录二维码".into());
    };
    let map = parse_query_map(query);
    let qr_id = map
        .get("id")
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "二维码缺少会话标识".to_owned())?;
    let nonce = map.get("n").cloned().unwrap_or_default();
    let desktop_device_id = map
        .get("dev")
        .cloned()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "二维码缺少目标设备标识".to_owned())?;
    let desktop_name = map
        .get("name")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "KuKu Desktop".into());
    let os_platform = map
        .get("os")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "macos".into());
    let pubkey_hex = map.get("pk").cloned().unwrap_or_default();
    let lan_addrs: Vec<String> = map
        .get("lan")
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let cloud_qr_id = map.get("cid").cloned().filter(|s| !s.is_empty());
    let cloud_url = map
        .get("cloud")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned());

    Ok((
        ScannedQrLoginInfo {
            qr_uri: trimmed.to_owned(),
            qr_id,
            desktop_device_id,
            desktop_name,
            os_platform,
            lan_addrs,
            cloud_qr_id,
            cloud_url,
        },
        nonce,
        pubkey_hex,
    ))
}

fn node_kind_from_os(os: &str) -> RemoteNodeKind {
    match os.trim().to_ascii_lowercase().as_str() {
        "macos" => RemoteNodeKind::MacOsDesktop,
        "linux_server" => RemoteNodeKind::LinuxServer,
        "linux" => RemoteNodeKind::LinuxDesktop,
        "windows" => RemoteNodeKind::WindowsDesktop,
        "harmonyos_desktop" | "ohos_2in1" => RemoteNodeKind::HarmonyOsDesktop,
        "harmonyos" | "ohos" | "harmonyos_mobile" => RemoteNodeKind::HarmonyOsMobile,
        _ => RemoteNodeKind::MacOsDesktop,
    }
}

async fn write_http_json(stream: &mut tokio::net::TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

pub async fn start_desktop_qr_challenge(
    state: &RemoteAppState,
    cloud_url: Option<String>,
) -> Result<DesktopQrLoginChallengeView, String> {
    // Shut down any previous QR challenge listener
    if let Ok(mut slot) = state.qr_challenge.lock()
        && let Some(prev) = slot.take() {
            let _ = prev.shutdown_tx.send(true);
        }

    let resolved_cloud = cloud_url
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OFFICIAL_CLOUD_URL.to_owned());

    let qr_id = format!("kqr_{}", &uuid::Uuid::new_v4().simple().to_string()[..20]);
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let now = now_epoch_ms();
    let expires_at_ms = now + 180_000;
    let device_name = detect_local_device_name();
    let os_label = current_os_label().to_owned();
    let node_kind = crate::commands::current_node_kind();

    let listener = TcpListener::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("unable to bind local QR auth listener: {e}"))?;
    let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let lan_addrs: Vec<String> = detect_local_lan_ips(local_port)
        .into_iter()
        .take(3)
        .collect();

    // Try creating a Cloud-relayed QR ticket as well (graceful fallback if offline or older server)
    let create_req = CloudQrCreateRequest {
        device_id: state.device_id.clone(),
        device_name: device_name.clone(),
        os_platform: os_label.clone(),
        node_kind,
        apk_flavor: Some(active_apk_flavor()),
        public_key_hex: state.device_pubkey_hex.clone(),
    };
    let cloud_created = tokio::time::timeout(
        Duration::from_millis(4500),
        CloudClient::new(&resolved_cloud).qr_create(&create_req),
    )
    .await
    .ok()
    .and_then(|r| r.ok());

    let (cloud_qr_id, cloud_secret) = match cloud_created {
        Some(c) => (Some(c.qr_id), Some(c.secret)),
        None => (None, None),
    };

    let qr_uri = format!(
        "kukuremote://qrlogin?v=1&id={}&n={}&dev={}&name={}&os={}&pk={}&lan={}&cid={}&cloud={}",
        percent_encode(&qr_id),
        percent_encode(&nonce),
        percent_encode(&state.device_id),
        percent_encode(&device_name),
        percent_encode(&os_label),
        percent_encode(&state.device_pubkey_hex),
        percent_encode(&lan_addrs.join(",")),
        percent_encode(cloud_qr_id.as_deref().unwrap_or("")),
        percent_encode(&resolved_cloud),
    );

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let shared_slot = Arc::clone(&state.qr_challenge);
    let expected_id = qr_id.clone();
    let expected_nonce = nonce.clone();

    if let Ok(mut slot) = shared_slot.lock() {
        *slot = Some(ActiveDesktopQrChallenge {
            qr_id: qr_id.clone(),
            nonce: nonce.clone(),
            qr_uri: qr_uri.clone(),
            expires_at_ms,
            cloud_url: resolved_cloud,
            cloud_qr_id,
            cloud_secret,
            status: "pending".into(),
            scanner_email: None,
            scanner_name: None,
            trust_mode: DeviceTrustMode::Trusted,
            idle_timeout_mins: 30,
            confirmed_login: None,
            shutdown_tx,
        });
    }

    let slot_bg = Arc::clone(&shared_slot);
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(185);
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
                    let slot_conn = Arc::clone(&slot_bg);
                    let exp_id = expected_id.clone();
                    let exp_nonce = expected_nonce.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 32 * 1024];
                        let mut read_len = 0usize;
                        let mut header_end = None;
                        let mut content_len = 0usize;
                        let read_res = tokio::time::timeout(Duration::from_secs(4), async {
                            loop {
                                let n = sock.read(&mut buf[read_len..]).await.ok()?;
                                if n == 0 {
                                    break;
                                }
                                read_len += n;
                                if header_end.is_none()
                                    && let Some(pos) = buf[..read_len]
                                        .windows(4)
                                        .position(|w| w == b"\r\n\r\n")
                                    {
                                        let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                                        for line in hdr_str.lines() {
                                            if let Some((k, v)) = line.split_once(':')
                                                && k.trim().eq_ignore_ascii_case("content-length") {
                                                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                                                }
                                        }
                                        header_end = Some(pos + 4);
                                    }
                                if let Some(he) = header_end
                                    && (read_len >= he + content_len || read_len >= buf.len()) {
                                        break;
                                    }
                            }
                            Some(())
                        }).await;
                        if read_res.is_err() || header_end.is_none() {
                            return;
                        }
                        let he = header_end.unwrap();
                        let req_head = String::from_utf8_lossy(&buf[..he]).into_owned();
                        let first_line = req_head.lines().next().unwrap_or("");
                        if first_line.starts_with("OPTIONS ") {
                            write_http_json(&mut sock, 204, "").await;
                            return;
                        }
                        let body_slice = &buf[he..read_len.min(he + content_len)];
                        if first_line.starts_with("POST /qr/scan") {
                            let Ok(parsed) = serde_json::from_slice::<LanQrScanBody>(body_slice) else {
                                write_http_json(&mut sock, 400, r#"{"error":"bad json"}"#).await;
                                return;
                            };
                            if parsed.id != exp_id || parsed.nonce != exp_nonce {
                                write_http_json(&mut sock, 401, r#"{"error":"invalid qr nonce"}"#).await;
                                return;
                            }
                            if let Ok(mut g) = slot_conn.lock()
                                && let Some(ref mut ch) = *g
                                    && ch.qr_id == exp_id && ch.status == "pending" {
                                        ch.status = "scanned".into();
                                        ch.scanner_email = parsed.scanner_email;
                                        ch.scanner_name = parsed.scanner_name;
                                    }
                            write_http_json(&mut sock, 200, r#"{"ok":true}"#).await;
                        } else if first_line.starts_with("POST /qr/confirm") {
                            let Ok(parsed) = serde_json::from_slice::<LanQrConfirmBody>(body_slice) else {
                                write_http_json(&mut sock, 400, r#"{"error":"bad json"}"#).await;
                                return;
                            };
                            if parsed.id != exp_id || parsed.nonce != exp_nonce {
                                write_http_json(&mut sock, 401, r#"{"error":"invalid qr nonce"}"#).await;
                                return;
                            }
                            let mut accepted = false;
                            if let Ok(mut g) = slot_conn.lock()
                                && let Some(ref mut ch) = *g
                                    && ch.qr_id == exp_id && ch.expires_at_ms > now_epoch_ms() {
                                        ch.status = "confirmed".into();
                                        ch.trust_mode = parsed.trust_mode;
                                        ch.idle_timeout_mins = parsed.idle_timeout_mins.clamp(5, 720);
                                        ch.confirmed_login = Some((parsed.login, parsed.cloud_url));
                                        accepted = true;
                                    }
                            if accepted {
                                write_http_json(&mut sock, 200, r#"{"ok":true}"#).await;
                            } else {
                                write_http_json(&mut sock, 400, r#"{"error":"qr expired"}"#).await;
                            }
                        } else {
                            write_http_json(&mut sock, 404, r#"{"error":"not found"}"#).await;
                        }
                    });
                }
            }
        }
    });

    Ok(DesktopQrLoginChallengeView {
        qr_id,
        qr_uri,
        expires_at_ms,
        status: "pending".into(),
        scanner_email: None,
        scanner_name: None,
        trust_mode: "trusted".into(),
        idle_timeout_mins: 30,
        session: None,
    })
}

pub async fn poll_desktop_qr_challenge(
    qr_id: &str,
    state: &RemoteAppState,
) -> Result<DesktopQrLoginChallengeView, String> {
    let now = now_epoch_ms();
    let (
        qr_uri,
        expires_at_ms,
        mut status,
        mut scanner_email,
        mut scanner_name,
        mut trust_mode,
        mut idle_timeout_mins,
        mut ready_login,
        cloud_poll_info,
    ) = {
        let Ok(mut g) = state.qr_challenge.lock() else {
            return Err("qr lock poisoned".into());
        };
        let Some(ref mut ch) = *g else {
            return Ok(DesktopQrLoginChallengeView {
                qr_id: qr_id.to_owned(),
                qr_uri: String::new(),
                expires_at_ms: 0,
                status: "expired".into(),
                scanner_email: None,
                scanner_name: None,
                trust_mode: "trusted".into(),
                idle_timeout_mins: 30,
                session: None,
            });
        };
        if ch.qr_id != qr_id || ch.expires_at_ms <= now {
            let uri_copy = ch.qr_uri.clone();
            let exp_copy = ch.expires_at_ms;
            if ch.expires_at_ms <= now {
                let _ = ch.shutdown_tx.send(true);
                *g = None;
            }
            return Ok(DesktopQrLoginChallengeView {
                qr_id: qr_id.to_owned(),
                qr_uri: uri_copy,
                expires_at_ms: exp_copy,
                status: "expired".into(),
                scanner_email: None,
                scanner_name: None,
                trust_mode: "trusted".into(),
                idle_timeout_mins: 30,
                session: None,
            });
        }
        let cp = match (&ch.cloud_qr_id, &ch.cloud_secret) {
            (Some(cid), Some(csec)) if ch.confirmed_login.is_none() => {
                Some((ch.cloud_url.clone(), cid.clone(), csec.clone()))
            }
            _ => None,
        };
        (
            ch.qr_uri.clone(),
            ch.expires_at_ms,
            ch.status.clone(),
            ch.scanner_email.clone(),
            ch.scanner_name.clone(),
            ch.trust_mode,
            ch.idle_timeout_mins,
            ch.confirmed_login.take(),
            cp,
        )
    };

    if ready_login.is_none()
        && let Some((c_url, cid, csec)) = cloud_poll_info
            && let Ok(Ok(CloudQrStatusResponse {
                status: c_st,
                scanner_email: c_em,
                scanner_name: c_nm,
                trust_mode: c_tm,
                idle_timeout_mins: c_idle,
                login: c_login,
            })) = tokio::time::timeout(
                Duration::from_millis(1500),
                CloudClient::new(&c_url).qr_status(&cid, &csec),
            )
            .await
            {
                if c_st == "scanned" && status == "pending" {
                    status = "scanned".into();
                    scanner_email = c_em.clone();
                    scanner_name = c_nm.clone();
                    if let Ok(mut g) = state.qr_challenge.lock()
                        && let Some(ref mut ch) = *g
                            && ch.qr_id == qr_id {
                                ch.status = "scanned".into();
                                ch.scanner_email = c_em;
                                ch.scanner_name = c_nm;
                            }
                } else if c_st == "confirmed"
                    && let Some(lg) = c_login {
                        status = "confirmed".into();
                        trust_mode = c_tm;
                        idle_timeout_mins = c_idle.clamp(5, 720);
                        ready_login = Some((lg, Some(c_url)));
                    }
            }

    let tm_str = match trust_mode {
        DeviceTrustMode::Temporary => "temporary",
        DeviceTrustMode::Trusted => "trusted",
    }
    .to_owned();

    if let Some((login_resp, login_cloud_url)) = ready_login {
        if let Ok(mut g) = state.qr_challenge.lock()
            && let Some(prev) = g.take() {
                let _ = prev.shutdown_tx.send(true);
            }
        let session = crate::commands::activate_logged_in_session(
            state,
            login_resp,
            login_cloud_url,
            trust_mode,
            idle_timeout_mins,
        );
        return Ok(DesktopQrLoginChallengeView {
            qr_id: qr_id.to_owned(),
            qr_uri,
            expires_at_ms,
            status: "confirmed".into(),
            scanner_email,
            scanner_name,
            trust_mode: tm_str,
            idle_timeout_mins,
            session: Some(session),
        });
    }

    Ok(DesktopQrLoginChallengeView {
        qr_id: qr_id.to_owned(),
        qr_uri,
        expires_at_ms,
        status,
        scanner_email,
        scanner_name,
        trust_mode: tm_str,
        idle_timeout_mins,
        session: None,
    })
}

async fn post_lan_json<T: Serialize>(addr: &str, path: &str, body: &T, timeout_ms: u64) -> bool {
    let Ok(payload) = serde_json::to_vec(body) else {
        return false;
    };
    let fut = async {
        let mut stream = tokio::net::TcpStream::connect(addr).await.ok()?;
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(req.as_bytes()).await.ok()?;
        stream.write_all(&payload).await.ok()?;
        stream.flush().await.ok()?;
        let mut resp = [0u8; 256];
        let n = stream.read(&mut resp).await.ok()?;
        if n == 0 {
            return None;
        }
        let head = String::from_utf8_lossy(&resp[..n]);
        let first = head.lines().next().unwrap_or("");
        if first.contains(" 200 ") || first.contains(" 204 ") {
            Some(())
        } else {
            None
        }
    };
    tokio::time::timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .ok()
        .flatten()
        .is_some()
}

pub async fn scan_qr_login_from_mobile(
    qr_uri: &str,
    state: &RemoteAppState,
) -> Result<ScannedQrLoginInfo, String> {
    let (info, nonce, _) = parse_qr_login_uri(qr_uri)?;
    let acc = state
        .account
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if !acc.signed_in {
        return Err("请先在手机端登录 KuKu 账号后再扫码授权电脑登录".into());
    }

    if let (Some(cid), Some(tok)) = (info.cloud_qr_id.as_deref(), acc.access_token.as_deref()) {
        let c_url = acc.cloud_url.as_deref().unwrap_or(&info.cloud_url);
        let _ = tokio::time::timeout(
            Duration::from_millis(1500),
            CloudClient::new(c_url).qr_scan(tok, cid),
        )
        .await;
    }

    if !info.lan_addrs.is_empty() && !nonce.is_empty() {
        let body = LanQrScanBody {
            id: info.qr_id.clone(),
            nonce,
            scanner_email: acc.email.clone(),
            scanner_name: acc.display_name.clone(),
        };
        for addr in &info.lan_addrs {
            if post_lan_json(addr, "/qr/scan", &body, 900).await {
                break;
            }
        }
    }

    Ok(info)
}

pub async fn confirm_qr_login_from_mobile(
    qr_uri: &str,
    trust_mode: &str,
    idle_timeout_mins: u32,
    state: &RemoteAppState,
) -> Result<(), String> {
    let caller_os = current_os_label();
    if !matches!(caller_os, "android" | "ios") {
        return Err("仅允许使用手机端扫码授权电脑登录".into());
    }
    let (info, nonce, desktop_pk) = parse_qr_login_uri(qr_uri)?;
    let acc = state
        .account
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if !acc.signed_in {
        return Err("请先在手机端登录账号".into());
    }

    let mode_enum = if trust_mode.trim().eq_ignore_ascii_case("temporary") {
        DeviceTrustMode::Temporary
    } else {
        DeviceTrustMode::Trusted
    };
    let clamped_idle = idle_timeout_mins.clamp(5, 720);

    let mut cloud_confirmed = false;
    if let (Some(cid), Some(tok)) = (info.cloud_qr_id.as_deref(), acc.access_token.as_deref()) {
        let c_url = acc.cloud_url.as_deref().unwrap_or(&info.cloud_url);
        if CloudClient::new(c_url)
            .qr_confirm(
                tok,
                cid,
                &CloudQrConfirmRequest {
                    trust_mode: mode_enum,
                    idle_timeout_mins: clamped_idle,
                },
            )
            .await
            .is_ok()
        {
            cloud_confirmed = true;
        }
    }

    // Also deliver over LAN when reachable (enables 0ms LAN confirmation and works even before
    // `/v1/auth/qr/*` is deployed to a remote cloud server).
    let mut lan_confirmed = false;
    if !info.lan_addrs.is_empty() && !nonce.is_empty() {
        let login_payload_opt: Option<(CloudLoginResponse, Option<String>)> =
            if let (Some(c_url), Some(tok), Some(phone_lease)) = (
                acc.cloud_url.clone(),
                acc.access_token.clone(),
                acc.lease.clone(),
            ) {
                let cli = CloudClient::new(&c_url);
                let reg = MeshDeviceRegistration {
                    device_id: info.desktop_device_id.clone(),
                    display_name: info.desktop_name.clone(),
                    os_platform: info.os_platform.clone(),
                    node_kind: node_kind_from_os(&info.os_platform),
                    apk_flavor: None,
                    public_key_hex: desktop_pk.clone(),
                    krp_port: 0,
                    lan_addrs: Vec::new(),
                    wan_addrs: Vec::new(),
                    requires_pin: false,
                    targets: Vec::new(),
                };
                let _ = cli.register_mesh_device_http(&tok, &reg).await;
                match cli.refresh_policy(&tok, &info.desktop_device_id).await {
                    Ok(r) => {
                        let fresh_name = if r.display_name.trim().is_empty() {
                            acc.display_name
                                .clone()
                                .unwrap_or(phone_lease.display_name.clone())
                        } else {
                            r.display_name
                        };
                        Some((
                            CloudLoginResponse {
                                user_id: phone_lease.user_id,
                                email: acc.email.clone().unwrap_or(phone_lease.email),
                                display_name: fresh_name,
                                avatar: r.avatar,
                                access_token: tok,
                                refresh_token: String::new(),
                                policy: r.policy,
                                lease: r.lease,
                            },
                            Some(c_url),
                        ))
                    }
                    Err(_) if cloud_confirmed => {
                        // Cloud `/v1/auth/qr/confirm` already succeeded and minted a genuine
                        // Ed25519-signed lease for `desktop_device_id`. Never push a mutated
                        // `phone_lease` over LAN, which would break signature verification and
                        // preempt `poll_desktop_qr_challenge` from consuming `/v1/auth/qr/status`.
                        None
                    }
                    Err(_) => {
                        let now = now_epoch_ms();
                        let email_val = acc.email.clone().unwrap_or(phone_lease.email);
                        let disp_val = acc
                            .display_name
                            .clone()
                            .unwrap_or(phone_lease.display_name);
                        let lease = DeviceMeshLease {
                            lease_id: format!("lan-qr-{}", uuid::Uuid::new_v4().simple()),
                            user_id: phone_lease.user_id.clone(),
                            email: email_val.clone(),
                            device_id: info.desktop_device_id.clone(),
                            node_kind: node_kind_from_os(&info.os_platform),
                            apk_flavor: None,
                            display_name: info.desktop_name.clone(),
                            os_platform: info.os_platform.clone(),
                            public_key_hex: desktop_pk,
                            policy: acc.policy.clone(),
                            issued_at_ms: now,
                            expires_at_ms: now + 7 * 86_400_000,
                            signature_hex: "lan-local".into(),
                        };
                        Some((
                            CloudLoginResponse {
                                user_id: phone_lease.user_id,
                                email: email_val,
                                display_name: disp_val,
                                avatar: acc.avatar.clone().unwrap_or_default(),
                                access_token: String::new(),
                                refresh_token: String::new(),
                                policy: acc.policy,
                                lease,
                            },
                            None,
                        ))
                    }
                }
            } else if !cloud_confirmed
                && let Some(email) = acc.email.clone()
            {
                let now = now_epoch_ms();
                let lease = DeviceMeshLease {
                    lease_id: format!("lan-qr-{}", uuid::Uuid::new_v4().simple()),
                    user_id: email.clone(),
                    email: email.clone(),
                    device_id: info.desktop_device_id.clone(),
                    node_kind: node_kind_from_os(&info.os_platform),
                    apk_flavor: None,
                    display_name: info.desktop_name.clone(),
                    os_platform: info.os_platform.clone(),
                    public_key_hex: desktop_pk,
                    policy: EntitlementPolicy::pioneer_free(),
                    issued_at_ms: now,
                    expires_at_ms: now + 7 * 86_400_000,
                    signature_hex: "lan-local".into(),
                };
                Some((
                    CloudLoginResponse {
                        user_id: email.clone(),
                        email: email.clone(),
                        display_name: acc.display_name.unwrap_or(email),
                        avatar: acc.avatar.unwrap_or_default(),
                        access_token: String::new(),
                        refresh_token: String::new(),
                        policy: EntitlementPolicy::pioneer_free(),
                        lease,
                    },
                    None,
                ))
            } else {
                None
            };

        if let Some((login, c_url_opt)) = login_payload_opt {
            let body = LanQrConfirmBody {
                id: info.qr_id.clone(),
                nonce,
                trust_mode: mode_enum,
                idle_timeout_mins: clamped_idle,
                login,
                cloud_url: c_url_opt,
            };
            for addr in &info.lan_addrs {
                if post_lan_json(addr, "/qr/confirm", &body, 1500).await {
                    lan_confirmed = true;
                    break;
                }
            }
        }
    }

    if !cloud_confirmed && !lan_confirmed {
        return Err("扫码确认失败：请确保手机与电脑处于同一局域网或云端连接正常，并在电脑端刷新二维码重试".into());
    }
    let _ = Mutex::new(());
    Ok(())
}
