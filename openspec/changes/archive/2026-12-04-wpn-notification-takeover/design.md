# Design: `wpn-notification-takeover`

## Context

参考实现：`E:\Coding\demo\wpn-takeover`（`windows` 0.58，edition 2021，`ffi.rs` 手写 `#[link] extern`）。项目约束与它不同，不能原样拷贝：

| demo 做法 | 项目约束（AGENTS.md） | 移植做法 |
|---|---|---|
| `ffi.rs` 手写 `#[link(name="user32")] extern` | 禁止手写 `#[link]` | 改用 `windows` 0.62 对应 feature |
| 手写 COM 虚表（`datasink.rs` 25 处 `unsafe`） | 优先 typed 投影 | `windows-core` `#[interface]` 声明 `INotificationController` / `INotificationControllerDataSink`，`#[implement]` 实现 sink |
| ntdll WNF（`RtlSubscribeWnfStateChangeNotification` 等） | 未公开 NTDLL 只能用 `windows_link::link!` | `windows_link::link!("ntdll.dll" ...)` |
| `winsqlite3.dll` 动态加载 | `badges.rs` 已有 `OwnedLibrary::load` | 沿用该加载器 |
| 回调里 `Mutex<Sender>` 投递 | MTA/STA 铁律 | sink 回调只投递事件即返回；`ShellExecuteW` 转 STA worker |
| GDI 分层卡片 `UpdateLayeredWindow` | 渲染只走 rune + wgpu | 不移植，新写横幅视图 |

## Goals / Non-Goals

**Goals**
- 新通知从发出到横幅上屏 ≤ 100 ms（demo 实测 20–45 ms）。
- 空闲时通知链路 0 次读库、0 个定时器。
- 任何异常退出后，系统原生横幅能恢复。

**Non-Goals**
- 包身份、非 WPN 弹窗。

## Decisions

### D1：模块位置

```
crates/shell-app/src/os_services/wpn/
  mod.rs         公开 DTO 与事件流：WpnEvent::{Added, Updated, Deleted}
  datasink.rs    专用 MTA 线程：CLSID_MainController → RegisterDataSink(0x0E) → 等事件
  wnf.rs         WNF_WPN_USER_PLATFORM_READY 订阅（windows_link::link!）
  wpndb.rs       只读增量读库（由 badges.rs 迁入并合并 demo 逻辑）
  toast_xml.rs   ToastGeneric / ToastText02 / ToastImageAndText02 解析
  activate.rs    点击回放激活
  suppress.rs    原生横幅开关的备份、写入、还原
crates/shell-win32/src/badges.rs   只保留角标计数，读库调用 os_services::wpn::wpndb
```

COM 与 WinRT 全部留在 `os_services` 内，对外只暴露纯 Rust 的 `Notification` DTO（字段对齐 demo `model.rs`：`id, aumid, app_name, title, body, launch, activation_type, scenario, tag, group, arrival_time, icon`）。

### D2：DataSink 生命周期

1. 线程 `CoInitializeEx(COINIT_MULTITHREADED)`。这是常驻注册，不放进 `thread_pool::submit_mta` 的复用池。
2. 先 `wpndb::max_toast_id()` 作为基线，再 `RegisterDataSink(sink, &cookie, 0x0E)`。
3. 回调 `NotificationsAdded/Updated/Deleted` 只在 `count == 1` 时读 `+0` 处的 Id 字符串作提示（批量清除 `count > 1` 时投递 `Deleted(None)`，下游需兼容 `None` 做差集校验）。正文一律从库里读，不读私有结构后半段。投递后立即返回 `S_OK`。
4. WNF：先 `NtQueryWnfStateData` 取当前 `change_stamp`，避免首次误触发；回调必须校验载荷 `len >= 4 && ready_u32 != 0`（忽略停服时的 `0`，仅在就绪 `1` 时重连），重连采用有限次指数退避重试并记日志，不得静默吞错。
5. 退出时由 `Guard::drop` 执行 `RtlUnsubscribeWnfNotificationWaitForCompletion` → `UnregisterSink(cookie)` → 释放 COM。

失败降级与 WAL 静默看门狗：`CoCreateInstance` 或 `RegisterDataSink` 失败时，退回「监听通知目录写入 + 200 ms 防抖读库」，并写日志（不退回 3 s 轮询）。此外，Win11 26200 上 `WpnUserService` 与 `CDPUserSvc` 共享 `svchost`，若仅原地重启 `WpnUserService`，`NotificationController.dll` 会滞留僵尸态导致 `RegisterDataSink` 仍返 `S_OK` 却永久静默，而 `wpndatabase.db-wal` 仍正常刷新；因此常驻轻量 `ReadDirectoryChangesW` 作为 **WAL 静默看门狗**，一旦检测到 WAL 写入而 DataSink 未产出 `Added`，立即增量补捞并切换降级。

### D3：读库

```sql
SELECT n.Id, COALESCE(h.PrimaryId,''), COALESCE(n.Payload,''),
       COALESCE(n.[Tag],''), COALESCE(n.[Group],''), n.ArrivalTime
FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId
WHERE n.Id > ? AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32
```

- 每次查询都是 `open_v2(READONLY)` → 查 → `close`，不长期持有读事务，避免卡住 WAL checkpoint。
- 打不开或遇锁时，回退到现有 `badges.rs` 的三件套快照拷贝。
- 收到事件却没读到新行时，重试 3 次，每次间隔 15 ms。

### D4：原生横幅抑制

- 路径：`HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings`，值 `NOC_GLOBAL_SETTING_TOASTS_ENABLED`（`REG_DWORD`）。
- 启用接管前，把原值（可能不存在、`0` 或 `1`）写进 `%APPDATA%\rune-mac-shell\wpn_suppress.json`，再写 `0`。
- 还原时机：正常退出、`emergency_restore_all()`、`shell-launcher` 回退到 explorer 前、下次启动发现残留标记但接管被关闭时。
- 用 `windows-registry`，改后广播 `WM_SETTINGCHANGE`（经现有 `broadcast_setting_change_async`）。

> 用户原本就关了通知（原值 `0`）时，接管照常读事件填充通知中心，但不弹自绘横幅，与系统语义一致。

### D5：摘除原生记录

读到完整行后，在 MTA 上调用 `UserNotificationListener::Current()?.RemoveNotification(id)`，避免系统通知中心残留重复。Win11 26200 实测无包身份调用成功，且会同步删除 `wpndatabase.db` 对应行并向 DataSink 回发 `Deleted(Some(id))`；因此需维护 `self_removed_ids` 过滤自身回环（防止刚接管的通知被立刻从通知中心/Dock 角标误删），并由本壳内存/本地持久化维护已接管通知历史，不依赖已被摘除的 `wpndatabase.db` 恢复历史。摘除失败则跳过并记日志。

### D6：横幅与交互

- 新增 `shell-compositor` 顶层横幅窗口：Tier 3 玻璃（`blur 36px`、`0.88`/`0.91`），右上角锚定，所在显示器跟随鼠标（`MonitorFromPoint`）。
- 布局与弹簧复用 `macos-kit` `NotificationLane`。同一 `(aumid, tag)` 原地刷新内容，不叠加新卡。
- 鼠标悬停时暂停倒计时。关闭一张后，其余卡片用弹簧重新排列。`Reduce Motion` 时只做 ≤ 80 ms 淡入淡出。
- `SHQueryUserNotificationState` 为 `3`（D3D 独占全屏）或 `4`（演示模式）时不弹，只进通知中心。
- 本壳的勿扰开关只拦截横幅，不拦截入库。

### D7：点击激活

| `activationType` / `launch` | 做法 | 线程 |
|---|---|---|
| `protocol`，或以 `http`/`ms-` 开头 | `ShellExecuteW("open", launch)` | STA worker |
| `foreground` / `background` | 读 `HKCU\Software\Classes\AppUserModelId\<AUMID>\NotificationGUID` → `CoCreateInstance(LOCAL_SERVER)` → `INotificationActivationCallback::Activate`（IID `{53E31837-6600-4A81-9395-75CFFE746F94}`） | MTA |
| 都没有 | 激活该 AUMID 应用的已有窗口 | STA |

### D8：托盘气泡合流

`NIF_INFO` 气泡来自 `replace-explorer-shell` 的托盘宿主（只有 Shell 模式才有）。它转成同一个 `Notification`（`aumid = "tray:<exe>"`）进入横幅队列：
- 弹出时回发 `NIN_BALLOONSHOW`。
- 点击时回发 `NIN_BALLOONUSERCLICK`（`0x0405`）。
- 收到空正文的 `NIF_INFO` 时，撤回对应卡片。

## Risks / Trade-offs

- **未公开 COM 接口可能随系统更新变化**：CLSID/IID 和虚表槽位按 26200 实测。启动时 `QueryInterface` 失败就降级到 D2 兜底，不崩溃。
- **开关残留导致用户收不到通知**：D4 的多处还原 + 启动自检。
- **重复显示**：D5 摘除失败时，系统通知中心会留一份记录。横幅已经被抑制，所以只多一条历史，可以接受。
- **回滚**：关闭接管开关（`--no-wpn-takeover`），然后还原注册表值。

## 本机复核记录（2026-12-03，Win11 26200.9974）

- **0.1 延迟与无包身份 `RemoveNotification`（通过）**：无管理员、无包身份连跑 2 次 `wpn.exe datasink 4 --emit` 均收到 `added=3 deleted=2`，`ADDED` 延迟 **`7.48–29.30 ms`**、`DELETED` 延迟 **`1.76–16.09 ms`**（批量清除返 `Deleted(None)`）；发出测试通知 `id=564` 后执行 `wpn.exe kill 564` 返回 `RemoveNotification(564) ok`，`wpn live`、`wpndatabase.db` 与 `history` 同步归零。
- **0.2 服务重启 WNF 自动重连（通过）**：单重启共享 `svchost` 内的 `WpnUserService_d801b` 暴露出 `NotificationController.dll` 僵尸静默态（`RegisterDataSink` 返 `S_OK` 但 0 回调、WAL 仍实时刷新）及 demo 未校验 WNF 载荷的缺陷，已纳入上方 D2 设计；管理员整 `svchost`（`WpnUserService_*` + `CDPUserSvc_*`）重启后，WNF 自动重连成功并收到重启后新通知 `ADDED id=582` 与 `DELETED id=Some(582)`（`added=1 deleted=1`）。
