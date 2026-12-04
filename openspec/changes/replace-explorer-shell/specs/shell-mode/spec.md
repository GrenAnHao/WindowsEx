# Shell Mode Specification

## ADDED Requirements

### Requirement: 运行模式按实际状态判定
系统 SHALL 在启动时根据 `GetShellWindow()` 所属进程判定 `Overlay` 或 `Shell` 模式。

#### Scenario: explorer 是 shell
- **WHEN** `GetShellWindow()` 属于 `explorer.exe`
- **THEN** 进入 `Overlay` 模式，行为与本 change 之前一致

#### Scenario: 没有 shell
- **WHEN** `GetShellWindow()` 返回空，且本进程由 `shell-launcher` 拉起
- **THEN** 进入 `Shell` 模式

### Requirement: shell 安装与卸载
系统 SHALL 提供 `--install-shell` 与 `--uninstall-shell`，并能还原安装前的状态。

#### Scenario: 安装后卸载还原
- **WHEN** 先 `--install-shell` 再 `--uninstall-shell`
- **THEN** `HKCU\...\Winlogon\Shell` 回到安装前的值（原来没有则不存在）

### Requirement: 守护进程崩溃回退
`shell-launcher` SHALL 在 `shell-app` 崩溃后重启它，并在反复崩溃时改为启动 explorer。

#### Scenario: 单次崩溃
- **WHEN** `shell-app` 以非 0 码异常退出
- **THEN** 1 s 后被重新启动

#### Scenario: 连续崩溃
- **WHEN** 60 s 内异常退出 3 次
- **THEN** 启动 `explorer.exe`，`shell-launcher` 退出

#### Scenario: 程序缺失
- **WHEN** 找不到 `shell-app.exe`
- **THEN** 立即启动 `explorer.exe`

#### Scenario: 正常退出
- **WHEN** `shell-app` 以 0 退出
- **THEN** 不重启
