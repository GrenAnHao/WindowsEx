# Design: 小组件系统 Apple HIG 与人体工程学深度改造

## Context

本项目的小组件子系统跨越 5 个 workspace crate：`shell-widget-ir`（声明式 IR 与尺寸/外观类型）、`shell-widgets`（沙箱脚本编译器、11 个内置 `.rn` 脚本、单线程 worker 与 host API）、`shell-ui`（GPU 渲染器、颜色系统、HIG 审计及 Gallery / Stack Editor / Settings / Notification Center 弹窗）、`shell-compositor`（壁纸级 Z-order、`WS_EX_TRANSPARENT` 点击穿透、`HostBackdrop` 模糊合成）与 `shell-app`（控制器、多屏管理、跨窗拖拽与 `widgets_layout.json` 持久化）。

具体改造动机与行为契约见 `proposal.md` 与 `specs/*/spec.md`。现有代码库的关键约束如下：
- 严禁结束 `explorer.exe`；桌面小组件依赖 `WS_EX_NOACTIVATE` 与壁纸级 Z-order 实现不抢占前台焦点。
- `shell-ui/src/toast_banner.rs` 已提供 120Hz 弹簧横幅系统；`shell-win32/src/controls_shell_actions.rs` 已读取 `SPI_GETHIGHCONTRAST` 但尚未独立暴露 `increase_contrast`，且尚未接入 Windows 系统强调色与 `TextScaleFactor`。
- `vendor/rune` 已内置 Rolling Number 数值滚动、系统对比度与文本缩放原语，可直接复用，无需新增第三方 GUI 依赖。

## Goals / Non-Goals

**Goals:**
- 建立从 `WidgetManifest` 到 `widget_settings` 的声明式配置单一事实来源（Schema SSOT），彻底根除 Rust 面板与 `.rn` 脚本之间的键值漂移，并让第三方小组件零额外 Rust 代码即可拥有设置面板。
- 建立完整的 Liquid Glass 渲染管线（`Auto` 默认退让 + 单卡悬停唤醒、`Tinted` 系统强调色、`Clear` 壁纸亮度自适应压暗层、`Accented` 分组与图片渲染模式、`Increase Contrast` 与 `Reduce Transparency` 精确边界）。
- 将桌面内拖拽、跨窗拖出、合入堆叠滞回、Fitts 胶囊热区、布局锁定、主体 Deep Link、Undo Toast 撤销与全键盘/读屏无障碍收口为统一交互模型。
- 统一通知中心与桌面小组件渲染规格（标准 `Small`/`Medium`/`Large`），修复全部面板裁切、字号亚底线、虚假 hover 与导航图标错误。
- 重构内置小组件内容模型（拆解 `desk_hub`、补齐 `XLarge`、情境 Smart Stack 打分），并在 `worker.rs` 实现高优先交互抢占通道与遮挡/省电降频。

**Non-Goals:**
- 不改变标准桌面卡片外径 `R_outer = 22.0 DIP` 与 `180.0 DIP` 双边网格步长基线（保留现有 `architecture_lints` 同心圆角与网格契约）。
- 不引入需要后台常驻账号同步或云端拉取的配置中心；行情联网失败始终安全降级为本地标注示例数据。
- 不修改非小组件系统浮层（Control Center 主体、Dock、Stage Manager）的布局体系。

## Decisions

### D1. 声明式配置 Schema SSOT（替代 `widget_settings_panels.rs` 硬编码）
- **决策**：在 `shell-widget-ir` 的 `WidgetManifest` 中增加 `config_schema: Vec<WidgetConfigField>`，并在 `.rn` 脚本的 `pub fn manifest()` DSL 中声明字段定义：
  - `ConfigFieldKind`：`Choice { options: Vec<ConfigOption> }`、`Toggle`、`Text { placeholder, max_len }`、`CitySearch`、`PhotoFolder`、`TaskList`、`NumberStep { min, max, step }`。
  - 每个字段携带 `key`、`label`（多语言或本地化键）、`default_value`、`visible_when: Option<ConfigCondition { key, equals }>`。
  - 加载器（`shell-widgets/src/compiler.rs`）在编译/装载 manifest 时执行 Schema 静态校验（检查重复键、默认值合法性、无循环 `visible_when`）。
  - `shell-ui/src/popover/widget_settings.rs` 改为通用 Schema 渲染器：按 `config_schema` 顺序动态生成分段控件、开关、搜索器与条件显隐区块；无自定义字段时仅渲染通用「卡片尺寸」区，彻底移除 `_ => SHORTCUTS_ITEMS` 错误回退。
- **替代方案**：在 Rust 中继续维护每个内置小组件的 `match widget_id` 表格并加单元测试比对。放弃原因：无法支持第三方 `.rn` 小组件配置，且新增内置组件时仍需双端维护。

### D2. 注意力退让（`Auto`）、Liquid Glass 材质与壁纸亮度采样
- **决策**：
  - `WidgetAppearancePolicy::default()` 恢复为 `Auto`，`widgets_layout.json` 升级至 `schema_version = 5`：新安装用户默认 `Auto`；历史 v4 用户若已保存固定策略则原样保留，不强行改写。
  - 在 `DesktopWidgetsState` 中为每张卡片维护 `color_reveal_spring: AnalyticSpring1D`（`0.0 = Vibrant`，`1.0 = FullColor`）：`Auto` 失焦时为 `0.0`，桌面聚焦或该卡被悬停时平滑驱动至 `1.0`（`Reduce Motion` 时瞬切）。
  - 系统偏好接线：在 `shell-win32` 新增只读探针，读取 Windows DWM 系统强调色（`HKCU\Software\Microsoft\Windows\DWM\AccentColor` / `ColorizationColor`）、`SPI_GETHIGHCONTRAST`（独立暴露 `increase_contrast: bool`）与 `TextScaleFactor`（`1.0..=2.25`，用于驱动小组件内容文本缩放，默认收敛上限至 `1.35x` 并在溢出时优先保留主指标）。
  - `Clear` 模式壁纸压暗层：复用已有壁纸路径/缩略图缓存在卡片布局变更或壁纸变更时离线采样每张卡片对应矩形的平均线性亮度 `wallpaper_luma: f32`（不做逐帧屏幕抓取，零每帧开销）。当 `wallpaper_luma > 0.42` 时平滑叠加最高 `0.35` 暗色 scrim，并动态选择极性，替代 `mode_color.rs` 中的静态 `glass_est`。
  - IR 扩展：为 `WidgetNode` 公共显示属性补充 `accentable: bool`（或按 `SemanticRole::Accent/Positive/Warning/Critical` 映射为 Accent 组、其余为 Primary 组）及图片节点的 `ImageAccentedMode { Accented, Desaturated, AccentedDesaturated, FullColor }`；`stack_motion.rs` 与 `primitives.rs` 在非 `FullColor` 模式下通过去饱和/着色滤镜渲染照片与专辑封面，不再隐藏。
  - `Reduce Transparency` 仅控制 `WidgetBackground::SystemGlass` 及毛玻璃 HostBackdrop 禁用；移除 `weather_air.rn`、`photos_memories.rn` 中遇到 `reduce_transparency` 时改写不透明背景的逻辑。
  - 对比度分层：主文本保证 `>= 4.5:1`（`Increase Contrast` 下目标 `>= 7.0:1` 与 `1.5px` 边框），次要/辅助文本在满足可读下限的同时保持亮度梯度，避免 `ensure_min_contrast_rgb` 将三层文本拉成同色。
- **替代方案**：使用实时 DXGI Desktop Duplication 逐帧采样壁纸亮度。放弃原因：内存与 GPU 带宽代价过高且易与截图/安全软件冲突；监听壁纸变更事件离线采样足矣。

### D3. 桌面直接操纵拖拽预演、合入滞回、布局锁定与 Undo 撤销
- **决策**：
  - 将 `widget_renderer/grid.rs` 扩展出 `compute_live_drag_plan(dragged_card, live_rect, cards, work_area, merge_hover_elapsed_s)`：
    - 当重叠同尺寸卡片面积 `>= 0.50` 且持续停留 `>= 0.28s` 时进入 `DragIntent::MergeInto(target_id)`，其他卡回原位，目标卡呈现合入放大与蓝色光环。
    - 否则进入 `DragIntent::PlaceAt { snapped_x, snapped_y, displaced: Vec<(card_id, preview_x, preview_y)> }`：渲染与跨窗拖出一致的落点槽位幽灵框，同时通过现有 `card_pos_springs` 驱动冲突卡片实时弹性让位；若拖离冲突区，冲突卡片自动弹回原位。
  - 布局锁定：`WidgetsLayoutFile` 新增 `locked: bool`，通过菜单栏与右键菜单切换。锁定态在 `handle_card_drag` 中抑制卡片拖拽，但保留点击深链、内部控件、NotePad 输入与滚轮切页。
  - 主体点击深链：`WidgetManifest` 新增 `default_action: Option<WidgetDefaultAction>`（`OpenSettings` / `OpenUri(String)` / `OpenTaskManager` / `OpenBuiltinDetail`）。`handle_card_drag` 在 `Phase::Up` 且未超死区（`!drag_exceeded_deadzone`）且命中不在子交互节点上时，触发 `on_card_default_action(card_id)`，统一桌面与通知中心点击行为。
  - 破坏性撤销：在 `shell-app/src/widgets/controller.rs` 维护单步轻量 `WidgetUndoEntry`（含被删 `PersistedWidgetCard` 或被清空的 `(instance_id, prev_note_text)`，TTL 5 秒），通过现有 `ToastBannerState` 展示带「撤销」动作的横幅，点击即还原并重新挂载/落盘。
- **替代方案**：移除卡片前弹模态确认框。放弃原因：macOS 桌面整理属于高频轻操作，模态弹窗打断心流；Undo Toast 既安全又符合现代直接操纵范式。

### D4. 面板零裁切重构与通知中心统一承载模型
- **决策**：
  - **Stack Editor**：将 `STACK_EDITOR_HEIGHT_DIP` 依据实测元素总高动态计算（或保证 `well_h = panel_h - fixed_chrome_h` 且 `fixed_chrome_h` 精确计入 header、sep、hint、action bar、smart rotate 与全部 gap/padding，不再硬写 `panel_h - 196.0`），确保任何尺寸下底部「智能轮换」零裁切；边界排序按钮接入 `disabled` 状态；移除角标补齐 hover/press 变色；返回图标改为 `ChevronLeft`；右侧页码列扩为 `24 DIP` 宽胶囊轨道。
  - **Widget Settings**：固定顶栏 + 自适应内容滚动区（带顶部/底部羽化与滚动指示）；受 Schema `visible_when` 驱动折叠无关区块（如自动定位折叠手动城市搜索）。
  - **Widget Gallery**：筛选栏补充 `XLarge`；侧栏分类徽章改为实色圆角底 + 纯白 SF Symbol；整张 tile 响应点击进详情（避免底部标题死区）；详情页补齐分段尺寸切换与水平分页点，主添加按钮取 `manifest.accent_rgb` 并自动计算白/黑文字极性；全局清除 `< 11.0 DIP` 字号并在 `audit.rs` 与 `architecture_lints.rs` 锁定门禁。
  - **通知中心（`notification_widgets.rs`）**：将 `WidgetsLayoutFile.accessory_slots` 演进为 `notification_widgets: Vec<PersistedNotificationWidget>`（支持 `WidgetSize::Small` 两列并排与 `Medium` / `Large` 单列，匹配通知中心 344+ DIP 宽度），直接复用桌面标准渲染器（共享 `resolve_widget_palette` 与交互回调），提供「编辑小组件」原地排序/移除/从 Gallery 添加到通知中心，并移除顶栏冗余 AOD 开关。
- **替代方案**：继续在通知中心保留 4 个硬编码 `AccRect` 并调高到 `76 DIP`。放弃原因：违背 Apple HIG Mac 通知中心标准规范，且无法自定义增删与复用标准 S/M/L 布局。

### D5. 全键盘可达性、无障碍摘要与高优 Worker 调度
- **决策**：
  - **桌面小组件键盘焦点**：新增可配置全局热键（默认 `Ctrl+Alt+W` 或从菜单栏触发）让主/当前屏桌面小组件窗口临时移除 `WS_EX_NOACTIVATE` 并获得键盘焦点；在 `DesktopWidgetsState` 维护 `focused_card_id` 与卡片内焦点索引，渲染统一系统 Focus Ring；支持 `Tab`/`Shift+Tab`、方向键、`Enter`/`Space`、`Shift+F10`（卡片右键菜单）、`Escape`（归还焦点并恢复 `WS_EX_NOACTIVATE`）。弹窗（Gallery / Stack Editor / Settings）同步补齐 `Escape` 关闭/返回上一级与方向键选择。
  - **图表无障碍**：`Sparkline`、`BarChart`、`TempRangeBar` 与 `ProgressRing` 在渲染层自动生成本地化 `a11y_label`（如最低/最高/当前值摘要），移除盲目 `.a11y_hidden()`。
  - **内置小组件拆分与升级**：
    - `desk_hub.rn` 拆分为 `media_now_playing.rn`（核心媒体播放控制 + 封面取色）与 `clipboard_history.rn`（独立剪贴板摘要/多条历史）。
    - `WidgetNode::Text` 补充 `strikethrough: bool` 与 `rolling_number: bool`（由 `vendor/rune` rolling number 渲染，在 `reduce_motion` 时自动退化为普通静态文本）。
    - 番茄钟结束通过 `HostAction::Notify { title, body, sound }` 投递到现有 `ToastBanner` / 通知中心。
    - `stocks_crypto.rn` 接入可配置的 SWR 公开报价抓取（失败或离线自动回退示例数据并在 UI 显示「示例数据」或更新时间标记）。
    - 为 `weather_air`、`clock_calendar`、`system_pulse`、`stocks_crypto` 补齐 `XLarge` 布局。
  - **情境 Smart Stack 评分**：定义统一评分基线（常态 `0.35~0.55`、时段加权 `+0.15`、强活跃事件如正在专注/正在播放/低电量/降雨预警 `0.85~0.95`），取代静态高常数。
  - **Worker 双优先队列与节能**：将 `shell-widgets/src/worker.rs` 的单 `mpsc` 拆分为双通道或入队分拣（`high_prio`: `InvokeCallback`, `UpdateSettings`, `Resize`, `Mount`；`low_prio`: `UpdateTelemetry`, 定时唤醒, `ReloadPaths`），每次循环先耗尽 `high_prio` 再处理一条 `low_prio`；接收系统电源状态与 `surface_occluded` 信号，遮挡/省电时挂起 60fps 扫秒并拉长周期刷新。

## Risks / Trade-offs

- **[Risk] 桌面内拖拽实时让位可能导致布局抖动或卡片来回闪烁** → Mitigation：仅当拖动卡片中心越过目标网格单元并引入至少 `12 DIP` 网格滞回区时才重新计算让位布局；被让位卡片使用 `SPRING_WIDGET_GRID_SNAP` 平滑过渡，拖离后恢复初始快照避免累积偏移。
- **[Risk] 通知中心升级为标准尺寸小组件后增加面板垂直高度与滚动负荷** → Mitigation：默认首个安装仅放 1 个 Medium（天气）+ 2 个并排 Small（时钟与电量），保持首屏不挤压通知列表，并支持折叠/展开小组件区。
- **[Risk] `desk_hub` 拆分与 `widgets_layout.json` 升级可能破坏老用户现有布局** → Mitigation：实现幂等 `v4 -> v5` 迁移器：自动将 `desk_hub` 映射为 `media_now_playing`（若旧配置 `show_clipboard == true` 则额外记录迁移提示或保留兼容能力），将旧配置键 `"etf"`→`"indices"`、`"__idea__"`→`"__ideas__"`、`"dark"`→`"noir"` 统一规范化，并保留历史固定 `appearance_policy`；迁移前先备份原文件。
- **[Risk] Windows 系统壁纸静态采样与动态/幻灯片壁纸不同步** → Mitigation：监听 `WM_SETTINGCHANGE`（`SPI_SETDESKWALLPAPER`）与定时低频校验壁纸文件 mtime，变更时在后台线程重算各卡片区域亮度并回传 UI，避免阻塞渲染线程；采样失败安全回退到暗/亮模式默认亮度值。
- **[Risk] 全键盘焦点切换可能意外改变桌面小组件 Z-order 使之浮到普通窗口之上** → Mitigation：在 `shell-compositor/src/desktop_widgets/controller.rs` 的 `WM_WINDOWPOSCHANGING` 中坚持保留壁纸上方、普通应用下方的 Z-order 钳制逻辑，焦点激活仅影响键盘路由，不改变窗口层级。

## Migration Plan

1. **Phase 1（P0 硬伤清零）**：先落地不破坏 schema 结构的修复——3 处配置键同步修复、Stack Editor / Widget Settings 防裁切、全局 `>= 11.0 DIP` 字号、Gallery 虚假 hover 与侧栏图标对比度、`ChevronLeft` 返回箭头、叠放页码胶囊热区、`Reduce Transparency` 边界修正，同步扩充单元测试与快照验收。
2. **Phase 2（P1 材质、直接操纵与通知中心统一）**：落地 `v4 -> v5` 布局迁移、`Auto` 默认退让与悬停唤醒、系统强调色与 `Clear` 壁纸自适应压暗层、`Accented` 图片渲染、桌面拖拽预演与合入滞回、布局锁定、主体 Deep Link、Undo Toast、通知中心标准尺寸承载。
3. **Phase 3（P2 声明式 Schema、内置重设计与无障碍/能效）**：落地 `WidgetManifest.config_schema` 通用设置引擎、拆分 `desk_hub` 并重做内置组件与 `XLarge`、接入 Rolling Number 与 Text Scale、情境 Smart Stack 评分、全键盘导航与图表无障碍摘要、Worker 交互高优抢占与节能降频。
4. **回滚策略**：布局迁移保留 `widgets_layout.v4.bak.json` 备份；声明式 Schema 与内置脚本通过 `BUILTIN_SEED_VERSION` 递增更新，若个别第三方旧脚本未声明 `config_schema`，自动降级为仅显示尺寸设置与只读信息，不中断加载。