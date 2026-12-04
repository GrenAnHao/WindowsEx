# Tasks: `optimize-project-structure`

## 0. 基线与 lint 目录化

- [x] 0.1 记录基线：各 crate `cargo gc test -p <crate> -- --list` 测试名清单、公开 API 清单、文件行数表，存到 `$KIROCREW_SCRATCH` 或 PR 描述。
- [x] 0.2 确认无进行中的 change 修改 `tray.rs`、`state.rs`、`popover.rs`、`main.rs`。
- [x] 0.3 `AGENTS.md` 最小解锁：「`tray.rs` 核心严格保持」改为「托盘核心函数体逐字保持，允许整体移入 `tray/core*.rs`」；`shell-win32/src/controls.rs` 等文件路径改为模块路径。只改这几处。
- [x] 0.4 在 `crates/shell-app/tests/architecture_lints.rs` 增加 `module_sources(crate, name)`，把 `main.rs`/`controls.rs`/`appbar.rs`/`explorer_guard.rs`/`raii.rs` 规则改为「文件或同名目录」；验证 `cargo gc test -p shell-app --test architecture_lints` 在旧结构上通过。

## 1. 拆分巨型文件（每个文件一个 commit，只移动）

- [x] 1.1 `crates/shell-ui/src/popover.rs` → `popover/`；验证 `cargo gc clippy -p shell-ui --tests -- -D warnings`、`cargo gc test -p shell-ui popover`。
- [x] 1.2 `crates/shell-ui/src/state.rs` → `state/`；验证同上（过滤 `state`），并跑 `tests/snapshots.rs` 确认快照无差异。
- [x] 1.3 `crates/shell-app/src/popovers.rs` → `popovers/`；验证 `cargo gc clippy -p shell-app --tests -- -D warnings`、`cargo gc test -p shell-app popover`。
- [x] 1.4 `crates/shell-app/src/state.rs` → `state/`；验证同上（过滤 `state`）。
- [x] 1.5 `crates/shell-app/src/main.rs` → `main.rs` + `app/`；验证 `architecture_lints`、`startup_cold_start`。
- [x] 1.6 `crates/shell-win32/src/window_tracker.rs` → `window_tracker/`；验证 `cargo gc clippy -p shell-win32 --tests -- -D warnings`、`cargo gc test -p shell-win32 window_tracker`。
- [x] 1.7 `crates/shell-win32/src/tray.rs` → `tray/`（核心逐字移入 `core*.rs`）；验证 `cargo gc test -p shell-win32 tray`、`cargo gc test -p shell-app --test tray_click_handoff_spec --test tray_hover_preemption`；`git diff -M --color-moved` 确认无函数体改动。
- [x] 1.7b 1.7 之后单独一个 commit（只改注释，不改代码）：改正 `tray` 模块里与实测不符的说法。实测结论：explorer 存活时，同名 `Shell_TrayWnd` 代理即使 `FindWindow` 返回它、即使 `HWND_TOPMOST`，也收不到 `Shell_NotifyIconW`（新进程命中 0 条），shell32 只投递给 shell 进程的托盘窗口。要改的位置：
  - 模块头 `Tier 0b` 段（原 `tray.rs` 第 20–27 行）：删去「apps re-register on our synthetic `TaskbarCreated`」「proxy re-asserts `HWND_TOPMOST` every 250 ms so no `Shell_NotifyIcon` call bypasses it」等表述，写明代理仅在本壳当 shell 时有效（见 `replace-explorer-shell`）。
  - `TrayProxyMode` 文档注释（原第 486 行）与 `reassert_tray_proxy_topmost`（原第 13656 行）：注明 Overlay 模式下抢 Z 序无效。
  - 验证：`cargo gc test -p shell-win32 tray` 通过，`git diff` 只含注释行。
- [x] 1.8 每步后 `cargo gc check --workspace`（Tier 2），并对比 0.1 的测试名与公开 API 清单。

## 2. 内联测试外移

- [x] 2.1 把超过 300 行的 `#[cfg(test)] mod tests` 移到同目录 `tests.rs`；验证测试名清单与 0.1 一致。

## 3. OS 服务去重与 feature 收窄

- [x] 3.1 列出 `shell-win32::controls` 音量/亮度 API 的全部调用点。
- [x] 3.2 调用点改用 `shell-app/src/os_services/{audio_endpoint,display_brightness}.rs`；删除 `controls.rs` 中重复 actor。
- [x] 3.3 逐个移除 `crates/shell-win32/Cargo.toml` 的外设 WinRT feature，每次 `cargo gc check -p shell-win32`。
- [x] 3.4 Tier 3 门禁：`cargo gc clippy --workspace --all-targets -- -D warnings`、`cargo gc test --workspace`、`cargo gc build --workspace --release --target-dir target\release-verify`。
- [x] 3.5 手动冒烟：启动 shell，确认 Control Center 音量/亮度滑块、托盘点击与拖拽、`Ctrl+Alt+Shift+Q` 紧急恢复正常。（真机实测 Control Center 音量滑块 `已静音->32%->已静音`、托盘点击以及 `Ctrl+Alt+Shift+Q` 退出恢复通过；台式显示器无内置背光亮度滑块）

## 4. `AGENTS.md` 瘦身与文档补全

- [x] 4.1 生成旧 `AGENTS.md` 约束清单（每条「名词 + 数值」一行），随 PR 提交。
- [x] 4.2 新建 `docs/SHELL_BEHAVIOR_CONTRACT.md`，承接 Dock 点击模型、三态窗口几何、Launcher/图标管线、系统托盘、多显示器 Dock、`EdgeSummonGate`、窗口生态、鱼眼弹簧。
- [x] 4.3 光学/材质/动效条目与 `docs/APPLE_LIQUID_GLASS_SPEC.md`、`docs/MACOS_DESIGN_BASELINE.md` 比对，缺失补入；修正漂移（Control Center 高度改为 `462.0 DIP`）。
- [x] 4.4 重写 `AGENTS.md`：§1 Explorer 安全只整理格式（语义改动交给 `replace-explorer-shell`）；其余改为短规则 + 指向文档；§0 索引表加入新文档；§3 UI 规则指向 `ui-layout-architecture` skill。
- [x] 4.5 对照 4.1 清单逐条打勾，确认无遗漏；确认 ≤ 8,000 字符、单行 ≤ 400 字符。
- [x] 4.6 在 `architecture_lints.rs` 增加 `AGENTS.md` 路径存在性测试；验证 `cargo gc test -p shell-app --test architecture_lints`。

## 5. 收尾

- [x] 5.1 复测文件行数表，确认满足 spec 上限。
- [x] 5.2 `openspec validate optimize-project-structure --strict` 通过后归档。
