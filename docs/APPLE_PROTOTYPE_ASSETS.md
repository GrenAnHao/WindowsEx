# Apple macOS Tahoe / macOS 27 官方原型素材与参照清单

> **定位：** 本清单固化 `rune-mac-shell` 后续 UI 设计、材质调参、动效对标与图标制作所需的全部 **Apple 官方参照源**（均为 `developer.apple.com` / `apple.com` 或 Apple 官方 Figma/Sketch 社区账号发布），在 Windows 环境即可直接查阅、量取参数与逐帧对标。
> - 量化工程落地规范与新组件准入清单：[`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md)
> - 尺寸/同心圆角/物理弹簧/四层红线基线：[`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md)
> - 全局规则与文档导航：[`AGENTS.md`](../AGENTS.md)

---

## 1. 核心必看三件套（覆盖 90% 设计决策）

| # | 资源 | 官方链接 | 用途（对应 `rune-mac-shell`） |
|---|---|---|---|
| 1 | **HIG · Materials** | https://developer.apple.com/design/human-interface-guidelines/materials | Liquid Glass 定义、Clear / Regular 材质层级、适用场景与无障碍降级规则 |
| 2 | **HIG · Motion** | https://developer.apple.com/design/human-interface-guidelines/motion | 动效设计原则：目的性、弹性阻尼、时长档位与 `Reduce Motion` 收敛边界 |
| 3 | **WWDC25 · Meet Liquid Glass (219)** | https://developer.apple.com/videos/play/wwdc2025/219/ | 60fps 官方真机录屏，逐帧核对玻璃边缘折射、背景亮度自适应与滚动边缘效果（Scroll Edge Effect） |

---

## 2. Apple Human Interface Guidelines（HIG，免费网页）

| 专题页 | 官方链接 | `rune-mac-shell` 查阅时机 |
|---|---|---|
| **Materials（材质 · 含 Liquid Glass）** | https://developer.apple.com/design/human-interface-guidelines/materials | 新增浮层、面板、HUD 或调整磨砂/高光参数时 |
| **Motion（动效）** | https://developer.apple.com/design/human-interface-guidelines/motion | 新增过渡动画、弹簧参数或校验 `Reduce Motion` 行为时 |
| **Color / Dark Mode / Typography** | https://developer.apple.com/design/human-interface-guidelines/color | 校准浅/深色主题墨色、饱和度增益与壁纸自适应对比度时 |
| **Accessibility（无障碍）** | https://developer.apple.com/design/human-interface-guidelines/accessibility | 核对 `Reduce Transparency`、`Reduce Motion`、高对比度与 WCAG AA 对比度时 |

> 提示：HIG 为 JS 渲染单页文档，可通过浏览器“打印为 PDF”保存离线参照。

---

## 3. WWDC25 官方设计会话（60fps 真机录屏，支持 0.25x 慢放逐帧核对）

按桌面端开发相关性排序：

| 场次 | 官方链接 | 核心价值 |
|---|---|---|
| **219 · Meet Liquid Glass** | https://developer.apple.com/videos/play/wwdc2025/219/ | 玻璃物理直觉、Clear/Regular 变体与内容层的分离关系 |
| **356 · Get to know the new design system** | https://developer.apple.com/videos/play/wwdc2025/356/ | 新设计系统全景：功能层定位、同心圆角、滚动边缘与层级纪律（杜绝 Glass-on-Glass） |
| **310 · Build an AppKit app with the new design** | https://developer.apple.com/videos/play/wwdc2025/310/ | **macOS 桌面端核心**：透明菜单栏、侧边栏、工具栏与 `NSScrollEdgeEffectStyle` 实机行为 |
| **323 · Build a SwiftUI app with the new design** | https://developer.apple.com/videos/play/wwdc2025/323/ | `.glassEffect()` 参数体系与交互态反馈对标 |
| **256 · What's new in SwiftUI** | https://developer.apple.com/videos/play/wwdc2025/256/ | 新动效 API 与转场细节，配合 323 对照查阅 |
| **284 · Build a UIKit app with the new design** | https://developer.apple.com/videos/play/wwdc2025/284/ | 仅在需要跨端对照 iOS 控件细节时查阅 |

### 官方生态集成案例（Meet with Apple）
- **Showcase: Learn how apps are integrating the new design and Liquid Glass**：https://developer.apple.com/videos/play/meet-with-apple/208/
- **Liquid Glass showcase: LTK**：https://developer.apple.com/videos/play/meet-with-apple/254/

> 动效逆向/核对建议：将官方视频设为 `0.25x` 慢放并逐帧截取关键帧（官方 60fps 真机录屏远比无 GPU 虚拟机的掉帧降级画面可靠）。全部 6 场会话的**逐秒时间戳深链与 12 项动效结构速览**已整理至 [`docs/WWDC25_MOTION_INDEX.md`](WWDC25_MOTION_INDEX.md)。

---

## 4. 官方原型与 UI Kit 源文件（Design Resources · Figma / Sketch）

官方总入口：https://developer.apple.com/design/resources/

| 资源 | 格式 | 官方链接 | 用途 |
|---|---|---|---|
| **macOS 27 UI Kit** | Figma | https://www.figma.com/community/file/1651309434229735362/macos-27 | 桌面端核心原型：MenuBar、Dock、Control Center、Popover、窗口 Chrome、圆角/间距/玻璃层参数量取 |
| **macOS 27 UI Kit** | Sketch | https://sketch.com/s/57153a31-3379-4737-8ac6-dbfd6525f052 | Sketch 版官方桌面端 UI Kit |
| **iOS / iPadOS 27 UI Kit** | Figma | https://www.figma.com/community/file/1651309003795292092/ios-and-ipados-27 | 跨端控件、Bento 模块与通知/小组件交互参照 |
| **App Icon Template** | Figma | https://www.figma.com/community/file/1645923469870515372/app-icon-template-ios-ipados-and-watchos-27 | 连续超椭圆图标网格、安全留白与分层高光/阴影对照 |
| **App Icon Template** | Photoshop / Illustrator | https://devimages-cdn.apple.com/design/resources/download/iOS-27-Icon-Templates-Photoshop-Illustrator.dmg | 离线矢量/位图图标模板包 |

### Windows 环境与 Agent 协作使用方式
1. **Figma 直接量取（无需 Mac）**：打开官方 Figma 链接 → 点击右上角 **Duplicate** 复制到个人草稿即可检查图层结构与效果参数（若已连接 Figma MCP，复制到个人文件后也可直接由 Agent 读取节点与 Token）。
2. **重点核对两层信息**：
   - **结构层**：哪些容器归属玻璃功能层、哪些归属内容层，避免多层模糊浑浊叠加；
   - **光学层**：Blur 半径、饱和度、明暗渐变、1px 镜面描边与外投影留白。
3. **带背景验证**：玻璃效果由“材质 + 底层壁纸/内容”共同决定，量取和视觉评审时必须置于深色、浅色与高饱和壁纸之上对比。
4. **版本说明（macOS 26 Tahoe vs. macOS 27）**：Apple 官方当前 Design Resources 页面已更新至 macOS 27（26 旧包已下架），两者设计语言一脉相承，27 在 Liquid Glass 的细节收敛上更成熟；社区第三方“macOS 26 Tahoe UI Kit”精度普遍低于官方源，优先以官方 macOS 27 UI Kit 与 WWDC25 录屏为准。

---

## 5. 配套官方设计资产

| 资产 | 官方链接 | 用途 |
|---|---|---|
| **SF Symbols** | https://developer.apple.com/sf-symbols/ | 系统矢量图标语义、粗细比例与玻璃背景下的层次渲染参照 |
| **Apple Fonts（SF Pro 等）** | https://developer.apple.com/fonts/ | 字重梯度、字号与光学尺寸对照（Windows 落盘字体映射至 `segoeui.ttf` + `msyh.ttc` face 0，并保留 `'tnum' 1` 等宽数字） |
| **Icon Composer** | https://developer.apple.com/icon-composer/ | 分层玻璃图标（底板、高光、阴影分层）视觉标杆 |
| **Apple Design Awards** | https://developer.apple.com/design/awards/ | 官方认可的材质与动效优秀应用范例 |

---

## 6. 后续开发查阅分工速查

| 研发场景 | 优先查阅顺序 |
|---|---|
| 新增面板 / 菜单 / HUD / 小组件原型设计 | `macOS 27 UI Kit (Figma)` → [`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md) → [`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md) |
| 调优模糊、镜面边、壁纸自适应与无障碍回退 | `HIG · Materials` / `HIG · Accessibility` → [`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md) |
| 核对动效曲线、滚动边缘羽化与桌面窗口过渡 | `WWDC25 219 / 356 / 310`（0.25x 慢放）→ `HIG · Motion` → [`docs/MACOS_DESIGN_BASELINE.md`](MACOS_DESIGN_BASELINE.md) |
| 排查 Win11 DComp / Rune / UIPI / 图标归一化实现 | [`.agents/skills/rune-win11-shell/SKILL.md`](../.agents/skills/rune-win11-shell/SKILL.md) |
