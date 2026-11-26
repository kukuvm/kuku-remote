//! `KuKu Cloud` Mesh Client, 7-Day Offline `DeviceMeshLease` Cache, WSS Signaling & Token-Bucket
//! Rate Limiter (`docs/08` §5.1 & §8.1–§8.2).

use std::fs;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kuku_proto::{
    CloudLoginRequest, CloudLoginResponse, CloudPolicyRefreshResponse, DeviceMeshLease,
    EntitlementPolicy, MeshDeviceRegistration, MeshNodeSummary, RelaySessionRequest,
    RelaySessionTicket, SignalEnvelope,
};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

use crate::server::{RemoteHostBackend, connect_host_to_relay_ws};
use crate::ws::{WsFrame, client_ws_connect, try_pop_ws_frame, write_ws_frame};

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Token-bucket byte rate limiter enforcing `EntitlementPolicy::relay_rate_limit_kbps`
/// (`docs/08` §5.1 Tier 2).
#[derive(Debug)]
pub struct RelayRateLimiter {
    bytes_per_sec: f64,
    burst_bytes: f64,
    available: f64,
    last_refill: Instant,
}

impl RelayRateLimiter {
    pub fn from_kbps(kbps: u32) -> Self {
        let bps = (kbps.max(64) as f64) * 1000.0 / 8.0;
        let burst = (bps * 0.5).max(32.0 * 1024.0);
        Self {
            bytes_per_sec: bps,
            burst_bytes: burst,
            available: burst,
            last_refill: Instant::now(),
        }
    }

    pub fn update_kbps(&mut self, kbps: u32) {
        self.bytes_per_sec = (kbps.max(64) as f64) * 1000.0 / 8.0;
        self.burst_bytes = (self.bytes_per_sec * 0.5).max(32.0 * 1024.0);
        if self.available > self.burst_bytes {
            self.available = self.burst_bytes;
        }
    }

    /// Computes how long the caller should wait before sending `bytes_len` bytes, advancing the bucket.
    pub fn consume(&mut self, bytes_len: usize) -> Duration {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.available = (self.available + elapsed * self.bytes_per_sec).min(self.burst_bytes);

        let cost = bytes_len as f64;
        self.available -= cost;
        if self.available >= 0.0 {
            Duration::ZERO
        } else {
            let deficit = -self.available;
            Duration::from_secs_f64((deficit / self.bytes_per_sec).min(2.0))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedCloudSession {
    pub cloud_base_url: String,
    pub access_token: String,
    pub lease: DeviceMeshLease,
}

pub fn save_cloud_session(dir: &Path, session: &PersistedCloudSession) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join("cloud_session.json");
    let json = serde_json::to_string_pretty(session).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn load_cloud_session(dir: &Path) -> Option<PersistedCloudSession> {
    let raw = fs::read_to_string(dir.join("cloud_session.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn clear_cloud_session(dir: &Path) {
    let _ = fs::remove_file(dir.join("cloud_session.json"));
}

/// Converts `http(s)://host:port` to `ws(s)://host:port/v1/signal`.
pub fn http_base_to_ws_signal(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}/v1/signal")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}/v1/signal")
    } else {
        format!("ws://{trimmed}/v1/signal")
    }
}

/// Async REST client talking to `services/KuKu Cloud`.
#[derive(Clone)]
pub struct CloudClient {
    base_url: String,
    http: reqwest::Client,
}

impl CloudClient {
    pub fn new(base_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url: base_url.trim().trim_end_matches('/').to_owned(),
            http,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn login(&self, req: &CloudLoginRequest) -> Result<CloudLoginResponse, String> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/login", self.base_url))
            .json(req)
            .send()
            .await
            .map_err(|e| format!("cloud login request failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("cloud login failed ({status}): {text}"));
        }
        resp.json::<CloudLoginResponse>()
            .await
            .map_err(|e| format!("invalid cloud login response: {e}"))
    }

    pub async fn refresh_policy(
        &self,
        access_token: &str,
        device_id: &str,
    ) -> Result<CloudPolicyRefreshResponse, String> {
        let resp = self
            .http
            .get(format!("{}/v1/mesh/policy?device_id={device_id}", self.base_url))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("cloud policy refresh failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("cloud policy refresh rejected ({status}): {text}"));
        }
        resp.json::<CloudPolicyRefreshResponse>()
            .await
            .map_err(|e| format!("invalid cloud policy JSON: {e}"))
    }

    pub async fn register_device(
        &self,
        access_token: &str,
        reg: &MeshDeviceRegistration,
    ) -> Result<MeshNodeSummary, String> {
        let resp = self
            .http
            .post(format!("{}/v1/mesh/devices/register", self.base_url))
            .bearer_auth(access_token)
            .json(reg)
            .send()
            .await
            .map_err(|e| format!("device register failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("device register failed ({status}): {text}"));
        }
        resp.json::<MeshNodeSummary>()
            .await
            .map_err(|e| format!("invalid node summary JSON: {e}"))
    }

    pub async fn list_nodes(&self, access_token: &str) -> Result<Vec<MeshNodeSummary>, String> {
        let resp = self
            .http
            .get(format!("{}/v1/mesh/nodes", self.base_url))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("list mesh nodes failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("list mesh nodes rejected ({status}): {text}"));
        }
        resp.json::<Vec<MeshNodeSummary>>()
            .await
            .map_err(|e| format!("invalid mesh node list: {e}"))
    }

    pub async fn open_relay_session(
        &self,
        access_token: &str,
        target_device_id: &str,
    ) -> Result<RelaySessionTicket, String> {
        self.open_relay_session_with_node(access_token, target_device_id, None)
            .await
    }

    pub async fn open_relay_session_with_node(
        &self,
        access_token: &str,
        target_device_id: &str,
        preferred_relay_node_id: Option<&str>,
    ) -> Result<RelaySessionTicket, String> {
        let resp = self
            .http
            .post(format!("{}/v1/mesh/relay/session", self.base_url))
            .bearer_auth(access_token)
            .json(&RelaySessionRequest {
                target_device_id: target_device_id.to_owned(),
                preferred_relay_node_id: preferred_relay_node_id.map(str::to_owned),
            })
            .send()
            .await
            .map_err(|e| format!("open relay session failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("open relay session rejected ({status}): {text}"));
        }
        resp.json::<RelaySessionTicket>()
            .await
            .map_err(|e| format!("invalid relay session ticket: {e}"))
    }
}

/// Live runtime handle returned by [`spawn_cloud_mesh_agent`].
pub struct CloudMeshHandle {
    pub nodes: Arc<RwLock<Vec<MeshNodeSummary>>>,
    pub policy: Arc<RwLock<EntitlementPolicy>>,
    pub connected: Arc<std::sync::atomic::AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
}

impl CloudMeshHandle {
    pub fn snapshot_nodes(&self) -> Vec<MeshNodeSummary> {
        self.nodes.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn current_policy(&self) -> EntitlementPolicy {
        self.policy.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn is_online(&self) -> bool {
        self.connected.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Connects a local host (`KuKuVM` or Android Agent) or controller to `KuKu Cloud` `/v1/signal`:
/// - Registers device capabilities & LAN addresses,
/// - Keeps live node directory and `EntitlementPolicy` synchronized,
/// - Automatically dials reverse Relay tunnels when `SignalEnvelope::RelayOpen` arrives.
pub fn spawn_cloud_mesh_agent(
    cloud_base_url: String,
    access_token: String,
    registration: MeshDeviceRegistration,
    initial_policy: EntitlementPolicy,
    host_backend: Option<Arc<dyn RemoteHostBackend>>,
) -> CloudMeshHandle {
    let nodes = Arc::new(RwLock::new(Vec::new()));
    let policy = Arc::new(RwLock::new(initial_policy));
    let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    let nodes_task = Arc::clone(&nodes);
    let policy_task = Arc::clone(&policy);
    let connected_task = Arc::clone(&connected);

    crate::spawn_detached("KuKu Cloud-signal", async move {
        let ws_url = http_base_to_ws_signal(&cloud_base_url);
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            if let Ok((stream, mut rx_buf)) = client_ws_connect(&ws_url, "/v1/signal").await {
                let (mut reader, mut writer) = stream.into_split();
                let mut reg_now = registration.clone();
                if let Some(ref b) = host_backend {
                    reg_now.targets = b.list_targets();
                    reg_now.requires_pin = b.requires_pin();
                }
                let reg_msg = SignalEnvelope::RegisterDevice {
                    access_token: access_token.clone(),
                    registration: reg_now.clone(),
                };
                if let Ok(json) = serde_json::to_string(&reg_msg) {
                    if write_ws_frame(&mut writer, 0x1, json.as_bytes(), true)
                        .await
                        .is_err()
                    {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                }

                let mut chunk = [0u8; 8192];
                let mut hb_interval = tokio::time::interval(Duration::from_secs(10));
                hb_interval.tick().await;

                loop {
                    while let Ok(Some(ws_frame)) = try_pop_ws_frame(&mut rx_buf) {
                        match ws_frame {
                            WsFrame::Close => {
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                break;
                            }
                            WsFrame::Ping(p) => {
                                let _ = write_ws_frame(&mut writer, 0xA, &p, true).await;
                            }
                            WsFrame::Text(txt) => {
                                if let Ok(env) = serde_json::from_str::<SignalEnvelope>(&txt) {
                                    match env {
                                        SignalEnvelope::Registered { policy: p, nodes: n, .. } => {
                                            connected_task.store(true, std::sync::atomic::Ordering::SeqCst);
                                            if let Ok(mut pg) = policy_task.write() {
                                                *pg = p;
                                            }
                                            if let Ok(mut ng) = nodes_task.write() {
                                                *ng = n;
                                            }
                                        }
                                        SignalEnvelope::DirectorySnapshot { nodes: n } => {
                                            if let Ok(mut ng) = nodes_task.write() {
                                                *ng = n;
                                            }
                                        }
                                        SignalEnvelope::PolicyUpdated { policy: p } => {
                                            if let Ok(mut pg) = policy_task.write() {
                                                *pg = p;
                                            }
                                        }
                                        SignalEnvelope::RelayOpen {
                                            relay_ws_url,
                                            host_token,
                                            policy: session_policy,
                                            is_self_hosted,
                                            ..
                                        } => {
                                            if let Some(ref b) = host_backend {
                                                let sep = if relay_ws_url.contains('?') { '&' } else { '?' };
                                                let host_url = format!("{relay_ws_url}{sep}role=host&token={host_token}");
                                                let backend_clone = Arc::clone(b);
                                                let effective_policy = if is_self_hosted {
                                                    None
                                                } else {
                                                    Some(session_policy)
                                                };
                                                tokio::spawn(async move {
                                                    let _ = connect_host_to_relay_ws(
                                                        &host_url,
                                                        backend_clone,
                                                        effective_policy,
                                                    )
                                                    .await;
                                                });
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    tokio::select! {
                        biased;
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                let _ = write_ws_frame(&mut writer, 0x8, &[], true).await;
                                connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                return;
                            }
                        }
                        _ = hb_interval.tick() => {
                            let targets = host_backend
                                .as_ref()
                                .map(|b| b.list_targets())
                                .unwrap_or_default();
                            let hb = SignalEnvelope::Heartbeat {
                                device_id: reg_now.device_id.clone(),
                                targets,
                            };
                            if let Ok(json) = serde_json::to_string(&hb) {
                                if write_ws_frame(&mut writer, 0x1, json.as_bytes(), true).await.is_err() {
                                    connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                    break;
                                }
                            }
                        }
                        read_res = reader.read(&mut chunk) => {
                            match read_res {
                                Ok(0) | Err(_) => {
                                    connected_task.store(false, std::sync::atomic::Ordering::SeqCst);
                                    break;
                                }
                                Ok(n) => rx_buf.extend_from_slice(&chunk[..n]),
                            }
                        }
                    }
                }
            }

            if *shutdown_rx.borrow() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    CloudMeshHandle {
        nodes,
        policy,
        connected,
        shutdown_tx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_enforces_narrowed_relay_quota() {
        let mut limiter = RelayRateLimiter::from_kbps(1_500);
        // Drain the burst (~93.75 KB)
        let _ = limiter.consume(120 * 1024);
        let delay = limiter.consume(30 * 1024);
        assert!(
            delay > Duration::from_millis(100),
            "sending past 1500 kbps burst must pace outbound packets, got {delay:?}"
        );
    }

    #[test]
    fn converts_http_url_to_ws_signal() {
        assert_eq!(
            http_base_to_ws_signal("http://127.0.0.1:17680/"),
            "ws://127.0.0.1:17680/v1/signal"
        );
        assert_eq!(
            http_base_to_ws_signal("https://cloud.kukuvm.com"),
            "wss://cloud.kukuvm.com/v1/signal"
        );
    }
}
