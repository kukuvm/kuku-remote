# Contributing & Building from Source (`CONTRIBUTING.md`)

Welcome! Every crate in this repository compiles cleanly out of the box with zero proprietary dependencies.

## 1. Prerequisites

- **Rust**: `1.89+` (`edition = "2024"`)
- **Node.js & pnpm**: Node `22+`, `pnpm 9+`
- **Platform SDKs** (only for the target OS you are building):
  - **Linux (Ubuntu/Debian)**: `sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config`
  - **Windows**: Visual Studio 2022 C++ Build Tools + WebView2 Runtime
  - **macOS / iOS**: Xcode Command Line Tools (`xcode-select --install`)
  - **Android**: JDK 17, Android SDK Platform 35, Build-Tools `35.0.0`, NDK `27.0.12077973`

## 2. Quick Start (Desktop Development in 3 Minutes)

```bash
# 1. Install frontend dependencies & verify i18n keys
pnpm install --frozen-lockfile
pnpm run i18n:check

# 2. Launch interactive Tauri 2 desktop client
pnpm tauri dev
```

> **Note on Community Builds**: Standalone source checkouts automatically set `KUKU_IS_COMMUNITY_BUILD=1` (`is_split_ota_allowed() == false`) so official hot-update bundles never overwrite your local code changes, and Android/iOS builds automatically append `.oss` to the bundle identifier so self-built packages can be installed side-by-side with official releases.

## 3. Building Headless Linux / macOS Server Agent (`kuku-remote-agent`)

```bash
cargo build --release -p kuku-remote-agent
./target/release/kuku-remote-agent --help
```

## 4. Building Android 3 Flavors (`controller` / `agent` / `full`)

```bash
pnpm tauri android init --ci
python3 scripts/ci_setup_android_flavors.py full
pnpm tauri android build --apk --split-per-abi --target aarch64
```

## 5. Mandatory Zero-Warning Quality Gate (`-D warnings`)

Before opening a Pull Request (and by submitting, agreeing to [`CLA.md`](./CLA.md)), verify that all checks pass with **zero warnings**:

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
pnpm run i18n:check
pnpm run build
```
