# KuKu 远程 (`kuku-remote`) — 六端开源低延迟远控与免 SSH 远程终端

[![CI](https://github.com/kukuvm/kuku-remote/actions/workflows/ci.yml/badge.svg)](https://github.com/kukuvm/kuku-remote/actions/workflows/ci.yml)
[![Release](https://github.com/kukuvm/kuku-remote/actions/workflows/release.yml/badge.svg)](https://github.com/kukuvm/kuku-remote/actions/workflows/release.yml)
[![GitHub Release](https://img.shields.io/github/v/release/kukuvm/kuku-remote)](https://github.com/kukuvm/kuku-remote/releases/latest)
[![License: AGPL-3.0-only](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](./LICENSE)

[English](./README.md) | **简体中文** | [国内官网 (`yc.kukuvm.com`)](https://yc.kukuvm.com) | [国际官网 (`remote.kukuvm.com`)](https://remote.kukuvm.com) | [开源自建中继 (`kuku-relay`)](https://github.com/kukuvm/kuku-relay) | [安全架构与签名验真](./SECURITY.md)

**KuKu 远程 (`kuku-remote`)** 是基于 **Rust + Tauri 2 + 平台原生插件** 构建的跨平台（**Windows / macOS / Linux / Android / iOS & iPadOS / HarmonyOS NEXT**）高刷低延迟远程桌面、免 Root 手机远控与 **免 SSH 不断连远程终端 / AI MCP 网关**。

> **为什么开源客户端？**
> 远控软件需要录屏、无障碍触控、系统服务与终端等最高级别系统权限，“敢不敢装”核心取决于透明度。我们将**全平台客户端源码**与独立分仓的底层协议库、**[`kuku-relay` 私有中继服务端](https://github.com/kukuvm/kuku-relay)** 完整开源，且所有官方安装包均通过本仓库 **[GitHub Actions](./.github/workflows/release.yml) 从公开源码透明编译并附带 GitHub 构建溯源证明（Artifact Attestation）**——无暗箱、无后门，每一行代码均可审计。

<p align="center">
  <img src="./assets/desktop-home-zh.png" alt="KuKu 远程桌面端分栏主界面" width="880" />
</p>

---

## 运行截图与动态演示

### 动态功能演示（`144Hz 远控舞台` & `免 SSH 终端`）

<table>
  <tr>
    <th align="center">低延迟桌面远控与悬浮 HUD 动态演示</th>
    <th align="center">免 SSH 持久终端与 AI CLI 运行演示</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/demo-remote-stage.gif" alt="远控桌面动态演示" width="440" /></td>
    <td align="center"><img src="./assets/demo-zero-ssh-terminal.gif" alt="免 SSH 终端动态演示" width="440" /></td>
  </tr>
</table>

### 桌面端核心视图

<table>
  <tr>
    <th align="center">跨端实时屏幕墙（Windows / macOS / Linux / Android）</th>
    <th align="center">KRP-UDP 点对点直连与端到端加密舞台</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/desktop-screen-wall.png" alt="多设备屏幕墙监控矩阵" width="440" /></td>
    <td align="center"><img src="./assets/desktop-remote-stage.png" alt="低延迟远控舞台界面" width="440" /></td>
  </tr>
  <tr>
    <th align="center">免 SSH 持久 PTY 终端（tmux + 快捷符号栏）</th>
    <th align="center">双向文件传输与 APK/APKS 远程安装队列</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/desktop-terminal.png" alt="免 SSH 远程终端界面" width="440" /></td>
    <td align="center"><img src="./assets/desktop-files.png" alt="双向文件传输面板" width="440" /></td>
  </tr>
</table>

### 移动端与 Android 实机运行截图

<table>
  <tr>
    <th align="center" width="220">手机竖屏主控台</th>
    <th align="center" width="330">Android 局域网自动发现与设备管理</th>
    <th align="center" width="330">免登录自建中继节点（kuku-relay）直配</th>
  </tr>
  <tr>
    <td align="center"><img src="./assets/mobile-home.png" alt="移动端竖屏主控台" width="195" /></td>
    <td align="center"><img src="./assets/android-home.png" alt="Android 端运行界面" width="320" /></td>
    <td align="center"><img src="./assets/android-self-hosted-relay.png" alt="Android 自建私有云中继配置" width="320" /></td>
  </tr>
</table>

<p align="center">
  <img src="./assets/krp-architecture.svg" alt="KuKu Remote 三级智能传输与 E2EE 架构图" width="880" />
</p>

---

## 核心技术亮点

- **全链路强制端到端加密（Mandatory E2EE）**：
  - 无论走局域网直连、公网 P2P 打洞、私有自建中继还是官方多通道中继，连接建立后**强制执行 `X25519 + HKDF-SHA256 + ChaCha20-Poly1305` 端到端加密与 `Ed25519` 主机身份钉扎**（详见 [`crate/src/e2ee.rs`](./crate/src/e2ee.rs)）；未加密状态下被控端硬拒绝一切输入、文件、剪贴板与终端指令，中继节点对画面与按键完全零感知。
- **三级智能选路（`KRP v1` + `KRP-UDP` + 多通道条带中继）**：
  1. **Tier 0 局域网 / P2P 直连（永久免费不限速）**：并发竞速探测 + UPnP/NAT-PMP + Fake-IP（`198.18.0.0/15` 代理环境）智能旁路 + `KRP-UDP` 主动 XOR 前向纠错与尾包重传，局域网延迟低至 **3–15 ms**。
  2. **Tier 1 私有自建中继（永久免费不限速）**：一行命令在自有 VPS / 软路由 / NAS 部署独立开源的 [`kuku-relay`](https://github.com/kukuvm/kuku-relay)，支持 `1..=16` 并行条带媒体通道与 `KRP-UDP` 加速，零官方账号依赖、零遥测。
  3. **Tier 2 官方零配置设备网格**：登录账号即享跨网自动穿透与多节点条带中继兜底（闲置 VPS 还可接入控制中心成为**社区贡献节点**赚取流量积分）。
- **免 SSH 不断连远程终端 & AI CLI 满血伴侣（`kuku-remote-agent`）**：
  - 提供无任何 X11/GTK 依赖的 Linux `x86_64` / `aarch64` 静态单文件守护进程，无需公网暴露 22 端口即可秒开原生 PTY 终端、传文件与调用受控 MCP 工具。
  - 专为 **Claude Code、Codex、Gemini CLI、tmux** 深度优化：内置 `256 KiB` 滑动信用窗口流控、0ms 带外 `Ctrl+C` (`SIGINT`)、手机端快捷符号栏与无头服务器 `127.0.0.1` OAuth 登录回调隧道。
- **桌面原生硬编被控引擎**：
  - **Windows**：`DXGI` → `WGC` → `GDI` 三级无感回退 + SSE4.1 像素重排 + **scRGB HDR 色调映射防发灰过曝** + Media Foundation `MFT H.264` 低延迟硬编 + **`KuKuRemoteService` 开机登录前远控 & UAC 安全桌面穿透（`SendSAS`）** + 隐私黑屏防窥（`Ctrl+Alt+Shift+B`）。
  - **macOS**：`ScreenCaptureKit` 零拷贝直通 `VideoToolbox` 硬编 + 系统内录音频 + **`CGVirtualDisplay` 无头虚拟显示器** + FileVault 远程重启解锁。
- **Android 三包物理隔离 + 10 指不断触手势合成**：
  - **主控版 (`controller`)**：编译期彻底剔除被控代码，仅含基础联网/扫码/桌面快捷方式权限（CI 经 `aapt2` 强校验 **0 敏感权限**）。
  - **被控版 (`agent`) / 全功能版 (`full`)**：独创 **`AccessibilitySlotSynthesizer` 10 槽位时间片手势合成器**（彻底解决安卓无障碍左手按摇杆、右手放技能互相打断断触的顽疾！），支持免 Root 远控、应用内音频直采、`.apk`/`.apks` 分包远程安装与 **AMOLED 伪息屏挂机模式**（双击物理音量键瞬时恢复本地显示）。
- **远端安卓应用固定为本机桌面图标**：支持将远端 [`KuKuVM` 模拟器](https://kukuvm.com) 或实体安卓手机里的 App 一键生成本机 Windows `.lnk`、macOS `.app`、Linux `.desktop` 或 iOS `WidgetKit` 桌面小组件独立窗口直开。

---

## 下载官方透明构建版本

前往 **[GitHub Releases](https://github.com/kukuvm/kuku-remote/releases/latest)**（国内用户推荐访问高速镜像 **[yc.kukuvm.com](https://yc.kukuvm.com)**）：

| 平台 | 安装包文件 | 说明 |
|---|---|---|
| **Windows 10/11 (x64)** | `KuKu-Remote-windows-x64-setup.exe` / `.msi` | 含主控 + DXGI/HDR 被控 + 登录前服务与 UAC 穿透 |
| **macOS 12.3+ (Apple Silicon)** | `KuKu-Remote-<ver>-arm64.dmg` | 固定证书签名，升级覆盖不丢失录屏与辅助功能权限 |
| **macOS 12.3+ (Intel x64)** | `KuKu-Remote-<ver>-x64.dmg` | 原生支持 Intel 芯片 Mac（Monterey 12.3+），固定证书签名保权限 |
| **Linux 桌面版 (x64)** | `KuKu-Remote-linux-x86_64.AppImage` / `.deb` | 跨端主控 + 远程终端 / 文件管理 / MCP |
| **Linux / macOS 无桌面服务器** | `kuku-remote-agent-linux-{x86_64,aarch64}` / `darwin-{arm64,x64}` | 单文件免安装守护端，一行命令接入远程终端与文件管理 |
| **Android 10+ (`arm64-v8a`)** | `full`（全功能）/ `controller`（纯主控）/ `agent`（纯被控） | 固定签名 SHA-256 指纹见 [`SECURITY.md`](./SECURITY.md) |
| **iOS / iPadOS 15+** | `KuKu-Remote-ios-arm64-unsigned.ipa` | VideoToolbox 硬解 + 桌面矩阵小组件（支持自签工具安装） |

使用 GitHub 官方 CLI 一键校验安装包确系由本公开仓源码在 GitHub Runner 编译生成：
```bash
gh attestation verify <下载的安装包路径> --repo kukuvm/kuku-remote
```

---

## KuKu 开源仓库矩阵

| 独立仓库 | 职责说明 |
|---|---|
| [`kukuvm/kuku-remote`](https://github.com/kukuvm/kuku-remote) | 六端远控客户端、Web 主控微内核、CLI 与无头守护进程 |
| [`kukuvm/kuku-relay`](https://github.com/kukuvm/kuku-relay) | 私有自建与社区贡献多通道高速中继服务端 |
| [`kukuvm/kuku-proto`](https://github.com/kukuvm/kuku-proto) | `KRP v1` 远控二进制帧编解码与协议契约库 |
| [`kukuvm/kuku-core`](https://github.com/kukuvm/kuku-core) | 归一化多点触控、键位映射与输入领域模型库 |
| [`kukuvm/kuku-apk`](https://github.com/kukuvm/kuku-apk) | 纯 Rust 零外部依赖 APK / APKS / AXML / ARSC 解析校验库 |

---

## 从源码编译与参与贡献

完整各平台依赖说明请查阅 **[`CONTRIBUTING.md`](./CONTRIBUTING.md)**：

```bash
pnpm install --frozen-lockfile
pnpm run i18n:check
pnpm tauri dev
```

---

## 社区致谢

感谢 **[LINUX DO](https://linux.do/)** 。

---

## 开源许可与品牌声明

本仓库全部代码遵循单一 **[`AGPL-3.0-only`](./LICENSE)** 开源协议（个人与企业内部使用完全免费；任何修改、网页部署或换皮分发版本必须遵循 AGPLv3 完整开源对应源码，闭源 OEM 商业合作请联系官方；参见 [`NOTICE`](./NOTICE)、[`TRADEMARKS.md`](./TRADEMARKS.md) 与 [`CLA.md`](./CLA.md)）。
