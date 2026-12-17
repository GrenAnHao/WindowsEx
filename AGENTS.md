# WindowsEx

使用中文回复。

## 工程与验证红线

- 不要用终端命令或脚本结束 `explorer.exe`。
- Cargo 命令一律写成 `cargo gc <子命令>`（check、clippy、test、build、run）；不要用 `cargo clean`。
- `shell-app.exe` 或 `macos-kit-studio.exe` 正在运行并锁住输出目录时，不要结束它们；Release 验证改用 `--target-dir target\release-verify`。
- 宣布完成前：对每个改动的 crate 运行 `cargo gc clippy -p <crate> --tests -- -D warnings` 和 `cargo gc test -p <crate>`，再运行 `cargo gc test -p shell-app --test architecture_lints`；改了公开签名，加跑 `cargo gc check --workspace`。
- 改了界面：用 `--snap` 或离线快照看亮色、暗色和 Reduce Transparency 三种效果；改了小组件时，补充核验 Clear / Tinted 效果、弹窗防裁切以及设置项与脚本键值一致性。

## Apple HIG 与人体工程学基线（防漂移规范）

所有界面、材质、动效与小组件开发必须遵循苹果官方 [Human Interface Guidelines](https://developer.apple.com/cn/design/human-interface-guidelines/)（含 macOS、Materials / Liquid Glass、Widgets、Layout、Typography 与 Accessibility 章节）及桌面人体工程学原则：

### 1. 材质、色彩与注意力生态（Materials & Attention）
- **层级分离**：Liquid Glass 仅用于浮层、控件与导航等功能层；内容层使用标准材质，不把玻璃质感滥用到纯内容区。
- **桌面注意力退让**：桌面小组件遵循前台专注自动退让（`Auto` 失焦转单色 `Vibrant`，桌面聚焦或悬停单卡时平滑浮现 `FullColor`），避免高饱和色块持续抢占工作时的余光注意力。
- **Liquid Glass 渲染模式**：`Tinted` 必须跟随系统/用户强调色，禁止硬编码单一色系；`Clear` 置于明亮/复杂壁纸上须叠加自适应暗色压暗层（约 35%）；`Accented`（Clear / Tinted）区分 Primary / Accent 分组，图片需支持去饱和或按媒体语义保留原色，禁止在非 FullColor 下让照片/封面凭空消失。
- **Reduce Transparency 边界**：降低透明度仅将**半透明毛玻璃背景**转为不透明底色，不得破坏原本不透明且承载语义的背景（如天气天空渐变、本地照片底图）。
- **对比度与层级**：同时适配亮色、暗色与 `Increase Contrast`（增强对比度）；正文文本满足 WCAG AA `>= 4.5:1`，同时保持主 / 次 / 辅三层视觉层级，不以拉平层次换取机械达标。

### 2. 几何、布局与排版（Layout & Typography）
- **同心圆角规律**：严格满足 `|R_outer - (R_inner + Padding)| <= 1.0 DIP`（标准桌面小组件 `R_outer = 22.0`、`Padding = 14.0`、`R_inner = 8.0`）。
- **字号与数字排版**：全局可读字号硬底线 `>= 11.0 DIP`（覆盖桌面小组件、Gallery、设置弹窗、叠放编辑器与通知中心，严禁出现 `10.5` / `10.8` 等亚底线字号）；动态数值统一启用等宽数字（`'tnum' 1`）并优先平滑过渡；禁止栅格化文字，并预留文本缩放（Dynamic Type）余量。
- **图标与导航隐喻**：图标统一使用矢量 SF Symbols，严禁用 Emoji / 私有区字符替代；多级面板返回上一级统一使用向左箭头（`ChevronLeft`），禁止用 `ChevronUp` 表达返回。
- **零裁切与渐进披露**：任何弹窗、设置页与叠放编辑器不得出现底部或边缘裁切溢出；表单按前置选项条件折叠无关控件（Hick's Law），避免无关选项堆砌。

### 3. 交互与人体工程学（Ergonomics & Direct Manipulation）
- **Fitts 定律与热区**：桌面常用交互控件目标热区优先 `>= 28 × 28 DIP`（绝对硬底线 `>= 24 × 24 DIP`），相邻控件间距优先 `>= 8 DIP`（硬底线 `>= 6 DIP`）；视觉小巧控件（如 Smart Stack 页码点）必须提供放大的外包交互热区或胶囊轨道。
- **诚实可供性（Honest Affordance）**：带有 hover 高亮的卡片或区域必须整区可交互；不可用状态（如列表首项上移/末项下移）必须渲染明确禁用态；可点击控件必须提供明确的 hover/press 视觉反馈。
- **直接操纵连续反馈**：桌面内拖拽与从 Gallery/叠放编辑器拖出保持体验一致——拖拽过程必须提供实时落点槽位预览、周边卡片平滑让位预演，以及合入堆叠的意图滞回阈值（避免路过误合）；支持布局锁定防误拖。
- **容错与撤回**：破坏性或不可逆操作（移除小组件、清空备忘录等）必须提供撤销（Undo Toast）或二次确认，禁止零保护瞬间永久销毁。
- **主体点击深链与即时响应**：点击小组件按钮/开关之外的主体区域，遵循 HIG 默认深链打开对应应用或详情面板；用户交互回调优先于后台周期性刷新执行（目标 `< 50ms` 响应）。

### 4. 小组件内容设计与防漂移架构（Widgets & Schema SSOT）
- **单一主题与大尺寸增值**：每个小组件只聚焦一个核心用途（Choose a single idea），禁止将无关功能强行缝合；`Medium` / `Large` / `XLarge` 必须提供**信息维度增量**，禁止将同一组数据用多种图表重复堆砌填满面积。
- **配置单一事实来源（Schema SSOT）**：小组件配置键名、默认值、可选值枚举与条件显隐必须由统一的声明式 Schema 驱动设置 UI 与脚本解析，严禁在 Rust 设置面板与 `.rn` 脚本中分散硬编码魔法字符串；未知或第三方小组件禁止错误回退到其他内置组件的设置页。
- **面向用户的自然文案**：Gallery 名称、描述与组件内状态徽章必须完整本地化，描述以动作动词开头简洁说明用途，禁止暴露 `SMTC`、`KV`、`EMA`、`60 帧` 等内部技术术语。
- **桌面与通知中心统一**：通知中心承载标准 macOS 尺寸小组件而非强行压扁的锁屏 Accessory，不引入违背桌面心智的冗余概念（如桌面端独立 AOD 开关）；Widget Gallery 按组件分组展示并支持多尺寸原地预览，添加按钮可采用组件品牌强调色。
- **情境智能叠放**：Smart Stack 自动轮换须基于时段/事件/状态变化动态打分与回落，避免各组件使用静态常数值导致单一组件永久霸屏。

### 5. 无障碍与能效（Accessibility & Motion）
- **全键盘可达**：桌面小组件区与所有弹窗（Gallery、叠放编辑器、设置页、右键菜单）必须支持完整键盘导航（`Tab` / 方向键 / `Enter` / `Space` / `Escape`）与清晰的焦点环（Focus Ring）。
- **非纯色表意与图表朗读**：涨跌、告警、低电量等状态必须同时使用符号/文字与颜色表达；图表与进度趋势不得简单 `a11y_hidden()`，须提供可读的文本摘要标签。
- **动效收敛与节能**：严格遵守 `Reduce Motion`（关闭弹跳、缩放、跑马灯与呼吸动效，改用即时或轻微淡变）；在全屏遮挡、省电或后台失焦时自动降低轮询与高频动画刷新率。