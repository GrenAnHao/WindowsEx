# WindowsEx (`rune-mac-shell`)

[English](README.md) | [简体中文](README.zh-CN.md)

面向 Windows 11（22H2–25H2）的 macOS 27 Liquid Glass 桌面壳覆盖层，基于 Rust、[Rune](https://github.com/anomalyco/rune)、DirectComposition `HostBackdrop` 与 `wgpu`（DirectX 12）构建。

![WindowsEx 桌面全景实机演示](docs/assets/shell-desktop-overview.png)
*`shell-app` 无头实机演示：顶部 MenuBar 与实时系统托盘、底部高斯放大悬浮 Liquid Glass Dock，以及右上角 Sequoia Bento 控制中心。*

## 核心特性

- **Liquid Glass MenuBar 与 Dock**：顶部 28 DIP 菜单栏（含 AppBar 工作区预留与实时系统托盘）；底部悬浮 Dock 支持高斯放大动画、弹簧物理交互、智能自动隐藏、全屏窗口避让与图标拖拽固定/重排。
- **控制中心与毛玻璃浮层**：Sequoia Bento 风格控制中心（音量、屏幕亮度、Wi-Fi、蓝牙、GSMTC 媒体播放控制、勿扰模式、CPU/内存实时监控与快捷开关），以及下拉菜单、Window Fan、下载堆叠面板。
- **Spotlight 搜索与启动台**：`Alt + Space` 全局呼出 Spotlight（实时应用/窗口检索与内联表达式计算），支持全屏网格启动台（Apps Launcher）。
- **WPN 系统通知接管与横幅**：低开销监听 Windows 推送通知（WPN）事件与 `wpndatabase.db` 增量读取，提供 Liquid Glass 悬浮通知横幅与通知中心分组管理。
- **多显示器与混合 DPI 支持**：支持副屏独立菜单栏、Dock 跨屏动态迁移、负坐标显示器以及 Per-Monitor DPI v2。
- **无障碍与双语本地化**：完整响应 Windows「降低透明度」与「减弱动态效果」系统设置、亮/暗主题自适应，以及中文（`zh-CN`）/ 英文（`en-US`）无缝切换。
- **安全可逆的 `ExplorerGuard`**：不结束 `explorer.exe`、不篡改 `Winlogon` 注册表，随时可一键无残留还原系统原生状态。

## 实机演示

以下全部截图均由 `shell-app` 与 `macos-kit-studio` 的无头 `wgpu` 渲染管线直接输出。

### 桌面壳（`shell-app`）

| Sequoia Bento 控制中心与二级浮出 Sheet | 深浅主题与无障碍对比（降低透明度） |
| :---: | :---: |
| ![控制中心与二级面板](docs/assets/shell-control-center.png) | ![深色、亮色与降低透明度模式对比](docs/assets/shell-themes-accessibility.png) |
| **主面板 · 蓝牙设备 Sheet · Wi-Fi 密码抽屉** — 单域磨砂玻璃背景、父级景深压暗、实时硬件读数与中文/英文原地切换。 | **暗色玻璃 · 亮色玻璃 · 降低透明度实底** — 自适应深浅背景极性，开启 Windows「降低透明度」后自动切换高对比实色底板。 |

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

编译 Release 版本时请**同时编译 `shell-app` 与 `tray-tap-dll`**，确保 `tray_tap.dll` 位于 `shell-app.exe` 同级目录：

```powershell
cargo build --release -p shell-app -p tray-tap-dll
```

构建产物位置：
- `rune-mac-shell\target\release\shell-app.exe`
- `rune-mac-shell\target\release\tray_tap.dll`

> **注意：** 为防止 DLL 劫持，`shell-app.exe` 只从自身可执行文件同目录加载 `tray_tap.dll`。若未生成或移除该 DLL，主程序仍可正常运行并自动回退至零注入托盘链路。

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
- 诊断日志：`%TEMP%\rune-mac-shell.log`（需启用 `--debug-log`）及 `%TEMP%\rune-mac-shell-freeze.log`

## 致谢

- UI 与图形渲染引擎基于 [Rune](https://github.com/anomalyco/rune)（`anomalyco/rune`，MIT 协议）。

## 许可证与免责声明

本项目基于 [MIT License](LICENSE) 开源。

**免责声明：** WindowsEx 为独立开源项目，与 Apple Inc. 或 Microsoft Corporation 无任何关联、授权或背书关系。"macOS"、"Liquid Glass" 与 "Windows" 均属于各自权利人的注册商标。
