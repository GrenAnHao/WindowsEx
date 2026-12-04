# workspace-structure Specification

## Purpose

定义 `WindowsEx` 工作区 Rust 代码组织、源文件体量上限、目录模块拆分时的公开路径与零行为变更约束、外设 OS 服务单一归属、架构 lint 目录级覆盖，以及 `AGENTS.md` 与 `docs/` 规范同步防腐契约。

## Requirements

### Requirement: 生产源文件体量上限
工作区 `crates/*/src` 下每个生产 `.rs` 文件（不含 `#[cfg(test)]` 外移后的测试文件）SHALL 不超过 3,000 行；`shell-win32/src/tray/core*.rs` 例外。

#### Scenario: 拆分后体量检查
- **WHEN** 统计 `crates/*/src/**/*.rs` 行数，排除 `tests.rs`、`tests/` 与 `tray/core*.rs`
- **THEN** 不存在超过 3,000 行的文件

### Requirement: 公开路径稳定
拆分为目录模块后，原文件导出的所有 `pub` 项 SHALL 仍能通过原路径访问，下游 crate 无需修改 `use`。

#### Scenario: 下游零改动编译
- **WHEN** 只拆分 `shell-win32` 的 `tray.rs`，不改其他 crate
- **THEN** `cargo gc check --workspace` 通过

#### Scenario: 公开 API 集合不变
- **WHEN** 对比拆分前后的公开项清单（rustdoc JSON 或 `cargo public-api`）
- **THEN** 两份清单一致，没有新增 `pub` 项

### Requirement: 纯搬迁零行为变更
结构拆分提交 SHALL 只包含代码移动、`mod`/`use` 声明和可见性收窄到 `pub(super)`/`pub(crate)`。

#### Scenario: 托盘核心逐字保留
- **WHEN** 审查 `tray.rs` → `tray/core*.rs` 的 diff
- **THEN** `ToolbarWindow32`、`TRAYDATA`、WOW64 远程内存、`DrawIconEx` alpha 提取相关函数体逐字相同

#### Scenario: 测试数量不减
- **WHEN** 对比拆分前后 `cargo gc test -p <crate> -- --list` 输出
- **THEN** 测试名称集合一致

### Requirement: 外设 OS 服务单一归属
CoreAudio 音量与显示器亮度服务 SHALL 只在 `crates/shell-app/src/os_services/` 实现一次。

#### Scenario: 无重复音量 actor
- **WHEN** 在 `crates/shell-win32/src` 搜索 `IAudioEndpointVolume`、`audio_actor_thread_loop`、`ensure_brightness_actor_wake`
- **THEN** 无匹配

#### Scenario: shell-win32 不含外设 WinRT feature
- **WHEN** 读取 `crates/shell-win32/Cargo.toml`
- **THEN** 不包含 `Devices_Radios`、`Media_Control`、`Networking_Connectivity`、`System_Power`、`Management_Deployment`，除非有仍在 `shell-win32` 内使用的调用点并在注释中写明

### Requirement: 架构 lint 覆盖目录模块
`crates/shell-app/tests/architecture_lints.rs` SHALL 对按文件名约束的规则同时扫描同名目录下全部 `.rs`。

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
`architecture_lints.rs` SHALL 校验 `AGENTS.md` 中反引号内以 `crates/`、`docs/`、`.agents/` 开头的路径存在。

#### Scenario: 引用已删除文件
- **WHEN** `AGENTS.md` 引用 `crates/shell-win32/src/tray.rs` 而该文件已改为 `tray/` 目录
- **THEN** 若规则写的是文件路径 `tray.rs` 且不存在同名目录模块，测试失败；写模块路径 `tray/` 或 `tray` 时通过
