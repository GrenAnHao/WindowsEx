# Apple macOS Tahoe Liquid Glass & Accessibility Development Specification (`rune-mac-shell`)

> **定位与权威层级：** 本文档将 Apple 官方 HIG（`Materials` / `Motion` / `Color` / `Accessibility` / `Layout`）与 WWDC25 设计体系会话（Session 219 / 356 / 310 / 323 / 256）固化为 `WindowsEx` / `rune-mac-shell` 后续开发与视觉评审的长期规范。
> - 尺寸、组件布局、物理弹簧与四层自动化验收红线见姊妹宪章：[`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md)
> - 桌面壳层运行时行为契约（Dock、三态几何、Launcher、系统托盘、多屏、WPN 通知）见：[`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md)
> - Apple 官方原型、Figma/Sketch UI Kit、WWDC25 录屏与配套设计资产清单见：[`docs/APPLE_PROTOTYPE_ASSETS.md`](APPLE_PROTOTYPE_ASSETS.md)
> - WWDC25 6 场官方动效结构与精确时间戳深链索引见：[`docs/WWDC25_MOTION_INDEX.md`](WWDC25_MOTION_INDEX.md)
> - Windows 11 / DirectComposition / Rune 底层工程实战与避坑见：[`.agents/skills/rune-win11-shell/SKILL.md`](../.agents/skills/rune-win11-shell/SKILL.md)
> - 全局工作区硬规则与导航入口见：[`AGENTS.md`](../AGENTS.md)

---

## 1. 权威参考溯源与规范优先级

后续新增任何 UI 界面、玻璃材质、动效或无障碍交互时，严格遵循以下决策优先级（高优先级不可被低优先级覆盖）：

1. **Apple 官方规范与原型源（完整链接见 [`docs/APPLE_PROTOTYPE_ASSETS.md`](APPLE_PROTOTYPE_ASSETS.md)）**：
   - Apple Human Interface Guidelines：`Materials`、`Motion`、`Color`、`Accessibility`、`Layout`
   - WWDC25 219 *Meet Liquid Glass*（Clear vs Regular 材质层级、边缘折射高光、背景亮度自适应）
   - WWDC25 356 *Get to know the new design system*（玻璃浮于内容层之上、杜绝 Glass-on-Glass 浑浊堆叠、同心圆角与流体弹性）
   - WWDC25 310 *Build an AppKit app with the new design*（桌面透明菜单栏、滚动边缘柔化 `NSScrollEdgeEffectStyle`、Bento 层次）
   - WWDC25 323 *Build a SwiftUI app with the new design* & 256 *What's new in SwiftUI*（`.glassEffect()` 材质参数、新动效 API 与无障碍回退）
   - Apple 官方 **macOS 27 UI Kit**（Figma / Sketch）与 **App Icon Template**（量取官方图层结构与光学参数）
2. **项目量化基线（精确数值与红线）**：[`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md) + 本文档参数表。
3. **强类型代码单一事实源（禁止在 View 中散落魔数）**：
   - 颜色/材质梯度/描边：`crates/shell-ui/src/colors.rs`
   - 尺寸/圆角/同心度/4 级光学密度：`crates/shell-ui/src/tokens.rs`
   - 弹簧与三层可热载动效：`crates/shell-ui/src/motion.rs` + `crates/shell-ui/src/motion_config.rs`（`Optical & Physics Lab` 调参统一通过 `.with_lab_override` 注入）
   - DComp 模糊与饱和度：`crates/shell-compositor/src/backdrop.rs`
   - 官方图标与光标：所有图标与系统光标（`Pointers`）必须使用官方 `24×24` 居中 `viewBox` SVG 矢量资产，严禁用字体字形或程序员手绘几何体替代。

---

## 2. Liquid Glass 材质层级、4 级光学可读性阶梯与边缘光学

玻璃在 macOS Tahoe 中是**浮于内容层之上的功能导航层**，严禁所有浮层使用单一平面色块。

### 2.0 四级光学可读性密度阶梯（macOS 27 `tokens.rs`）与输入框三态材质
除桌面壳层 DComp `GlassMaterialVariant` 外，所有自定义 `wgpu` 光学控件与浮层必须严格归类至以下 4 级光学密度阶梯：

| 层级 | 适用控件 / 浮层 | 高斯模糊 `blur_sigma` | 暗色 Tint | 亮色 Tint | 可读性红线 |
|---|---|---:|---|---|---|
| **Tier 1 `TransientLens`** | `Switch` / `Slider` 激活态滑块、自由透镜 | `<= 2.0 px`（`0..2 px`） | `<= 0.05`（`0.03`） | `<= 0.05`（`0.05`） | 通透折射（斯涅耳 UV 偏移），严禁做成不透明彩色塑料块 |
| **Tier 2 `Menu/Popover/Tooltip`** | 下拉菜单、右键菜单、`PopUpButton`、`MacPopover`、`MacTooltip` | `28.0 px` | `rgba(30,30,36,0.78)` | `rgba(246,246,249,0.84)` | 暗色 `1.5x` 饱和度增强，杜绝背景文字可读渗漏 |
| **Tier 3 `Dialog/Sheet/Banner/HUD`** | `SaveDialog`、`Sheet`、桌面 `ToastBanner`、`MiniHud` | `36.0 px` | `rgba(36,36,42,0.88)` | `rgba(248,248,250,0.91)` | 高密度半透磨砂，承载完整文本/操作交互 |
| **Tier 4 `SystemAlert`** | `MacAlert` 模态/内联警示框 | `42.0 px` | `rgba(42,42,48,0.94)` | `rgba(250,250,252,0.96)` | 近实色高对比底板，保障关键确认零干扰 |

- **静息态值控件：** `Checkbox`、`Radio` 与静息态 `Switch` 保持锐利实色（不套用半透明玻璃导致边界发糊）。
- **输入框三态烟熏可读性材质（`INPUT_BLUR_SIGMA_PX = 12.0 px`）：** `Input` 在暗色模式下沿 `Rest 0.58` -> `Hover 0.66` -> `Focused 0.88`（亮色 `0.74 -> 0.84 -> 0.96`）平滑提升遮盖度，保证输入焦点态文字最高对比度。
- **Frame-0 预合成模糊与离屏每帧清零：**
  - 任何打开中的浮层必须在 **Frame 0 之前**完成完整模糊半径 `blurred_backdrop_tex` 计算，**严禁**将 `frost_mix` 或 `blur_sigma` 从 `0 -> 1` 渐进插值（确保 `Menu` `<= 50 ms` 即开且零透明鬼影帧）。
  - 离屏背景纹理每帧必须显式使用 `wgpu::LoadOp::Clear` 清零；页面路由切换严格采用 `0 ms` 硬切（禁止跨页淡入或残留上一页图标的折射鬼影）。

### 2.0b DirectComposition 壳层材质变体矩阵（`GlassMaterialVariant`）
任何桌面壳层独立 HWND 浮层必须显式归类到以下 `GlassMaterialVariant` 之一，并配对对应的 DirectComposition `BackdropStyle`：

| 材质变体 | `BackdropStyle`（DComp） | 暗色光学垂直渐变 (`top -> bottom`) | 亮色光学垂直渐变 (`top -> bottom`) | 适用界面 |
|---|---|---|---|---|
| **`GlassMaterialVariant::Clear`** | `BackdropStyle::clear_glass()`<br>`blur_sigma = 20.0`, `saturation = 1.42` | `rgba(26, 27, 34, 0.26)` -> `rgba(16, 16, 20, 0.22)` | `rgba(252, 252, 255, 0.42)` -> `rgba(240, 241, 246, 0.32)` | Floating Dock、Frosted MenuBar、Volume HUD、媒体/壁纸之上高通透悬浮控件 |
| **`GlassMaterialVariant::Regular`** | `BackdropStyle::regular_glass()`<br>`blur_sigma = 26.0`, `saturation = 1.50` | `rgba(46, 48, 60, 0.58)` -> `rgba(34, 36, 46, 0.52)` | `rgba(252, 253, 255, 0.86)` -> `rgba(244, 246, 251, 0.80)` | Popover 菜单、Control Center、Apps Launcher、Downloads Stack、Window Fan、右键菜单 |
| **`GlassMaterialVariant::Spotlight`** | `BackdropStyle::regular_glass()`<br>`blur_sigma = 26.0`, `saturation = 1.50` | `rgba(40, 42, 54, 0.68)` -> `rgba(30, 32, 42, 0.62)` | `rgba(252, 253, 255, 0.88)` -> `rgba(245, 247, 252, 0.84)` | Spotlight 全局搜索、文本输入与高密度列表浮层 |
| **`Reduce Transparency`（无障碍回退）** | **隐藏 `HostBackdrop`**（`backdrop.hide()`） | `Clear`: `(24,25,31,0.95)->(18,19,24,0.97)`<br>`Regular`: `(32,34,42,0.96)->(25,27,34,0.98)`<br>`Spotlight`: `(30,32,40,0.97)->(23,25,32,0.98)` | `Clear`: `(244,245,248,0.97)->(236,238,243,0.98)`<br>`Regular`: `(248,249,252,0.98)->(241,243,248,0.99)`<br>`Spotlight`: `(248,249,252,0.98)->(242,244,249,0.99)` | 所有表面在系统关闭透明效果或开启高对比度时自动切入 |

### 2.1 边缘折射高光、统一轮廓箭头 Popover 与双发丝描边规范
- **必须闭合且 `<= 1px` 物理像素：** 所有玻璃容器必须调用 `apply_dock_liquid_glass_rim_with_accessibility` 或 `apply_popover_dual_hairline_bezel_with_accessibility`，以 `1.0 / dpi_scale` 绘制连续闭合的 `border_gradient` + 外侧 `outline` 暗色对比环：
  - **屏幕空间光源与细边衰减：** 顶部受光方向固定为左上 `-135°`（`vec2(-0.707, -0.707)`），镜面高光 alpha 沿 **顶 `0.22` -> 侧 `0.04` -> 底 `0.07`** 衰减；在暗色半透玻璃底（`#121216` @ `0.22–0.28`）上呈现纤薄玻璃边，亮色模式额外叠加 `0.13` 暗色外环与触边微影。
  - **Dock（`Clear`）：** 暗色内高光 `0.22 -> 0.07` + 外对比环 `rgba(0,0,0,0.26)`；`Reduce Transparency` 下提升为内 `0.30 -> 0.16` + 外 `0.48`。
  - **Popover / Control Center / Spotlight / Apps Launcher / Volume HUD（`Regular` / `Clear`）：** 暗色内高光 `0.20 -> 0.07` + 柔和外对比环 `rgba(0,0,0,0.28)`（亮色 `0.14`）；`Reduce Transparency` 下提升为内 `0.28 -> 0.14` + 外 `0.68`（暗）/ `0.32`（亮）。
- **箭头 Popover 单轮廓与防侵角硬红线：**
  - **禁止接缝叠加：** 严禁在独立绘制的箭头三角形下方画闭合矩形 `border_gradient`（会在箭头底边留下横贯接缝）。
  - **防侵入圆角切点区：** `Start`/`End` 或 `Left`/`Right` 箭头不得侵入容器圆角切点区，必须满足 `min_inset >= r * 1.25 + arrow_w * 0.5 + neck_fillet + 2.0`、圆钝箭尖半径 `r = 2.5 DIP`、`min_body_extent >= 2.0 * min_inset`。
  - **统一轮廓 / SDF 求值：** 面板主体 + 颈部圆角（`neck_fillet`）+ 圆钝箭尖必须作为单一闭合路径或统一 SDF 求值，确保镜面高光描边与背景模糊连续流经箭尖。
- **DirectComposition 裁剪曲线严格对齐：**
  - Dock 胶囊 & Spotlight 浮层：`n = 4.0` 连续超椭圆 / Apple `CONTINUOUS_K = 1.52866483` 几何裁剪，与 Rune `.continuous_corners()` 严丝合缝。
  - 非箭头浮层（Popover / Apps Launcher / Volume HUD）：`n = 2.0` 圆形圆角裁剪并向内缩进 `0.5 / dpi_scale`（`update_circular_rounded_region`），防止 DComp 模糊溢出 1px 外框。
- **阴影余量、双层光学投影与交互区绑定红线：**
  - 所有带外阴影的浮层窗口（含 `Popover`、`ControlCenter`、`AboutPc`、`Spotlight`、`AppsLauncher`、`VolumeHud`、`ToastBanner`）必须预留 `POPOVER_SHADOW_MARGIN_DIP >= 2.5 * max_shadow_radius`（当前校准值 `36.0 DIP`，搭配 `clip_fade(12, 12, 12, 14)`：`POPOVER_SOFT_CLIP_EDGE_DIP = 12.0`、`POPOVER_SOFT_CLIP_BOTTOM_DIP = 14.0`），确保高斯在进入裁剪边界前自然衰减至 `< 1 LSB`，彻底消除固定矩形阴影圈，并保证最外圈 `1px` HWND 边界 `Alpha == 0`。
  - 所有带外阴影扩展边距的可聚焦浮层必须接入 `MenuSurfaceSubclass::set_interactive_client_rect(Some(inner_card_client))`，确保透明阴影外沿不误吃点击或阻断失焦收起。
  - 统一通过 `apply_floating_elevation_shadow` 施加两层向下的 `Shadow::core_animation`（紧实触边影 + 柔和环境漫射）：紧凑浮层 `FloatingElevation::Popover` `(0, 7, 10.5, 0.24) + (0, 1.5, 2.5, 0.12)`，面板浮层 `FloatingElevation::Panel` `(0, 9, 12.5, 0.28) + (0, 2.0, 3.0, 0.13)`（浅色模式乘 `0.72`）。
- **严格禁止：**
  - 禁止粗厚均匀灰白描边（`> 1px` 或单色高透明白框）或双层内白圈。
  - 禁止用 `Shadow { y: 1.0, blur: 0.0, inset: true }` 伪造顶部高光（会在圆角切点处截断成“一字白条”）。
  - 禁止修改 `vendor/rune/crates/rune/src/shaders/shader.wgsl`（会破坏预编译 DXBC/Metal 哈希并关闭 DXBC 快速路径）。

### 2.2 Bento 内层模块卡片作用域与工具栏圆形孤岛纪律
- **`apply_bento_card_border` 严格作用域：** `apply_bento_card_border` 仅限 Control Center 模块卡片使用；复合面板内的子卡片**严禁**再叠加第二层模糊或不透明厚色块。
- 正常模式使用通透白雾底（`popover_card_fill_accessible`：`0.085` 静息 / `0.145` 激活）+ **顶部受光渐变边框** `apply_bento_card_border`（暗色静息 `0.16 -> 0.05`，激活 `0.22 -> 0.08`）。
- `Reduce Transparency` 模式下自动切换为高对比实色层级（暗色 `rgba(44,46,56,0.96)` / 激活 `rgba(58,62,76,0.98)`）+ 增强描边（`0.24 -> 0.12` / 激活 `0.30 -> 0.16`）。
- **工具栏离散玻璃孤岛：** 工具栏独立操作按钮必须拆分为离散 `28×28 DIP` 圆形玻璃孤岛（间距 `8.0 DIP`），严禁将互不相关的工具栏按钮强行裹进同一条巨型玻璃香肠胶囊中。

---

## 3. 自适应可读性与双无障碍强制协议

### 3.1 透明菜单栏壁纸亮度自适应（Adaptive Legibility，零轮询）
- **单次采样复用**：严禁在主循环轮询截屏。仅在启动时与收到 `WM_SETTINGCHANGE(SPI_SETDESKWALLPAPER)` 时执行一次 `capture_desktop_wallpaper_bgra(160, 90)`：
  - 顶部 `12%` 条带（`compute_wallpaper_top_strip_luma`）驱动 `MenuBarState::light_wallpaper_top`；
  - 底部 `15%` 条带（`compute_wallpaper_bottom_strip_luma`）驱动 `DockState::use_dark_running_dots`。
- **防闪烁滞回阈值**：
  - MenuBar 顶部亮度：`> 0.56`（`MENUBAR_LIGHT_LUMA_HIGH`）切深色文字/图标，`<= 0.48`（`MENUBAR_LIGHT_LUMA_LOW`）切回白色文字/图标。
  - Dock 底部亮度：`> 0.53` 切深色运行点，`<= 0.45` 切回 `#D8FFFFFF`。
- **对比度与遮罩保护（WCAG AA 硬指标）**：
  - `TahoeTransparent` 模式下渲染极轻顶部渐隐遮罩 `menubar_tahoe_scrim_gradient`（暗壁纸 `rgba(0,0,0, 0.16 -> 0.0)`；亮壁纸 `rgba(255,255,255, 0.16 -> 0.0)`），底边归零避免出现硬切线。
  - 透明态文字 `1px` 微影必须随前景极性同步（白字配 `rgba(0,0,0,0.32)`，黑字配 `rgba(255,255,255,0.32)`，严禁在亮壁纸黑字下残留脏黑灰晕）。
  - 亮壁纸上的次级窗口标题墨色必须保证 **WCAG AA >= 4.5:1**（当前使用 `srgb_rgba(18, 18, 22, 0.68)`，浅天蓝背景实测对比度 `6.13:1`）。
  - 激活态 MenuBar 触发胶囊叠加 `1px` `menubar_active_pill_border` 镜面微边。

### 3.2 系统级 `Reduce Transparency`（降低透明度）强制同步
- **OS 检测来源**（`shell_win32::query_system_reduce_transparency()`）：
  1. `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency == 0`（Windows 设置 → 辅助功能 → 视觉效果 → 透明效果：关）；
  2. 或 `SystemParametersInfoW(SPI_GETHIGHCONTRAST)` 返回 `HCF_HIGHCONTRASTON`。
- **实时热响应**：`SettingChangeEvent::affects_reduce_transparency()` 监听 `SPI_SETHIGHCONTRAST`（`0x0043`）及 `ImmersiveColorSet` / `VisualEffects` / `Accessibility` / `Policy` / `Personalize`，通过 `ShellRuntime::sync_os_reduce_transparency()` 广播至全部窗口。
- **帧同步防撕裂**：主/副 Dock 与 MenuBar 必须在 Rune `on_frame_drawn` 回调后同步切换 `HostBackdrop` 显隐，确保实底帧与 DComp 模糊撤除零错帧；Popover / Spotlight / Apps Launcher / Volume HUD 在打开及调整尺寸时检查 `effective_reduce_transparency()` 并隐藏 `HostBackdrop`。

### 3.3 系统级 `Reduce Motion`（减弱动态效果）强制收敛
- 严格遵循 `crates/shell-ui/src/motion_config.rs` 三档分级（`OfficialConstants` -> `MeasuredDefaults` -> `ShellMotionTunables`），支持 `SPI_GETCLIENTAREAANIMATION` + `WM_SETTINGCHANGE` + 控制中心手动覆写。
- 开启时：将材质弹性归零（`elastic = 0`），所有空间位移/缩放/弹跳/余弦钟放大立即收敛为瞬时切换（`Spring::NONE`）或 `<= 80 ms` 纯透明度交叉淡入淡出（`reduce_motion_fade_ms = 75`），保留明确交互反馈而不删除状态变化。

### 3.4 Liquid Glass 动效结构纪律（提炼并实测验证自 WWDC25 219 / 356 / 310 / 323）
> 完整逐秒视频深链、6 场细节及 1080p 逐帧实测弹簧拟合表见 [`docs/WWDC25_MOTION_INDEX.md`](WWDC25_MOTION_INDEX.md#8-wwdc25-官方-1080p-视频逐帧实测数据与-rune-mac-shell-对照实测固化)。
- **Materialize 恒定外框与非对称退场**：玻璃显现不做 `0 -> 1` 缩放弹出，边缘高光/折射先于内部图标显现（实测 `10%→90% = 267 ms`，`T = 0.435s, ζ = 1.105`）；退场严格逆序且比入场快约 `38%`（实测 `167 ms`，`T = 0.315s, ζ = 0.995` 临界阻尼零过冲）。
- **源点锚定展开与“容器领先内容”解耦（Source-Anchored & Container-Leads-Content）**：菜单与 Popover 从触发控件位置就地短距弹出（`origin = source`，实测 `10%→90% = 165–185 ms`，`98% ≈ 267 ms`），禁止全屏暗化遮罩；展开时容器先成型、文字后淡入锐化，收起时文字在 `0–100 ms` 抢先清空再收回玻璃体。
- **零延迟响应、交互微膨胀、单管线按钮零抖动与随时可中断（Instantaneous Swell, Single-Pipeline Continuity & Interruptible）**：
  - 实测 `.glassEffect(.regular.interactive())` 按压并非缩小，而是**零延迟同帧（`+0 ms`）向外微膨胀 + 内部强高光充盈（`133–167 ms` 达峰、释放 `<= 200 ms` 回弹）**；所有物理弹簧与滑动过渡必须支持中途反向打断（基于当前位置/瞬时速度连续 `retarget`，零重置/零跳变）。
  - **零抖动单管线按钮连续性：** 严禁基于 `is_animating` 或 `|val - target| > eps` 阈值在两条着色器或渲染路径之间分支切换！点按按钮（`Button`、`IconButton`、主题切换键）必须使用临界阻尼弹簧（`ζ = 1.00`，在 `< 0.002` 处吸附冻结），按压缩放期间锁定固定 Flex 布局边界，并保持顶层矢量图标整数像素对齐（严禁过渡期光栅重采样或 `White <-> Black` 线性中点发灰）。
- **尺寸 ↔ 深度联动（Size-to-Depth Coupling）**：容器面积与层级越大，模糊半径、外阴影深度与底板不透明度同步增强（`Clear 20 / 0.22–0.26` → `Regular 26 / 0.52–0.58` → `Spotlight 26 / 0.62–0.68`）。
- **双通道自适应与大面积稳定纪律（Two-Channel Adaptivity & Large-Surface Stability）**：玻璃本体靠 `HostBackdrop` 连续透射背景色，窄条透明 MenuBar 与 Dock 运行点采用带滞回的整栏原子极性切换（切换过渡目标 `250–300 ms`）；大面积浮层（Control Center / Apps Launcher / Popover）不做局部明暗翻转。
- **单容器同采样域（No Glass Sampling Glass）**：相邻玻璃控件或内层 Bento 模块共享底层单一 `HostBackdrop` 采样域，严禁双层模糊互相采样导致浑浊发灰。

---

## 4. 滚动边缘效果与列表交互规范（Scroll Edge Effect）

- **原生 GPU 平滑滚动与严格内圆角裁剪**：任何可滚动浮层列表/网格必须使用 Rune 原生 `.scroll(ScrollSpec::default())`，严格裁剪在内圆角容器边界内（严禁手动累加 `ev.dy * 常量` 驱动瞬跳偏移）：
  - **Sharp Edge 模式**：顶边 `0 px` 渗出，严格在内圆角线硬切；
  - **Feather 模式**：内容滚入固定搜索栏、分类栏或面板底边时，启用内裁剪 `.scroll_fade(ScrollFade::feather(18.0))`（`18 DIP` 线性羽化，随被遮挡内容高度平滑显隐、无跳变）。
- **可拖动滚动条与内缩边距**：滚动条保持 `3.0 DIP` 内缩边距，复杂面板预留独立右侧滚动条通道（如 `APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP = 14.0`），通过 `Live<[f32; 4]>` 滑块几何与 `tx.scroll_bar_to`、`tx.live_only()` 驱动平滑拖拽，不重建整棵视图树。

---

## 5. 后续新组件 / 新浮层开发准入清单（Mandatory Checklist）

每次新增或大改 UI 组件（如通知中心、设置弹窗、新菜单、小组件等），在提交前必须逐项勾验：

- [ ] **材质归类**：明确选用 `GlassMaterialVariant::{Clear, Regular, Spotlight}`（DComp 浮层）或 4 级光学密度阶梯（自定义 `wgpu` 控件），配对 `BackdropStyle::{clear_glass, regular_glass}()` 并满足 Frame-0 预合成模糊。
- [ ] **描边与裁剪**：使用闭合双发丝描边（`apply_*_with_accessibility`）或单轮廓箭头 SDF，DComp 裁剪曲线与 Rune 圆角匹配，外阴影窗口预留 `POPOVER_SHADOW_MARGIN_DIP`（`36.0 DIP`）`Alpha == 0` 边距并绑定 `set_interactive_client_rect`。
- [ ] **同心圆角方程**：将新增的嵌套容器 `(R_outer, R_inner, Padding)` 注册进 `CONCENTRIC_CORNER_SPECS`，保证 `|R_outer - (R_inner + Padding)| <= 1.0 DIP`。
- [ ] **无障碍双开关**：State 结构体包含 `reduce_motion: bool` 与 `reduce_transparency: bool`，接入 `ShellRuntime` 初始化与 `WM_SETTINGCHANGE` 实时广播，且 `reduce_transparency == true` 时隐藏 `HostBackdrop`。
- [ ] **对比度达标**：文本与图标在亮/暗主题、亮/暗壁纸及 `Reduce Transparency` 下均满足 WCAG AA（正文 `>= 4.5:1`，大字/控件 `>= 3.0:1`）。
- [ ] **滚动边缘**：若含滚动区域，使用 `ScrollSpec::default()` + 内圆角裁剪（`ScrollFade::feather(18.0)` / Sharp Edge `0 px` 渗出）。
- [ ] **图标与文字零抖动**：数字读数启用 `'tnum' 1` 等宽数字；应用网格图标统一超椭圆归一化（自定义图标/工具图标例外）；按钮与主题切换遵守单管线临界阻尼零抖动。
- [ ] **动效归档**：新增时长/弹簧参数归入 `motion.rs` 或 `motion_config.rs` 对应层级，不硬编码散落毫秒数。
- [ ] **GPU 视觉快照复核**：在 `crates/shell-ui/tests/visual_baseline.rs` 增加至少 1 组 `1.5x` 正常态 + `Reduce Transparency` 态 PNG 快照并通过视觉检查（含最外圈 `Alpha == 0` 断言）。
- [ ] **零警告门禁**：按 3 级门禁通过 `cargo gc clippy`、`cargo gc test` 与 Release 编译。

---

## 6. 代码落点快速索引（Code-to-Spec Map）

| 规范主题 | 核心模块 / 文件 | 关键符号 / API |
|---|---|---|
| OS `Reduce Transparency` / `Reduce Motion` 检测 | `crates/shell-win32/src/controls.rs` | `query_system_reduce_transparency`, `resolve_reduce_transparency`, `query_system_reduce_motion` |
| `WM_SETTINGCHANGE` 无障碍广播识别 | `crates/shell-compositor/src/hit_test/` | `SettingChangeEvent::affects_reduce_transparency`, `affects_reduce_motion` |
| DComp `HostBackdrop` 材质预设 | `crates/shell-compositor/src/backdrop.rs` | `BackdropStyle::clear_glass`, `BackdropStyle::regular_glass`, `HostBackdropController::hide` |
| Liquid Glass 渐变、描边与 Bento 边框 | `crates/shell-ui/src/colors.rs` | `GlassMaterialVariant`, `glass_surface_gradient`, `apply_glass_surface`, `apply_bento_card_border`, `apply_dock_liquid_glass_rim_with_accessibility`, `apply_popover_dual_hairline_bezel_with_accessibility`, `menubar_tahoe_scrim_gradient`, `menubar_tahoe_scrim_gradient_blended`, `lerp_color`, `popover_card_press_energize_fill`, `popover_card_press_energize_border`, `cc_pill_press_energize_fill`, `menubar_press_energize_fill`, `menubar_active_pill_border`, `menubar_hairline_accessible` |
| 同心圆角、4 级光学密度与布局 Token | `crates/shell-ui/src/tokens.rs` | `CONCENTRIC_CORNER_SPECS`, `SQUIRCLE_EXPONENT`, `POPOVER_SHADOW_MARGIN_DIP`, `OPTICAL_TIER*`, `INPUT_*` |
| 物理弹簧与三档可热载动效 | `crates/shell-ui/src/motion.rs`, `motion_config.rs` | `ShellMotionProfile`, `MotionConfig`, `OfficialConstants`, `MeasuredDefaults`, `ShellMotionTunables`, `POPOVER_CONTENT_OPEN_DELAY_SECS`, `POPOVER_DISMISS_CONTENT_LEAD_RATIO`, `SPRING_GLASS_PRESS_DOWN`, `SPRING_GLASS_PRESS_RELEASE`, `GLASS_PRESS_*_SCALE`, `SPRING_MENUBAR_POLARITY`, `popover_content_open_anim`, `glass_press_motion_pair` |
| MenuBar 壁纸顶部自适应可读性 | `crates/shell-ui/src/state/`, `menubar.rs`, `crates/shell-app/src/state/` | `compute_wallpaper_top_strip_luma`, `next_light_wallpaper_top_for_luma`, `update_menubar_wallpaper_contrast_for_luma`, `effective_light_wallpaper_blend`, `polarity_animating` |
| Apps Launcher 软边羽化与滚动条 | `crates/shell-ui/src/apps_launcher.rs` | `ScrollFade::feather(18.0)`, `ScrollSpec::default()`, `compute_scrollbar_thumb_metrics` |
| 全窗口无障碍状态同步与帧锁 `HostBackdrop` | `crates/shell-app/src/state/`, `app/`, `popovers/`, `spotlight.rs`, `apps_launcher.rs` | `ShellRuntime::effective_reduce_transparency`, `sync_os_reduce_transparency`, `on_frame_drawn` |
| 自动化静态红线与 GPU 视觉快照门禁 | `crates/shell-app/tests/architecture_lints.rs`, `crates/shell-ui/tests/visual_baseline.rs` | `redline_*`, `headless_gpu_liquid_glass_and_accessibility_visual_qa`, `headless_gpu_wwdc25_fine_polish_visual_qa` |
