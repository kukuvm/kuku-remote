# Changelog

All notable bug fixes, enhancements, and release notes are documented in this file.

## [v0.1.8.0079] - 2026-12-12

> **Add Windows Controller System Shortcut Passthrough (Win / Alt+Tab / Win+D / Alt+F4) & Stage Toggle, Bidirectional Desktop Mouse File Drag-and-Drop & Keyboard Shortcut File/Folder Copy-Paste & Add Live HiDPI Scaling Toggle in Session Controls & Smart Default Auto-HiDPI** · 支持 Windows 主控端系统组合快捷键（Win / Alt+Tab / Win+D / Alt+F4）焦点直通与开关控制、主控端与被控端双向鼠标拖放文件拷贝及快捷键文件/文件夹复制粘贴与连接控制面板新增实时 HiDPI 高清缩放开关并默认按系统智能开启

### ✨ Improvements & Architecture
- **`windows`**: Add Windows controller WH_KEYBOARD_LL low-level keyboard hook for system shortcut passthrough: while a remote desktop window (windowed or fullscreen) is focused, automatically intercept Win, Alt+Tab, Alt+Shift+Tab, Win+D, Win+E, Win+R, Alt+Esc, Alt+F4, Ctrl+Shift+Esc, and PrintScreen and forward them directly to the remote host without triggering the local Start Menu or task switcher (auto-disarming with zero idle overhead when unfocused or editing local inputs), with live toggles in the stage toolbar and Settings
- **`desktop`**: Add bidirectional desktop mouse file/folder drag-and-drop and keyboard shortcut (Ctrl+C / Cmd+C & Ctrl+V / Cmd+V) recursive file/folder copy-paste between controller and controlled host: drop local files or folders directly into the remote Desktop, Finder, or File Explorer folder under the cursor with non-clobbering collision safety; drag remote files or folders out to the local PC via the stage drop dock or window edge with native OS outbound drag handles; and drag items directly between Local and Remote panes in File Transfer
- **`remote-display`**: Added live 'Enable HiDPI Scaling' toggle and '(HiDPI)' mode badges inside Desktop Stage Control Center, Viewport Scale menu, '+' Virtual Extended Display menu, and Mobile Control Center Display settings; enabled RustDesk-style automatic Retina/HiDPI adaptation by default (auto-upgrading macOS & virtual displays to 2x Retina modes, live CGVirtualDisplay setHiDPI updates, Windows per-monitor CCD DPI scaling with disconnect restoration, and aligning stream resolution cap to physical Retina backing pixels)

### 📋 中文更新说明
- **[优化 · `windows`]** 新增 Windows 主控端 WH_KEYBOARD_LL 低级键盘钩子系统组合快捷键直通：当聚焦远控画面（窗口化或全屏）时，自动拦截 Win、Alt+Tab、Alt+Shift+Tab、Win+D、Win+E、Win+R、Alt+Esc、Alt+F4、Ctrl+Shift+Esc、PrintScreen 等系统快捷键并直通发送至被控端（避免触发本机开始菜单或切出本机窗口，切出焦点或进入本地输入框时零延迟自动释放），同时在远控顶栏「鼠标与操控 -> 系统组合键直通」及设置页提供实时开关
- **[优化 · `desktop`]** 新增主控端与被控端双向鼠标拖放文件/文件夹拷贝及快捷键（Ctrl+C / Cmd+C 与 Ctrl+V / Cmd+V）跨机文件与目录树复制粘贴：支持从主控端直接拖放文件或文件夹至被控端光标所在的桌面、访达（Finder）或资源管理器（Explorer）当前打开目录（自动防重名覆盖），支持从被控端直接鼠标拖出文件/文件夹至主控端（提供窗口边缘拖出、顶部接收坞及原生拖入本地任意窗口句柄），并升级双栏文件管理器左右面板直接鼠标互拖传输
- **[优化 · `remote-display`]** 在桌面端远控控制中心「画面与画质」、顶栏「画面缩放比例」菜单、「+ 添加虚拟扩展屏幕」以及移动端控制中心「显示与画质」中新增实时「开启 HiDPI 高清缩放」开关与分辨率 (HiDPI) 标识；对标 RustDesk 默认按系统环境自动开启并切换 Retina 2x HiDPI（含连接 macOS / 虚拟扩展屏自动优选 2x Retina 像素模式、CGVirtualDisplay 在线热切换 setHiDPI、Windows 单显示器 CCD DPI 动态缩放与断连自动还原，并修复切换 HiDPI 分辨率时推流高度上限误按 1x 逻辑分辨率截断的问题）

## [v0.1.8.0078] - 2026-12-12

> **Automatic On-Demand Windows Virtual Display Driver Fetch & Zero-Reboot Silent Setup, Fix Controlled Host Disconnect Auto-Reconnect Loop & iOS Screen-Share Black Screen / Background Suspension, Stage-Exit Connection & Mobile Auto-PiP Settings + Mobile FAB & Add Button Polish & 2 More Updates** · Windows 无线副屏虚拟显示驱动按需全自动拉取与免重启静默安装、修复被控端点击断开后自动重连无法断开及 iOS 跨设备远控黑屏与后台休眠断连、退出远控连接保留与切后台画中画设置、移动端底部加号及添加按钮优化等 5 项更新

### 🐛 Bug Fixes
- **`ios`**: Fix controlled hosts (especially iOS 14/15) being immediately reconnected after tapping Disconnect: add session_kick_notify instant wakeup and 80ms encrypted control-frame flush window, forward SessionKicked immediately on the controller control-event bus, and enforce a 5-second post-kick auto-reconnect cooldown (blocking background reconnect loops and legacy controller retries while allowing manual user clicks to reconnect in 0ms); also stop ReplayKit capture cleanly on iOS emergency stop
- **`ios`**: Fix 360x640 black screen and background E2EE handshake timeouts when connecting to iOS controlled hosts: embed group.com.kukuvm.remote App Group entitlements into both the iOS app and KukuReplayKitBroadcast.appex, parse remapped App Groups from embedded.mobileprovision, add a zero-entitlement 127.0.0.1:17589 loopback broadcast bridge fallback for Free Apple ID sideloads, stop streaming the 360x640 dark standby buffer before real frames arrive, and run a MixWithOthers silent audio keep-alive while iOS hosting is enabled
- **`ui`**: Fix top clipping of the centered '+' Remote Assist button on the mobile bottom tab bar by isolating swipe-row stacking contexts, and streamline the mobile toolbar 'Password Connect' button to '+ Add'

### ✨ Improvements & Architecture
- **`windows`**: Windows hosts now automatically detect native OS architecture (x64 / ARM64), download the official Authenticode-signed Virtual Display Driver (~190 KB) with pinned SHA-256 verification, and silently install and hotplug it via SetupAPI on first Wireless Second Display launch—injecting custom device-matched resolutions dynamically and cleanly unplugging virtual monitors when closed.
- **`ui`**: Add 'Keep Connection After Exiting Remote View' (excluding mobile OS backgrounding) and 'Auto Picture-in-Picture on Mobile Background' settings in both General Settings and the mobile in-session More drawer
- **`network`**: Upgraded multi-NIC physical socket pinning, OS kernel ARP neighbor unicast probing, and exact CIDR subnet broadcast scanning; isolated HTTP/TUN proxy exit IPs, added stateful LAN UDP hole-punching across Windows Firewall, and enforced strict LAN -> P2P -> Relay 3-tier routing; added real-time localized LAN Direct status, UDP dual-channel badges, and LAN address display in Connection Info
- **`macos`**: Add native macOS Intel (x86_64 / darwin-x64) KuKu Remote client (.dmg), headless daemon (kuku-remote-agent-darwin-x64), CLI (kuku-darwin-x64), and self-hosted relay (kuku-relay-darwin-x86_64) builds; wire dedicated darwin-x64 Split-OTA CorePatch slots with pre-swap Mach-O CPU architecture verification, add automatic Intel vs Apple Silicon download detection on the portal, and lower minimum macOS requirement to 12.3 Monterey

### 📋 中文更新说明
- **[优化 · `windows`]** Windows 被控端首次开启无线副屏（虚拟扩展屏）时支持全自动按原生架构（x64 / ARM64）拉取官方数字签名虚拟显示驱动（~190 KB）、强校验 SHA-256 摘要并经 SetupAPI 免重启静默安装，无需手动寻找安装驱动；动态注入平板/设备匹配分辨率，并在关闭无线副屏后自动归零拔出避免残留虚拟屏幕。
- **[修复 · `ios`]** 修复被控端（尤其是低版本 iOS 14/15）点击「断开」后主控端瞬间自动重连导致无法断开的问题：新增 session_kick_notify 即时唤醒与 80ms 加密控制帧排空窗口，打通主控端 SessionKicked 实时事件转发，并引入 5 秒被踢冷却门禁（自动拦截后台重连与旧版主控轮询，用户手动点击重连可 0ms 立即放行）；同时在 iOS 点击「关闭被控」时同步终止 ReplayKit 屏幕采集
- **[修复 · `ios`]** 修复 iOS 26/27 等主控端连接 iOS 被控设备时出现 360x640 黑屏及切回桌面后无法连接（E2EE 握手超时）的问题：为 iOS 主程序与 KukuReplayKitBroadcast.appex 嵌入 group.com.kukuvm.remote App Group 权限签名并支持动态解析 embedded.mobileprovision 重映射组名，新增无 App Group 权限（个人免费证书侧载）下的 127.0.0.1:17589 本地回环传输兜底，剔除 iOS 未采集时的 360x640 深色占位帧误推，并在开启 iOS 被控待命期间启用 MixWithOthers 零音量静音音频保活防止系统挂起
- **[优化 · `ui`]** 新增「退出远控界面后保持后台连接」（不影响移动端切入系统后台）与「移动端切后台自动开启画中画」两项设置，支持在通用设置页及移动端远控更多设置抽屉中实时切换
- **[修复 · `ui`]** 修复移动端底部导航栏居中「+ 远程协助」圆形按钮顶部被列表行层叠上下文遮挡截断的问题，并将设备工具栏「密码连接」精简为「+ 添加」以释放搜索框空间
- **[优化 · `network`]** 升级全物理网卡绑定、系统内核ARP邻居表单播探测与精确CIDR子网广播扫描；隔离HTTP/TUN代理出口IP污染并新增局域网双向UDP打洞穿透Windows防火墙，严格执行“局域网直连优先→P2P打洞→中继兜底”三级连接时序；在顶栏胶囊与“连接信息”面板实时识别并多语言展示局域网直连状态、UDP双通道与局域网地址
- **[优化 · `macos`]** 新增 KuKu 远程 macOS Intel (x86_64 / darwin-x64) 原生客户端 (.dmg)、无头守护端 (kuku-remote-agent-darwin-x64)、命令行工具 (kuku-darwin-x64) 与自建中继 (kuku-relay-darwin-x86_64) 构建与发版支持；打通 darwin-x64 独立三轨热更槽位与 CorePatch 替换前 Mach-O 架构头防呆校验，官网下载页支持自动识别 Intel / Apple Silicon 芯片推荐对应安装包，并将最低系统兼容版本下探至 macOS 12.3 Monterey

## [v0.1.8.0077] - 2026-12-11

> **Panorama Bento Workbench & Custom Theme, Pure-HTTPS Tunnel, Mobile Virtual Mouse & Feedback Fixes** · 全景 Bento 工作台与自定义主题、网页纯 HTTPS 隧道、移动端虚拟鼠标及跨端反馈专项修复

### 🐛 Bug Fixes
- **`web-remote`**: Fixed a warm-tab virtual frame socket onopen registration race and added full binary input fallbacks in Web Remote so re-entering desktops never freezes on the initial frame.
- **`auth`**: Fixed the account sign-in modal staying open after browser pairing-code / OAuth approval: decoupled frontend polling from parent re-renders, serialized native background PKCE ticket polling with idempotent approved-state caching, and added instant foreground wakeup sync and automatic modal dismissal when returning from the system browser.
- **`ui`**: Fixed broken OAuth provider icons (such as Linux.do, GitHub, Google, Apple, and Feishu/Lark) in sign-in modals and Control Center pages: added zero-network built-in crisp vector brand icons with graceful error fallback badges, upgraded legacy external preset hotlinks to self-contained SVG Data URIs on public OAuth endpoints, and allowed https: custom provider icons in client WebView CSP img-src.
- **`core`**: Added capability-gated remote reboot/shutdown (KrpRpcRequest::HostPowerControl + supports_power_control): allowed with 2-step confirmation for same-account devices and audited to security_audit.jsonl, blocked by default for guest sessions unless allowGuestPowerControl is enabled, with 100% zero breaking impact on legacy clients and relay nodes.
- **`net`**: Fixed Windows-to-Android 0fps video stall under TUN virtual NICs or UDP burst drops via physical-NIC relay UDP routing, 1.65s post-activation UDP blackhole auto-demotion to TCP, stable 720p portrait startup sizing, and structural SPS HRD canonicalization
- **`android`**: Fixed Android tablet external Magic Keyboard & trackpad control on remote desktops with native trackpad click routing and zero-permission accessibility hardware key passthrough for Win+D and Alt+Tab
- **`terminal`**: Fixed Remote Terminal Chinese IME composition duplicating intermediate preedit letters into PTY
- **`linux`**: Fixed Linux Hyprland/Wayland black screen when XWayland is active via native grim capture and hyprctl/swaymsg HiDPI parsing; switched standalone kuku-relay to static musl for Ubuntu 22.04 compatibility and fixed iOS tao AppState re-entrancy crash

### ✨ Improvements & Architecture
- **`ui`**: Added a 3-state Virtual Mouse for mobile Screen-Touch mode (TouchVirtualMouseOverlay + touchVirtualMouseEngine): updated the control drawer segmented tabs with an active white pill indicator and contextual Virtual Mouse toggle (persisting independent portrait/landscape positions); implemented the draggable silent circular FAB, translucent ice-blue expanded mouse with a coupled top-left split-wing pointer (highlighting left/right pointer wings in sync with left/right clicks and supporting 1- or 2-finger window dragging), center silent-collapse / 4-way 1:1 move handle, 0ms palm quick-drag touchpad, and elastic right/bottom edge over-pan so the mouse body stays on glass while the cursor tip reaches all four remote corners across 1x-5x zoom and 90-degree rotated stages.
- **`ui`**: Added a 132x132 4-way scroll cross joystick on virtual mouse wheel long-press (240ms) with a +/-22-degree cardinal axis-snap corridor and quadratic speed curve, supporting both seamless hold-and-slide and latched tap/puck-drag modes plus hardware Back dismissal, backed by a zero-GC reusable 10-byte OP_INPUT_WHEEL_SCROLL binary buffer for smooth 60Hz 2D scrolling.
- **`android`**: Hardened native mobile touch ergonomics across iOS, Android (all 3 flavors), and HarmonyOS (4.x / NEXT): unified triggerHapticSafe routing across HarmonyOS native vibration, zero-permission Android View.performHapticFeedback (preserving minimal store permissions on com.kukuvm.remote), and iOS UIImpactFeedbackGenerator; added dynamic Android 10+ ViewCompat.setSystemGestureExclusionRects around the live virtual mouse to prevent edge-back swipe interference; aligned HarmonyOS NEXT --kuku-safe-* cutout variables, suppressed ArkWeb long-press context menus over the hardware decoder surface, and enforced fail-safe button release on backgrounding, PiP, or pointer cancellation.
- **`net`**: Added KRP-HTTP v1 pure-HTTPS fallback tunnel with 3-tier transport negotiation (WSS -> HTTP/2 ReadableStream -> 4-way pipelined burst long-poll) for end-to-end encrypted browser remote control on WebSocket- and WebRTC-blocked networks.
- **`relay`**: Added single-port dual-stack TLS (0x16 byte-peek multiplexing wss://, https:// HTTP/2, and ws://), KRP-HTTP v1 pure-HTTPS tunnel endpoints (/v1/relay-http/*), and CORS headers across official, community, and self-hosted kuku-relay servers, with relay node selection and per-node HTTPS connection modes in Web Remote.
- **`net`**: Added pre-encryption latest-wins pointer/wheel/ack coalescing, multi-lane video sequence reordering, live-RTT adaptive stream QoS, and decoupled full-duplex relay pumping to eliminate cross-network input lag.
- **`ui`**: Replaced the legacy neon-purple gradient with a clean Deep Slate-Navy default and ThemeEngine v2: supports Light/Dark/System modes, 7 curated presets, arbitrary #RRGGBB color picker with WCAG relative-luminance contrast derivation, Solid vs. Subtle-Gradient button styles, and 0ms FOUC-free boot injection.
- **`ui`**: Upgraded desktop & Web Controller to a 6-Tab unified header and 4-row Panorama Bento Workbench featuring hero action strip, system info, 2x4 Quick Tools, 3s foreground-only live CPU/RAM/Disk/NIC telemetry, display snapshot card, favorite devices, and a 1-click Bento/Classic layout switch for smooth transition.
- **`cloud`**: Added per-device remarks, favorite stars, relative offline timestamps, and real-time cross-device cloud roaming (/v1/auth/profile client_prefs_json + SignalEnvelope::ProfileUpdated live broadcast with local LWW offline merge).
- **`ui`**: Added desktop Classic-view device remark editing, local PC rename in Remote Assist & General Settings, and unified mobile-to-desktop cloud remark sync
- **`kukuvm`**: Added Mac-to-VM clipboard paste (Cmd+V & toolbar button with SyncGroup broadcast), hot-reloadable loopback SOCKS5/HTTP proxy bridge, and live per-VM ADB port badges with opt-in LAN/remote ADB forwarding in KuKuVM

### 📋 中文更新说明
- **[优化 · `ui`]** 新增移动端「屏幕触控」模式下的三态虚拟鼠标（TouchVirtualMouseOverlay + touchVirtualMouseEngine）：操作抽屉分段菜单激活态新增底部白色指示短横并联动展示「虚拟鼠标」开关（横竖屏独立记忆悬浮位置）；支持静默折叠圆钮（单击展开、长按拖拽）、半透明冰蓝鼠身展开态、左上角双翼分色联动指针（左/右键按下时鼠身象限与指针左/右侧翼同步高亮响应，支持单/双指带左键拖窗与框选）、居中静默切换钮（单击收起、长按切换四向十字 1:1 移位）、下半掌托 0ms 快速拖拽及屏幕右/下边缘弹性推屏（确保鼠身永不离屏且针尖 100% 触达远端四角，兼容 1x-5x 缩放与 90 度旋转画面）。
- **[优化 · `ui`]** 新增虚拟鼠标长按四向滚轮十字盘与零 GC 二维滚轮帧复用：长按滚轮胶囊（240ms）无缝变形为 132x132 四向滚轮摇杆，内置 ±22 度主轴防漂移吸附走廊与二次速度曲线，兼容「长按免抬手直滑」与「松手驻留点按/推杆」双交互模式及系统返回键收起，底层复用 10 字节 OP_INPUT_WHEEL_SCROLL 二进制缓冲区实现 60Hz 纵横平滑滚动。
- **[优化 · `android`]** 完成 iOS、Android（三风味）与 HarmonyOS（4.x / NEXT）原生触感与侧滑防误触加固：统一 triggerHapticSafe 路由 HarmonyOS 原生振动、Android 零 VIBRATE 权限 View.performHapticFeedback（100% 保持商店主控包最小权限白名单）与 iOS UIImpactFeedbackGenerator；Android 10+ 动态注册 ViewCompat.setSystemGestureExclusionRects 豁免虚拟鼠标周边的系统边缘返回手势；HarmonyOS NEXT 对齐 --kuku-safe-* 挖孔/折叠屏安全区变量并在 ArkWeb 层屏蔽原生网页长按菜单，切后台/小窗 PiP/手势中断时自动释放按住按键。
- **[优化 · `net`]** 新增 KRP-HTTP v1 纯 HTTPS 防封锁远控隧道与三级自动回退（WSS -> HTTP/2 ReadableStream -> 4 路并发分片长轮询），在无 WebSocket 与无 WebRTC 的企业防火墙网络下实现零被控端改动的端到端加密远控。
- **[优化 · `relay`]** 全类型中继服务器（官方托管边缘节点、社区贡献节点与独立自建中继 kuku-relay）新增单端口 TLS（0x16 首字节自动分流 wss://、https:// HTTP/2 与 ws://）、KRP-HTTP v1 纯 HTTPS 隧道端点（/v1/relay-http/*）及浏览器 CORS 支持；网页版支持选择官方/社区/自建中继节点并按节点切换 HTTPS 链接模式。
- **[修复 · `web-remote`]** 修复网页版热标签页二次进入桌面时虚拟帧通道 onopen 挂载竞态与二进制键鼠输入回退缺失导致的画面定格在首帧及鼠标失灵问题。
- **[优化 · `net`]** 新增 Worker 预加密最新位置优先键鼠/帧确认聚合器、多条带媒体通道序号重排窗口、实时 RTT 自适应画质限流与中继全双工读写解耦转发，显著降低跨网远控操作延迟。
- **[修复 · `auth`]** 修复浏览器配对码/OAuth 授权登录完成后账号弹窗未自动关闭的问题：解耦前端轮询闭包重渲染打断竞态，原生后台轮询串行化 PKCE 票据兑换并缓存已通过结果，支持从系统浏览器切回前台或 Deep Link 唤醒时零延迟同步登录态并自动关闭登录窗口。
- **[修复 · `ui`]** 修复账号登录弹窗与控制中心第三方 OAuth 登录按钮（如 Linux.do、GitHub、Google、Apple、飞书等）图标加载失败显示破损占位符的问题：内置零外部网络依赖的高清矢量品牌图标与加载失败降级徽标，云端公开渠道接口自动将易受阻断的外部默认外链升级为自包含 SVG Data URI，并放行客户端 WebView CSP img-src https: 自定义企业图标加载。
- **[优化 · `ui`]** 全新零紫光默认主色（深海石板蓝 slate-navy）与 ThemeEngine v2 多维自定义主题引擎：彻底移除旧版刺眼霓虹紫渐变，内置浅色/深色/跟随系统三态、7 款官方精选配色预设、任意 #RRGGBB 自由取色器（基于 WCAG 相对亮度自动推导无障碍高对比前景色与 hover/soft 色阶）及纯色扁平/微光质感按钮切换，首帧挂载前 0ms 同步生效无闪烁。
- **[优化 · `ui`]** 桌面端与网页版升级 6-Tab 统一顶栏（首页、设备管理、远程连接、文件传输、屏幕墙、工具箱）与 4 行全景 Bento 设备工作台：聚合设备主卡与 7 键快捷操作带、设备信息、2×4 快捷工具（远程重启/关机/锁屏/终端/录屏/截屏/收发文件）、3 秒前台实时状态遥测（CPU/内存/磁盘进度与网卡上下行速率）、显示器快照入口、常用星标设备与生态引导栏，并支持一键切回「经典精简」布局平滑过渡。
- **[优化 · `cloud`]** 新增设备自定义备注（remark）、常用设备星标与主题偏好跨端实时云漫游（/v1/auth/profile client_prefs_json + SignalEnvelope::ProfileUpdated 实时广播与本地 LWW 离线合并），侧边栏新增相对离线时长展示与备注检索。
- **[修复 · `core`]** 新增向后兼容的能力门控远程电源控制（KrpRpcRequest::HostPowerControl + DesktopTargetCapabilities.supports_power_control）：同账号绑定设备经二次确认直接放行并写入 security_audit.jsonl 审计，跨账号临时协助会话默认拦截（需被控端显式开启 allowGuestPowerControl）；对旧版主被控客户端及全部官方/社区/自建中继节点（kuku-relay）100% 零破坏兼容。
- **[修复 · `net`]** 修复 Windows 开启 TUN 虚拟网卡或 UDP 大包限流下控制安卓手机卡在 0fps 的问题：公网中继启用物理网卡直通，新增 KRP-UDP 激活后 1.65s 零完整帧自动降级回多路 TCP 流机制，并消除安卓竖屏 Auto 档位二次编码器重建与 SPS 码率参数更新引发的解码器周期重建
- **[修复 · `android`]** 修复安卓平板外接官方秒控键盘与触控板远控桌面时无法点击及系统快捷键失效问题：原生识别外接触控板点击与光标联动，并通过无障碍按键事件直通 Win+D、Alt+Tab 等组合键
- **[修复 · `terminal`]** 修复远程终端中文输入法拼写过程中输出重复过渡拼音串的问题，仅在候选词确认上屏后一次性写入 PTY
- **[修复 · `linux`]** 修复 Linux Hyprland / Wayland 桌面在 XWayland 共存时远控黑屏问题：强制启用原生 grim 采集与 hyprctl/swaymsg 多屏 HiDPI 逻辑分辨率解析；自建中继 kuku-relay 全面切换纯静态 musl 编译兼容 Ubuntu 22.04 及更低系统，并修复 iOS tao 主线程状态切换崩溃
- **[优化 · `ui`]** 补齐电脑端经典视图设备备注修改（标题栏、工具栏、左侧列表右键）、远程连接页本机改名入口，并打通手机端与电脑端设备备注云端同步
- **[优化 · `kukuvm`]** KuKuVM 新增 Mac 剪贴板粘贴入虚拟机（⌘V 与右侧栏一键粘贴，支持多开同步组广播）、上游 SOCKS5/HTTP 本机回环代理桥（支持远程 DNS 与运行中热切换），以及多开实例实际 ADB 端口展示与可选局域网/远程 ADB 转发监听

## [v0.1.8.0076] - 2026-12-11

> **Zero-Login Self-Hosted Direct P2P Hole-Punching, Same-Port STUN Discovery & Symmetric NAT Stride Prediction** · 自建节点免登录原生 P2P 打洞穿透、同端口 STUN 地址发现、对称型 NAT 步进预测与后台无感升级

### 🐛 Bug Fixes
- **`net`**: Fixed a multi-candidate udp:// socket ownership race where concurrent stride-prediction probes could overwrite the primary punched UdpSocket kernel connect() peer, and hardened kuku-relay Private Self-Hosted <-> Community Contributed mode switching so /v1/self-hosted/* strictly returns 403 Forbidden in contributed mode while explicit --key / --self-hosted and --enroll-token transitions cleanly isolate or refresh persisted state.

### ✨ Improvements & Architecture
- **`net`**: Added a built-in same-port RFC 5389 STUN Binding Responder (0x0001 -> 0x0101 XOR-MAPPED-ADDRESS for IPv4 & IPv6) and real-time zero-login P2P rendezvous signaling (GET /v1/self-hosted/signal and POST /v1/self-hosted/punch) to kuku-relay: controllers and hosts connected via a private self-hosted node without any cloud account login now punch direct LAN, IPv6, and WAN UDP P2P links natively (even when UDP port 3478 is blocked or on private intranets), falling back seamlessly to SelfHostedRelay on strict Symmetric CGNAT.
- **`protocol`**: Upgraded host standby and controller P2P race engine for zero-login self-hosted deployments: spawn_private_node_standby_worker maintains warm relay slots alongside live /v1/self-hosted/signal hole-punch handling (gracefully falling back to HTTP /announce on legacy relays) and fires multi-wave HostUdpMux pinholes; unified Peer ID, room, CLI, MCP, Linux host listener, and background silent relay-to-P2P upgrade paths with 5G Symmetric NAT dual-sample port-stride prediction and observed_ip LAN-vs-WAN locality classification.

### 📋 中文更新说明
- **[优化 · `net`]** 开源自建节点（kuku-relay）新增同端口内置 RFC 5389 STUN 地址反射服务（0x0001 -> 0x0101 XOR-MAPPED-ADDRESS，兼容 IPv4/IPv6）与免登录实时 P2P 打洞协调信令（GET /v1/self-hosted/signal 与 POST /v1/self-hosted/punch）：不登录任何云端账号、仅配置自建节点地址与 Access Key 即可打通局域网、IPv6 及跨网 UDP P2P 直连，即使公共 3478/udp 被封锁或处于纯内网环境也能原生穿透，严格对称型 CGNAT 下自动无感回退自建中继。
- **[优化 · `protocol`]** 升级受控端与主控端免登录 P2P 竞速状态机：受控端自建驻留（spawn_private_node_standby_worker）同步维持预热中继槽位与实时信令长连接（连接旧版 kuku-relay 自动回退 HTTP /announce），按需从 HostUdpMux 外发多波次打洞包与邻近端口覆盖；主控端统一全部自建连接入口（识别码、房间号、CLI、MCP、Linux 桌面监听）与后台无感中继自动升 P2P，支持 5G 对称型 NAT 双样本端口步进预测及 observed_ip 同局域网/异地同名网段精准分流。
- **[修复 · `net`]** 修复多候选 udp:// 并发拨号竞态与加固 kuku-relay「私有自建 <-> 社区贡献」双模式无损切换：保证单次打洞套接字仅由主候选流独占绑定（防止步进预测并发任务覆写内核 connect 目标地址）；社区贡献模式下严格封闭全部 /v1/self-hosted/* 接口（403 Forbidden），显式传入 --key 或 --self-hosted 自动隔离历史贡献状态，显式传入 --enroll-token 自动覆盖旧凭证。

## [v0.1.8.0074] - 2026-12-11

> **Wireless Second Display, Mobile Landscape & 9-Key IME Adaptation, Direct File Copy-Paste/Drag-Drop & Host Cursor Cloaking** · 无线扩展副屏、移动端横屏与九宫格输入法适配、双向文件剪贴板/拖放及被控端实体鼠标隐藏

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

## [v0.1.8.0073] - 2026-12-11

> **Fix Blurry iOS Rendering Across All Qualities & Scoped iOS Release** · 彻底修复 iOS 全画质模糊并完成 iOS 单端定向发版

### 🐛 Bug Fixes
- **`ios`**: Fixed severe blurriness across Original and all quality presets on iOS WKWebView: replaced CSS transform: scale(zoom) on the mobile stage container with true CSS layout-box resizing (zoom * 100% dimensions + pure translate3d panning without scale()), preventing Apple CoreAnimation from pre-rasterizing the unzoomed canvas before stretching it while preserving exact touch coordinate mapping and virtual cursor scale.
- **`ui`**: Enabled crisp mobile canvas sampling across iOS and Android: applied Safari -webkit-optimize-contrast rendering when unzoomed or at fractional zoom, switched to pixelated on high/integer physical magnification (>=1.95x), and upgraded 2D Canvas imageSmoothingQuality from medium to high.

### ✨ Improvements & Architecture
- **`release`**: Implemented scoped single-platform OSS release governance (docs/17): propagated [only:<targets>] into main commits and tags, gated ci.yml so single-platform releases run fast targeted validation instead of full cross-OS builds or competing for macOS runners, passed --latest=false on partial GitHub Releases, preserved remote/latest symlinks cleanly, and published iOS sideload guide and AltStore metadata.

### 📋 中文更新说明
- **[修复 · `ios`]** 彻底修复 iOS 在原画及其他所有画质下画面模糊不清的问题：将移动端舞台缩放由 CSS transform: scale(zoom) 改为真实布局盒宽高缩放（width/height: zoom*100% + 纯 translate3d 平移、零 scale()），避免 Apple WebKit CoreAnimation 对小尺寸布局画布先光栅化再拉伸 4 倍；同时同步修正虚拟光标缩放比例并保持触控坐标映射 1:1 等价。
- **[修复 · `ui`]** 为 iOS 与移动端画布启用清晰采样管线：非像素模式启用 Safari -webkit-optimize-contrast 对比度优化渲染，高倍放大（>=1.95x）或整数物理倍率启用 pixelated，并将 2D Canvas 采样质量由 medium 提升至 high（同步降低安卓高倍放大轻微柔化）。
- **[优化 · `release`]** 完善单端定向发版工程规范与 GitHub Actions 流水线（docs/17）：main 提交信息与 Tag 同步携带 [only:<targets>] 标记，ci.yml 按目标裁剪仅执行轻量前端门禁而不跑全量跨端重编、不抢占 macOS Runner，release.yml 部分发版传入 --latest=false 保护多端 latest 指针，promote-gh-release-to-cloud.sh 保护 Linux remote/latest 软链并同步更新 iOS 自签指引与 AltStore 源。

## [v0.1.8.0072] - 2026-12-11

> **Seamless In-Session Host Update Handoff, Zero-Blackout Frame Hold & CI Gate Alignment** · 远控会话内无感升级交接（末帧防黑屏 / <1.5s 免密恢复 / 全端 OTA 优化与 CI 校准）

### 🐛 Bug Fixes
- **`ui`**: Fixed canvas blackout during transient reconnects and host restarts by preserving last rendered pixels across CrispFrameRenderer.dispose, replacing the blocking reconnect backdrop with a non-blocking Handoff Hold status pill during the 15s update window, tightening backoff (80ms -> 150ms -> 250ms), adding in-session host OTA controls to desktop/mobile bars, and guarding active sessions against disruptive ui_hot auto-reloads.
- **`ota`**: Resolved OTA updater edge cases (deferred background UI version bump, 5xx proxy no_proxy fallback, Windows parallel handle drain, stale staging sweeps, fail-closed security gates), implemented Windows request_h264_keyframe() and safer hooks.nsh/taskkill handling, and fixed a strict clippy::needless_bool lint in kuku-remote client tests alongside CI workflow/pipeline transient EOF hardening.

### ✨ Improvements & Architecture
- **`protocol`**: Extended KRP v1 with check_remote_self_update / trigger_remote_self_update RPCs, RemoteSelfUpdateStatus telemetry, and HostUpdatingHandoff pre-exit lease broadcast; hosts seal single-use 15s-TTL handoff tokens into handoff_resume.json for zero-prompt KRP_HELLO_FLAG_HANDOFF_RESUME reconnects restoring monitor, quality, and cursor state.
- **`net`**: Cut host restart handoff downtime across Windows/macOS/Linux by removing the redundant 650ms sleep and duplicate krp_port:0 -> 17582 Cloud Signal reconnect, binding port 17582 and /v1/signal before WebView initialization with non-blocking initial signal registration, and draining/closing old sockets before spawning --ota-relaunch --handoff.

### 📋 中文更新说明
- **[优化 · `protocol`]** KRP 协议新增远控主机检查与触发自更新 RPC（check_remote_self_update / trigger_remote_self_update）、RemoteSelfUpdateStatus 状态推送与 HostUpdatingHandoff 预重启交接事件；升级前签发 15 秒一次性 handoff_token 并以 AEAD 加密落盘 handoff_resume.json，控制器携带 KRP_HELLO_FLAG_HANDOFF_RESUME 重连即可免密直通并恢复显示器、画质与光标设置。
- **[修复 · `ui`]** 修复控制端断网重连或主机重启瞬间因 CrispFrameRenderer.dispose 清零画布尺寸导致的黑屏闪断，保留末帧画面与音频状态，并在 15 秒更新窗口内以顶部非阻塞提示栏替代全屏重连遮罩，同时将首阶段重连退避收紧至 80ms -> 150ms -> 250ms；桌面与移动端控制中心新增会话内检查/触发被控端更新入口及 ui_hot 防误刷新保护。
- **[优化 · `net`]** 缩短被控端 --ota-relaunch --handoff 热切重启离线时间：移除冗余 650ms 固定休眠与 krp_port:0 -> 17582 云信令二次重连，启动阶段早于 WebView2/WKWebView 初始化优先绑定 17582 与 /v1/signal 并旁路初始 STUN 阻塞，退出前先广播交接事件并关闭旧监听套接字。
- **[修复 · `ota`]** 修复多项 OTA 更新边界问题：后台静默预拉取不再提前覆写运行中 UI 版本号；代理返回 5xx 时自动回退直连；并行分片中止时等待文件句柄关闭避免 Windows 删除占用；清理 updates 残留文件；Tier 2 安全/签名/哈希校验失败严禁降级 Tier 3；Windows 补充真实 request_h264_keyframe()、移除单实例清理中的 taskkill /T 误杀风险并优化 hooks.nsh；同时修复新版 Rust Clippy (-D warnings) 在客户端单测中的 needless_bool 告警并增强流水线网络容错。

## [v0.1.8.0071] - 2026-12-11

> **Seamless In-Session Host Update Handoff, Zero-Blackout Frame Hold & Fast Host Restart** · 远控会话内无感升级交接（末帧防黑屏 / <1.5s 免密恢复 / 快速重启与全端 OTA 修复）

### 🐛 Bug Fixes
- **`ui`**: Fixed instant canvas blackout during transient reconnects and host restarts caused by CrispFrameRenderer.dispose zeroing canvas dimensions, replacing the blocking reconnect backdrop with non-blocking Handoff Hold pills during the 15s update window, tightening backoff (80ms -> 150ms -> 250ms), adding in-session host OTA controls to desktop/mobile toolbars, and guarding active remote sessions against unexpected ui_hot auto-reloads.
- **`ota`**: Resolved multiple OTA updater edge cases: deferred premature active UI version bumps during silent background prefetch, enabled direct no-proxy fallback on 5xx proxy failures, drained aborted parallel Range worker file handles before Windows temp cleanup, expanded stale staging sweeps, enforced fail-closed security rejection without Tier 3 downgrade, and required valid SHA-256 + explicit UAC errors on Tier 3 installers.
- **`windows`**: Implemented real request_h264_keyframe() on Windows via WIN_FORCE_KEYFRAME_EPOCH + immediate force_seed wakeup for instant first frames after reconnect, removed dangerous /T tree-kill flags in single-instance cleanup, improved NSIS service stop polling and --ota-relaunch --handoff relaunch flags in hooks.nsh, and added retry logic for Wave 2 GitHub Release asset uploads.

### ✨ Improvements & Architecture
- **`protocol`**: Extended KRP v1 with check_remote_self_update / trigger_remote_self_update RPCs, RemoteSelfUpdateStatus telemetry, and HostUpdatingHandoff pre-exit lease broadcast; hosts seal single-use 15s-TTL handoff tokens into handoff_resume.json so returning controllers bypass PIN/manual approval via KRP_HELLO_FLAG_HANDOFF_RESUME while restoring monitor, quality, and cursor state.
- **`net`**: Cut host restart handoff latency across Windows/macOS/Linux by removing the redundant 650ms boot sleep and duplicate krp_port:0 -> 17582 Cloud Signal reconnect churn, binding KRP port 17582 and /v1/signal before heavy WebView initialization with non-blocking fast initial signal registration, and draining/closing old host sockets before spawning --ota-relaunch --handoff.

### 📋 中文更新说明
- **[优化 · `protocol`]** KRP 协议新增远控主机检查与触发自更新 RPC（check_remote_self_update / trigger_remote_self_update）、RemoteSelfUpdateStatus 状态推送与 HostUpdatingHandoff 预重启交接事件；升级前由被控端签发 15 秒一次性 handoff_token 并以 AEAD 加密落盘 handoff_resume.json，控制器重连携带 KRP_HELLO_FLAG_HANDOFF_RESUME 即可免密直通并自动恢复显示器、画质与光标设置。
- **[修复 · `ui`]** 修复控制端在临时断网重连或主机重启瞬间因 CrispFrameRenderer.dispose 清零 canvas.width/height=0 导致的画面黑屏闪断，以及弹出全屏阻塞重连遮罩问题；现保留末帧画面与音频状态，并在 HostUpdatingHandoff 15 秒窗口期内以顶部非阻塞轻量提示栏替代遮罩弹窗；同步在桌面工具栏与移动端控制中心新增远程检查/触发被控端升级入口及 UI 热更新会话内防误刷新保护。
- **[优化 · `net`]** 大幅压缩被控端 --ota-relaunch --handoff 热切重启离线时间：移除冲突消除后多余的 650ms 固定休眠与冗余 krp_port:0 -> 17582 云信令二次重连震荡，启动阶段优先绑定 KRP 17582 端口与 /v1/signal（早于 WebView2/WKWebView 初始化）并旁路初始 STUN 阻塞（先秒级注册再后台异步补齐 WAN 地址），替换更新前先广播交接事件并主动关闭旧监听套接字防止端口抢占偏移。
- **[修复 · `ota`]** 修复多项 OTA 更新隐患：后台预拉取 UI OTA 不再提前覆写版本号导致界面漏提示重载；HTTP 代理返回 5xx 时自动回退直连下载；并行分片中止时等待阻塞文件句柄完全关闭避免 Windows 删除冲突；清理 updates 目录残留阶段产物；Tier 2 安全/签名/降级/哈希校验失败严禁降级回退 Tier 3，Tier 3 强制校验 64 位 SHA-256 与 UAC 拒绝报错。
- **[修复 · `windows`]** 实现 Windows 截屏采集链路真实 request_h264_keyframe()（触发 WIN_FORCE_KEYFRAME_EPOCH 与 force_seed 首帧唤醒）消除重连后首帧等待；移除单实例互斥锁清理中的 taskkill /T 防止父进程误杀更新子进程；优化 hooks.nsh 静默等待 KuKuRemoteService 停止并传递 --ota-relaunch --handoff；增强 GitHub Release Wave 2 产物上传瞬断重试。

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
