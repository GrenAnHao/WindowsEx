# notification-event-source Specification

## Purpose

定义 Windows 推送通知（WPN）的事件驱动采集链路，涵盖专用 MTA 线程 DataSink 推送接收、WNF 服务重启自愈、`wpndatabase.db` 单一实现只读增量读库，以及 COM 激活失败时的防抖降级行为。

## Requirements

### Requirement: DataSink 推送驱动
系统 SHALL 通过 `INotificationController::RegisterDataSink(flags = 0x0E)` 在专用 MTA 线程接收通知的新增、更新、删除事件。

#### Scenario: 新通知到达
- **WHEN** 任一应用发出 WPN Toast
- **THEN** 100 ms 内产生一个 `WpnEvent::Added`，含从数据库读出的标题、正文、AUMID

#### Scenario: 空闲零开销
- **WHEN** 60 s 内没有通知
- **THEN** 读库函数调用次数为 0，通知线程没有定时器

#### Scenario: 回调不阻塞
- **WHEN** DataSink 回调被调用
- **THEN** 只投递事件就返回 `S_OK`，不在回调里读库

### Requirement: 服务重启自愈
系统 SHALL 订阅 `WNF_WPN_USER_PLATFORM_READY`，在 `WpnUserService` 重启后重新注册 sink。

#### Scenario: 服务重启
- **WHEN** `WpnUserService` 被重启
- **THEN** 之后发出的通知仍能产生 `WpnEvent::Added`

#### Scenario: 首次订阅不误触发
- **WHEN** 刚订阅 WNF
- **THEN** 不因为已有的 `change_stamp` 触发重新注册

### Requirement: 只读增量读库
系统 SHALL 以 `SQLITE_OPEN_READONLY` 打开 `wpndatabase.db`，只查 `Id > last_id` 的行，查完立即关闭；遇锁时回退到快照拷贝。

#### Scenario: 正常读取
- **WHEN** 数据库没有被锁
- **THEN** 不在 `%TEMP%` 生成快照文件

#### Scenario: WAL 未可见
- **WHEN** 收到事件但第一次查询没有新行
- **THEN** 间隔 15 ms 最多重试 3 次

### Requirement: 单一读库实现
`wpndatabase.db` 的读取 SHALL 只在 `crates/shell-app/src/os_services/wpn/wpndb.rs` 中实现。

#### Scenario: 静态检查
- **WHEN** 在 `crates/*/src` 搜索 `sqlite3_open_v2`
- **THEN** 只在 `os_services/wpn/wpndb.rs` 中出现

### Requirement: 推送失败降级
注册失败时，系统 SHALL 改为监听通知目录写入，并做 200 ms 防抖。

#### Scenario: COM 激活失败
- **WHEN** `CoCreateInstance(CLSID_MainController)` 返回错误
- **THEN** 启用目录监听，写一条日志，不启用固定周期轮询
