# Changelog

All notable bug fixes, enhancements, and release notes are documented in this file.

## [v0.1.8.0070] - 2026-12-11

> **Seamless Post-Update Auto-Relaunch Across Desktop OSes & Structured OSS Release Pipeline** · 全桌面端更新后无感自动重启（免手动授权/点图标）与规范化开源发版流水线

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

## [v0.1.8.0069] - 2026-12-11

> **Windows Screen-Off Virtual Display Takeover, Network/Punch Hardening & Cross-Platform Fixes** · Windows 熄屏虚拟显卡接管、网络与打洞稳定性升级及 iOS/跨端全面优化

### 🐛 Bug Fixes
- **`windows`**: Upgraded Windows NIC discovery to GetAdaptersAddresses (metrics & native IPv6), tuned TUN-bypass physical DNS/ECMP headstart and wake reconnect, and fixed strict TCP/UDP + App= firewall rule verification.
- **`net`**: Fixed RemoteAccountSignOut online state + Signal broker cleanup, kept ctrl_punch_port TCP listener alive across punch window, stashed all probed IPv4 udp:// punch candidates, and prevented dead-handle reconnect storms in agent-cli.
- **`linux`**: Fixed missing -c cursor embedding flag in Linux Wayland grim capture when cursor capture is enabled.
- **`protocol`**: Preserved the SignedCloudEndpointDirective kuku-cloud-endpoint-v1 signing payload constant across clean-room OSS exports so Ed25519 signature verification succeeds identically in open-source builds.

### ✨ Improvements & Architecture
- **`windows`**: Added Windows screen-off and headless IddCx virtual display takeover driven by GUID_CONSOLE_DISPLAY_STATE + multi-frame blackout confirmation, with safe physical primary display restoration on wake/disconnect and PowerRequest wake locks.

### 🔧 Build, Signing & Release Pipeline
- **`ios`**: Aligned IPHONEOS_DEPLOYMENT_TARGET=14.0 across Rust and iOS IPA linking and validated all-platform zero-warning GitHub Actions CI & Release workflows.

### 📋 中文更新说明
- **[优化 · `windows`]** 新增 Windows 熄屏与无显示器自动虚拟显卡接管：监听 GUID_CONSOLE_DISPLAY_STATE 并结合连续全黑帧校验自动启用/升主 IddCx 虚拟输出，亮屏或断连后安全回切物理主屏；同步强化 PowerRequest 防休眠保活。
- **[修复 · `windows`]** 升级 GetAdaptersAddresses 现代网卡发现（含跃点与原生 IPv6）、TUN 绕行物理 DNS/ECMP 错峰与休眠唤醒重连，并修复 Windows 防火墙注册表规则 TCP/UDP 精确匹配及提权服务自愈。
- **[修复 · `net`]** 修复 RemoteAccountSignOut 离线标记与 Signal broker 泄漏，保持 TCP 打洞监听窗口存活，补全多候选 UDP 打洞 socket 映射并消除 headless agent 在 token 撤销时的无效 reconnect_now 死循环。
- **[修复 · `linux`]** 修复 Linux Wayland 下 grim 截屏缺少 -c 参数导致远控鼠标光标不可见的问题。
- **[修复 · `protocol`]** 修复开源导出脚本误替换 SignedCloudEndpointDirective 签名载荷前缀 kuku-cloud-endpoint-v1 导致开源编译版 Ed25519 验签失败的问题。
- **[构建 · `ios`]** 对齐 iOS Rust 编译与 ReplayKit IPA 打包的 IPHONEOS_DEPLOYMENT_TARGET=14.0，补齐全端 GitHub Actions 零告警发布门禁。
