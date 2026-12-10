#!/usr/bin/env bash
set -euo pipefail

# Public verification helper for official KuKu Remote releases.
# Verifies pinned Android / macOS signing certificate SHA-256 fingerprints and
# optional GitHub Actions Artifact Attestations (`gh attestation verify`).

ANDROID_EXPECTED="38:82:B7:49:29:A4:7B:1F:D5:AB:E2:14:FC:EF:97:C9:83:16:50:57:6B:09:66:AC:C5:16:5E:1F:1E:BA:20:4C"
ANDROID_EXPECTED_HEX="3882B74929A47B1FD5ABE214FCEF97C9831650576B0966ACC5165E1F1EBA204C"
MACOS_EXPECTED="8D:DD:47:04:62:C7:82:52:FF:43:42:8A:D3:51:A4:7C:E0:96:A5:F0:52:5E:B7:C9:68:C7:F4:11:73:54:B8:E1"
MACOS_EXPECTED_HEX="8DDD470462C78252FF43428AD351A47CE096A5F0525EB7C968C7F4117354B8E1"

TARGET="${1:-}"
if [[ -z "$TARGET" || ! -e "$TARGET" ]]; then
  echo "Usage: $0 <path-to-official-.apk|.app|.dmg|installer>" >&2
  exit 1
fi

verify_macos_app_bundle() {
  local app_path="$1"
  codesign --verify --deep --strict --verbose=2 "$app_path"
  local cs_info
  cs_info="$(codesign -dvvv "$app_path" 2>&1)"
  if ! grep -q "Identifier=com.kukuvm.remote" <<<"$cs_info"; then
    echo "FAIL: macOS bundle Identifier mismatch (expected Identifier=com.kukuvm.remote)!" >&2
    echo "$cs_info" >&2
    exit 1
  fi

  local tmp_dir
  tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/kuku-verify-cert.XXXXXX")"
  (
    cd "$tmp_dir"
    codesign -d --extract-certificates=cert "$app_path" >/dev/null 2>&1
  )
  if [[ ! -s "$tmp_dir/cert0" ]]; then
    rm -rf "$tmp_dir"
    echo "FAIL: Could not extract leaf signing certificate from $app_path (unsigned or ad-hoc signed)!" >&2
    exit 1
  fi
  local actual_hex
  actual_hex="$(shasum -a 256 "$tmp_dir/cert0" | awk '{print toupper($1)}')"
  rm -rf "$tmp_dir"

  if [[ "$actual_hex" != "$MACOS_EXPECTED_HEX" ]]; then
    echo "FAIL: macOS certificate SHA-256 does NOT match official KuKu identity!" >&2
    echo "  Expected: $MACOS_EXPECTED_HEX ($MACOS_EXPECTED)" >&2
    echo "  Actual  : $actual_hex" >&2
    exit 1
  fi
  echo "OK: Official macOS .app signature & pinned certificate verified ($MACOS_EXPECTED)."
}

if command -v gh >/dev/null 2>&1 && [[ -f "$TARGET" ]]; then
  echo "==> Checking GitHub Build Provenance Attestation (kukuvm/kuku-remote)..."
  gh attestation verify "$TARGET" --repo kukuvm/kuku-remote || echo "WARN: gh attestation check skipped or offline."
fi

case "$TARGET" in
  *.apk)
    if command -v apksigner >/dev/null 2>&1; then
      OUT="$(apksigner verify --print-certs "$TARGET")"
      echo "$OUT"
      if ! echo "$OUT" | tr -d ':' | grep -qi "$ANDROID_EXPECTED_HEX"; then
        echo "FAIL: APK certificate SHA-256 does NOT match official KuKu identity ($ANDROID_EXPECTED)!" >&2
        exit 1
      fi
      echo "OK: Official Android APK signature verified ($ANDROID_EXPECTED)."
    else
      echo "ERROR: 'apksigner' (Android Build-Tools) is required to verify APK certificates." >&2
      exit 1
    fi
    ;;
  *.app)
    verify_macos_app_bundle "$TARGET"
    ;;
  *.dmg)
    hdiutil verify "$TARGET"
    MNT_DIR="$(mktemp -d "/tmp/kuku-verify-dmg.XXXXXX")"
    cleanup_dmg() {
      hdiutil detach "$MNT_DIR" -force >/dev/null 2>&1 || true
      rmdir "$MNT_DIR" 2>/dev/null || true
    }
    trap cleanup_dmg EXIT
    hdiutil attach -readonly -nobrowse -mountpoint "$MNT_DIR" "$TARGET" >/dev/null
    if [[ ! -d "$MNT_DIR/KuKu Remote.app" ]]; then
      echo "FAIL: 'KuKu Remote.app' not found inside $TARGET!" >&2
      exit 1
    fi
    verify_macos_app_bundle "$MNT_DIR/KuKu Remote.app"
    echo "OK: Official macOS .dmg checksum & inner app certificate verified."
    ;;
  *)
    if command -v shasum >/dev/null 2>&1; then
      shasum -a 256 "$TARGET"
    elif command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$TARGET"
    fi
    ;;
esac
