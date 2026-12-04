# Proposal: 完全替代 explorer 成为系统 shell

## Why

目标：拿到第三方托盘图标等「直接通知」的 shell 信号。

已实测（explorer 全程运行）：
- 自建同名 `Shell_TrayWnd` + `TrayNotifyWnd` 子窗口，并把它推到 `HWND_TOPMOST`，`FindWindow("Shell_TrayWnd")` 返回我们的窗口。
- 用全新进程调用 `Shell_NotifyIconW(NIM_ADD)`：代理命中 0 条，图标仍进 explorer（pid 64796）。
- 结论：shell32 投递时不按类名查找，而是认 shell 进程的托盘窗口。混合截获（原 `hybrid-shell-interception`）不可行，已撤回。

| 方案 | explorer | 第三方托盘 | 代价 |
|---|---|---|---|
| 本壳当 shell（`HKCU\...\Winlogon\Shell`） | 不作为 shell 启动 | ✅ 实测 12~14 个 | 桌面、启动项、部分系统功能要自己补 |
| 注入 explorer hook `Shell_NotifyIcon` | 不动 | ✅ | DLL 注入、杀软敏感、更新要适配 |
| 只做系统图标 | 不动 | ❌ | 无 |

选第一种。注入与本项目「不注入 explorer」原则冲突，不采用。

`crates/shell-win32/src/tray.rs` 现有的 `Shell_TrayWnd` 代理与 `TaskbarCreated` 广播逻辑，按实测在 explorer 存活时收不到消息；它们的解析代码在 shell 模式下可直接复用为真托盘。

## What Changes

- **双运行模式**：
  - `Overlay`（默认，现状）：explorer 是 shell，本壳隐藏其任务栏覆盖显示。托盘只能拿系统图标 + 现有兜底来源。
  - `Shell`（新增，需显式安装）：本壳是 shell，explorer 不作为 shell 启动。
- **shell 注册工具**：`shell-app --install-shell` / `--uninstall-shell`，只写 `HKCU`，安装前备份原值，并提供恢复。
- **守护进程 `shell-launcher`**：`Winlogon\Shell` 指向它。它拉起 `shell-app`，崩溃后自动重启；60 s 内崩溃 3 次就改为启动 `explorer.exe` 当 shell。
- **shell 职责补齐**（explorer 不在时没人做的事）：成为真托盘（`dwData` 0/1/3 不再转发）、广播 `TaskbarCreated`、通知 Winlogon shell 已就绪、运行启动项（Run 键、启动文件夹、RunOnce）、自绘桌面与壁纸、注册 Win 系列热键。
- **先做验证（Spike）**：在测试账户里逐项实测商店应用、设置、通知 Toast、Alt+Tab、虚拟桌面、输入法、文件对话框是否可用。Spike 结论决定后续范围。
- **重写 AGENTS.md §1**：按模式拆分安全规则（见 design D6）。

## Out of Scope

- 不写 `HKLM` 的 `Winlogon\Shell`，不影响其他账户。
- 不注入 explorer，不 hook 系统 DLL。
- 不自己实现文件管理器（文件窗口仍用 `explorer.exe <路径>`）。
- 不实现开始菜单的全部功能；用现有 Launcher / Spotlight 代替。

## Capabilities

### New Capabilities
- `shell-mode`: 双模式、注册/卸载、守护进程、崩溃回退。
- `shell-tray-host`: shell 模式下作为真托盘接收并回应 `Shell_NotifyIcon` / AppBar / GetRect。
- `shell-session-duties`: shell 就绪信号、启动项、桌面与壁纸、系统热键。
- `shell-safety`: 两种模式下的安全与恢复契约（替代 AGENTS.md §1）。

### Modified Capabilities
<!-- 无：openspec/specs/ 下暂无已归档 spec。 -->

## Impact

- **新 crate `crates/shell-launcher`**：极小的守护进程，只依赖 `windows` 与标准库。
- **`crates/shell-win32`**: `tray`（真托盘模式）、`explorer_guard`（按模式分支）、`appbar`（自己处理 AppBar 消息）、新增 `session`（就绪信号、启动项）。
- **`crates/shell-app`**: `cli.rs`（新参数）、启动序列按模式分支、桌面窗口。
- **`AGENTS.md`**: §1 重写。
- **参考实现**：`E:\Coding\demo\wpn-takeover\src\tray.rs`、`bar.rs`（托盘、AppBar、就绪信号的实测协议）。
- **关联**：托盘气泡交给 `wpn-notification-takeover` 的横幅队列。
- **顺序**：Spike 先做，不依赖其他 change；正式实现排在 `optimize-project-structure` 任务 1.7（`tray.rs` 拆目录）之后。
- **风险**：shell 起不来会黑屏。由守护进程回退、`HKCU` 隔离、测试账户三层兜底。
