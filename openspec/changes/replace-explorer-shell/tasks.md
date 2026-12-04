# Tasks: `replace-explorer-shell`

## 0. Spike（关口，不通过不进入后续）

- [x] 0.1 新建本地测试账户；手动把该账户 `HKCU\...\Winlogon\Shell` 指向当前 `shell-app.exe`（先导出原值）。
- [x] 0.2 逐项记录 design D7 表格：商店应用、设置、Toast、Alt+Tab、虚拟桌面/Win+Tab/贴靠、输入法、文件对话框、托盘图标数与点击。（已测出高风险项商店/设置失败，按 D7 冻结不进入阶段 1–5）
- [x] 0.3 确认 Winlogon 就绪信号的事件名与效果；确认是否需要 `SetShellWindow`/`SetTaskmanWindow`。
- [x] 0.4 把结果写进 design.md「Spike 结果」一节；有「高」风险项失败时停下评审。（已测出高风险项商店/设置失败，按 D7 冻结不进入阶段 1–5）

## 1. 安全契约

- [ ] 1.1 按 design D6 重写 `AGENTS.md` §1。
- [ ] 1.2 `emergency_restore_all()` 按模式分支；Shell 模式启动 `explorer.exe` 并防止重复启动；`cargo gc test -p shell-win32 explorer_guard`。
- [ ] 1.3 `architecture_lints.rs` 增加 `shell-safety` 静态检查（无注入、无 HKLM Winlogon 写入）；`cargo gc test -p shell-app --test architecture_lints`。

## 2. 模式与安装

- [ ] 2.1 模式判定（D1）与 `--mode` 测试开关；单测。
- [ ] 2.2 `--install-shell` / `--uninstall-shell`（D2），用 `windows-registry`；单测覆盖「备份失败不写入」。
- [ ] 2.3 新建 `crates/shell-launcher`（D3）；单测覆盖崩溃计数与回退决策（纯逻辑）。
- [ ] 2.4 Tier 3（新增 crate 与依赖）：`cargo gc clippy --workspace --all-targets -- -D warnings`、`cargo gc test --workspace`。

## 3. 真托盘（排在 `optimize-project-structure` 1.7 之后）

参考源：`E:\Coding\demo\wpn-takeover\src\tray.rs`、`bar.rs`，`E:\Coding\demo\demo\README-tray.md`。

- [ ] 3.1 用 demo 偏移表校正 `parse_shell_tray_copydata` / `parse_notify_icon_rect_query`（4 字节句柄、`dwStateMask`、`guidItem`、`szInfo`/`szInfoTitle`）；单测用 demo 抓到的真实载荷字节作固定样本。
- [ ] 3.2 Shell 模式图标表：`NIM_ADD/MODIFY/DELETE/SETVERSION/SETFOCUS` 语义按 design D4；`CopyIcon` 持有副本；单测覆盖返回值与增量合并。
- [ ] 3.3 `appbar` 模块新增 `AppBarHost`：解析 64 字节 `APPBARMSGDATA`，`SHLockShared` 写回；接入 `usable_desktop_rect_for_monitor`；单测覆盖 `QUERYPOS/SETPOS/GETTASKBARPOS`。
- [ ] 3.4 `Shell_NotifyIconGetRect` 接 `tray_strip` 实时矩形（折叠时回答 `›` 按钮矩形）。
- [ ] 3.5 点击链路：`ASFW_ANY` 前置；MenuBar 托盘区按下时 `SetForegroundWindow(menubar)`；底层桌面窗口接住空白点击。
- [ ] 3.6 `NIF_INFO` 气泡发给 `wpn-notification-takeover` 横幅队列；回发 `NIN_BALLOONSHOW` / `NIN_BALLOONUSERCLICK`。
- [ ] 3.7 `ChangeWindowMessageFilterEx`；启动后广播 `TaskbarCreated`；Shell 模式关闭所有托盘扫描与定时器；进程退出用句柄等待。
- [ ] 3.8 验证：`cargo gc test -p shell-win32 tray`、`cargo gc test -p shell-win32 appbar`、`cargo gc test -p shell-app --test tray_click_handoff_spec --test tray_hover_preemption`。
- [ ] 3.9 测试账户冒烟：托盘图标数 ≥ demo 实测的 12 个；火绒、Electron 右键菜单点空白能收起；对比 demo `wpn.exe tray-host` 打印的事件序列一致。

## 4. 会话职责

- [ ] 4.1 新增 `shell-win32` `session` 模块：就绪信号、启动项（含 `RunOnce` 删除）；无头模式跳过。
- [ ] 4.2 桌面壁纸窗口（每显示器，`HWND_BOTTOM`，响应 `WM_SETTINGCHANGE`）。
- [ ] 4.3 Win 系列热键。
- [ ] 4.4 按 Spike 结果补齐或记录缺失项。

## 5. 冒烟与收尾

- [ ] 5.1 测试账户：安装 → 注销登录 → 用 30 分钟 → 卸载 → 注销登录，确认回到 explorer。
- [ ] 5.2 故意让 `shell-app` 连续崩溃 3 次，确认自动回到 explorer。
- [ ] 5.3 `Ctrl+Alt+Shift+Q` 在两种模式下都能恢复可用桌面。
- [ ] 5.4 `cargo gc build --workspace --release --target-dir target\release-verify`；`openspec validate replace-explorer-shell --strict`。
