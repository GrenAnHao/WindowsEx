# Tasks: `wpn-notification-takeover`

参考源：`E:\Coding\demo\wpn-takeover\src\{datasink,wpndb,pipeline,toastxml,activate,model}.rs`。

## 0. 本机复核

- [x] 0.1 在本机运行 demo `.\bin\wpn.exe datasink 4 --emit`，记录延迟；确认 `RemoveNotification` 在无包身份下成功。
- [x] 0.2 重启 `WpnUserService`，确认 demo 能自动重连。

## 1. 安全先行

- [x] 1.1 `os_services/wpn/suppress.rs`：备份、写入、还原（`windows-registry`）；单测覆盖「原值不存在 / 0 / 1」三种情况。
- [x] 1.2 `emergency_restore_all()` 调用还原；启动自检残留标记；`shell-launcher` 回退前也调用还原。
- [x] 1.3 `architecture_lints.rs`：禁止写 `PushNotifications\ToastEnabled` 和 `Settings\<AUMID>\Enabled`；`sqlite3_open_v2` 只允许出现在 `wpndb.rs`；登记 WNF 的 `windows_link::link!` 例外。

## 2. 事件源

- [x] 2.1 `wpndb.rs`：从 `badges.rs` 迁入加载器与快照逻辑，加只读快路径和增量查询；`badges.rs` 改为调用它；单测覆盖快照回退。
- [x] 2.2 `datasink.rs`：`#[interface]` / `#[implement]` 声明与实现；专用 MTA 线程；`Guard` 清理。
- [x] 2.3 `wnf.rs`：`windows_link::link!` 绑定，处理首次 `change_stamp`。
- [x] 2.4 降级：目录监听 + 200 ms 防抖。
- [x] 2.5 `toast_xml.rs`：合并 demo `toastxml.rs` 与 `badges.rs` `parse_toast_xml_metadata`；单测覆盖三种模板。
- [x] 2.6 验证：`cargo gc clippy -p shell-app --tests -- -D warnings`、`cargo gc test -p shell-app wpn`、`cargo gc test -p shell-win32 badges`。

## 3. 展示与激活

- [x] 3.1 `activate.rs`：按 design D7 分线程实现；单测覆盖分支选择（纯逻辑）。
- [x] 3.2 `shell-compositor` 横幅窗口 + `shell-ui` 横幅视图（复用 `NotificationLane`）；`--snap` 快照检查无裁切。
- [x] 3.3 全屏/演示模式、勿扰、Reduce Motion 判定。
- [x] 3.4 通知中心与 Dock 角标改为订阅 `WpnEvent`；删除 `crates/shell-app/src/main.rs` 中 `tick_count.is_multiple_of(3)` 角标分支。
- [x] 3.5 气泡合流接口：定义 `TrayBalloon → Notification` 转换（Shell 模式托盘宿主落地后接上）。

## 4. 门禁与冒烟

- [x] 4.1 Tier 3：`cargo gc clippy --workspace --all-targets -- -D warnings`、`cargo gc test --workspace`、`cargo gc build --workspace --release --target-dir target\release-verify`。
- [x] 4.2 冒烟：浏览器网页通知、Electron 应用、系统通知各发一条，确认横幅、点击跳转、通知中心正确；原生横幅不出现。（真机实测 `mode=DataSink` 零误降级、原生横幅抑制、右上角双卡 Tier 3 横幅 + 同 Tag 原地刷新 + 通知中心与 `RemoveNotification` 摘除通过）
- [x] 4.3 分别用 panic、`Ctrl+Alt+Shift+Q`、任务管理器强杀（靠 `shell-launcher` 回退或下次启动自检）结束本壳，再发一条通知，确认原生横幅恢复。（真机实测 `Ctrl+Alt+Shift+Q` / 正常退出 / 强杀+启动自检还原原生横幅全部通过，panic 路径由单测覆验）
- [x] 4.4 `openspec validate wpn-notification-takeover --strict`。
