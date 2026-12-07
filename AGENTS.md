# WindowsEx Workspace Rules

Rule：使用中文回复

## 1. 不可约简的操作与终端守则
- **严禁终止 `explorer.exe`**：任务栏隐藏、桌面隐藏与窗口隐藏均须保留在 `ExplorerGuard` 安全路径内；终端脚本与进程清理绝不允许结束 `explorer.exe`。
- **Cargo 统一通过 `cargo gc` 执行**：所有 `check`、`clippy`、`test`、`build`、`run` 均使用 `cargo gc`（禁用裸 `cargo` 与 `cargo clean`）；压缩构建缓存时单独运行 `cargo gc`。
- **Release 构建进程锁冲突**：当运行中的 `shell-app.exe` 或 `macos-kit-studio.exe` 占用输出目录时，严禁强杀进程，改用 `--target-dir target\release-verify` 完成 Release 验证构建。
- **源码体量门禁**：生产文件 ≤ 1,000 行，模块根 ≤ 200 行且只做装配，内联测试 ≤ 200 行，测试文件 ≤ 1,500 行，生产函数 ≤ 150 行；由 `architecture_lints` 与 clippy 强制，存量登记在 `crates/shell-app/tests/architecture_lints/size_baseline.txt` 且只减不增。旧大文件要加代码，先做纯结构提交拆出新模块。拆分方法见 `docs/CODE_STRUCTURE.md`。
- **3 级验证范围与视觉核验**：
  1. 单 crate 改动：`cargo gc clippy -p <crate> --all-targets -- -D warnings` 与对应 `cargo gc test -p <crate> <filter>`；UI 或视觉控件改动须查看 `--snap` PNG 或离线快照，确认亮/暗主题及 `Reduce Transparency` 效果。
  2. 跨 crate 公开签名变更：追加 `cargo gc check --workspace` 与直接受影响的下游测试，并运行 `cargo gc test -p shell-app --test architecture_lints`。
  3. 清单 / Win32 安全 / 里程碑交付：全量 `cargo gc clippy --workspace --all-targets -- -D warnings`、`cargo gc test --workspace` 与 Release 构建验证。

## 2. 按需加载的设计规范（已实证保留）
建筑红线、Win32 安全边界、COM/MTA 纪律、着色器与同心圆角数值已由 `crates/shell-app/tests/architecture_lints/` 与 `crates/shell-ui/src/tokens.rs` 自动强制执行；仅在涉及界面视觉、玻璃材质或 macOS 控件设计判断时按需读取：
- `.agents/skills/ui-layout-architecture/SKILL.md`：空间预算、反 AI 俗套（Anti-AI-Slop）、10% 强调色与自然文案
- `.agents/skills/macos27-rune-spec/SKILL.md`：本地 `figma-native` MCP 导出护栏、SDF 向内折射符号规则与动态透镜交互
- `docs/APPLE_LIQUID_GLASS_SPEC.md`：Liquid Glass 材质选型、边缘光学层次与无障碍对比度/动效直觉
- `docs/MACOS_DESIGN_BASELINE.md`：macOS 浮层/菜单/控件解剖结构、焦点环、弹窗交互与自然状态语义
- `docs/CODE_STRUCTURE.md`：源码体量上限、拆分方法与命名（新增或拆分模块时读）
