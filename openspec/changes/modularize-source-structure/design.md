# Design: `modularize-source-structure`

## Context

动机见 proposal.md - Why。与实现相关的现状：

- 现有 3,000 行上限只写在 spec 里，没有任何测试执行。
- CI（`.github/workflows/ci.yml`）只跑两条相关命令：`cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo test -p shell-app --test architecture_lints`。新门禁必须挂在这两条上，才能不改 CI 就生效。
- `crates/shell-app/tests/architecture_lints.rs` 本身 2,174 行，已超过新的测试文件上限，不能再往里加代码。
- 工作区没有 `clippy.toml`，也没有 `[workspace.lints]`；`vendor/rune` 不是工作区成员。
- 现有 20 个模块根里，15 个已经满足「≤ 200 行且无实现」，只有 `os_services/mod.rs`（1,095 行、42 个函数）、`tray/mod.rs`（355 行）、`os_services/wpn/mod.rs`（245 行、10 个函数）、`macos-kit/src/controls/mod.rs`（11 个函数）、`macos-kit-studio/src/pages/mod.rs`（1 个函数）不满足。

## Goals / Non-Goals

**Goals**
- 新代码一写超限就在本地和 CI 失败，不靠人记。
- 存量超限项只能变少、变小，进展在基线文件里可见。
- 给出统一的拆分方法，避免再出现按行数硬切。

**Non-Goals**
- 不引入新依赖（lint 用标准库解析基线）。
- 不改运行时行为：存量拆分全部是纯结构提交。

## Decisions

### D1：上限数值

| 对象 | 上限 | 现存超限 | 理由 |
|---|---|---|---|
| 生产文件（扣除内联测试） | 1,000 行 | 98 | Agent 单次读 2,000 行，1,000 行能连同上下文一次读完 |
| 模块根 | 200 行，无实现 | 5 | 现有 15/20 已满足，成本低 |
| 内联测试模块 | 200 行 | 20 | 外移是机械操作 |
| 测试文件 | 1,500 行 | 16 | 测试重复度高，放宽一档 |
| 生产函数（clippy 计数） | 150 行 | 145 | 见下 |

文件上限备选：

| 方案 | 现存超限 | 结论 |
|---|---|---|
| 800 行 | 118 | 否决：多 20 个文件要拆，收益不明显 |
| **1,000 行** | 98 | 采纳 |
| 1,500 行 | 57 | 否决：仍要分两次才能读完，问题没解决 |

函数上限备选：clippy 默认 100 行会命中 237 个函数，Win32 消息分发和布局代码的长 `match` 会被大量误伤；200 行只命中 100 个，但 151~200 行的函数已经难读。采纳 150 行。

### D2：计数口径

- 文件：按原始行数计（含空行、注释），生产行数 = 总行数 − 文件内 `#[cfg(test)] mod … { … }` 块行数。口径简单，`wc -l` 就能复核。
- 函数：沿用 clippy `too_many_lines` 的口径（不计空行与注释），避免自造解析器。

### D3：文件类门禁放进 `architecture_lints`，先目录化

`tests/architecture_lints.rs` → `tests/architecture_lints/main.rs`（Cargo 自动识别为同名测试目标），新检查写在 `architecture_lints/size_budget.rs`，基线放在 `architecture_lints/size_baseline.txt`。

备选：新建独立测试目标 `structure_budget`。否决：要改 `ci.yml`、`release.yml` 和 `AGENTS.md` 门禁命令三处，且 `architecture_lints.rs` 仍是超限大文件。

### D4：基线棘轮

基线是纯文本，一行一个条目，`#` 开头为注释：

```
# <种类> <记录值> <路径>
src 2982 crates/shell-win32/src/tray/state.rs
src 1095 crates/shell-app/src/os_services/mod.rs
inline-test 1186 crates/shell-app/src/os_services/app_activator.rs
test 2788 crates/shell-ui/tests/snapshots.rs
name 0 crates/shell-win32/src/tray/tests/part_1.rs
long-fn-allows shell-app 40
```

- `src` 条目的适用上限由 lint 动态判断：模块根用 200 行且要求无实现，其他生产文件用 1,000 行。这样旧文件拆出子模块、自己变成模块根时，同一条目一直跟到它变薄为止。
- `foo.rs` 与 `foo/mod.rs` 视为同一路径键。

lint 判定：

| 情况 | 结果 |
|---|---|
| 未登记且超限 | 失败，输出路径、实际值、上限 |
| 已登记，实际值 > 记录值 | 失败：禁止增长，先拆出代码 |
| 已登记，实际值 < 记录值 | 失败并给出新值；`UPDATE_SIZE_BASELINE=1` 时自动写回（只调小） |
| 已登记，已达标或文件不存在 | 失败：删除条目 |

备选 A：允许带理由上调记录值。否决：上调会变成例行操作，基线不再下降。
备选 B：一次性拆完 98 个文件再上门禁。否决：改动面过大，并且和进行中的 `replace-explorer-shell` 冲突。

### D5：函数门禁用 clippy，只管生产代码

- `rune-mac-shell/clippy.toml`：`too-many-lines-threshold = 150`。
- 8 个 crate 根各加 `#![cfg_attr(not(test), warn(clippy::too_many_lines))]`。`--all-targets` 会单独检查非测试的 lib/bin 目标，所以生产代码被检查一次；测试构建和 `tests/` 集成测试不受影响。配合 `-D warnings` 即为硬失败。
- 现存超限函数逐个加 `#[allow(clippy::too_many_lines)]`，只加属性不改函数体。`tray/core*.rs` 用文件级 `#![allow(clippy::too_many_lines)]`，保持核心函数体逐字不变。
- `size_budget.rs` 统计生产代码里的豁免属性数，与基线 `long-fn-allows` 比较（规则同 D4）；`tray/core*.rs` 以外出现文件级豁免即失败。
- Level 1 门禁的 clippy 从 `--tests` 改为 `--all-targets`：`--tests` 只检查测试构建，不会触发这条 lint。

备选：在 `[workspace.lints]` 里开启。否决：会连测试函数一起检查（226 个测试函数超过 100 行），要加大量无意义豁免。
备选：在 lint 里自己数函数行数。否决：宏、闭包、嵌套函数难以准确解析。

### D6：模块根判定

- 模块根 = `mod.rs`，或 `foo.rs` 且 `foo/` 下存在 `tests.rs`、`tests/` 以外的 `.rs`。只装测试的目录不算。
- 「无实现」= 生产部分没有带 `{` 函数体的 `fn`，也没有 `impl`。trait 声明里不带函数体的方法签名允许。

### D7：拆分方法（写入 `docs/CODE_STRUCTURE.md`）

1. 先找职责边界：一个主类型及其 `impl`、一个状态机、一个协议、一个 Win32 适配层，各成一个模块。
2. 纯决策和副作用分开：纯函数 `decide_*` + `*Ops` trait + `Win32*Ops` 实现。仓库里已有范例：`shell-win32/src/dock_click.rs`、`shell-app/src/os_services/app_activator.rs`。
3. 目录布局：`foo.rs`（或 `foo/mod.rs`）只做装配，实现放 `foo/<职责>.rs`，测试放 `foo/tests.rs` 或 `foo/tests/<主题>.rs`。
4. 公开路径用 `pub use` 保持不变，可见性只收窄。
5. 巨型函数按阶段抽成具名私有函数（例：`fn main` 拆成各启动阶段），先抽取后修改。
6. 每个文件一个纯结构提交，用 `git diff -M --color-moved` 审查。
7. 旧大文件需要加代码时：先做一个纯结构提交，把相关部分拆到新模块，再在新模块里改。

### D8：存量迁移在本 change 内分批执行

门禁提交之后，按基线条目分配工作包并行拆分：

- **工作包**：按 crate 与模块子树划分，文件归属互不重叠；同一文件的「拆文件」和「拆函数」归同一个工作包，避免两边同时改一个文件。
- **隔离**：每个工作包在自己的 git worktree 和分支上进行，主工作区保持在 `main` 不动。
- **顺序**：先做机械外移（内联测试、`part_*` 改名、模块根、超长测试文件），再拆生产文件，最后拆函数；超过 500 行的 22 个函数（`fn main` 2,293 行优先）单独成包。
- **合并**：工作包分支依次合并进 `refactor/modularize-source-structure`。基线文件冲突不手工合并：合并后用 `UPDATE_SIZE_BASELINE=1` 重新收紧，再删除已达标条目。
- **验收**：每个工作包自带验证（下面 tasks 第 5 组的门禁命令）；全部合并后跑 Level 3。

函数豁免数按 crate 分行记录（`long-fn-allows <crate> <数量>`），各工作包只改自己 crate 那一行，减少合并冲突。

备选：先归档门禁，再另起 change 做迁移。否决：用户要求门禁与存量拆分一起完成。

## Risks / Trade-offs

- [旧大文件里的小修复也要先拆代码] → D7 第 7 条给出最小拆法（外移测试、抽出 Win32 适配层），通常一个纯搬迁提交就能腾出空间。
- [文件变小也要改基线，产生噪音] → lint 失败信息直接给出 `UPDATE_SIZE_BASELINE=1` 命令，一次写回。
- [145 个豁免属性带来大 diff] → 单独一个提交，diff 只含 `#[allow(clippy::too_many_lines)]` 行。
- [与 `replace-explorer-shell` 冲突] → 本 change 对存量代码只加属性、不移动代码；冲突时以对方为准，再重新生成基线。
- [「无实现」用文本规则判断，可能误判宏展开内容] → 只检查模块根这一类小文件；误判时把内容移到子模块即可。
- [`cargo gc test --workspace` 已有一个失败测试（`query_user_notification_state_returns_valid_enum_and_wires_policy`，`SHQueryUserNotificationState` 返回 0）] → 与本 change 无关；Level 3 验证时单独标注，不计入本 change。

## Migration Plan

1. 目录化 `architecture_lints`（纯搬迁），确认测试名不变。
2. 加文件类检查和初始基线，在当前代码上通过。
3. 加 clippy 配置、crate 根属性和存量豁免，生成 `long-fn-allows`。
4. 更新 `AGENTS.md`，新增 `docs/CODE_STRUCTURE.md`。
5. 按 D8 分批拆分存量，逐批合并并收紧基线。
6. Level 3 验证后归档。

所有工作都在 `refactor/modularize-source-structure` 分支上，由用户决定何时合入 `main`。

回滚：按提交 `git revert`。只回滚第 2、3 步即可整体关闭门禁；存量拆分是纯结构提交，可单独回滚某个文件的拆分。

## Open Questions

- D1 的五个数值需要在实施前确认。
- 旧文件小修复是否需要「带理由上调基线」的通道（当前设计：不提供）。
