#!/usr/bin/env bash
set -euo pipefail

# KuKu Remote — HarmonyOS NEXT (`aarch64-unknown-linux-ohos`) Build & Packaging Script
# Enforces `CONTRIBUTING.md` & `docs/12-HARMONYOS-REMOTE-ARCHITECTURE.md` rules:
#   1. Fixed persistent release signing (`~/.kukuvm/signing/kuku-ohos-release.*`) — NEVER random signing.
#   2. Pure Rust cross-compilation of `kuku-remote-ohos` (`libkuku_remote_ohos.so`) via OpenHarmony LLVM.
#   3. Shared React 19 Vite bundle copied into `kuku-remote/ohos/entry/src/main/resources/rawfile/`.

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OHOS_DIR="$REPO_ROOT/kuku-remote/ohos"
RAWFILE_DIR="$OHOS_DIR/entry/src/main/resources/rawfile"
JNI_ARM64_DIR="$OHOS_DIR/entry/libs/arm64-v8a"
TARGET_TRIPLE="${OHOS_RUST_TARGET:-aarch64-unknown-linux-ohos}"

# 1. Resolve OpenHarmony Native SDK (`OHOS_NDK_HOME` or DevEco Studio bundled SDK)
if [[ -z "${OHOS_NDK_HOME:-}" ]]; then
  for candidate in \
    "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native" \
    "$HOME/Library/OpenHarmony/Sdk/native" \
    "$HOME/Library/Huawei/Sdk/openharmony/native"; do
    if [[ -x "$candidate/llvm/bin/clang" ]]; then
      export OHOS_NDK_HOME="$candidate"
      break
    fi
  done
fi

if [[ -z "${OHOS_NDK_HOME:-}" || ! -x "$OHOS_NDK_HOME/llvm/bin/clang" ]]; then
  echo "ERROR: OpenHarmony Native NDK not found." >&2
  echo "Install DevEco Studio (HarmonyOS NEXT SDK) or set OHOS_NDK_HOME=/path/to/openharmony/native" >&2
  exit 2
fi

# 2. Enforce fixed HarmonyOS signing material when assembling signed release HAP/APP
SIGN_DIR="${KUKU_SIGNING_DIR:-$HOME/.kukuvm/signing}"
export KUKU_OHOS_KEYSTORE_FILE="${KUKU_OHOS_KEYSTORE_FILE:-$SIGN_DIR/kuku-ohos-release.p12}"
export KUKU_OHOS_CERT_FILE="${KUKU_OHOS_CERT_FILE:-$SIGN_DIR/kuku-ohos-release.cer}"
export KUKU_OHOS_PROFILE_FILE="${KUKU_OHOS_PROFILE_FILE:-$SIGN_DIR/kuku-ohos-release.p7b}"

if [[ "${1:-}" == "--signed" ]]; then
  for f in "$KUKU_OHOS_KEYSTORE_FILE" "$KUKU_OHOS_CERT_FILE" "$KUKU_OHOS_PROFILE_FILE"; do
    if [[ ! -f "$f" ]]; then
      echo "ERROR: Missing fixed HarmonyOS signing file: $f" >&2
      echo "Refusing to generate temporary/random certificates per CONTRIBUTING.md rule #2." >&2
      exit 3
    fi
  done
fi

# 3. Build shared React 19 frontend and sync into ArkWeb `rawfile/`
echo "==> [1/3] Building shared kuku-remote React 19 bundle..."
pnpm --dir "$REPO_ROOT/kuku-remote" run i18n:check
pnpm --dir "$REPO_ROOT/kuku-remote" run build
rm -rf "$RAWFILE_DIR"
mkdir -p "$RAWFILE_DIR"
cp -R "$REPO_ROOT/kuku-remote/dist/"* "$RAWFILE_DIR/"

# 4. Cross-compile `kuku-remote-ohos` (`libkuku_remote_ohos.so`) via OpenHarmony LLVM
echo "==> [2/3] Cross-compiling kuku-remote-ohos for $TARGET_TRIPLE..."
CLANG_WRAPPER="$(mktemp -t kuku-ohos-clang.XXXXXX)"
trap 'rm -f "$CLANG_WRAPPER"' EXIT
cat > "$CLANG_WRAPPER" <<EOF
#!/bin/sh
exec "$OHOS_NDK_HOME/llvm/bin/clang" \\
  --target=aarch64-linux-ohos \\
  --sysroot="$OHOS_NDK_HOME/sysroot" \\
  -D__MUSL__ \\
  "\$@"
EOF
chmod +x "$CLANG_WRAPPER"

export CC_aarch64_unknown_linux_ohos="$CLANG_WRAPPER"
export AR_aarch64_unknown_linux_ohos="$OHOS_NDK_HOME/llvm/bin/llvm-ar"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$CLANG_WRAPPER"
export RUSTFLAGS="${RUSTFLAGS:-} -L native=$OHOS_NDK_HOME/sysroot/usr/lib/aarch64-linux-ohos"

cargo build --release --locked -p kuku-remote-ohos --target "$TARGET_TRIPLE"

mkdir -p "$JNI_ARM64_DIR"
TARGET_ROOT="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
cp "$TARGET_ROOT/$TARGET_TRIPLE/release/libkuku_remote_ohos.so" "$JNI_ARM64_DIR/libkuku_remote_ohos.so"
"$OHOS_NDK_HOME/llvm/bin/llvm-strip" --strip-unneeded "$JNI_ARM64_DIR/libkuku_remote_ohos.so" || true

# 5. Invoke hvigorw if DevEco command-line tools are available
echo "==> [3/3] Checking hvigorw packaging..."
if command -v hvigorw >/dev/null 2>&1; then
  (cd "$OHOS_DIR" && hvigorw assembleHap --mode module -p product=default --no-daemon)
  echo "Done: HarmonyOS HAP built under $OHOS_DIR/entry/build/"
else
  echo "Native library & rawfile staged at $OHOS_DIR."
  echo "Open $OHOS_DIR in DevEco Studio or add hvigorw to PATH to assemble the final .hap/.app."
fi
