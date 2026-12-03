# WindowsEx Workspace Rules

Rule：使用中文回复

## 0. Specification, Skills & MCP Navigation (Read Before Any UI/Shell Change)
| Resource | Load Before Changing |
|---|---|
| `docs/MACOS_DESIGN_BASELINE.md` | DIP layout, concentricity, springs, widget/focus/`OverlayHost` (§7), 4-layer redlines |
| `docs/APPLE_LIQUID_GLASS_SPEC.md` | 4-tier optical density, `Clear`/`Regular`/`Spotlight`, Frame-0 blur, arrowed SDF, buttons, a11y |
| `docs/SHELL_BEHAVIOR_CONTRACT.md` | Dock, 3-state geometry, 4-source Launcher & HD icons, Tray & tap, multi-monitor, fisheye, WPN |
| `docs/APPLE_PROTOTYPE_ASSETS.md` | Official Apple HIG, WWDC25 60fps sessions, macOS 27 Figma/Sketch Kits, SF Symbols, Fonts |
| `docs/WWDC25_MOTION_INDEX.md` | WWDC25 motion choreography timestamps (219/356/310/323/256/284) & spring calibration |
| `.agents/skills/macos27-rune-spec/SKILL.md` | Local `figma-native` MCP (`http://127.0.0.1:7620/mcp`), WGSL math; pair with `.agents/skills/macos27-rune-spec/interactions.md` |
| `.agents/skills/ui-layout-architecture/SKILL.md` | Spatial budget math, Anti-AI-Slop, 10% accent color, single control source, human copy |
| `.agents/skills/rune-win11-shell/SKILL.md` | Win11 + Rune DComp dual-slot, `WM_NCHITTEST`, UIPI cross-IL, icons, Win32 runbook |

---

## 1. Windows Shell & Explorer Safety (Non-Negotiable)
- **Never kill `explorer.exe`.**
- Hiding native shell surfaces (`Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, desktop `Progman`/`WorkerW` -> `SHELLDLL_DefView` -> `SysListView32`) or external app windows (`Alt+Click` / `Hide Others`) must be backed by idempotent `emergency_restore_all()` (`crates/shell-win32/src/explorer_guard/`).
- `emergency_restore_all()` executes `ShowWindow(..., SW_SHOW)` + `SHAppBarMessage(ABM_REMOVE)` + `dock_click::restore_all_app_hidden_windows()` (plus tray-tap detach & WPN banner restore) via all 4 fail-safe paths:
  1. `std::panic::set_hook` (preserving prior hook output),
  2. `SetConsoleCtrlHandler` (`CTRL_C`, `CTRL_BREAK`, `CTRL_CLOSE`, `CTRL_LOGOFF`, `CTRL_SHUTDOWN`),
  3. RAII `Drop` guards,
  4. Global escape hotkey (`Ctrl + Alt + Shift + Q` via `RegisterHotKey`).
- **Headless safety:** Never hide the taskbar, register live AppBars, or attach tray tap when headless/snapshot CLI flags (`--snap`, `--tree`, `--list-windows`, `--desktop`, `--script`) are active.
- **XAML TAP scoping (`win11-mac-taskbar`):** Never match `BackgroundControl`, `BackgroundFill`, `BackgroundStroke`, or `RootGrid` globally by name/class. Classify via ancestor traversal rejecting `Popup`, `HoverFlyout*`, `Thumbnail`, `Overflow`, `JumpList`, `XamlExplorerHostIslandWindow`; never fall back to `if frames.len() == 1`.
- **Controlled read-only tray bypass exemption:** Only the single-thread read-only `WH_GETMESSAGE` -> `SetWindowSubclass` observer in `crates/tray-tap-dll/` (host: `crates/shell-win32/src/tray/tap_client.rs`, Watchdog `FreeLibraryAndExitThread` + `emergency_restore_all()`) may observe `Shell_TrayWnd`.
- Destructive hooks, `CreateRemoteThread`, PDB/symbol injection, or writing `HKLM` Winlogon keys are strictly forbidden.

---

## 2. Design Truth, Liquid Glass & Desktop Shell Rules
- **Single Source of Truth:** Centralize all dimensions, glass colors, springs, and tunables in `crates/shell-ui/src/tokens.rs`, `crates/shell-ui/src/colors.rs`, `crates/shell-ui/src/motion.rs`, and `crates/shell-ui/src/motion_config.rs` (lab tuning via `.with_lab_override`).
- Never scatter magic numbers in views or replace official `24×24` centered-`viewBox` SVG icons/cursors (`Pointers`) with font glyphs or hand-drawn shapes.
- **Materials, Optics & Shell Contracts:** Strictly follow `docs/APPLE_LIQUID_GLASS_SPEC.md`, `docs/MACOS_DESIGN_BASELINE.md`, and `docs/SHELL_BEHAVIOR_CONTRACT.md` (including `SPI_SETWORKAREA` top MenuBar only, zero Dock AppBars, live `Reduce Transparency`/`Reduce Motion`, and WPN takeover in `crates/shell-app/src/os_services/wpn/`).

---

## 3. UI Layout Architecture & Authentic Widgets
- **Layout & Anti-AI-Slop:** Execute `.agents/skills/ui-layout-architecture/SKILL.md` before layout edits (budget math, zero KPI/badge clutter, single control source, 10% accent, human copy).
- **Authentic Widgets:** Follow `docs/MACOS_DESIGN_BASELINE.md` §7 (`OverlayHost`, single-responder `FocusManager`, seamless focus ring & GPU caret, optical midline, floating `PopUpButton`, measured `SegmentedControl`, `[ Cancel ]`/`[ Primary ]`).

---

## 4. Architecture Boundaries, COM Iron Law, Cargo-GC & Verification
- **Shader Boundary:** Never edit `vendor/rune/crates/rune/src/shaders/shader.wgsl`. Put custom macOS 27 optical shaders and unified SDF passes in workspace crates (`crates/shell-ui/`).
- **Rune vs `windows-rs` Isolation:**
  - Keep windowing, `HWND` subclassing, hit-testing, and GPU compositing on `vendor/rune` + `wgpu`. Forbid `windows-window`, `windows-reactor`, `windows-canvas`, `windows-composition`, and `windows-animation`.
  - Keep `crates/shell-ui/`, `crates/macos-kit/`, and `crates/macos-kit-studio/` free of `windows*` dependencies with `#![forbid(unsafe_code)]`.
  - Reuse the single workspace-locked `windows` version (minimal features) plus `windows-registry`, `windows-threading`, `windows-version`. Forbid hand-rolled `#[link(...)] extern` blocks and raw Registry/OS-version Win32 APIs; `windows_link::link!` is the sole FFI path for unexposed NTDLL APIs.
- **Module Boundaries & Frozen Cores:**
  - Confine peripheral OS services, watchers, UWP discovery, and WPN takeover in `crates/shell-app/src/os_services/` (pure-Rust DTOs; never write `PushNotifications\ToastEnabled` or per-app `Notifications\Settings\<AUMID>\Enabled`).
  - Keep `crates/shell-win32/src/tray/core.rs` core function bodies verbatim; wrap native handles inside RAII modules.
- **MTA vs STA COM Iron Law & `0 Hz` Zero Polling:**
  - Use OS MTA thread pools (`windows_threading` / `os_services::thread_pool`) only for pure WinRT `.join()`, CoreAudio, and CPU batches — never initialize STA or call STA-only Shell COM inside MTA tasks.
  - Keep STA-only Shell COM and Rune UI on dedicated STA threads and never block on WinRT `.join()`/`.get()` (enforced by `crates/shell-app/tests/architecture_lints.rs`).
  - Keep all hardware, radio, media, network, Personalize, and WPN watchers strictly event-driven (`0 Hz` idle polling).
- **Mandatory `cargo-gc` & Zero `cargo clean`:** Always run Cargo via `cargo gc` (`check`/`clippy`/`test`/`build`/`run`), never bare `cargo` or `cargo clean`; run standalone `cargo gc` to compact caches.
- **Targeted Visual Verification:** Inspect `--snap` PNGs (`read_file`) and bounds/hit-test assertions for touched controls/routes; run full bright/dark matrices only for global tokens or shared render pipelines.
- **3-Tier Scoped Build & Test Gate:**
  1. **Tier 1 (single-crate edits, ~90%):** `cargo gc clippy -p <crate> --tests -- -D warnings` + filtered `cargo gc test -p <crate> <filter>`.
  2. **Tier 2 (cross-crate public signatures):** Add `cargo gc check --workspace` + directly affected downstream tests.
  3. **Tier 3 (`Cargo.toml`, Win32 safety, milestone sign-off):** Full `cargo gc clippy --workspace --all-targets -- -D warnings`, `cargo gc test --workspace`, and `cargo gc build --workspace --release` (`--target-dir target\release-verify` if `shell-app.exe` is locked).
