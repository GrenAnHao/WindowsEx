# Design: `optimize-project-structure`

## Context

当前依赖方向（正确，保持不变）：

```
macos-kit ──► shell-ui ──┬──► shell-app ◄── shell-win32
                         │        ▲
                         │        └──────── shell-compositor
                         └──► macos-kit-studio
```

（箭头 = 被依赖方 → 依赖方。`shell-win32` 只在 `dev-dependencies` 里引用 `shell-ui`/`shell-compositor`。）

- `shell-ui`、`macos-kit`、`macos-kit-studio`：`#![forbid(unsafe_code)]`，无 `windows*` 依赖。
- `shell-win32`：Win32 shell 安全、托盘、窗口跟踪、图标；仅 `dev-dependencies` 引用 `shell-ui`/`shell-compositor`。
- `shell-app`：组装层，`os_services/` 是外设 OS 服务唯一入口。

问题集中在 crate **内部**：巨型文件和服务重复，而不是 crate 分层。

## Goals / Non-Goals

**Goals**
- 生产代码单文件 ≤ 3,000 行（`tray` 核心子模块例外，见 D4）。
- 所有现有公开路径（如 `shell_win32::tray::*`、`shell_ui::popover::*`）保持可用。
- 每个阶段独立可合并、可回滚。

**Non-Goals**
- 新增 crate、改 crate 依赖方向。
- 任何行为、视觉、性能变化。

## Decisions

### D1：目录模块 + `pub use` 再导出

`foo.rs` → `foo/mod.rs`，按职责拆子模块，`mod.rs` 只保留模块声明和 `pub use`。下游 `use shell_win32::tray::TrayLayoutStore` 不变。

备选：直接改下游 import 路径。否决：改动面扩散到 6 个 crate，冲突大，收益为零。

### D2：拆分切线按「类型 + 其 impl」聚合

每个子模块围绕一个主类型或一个 FSM。建议切线（实施时以实际 `impl` 块边界为准）：

| 原文件 | 目标子模块 |
|---|---|
| `shell-win32/src/tray.rs` | `core`（ToolbarWindow32/TRAYDATA/WOW64，原样）、`enumerate`（3 容器合并、去重）、`click`（`PendingTrayPress`、转发）、`drag`（`TrayDragSession`）、`layout_store`（`TrayLayoutStore`）、`registry_sync`（`IsPromoted`）、`tests/` |
| `shell-win32/src/window_tracker.rs` | `enumerate`、`fullscreen`（6-gate 过滤）、`geometry`（`usable_desktop_rect`、Fill/Half/Center）、`events`、`tests` |
| `shell-app/src/main.rs` | `main.rs` 仅留 `fn main` + 启动序列；`app/{bootstrap,event_loop,hotkeys,safety}.rs` |
| `shell-app/src/state.rs` | 按子系统：`state/{dock,menubar,tray,overlays,monitors}.rs` |
| `shell-app/src/popovers.rs` | `popovers/{control_center,notification_center,menu,window_fan}.rs` |
| `shell-ui/src/popover.rs` | `popover/{model,control_center,notification,menu,window_fan,layout,hit_test,render}.rs` |
| `shell-ui/src/state.rs` | 按视图分组，与 `dock.rs`/`menubar.rs` 对齐 |

### D3：不新增 `shell-core` 纯逻辑 crate（暂缓）

| 方案 | 收益 | 成本 |
|---|---|---|
| A. 仅 crate 内拆目录（采纳） | 立即降低文件体量，零 API 变化 | 不解决「纯 FSM 跟 Win32 同 crate」 |
| B. 抽 `shell-core`（`genie_fsm`、`interaction` FSM、`dock_click` 决策、`monitor_topology` 数学） | 纯逻辑可跨平台测试、编译更快 | 新 crate、依赖重排、`architecture_lints` 大改 |

先做 A。A 完成后，若 `shell-win32` 增量编译仍是瓶颈，再单独提 change 做 B。

### D4：`tray` 核心保护

AGENTS.md 要求 `tray.rs` 未公开核心「严格保持」。处理方式：核心函数整体移入 `tray/core.rs`（可再按 `toolbar.rs` / `remote_mem.rs` / `icon_alpha.rs` 切），**函数体逐字不变**，仅允许调整 `use` 与可见性。验收时用 `git diff --stat -M` + 函数级 diff 确认只有移动。`core` 子文件不受 3,000 行上限约束。

### D5：OS 服务归属

- `controls.rs` 的 CoreAudio actor（`acquire_audio_endpoint`、`audio_actor_thread_loop`、`request_master_volume*_async`）与 `os_services/audio_endpoint.rs` 合并，保留事件驱动实现（`IAudioEndpointVolumeCallback`），删除重复的 actor。
- 亮度 actor 同理合并到 `os_services/display_brightness.rs`。
- `controls.rs` 中 Win32 shell 动作（`open_path_safely`、`lock_workstation`、窗口平铺）留在 `shell-win32`。
- 迁移后对 `shell-win32` 逐个删除 WinRT feature 并 `cargo gc check -p shell-win32`，只保留仍能编译所需的最小集合。

### D6：架构 lint 目录化

`architecture_lints.rs` 中按文件名扫描（`main.rs`、`controls.rs`、`appbar.rs`、`explorer_guard.rs`、`raii.rs`）改为扫描「该文件或同名目录下全部 `.rs`」。抽一个 `module_sources(crate, name)` 辅助函数，规则文本与阈值不变。先改 lint 并让它在旧结构上通过，再拆文件。

### D7：`AGENTS.md` 只放「Agent 必须遵守的规则」，不放「组件长什么样」

分层：

| 层 | 放什么 | 位置 |
|---|---|---|
| 规则 | 安全红线、crate 边界、unsafe/依赖禁令、COM 线程、零轮询、构建门禁 | `AGENTS.md` |
| 规范 | 尺寸、弹簧、阈值、FSM 分支、托盘/Dock/多屏行为 | `docs/*.md` |
| 真值 | 实际常量 | `tokens.rs` / `colors.rs` / `motion.rs` / `motion_config.rs` |

迁移规则：
- 现 §1（Explorer 安全）不在本 change 改写。项目将新增「本壳当 shell」模式，§1 由独立 change `replace-explorer-shell` 重写（见其 design D5）。本 change 只做格式整理，不改语义。
- 现 §2「App-Centric Dock…」「Native System Tray…」「Multi-Monitor…」三段整体移入新建 `docs/SHELL_BEHAVIOR_CONTRACT.md`，按小节组织。
- 现 §2 光学/材质/动效段落与 `docs/APPLE_LIQUID_GLASS_SPEC.md`、`docs/MACOS_DESIGN_BASELINE.md` 逐条比对：已有则删，缺失则补进文档。
- 现 §3 UI 布局与反 AI-Slop 规则已有 `.agents/skills/ui-layout-architecture/SKILL.md`，`AGENTS.md` 只留一句指向。
- 现 §4 构建门禁、cargo-gc、Rune/windows-rs 边界保留，删去函数级举例。
- 冲突时以代码常量为准并修正文档（例：Control Center 高度 `462.0`）。若代码值本身可疑，单独记 issue，不在本 change 改代码值。

目标体量：`AGENTS.md` ≤ 8,000 字符，单行 ≤ 400 字符。

备选：保持 `AGENTS.md` 不动，只修路径。否决：长度和双真相源问题会继续累积，漂移已经发生。

### D8：`AGENTS.md` 防腐测试

在 `architecture_lints.rs` 新增测试：解析 `AGENTS.md`，对反引号中以 `crates/`、`docs/`、`.agents/` 开头的路径断言存在（目录模块 `foo` 接受 `foo.rs` 或 `foo/`）。成本小，能在下一次重构时立刻报出过期规则。

## Risks / Trade-offs

- **规则迁移丢失**：瘦身时某条约束没进任何文档。约束：迁移前把旧 `AGENTS.md` 每个「数值 + 名词」做成清单，迁移后逐条打勾，清单随 PR 提交。
- **Agent 不再自动看到数值**：数值移到 `docs/` 后需按需加载。`AGENTS.md` §0 索引表已规定「改布局先读 baseline」，保留并补上新文档那一行。

- **可见性泄漏**：拆分后私有项可能被改成 `pub`。约束：只允许 `pub(super)` / `pub(crate)`，`pub` 项集合用 `cargo public-api`（若可用）或 rustdoc JSON 对比前后一致。
- **大 diff 难审**：每个文件单独一个 commit，commit 内只做移动；`git diff -M --color-moved` 审查。
- **并行开发冲突**：`tray.rs`、`state.rs` 是热点。拆分前确认无进行中的 change 在改这些文件（当前 `dock-p0/p1/p2`、`macos-behavior-phase-a` 均已勾选完成，需人工确认）。
- **回滚**：每阶段是独立 commit 序列，`git revert` 即可。

## Migration Plan

1. 阶段 0：`AGENTS.md` 路径解锁（D4/D7 的最小改动）+ lint 目录化（D6）。
2. 阶段 1：按文件逐个拆（先 `shell-ui` → `shell-app` → `shell-win32`，`tray` 最后）。
3. 阶段 2：测试外移。
4. 阶段 3：OS 服务去重 + feature 收窄（触发 Tier 3 门禁）。
5. 阶段 4：`AGENTS.md` 瘦身 + 文档补全 + 防腐测试（D7/D8）。放最后，路径已稳定。
