# Shell Tray Host Specification

## ADDED Requirements

### Requirement: Shell 模式下作为真托盘
`Shell` 模式下，系统 SHALL 创建唯一的 `Shell_TrayWnd`，自行处理 `WM_COPYDATA` 的 `dwData` 0（AppBar）、1（`Shell_NotifyIcon`）、3（`GetRect`），不转发。

#### Scenario: 第三方图标注册
- **WHEN** 一个应用调用 `Shell_NotifyIconW(NIM_ADD)`
- **THEN** 图标出现在 MenuBar 托盘，调用返回 `TRUE`

#### Scenario: 重复添加
- **WHEN** 同一 `(hWnd, uID)` 第二次 `NIM_ADD`
- **THEN** 返回 `FALSE`，与 explorer 语义一致

#### Scenario: 已运行应用重新注册
- **WHEN** 托盘窗口创建完成
- **THEN** 广播 `TaskbarCreated`，已运行的托盘应用重新出现

#### Scenario: AppBar 注册
- **WHEN** 第三方程序调用 `SHAppBarMessage(ABM_NEW)` 再 `ABM_SETPOS`
- **THEN** 该区域从 `usable_desktop_rect_for_monitor` 中扣除

### Requirement: Shell 模式托盘零轮询
`Shell` 模式下系统 SHALL NOT 运行 `ToolbarWindow32`、UIA 或 `NotifyIconSettings` 扫描，也不启用托盘周期定时器。

#### Scenario: 空闲
- **WHEN** 60 s 内没有托盘消息
- **THEN** 托盘线程没有被定时唤醒

#### Scenario: 程序退出未删除图标
- **WHEN** 托盘图标所属进程退出且未发 `NIM_DELETE`
- **THEN** 通过进程句柄等待移除该图标

### Requirement: NOTIFYICONDATA 按实测协议解析
系统 SHALL 按 Win11 26200 实测偏移解析 `dwData == 1` 载荷：魔数 `0x34753423`，`hWnd`、`hIcon`、`hBalloonIcon` 都按 4 字节符号扩展读取。

#### Scenario: 64 位壳收 32 位句柄
- **WHEN** 载荷 `+12` 处是 4 字节 `hWnd`
- **THEN** 解析结果等于 `i32 as isize`，与调用方位数无关

#### Scenario: 增量修改
- **WHEN** `NIM_MODIFY` 只带 `NIF_TIP`
- **THEN** 只更新提示文字，图标与状态不变

#### Scenario: 状态掩码
- **WHEN** `NIM_MODIFY` 带 `NIF_STATE`，`dwStateMask = NIS_HIDDEN`
- **THEN** 只改 `NIS_HIDDEN` 位

#### Scenario: 修改不存在的图标
- **WHEN** 对不存在的键 `NIM_MODIFY`
- **THEN** 返回 `0`

#### Scenario: GUID 主键
- **WHEN** 载荷带 `NIF_GUID`
- **THEN** 以 `guidItem` 作为图标主键

### Requirement: AppBar 宿主
系统 SHALL 处理 `dwData == 0` 的 `APPBARMSGDATA`，对 `ABM_QUERYPOS`、`ABM_SETPOS`、`ABM_GETTASKBARPOS` 用 `SHLockShared(hSharedMemory, dwSourceProcessId)` 写回结果并返回 `1`。

#### Scenario: 查询任务栏位置
- **WHEN** 应用调用 `SHAppBarMessage(ABM_GETTASKBARPOS)`
- **THEN** 得到 `uEdge = ABE_TOP` 和 MenuBar 的屏幕矩形

#### Scenario: 不反向发消息
- **WHEN** 处理任意 AppBar 消息
- **THEN** 不向调用方窗口发送 `WM_COPYDATA`

### Requirement: 托盘菜单能正常收起
点击托盘图标时，系统 SHALL 让 MenuBar 可被激活，并在转发前放行前台权限。

#### Scenario: 自绘菜单点空白收起
- **WHEN** 右键火绒或 Electron 应用的托盘图标打开菜单，再点桌面空白处
- **THEN** 菜单关闭

#### Scenario: 切换菜单
- **WHEN** 一个托盘菜单开着时点另一个托盘图标
- **THEN** 前一个菜单关闭，后一个打开

### Requirement: 气泡转发
系统 SHALL 把 `NIF_INFO` 气泡转成通知事件交给 `wpn-notification-takeover` 的横幅队列。

#### Scenario: 气泡显示
- **WHEN** 应用发带非空 `szInfo` 的 `NIF_INFO`
- **THEN** 横幅队列收到一条通知，并向应用回发 `NIN_BALLOONSHOW`
