# KuKu Remote `v0.1.8.0079` (2026-12-12)

**Add Windows Controller System Shortcut Passthrough (Win / Alt+Tab / Win+D / Alt+F4) & Stage Toggle, Bidirectional Desktop Mouse File Drag-and-Drop & Keyboard Shortcut File/Folder Copy-Paste & Add Live HiDPI Scaling Toggle in Session Controls & Smart Default Auto-HiDPI**  
*支持 Windows 主控端系统组合快捷键（Win / Alt+Tab / Win+D / Alt+F4）焦点直通与开关控制、主控端与被控端双向鼠标拖放文件拷贝及快捷键文件/文件夹复制粘贴与连接控制面板新增实时 HiDPI 高清缩放开关并默认按系统智能开启*

### ✨ Improvements & Architecture
- **`windows`**: Add Windows controller WH_KEYBOARD_LL low-level keyboard hook for system shortcut passthrough: while a remote desktop window (windowed or fullscreen) is focused, automatically intercept Win, Alt+Tab, Alt+Shift+Tab, Win+D, Win+E, Win+R, Alt+Esc, Alt+F4, Ctrl+Shift+Esc, and PrintScreen and forward them directly to the remote host without triggering the local Start Menu or task switcher (auto-disarming with zero idle overhead when unfocused or editing local inputs), with live toggles in the stage toolbar and Settings
- **`desktop`**: Add bidirectional desktop mouse file/folder drag-and-drop and keyboard shortcut (Ctrl+C / Cmd+C & Ctrl+V / Cmd+V) recursive file/folder copy-paste between controller and controlled host: drop local files or folders directly into the remote Desktop, Finder, or File Explorer folder under the cursor with non-clobbering collision safety; drag remote files or folders out to the local PC via the stage drop dock or window edge with native OS outbound drag handles; and drag items directly between Local and Remote panes in File Transfer
- **`remote-display`**: Added live 'Enable HiDPI Scaling' toggle and '(HiDPI)' mode badges inside Desktop Stage Control Center, Viewport Scale menu, '+' Virtual Extended Display menu, and Mobile Control Center Display settings; enabled RustDesk-style automatic Retina/HiDPI adaptation by default (auto-upgrading macOS & virtual displays to 2x Retina modes, live CGVirtualDisplay setHiDPI updates, Windows per-monitor CCD DPI scaling with disconnect restoration, and aligning stream resolution cap to physical Retina backing pixels)

### 📋 中文更新说明
- **[优化 · `windows`]** 新增 Windows 主控端 WH_KEYBOARD_LL 低级键盘钩子系统组合快捷键直通：当聚焦远控画面（窗口化或全屏）时，自动拦截 Win、Alt+Tab、Alt+Shift+Tab、Win+D、Win+E、Win+R、Alt+Esc、Alt+F4、Ctrl+Shift+Esc、PrintScreen 等系统快捷键并直通发送至被控端（避免触发本机开始菜单或切出本机窗口，切出焦点或进入本地输入框时零延迟自动释放），同时在远控顶栏「鼠标与操控 -> 系统组合键直通」及设置页提供实时开关
- **[优化 · `desktop`]** 新增主控端与被控端双向鼠标拖放文件/文件夹拷贝及快捷键（Ctrl+C / Cmd+C 与 Ctrl+V / Cmd+V）跨机文件与目录树复制粘贴：支持从主控端直接拖放文件或文件夹至被控端光标所在的桌面、访达（Finder）或资源管理器（Explorer）当前打开目录（自动防重名覆盖），支持从被控端直接鼠标拖出文件/文件夹至主控端（提供窗口边缘拖出、顶部接收坞及原生拖入本地任意窗口句柄），并升级双栏文件管理器左右面板直接鼠标互拖传输
- **[优化 · `remote-display`]** 在桌面端远控控制中心「画面与画质」、顶栏「画面缩放比例」菜单、「+ 添加虚拟扩展屏幕」以及移动端控制中心「显示与画质」中新增实时「开启 HiDPI 高清缩放」开关与分辨率 (HiDPI) 标识；对标 RustDesk 默认按系统环境自动开启并切换 Retina 2x HiDPI（含连接 macOS / 虚拟扩展屏自动优选 2x Retina 像素模式、CGVirtualDisplay 在线热切换 setHiDPI、Windows 单显示器 CCD DPI 动态缩放与断连自动还原，并修复切换 HiDPI 分辨率时推流高度上限误按 1x 逻辑分辨率截断的问题）

### 📦 Official Build Artifacts & Verification

- **Windows x64**: `KuKu-Remote-windows-x64-setup.exe`, `KuKu-Remote-windows-x64.msi`, `kuku-windows-x64.exe`
- **macOS Apple Silicon (`arm64`)**: `KuKu-Remote-0.1.8.0079-arm64.dmg`, `kuku-darwin-arm64`, `kuku-remote-agent-darwin-arm64`
- **macOS Intel (`x86_64`)**: `KuKu-Remote-0.1.8.0079-x64.dmg`, `kuku-darwin-x64`, `kuku-remote-agent-darwin-x64`
- **Linux (`x86_64` & `aarch64`)**: `.deb`, `.AppImage`, static `kuku-remote-agent-*`, `kuku-linux-*`
- **Android (`arm64-v8a`, fixed release keystore SHA-256)**: `full`, `controller`, `agent` APKs
- **iOS / iPadOS 14+ (`arm64`)**: `KuKu-Remote-ios-arm64-unsigned.ipa`
- **Verification**: Every binary and Split OTA archive is accompanied by `.sha256`, `SHA256SUMS.txt`, and GitHub Build Provenance Attestation.
