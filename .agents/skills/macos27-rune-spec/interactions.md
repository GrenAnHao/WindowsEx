# macOS 27 `rune` (Rust / GPUI / wgpu) 全组件交互状态机与手势物理总规范 (v2.0)

## 0. 全局底层 5 大共享交互原语（禁止各组件重复造轮子）

在 `rune` UI 核心层统一实现以下 5 个基础状态原语，所有上层控件必须组合调用，严禁退化为静态 `on_click` 布尔翻转：

1. **全局指针捕获与热区进出会话（`PointerSession`）**：
   - `MouseDown(Left)` 命中热区后立即开启窗口级捕获（Pointer Capture），直至 `MouseUp` 或 `WindowLostFocus / Escape`（触发 `Cancel`）。
   - 实时维护 `ArmedInside`（按下且指针仍在控件外扩热区内）与 `ArmedOutside`（按住但指针移出热区）双状态，支持移出暂退高亮、移回恢复高亮、外部松手取消触发。
   - 内置 `DRAG_SLOP_PX = 3.0` 消歧阈值与 `80ms` 滑动窗口速度估算器 `VelocityTracker`（输出平滑 `vx, vy` px/s，用于惯性投掷 Flick 判定）。
2. **动量继承弹簧（`Spring1D` / `Spring2D`）**：
   - 任何时刻外部状态或手势改写 `target` 时，**严禁重置 `value` 或清零 `velocity`**，必须携带当前瞬时速度无缝转向（Zero-Hitch Interruption）。
3. **Apple 渐近橡皮筋阻尼（`rubber_band`）**：
   - 凡拖拽滑块、分段胶囊、滚动视口越过合法边界 `over > 0` 时，统一使用渐近阻尼而非硬截断：`rubber_band(over, limit, coeff) = (over * limit * coeff) / (limit + coeff * over)`（控件级 `limit = 0.09, coeff = 0.25`；滚动视口级 `coeff = 0.55`）。
4. **长按加速连发器（`HoldRepeater`）**：
   - 用于 `Stepper`、滚动条轨道翻页、微调箭头：`MouseDown` 立即触发第 1 次 -> 静止等待 `400ms` 初始延迟 -> 进入一阶匀速连发（每 `90ms` 触发 1 次）-> 按住满 `1500ms` 后进入二阶涡轮连发（每 `35ms` 触发 1 次）；若期间指针滑出按钮进入 `ArmedOutside` 则暂停计数，滑回继续。
5. **瞬态液态光学驱动器（`TransientGlassDriver`）**：
   - 统一维护 `active_spring`（`0.0` 静息实体/微磨砂 <-> `1.0` 激活膨胀全透折射透镜）与局部指针追光坐标 `local_pointer_uv`，实时插值 WGSL 着色器的 `refraction_px`、`frost_mix`、`rim_intensity`、速度拉伸比 `stretch` 与外溢尺寸。

```rust
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub fn rubber_band(over: f32, limit: f32, coeff: f32) -> f32 {
    if over <= 0.0 { 0.0 } else { (over * limit * coeff) / (limit + coeff * over) }
}

/// 80ms 滑动窗口速度追踪器（供 Switch / Slider / Scrollbar / Sheet 投掷惯性共用）
#[derive(Default)]
pub struct VelocityTracker {
    samples: VecDeque<(Instant, [f32; 2])>,
}

impl VelocityTracker {
    pub fn reset(&mut self, p: [f32; 2]) {
        self.samples.clear();
        self.samples.push_back((Instant::now(), p));
    }

    pub fn push(&mut self, p: [f32; 2]) {
        let now = Instant::now();
        self.samples.push_back((now, p));
        while self.samples.len() > 2
            && now.duration_since(self.samples.front().unwrap().0) > Duration::from_millis(80)
        {
            self.samples.pop_front();
        }
    }

    pub fn velocity_px_per_sec(&self) -> [f32; 2] {
        if self.samples.len() < 2 { return [0.0, 0.0]; }
        let (t0, p0) = *self.samples.front().unwrap();
        let (t1, p1) = *self.samples.back().unwrap();
        let dt = t1.duration_since(t0).as_secs_f32();
        if dt < 0.001 { [0.0, 0.0] } else { [(p1[0] - p0[0]) / dt, (p1[1] - p0[1]) / dt] }
    }
}

/// 长按加速连发器（供 Stepper / Scrollbar Track / SpinButton 共用）
pub struct HoldRepeater {
    pressed_at: Option<Instant>,
    last_fire_at: Option<Instant>,
    pub armed_inside: bool,
}

impl HoldRepeater {
    pub fn new() -> Self {
        Self { pressed_at: None, last_fire_at: None, armed_inside: false }
    }

    pub fn start(&mut self) -> bool {
        let now = Instant::now();
        self.pressed_at = Some(now);
        self.last_fire_at = None;
        self.armed_inside = true;
        true // 按下瞬间立即触发首帧动作
    }

    pub fn tick(&mut self) -> bool {
        if !self.armed_inside { return false; }
        let Some(start) = self.pressed_at else { return false };
        let now = Instant::now();
        let held_ms = now.duration_since(start).as_millis();
        if held_ms < 400 { return false; } // 400ms 初始防误触等待期

        let interval_ms = if held_ms >= 1500 { 35 } else { 90 };
        match self.last_fire_at {
            None => { self.last_fire_at = Some(now); true }
            Some(last) if now.duration_since(last).as_millis() >= interval_ms => {
                self.last_fire_at = Some(now);
                true
            }
            _ => false,
        }
    }

    pub fn stop(&mut self) {
        self.pressed_at = None;
        self.last_fire_at = None;
        self.armed_inside = false;
    }
}
```

---

## 1. 连续值、双态与分段拖拽族（`Toggles` / `Sliders and Dials` / `Segmented Controls` / `Steppers`）

### 1.1 `Switch`（点按 + 跟手拖拽 + 惯性投掷液态开关）
* **手势生命周期**：
  - `MouseDown`：`active_spring -> 1.0`（`0.15s` 膨胀为外溢轨道的 `MagnifyLens` 全透液滴，采用 `Lip` 外凸内凹双曲面 `profile_mode = 1u`, `refraction = 1.0`, `frost_mix = 0.20`, `rim_intensity = 0.50`），进度微缩预压至 `0.06` 或 `0.94`。
  - `Dragging`（`|dx| > 3px`）：按相对位移 `start_t + dx / travel_px` 连续跟手，两端施加 `rubber_band(|over|, 0.09, 0.25)`，轨道底色随当前 `t` 在线性空间实时渐变混色，胶囊水平速度拉伸 `scale_x = 1.0 + clamp(|vx| * 0.00018, 0.0, 0.14)`。
  - `MouseUp`：`active_spring -> 0.0` 收拢固化回白色实体胶囊（`body_opacity -> 0.98`）；若未发生拖拽且时长 `< 350ms` 且仍在热区内则直接翻转 `!checked`；否则按惯性投射 `projected_t = pos + (vx / travel_px) * 0.12 >= 0.5` 判定落位，并将归一化速度 `vt` 直接移交给 `0.28s` 回弹弹簧。

### 1.2 `Checkbox` 与 `Radio Group`
* **按压热区逃逸**：`MouseDown` 时控件微缩至 `scale = 0.94` 并加深内阴影；拖拽移出热区进入 `ArmedOutside` 时恢复原尺寸，外部松手取消切换。
* **三态 Checkbox**：完整支持 `Off` / `On` / `Mixed`（横杠 `−` 半选态，点击 `Mixed` 统一流向 `On`）；选中瞬间对勾 SVG 路径以 `140ms` 执行笔划推进生长动画，背景色通过 `SNAPPY_CONTROL` 过渡。
* **Radio 键盘漫游**：同一组内 `Tab` 键仅停靠当前已选中项，使用 `↑ / ↓ / ← / →` 方向键在组内循环移动焦点并同步激活选中。

### 1.3 `Slider`（常规 / 带刻度 `Ticked` / 双向居中 `Center-biased`）与 `Dials`（旋钮）
* **零跳变抓取 vs 轨道飞入**：
  - 命中滑块：记录 `grab_offset_x = pointer_x - thumb_center_x`，原地液化为 `Convex Squircle` 清澈凸透镜（`profile_mode = 0u`, `frost_mix = 0.0` 确保透过中心清晰看清底下刻度线，两侧倒角将蓝色进度条折射出喇叭口扩张，底部刻度圆点产生水滴纵向拉伸）。
  - 命中空白轨道：滑块以 `0.22s` 弹簧飞向点击坐标，若鼠标未松开继续移动则无缝转入连续跟手拖拽。
* **刻度软磁吸（Magnetic Detents）与精细微调**：
  - 带刻度滑块与 `Center-biased` 滑块（中心 `0.0` 锚点向左右双向填充，严禁从左端起填！）在距离刻度/零点 `±3.5px` 区间内进入软势阱吸附（离开势阱时平滑脱开而非生硬跳帧）。
  - 按住 `Option (Alt)` 键拖拽时：**临时关闭所有磁吸**，且将鼠标位移灵敏度衰减为 `0.25x` 供像素级精调；支持聚焦态方向键步进与悬停滚轮微调。
* **`Dials`（圆形旋钮）**：
  - 采用垂直线性拖拽映射（向上拖增加、向下拖减小，默认 `150px` 对应满量程）+ `Shift` 键 `0.2x` 精调；严格锁死起止物理止挡角（如 `-135° .. +135°`），**严禁跨底部死区发生 `0% <-> 100%` 极角跳变**，触及极值继续拉拽时指针施加 `±6°` 橡皮筋阻尼。

### 1.4 `Segmented Control`（共享漫游胶囊 + 按住擦拭 + 分割线自动消隐）
* **唯一漫游指示器**：禁止为每个分段画独立背景框！维护唯一共享胶囊（`indicator_x_spring`, `indicator_w_spring`）。
* **分割线消隐铁律**：第 `i` 与 `i+1` 项之间的竖向分割线，当 `i` 或 `i+1` 处于 **选中态、正在滑过态或 Hover 态** 时，分割线必须在 `120ms` 内淡出至 `opacity = 0.0`。
* **双交互模式**：
  - 点击其他分段：共享胶囊保持实体质感平滑滑行至目标分段并自适应其宽度。
  - **按住当前胶囊擦拭（Press & Scrub）**：在已选胶囊上按住不放 -> `active_spring -> 1.0` 膨胀浮起化为全透 Liquid Glass 透镜 -> 直接左右拖动透镜实时折射底下各分段标签文字（两端越界带橡皮筋阻尼） -> 松手时吸附落入重叠面积最大的分段并收拢回实体白胶囊。

### 1.5 `Stepper`（上下胶囊步进器）
* **上下独立半区 + 双手势**：上半区 `+` 与下半区 `−` 独立命中加深；接入 `HoldRepeater` 实现“点按单步 -> 400ms 等待 -> 90ms 连发 -> 35ms 涡轮加速”；同时支持**按住任意半区直接上下垂直拖拽擦拭数值（每 `8px` 垂直位移步进 1 个 `step`）**。

---

## 2. 按钮、菜单与浮层体系（`Buttons` / `Menus` / `Pop-Up` / `Combo Boxes` / `Popovers` / `Tooltips`）

### 2.1 `Buttons`（Push / Primary / Toggle / Disclosure / Glass）
* **指针追光与微缩**：`Glass` 与高亮按钮悬停时读取局部鼠标位置驱动边缘菲涅尔反光偏移；`ArmedInside` 按压态缩放至 `0.97` 并叠加按压暗化层，`ArmedOutside` 恢复为 `1.0`。
* **全局快捷键绑定**：当前活动窗口（Key Window）或顶层 Dialog 内的 Primary 默认蓝钮自动响应 `Enter / Return`（触发时同步播放 `90ms` 视觉按下回弹动画），Cancel 按钮响应 `Escape`。

### 2.2 `Menus`、`Pop-Up Buttons` 与 `Pull-Down Buttons`（macOS 核心手感红线）
* **双模触发（Dual-Mode Trigger）**：
  - **短按常驻模式**：`MouseDown` 立即弹出菜单（注意：macOS 原生菜单在**按下瞬间**即弹出，不等 `MouseUp`！）；若用户在 `< 200ms` 内原位松开鼠标，菜单保持常驻展开，等待后续悬停与第二次点击。
  - **单笔划按住拖选模式（Press-Drag-Release）**：`MouseDown` 弹出菜单后不松手，直接拖入目标菜单项（总展开时长 `>= 200ms`）后松开 `MouseUp`，立即触发该项并收起菜单；若拖到菜单外部空白处松手则安全取消收起。
* **`Pop-Up` 原位对齐铁律**：
  - **`Pop-Up Button`（单选值按钮）**：弹出浮层必须上下偏移，使浮层内**当前带 `✓` 的已选中菜单项与底下按钮的文字基线及左右内边距 1:1 原位重叠**（若靠近屏幕上下边缘空间不足，则自动夹紧并显示顶/底溢出滚屏小箭头）。
  - **`Pull-Down Button`（动作菜单）与 `Context Menu`**：始终沿触发锚点底边或鼠标点击坐标向下/向右展开。
* **60ms 选中闪烁确认（Selection Blink）**：命中有效菜单项时严禁直接销毁窗口！高亮行胶囊必须执行一次快速确认闪烁（熄灭 `35ms` -> 点亮 `45ms` -> 整个菜单浮层 `120ms` 淡出），让用户明确感知选中生效。
* **级联子菜单斜向安全三角区（Safe Triangle）**：当子菜单已展开，若鼠标速度向量指向子菜单矩形的上下顶点构成的三角形包络区内，给予 `180ms` 悬停保护锁，途经其他父级行时不切换子菜单；支持键盘方向键导航与连续敲字母前缀定位（Type-ahead）。

### 2.3 `Combo Boxes`（可编辑下拉组合框）
* 左侧编辑区遵循完整 `Text Field` 交互，键入字符时自动内联高亮补全匹配项或过滤下拉列表；点击右侧内嵌箭头胶囊展开列表但焦点保留在输入框，`↑ / ↓` 键上下切换候选行，`Enter` 采纳并收起。

### 2.4 `Popovers` 与 `Tooltips`
* **`Popover`**：以尖角顶点（Arrow Tip）为缩放原点，通过 `SNAPPY_CONTROL` 弹簧从 `scale = 0.88, opacity = 0.0` 展开；支持 `Transient` 模式（点击外部自动淡出收起）与 `Escape` 键关闭。
* **`Tooltip` 预热共享池（Warm-up Pool）**：全局维护单例状态机——首次悬停静止满 `650ms` 淡入显示；一旦处于“已预热态”，离开当前控件 `400ms` 内移入任何相邻带提示控件时 **零延迟（`0ms`）瞬时切换提示框**，彻底静止移开超过 `400ms` 后重置回冷启动。

---

## 3. 文本输入、搜索与拾取器（`Text Fields` / `Search Fields` / `Color Wells` / `Date Pickers`）

### 3.1 `Text Fields`（单行 / 多行 / 安全密码框 / Token Field）
* **Focus Ring 外扩收紧动效**：获焦瞬间，外围系统强调色光环从外扩 `spread = 6.5px, opacity = 0.0` 以 `160ms` 向内收紧锁定至 `spread = 3.0px, opacity = 0.50`；失焦时 `120ms` 淡出。
* **编辑与选区物理**：
  - 光标闪烁周期 `1000ms`（键入或移动光标期间强制常亮不闪，停顿 `500ms` 后恢复闪烁）。
  - 单击定位、双击按词边界选词、三击选整行；按住拖拽选区移出输入框左右边界时，按越界距离正比速度自动平滑横向滚动文本视口。
  - 完整接入 IME 组合态（Preedit 下划线渲染与候选框坐标上报）及独立 `Undo / Redo` 历史栈。

### 3.2 `Search Fields`
* **动态图标过渡與双段 `Escape`**：居中占位样式在获焦瞬间，放大镜图标与占位文字平滑滑向左侧起点；内容非空时右侧 `⊗` 清除按钮以弹簧缩放显现（点击清空内容但**保持输入框焦点不丢失**）；按第 1 次 `Escape` 清空文本，内容已空时再按 `Escape` 释放焦点。

### 3.3 `Date Pickers` 与 `Color Wells`
* **分段数字步进编辑（Stepper Date Field）**：点击 `YYYY / MM / DD / HH : mm` 中任意一段独立高亮圆角底块，支持直接敲数字（输满位数自动跳至右侧下一段）、`↑ / ↓` 方向键或鼠标滚轮循环加减；图形日历模式支持月份左右滑动弹簧切换。
* **`Color Well`**：左侧色块点击激活常驻拾色器面板（按钮保持凹陷锁定高亮态直至拾色器关闭），部分复合样式右侧下拉箭头独立弹出预设调色盘 Popover。

---

## 4. 滚动视口、列表表格与进度（`Scrollbar` / `Lists and Tables` / `Tab Views` / `Progress`）

### 4.1 `Scrollbar`（macOS 原生 Overlay 悬浮自适应滚动条）
* **三态形态机**：
  - `Hidden`：无滚动且指针不在边缘超过 `750ms`，`opacity -> 0.0` 完全隐身，零空间占用。
  - `OverlayThin`：视口发生滚动时立即显现（`100ms` 淡入），仅绘制 `6pt` 宽半透明圆角滑块，无轨道背景槽。
  - `HoverExpanded`：当鼠标移入距离容器右/底边缘 `14pt` 热区时，滑块通过 `0.18s` 弹簧**横向增肥扩展至 `10pt`**，同时背后淡入半透明磨砂轨道槽与顶底边线，方便鼠标精准抓取拖拽。
* **越界橡皮筋压缩（Overscroll Thumb Squish）**：当滚轮/触控板把内容拉出顶部或底部边界进入橡皮筋越界区（`overscroll_px`）时，滚动条滑块贴死尽头且**视觉长度按比例压缩变短** `visual_len = (base_len - overscroll_px * 0.6).max(thumb_width * 2.0)`，松手随视口弹簧同步舒展复原。
* **轨道点击语义**：默认点击空白轨道按页步进（接入 `HoldRepeater`），`Option + Click` 直接将视口中心瞬移对齐到点击比例处并立即允许跟手拖拽。

### 4.2 `Lists and Tables` / `Outline Views`
* **多选与键盘巡航**：单击单选、`Cmd + Click` 翻转单行选中态、`Shift + Click` 锚点区间连选、`↑ / ↓` 切换行并自动将焦点行平滑滚入可见区（Scroll Into View）。
* **大纲折叠与吸顶模糊**：树形列表左侧折叠箭头（Disclosure Triangle）点击时执行 `0° <-> 90°` 弹簧旋转（`0.22s`），子层级容器高度同步做裁剪展开；表格滚过吸顶表头（Sticky Header）底边时，表头自动激活底层内容实时模糊穿透。
* **列宽拖拽与重排**：表头分割线支持拖拽调整列宽（受 `minW / maxW` 约束），双击分割线自适应列内容最大宽度。

### 4.3 `Tab Views` 与 `Progress Indicators`
* 顶部胶囊型 `Tab View` 复用 `Segmented Control` 的共享滑动指示器逻辑；`Determinate Progress` 进度条在外部输入跳跃式数值（如 `20% -> 45%`）时，内部填充条采用 `0.25s` 临界阻尼弹簧平滑追赶，消除生硬跳帧。

---

## 5. 窗口壳、工具栏、侧边栏与模态层（`Windows` / `Toolbars` / `Sidebars` / `Sheets` / `Alerts`）

### 5.1 `Windows` 与左上角红黄绿交通灯（Traffic Lights 绝对红线）
* **三灯联动热区（Group Hover）**：红（关闭 `×`）、黄（最小化 `−`）、绿（全屏/缩放 `⤢`）三颗 `12pt` 圆钮共享同一个外包矩形热区。**只要鼠标踏入该组合热区任意一点，三颗圆钮内部的符号图标必须同一帧同步显现**，移出组合热区同步隐去；按住某颗时仅该颗颜色加深，移出单颗进入 `ArmedOutside` 时取消按压加深但只要仍在三灯组内则三枚符号继续保持显示；按住 `Option` 键时绿灯内部图标实时由双箭头切换为 `+` 号。
* **主从窗口材质降级（Key vs Inactive Demotion）**：窗口失去活跃焦点时，三颗交通灯同步褪色为无彩浅灰圆点，标题文字与 Toolbar 图标降低不透明度，且窗口底层 `Materials` 毛玻璃从实时高饱和背景折射平滑过渡为低功耗静态中性磨砂底色。

### 5.2 `Sidebars`、`Split Views` 与 `Toolbars`
* **悬浮玻璃侧边栏（Floating Liquid Glass Sidebar）**：侧边栏以圆角内嵌卡片形态悬浮于主内容画布上方，主内容背景必须向左延伸垫在侧边栏底下，使滚动或切换内容时侧边栏边缘呈现真实的实时色彩折射穿透。
* **分栏磁吸折叠（Snap-to-Collapse）**：拖拽 `Split View` 分隔条缩小侧边栏至 `minWidth` 后，若继续向窗口边缘拖过折叠阈值（`minWidth * 0.55`），侧边栏触发弹簧整块收起隐藏；点击 Toolbar 左上角 Sidebar 切换按钮时以 `DEFAULT_SYSTEM`（`0.45s`）弹簧平滑推拉复原。
* **Toolbar 溢出收纳**：窗口缩窄导致工具栏放不下全部控件时，尾部项按优先级依次收折进右侧自动浮现的 `»` 溢出下拉菜单中。

### 5.3 `Sheets` 与 `Alerts` / `Dialogs`
* **父窗附着模态 `Sheet`**：弹出时父窗口内容垫入微暗遮罩，Sheet 卡片从 `scale = 0.94, translate_y = -12px, opacity = 0` 弹簧落位；若在 Sheet 之上再弹二级 Sheet，一级 Sheet 自动向后微缩至 `scale = 0.96` 退入景深层。
* **模态阻断反馈**：当模态 `Alert / Dialog` 处于激活态，用户点击弹窗外部被锁定的父窗口区域时，禁止静默无反应——弹窗可执行一次微妙的水平高刚度阻尼轻颤（振幅 `4px`，耗时 `180ms`）提示模态阻塞。

---

## 6. 组件交付强制自检清单（Definition of Done）

每一个 `rune` 组件在标记完成前，Agent 必须在组件开发测试台（Widget Testbench）中逐项跑通以下 6 条验收断言：
1. **无跳变连续性**：任意动画或拖拽进行到一半时反向点击/打断，位置、缩放与透明度曲线连续一阶可导，零瞬移跳帧。
2. **越界捕获稳定性**：按住控件后将鼠标大幅甩出控件乃至窗口边缘再拖回，依然丝滑跟手，外部松手正确结算或取消。
3. **瞬态光学耦合**：静息态与按压/拖拽激活态之间的折射强度（`refraction_px`）、磨砂度（`frost_mix`）和外溢尺寸严格随 `active_spring` 连续插值，父容器无错误裁剪（`clipsContent == false`）。
4. **键盘与滚轮完备性**：`Tab` 焦点环动画、`Space / Enter / Escape`、方向键漫游及悬停滚轮行为完全对齐 macOS 原生控件。
5. **明暗与失焦双态**：切换 Light / Dark 变量模式及切换窗口 Active / Inactive 状态时，所有语义颜色与材质层级即时响应，零硬编码残留。
6. **零空转 GPU 开销**：当所有弹簧收敛静止（`!is_animating()`）且无指针移动时，组件自动停止请求下一帧重绘（零空闲 CPU/GPU 占用）。