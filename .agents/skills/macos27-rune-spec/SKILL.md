---
name: macos27-rune-spec
description: macOS 27 (Liquid Glass) -> rune (Rust / GPUI / wgpu) 1:1 像素级与物理级还原工程规范。凡涉及 Figma 设计稿提取、macOS 控件开发、WGSL 毛玻璃/折射着色器编写、Spring 弹簧动效实现及视觉验收时必须加载并严格执行。
---

# macOS 27 -> `rune` (Rust / GPUI / wgpu) 1:1 还原工程总规范

## 1. 数据提取与 `figma-native` MCP 调用铁律

### 1.1 唯一数据源与工具路由
严禁调用受配额限制的云端 `figma` MCP 或丢失私有光学特效的第三方光栅化工具，统一使用本地 `figma-native`（`[http://127.0.0.1:7620/mcp](http://127.0.0.1:7620/mcp)`，共 12 个工具）：

| 目标任务 | 必用工具 | 核心提取字段与用途 |
| :--- | :--- | :--- |
| **全局 Token 与复合样式** | `get_variables`、`get_styles` | 提取 Light / Dark / High Contrast 多模式颜色数值、别名链路、`Window Shadow` 多层投影与 Typography 字号行高矩阵 |
| **组件定位与母版穿透** | `list_pages`、`get_page_frames`、`search_design_system` | 检索 30+ 组件页及 `_Kit` 页内的 `COMPONENT_SET` 变体定义 |
| **无损几何与布局检视** | `inspect_node`、`get_selection` | 提取精确浮点尺寸、`layout` / `childLayout`、`cornerSmoothing`、`strokeAlign`、`resolvedVariables` 及 `text.sfSymbols` |
| **光学材质与弹簧曲线** | `inspect_shaders_and_glass`、`get_motion_context` | 提取原生 `GLASS` 折射/色散/磨砂参数、图层混合模式及 `SPRING` 刚度/阻尼/质量数组 |
| **原厂视觉与矢量落盘** | `export_asset`、`batch_export_assets` | 串行导出 WebGPU 原厂合成态 PNG（视觉 Ground Truth）与无损 SVG（光标与矢量符号） |
| **长尾批量只读查询** | `eval_figma_script` | 执行自定义异步 Plugin API 查询（严禁在未授权时修改或删除画布节点） |

### 1.2 截图合成态与防崩尺寸护栏
1. **禁止孤立导出透明玻璃层**：Liquid Glass 依赖底层像素计算折射偏移。导出 PNG 视觉基准时，**必须导出包含背景板与底部轨道的父级容器（如 `Light Examples` / `Dark Examples` 或完整带底色实例框）**，严禁单独导出孤立的 `Thumb` / `Knob` 子节点。
2. **分辨率分级护栏（调用导出前必检 `width` 与 `height`）**：
   - `max(width, height) <= 1200`：`scale: 4, format: "PNG"`（捕捉 `0.5pt` 亚像素内高光与色散边缘）。
   - `1200 < max(width, height) <= 2500`：`scale: 2, format: "PNG"`。
   - `max(width, height) > 2500`：**禁止整框导出**，必须先用 `inspect_node` 下钻拆分出内部示例子框再分批导出。
   - 单次 `batch_export_assets` 的 `items` 数组长度严格 `<= 6`；所有光标、图标、勾选路径强制使用 `format: "SVG"`，禁止将静态 PNG 位图作为运行时 UI 贴图编入 `rune`。

---

## 2. 几何、弹性布局与 Token 映射规范 (`Figma -> rune`)

1. **连续曲率超椭圆（Squircle）**：
   - 当节点 `cornerSmoothing > 0`（Apple 标准值为 `0.6`）时，禁止退化为普通圆弧 `border_radius`。在 `wgpu` SDF 中使用超椭圆 $L_p$ 范数（$p = 2.0 + \text{smoothing} \times 3.5$，即 `0.6` 对应 $p \approx 4.1$）；全圆胶囊（`cornerRadius >= min(w, h) / 2`）保持 $p = 2.0$ 半圆端帽。
2. **盒模型伸缩与外溢定位**：
   - `childLayout.sizingH / sizingV`：`FIXED` -> 固定像素尺寸；`HUG` -> 包裹子内容自适应；`FILL` -> 弹性撑满主/交叉轴剩余空间。
   - `childLayout.positioning == "ABSOLUTE"` + 父级 `clipsContent == false`：用于外溢覆盖轨道的激活态玻璃透镜（如 Switch `MagnifyLens`、Slider 大号滑块）及多层窗口大阴影，渲染管线**严禁在控件轨道盒边界做 Scissor 裁剪**。
3. **内外描边对齐（`strokeAlign`）**：
   - Figma 中绝大多数玻璃与按钮边框为 `INSIDE`（内描边，`0.5pt` 或 `1pt`）。在 SDF 着色器中必须向内偏移绘制区间 `$d \in [-stroke\_width, 0.0]$`，不得居中扩展污染外部宽高。
4. **色彩空间与语义变量**：
   - 严禁硬编码 Hex 色值；所有控件颜色必须绑定 `variables.json` 中的语义 Token，自动响应 Light / Dark 模式切换。Figma 原厂色彩基于 Display P3 的高亮色在进入 `wgpu` 线性渲染管线时需完成正确的 sRGB / P3 线性化转换。
5. **SF Symbols 私有区字符**：
   - 遇到 `text.sfSymbols` 非空（码点位于 `U+E000..U+F8FF` 或 `U+F0000+`）时，优先通过 `export_asset(format: "SVG")` 提取对应图标轮廓路径，或显式绑定系统 `SF Pro` 字体对应字重，禁止当成乱码丢弃。

---

## 3. Liquid Glass 实时光学与 `wgpu` WGSL 着色器规范

Liquid Glass **不是均匀高斯模糊**，而是基于有向距离场（SDF）表面高度场的**物理透镜折射 + 色散 + 边缘分级磨砂 + 菲涅尔内高光**管线。

### 3.1 两种核心透镜曲面（Bezel Heightfield）
设像素到控件边界的内部归一化距离为 $u = \text{clamp}\left(\frac{-d}{\text{bevel\_width}}, 0.0, 1.0\right)$（外边缘 $u=0$，平坦中心 $u=1$）：
* **Convex Squircle（凸超椭圆透镜 — 用于 Slider 滑块、常规玻璃按钮、Popover）**：
  边缘斜率单调递减至中心归零，$z(u) = \left(1.0 - (1.0 - u)^4\right)^{0.25}$。中心区域清澈通透，倒角边缘产生强烈的背景向内采样偏移（视觉上令穿过边缘的进度条呈**向外张开的喇叭口/鱼眼扩张**，令贴近底边的刻度圆点呈**纵向水滴拉伸**）。
* **Lip Bezel（外凸内凹唇形透镜 — 用于 Switch 按下态 `MagnifyLens`）**：
  外圈（$u \in [0, 0.45]$）凸起放大边缘，内圈过渡带（$u \in (0.45, 1.0]$）微凹轻微收缩中心，形成真实液滴的表面张力环：$s(u) = (1.0 - u)^2 \cdot (1.0 - 1.6 \cdot u)$。

### 3.2 折射符号约定与 WGSL 标准参考实现
> **光学符号铁律（防反相 Bug）**：设 SDF 梯度 $\vec{n} = \nabla d$ 指向形状**外部**。视线垂直入射凸透镜时，折射光线向透镜内部偏折，因此背景纹理采样坐标必须**逆着外法线向内偏移**（`uv_sample = uv - normal_uv * offset`），才能将中心轨道像素拉向边缘形成正确的放大扩张！

```wgsl
struct GlassUniforms {
    rect_center: vec2<f32>,
    half_size: vec2<f32>,
    viewport_size: vec2<f32>,
    corner_radius: f32,
    squircle_power: f32,     // 2.0 (正圆胶囊) ~ 4.1 (60% cornerSmoothing)
    bevel_width: f32,        // 倒角折射带宽度 (px)，如 6.0 ~ 14.0
    refraction_px: f32,      // 最大折射像素偏移量，如 8.0 ~ 18.0
    dispersion: f32,         // RGB 色散系数，如 0.06 ~ 0.14
    frost_mix: f32,          // 边缘磨砂模糊混合度 (0.0 全透 ~ 1.0 重雾)
    profile_mode: u32,       // 0u = Convex Squircle, 1u = Lip Bezel
    rim_intensity: f32,      // 内壁清漆镜面高光强度 (Plus Lighter)
};

fn sd_squircle(p: vec2<f32>, b: vec2<f32>, r: f32, k: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    let m = max(q, vec2<f32>(0.0));
    let outside = pow(pow(m.x, k) + pow(m.y, k), 1.0 / k);
    return outside + min(max(q.x, q.y), 0.0) - r;
}

fn eval_slope(u: f32, mode: u32) -> f32 {
    if (mode == 1u) {
        // Lip Bezel: 外凸放大 + 内环微凹回缩
        let t = 1.0 - u;
        return t * t * (1.0 - 1.6 * u);
    }
    // Convex Squircle: 边缘陡峭、中心平坦清澈
    return pow(1.0 - u, 2.4);
}

fn sample_liquid_glass(
    frag_pos: vec2<f32>,
    u: GlassUniforms,
    sharp_backdrop: texture_2d<f32>,
    blurred_backdrop: texture_2d<f32>,
    samp: sampler,
) -> vec4<f32> {
    let p = frag_pos - u.rect_center;
    let d = sd_squircle(p, u.half_size, u.corner_radius, u.squircle_power);
    let aa = fwidth(d);
    let alpha = 1.0 - smoothstep(-aa, aa, d);
    if (alpha <= 0.001) { return vec4<f32>(0.0); }

    // 数值梯度求单位外法线
    let eps = 0.5;
    let nx = sd_squircle(p + vec2<f32>(eps, 0.0), u.half_size, u.corner_radius, u.squircle_power)
           - sd_squircle(p - vec2<f32>(eps, 0.0), u.half_size, u.corner_radius, u.squircle_power);
    let ny = sd_squircle(p + vec2<f32>(0.0, eps), u.half_size, u.corner_radius, u.squircle_power)
           - sd_squircle(p - vec2<f32>(0.0, eps), u.half_size, u.corner_radius, u.squircle_power);
    let normal_out = normalize(vec2<f32>(nx, ny) + vec2<f32>(1e-5));

    // 高度场斜率与向内折射 UV 位移（含 RGB 三通道色散）
    let edge_u = clamp(-d / max(u.bevel_width, 1.0), 0.0, 1.0);
    let slope = eval_slope(edge_u, u.profile_mode);
    let base_uv = frag_pos / u.viewport_size;
    let shift_uv = (normal_out * slope * u.refraction_px) / u.viewport_size;

    let uv_r = base_uv - shift_uv * (1.0 - u.dispersion);
    let uv_g = base_uv - shift_uv;
    let uv_b = base_uv - shift_uv * (1.0 + u.dispersion);

    let sharp = vec3<f32>(
        textureSampleLevel(sharp_backdrop, samp, uv_r, 0.0).r,
        textureSampleLevel(sharp_backdrop, samp, uv_g, 0.0).g,
        textureSampleLevel(sharp_backdrop, samp, uv_b, 0.0).b,
    );
    let blurred = textureSampleLevel(blurred_backdrop, samp, uv_g, 0.0).rgb;

    // 中心清澈，仅在倒角边缘混合轻度模糊
    let frost_weight = clamp(u.frost_mix * (0.25 + 0.75 * abs(slope)), 0.0, 1.0);
    var color = mix(sharp, blurred, frost_weight);

    // 内壁上下清漆镜面高光带 (Plus Lighter 线性减淡叠加)
    let top_light = pow(max(-normal_out.y, 0.0), 3.0) * pow(1.0 - edge_u, 2.5);
    let bot_rim   = pow(max( normal_out.y, 0.0), 5.0) * pow(1.0 - edge_u, 4.0) * 0.55;
    color += vec3<f32>(top_light + bot_rim) * u.rim_intensity;

    // 0.5pt 抗锯齿内描边 (strokeAlign = INSIDE)
    let inner_stroke = smoothstep(-1.0 - aa, -1.0 + aa, d) * (1.0 - smoothstep(-aa, aa, d));
    color += vec3<f32>(0.22) * inner_stroke;

    return vec4<f32>(color, alpha);
}
```

---

## 4. 动态交互状态机与 Apple Spring 物理动效规范

### 4.1 瞬态液态激活（Transient Activation）生命周期
严禁将 Switch 或 Slider 滑块做成死板的常驻静态玻璃贴图，必须实现以下三阶段连续物理插值：
1. **Rest（静息态）**：滑块为不透明/微磨砂白色实体胶囊（`frost_mix` 高、`refraction_px = 0`、标准尺寸与柔和底投影）。
2. **Press / Drag（激活液化态）**：指针按下瞬间，滑块通过 `INTERACTIVE` 弹簧在 ~120ms 内**膨胀放大并外溢轨道**（Switch 切换为 `MagnifyLens` 大号全透胶囊），同时透明度打开、折射强度拉满、底投影随抬升高度扩散。
3. **Drag Velocity Stretch（速度耦合形变）**：拖拽过程中根据水平瞬时速度 $v_x$ 对胶囊施加弹性宽高比拉伸（`scale_x = 1.0 + clamp(|v_x| * 0.00018, 0.0, 0.14)`，`scale_y = 1.0 / sqrt(scale_x)` 保持面积守恒）。
4. **Release（松手归位态）**：松手时继承当前拖拽速度平滑回弹落位，折射收拢恢复静息实体质感；若点击中途被打断或反向拖拽，**严禁重置归零进度，必须保留当前瞬时位置与速度（Velocity Inheritance）无缝转向**。

### 4.2 二阶阻尼弹簧求解器与标准物理锚点
在 `rune` 中优先使用 `get_motion_context` 提取的原厂 `[stiffness, damping, mass]`；若组件未标注原型连线，严格采用以下 Apple SwiftUI 换算物理常数（换算公式：$\omega_n = \frac{2\pi}{\text{response}}$，$k = m\omega_n^2$，$c = 2 \cdot \text{dampingFraction} \cdot m \omega_n$，$m = 1.0$）：

| 预设档位 | 适用交互场景 | `response` | `dampingFraction` | 刚度 `stiffness (k)` | 阻尼 `damping (c)` |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **`INTERACTIVE`** | 按压瞬间透镜膨胀、拖拽跟手、速度拉伸恢复 | `0.15s` | `0.860` | `1754.6` | `72.05` |
| **`SNAPPY_CONTROL`** | Switch 拨动落位、Segmented 滑块切换、Popover 弹出 | `0.28s` | `0.840` | `503.7` | `37.70` |
| **`DEFAULT_SYSTEM`** | 窗口/Sheet 展开、Sidebar 收起等大面积视图过渡 | `0.55s` | `0.825` | `130.5` | `18.85` |

```rust
#[derive(Clone, Copy, Debug)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl Spring1D {
    pub fn from_apple(initial: f32, response: f32, damping_fraction: f32) -> Self {
        let omega = std::f32::consts::TAU / response.max(0.01);
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: omega * omega,
            damping: 2.0 * damping_fraction * omega,
            mass: 1.0,
        }
    }

    /// 支持中途任意时刻改写 target 并完整保留当前动量（零顿挫打断）
    pub fn step(&mut self, dt: f32) -> f32 {
        let dt = dt.min(1.0 / 30.0); // 防止帧率抖动发散，超长帧拆分子步
        let substeps = 2;
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let force = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += (force / self.mass) * h;
            self.value += self.velocity * h;
        }
        if (self.value - self.target).abs() < 0.0005 && self.velocity.abs() < 0.005 {
            self.value = self.target;
            self.velocity = 0.0;
        }
        self.value
    }
}
```

---

## 5. 核心控件验收红线与在线动态基准站

### 5.1 必查控件 1:1 红线
* **`Toggles - Switches`**：静息滑块本体为**横向圆角胶囊（非正圆）**；Pressed 态切换为 `MagnifyLens`（`Lip Bezel` 折射曲率），上下外溢覆盖轨道边界。
* **`Sliders`（含 `Slider - Center-biased`）**：双向居中滑块的轨道起始锚点位于轨道正中心（向左右双向填充系统强调蓝，严禁误画成从最左端起填）；滑块左/右玻璃倒角必须对底层蓝色进度条产生喇叭口折射扩张，对底部刻度圆点产生水滴纵向拉伸。
* **`Pointers`（21 枚系统光标）**：100% 采用原厂提取的 SVG 矢量轮廓 + 精确热点偏移（Hotspot）与原生阴影参数，高 DPI 缩放零锯齿。
* **`Materials` / `Menus` / `Popovers`**：严格复刻 `Background Blur` + 多层 `Plus Lighter` / `Plus Darker` / `Overlay` 穿透混合栈，禁止简化为单层半透明灰白底色。

### 5.2 动态光学与手感基准站（供 `/browser` 工具或人工慢放核验）
当静态切片不足以判断拖拽动态形变时，对照以下 Web 实时光学基准（可在浏览器 DevTools `Animations` 面板调至 `10% ~ 25%` 慢放逐帧核对）：
1. **Lip Bezel 与 Convex Squircle 物理折射基准**：`[https://kube.io/blog/liquid-glass-css-svg/](https://kube.io/blog/liquid-glass-css-svg/)` 与 `[https://winaviation.github.io/liquid-glass-demo/](https://winaviation.github.io/liquid-glass-demo/)`（直接交互核对 Switch `MagnifyLens` 双曲面折射与 Slider 边缘弯曲）。
2. **WebGL 实时色散与高光参数沙盒**：`[https://liquidglass.archisvaze.com](https://liquidglass.archisvaze.com)`（核对 IOR、倒角宽度与菲涅尔内高光衰减）。
3. **Spring 阻尼过冲手感调参台**：`[https://www.exodeui.com/tools/spring-animation-generator/](https://www.exodeui.com/tools/spring-animation-generator/)`。

## 6. 强制交互行为伴随规范
凡编写或重构任何可交互控件（Switch、Slider、SegmentedControl、Button、Menu、Scrollbar），**必须同步读取同目录下的 interactions.md**，严格按其中的五阶段指针捕获状态机、橡皮筋越界阻尼、惯性速度投射与光学连续插值表实现，严禁写成静态 on_click 二段式切换。
