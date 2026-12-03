# WWDC25 Liquid Glass 动效结构与时间戳索引（`rune-mac-shell` 参照手册）

> **定位：** 固化 Apple WWDC25 共 6 场设计/框架会话（2,129 句官方字幕）中全部 Liquid Glass 与桌面动效的精确时间戳与运动结构，用于在 Windows 环境下直接通过 60fps 官方真机视频（`0.25×` 慢放或下载 MP4 逐帧量取）核对 `rune-mac-shell` 交互手感与运动结构。
> - 量化材质与无障碍工程规范：[`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md)
> - 尺寸/弹簧/三档可热载动效基线：[`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md)
> - 官方 HIG / Figma UI Kit / 资产总目录：[`docs/APPLE_PROTOTYPE_ASSETS.md`](APPLE_PROTOTYPE_ASSETS.md)
> - 全局工作区规则与导航：[`AGENTS.md`](../AGENTS.md)

---

## 使用说明与核心前提

- **深链格式**（直接跳转至对应秒数，误差 `<= 3s`）：`https://developer.apple.com/videos/play/wwdc2025/<场次号>/?time=<秒数>`
- **看结构**：网页播放器 `0.25×` 慢放即可看清起止锚点、属性联动与可中断行为。
- **量数值**：官方视频字幕中**不包含**具体毫秒数或阻尼系数；如需测量精确时长/曲线，下载同页 Resources 中的 HD/SD MP4，逐帧统计（PotPlayer 按 `F` 或 `ffmpeg` 抽帧，帧数 ÷ 帧率 = 秒数），并与 `crates/shell-ui/src/motion.rs`、`motion_config.rs` 中的 3 档配置对齐。

| 视频能提供 | 视频不直接提供（需实测 / 查 `motion_config.rs`） |
|---|---|
| 运动结构（什么在动、从哪出发、联动哪些属性） | 具体时长（ms） |
| 物理意图（弹性/过冲/跟手/随时可中断） | 弹簧 `T` / `zeta` 数值 |
| 属性联动表（尺寸 ↔ 模糊 ↔ 折射 ↔ 阴影） | 缓动曲线名称 |
| 反模式红线（如禁止粗暴切变、禁止多层玻璃互采） | 帧率与性能预算 |

---

## 0. 五分钟速览（12 个核心运动结构点 → `rune-mac-shell` 映射）

| 时间 | 场次 | 核心机制 | `rune-mac-shell` 落地/设计要点 |
|---|---|---|---|
| [2:55](https://developer.apple.com/videos/play/wwdc2025/219/?time=175) | 219 | 玻璃出现/消失是“调制光线”而非生硬淡入 | 结合 `HostBackdrop` 同步显隐 + 轻量缩放展开，杜绝半透明空玻璃壳拖尾 |
| [3:38](https://developer.apple.com/videos/play/wwdc2025/219/?time=218) | 219 | 触碰即刻 `flex + energize`（零延迟） | 悬停/按压即时响应（`Anim::INSTANT` / 零延迟胶囊反馈） |
| [4:10](https://developer.apple.com/videos/play/wwdc2025/219/?time=250) | 219 | 交互时临时 `lift` 进玻璃层，静止保持安静 | 静息态（如 MenuBar 无常驻胶囊）与悬停/按压态分离参数 |
| [4:45](https://developer.apple.com/videos/play/wwdc2025/219/?time=285) | 219 | 控件跨上下文连续 `morph` | 菜单栏水平 Hover-to-Switch 连续切换，不做闪烁关闭再重开 |
| [5:07](https://developer.apple.com/videos/play/wwdc2025/219/?time=307) | 219 | 菜单从触发控件就地“啪”开 | `PopoverView` 锚定触发点 `.origin(0.5, 0.0)` 短距弹出，无全屏遮罩 |
| [7:14](https://developer.apple.com/videos/play/wwdc2025/219/?time=434) | 219 | 尺寸变大 → 阴影/模糊/材质厚度同步变强 | `Clear(sigma 20, 0.22–0.26)` → `Regular(sigma 26, 0.52–0.58)` → `Spotlight(0.62–0.68)` 联动 |
| [12:11](https://developer.apple.com/videos/play/wwdc2025/219/?time=731) | 219 | 交互高光随指针/触点扩散并联动邻近元素 | Dock 余弦钟邻域联动（`R = 130 DIP`）与悬停高光反馈 |
| [7:00](https://developer.apple.com/videos/play/wwdc2025/356/?time=420) | 356 | 面板/Action Sheet 从触发控件弹簧弹出 | `SPRING_PANEL_POP`（`T = 0.20s, zeta = 0.92`, `0.96 -> 1.0`）+ 锚点对齐 |
| [8:02](https://developer.apple.com/videos/play/wwdc2025/356/?time=482) | 356 | 手势拖拽连续映射高度与透明度，随时可逆 | 拖拽/滚轮/Dock 自动隐藏全部可中途反转（`AnalyticSpring1D::retarget`） |
| [19:51](https://developer.apple.com/videos/play/wwdc2025/310/?time=1191) | 310 | 同组玻璃像液滴平滑合并/分离（同容器渲染） | 避免玻璃套玻璃；多控件共享单一 `HostBackdrop` 采样域 |
| [19:31](https://developer.apple.com/videos/play/wwdc2025/323/?time=1171) | 323 | 按压三件套：缩放 + 弹簧回弹 + 内部微光 | 按钮与滑块交互保持同帧视觉反馈（Bento 卡片激活态微光 + 同心滑块） |
| [9:45](https://developer.apple.com/videos/play/wwdc2025/310/?time=585) | 310 | 滚动边缘 `soft` / `hard` 渐变模糊带替代硬分割线 | Apps Launcher 启用 `ScrollFade::feather(18.0)`（随滚动平滑显隐，无跳变） |

---

## 1. 219 · Meet Liquid Glass（19:33，核心设计原则）

章节：`0:00 Intro` ｜ `1:29 Dynamics` ｜ `6:00 Adaptivity` ｜ `10:31 Principles` ｜ `18:53 Next steps`

| 时间 | 主题 | 官方演示要点 | 可提取的动效与材质知识 |
|---|---|---|---|
| [2:05](https://developer.apple.com/videos/play/wwdc2025/219/?time=125) | Lensing 携带运动信息 | 透明物体折射背景，人通过光线弯折读出存在感与运动 | 边缘折射随位移/几何变化，静态厚白边无法替代 |
| [2:29](https://developer.apple.com/videos/play/wwdc2025/219/?time=149) | 实时弯折光线 | 从“旧式均匀散射磨砂”转向实时汇聚与塑形光线 | 背景模糊+饱和度+顶光渐变共同塑造实时光学深度 |
| [2:55](https://developer.apple.com/videos/play/wwdc2025/219/?time=175) | Materialize ≠ Fade | 出现/消失逐步调制折射强度以保持光学完整性 | 切忌残留半透明空壳；出现/消失应与 `HostBackdrop` 帧锁同步 |
| [3:16](https://developer.apple.com/videos/play/wwdc2025/219/?time=196) | 视觉与运动同源 | Liquid Glass 的外观与运动作为同一物理模型设计 | 材质参数与动效参数需协同设计，不可割裂 |
| [3:38](https://developer.apple.com/videos/play/wwdc2025/219/?time=218) | Flex + Energize | 触碰瞬间形变并充能发亮（`instantly`） | 零延迟达峰；形变与高亮反馈成对出现 |
| [3:51](https://developer.apple.com/videos/play/wwdc2025/219/?time=231) | Gel-like 弹性 | 凝胶般柔和弹性，传达可塑性与跟手性 | 小幅度可控过冲弹簧，连续跟手且随时可打断 |
| [4:10](https://developer.apple.com/videos/play/wwdc2025/219/?time=250) | Lift 临时浮起 | 交互时元素临时升入玻璃层，静止态保持安静 | 静息态弱存在感（如 MenuBar 零常驻胶囊），交互时瞬时抬升 |
| [4:45](https://developer.apple.com/videos/play/wwdc2025/219/?time=285) | 控件跨上下文 Morph | 同一玻璃控件在不同上下文中连续形变 | 维持单一浮动平面，用连续插值代替闪烁重绘 |
| [5:07](https://developer.apple.com/videos/play/wwdc2025/219/?time=307) | 菜单就地弹出 | 菜单像气泡在点击位置就地展开 | `origin` 锚在触发源控件，短距弹出、不做全屏遮罩 |
| [7:02](https://developer.apple.com/videos/play/wwdc2025/219/?time=422) | 放大时材质变厚 | 尺寸增大时材质特性同步变得更厚实 | 尺寸本身就是材质维度：大面积面板需更高不透明度与模糊半径 |
| [7:14](https://developer.apple.com/videos/play/wwdc2025/219/?time=434) | 尺寸 → 深度映射表 | 更大玻璃投射更深阴影、更强折射、更柔光散射 | 阴影深度、模糊半径、渐变透明度随容器层级联动插值 |
| [8:44](https://developer.apple.com/videos/play/wwdc2025/219/?time=524) | 导航随画布流体伸缩 | 导航控件随窗口尺寸平滑连续缩放 | 连续布局插值（如 Dock 自动收缩与宽度平滑弹簧），替代硬断点跳变 |
| [9:16](https://developer.apple.com/videos/play/wwdc2025/219/?time=556) | 滚动边缘软过渡 | 内容滚入玻璃下时柔和融进背景并抬升玻璃 | 羽化强度随隐藏滚动距离连续线性变化（`ScrollFade::feather(18.0)`） |
| [11:19](https://developer.apple.com/videos/play/wwdc2025/219/?time=679) | 空间高光勾勒轮廓 | 虚拟光源绕材质边缘勾勒顶光轮廓 | 闭合 `border_gradient` 顶亮底暗，而非固定水平白条 |
| [12:05](https://developer.apple.com/videos/play/wwdc2025/219/?time=725) | 内部发光反馈 | 交互时材质从内部被点亮 | 优先用柔和内亮填充（如 Bento 激活态 `0.145`），非粗暴外框 |
| [12:11](https://developer.apple.com/videos/play/wwdc2025/219/?time=731) | 光晕扩散与邻近联动 | 光从交互点扩散并轻度影响邻近玻璃元素 | 以指针/触点为中心的距离场联动 |
| [12:41](https://developer.apple.com/videos/play/wwdc2025/219/?time=761) | 失焦视觉后退 | 窗口失焦时降低层级感以引导焦点 | 降 elevation（减弱高光/对比）而非直接变脏灰 |
| [15:35](https://developer.apple.com/videos/play/wwdc2025/219/?time=935) | 大元素不做明暗翻转 | 大面积菜单/侧栏随局部背景反复翻转会分散注意 | 仅窄条透明菜单栏与小运行点做带滞回的壁纸自适应，大面板保持稳定 |
| [18:35](https://developer.apple.com/videos/play/wwdc2025/219/?time=1115) | Reduced Motion 规范 | 减弱动态降低效果强度并关闭材质弹性 | 将弹性作为可关闭参数（`elastic = 0` + `<= 80 ms` 纯透明淡入），不丢失反馈 |

> 官方 MP4 下载参考（HD）：`https://devstreaming-cdn.apple.com/videos/wwdc/2025/219/4/476dabc8-f3bb-4190-8929-4ba7131c939d/downloads/wwdc2025-219_hd.mp4?dl=1`

---

## 2. 356 · Get to know the new design system（18:14，跨平台设计系统）

章节：`0:00 Intro` ｜ `2:06 Design Language` ｜ `6:16 Structure` ｜ `13:34 Continuity`

| 时间 | 主题 | 官方演示要点 | 可提取的动效与结构知识 |
|---|---|---|---|
| [6:44](https://developer.apple.com/videos/play/wwdc2025/356/?time=404) | 表面与来源空间连接 | 新浮层出现后与来源保持可见连接（`spatial yet grounded`） | 保留 source → destination 同轴/同锚点连续性 |
| [7:00](https://developer.apple.com/videos/play/wwdc2025/356/?time=420) | Action Sheet 锚点弹簧弹出 | 从触发动作的控件直接弹簧展开 | 微过冲弹簧 + `origin = source`，短距跟手 |
| [7:10](https://developer.apple.com/videos/play/wwdc2025/356/?time=430) | 锚点进入组件模型 | 系统基于控件布局几何自动推导锚点 | 锚点由真实 `on_layout` 坐标驱动，不手写死坐标 |
| [7:35](https://developer.apple.com/videos/play/wwdc2025/356/?time=455) | Dimming 模态信号 | 模态层级变化时环境微暗 + 前景抬升同相位 | 仅真实模态层级需要背景压暗，轻量非激活浮层不压暗桌面 |
| [8:02](https://developer.apple.com/videos/play/wwdc2025/356/?time=482) | 拖拽进度驱动玻璃后退 | 拖拽进度 `0 -> 1` 连续映射 elevation 与不透明度 | 手势连续驱动，随时可反向回弹 |
| [8:08](https://developer.apple.com/videos/play/wwdc2025/356/?time=488) | 尺寸随拖拽柔和增长 | opacity / scale / elevation 同曲线缓入 | 缓入不弹跳表达层级深化 |
| [8:25](https://developer.apple.com/videos/play/wwdc2025/356/?time=505) | 导航控件被玻璃托起 | 静止时也保留最低 elevation 暗示可交互性 | 玻璃边界与轻阴影区分可交互浮层与壁纸 |
| [9:11](https://developer.apple.com/videos/play/wwdc2025/356/?time=551) | 分组驱动合并过渡 | 同组 bar items 共享单一玻璃背景 | 由布局分组自动推导，而非逐项拼贴 |
| [11:18](https://developer.apple.com/videos/play/wwdc2025/356/?time=678) | 模糊替代硬分割线 | 滚动边缘用细微渐变模糊/羽化取代生硬 divider | 沿滚动法线方向衰减，`subtle` 为核心 |
| [11:43](https://developer.apple.com/videos/play/wwdc2025/356/?time=703) | 边缘效果由重叠几何触发 | 内容与固定控件重叠时自动渐显（`0 -> 1`） | 几何驱动、天然可逆，归零时边缘彻底恢复锐利 |
| [12:09](https://developer.apple.com/videos/play/wwdc2025/356/?time=729) | macOS 软/硬边缘分档 | `hard` 适合交互文本/表头，`soft` 适合自由滚动网格 | 按控件语义区分边缘强度 |
| [12:49](https://developer.apple.com/videos/play/wwdc2025/356/?time=769) | 背景延伸铺满 | 内容可在侧栏后延伸并保持主视区居中 | 扩展而非挤压缩放，前景控件稳居上层 |
| [13:43](https://developer.apple.com/videos/play/wwdc2025/356/?time=823) | 窗口缩放连续性 | 调整窗口尺寸是连续插值而非重建丢状态 | 布局/DPI 变更保留运行状态与平滑过渡 |

---

## 3. 310 · Build an AppKit app with the new design（22:28，macOS 桌面主线）

章节：`0:00 Intro` ｜ `1:23 App structure` ｜ `9:27 Scroll edge effect` ｜ `11:10 Controls` ｜ `17:30 Glass` ｜ `21:30 Next steps`

| 时间 | 主题 | 官方演示要点 | 可提取的桌面端动效与结构知识 |
|---|---|---|---|
| [0:33](https://developer.apple.com/videos/play/wwdc2025/310/?time=33) | 材质光学即动感来源 | 玻璃折射背后内容即可产生深度与动感 | 真实 DWM `HostBackdrop` 穿透胜过静态贴图 |
| [1:41](https://developer.apple.com/videos/play/wwdc2025/310/?time=101) | 整条工具栏浮起 | 工具栏作为统一玻璃功能层浮于内容之上 | 浮起感来自材质+顶部高光+外阴影组合 |
| [1:55](https://developer.apple.com/videos/play/wwdc2025/310/?time=115) | 同类按钮共享玻璃胶囊 | 关联动作按钮合并到同一玻璃块 | 分组共享单一背景形状 |
| [2:28](https://developer.apple.com/videos/play/wwdc2025/310/?time=148) | 玻璃随背景亮度自适应 | 随底层内容亮度平滑调整前景外观 | 对应 `rune-mac-shell` MenuBar 顶部/Dock 底部壁纸亮度自适应 |
| [4:19](https://developer.apple.com/videos/play/wwdc2025/310/?time=259) | 浮动玻璃 vs 贴边玻璃 | 侧栏浮于内容上，旧 `NSVisualEffectView` 会挡住玻璃透出 | 避免旧层与新玻璃双重叠加导致浑浊 |
| [5:02](https://developer.apple.com/videos/play/wwdc2025/310/?time=302) | 内容从玻璃下方穿过 | 安全区内嵌让内容视觉延伸到玻璃后方 | 保持内容视差同时避免文字与控件碰撞 |
| [7:22](https://developer.apple.com/videos/play/wwdc2025/310/?time=442) | 窗口大圆角与内容内缩 | 更大更柔和的窗口圆角需配合内边距内缩防裁切 | 对应 `CONCENTRIC_CORNER_SPECS` 强制同心约束 |
| [7:30](https://developer.apple.com/videos/play/wwdc2025/310/?time=450) | 圆角双向同心包裹 | 外圆角与内圆角随控件尺寸联动保持同心 | 对应 Dock `pill_radius = icon_radius + pad_top` 动态推导 |
| [9:45](https://developer.apple.com/videos/play/wwdc2025/310/?time=585) | 滚动边缘两种风格 | `soft` 渐进淡出柔化，`hard` 强背衬分隔 | 持续几何演化层，非一次性开关动画 |
| [10:06](https://developer.apple.com/videos/play/wwdc2025/310/?time=606) | 边缘效果区随顶部控件几何动态调整 | 边缘高度由上方浮动元素真实几何决定 | 不写死脱离布局的遮罩高度 |
| [10:12](https://developer.apple.com/videos/play/wwdc2025/310/?time=612) | 浮动元素显隐自动适配 | 几何驱动安全区与羽化带同步变化 | 无需重复手写进出同步动画 |
| [19:43](https://developer.apple.com/videos/play/wwdc2025/310/?time=1183) | 多块玻璃同容器单次渲染 | 容器将相邻玻璃合成为单次采样效果 | **核心红线**：玻璃不能采样玻璃；相邻浮层/子卡片严禁叠第二层模糊 |
| [19:51](https://developer.apple.com/videos/play/wwdc2025/310/?time=1191) | 玻璃液滴合并/分离 | 同组玻璃像液体一样连续合并与拆分 | 连续几何形变而非淡入淡出 |
| [19:58](https://developer.apple.com/videos/play/wwdc2025/310/?time=1198) | 融合阈值 = proximity + spacing | 容器 `spacing` 直接控制玻璃吸附融合距离 | 通过几何间距控制融合节奏 |
| [20:31](https://developer.apple.com/videos/play/wwdc2025/310/?time=1231) | 采样域大于元素自身 | 玻璃折射需采样比自身略大的外围背景 | 跨容器独立采样会产生明显边界断层 |

---

## 4. 323 · Build a SwiftUI app with the new design（22:17，API 与交互细节）

章节：`0:00 Intro` ｜ `3:07 App structure` ｜ `7:49 Toolbars` ｜ `11:10 Search` ｜ `14:03 Controls` ｜ `17:57 Liquid Glass effects`

| 时间 | 主题 | 官方演示要点 | 可提取的动效与结构知识 |
|---|---|---|---|
| [0:55](https://developer.apple.com/videos/play/wwdc2025/323/?time=55) | 滚动时玻璃明暗自适应 | 背景滚过玻璃时外观平滑过渡 | 需真实背景穿透，过渡需平滑无频闪 |
| [1:09](https://developer.apple.com/videos/play/wwdc2025/323/?time=69) | 控件交互时玻璃化 | Toggle / 分段器 / Slider 按压拖动自带液态形变 | 系统级控件交互态保持统一材质语言 |
| [3:33](https://developer.apple.com/videos/play/wwdc2025/323/?time=213) | 浮动玻璃侧栏 | 背后图案透过侧栏折射，不额外包冲突 transition | 保持单一动画通道，避免叠加打架 |
| [3:59](https://developer.apple.com/videos/play/wwdc2025/323/?time=239) | 背景延伸避免硬裁切 | `backgroundExtensionEffect` 在安全区外平滑延展 | 消除贴边图片硬截断 |
| [5:18](https://developer.apple.com/videos/play/wwdc2025/323/?time=318) | 滚动方向驱动栏收放 | 收起与展开是同一条弹簧的反向播放 | 状态可逆且随时中断 |
| [6:26](https://developer.apple.com/videos/play/wwdc2025/323/?time=386) | 半高浮层四周内缩 | 带玻璃背景且保留外周留白 | 自定义实底会破坏玻璃质感，需按语义分层 |
| [6:35](https://developer.apple.com/videos/play/wwdc2025/323/?time=395) | 高度驱动底角圆角连续插值 | 圆角随高度连续变化而非离散档位 | 连续几何插值 |
| [6:42](https://developer.apple.com/videos/play/wwdc2025/323/?time=402) | 贴边满高时渐变为不透明 | material / 圆角 / inset 由同一进度曲线驱动 | 类似 MenuBar `TahoeTransparent` ↔ `FrostedBar` 的状态语义 |
| [7:05](https://developer.apple.com/videos/play/wwdc2025/323/?time=425) | 浮层从按钮形变长出 | 源与目标共享位置/尺寸插值 | 锚点对齐触发按钮 |
| [7:43](https://developer.apple.com/videos/play/wwdc2025/323/?time=463) | 对话框从触发源展开 | 触发控件具备明确几何时从源展开 | 拒绝千篇一律的居中生硬弹框 |
| [10:40](https://developer.apple.com/videos/play/wwdc2025/323/?time=640) | 边缘效果：细微模糊+淡出 | 避免自制重色压暗层与系统边缘叠加发脏 | 保持边缘羽化轻盈通透 |
| [12:34](https://developer.apple.com/videos/play/wwdc2025/323/?time=754) | 搜索框与按钮共享槽位 | 两态共享同一布局槽连续过渡 | 避免搜索切换引发布局跳动 |
| [17:27](https://developer.apple.com/videos/play/wwdc2025/323/?time=1047) | 同心圆角自动推导 | `containerConcentric` = 外圆角 − 内边距 | 对应 `tokens.rs` 同心圆角红线 |
| [19:28](https://developer.apple.com/videos/play/wwdc2025/323/?time=1168) | `interactive` 响应开关 | 区分静态展示玻璃与可交互响应玻璃 | 仅交互控件响应按压形变/高光 |
| [19:31](https://developer.apple.com/videos/play/wwdc2025/323/?time=1171) | 按压三件套 | 缩放 + 弹簧回弹 + 内部微光同帧驱动 | 多属性同帧协同营造原生手感 |
| [20:47](https://developer.apple.com/videos/play/wwdc2025/323/?time=1247) | 同 ID 跨态平滑迁移 | 同 namespace 同 ID 视作同一玻璃形体 | 反向关闭直接复用同一对映射，天生可逆 |
| [21:11](https://developer.apple.com/videos/play/wwdc2025/323/?time=1271) | 再次点击吸回原位 | 可逆、可中断的双向收放 | 无需为关闭另写割裂动画 |

---

## 5. 256 · What's new in SwiftUI（25:57，窗口同步与动画架构）

章节：`0:00 Intro` ｜ `1:22 Make the new design shine` ｜ `6:59 Framework foundations` ｜ `14:33 SwiftUI across the system` ｜ `20:04 Expand SwiftUI views` ｜ `25:01 Next steps`

| 时间 | 主题 | 官方演示要点 | 可提取的动效架构知识 |
|---|---|---|---|
| [2:18](https://developer.apple.com/videos/play/wwdc2025/256/?time=138) | 工具栏整组 Morph | 导航切换时按钮组合在单一时间线内一体化形变 | 避免自定义硬背景打断统一过渡 |
| [2:59](https://developer.apple.com/videos/play/wwdc2025/256/?time=179) | 滚动位移实时驱动边缘模糊 | 连续跟随滚动量，不用固定 alpha 遮罩伪造 | 对应 `ScrollFade::feather(18.0)` 连续线性羽化 |
| [4:03](https://developer.apple.com/videos/play/wwdc2025/256/?time=243) | Search Tab 形变为输入框 | 容器尺寸与圆角同步插值 | 单一容器变形优于隐藏+新建 |
| [4:37](https://developer.apple.com/videos/play/wwdc2025/256/?time=277) | 材质与尺寸同一事务更新 | 玻璃属性改动与几何尺寸在同一帧事务提交 | 对应 `on_frame_drawn` 帧锁同步 `HostBackdrop` |
| [6:33](https://developer.apple.com/videos/play/wwdc2025/256/?time=393) | 内容与窗口缩放同时间线 | 消除“窗口先跳、内容再补”撕裂 | 状态更新与几何调整原子同步 |
| [6:40](https://developer.apple.com/videos/play/wwdc2025/256/?time=400) | Window Resize Anchor | 指定生长锚点控制扩展方向 | 设置页、浮层、Dock 均需明确不动锚点 |
| [6:49](https://developer.apple.com/videos/play/wwdc2025/256/?time=409) | 跨 Tab 切换锚定不变侧 | 将原点绑定至未变化的边缘减少视线跳跃 | 保持面板顶部/对齐边稳定 |
| [11:01](https://developer.apple.com/videos/play/wwdc2025/256/?time=661) | 显式声明参与插值的属性 | 精准区分哪些属性平滑插值、哪些直接切换 | 对应 Rune `Live<T>` 精确动画轨道控制 |
| [13:04](https://developer.apple.com/videos/play/wwdc2025/256/?time=784) | 手势抓取与物理落位 | 抓取/拖动/松手归位由统一状态机管理 | 对应 Dock 拖拽重排与拖出取消固定状态机 |
| [13:32](https://developer.apple.com/videos/play/wwdc2025/256/?time=812) | 状态驱动反馈而非纯时间驱动 | 交互中途取消可无损回退 | 避免不可取消的延时定时器反馈 |
| [23:21](https://developer.apple.com/videos/play/wwdc2025/256/?time=1401) | 拖拽预览排布（Formation） | 惰性准备预览项避免拖拽起始掉帧 | 拖拽开始零主线程重 I/O |

---

## 6. 284 · Build a UIKit app with the new design（25:52，玻璃交互精选）

| 时间 | 主题 | 官方演示要点 | 可提取的交互动效知识 |
|---|---|---|---|
| [12:04](https://developer.apple.com/videos/play/wwdc2025/284/?time=724) | 随时可中断并反向的过渡 | 过渡中途立刻反向操作时从当前进度平滑倒退 | 动画必须基于当前位置/速度连续 `retarget` |
| [13:39](https://developer.apple.com/videos/play/wwdc2025/284/?time=819) | 按钮形变为菜单浮层 | 触发按钮与菜单共享同套玻璃圆角/高光语言 | 统一圆角家族与高光方向 |
| [16:27](https://developer.apple.com/videos/play/wwdc2025/284/?time=987) | 一个放大 + 多个让位同事务 | 搜索展开与其他项让位在同一帧事务完成 | 避免两段式错拍跳动 |
| [18:07](https://developer.apple.com/videos/play/wwdc2025/284/?time=1087) | 滑块速度驱动拉伸与惯性回弹 | 拖动速度决定细微拉伸，松手过冲收敛 | 滑块交互需跟手且高帧率零卡顿 |
| [20:37](https://developer.apple.com/videos/play/wwdc2025/284/?time=1237) | Materialize 出现/退场 | 通过材质状态而非粗糙 alpha 控制显现 | 同步控制模糊背板与前景色层 |
| [23:09](https://developer.apple.com/videos/play/wwdc2025/284/?time=1389) | 点击缩放微过冲回弹 | 按下轻缩、松手弹簧回弹 | 非线性弹簧手感优于匀速缩放 |
| [23:49](https://developer.apple.com/videos/play/wwdc2025/284/?time=1429) | 邻近玻璃液滴融合与反向拆分 | 统一容器下按 `spacing` 阈值融合，拆分反向播放 | 同采样域保证视觉无缝 |

---

## 7. 数值标定三条路径

1. **逐帧实测**：下载官方 MP4 → 逐帧定位起止帧 → `帧差 ÷ 帧率` 得时长，按位移序列拟合弹簧过冲与阻尼，写入 `crates/shell-ui/src/motion_config.rs` 的 `MeasuredDefaults` 档。
2. **对标 SwiftUI 公开弹簧预设**：参考 `.snappy` / `.smooth` / `.spring(response:dampingFraction:)` 家族标定 `crates/shell-ui/src/motion.rs` 常量。
3. **HIG Motion 约束护栏**：所有数值必须同时满足“有明确空间目的、随时可打断、尊重 `Reduce Motion`（`<= 80 ms` 纯透明淡入或瞬时切换）”。

---

## 8. WWDC25 官方 1080p 视频逐帧实测数据与 `rune-mac-shell` 对照（实测固化）

> 测量方法：直接从 Apple 官方 CDN（`devstreaming-cdn.apple.com`）以 HTTP Range 截取 WWDC25 219 / 310 / 356 / 323 共 **13 段 1080p (`29.97 fps`) 实录片段**，使用 `ffmpeg + numpy` 执行全分辨率 ROI 光学投影、几何包围盒追踪与二阶阻尼弹簧最小二乘拟合（`omega = 2*pi/T`），并经逐帧接触表视觉核验。

### 8.1 实测动效曲线量化总表

| 动效场景（官方来源） | 10%→90% 上升 | 97.5% 收敛 | 峰值速度 / 过冲 | 弹簧拟合 `(T, ζ, RMSE)` | 关键形态与光学实测 |
|---|---|---|---|---|---|
| **Materialize 显现**<br>219 (`176s–189s`, 4 次复现循环) | **`267 ms`** (`8f`) | **`400 ms`** (`12f`) | 峰值 `+100 ms`<br>过冲 **`0%`** | `T = 0.435 s`<br>`ζ = 1.105`<br>`RMSE = 0.0079` | **外径 100% 恒定（零 0→1 缩放）**：`0–67ms` 边缘折射与 Specular Rim 最先出现 → `133–200ms` 折射波扫入且图标以柔和透镜放大态浮现 → `267–367ms` 折射退回外圈 `10–15%` 环带、图标对焦锐化 |
| **Dematerialize 消退**<br>219 (`183s`, 复现循环) | **`167 ms`** (`5f`) | **`200 ms`** (`6f`) | 峰值 `+67–100 ms`<br>过冲 **`0%`** | `T = 0.315 s`<br>`ζ = 0.995`<br>`RMSE = 0.0078` | **严格逆序且比入场快 38%**：内部图标先消融，最外圈边缘折射/高光最后淡出，同样不缩成点 |
| **交互式玻璃按压三件套**<br>323 (`1169.5s–1172.5s`)<br>219 (`231s–245s`) | 按下达峰 **`133–167 ms`** (`4–5f`)<br>释放回弹 **`<= 200 ms`** | 按下稳态 `~267 ms`<br>释放稳态 `~270 ms` | **向外膨胀（非缩小！）**<br>圆形钮 **`1.20×–1.35×`**<br>横栏 **`1.06×–1.10×`**<br>释放回弹过冲 `~2–3%` | 按下估算 `T ≈ 0.24 s`<br>`ζ ≈ 0.65–0.75` | **重要纠偏**：`.glassEffect(.regular.interactive())` 按压时**显著向外膨胀**（而非传统按钮缩小），且几何膨胀与**强烈内部白光充盈（Energize）在完全同一帧（`+0 ms`）零延迟同步起峰**；长按拖拽呈果冻式偏斜拉伸 + 以触点为圆心的径向内发光 |
| **源锚点菜单 Popover 展开**<br>219 (`304s–316s`) | **`165–185 ms`** (`5.5f`) | `98%` 高度 **`267 ms`**<br>顶边拉平 `~334–400 ms` | 峰值速度 **`+67 ms`** (`+2f`)<br>几何过冲 **`0–4.8%`** | 实时态接近 `T ≈ 0.20–0.24 s`<br>`ζ ≈ 0.85–1.00` | **容器大幅领先内容解耦律**：展开前 `40%` 为纯白蓄能液滴从触发按钮原位膨胀 → 高度达 **`81%–96%`** 时菜单行文字才从强模糊态浮现锐化；收起时**文字在 `0–100 ms` 抢先彻底淡出**，玻璃体再坍缩融合回原按钮 |
| **源锚点菜单收起**<br>219 (`313s–320s`) | **`167 ms`** (`5f`) | **`334 ms`** (`10f`) | 峰值 `+67 ms`<br>过冲 **`0%`** | `T = 0.245 s`<br>`ζ = 1.095`<br>`RMSE = 0.0177` | 临界/轻过阻尼平滑收回，无机械弹跳，与入场形成“入场微弹、退场干脆”的非对称手感 |
| **滚动顶部明暗极性翻转**<br>219 (`569s–571s`)<br>310 (`148s–162s`) | 核心亮度翻转 **`~250–350 ms`** | 全段柔化 `~530 ms` | 零单帧闪跳 | 连续平滑过渡 + **强滞回** | **双通道机制（AppKit `Adaptivity` 实证）**：玻璃本体随背后照片**连续实时透射变色**；前景文字/图标（`NSAppearance`）采用**整栏原子联动 + 强滞回**（局部小物体经过不误切，中等明度落日保持稳定，确认暗夜景后平滑整体翻转） |
| **滚动边缘柔化（Soft vs 密集栏）**<br>310 (`589s–627s`)<br>219 (`552s–574s`) | 几何连续驱动（随滚动位移实时演化） | 无固定时长 | 零硬分割线 | `soft` 覆盖 **`48–56 pt`**（`~1.4–1.6×` 栏高） | `soft` 采用渐进模糊 + 极性匹配的轻柔透明薄雾，保留环境色晕并消除高频纹理噪点；叠加 Favorites/Categories 等密集附件栏时，按 Split View 分栏独立向下扩展包络（`76–112 pt`）并改用短距利落收口 |
| **无障碍：降透明 / 高对比**<br>219 (`1110s–1121s`) | 平滑状态过渡 | — | — | — | 开启后**彻底剥离边缘折射与精致 Specular Rim**，替换为高不透明哑光实底（完全遮挡背景图案）+ 粗实高对比外描边 + 实黑/实白高对比符号，外轮廓几何不变 |

### 8.2 与 `rune-mac-shell` 现行实现的校准对照与后续演进建议

| 维度 | `rune-mac-shell` 当前状态 | 与 WWDC25 实测对比结论 | 后续高价值微调方向（可选） |
|---|---|---|---|
| **Popover / Control Center 弹出曲线与解耦** | `SPRING_PANEL_POP` (`T=0.20s, ζ=0.92`, `0.96->1.0`) + `popover_content_open_anim` (`POPOVER_CONTENT_OPEN_DELAY_SECS = 0.032s` / `POPOVER_MENU_CONTENT_OPEN_DELAY_SECS = 0.018s`) + `POPOVER_DISMISS_CONTENT_LEAD_RATIO = 0.60` | **已完整对齐**：容器先展开、内容稍后淡入锐化；确认闪退前 `60%` 抢先清空内容，剩余 `40%` 玻璃壳单独收敛 | `popover.rs` 中 `content_opacity` 与 `enter_opacity` 独立轨道（`Reduce Motion` 自动折算为单一 `<= 80ms` 纯透明过渡） |
| **入场 / 退场非对称节奏** | Popover / MenuBar / HUD 退场干脆、零空玻璃拖尾 | **已对齐**（符合 219 实测退场比入场快 `~38%` 且临界阻尼 `ζ ≈ 1.0` 的规律） | 后续新增浮层统一遵循“退场时长 ≈ 入场 `0.60–0.65×`、临界阻尼零过冲” |
| **Clear vs Regular 尺寸深度联动** | `Clear (sigma 20, 0.26->0.22)` vs `Regular (sigma 26, 0.58->0.52)` + 投影 `14 -> 24 DIP` | **完全验证**（与 219 `433s–448s` 小胶囊 vs 大菜单实拍完全一致） | 维持当前双档参数，不退回单色平面填充 |
| **MenuBar 壁纸自适应 & 滞回** | 顶部 `12%` 采样 + `> 0.56 / <= 0.48` 滞回 + `SPRING_MENUBAR_POLARITY`（`MENUBAR_POLARITY_TRANSITION_SECS = 0.28s`, `ζ=1.00`）平滑过渡前景与 scrim（`lerp_color`） | **已完整对齐**（与 310 `Adaptivity` 的 `250–350 ms` 平滑整栏联动 + 强滞回一致，`Reduce Motion` 瞬时切换） | 静止态 zero idle wakeups，仅壁纸明暗极性实际切换时触发一次极性动画 |
| **滚动边缘羽化** | Apps Launcher 已接入 `ScrollFade::feather(18.0)`（无硬分割线） | **已达标**（符合 310 `soft` 连续几何羽化原则） | 后续其他长列表浮层（如未来通知中心）直接复用 `ScrollFade::feather(18.0)` |
| **按钮交互按压反馈（Energize）** | `SPRING_GLASS_PRESS_DOWN` (`T=0.14s, ζ=1.00`) + `SPRING_GLASS_PRESS_RELEASE` (`T=0.20s, ζ=0.76`) 驱动 `GLASS_PRESS_{CARD,ROW,PILL,DOCK_ICON}_SCALE` 外膨与 `popover_card_press_energize_*` / `cc_pill_press_energize_fill` / `menubar_press_energize_fill` 内发光 | **已完整对齐**（323 实测零延迟同帧微膨胀 + 内发光充盈、松手轻回弹，`Reduce Motion` 与 `Reduce Transparency` 自动退化为高对比纯填充） | Dock 仅对 `dock-btn-*`（`origin(0.5, 1.0)`）外膨，严禁动及 `4×4` 运行点基线 |
| **Reduce Transparency / 高对比** | 已全窗口接入 `EnableTransparency == 0 || HCF_HIGHCONTRASTON`、`>= 0.95` 实底、加强外描边与 `HostBackdrop` 隐藏 | **100% 吻合** 219 `1110s` 官方无障碍实拍 | 保持新组件强制接入 checklist |

