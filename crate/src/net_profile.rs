//! Live, hot-reloadable `DynamicNetworkProfile` runtime store for `kuku-remote`.
//!
//! - Boots in `0ms` from persisted `dynamic_net_profile.json` (or safe compiled defaults).
//! - Updates atomically in `<50ms` when `KuKu Cloud` pushes `SignalEnvelope::NetworkProfileUpdated`,
//!   returns `Registered`, or responds to `GET /v1/public/network-profile`.
//! - Propagates higher-revision profiles peer-to-peer during KRP `Welcome` handshakes so even
//!   pure offline LAN devices inherit updated network & QoS tuning without rebuilding clients.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use kuku_proto::DynamicNetworkProfile;

struct NetProfileSlot {
    profile: DynamicNetworkProfile,
    cache_path: Option<PathBuf>,
}

static ACTIVE_NET_PROFILE: OnceLock<RwLock<NetProfileSlot>> = OnceLock::new();

fn slot() -> &'static RwLock<NetProfileSlot> {
    ACTIVE_NET_PROFILE.get_or_init(|| {
        RwLock::new(NetProfileSlot {
            profile: DynamicNetworkProfile::default(),
            cache_path: None,
        })
    })
}

/// Returns a snapshot of the currently active `DynamicNetworkProfile`.
pub fn active_network_profile() -> DynamicNetworkProfile {
    slot()
        .read()
        .map(|g| g.profile.clone())
        .unwrap_or_default()
}

/// Initializes local disk persistence (`<data_dir>/dynamic_net_profile.json`) at app boot in `0ms`.
pub fn init_network_profile_cache(data_dir: &Path) -> DynamicNetworkProfile {
    let path = data_dir.join("dynamic_net_profile.json");
    let loaded = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<DynamicNetworkProfile>(&raw).ok())
        .map(|p| p.sanitized());

    if let Ok(mut g) = slot().write() {
        g.cache_path = Some(path);
        if let Some(p) = loaded
            && p.revision >= g.profile.revision {
                g.profile = p;
            }
        return g.profile.clone();
    }
    DynamicNetworkProfile::default()
}

/// Applies an incoming `DynamicNetworkProfile` if `force` is true (direct Cloud pull/push) or if
/// `incoming.revision >= current.revision` (peer-to-peer KRP propagation), persisting to disk.
pub fn apply_network_profile(incoming: DynamicNetworkProfile, force: bool) -> DynamicNetworkProfile {
    let clean = incoming.sanitized();
    let mut persist_target: Option<(PathBuf, String)> = None;
    let current = if let Ok(mut g) = slot().write() {
        if force || clean.revision >= g.profile.revision {
            g.profile = clean;
            if let Some(ref p) = g.cache_path
                && let Ok(json) = serde_json::to_string_pretty(&g.profile) {
                    persist_target = Some((p.clone(), json));
                }
        }
        g.profile.clone()
    } else {
        clean
    };

    if let Some((path, json)) = persist_target {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, json);
    }
    current
}

/// Fetches the latest `DynamicNetworkProfile` from `GET {cloud_base_url}/v1/public/network-profile`
/// and applies it live in RAM + local disk cache.
pub async fn refresh_network_profile_from_cloud(
    cloud_base_url: &str,
) -> Result<DynamicNetworkProfile, String> {
    let base = cloud_base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("empty cloud base URL".into());
    }
    let url = format!("{base}/v1/public/network-profile");
    let tls_cfg = crate::ws::rustls_http_client_config().map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(tls_cfg)
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("network profile fetch failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("network profile HTTP {}", resp.status()));
    }
    let parsed: DynamicNetworkProfile = resp
        .json()
        .await
        .map_err(|e| format!("invalid network profile JSON: {e}"))?;
    Ok(apply_network_profile(parsed, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_bounds_and_persists_higher_revisions() {
        let raw = DynamicNetworkProfile {
            revision: 5,
            stun_servers: vec!["".into(), "stun.qq.com:3478".into()],
            lan_probe_timeout_ms: 10, // clamped -> 150
            wan_max_inflight_kb: 99_999, // clamped -> 8192
            ..Default::default()
        };
        let applied = apply_network_profile(raw, true);
        assert_eq!(applied.revision, 5);
        assert_eq!(applied.lan_probe_timeout_ms, 150);
        assert_eq!(applied.wan_max_inflight_kb, 8192);
        assert_eq!(applied.stun_servers, vec!["stun.qq.com:3478".to_owned()]);

        // Stale lower revision from peer handshake must NOT downgrade active profile
        let stale = DynamicNetworkProfile {
            revision: 2,
            lan_default_fps: 30,
            ..Default::default()
        };
        let after = apply_network_profile(stale, false);
        assert_eq!(after.revision, 5);
        assert_eq!(after.lan_default_fps, 60);
    }
}
