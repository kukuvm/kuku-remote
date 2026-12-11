# KuKu Remote `v0.1.8.0074` (2026-12-11)

**Wireless Second Display, Mobile Landscape & 9-Key IME Adaptation, Direct File Copy-Paste/Drag-Drop & Host Cursor Cloaking**  
*无线扩展副屏、移动端横屏与九宫格输入法适配、双向文件剪贴板/拖放及被控端实体鼠标隐藏*

### 🐛 Bug Fixes
- **`mobile`**: Fixed mobile landscape UX, system bar auto-hide, and 9-key IME orientation across Android and iOS: implemented native programmatic orientation switching so OS and 9-key keyboards open in true landscape, enabled transient immersive status/navigation/home-indicator hiding during active stage sessions, redesigned the landscape action bar into a collapsible translucent right-edge pill rail supporting both 4-key and 5-key layouts, and constrained compact landscape HUD and keyboard deck sizing.

### ✨ Improvements & Architecture
- **`desktop`**: Added Wireless Second Display mode strictly gated to desktop hosts (Windows, macOS, and Linux): header and device action bars launch a one-tap extended virtual screen matching controller resolution/preset with touch mode and automatic cleanup on disconnect; improved macOS CGVirtualDisplay readiness detection, Windows VDD driver detection/guidance, and Linux per-output VIRTUAL teardown.
- **`transfer`**: Added direct bi-directional file copy-paste (Local <-> Remote) and recursive stage drag-and-drop: integrated native WindowEvent DragDrop and HTML5 fallback with directory hierarchy preservation and Android APK prompt, and extended KRP v1 with unified clipboard bundles across macOS NSPasteboard, Windows CF_HDROP, and Linux clipboards with echo suppression, pre-paste staging, and <=100MB auto-pull to local clipboard.
- **`cursor`**: Added a Hide Remote Desktop Mouse Cursor toggle (SetHostCursorHidden RPC) that cloaks the physical cursor on controlled monitors while keeping virtual cursor shape sync visible on the controller; implemented paired CGS/CGDisplay hiding on macOS, crash-safe SystemParametersInfoW/watchdog/lockfile restoration on Windows, XFixes cursor cloaking on Linux X11, and automatic restoration on disconnect or exit.

### 📋 中文更新说明
- **[优化 · `desktop`]** 新增「无线副屏」扩展显示模式（严格仅限 Windows / macOS / Linux 桌面主机）：首页头栏与设备操作栏提供一键入口，可按本机分辨率或常见档位创建虚拟扩展屏并自动接入触控模式、断开后自动回收；同步增强 macOS CGVirtualDisplay 就绪探测、Windows MttVDD/Parsec/SudoVDA/IddSampleDriver 识别与引导、以及 Linux X11 按 target_id 单独卸载。
- **[修复 · `mobile`]** 全面修复移动端横屏体验、系统栏自动隐藏与九宫格输入法方向错位：Android 与 iOS 接入原生横竖屏旋转（使系统键盘与九宫格输入法真正随界面横屏展开），进入舞台自动沉浸式隐藏状态栏与 Home 指示条、手势边缘可唤出；横屏底部条改造为右侧可折叠半透明竖向胶囊栏（兼容桌面 4 键与安卓 5 键），修复安全区重映射、单行顶部 HUD 与低高度横屏键盘遮挡。
- **[优化 · `transfer`]** 新增本地↔远端直接文件复制粘贴与远控舞台文件/目录拖放：支持桌面原生拖放事件与 Web 拖放回退，自动递归展开文件夹并保留子目录层级（Android 拖入 APK 弹出安装或存入下载目录选择）；扩展 KRP v1 剪贴板协议支持跨平台（macOS NSPasteboard / Windows CF_HDROP / Linux wl-paste & xclip）文件剪贴板双向同步、回声抑制，以及按粘贴键自动上传暂存或 <=100MB 远端复制文件自动回传本机。
- **[优化 · `cursor`]** 新增「隐藏远程桌面鼠标」开关（SetHostCursorHidden RPC），隐藏被控端物理显示器鼠标轨迹的同时保持控制端虚拟鼠标形状与位置同步可见；覆盖 macOS CGS 后台隐匿与配对清理、Windows 系统光标替换+多级崩溃看门狗与锁文件恢复、以及 Linux XFixes 独立连接句柄，在会话断开或应用退出时自动恢复。

### 📦 Official Build Artifacts & Verification

- **Windows x64**: `KuKu-Remote-windows-x64-setup.exe`, `KuKu-Remote-windows-x64.msi`, `kuku-windows-x64.exe`
- **macOS Apple Silicon**: `KuKu-Remote-0.1.8.0074-arm64.dmg`, `kuku-darwin-arm64`, `kuku-remote-agent-darwin-arm64`
- **Linux (`x86_64` & `aarch64`)**: `.deb`, `.AppImage`, static `kuku-remote-agent-*`, `kuku-linux-*`
- **Android (`arm64-v8a`, fixed release keystore SHA-256)**: `full`, `controller`, `agent` APKs
- **iOS / iPadOS 14+ (`arm64`)**: `KuKu-Remote-ios-arm64-unsigned.ipa`
- **Verification**: Every binary and Split OTA archive is accompanied by `.sha256`, `SHA256SUMS.txt`, and GitHub Build Provenance Attestation.
