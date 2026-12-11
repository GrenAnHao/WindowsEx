# 更新日志 / Changelog

All notable changes to **WindowsEx (`rune-mac-shell`)** are documented in this file.

---

## [v0.1.5] - 2026-12-11

### 新增桌面小组件系统 / Desktop Widgets System (`shell-widget-ir` + `shell-widgets`)

- **沙盒脚本引擎与纯声明式 IR**：
  - 引入独立纯 Rust crate `shell-widget-ir` 与 `shell-widgets`（`#![forbid(unsafe_code)]`，零 `windows*` 依赖），基于 `rune-script 0.14` 沙盒执行用户与内置 `.rn` 小组件脚本（CPU 指令预算上限、内存隔离与持久化 KV 存储）。
- **11 款开箱即用内置小组件**：
  - `时钟与日程 (clock_calendar)`：60 FPS 平滑扫描秒针表盘、公历月历视图与日程提示。
  - `天气与空气 (weather_air)`：22° 晴雨梯度卡片、逐小时预报条，集成 Open-Meteo 实时天气、空气质量与中文/英文城市检索。
  - `电池与外设 (batteries_devices)`：多设备电量环形进度条、充电状态识别与低电量高亮。
  - `待办事项 (reminders_tasks)`：交互式待办清单勾选与本地 KV 持久化。
  - `系统遥测 (system_pulse)`：CPU、内存、磁盘用量卡片与实时折线走势（零 COM `kernel32` 快速采样）。
  - `番茄专注 (focus_pomodoro)`：25:00 计时圆环、开始/暂停/重置控制与休息切换。
  - `桌面媒体与中枢 (desk_hub)`：媒体播放/切歌控制、最近剪切板与快速工作状态卡片。
  - `行情观察 (stocks_crypto)`：实时涨跌幅追踪、价格走势与自选标的配置。
  - `回忆照片 (photos_memories)`：本地照片路径选择器、异步图像解码与相册轮播。
  - `快捷工具 (shortcuts_quick)`：常用系统操作与自定义命令快捷面板。
  - `便签 (notes_quick)`：桌面轻量便签记录与样式切换。
- **桌面空间编排、智能叠放与 4 种外观模式**：
  - GPU 桌面小组件图层（`shell-compositor/src/desktop_widgets.rs`）支持 `180 DIP` 网格自动吸附、碰撞避让重排与多显示工作区适配。
  - **智能叠放（Smart Stack）**：同尺寸小组件拖拽合叠、鼠标滚轮与指示圆点翻页切换、定时智能轮换。
  - **外观自适应**：支持 `自动（随桌面焦点变化）`、`全彩`、`单色融合（Vibrant）`、`通透玻璃（Clear）` 与 `色调染色（Tinted）` 模式，以及深色 / 浅色 / 减弱透明效果（Reduce Transparency）完整无障碍降级。
- **完整管理界面与无头调试工具链**：
  - **小组件库（`780×540`）**：支持分类侧栏、尺寸筛选（推荐 / 小 / 中 / 大 / 通知中心）、卡片预览交互、拖放上桌与 `+` 一键添加。
  - **智能叠放编辑器（`360×440`）**：可视化卡片轮播、上下排序、启用开关、智能轮换开关与移出到桌面。
  - **独立小组件设置（`380×500`）**：城市搜索、相册路径选择、标的自选与个性配置面板。
  - **通知中心附属小组件**：通知中心顶部新增 4 个 `AccRect` 附属小组件（时钟/天气/设备电量/系统遥测），支持一键切换 `息屏单色（AOD）`。
  - 顶部菜单栏新增 `小组件` 下拉菜单；新增 `--widget-dev`（`Ctrl+Shift+D`）实时检查器与 `--widget-audit <inspect|matrix|sim>` 离线巡检 CLI。

### 单文件 EXE 内嵌 `tray_tap.dll` / Single-File Embedded `tray_tap.dll`

- **编译期内嵌分发**：`shell-app/build.rs` 支持在编译期直接将 `tray_tap.dll` 打包进主程序二进制（并支持通过 `RUNE_EMBED_TRAY_TAP_DLL_PATH` 在 CI/本地构建一致复现）。
- **防劫持与内容寻址释放**：运行时优先检查可执行文件同目录是否存在可信 `tray_tap.dll`；若无外部文件，则自动以内容哈希名称原子写入 `%LOCALAPPDATA%\rune-mac-shell\bin\tray_tap-<sha256_16>.dll` 并自动清理过期版本缓存。
- **按需零写入**：传入 `--no-tray-tap` 或运行任何无头 `--snap` / `--desktop` / `--widget-audit` 模式时，全程零磁盘 DLL 释放。

### 全屏截图工具 Z-Order 自动避让 / Fullscreen Screenshot Overlay Yield

- 新增 `shell-win32::screenshot_overlay` 与 `shell-app::screenshot_yield`，实时识别微信、QQ、Snipaste、PixPin、ShareX、Windows 截图工具（Snipping Tool）、FastStone、Flameshot 等全屏截图浮层。
- 截图期间自动、无闪烁退让 MenuBar、Dock、Popover、桌面小组件与台前调度浮层，确保系统截图选区与标注层完整可用，截图结束即刻平滑恢复。

### 台前调度 (Stage Manager) 3D 飞行过渡与隐身重构 / 3D Flight & Cloak Refactor

- 引入可打断、速度保持的 `ActiveFlightController`（`flight_ctrl.rs`），优化窗口切组与缩略卡片的 3D 飞行过渡连贯性。
- 针对不可预热窗口（ULW / UIPI / GPUI）增加 WGC 帧保持能力，消除切换闪烁。
- 重构双路径零闪烁 `cloak.rs` 隐身控制器，并与桌面小组件底层 Z 序建立稳定协同策略。

### 系统托盘与溢出面板可靠性提升 / System Tray & Overflow UIA Reliability

- 增强 `tray/uia/invoke.rs` 对透明 XAML 浮层（`WS_EX_LAYERED` alpha 0）与溢出图标的探测与调用链路，支持已学习标签持久化，解决 Explorer 托管托盘图标（如 Windows Update）偶发点击无效的问题。
- 优化 `tap_rects.rs` 托盘图标坐标追踪与动态变化收敛。

### 渲染引擎升级、遥测优化、无头全桌面录制与架构模块化

- `vendor/rune` 升级至 upstream `becd42fc6`：空闲帧跳过冗余 SwapChain acquire、预编译 DX12 `uber.fs-k6.dxbc` 着色器、无头视频 `--shutter` 支持等。
- 新增零 COM `kernel32` 快速硬件采样（`sample_fast_cpu_memory_battery`）与本地 UTC 偏移/时区城市推导。
- 将 `shell-ui/colors` 与 `shell-ui/i18n` 拆分为模块化结构；打通 Rune `--desktop` 无头虚拟桌面的完整 MenuBar 触发、弹窗重定位、Widget 交互、快照渲染与 60fps MP4 视频录制。
- **发布产物说明**：同步提供集成内嵌 DLL 的单文件 `WindowsEx-v0.1.5-win64.exe` / `WindowsEx-win64.exe`、完整压缩包 `WindowsEx-v0.1.5-win64.zip`、`SHA256SUMS.txt` 与无头全桌面演示视频 `windowsex-v0.1.5-desktop-demo.mp4`。

---

## [v0.1.4] - 2026-12-10

### 3D 台前调度（Stage Manager）与控制中心交互升级
- **Stage Manager 3D 系统**：
  - 新增 3D 台前调度侧边栏与多种展开模式（默认横向平铺 / 原生微动 / 3D 扇形），提供 Apple / 灵动 / 柔顺三套物理弹簧预设；
  - 实现 1:1 角标聚类分离、单窗抽出与原组回流、物理抬升与半透明轮廓高亮、DirectComposition 合成与 WGC 实时缩略图，以及基于 `WM_INPUT` 的低延迟拖拽协同；
  - 控制中心新增「台前调度」双热区磁贴与二级配置浮窗，并统一为整条卡片悬停高亮（与顶部连接行体验一致）。

### 多语言国际化与 BCP 47 / MUI 标准化
- **繁体中文完整支持**：新增台湾繁体（`zh-TW`）与香港繁体（`zh-HK`）全量界面文案与日期时间格式，控制中心底部升级为 `简 | 台 | 港 | EN` 四段切换器。
- **BCP 47 + RFC 4647 + Windows MUI**：规范 `UiLocale` / `SystemLocale` / `settings.json` / CLI 为标准 BCP 47 标签（`zh-CN`、`zh-TW`、`zh-HK`、`en-US`）并兼容历史短码与地区扩展标签；接入 `GetUserPreferredUILanguages(MUI_LANGUAGE_NAME)` 首选语言列表协商；并将分散文案与格式化统一收口至 `shell-ui::i18n`。

### 浮窗预览、动画稳定与架构治理
- **多窗口扇形预览与电池弹窗**：新增 Dock 多窗口扇形浮动预览卡（Window Fan）与菜单栏电池功耗详情弹窗。
- **体验与稳定性修复**：消除 Genie 最小化/还原末端闪烁、优化 Close-to-Tray 应用唤醒与托盘位置同步，并修复副屏退出后残留空白与原生任务栏恢复问题。
- **源码模块化与自动化 Lint**：完成全工作区源码结构拆分，完善 `architecture_lints` 大小预算与架构红线门禁。

### 发版产物
- GitHub Releases 提供 `WindowsEx-v0.1.4-win64.zip`、`WindowsEx-v0.1.4-win64.exe`、固定链接 `WindowsEx-win64.zip` / `WindowsEx-win64.exe` 及 `SHA256SUMS.txt`。

---

## [v0.1.3] - 2026-12-07

### 动画曲线与观感优化（Genie Window Minimize / Restore）
- **Apple 原生非对称三次贝塞尔曲线**：
  - 最小化采用 `(0.42, 0.0, 0.84, 0.76)`：前段温和收拢轮廓、后段持续加速精准吸入 Dock。
  - 还原采用 `(0.22, 0.42, 0.30, 1.0)`：从 Dock 快速弹出并柔和减速落位至目标窗口矩形，同时保留运行时即时反向打断的临界阻尼弹簧平滑衔接。
- **消除顶边启停顿挫**：在 `shell-compositor` 中为 Genie 网格顶边引入 `ease_in_launch`，让窗口入坞与弹出过渡更加连贯自然。
- **跨 Crate 曲线一致性守护**：在 `shell-app` 集成测试中增加 `genie_fsm_and_compositor_asymmetric_curves_stay_identical`，保障状态机推演与渲染层时间曲线始终一致且不增加 crate 耦合。

### 全项目帧率与时钟调度优化
- **高分辨率定时器与显示器原生刷新率同步**：
  - 新增 `HighResTimerPeriodGuard`（互斥计数 RAII 保护的 `timeBeginPeriod(1)` / `timeEndPeriod(1)`，仅在动画激活期间提升 Windows 时钟精度至 `1 ms`，空闲归零即刻释放）与基于 `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` 的 `HighResWaitTimer`。
  - 新增多显示器刷新率查询 `query_monitor_refresh_period_s`（覆盖 `60–360 Hz`），消除 Genie 叠加层原本 `15.625 ms` 系统时钟量化与双重休眠卡顿。
- **GPU / Win32 热路径优化**：
  - Genie DXGI 交换链升级为三缓冲（`BufferCount: 3`），复用网格顶点行草稿缓冲消除每帧堆分配，并在 `ensure_overlay_z_order` 前置判断跳过冗余 `SetWindowPos`（同时完整保留 4x MSAA 弯曲边缘抗锯齿质量）。
  - `HostBackdropController` 在纯平移（尺寸与圆角未变化）时跳过 D2D `PathGeometry` / `SetPath` 重建。
- **解锁全 UI 高刷响应（保持静止 `0 fps`）**：
  - 移除菜单/弹出面板（`popover`）、Dock、MenuBar、通知横幅（`toast_banner`）、Home Indicator 弹簧及输入框光标在动画激活阶段对 `60 Hz` / `120 Hz` 的硬编码唤醒上限，统一通过 `Duration::ZERO` 交给 Rune `PollPace` 自动对齐显示器原生刷新率。

### 发版产物命名统一
- 统一 GitHub Releases 与本地发布包命名规则为 `WindowsEx-*`：
  - 便携压缩包：`WindowsEx-v0.1.3-win64.zip` 与固定链接 `WindowsEx-win64.zip`（压缩包内主程序统一命名为 `WindowsEx.exe`，同目录附带 `tray_tap.dll`、`CHANGELOG.md`、`README` 与 `LICENSE`）
  - 独立单文件：`WindowsEx-v0.1.3-win64.exe` 与固定链接 `WindowsEx-win64.exe`
  - 校验文件：`SHA256SUMS.txt`
- 更新 `shell-win32` 托盘自过滤判定（`is_self_shell_exe`），统一兼容源码构建名 `shell-app.exe` 与发版名 `WindowsEx.exe` / `WindowsEx-*.exe`。

---

## [v0.1.2] - 2026-12-07

- 发布独立单文件可执行程序支持及一键下载/快速安装文档（中/英文 README），补全实机 2K 桌面截图与动图展示（Genie 最小化、Gaussian Dock、Launchpad、Spotlight、Control Center、`TUN` 抽屉、WPN 分组通知）。

## [v0.1.1] - 2026-12-06

- 初始公开版本发布：基于 Rust、Rune、DirectComposition `HostBackdrop` 与 `wgpu`（DirectX 12）的 Windows 11 macOS Liquid Glass 桌面壳原型、自动化 CI 与 Release 打包流水线。
