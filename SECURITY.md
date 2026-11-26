# Security Architecture & Cryptographic Verification (`SECURITY.md`)

Remote desktop and remote terminal software requires some of the highest operating-system privileges (`ScreenCaptureKit` / `DXGI` / `MediaProjection`, `AccessibilityService` / `SendInput` / `CGEventPost`, PTY shell access). **KuKu Remote (`kuku-remote`)** is open-sourced specifically so security researchers, enterprises, and users can audit every line of client code and verify every official release binary.

---

## 1. Mandatory End-to-End Encryption (E2EE) Across All Paths

Implemented in [`crate/src/e2ee.rs`](./crate/src/e2ee.rs) and enforced unconditionally in [`crate/src/server.rs`](./crate/src/server.rs):

- **Zero Cleartext Fallback**: Every session — whether Direct LAN/P2P (`UDP 17588` / `KRP-UDP`), Self-Hosted Relay ([`kukuvm/kuku-relay`](https://github.com/kukuvm/kuku-relay)), or Official Striped Relay — **MUST** complete an authenticated **`X25519 + HKDF-SHA256 + ChaCha20-Poly1305`** handshake with **`Ed25519` host identity pinning** before any media frame, terminal byte, file chunk, clipboard item, or `KrpInputPacket` is accepted.
- **Blind Relays**: Relay nodes (both self-hosted and official) forward opaque AEAD ciphertext frames and cannot decrypt screen video, audio, keystrokes, or PTY streams.
- **Sealed Local Credentials**: Host security PINs are stored exclusively via [`src-tauri/src/pin_vault.rs`](./src-tauri/src/pin_vault.rs) using AEAD encryption (`ChaCha20-Poly1305`), and in-memory PIN buffers are wiped immediately after handshake via `zeroize`.

---

## 2. Anti-Silent-Surveillance Guardrails

To prevent unauthorized silent remote-control abuse:

1. **Mandatory Authentication Gate (`auth_required`)**: The KRP host listener refuses to start if the host is neither signed into an authenticated mesh account nor configured with an explicit strong security PIN (`validate_strong_security_pin` blocks trivial/weak PINs).
2. **Explicit Active-Session Indicators & Instant Hardware Override**:
   - Android `agent`/`full` flavors run inside a visible `mediaProjection|connectedDevice` Foreground Service; AMOLED keep-awake mode renders a floating status notice and immediately restores local screen visibility upon **double-pressing the physical Volume key**.
   - Desktop Privacy Curtain (`Ctrl+Alt+Shift+B`) restores normal local display immediately upon disconnect or shortcut toggle.
3. **Store-Compliant Zero-Sensitive-Permission `controller` Edition**: The Android `controller` flavor (`com.kukuvm.remote`) strips all screen-capture, accessibility, and package-install code at both Cargo feature (`--no-default-features --features flavor-controller`) and Gradle manifest levels — enforced in CI via `aapt2 dump permissions`.

---

## 3. Verifying Official Releases & Signing Fingerprints

All official KuKu Remote installers are built transparently from this public repository on GitHub-hosted runners via [`.github/workflows/release.yml`](./.github/workflows/release.yml) and carry **GitHub Artifact Attestations** plus pinned signing identities:

### 3.1 Verify GitHub Build Provenance (`gh` CLI)
```bash
gh attestation verify <downloaded-installer-or-apk> --repo kukuvm/kuku-remote
```

### 3.2 Pinned Cryptographic Identities
| Platform / Subsystem | Expected Certificate / Public-Key Fingerprint | Verification Command |
|---|---|---|
| **Android Official APKs** (`com.kukuvm.remote`, `.agent`, `.full`) | **SHA-256**: `38:82:B7:49:29:A4:7B:1F:D5:AB:E2:14:FC:EF:97:C9:83:16:50:57:6B:09:66:AC:C5:16:5E:1F:1E:BA:20:4C` | `apksigner verify --print-certs kuku-remote-full-android-arm64.apk` |
| **macOS Official `.app` / `.dmg`** (`CN=KuKu Local Code Signing`) | **SHA-256**: `8D:DD:47:04:62:C7:82:52:FF:43:42:8A:D3:51:A4:7C:E0:96:A5:F0:52:5E:B7:C9:68:C7:F4:11:73:54:B8:E1` | `bash scripts/verify-official-signatures.sh "/Applications/KuKu Remote.app"` |
| **Offline Split-OTA Ed25519 Authority** (`OFFICIAL_OTA_AUTHORITY_PUBKEY_HEX`) | **Ed25519 PubKey**: `3560eafd1fe5ec6ae60d4a55062cad37da7a46d1b6b16f9f20e5270c939a022a` | Air-gapped offline key; community builds (`community-build`) disable Split OTA by default |

Or run the included helper script on any `.apk`, `.app`, or `.dmg`:
```bash
bash scripts/verify-official-signatures.sh <path-to-apk-or-app-or-dmg>
```

> **macOS Gatekeeper Note**: Official macOS builds use a pinned persistent certificate (`CN=KuKu Local Code Signing`) so in-place upgrades preserve macOS TCC Screen Recording and Accessibility permissions without requiring re-authorization. After verifying the `.dmg` provenance (`gh attestation verify` or `verify-official-signatures.sh`), if macOS Gatekeeper prompts on first launch due to browser quarantine, clear quarantine via `xattr -cr "/Applications/KuKu Remote.app"` or allow it in **System Settings → Privacy & Security → Open Anyway**.

---

## 4. Reporting a Vulnerability

Please **do NOT open a public GitHub Issue** for undisclosed security vulnerabilities. Report security findings privately via GitHub Security Advisories (`Security -> Report a vulnerability` on `github.com/kukuvm/kuku-remote`) or contact the security team via `https://remote.kukuvm.com`. We aim to acknowledge reports within 48 hours.
