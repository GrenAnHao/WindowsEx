# Design: `replace-explorer-shell`

## Context

Winlogon 登录后启动 `Shell` 值指定的程序。若它不是 explorer，`explorer.exe` 之后被启动时只会打开文件窗口，不创建任务栏、托盘、桌面。此时 `Shell_NotifyIconW` 会投递给新 shell 的 `Shell_TrayWnd`（已实测 12~14 个第三方图标）。

explorer 当 shell 时还会做很多事，换掉后要自己补或接受缺失。

## Goals / Non-Goals

**Goals**
- 拿到全部第三方托盘图标的直接事件，托盘空闲 0 Hz。
- 任何启动失败、崩溃，用户都能回到可用桌面。
- `Overlay` 模式行为不变。

**Non-Goals**
- 机器级替换、注入、自制文件管理器。

## Decisions

### D1：双模式，运行时判定

```
启动 shell-app
  ├─ GetShellWindow() 属于 explorer.exe  → Overlay（现状）
  └─ 没有 shell 窗口 / 由 shell-launcher 拉起 → Shell
```

用实际状态判定，不只信配置，避免「配置说 Shell、实际 explorer 在跑」时两边打架。`--mode overlay|shell` 仅用于测试强制。

### D2：注册只碰 HKCU

`--install-shell`：
1. 读 `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` 原值，存到 `%APPDATA%\rune-mac-shell\shell_backup.json`。
2. 写入 `"<安装目录>\shell-launcher.exe"`。
3. 打印恢复命令。

`--uninstall-shell`：按备份还原；没有备份就删除该值（回落到 HKLM 的 `explorer.exe`）。用 `windows-registry`，不手写 FFI。

### D3：守护进程 `shell-launcher`

| 情况 | 动作 |
|---|---|
| 正常启动 | 拉起 `shell-app.exe`，等待其退出 |
| 退出码 0（用户注销/正常退出） | 不重启 |
| 崩溃 | 1 s 后重启 |
| 60 s 内崩溃 3 次 | 启动 `explorer.exe`（无参数，此时它会成为 shell），自身退出 |
| 找不到 `shell-app.exe` | 直接启动 `explorer.exe` |

独立小 crate，不依赖 `rune`/`wgpu`，编译和运行都轻，自身出错概率低。

### D4：真托盘宿主（按 `E:\Coding\demo` 实测协议移植）

参考：`E:\Coding\demo\wpn-takeover\src\tray.rs`（2,151 行）、`bar.rs`，协议文档 `E:\Coding\demo\demo\README-tray.md`（Win11 26200 x64 实测）。

**来源与去向**

| demo 函数 | 项目落点 | 说明 |
|---|---|---|
| `parse_tray_blob` | 合并进 `tray` 模块现有 `parse_shell_tray_copydata` | 以 demo 偏移表为准：魔数 `0x34753423`，`hWnd`/`hIcon`/`hBalloonIcon` 都是 4 字节符号扩展 |
| `parse_get_rect_blob` | 合并进现有 `parse_notify_icon_rect_query` | 40 字节，`sub` 1 = 左上角，2 = 宽高 |
| `parse_appbar_blob` + `AppBarHost` | `appbar` 模块新增 `AppBarHost` | 64 字节 `APPBARMSGDATA`；用 `SHLockShared(hSharedMemory, pid)` 写回 `uEdge` 与 `RECT`，返回 `1`，不向调用方回发 `WM_COPYDATA` |
| `icon_pixels`（黑/白双底差值求 Alpha） | 不移植 | 项目 `DrawIconEx` 双底提取已有，属于托盘核心 |
| `click_at` / `right_click_at` / `notify_popup` | 复用项目 `forward_tray_click_at_anchor` | 补上 demo 的 `AllowSetForegroundWindow(ASFW_ANY)` 前置 |
| `set_balloon_sink` / `notify_balloon_*` | 发给 `wpn-notification-takeover` 的横幅队列 | 见该 change D8 |
| `broadcast_taskbar_created` | 复用项目现有广播 | |
| `signal_shell_ready` | 新 `session` 模块 | 见 D5 |
| `reserve_edge` / `restore_work_area` | 不移植 | 项目 `SPI_SETWORKAREA` 只扣 MenuBar 的规则不变 |
| `exit_explorer`（`0x5B4` 优雅退出） | 不移植 | 运行中不切换模式，切换只能注销后重新登录 |
| `ffi.rs` 手写 `#[link]` | 不移植 | 改用 `windows` 0.62 绑定；`SHLockShared` 若缺绑定用 `windows_link::link!` |

**`dwData == 1` 语义（对齐 explorer）**
- `NIM_ADD`：键已存在返回 `0`；否则 `CopyIcon` 持有副本（失败置 `0`），不销毁调用方原句柄。
- `NIM_MODIFY`：只覆盖 `uFlags` 声明的字段；`dwState` 只改 `dwStateMask` 覆盖的位。目标不存在返回 `0`，让应用重新 `NIM_ADD`。
- `NIM_DELETE`：删除并 `DestroyIcon` 副本。
- `NIM_SETVERSION`：记录 `uTimeoutOrVersion`，决定点击消息格式（`== 4` 才用 `MAKEWPARAM(x, y)` / `MAKELPARAM(msg, uid)`）。
- `NIM_SETFOCUS`：把键盘焦点交给 MenuBar 托盘区对应图标。
- 主键：带 `NIF_GUID` 时用 `guidItem`，否则用 `(hWnd, uID)`。
- `NIF_INFO`：正文非空就发气泡事件；正文为空就撤回。

**其他**
- 窗口创建后调用 `ChangeWindowMessageFilterEx(WM_COPYDATA, MSGFLT_ALLOW)`，让本壳提权运行时仍能收到普通程序的消息。
- 托盘图标的程序退出靠进程句柄等待移除；`IsWindow` 只在收到事件时顺带检查，不做周期扫描。
- Shell 模式下关闭 `ToolbarWindow32`、UIA、`NotifyIconSettings` 扫描和所有托盘定时器。
- Overlay 模式维持现状。

**点击与菜单（demo 实测要点）**
- 托盘菜单自己画的应用（火绒、Electron 等）靠 `WM_ACTIVATE(WA_INACTIVE)` 关菜单。所以点托盘图标时，MenuBar 必须能被激活：按下时 `SetForegroundWindow(menubar)`，不能对这个区域返回 `MA_NOACTIVATE`。MenuBar 其他区域保持不抢焦点。
- 转发点击前，先 `AllowSetForegroundWindow(ASFW_ANY)`，再 `AllowSetForegroundWindow(pid)` + `SetForegroundWindow(icon.hwnd)`。
- 需要一个铺满屏幕的底层桌面窗口（D5）。点桌面空白处时由它接住激活，自绘菜单才能正常收起。
- UIPI：本壳是中等权限时，发给管理员权限程序的点击会被拦截。处理：记日志，并走现有 Tier B' 回退。`uiAccess` 签名不在本 change 范围。

**托盘渲染**
- 图标表变化后，通过现有 `TrayScanner`/commit 通道推给 `shell-ui` `tray_strip.rs`。双区布局、拖拽、`TrayLayoutStore` 持久化都不变。
- `Shell_NotifyIconGetRect` 用 `tray_strip` 每帧算出的图标屏幕矩形回答。图标被折叠隐藏时，回答 `›` 展开按钮的矩形。
- `ABM_GETTASKBARPOS` 返回 MenuBar 所在边和矩形（`ABE_TOP`）。

### D5：shell 会话职责

| 职责 | 做法 | 验证方式 |
|---|---|---|
| 告诉 Winlogon shell 已就绪 | 移植 demo `signal_shell_ready`：`SetEvent` `Global\msgina: ShellReadyEvent` 与 `ShellDesktopSwitchEvent` | 登录不再黑屏等约 30 s |
| 启动项 | 读 `HKCU/HKLM\...\Run`、`RunOnce`、两个启动文件夹，按 explorer 顺序启动；`RunOnce` 执行后删除 | 对比 Overlay 模式下启动的进程集合 |
| 桌面 | 一个铺满各显示器、`HWND_BOTTOM` 的窗口画壁纸（`SPI_GETDESKWALLPAPER` + `WM_SETTINGCHANGE` 更新） | 换壁纸立即生效 |
| 热键 | `RegisterHotKey` Win+E、Win+R、Win+D 等；Win 单键打开 Launcher | 逐个按 |
| 工作区 | `SPI_SETWORKAREA` 只扣 MenuBar（规则不变） | 最大化窗口不压 MenuBar |

`SetShellWindow`/`SetProgmanWindow`/`SetTaskmanWindow` 是未公开的 user32 函数，若 Spike 证明需要，按 AGENTS.md 只用 `windows_link::link!` 绑定。

### D6：AGENTS.md §1 新规则

| 规则 | Overlay | Shell |
|---|---|---|
| 不准结束 `explorer.exe` | 适用 | 适用（文件窗口也是 explorer 进程） |
| 四条恢复路径 → `emergency_restore_all()` | 恢复隐藏的任务栏/桌面 + `ABM_REMOVE` + 恢复隐藏窗口 | 恢复隐藏窗口 + 启动 `explorer.exe` 当 shell + 退出 |
| 无头模式（`--snap` 等） | 不隐藏任务栏、不注册 AppBar | 同左，且不创建托盘窗口、不广播 `TaskbarCreated` |
| XAML TAP 作用域 | 适用 | 不适用（没有 explorer 任务栏） |
| 只允许写 `HKCU` 的 `Winlogon\Shell` | — | 适用，且必须先备份 |
| 不注入 explorer、不 hook 系统 DLL | 适用 | 适用 |
| 托盘 `WM_COPYDATA` 不阻塞（`try_lock` + 带超时发送） | 适用 | 适用 |

### D7：Spike 先行，作为是否继续的关口

在新建的本地测试账户上安装 Shell 模式，逐项记录：

| 项 | 预期风险 |
|---|---|
| 商店应用 / 设置 能否打开 | 高（Cairo 用户反馈此为主要障碍） |
| Toast 通知是否显示 | 中 |
| Alt+Tab 是哪种界面 | 中 |
| 虚拟桌面、Win+Tab、贴靠布局 | 高 |
| 输入法切换与候选窗 | 中 |
| 文件打开/保存对话框 | 低 |
| 第三方托盘图标数量与点击 | 低（已实测可收到） |

任何「高」项失败且无替代时，回到这里重新评估，不进入正式实现。

## Risks / Trade-offs

- **黑屏**：D3 守护进程回退 + 只写 HKCU + 测试账户。最后手段：`Ctrl+Alt+Del → 任务管理器 → 运行新任务 → explorer.exe`，或另一个管理员账户运行 `--uninstall-shell`。
- **系统功能缺失**：由 D7 Spike 暴露，缺失项写进文档，不在用户机器上静默降级。
- **两套托盘路径**：Overlay 和 Shell 并存增加维护成本。共用解析与 UI，只在来源层分叉。
- **回滚**：`--uninstall-shell` 后注销重新登录即回到 explorer。

## Spike 结果（2026-12-03，Win11 25H2 26200.9974，已暂停评审）

- **D7 实测结论**：在本地测试账户将 `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` 指向 `shell-app.exe` 登录验证，微软商店（`ms-windows-store:`）与系统设置（`ms-settings:`）两个「高」风险项均无法打开，命中 D7 关口停止条件。
- **根因取证**：
  - `ImmersiveShell`（`CLSID {C2F03A33-21F5-47FA-B4BB-156362A2F239}`）注册表下无 `InProcServer32` / `LocalServer32`，只能由 `explorer.exe` 作为主壳启动时调用 `CoRegisterClassObject` 注册；
  - `twinui.pcshell.dll` / `windows.immersiveshell.serviceprovider.dll` 无公开启动入口，强耦合 `hShell_TrayWnd` 且需调用 `CreateWindowInBand`/`SetWindowBand`（Win32k 强制校验微软系统签名级别 `SE_SIGNING_LEVEL_WINDOWS`），第三方进程无法自行加载激活；
  - 同步排查了所有无注入深层通道：`CLSID_TrayNotify`（`ITrayNotify`）活体 `CoCreateInstance` 返回 `0x80040154`（`REGDB_E_CLASSNOTREG`）；「设置 → 其他系统托盘图标」（`SettingsHandlers_DesktopTaskbar.dll`）仅读写 `HKCU\Control Panel\NotifyIconSettings`；XAML 托盘（`Taskbar.dll` + `SystemTray.dll` + `windowsudk.shellcommon.dll`）完全封闭在 `explorer.exe` 进程内，不存在类似 `WpnUserService` 的跨进程实时订阅接口。
- **「先启本壳再启 `explorer.exe`」机制结论**：
  - `explorer.exe` 无参启动判定（`sub_0x11800`）按命令行、`Winlogon\Shell`、`FindWindowW("Progman"|"Proxy Desktop")` 与 `Local\ExplorerIsShellMutex` 决策，**不检查** `Shell_TrayWnd` 或 `GetShellWindow()`；未通过检查仅开文件窗口不启动 `ImmersiveShell`（商店/设置仍不可用），通过检查则同路径拉起 `ImmersiveShell` 并创建自身 `Shell_TrayWnd`；
  - `shell32!Shell_NotifyIconW`（RVA `0x1ecb0`）每次走 `FindWindowW("Shell_TrayWnd", NULL)` → `SendMessageTimeoutW(WM_COPYDATA)` 按 Window Band Z-order 命中；且本机 `twinui.pcshell.dll` 存在 32 处 `FindWindowW("Shell_TrayWnd") -> GetPropW/PostMessageW` 调用，长期抢占 `Shell_TrayWnd` 会污染系统组件属性查询，无法兼得商店/设置与无冲突托盘。
- **0.3 就绪事件纠偏**：Win11 26200.9974 真实内核事件为 `ShellReadyEvent`（会话局部 `Local\ShellReadyEvent`）、`ShellDesktopSwitchEvent` 与登录期 `Local\ShellStartupEvent`；本机不存在 XP 遗留的 `Global\msgina: ShellReadyEvent`（`OpenEventW` 返回 `GetLastError=2`）。`user32.dll` 仍导出 `SetShellWindow`/`SetTaskmanWindow`，但补发就绪事件与调用 `SetShellWindow` 均不能解决 `ImmersiveShell` 缺位。
- **0.4 评审结论**：触发 D7「高」风险项失败且无免注入可靠替代，**暂停/冻结 `replace-explorer-shell`（不进入阶段 1–5）**。项目坚守 Overlay 模式以保障商店、系统设置与 UWP 100% 兼容；第三方实时托盘后续另立「Overlay + 轻量单线程只读旁路 Hook DLL（参考 `YASB`/`Seelen-UI`，内置 Mutex Watchdog 崩溃自卸载 + 被拦截自动降级无注入）」新提案推进。
