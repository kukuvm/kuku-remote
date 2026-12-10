# KuKu Remote `v0.1.8.0073` (2026-12-11)

**Fix Blurry iOS Rendering Across All Qualities & Scoped iOS Release**  
*彻底修复 iOS 全画质模糊并完成 iOS 单端定向发版*

### 🐛 Bug Fixes
- **`ios`**: Fixed severe blurriness across Original and all quality presets on iOS WKWebView: replaced CSS transform: scale(zoom) on the mobile stage container with true CSS layout-box resizing (zoom * 100% dimensions + pure translate3d panning without scale()), preventing Apple CoreAnimation from pre-rasterizing the unzoomed canvas before stretching it while preserving exact touch coordinate mapping and virtual cursor scale.
- **`ui`**: Enabled crisp mobile canvas sampling across iOS and Android: applied Safari -webkit-optimize-contrast rendering when unzoomed or at fractional zoom, switched to pixelated on high/integer physical magnification (>=1.95x), and upgraded 2D Canvas imageSmoothingQuality from medium to high.

### ✨ Improvements & Architecture
- **`release`**: Implemented scoped single-platform OSS release governance (docs/17): propagated [only:<targets>] into main commits and tags, gated ci.yml so single-platform releases run fast targeted validation instead of full cross-OS builds or competing for macOS runners, passed --latest=false on partial GitHub Releases, preserved remote/latest symlinks cleanly, and published iOS sideload guide and AltStore metadata.

### 📋 中文更新说明
- **[修复 · `ios`]** 彻底修复 iOS 在原画及其他所有画质下画面模糊不清的问题：将移动端舞台缩放由 CSS transform: scale(zoom) 改为真实布局盒宽高缩放（width/height: zoom*100% + 纯 translate3d 平移、零 scale()），避免 Apple WebKit CoreAnimation 对小尺寸布局画布先光栅化再拉伸 4 倍；同时同步修正虚拟光标缩放比例并保持触控坐标映射 1:1 等价。
- **[修复 · `ui`]** 为 iOS 与移动端画布启用清晰采样管线：非像素模式启用 Safari -webkit-optimize-contrast 对比度优化渲染，高倍放大（>=1.95x）或整数物理倍率启用 pixelated，并将 2D Canvas 采样质量由 medium 提升至 high（同步降低安卓高倍放大轻微柔化）。
- **[优化 · `release`]** 完善单端定向发版工程规范与 GitHub Actions 流水线（docs/17）：main 提交信息与 Tag 同步携带 [only:<targets>] 标记，ci.yml 按目标裁剪仅执行轻量前端门禁而不跑全量跨端重编、不抢占 macOS Runner，release.yml 部分发版传入 --latest=false 保护多端 latest 指针，promote-gh-release-to-cloud.sh 保护 Linux remote/latest 软链并同步更新 iOS 自签指引与 AltStore 源。

### 📦 Official Build Artifacts & Verification

- **iOS / iPadOS 14+ (`arm64`)**: `KuKu-Remote-ios-arm64-unsigned.ipa`
- **Verification**: Every binary and Split OTA archive is accompanied by `.sha256`, `SHA256SUMS.txt`, and GitHub Build Provenance Attestation.
