# Proposal: 源码模块化与体量门禁

## Why

上一轮 `optimize-project-structure` 把巨型文件拆到 3,000 行以内，但上限太宽，也没有自动检查，结构又在变差（2026-12-06 实测）：

| 现状 | 数量 |
|---|---|
| 生产文件（约 24 万行，233 个）超过 1,000 行 | 98 |
| 生产文件超过 2,000 行 | 34 |
| 生产函数超过 150 行（clippy 计数，不含空行注释） | 145 |
| 生产函数超过 500 行 | 22 |
| 内联测试模块超过 200 行 | 20 |
| 测试文件超过 1,500 行 | 16 |

典型问题：

1. **按行数切，不按职责拆**：`tray/state.rs` 2,982 行、`appbar.rs` 2,973 行，刚好压在旧上限下；`tray/tests/part_1~3.rs` 用序号命名。
2. **规则没人执行**：没有 lint 检查 3,000 行上限，`os_services/app_activator.rs` 已到 3,349 行（其中内联测试 1,186 行）。
3. **巨型函数**：`shell-app` 的 `fn main` 有 2,293 行，文件拆得再细也读不动。
4. **模块根变成实现文件**：`os_services/mod.rs` 1,095 行、42 个函数。

Agent 单次读取上限 2,000 行。大文件和大函数让阅读、编辑和审查都要分段，合并冲突也集中。

## What Changes

- **收紧上限**：生产文件 ≤ 1,000 行；模块根 ≤ 200 行且只做装配；内联测试 ≤ 200 行；测试文件 ≤ 1,500 行；生产函数 ≤ 150 行；禁止序号与无职责文件名。
- **自动门禁**：架构 lint 检查文件类上限与命名；clippy `too_many_lines`（阈值 150）检查函数。CI 现有命令即可覆盖，不新增步骤。
- **存量只减不增**：现有超限项登记到体量基线，只能删除条目或调小记录值。
- **允许函数抽取**：结构拆分可把连续语句抽成私有函数（零行为变更），用于拆巨型函数。
- **规则落地**：`AGENTS.md` 增加一条体量门禁；新增 `docs/CODE_STRUCTURE.md` 写拆分方法与命名。
- **存量一起拆**：门禁落地后，在本 change 内按 design.md D8 分批拆分全部存量超限项，每拆一项就收紧或删除对应基线条目，目标是基线清空（`tray/core*.rs` 例外）。

## Out of Scope

- 不改任何运行时行为、视觉输出、公开 API。
- 不改 `vendor/rune`。
- 不改 `AGENTS.md` 的 Explorer 安全语义（属于 `replace-explorer-shell`）。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `workspace-structure`: 生产文件上限从 3,000 收紧到 1,000 行；新增体量基线棘轮、模块根、内联测试、测试文件、生产函数体量与文件命名要求；结构拆分允许函数抽取。

## Impact

- **`crates/shell-app/tests/architecture_lints.rs`**：改为目录测试 `architecture_lints/`，新增体量检查模块和基线文件；CI 的 `--test architecture_lints` 不变。
- **函数门禁**：新增 `rune-mac-shell/clippy.toml`；8 个 crate 根各加一行 lint 属性；现存 145 个超长生产函数各加一行豁免属性（不改函数体）。
- **`AGENTS.md`**：新增体量门禁规则；Level 1 的 clippy 改为 `--all-targets`，让函数上限在本地也生效。
- **`docs/CODE_STRUCTURE.md`**：新增。
- **存量拆分**：7 个 crate 内约 100 个文件改为目录模块、145 个函数拆小；公开路径用 `pub use` 保持不变，下游 crate 不改 `use`。
- **风险**：旧大文件不能再增长，改它要先拆出一块代码，小修复成本上升；`replace-explorer-shell` 进行中，加豁免属性时要避开它正在改的函数。
