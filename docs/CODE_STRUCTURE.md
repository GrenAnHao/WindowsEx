# 代码结构规范

规则以 `openspec/specs/workspace-structure/spec.md` 为准；本文只讲怎么做。

## 上限

| 对象 | 上限 | 由谁检查 |
|---|---|---|
| 生产文件（扣除文件内 `#[cfg(test)]` 模块） | 1,000 行 | `architecture_lints` |
| 模块根（`mod.rs`，或带生产子模块目录的 `foo.rs`） | 200 行，不含 `fn` 实现和 `impl` | `architecture_lints` |
| 内联 `#[cfg(test)]` 模块 | 200 行 | `architecture_lints` |
| 测试文件 | 1,500 行 | `architecture_lints` |
| 生产函数（不计空行与注释） | 150 行 | `cargo gc clippy --workspace --all-targets -- -D warnings` |
| 文件名 | 禁止 `part_1.rs`、`misc.rs` 这类 | `architecture_lints` |

`crates/shell-win32/src/tray/core.rs` 是逐字冻结的托盘核心，不受文件和函数上限约束；它的函数豁免写在 `tray/mod.rs` 的 `mod core;` 上，不改核心文件本身。

## 存量基线

- 位置：`crates/shell-app/tests/architecture_lints/size_baseline.txt`。
- 只减不增：不能新增条目，不能调高数值。
- 旧文件变小后要收紧基线（只会调小或删除条目）：

  ```powershell
  $env:UPDATE_SIZE_BASELINE='1'; cargo gc test -p shell-app --test architecture_lints size_budget
  ```

- 存量超长函数带 `#[allow(clippy::too_many_lines)]`。拆完一个就删掉它的属性，再收紧基线。
- 只能逐个函数豁免；整个模块或整个 `impl` 的豁免会被拒绝。

## 怎么拆

1. **按职责拆，不按行数切。** 一个主类型及其 `impl`、一个状态机、一个协议、一个 Win32 适配层，各成一个模块。
2. **纯决策和副作用分开。** 纯函数 `decide_*` + `*Ops` trait + `Win32*Ops` 实现。范例：`crates/shell-win32/src/dock_click.rs`、`crates/shell-app/src/os_services/app_activator.rs`。
3. **模块根只做装配。** 只放模块文档、`mod` 声明、`use`/`pub use` 和不带实现的共享类型。
4. **公开路径不变。** 用 `pub use` 再导出；可见性只收窄到 `pub(super)`/`pub(crate)`。
5. **测试跟着模块走。** 放 `foo/tests.rs` 或 `foo/tests/<主题>.rs`，用 `#[cfg(test)] mod tests;` 挂载。
6. **文件名写职责。** 不用序号，不用 `misc`。

目录示例：

```
foo.rs           模块根：mod 声明 + pub use
foo/model.rs     主类型及其 impl
foo/fsm.rs       状态机
foo/win32.rs     Win32 适配层（实现 *Ops trait）
foo/tests.rs     测试
```

模块根示例：

```rust
//! Dock 点击决策与执行。
mod decide;
mod win32_ops;
#[cfg(test)]
mod tests;

pub use decide::{DockClickAction, decide_dock_click};
pub use win32_ops::Win32WindowActionOps;
```

## 改旧大文件

旧文件不能变长。要往里加代码时：

1. 先做一个纯结构提交，把相关部分移到新模块（最省事的是先外移测试）。
2. 再在新模块里改。

## 拆巨型函数

- 按阶段抽成具名私有函数，参数显式传入，结果显式返回。
- 抽取提交不改逻辑和语句顺序；行为修改另起提交。

## 提交与审查

- 每个文件一个纯结构提交。
- 用 `git diff -M --color-moved` 审查，只应看到移动。
- 拆分前后 `cargo gc test -p <crate> -- --list` 的测试名集合一致。
