---
name: macos27-rune-spec
description: macOS 27 (Liquid Glass) -> rune (Rust / GPUI / wgpu) 1:1 像素级与物理级还原工程规范。凡涉及 Figma 设计稿提取、macOS 控件开发、WGSL 毛玻璃/折射着色器编写、Spring 弹簧动效实现及视觉验收时必须加载并严格执行。
---

# macOS 27 -> `rune` 工程提取与光学还原规范

## 1. 数据提取与 `figma-native` MCP 调用护栏
统一使用本地 `figma-native`（`http://127.0.0.1:7620/mcp`），严禁使用丢特效的光栅工具或直接将静态 PNG 贴图编入运行时 UI：
- **禁止孤立导出透明玻璃层**：Liquid Glass 依赖底层像素折射。导出视觉基准必须选中包含背景板与底部轨道的父级合成容器（如 `Light Examples` / `Dark Examples`），严禁单导 `Thumb` / `Knob`。
- **分辨率分级与导出配额**：先查 `width`/`height`：`max(w, h) <= 1200` 用 `scale: 4, format: "PNG"`；`1200 < max <= 2500` 用 `scale: 2`；`> 2500` 必须拆分子框导出；单次 `batch_export_assets` `items <= 6`；光标/图标/矢量符号一律 `format: "SVG"`。
- **P3 色彩与 SF Symbols**：所有颜色走语义 Token 并正确转换 sRGB/P3 线性空间；私有区字符优先导出 SVG 或绑定 `SF Pro`，严禁乱码丢弃。

## 2. 光学几何、折射方向与溢出裁剪纪律
- **超椭圆与内描边对齐**：带平滑圆角的控件保持连续超椭圆曲线，胶囊仅在全圆端帽时退化为圆弧；`INSIDE` 描边必须完全向内绘制，不得外扩污染盒模型宽高。
- **零 Scissor 溢出透镜**：`ABSOLUTE` 定位的激活态透镜（Switch `MagnifyLens`、Slider 大滑块）与窗口多层阴影外缘不得被父轨道盒 `clipsContent` 裁切。
- **折射符号铁律（防反相）**：SDF 外法线指向形状外部，凸透镜背景采样必须**逆着外法线向内偏移**，使轨道边缘呈现向外张开的喇叭口扩张与刻度水滴拉伸，而非向内坍缩。
- **双透镜型面语义**：常规玻璃控件/Popover 采用中心清澈、边缘聚焦渐弯的 Convex Squircle；Switch 按压态 `MagnifyLens` 采用外圈放大、内环微凹收缩的 Lip Bezel 液滴张力环。

## 3. 瞬态液化交互与 1:1 验收基准
- **连续瞬态激活**：禁止将 Switch/Slider 滑块做成死板静态玻璃块。静息态保持高雾度实感胶囊；按下沿 `Interactive` 曲线外溢液化并开启强折射；拖拽结合瞬时速度产生面积守恒拉伸；中途反向/打断必须保留当前动量无缝转向，禁止位置或速度归零重置。
- **关键控件 1:1 视觉自检**：Switch 静息为横向圆角胶囊（非正圆）；双向居中 Slider 从轨道正中心向两侧填蓝，绝不从最左端起填；`Materials`/`Menus`/`Popovers` 严禁简化为单层平灰半透色块；交互路径按五阶段指针捕获状态机与橡皮筋越界阻尼实现，不做僵硬的 `on_click` 二段瞬跳。
