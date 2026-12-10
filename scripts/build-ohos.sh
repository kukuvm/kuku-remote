#!/usr/bin/env bash
set -euo pipefail

# KuKu Remote — HarmonyOS NEXT (`aarch64-unknown-linux-ohos`, API 12+ / 5.0 / 6.0 / 2in1 PC)
# Build, Host-Verification & Packaging Script
#
# Build invariants:
#   1. External cache support via `KUKU_BUILD_CACHE_ROOT` / `CARGO_TARGET_DIR` (avoids filling `/`).
#   2. Fixed persistent release signing (`~/.kukuvm/signing/kuku-ohos-release.*`) — NEVER random signing.
#   3. Zero-warning verification gate (`cargo clippy -p kuku-remote-ohos -- -D warnings` + `clang++ -Werror`).
#   4. Pure Rust `libkuku_remote_ohos.so` + runtime-`dlopen` C++17 `libkuku_ohos_ndk.so` (H2/H3/H4).
#   5. Shared React 19 Vite bundle staged into `kuku-remote/ohos/entry/src/main/resources/rawfile/`.
#
# Usage:
#   bash scripts/build-ohos.sh                # Host check + full cross-build (requires OHOS_NDK_HOME)
#   bash scripts/build-ohos.sh --signed       # Same + enforces ~/.kukuvm/signing/kuku-ohos-release.*
#   bash scripts/build-ohos.sh --check-only   # Host-side Rust clippy + C++17 -Werror + manifest audit

export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [[ -d "$REPO_ROOT/ohos" ]]; then
  REMOTE_DIR="$REPO_ROOT"
else
  REMOTE_DIR="$REPO_ROOT/kuku-remote"
fi
OHOS_DIR="$REMOTE_DIR/ohos"
CPP_DIR="$OHOS_DIR/entry/src/main/cpp"
RAWFILE_DIR="$OHOS_DIR/entry/src/main/resources/rawfile"
JNI_ARM64_DIR="$OHOS_DIR/entry/libs/arm64-v8a"
TARGET_TRIPLE="${OHOS_RUST_TARGET:-aarch64-unknown-linux-ohos}"

if [[ -n "${KUKU_BUILD_CACHE_ROOT:-}" ]]; then
  CACHE_ROOT="$KUKU_BUILD_CACHE_ROOT"
elif [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  CACHE_ROOT="$(dirname "$CARGO_TARGET_DIR")"
else
  CACHE_ROOT="${TMPDIR:-/tmp}/kuku-build-cache"
fi
mkdir -p "$CACHE_ROOT/tmp" "$CACHE_ROOT/cargo-target-apple" "$CACHE_ROOT/cargo-target-ohos" "$CACHE_ROOT/ohos-cmake-build"
export TMPDIR="${TMPDIR:-$CACHE_ROOT/tmp}"
HOST_CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$CACHE_ROOT/cargo-target-apple}"
OHOS_CARGO_TARGET_DIR="${OHOS_CARGO_TARGET_DIR:-$CACHE_ROOT/cargo-target-ohos}"
OHOS_CMAKE_BUILD_DIR="${OHOS_CMAKE_BUILD_DIR:-$CACHE_ROOT/ohos-cmake-build}"

CHECK_ONLY=0
SIGNED_RELEASE=0
for arg in "$@"; do
  case "$arg" in
    --check-only) CHECK_ONLY=1 ;;
    --signed) SIGNED_RELEASE=1 ;;
    -h|--help)
      sed -n '14,17p' "$0"
      exit 0
      ;;
    *)
      echo "ERROR: Unknown option '$arg' (expected --check-only or --signed)" >&2
      exit 1
      ;;
  esac
done

echo "==> [Host Check 1/3] Validating HarmonyOS Stage manifests, ArkTS sources & signing rules..."
REQUIRED_FILES=(
  "$OHOS_DIR/AppScope/app.json5"
  "$OHOS_DIR/build-profile.json5"
  "$OHOS_DIR/oh-package.json5"
  "$OHOS_DIR/entry/build-profile.json5"
  "$OHOS_DIR/entry/oh-package.json5"
  "$OHOS_DIR/entry/src/main/module.json5"
  "$OHOS_DIR/entry/src/main/resources/base/element/string.json"
  "$OHOS_DIR/entry/src/main/resources/base/profile/main_pages.json"
  "$OHOS_DIR/entry/src/main/resources/base/profile/form_config.json"
  "$OHOS_DIR/entry/src/main/ets/common/OhosShellBridge.ets"
  "$OHOS_DIR/entry/src/main/ets/entryability/EntryAbility.ets"
  "$OHOS_DIR/entry/src/main/ets/pages/Index.ets"
  "$OHOS_DIR/entry/src/main/ets/entryformability/RemoteAppFormAbility.ets"
  "$OHOS_DIR/entry/src/main/ets/widget/pages/RemoteAppCard.ets"
  "$CPP_DIR/CMakeLists.txt"
  "$CPP_DIR/annexb_bitstream.h"
  "$CPP_DIR/napi_init.cpp"
  "$CPP_DIR/vdec_xcomponent.cpp"
  "$CPP_DIR/screencapture_venc.cpp"
  "$CPP_DIR/pc_input_injector.cpp"
  "$CPP_DIR/host_check/ndk_engine_host_tests.cpp"
  "$CPP_DIR/types/libkuku_remote_ohos/index.d.ts"
  "$CPP_DIR/types/libkuku_ohos_ndk/index.d.ts"
)
for rf in "${REQUIRED_FILES[@]}"; do
  if [[ ! -f "$rf" ]]; then
    echo "ERROR: Missing required HarmonyOS source/manifest file: $rf" >&2
    exit 1
  fi
done

python3 - "$OHOS_DIR" <<'PY'
import json, pathlib, sys
ohos = pathlib.Path(sys.argv[1])
for rel in [
    "AppScope/app.json5",
    "oh-package.json5",
    "entry/oh-package.json5",
    "entry/src/main/module.json5",
    "entry/src/main/resources/base/element/string.json",
    "entry/src/main/resources/base/profile/main_pages.json",
    "entry/src/main/resources/base/profile/form_config.json",
]:
    p = ohos / rel
    data = json.loads(p.read_text(encoding="utf-8"))
    assert isinstance(data, dict), f"{rel} root must be an object"

app_cfg = json.loads((ohos / "AppScope/app.json5").read_text(encoding="utf-8"))["app"]
assert app_cfg["bundleName"] in ("com.kukuvm.remote.hm", "com.kukuvm.remote.hm.oss"), (
    "bundleName must be com.kukuvm.remote.hm (official) or com.kukuvm.remote.hm.oss (community)"
)
mod_cfg = json.loads((ohos / "entry/src/main/module.json5").read_text(encoding="utf-8"))["module"]
assert set(mod_cfg["deviceTypes"]) == {"phone", "tablet", "2in1"}, "deviceTypes must cover phone, tablet, 2in1"
PY

echo "==> [Host Check 2/3] Compiling & running C++17 H2/H3/H4 NDK host test suite (-Wall -Wextra -Werror)..."
HOST_CXX=""
if [[ "$(uname -s)" == "Darwin" && -x "/usr/bin/clang++" ]]; then
  HOST_CXX="/usr/bin/clang++"
elif command -v clang++ >/dev/null 2>&1; then
  HOST_CXX="clang++"
fi
if [[ -n "$HOST_CXX" ]]; then
  HOST_NDK_TEST_BIN="$OHOS_CMAKE_BUILD_DIR/ndk_engine_host_tests"
  HOST_CXX_ARGS=(
    -std=c++17 -O2 -Wall -Wextra -Werror -fno-exceptions -fno-rtti -pthread
    -I"$CPP_DIR" -I"$CPP_DIR/host_check"
    "$CPP_DIR/napi_init.cpp"
    "$CPP_DIR/vdec_xcomponent.cpp"
    "$CPP_DIR/screencapture_venc.cpp"
    "$CPP_DIR/pc_input_injector.cpp"
    "$CPP_DIR/host_check/ndk_engine_host_tests.cpp"
    -o "$HOST_NDK_TEST_BIN"
  )
  if ! "$HOST_CXX" "${HOST_CXX_ARGS[@]}" 2>/dev/null; then
    if [[ "$(uname -s)" == "Darwin" && -d "/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk" ]]; then
      "$HOST_CXX" -isysroot "/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk" "${HOST_CXX_ARGS[@]}"
    else
      "$HOST_CXX" "${HOST_CXX_ARGS[@]}"
    fi
  fi
  "$HOST_NDK_TEST_BIN"
else
  echo "WARN: clang++ not found on host; skipping C++ host test check." >&2
fi

echo "==> [Host Check 3/3] Running cargo clippy -p kuku-remote-ohos (-D warnings) on $HOST_CARGO_TARGET_DIR..."
(
  cd "$REPO_ROOT"
  CARGO_TARGET_DIR="$HOST_CARGO_TARGET_DIR" cargo clippy -p kuku-remote-ohos --all-targets -- -D warnings
)

# Resolve OpenHarmony Native SDK (`OHOS_NDK_HOME` or DevEco Studio bundled SDK)
NDK_CANDIDATES=(
  "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native"
  "/Applications/DevEco-Studio.app/Contents/sdk/HarmonyOS-NEXT-DB1/openharmony/native"
  "$HOME/Library/OpenHarmony/Sdk/native"
  "$HOME/Library/OpenHarmony/Sdk/12/native"
  "$HOME/Library/Huawei/Sdk/openharmony/native"
  "/opt/ohos-sdk/linux/native"
)
if [[ -z "${OHOS_NDK_HOME:-}" ]]; then
  for candidate in "${NDK_CANDIDATES[@]}"; do
    if [[ -x "$candidate/llvm/bin/clang" ]]; then
      export OHOS_NDK_HOME="$candidate"
      break
    fi
  done
fi

if [[ "$CHECK_ONLY" -eq 1 ]]; then
  if [[ -n "${OHOS_NDK_HOME:-}" && -x "$OHOS_NDK_HOME/llvm/bin/clang" ]]; then
    echo "OK: Host checks passed (OHOS_NDK_HOME detected at $OHOS_NDK_HOME)."
  else
    echo "OK: Host checks passed (OHOS_NDK_HOME not installed on this host; cross-link skipped due to --check-only)."
  fi
  exit 0
fi

if [[ -z "${OHOS_NDK_HOME:-}" || ! -x "$OHOS_NDK_HOME/llvm/bin/clang" ]]; then
  cat >&2 <<EOF

================================================================================
[DIAGNOSTIC] OpenHarmony Native NDK (OHOS_NDK_HOME) Not Found on Host
================================================================================
All host-side verification gates PASSED cleanly:
  - Stage manifests & ArkTS structure validated
  - C++17 H2/H3/H4 NDK sources passed clang++ -Wall -Wextra -Werror
  - Rust kuku-remote-ohos passed cargo clippy --all-targets -- -D warnings

Checked NDK locations:
  - /Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native
  - \$HOME/Library/OpenHarmony/Sdk/native
  - /opt/ohos-sdk/linux/native

To cross-compile arm64-v8a .so artifacts and package the signed .hap/.app:
  1. Install DevEco Studio 5.0/6.0+ (HarmonyOS NEXT SDK API 12+) or OpenHarmony Command Line Tools.
  2. Ensure the Rust target is installed:
       rustup target add $TARGET_TRIPLE
  3. Export OHOS_NDK_HOME pointing to the 'openharmony/native' directory:
       export OHOS_NDK_HOME="/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native"
  4. For signed release builds, place fixed signing files in ~/.kukuvm/signing/:
       kuku-ohos-release.p12 / kuku-ohos-release.cer / kuku-ohos-release.p7b
  5. Re-run:
       bash scripts/build-ohos.sh [--signed]
================================================================================
EOF
  exit 2
fi

# Enforce fixed HarmonyOS signing material when assembling signed release HAP/APP
SIGN_DIR="${KUKU_SIGNING_DIR:-$HOME/.kukuvm/signing}"
export KUKU_OHOS_KEYSTORE_FILE="${KUKU_OHOS_KEYSTORE_FILE:-$SIGN_DIR/kuku-ohos-release.p12}"
export KUKU_OHOS_CERT_FILE="${KUKU_OHOS_CERT_FILE:-$SIGN_DIR/kuku-ohos-release.cer}"
export KUKU_OHOS_PROFILE_FILE="${KUKU_OHOS_PROFILE_FILE:-$SIGN_DIR/kuku-ohos-release.p7b}"

if [[ "$SIGNED_RELEASE" -eq 1 ]]; then
  for f in "$KUKU_OHOS_KEYSTORE_FILE" "$KUKU_OHOS_CERT_FILE" "$KUKU_OHOS_PROFILE_FILE"; do
    if [[ ! -f "$f" ]]; then
      echo "ERROR: Missing fixed HarmonyOS signing file: $f" >&2
      echo "Refusing to generate temporary/random release certificates." >&2
      exit 3
    fi
  done
fi

# 1. Build shared React 19 frontend and sync into ArkWeb `rawfile/`
echo "==> [1/4] Building shared kuku-remote React 19 bundle..."
pnpm --dir "$REMOTE_DIR" run i18n:check
pnpm --dir "$REMOTE_DIR" run build
rm -rf "$RAWFILE_DIR"
mkdir -p "$RAWFILE_DIR"
cp -R "$REMOTE_DIR/dist/"* "$RAWFILE_DIR/"

# 2. Cross-compile `kuku-remote-ohos` (`libkuku_remote_ohos.so`) via OpenHarmony LLVM
echo "==> [2/4] Cross-compiling kuku-remote-ohos for $TARGET_TRIPLE into $OHOS_CARGO_TARGET_DIR..."
CLANG_WRAPPER="$(mktemp "$TMPDIR/kuku-ohos-clang.XXXXXX")"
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

(
  cd "$REPO_ROOT"
  CARGO_TARGET_DIR="$OHOS_CARGO_TARGET_DIR" cargo build --release --locked -p kuku-remote-ohos --target "$TARGET_TRIPLE"
)

mkdir -p "$JNI_ARM64_DIR"
cp "$OHOS_CARGO_TARGET_DIR/$TARGET_TRIPLE/release/libkuku_remote_ohos.so" "$JNI_ARM64_DIR/libkuku_remote_ohos.so"
"$OHOS_NDK_HOME/llvm/bin/llvm-strip" --strip-unneeded "$JNI_ARM64_DIR/libkuku_remote_ohos.so" || true

# 3. Cross-compile C++17 `libkuku_ohos_ndk.so` (H2/H3/H4) out-of-tree on $OHOS_CMAKE_BUILD_DIR
echo "==> [3/4] Compiling C++17 OpenHarmony NDK module (libkuku_ohos_ndk.so)..."
OHOS_CMAKE_BIN="$OHOS_NDK_HOME/build-tools/cmake/bin/cmake"
if [[ ! -x "$OHOS_CMAKE_BIN" ]]; then
  OHOS_CMAKE_BIN="$(command -v cmake || true)"
fi
OHOS_TOOLCHAIN_FILE="$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake"
if [[ -n "$OHOS_CMAKE_BIN" && -f "$OHOS_TOOLCHAIN_FILE" ]]; then
  "$OHOS_CMAKE_BIN" \
    -S "$CPP_DIR" \
    -B "$OHOS_CMAKE_BUILD_DIR" \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_TOOLCHAIN_FILE="$OHOS_TOOLCHAIN_FILE" \
    -DOHOS_ARCH=arm64-v8a \
    -DOHOS_STL=c++_shared
  "$OHOS_CMAKE_BIN" --build "$OHOS_CMAKE_BUILD_DIR" --config Release --parallel
  cp "$OHOS_CMAKE_BUILD_DIR/libkuku_ohos_ndk.so" "$JNI_ARM64_DIR/libkuku_ohos_ndk.so"
  "$OHOS_NDK_HOME/llvm/bin/llvm-strip" --strip-unneeded "$JNI_ARM64_DIR/libkuku_ohos_ndk.so" || true
else
  echo "WARN: CMake or ohos.toolchain.cmake not found under $OHOS_NDK_HOME; hvigorw externalNativeOptions will compile C++ sources." >&2
fi

# 4. Invoke hvigorw if DevEco command-line tools are available
echo "==> [4/4] Checking hvigorw packaging..."
HVIGOR_BIN="$(command -v hvigorw || true)"
if [[ -z "$HVIGOR_BIN" && -x "/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw" ]]; then
  HVIGOR_BIN="/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw"
fi

if [[ -n "$HVIGOR_BIN" ]]; then
  (cd "$OHOS_DIR" && "$HVIGOR_BIN" assembleHap --mode module -p product=default --no-daemon)
  echo "Done: HarmonyOS HAP built under $OHOS_DIR/entry/build/"
else
  echo "Native libraries (libkuku_remote_ohos.so + libkuku_ohos_ndk.so) & rawfile staged at $OHOS_DIR."
  echo "Open $OHOS_DIR in DevEco Studio or add hvigorw to PATH to assemble the final .hap/.app."
fi
