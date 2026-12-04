# Specification: `tray-readonly-tap`

## Purpose

在保留 `explorer.exe` 原生系统壳（Overlay 模式）且绝不拦截或修改系统托盘消息流的前提下，通过极简单线程只读旁路 DLL（`tray_tap.dll`）、确定性崩溃自卸载看门狗（Watchdog）、经对端 PID 鉴权的二进制命名管道 IPC 协议及宿主权威托盘引擎接入，在 Windows 11 25H2（Build 26200+）上为 `rune-mac-shell` 提供全量实时第三方托盘图标、动态 RGBA 像素、权威 `uCallbackMessage` / `uVersion`、原生级右键菜单前台交接与 `NIF_INFO` 气泡横幅合流，同时具备杀软拦截无感降级、无头安全与架构静态门禁保障。

## ADDED Requirements

### Requirement: 单线程极简只读旁路 DLL 与零干扰消息观测
系统 SHALL 新增独立 `cdylib` crate `rune-mac-shell/crates/tray-tap-dll`（仅依赖最小 Win32 API，禁止 `wgpu`/`rune`/`tokio` 与 `CreateRemoteThread`/`WriteProcessMemory`）。宿主 SHALL 仅对 `explorer.exe` `Shell_TrayWnd` 所属单线程安装 `WH_GETMESSAGE` 钩子，首条消息后 DLL 自增模块引用并调用 `SetWindowSubclass`，宿主收到 `Hello` 或超时后立即摘钩。子类回调 MUST 严格只读观测 `WM_COPYDATA (dwData == 1)`，经有界非阻塞队列交由后台线程写管道，并始终原样返回 `DefSubclassProc`。

#### Scenario: 正常挂载并零干扰透传 Shell_TrayWnd 消息
- **WHEN** 宿主定位到真实 `Shell_TrayWnd` 窗口及其所属线程 `tray_tid`，写入共享内存配置后安装单线程 `WH_GETMESSAGE` 并投递 `WM_NULL`
- **THEN** `tray_tap.dll` 仅在 `tray_tid` 内自增模块引用并成功调用 `SetWindowSubclass`，向命名管道发送 `Hello` 帧，宿主收到 `Hello` 后立即调用 `UnhookWindowsHookEx`
- **AND** 后续每条到达 `Shell_TrayWnd` 的 `WM_COPYDATA (dwData == 1)` 与非托盘消息均被原样交由 `DefSubclassProc` 返回，原有返回值、顺序与 `explorer.exe` 原生行为零变化

#### Scenario: 后台管道慢消费或队列满时绝不阻塞 explorer.exe UI 线程
- **WHEN** 命名管道消费缓慢或短暂背压导致有界非阻塞事件队列已满，且 `Shell_TrayWnd` 持续收到新的 `WM_COPYDATA` 托盘更新
- **THEN** 子类回调按有界队列策略立即丢弃溢出帧并在微秒级返回 `DefSubclassProc`，不得在 `tray_tid` 上发生任何阻塞等待、磁盘 I/O 或跨进程同步调用

### Requirement: Win11 26200 SHELLTRAYDATA 精确解码与进程内双底 RGBA 提取
`tray_tap.dll` 与宿主 `tap_protocol.rs` SHALL 按 `design.md` D2 锁定的 Win11 26200 x64 `SHELLTRAYDATA` 精确字节偏移解码 `WM_COPYDATA (dwData == 1)`（校验 `dwMagic == 0x34753423`、`cbData >= 40`，对 4 字节 `hWnd`/`hIcon`/`hBalloonIcon` 执行符号扩展）。当 `uFlags & NIF_ICON != 0` 且 `hIcon != 0` 时，DLL SHALL 在进程内经黑/白双底 `DrawIconEx` + `GetDIBits` 提取直通 RGBA 像素（尺寸 `<= 64×64`），且 MUST NOT 销毁任何外部应用拥有的原始 `HICON`。

#### Scenario: 解码真实 Win11 26200 x64 4 字节句柄与完整字段
- **WHEN** `Shell_TrayWnd` 收到 `cbData >= 960`、`dwMagic == 0x34753423` 且高位符号位为 1 的 32 位 `hWnd`/`hIcon` 样本载荷
- **THEN** 解码器将 4 字节 `hWnd` 与 `hIcon` 符号扩展为正确的 64 位句柄值，完整提取 `dwMessage`、`uID`、`uFlags`、`uCallbackMessage`、`szTip`、`dwState`、`dwStateMask`、`szInfo`、`uTimeoutOrVersion`、`szInfoTitle`、`dwInfoFlags` 与 `guidItem`

#### Scenario: 进程内双底提取动态图标 RGBA 且不破坏源 HICON
- **WHEN** 应用通过 `NIM_ADD` 或 `NIM_MODIFY` 携带 `NIF_ICON` 与有效 `hIcon`（含半透明/无 alpha 掩码传统图标）
- **THEN** `tray_tap.dll` 通过黑底与白底双次 `DrawIconEx` 恢复每像素真实透明通道与直通 RGB，随 `NotifyIcon` 帧发送 RGBA 字节流，并在完成后释放自建 DC/DIB 而不调用 `DestroyIcon(hIcon)`

#### Scenario: 异常截断缓冲区或非法 magic 安全忽略
- **WHEN** `WM_COPYDATA (dwData == 1)` 的 `cbData < 40` 或 `dwMagic != 0x34753423` 或 `lpData == NULL`
- **THEN** 旁路直接跳过事件采样并原样调用 `DefSubclassProc`，不得发生越界读取或 panic 跨越 FFI 边界

### Requirement: 确定性崩溃自卸载看门狗（Watchdog）
`tray_tap.dll` SHALL 经共享内存绑定宿主 PID、命名管道与关闭事件，并启动独立 Watchdog 线程通过 `WaitForMultipleObjects` 同时监听宿主进程 `SYNCHRONIZE` 句柄、关闭事件与窗口销毁事件。无论正常退出、紧急热键、panic、强杀进程还是 `Shell_TrayWnd` 销毁，Watchdog MUST 确认在 `tray_tid` 上完成 `RemoveWindowSubclass`、排空关闭发送线程并释放全部内核句柄后，调用 `FreeLibraryAndExitThread` 实现零残留卸载。

#### Scenario: 宿主正常退出或触发紧急恢复热键时零残留卸载
- **WHEN** `rune-mac-shell` 正常退出或执行 `emergency_restore_all()` 触发 `Local\RuneMacShellTrayTapStop_<host_pid>` 关闭事件
- **THEN** Watchdog 唤醒并向 `Shell_TrayWnd` 投递自定义卸载消息 `WM_TRAY_TAP_DETACH`，在 `tray_tid` 上完成 `RemoveWindowSubclass`，后台发送线程尽力发送 `Detached(HostStopEvent)` 并退出，随后 `FreeLibraryAndExitThread` 将 `tray_tap.dll` 从 `explorer.exe` 模块列表中完全卸载

#### Scenario: 宿主被任务管理器强杀或异常崩溃时自动自卸载
- **WHEN** `shell-app.exe` 进程被 `TerminateProcess` 强制终止且未及触发关闭事件
- **THEN** 内核立即将 Watchdog 持有的宿主进程 `SYNCHRONIZE` 句柄置为有信号，Watchdog 在毫秒级内完成子类摘除、资源回收与 `FreeLibraryAndExitThread`，`explorer.exe` 保持稳定运行且不残留 `tray_tap.dll` 模块或子类链

#### Scenario: 严禁在子类未摘除前提前卸载 DLL 代码页
- **WHEN** Watchdog 收到退出信号且 `IsWindow(target_hwnd)` 仍为真但 `WM_TRAY_TAP_DETACH` 尚未在 `tray_tid` 上执行完毕
- **THEN** Watchdog MUST 等待 `tray_tid` 确认 `RemoveWindowSubclass` 完成（或 `IsWindow(target_hwnd)` 变为假）后方可调用 `FreeLibraryAndExitThread`，避免 `explorer.exe` 跳转到已卸载代码页引发崩溃

### Requirement: 经对端 PID 鉴权的二进制命名管道 IPC 协议
`tray_tap.dll` 与宿主 `tap_client.rs` SHALL 通过按宿主 PID 隔离的命名管道（`\\.\pipe\rune-mac-shell-tray-tap-<host_pid>`）传输 16 字节 Little-Endian 帧头（`magic = "RTAP"`、`version = 1`、`kind`、`payload_len <= 262_144`、`seq`）与类型化载荷（`Hello` / `NotifyIcon` / `Detached`）。宿主接受连接后、读取任何字节前 MUST 校验 `GetNamedPipeClientProcessId == explorer_tray_pid`，校验或帧解码失败 SHALL 立即断开连接并告警。

#### Scenario: 合法 explorer.exe 连接完成握手并连续回传事件
- **WHEN** `explorer.exe` 内的 `tray_tap.dll` 连接到 `\\.\pipe\rune-mac-shell-tray-tap-<host_pid>` 并发送 `Hello` 与 `NotifyIcon` 帧
- **THEN** 宿主校验 `GetNamedPipeClientProcessId == explorer_tray_pid` 通过后，按帧头精确解码 `Hello` 与后续 `NotifyIcon` 事件并递交至托盘状态聚合器

#### Scenario: 拒绝非 explorer.exe 进程的伪造管道连接
- **WHEN** 任意非 `Shell_TrayWnd` 所属 PID 的进程尝试连接 `\\.\pipe\rune-mac-shell-tray-tap-<host_pid>`
- **THEN** 宿主 `GetNamedPipeClientProcessId` 校验失败，立即断开并关闭该管道实例，绝不解析其发送的任何字节，且记录告警日志

#### Scenario: 拒绝超长或损坏二进制帧
- **WHEN** 管道对端发来非法 `magic`、不支持的 `version`、`payload_len > 262_144` 或 `rgba_len != icon_width * icon_height * 4` 的损坏帧
- **THEN** 解码器返回明确协议错误并安全重置连接，绝不引发内存越界分配或进程 panic

### Requirement: 宿主权威托盘状态融合与无感免注入降级
宿主 `shell-win32/src/tray/` SHALL 新增 `tap_protocol.rs` 与 `tap_client.rs`，严禁修改 `tray/core.rs` 函数体。旁路握手成功后宿主广播 `TaskbarCreated`，并将旁路事件（实时直通 RGBA、权威 `uCallbackMessage`/`uVersion`、按 `dwStateMask` 更新的隐藏态）作为最高优先级权威源融合进 `TrayState`。若 `tray_tap.dll` 缺失、挂钩被拦截或握手超时，宿主 SHALL 告警并自动无感降级到既有 `NotifyIconSettings` + UIA 管线。

#### Scenario: 旁路活跃时优先采纳权威回调与实时像素
- **WHEN** 第三方应用在旁路挂载后或 `TaskbarCreated` 广播后调用 `Shell_NotifyIconW(NIM_ADD / NIM_MODIFY / NIM_SETVERSION)`
- **THEN** `TrayState` 立即以旁路提供的 `uCallbackMessage`、`uVersion`、`tooltip`、`dwState`（尊重 `dwStateMask` 与 `NIS_HIDDEN`）及 RGBA 像素更新对应 `(owner_hwnd, uid)` 条目，并刷新所有监视器上的 MenuBar 托盘槽位

#### Scenario: DLL 缺失或安全软件拦截钩子时无感降级
- **WHEN** 运行目录不存在 `tray_tap.dll`，或 `SetWindowsHookExW(WH_GETMESSAGE, ...)` 返回错误，或 1500 ms 内未收到 `Hello` 握手帧
- **THEN** `tap_client` 清理挂钩与管道资源、记录明确告警日志并切换到降级态，既有 `NotifyIconSettings` + UIA 托盘引擎继续工作且不阻断桌面壳渲染

#### Scenario: 严格保持 tray/core.rs 零修改
- **WHEN** 完成本变更的全部宿主接入与重构
- **THEN** `crates/shell-win32/src/tray/core.rs` 的源码与函数体保持 100% 不变

### Requirement: Explorer 重启自动重挂与进程退出僵尸图标清理
宿主 `tap_client` SHALL 持续监测 `explorer.exe` 重启（包括 `Shell_TrayWnd` 销毁、`Detached(TrayWindowDestroyed)` 或新 `Shell_TrayWnd` 出现）并自动重建管道与重新挂载 `tray_tap.dll`。同时，宿主 SHALL 通过 `shell_win32::raii::open_process(PROCESS_SYNCHRONIZE)` 或窗口存活检查及时清理异常退出而未发 `NIM_DELETE` 的僵尸托盘图标。

#### Scenario: explorer.exe 重启后自动重挂并恢复实时观测
- **WHEN** 系统中的 `explorer.exe` 意外重启并创建了新的 `Shell_TrayWnd`（新 `HWND` / 新 `PID`）
- **THEN** 宿主检测到旧连接断开后等待新 `Shell_TrayWnd` 就绪，自动更新共享内存与命名管道白名单 PID，重新挂载 `tray_tap.dll` 并恢复实时托盘事件流

#### Scenario: 托盘应用异常退出未发 NIM_DELETE 时及时移除僵尸图标
- **WHEN** 某个由旁路记录的托盘应用进程意外崩溃退出而未发送 `NIM_DELETE`
- **THEN** 宿主通过其进程 `SYNCHRONIZE` 句柄或 `!IsWindow(owner_hwnd)` 检测到宿主消亡，自动从 `TrayState` 移除该僵尸图标并刷新 MenuBar

### Requirement: 原生级右键前台交接与 MenuBar 托盘区交互
宿主 `tray/click.rs`、`tray/popup_guard.rs` 与 MenuBar 托盘区点击链路 SHALL 在转发点击前执行 `AllowSetForegroundWindow(ASFW_ANY)`、`AllowSetForegroundWindow(owner_pid)` 与 `SetForegroundWindow(icon.hwnd)`（绝不 `ShowWindow`），并按权威 `uVersion`（`NOTIFYICON_VERSION_4` 或经典版）在 MenuBar 图标正下方锚点投递消息；若跨权限被 UIPI 拒绝（`ERROR_ACCESS_DENIED`），SHALL 沿用既有 Tier A UIA / Explorer 中继兜底。

#### Scenario: 常规与多进程托盘应用右键菜单贴合弹出且点空白秒收起
- **WHEN** 用户在 MenuBar 右键点击由旁路获知权威 `uCallbackMessage` 与 `uVersion` 的第三方应用图标（如 Electron、Qt、安全软件托盘）
- **THEN** 宿主完成 `ASFW_ANY` + `owner_pid` 前台授权与 `SetForegroundWindow(icon.hwnd)` 后按真实协议版本转发右键消息，应用原生菜单在 MenuBar 图标正下方弹出
- **AND** 用户点击桌面空白处、其他窗口或 MenuBar 非菜单区域时，该原生菜单立即收起且不残留

#### Scenario: 高权限应用跨 IL 被 UIPI 拦截时平滑回落 UIA 兜底
- **WHEN** `PostMessageW` 向高权限（High IL）托盘窗口转发点击返回 `ERROR_ACCESS_DENIED`
- **THEN** 点击管线沿用现有 Tier A UIA / Explorer 中继兜底路径，不产生未处理错误或启动新的应用实例

### Requirement: 托盘 NIF_INFO 气泡与 WPN 通知横幅合流
当旁路观测到携带 `NIF_INFO` 标志的 `NotifyIcon` 事件时，宿主 SHALL 经既有 `os_services::wpn::balloon::convert_tray_balloon` 合流至 `ToastBannerController` 与通知中心：非空正文弹出毛玻璃横幅并按真实 `uVersion` 回发 `NIN_BALLOONSHOW` / 点击回发 `NIN_BALLOONUSERCLICK` / 超时关闭回发 `NIN_BALLOONTIMEOUT`；空正文撤回对应 `(owner_hwnd, uid)` 的活跃横幅。

#### Scenario: 收到非空 NIF_INFO 气泡弹出横幅并回发完整回调
- **WHEN** 旁路回传 `uFlags & NIF_INFO != 0` 且 `szInfo` 非空的 `NotifyIcon` 事件
- **THEN** 宿主经 `convert_tray_balloon` 产出 `TrayBalloonAction::Show`，交由 `ToastBannerController` 渲染横幅并同步写入通知中心，横幅呈现后向目标 `owner_hwnd` 按真实 `uVersion` 回发 `NIN_BALLOONSHOW`
- **AND** 用户点击该横幅时按真实 `uVersion` 回发 `NIN_BALLOONUSERCLICK`

#### Scenario: 收到空正文 NIF_INFO 立即撤回活跃气泡横幅
- **WHEN** 旁路回传 `uFlags & NIF_INFO != 0` 且 `szInfo` 为空字符串的 `NotifyIcon` 事件
- **THEN** `convert_tray_balloon` 产出 `TrayBalloonAction::Withdraw`，`ToastBannerController` 立即撤回该 `(owner_hwnd, uid)` 对应的活跃通知横幅

### Requirement: 无头安全、CLI 回滚开关与静态架构门禁
`shell-app` SHALL 提供 `--no-tray-tap` CLI 回滚开关；在 `--no-tray-tap` 或任意无头/诊断/快照模式下，宿主 MUST NOT 加载 `tray_tap.dll`、创建共享内存/命名管道、安装 `WH_GETMESSAGE` 或广播 `TaskbarCreated`。同时 `crates/shell-app/tests/architecture_lints.rs` SHALL 静态门禁校验注入 API、依赖最小化与 RAII 边界。

#### Scenario: `--no-tray-tap` 与无头模式下零旁路副作用
- **WHEN** 使用 `--no-tray-tap` 或 `--snap` / `--list-tray` / `--tree` 等无头参数启动 `shell-app`
- **THEN** `TapClient` 保持禁用状态，零 `LoadLibraryExW("tray_tap.dll")`、零 `SetWindowsHookExW(WH_GETMESSAGE, ...)`、零命名管道创建且零 `TaskbarCreated` 广播

#### Scenario: 静态架构门禁守护注入与依赖红线
- **WHEN** 运行 `cargo gc test -p shell-app --test architecture_lints`
- **THEN** 静态门禁验证全局禁止 `CreateRemoteThread`、除冻结 `tray/core.rs` 外全局禁止 `WriteProcessMemory`、`WH_GETMESSAGE` 及非低级输入 `SetWindowsHookExW` 仅限 `tray-tap-dll` 与 `tray/tap_client.rs`、`tray-tap-dll/Cargo.toml` 禁止依赖 `wgpu`/`rune`/`tokio`/宿主业务 crate，且 `OpenProcess`/`GetIconInfo` 仅封装在 RAII 模块中
