# Tasks: `modularize-source-structure`

## 1. 门禁目录化

- [ ] 1.1 `git mv crates/shell-app/tests/architecture_lints.rs crates/shell-app/tests/architecture_lints/main.rs`（纯搬迁）。验证：移动前后 `cargo gc test -p shell-app --test architecture_lints -- --list` 的测试名一致，且全部通过。

## 2. 文件类体量检查

- [ ] 2.1 新增 `architecture_lints/size_budget.rs`：生产文件（扣除内联测试）、模块根（行数 + 无实现，判定见 design D6）、内联测试、测试文件四类上限，以及序号名与无职责名禁令。验证：在临时目录造样例文件的自测，每类覆盖「超限」与「未超限」各一例。
- [ ] 2.2 实现基线读取与棘轮（design D4 判定表）：`foo.rs` 与 `foo/mod.rs` 同键；`UPDATE_SIZE_BASELINE=1` 只调小记录值。验证：自测覆盖增长、缩小、达标、文件已删除、收紧模式不放宽五种情况。
- [ ] 2.3 生成初始 `architecture_lints/size_baseline.txt`。验证：`cargo gc test -p shell-app --test architecture_lints` 在当前代码上通过；抽查 3 个条目，记录值与实际行数一致。

## 3. 函数体量门禁

- [ ] 3.1 新增 `rune-mac-shell/clippy.toml`（`too-many-lines-threshold = 150`），8 个 crate 根各加 `#![cfg_attr(not(test), warn(clippy::too_many_lines))]`。验证：`cargo gc clippy --workspace --all-targets -- -D warnings` 只因超长函数失败，报出数量与 design D1 的 145 一致（不一致时以实测为准并更新 design）。
- [ ] 3.2 给每个报出的函数加 `#[allow(clippy::too_many_lines)]`（只加属性，不改函数体）；`tray/core*.rs` 用文件级 `#![allow(clippy::too_many_lines)]`。验证：3.1 的 clippy 命令通过；`git diff` 只含新增的属性行。
- [ ] 3.3 `size_budget.rs` 统计生产代码中的豁免数并对比基线 `long-fn-allows`，拒绝 `tray/core*.rs` 以外的文件级豁免。验证：自测覆盖「多一个豁免」和「新增文件级豁免」两种失败情况。
- [ ] 3.4 端到端确认：临时加一个 151 行的生产函数，确认 clippy 门禁失败，然后删除。验证：失败输出包含 `too_many_lines`。

## 4. 规则与文档

- [ ] 4.1 新建 `docs/CODE_STRUCTURE.md`：上限表（注明以 `openspec/specs/workspace-structure/spec.md` 为准）、design D7 拆分方法、命名规则、模块根示例、纯逻辑与 Win32 适配分层范例、基线收紧命令。验证：文档里的命令能原样运行，引用的范例文件存在。
- [ ] 4.2 更新 `AGENTS.md`：§1 加一条体量门禁（指向 spec 与 `docs/CODE_STRUCTURE.md`）；Level 1 的 clippy 改为 `--all-targets`；`architecture_lints` 路径改为目录；§2 索引加入 `docs/CODE_STRUCTURE.md`；不动 Explorer 安全条目。验证：`architecture_lints` 里的 `AGENTS.md` 体量与路径防腐测试通过。

## 5. 存量拆分（按 design D8 分工作包）

每个工作包的通用验证：`cargo gc clippy -p <crate> --all-targets -- -D warnings`、`cargo gc test -p <crate>`、`cargo gc test -p shell-app --test architecture_lints`；拆分前后 `cargo gc test -p <crate> -- --list` 测试名集合一致；`git diff -M --color-moved` 只含移动。

- [ ] 5.1 机械外移：20 个超长内联测试移到 `tests.rs`；`tray/tests/part_1~3.rs` 按主题拆分改名；5 个模块根的实现移到具名子模块；16 个超长测试文件按主题拆分。验证：通用验证通过，基线中 `inline-test`、`name` 条目清空。
- [ ] 5.2 拆分超过 1,000 行的生产文件（按 crate 分包，`tray` 最后）。验证：通用验证通过，对应 `src` 条目删除。
- [ ] 5.3 拆分超过 150 行的生产函数（超过 500 行的 22 个单独成包，`fn main` 优先），每拆完一个就删掉它的豁免属性。验证：通用验证通过，`long-fn-allows` 降到 0。
- [ ] 5.4 合并全部工作包分支，重新收紧基线。验证：`cargo gc check --workspace` 通过，基线只剩 `tray/core*.rs` 相关豁免或为空。

## 6. 验证与归档

- [ ] 6.1 Level 3 门禁：`cargo gc clippy --workspace --all-targets -- -D warnings`、`cargo gc test --workspace`、`cargo gc build --workspace --release --target-dir target\release-verify`。验证：结果写入合并说明；已知无关失败 `query_user_notification_state_returns_valid_enum_and_wires_policy` 单独标注。
- [ ] 6.2 `openspec validate modularize-source-structure --strict` 通过，用户确认后归档。验证：`openspec/specs/workspace-structure/spec.md` 出现新要求，生产文件上限为 1,000 行。
