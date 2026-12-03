//! Split Hot-Update Engine (`UI OTA` + Desktop `Core Silent OTA`, Phase 2 & Phase 3).
//!
//! Architecture & Safety Guarantees:
//! 1. **Store & iOS Isolation**:
//!    - Store Android (`flavor-controller`, i.e. `target_os = "android"` without `feature = "role-agent"`)
//!      and `iOS` (`target_os = "ios"`) compile with [`is_split_ota_allowed`] == `false`: zero custom
//!      protocol registration, zero hot-UI disk reads, and zero dynamic bundle downloads.
//! 2. **Zero-Origin-Drift `UI OTA`**:
//!    - Windows, macOS, Linux, and Website Android (`full` / `agent`) keep `tauri://localhost`
//!      (`http://tauri.localhost`) as the primary window origin (preserving `localStorage` and Tauri
//!      IPC capabilities) while serving verified hot UI ES modules and stylesheets from the local
//!      `kukuota` URI scheme (`<data_dir>/hot_ui/v<ver>/`).
//! 3. **Ed25519 + SHA-256 + `KUKU_REMOTE_IPC_ABI` + 3rd-Segment Baseline Gate + 8s Anti-Brick Watchdog**:
//!    - Every OTA artifact is verified against the Cloud Ed25519 authority public key and SHA-256
//!      digest before extraction.
//!    - Minor 4th-segment updates (`0.1.8.00xx`) with matching `KUKU_REMOTE_IPC_ABI` hot-mount in `<1s`.
//!    - If a hot UI fails to confirm health within 8 seconds (or fails twice consecutively), it is
//!      automatically blacklisted and rolled back to the previous healthy version or factory bundle.
//! 4. **Desktop `Core Silent OTA` (Zero Installer Wizard)**:
//!    - Windows atomically swaps `kuku-remote-app.exe` in-place (renaming running `.exe` to `.old.exe`)
//!      and refreshes `KuKuRemoteService` with zero extra UAC prompts.
//!    - macOS verifies fixed code signature (`Identifier=com.kukuvm.remote`, bound `Info.plist`) and
//!      atomically swaps `/Applications/KuKu Remote.app` without mounting `.dmg` images, preserving
//!      Screen Recording and Accessibility TCC permissions.
//!    - Linux atomically replaces writable `APPIMAGE` / ELF binaries in-place.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
use std::fs;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use std::io::Read;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use std::path::PathBuf;
#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
use std::sync::Mutex;

/// Compile-time & runtime gate enforcing User Rule #1 (Store `controller` APK disables hot-update)
/// and iOS merged `.ipa` packaging.
pub const fn is_split_ota_allowed() -> bool {
    #[cfg(target_os = "ios")]
    {
        false
    }
    #[cfg(all(target_os = "android", not(feature = "role-agent")))]
    {
        false
    }
    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotUiBootDescriptor {
    pub active: bool,
    pub version: String,
    pub native_version: String,
    pub base_url: String,
    pub entry_js: String,
    pub css_files: Vec<String>,
}

impl HotUiBootDescriptor {
    pub fn inactive() -> Self {
        Self {
            active: false,
            version: kuku_proto::native_build_version(),
            native_version: kuku_proto::native_build_version(),
            base_url: String::new(),
            entry_js: String::new(),
            css_files: Vec::new(),
        }
    }
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HotUiPersistedState {
    #[serde(default)]
    active_version: Option<String>,
    #[serde(default)]
    previous_good_version: Option<String>,
    #[serde(default)]
    pending_boot_attempts: u32,
    #[serde(default)]
    healthy_confirmed: bool,
    #[serde(default)]
    blacklisted_versions: Vec<String>,
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiEntryManifestFile {
    entry_js: String,
    #[serde(default)]
    css_files: Vec<String>,
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstalledUiMetaFile {
    version: String,
    baseline_semver: String,
    required_ipc_abi: u32,
    installed_at_ms: u64,
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
static HOT_UI_LOCK: Mutex<()> = Mutex::new(());

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Cleans up stale `.old.exe` left behind by a previous Windows in-place Core OTA swap.
pub fn cleanup_stale_old_executables() {
    #[cfg(target_os = "windows")]
    {
        if let Ok(cur) = std::env::current_exe()
            && let Some(parent) = cur.parent()
        {
            let old_exe = parent.join("kuku-remote-app.old.exe");
            if old_exe.is_file() {
                let _ = std::fs::remove_file(&old_exe);
            }
            let staging_exe = parent.join("kuku-remote-app.staging.exe");
            if staging_exe.is_file() {
                let _ = std::fs::remove_file(&staging_exe);
            }
        }
    }
}

/// Initializes local `hot_ui` state on process startup, pruning any superseded hot UI bundles if
/// the native binary itself was upgraded to an equal/newer version or a new `X.Y.Z` baseline.
pub fn init_hot_ui_on_startup(data_dir: &Path) {
    #[cfg(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))]
    {
        let _ = data_dir;
        kuku_proto::set_active_ota_ui_version(None);
    }

    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        let _guard = HOT_UI_LOCK.lock().ok();
        let root = data_dir.join("hot_ui");
        let state_path = root.join("state.json");
        let Ok(raw) = fs::read_to_string(&state_path) else {
            kuku_proto::set_active_ota_ui_version(None);
            return;
        };
        let Ok(mut st) = serde_json::from_str::<HotUiPersistedState>(&raw) else {
            kuku_proto::set_active_ota_ui_version(None);
            return;
        };
        let native_ver = kuku_proto::native_build_version();
        if let Some(ref act) = st.active_version.clone() {
            let valid = is_installed_ui_dir_compatible(&root, act, &native_ver);
            if !valid {
                st.active_version = None;
                st.previous_good_version = None;
                st.pending_boot_attempts = 0;
                st.healthy_confirmed = false;
                let _ = save_hot_ui_state(&root, &st);
                prune_unused_hot_ui_dirs(&root, None, None);
                kuku_proto::set_active_ota_ui_version(None);
                return;
            }
            kuku_proto::set_active_ota_ui_version(Some(act.clone()));
        } else {
            kuku_proto::set_active_ota_ui_version(None);
        }
    }
}

/// Returns the active `hot_ui` entry descriptor for `boot.ts` (and increments unconfirmed boot
/// attempt counter so two consecutive crashes automatically roll back to factory UI).
pub fn get_hot_ui_boot_descriptor_inner(data_dir: &Path) -> HotUiBootDescriptor {
    #[cfg(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))]
    {
        let _ = data_dir;
        HotUiBootDescriptor::inactive()
    }

    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        let _guard = HOT_UI_LOCK.lock().ok();
        let root = data_dir.join("hot_ui");
        let state_path = root.join("state.json");
        let Ok(raw) = fs::read_to_string(&state_path) else {
            return HotUiBootDescriptor::inactive();
        };
        let Ok(mut st) = serde_json::from_str::<HotUiPersistedState>(&raw) else {
            return HotUiBootDescriptor::inactive();
        };
        let native_ver = kuku_proto::native_build_version();

        while let Some(act) = st.active_version.clone() {
            if st.blacklisted_versions.iter().any(|b| b == &act)
                || !is_installed_ui_dir_compatible(&root, &act, &native_ver)
            {
                rollback_state_locked(&mut st);
                let _ = save_hot_ui_state(&root, &st);
                continue;
            }
            if !st.healthy_confirmed {
                if st.pending_boot_attempts >= 2 {
                    if !st.blacklisted_versions.iter().any(|b| b == &act) {
                        st.blacklisted_versions.push(act.clone());
                    }
                    rollback_state_locked(&mut st);
                    let _ = save_hot_ui_state(&root, &st);
                    continue;
                }
                st.pending_boot_attempts = st.pending_boot_attempts.saturating_add(1);
                let _ = save_hot_ui_state(&root, &st);
            }
            let ver_dir = root.join(format!("v{act}"));
            let entry_path = ver_dir.join("kuku-ui-entry.json");
            let Ok(entry_raw) = fs::read_to_string(&entry_path) else {
                rollback_state_locked(&mut st);
                let _ = save_hot_ui_state(&root, &st);
                continue;
            };
            let Ok(entry) = serde_json::from_str::<UiEntryManifestFile>(&entry_raw) else {
                rollback_state_locked(&mut st);
                let _ = save_hot_ui_state(&root, &st);
                continue;
            };
            let clean_entry = entry.entry_js.trim().trim_start_matches('/').to_owned();
            if clean_entry.is_empty() || !is_safe_rel_path(&clean_entry) || !ver_dir.join(&clean_entry).is_file() {
                rollback_state_locked(&mut st);
                let _ = save_hot_ui_state(&root, &st);
                continue;
            }
            let css_files: Vec<String> = entry
                .css_files
                .into_iter()
                .map(|c| c.trim().trim_start_matches('/').to_owned())
                .filter(|c| !c.is_empty() && is_safe_rel_path(c) && ver_dir.join(c).is_file())
                .collect();

            kuku_proto::set_active_ota_ui_version(Some(act.clone()));
            let base_url = kukuota_base_url_for_version(&act);
            return HotUiBootDescriptor {
                active: true,
                version: act,
                native_version: native_ver,
                base_url,
                entry_js: clean_entry,
                css_files,
            };
        }

        kuku_proto::set_active_ota_ui_version(None);
        HotUiBootDescriptor::inactive()
    }
}

/// Called by React `<App />` once the hot UI bundle renders cleanly, disarming the anti-brick counter.
pub fn confirm_hot_ui_healthy_inner(data_dir: &Path, version: &str) {
    #[cfg(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))]
    {
        let _ = (data_dir, version);
    }

    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        let _guard = HOT_UI_LOCK.lock().ok();
        let root = data_dir.join("hot_ui");
        let state_path = root.join("state.json");
        let Ok(raw) = fs::read_to_string(&state_path) else {
            return;
        };
        let Ok(mut st) = serde_json::from_str::<HotUiPersistedState>(&raw) else {
            return;
        };
        let clean_v = version.trim().trim_start_matches(['v', 'V']);
        if st.active_version.as_deref() == Some(clean_v) {
            st.healthy_confirmed = true;
            st.pending_boot_attempts = 0;
            let _ = save_hot_ui_state(&root, &st);
            prune_unused_hot_ui_dirs(
                &root,
                st.active_version.as_deref(),
                st.previous_good_version.as_deref(),
            );
        }
    }
}

/// Immediately blacklists a broken `hot_ui` version and rolls back to the previous working UI or factory bundle.
pub fn report_hot_ui_boot_failure_inner(data_dir: &Path, version: &str, reason: &str) {
    #[cfg(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))]
    {
        let _ = (data_dir, version, reason);
    }

    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        let _guard = HOT_UI_LOCK.lock().ok();
        let root = data_dir.join("hot_ui");
        let state_path = root.join("state.json");
        let mut st = fs::read_to_string(&state_path)
            .ok()
            .and_then(|s| serde_json::from_str::<HotUiPersistedState>(&s).ok())
            .unwrap_or_default();
        let clean_v = version.trim().trim_start_matches(['v', 'V']).to_owned();
        if !clean_v.is_empty() && !st.blacklisted_versions.iter().any(|b| b == &clean_v) {
            st.blacklisted_versions.push(clean_v.clone());
        }
        if st.active_version.as_deref() == Some(clean_v.as_str()) {
            rollback_state_locked(&mut st);
        }
        let _ = save_hot_ui_state(&root, &st);
        kuku_proto::set_active_ota_ui_version(st.active_version.clone());
        kuku_proto::record_diag(
            kuku_proto::DiagLevel::Warn,
            "ota.ui_rollback",
            &format!("rolled back broken hot_ui v{clean_v}: {reason}"),
        );
    }
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn kukuota_base_url_for_version(ver: &str) -> String {
    #[cfg(any(target_os = "windows", target_os = "android"))]
    {
        format!("http://kukuota.localhost/v{ver}")
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        format!("kukuota://localhost/v{ver}")
    }
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn rollback_state_locked(st: &mut HotUiPersistedState) {
    let prev = st.previous_good_version.take();
    if let Some(p) = prev
        && !st.blacklisted_versions.iter().any(|b| b == &p)
    {
        st.active_version = Some(p);
        st.healthy_confirmed = true;
        st.pending_boot_attempts = 0;
    } else {
        st.active_version = None;
        st.healthy_confirmed = false;
        st.pending_boot_attempts = 0;
    }
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn save_hot_ui_state(root: &Path, st: &HotUiPersistedState) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("failed creating hot_ui dir: {e}"))?;
    let json = serde_json::to_vec_pretty(st).map_err(|e| e.to_string())?;
    let tmp = root.join("state.json.tmp");
    fs::write(&tmp, &json).map_err(|e| format!("failed writing hot_ui state: {e}"))?;
    fs::rename(&tmp, root.join("state.json"))
        .map_err(|e| format!("failed committing hot_ui state: {e}"))
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn is_installed_ui_dir_compatible(root: &Path, ver: &str, native_ver: &str) -> bool {
    if !kuku_proto::is_newer_semver(ver, native_ver) {
        return false;
    }
    if !kuku_proto::is_same_major_minor_patch(ver, native_ver) {
        return false;
    }
    let ver_dir = root.join(format!("v{ver}"));
    let meta_path = ver_dir.join("ota-meta.json");
    let Ok(raw) = fs::read_to_string(&meta_path) else {
        return false;
    };
    let Ok(meta) = serde_json::from_str::<InstalledUiMetaFile>(&raw) else {
        return false;
    };
    meta.required_ipc_abi == kuku_proto::KUKU_REMOTE_IPC_ABI
        && ver_dir.join("kuku-ui-entry.json").is_file()
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn prune_unused_hot_ui_dirs(root: &Path, keep_a: Option<&str>, keep_b: Option<&str>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let ka = keep_a.map(|v| format!("v{v}"));
    let kb = keep_b.map(|v| format!("v{v}"));
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with('v') {
            continue;
        }
        if ka.as_deref() == Some(name) || kb.as_deref() == Some(name) {
            continue;
        }
        let _ = fs::remove_dir_all(&p);
    }
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\\') || rel.contains(':') || rel.contains('\0') {
        return false;
    }
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
    }
    true
}

/// Serves static files from `<data_dir>/hot_ui/v<ver>/<path>` for the `kukuota` URI scheme.
#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
pub fn handle_kukuota_uri_request(
    data_dir: &Path,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    if request.method() == "OPTIONS" {
        return tauri::http::Response::builder()
            .status(204)
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
            .header("Access-Control-Allow-Headers", "*")
            .body(Vec::new())
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    let raw_path = request.uri().path().trim_start_matches('/');
    let mut parts = raw_path.splitn(2, '/');
    let ver_seg = parts.next().unwrap_or("");
    let file_rel = parts.next().unwrap_or("");
    if !ver_seg.starts_with('v')
        || ver_seg.len() < 4
        || ver_seg.contains("..")
        || !is_safe_rel_path(file_rel)
    {
        return tauri::http::Response::builder()
            .status(403)
            .header("Access-Control-Allow-Origin", "*")
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(b"forbidden path".to_vec())
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    let full_path = data_dir.join("hot_ui").join(ver_seg).join(file_rel);
    let Ok(bytes) = fs::read(&full_path) else {
        return tauri::http::Response::builder()
            .status(404)
            .header("Access-Control-Allow-Origin", "*")
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(b"not found".to_vec())
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    };

    let mime = guess_mime_type(file_rel);
    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "public, max-age=31536000, immutable")
        .body(bytes)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
fn guess_mime_type(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".js") || lower.ends_with(".mjs") {
        "text/javascript; charset=utf-8"
    } else if lower.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if lower.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".woff2") {
        "font/woff2"
    } else if lower.ends_with(".wasm") {
        "application/wasm"
    } else if lower.ends_with(".html") {
        "text/html; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

/// Pure-Rust safe `.tar.gz` extractor for `UI OTA` bundles (zero external `tar` dependency, strict
/// Zip-Slip / symlink / size bounds enforcement).
#[cfg(any(
    test,
    not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))
))]
pub fn extract_safe_ui_tar_gz(tar_gz_bytes: &[u8], dest_dir: &Path) -> Result<usize, String> {
    use std::io::Read as _;

    const MAX_TOTAL_EXTRACTED_BYTES: u64 = 48 * 1024 * 1024;
    const MAX_FILES: usize = 2048;

    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("failed creating extraction dir: {e}"))?;
    let gz = flate2::read::GzDecoder::new(tar_gz_bytes);
    let mut tar_bytes = Vec::new();
    gz.take(MAX_TOTAL_EXTRACTED_BYTES + 1024)
        .read_to_end(&mut tar_bytes)
        .map_err(|e| format!("corrupt gzip stream: {e}"))?;
    if tar_bytes.len() as u64 > MAX_TOTAL_EXTRACTED_BYTES {
        return Err("extracted UI archive exceeds 48 MiB safety ceiling".into());
    }

    let mut offset = 0usize;
    let mut extracted_files = 0usize;
    let mut gnu_long_name: Option<String> = None;

    while offset + 512 <= tar_bytes.len() {
        let header = &tar_bytes[offset..offset + 512];
        offset += 512;
        if header.iter().all(|&b| b == 0) {
            break;
        }

        let size = parse_tar_octal(&header[124..136])? as usize;
        let typeflag = header[156];
        let padded_size = (size + 511) & !511;
        if offset + size > tar_bytes.len() {
            return Err("truncated tar entry payload".into());
        }
        let payload = &tar_bytes[offset..offset + size];
        offset = (offset + padded_size).min(tar_bytes.len());

        if typeflag == b'L' {
            let raw_long = trim_tar_field(payload);
            gnu_long_name = Some(raw_long);
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            // PAX extended header — ignore metadata, next header holds actual entry
            continue;
        }

        let raw_name = if let Some(long) = gnu_long_name.take() {
            long
        } else {
            let name = trim_tar_field(&header[0..100]);
            let prefix = trim_tar_field(&header[345..500]);
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        };

        let rel = raw_name
            .trim()
            .trim_start_matches("./")
            .trim_start_matches('/')
            .trim_end_matches('/');
        if rel.is_empty() {
            continue;
        }
        for seg in rel.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\') || seg.contains(':') {
                return Err(format!("unsafe tar entry path rejected: '{raw_name}'"));
            }
        }

        match typeflag {
            b'5' => {
                std::fs::create_dir_all(dest_dir.join(rel))
                    .map_err(|e| format!("failed creating dir '{rel}': {e}"))?;
            }
            0 | b'0' => {
                extracted_files += 1;
                if extracted_files > MAX_FILES {
                    return Err("UI bundle exceeds maximum allowed file count".into());
                }
                let out_path = dest_dir.join(rel);
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("failed creating parent for '{rel}': {e}"))?;
                }
                std::fs::write(&out_path, payload)
                    .map_err(|e| format!("failed writing '{rel}': {e}"))?;
            }
            b'1' | b'2' => {
                return Err(format!("symlinks/hardlinks prohibited in UI bundle: '{raw_name}'"));
            }
            _ => {}
        }
    }

    if extracted_files == 0 {
        return Err("UI bundle tar archive contained zero files".into());
    }
    Ok(extracted_files)
}

#[cfg(any(
    test,
    not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))
))]
fn trim_tar_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

#[cfg(any(
    test,
    not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))
))]
fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    if field.first().copied() == Some(0x80) {
        // Base-256 GNU binary size extension
        let mut val: u64 = 0;
        for &b in &field[1..] {
            val = val.checked_shl(8).ok_or("tar size overflow")? | u64::from(b);
        }
        return Ok(val);
    }
    let s = trim_tar_field(field);
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(&s, 8).map_err(|e| format!("invalid tar octal size '{s}': {e}"))
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
pub async fn resolve_trusted_authority_pubkey(
    cloud_base_url: &str,
    manifest_pubkey_hex: &str,
) -> Result<String, String> {
    let clean_url = cloud_base_url.trim().to_ascii_lowercase();
    let is_loopback =
        clean_url.starts_with("http://127.0.0.1") || clean_url.starts_with("http://localhost");
    if is_loopback && cfg!(test) {
        if let Ok(fetched) = kuku_remote::CloudClient::new(cloud_base_url)
            .fetch_authority_pubkey()
            .await
        {
            let clean = fetched.trim().to_ascii_lowercase();
            if clean.len() == 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(clean);
            }
        }
        let fallback = manifest_pubkey_hex.trim().to_ascii_lowercase();
        if fallback.len() == 64 && fallback.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(fallback);
        }
        return Err("本地测试环境未返回有效的 Ed25519 签名公钥".into());
    }
    let _ = manifest_pubkey_hex;
    Ok(kuku_proto::OFFICIAL_OTA_AUTHORITY_PUBKEY_HEX.to_owned())
}

/// Downloads, verifies (Ed25519 + SHA-256 + `KUKU_REMOTE_IPC_ABI` + `kuku-ui-entry.json`),
/// atomically installs, and activates a `UI OTA` bundle.
#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
pub async fn download_and_stage_ui_bundle(
    data_dir: &Path,
    cloud_base_url: &str,
    artifact: &kuku_proto::SignedClientOtaArtifact,
    manifest_pubkey_hex: &str,
) -> Result<String, String> {
    Box::pin(download_and_stage_ui_bundle_unboxed(
        data_dir,
        cloud_base_url,
        artifact,
        manifest_pubkey_hex,
    ))
    .await
}

#[cfg(not(any(
    target_os = "ios",
    all(target_os = "android", not(feature = "role-agent"))
)))]
async fn download_and_stage_ui_bundle_unboxed(
    data_dir: &Path,
    cloud_base_url: &str,
    artifact: &kuku_proto::SignedClientOtaArtifact,
    manifest_pubkey_hex: &str,
) -> Result<String, String> {
    let allow_loop = cloud_base_url.contains("127.0.0.1") || cloud_base_url.contains("localhost");
    let pubkey_hex = resolve_trusted_authority_pubkey(cloud_base_url, manifest_pubkey_hex).await?;
    artifact.verify_with_authority_pubkey(&pubkey_hex, now_epoch_ms(), allow_loop)?;

    let native_ver = kuku_proto::native_build_version();
    if !artifact.is_ui_compatible_with_client(&native_ver, kuku_proto::KUKU_REMOTE_IPC_ABI) {
        return Err("当前前端热更新包与本地宿主版本或 IPC 接口不兼容，请执行完整版本更新".into());
    }

    let clean_ver = artifact
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    let current_disp_ver = kuku_proto::app_display_version();
    if !kuku_proto::is_newer_semver(&clean_ver, &current_disp_ver) {
        return Err(format!(
            "OTA_DOWNGRADE_BLOCKED: 拒绝安装旧版或同版本前端热更包（当前 {current_disp_ver}，目标 {clean_ver}）"
        ));
    }
    let archive_dest = data_dir
        .join("updates")
        .join(format!("ui-bundle-{clean_ver}.tar.gz"));
    let saved_archive = kuku_remote::CloudClient::download_verified_release_package(
        &artifact.download_url,
        &artifact.sha256_hex,
        &archive_dest,
    )
    .await?;

    let archive_bytes =
        fs::read(&saved_archive).map_err(|e| format!("读取前端热更包失败: {e}"))?;

    let root = data_dir.join("hot_ui");
    let staging_dir = root.join(format!(".staging-v{clean_ver}-{}", uuid::Uuid::new_v4()));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    if let Err(e) = extract_safe_ui_tar_gz(&archive_bytes, &staging_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(format!("解压前端热更包失败: {e}"));
    }

    // Validate `kuku-ui-entry.json` and referenced assets before committing
    let entry_raw = fs::read_to_string(staging_dir.join("kuku-ui-entry.json")).map_err(|_| {
        let _ = fs::remove_dir_all(&staging_dir);
        "前端热更包缺少 kuku-ui-entry.json 入口清单".to_owned()
    })?;
    let entry: UiEntryManifestFile = serde_json::from_str(&entry_raw).map_err(|e| {
        let _ = fs::remove_dir_all(&staging_dir);
        format!("解析 kuku-ui-entry.json 失败: {e}")
    })?;
    let clean_js = entry.entry_js.trim().trim_start_matches('/');
    if clean_js.is_empty() || !staging_dir.join(clean_js).is_file() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err("前端热更包入口脚本缺失".into());
    }

    let meta = InstalledUiMetaFile {
        version: clean_ver.clone(),
        baseline_semver: artifact.baseline_semver.clone(),
        required_ipc_abi: artifact.required_ipc_abi,
        installed_at_ms: now_epoch_ms(),
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
    if let Err(e) = fs::write(staging_dir.join("ota-meta.json"), meta_bytes) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(format!("写入热更元数据失败: {e}"));
    }

    let final_dir = root.join(format!("v{clean_ver}"));
    {
        let _guard = HOT_UI_LOCK.lock().ok();
        if final_dir.exists() {
            let _ = fs::remove_dir_all(&final_dir);
        }
        fs::rename(&staging_dir, &final_dir)
            .map_err(|e| format!("原子切换热更目录失败: {e}"))?;

        let mut st = fs::read_to_string(root.join("state.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<HotUiPersistedState>(&s).ok())
            .unwrap_or_default();
        st.blacklisted_versions.retain(|b| b != &clean_ver);
        if st.healthy_confirmed
            && let Some(prev_act) = st.active_version.take()
            && prev_act != clean_ver
        {
            st.previous_good_version = Some(prev_act);
        }
        st.active_version = Some(clean_ver.clone());
        st.pending_boot_attempts = 0;
        st.healthy_confirmed = false;
        save_hot_ui_state(&root, &st)?;
    }

    let _ = fs::remove_file(&saved_archive);
    kuku_proto::set_active_ota_ui_version(Some(clean_ver.clone()));
    Ok(clean_ver)
}

/// Downloads, verifies Ed25519 + SHA-256, and silently replaces the Desktop core binary / `.app`
/// bundle in-place (~2s) without launching an external NSIS/MSI/DMG installer wizard.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn download_and_apply_desktop_core_patch(
    app: &tauri::AppHandle,
    data_dir: &Path,
    cloud_base_url: &str,
    artifact: &kuku_proto::SignedClientOtaArtifact,
    manifest_pubkey_hex: &str,
) -> Result<String, String> {
    Box::pin(download_and_apply_desktop_core_patch_unboxed(
        app,
        data_dir,
        cloud_base_url,
        artifact,
        manifest_pubkey_hex,
    ))
    .await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn download_and_apply_desktop_core_patch_unboxed(
    app: &tauri::AppHandle,
    data_dir: &Path,
    cloud_base_url: &str,
    artifact: &kuku_proto::SignedClientOtaArtifact,
    manifest_pubkey_hex: &str,
) -> Result<String, String> {
    let allow_loop = cloud_base_url.contains("127.0.0.1") || cloud_base_url.contains("localhost");
    let pubkey_hex = resolve_trusted_authority_pubkey(cloud_base_url, manifest_pubkey_hex).await?;
    artifact.verify_with_authority_pubkey(&pubkey_hex, now_epoch_ms(), allow_loop)?;

    let clean_ver = artifact
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    let native_ver = kuku_proto::native_build_version();
    if !kuku_proto::is_newer_semver(&clean_ver, &native_ver) {
        return Err(format!(
            "OTA_DOWNGRADE_BLOCKED: 拒绝安装旧版或同版本核心补丁（当前 {native_ver}，目标 {clean_ver}）"
        ));
    }
    let patch_dest = data_dir
        .join("updates")
        .join(format!("core-patch-{}-{clean_ver}.pkg", artifact.platform));
    let saved_patch = kuku_remote::CloudClient::download_verified_release_package(
        &artifact.download_url,
        &artifact.sha256_hex,
        &patch_dest,
    )
    .await?;

    #[cfg(target_os = "windows")]
    {
        apply_windows_core_patch_in_place(app, data_dir, &saved_patch, &clean_ver)?;
        Ok(format!("core_restarting:{clean_ver}"))
    }

    #[cfg(target_os = "macos")]
    {
        apply_macos_core_patch_in_place(app, data_dir, &saved_patch, &clean_ver)?;
        Ok(format!("core_restarting:{clean_ver}"))
    }

    #[cfg(target_os = "linux")]
    {
        apply_linux_core_patch_in_place(app, data_dir, &saved_patch, &clean_ver)?;
        Ok(format!("core_restarting:{clean_ver}"))
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_core_patch_in_place(
    app: &tauri::AppHandle,
    data_dir: &Path,
    saved_gz_path: &Path,
    new_version: &str,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let cur_exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径: {e}"))?;
    let exe_dir = cur_exe
        .parent()
        .ok_or_else(|| "无法解析安装目录".to_owned())?;

    let gz_bytes = fs::read(saved_gz_path).map_err(|e| format!("读取核心补丁失败: {e}"))?;
    let mut new_bin = Vec::new();
    flate2::read::GzDecoder::new(&gz_bytes[..])
        .take(128 * 1024 * 1024)
        .read_to_end(&mut new_bin)
        .map_err(|e| format!("解压 Windows 核心补丁失败: {e}"))?;
    if new_bin.len() < 512 * 1024 || &new_bin[..2] != b"MZ" {
        return Err("Windows 核心补丁可执行文件头校验失败".into());
    }

    let staging_exe = exe_dir.join("kuku-remote-app.staging.exe");
    let old_exe = exe_dir.join("kuku-remote-app.old.exe");
    fs::write(&staging_exe, &new_bin)
        .map_err(|e| format!("写入更新暂存文件失败（请确认管理员权限）: {e}"))?;

    let svc_status = crate::win_service::get_windows_prelogin_status();
    if svc_status.service_running {
        let _ = std::process::Command::new("sc")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["stop", crate::win_service::WINDOWS_SERVICE_NAME])
            .output();
        std::thread::sleep(std::time::Duration::from_millis(600));
    }

    let _ = fs::remove_file(&old_exe);
    fs::rename(&cur_exe, &old_exe).map_err(|e| {
        let _ = fs::remove_file(&staging_exe);
        format!("重命名旧版程序失败: {e}")
    })?;
    if let Err(e) = fs::rename(&staging_exe, &cur_exe) {
        let _ = fs::rename(&old_exe, &cur_exe);
        return Err(format!("替换新版核心程序失败: {e}"));
    }

    if svc_status.service_installed {
        let stamp_path = PathBuf::from(crate::win_service::WINDOWS_SYSTEM_HOST_DATA_DIR)
            .join("service_stamp.json");
        let stamp = serde_json::json!({
            "version": new_version,
            "exe": cur_exe.to_string_lossy(),
        });
        if let Ok(bytes) = serde_json::to_vec(&stamp) {
            let _ = fs::write(&stamp_path, bytes);
        }
        let _ = std::process::Command::new("sc")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["start", crate::win_service::WINDOWS_SERVICE_NAME])
            .output();
    }

    let _ = fs::remove_file(saved_gz_path);
    crate::desktop_tray::mark_quitting();
    kuku_proto::mark_clean_process_exit(data_dir);
    let _ = std::process::Command::new(&cur_exe).spawn();
    app.exit(0);
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_macos_core_patch_in_place(
    app: &tauri::AppHandle,
    data_dir: &Path,
    saved_tar_gz: &Path,
    _new_version: &str,
) -> Result<(), String> {
    let cur_exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径: {e}"))?;
    // Expected layout: `/Applications/KuKu Remote.app/Contents/MacOS/kuku-remote-app`
    let app_bundle = cur_exe
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|b| b.extension().and_then(|e| e.to_str()) == Some("app"))
        .ok_or_else(|| "当前未从标准 macOS .app 包启动，请使用完整安装包升级".to_owned())?
        .to_path_buf();
    let apps_parent = app_bundle
        .parent()
        .ok_or_else(|| "无法定位 .app 父目录".to_owned())?;

    let stage_dir = apps_parent.join(format!(".kuku-remote-ota-stage-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("无法在应用程序目录创建更新暂存区: {e}"))?;

    let tar_status = std::process::Command::new("/usr/bin/tar")
        .args(["-xzf"])
        .arg(saved_tar_gz)
        .arg("-C")
        .arg(&stage_dir)
        .status()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&stage_dir);
            format!("解压 macOS 更新包失败: {e}")
        })?;
    if !tar_status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("macOS 更新包 tar 解压校验失败".into());
    }

    let staged_app = stage_dir.join("KuKu Remote.app");
    if !staged_app.is_dir() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("macOS 更新包内未找到 KuKu Remote.app".into());
    }

    // Mandatory macOS TCC & fixed code-signing verification BEFORE replacing `/Applications/KuKu Remote.app`
    let verify_out = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&staged_app)
        .output()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&stage_dir);
            format!("执行 codesign 签名校验失败: {e}")
        })?;
    if !verify_out.status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("新版 KuKu Remote.app 代码签名校验未通过，已拒绝替换以保护录屏与辅助功能权限".into());
    }
    let info_out = std::process::Command::new("/usr/bin/codesign")
        .args(["-dvvv"])
        .arg(&staged_app)
        .output()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&stage_dir);
            format!("读取新版签名标识失败: {e}")
        })?;
    let cs_meta = format!(
        "{}\n{}",
        String::from_utf8_lossy(&info_out.stdout),
        String::from_utf8_lossy(&info_out.stderr)
    );
    if !cs_meta.contains("Identifier=com.kukuvm.remote")
        || cs_meta.contains("Info.plist=not bound")
        || cs_meta.contains("linker-signed")
    {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("新版 KuKu Remote.app 签名 Identifier 不匹配，已拦截替换".into());
    }

    let backup_app = apps_parent.join(".KuKu-Remote-backup.app");
    let _ = fs::remove_dir_all(&backup_app);
    fs::rename(&app_bundle, &backup_app).map_err(|e| {
        let _ = fs::remove_dir_all(&stage_dir);
        format!("备份旧版 KuKu Remote.app 失败: {e}")
    })?;
    if let Err(e) = fs::rename(&staged_app, &app_bundle) {
        let _ = fs::rename(&backup_app, &app_bundle);
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("替换新版 KuKu Remote.app 失败: {e}"));
    }
    let _ = fs::remove_dir_all(&backup_app);
    let _ = fs::remove_dir_all(&stage_dir);
    let _ = fs::remove_file(saved_tar_gz);

    crate::desktop_tray::mark_quitting();
    kuku_proto::mark_clean_process_exit(data_dir);
    let _ = std::process::Command::new("/usr/bin/open")
        .args(["-n"])
        .arg(&app_bundle)
        .spawn();
    app.exit(0);
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_linux_core_patch_in_place(
    app: &tauri::AppHandle,
    data_dir: &Path,
    saved_gz_path: &Path,
    _new_version: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let target_bin = std::env::var("APPIMAGE")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| "无法定位当前 Linux 可执行文件".to_owned())?;
    let bin_dir = target_bin
        .parent()
        .ok_or_else(|| "无法解析可执行文件所在目录".to_owned())?;

    let gz_bytes = fs::read(saved_gz_path).map_err(|e| format!("读取 Linux 核心补丁失败: {e}"))?;
    let mut new_bin = Vec::new();
    flate2::read::GzDecoder::new(&gz_bytes[..])
        .take(128 * 1024 * 1024)
        .read_to_end(&mut new_bin)
        .map_err(|e| format!("解压 Linux 核心补丁失败: {e}"))?;
    if new_bin.len() < 64 * 1024 || &new_bin[..4] != b"\x7fELF" {
        return Err("Linux 核心补丁 ELF 文件头校验失败".into());
    }

    let staging = bin_dir.join(format!(".kuku-remote-stage-{}", uuid::Uuid::new_v4()));
    fs::write(&staging, &new_bin).map_err(|e| {
        format!("当前安装目录无写入权限（如通过 root .deb 安装），请使用完整 .deb 包升级: {e}")
    })?;
    if let Ok(meta) = fs::metadata(&staging) {
        let mut perms = meta.permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(&staging, perms);
    }
    if let Err(e) = fs::rename(&staging, &target_bin) {
        let _ = fs::remove_file(&staging);
        return Err(format!("原子替换 Linux 二进制失败: {e}"));
    }
    let _ = fs::remove_file(saved_gz_path);

    crate::desktop_tray::mark_quitting();
    kuku_proto::mark_clean_process_exit(data_dir);
    let _ = std::process::Command::new(&target_bin).spawn();
    app.exit(0);
    Ok(())
}

/// Quietly checks for a compatible minor `UI OTA` bundle shortly after launch and pre-stages it
/// on disk so subsequent opens (or an idle user reload) apply in `<100ms` without blocking startup.
pub fn spawn_background_ui_ota_prefetch(
    data_dir: std::path::PathBuf,
    cloud_base_url: String,
    platform_slot: &'static str,
) {
    #[cfg(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    ))]
    {
        let _ = (data_dir, cloud_base_url, platform_slot);
    }

    #[cfg(not(any(
        target_os = "ios",
        all(target_os = "android", not(feature = "role-agent"))
    )))]
    {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let native_ver = kuku_proto::native_build_version();
            let effective_ver = kuku_proto::app_display_version();
            let Ok(info) = kuku_remote::CloudClient::new(&cloud_base_url)
                .check_smart_app_update(
                    "kuku-remote",
                    platform_slot,
                    &native_ver,
                    &effective_ver,
                    kuku_proto::KUKU_REMOTE_IPC_ABI,
                    true,
                )
                .await
            else {
                return;
            };
            if info.update_mode == "ui_hot"
                && let Some(ref bundle) = info.ota_ui_bundle
            {
                let _ = download_and_stage_ui_bundle(
                    &data_dir,
                    &cloud_base_url,
                    bundle,
                    &info.authority_pubkey_hex,
                )
                .await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_minimal_tar_gz(entries: &[(&str, u8, &[u8])]) -> Vec<u8> {
        let mut raw_tar = Vec::new();
        for &(name, typeflag, data) in entries {
            let mut hdr = [0u8; 512];
            let nb = name.as_bytes();
            hdr[..nb.len()].copy_from_slice(nb);
            hdr[100..107].copy_from_slice(b"0000644");
            let size_oct = format!("{:011o}", data.len());
            hdr[124..135].copy_from_slice(size_oct.as_bytes());
            hdr[148..156].fill(b' ');
            hdr[156] = typeflag;
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[263..265].copy_from_slice(b"00");
            let csum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
            let csum_oct = format!("{csum:06o}\0 ");
            hdr[148..156].copy_from_slice(csum_oct.as_bytes());
            raw_tar.extend_from_slice(&hdr);
            raw_tar.extend_from_slice(data);
            let rem = data.len() % 512;
            if rem != 0 {
                raw_tar.resize(raw_tar.len() + (512 - rem), 0);
            }
        }
        raw_tar.resize(raw_tar.len() + 1024, 0);
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&raw_tar).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn safe_ui_tar_gz_extracts_valid_files_and_blocks_traversal_or_symlinks() {
        let tmp = std::env::temp_dir().join(format!("kuku-ui-tar-test-{}", uuid::Uuid::new_v4()));
        let good = build_minimal_tar_gz(&[
            (
                "kuku-ui-entry.json",
                b'0',
                br#"{"entryJs":"assets/main.js","cssFiles":["assets/main.css"]}"#,
            ),
            ("assets/main.js", b'0', b"console.log('ok');"),
            ("assets/main.css", b'0', b"body{margin:0}"),
        ]);
        let count = extract_safe_ui_tar_gz(&good, &tmp).expect("valid UI bundle should extract");
        assert_eq!(count, 3);
        assert!(tmp.join("kuku-ui-entry.json").is_file());
        assert!(tmp.join("assets/main.js").is_file());

        let traversal = build_minimal_tar_gz(&[("../escape.js", b'0', b"bad")]);
        assert!(extract_safe_ui_tar_gz(&traversal, &tmp).is_err());

        let symlink = build_minimal_tar_gz(&[("assets/link.js", b'2', b"")]);
        assert!(extract_safe_ui_tar_gz(&symlink, &tmp).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn split_ota_gate_matches_store_and_platform_rules() {
        if cfg!(target_os = "ios")
            || cfg!(all(target_os = "android", not(feature = "role-agent")))
        {
            assert!(!is_split_ota_allowed());
        } else {
            assert!(is_split_ota_allowed());
        }
        let pinned = kuku_proto::OFFICIAL_OTA_AUTHORITY_PUBKEY_HEX;
        assert_eq!(pinned.len(), 64);
        assert!(pinned.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }
}
