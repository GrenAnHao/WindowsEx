# Shell Safety Specification

## ADDED Requirements

### Requirement: 不注入、不结束 explorer
系统 SHALL NOT 结束 `explorer.exe`、向任何进程注入代码，或 hook 系统 DLL。

#### Scenario: 静态检查
- **WHEN** `architecture_lints.rs` 扫描 `crates/*/src`
- **THEN** 不存在指向 explorer 的 `TerminateProcess`、`CreateRemoteThread`、`SetWindowsHookEx` 全局 DLL 钩子

### Requirement: 只写当前用户的 shell 注册
注册 shell 时系统 SHALL 只写 `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell`，并在写入前备份原值。

#### Scenario: 静态检查无 HKLM 写入
- **WHEN** 扫描源码
- **THEN** 不存在对 `HKEY_LOCAL_MACHINE` 下 `Winlogon` 的写入

#### Scenario: 备份先于写入
- **WHEN** 执行 `--install-shell`
- **THEN** `shell_backup.json` 写入成功后才修改注册表；备份失败则不修改并报错

### Requirement: 按模式紧急恢复
四条触发路径（panic hook、`SetConsoleCtrlHandler`、RAII `Drop`、`Ctrl+Alt+Shift+Q`）SHALL 调用同一个幂等的 `emergency_restore_all()`，其动作取决于当前模式。

#### Scenario: Overlay 模式恢复
- **WHEN** Overlay 模式下触发
- **THEN** explorer 任务栏与桌面重新显示，执行 `ABM_REMOVE`，被隐藏的应用窗口恢复

#### Scenario: Shell 模式恢复
- **WHEN** Shell 模式下触发
- **THEN** 被隐藏的应用窗口恢复，启动 `explorer.exe` 作为 shell，本进程以非 0 码退出且 `shell-launcher` 不再重启它

#### Scenario: 重复调用
- **WHEN** 连续调用两次 `emergency_restore_all()`
- **THEN** 只启动一个 `explorer.exe`

### Requirement: 无头模式不接管
传入 `--snap`、`--tree`、`--list-windows`、`--desktop`、`--script` 时，系统 SHALL NOT 隐藏任务栏、注册 AppBar、创建 `Shell_TrayWnd` 窗口或广播 `TaskbarCreated`。

#### Scenario: 快照运行
- **WHEN** 以 `--snap` 启动
- **THEN** 系统中 `Shell_TrayWnd` 窗口数量不变

### Requirement: 托盘消息不阻塞调用方
处理托盘 `WM_COPYDATA` 时系统 SHALL 只使用 `try_lock` 与带超时的跨进程发送。

#### Scenario: 状态锁被占用
- **WHEN** tracker 持锁时有应用调用 `Shell_NotifyIconW`
- **THEN** 事件入队，`WM_COPYDATA` 在 200 ms 内返回
