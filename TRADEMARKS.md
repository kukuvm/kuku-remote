# KuKu Trademark & Brand Usage Policy (`TRADEMARKS.md`)

While the source code in this repository is open-source under `AGPL-3.0-only`, **open-source copyright licenses do NOT grant any license to use KuKu trademarks, brand names, logos, or official domains.**

## 1. Protected Brand Assets
The following names, identifiers, and visual assets are proprietary trademarks of the KuKuVM project:
- Product names: **`KuKu`**, **`KuKu Remote`**, **`KuKu远程`**, **`KuKu 远程`**, **`KuKuVM`**, **`KuKu 模拟器`**
- Official bundle/package identifiers: `com.kukuvm.remote`, `com.kukuvm.remote.agent`, `com.kukuvm.remote.full`, `com.kukuvm.remote.hm`
- Official icons and wordmarks under `src-tauri/icons/` and `public/`
- Official domains: `kukuvm.com`, `yc.kukuvm.com`, `remote.kukuvm.com`, `control-remote.kukuvm.com`, `downloads.kukuvm.com`

## 2. Permitted Nominative Use
You MAY:
- State truthfully in documentation that your software is *"based on the open-source KuKu Remote client"* or *"compatible with KRP v1 / `kuku-relay`"*;
- Build unmodified source code locally for your own personal or internal organizational devices;
- Package unmodified official source releases for community Linux/BSD/Android distributions (e.g., Arch AUR, Nixpkgs, Flathub, Homebrew, F-Droid) provided the origin and build provenance are clearly stated.

## 3. Prohibited Use (Mandatory Rebranding for Forks & Redistribution)
If you distribute modified binaries, pre-configured custom-server builds, or commercial derivatives to third parties, you **MUST**:
1. Replace the application name, window title, and all KuKu logos/icons with your own distinct branding;
2. Use a distinct bundle/application identifier (note: community Android/iOS builds automatically append `.oss` when `KUKU_OFFICIAL_RELEASE=1` is not set);
3. Publish your complete modified client source code in compliance with `AGPL-3.0-only`;
4. Never represent or imply that your build is an official release or endorsed by KuKuVM.

> **Zero Tolerance for Malware / Silent Surveillance Abuse**: Any party stripping interactive consent indicators, accessibility overlays, or mandatory E2EE checks to distribute unauthorized remote-access trojans violates both applicable computer-crime statutes and this trademark policy. Official KuKu binaries are strictly distinguishable via the cryptographic certificate fingerprints published in [`SECURITY.md`](./SECURITY.md).
