# KuKu Remote `v0.1.8.0070` (2026-12-11)

**Seamless Post-Update Auto-Relaunch Across Desktop OSes & Structured OSS Release Pipeline**  
*全桌面端更新后无感自动重启（免手动授权/点图标）与规范化开源发版流水线*

### 🐛 Bug Fixes
- **`windows`**: Fixed Windows failing to relaunch after updates and requiring manual icon/Admin launch: Core Silent OTA now stages to the user-writable updates directory with an automatic --apply-windows-core-ota UAC helper when Program Files requires elevation, then releases the single-instance mutex and relaunches from the existing user-session process via --ota-relaunch; full NSIS /S and MSI upgrades now elevate cleanly via ShellExecuteW runas and auto-launch de-elevated via explorer.exe in hooks.nsh.
- **`macos`**: Fixed macOS Core Silent OTA single-instance flock race during open -n relaunch by releasing the instance lock beforehand, passing --ota-relaunch, and adding bounded flock acquisition retries.
- **`linux`**: Fixed Linux Core Silent OTA relaunch to release the flock single-instance lock before spawning the updated binary with --ota-relaunch and bounded lock retries.

### ✨ Improvements & Architecture
- **`release`**: Introduced Single-Source-of-Truth OSS release governance (docs/17) and automated 4-stage pipeline: structured release manifests feed detailed bug-fix commit messages, CHANGELOG.md, GitHub Releases bodies, and Cloud changelogs while hard-blocking history rewrites on public repos and chaining GitHub Actions release builds directly into CDN mirroring and air-gapped Split OTA signing.

### 📋 中文更新说明
- **[修复 · `windows`]** 修复 Windows 更新完成后未自动启动且需手动双击图标并授予管理员权限的问题：Tier 2 Core Silent OTA 新增用户可写区解包 + 单次 UAC 提权替换辅助流程（--apply-windows-core-ota），替换与服务刷新完成后由原用户态进程释放互斥锁并直接以 --ota-relaunch 自动拉起新版窗口；Tier 3 安装包改用 runas 静默执行 NSIS /S（解决 CreateProcess 740 提权失败），并在 hooks.nsh 安装后通过 explorer.exe 以普通桌面权限自动重启客户端。
- **[修复 · `macos`]** 修复 macOS Core Silent OTA 原子替换 KuKu Remote.app 后未释放单实例 flock 文件锁即调用 open -n 启动新实例导致的冷启竞态退出问题，补充 --ota-relaunch 与最多 2 秒退避重试。
- **[修复 · `linux`]** 修复 Linux Core Silent OTA 替换 AppImage / 二进制前未释放 flock 锁并传入 --ota-relaunch 的问题，确保就地升级后稳定自启。
- **[优化 · `release`]** 建立单数据源开源发版规范与 4 阶段自动化流水线（docs/17）：结构化 release manifest 统一生成详细 Bug 修复 Commit、CHANGELOG.md、GitHub Releases 说明与云端更新日志，硬性禁止对已公开主干历史执行 --force / 历史重写，并一键串联 GitHub Actions 编译监听、CDN 校验镜像与离线 Ed25519 Split OTA 签发。

### 📦 Official Build Artifacts & Verification

- **Windows x64**: `KuKu-Remote-windows-x64-setup.exe`, `KuKu-Remote-windows-x64.msi`, `kuku-windows-x64.exe`
- **macOS Apple Silicon**: `KuKu-Remote-0.1.8.0070-arm64.dmg`, `kuku-darwin-arm64`, `kuku-remote-agent-darwin-arm64`
- **Linux (`x86_64` & `aarch64`)**: `.deb`, `.AppImage`, static `kuku-remote-agent-*`, `kuku-linux-*`
- **Android (`arm64-v8a`, fixed release keystore SHA-256)**: `full`, `controller`, `agent` APKs
- **iOS / iPadOS 14+ (`arm64`)**: `KuKu-Remote-ios-arm64-unsigned.ipa`
- **Verification**: Every binary and Split OTA archive is accompanied by `.sha256`, `SHA256SUMS.txt`, and GitHub Build Provenance Attestation.
