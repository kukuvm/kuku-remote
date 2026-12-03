//! Cross-platform ChaCha20-Poly1305 AEAD vault for saved `security_pin` at rest (`docs/11` §9.2–9.3).
//!
//! - Master key: 32 random bytes persisted in `<data_dir>/.host_pin_master.key` (`0600` on Unix),
//!   strictly separate from `hosts.json` / `host_security.json`.
//! - Encoded format: `"enc:v1:<hex_nonce>:<hex_ct>"`.
//! - Transparent migration: legacy cleartext PINs are detected on load and re-persisted sealed
//!   under `<data_dir>/.migrate.lock` with atomic temp-file rename.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use kuku_remote::{is_sealed_secret_at_rest, open_secret_at_rest, seal_secret_at_rest};
use rand::RngCore;

const MASTER_KEY_FILE: &str = ".host_pin_master.key";
const MIGRATE_LOCK_FILE: &str = ".migrate.lock";

fn master_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(MASTER_KEY_FILE)
}

#[cfg(unix)]
fn set_owner_only_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_owner_only_perms(_path: &Path) {}

/// Writes `bytes` atomically to `path` via a sibling temp file + rename, applying `0600` on Unix.
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create parent directory {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp.{}.{}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("kuku_vault"),
        std::process::id(),
        rand::rng().next_u64()
    );
    let tmp_path = path.with_file_name(tmp_name);

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|e| format!("failed to create temp file {}: {e}", tmp_path.display()))?
    };

    #[cfg(not(unix))]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("failed to create temp file {}: {e}", tmp_path.display()))?;

    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("failed to write temp file {}: {e}", tmp_path.display()));
    }
    drop(file);
    set_owner_only_perms(&tmp_path);

    if let Err(e) = fs::rename(&tmp_path, path) {
        // On Windows `rename` can fail if destination exists; fall back to replace.
        let _ = fs::remove_file(path);
        if let Err(e2) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "failed to replace {}: {e} / {e2}",
                path.display()
            ));
        }
    }
    set_owner_only_perms(path);
    Ok(())
}

/// Writes UTF-8 JSON/text atomically to `path`.
pub fn atomic_write_string(path: &Path, content: &str) -> Result<(), String> {
    atomic_write_bytes(path, content.as_bytes())
}

/// Loads `<data_dir>/.host_pin_master.key` or creates a fresh 32-byte key with `0600` permissions.
pub fn load_or_create_master_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let _ = fs::create_dir_all(data_dir);
    let path = master_key_path(data_dir);
    if let Ok(raw) = fs::read(&path) {
        if raw.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&raw);
            set_owner_only_perms(&path);
            return Ok(key);
        }
        if let Ok(text) = std::str::from_utf8(&raw)
            && let Ok(decoded) = kuku_proto::hex_decode_vec(text.trim())
            && decoded.len() == 32
        {
            let mut key = [0u8; 32];
            key.copy_from_slice(&decoded);
            set_owner_only_perms(&path);
            return Ok(key);
        }
    }

    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    atomic_write_bytes(&path, &key)?;
    Ok(key)
}

/// Seals `pin` into `"enc:v1:<hex_nonce>:<hex_ct>"` using the machine-local master key.
pub fn seal_pin(data_dir: &Path, pin: &str) -> Result<String, String> {
    let trimmed = pin.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if is_sealed_secret_at_rest(trimmed) {
        return Ok(trimmed.to_owned());
    }
    let mut key = load_or_create_master_key(data_dir)?;
    let res = seal_secret_at_rest(&key, trimmed);
    kuku_remote::zeroize_bytes(&mut key);
    res
}

/// Opens a stored PIN value. Returns `(plaintext, was_cleartext)`.
/// If `stored` is already `"enc:v1:..."`, decrypts it and returns `was_cleartext = false`.
/// If `stored` is legacy cleartext, returns it as-is with `was_cleartext = true` so the caller
/// can trigger transparent atomic migration.
pub fn open_pin(data_dir: &Path, stored: &str) -> Result<(String, bool), String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok((String::new(), false));
    }
    if !is_sealed_secret_at_rest(trimmed) {
        return Ok((trimmed.to_owned(), true));
    }
    let mut key = load_or_create_master_key(data_dir)?;
    let res = open_secret_at_rest(&key, trimmed);
    kuku_remote::zeroize_bytes(&mut key);
    res.map(|plain| (plain, false))
}

struct MigrateLockGuard {
    path: PathBuf,
}

impl Drop for MigrateLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Runs `f` while holding `<data_dir>/.migrate.lock` (stale locks older than 30s are cleared).
pub fn with_migrate_lock<F, R>(data_dir: &Path, f: F) -> R
where
    F: FnOnce() -> R,
{
    let _ = fs::create_dir_all(data_dir);
    let lock_path = data_dir.join(MIGRATE_LOCK_FILE);
    let mut guard: Option<MigrateLockGuard> = None;

    for attempt in 0..20 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut f_lock) => {
                let _ = writeln!(f_lock, "pid={}", std::process::id());
                set_owner_only_perms(&lock_path);
                guard = Some(MigrateLockGuard {
                    path: lock_path.clone(),
                });
                break;
            }
            Err(_) => {
                if let Ok(meta) = fs::metadata(&lock_path)
                    && let Ok(modified) = meta.modified()
                    && SystemTime::now()
                        .duration_since(modified)
                        .unwrap_or_default()
                        > Duration::from_secs(30)
                {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                if attempt < 19 {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }

    let result = f();
    drop(guard);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SavedHostBookmark, load_bookmarks, save_bookmarks};

    fn unique_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kuku-pin-vault-{tag}-{}-{}",
            std::process::id(),
            rand::rng().next_u64()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn roundtrip_sealing_and_master_key_permissions() {
        let dir = unique_test_dir("roundtrip");
        let sealed = seal_pin(&dir, "SecRet-PIN-2026").expect("seal pin");
        assert!(sealed.starts_with("enc:v1:"), "expected enc:v1 prefix, got {sealed}");
        assert!(!sealed.contains("SecRet-PIN-2026"));

        let (plain, was_clear) = open_pin(&dir, &sealed).expect("open sealed pin");
        assert_eq!(plain, "SecRet-PIN-2026");
        assert!(!was_clear);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(MASTER_KEY_FILE))
                .expect("master key exists")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "master key must have 0600 permissions");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleartext_hosts_json_migrates_transparently_on_load() {
        let dir = unique_test_dir("migrate");
        let legacy = vec![SavedHostBookmark {
            host_id: "host-a".into(),
            host_name: "Dev Mac".into(),
            addr: "192.168.1.10:17580".into(),
            security_pin: Some("123456".into()),
            host_identity_pubkey_hex: None,
        }];
        fs::write(
            dir.join("hosts.json"),
            serde_json::to_string_pretty(&legacy).unwrap(),
        )
        .unwrap();

        // First load transparently decrypts cleartext and migrates hosts.json on disk to enc:v1:*
        let loaded = load_bookmarks(&dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].security_pin.as_deref(), Some("123456"));

        let on_disk_raw = fs::read_to_string(dir.join("hosts.json")).unwrap();
        assert!(
            !on_disk_raw.contains("\"123456\""),
            "migrated hosts.json must not contain cleartext PIN"
        );
        assert!(
            on_disk_raw.contains("enc:v1:"),
            "migrated hosts.json must contain enc:v1 sealed PIN"
        );

        // Reloading after migration returns exact plaintext PIN
        let reloaded = load_bookmarks(&dir);
        assert_eq!(reloaded[0].security_pin.as_deref(), Some("123456"));

        // Saving again keeps it sealed on disk
        save_bookmarks(&dir, &reloaded);
        let resaved_raw = fs::read_to_string(dir.join("hosts.json")).unwrap();
        assert!(resaved_raw.contains("enc:v1:"));
        assert!(!resaved_raw.contains("\"123456\""));

        let _ = fs::remove_dir_all(&dir);
    }
}
