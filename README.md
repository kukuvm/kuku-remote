# KuKu Remote (`kuku-remote`)

[![CI](https://github.com/kukuvm/kuku-remote/actions/workflows/ci.yml/badge.svg)](https://github.com/kukuvm/kuku-remote/actions/workflows/ci.yml)
[![Release](https://github.com/kukuvm/kuku-remote/actions/workflows/release.yml/badge.svg)](https://github.com/kukuvm/kuku-remote/actions/workflows/release.yml)
[![GitHub Release](https://img.shields.io/github/v/release/kukuvm/kuku-remote)](https://github.com/kukuvm/kuku-remote/releases/latest)
[![License: AGPL-3.0-only](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](./LICENSE)

**English** | [简体中文](./README.zh-CN.md) | [Official Website](https://remote.kukuvm.com) | [Self-Hosted Relay (`kuku-relay`)](https://github.com/kukuvm/kuku-relay) | [Security & Signature Verification](./SECURITY.md)

**KuKu Remote** is a high-refresh (up to 144Hz), low-latency, cross-platform remote desktop, mobile control, and **Zero-SSH remote terminal / MCP gateway** built in **Rust + Tauri 2** across **Windows, macOS, Linux, Android, iOS/iPadOS, and HarmonyOS NEXT**.

Every official installer in [GitHub Releases](https://github.com/kukuvm/kuku-remote/releases/latest) is compiled transparently from this open-source repository on GitHub-hosted runners with cryptographic **GitHub Artifact Attestations**.

<p align="center">
  <img src="./assets/desktop-home.png" alt="KuKu Remote Desktop Split Home" width="880" />
</p>

---

## Live Demos & Screenshots

### Animated Walkthroughs (`144Hz Stage` & `Zero-SSH Terminal`)

<table>
  <tr>
    <th align="center">Remote Desktop Stage · Direct P2P + HUD</th>
    <th align="center">Zero-SSH Terminal · tmux + Claude Code</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/demo-remote-stage.gif" alt="KuKu Remote Stage Demo" width="440" /></td>
    <td align="center"><img src="./assets/demo-zero-ssh-terminal.gif" alt="Zero-SSH Terminal Demo" width="440" /></td>
  </tr>
</table>

### Desktop Workspace, Screen Wall & File Transfer

<table>
  <tr>
    <th align="center">Multi-Device 2x2 Screen Wall Matrix</th>
    <th align="center">Low-Latency E2EE Remote Stage</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/desktop-screen-wall.png" alt="Multi-Device Screen Wall" width="440" /></td>
    <td align="center"><img src="./assets/desktop-remote-stage.png" alt="Remote Desktop Stage" width="440" /></td>
  </tr>
  <tr>
    <th align="center">Zero-SSH Persistent PTY & AI CLI HUD</th>
    <th align="center">Dual-Pane File Transfer & Split APK Installer</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/desktop-terminal.png" alt="Zero-SSH Terminal View" width="440" /></td>
    <td align="center"><img src="./assets/desktop-files.png" alt="Bidirectional File Transfer View" width="440" /></td>
  </tr>
</table>

### Android & Mobile Controller (Verified Live on Android 15)

<table>
  <tr>
    <th align="center" width="220">Mobile Portrait UI</th>
    <th align="center" width="330">Android Fleet & LAN Discovery</th>
    <th align="center" width="330">Passwordless Self-Hosted Relay Pairing</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/mobile-home.png" alt="Mobile Portrait Controller" width="195" /></td>
    <td align="center"><img src="./assets/android-home.png" alt="Android Live Discovery" width="320" /></td>
    <td align="center"><img src="./assets/android-self-hosted-relay.png" alt="Android Self-Hosted Relay Setup" width="320" /></td>
  </tr>
</table>

<p align="center">
  <img src="./assets/krp-architecture.svg" alt="KuKu Remote 3-Tier Transport and E2EE Architecture" width="880" />
</p>

---

## Why KuKu Remote?

- **100% Auditable Mandatory E2EE (`X25519 + ChaCha20-Poly1305`)**: Every control, video, audio, file, clipboard, and PTY terminal packet is end-to-end encrypted with `Ed25519` host identity pinning across LAN, P2P, self-hosted relays, and official relays. Relays cannot inspect a single pixel or keystroke.
- **Smart 3-Tier Transport (`KRP v1` + `KRP-UDP` + Striped Relay)**:
  1. **Tier 0 — Direct LAN / WAN P2P (`KRP-UDP`)**: Happy-Eyeballs race with UPnP/PCP/NAT-PMP, Fake-IP TUN bypass (`198.18.0.0/15`), XOR FEC + NACK/TLP tail recovery (`3–15 ms`).
  2. **Tier 1 — 100% Free Self-Hosted Relay ([`kuku-relay`](https://github.com/kukuvm/kuku-relay))**: Deploy your own zero-telemetry Rust relay in 1 command with multi-lane striped WebSockets and `KRP-UDP` forwarding — unrestricted on all accounts.
  3. **Tier 2 — Zero-Config Cloud Mesh**: Sign in at `remote.kukuvm.com` to instantly connect across NATs with multi-lane BLAKE3-bound striped relays.
- **Zero-SSH Persistent Remote Terminal & Safe MCP Gateway (`kuku-remote-agent`)**:
  - Single static `musl` binary for headless Linux servers (`x86_64` & `aarch64`) and macOS/Windows hosts — zero X11/Wayland/SSH port exposure required.
  - Built for **Claude Code, Codex, Gemini CLI, and TUI workflows** with `256 KiB` sliding-window flow control, 0ms out-of-band `SIGINT`, mobile touch keyboard bar, and loopback OAuth callback tunneling.
- **Hardware-Accelerated Desktop Host Engines**:
  - **Windows**: `DXGI Desktop Duplication` → `WGC` → `GDI` fallback + SSE4.1 row swizzle + **scRGB HDR tone-mapping LUT** + Media Foundation `MFT H.264` (200ms tight VBV) + **Pre-login Winlogon `KuKuRemoteService` & Secure Desktop UAC (`SendSAS`)** + `WDA_EXCLUDEFROMCAPTURE` Privacy Curtain.
  - **macOS**: Zero-copy `ScreenCaptureKit` → `VideoToolbox` hardware encode + digital audio capture + headless **`CGVirtualDisplay`** + FileVault `fdesetup authrestart`.
- **Android 3-Flavor Clean Permission Architecture**:
  - `controller` (`com.kukuvm.remote`): **Zero sensitive permissions** (`aapt2`-verified in CI) — safe for strict app stores.
  - `agent` (`com.kukuvm.remote.agent`) & `full` (`com.kukuvm.remote.full`): **Rootless 10-finger `AccessibilitySlotSynthesizer`** (eliminates multi-touch gesture cancellation in games!), Android 10+ internal audio capture, `.apk`/`.apks` split-bundle installer, and **AMOLED Black-Overlay Keep-Awake** mode.
- **Pin Remote Android Apps as Native Desktop Shortcuts**: Launch remote Android apps from [`KuKuVM`](https://kukuvm.com) or physical phones directly as standalone Windows `.lnk`, macOS `.app`, Linux `.desktop`, or iOS `WidgetKit` home-screen icons.

---

## Download & Verify

Grab the latest signed installers from **[GitHub Releases](https://github.com/kukuvm/kuku-remote/releases/latest)** (or high-speed Mainland China mirror at **[yc.kukuvm.com](https://yc.kukuvm.com)**):

| Platform | Download Asset | Notes |
|---|---|---|
| **Windows 10/11 (x64)** | `KuKu-Remote-windows-x64-setup.exe` / `.msi` | Includes DXGI/MFT host, Winlogon pre-login service & UAC bridge |
| **macOS 12.3+ (Apple Silicon)** | `KuKu-Remote-<ver>-arm64.dmg` | Signed with pinned identity preserving Screen Recording & Accessibility TCC |
| **macOS 12.3+ (Intel x64)** | `KuKu-Remote-<ver>-x64.dmg` | Native Intel Mac build supporting macOS Monterey 12.3+ with pinned TCC signature |
| **Linux Desktop (x64)** | `KuKu-Remote-linux-x86_64.AppImage` / `.deb` | Controller + Terminal/Files/MCP |
| **Linux / macOS Headless Server** | `kuku-remote-agent-linux-{x86_64,aarch64}` / `darwin-{arm64,x64}` | Static zero-GUI daemon for Zero-SSH PTY, file transfer & MCP |
| **Android 10+ (`arm64-v8a`)** | `full` / `controller` / `agent` `.apk` | Choose `full` for all-in-one, `controller` for zero sensitive permissions |
| **iOS / iPadOS 15+** | `KuKu-Remote-ios-arm64-unsigned.ipa` | VideoToolbox hardware decode + WidgetKit + AppIntents |

Verify build provenance with one command:
```bash
gh attestation verify <downloaded-file> --repo kukuvm/kuku-remote
```

---

## Repository Layout

```text
.
├── Cargo.toml                  # Standalone KuKu Remote Rust workspace (AGPL-3.0-only)
├── VERSION                     # 4-segment build version (X.Y.Z.BBBB)
├── crate/                      # KRP v1 transport, KRP-UDP (FEC/NACK), X25519 E2EE, PTY & MCP core
├── web-wasm/                   # Pure-Rust WASM KRP v1 E2EE & APK microkernel for Web Controller
├── agent-cli/                  # Headless server daemon (`kuku-remote-agent`)
├── cli/                        # Official zero-GUI CLI (`kuku remote` & `kuku mcp stdio`)
├── src/                        # React 19 + TypeScript stage HUD, terminal & 8s anti-brick boot watchdog
├── src-tauri/                  # Tauri 2 host (Windows DXGI/MFT/Service, macOS SCK/VT/VirtualDisplay, iOS/Android)
├── src-ohos/ & ohos/           # HarmonyOS NEXT ArkWeb + Node-API native runtime
└── plugins/                    # Native Kotlin (Android 3-flavor) & Swift (iOS VideoToolbox/WidgetKit) plugins
```

## Related KuKu Open-Source Repositories

| Repository | Purpose |
|---|---|
| [`kukuvm/kuku-relay`](https://github.com/kukuvm/kuku-relay) | Standalone self-hosted & community-contributed KRP relay node |
| [`kukuvm/kuku-proto`](https://github.com/kukuvm/kuku-proto) | KuKu Remote Protocol (`KRP v1`) binary wire codecs & mesh DTOs |
| [`kukuvm/kuku-core`](https://github.com/kukuvm/kuku-core) | Normalized multi-touch, keymap, macro playback & input domain models |
| [`kukuvm/kuku-apk`](https://github.com/kukuvm/kuku-apk) | Pure-Rust zero-dependency APK / APKS / AXML / ARSC inspector |

> **Scope Boundary**: All 6-platform `kuku-remote` clients, `kuku-remote-agent`, the foundational protocol/APK repositories above, and `kuku-relay` are 100% open-source. Official managed `KuKu Cloud` control-plane services and the macOS [`KuKuVM`](https://kukuvm.com) virtualization engine remain closed-source.

---

## Build from Source & Contribute

See **[`CONTRIBUTING.md`](./CONTRIBUTING.md)** for full setup instructions across all platforms.

```bash
pnpm install --frozen-lockfile
pnpm tauri dev
```

---

## Acknowledgements

Thanks to **[LINUX DO](https://linux.do/)** .

---

## License

This repository is licensed exclusively under **[`AGPL-3.0-only`](./LICENSE)** (commercial OEM licensing available; see [`NOTICE`](./NOTICE), [`TRADEMARKS.md`](./TRADEMARKS.md), and [`CLA.md`](./CLA.md)).
