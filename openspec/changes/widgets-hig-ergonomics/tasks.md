# Tasks

## 1. Phase 1（P0）：配置漂移急救、面板防裁切与热区/字号基线修复

- [ ] 1.1 修复 3 处内置小组件配置键漂移（`stocks_crypto.rn` 识别 `indices`/`etf`、`notes_quick.rn` 识别 `__ideas__`/`__idea__`、`clock_calendar.rn` 识别 `dark`/`noir` 并在 `widget_settings_panels.rs` 对齐规范值），并补充单元测试验证三项配置切换实时生效（`cargo gc test -p shell-widgets` 与 `cargo gc test -p shell-ui`）。
- [ ] 1.2 修复 `Stack Editor` 底部「智能轮换」裁切与 `Widget Settings` 底部「卡片尺寸」溢出（动态计算 `stack_editor_carousel.rs` 轮播槽高度 `well_h` 与固定 chrome 净高，为设置页按模式条件折叠天气手动搜索并补齐滚动边界提示），通过离线快照与布局断言测试验证所有底部元素零裁切（`cargo gc test -p shell-ui`）。
- [ ] 1.3 清除 `widget_gallery.rs`、`widget_gallery_grid.rs`、`stack_editor.rs`、`widget_settings_panels.rs` 与 `notification_widgets.rs` 中所有 `< 11.0 DIP` 字号；将返回上一级图标统一改为 `SfSymbol::ChevronLeft`；为 Gallery tile 整卡绑定点击进详情以消除底部虚假 hover；为 Stack Editor 边界排序按钮补充禁用态、为移除角标补充 hover/press 反馈；在 `shell-ui` 中增加面板元素字号/状态单元测试（`cargo gc test -p shell-ui`）。
- [ ] 1.4 扩大桌面与叠放编辑器中的 Smart Stack 页码点热区（外包 `>= 24 DIP` 宽胶囊轨道与放大单页点击分段，支持点击/滑动切页），将桌面高频按钮热区基准调优至 `>= 28 DIP`（绝对硬底线 `24 DIP`），并更新 `widget_visual_spec.rs` 热区与间距断言测试（`cargo gc test -p shell-ui --test widget_visual_spec`）。
- [ ] 1.5 修复 `Reduce Transparency` 对不透明语义背景的误伤（移除 `weather_air.rn` 与 `photos_memories.rn` 中在 `reduce_transparency` 下抹除天空渐变/照片底图的分支，确保降低透明度仅不透明化半透明玻璃），通过亮色/暗色/RT 离线快照与单元测试验证天气保留天空渐变且玻璃卡片变为不透明（`cargo gc test -p shell-widgets`）。

## 2. Phase 2（P1）：注意力退让、Liquid Glass 材质与系统偏好接入

- [ ] 2.1 在 `shell-win32` 新增只读系统偏好探针（读取 Windows DWM 系统强调色 `AccentColor`、独立的 `increase_contrast` 标志及 `TextScaleFactor`），并编写解析与兜底单元测试（`cargo gc test -p shell-win32`）。
- [ ] 2.2 在 `shell-widget-ir` 与 `shell-app/src/widgets/layout_store.rs` 实施 `v4 -> v5` 布局迁移与默认 `Auto` 注意力退让策略（新装默认 `Auto`，保留老用户显式固定策略，迁移前落盘 `v4` 备份并规范化历史配置别名），补充幂等迁移与保留测试（`cargo gc test -p shell-widget-ir`、`cargo gc test -p shell-app`）。
- [ ] 2.3 在 `shell-ui/src/widget_renderer/{card.rs,state.rs,mode_color.rs}` 与 `colors/widgets.rs` 实现单卡悬停局部唤醒（`color_reveal_spring` 平滑过渡）、`Tinted` 模式接入系统/自定义强调色、`Increase Contrast` 增强边框与对比度，以及主/次/辅三层文字对比度梯度校验，并补充对比度与状态机测试（`cargo gc test -p shell-ui --test widget_visual_spec`）。
- [ ] 2.4 扩展 `shell-widget-ir` 节点支持 `accentable` 分组与 `ImageAccentedMode`，在 `stack_motion.rs` 与 `primitives.rs` 实现非 `FullColor` 模式下本地照片与专辑封面的去饱和/着色渲染（不消失为空白），同时接入桌面壁纸区域亮度离线采样驱动 `Clear` 模式自适应压暗层（亮壁纸自动叠约 35% 暗色压暗层），并通过单元测试与 Clear/Tinted 快照验收（`cargo gc test -p shell-ui`）。

## 3. Phase 2（P1）：直接操纵拖拽预演、深链、撤销保护与通知中心统一

- [ ] 3.1 扩展 `widget_renderer/grid.rs` 与 `card.rs` 实现桌面内拖拽实时落点槽位幽灵框、冲突卡片平滑让位预演（带网格滞回防抖）以及合入智能叠放意图滞回（重叠 `>= 50%` 且悬停 `>= 280ms` 才触发合入光环），并补充网格推开/回弹/滞回单元测试（`cargo gc test -p shell-ui --test widget_stack_motion`）。
- [ ] 3.2 在 `WidgetsLayoutFile`、菜单栏菜单、卡片右键菜单与 `card.rs` 接入「锁定桌面小组件位置」开关（锁定时禁拖但保留内部按钮/勾选/输入/滚轮与右键菜单），并补充锁定交互行为测试（`cargo gc test -p shell-app`）。
- [ ] 3.3 在 `WidgetManifest` / `WidgetTree` 定义 `default_action` 深链契约，在 `card.rs` 与 `shell-app/src/widgets/actions.rs` 打通桌面卡片主体单击（未超拖拽死区且非子控件命中）默认深链路由，与通知中心点击行为保持一致，并补充单击/拖拽/按钮隔离单元测试（`cargo gc test -p shell-app`）。
- [ ] 3.4 在 `shell-app/src/widgets/controller.rs` 复用 `ToastBannerState` 实现「移除小组件 / 移除叠放页 / 清空备忘录」5 秒可撤销保护（Undo Toast），点击撤销完整恢复实例位置、配置与文本，并补充撤销与超时失效测试（`cargo gc test -p shell-app`）。
- [ ] 3.5 重构 `popover/notification_widgets.rs` 及对应持久化结构，将通知中心升级为标准 macOS 尺寸小组件流（并排 `Small` 与单列 `Medium`/`Large`，复用桌面渲染器并支持原地添加/排序/移除），移除顶栏冗余「息屏单色（AOD）」开关，通过单元测试与通知中心快照验证（`cargo gc test -p shell-ui`、`cargo gc test -p shell-app`）。
- [ ] 3.6 升级 `Widget Gallery`：顶部筛选补充 `XLarge`、侧栏分类图标改为实色徽章底 + 纯白图标、详情页增加多尺寸原地分段/分页预览与品牌强调色添加按钮（自动校准文字对比度），清除全部描述文本中的工程黑话并补充本地化与渲染测试（`cargo gc test -p shell-ui`、`cargo gc test -p shell-widgets`）。

## 4. Phase 3（P2）：声明式配置 Schema（SSOT）引擎

- [ ] 4.1 在 `shell-widget-ir` 定义强类型声明式 `WidgetConfigField` / `ConfigFieldKind` / `ConfigCondition` 并挂载到 `WidgetManifest.config_schema`，在 `shell-widgets/src/compiler.rs` 实现加载期 Schema 静态校验（重复键、非法默认值、非法显隐引用），补充 IR 契约与编译诊断测试（`cargo gc test -p shell-widget-ir`、`cargo gc test -p shell-widgets`）。
- [ ] 4.2 将全部内置 `.rn` 脚本补齐声明式 `config_schema`，并重构 `shell-ui/src/popover/widget_settings.rs` 为通用 Schema 表单渲染器（支持条件显隐、第三方 `.rn` 小组件专属设置页、无配置字段时仅显示卡片尺寸，彻底移除硬编码回退到 `SHORTCUTS_ITEMS`），补充第三方自定义脚本设置页渲染与交互测试（`cargo gc test -p shell-ui`、`cargo gc test -p shell-app`）。

## 5. Phase 3（P2）：内置小组件重设计、动效、情境叠放与高优调度

- [ ] 5.1 拆分 `desk_hub.rn` 为独立的 `media_now_playing.rn` 与 `clipboard_history.rn`（在 `layout_store.rs` 自动迁移旧版 `desk_hub` 卡片实例并递增 `BUILTIN_SEED_VERSION`），验证新组件独立渲染与旧布局无损迁移（`cargo gc test -p shell-widgets`、`cargo gc test -p shell-app`）。
- [ ] 5.2 重做内置小组件内容与 `XLarge` 布局：重构 `system_pulse.rn` Large 消除三套重复图表并补齐 `XLarge`；为 `weather_air.rn`、`clock_calendar.rn`、`stocks_crypto.rn` 补齐 `XLarge`；为 `reminders_tasks.rn` 增加完成删除线、延迟沉底与 Medium 双列布局；为 `focus_pomodoro.rn` 补齐中文状态徽章与倒计时结束通知；修正 `notes_quick.rn` 按 Unicode 字符计数；将 `photos_memories.rn` 改为悬停轻控双箭头胶囊；为 `clock_calendar.rn` 增加每周起始日选项与日程标记点；为 `stocks_crypto.rn` 接入可降级行情源及「示例数据/更新时间」状态标识，并验证所有内置脚本通过编译、沙箱与 HIG 审计测试（`cargo gc test -p shell-widgets`、`cargo gc test -p shell-ui --test widget_visual_spec`）。
- [ ] 5.3 在 `shell-widget-ir` 与 `primitives.rs` 扩展 `Text.strikethrough`、`Text.rolling_number`（复用 `vendor/rune` rolling number 并在 `reduce_motion` 时自动静态回退）以及系统 `TextScaleFactor` 排版缩放适配，补充 125%/150% 放大字号防截断单元测试（`cargo gc test -p shell-ui`）。
- [ ] 5.4 为全部内置小组件实现情境相关性动态 `smart_relevance_score` 与回落规则，并在 `shell-widgets/src/worker.rs` 拆分高/低优先级命令通道（用户交互回调优先于后台周期性刷新）与遮挡/省电自动降频逻辑，补充 Smart Stack 情境轮换与高优抢占时序测试（`cargo gc test -p shell-widgets`、`cargo gc test -p shell-app`）。

## 6. Phase 3（P2）：全键盘导航与屏幕阅读器无障碍闭环

- [ ] 6.1 在 `shell-compositor/src/desktop_widgets/`、`shell-app` 与 `shell-ui` 落地桌面小组件区全局热键聚焦（维持壁纸级 Z-order 不上浮）、`Tab`/方向键/`Enter`/`Space`/`Shift+F10`/`Escape` 键盘导航与统一 Focus Ring，同时补齐 Gallery / Stack Editor / Settings 弹窗的 `Escape` 返回/关闭与键盘选择，补充键盘焦点与 Z-order 稳定性测试（`cargo gc test -p shell-compositor`、`cargo gc test -p shell-app --test desktop_widgets_stability`）。
- [ ] 6.2 为 `charts.rs`、`calendar_chart.rs` 中的 `Sparkline`、`BarChart`、`TempRangeBar` 与 `ProgressRing` 自动合成可读的本地化 `a11y_label` 摘要（移除盲目 `a11y_hidden()`），并核验行情/电量/告警的非纯色符号与文字双通道表意，在 `widget_visual_spec.rs` 补充无障碍树断言测试（`cargo gc test -p shell-ui --test widget_visual_spec`）。

## 7. 跨模块架构门禁与全外观集成验收

- [ ] 7.1 扩充 `shell-ui/src/widget_renderer/audit.rs` 与 `shell-app/tests/architecture_lints.rs`，锁定全局 `>= 11.0 DIP` 字号、最小热区、同心圆角、Schema 键一致性与防裁切回归门禁；运行全量改动 crate 的 `cargo gc clippy -p <crate> --tests -- -D warnings`、`cargo gc test -p <crate>`、`cargo gc test -p shell-app --test architecture_lints` 与 `cargo gc check --workspace` 确认零警告通过。
- [ ] 7.2 生成并人工视觉检查亮色、暗色、Reduce Transparency、Clear、Tinted 及弹窗（Gallery / Stack Editor / Settings / Notification Center）离线快照，确认完全符合 `AGENTS.md` 中的 Apple HIG 与人体工程学基线。

## Workflow follow-up

- 所有追踪任务与快照验收完成后，按 OpenSpec 归档流程归档 `widgets-hig-ergonomics` 并将 5 份能力规范同步为主规范。