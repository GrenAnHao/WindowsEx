# workspace-structure Specification

## Purpose

定义 `WindowsEx` 工作区 Rust 代码组织、源文件体量上限、目录模块拆分时的公开路径与零行为变更约束、外设 OS 服务单一归属、架构 lint 目录级覆盖，以及 `AGENTS.md` 与 `docs/` 规范同步防腐契约。

## Requirements

### Requirement: 生产源文件体量上限
工作区 `crates/*/src` 下每个生产 `.rs` 文件的生产代码（文件总行数减去文件内 `#[cfg(test)]` 测试模块的行数）SHALL 不超过 1,000 行；`shell-win32/src/tray/core*.rs` 例外。体量基线登记的存量文件按「体量基线只减不增」处理。

#### Scenario: 拆分后体量检查
- **WHEN** 统计 `crates/*/src/**/*.rs` 的生产代码行数，排除 `tests.rs`、`tests/`、`tray/core*.rs` 与体量基线登记的文件
- **THEN** 不存在超过 1,000 行的文件

#### Scenario: 新增超限文件被拦截
- **WHEN** 一个未登记在体量基线的生产文件超过 1,000 行
- **THEN** `cargo gc test -p shell-app --test architecture_lints` 失败，并输出文件路径、实际行数和上限

### Requirement: 公开路径稳定
拆分为目录模块后，原文件导出的所有 `pub` 项 SHALL 仍能通过原路径访问，下游 crate 无需修改 `use`。

#### Scenario: 下游零改动编译
- **WHEN** 只拆分 `shell-win32` 的 `tray.rs`，不改其他 crate
- **THEN** `cargo gc check --workspace` 通过

#### Scenario: 公开 API 集合不变
- **WHEN** 对比拆分前后的公开项清单（rustdoc JSON 或 `cargo public-api`）
- **THEN** 两份清单一致，没有新增 `pub` 项

### Requirement: 纯搬迁零行为变更
结构拆分提交 SHALL 只包含代码移动、`mod`/`use` 声明、可见性收窄到 `pub(super)`/`pub(crate)`，以及把连续语句块抽成私有函数（显式传参与返回，语句逻辑与顺序不变）；结构拆分 SHALL 与行为变更分开提交。

#### Scenario: 托盘核心逐字保留
- **WHEN** 审查 `tray.rs` → `tray/core*.rs` 的 diff
- **THEN** `ToolbarWindow32`、`TRAYDATA`、WOW64 远程内存、`DrawIconEx` alpha 提取相关函数体逐字相同

#### Scenario: 测试数量不减
- **WHEN** 对比拆分前后 `cargo gc test -p <crate> -- --list` 输出
- **THEN** 测试名称集合一致

#### Scenario: 函数抽取不改逻辑
- **WHEN** 审查一个把巨型函数拆成多个私有函数的提交
- **THEN** 被抽出的语句逻辑与顺序不变，新增内容只有函数签名、参数传递与返回值

#### Scenario: 结构与行为分开提交
- **WHEN** 一个提交既移动或抽取代码，又修改行为
- **THEN** 审查拒绝该提交，要求拆成纯结构提交和行为提交

### Requirement: 外设 OS 服务单一归属
CoreAudio 音量与显示器亮度服务 SHALL 只在 `crates/shell-app/src/os_services/` 实现一次。

#### Scenario: 无重复音量 actor
- **WHEN** 在 `crates/shell-win32/src` 搜索 `IAudioEndpointVolume`、`audio_actor_thread_loop`、`ensure_brightness_actor_wake`
- **THEN** 无匹配

#### Scenario: shell-win32 不含外设 WinRT feature
- **WHEN** 读取 `crates/shell-win32/Cargo.toml`
- **THEN** 不包含 `Devices_Radios`、`Media_Control`、`Networking_Connectivity`、`System_Power`、`Management_Deployment`，除非有仍在 `shell-win32` 内使用的调用点并在注释中写明

### Requirement: 架构 lint 覆盖目录模块
`architecture_lints` 测试（`crates/shell-app/tests/architecture_lints/`）SHALL 对按文件名约束的规则同时扫描同名目录下全部 `.rs`。

#### Scenario: 拆分后违规仍被拦截
- **WHEN** 在 `shell-app/src/app/event_loop.rs`（原 `main.rs` 内容）写入一个被 lint 禁止的调用
- **THEN** `cargo gc test -p shell-app --test architecture_lints` 失败

### Requirement: AGENTS.md 只承载规则
`AGENTS.md` SHALL 只包含安全红线、crate 边界、依赖与 unsafe 禁令、COM 线程规则、零轮询、构建门禁和文档索引；组件数值规范 SHALL 位于 `docs/` 或代码常量中。

#### Scenario: 体量上限
- **WHEN** 统计 `AGENTS.md`
- **THEN** 总长度不超过 8,000 字符，且没有超过 400 字符的单行

#### Scenario: 迁移不丢约束
- **WHEN** 对照迁移前生成的「旧 AGENTS.md 约束清单」
- **THEN** 每一项都能在新 `AGENTS.md`、`docs/*.md` 或 `crates/shell-ui/src/{tokens,colors,motion,motion_config}.rs` 中找到

#### Scenario: Explorer 安全一节不在本 change 改语义
- **WHEN** 对比新旧 `AGENTS.md` 的「Windows Shell & Explorer Safety」一节
- **THEN** 每条约束仍存在；语义变更只允许出现在 `replace-explorer-shell` change 中

### Requirement: 文档与代码常量一致
`docs/` 中引用的设计常量 SHALL 与代码常量值一致。

#### Scenario: Control Center 高度
- **WHEN** 读取 `docs/MACOS_DESIGN_BASELINE.md` 中 Control Center 总高度
- **THEN** 数值等于 `CONTROL_CENTER_TOTAL_HEIGHT_DIP` 的测试断言值

### Requirement: AGENTS.md 路径防腐
`architecture_lints` 测试 SHALL 校验 `AGENTS.md` 中反引号内以 `crates/`、`docs/`、`.agents/` 开头的路径存在。

#### Scenario: 引用已删除文件
- **WHEN** `AGENTS.md` 引用 `crates/shell-win32/src/tray.rs` 而该文件已改为 `tray/` 目录
- **THEN** 若规则写的是文件路径 `tray.rs` 且不存在同名目录模块，测试失败；写模块路径 `tray/` 或 `tray` 时通过

### Requirement: 体量基线只减不增
超出体量上限的存量项 SHALL 登记在唯一的体量基线文件中，并记录当前值。登记项的实际值 SHALL NOT 超过记录值；实际值变小后记录值 SHALL 同步收紧；回到上限内或文件已删除时 SHALL 删除该条目。基线 SHALL 只出现删除条目和调小数值两种修改；`foo.rs` 与 `foo/mod.rs` 互相改名视为同一条目。

#### Scenario: 存量文件增长被拦截
- **WHEN** 修改一个已登记的文件，使其行数超过记录值
- **THEN** 架构 lint 失败，并提示先把代码拆到新模块再修改

#### Scenario: 缩小后要求收紧
- **WHEN** 已登记文件的行数低于记录值
- **THEN** 架构 lint 失败并给出应写入的新记录值；以收紧模式运行时自动写回，且收紧模式不会放宽任何记录值

#### Scenario: 达标后要求删除条目
- **WHEN** 已登记文件回到上限内，或文件已不存在
- **THEN** 架构 lint 失败，并提示删除该条目

#### Scenario: 基线只减不增
- **WHEN** 审查任一提交对体量基线文件的修改
- **THEN** 只出现删除条目或调小记录值

### Requirement: 模块根只做装配
含生产子模块的模块根（`mod.rs`，或同名目录下有生产子模块的 `foo.rs`）SHALL 不超过 200 行，且 SHALL NOT 包含带函数体的 `fn` 或 `impl` 块；只放模块文档、`mod` 声明、`use`/`pub use` 再导出，以及不带实现的共享类型与常量。crate 根 `lib.rs`/`main.rs` 按普通生产文件处理。

#### Scenario: 超长模块根被拦截
- **WHEN** 一个未登记的模块根超过 200 行
- **THEN** 架构 lint 失败

#### Scenario: 模块根含实现被拦截
- **WHEN** 一个未登记的模块根出现带函数体的 `fn` 或 `impl` 块
- **THEN** 架构 lint 失败，并提示把实现移到具名子模块

### Requirement: 内联测试体量上限
生产文件内的 `#[cfg(test)]` 测试模块 SHALL 不超过 200 行；更大的测试 SHALL 放到该模块目录下的 `tests.rs` 或 `tests/<主题>.rs`，用 `#[cfg(test)] mod tests;` 挂载。

#### Scenario: 超长内联测试被拦截
- **WHEN** 一个未登记文件的内联测试模块超过 200 行
- **THEN** 架构 lint 失败，并提示外移到 `tests.rs`

### Requirement: 测试文件体量上限
每个测试源文件（`crates/*/tests/**/*.rs`、`crates/*/src/**/tests.rs`、`crates/*/src/**/tests/**/*.rs`）SHALL 不超过 1,500 行，并按测试主题拆分。

#### Scenario: 超长测试文件被拦截
- **WHEN** 一个未登记的测试文件超过 1,500 行
- **THEN** 架构 lint 失败

### Requirement: 生产函数体量上限
生产代码中的单个函数 SHALL 不超过 150 行（不计空行与注释）；测试代码不受此限。超限的存量函数 SHALL 逐个显式豁免，豁免总数登记在体量基线中且只减不增；整模块豁免 SHALL 只用于 `shell-win32/src/tray/core*.rs`。

#### Scenario: 新增超长函数被拦截
- **WHEN** 一个未豁免的生产函数超过 150 行
- **THEN** `cargo gc clippy --workspace --all-targets -- -D warnings` 失败

#### Scenario: 豁免数只减不增
- **WHEN** 生产代码中的函数豁免数超过基线记录值
- **THEN** 架构 lint 失败

#### Scenario: 拒绝整模块豁免
- **WHEN** `tray/core*.rs` 以外的文件出现模块级函数体量豁免
- **THEN** 架构 lint 失败

### Requirement: 源文件按职责命名
源文件名 SHALL 描述其职责；SHALL NOT 使用序号名（`part_1.rs`、`chunk_2.rs`、`section_3.rs`、`split_4.rs` 等）或无职责名（`misc.rs`、`other.rs`、`others.rs`、`stuff.rs`、`temp.rs`、`tmp.rs`）。

#### Scenario: 序号命名被拦截
- **WHEN** `crates/` 下存在未登记的 `part_<数字>.rs` 或同类序号文件
- **THEN** 架构 lint 失败，并提示按测试或功能主题重命名

#### Scenario: 无职责命名被拦截
- **WHEN** `crates/` 下新增 `misc.rs` 或同类无职责文件名
- **THEN** 架构 lint 失败
