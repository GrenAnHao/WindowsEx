# Shell Session Duties Specification

## ADDED Requirements

### Requirement: shell 就绪信号
`Shell` 模式下系统 SHALL 在桌面与托盘就绪后通知 Winlogon。

#### Scenario: 登录
- **WHEN** 用户登录且 `shell-app` 完成首帧
- **THEN** 欢迎屏消失，无额外等待

### Requirement: 运行启动项
`Shell` 模式下系统 SHALL 按 explorer 的顺序运行 `Run`、`RunOnce` 注册表项和启动文件夹。

#### Scenario: 启动项一致
- **WHEN** 同一账户分别以 Overlay 与 Shell 模式登录
- **THEN** 由启动项拉起的进程集合一致

#### Scenario: RunOnce 只执行一次
- **WHEN** `RunOnce` 中的项被执行
- **THEN** 该项从注册表删除

#### Scenario: 无头模式
- **WHEN** 以 `--snap` 等无头参数启动
- **THEN** 不运行任何启动项

### Requirement: 桌面与壁纸
`Shell` 模式下系统 SHALL 在每个显示器上绘制壁纸，并随系统设置变化更新。

#### Scenario: 更换壁纸
- **WHEN** 用户在设置里更换壁纸，收到 `WM_SETTINGCHANGE(SPI_SETDESKWALLPAPER)`
- **THEN** 下一帧显示新壁纸

### Requirement: 系统热键
`Shell` 模式下系统 SHALL 注册 Win 系列常用热键。

#### Scenario: Win+E
- **WHEN** 按下 Win+E
- **THEN** 打开一个 explorer 文件窗口
