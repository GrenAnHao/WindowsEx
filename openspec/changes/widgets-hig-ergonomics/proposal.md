# Proposal: 小组件系统 Apple HIG 与人体工程学深度改造

## Why

当前 WindowsEx 的桌面小组件体系已具备沙箱 IR、壁纸 Z-order 合成、双边吸附网格与智能叠放等底层能力，但在视觉注意力生态、Liquid Glass 渲染模式、直接操纵反馈、管理面板布局、配置契约一致性及无障碍可达性上与 Apple 官方 Human Interface Guidelines 及桌面人体工程学存在显著偏差——并已在生产代码中暴露出 3 处配置键漂移失效、2 处弹窗底部裁切、热区过小与亚 11pt 字号等可观测缺陷。在 `AGENTS.md` 确立 Apple HIG 防漂移基线后，需要一份统一且分阶段可落地的规范来驱动改造并锁定长期回归门禁。

## What Changes

- **注意力生态与 Liquid Glass 渲染重构**：
  - 将默认桌面外观策略调整为符合 macOS 注意力退让原则的 `Auto`（失焦退让为单色 `Vibrant`，桌面聚焦或单卡悬停平滑浮现 `FullColor`，保留老用户显式覆盖）。
  - 为 `Tinted` 接入系统/用户强调色（取代硬编码蓝色）；为 `Clear` 增加基于壁纸亮度的自适应暗色压暗层（约 35%）；在 IR 中补齐 `Accented`（Primary/Accent）分组与图片渲染模式（禁止非 `FullColor` 下照片与专辑封面消失）。
  - 修正 `Reduce Transparency` 边界（仅作用于半透明毛玻璃底材，不剥夺天气渐变与照片等不透明语义背景）；打通 `Increase Contrast` 与三层文字对比度。
- **直接操纵、Fitts 定律与无障碍闭环**：
  - 扩大 Smart Stack 页码点（胶囊热区）与高频控件热区（优先 `>= 28 DIP`，硬底线 `>= 24 DIP`）；桌面内拖拽补齐落点槽位预览、周边卡片平滑让位预演、合入堆叠意图滞回（防误合）及「锁定桌面布局」。
  - 补齐小组件主体点击默认 Deep Link 路由（统一桌面与通知中心）；为「移除小组件」「清空备忘录」等破坏性操作增加可撤销 Toast（Undo）。
  - 补齐桌面小组件区与各弹窗的全键盘导航、Focus Ring、图表无障碍摘要标签与非纯色状态表意。
- **声明式配置 Schema 单一事实来源（SSOT）**：
  - **BREAKING**（针对内部设置面板与脚本契约）：在 `WidgetManifest` 引入声明式 `config_schema` 统一定义配置字段、默认值、选项枚举与条件显隐，驱动 `widget_settings` 通用渲染器并校验脚本读取，彻底根治 `stocks_crypto`（`etf`/`indices`）、`notes_quick`（`__idea__`/`__ideas__`）与 `clock_calendar`（`dark`/`noir`）三处漂移失效，同时让第三方 `.rn` 脚本天然获得原生设置面板。
- **管理面板修复与通知中心架构统一**：
  - 修复 `Stack Editor` 底部「智能轮换」裁切与 `Widget Settings` 底部「卡片尺寸」溢出；清除全部亚 `11.0 DIP` 字号；统一返回图标为 `ChevronLeft`；消除 Gallery 卡片底部虚假 hover 与排序/移除按钮状态缺陷。
  - 重构 `Widget Gallery`：修复深色侧栏图标对比度、支持 `XLarge` 与多尺寸原地预览及组件品牌色添加按钮、清除描述中的工程术语。
  - **BREAKING**（针对通知中心小组件承载模型）：将通知中心从最多 4 个 66 DIP 压扁 `AccRect` 升级为标准 macOS 小组件流（支持 `Small` / `Medium` / `Large` 与原地管理），移除不属于桌面心智的独立 AOD（息屏单色）开关。
- **内置小组件内容重设计与高优调度**：
  - 拆分 `desk_hub` 为独立的「正在播放」与「剪贴板历史」小组件（向后兼容迁移旧布局）；重做 `system_pulse` Large 信息维度增量；完善 `reminders_tasks` 完成删除线与自动沉底、`focus_pomodoro` 结束提醒与全本地化、`photos_memories` 悬停轻控胶囊、`notes_quick` 按字符计数、`clock_calendar` 可选周一起始与日程标记，并补充核心组件 `XLarge` 布局。
  - 引入 Rolling Number 数值平滑过渡、情境相关性动态 Smart Stack 评分、Worker 交互回调高优先抢占通道与后台/遮挡节能降频。

## Out of Scope

- 不更改 Windows 原生桌面图标或任务栏系统文件，不结束 `explorer.exe`。
- 不引入需要登录云端账号的同步服务（所有配置、KV 与布局仍本地持久化）。
- 不改造非小组件区域的 Control Center / Dock / Stage Manager 主体布局。

## Capabilities

### New Capabilities
- `widget-appearance-materials`: 桌面小组件注意力退让、Liquid Glass（`Clear`/`Tinted`/`Accented`）材质、图片渲染模式、`Reduce Transparency` 边界与 `Increase Contrast` 对比度契约。
- `widget-interaction-ergonomics`: Fitts 热区标准、桌面直接操纵拖拽预演与合入滞回、布局锁定、主体 Deep Link、破坏性操作 Undo 撤销、全键盘导航与图表无障碍契约。
- `widget-config-schema`: 基于 `WidgetManifest.config_schema` 的声明式配置单一事实来源、动态设置表单渲染、条件显隐、第三方小组件配置兼容与配置迁移契约。
- `widget-panels-and-surfaces`: `Widget Gallery`、`Stack Editor`、`Widget Settings` 零裁切/诚实可供性/导航规范，以及通知中心标准 macOS 尺寸小组件承载模型。
- `widget-builtins-and-runtime`: 内置小组件单主题内容设计（含 `desk_hub` 拆分与 `XLarge`）、Rolling Number 过渡、情境 Smart Stack 动态评分、交互优先调度与能效降频契约。

### Modified Capabilities
<!-- 无：openspec/specs/ 下暂无已归档主规范。 -->

## Impact

- **`crates/shell-widget-ir`**：扩展 `WidgetManifest`（`config_schema`、`default_action`）、`WidgetNode`（`accentable`、`ImageRenderingMode`、`Text.strikethrough`、`rolling_number`、`a11y_label`）、`WidgetAppearancePolicy` 默认策略与序列化版本兼容。
- **`crates/shell-widgets`**：11+1 个内置 `.rn` 脚本重构与拆分、Manifest Schema 解析与编译期/加载期校验、`worker.rs` 交互高优先队列与节能降频、行情/时钟/日历 host 辅助接口扩展。
- **`crates/shell-ui`**：`colors/widgets.rs`、`widget_renderer/{mode_color,card,grid,primitives,charts,calendar_chart,notepad,stack_motion,state,audit,tokens}.rs`，以及 `popover/{widget_gallery,widget_gallery_grid,stack_editor,stack_editor_carousel,widget_settings,widget_settings_panels,notification_widgets}.rs`。
- **`crates/shell-compositor`**：桌面小组件键盘焦点唤起/退出与壁纸采样亮度通道（按区域只读）。
- **`crates/shell-app`**：`widgets/{controller,actions,drag_handoff,layout_store,settings_actions,smart_stack,popover_routing,telemetry_bridge}.rs` 的布局 schema 迁移（v4 -> v5）、系统强调色/高对比度/文本缩放接线、Undo Toast 与 Deep Link 分发。
- **测试与架构门禁**：扩充 `widget_visual_spec.rs`、`desktop_widgets_stability.rs`、`architecture_lints.rs` 与离线快照对比（Light / Dark / RT / Clear / Tinted）。