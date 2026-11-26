use std::path::PathBuf;
use std::sync::Arc;

use kuku_core::{BUILTIN_PROFILES, InputDomainEvent, KeymapProfile, TouchSlotCommand, builtin_profile};
use kuku_proto::{
    CloudLoginRequest, DEFAULT_DISCOVERY_UDP_PORT, EntitlementPolicy, KrpRpcRequest,
    MeshDeviceRegistration, MeshNodeSummary, NavActionCode, OfficialRelayNodeCert, RemoteAppEntry,
    RemoteAppLaunchUri, RemoteNodeKind, RemoteTargetSummary, SelfHostedRelayNode,
    TransportPathKind,
};
#[cfg(feature = "role-agent")]
use kuku_remote::RemoteHostBackend;
use kuku_remote::{
    CloudClient, CreatedShortcutArtifact, KrpRemoteClient, PersistedCloudSession,
    RemoteShortcutRequest, base64_encode, build_ios_webclip_html, clear_cloud_session,
    connect_self_hosted_room, create_native_remote_shortcut, load_self_hosted_relays,
    save_cloud_session, save_self_hosted_relays, scan_lan_peers,
    smart_connect_mesh_node as core_smart_connect, spawn_cloud_mesh_agent,
};
use tauri::{AppHandle, State};

use crate::{
    AccountSessionView, AgentHostStatusView, BuildFlavorInfo, BuiltinKeymapSummary,
    ConnectedHostView, LocalPackagePreview, RemoteAppState, RemoteInstallOutcome,
    SavedHostBookmark, active_apk_flavor, current_os_label, get_client, save_account,
    save_bookmarks, spawn_standalone_remote_window,
};

#[tauri::command]
pub fn get_build_flavor_info(state: State<'_, RemoteAppState>) -> BuildFlavorInfo {
    let flavor = active_apk_flavor();
    let policy = state
        .account
        .read()
        .map(|a| a.policy.clone())
        .unwrap_or_else(|_| EntitlementPolicy::pioneer_free());
    BuildFlavorInfo {
        flavor,
        application_id: flavor.application_id().to_owned(),
        supports_controller_ui: flavor.supports_controller_ui(),
        supports_agent_target: flavor.supports_agent_target(),
        os_platform: current_os_label().to_owned(),
        policy,
    }
}

#[tauri::command]
pub fn get_account_session(state: State<'_, RemoteAppState>) -> AccountSessionView {
    state
        .account
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// Pioneer Early-Access account sign-in (`docs/08` §8.1):
/// - When `cloud_url` is provided, authenticates against `KuKu Cloud`, persists a 7-day
///   `DeviceMeshLease`, and maintains live `/v1/signal` device mesh sync.
/// - When `cloud_url` is empty, signs into local LAN Pioneer Free mode cleanly.
#[tauri::command]
pub async fn sign_in_pioneer_account(
    email: String,
    cloud_url: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<AccountSessionView, String> {
    let clean = email.trim().to_owned();
    if !clean.contains('@') || clean.len() < 5 {
        return Err("please enter a valid email address".into());
    }
    let clean_cloud = cloud_url
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty());

    let node_kind = if cfg!(target_os = "android") {
        RemoteNodeKind::AndroidDevice
    } else {
        RemoteNodeKind::WindowsDesktop
    };

    let session = if let Some(ref url) = clean_cloud {
        let cli = CloudClient::new(url);
        let res = cli
            .login(&CloudLoginRequest {
                email: clean.clone(),
                password: String::new(),
                device_id: state.device_id.clone(),
                device_name: format!("KuKu Remote ({})", current_os_label()),
                os_platform: current_os_label().to_owned(),
                node_kind,
                apk_flavor: Some(active_apk_flavor()),
                public_key_hex: format!("pk-{}", &state.device_id),
            })
            .await?;

        let _ = save_cloud_session(
            &state.data_dir,
            &PersistedCloudSession {
                cloud_base_url: url.clone(),
                access_token: res.access_token.clone(),
                lease: res.lease.clone(),
            },
        );

        #[cfg(feature = "role-agent")]
        let (krp_port, lan_addrs, targets, host_backend): (
            u16,
            Vec<String>,
            Vec<RemoteTargetSummary>,
            Option<Arc<dyn kuku_remote::RemoteHostBackend>>,
        ) = {
            state
                .agent_backend
                .set_bound_user_id(Some(res.lease.user_id.clone()));
            if state.agent_backend.krp_port() == 0 && !state.agent_backend.is_shield_paused() {
                state
                    .agent_backend
                    .start_lan_listener(kuku_proto::DEFAULT_KRP_PORT);
            }
            (
                state.agent_backend.krp_port(),
                state.agent_backend.lan_addrs_if_listening(),
                state.agent_backend.list_targets(),
                Some(Arc::clone(&state.agent_backend) as Arc<dyn kuku_remote::RemoteHostBackend>),
            )
        };
        #[cfg(not(feature = "role-agent"))]
        let (krp_port, lan_addrs, targets, host_backend): (
            u16,
            Vec<String>,
            Vec<RemoteTargetSummary>,
            Option<Arc<dyn kuku_remote::RemoteHostBackend>>,
        ) = (0, Vec::new(), Vec::new(), None);

        let reg = MeshDeviceRegistration {
            device_id: state.device_id.clone(),
            display_name: format!("KuKu Remote ({})", current_os_label()),
            os_platform: current_os_label().to_owned(),
            node_kind,
            apk_flavor: Some(active_apk_flavor()),
            public_key_hex: res.lease.public_key_hex.clone(),
            krp_port,
            lan_addrs,
            wan_addrs: Vec::new(),
            requires_pin: false,
            targets,
        };
        let handle = spawn_cloud_mesh_agent(
            url.clone(),
            res.access_token.clone(),
            reg,
            res.policy.clone(),
            host_backend,
        );
        if let Ok(mut ch) = state.cloud_handle.lock() {
            if let Some(prev) = ch.take() {
                prev.shutdown();
            }
            *ch = Some(handle);
        }

        AccountSessionView {
            signed_in: true,
            email: Some(res.email),
            display_name: Some(res.display_name),
            cloud_url: Some(url.clone()),
            device_id: state.device_id.clone(),
            access_token: Some(res.access_token),
            lease: Some(res.lease),
            policy: res.policy,
        }
    } else {
        #[cfg(feature = "role-agent")]
        state.agent_backend.set_bound_user_id(Some(clean.clone()));

        let name = clean.split('@').next().unwrap_or("KuKu User").to_owned();
        AccountSessionView {
            signed_in: true,
            email: Some(clean),
            display_name: Some(name),
            cloud_url: None,
            device_id: state.device_id.clone(),
            access_token: None,
            lease: None,
            policy: EntitlementPolicy::pioneer_free(),
        }
    };

    if let Ok(mut g) = state.account.write() {
        *g = session.clone();
    }
    save_account(&state.data_dir, &session);
    Ok(session)
}

#[tauri::command]
pub fn sign_out_account(state: State<'_, RemoteAppState>) -> AccountSessionView {
    if let Ok(mut ch) = state.cloud_handle.lock() {
        if let Some(prev) = ch.take() {
            prev.shutdown();
        }
    }
    #[cfg(feature = "role-agent")]
    {
        state.agent_backend.set_bound_user_id(None);
        state.agent_backend.emergency_stop("account_signed_out");
    }
    clear_cloud_session(&state.data_dir);
    let fresh = AccountSessionView::default();
    if let Ok(mut g) = state.account.write() {
        *g = fresh.clone();
    }
    save_account(&state.data_dir, &fresh);
    fresh
}

#[tauri::command]
pub async fn list_cloud_mesh_nodes(state: State<'_, RemoteAppState>) -> Result<Vec<MeshNodeSummary>, String> {
    let (url_opt, token_opt) = state
        .account
        .read()
        .map(|a| (a.cloud_url.clone(), a.access_token.clone()))
        .unwrap_or((None, None));
    let (Some(url), Some(tok)) = (url_opt, token_opt) else {
        return Ok(Vec::new());
    };
    CloudClient::new(&url).list_nodes(&tok).await
}

#[tauri::command]
pub async fn refresh_cloud_policy(state: State<'_, RemoteAppState>) -> Result<AccountSessionView, String> {
    let (url_opt, token_opt, cur_dev) = state
        .account
        .read()
        .map(|a| (a.cloud_url.clone(), a.access_token.clone(), a.device_id.clone()))
        .unwrap_or((None, None, String::new()));
    let (Some(url), Some(tok)) = (url_opt, token_opt) else {
        return Err("not signed in to a KuKu Cloud server".into());
    };
    let dev = if cur_dev.is_empty() {
        state.device_id.clone()
    } else {
        cur_dev
    };
    let refreshed = CloudClient::new(&url).refresh_policy(&tok, &dev).await?;
    let mut updated = state.account.read().map(|g| g.clone()).unwrap_or_default();
    updated.policy = refreshed.policy.clone();
    updated.lease = Some(refreshed.lease.clone());
    if let Ok(mut g) = state.account.write() {
        *g = updated.clone();
    }
    let _ = save_cloud_session(
        &state.data_dir,
        &PersistedCloudSession {
            cloud_base_url: url,
            access_token: tok,
            lease: refreshed.lease,
        },
    );
    save_account(&state.data_dir, &updated);
    Ok(updated)
}

#[tauri::command]
pub async fn connect_cloud_relay_node(
    target_device_id: String,
    security_pin: Option<String>,
    preferred_official_node_id: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<ConnectedHostView, String> {
    let (url_opt, token_opt, uid_opt) = state
        .account
        .read()
        .map(|a| {
            (
                a.cloud_url.clone(),
                a.access_token.clone(),
                a.lease.as_ref().map(|l| l.user_id.clone()),
            )
        })
        .unwrap_or((None, None, None));
    let (Some(url), Some(tok)) = (url_opt, token_opt) else {
        return Err("sign in to KuKu Cloud first to open a Relay session".into());
    };

    let ticket = CloudClient::new(&url)
        .open_relay_session_with_node(&tok, &target_device_id, preferred_official_node_id.as_deref())
        .await?;

    let client = KrpRemoteClient::connect_via_relay_with_account(
        &ticket.controller_ws_url(),
        TransportPathKind::OfficialRelay,
        "KuKu-Remote-Relay",
        current_os_label(),
        security_pin.filter(|s| !s.trim().is_empty()),
        Some(tok),
        uid_opt,
    )
    .await?;

    let view = ConnectedHostView {
        host_id: client.host_id.clone(),
        host_name: client.host_name.clone(),
        host_platform: client.host_platform.clone(),
        addr: format!("relay://{}", target_device_id),
        connected: client.is_connected(),
        transport_kind: client.transport_kind,
        rtt_ms: client.handshake_rtt_ms,
        policy: ticket.policy,
        targets: client.cached_targets(),
    };
    if let Ok(mut map) = state.clients.lock() {
        if let Some(prev) = map.insert(client.host_id.clone(), Arc::clone(&client)) {
            prev.disconnect();
        }
    }
    Ok(view)
}

#[tauri::command]
pub async fn list_official_relay_nodes(
    state: State<'_, RemoteAppState>,
) -> Result<Vec<OfficialRelayNodeCert>, String> {
    let (url_opt, token_opt) = state
        .account
        .read()
        .map(|a| (a.cloud_url.clone(), a.access_token.clone()))
        .unwrap_or((None, None));
    let (Some(url), Some(tok)) = (url_opt, token_opt) else {
        return Ok(Vec::new());
    };
    let (_, verified) = CloudClient::new(&url).list_official_relay_nodes(&tok).await?;
    Ok(verified)
}

#[tauri::command]
pub fn list_self_hosted_relays(state: State<'_, RemoteAppState>) -> Vec<SelfHostedRelayNode> {
    load_self_hosted_relays(&state.data_dir)
}

#[tauri::command]
pub fn add_self_hosted_relay(
    name: String,
    ws_url: String,
    access_token: Option<String>,
    server_pubkey_hex: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<SelfHostedRelayNode>, String> {
    let clean_ws = ws_url.trim().trim_end_matches('/').to_owned();
    if !(clean_ws.starts_with("ws://") || clean_ws.starts_with("wss://")) {
        return Err("self-hosted relay URL must start with ws:// or wss://".into());
    }
    let clean_pk = server_pubkey_hex
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if let Some(ref pk) = clean_pk {
        if pk.len() != 64 || !pk.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("server_pubkey_hex must be 64 hex chars (Ed25519 public key)".into());
        }
    }
    let label = if name.trim().is_empty() {
        clean_ws.clone()
    } else {
        name.trim().to_owned()
    };
    let mut list = load_self_hosted_relays(&state.data_dir);
    let node = SelfHostedRelayNode {
        id: format!("sh-{}", uuid::Uuid::new_v4().simple()),
        name: label,
        ws_url: clean_ws,
        access_token: access_token
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        server_pubkey_hex: clean_pk,
    };
    list.push(node);
    save_self_hosted_relays(&state.data_dir, &list)?;
    Ok(list)
}

#[tauri::command]
pub fn remove_self_hosted_relay(
    id: String,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<SelfHostedRelayNode>, String> {
    let mut list = load_self_hosted_relays(&state.data_dir);
    list.retain(|n| n.id != id);
    save_self_hosted_relays(&state.data_dir, &list)?;
    Ok(list)
}

#[tauri::command]
pub async fn connect_self_hosted_room_node(
    ws_url: String,
    room_id: String,
    access_token: Option<String>,
    security_pin: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<ConnectedHostView, String> {
    let client = connect_self_hosted_room(
        &ws_url,
        &room_id,
        access_token.as_deref(),
        "KuKu-Remote-SelfHosted",
        current_os_label(),
        security_pin.filter(|s| !s.trim().is_empty()),
    )
    .await?;

    let view = ConnectedHostView {
        host_id: client.host_id.clone(),
        host_name: client.host_name.clone(),
        host_platform: client.host_platform.clone(),
        addr: client.addr.clone(),
        connected: client.is_connected(),
        transport_kind: TransportPathKind::SelfHostedRelay,
        rtt_ms: client.handshake_rtt_ms,
        policy: client.cached_policy(),
        targets: client.cached_targets(),
    };
    if let Ok(mut map) = state.clients.lock() {
        if let Some(prev) = map.insert(client.host_id.clone(), Arc::clone(&client)) {
            prev.disconnect();
        }
    }
    Ok(view)
}

#[tauri::command]
pub async fn smart_connect_mesh_node(
    node: MeshNodeSummary,
    security_pin: Option<String>,
    self_hosted_relay_id: Option<String>,
    preferred_official_node_id: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<ConnectedHostView, String> {
    let (url_opt, token_opt, self_uid_opt) = state
        .account
        .read()
        .map(|a| {
            (
                a.cloud_url.clone(),
                a.access_token.clone(),
                a.lease.as_ref().map(|l| l.user_id.clone()),
            )
        })
        .unwrap_or((None, None, None));
    let cloud_client = url_opt.as_deref().map(CloudClient::new);
    let sh_list = load_self_hosted_relays(&state.data_dir);
    let chosen_sh = self_hosted_relay_id
        .as_deref()
        .and_then(|id| sh_list.iter().find(|n| n.id == id))
        .cloned();

    let (client, transport_kind) = core_smart_connect(
        cloud_client.as_ref(),
        token_opt.as_deref(),
        self_uid_opt.as_deref(),
        &state.device_id,
        "KuKu-Remote-Client",
        current_os_label(),
        &node,
        security_pin.filter(|s| !s.trim().is_empty()),
        chosen_sh.as_ref(),
        preferred_official_node_id.as_deref(),
    )
    .await?;

    let view = ConnectedHostView {
        host_id: client.host_id.clone(),
        host_name: client.host_name.clone(),
        host_platform: client.host_platform.clone(),
        addr: client.addr.clone(),
        connected: client.is_connected(),
        transport_kind,
        rtt_ms: client.handshake_rtt_ms,
        policy: client.cached_policy(),
        targets: client.cached_targets(),
    };
    if let Ok(mut map) = state.clients.lock() {
        if let Some(prev) = map.insert(client.host_id.clone(), Arc::clone(&client)) {
            prev.disconnect();
        }
    }
    Ok(view)
}

#[tauri::command]
pub fn list_saved_bookmarks(state: State<'_, RemoteAppState>) -> Vec<SavedHostBookmark> {
    state
        .bookmarks
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

#[tauri::command]
pub async fn scan_lan_hosts(
    timeout_ms: Option<u64>,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<kuku_remote::DiscoveredPeer>, String> {
    let my_hint = state
        .account
        .read()
        .ok()
        .and_then(|a| a.lease.as_ref().map(|l| kuku_proto::account_hint_for_user(&l.user_id)));
    let peers = scan_lan_peers(DEFAULT_DISCOVERY_UDP_PORT, timeout_ms.unwrap_or(600)).await;
    // Strict same-account filter on LAN discovery when beacon carries an account hint
    Ok(peers
        .into_iter()
        .filter(|p| match (&my_hint, &p.beacon.account_id_hint) {
            (Some(mine), Some(peer_hint)) => mine == peer_hint,
            (_, Some(_)) if my_hint.is_none() => false,
            _ => true,
        })
        .collect())
}

#[tauri::command]
pub async fn connect_remote_host(
    addr: String,
    security_pin: Option<String>,
    remember: bool,
    state: State<'_, RemoteAppState>,
) -> Result<ConnectedHostView, String> {
    let clean_addr = if addr.contains(':') {
        addr.trim().to_owned()
    } else {
        format!("{}:{}", addr.trim(), kuku_proto::DEFAULT_KRP_PORT)
    };
    let (token_opt, uid_opt) = state
        .account
        .read()
        .map(|a| (a.access_token.clone(), a.lease.as_ref().map(|l| l.user_id.clone())))
        .unwrap_or((None, None));

    let client = KrpRemoteClient::connect_with_account(
        &clean_addr,
        "KuKu-Remote-Client",
        current_os_label(),
        security_pin.clone().filter(|s| !s.trim().is_empty()),
        token_opt,
        uid_opt,
    )
    .await?;

    let view = ConnectedHostView {
        host_id: client.host_id.clone(),
        host_name: client.host_name.clone(),
        host_platform: client.host_platform.clone(),
        addr: clean_addr.clone(),
        connected: client.is_connected(),
        transport_kind: client.transport_kind,
        rtt_ms: client.handshake_rtt_ms,
        policy: client.cached_policy(),
        targets: client.cached_targets(),
    };

    if let Ok(mut map) = state.clients.lock() {
        if let Some(prev) = map.insert(client.host_id.clone(), Arc::clone(&client)) {
            prev.disconnect();
        }
    }

    if remember {
        if let Ok(mut bms) = state.bookmarks.write() {
            bms.retain(|b| b.host_id != view.host_id && b.addr != clean_addr);
            bms.push(SavedHostBookmark {
                host_id: view.host_id.clone(),
                host_name: view.host_name.clone(),
                addr: clean_addr,
                security_pin: security_pin.filter(|s| !s.trim().is_empty()),
            });
            save_bookmarks(&state.data_dir, &bms);
        }
    }

    Ok(view)
}

#[tauri::command]
pub fn disconnect_remote_host(host_id: String, state: State<'_, RemoteAppState>) {
    if let Ok(mut map) = state.clients.lock() {
        if let Some(c) = map.remove(&host_id) {
            c.disconnect();
        }
    }
}

#[tauri::command]
pub fn list_connected_hosts(state: State<'_, RemoteAppState>) -> Vec<ConnectedHostView> {
    let Ok(map) = state.clients.lock() else {
        return Vec::new();
    };
    let mut views: Vec<ConnectedHostView> = map
        .values()
        .map(|c| ConnectedHostView {
            host_id: c.host_id.clone(),
            host_name: c.host_name.clone(),
            host_platform: c.host_platform.clone(),
            addr: c.addr.clone(),
            connected: c.is_connected(),
            transport_kind: c.transport_kind,
            rtt_ms: c.handshake_rtt_ms,
            policy: c.cached_policy(),
            targets: c.cached_targets(),
        })
        .collect();
    views.sort_by(|a, b| a.host_name.cmp(&b.host_name));
    views
}

#[tauri::command]
pub async fn refresh_host_targets(
    host_id: String,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<RemoteTargetSummary>, String> {
    let client = get_client(&state, &host_id)?;
    client.refresh_targets().await
}

#[tauri::command]
pub async fn control_remote_target(
    host_id: String,
    target_id: String,
    action: String,
    extra: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<RemoteTargetSummary>, String> {
    let client = get_client(&state, &host_id)?;
    let req = match action.as_str() {
        "start" => KrpRpcRequest::StartTarget { target_id },
        "stop" => KrpRpcRequest::StopTarget { target_id },
        "clone" => KrpRpcRequest::CloneTarget {
            target_id,
            new_name: extra,
        },
        "blackout_on" => KrpRpcRequest::SetBlackoutKeepAwake {
            target_id,
            enabled: true,
        },
        "blackout_off" => KrpRpcRequest::SetBlackoutKeepAwake {
            target_id,
            enabled: false,
        },
        other => return Err(format!("unsupported target action '{other}'")),
    };
    let _ = client.call_rpc(req, 60).await?;
    client.refresh_targets().await
}

#[tauri::command]
pub async fn subscribe_remote_stream(
    host_id: String,
    target_id: String,
    max_fps: Option<u32>,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    client
        .subscribe_stream(&target_id, max_fps.unwrap_or(90))
        .await
}

/// Zero-copy raw `[width_le, height_le, seq_le, rgba...]` IPC delivery to WebGL/Canvas viewport.
#[tauri::command]
pub fn poll_remote_frame(
    host_id: String,
    last_seq: u32,
    state: State<'_, RemoteAppState>,
) -> tauri::ipc::Response {
    let bytes = get_client(&state, &host_id)
        .map(|c| c.frames.encode_live_packet(last_seq))
        .unwrap_or_default();
    tauri::ipc::Response::new(bytes)
}

#[tauri::command]
pub fn send_remote_multitouch(
    host_id: String,
    slots: Vec<TouchSlotCommand>,
    normalized: bool,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    client.send_multitouch(&slots, normalized)
}

/// Projects a resolution-independent L3 `InputDomainEvent` (`Tap`, `Joystick`, `CameraLook`, etc.)
/// from `kuku-core` directly onto the remote target's resolution and dispatches it over `ch-input`.
#[tauri::command]
pub fn send_remote_domain_event(
    host_id: String,
    target_id: String,
    event: InputDomainEvent,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    let res = client
        .cached_targets()
        .into_iter()
        .find(|t| t.id == target_id)
        .map(|t| t.resolution)
        .unwrap_or((1920, 1080));
    let cmd = event.project_to_resolution(res);
    client.send_multitouch(&[cmd], false)
}

#[tauri::command]
pub fn send_remote_nav(
    host_id: String,
    nav: String,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    let code = match nav.as_str() {
        "back" => NavActionCode::Back,
        "home" => NavActionCode::Home,
        "recents" => NavActionCode::Recents,
        "vol_up" => NavActionCode::VolumeUp,
        "vol_down" => NavActionCode::VolumeDown,
        "rotate" => NavActionCode::RotateScreen,
        "wake" => NavActionCode::WakeScreen,
        "lock" => NavActionCode::LockScreen,
        other => return Err(format!("unknown nav action '{other}'")),
    };
    client.send_nav_action(code)
}

#[tauri::command]
pub fn send_remote_hid_key(
    host_id: String,
    usb_hid_usage: u16,
    pressed: bool,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    client.send_hid_key(usb_hid_usage, pressed)
}

#[tauri::command]
pub fn send_remote_text(
    host_id: String,
    text: String,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    client.send_text_commit(&text)
}

#[tauri::command]
pub async fn get_remote_clipboard(
    host_id: String,
    target_id: String,
    state: State<'_, RemoteAppState>,
) -> Result<String, String> {
    let client = get_client(&state, &host_id)?;
    client.get_clipboard(&target_id).await
}

#[tauri::command]
pub async fn set_remote_clipboard(
    host_id: String,
    target_id: String,
    text: String,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    client.set_clipboard(&target_id, &text).await
}

#[tauri::command]
pub async fn list_remote_apps(
    host_id: String,
    target_id: String,
    state: State<'_, RemoteAppState>,
) -> Result<Vec<RemoteAppEntry>, String> {
    let client = get_client(&state, &host_id)?;
    client.list_apps(&target_id).await
}

#[tauri::command]
pub async fn launch_remote_app(
    host_id: String,
    target_id: String,
    package_name: String,
    auto_start: bool,
    orientation: Option<String>,
    state: State<'_, RemoteAppState>,
) -> Result<(), String> {
    let client = get_client(&state, &host_id)?;
    let _ = client
        .call_rpc(
            KrpRpcRequest::LaunchApp {
                target_id,
                package_name,
                auto_start,
                orientation,
            },
            75,
        )
        .await?;
    Ok(())
}

/// Cold-boot pipeline invoked when a user clicks a desktop/home-screen app shortcut (`docs/08` §7.3).
/// Attempts fast direct P2P first (~800ms) with strict same-account identity, then falls back
/// seamlessly via `smart_connect_mesh_node` (WAN PunchHole / local Self-Hosted Relay / Official Relay).
#[tauri::command]
pub async fn ensure_remote_app_ready(
    launch: RemoteAppLaunchUri,
    state: State<'_, RemoteAppState>,
) -> Result<ConnectedHostView, String> {
    let existing = get_client(&state, &launch.host).ok();
    let client = match existing {
        Some(c) if c.is_connected() => c,
        _ => {
            let bookmark = state
                .bookmarks
                .read()
                .ok()
                .and_then(|list| list.iter().find(|b| b.host_id == launch.host).cloned());
            let (url_opt, token_opt, uid_opt) = state
                .account
                .read()
                .map(|a| {
                    (
                        a.cloud_url.clone(),
                        a.access_token.clone(),
                        a.lease.as_ref().map(|l| l.user_id.clone()),
                    )
                })
                .unwrap_or((None, None, None));

            let addr_opt = launch
                .addr
                .clone()
                .or_else(|| bookmark.as_ref().map(|b| b.addr.clone()))
                .filter(|s| s.contains(':'));
            let pin = bookmark.and_then(|b| b.security_pin);

            let mut direct_conn = None;
            if let Some(ref addr) = addr_opt {
                if let Ok(Ok(c)) = tokio::time::timeout(
                    std::time::Duration::from_millis(800),
                    KrpRemoteClient::connect_with_account(
                        addr,
                        "KuKu-Remote-Shortcut",
                        current_os_label(),
                        pin.clone(),
                        token_opt.clone(),
                        uid_opt.clone(),
                    ),
                )
                .await
                {
                    direct_conn = Some(c);
                }
            }

            let connected = if let Some(c) = direct_conn {
                c
            } else if let (Some(url), Some(tok)) = (url_opt, token_opt) {
                let cloud = CloudClient::new(&url);
                let nodes = cloud.list_nodes(&tok).await?;
                let node = nodes
                    .into_iter()
                    .find(|n| n.device_id == launch.host || n.display_name == launch.host)
                    .ok_or_else(|| {
                        format!(
                            "host '{}' is unreachable directly and not found under your KuKu account mesh",
                            launch.host
                        )
                    })?;
                let first_sh = load_self_hosted_relays(&state.data_dir).into_iter().next();
                let (c, _) = core_smart_connect(
                    Some(&cloud),
                    Some(&tok),
                    uid_opt.as_deref(),
                    &state.device_id,
                    "KuKu-Remote-Shortcut",
                    current_os_label(),
                    &node,
                    pin,
                    first_sh.as_ref(),
                    None,
                )
                .await?;
                c
            } else {
                let fallback_addr = addr_opt.unwrap_or_else(|| launch.host.clone());
                KrpRemoteClient::connect_with_account(
                    &fallback_addr,
                    "KuKu-Remote-Shortcut",
                    current_os_label(),
                    pin,
                    None,
                    uid_opt,
                )
                .await?
            };

            if let Ok(mut map) = state.clients.lock() {
                map.insert(connected.host_id.clone(), Arc::clone(&connected));
            }
            connected
        }
    };

    client
        .ensure_app_ready(
            &launch.target,
            &launch.package_name,
            launch.orientation.clone(),
        )
        .await?;

    Ok(ConnectedHostView {
        host_id: client.host_id.clone(),
        host_name: client.host_name.clone(),
        host_platform: client.host_platform.clone(),
        addr: client.addr.clone(),
        connected: client.is_connected(),
        transport_kind: client.transport_kind,
        rtt_ms: client.handshake_rtt_ms,
        policy: client.cached_policy(),
        targets: client.cached_targets(),
    })
}

/// Inspects a local `.apk` or `.apks` file in 100% pure Rust (`crates/kuku-apk`, 0 external tools).
#[tauri::command]
pub async fn inspect_local_package(path: String) -> Result<LocalPackagePreview, String> {
    let p = PathBuf::from(&path);
    let meta = tokio::task::spawn_blocking(move || kuku_apk::inspect_package_file(&p))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    let icon_data_url = match (&meta.icon_bytes, &meta.icon_mime) {
        (Some(bytes), Some(mime)) => Some(format!("data:{mime};base64,{}", base64_encode(bytes))),
        _ => None,
    };

    Ok(LocalPackagePreview {
        path,
        file_name: meta.file_name,
        size_bytes: meta.size_bytes,
        sha256: meta.sha256,
        is_split_bundle: meta.is_split_bundle,
        split_count: meta.split_count,
        package_name: meta.package_name,
        app_label: meta.app_label,
        version_name: meta.version_name,
        native_abis: meta.native_abis,
        arm64_compatible: meta.arm64_compatible,
        is_game: meta.is_game,
        recommended_orientation: meta.recommended_orientation,
        icon_data_url,
    })
}

/// Uploads and installs a local `.apk` or `.apks` onto a remote `KuKuVM` VM or physical Android phone.
#[tauri::command]
pub async fn install_local_package_to_remote(
    host_id: String,
    target_id: String,
    package_path: String,
    auto_launch: bool,
    state: State<'_, RemoteAppState>,
) -> Result<RemoteInstallOutcome, String> {
    let client = get_client(&state, &host_id)?;
    let path = PathBuf::from(&package_path);
    let (package_name, detail, instant_dedup_hit) = client
        .upload_and_install_package(&path, &target_id, auto_launch)
        .await?;
    Ok(RemoteInstallOutcome {
        package_name,
        detail,
        instant_dedup_hit,
    })
}

/// Registers a remote Android app as a native desktop shortcut (`.app` / `.url`+`.ico` / `.desktop`)
/// and returns its artifact + iOS WebClip HTML helper (`docs/08` §7.2).
#[tauri::command]
pub async fn register_desktop_app_shortcut(
    req: RemoteShortcutRequest,
) -> Result<(CreatedShortcutArtifact, String), String> {
    let webclip = build_ios_webclip_html(&req);
    let artifact = tokio::task::spawn_blocking(move || create_native_remote_shortcut(&req))
        .await
        .map_err(|e| e.to_string())??;
    Ok((artifact, webclip))
}

#[tauri::command]
pub fn open_standalone_remote_window(
    launch: RemoteAppLaunchUri,
    app: AppHandle,
) -> Result<(), String> {
    spawn_standalone_remote_window(&app, &launch)
}

#[tauri::command]
pub fn list_builtin_keymap_presets() -> Vec<BuiltinKeymapSummary> {
    BUILTIN_PROFILES
        .iter()
        .map(|p| {
            let binding_count = builtin_profile(p.id, "com.kukuvm.default")
                .map(|prof| prof.bindings.len())
                .unwrap_or(0);
            BuiltinKeymapSummary {
                id: p.id.to_owned(),
                name: p.display_name.to_owned(),
                binding_count,
            }
        })
        .collect()
}

#[tauri::command]
pub fn get_builtin_keymap_profile(preset_id: String, package_name: String) -> Result<KeymapProfile, String> {
    builtin_profile(&preset_id, &package_name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn take_pending_launch_uri(state: State<'_, RemoteAppState>) -> Option<RemoteAppLaunchUri> {
    state
        .pending_launch
        .lock()
        .ok()
        .and_then(|mut s| s.take())
}

#[tauri::command]
pub fn take_pending_package_paths(state: State<'_, RemoteAppState>) -> Vec<String> {
    state
        .pending_packages
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_agent_host_status(state: State<'_, RemoteAppState>) -> AgentHostStatusView {
    #[cfg(feature = "role-agent")]
    {
        return state.agent_backend.status_view();
    }
    #[cfg(not(feature = "role-agent"))]
    {
        let _ = state;
        AgentHostStatusView {
            supported: false,
            listening: false,
            shield_paused: true,
            krp_port: 0,
            bound_account_user_id: None,
            blackout_enabled: false,
            emergency_revoked_count: 0,
            last_disconnect_reason: None,
            input_events_received: 0,
            launched_packages: Vec::new(),
        }
    }
}

/// Immediately cuts off all active KRP host listeners, Cloud relay tunnels, and AMOLED blackout
/// (`docs/08` anti-spy kill switch).
#[tauri::command]
pub fn stop_all_agent_sessions(
    reason: Option<String>,
    state: State<'_, RemoteAppState>,
) -> AgentHostStatusView {
    if let Ok(mut ch) = state.cloud_handle.lock() {
        if let Some(prev) = ch.take() {
            prev.shutdown();
        }
    }
    #[cfg(feature = "role-agent")]
    {
        let why = reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("manual_emergency_stop");
        state.agent_backend.emergency_stop(why);
        return state.agent_backend.status_view();
    }
    #[cfg(not(feature = "role-agent"))]
    {
        let _ = reason;
        get_agent_host_status(state)
    }
}

/// Re-arms the local Agent KRP listener and re-syncs Cloud mesh presence after an emergency stop.
#[tauri::command]
pub fn resume_agent_hosting(state: State<'_, RemoteAppState>) -> Result<AgentHostStatusView, String> {
    #[cfg(not(feature = "role-agent"))]
    {
        let _ = state;
        return Err("agent host role is not enabled in this edition".into());
    }
    #[cfg(feature = "role-agent")]
    {
        let port = state
            .agent_backend
            .start_lan_listener(kuku_proto::DEFAULT_KRP_PORT);
        let acc = state.account.read().map(|g| g.clone()).unwrap_or_default();
        if let (Some(url), Some(tok), Some(lease)) = (acc.cloud_url, acc.access_token, acc.lease) {
            state
                .agent_backend
                .set_bound_user_id(Some(lease.user_id.clone()));
            let reg = MeshDeviceRegistration {
                device_id: state.device_id.clone(),
                display_name: format!("KuKu Remote ({})", current_os_label()),
                os_platform: current_os_label().to_owned(),
                node_kind: if cfg!(target_os = "android") {
                    RemoteNodeKind::AndroidDevice
                } else {
                    RemoteNodeKind::WindowsDesktop
                },
                apk_flavor: Some(active_apk_flavor()),
                public_key_hex: lease.public_key_hex.clone(),
                krp_port: port,
                lan_addrs: state.agent_backend.lan_addrs_if_listening(),
                wan_addrs: Vec::new(),
                requires_pin: state.agent_backend.requires_pin(),
                targets: state.agent_backend.list_targets(),
            };
            let handle = spawn_cloud_mesh_agent(
                url,
                tok,
                reg,
                lease.policy,
                Some(Arc::clone(&state.agent_backend) as Arc<dyn RemoteHostBackend>),
            );
            if let Ok(mut ch) = state.cloud_handle.lock() {
                if let Some(prev) = ch.take() {
                    prev.shutdown();
                }
                *ch = Some(handle);
            }
        }
        Ok(state.agent_backend.status_view())
    }
}
