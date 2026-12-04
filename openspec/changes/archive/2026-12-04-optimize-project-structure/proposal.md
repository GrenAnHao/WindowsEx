# Proposal: 优化 `rune-mac-shell` 项目结构

## Why

工作区共 6 个 crate、约 27.8 万行 Rust。代码按 crate 分层基本合理，但单文件体量和职责边界已经拖慢迭代：

| 文件 | 行数 |
|---|---|
| `crates/shell-win32/src/tray.rs` | 25,127 |
| `crates/shell-app/src/state.rs` | 10,121 |
| `crates/shell-ui/src/popover.rs` | 10,088 |
| `crates/shell-app/src/main.rs` | 9,572 |
| `crates/shell-win32/src/window_tracker.rs` | 9,311 |
| `crates/shell-ui/src/state.rs` | 6,804 |
| `crates/shell-app/src/popovers.rs` | 5,481 |

具体问题：

1. **巨型文件**：单文件改动即触发整文件重新解析，Agent 读取/编辑时上下文溢出，合并冲突集中。
2. **OS 服务重复实现**：`shell-win32/src/controls.rs` 自带 CoreAudio 音量 actor（`audio_actor_thread_loop`、`request_master_volume_async`）和亮度 actor，与 `shell-app/src/os_services/{audio_endpoint,display_brightness}.rs` 功能重叠，违反 AGENTS.md「外设 OS 服务收拢到 `os_services/`」规则。
3. **`shell-win32` feature 过宽**：`Cargo.toml` 开启 `Devices_Radios`、`Media_Control`、`Networking_Connectivity`、`System_Power`、`Management_Deployment` 等 WinRT feature，这些本应只在 `shell-app/os_services` 使用，增加编译时间。
4. **`AGENTS.md` 本身不合理**：
   - 30,570 字符却只有 89 行，每条规则是一整段长行，每次会话都全量注入 Agent 上下文。
   - 自称「`tokens.rs` 是唯一真相源」，却在规则里硬写了上百个数值（弹簧参数、DIP 尺寸、阈值、毫秒），形成第二份真相源。
   - 已出现漂移：`docs/MACOS_DESIGN_BASELINE.md` 写 Control Center 高 `400.0 DIP`，`crates/shell-ui/src/tokens.rs` 测试断言 `462.0`。
   - 托盘、多显示器 Dock、窗口生态等数值规范**只**存在于 `AGENTS.md`，`docs/` 里没有（如 `EdgeSummonGate`、`SPRING_TRAY_EXPAND` 在 baseline 中 0 处出现）。
   - 规则绑死具体文件和函数名（`tray.rs` 严格保持、lint 名单里的 `shell-win32/src/controls.rs`、`compute_tray_anchor_pt_phys` 等），一拆分就失效或直接阻止本次重构。
5. **内联测试膨胀**：`tray.rs` 有多段 `#[cfg(test)]`（自第 5,863 行起），`main.rs`/`state.rs` 尾部同样有数千行测试，与生产代码混杂。

## What Changes

- **阶段 1：纯搬迁拆分（零行为变更）**。把上表 7 个文件改为同名目录模块（`tray.rs` → `tray/mod.rs` + 子模块），通过 `pub use` 保持全部公开路径不变，下游 crate 零改动。
- **阶段 2：内联测试外移**。超过 300 行的 `#[cfg(test)] mod tests` 移到同目录 `tests.rs`（或 `tests/<topic>.rs`），用 `#[cfg(test)] mod tests;` 挂载。
- **阶段 3：OS 服务去重**。`controls.rs` 的音量/亮度 actor 迁入或合并到 `shell-app/os_services`；`shell-win32` 去掉不再使用的 WinRT feature。
- **阶段 0 前置：`AGENTS.md` 解锁**。把「`tray.rs` 严格保持」改为「托盘核心函数体逐字保持，允许整体移入 `tray/core*.rs`」；文件级路径改为模块级（`controls.rs` → `controls` 模块）。
- **阶段 4：`AGENTS.md` 瘦身**。只保留安全红线、crate 边界、COM 线程规则、构建门禁和文档索引；所有组件数值规范移到 `docs/`（新增 `docs/SHELL_BEHAVIOR_CONTRACT.md` 承接 Dock/托盘/多显示器/窗口生态），规则里只写「见某文档某节 / 以 `tokens.rs` 某常量为准」。修正已发现的漂移（Control Center 高度以代码 `462.0` 为准更新文档）。
- **新增 `AGENTS.md` 防腐测试**：在 `architecture_lints.rs` 校验 `AGENTS.md` 中反引号里的 `crates/...`、`docs/...` 路径真实存在，避免规则再指向已拆掉的文件。
- **同步更新 `crates/shell-app/tests/architecture_lints.rs`**：现有 lint 按文件名（`main.rs`、`controls.rs`、`appbar.rs`、`explorer_guard.rs`、`raii.rs`）扫描，改为扫描对应模块目录，规则本身不放宽。

## Out of Scope

- 不新增 crate（例如抽出纯逻辑 `shell-core`），见 design.md 决策 D3。
- 不改 `vendor/rune`、不改 shader、不改任何运行时行为或视觉输出。
- 不改 `tray.rs` 未公开的 Win11 托盘核心逻辑（`ToolbarWindow32` / `TRAYDATA` / WOW64 远程内存 / 双背景 `DrawIconEx` alpha 提取）的函数体，只允许整体搬迁到 `tray/core*.rs`。
- 不调整根目录（`docs/`、`openspec/`、`rune-mac-shell/`）布局。
- `AGENTS.md` 瘦身不删除任何约束：每条数值或规则要么留在 `AGENTS.md`，要么能在 `docs/` 或代码常量里找到。

## Capabilities

### New Capabilities
- `workspace-structure`: 源文件体量上限、目录模块拆分规则、公开路径稳定性、OS 服务单一归属、架构 lint 的目录级覆盖。

### Modified Capabilities
<!-- 无：openspec/specs/ 下暂无已归档 spec。 -->

## Impact

- **`crates/shell-win32`**: `tray.rs`、`window_tracker.rs`、`controls.rs`、`Cargo.toml`（feature 收窄）。
- **`crates/shell-app`**: `main.rs`、`state.rs`、`popovers.rs`、`os_services/{audio_endpoint,display_brightness}.rs`、`tests/architecture_lints.rs`。
- **`crates/shell-ui`**: `popover.rs`、`state.rs`。
- **`AGENTS.md`**: 重写为短规则 + 文档索引；§1 Explorer 安全一节语义不变，留给 `replace-explorer-shell` change 重写。
- **`docs/`**: 新增 `SHELL_BEHAVIOR_CONTRACT.md`；`MACOS_DESIGN_BASELINE.md`、`APPLE_LIQUID_GLASS_SPEC.md` 吸收对应数值并修正漂移。
- **风险**：纯搬迁也可能改变私有项可见性（需 `pub(super)`/`pub(crate)`），以及 `include!`/`file!()`/`line!()` 相关日志定位；均由 Tier 2 门禁覆盖。
