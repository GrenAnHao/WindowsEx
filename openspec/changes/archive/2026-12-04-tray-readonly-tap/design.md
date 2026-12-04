# Design: 轻量只读托盘旁路（`tray-readonly-tap`）

## Context

在 Windows 11 25H2（Build 26200.9974）上，`replace-explorer-shell` 的 Spike 与实测已经给出两条确定性结论：
1. **必须保留 `explorer.exe`（Overlay 模式）**：无 `explorer.exe` 时 `ImmersiveShell` / `twinui.pcshell` 缺失，导致 `ms-windows-store:` 与 `ms-settings:` 均无法打开，因此 `replace-explorer-shell` 已冻结。
2. **Overlay 模式下同名 `Shell_TrayWnd` 代理不可达**：`shell32.dll` 仅把 `Shell_NotifyIconW` 生成的 `WM_COPYDATA (dwData == 1)` 投递给 `explorer.exe` 的真实 `Shell_TrayWnd`；在 `explorer.exe` 存活时，即使第三方自建同名 `Shell_TrayWnd` 并抢占 `HWND_TOPMOST`，新进程命中仍为 `0`。

与此同时，既有免注入 `NotifyIconSettings` + UIA 管线在 Win11 26200 上缺少三类只有 `Shell_TrayWnd` 实时 `WM_COPYDATA` 才具备的权威信息：
- 真实 `uCallbackMessage` 与 `uVersion`（含 `NIM_SETVERSION` 协商结果，不再依赖窗口类启发式猜测）；
- 动态托盘图标（如微信闪烁、同步进度、网速动态图标）的实时 `HICON` 像素；
- 经典 Win32 应用通过 `NIM_MODIFY + NIF_INFO` 发送的气泡通知（可与第 3 步已完成的 `os_services::wpn::balloon` 与 `ToastBannerController` 无缝合流）。

本设计采用**极简、单线程、严格只读、崩溃确定性自卸载的旁路 DLL（`tray_tap.dll`）**，在不修改 `explorer.exe` 任何消息处理逻辑与返回值的条件下，把真实 `Shell_TrayWnd` 观测到的 `Shell_NotifyIconW` 经命名管道二进制协议实时流式回传给 `rune-mac-shell`，并在架构层面与 `tap-dll` / `tap-host` 两条并行开发线完全解耦。

## Goals / Non-Goals

### Goals
- **G1 极简零侵入旁路**：独立 `cdylib` crate `rune-mac-shell/crates/tray-tap-dll`，仅依赖最小 Win32 API（`windows` `0.62` 精简 features），零 `wgpu`/`rune`/`tokio`；通过 `SetWindowsHookExW(WH_GETMESSAGE)` 仅进入 `Shell_TrayWnd` 单线程，首条消息立刻摘钩并挂接 `SetWindowSubclass`，严格只读、绝不拦截修改、绝不阻塞 `explorer.exe` UI 线程。
- **G2 崩溃确定性自卸载**：Watchdog 线程监听 `OpenProcess(PROCESS_SYNCHRONIZE, host_pid)` + 命名关闭事件 + 窗口销毁事件，任何退出/强杀/热键场景均在 `tray_tid` 确认 `RemoveWindowSubclass` 后执行 `FreeLibraryAndExitThread` 零残留卸载。
- **G3 逐字节锁定的二进制契约**：明确锁定 Win11 26200 `SHELLTRAYDATA` 字节偏移、共享内存配置布局与命名管道二进制帧协议，并强制宿主校验 `GetNamedPipeClientProcessId == explorer_tray_pid`，让并行实现的 `tap-dll` 与 `tap-host` 零歧义对齐。
- **G4 宿主零破坏接入与无感降级**：严守 D4 红线零修改 `crates/shell-win32/src/tray/core.rs`；旁路作为高优先级权威源融合进 `TrayState`，失败/被拦/缺 DLL 自动降级到既有免注入管线；支持 `explorer.exe` 重启自动重挂与僵尸图标清理。
- **G5 原生级右键与气泡合流**：`ASFW_ANY` + `owner_pid` + `SetForegroundWindow(icon.hwnd)` 配合 MenuBar 托盘区交互，确保原生右键菜单贴合弹出并点空白秒收起；`NIF_INFO` 气泡直通既有 `os_services::wpn::balloon` -> `ToastBannerController`。
- **G6 无头安全与静态红线**：提供 `--no-tray-tap` 开关、无头模式零加载、`architecture_lints.rs` 静态守卫。

### Non-Goals
- 不终止或替换 `explorer.exe`，不修改 `Winlogon\Shell`。
- 不修改 `crates/shell-win32/src/tray/core.rs` 的任何代码。
- 不拦截、延迟、改写或吞掉 `Shell_TrayWnd` 的任何消息（包括 `WM_COPYDATA`、`SHAppBarMessage`、`Shell_NotifyIconGetRect`）。
- 不引入内核驱动、管理员权限要求或 PDB 私有符号 Hook。

## Decisions

### D1. Crate 布局、依赖最小化与产出路径

- **新增成员 crate**：`rune-mac-shell/crates/tray-tap-dll/`（根目录 `rune-mac-shell/Cargo.toml` 已声明 `members = ["crates/*"]`，无需修改根 `members` 列表即可自动纳入工作区）。
- **Cargo 配置**：
  ```toml
  [package]
  name = "tray-tap-dll"
  version = "0.1.0"
  edition = "2024"

  [lib]
  name = "tray_tap"
  crate-type = ["cdylib"]

  [dependencies]
  windows = { version = "0.62", features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Storage_FileSystem",
    "Win32_System_LibraryLoader",
    "Win32_System_Memory",
    "Win32_System_Pipes",
    "Win32_System_Threading",
    "Win32_UI_Controls",
    "Win32_UI_Shell",
    "Win32_UI_WindowsAndMessaging",
  ] }
  windows-core = "0.62"
  ```
- **禁止依赖**：严禁依赖 `wgpu`、`rune`、`tokio`、`shell-ui`、`shell-compositor`、`shell-win32`、`shell-app`；零手写 `#[link(...)]` / `extern "system" {` 块（确保通过既有 `redline_no_hand_rolled_extern_blocks_or_raw_registry_version_apis`）。
- **模块划分**：
  - `src/lib.rs`：`DllMain`（极简，仅 `DisableThreadLibraryCalls` / 保存 `HMODULE`，**严禁**在 `DllMain` 内等待线程、调用 `FreeLibrary` 或访问管道）、导出 `#[unsafe(no_mangle)] pub unsafe extern "system" fn tray_tap_getmsg_proc(...)`、全局原子生命周期状态机。
  - `src/raii.rs`：精简本地 RAII 封装（`OwnedHandle`、`OwnedMapView`、`OwnedDc`、`OwnedBitmap`、`OwnedIconInfo`、`open_host_process_sync(pid)`），集中收口 `OpenProcess(PROCESS_SYNCHRONIZE)` 与 `GetIconInfo`（配合 `architecture_lints.rs` 白名单）。
  - `src/protocol.rs`：共享内存结构体（`TrayTapActive` / `TrayTapSharedConfig`）、`SHELLTRAYDATA` 解析、二进制 IPC 帧编码器（纯 Rust，含单元测试）。
  - `src/icon.rs`：黑/白双底 `DrawIconEx` + `GetDIBits` 进程内直通 RGBA 提取（不销毁外部 `HICON`）。
  - `src/subclass.rs`：`SetWindowSubclass` / `RemoveWindowSubclass` 回调（严格只读、绝不阻塞、`SHUTTING_DOWN` 首行自摘除）、有界非阻塞事件队列与独立管道发送线程。
  - `src/watchdog.rs`：Watchdog 线程（`WaitForMultipleObjects` + `WM_TRAY_TAP_DETACH` 确认摘除 + `FreeLibraryAndExitThread`）。
- **宿主定位 `tray_tap.dll` 策略（防 DLL 劫持）**：
  - 宿主在 `tap_client.rs` 中仅定位与 `std::env::current_exe()` 同目录的 `tray_tap.dll`（使用 `LoadLibraryExW(full_path, None, LOAD_WITH_ALTERED_SEARCH_PATH)`），绝不从当前工作目录或 `PATH` 搜索。
  - 仅在 `#[cfg(debug_assertions)]` 下，当 `exe_dir` 末级目录为 `deps`（`cargo test` 产物目录）时允许回退检查 `<exe_dir>/../tray_tap.dll`。

---

### D2. Win11 26200 x64 `SHELLTRAYDATA` 逐字节偏移锁定（单一事实源）

经 `E:\Coding\demo\wpn-takeover\src\tray.rs` 与 `E:\Coding\demo\demo\README-tray.md` 在 Win11 25H2 Build 26200.9974 x64 实测验证，`WM_COPYDATA`（`cds.dwData == 1`，`cds.cbData >= 40`）载荷精确布局如下（Little-Endian）：

| 偏移（Byte） | 长度（Byte） | 字段名 | 类型 / 语义 | 解析约束 |
|---|---:|---|---|---|
| `+0` | 4 | `dwMagic` | `u32` | 必须等于 `0x34753423`，否则忽略 |
| `+4` | 4 | `dwMessage` | `u32` | `0=NIM_ADD`, `1=NIM_MODIFY`, `2=NIM_DELETE`, `3=NIM_SETFOCUS`, `4=NIM_SETVERSION` |
| `+8` | 4 | `cbSize` | `u32` | `NOTIFYICONDATAW32` 大小（典型值 `956` 或 `960`） |
| `+12` | 4 | `hWnd` | **4 字节句柄** | `u32::from_le_bytes(...) as i32 as isize`（必须符号扩展！） |
| `+16` | 4 | `uID` | `u32` | 托盘图标 ID |
| `+20` | 4 | `uFlags` | `u32` | `NIF_MESSAGE(0x1)` / `NIF_ICON(0x2)` / `NIF_TIP(0x4)` / `NIF_STATE(0x8)` / `NIF_INFO(0x10)` / `NIF_GUID(0x20)` / `NIF_REALTIME(0x40)` / `NIF_SHOWTIP(0x80)` |
| `+24` | 4 | `uCallbackMessage` | `u32` | 应用回调消息号（`uFlags & NIF_MESSAGE != 0` 时更新） |
| `+28` | 4 | `hIcon` | **4 字节句柄** | `u32::from_le_bytes(...) as i32 as isize`（严禁 `DestroyIcon`） |
| `+32..+288` | 256 | `szTip` | `[u16; 128]` | UTF-16LE，首 NUL 截断（`cbData >= 288` 且 `NIF_TIP`） |
| `+288` | 4 | `dwState` | `u32` | `NIS_HIDDEN(0x1)` / `NIS_SHAREDICON(0x2)`（`cbData >= 292`） |
| `+292` | 4 | `dwStateMask` | `u32` | `NIM_MODIFY` 时仅按掩码更新：`(old & !mask) \| (new & mask)`（`cbData >= 296`） |
| `+296..+808` | 512 | `szInfo` | `[u16; 256]` | 气泡正文 UTF-16LE；`NIF_INFO` 且空串表示撤回气泡（`cbData >= 808`） |
| `+808` | 4 | `uTimeoutOrVersion` | `u32` | `NIM_SETVERSION` 时为协议版本（`NOTIFYICON_VERSION_4 == 4`）（`cbData >= 812`） |
| `+812..+940` | 128 | `szInfoTitle` | `[u16; 64]` | 气泡标题 UTF-16LE（`cbData >= 940`） |
| `+940` | 4 | `dwInfoFlags` | `u32` | `NIIF_*` 标志位（`cbData >= 944`） |
| `+944..+960` | 16 | `guidItem` | `[u8; 16]` | `uFlags & NIF_GUID != 0` 且 16 字节不全为 0 时有效（`cbData >= 960`） |
| `+960..+964` | 4 | `hBalloonIcon` | **4 字节句柄（可选）** | 仅当 `cbData >= 964` 时读取并符号扩展（严禁 `DestroyIcon`） |

**双底 `DrawIconEx` 进程内 RGBA 提取算法（`tray-tap-dll/src/icon.rs`）**：
- 仅在 `uFlags & NIF_ICON != 0` 且 `hIcon != 0` 时执行，且在**调用 `DefSubclassProc` 之前**（确保 `HICON` 在本次同步 `SendMessage` 周期内有效；同步耗时实测 `< 0.15 ms`，绝不跨线程解引用外部 `HICON`）。
- 确定目标边长 `w × h`：通过 `raii::OwnedIconInfo` 查 `GetIconInfo(hIcon)` + `GetObjectW(hbmColor/hbmMask)` 得到原始尺寸，钳制到 `[16, 64]`（优先原尺寸，若查询失败默认 `32 × 32`）。
- 创建两个 32bpp top-down（`biHeight = -(h as i32)`）DIB Section：
  1. `black_buf` 清零为 `0x0000_0000`，调用 `DrawIconEx(hdc, 0, 0, hIcon, w, h, 0, None, DI_NORMAL)`；
  2. `white_buf` 填满为 `0x00FF_FFFF`，调用 `DrawIconEx(hdc, 0, 0, hIcon, w, h, 0, None, DI_NORMAL)`。
- 逐像素解析（GDI DIB 像素字节序为 `[B, G, R, A]`）：
  - 若 `black_buf` 自身已带有有效非零 alpha 通道（`any(px[3] != 0)`），直接从 `black_buf` 反预乘（或按 `alpha = 255 - (w_c - b_c)` 交叉验证）还原直通 RGBA；
  - 否则（经典 GDI 掩码图标，`black_buf` alpha 全 0），按三通道最大差值恢复真实 alpha：
    - `dr = 255 - (w_r - b_r)`，`dg = 255 - (w_g - b_g)`，`db = 255 - (w_b - b_b)`，`a = max(dr, dg, db).clamp(0, 255)`；
    - `a == 0` -> `(0, 0, 0, 0)`；
    - `a > 0` -> `r = min(255, (b_r * 255 + a / 2) / a)`（`g`/`b` 同理），输出直通 RGBA `[r, g, b, a]`。
- 若像素完全透明（`all(a == 0)`），设置 `has_icon_rgba = 0`（避免用空白帧覆盖已有图标），仅携带元数据。

---

### D3. 共享内存配置、单线程注入与 Watchdog 自卸载协议

#### 1. 共享内存布局（`#[repr(C)]`，自然对齐、零隐式填充）

为了兼容单宿主多实例替换与按 PID 隔离，定义两块命名文件映射（`CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size, name)`）：

1. **活跃指针块** `Local\RuneMacShellTrayTapActive`（固定 **32 字节**）：
   ```rust
   #[repr(C)]
   pub struct TrayTapActive {
       pub magic: u32,       // +0 : u32::from_le_bytes(*b"RTPA") = 0x4150_5452
       pub version: u32,     // +4 : 1
       pub host_pid: u32,    // +8 : 宿主 shell-app PID
       pub reserved: u32,    // +12: 0
       pub target_hwnd: u64, // +16: 目标 Shell_TrayWnd (hwnd.0 as usize as u64)
       pub seq: u64,         // +24: 宿主单调递增挂载序号
   }
   ```
2. **宿主配置块** `Local\RuneMacShellTrayTapCfg_<host_pid>`（固定 **536 字节**）：
   ```rust
   #[repr(C)]
   pub struct TrayTapSharedConfig {
       pub magic: u32,                 // +0  : u32::from_le_bytes(*b"RTPC") = 0x4350_5452
       pub version: u32,               // +4  : 1
       pub host_pid: u32,              // +8  : 宿主 shell-app PID
       pub reserved: u32,              // +12 : 0
       pub target_hwnd: u64,           // +16 : 目标 Shell_TrayWnd (hwnd.0 as usize as u64)
       pub pipe_name: [u16; 128],      // +24 : NUL 结尾 UTF-16LE, e.g. "\\.\pipe\rune-mac-shell-tray-tap-<host_pid>"
       pub stop_event_name: [u16; 128],// +280: NUL 结尾 UTF-16LE, e.g. "Local\RuneMacShellTrayTapStop_<host_pid>"
   }
   ```
   - 宿主启动旁路前先创建命名手动重置事件 `Local\RuneMacShellTrayTapStop_<host_pid>`（初态无信号），创建命名管道 `\\.\pipe\rune-mac-shell-tray-tap-<host_pid>` 并开始异步/后台接受连接，写入 `TrayTapSharedConfig` 后再原子更新 `TrayTapActive`。

#### 2. 挂载与摘钩时序

```
[Host: tap_client]                                  [explorer.exe: Shell_TrayWnd thread]
  1. Find real Shell_TrayWnd -> (tray_hwnd, tray_tid, explorer_pid)
  2. Create stop_event + NamedPipe + SharedConfig + Active
  3. LoadLibraryExW("<exe_dir>/tray_tap.dll") -> GetProcAddress("tray_tap_getmsg_proc")
  4. SetWindowsHookExW(WH_GETMESSAGE, proc, dll_hmod, tray_tid)
  5. PostThreadMessageW(tray_tid, WM_NULL, 0, 0)  ──▶ 6. tray_tap_getmsg_proc fires on tray_tid
                                                         - Check atomic state IDLE(0)->INSTALLING(1)
                                                         - Open Active & SharedConfig, verify target_hwnd
                                                           belongs to GetCurrentThreadId()
                                                         - GetModuleHandleExW(FROM_ADDRESS) (+1 refcount!)
                                                         - SetWindowSubclass(target_hwnd, proc, SUBCLASS_ID, 0)
                                                         - Spawn bounded sender thread & Watchdog thread
                                                         - State -> ACTIVE(2), return CallNextHookEx
  8. Accept NamedPipe -> verify GetNamedPipeClientProcessId() == explorer_pid
  9. Read Hello frame                             ◀── 7. Sender thread connects pipe & sends Hello
 10. UnhookWindowsHookEx(hhook) + FreeLibrary(host_hmod)
 11. Broadcast TaskbarCreated (HWND_BROADCAST, SMTO_ABORTIFHUNG)
```

#### 3. 确定性崩溃自卸载（Watchdog）状态机

- **监听句柄数组**（`WaitForMultipleObjects(3, &handles, false, INFINITE)`）：
  - `handles[0]`：`OpenProcess(PROCESS_SYNCHRONIZE, false, cfg.host_pid)`（宿主崩溃 / `TerminateProcess` / 正常退出后内核即时置信号）
  - `handles[1]`：`OpenEventW(SYNCHRONIZE, false, cfg.stop_event_name)`（宿主正常 `Drop` / `Ctrl+Alt+Shift+Q` / `emergency_restore_all()` 显式触发）
  - `handles[2]`：内部匿名事件 `destroy_event`（`Shell_TrayWnd` 收到 `WM_DESTROY` / `WM_NCDESTROY` 时由子类回调置信号）
- **零 UAF 卸载序列（严格不可颠倒）**：
  1. 任意句柄触发 -> 记录 `DetachReason`（`0=HostStopEvent`, `1=HostProcessExited`, `2=TrayWindowDestroyed`, `3=PipeError`），置 `SHUTTING_DOWN = true`（`Release`）。
  2. 若 `SUBCLASS_REMOVED` 尚为 `false` 且 `IsWindow(target_hwnd)` 为真：
     - 向 `target_hwnd` 循环投递注册消息 `WM_TRAY_TAP_DETACH`（`RegisterWindowMessageW("RuneMacShell.TrayTap.Detach.v1")`），每 250 ms 重试一次并等待 `subclass_removed_event`。
     - `tray_tap_subclass_proc` **第一行**检查 `SHUTTING_DOWN.load(Acquire)` 或 `msg == WM_TRAY_TAP_DETACH` / `WM_NCDESTROY`：只要命中，立即在 `tray_tid` 上执行 `RemoveWindowSubclass(hwnd, Some(tray_tap_subclass_proc), SUBCLASS_ID)`，将 `SUBCLASS_REMOVED` 置 `true` 并 `SetEvent(subclass_removed_event)`，最后返回 `DefSubclassProc`。
     - 若 `IsWindow(target_hwnd)` 变为 `false`，同样视为窗口已销毁并结束等待。
  3. 通知发送线程退出（若为 `HostStopEvent` 或 `TrayWindowDestroyed`，发送线程尽力发出 1 帧 `Detached(reason)` 后关闭管道句柄），使用符合 lint 命名的 `handle.join()` 等待发送线程退出（发送线程所有管道写均为非阻塞或带关闭取消，确保毫秒级返回）。
  4. 释放全部本地内核句柄，将全局原子状态重置回 `IDLE(0)`（仅用于防御，下一句即卸载模块）。
  5. 调用 `FreeLibraryAndExitThread(self_hmodule, 0)`，将 `tray_tap.dll` 从 `explorer.exe` 地址空间彻底卸载。

---

### D4. 二进制命名管道 IPC 帧协议（逐字节锁定）

- **管道名称**：`\\.\pipe\rune-mac-shell-tray-tap-<host_pid>`
- **管道模式**：字节流模式（`PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT`），单向入站到宿主（`PIPE_ACCESS_INBOUND`），`nMaxInstances = 1`，入站缓冲区 `65_536` 字节，安全描述符默认仅当前登录用户可访问（不放宽为 Everyone）。
- **对端 PID 鉴权**：宿主 `ConnectNamedPipe` 完成后、**读取首字节之前**必须调用 `GetNamedPipeClientProcessId(pipe_handle, &mut client_pid)`，校验 `client_pid == expected_explorer_pid`；否则立即 `DisconnectNamedPipe` + 告警，绝不解析载荷。
- **字节序**：全协议统一 **Little-Endian**。

#### 公共帧头（固定 **16 字节**）

| 偏移 | 长度 | 字段 | 值 / 约束 |
|---|---:|---|---|
| `+0` | 4 | `magic` | `u32::from_le_bytes(*b"RTAP")`（wire bytes: `52 54 41 50`） |
| `+4` | 2 | `version` | `1u16` |
| `+6` | 2 | `kind` | `1 = Hello`, `2 = NotifyIcon`, `3 = Detached` |
| `+8` | 4 | `payload_len` | `u32`，硬上限 `MAX_IPC_PAYLOAD_LEN = 262_144`（256 KiB） |
| `+12` | 4 | `seq` | `u32`，单调递增序号（从 1 开始） |

#### 帧类型 1：`Hello`（`kind = 1`，固定 **20 字节**）

| 偏移 | 长度 | 字段 | 说明 |
|---|---:|---|---|
| `+0` | 4 | `explorer_pid` | `GetCurrentProcessId()` |
| `+4` | 4 | `tray_tid` | `GetCurrentThreadId()`（`Shell_TrayWnd` 线程 ID） |
| `+8` | 8 | `tray_hwnd` | `i64`（挂载的 `Shell_TrayWnd`） |
| `+16` | 4 | `dll_abi_flags` | bit 0 (`0x1`): 双底 RGBA 已启用；bit 1 (`0x2`): Watchdog 已激活 |

#### 帧类型 2：`NotifyIcon`（`kind = 2`，**64 字节固定前缀 + 变长区**）

**固定前缀（64 字节）**：

| 偏移 | 长度 | 字段 | 说明 |
|---|---:|---|---|
| `+0` | 4 | `dw_message` | `u32`（`NIM_ADD` / `NIM_MODIFY` / `NIM_DELETE` / `NIM_SETFOCUS` / `NIM_SETVERSION`） |
| `+4` | 4 | `uid` | `u32` |
| `+8` | 8 | `owner_hwnd` | `i64`（已从 4 字节符号扩展） |
| `+16` | 4 | `u_flags` | `u32`（`NIF_*` 位掩码） |
| `+20` | 4 | `u_callback_message` | `u32` |
| `+24` | 4 | `dw_state` | `u32` |
| `+28` | 4 | `dw_state_mask` | `u32` |
| `+32` | 4 | `u_timeout_or_version` | `u32` |
| `+36` | 4 | `dw_info_flags` | `u32` |
| `+40` | 1 | `has_guid` | `u8`（`0` 或 `1`） |
| `+41` | 1 | `has_icon_rgba` | `u8`（`0` 或 `1`） |
| `+42` | 2 | `reserved` | `u16`（必须为 `0`） |
| `+44` | 16 | `guid_bytes` | `[u8; 16]`（Windows `GUID` 原始内存布局；`has_guid == 0` 时全 0） |
| `+60` | 2 | `icon_width` | `u16`（`has_icon_rgba == 0` 时为 `0`，否则 `1..=64`） |
| `+62` | 2 | `icon_height` | `u16`（`has_icon_rgba == 0` 时为 `0`，否则 `1..=64`） |

**变长区（紧随字节 64，严格无额外填充）**：
1. `tip_len: u16`（上限 `512`）+ `[u8; tip_len]`（UTF-8 `szTip`）
2. `info_len: u16`（上限 `1024`）+ `[u8; info_len]`（UTF-8 `szInfo`）
3. `info_title_len: u16`（上限 `256`）+ `[u8; info_title_len]`（UTF-8 `szInfoTitle`）
4. `rgba_len: u32` + `[u8; rgba_len]`（直通 RGBA8888；若 `has_icon_rgba == 0` 则 `rgba_len == 0`，否则严格要求 `rgba_len == icon_width as u32 * icon_height as u32 * 4` 且 `<= 64 * 64 * 4 = 16_384`）

解码器 MUST 校验 `cursor == payload.len()`（严禁截断或尾随垃圾字节）。

#### 帧类型 3：`Detached`（`kind = 3`，固定 **4 字节**）

| 偏移 | 长度 | 字段 | 说明 |
|---|---:|---|---|
| `+0` | 4 | `reason` | `0=HostStopEvent`, `1=HostProcessExited`, `2=TrayWindowDestroyed`, `3=PipeError`, `4=SubclassFailed` |

#### 有界队列与背压策略（`tray-tap-dll/src/subclass.rs`）
- 容量固定 `256` 条消息（`Mutex<VecDeque<QueuedFrame>>` + `Condvar` 或匿名 Windows Event 唤醒发送线程）。
- 子类回调使用 `try_lock()`（绝不在 `Shell_TrayWnd` 线程阻塞等锁）：若拿到锁且队列满，弹出最旧的 `NIM_MODIFY`（若全满则丢弃队首，优先保留 `NIM_ADD`/`NIM_DELETE`/`NIM_SETVERSION`），推入新帧并唤醒发送线程；若罕见锁争用直接放弃本次采样，保证 `tray_tid` 绝对零阻塞。

---

### D5. 宿主接入、权威状态融合、Explorer 重挂与无感降级

- **D4 红线**：`crates/shell-win32/src/tray/core.rs` **零字符改动**。
- **新增 `crates/shell-win32/src/tray/tap_protocol.rs`**：
  - 定义与 `tray-tap-dll/src/protocol.rs` 逐字节一致的常量、结构体（`TrayTapActive`、`TrayTapSharedConfig`、`TapFrame`、`TapHello`、`TapNotifyIcon`、`TapDetachReason`、`ParsedRawShellTrayData`）及纯 Rust 编解码器（零 Win32 副作用，方便单测）。
  - 包含基于 Win11 26200 实测样本构造的 `SHELLTRAYDATA` 字节夹具单元测试（验证 4 字节符号扩展句柄、`dwStateMask`、`NIF_GUID`、`NIF_INFO`、`NIM_SETVERSION`、`hBalloonIcon` 以及全部边界截断/非法 magic 场景）与二进制 IPC 往返/篡改单测。
- **新增 `crates/shell-win32/src/tray/tap_client.rs`**：
  - `TrayTapClient`（RAII `Drop` 自动触发 `stop_event` 并回收后台读取/监控线程，线程句柄命名遵守 `handle.join()` 以符合 `architecture_lints`）。
  - 提供全局 idempotent 紧急停止入口 `pub fn emergency_stop_tray_tap()`，接入 `explorer_guard::emergency_restore_all()`（确保 panic hook / Ctrl+C / `Ctrl+Alt+Shift+Q` 热键均能在毫秒级向 `tray_tap.dll` 发停机信号）。
  - 启动流程：
    1. 检查开关（`enabled == false` 时直接返回禁用句柄，零加载、零管道、零广播）。
    2. 定位 `<exe_dir>/tray_tap.dll`；若缺失，记录 `log_warn` 并返回降级态（`TapClientStatus::Degraded`）。
    3. 创建命名管道、关闭事件、共享内存配置与活跃指针，安装单线程 `WH_GETMESSAGE` 并 `PostThreadMessageW(tray_tid, WM_NULL, 0, 0)`；若安装失败（如安全软件拦截）立即记录 `log_warn` 并无感降级。
    4. 在 `1500 ms` 握手窗口内等待管道连接 -> 校验 `GetNamedPipeClientProcessId == explorer_pid` -> 接收 `Hello` -> 立刻调用 `UnhookWindowsHookEx` 并 `FreeLibrary(host_hmod)` -> 广播一次 `TaskbarCreated`（使用 `SendMessageTimeoutW(HWND_BROADCAST, msg, 0, 0, SMTO_ABORTIFHUNG | SMTO_NORMAL, 500, ...)`，复用既有 `broadcast_taskbar_created` 防抖/优雅期机制）。
    5. 若超时未收到 `Hello`：立即摘钩、释放本地模块并告警降级。
  - **Explorer 重启自动重挂**：当管道读到 EOF、`Detached(TrayWindowDestroyed)` 或发现 `find_explorer_primary_tray_hwnd()` 返回的新 `(hwnd, pid)` 与上次不同时，自动进入退避重连循环（`500 ms` -> `1000 ms` -> `2000 ms`，受 `stop_flag` 中断），待新 `Shell_TrayWnd` 就绪后重新挂载并刷新。
  - **僵尸图标清理**：`TrayTracker` / `TapClient` 对旁路登记的每个活跃 `(owner_hwnd, pid)` 维护轻量存活校验（通过 `crate::raii::open_process(PROCESS_SYNCHRONIZE, false, pid)` 获取的进程句柄非阻塞 `WaitForSingleObject(0) == WAIT_OBJECT_0` 或 `!IsWindow(owner_hwnd)`），进程意外崩溃退出未发 `NIM_DELETE` 时立即从 `TrayState` 清理。
- **接入 `TrayState`（`crates/shell-win32/src/tray/state.rs` & `tracker.rs`）**：
  - 在 `TrayState` 中新增 `tap_entries: HashMap<TrayRuntimeKey, TapTrayRecord>` 与 `apply_tap_event(&mut self, ev: TapNotifyIcon) -> Option<TrayTapDelta>`（其中 `TrayTapDelta` 可携带待刷新图标列表及可选 `TapBalloonEvent`）：
    - `NIM_ADD` / `NIM_MODIFY`：创建或原地更新 `TapTrayRecord`；仅当对应 `NIF_*` 标志置位时更新对应字段；`NIF_STATE` 严格执行 `dw_state = (old & !mask) | (new & mask)`，若 `dw_state & NIS_HIDDEN != 0` 标记不可见；若 `has_icon_rgba == 1`，以直通 RGBA 转入 `IconRgba` 并递增 `frame_revision`（配合 `TrayBlinkTracker` 自动识别微信等动态闪烁图标）；同步调用 `record_verified_tray_callback(hwnd, uid, callback_msg, version)` 写入权威回调表！
    - `NIM_SETVERSION`：更新 `version = normalize_tray_protocol_version(ev.u_timeout_or_version)` 并同步到权威回调表。
    - `NIM_DELETE`：移除对应 `TapTrayRecord`（注意遵守 `within_taskbar_created_grace()` 对 `NotifyIconSettings` 行的既有保护逻辑，但对已收到明确 `NIM_DELETE` 的退出应用及时移除）。
  - 合并优先级：`Tap` 权威层 > 既有 `ToolbarWindow32` / `NotifyIconSettings` 补充层。当同一 `(owner_hwnd, uid)` 或 `guid` 同时存在于 `Tap` 与 `NotifyIconSettings` 时，复用 `NotifyIconSettings` 中的持久化 `is_promoted` / 友好路径元信息，但以 `Tap` 的 `callback_message`、`version`、`tooltip`、`is_visible` 与实时 `icon` 像素为最高权威。

---

### D6. 原生级右键前台交接与 MenuBar 托盘区交互

Windows `TrackPopupMenuEx` 的经典铁律：托盘应用弹出菜单前必须成功成为前台窗口（`SetForegroundWindow(owner_hwnd)`），否则用户点击菜单外空白处时 Windows 不会向其发送 `WM_EXITMENULOOP` / `WM_CAPTURECHANGED`，导致菜单卡死不收起。

- **强化 `popup_guard.rs::force_grant_tray_foreground`**：
  1. 首先调用 `AllowSetForegroundWindow(ASFW_ANY)`（`0xFFFF_FFFFu32`），解除系统对同桌面任意辅助进程（如 Electron GPU/Renderer、火绒/杀软托盘 UI 进程、Steam `steamwebhelper`）的前台切换限制；
  2. 接着对 `target_pid` 及进程树内全部 PID 调用 `AllowSetForegroundWindow(pid)`；
  3. 对 `owner_hwnd` 调用 `SetForegroundWindow(owner_hwnd)`（**严禁** `ShowWindow`），若因 `MenuBar` 保持 `WS_EX_NOACTIVATE` 导致前台锁未释放，沿用现有 `AttachThreadInput` + `BringWindowToTop` + `SetForegroundWindow` 阶梯交接确保 `GetForegroundWindow() == owner_hwnd` 或目标进程已获前台权。
- **强化 `tray/click.rs` 与 `shell-app/src/app/tray_hover.rs`**：
  - 点击菜单栏托盘图标时（右击 / 左击）：
    1. 先调用 `cancel_previous_tray_menu_owner` 关闭前一个未收起的托盘菜单并 `0 ms` 隐藏悬浮 Tooltip；
    2. 按真实权威 `uVersion`（来自旁路 `NIM_SETVERSION` / `TapTrayRecord`）打包消息序列：
       - `uVersion == NOTIFYICON_VERSION_4 (4)`：`MAKEWPARAM(anchor_x_px, anchor_y_px)`、`MAKELPARAM(event, uid)`（右键投递 `WM_RBUTTONDOWN` -> `WM_RBUTTONUP` -> `WM_CONTEXTMENU`）；
       - 经典版（`0` / `3`）：`wParam = uid`、`lParam = event`（右键投递 `WM_RBUTTONDOWN` -> `WM_RBUTTONUP`），并在转发前将光标定位至 MenuBar 图标正下方锚点（使应用内部调用 `GetCursorPos()` 弹出的菜单同样紧贴 MenuBar 图标正下方）；
    3. 激活 `arm_tray_menu_menubar_align` 仅在菜单超出顶边/离图标过远时微调位置，**绝不**强行夺走目标菜单窗口的焦点或捕获（保证点桌面空白 / 其他窗口 / MenuBar 空白处立即收起）；
    4. 若 `PostMessageW` 返回 `ERROR_ACCESS_DENIED`（UIPI 跨权限，如以管理员运行的进程），平滑回落到既有 Tier A UIA / Explorer 中继兜底，并记录明确诊断日志。

---

### D7. `NIF_INFO` 气泡与既有 WPN 通知横幅合流

复用第 3 步已完成的 `crates/shell-app/src/os_services/wpn/balloon.rs` 与 `crates/shell-app/src/popovers/toast_banner.rs`，零重复造轮子：
- `TrayTracker` 新增可选回调注册：`on_tray_balloon: Option<Arc<dyn Fn(ShellTrayBalloonEvent) + Send + Sync>>`（`shell-win32` 导出纯数据 DTO `ShellTrayBalloonEvent`：`owner_hwnd`, `uid`, `callback_message`, `protocol_version`, `exe_name`, `title`, `body`, `info_flags`, `icon_rgba`）。
- 当 `TapNotifyIcon` 包含 `uFlags & NIF_INFO != 0` 时：
  - `shell-win32` 构造 `ShellTrayBalloonEvent`（从已记录的 `TapTrayRecord` 补齐 `callback_message`、`protocol_version` 与 `exe_name`）并通过回调递交给 `shell-app`。
  - `shell-app` 将其转换为 `os_services::wpn::balloon::TrayBalloon`（分配单调合成 ID），调用 `convert_tray_balloon(&balloon)`：
    - `TrayBalloonAction::Show(notif)`：调用 `ToastBannerController::handle_wpn_event(WpnEvent::Added(notif))`（复用既有全屏/DND 抑制策略、通知中心写入与 `post_balloon_show` / `post_balloon_user_click` / `post_balloon_event(NIN_BALLOONTIMEOUT)` 回调链路！）；
    - `TrayBalloonAction::Withdraw { aumid, tag, .. }`：调用 `ToastBannerController` 按 `(aumid, tag)` 立即撤回对应活跃气泡横幅。

---

### D8. 无头安全、CLI 回滚开关与 `architecture_lints.rs` 静态门禁

1. **CLI 开关（`crates/shell-app/src/cli.rs`）**：
   - `ShellCliArgs` 新增 `pub no_tray_tap: bool`（解析 `--no-tray-tap`，更新 `print_help()` 与单测）。
   - `main.rs` 判定 `enable_tray_tap = !is_headless && !cli.no_tray_tap && !cli.list_tray`（`is_headless` 涵盖 `--snap`、`--tree`、`--list-windows`、`--desktop`、`--script`、`--trace`、`--strip`、`--video`、`--html`、`--first-pixels`、`--help`、`--version`）。
   - `TrayTracker::start(...)` 接收 `enable_tray_tap: bool` 参数，当为 `false` 时不初始化 `TrayTapClient`，不触碰 DLL/共享内存/管道/钩子/`TaskbarCreated`。
2. **静态门禁（`crates/shell-app/tests/architecture_lints.rs`）**：
   - **调整既有 `redline_no_bare_win32_resource_apis`**：允许 `is_in_module(&path, "tray-tap-dll", "raii")` 封装 `OpenProcess` 与 `GetIconInfo`（`VirtualAllocEx` 仍严格仅限 `shell-win32/src/raii`）。
   - **新增 `redline_tray_tap_hook_and_injection_boundaries`**：
     - 全局所有生产 `.rs` 禁止出现 `CreateRemoteThread`；
     - 全局所有生产 `.rs` 禁止出现 `WriteProcessMemory`，**仅放行**冻结的 `crates/shell-win32/src/tray/core.rs`（明确保证 `tray-tap-dll` 与 `tray/tap_client.rs` 为 `0` 命中）；
     - `WH_GETMESSAGE` 仅允许出现在 `crates/tray-tap-dll/src/` 与 `crates/shell-win32/src/tray/tap_client.rs`；
     - `SetWindowsHookExW` 仅允许出现在低级输入钩子既有白名单（`shell-compositor/src/popover.rs`、`shell-win32/src/genie_hook.rs`、`shell-win32/src/tray/popup_guard.rs`）以及旁路模块（`crates/tray-tap-dll/src/`、`crates/shell-win32/src/tray/tap_client.rs`）。
   - **新增 `redline_tray_tap_dll_minimal_dependencies`**：
     - 扫描 `crates/tray-tap-dll/Cargo.toml`，断言存在 `crate-type = ["cdylib"]` 且禁止依赖 `wgpu`、`rune`、`tokio`、`shell-ui`、`shell-compositor`、`shell-win32`、`shell-app`。

## Risks / Trade-offs

| 风险 | 影响 | 缓解策略 |
|---|---|---|
| 安全软件/EDR 拦截 `SetWindowsHookExW(WH_GETMESSAGE)` 加载第三方 DLL 至 `explorer.exe` | 旁路无法建立，新进程托盘无法实时推送 | 宿主检测挂钩失败或 1500 ms 握手超时后立即摘钩、告警并无感降级到既有 `NotifyIconSettings` + UIA 管线；提供 `--no-tray-tap` 一键显式回滚 |
| 宿主异常崩溃或被强杀时 `tray_tap.dll` 残留在 `explorer.exe` 中，导致更新/覆盖编译失败或状态泄漏 | `tray_tap.dll` 文件句柄被锁，或子类残留影响后续运行 | Watchdog 线程监听 `OpenProcess(PROCESS_SYNCHRONIZE, host_pid)` + `stop_event` + `WM_DESTROY`，在 `tray_tid` 确认 `RemoveWindowSubclass` 后立刻 `FreeLibraryAndExitThread` 彻底释放模块 |
| `tray_tap.dll` 内部 panic 跨越 `extern "system"` FFI 边界导致 `explorer.exe` 崩溃 | 破坏系统桌面壳稳定性 | `tray-tap-dll` 所有导出/子类/线程入口用 `std::panic::catch_unwind` 包裹，边界校验全走安全切片读取（无 `.unwrap()` 在外部数据上），`Cargo.toml` 保持零重型依赖 |
| Win11 未来小版本调整 `SHELLTRAYDATA` 字段偏移 | 解码出异常字段 | 强校验 `dwMagic == 0x34753423`、`cbData >= 40` 与字段边界，异常载荷静默透传不阻塞；`tap_protocol.rs` 保留完整真实样本夹具单测便于快速校验升级 |
| 进程内 `DrawIconEx` 在极少数复杂矢量图标上耗时波动 | 增加 `Shell_TrayWnd` 单次 `WM_COPYDATA` 耗时 | 仅在 `NIF_ICON && hIcon != 0` 时采样，目标尺寸钳制 `<= 64×64`，内存纯 GDI DIB 拷贝（实测 `< 0.2 ms`），且绝不与管道写争锁 |
| 高权限（Admin / High IL）托盘应用受 Windows UIPI 隔离限制 | Medium IL 宿主 `PostMessageW` 返回 `ERROR_ACCESS_DENIED` | 保持非管理员运行定位；右键/左键自动沿用既有 Tier A UIA / Explorer 中继兜底，不破坏其他普通权限应用体验 |

## Migration Plan & Rollback

- **渐进落地（并行实现）**：
  - Worker A（`tap-dll`）：严格按 D1–D4 实现 `crates/tray-tap-dll/` 及纯 Rust 协议/双底单测，独立通过 `cargo gc build -p tray-tap-dll` 与 `cargo gc test -p tray-tap-dll`。
  - Worker B（`tap-host`）：严格按 D2–D7 实现 `crates/shell-win32/src/tray/{tap_protocol,tap_client}.rs`、`TrayState`/`TrayTracker` 融合、`click.rs`/`popup_guard.rs` 前台交接（零改 `core.rs`）。
  - 集成与收尾：接入 `shell-app`（`--no-tray-tap`、无头门控、MenuBar 焦点、气泡合流）、补全 `architecture_lints.rs`，运行全工作区 `clippy` + 单测 + Release 构建 + 真机桌面冒烟（含普通退出、强杀卸载、热键恢复、微信/火绒/Clash/Electron 右键与气泡验证）。
- **即时回滚**：
  - 用户或排障时只需传入 `--no-tray-tap` 即可 100% 退回免注入管线；
  - 若需代码级回滚，删除 `crates/tray-tap-dll/` 与 `tap_client.rs` 启动调用即可恢复原貌，且 `tray/core.rs` 始终零修改。

## Open Questions

- 无阻塞性设计未决项；所有字节偏移（Win11 26200 x64）、共享内存布局、二进制 IPC 帧格式、Watchdog 卸载序列、宿主集成接口与静态门禁均已锁定。真机桌面端交互冒烟（火绒/微信/Clash/Electron 右键与强杀卸载模块核验）将在实现完成后作为收尾验收任务执行。
