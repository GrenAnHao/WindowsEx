# 更新日志 / Changelog

All notable changes to **WindowsEx (`rune-mac-shell`)** are documented in this file.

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
