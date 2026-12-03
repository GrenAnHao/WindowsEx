---
name: rune-upstream-sync
description: >-
  Runbook and guardrails for syncing vendored anomalyco/rune (vendor/rune, dev branch),
  auditing parallel conversations for vendor/rune edits, triaging and hardware-verifying
  upstream GitHub issues on Windows 11, resolving upstream submodule-split conflicts,
  and compacting Cargo caches via cargo-gc. Activate when syncing vendor/rune, checking
  or filing anomalyco/rune issues, auditing other conversations for rune changes, or
  running vendor/rune tests and target/ cleanups.
---

# Vendored `anomalyco/rune` 上游同步、实机核验与协作运维手册

## 1. 上游 Issue 跟进与执行纪律
- **主动端到端闭环（无需反复请示）**：发现跟踪的上游 `anomalyco/rune` Issue 已修复或合入 `origin/dev` 时，直接完成拉取、丢弃冗余本地补丁、编译/实机验证与清理，不要停下来询问是否处理。
- **先真机实测，再回复 GitHub 确认**：凡涉及 Windows 11 / DX12 / DirectComposition / UIA / Win32 生命周期或句柄泄漏的上游修复，**必须先在真实 Windows 11 硬件上实测并取得精确数据**（句柄计数、周期数、耗时、实测断言），再向 GitHub Issue 留言确认；不得仅凭源码阅读或 `test-gpu-noop` 通过即回复已验证。
- **GitHub CLI 与 PowerShell 5.1 规范**：
  - 使用绝对路径调用 `& 'C:\Program Files\GitHub CLI\gh.exe'`。
  - 若 `gh issue view` 遇到偶发 GraphQL `EOF`，立即改用 REST 接口 `gh api repos/anomalyco/rune/issues/<n>/comments` 并做短重试。
  - 执行 `gh` 或 `cargo` 前始终设置 `$ErrorActionPreference = 'Continue'` 并显式检查 `$LASTEXITCODE`（避免 stderr 进度输出被误判终止）。

## 2. 并行对话等待与 `vendor/rune` 改动审计
- **安全等待并行对话结束**：
  - 通过 `ConversationService/GetConversation`（`http://$ANTIGRAVITY_LS_ADDRESS/product.v1.ConversationService/GetConversation`，附 `Connect-Protocol-Version: 1` 与 `x-antigravity-csrf-token: $ANTIGRAVITY_CSRF_TOKEN`，`timeout=20`）查询目标会话 `state.runState`。
  - **禁止依赖 `ListConversations` 查子会话**（高负载下易超时）：直接扫描 `<appDataDir>\brain\<cid>\.system_generated\{swarm\members.json,subagents\*.json}` 提取子会话/Swarm 成员 ID，并逐一调用 `GetConversation`。
  - 任一目标或子会话未达到 `RUN_STATE_IDLE` 时，严禁触碰 `vendor/rune` 或运行 `cargo` 构建；使用 `schedule` 工具（`DurationSeconds: 60` 或长任务 `120`）等待唤醒，**严禁使用 shell `sleep` / `Start-Sleep` 轮询**。
- **审计其他对话是否修改过 `vendor/rune`**：
  - 使用 Python（`@' ... '@ | python -`）解析主会话及所有 `.system_generated/{swarm,subagents}` 成员的 `.system_generated/logs/transcript.jsonl`，遍历 `tool_calls[].name` 与 JSON 解码后的 `tool_calls[].args`（注意每个参数值本身可能是 JSON 编码字符串）。
  - **严禁使用 PowerShell 5.1 `ConvertFrom-Json`** 解析 `transcript.jsonl`（遇到大小写冲突键或深层嵌套会静默失败）。

## 3. `vendor/rune` 未提交工作树安全同步流程
1. **同步前基线确认与完整备份**：
   - 记录 `git -C vendor/rune status --short`（区分 tracked 修改与 12 个本地未跟踪光学/缓存文件：`liquid_glass` / `progressive_blur` / `conic_wheel` WGSL+DXBC、`pipeline_cache.rs`、`effect_dxbc_hash.rs`）。
   - 导出未提交 tracked 差异补丁至当前会话 `scratch/rune-backup-<short_head>.patch` 并核验非空。
2. **零改动三方合并预演（Dry-Run `merge-tree`）**：
   - `git -C vendor/rune fetch origin dev` 后，在临时目录创建 `GIT_INDEX_FILE`：依次 `read-tree HEAD` → `update-index --add -- <modified_files>` → `write-tree` → `commit-tree`，再执行 `git merge-tree --write-tree --messages <tmp_commit> origin/dev`。
   - 核对：未跟踪文件路径碰撞数必须为 `0`；检查 `HEAD..origin/dev` 是否改动了 `Cargo.toml`（`windows` 版本与 `[patch.crates-io]`）、`shader.wgsl`、`build.rs`；定位所有真实冲突与已被上游吸收的本地文件。
3. **先清理已被上游吸收的本地差异，再 Fast-Forward + 重放**：
   - 对上游已等价合入的文件（如 vendor 消警补丁），先 `git checkout -- <files>` 丢弃本地冗余差异。
   - 执行 `git stash push -m "pre-sync-<short_head>"`（**不加 `-u`**，保留未跟踪文件原地不动）→ `git merge --ff-only origin/dev` → `git stash pop`。
4. **两大高频合并陷阱排查**：
   - **上游拆分子模块陷阱**：当冲突表现为 `Updated upstream` 删掉整段函数块（如 `render.rs` → `render/draw.rs`、`memo_reuse.rs` → `memo_reuse/same.rs`）而 `Stashed changes` 保留了大段代码时，**严禁盲目保留 stashed 块**。先用 `git grep -n "fn <name>" origin/dev` 找目标新文件，再用 `git diff stash@{0}^1 stash@{0} -- <old_file>` 提取真正的本地几行改动并迁移到新子模块，旧文件接受上游删除。
   - **静默自动合并重复陷阱**：即使 `stash pop` 在交集文件上 0 冲突，也必须检查每个同时出现在 `HEAD..origin/dev` 与本地 diff 中的文件，排查重复调用/重复守卫（如旧 `on_window_released` 与上游 `notify_window_released()` 并存、旧零尺寸判断与 `validate_config_size()` 并存）。
5. **合并后强制不变量检查**：
   - `git -C vendor/rune reset` 清理冲突索引态；`git -C vendor/rune diff --check` 必须 0 输出。
   - `git -C vendor/rune diff --stat crates/rune/src/shaders/shader.wgsl` 必须为 **0 字节差异**。
   - 核对 `vendor/rune/Cargo.toml` 的 `[patch.crates-io]`（Cargo 不会从路径依赖继承 patch），将新增条目（如 `accesskit_unix`）同步镜像到 `rune-mac-shell/Cargo.toml`，并确认 `windows` / `windows-core` / `windows-sys` 版本对齐。
   - 确认全部冲突消解且备份补丁存在后，再 `git stash drop` 清理 `pre-sync-<short_head>`。

## 4. 共享 `target/` 测试、`cargo-gc` 瘦身与 Windows 已知测试差异
- **复用工作区 `target/` 跑 `vendor/rune` 单测**：
  - 始终设置 `$env:CARGO_TARGET_DIR = 'e:\Coding\WindowsEx\rune-mac-shell\target'` 并配合 `cargo gc test --profile dev ...`（避免新建庞大的 `vendor/rune/target`；`vendor/rune` 固定 `rustc 1.99.1` 与工作区 `1.100.0` 可安全共存）。
- **`cargo-gc` 无损瘦身（严禁 `cargo clean`）**：
  - `cargo gc --unused --keep 1 <cmd>` 仅在该 profile 经 `cargo gc` 记录过 generation ≥ 1 后才会回收旧缓存；清理临时 `--target-dir` 目录时直接删除对应临时子目录，不要 `cargo clean`。
- **Release 构建进程锁检查**：
  - 在 `e:\Coding\WindowsEx\rune-mac-shell` 运行 `cargo gc build --workspace --release` 前，先 `Get-Process shell-app,macos-kit-studio -ErrorAction SilentlyContinue`；若进程正在运行，**严禁强杀**，改用 `--target-dir target\release-verify` 验证构建（或通知 `Local\RuneMacShellReplaceEvent` 优雅退出）。
- **Windows 11 已知非同步回归单测清单（勿误判/误改）**：
  1. `render::dxbc::tests::uber_dxbc_is_fresh`（line 128）：若 4 项哈希（WGSL / ABI / HLSL / Dual HLSL）、`renderers_load_the_precompiled_uber_shader` 与 `effect_dxbc_is_fresh_and_loads_for_surface_and_layer_formats` 全部通过，仅 FXC 逐字节比对失败，属本机 `d3dcompiler_47.dll` 与上游 CI SDK 版本差异——**不要**重生成上游 `uber.*.dxbc`（保持对上游零 diff）。
  2. `render::liquid_glass::tests`：务必附加 `-- --test-threads=1` 运行（`impl Drop for Gpu` 调用 `evict_device_cache` 会与共享 `Gpu::test_headless()` 的并发测试 `shared_device_cache_reuses_lg_pipeline_across_renderers_and_skips_unused_shaders` 竞态）。
  3. `rune-text` 3 项既有差异测试（`han_text_falls_back_to_the_languages_font`、`async_fallback_worker_resolves_cjk_off_thread_and_wakes_caller`、`emoji_presentation_selector_draws_in_colour`）：由本地 Windows `crates/rune-text/src/fonts/system_fonts/coverage.rs` 直载 `msyh.ttc`/`segoeui.ttf` 启动优化有意触发，同步期间勿盲目回退。
  4. 已知上游无害告警：`vendor/rune/crates/rune/src/platform/win32/drop_target/session.rs:150`（`dead_code`）与 `crates/rune/src/window/spec.rs:38`（`unused_imports`），不要为此修改上游源码。
