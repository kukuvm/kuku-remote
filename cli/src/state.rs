//! Convenience CLI state cache (`<data_dir>/.cli_state.json`, `0600` permissions).
//!
//! Persists `default_host_id` and per-host latest `snapshot_token` + capture geometry so sequential
//! CLI commands (`kuku remote snap` -> `kuku remote click 420 260`) work seamlessly across separate
//! process invocations without passing `--host` or `--token` every time.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const CLI_STATE_FILE: &str = ".cli_state.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSnapshotState {
    pub snapshot_token: String,
    #[serde(default)]
    pub snapshot_size: [u32; 2],
    #[serde(default)]
    pub monitor_size: [u32; 2],
    #[serde(default)]
    pub crop_rect: [u32; 4],
    #[serde(default)]
    pub captured_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_host_id: Option<String>,
    #[serde(default)]
    pub snapshots: BTreeMap<String, CachedSnapshotState>,
}

impl CliState {
    pub fn state_file_path(data_dir: &Path) -> PathBuf {
        data_dir.join(CLI_STATE_FILE)
    }

    pub fn load(data_dir: &Path) -> Self {
        let p = Self::state_file_path(data_dir);
        fs::read_to_string(&p)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        let serialized = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        kuku_remote::atomic_write_string(&Self::state_file_path(data_dir), &serialized)
    }

    pub fn set_default_host(&mut self, data_dir: &Path, host_id: &str) {
        let trimmed = host_id.trim();
        if !trimmed.is_empty() {
            self.default_host_id = Some(trimmed.to_owned());
            let _ = self.save(data_dir);
        }
    }

    pub fn clear_default_host_if_matches(&mut self, data_dir: &Path, host_id: &str) {
        if self.default_host_id.as_deref() == Some(host_id.trim()) {
            self.default_host_id = None;
        }
        self.snapshots.remove(host_id.trim());
        let _ = self.save(data_dir);
    }

    pub fn record_snapshot(
        &mut self,
        data_dir: &Path,
        host_id: &str,
        token: &str,
        snapshot_size: [u32; 2],
        monitor_size: [u32; 2],
        crop_rect: [u32; 4],
    ) {
        let hid = host_id.trim();
        let tok = token.trim();
        if hid.is_empty() || tok.is_empty() {
            return;
        }
        if self.default_host_id.is_none() {
            self.default_host_id = Some(hid.to_owned());
        }
        self.snapshots.insert(
            hid.to_owned(),
            CachedSnapshotState {
                snapshot_token: tok.to_owned(),
                snapshot_size,
                monitor_size,
                crop_rect,
                captured_at_ms: kuku_remote::now_epoch_ms(),
            },
        );
        let _ = self.save(data_dir);
    }

    pub fn latest_snapshot_for(&self, host_id: Option<&str>) -> Option<&CachedSnapshotState> {
        let hid = host_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self.default_host_id.as_deref())?;
        self.snapshots.get(hid)
    }
}
