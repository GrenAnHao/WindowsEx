# 更新日志 / Changelog

All notable changes to **WindowsEx (`rune-mac-shell`)** are documented in this file.

---

## [v0.1.9] - 2026-12-25

> 正式稳定版发布：整合 `v0.1.8-dev` 的全部多显示器、DX12、诊断与桌面小组件修复，并新增 Dock 实时窗口预览流、原生 DWM Aero Peek、RDP 流畅度优化与 MSIX/托盘兼容加固。

### 新增功能 / Features

- **Dock 窗口扇面实时 WGC 预览流与 GPU 硬件缩放（`WindowFan`）**：
  - 单窗口与多窗口运行应用悬停即可呼出实时缩略图预览。
  - 新增独立 `Windows.Graphics.Capture` 流工作线程（`window_fan_stream`）与 D3D11 4x4 超采样裁剪缩放器（`WgcThumbnailDownscaler`），按悬停卡 `~30 FPS` / 兄弟卡 `~15 FPS` 零重建直接推送纹理，并在单/多窗口应用悬停时隐藏重复文字 Tooltip。
- **原生 Windows 11 DWM Live Preview（Aero Peek）悬停实景预览**：
  - 新增 `shell-win32::live_peek`（`DwmpActivateLivePreview`），悬停 `WindowFan` 窗口卡片时支持实景预览目标窗口，以及最小化窗口无焦点临时唤醒与离开静默还原。
  - 为 MenuBar、Dock、Popover 与桌面小组件启用 `DWMWA_EXCLUDED_FROM_PEEK` 保持壳层可见，并在 `ExplorerGuard` 与 `LiveServices::drop` 接入紧急退出恢复。

### 性能优化与问题修复 / Improvements & Fixes

- **远程桌面（RDP）与高延迟光标流畅度优化**：
  - 自动检测 RDP 远程会话（`query_is_remote_rdp_session`），在远程桌面、绝对坐标鼠标或稀疏采样下启用 Dock 水平平滑弹簧（`u_c_spring`）与自适应渲染策略。
  - 将核心壳层与浮层窗口调整为 `frame_latency(2)` 并减少 Dock `AnimTick` 空转唤醒。
- **MSIX / UWP 应用启动与固定路径加固**：
  - 识别受保护的 `WindowsApps` 包路径与 MSIX AUMID（`safe_dock_launch_path`、`resolve_target_msix_aumid`），优先通过 AUMID 与 `shell:AppsFolder\<AUMID>` 激活启动。
  - 统一将文件资源管理器历史 `"Finder"` / 空标题规范化为系统原生名称。
- **系统托盘旧协议双击唤醒修复**：
  - 修正 `TrayState` 在 `NIM_ADD` 时误将 `uTimeout` 解析为 `NOTIFYICON_VERSION_3/4` 的问题（仅 `NIM_SETVERSION` 可验证协议版本），修复 AMD Radeon Software 等旧式双击托盘应用无法正常打开的问题。
- **整合 `v0.1.8-dev` 全部修复**：
  - 完整包含 `WindowsEx-rune` DX12 浮层空白修复、常驻透明护盾多屏任务栏防闪烁、纯内核 `SPI_SETWORKAREA` 工作区引擎、一键诊断报告与飞行记录器、最大化窗口避让程序坞选项以及电池/媒体桌面小组件修复。

### 发布产物 / Release Artifacts

- `WindowsEx-v0.1.9-win64.exe` / `WindowsEx-win64.exe`（单文件便携版）
- `WindowsEx-v0.1.9-win64.zip` / `WindowsEx-win64.zip`（发布压缩包）
- `SHA256SUMS.txt`

## [v0.1.8-dev] - 2026-12-17

> 开发预发布版（Pre-release）：汇总 `v0.1.8` 之后的多显示器工作区、DX12 浮层渲染、桌面小组件与一键诊断修复。

### 新增功能 / Features

- **应用图标内嵌与品牌视觉更新**：
  - `shell-app.exe` 编译期正式内嵌 `windowsex-icon.ico` 应用图标资源，同步更新 README 标志与宣传海报。
- **一键诊断报告与飞行记录器（Flight Recorder）**：
  - 新增隐私安全的内存飞行记录器与只读诊断汇总模块（`diag_report`），支持 `--dump-diag` 命令行导出 `%TEMP%\rune-mac-shell-diag.txt`。
  - 在顶部菜单栏菜单与「系统设置」中新增 **「一键导出反馈日志」**、**「复制 Issue 诊断摘要」** 及 **「打开日志文件位置」** 入口。
- **程序坞最大化避让设置**：
  - 系统设置「程序坞」面板新增 **「窗口最大化时自动避让程序坞」** 开关，可按偏好协调保留工作区与自动隐藏行为。

### 性能优化与问题修复 / Improvements & Fixes

- **DX12 浮层渲染与 `WindowsEx-rune` 引擎修复**：
  - 将 `rune-mac-shell/vendor/rune` 子模块切换至 `GrenAnHao/WindowsEx-rune@windowsex-dev`，为 DX12 placed-memory 增加零初始化及显式清零 `Renderer::globals` 尾字节，修复 Popover / Spotlight 偶发空白及 Launchpad 遮罩偏移问题。
  - `macos-optical` 在 `OpticalCompositor::release_gpu` 时保留共享设备缓存，避免重复重建着色器管线。
- **多显示器工作区、全屏生态与 `ExplorerGuard` 重构**：
  - `ExplorerGuard` 引入常驻透明护盾（`tray_cloak`），消除多屏任务栏首启冲突与周期性闪烁。
  - 重构 `appbar` / `workarea` 为纯内核 `SPI_SETWORKAREA` 引擎并统一主屏 AppBar 注册与工作区建立状态，修复显示器热插拔及三屏回归异常。
  - 重写单遍历全屏生态（`window_tracker` / `fullscreen_peek`）与全屏截图浮层提示识别（`screenshot_hints`），增强非全屏状态自愈能力。
- **热路径性能与稳定性加固**：
  - 消除窗口拖拽热路径的 6 处性能瓶颈，序列化 `OpenClipboard` 访问避免并发剪贴板竞争，并精简优化 `tray_guard` 与长函数拆分。
- **桌面小组件修缮**：
  - 修复电池小组件（`batteries_devices`）2x2 布局溢出与蓝牙外设分类及电量读取问题；为 `desk_hub` 歌曲标题全尺寸补齐跑马灯滚动标识，并优化桌面小组件交互一致性。

### 发布产物 / Release Artifacts

- `WindowsEx-v0.1.8-dev-win64.exe` / `WindowsEx-win64.exe`（单文件便携版）
- `WindowsEx-v0.1.8-dev-win64.zip` / `WindowsEx-win64.zip`（发布压缩包）
- `SHA256SUMS.txt`

## [v0.1.8] - 2026-12-15

### 新增功能 / Features

- **游戏模式（Game Mode, #2）**：
  - 在桌面设置「工作区与桌面」与菜单栏快捷「设置」菜单中新增可选「游戏模式」开关（默认关闭，持久化于 `settings.json` schema v7）。
  - 当无边框全屏或独占 D3D 全屏应用/游戏持有前景焦点时，按当前焦点显示器立即隐藏顶部菜单栏、底部程序坞与底部横条，禁用边缘呼出与跨屏 Dock 召唤；切换至桌面、其他显示器或退出游戏后自动恢复。
- **早期崩溃诊断与单实例启动串行化**：
  - 新增 `crash_report`（panic / Ctrl+C / 未处理 Win32 SEH 异常落盘至 `%TEMP%\rune-mac-shell-crash.log`）、主线程 `8 MiB` 栈预留以及 `InstanceStartupLock` 跨进程启动互斥锁，提升冷启动与重复拉起接管的可靠性。

### 性能优化与问题修复 / Improvements & Fixes

- **Dock 多窗口预览缓存（Window Fan）**：
  - 引入共享 WGC D3D11 设备的 LRU 异步缩略图缓存与最小化窗口末帧保留（`window_preview_cache`），提升预览响应速度并统一最小化窗口卡片清晰度。
- **桌面小组件遮挡 `0 Hz` 休眠与沙盒加固**：
  - 桌面小组件画布按显示器感知全屏/最大化窗口遮挡及截图退让并在完全遮挡时停止唤醒；模拟时钟升级为分层刷新（聚焦 `15 Hz` / 非聚焦 `1 Hz` / 遮挡 `0 Hz`）。
  - 加固内置脚本对旧版 `ctx` 字段的兼容性与沙盒缺失索引行号报错，并将小组件布局、动效配置、台前调度配置与内嵌 `tray_tap.dll` 统一改为带短暂重试的原子写盘。
- **AppBar 工作区防漂移**：
  - 新增后台防漂移对账（`workarea_drift`），主屏始终保持正式顶部 AppBar 注册并准确区分最大化窗口（如浏览器）与真实无边框全屏。

### 发布产物 / Release Artifacts

- `WindowsEx-v0.1.8-win64.exe` / `WindowsEx-win64.exe`（单文件便携版）
- `WindowsEx-v0.1.8-win64.zip` / `WindowsEx-win64.zip`（发布压缩包）
- `SHA256SUMS.txt`

## [v0.1.7] - 2026-12-15

### 新增功能 / Features

- **启动台（Launchpad）与独立「系统设置」窗口**：
  - 新增支持搜索/拼音首字母检索、分页切换、打开与关闭过渡动画及可自定义网格行列数（或全屏显示）的 **启动台（Launchpad）**。
  - 新增独立 **系统设置（System Settings）** 窗口，统一管理外观与玻璃、程序坞、菜单栏与托盘、启动台及工作区与桌面选项；修复设置项焦点高亮直角溢出问题，并将原「桌面设置」从程序坞右键抽屉独立拆分为顶部菜单栏小组件右侧的 **「设置」** 快捷菜单与入口。
- **自定义液态玻璃材质、动态效果与工作区策略**：
  - 控制中心与系统设置新增毛玻璃效果切换（**液态玻璃 / 轻量模糊 / 半透明 / 纯色**）、模糊强度百分比、玻璃边缘折射强度以及窗口缩放动画样式（**神奇效果 / 缩放 / 淡入淡出 / 关闭**）自定义。
  - 菜单栏（Finder）支持自定义右侧应用托盘图标间距，移除托盘图标悬停圆形底板。
  - 新增工作区保留策略选项，支持在程序坞或菜单栏自动隐藏时释放底部/顶部区域，允许最大化窗口完全使用该空间。
- **桌面小组件 2.0 升级**：
  - 同类型小组件支持多实例完全独立配置与状态存储，互不干扰。
  - **天气（Weather）**：大号组件完整展示 7 天预报（补全周六/周日），消除底部大面积空白。
  - **媒体中枢（Desk Hub）**：支持读取 Windows SMTC 正在播放曲目的专辑封面；移植封面动态取色渐变背景算法；优化播放/暂停等按钮的即时状态同步与三尺寸居中按键排布（移除大号底部的冗余系统音量条）。
  - **速记备忘录（Notes Quick）**：重构为亮黄窄顶栏 + 纯白标题/实心文件夹图标（全亮暗主题一致）+ 桌面直接实时编辑（支持 IME 提交与点击桌面/失焦自动保存），放大复制与清空图标并自动在 2 秒后隐藏“已复制”提示。
  - **交互与手势反馈**：增强所有交互式小组件内部控件的悬停与按压反馈。

### 问题修复 / Fixes

- **窗口激活与台前调度（Stage Manager）**：
  - 修复微信、Chrome 等应用点击窗口关闭（×）隐藏/退出后，通过程序坞点击无法正确唤醒或错误弹出的问题。
  - 修复非最大化打开的窗口在最大化后被台前调度侧边栏遮挡的问题。
- **顶栏、全屏与 Dock 动画稳定性**：
  - 解决顶栏反复弹闪、全屏应用切换 3 次后顶栏卡住不自动收起，以及切换模糊效果导致未响应卡死的问题。
  - 修复 Dock 鼠标悬停缩放动画丢失的问题。

### 发布产物 / Release Artifacts

- `WindowsEx-v0.1.7-win64.exe` / `WindowsEx-win64.exe`（单文件便携版）
- `WindowsEx-v0.1.7-win64.zip` / `WindowsEx-win64.zip`（发布压缩包）
- `SHA256SUMS.txt`

## [v0.1.6] - 2026-12-12

### 全 10 Crate 系统底层与内存安全加固 / Workspace-Wide Memory & Win32 Safety Hardening

- **异步管道与注入卸载零悬垂防护（`shell-win32` + `tray-tap-dll`）**：
  - `pipe_io` 引入 `OverlappedIoGuard` RAII 守卫，覆盖所有提前返回与栈展开路径的 `CancelIoEx` + `GetOverlappedResult`（含 `ERROR_IO_INCOMPLETE` 排空），杜绝栈上 `OVERLAPPED` 生命周期结束后的异步内核写入隐患。
  - `tray-tap-dll` 重排自卸载静默屏障：先等待 `in_flight_callbacks() == 0`，再校验同步 `SendMessageTimeoutW(WM_NULL)` 返回值，随后经 `PostThreadMessageW` 排空 `WH_GETMESSAGE` 钩子栈帧并二次复核后才安全卸载；跨进程共享内存全面移除 `&[u8]` 切片别名，切换为原子指针 + Seqlock 快照读取并按 `host_pid` 缓存只读映射视图。
- **Win32 子类化、FFI 异常边界与跨安全桌面状态自愈（`shell-compositor` + `shell-win32` + `shell-app`）**：
  - 全部 `SUBCLASSPROC` 持有栈帧级 `Arc` 保活并记录 `owner_tid` 实现跨线程安全解绑；所有 `extern "system"` Win32 回调（含 Stage Manager 双 `WndProc`、低级键盘钩子与 `WinEventProc`）统一补齐 `catch_unwind`（保持 `WinEventProc` 首行快速过滤红线），并将 `WM_NCCREATE` 规范委托给 `DefWindowProcW`。
  - 修复 `Win+L` 锁屏或 UAC 安全桌面切换吞掉 `VK_LWIN` 抬起事件后误拦截普通 `'X'` 键的粘滞问题；统一 32 位 `HWND` 无符号零扩展（`u32 as usize as isize`）消除高位句柄符号扩展失配；修复 Genie 神奇灯 `GENIE_HLSL` 预乘 Alpha 丢失与无句柄过滤 `PeekMessageW` 误吞消息问题。
- **小组件沙盒防爆与 IR 边界消毒（`shell-widget-ir` + `shell-widgets` + `shell-ui`）**：
  - 新增 `WidgetTree::sanitize` / `WidgetBackground::sanitize` 与 `MAX_WIDGET_*` 常量，在 IR 解码与图表渲染双端递归清洗全 17 种节点的 `NaN` / `±Infinity` 非有限浮点数并约束数值区间；`ir_decode` 引入全局 `512` 节点递减预算与 `Ref<Object>` 零拷贝借用，彻底拦截共享引用构造的 `$2^{24}$` 指数级 DAG 内存炸弹；函数探测升级为 `Vm::lookup_function` 精确符号查询，并将宿主日志动态路由至每实例独立槽位以安全共享编译缓存。

### 光学材质与设计组件美学精修 / Liquid Glass Optical & `macos-kit` Polish

- **液态透镜折射与无障碍开关精调（`macos-optical` + `macos-kit`）**：
  - 重构 `MagnifyLens`（按压态开关液态水滴透镜）边缘折射与内壁混合算法，彻底消除亮/暗色下的白环、黑洞伪影与电光青霓虹噪边；在 Windows「降低透明度（Reduce Transparency）」模式下收敛按压白块至滑轨内部并强化开/关轨道辨识度。
  - 修复 `MacSegmentedControl` 首帧高亮胶囊定位漂移；优化亮/暗色浮层背景透色平衡与低色度暗部抖动噪点；精修 `MacTooltip`、`MacMenuItem`、`MacPopover` 及无框斑马纹表格的 HIG 留白与图标统一性，并为毛玻璃合成通道接入局部 Scissor 裁剪降低 GPU 填充开销。

### 桌面 Shell 全场景三态视觉与交互升级 / Shell Three-State Visual & UX Refinement

- **实机全表面亮/暗主题与降低透明度实时联动（`shell-app` + `shell-ui`）**：
  - 启动及系统个性化变更时自动将亮/暗主题、`MotionConfig`、`Reduce Motion` 与 `Reduce Transparency` 实时扇出至主/副屏全部 `MenuBar`、`Dock`、`Popover`、`Spotlight`、`AppsLauncher` 与 `VolumeHud`，并在切换「降低透明度」时即时隐藏或恢复已打开浮层的 DComp 宿主模糊。
- **MenuBar、Dock、控制中心与菜单排版打磨（`shell-ui`）**：
  - **MenuBar**：底部分割线改为绝对定位，恢复内容区完整 `28 DIP` 垂直对称居中；全栏胶囊统一为 `22 DIP` 高度与同心 `5 DIP` 圆角（上下各留 `3 DIP` 呼吸边），应用名升级为 `700` 粗体并补齐 `1px` 护眼微阴影，彩色托盘图标补齐连续圆角裁剪。
  - **Dock 与 Tooltip**：修复亮色模式下分隔竖线隐形问题（改用 `LinearBurn` 深色细线），恢复暗色鱼眼 Tooltip 半透明磨砂质感、高光微边与柔顺淡出，并引入 $C^1$ 双曲正切边界柔化消除首尾边缘跳变。
  - **控制中心与下拉菜单**：控制中心左列五枚圆形印章锁齐 `X = 24 DIP` 轴线，亮度与音量升级为首尾 `244 DIP` 完全对齐的纯白填充滑轨，修复亮色模式遥测竖分割线反色并收敛底栏至紧凑 `34 DIP`；下拉菜单 `Win+I` 等组合快捷键改为紧凑自然字宽右对齐，无勾选项菜单自动折叠左侧空白勾选槽，移除「退出 Rune Shell」常驻刺眼红色警示态；无头 `--snap` 弹窗画布支持按场景内容（如级联二级子菜单与小组件画廊）动态扩容零裁切。
- **桌面小组件与 Stage Manager 3D 细节精修**：
  - 提升暗色桌面小组件玻璃底板对比度（达标 $\ge 4.62:1$），收缩模拟时钟数字圈半径避免 `"10"`/`"11"` 压撞刻度，修复 `ICON_CHECK_CIRCLE` 镂空勾号与等宽数字 `tnum` 排版；优化 `stocks_crypto`、`photos_memories`、`batteries_devices`、`weather_air`、`reminders_tasks` 内置脚本文案、夜间配色与空状态引导；Stage Manager 3D 卡片着色器（WGSL + HLSL）同步补齐亮色微轮廓线与降低透明度高对比实底描边。

### 多屏桌面小组件、交互竞态修复与空闲低功耗治理 / Multi-Monitor Widgets & Idle Power Optimization

- **多显示器桌面小组件与台前调度演进**：支持跨多显示器独立桌面小组件表面、跨屏弹窗路由与智能叠放（`multi_monitor_host`、`monitor_surfaces`、`popover_routing`、`smart_stack`），并拆分重构 Stage Manager 飞行发射与侧栏输入处理模块。
- **空闲 0Hz 休眠与热路径减负**：移除全屏应用运行时的 `50Hz` 空闲轮询与无鼠标移动时的 `180ms` 沉浸式探测；移除 `widget-worker` 无脏 KV 时的 `250ms` 唤醒上限使其真正进入 `0Hz` 休眠，支持按变更脚本路径精准热重载与隐藏实例延迟编译；托盘悬停探测前置 `35ms` 首行节流与 `2s` TTL 缓存；低级键盘钩子回调解耦至独立工作线程并将空闲等待放宽至 `120ms`。
- **高频 UI 与网络鲁棒性优化**：`AppsLauncher` 实现按可视行窗口的真视口虚拟化与预缓存检索串；`PopoverState::photo_cache` 增加 16 项上限 LRU 淘汰并在关闭时自动释放纹素内存；菜单确认闪烁期切页自动提交挂起动作；`SwrNetService` 升级为双阻塞工作线程、隔离网络失败状态（不再将空响应缓存为 `"fresh"`）并唤醒全部并发等待实例；天气自动定位与城市搜索补齐 `AtomicU64` 代数守卫。

### 发布产物 / Release Artifacts

- GitHub Releases 提供单文件内嵌版 `WindowsEx-v0.1.6-win64.exe`（及固定链接 `WindowsEx-win64.exe`）、完整便携压缩包 `WindowsEx-v0.1.6-win64.zip`（及固定链接 `WindowsEx-win64.zip`）、校验文件 `SHA256SUMS.txt` 与全桌面演示视频。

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
