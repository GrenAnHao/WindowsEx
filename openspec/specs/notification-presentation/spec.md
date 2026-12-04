# notification-presentation Specification

## Purpose

定义系统通知接管后的呈现与交互契约，涵盖原生 Toast 横幅的可还原抑制与自检、rune 自绘桌面横幅与勿扰/Reduce Motion 策略、原生记录摘除、点击回放激活以及托盘气泡合流。

## Requirements

### Requirement: 抑制原生横幅并可还原
接管启用时，系统 SHALL 备份并把 `HKCU\...\Notifications\Settings\NOC_GLOBAL_SETTING_TOASTS_ENABLED` 设为 `0`；退出或紧急恢复时 SHALL 还原原值。

#### Scenario: 先备份后写入
- **WHEN** 启用接管
- **THEN** `wpn_suppress.json` 写入成功后才修改注册表

#### Scenario: 崩溃后还原
- **WHEN** 进程 panic 触发 `emergency_restore_all()`
- **THEN** 该值回到接管前（原来没有该值则删除）

#### Scenario: 启动自检
- **WHEN** 启动时发现 `wpn_suppress.json` 残留，且本次没有启用接管
- **THEN** 先还原注册表值，再删除标记文件

#### Scenario: 不碰会丢通知的开关
- **WHEN** 扫描源码
- **THEN** 不写 `PushNotifications\ToastEnabled`，也不写 `Settings\<AUMID>\Enabled`

### Requirement: 自绘桌面横幅
系统 SHALL 用 rune 渲染的顶层窗口在鼠标所在显示器右上角显示通知横幅。

#### Scenario: 同 tag 刷新
- **WHEN** 同一 `(aumid, tag)` 的通知再次到达
- **THEN** 原横幅内容更新，不新增卡片

#### Scenario: 全屏不打扰
- **WHEN** `SHQueryUserNotificationState` 返回 `3` 或 `4`
- **THEN** 不弹横幅，通知仍进入通知中心

#### Scenario: 勿扰
- **WHEN** 本壳勿扰开启
- **THEN** 不弹横幅，通知仍进入通知中心

#### Scenario: Reduce Motion
- **WHEN** Reduce Motion 生效
- **THEN** 横幅出现与消失只做不超过 80 ms 的淡入淡出

### Requirement: 摘除原生记录
读到完整通知后，系统 SHALL 调用 `UserNotificationListener::RemoveNotification(id)`。

#### Scenario: 摘除失败
- **WHEN** `RemoveNotification` 返回错误
- **THEN** 记日志，横幅照常显示

### Requirement: 点击回放激活
点击横幅时，系统 SHALL 按 `activationType` 激活来源应用。

#### Scenario: protocol
- **WHEN** `activationType == "protocol"`
- **THEN** 在 STA 线程用 `ShellExecuteW` 打开 `launch`

#### Scenario: foreground
- **WHEN** `activationType == "foreground"` 且注册表有 `NotificationGUID`
- **THEN** 在 MTA 上调用该 CLSID 的 `INotificationActivationCallback::Activate`，参数为 `launch`

### Requirement: 托盘气泡合流
Shell 模式下，托盘 `NIF_INFO` 气泡 SHALL 进入同一横幅队列。

#### Scenario: 气泡点击
- **WHEN** 用户点击由气泡生成的横幅
- **THEN** 向图标所属窗口回发 `NIN_BALLOONUSERCLICK`

#### Scenario: 气泡撤回
- **WHEN** 应用发送正文为空的 `NIF_INFO`
- **THEN** 对应横幅消失
