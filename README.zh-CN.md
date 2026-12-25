<div align="center">
  <img src="docs/assets/windowsex-icon.svg" width="96" height="96" alt="WindowsEx 图标" />
  <h1>WindowsEx (<code>rune-mac-shell</code>)</h1>
  <p><a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a></p>
  <p>面向 Windows 11（22H2–25H2）的 macOS 27 Liquid Glass 桌面壳覆盖层，基于 Rust、<a href="https://github.com/anomalyco/rune">Rune</a>、DirectComposition <code>HostBackdrop</code> 与 <code>wgpu</code>（DirectX 12）构建。</p>
</div>

![WindowsEx 宣传海报](docs/assets/windowsex-poster.png)
*WindowsEx（`rune-mac-shell`）：液态玻璃桌面壳覆盖层、控制中心、11 款内置沙盒小组件与硬件加速实时折射光学引擎。*

## 一键下载与快速安装（无需编译）

支持 **Windows 11 x64（22H2–25H2）** 与 DirectX 12 显卡，**无需安装 Rust 或 Visual Studio**，下载即用：

| 下载方式 | 点击直接下载 | 使用方法 |
|---|---|---|
| **完整便携包** | [点击下载 `WindowsEx-win64.zip`](https://github.com/GrenAnHao/WindowsEx/releases/latest/download/WindowsEx-win64.zip) | 解压到任意文件夹后直接双击 **`WindowsEx.exe`**（附带同目录 `tray_tap.dll` 及说明文档） |
| **独立单文件 EXE（推荐）** | [点击下载 `WindowsEx-win64.exe`](https://github.com/GrenAnHao/WindowsEx/releases/latest/download/WindowsEx-win64.exe) | 下载后直接双击运行（已内置 `tray_tap.dll`，缺少同级 DLL 时自动按需释放到 `%LOCALAPPDATA%\rune-mac-shell\bin\`；传 `--no-tray-tap` 可禁用） |
| **历史版本与更新日志** | [GitHub Releases](https://github.com/GrenAnHao/WindowsEx/releases) · [更新日志 CHANGELOG.md](CHANGELOG.md) | 查看历史版本（`WindowsEx-vX.Y.Z-win64.*`）、更新说明或校验 `SHA256SUMS.txt` |

**新手安全体验提示：**
- **想先并排试用、保留原任务栏？** 在程序目录打开终端执行 `.\WindowsEx.exe --keep-taskbar`（或 `.\WindowsEx-win64.exe --keep-taskbar`）。
- **随时一键还原退出：** 任意时刻按下 **`Ctrl + Alt + Shift + Q`**，立即无损恢复 Windows 原生任务栏、桌面图标与通知设置（`explorer.exe` 全程不会被结束或改写注册表）。
- **遇到 Windows Defender SmartScreen 拦截提示？** 由于开源程序暂未购买商业签名证书，若弹出“Windows 已保护你的电脑”，点击 **“更多信息” -> “仍要运行”** 即可。

## 核心特性

- **100% 对标苹果官方设计规范**：严格对标 [macOS 27 设计基线](docs/macos27-audit) 与类型化 Liquid Glass 光学契约（[`macos-optical/src/spec.rs`](rune-mac-shell/crates/macos-optical/src/spec.rs)、[`glass_spec.rs`](rune-mac-shell/crates/macos-kit/src/materials/glass_spec.rs)）打造——区分 `Clear` / `Regular` / `Spotlight` 三级材质、`-135°` 顶光微边、同心圆角秩序、Frame-0 预合成与单采样域模糊（严禁双层模糊浑浊叠加）。
- **纯粹 Rust 与 GPU 硬件加速极致性能**：视图层 `shell-ui` 全量启用 `#![forbid(unsafe_code)]` 且零 `windows*` 依赖；基于 DirectComposition `HostBackdrop` 合成器与 `wgpu`（DirectX 12）`WGSL` + 预编译 `DXBC` 光学着色器，配合可随时反向打断的临界阻尼物理弹簧，实现原生 60fps 丝滑响应。
- **Liquid Glass MenuBar 与 Dock**：顶部 28 DIP 菜单栏（含 AppBar 工作区预留、实时系统托盘与窗口/工作区操作菜单）；底部悬浮 Dock 支持高斯放大动画、神奇灯最小化/恢复动效、多窗口缩略图预览条、智能自动隐藏、全屏窗口避让与图标拖拽固定/重排。
- **控制中心与毛玻璃浮层**：Sequoia Bento 风格控制中心（音量、屏幕亮度、Wi-Fi、有线网卡与 `TUN` 代理状态抽屉、蓝牙、GSMTC 媒体播放控制、勿扰模式、台前调度、CPU/内存实时监控与 `简 | 台 | 港 | EN` 切换），以及下拉菜单、Window Fan、下载堆叠面板。
- **Spotlight 搜索与启动台**：`Alt + Space` 全局呼出聚焦搜索（实时应用/窗口检索与内联表达式计算），支持全屏网格启动台（Launchpad / Apps Launcher）。
- **WPN 系统通知接管与横幅**：低开销监听 Windows 推送通知（WPN）事件与 `wpndatabase.db` 增量读取，提供 Liquid Glass 悬浮通知横幅与分组通知中心。
- **多显示器与混合 DPI 支持**：支持副屏独立菜单栏、Dock 跨屏动态迁移、负坐标显示器以及 Per-Monitor DPI v2。
- **桌面小组件系统与 11 款内置沙盒小组件（`v0.1.9`）**：基于纯 Rust `rune-script 0.14` 沙盒与声明式 IR（`shell-widget-ir` / `shell-widgets`），提供时钟、天气（Open-Meteo）、设备电量、待办事项、系统遥测、番茄专注、媒体中枢、行情观察、回忆照片、快捷工具与便签等 11 款内置 `.rn` 小组件；支持多显示器桌面画布、智能叠放、小组件库、独立设置、通知中心顶部 4 个附属小组件以及 `自动` / `全彩` / `单色融合` / `通透玻璃` / `色调染色` 外观模式。
- **无障碍与多语言国际化**：完整响应 Windows「降低透明度」与「减弱动态效果」系统设置、亮/暗主题自适应、Windows MUI 首选语言协商，并支持简体中文（`zh-CN`）、台湾繁体（`zh-TW`）、香港繁体（`zh-HK`）与英文（`en-US`）即时切换。
- **安全可逆的 `ExplorerGuard` 与全屏截图避让**：不结束 `explorer.exe`、不篡改 `Winlogon` 注册表，支持单文件内嵌 `tray_tap.dll` 部署与微信/QQ/Snipaste/Windows 截图工具浮层自动无闪烁退让。

## 实机演示

### Windows 11 真机运行实拍（`2K` 桌面实录）

以下截图与动图均直接采集自 Windows 11 真实桌面环境（`2560×1440`）：

![WindowsEx Windows 11 2K 真机桌面全景](docs/assets/live/desktop-2k-clean-overview.png)
*Windows 11 真机运行状态：顶部自适应透明 MenuBar 与实时系统托盘、`ExplorerGuard` 无损隐藏原生任务栏与桌面图标、底部悬浮 Liquid Glass Dock。*

| 神奇灯（Genie）最小化与恢复动效 | Dock 高斯扫掠 · 启动台 · Spotlight 聚焦搜索 |
| :---: | :---: |
| ![真机神奇灯最小化动效](docs/assets/live/live-genie-minimize.gif) | ![真机启动台与聚焦搜索动效](docs/assets/live/live-dock-launchpad-spotlight.gif) |
| **硬件加速神奇灯动效** — 原生 Explorer 窗口沿流体曲线平滑收入 Dock 并弹出恢复。 | **高斯放大 → Launchpad → `Alt+Space` 聚焦搜索** — 物理弹簧放大、多页启动台翻页与实时全局检索。 |

| Dock 多窗口缩略图预览与高斯放大胶囊 | 顶部「工作区」快捷菜单 |
| :---: | :---: |
| ![Dock 多窗口预览条](docs/assets/live/dock-window-preview-stack.png)<br>![Dock 高斯悬停放大提示](docs/assets/live/dock-gaussian-hover-tooltip.png) | ![MenuBar 工作区菜单](docs/assets/live/menubar-workspace-dropdown.png) |
| 悬浮展示同应用多窗口缩略图（含 `已最小化` 标识与红绿灯）及高斯悬停放大胶囊提示。 | 一键呼出聚焦搜索（`Alt+Space`）、自动隐藏程序坞、切换英文界面、任务管理器与系统设置。 |

| 真机控制中心与有线/TUN 代理抽屉 | WPN 分组通知中心与悬浮横幅 |
| :---: | :---: |
| <img src="docs/assets/live/control-center-full-panel.png" width="48%" alt="真机控制中心主面板" /> <img src="docs/assets/live/control-center-ethernet-tun-drawer.png" width="48%" alt="有线网络与 TUN 抽屉" /> | <img src="docs/assets/live/notification-center-grouped.png" width="52%" alt="WPN 分组通知中心" /><br><img src="docs/assets/live/notification-toast-banner.png" width="68%" alt="WPN 悬浮通知横幅" /> |
| 实时亮度/音量调节、`中文 \| EN` 原地切换、CPU/内存读数，以及有线网卡与 `TUN 代理运行中` 状态二级抽屉。 | 无损接管 Windows WPN 推送通知，提供按应用聚合的通知中心与右上角液态玻璃悬浮横幅。 |

### 无头 `wgpu` 渲染管线演示（`shell-app` & `macos-kit-studio`）

以下截图由 `shell-app` 与 `macos-kit-studio` 的无头 `wgpu` 渲染管线直接输出。

### 桌面壳（`shell-app`）

![WindowsEx 桌面全景实机演示](docs/assets/shell-desktop-overview.png)
*`shell-app` 无头实机演示：顶部 MenuBar 与实时系统托盘、底部高斯放大悬浮 Liquid Glass Dock，以及右上角 Sequoia Bento 控制中心。*

| Sequoia Bento 控制中心与二级浮出 Sheet | 深浅主题与无障碍对比（降低透明度） |
| :---: | :---: |
| ![控制中心与二级面板](docs/assets/shell-control-center.png) | ![深色、亮色与降低透明度模式对比](docs/assets/shell-themes-accessibility.png) |
| **主面板 · 蓝牙设备 Sheet · Wi-Fi 密码抽屉** — 单域磨砂玻璃背景、父级景深压暗、实时硬件读数与中文/英文原地切换。 | **暗色玻璃 · 亮色玻璃 · 降低透明度实底** — 自适应深浅背景极性，开启 Windows「降低透明度」后自动切换高对比实色底板。 |

### 桌面小组件与台前调度（`v0.1.9` 无头渲染与全桌面演示）

- **全桌面交互演示视频（`2560×1440 @ 60fps` 无头 `--desktop` 录制）**：[windowsex-v0.1.5-desktop-demo.mp4](docs/assets/live/windowsex-v0.1.5-desktop-demo.mp4) —— 演示智能叠放翻页、叠放编辑、小组件库快速上桌、通透玻璃材质切换、通知中心 4 个附属小组件与息屏单色、控制中心中英切换与 Dock 高斯放大。

![无头全桌面与小组件总览](docs/assets/widgets-desktop-overview.png)
*`--desktop` 无头全桌面渲染：顶部菜单栏 `小组件` 菜单、4 个首发默认小组件 / 智能叠放与底部悬浮 Dock。*

| 11 款内置沙盒小组件全景总览 | 深色 / 亮色 / 减弱透明效果对比 |
| :---: | :---: |
| ![11 款内置小组件全景图](docs/assets/widgets-builtins-showcase.png) | ![桌面小组件深色模式](docs/assets/widgets-desktop-dark.png)<br>![桌面小组件亮色与减弱透明](docs/assets/widgets-desktop-light.png) ![桌面小组件减弱透明](docs/assets/widgets-desktop-rt.png) |
| 时钟、天气、电池、待办、系统遥测、番茄专注、媒体中枢、行情、照片、快捷工具与便签（`rune-script` 沙盒执行）。 | 自适应暗色玻璃、亮色通透玻璃以及 Windows「减弱透明效果」高对比纯色降级渲染。 |

| 小组件库 (`780×540`) 与智能叠放编辑器 | 独立设置 · 通知中心附属 · 台前调度 |
| :---: | :---: |
| <img src="docs/assets/widgets-gallery-dark.png" width="60%" alt="小组件库" /> <img src="docs/assets/widgets-stack-editor-dark.png" width="36%" alt="叠放编辑器" /> | <img src="docs/assets/widgets-settings-dark.png" width="34%" alt="小组件独立设置" /> <img src="docs/assets/widgets-nc-dark.png" width="31%" alt="通知中心附属小组件" /> <img src="docs/assets/stage-manager-cc-dark.png" width="31%" alt="台前调度控制中心" /> |
| 分类/尺寸筛选与拖拽添加小组件库、智能叠放卡片轮播排序器。 | 天气城市检索 / 本地相册配置、通知中心顶部 4 个 `AccRect` 附属小组件（支持 AOD 息屏单色），以及台前调度控制中心卡片。 |

### 设计系统与光学实验室（`macos-kit-studio`）

| 1:1 控件对账台与实时折射测试带 | Liquid Glass 光学与物理实验室（Snell 折射） |
| :---: | :---: |
| ![macos-kit-studio 控件总览](docs/assets/studio-overview-dark.png) | ![macos-kit-studio 光学实验室](docs/assets/studio-optical-lab.png) |
| 纯声明式 Rune `macos-kit` 控件库 1:1 视觉对账，底部附带实时双 Pass `wgpu` 透镜折射交互测试条。 | `Free Lens` 透镜置于 45° 高对比标尺之上，提供 4× 最近邻像素放大镜、实时 UV 偏移读数与 2D Snell 光线截面图。 |

| 亮色主题浮层、通知横幅与 Mini HUD | 中文界面、工具条玻璃孤岛与侧边栏容器 |
| :---: | :---: |
| ![macos-kit-studio 亮色浮层](docs/assets/studio-overlays-light.png) | ![macos-kit-studio 中文容器](docs/assets/studio-containers-zh.png) |
| 亮色主题下的上下文菜单、12 向无缝气泡弹窗、警告框、悬浮通知横幅与音量/亮度 Mini HUD。 | 窗口顶栏红绿灯、离散圆形玻璃工具条孤岛、5 标签检查器与边缘柔和羽化滚动侧边栏（支持 `zh-CN` / `en-US`）。 |

欢迎亲自启动交互式工作台或运行无头渲染命令行体验：

```powershell
# 启动交互式 macos-kit-studio 组件与光学实验室工作台
cargo run --release -p macos-kit-studio

# 或通过无头模式直接渲染光学实验室 PNG 截图
cargo run --release -p macos-kit-studio -- --page motion-lab --dark --lab-backdrop rainbow --lab-specimen free-lens --lab-lock 1.0 --window-size 1440x900 --scale 1.25 --snap optical-lab.png
```

## 工作区结构

全部 Rust crate 位于 `rune-mac-shell/crates/`：

| Crate | 职责 |
|---|---|
| `shell-app` | 主程序入口（`shell-app.exe`）、多窗口事件循环、OS 服务总线与命令行接口 |
| `shell-ui` | 纯声明式 Rune UI 视图层（`#![forbid(unsafe_code)]`，零 `windows*` 依赖）、Token、动效与多语言 |
| `shell-widget-ir` | 纯数据结构与声明式桌面小组件 IR 契约（节点树、布局网格、外观模式、回调 Token 与无害校验） |
| `shell-widgets` | 基于 `rune-script 0.14` 的沙盒脚本小组件运行时、11 款内置 `.rn` 脚本、KV 持久化与 Open-Meteo 网络服务 |
| `shell-compositor` | DirectComposition `HostBackdrop` 圆角矩形玻璃材质、`WM_NCHITTEST` 点击穿透与浮层窗口样式 |
| `shell-win32` | Win32 `ExplorerGuard`、AppBar 工作区预留、窗口追踪、托盘代理/状态融合与高 DPI 图标提取 |
| `macos-kit` | macOS 27 设计系统 Token 与通用 UI 控件库 |
| `macos-optical` | Liquid Glass、渐进模糊、圆锥色轮、Squircle 图标与解析圆点着色器（`WGSL` + 预编译 `DXBC`） |
| `tray-tap-dll` | 极简单线程只读 `Shell_TrayWnd` 托盘旁路探测 DLL（`tray_tap.dll`） |
| `macos-kit-studio` | 控件展示与光学材质调试工作台（`publish = false`） |

## 环境要求

- **操作系统**：Windows 11 x64（22H2–25H2），支持 DirectX 12 的显卡
- **编译环境**：
  - [Rust](https://rustup.rs/) stable 工具链（Edition 2024，Rust 1.85+）
  - Visual Studio Build Tools（勾选 **使用 C++ 的桌面开发** / MSVC）及 Windows 11 SDK
  - 支持子模块的 Git

## 从源码构建

克隆仓库时请附带子模块：

```powershell
git clone --recursive https://github.com/GrenAnHao/WindowsEx.git
cd WindowsEx\rune-mac-shell
```

如果此前克隆时漏掉了子模块参数，可执行：

```powershell
git submodule update --init --recursive
```

直接编译 `shell-app` 即会自动构建并将 `tray_tap.dll` 内嵌进 `shell-app.exe`（若需要在同目录单独生成副本，也可额外加上 `-p tray-tap-dll`）：

```powershell
cargo build --release -p shell-app
```

构建产物位置：
- `rune-mac-shell\target\release\shell-app.exe`（已内嵌 `tray_tap.dll` 的单文件可执行程序）

> **注意：** 为防止 DLL 劫持，`shell-app.exe` 仅优先加载可执行文件同级目录的 `tray_tap.dll`；若同级目录不存在该文件，会自动将内嵌 DLL 释放至 `%LOCALAPPDATA%\rune-mac-shell\bin\` 并加载（绝不搜索 CWD、`%TEMP%` 或 `PATH`）。若希望完全不释放也不加载任何 DLL，可使用 `--no-tray-tap` 启动免注入托盘管线。

## 运行与命令行参数

可直接双击运行 `shell-app.exe`，或在终端中附带参数启动：

```text
shell-app [OPTIONS]
```

| 参数 | 说明 |
|---|---|
| `--keep-taskbar` | 保留原生 Windows 任务栏（安全并排测试模式） |
| `--no-appbar` | 不注册顶部 AppBar，不修改主屏工作区 |
| `--no-tray-tap` | 禁用只读 `tray_tap.dll` 旁路，强制使用零注入托盘管线 |
| `--no-wpn-takeover` | 禁用 WPN 通知横幅接管（启动时清理残留抑制标记） |
| `--hide-desktop-icons` | 运行期间同时隐藏桌面图标（`SysListView32`） |
| `--launcher-hotkey <SPEC>` | 自定义 Spotlight 全局快捷键（默认 `Alt+Space`） |
| `--lang <zh\|en>` | 设置界面语言（持久化到 `%APPDATA%\rune-mac-shell\settings.json`） |
| `--list-tray` | 只读托盘诊断输出（不隐藏任务栏或修改工作区） |
| `--debug-log` | 开启 Release 模式详细日志（写入 `%TEMP%\rune-mac-shell.log`） |
| `--startup-metrics` | 在控制台打印毫秒级冷启动阶段指标 |
| `--benchmark-startup[=MS]` | 执行受控启动性能基准测试并在结束后退出 |
| `-V`, `--version` | 显示版本信息 |
| `-h`, `--help` | 显示命令行帮助 |

**全局快捷键：**
- `Alt + Space`（默认）：打开 / 关闭 Spotlight 搜索
- `Ctrl + Alt + Shift + Q`：紧急逃生键 — 立即恢复 Windows 原生任务栏、桌面图标、工作区与系统通知设置并安全退出

## 安全与杀软误报说明

- **绝不终止 `explorer.exe` / 绝不修改 `Winlogon`**：`ExplorerGuard` 通过安全窗口状态控制隐藏与恢复，正常退出、紧急热键或异常重启自检均会自动还原系统任务栏与原生通知状态。
- **关于 `tray_tap.dll` 提示**：`tray_tap.dll` 仅在 `Shell_TrayWnd` 线程内执行严格只读的 `WH_GETMESSAGE` 与 `SetWindowSubclass` 状态监听，用于实时捕获图标、气泡与动态更新。由于跨线程 `SetWindowsHookExW` 行为可能被部分安全软件启发式拦截，若不希望加载任何 DLL，可使用 `--no-tray-tap` 启动零注入模式。

## 配置与日志路径

- 配置与持久化状态：`%APPDATA%\rune-mac-shell\`（`settings.json`、`motion_config.json`、`tray_layout.json`、`notifications_dismissed.json`、`wpn_suppress.json`）
- 内嵌 DLL 缓存目录（单文件 EXE 且同级无 `tray_tap.dll` 时使用）：`%LOCALAPPDATA%\rune-mac-shell\bin\`
- 诊断日志：`%TEMP%\rune-mac-shell.log`（需启用 `--debug-log`）及 `%TEMP%\rune-mac-shell-freeze.log`

## 致谢

- UI 与图形渲染引擎基于 [Rune](https://github.com/anomalyco/rune)（`anomalyco/rune`，MIT 协议）。

## 许可证与免责声明

本项目基于 [MIT License](LICENSE) 开源。

**免责声明：** WindowsEx 为独立开源项目，与 Apple Inc. 或 Microsoft Corporation 无任何关联、授权或背书关系。"macOS"、"Liquid Glass" 与 "Windows" 均属于各自权利人的注册商标。
