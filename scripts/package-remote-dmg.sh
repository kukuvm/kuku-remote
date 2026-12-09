#!/usr/bin/env bash
set -euo pipefail

# Packages a strictly bundle-signed KuKu Remote.app into a clean macOS .dmg:
#   - Enforces bundle Identifier=com.kukuvm.remote and Info.plist binding so macOS TCC
#     (Accessibility + Screen Recording) recognizes the app both immediately and across restarts.
#
# Usage:
#   scripts/package-remote-dmg.sh [app_path] [output_dmg_path]

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET_ROOT="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
APP_VERSION="${KUKU_APP_VERSION:-$(tr -d '[:space:]' < "$REPO_ROOT/VERSION" 2>/dev/null || echo '0.1.0')}"
APP_PATH="${1:-$TARGET_ROOT/release/bundle/macos/KuKu Remote.app}"
OUT_DMG="${2:-$TARGET_ROOT/release/bundle/dmg/KuKu-Remote-${APP_VERSION}-arm64.dmg}"
if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  SIGN_IDENTITY="$APPLE_SIGNING_IDENTITY"
elif [[ -f "$REPO_ROOT/scripts/ensure-macos-codesign-cert.sh" ]]; then
  SIGN_IDENTITY="$(bash "$REPO_ROOT/scripts/ensure-macos-codesign-cert.sh")"
else
  SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | awk '/"/{print $2; exit}')"
  if [[ -z "$SIGN_IDENTITY" || "$SIGN_IDENTITY" == "-" ]]; then
    echo "ERROR: APPLE_SIGNING_IDENTITY is required (ad-hoc '-' signing is forbidden because it breaks macOS TCC permissions)." >&2
    echo "       Export APPLE_SIGNING_IDENTITY='<Your Code Signing Identity SHA-1 or Common Name>' and retry." >&2
    exit 1
  fi
fi

BUNDLE_ID="com.kukuvm.remote"
if [[ "${KUKU_COMMUNITY_BUILD:-0}" == "1" ]] || { [[ "${KUKU_OFFICIAL_RELEASE:-0}" != "1" ]] && [[ ! -d "$REPO_ROOT/kuku-remote/oss-overlay" ]]; }; then
  BUNDLE_ID="${KUKU_MACOS_BUNDLE_ID:-com.kukuvm.remote}"
fi

if [[ ! -d "$APP_PATH" ]]; then
  echo "ERROR: App bundle not found at $APP_PATH" >&2
  exit 1
fi

if [[ "${KUKU_SKIP_APP_RESIGN:-0}" != "1" ]]; then
  bash "$REPO_ROOT/scripts/bundle-macos-kuku-mux.sh" "$APP_PATH"

  echo "==> Signing KuKu Remote.app with Identifier=${BUNDLE_ID} (identity: $SIGN_IDENTITY)..."
  find "$APP_PATH" \( -name '._*' -o -name '.DS_Store' \) -delete 2>/dev/null || true
  codesign --force --deep --sign "$SIGN_IDENTITY" --identifier "$BUNDLE_ID" "$APP_PATH"
  codesign --verify --deep --strict --verbose=2 "$APP_PATH"
else
  echo "==> Reusing pre-bundled & verified KuKu Remote.app signature (KUKU_SKIP_APP_RESIGN=1)..."
fi

CS_INFO="$(codesign -dvvv "$APP_PATH" 2>&1)"
if ! grep -q "Identifier=${BUNDLE_ID}" <<<"$CS_INFO"; then
  echo "ERROR: KuKu Remote.app signature Identifier mismatch!" >&2
  echo "$CS_INFO" >&2
  exit 1
fi
if grep -q "Info.plist=not bound" <<<"$CS_INFO"; then
  echo "ERROR: KuKu Remote.app Info.plist is not bound to code signature!" >&2
  echo "$CS_INFO" >&2
  exit 1
fi
if grep -q "linker-signed" <<<"$CS_INFO"; then
  echo "ERROR: KuKu Remote.app still carries raw linker-signed flag!" >&2
  echo "$CS_INFO" >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT_DMG")"
STAGE_DIR="$(mktemp -d "$(dirname "$OUT_DMG")/.kuku-remote-dmg-stage.XXXXXX")"
VERIFY_MNT=""
cleanup() {
  if [[ -n "$VERIFY_MNT" ]] && mount | grep -q "$VERIFY_MNT"; then
    hdiutil detach "$VERIFY_MNT" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$STAGE_DIR" ${VERIFY_MNT:+"$VERIFY_MNT"}
}
trap cleanup EXIT

export COPYFILE_DISABLE=1
rsync -aS --exclude='._*' --exclude='.DS_Store' "$APP_PATH/" "$STAGE_DIR/KuKu Remote.app/"
find "$STAGE_DIR/KuKu Remote.app" \( -name '._*' -o -name '.DS_Store' \) -delete 2>/dev/null || true
ln -s /Applications "$STAGE_DIR/Applications"

rm -f "$OUT_DMG"
hdiutil create \
  -volname "KuKu Remote" \
  -srcfolder "$STAGE_DIR" \
  -fs HFS+ \
  -format UDZO \
  -imagekey zlib-level=6 \
  -ov "$OUT_DMG" >/dev/null

hdiutil verify "$OUT_DMG"

# Mountpoints must live under /tmp (macOS refuses hdiutil -mountpoint on external removable volumes)
VERIFY_MNT="$(mktemp -d "/tmp/kuku-remote-dmg-verify.XXXXXX")"
hdiutil attach -readonly -nobrowse -mountpoint "$VERIFY_MNT" "$OUT_DMG" >/dev/null
if [[ "${KUKU_SKIP_APP_RESIGN:-0}" == "1" ]]; then
  codesign --verify --strict "$VERIFY_MNT/KuKu Remote.app"
else
  codesign --verify --deep --strict --verbose=2 "$VERIFY_MNT/KuKu Remote.app"
fi
MNT_CS_INFO="$(codesign -dvvv "$VERIFY_MNT/KuKu Remote.app" 2>&1)"
grep -q "Identifier=${BUNDLE_ID}" <<<"$MNT_CS_INFO"
! grep -q "Info.plist=not bound" <<<"$MNT_CS_INFO"
hdiutil detach "$VERIFY_MNT" >/dev/null 2>&1 || hdiutil detach "$VERIFY_MNT" -force >/dev/null 2>&1 || true
rmdir "$VERIFY_MNT" 2>/dev/null || true
VERIFY_MNT=""

ls -lh "$OUT_DMG"
