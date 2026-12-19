//! Persistent offline app catalog cache + live ADB app enumeration & launch for local emulators.
//!
//! Persisting the last-known app catalog per emulator target allows mobile users to browse games
//! and apps even while an emulator is `stopped`, then tap an app icon to cold-start the emulator
//! and launch that app seamlessly (matching Wujie Remote UX).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kuku_proto::RemoteAppEntry;
use sha2::{Digest, Sha256};

use super::adb_client::AdbClient;
use super::types::validate_android_package_name;

pub struct EmulatorAppCache {
    cache_dir: PathBuf,
}

impl EmulatorAppCache {
    pub fn new(host_data_dir: &Path) -> Self {
        Self {
            cache_dir: host_data_dir.join("emulator_app_cache"),
        }
    }

    fn cache_file_for(&self, target_id: &str) -> PathBuf {
        let mut h = Sha256::new();
        h.update(target_id.as_bytes());
        let digest = h.finalize();
        let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
        self.cache_dir.join(format!("apps-{hex}.json"))
    }

    pub fn load_cached(&self, target_id: &str) -> Vec<RemoteAppEntry> {
        let path = self.cache_file_for(target_id);
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_cached(&self, target_id: &str, apps: &[RemoteAppEntry]) {
        let _ = std::fs::create_dir_all(&self.cache_dir);
        let path = self.cache_file_for(target_id);
        if let Ok(raw) = serde_json::to_string_pretty(apps) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, raw).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// Queries user-installed third-party packages (`pm list packages -3`) over ADB, enriches
    /// human-readable labels, and updates the offline disk cache.
    pub fn refresh_from_adb(
        &self,
        adb: &AdbClient,
        serial: &str,
        target_id: &str,
    ) -> Result<Vec<RemoteAppEntry>, String> {
        let raw = adb.shell(serial, "pm list packages -3")?;
        let mut packages = BTreeSet::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(pkg) = trimmed.strip_prefix("package:")
                && let Ok(valid) = validate_android_package_name(pkg)
            {
                packages.insert(valid);
            }
        }

        // Preserve any previously known nicer labels/metadata from disk cache
        let prev = self.load_cached(target_id);
        let mut apps: Vec<RemoteAppEntry> = packages
            .into_iter()
            .map(|pkg| {
                if let Some(existing) = prev.iter().find(|e| e.package_name == pkg) {
                    return existing.clone();
                }
                let label = friendly_label_from_package(&pkg);
                let is_game = looks_like_game_package(&pkg);
                RemoteAppEntry {
                    package_name: pkg,
                    label,
                    version_name: "1.0".to_owned(),
                    is_game,
                    recommended_orientation: if is_game {
                        "landscape".to_owned()
                    } else {
                        "portrait".to_owned()
                    },
                    icon_data_url: None,
                }
            })
            .collect();

        apps.sort_by(|a, b| {
            b.is_game
                .cmp(&a.is_game)
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        if !apps.is_empty() {
            self.save_cached(target_id, &apps);
        }
        Ok(apps)
    }

    /// Inserts or updates a freshly installed APK into the offline cache immediately.
    pub fn upsert_installed_entry(&self, target_id: &str, entry: RemoteAppEntry) {
        let mut list = self.load_cached(target_id);
        if let Some(slot) = list.iter_mut().find(|e| e.package_name == entry.package_name) {
            *slot = entry;
        } else {
            list.push(entry);
        }
        list.sort_by(|a, b| {
            b.is_game
                .cmp(&a.is_game)
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        self.save_cached(target_id, &list);
    }
}

/// Launches an Android package on `serial` via ADB `monkey` launcher intent.
pub fn launch_package_via_adb(adb: &AdbClient, serial: &str, package_name: &str) -> Result<String, String> {
    let clean_pkg = validate_android_package_name(package_name)?;
    let cmd = format!(
        "monkey -p '{clean_pkg}' -c android.intent.category.LAUNCHER 1"
    );
    let out = adb.shell(serial, &cmd)?;
    if out.contains("No activities found") || out.contains("monkey aborted") {
        // Fallback: resolve main activity via `cmd package resolve-activity --brief`
        let res = adb.shell(
            serial,
            &format!("cmd package resolve-activity --brief '{clean_pkg}'"),
        )?;
        if let Some(component) = res
            .lines()
            .map(str::trim)
            .find(|l| l.contains('/') && l.starts_with(&clean_pkg))
        {
            let am_out = adb.shell(serial, &format!("am start -n '{component}'"))?;
            if !am_out.contains("Error") {
                return Ok(format!("launched {clean_pkg}"));
            }
        }
        return Err(format!("unable to launch {clean_pkg}: {}", out.trim()));
    }
    Ok(format!("launched {clean_pkg}"))
}

fn friendly_label_from_package(pkg: &str) -> String {
    let last = pkg.rsplit('.').next().unwrap_or(pkg);
    let mut chars = last.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => pkg.to_owned(),
    }
}

fn looks_like_game_package(pkg: &str) -> bool {
    let lower = pkg.to_ascii_lowercase();
    lower.contains(".game")
        || lower.contains(".tmgp.")
        || lower.contains("mihoyo")
        || lower.contains("hoyoverse")
        || lower.contains("netease")
        || lower.contains("supercell")
        || lower.contains("riotgames")
        || lower.contains("kurogame")
        || lower.contains("hypergryph")
        || lower.contains("blizzard")
        || lower.contains("pubg")
        || lower.contains("genshin")
        || lower.contains("starrail")
}
