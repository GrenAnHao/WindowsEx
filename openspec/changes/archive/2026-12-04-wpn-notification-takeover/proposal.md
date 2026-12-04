# Proposal: 接管系统通知（WPN Takeover）

## Why

现在的通知链路是「拉」：
- `crates/shell-app/src/main.rs` 每 3 s 刷一次角标。
- `crates/shell-win32/src/badges.rs` 每次把 `wpndatabase.db` 连同 `-wal`/`-shm` 拷到 `%TEMP%` 再读。
- `crates/shell-app/src/os_services/notifications.rs` 的 `UserNotificationListener` 在无包身份时直接返回 `None`。
- 系统原生横幅照常弹出，和本壳的 Liquid Glass 风格不一致。

`E:\Coding\demo\wpn-takeover` 已在无包身份、无管理员权限下验证了完整链路，延迟约 20–45 ms，空闲零开销：

```
应用发 Toast → WpnUserService
  ├─ HKCU NOC_GLOBAL_SETTING_TOASTS_ENABLED=0 → 原生横幅不弹，仍入库、仍发事件
  ├─ LRPC 回调 INotificationControllerDataSink（Added/Updated/Deleted）
  └─ WNF_WPN_USER_PLATFORM_READY → 服务重启后自动重连
        ↓
  wpndatabase.db 只读增量查（Id > last_id），遇锁才回退快照
        ↓
  解析 Toast XML → RemoveNotification 摘除原生记录 → 自绘横幅 → 点击回放激活
```

这条链路不依赖 explorer 是否运行，Overlay 和 Shell 两种模式都能用。

## What Changes

- **事件源**：`os_services` 新增专用 MTA 线程，经 `CLSID_MainController` 调 `RegisterDataSink(flags = 0x0E)` 接收推送；订阅 WNF 在服务重启后重连。
- **读库合并**：`badges.rs` 与 demo `wpndb.rs` 合并为一个读取器。先 `SQLITE_OPEN_READONLY` + `busy_timeout(80ms)` 直接读，遇锁才回退拷贝快照；WAL 未可见时短重试 3 × 15 ms。
- **原生横幅抑制**：写 `HKCU\...\Notifications\Settings\NOC_GLOBAL_SETTING_TOASTS_ENABLED = 0`，先备份原值；退出与紧急恢复时还原。
- **桌面横幅**：新增 rune 渲染的顶层横幅窗口，布局复用 `macos-kit` 的 `NotificationLane`（右上角、10 DIP 堆叠间距）。不移植 demo 的 GDI `UpdateLayeredWindow` 卡片。
- **点击激活**：移植 demo `activate.rs`：`protocol` 走 `ShellExecuteW`（STA 线程）；`foreground`/`background` 走 `INotificationActivationCallback::Activate`。
- **通知中心与角标**：通知中心列表、Dock 角标改由事件更新；删除 `main.rs` 3 s 轮询分支。
- **托盘气泡**：`NIF_INFO` 气泡进同一条横幅队列（Shell 模式由 `replace-explorer-shell` 的托盘宿主提供事件）。
- **免打扰**：本壳的勿扰开关只影响自绘横幅，通知照常入库进通知中心。

## Out of Scope

- 不需要包身份（sparse MSIX），不改 `PushNotifications\ToastEnabled`，不改单应用 `Settings\<AUMID>\Enabled`（这两项会让平台直接丢弃通知）。
- 不接管不走 WPN 的应用自绘弹窗。
- 不移植 demo 的 `ui.rs` / `icons.rs` GDI 渲染、`emit.rs` / `focus.rs` / `history.rs` 诊断工具、`util.rs` 开机自启。

## Capabilities

### New Capabilities
- `notification-event-source`: DataSink 推送、WNF 重连、只读增量读库、合并 `badges.rs`。
- `notification-presentation`: 原生横幅抑制与还原、自绘横幅、点击激活、勿扰、气泡合流。

### Modified Capabilities
<!-- 无：openspec/specs/ 下暂无已归档 spec。 -->

## Impact

- **`crates/shell-app/src/os_services/`**: 新增 `wpn/{datasink,wpndb,toast_xml,activate,suppress}.rs`；`notifications.rs` 改为消费事件。
- **`crates/shell-win32/src/badges.rs`**: 读库逻辑迁入 `os_services/wpn/wpndb.rs`，`badges.rs` 只留角标计算。
- **`crates/shell-win32/src/explorer_guard.rs`**: `emergency_restore_all()` 增加「还原原生横幅开关」。
- **`crates/shell-compositor`** / **`crates/shell-ui`**: 新增桌面横幅窗口与视图。
- **`crates/shell-app/src/main.rs`**: 删除 3 s 角标 tick。
- **`crates/shell-app/tests/architecture_lints.rs`**: 例外条目（未公开 COM、WNF）登记。
- **风险**：本壳崩溃且没还原开关时，用户会收不到任何通知。由四条恢复路径、`shell-launcher` 回退和启动时自检三层兜底。
