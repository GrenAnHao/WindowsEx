# Proposal: 轻量只读托盘旁路（`tray-readonly-tap`）

## Why

在 Win11 25H2（Build 26200.9974）实测中，既有免注入托盘方案与 `replace-explorer-shell` 方案均已触及明确瓶颈：
- **`replace-explorer-shell` 已按 D7 冻结**：替换 `Winlogon\Shell` 不启动 `explorer.exe` 时，`ImmersiveShell` / `twinui.pcshell` 缺失导致 Microsoft Store（`ms-windows-store:`）与系统设置（`ms-settings:`）均无法打开；必须保留 `explorer.exe` 作为系统壳，坚守 Overlay 模式。
- **Overlay 模式下同名 `Shell_TrayWnd` 代理收不到新进程 `Shell_NotifyIconW`**：实测 `shell32.dll` 仅将 `WM_COPYDATA (dwData == 1)` 投递给 `explorer.exe` 的真实 `Shell_TrayWnd`（自建代理即使抢占 `HWND_TOPMOST` 且 `FindWindowW` 返回它，新进程命中仍为 `0`）；仅靠 `NotifyIconSettings` 注册表与 UIA 猜测回调消息存在缺失真实 `uCallbackMessage` / `uVersion`、丢失动态图标像素与 `NIF_INFO` 气泡、以及第三方托盘右键菜单不稳的问题。

我们需要在**保留 `explorer.exe` 原生壳不动**的前提下，引入一个极简、单线程、严格只读、崩溃确定性自卸载的旁路 DLL，在不拦截不修改任何系统消息的前提下实时观测真实 `Shell_TrayWnd` 收到的 `Shell_NotifyIconW`（含图标像素与气泡），并通过命名管道回传给 `rune-mac-shell`，实现全量实时托盘图标、原生级右键菜单与气泡横幅合流。

## What Changes

- **新增独立极简 `cdylib` crate `rune-mac-shell/crates/tray-tap-dll`（产出 `tray_tap.dll`）**：
  - 仅依赖最小 Win32 `windows` feature（`kernel32` / `user32` / `gdi32` / `comctl32`），零 `wgpu` / `rune` / `tokio` 依赖；禁用 `CreateRemoteThread` / `WriteProcessMemory` / PDB 符号 Hook。
  - 通过无管理员权限 `SetWindowsHookExW(WH_GETMESSAGE, ...)` + `PostThreadMessageW(tid, WM_NULL)` 仅进入 `explorer.exe` `Shell_TrayWnd` 单线程，首条消息立刻摘钩并调用 `comctl32::SetWindowSubclass` 只读旁路真实 `Shell_TrayWnd`。
  - **严格只读零阻塞**：仅观测 `WM_COPYDATA (dwData == 1)`，绝不拦截、修改或延迟原消息，立即 `DefSubclassProc`；当 `NIF_ICON` 且 `hIcon != 0` 时在进程内通过黑/白双底 `DrawIconEx` + `GetDIBits` 提取直通 RGBA 像素；经有界非阻塞队列交由独立后台线程写入命名管道。
  - **确定性崩溃自卸载（Watchdog）**：通过共享内存配置（`Local\RuneMacShellTrayTapCfg_<pid>`）绑定宿主 PID、命名管道与关闭事件；Watchdog 线程以 `WaitForMultipleObjects` 同时监听 `OpenProcess(SYNCHRONIZE, host_pid)` 与关闭事件，无论正常退出、热键、panic、任务管理器强杀还是 `Shell_TrayWnd` `WM_DESTROY`，均立即摘除窗口子类、回收后台线程并 `FreeLibraryAndExitThread` 零残留卸载。
- **锁定二进制命名管道 IPC 协议与对端 PID 校验**：
  - 定义逐字节确定的长度前缀二进制帧协议（`Hello` / `NotifyIcon` / `Detached`），宿主侧强制校验 `GetNamedPipeClientProcessId` 必须等于真实 `Shell_TrayWnd` 所属 PID。
- **宿主托盘引擎接入与原生级右键（`crates/shell-win32/src/tray/` + `crates/shell-app`）**：
  - 严守 D4 红线：**不修改 `tray/core.rs` 函数体**。
  - 新增 `tray/tap_protocol.rs`（含 Win11 26200 实测 `SHELLTRAYDATA` 字节偏移解析与真实样本单测）与 `tray/tap_client.rs`（同目录定位 `tray_tap.dll`、命名管道服务、安装钩子、广播 `TaskbarCreated`、监听 `explorer.exe` 重启自动重挂、失败/被拦截时无感降级到既有免注入引擎、句柄等待清理僵尸图标）。
  - 接入 `TrayState` 将旁路事件作为高优先级权威源（含实时直通 RGBA 图标、权威 `uCallbackMessage` 与 `uVersion`）。
  - 强化 `tray/click.rs` / `popup_guard.rs` 与 MenuBar 托盘区交互：点击转发前执行 `AllowSetForegroundWindow(ASFW_ANY)` + `AllowSetForegroundWindow(owner_pid)` + `SetForegroundWindow(icon.hwnd)`，按真实 `uVersion`（v4 vs 经典版）在 MenuBar 图标正下方弹出原生级菜单并支持点空白秒收起；UIPI 跨权限被拦时沿用现有 Tier A UIA 兜底。
  - **气泡合流**：`NIF_INFO` 经既有 `os_services::wpn::balloon::convert_tray_balloon` 送入第 3 步已落地的 `ToastBannerController` 与通知中心，弹出回发 `NIN_BALLOONSHOW`、点击回发 `NIN_BALLOONUSERCLICK`、空正文撤回。
  - **无头安全与回滚开关**：`shell-app` 新增 `--no-tray-tap` CLI 开关；所有无头模式（`--snap` / `--tree` / `--list-windows` / `--desktop` / `--script` 等）绝对不加载 DLL、不广播 `TaskbarCreated`。
  - **架构静态门禁（`architecture_lints.rs`）**：断言 `SetWindowsHookExW` 仅出现在 `tray-tap-dll` 与 `tray/tap_client.rs`、全局禁止 `CreateRemoteThread` / `WriteProcessMemory` 注入、断言 `tray-tap-dll/Cargo.toml` 不含 `wgpu` / `rune`。

## Out of Scope

- 不修改或替换 `Winlogon\Shell`，不终止 `explorer.exe`（`replace-explorer-shell` 保持冻结）。
- 不修改 `crates/shell-win32/src/tray/core.rs` 函数体（保持 D4 红线）。
- 不拦截或篡改 `Shell_TrayWnd` 收到的 `Shell_NotifyIconW` / `Shell_NotifyIconGetRect` / `SHAppBarMessage` 返回值或窗口消息流。
- 不依赖管理员权限、内核驱动或 PDB 符号偏移 Hook；高权限（High IL）应用在当前进程 Medium IL 下的点击限制仍按既有 Tier A UIA / Explorer 兜底处理。

## Capabilities

### New Capabilities
- `tray-readonly-tap`: `explorer.exe` `Shell_TrayWnd` 单线程只读旁路 DLL、崩溃确定性自卸载 Watchdog、命名管道二进制 IPC 协议、宿主权威托盘聚合、原生级右键前台交接、气泡合流与无头/降级安全门禁。

### Modified Capabilities
<!-- 无：openspec/specs/ 下暂无已归档 spec。 -->

## Impact

- **`rune-mac-shell/Cargo.toml` & `rune-mac-shell/crates/tray-tap-dll/`**：新增极简 `cdylib` 成员 crate，编译产出 `tray_tap.dll` 至可执行文件同目录。
- **`rune-mac-shell/crates/shell-win32/src/tray/`**：新增 `tap_protocol.rs`、`tap_client.rs`；扩展 `mod.rs`、`state.rs`、`tracker.rs`、`click.rs`、`popup_guard.rs`；`core.rs` 零改动。
- **`rune-mac-shell/crates/shell-app/`**：`cli.rs` 新增 `--no-tray-tap`；`main.rs` / `app/menubar_compositor.rs` / `state/tray.rs` / `popovers/toast_banner.rs` 接入旁路配置、MenuBar 焦点交互与气泡合流；`tests/architecture_lints.rs` 新增旁路安全静态门禁。
- **风险与兜底**：若杀毒软件拦截 `SetWindowsHookExW` 或 `tray_tap.dll` 缺失，宿主记录告警并自动无感降级到现有免注入 `NotifyIconSettings` + UIA 管线，不影响桌面壳启动与既有功能；若宿主异常崩溃，DLL Watchdog 监听宿主进程句柄立即自卸载，避免拖累 `explorer.exe`。
