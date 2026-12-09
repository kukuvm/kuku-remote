#!/usr/bin/env bash
set -euo pipefail

# Builds `kuku-web-wasm` (`wasm32-unknown-unknown`) with deterministic path remapping
# (zero host filesystem paths embedded in panic strings) and stages the binary into
# `src/web-runtime/assets/kuku_web_wasm.wasm` for Vite asset hashing.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REMOTE_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
if [[ -f "$REMOTE_ROOT/Cargo.toml" ]]; then
  WORKSPACE_ROOT="$REMOTE_ROOT"
else
  WORKSPACE_ROOT="$(cd "$REMOTE_ROOT/.." && pwd)"
fi
OUT_WASM="$REMOTE_ROOT/src/web-runtime/assets/kuku_web_wasm.wasm"

TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE_ROOT/.tmp_build/cargo-target}"
mkdir -p "$(dirname "$OUT_WASM")" "$TARGET_DIR"

CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_DIR="${RUSTUP_HOME:-$HOME/.rustup}"
SYSROOT_DIR="$(rustc --print sysroot 2>/dev/null || true)"

REMAP_FLAGS=(
  "--remap-path-prefix=${WORKSPACE_ROOT}=/workspace"
  "--remap-path-prefix=${CARGO_HOME_DIR}=/cargo"
  "--remap-path-prefix=${RUSTUP_HOME_DIR}=/rustup"
)
if [[ -n "$SYSROOT_DIR" ]]; then
  REMAP_FLAGS+=("--remap-path-prefix=${SYSROOT_DIR}=/rust-sysroot")
fi
if [[ -n "${HOME:-}" ]]; then
  REMAP_FLAGS+=("--remap-path-prefix=${HOME}=/builder")
fi

CARGO_TARGET_DIR="$TARGET_DIR" \
RUSTFLAGS="${RUSTFLAGS:-} ${REMAP_FLAGS[*]}" \
cargo build \
  --manifest-path "$WORKSPACE_ROOT/Cargo.toml" \
  -p kuku-web-wasm \
  --target wasm32-unknown-unknown \
  --release

cp -f "$TARGET_DIR/wasm32-unknown-unknown/release/kuku_web_wasm.wasm" "$OUT_WASM"
echo "[OK] Built clean kuku_web_wasm.wasm ($(wc -c < "$OUT_WASM" | tr -d '[:space:]') bytes) -> $OUT_WASM"
