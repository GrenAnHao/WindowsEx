# WindowsEx

使用中文回复。

## 工程与验证红线

- 不要用终端命令或脚本结束 `explorer.exe`。
- Cargo 命令一律写成 `cargo gc <子命令>`（check、clippy、test、build、run）；不要用 `cargo clean`。
- `shell-app.exe` 或 `macos-kit-studio.exe` 正在运行并锁住输出目录时，不要结束它们；Release 验证改用 `--target-dir target\release-verify`。
- 宣布完成前：对每个改动的 crate 运行 `cargo gc clippy -p <crate> --tests -- -D warnings` 和 `cargo gc test -p <crate>`，再运行 `cargo gc test -p shell-app --test architecture_lints`；改了公开签名，加跑 `cargo gc check --workspace`。
- 改了界面：用 `--snap` 或离线快照看亮色、暗色和 Reduce Transparency 三种效果；界面与小组件须遵循 `docs/macos27-audit/apple-hig-baseline.md`（含 Clear / Tinted、防裁切与配置 SSOT 核验）。
