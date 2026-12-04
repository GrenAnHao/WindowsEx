# Tasks: 轻量只读托盘旁路（`tray-readonly-tap`）

> 并发拆解约定：阶段 1（`tap-dll`：`crates/tray-tap-dll/`）与阶段 2（`tap-host`：`crates/shell-win32/src/tray/`）共享 `design.md` D2–D4 逐字节锁定的协议与共享内存布局，文件边界完全隔离，可由两位 worker 并行实施；阶段 3 进行 `shell-app` 集成与静态门禁落地；阶段 4 执行全工作区 Tier 3 门禁与真机桌面冒烟。全流程严禁使用裸 `cargo` / `cargo clean`（统一在 `E:\Coding\WindowsEx\rune-mac-shell` 下使用 `cargo gc`），严禁修改 `crates/shell-win32/src/tray/core.rs`，严禁终止 `explorer.exe`。

## 1. 极简只读旁路 DLL（`crates/tray-tap-dll`，可与阶段 2 并行）

- [x] 1.1 创建 `rune-mac-shell/crates/tray-tap-dll/` 独立 `cdylib` crate（`Cargo.toml` 声明 `[lib] name = "tray_tap", crate-type = ["cdylib"]`，仅依赖最小 Win32 `windows` `0.62` features + `windows-core`，严禁 `wgpu`/`rune`/`tokio`/宿主业务 crate 及手写 `#[link]`）与本地 RAII 模块 `src/raii.rs`（集中封装 `OpenProcess(PROCESS_SYNCHRONIZE)`、`GetIconInfo`、`OwnedHandle`、`OwnedMapView`、`OwnedDc`、`OwnedBitmap`、`OwnedIconInfo`），并通过 `cargo gc check -p tray-tap-dll` 验证编译通过。
- [x] 1.2 实现 `src/protocol.rs`（按 `design.md` D2–D4 锁定 `TrayTapActive`、`TrayTapSharedConfig`、`SHELLTRAYDATA` Win11 26200 偏移解析与 16 字节帧头 + `Hello`/`NotifyIcon`/`Detached` 二进制编码）与 `src/icon.rs`（黑/白双底 `DrawIconEx` + `GetDIBits` 进程内直通 RGBA 提取，严禁销毁外部 `HICON`），并在 `src/protocol.rs` / `src/icon.rs` 落地纯 Rust 偏移、编码与双底 alpha 恢复单元测试，验证 `cargo gc test -p tray-tap-dll --lib` 全通过。
- [x] 1.3 实现 `src/subclass.rs`、`src/watchdog.rs` 与 `src/lib.rs`（极简 `DllMain`、导出 `tray_tap_getmsg_proc`、`GetModuleHandleExW(FROM_ADDRESS)` 模块自保、`SetWindowSubclass` 严格只读零阻塞透传 `DefSubclassProc`、容量 256 有界非阻塞队列与后台命名管道发送线程、Watchdog `WaitForMultipleObjects` 同时监听 `OpenProcess(PROCESS_SYNCHRONIZE, host_pid)` + `stop_event` + `destroy_event` 并在 `tray_tid` 确认 `RemoveWindowSubclass` 后执行 `FreeLibraryAndExitThread`，所有 FFI 入口包裹 `catch_unwind`，线程回收严格使用 `handle.join()`），验证 `cargo gc build -p tray-tap-dll` 产出 `target/debug/tray_tap.dll` 且 `cargo gc clippy -p tray-tap-dll --all-targets -- -D warnings` 0 告警。

## 2. 宿主协议、旁路客户端、状态融合与原生级右键（`crates/shell-win32/src/tray/`，严禁改 `core.rs`，可与阶段 1 并行）

- [x] 2.1 新增 `crates/shell-win32/src/tray/tap_protocol.rs`：实现与 `design.md` D2–D4 逐字节对齐的 `TrayTapActive`、`TrayTapSharedConfig`、`SHELLTRAYDATA` 解析器与二进制 IPC 帧编解码器（`TapFrame` / `TapHello` / `TapNotifyIcon` / `TapDetachReason`），落地包含 Win11 26200 实测样本布局（4 字节符号扩展句柄、`dwStateMask`、`NIF_GUID`、`NIF_INFO`、`NIM_SETVERSION`、`hBalloonIcon`、非法 magic/截断/超长载荷/尺寸不匹配拒绝）的单元测试，验证 `cargo gc test -p shell-win32 tap_protocol` 全通过。
- [x] 2.2 新增 `crates/shell-win32/src/tray/tap_client.rs`：实现 `TrayTapClient`（仅定位 `<exe_dir>/tray_tap.dll`、`debug_assertions` 允许回退 `<deps>/../tray_tap.dll`、创建按 PID 隔离命名管道与共享内存、强制校验 `GetNamedPipeClientProcessId == explorer_pid`、安装单线程 `WH_GETMESSAGE` 并在收到 `Hello` 或 1500 ms 超时后立即 `UnhookWindowsHookEx` + `FreeLibrary`、握手后广播 `TaskbarCreated`、DLL 缺失或拦截时记录告警并无感降级、`explorer.exe` 重启自动退避重挂、经 `crate::raii::open_process(PROCESS_SYNCHRONIZE)` 检测并清理崩溃应用僵尸图标）及全局 idempotent `emergency_stop_tray_tap()`（接入 `explorer_guard::emergency_restore_all()`），落地协议/配置/降级状态机测试并通过 `cargo gc test -p shell-win32 tap_client`。
- [x] 2.3 扩展 `crates/shell-win32/src/tray/{mod,state,tracker}.rs`（严守 D4 红线绝不修改 `core.rs`）：将旁路事件作为高优先级权威源融合进 `TrayState`（同步实时直通 RGBA、`uCallbackMessage`、`uVersion`、`dwStateMask` 掩码隐藏态并更新 `record_verified_tray_callback`），导出 `ShellTrayBalloonEvent` 并为 `TrayTracker::start` 增加 `enable_tray_tap: bool` 与 `on_tray_balloon` 回调，确认 `git diff -- crates/shell-win32/src/tray/core.rs` 为空且 `cargo gc test -p shell-win32 tray` 全部相关单测通过。
- [x] 2.4 强化 `crates/shell-win32/src/tray/{popup_guard,click}.rs` 原生级右键前台交接：在 `force_grant_tray_foreground` 前置 `AllowSetForegroundWindow(ASFW_ANY)` + `AllowSetForegroundWindow(owner_pid/tree_pids)` + `SetForegroundWindow(owner_hwnd)`（绝不对隐藏窗调用 `ShowWindow`），确保按旁路权威 `uVersion`（v4 vs 经典版）在 MenuBar 图标正下方锚点投递点击并保持 UIPI `ERROR_ACCESS_DENIED` -> Tier A UIA / Explorer 中继兜底，补充单元测试并通过 `cargo gc test -p shell-win32 tray` 与 `cargo gc clippy -p shell-win32 --all-targets -- -D warnings`。

## 3. `shell-app` 接入、气泡合流、无头门控与静态架构门禁

- [x] 3.1 在 `crates/shell-app/src/cli.rs` 新增 `--no-tray-tap` 回滚参数与帮助文档，在 `crates/shell-app/src/main.rs` 按 `enable_tray_tap = !is_headless && !cli.no_tray_tap && !cli.list_tray` 控制 `TrayTracker` 旁路启用（无头模式零加载 DLL、零创建管道、零广播 `TaskbarCreated`），补充 `cli.rs` 单元测试并通过 `cargo gc test -p shell-app cli`。
- [x] 3.2 在 `crates/shell-app/src/app/{tray_hover,menubar_compositor}.rs` 配合原生级右键前台交接与 MenuBar 托盘区交互：点击托盘图标时取消前序托盘菜单并 0 ms 隐藏 Tooltip、使用物理像素正下方锚点转发点击、确保点空白桌面或 MenuBar 非菜单区可立即收起第三方原生菜单，验证 `cargo gc test -p shell-app tray` 通过。
- [x] 3.3 在 `crates/shell-app/src/{main,popovers/toast_banner}.rs` 接入 `TrayTracker` 的 `on_tray_balloon` 回调：将 `ShellTrayBalloonEvent` 转换为 `os_services::wpn::balloon::TrayBalloon` 并调用 `convert_tray_balloon` 合流至 `ToastBannerController` 与通知中心（展示回发 `NIN_BALLOONSHOW`、点击回发 `NIN_BALLOONUSERCLICK`、关闭/超时回发 `NIN_BALLOONTIMEOUT`、空正文按 `(aumid, tag)` 立即撤回），补充气泡展示/点击/撤回合流单元测试并通过 `cargo gc test -p shell-app balloon`。
- [x] 3.4 在 `crates/shell-app/tests/architecture_lints.rs` 更新并落地旁路静态门禁：允许 `tray-tap-dll/src/raii.rs` 封装 `OpenProcess`/`GetIconInfo`（`VirtualAllocEx` 仍严格仅限 `shell-win32/src/raii`）；新增 `redline_tray_tap_hook_and_injection_boundaries`（全局禁 `CreateRemoteThread`、除冻结 `tray/core.rs` 外全局禁 `WriteProcessMemory`、`WH_GETMESSAGE` 及非低级输入 `SetWindowsHookExW` 仅限 `tray-tap-dll` 与 `tray/tap_client.rs`）与 `redline_tray_tap_dll_minimal_dependencies`（禁止 `wgpu`/`rune`/`tokio`/宿主业务 crate），验证 `cargo gc test -p shell-app --test architecture_lints` 100% 通过。

## 4. 全工作区门禁与真机桌面端验收

- [x] 4.1 执行 Tier 3 全工作区质量门禁：核验 `git diff -- crates/shell-win32/src/tray/core.rs` 为空；执行 `cargo gc clippy --workspace --all-targets -- -D warnings`（0 告警）、`cargo gc test --workspace`（全部单测及 `architecture_lints` 通过，仅记录已知沙盒硬件探针）与 `cargo gc build --release -p tray-tap-dll -p shell-app`（确认输出目录同时包含 `shell-app.exe` 与 `tray_tap.dll`）。
- [x] 4.2 真机 Windows 11 25H2 桌面交互与卸载冒烟：验证 `--list-tray`/`--snap`/`--no-tray-tap` 下 `explorer.exe` 零加载 `tray_tap.dll`；正常模式验证新旧第三方托盘（如微信、火绒、Clash、Electron）实时图标与动态更新、右键菜单在 MenuBar 正下方弹出且点空白秒收起、`NIF_INFO` 气泡合流及点击回调；验证正常退出、`Ctrl+Alt+Shift+Q` 热键恢复与任务管理器强杀 `shell-app.exe` 后，`explorer.exe` 模块列表中零 `tray_tap.dll` 残留且原生壳稳定无异常。（真机 Win11 26200.9974 实测 `--list-tray`/`--no-tray-tap` 零加载、`tray_tap.dll` 首次挂接收到 20 图标、`GeminiAppLauncher` Electron 原生右键菜单正下方弹出与点空白秒收起、`Ctrl+Alt+Shift+Q` 与 `Stop-Process -Force` 强杀 `<1.5s` 零残留卸载 `explorer.exe` PID 不变）
- [x] 4.3 执行 `openspec validate tray-readonly-tap --strict` 并核对全部任务与验收记录闭合。

## Workflow follow-up

- 全部任务（含 4.2 真机验收）通过并经用户确认后，可执行 `openspec archive tray-readonly-tap` 归档本变更并同步规格到 `openspec/specs/tray-readonly-tap/spec.md`。
