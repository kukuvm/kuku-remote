#!/usr/bin/env bash
set -euo pipefail

# Strict macOS CI code-signing certificate importer for ephemeral GitHub Actions runners.
# Imports `KUKU_MACOS_CODESIGN_P12_B64` into an isolated temporary keychain and HARD-ASSERTS
# the pinned SHA-256 certificate fingerprint (`8D:DD:47:04:...`).
# NEVER generates a random replacement certificate or falls back to ad-hoc `-` signing!

EXPECTED_SHA256="8DDD470462C78252FF43428AD351A47CE096A5F0525EB7C968C7F4117354B8E1"
CERT_CN="KuKu Local Code Signing"

if [[ -z "${KUKU_MACOS_CODESIGN_P12_B64:-}" ]]; then
  echo "ERROR: KUKU_MACOS_CODESIGN_P12_B64 secret is missing! Refusing to generate a random macOS signing certificate." >&2
  exit 1
fi
if [[ -z "${KUKU_MACOS_CODESIGN_PASS:-}" ]]; then
  echo "ERROR: KUKU_MACOS_CODESIGN_PASS secret is missing!" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d "${RUNNER_TEMP:-/tmp}/kuku-ci-sign.XXXXXX")"
chmod 700 "$WORK_DIR"
P12_FILE="$WORK_DIR/cert.p12"
KC_PATH="$WORK_DIR/kuku-ci-signing.keychain-db"
KC_PASS="$(openssl rand -hex 20)"

printf "%s" "$KUKU_MACOS_CODESIGN_P12_B64" | tr -d '[:space:]' | base64 --decode > "$P12_FILE"
chmod 600 "$P12_FILE"

security create-keychain -p "$KC_PASS" "$KC_PATH"
security set-keychain-settings -lut 21600 "$KC_PATH"
security unlock-keychain -p "$KC_PASS" "$KC_PATH"

EXISTING_KCS=()
while IFS= read -r line; do
  cleaned="$(echo "$line" | sed -E 's/^[[:space:]]*"//; s/"[[:space:]]*$//')"
  [[ -n "$cleaned" ]] && EXISTING_KCS+=("$cleaned")
done < <(security list-keychains -d user)
security list-keychains -d user -s "$KC_PATH" "${EXISTING_KCS[@]}"

security import "$P12_FILE" \
  -k "$KC_PATH" \
  -P "$KUKU_MACOS_CODESIGN_PASS" \
  -f pkcs12 \
  -T /usr/bin/codesign \
  -T /usr/bin/security >/dev/null

security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PASS" "$KC_PATH" >/dev/null
rm -f "$P12_FILE"

ACTUAL_SHA256="$(
  security find-certificate -c "$CERT_CN" -Z "$KC_PATH" 2>/dev/null \
    | awk '/SHA-256 hash:/ {print toupper($3); exit}'
)"

if [[ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]]; then
  echo "ERROR: Imported macOS certificate SHA-256 mismatch!" >&2
  echo "  Expected: $EXPECTED_SHA256" >&2
  echo "  Actual  : ${ACTUAL_SHA256:-<none>}" >&2
  security delete-keychain "$KC_PATH" >/dev/null 2>&1 || true
  rm -rf "$WORK_DIR"
  exit 1
fi

# Note: omit `-v` because self-signed pinned certificates are not rooted in Apple's CA store
# on ephemeral CI runners (`CSSMERR_TP_NOT_TRUSTED`), while `codesign --sign <SHA1>` signs cleanly.
IDENTITY_HASH="$(
  security find-identity -p codesigning "$KC_PATH" \
    | awk -v cn="$CERT_CN" '$0 ~ cn {print $2; exit}'
)"

if [[ -z "$IDENTITY_HASH" ]]; then
  echo "ERROR: Valid codesigning identity '$CERT_CN' not found in temporary keychain!" >&2
  security delete-keychain "$KC_PATH" >/dev/null 2>&1 || true
  rm -rf "$WORK_DIR"
  exit 1
fi

if [[ -n "${GITHUB_ENV:-}" ]]; then
  echo "APPLE_SIGNING_IDENTITY=$IDENTITY_HASH" >> "$GITHUB_ENV"
  echo "KUKU_CI_TEMP_KEYCHAIN=$KC_PATH" >> "$GITHUB_ENV"
  echo "KUKU_CI_TEMP_SIGN_DIR=$WORK_DIR" >> "$GITHUB_ENV"
fi

echo "$IDENTITY_HASH"
