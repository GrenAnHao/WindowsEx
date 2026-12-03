# Design: `macos-behavior-phase-a`

## Context

`rune-mac-shell` is structured as a four-crate Rust workspace (`shell-ui`, `shell-win32`, `shell-compositor`, `shell-app`) enforcing `#![forbid(unsafe_code)]` in `shell-ui`, DirectComposition `HostBackdrop` overlays in `shell-compositor`, Win32/Explorer fail-safe invariants in `shell-win32`, and static architectural lints in `crates/shell-app/tests/architecture_lints.rs`.

This design translates the four behavior specs (`motion-config`, `dock-interaction`, `window-geometry`, `menubar-gestures`) into concrete, lint-compliant crate boundaries without violating any existing safety or performance redlines.

## Goals / Non-Goals

**Goals:**
- Converge all motion timings and `Reduce Motion` behavior into typed, hot-reloadable structures in `shell-ui`.
- Implement deterministic, unit-testable pure FSMs (`decide_dock_click`, `MenuBarGestureFsm`, `DockAutoHideMachine`, `FullscreenOverlayPeek`, `usable_desktop_rect`) paired with thin Win32/compositor side-effect adapters.
- Preserve all Layer 1–4 invariants (`architecture_lints.rs`, `visual_baseline.rs`, `interaction_fsm.rs`, `resource_soak.rs`) while adding the new behavioral gate `crates/shell-win32/tests/macos_behavior_spec.rs`.

**Non-Goals:**
- Rewriting virtual desktops / Spaces (`Control-Left/Right`) or Mission Control / Stage Manager window thumbnails in Phase A.
- Modifying `vendor/rune` beyond existing DirectComposition topmost-slot behavior.
- Adding blocking WinRT `.get()` calls, `SendMessageW(`, or `SPI_SETWORKAREA` calls inside Dock-named modules.

## Decisions

### 1. `crates/shell-ui` (`#![forbid(unsafe_code)]`)
- **`motion_config.rs` (NEW, exported from `lib.rs`):**
  - `OfficialConstants`: `dock_bounce_informational_ms: u32 = 1000`, `dock_bounce_critical: BouncePolicy = ContinuousUntilActivated`, `window_resize_sec_per_150px: f32 = 0.20`, `window_resize_min_ms: u32 = 120`, `window_resize_max_ms: u32 = 450`.
  - Pure helpers: `compute_window_resize_duration_ms(max_delta_dip, cfg, reduce_motion) -> u32` (returns `0` under Reduce Motion) and `should_trigger_informational_bounce(is_foreground_app: bool) -> bool`.
  - `MeasuredDefaults`: `minimize_genie_ms: u32 = 495`, `unminimize_genie_ms: u32 = 497`, `dock_autohide_delay_ms: u32 = 200` (overridable down to `0`), `dock_autohide_duration_ms: u32 = 500`.
  - `ShellMotionTunables`: `menu_confirm_flash_pulses: u8 = 2`, `menu_click_vs_drag_ms: u32 = 400`, `dock_long_press_ms: u32 = 450`, `control_center_transition_ms: u32 = 140`, `notification_slide_ms: u32 = 220`, `volume_hud_hold_ms: u32 = 1200`, `volume_hud_fade_ms: u32 = 250`, `reduce_motion_fade_ms: u32 = 75` (`<= 80`).
  - `MotionConfig` with `serde::{Serialize, Deserialize}`, `load_from_json_str(&str)`, and `resolve_effective_reduce_motion(os_reduce_motion: bool) -> bool`.
- **`motion.rs`**: Extend `AnalyticSpring1D` / `ShellMotionProfile` with `reduce_motion`-aware stepping (`retarget_with_motion` / `step_with_motion`) that snaps spatial properties immediately while preserving existing non-breaking APIs.
- **`tokens.rs` & `i18n.rs`**:
  - Expand `CONTROL_CENTER_TOTAL_HEIGHT_DIP` from `338.0` to `400.0` (adding a second `54.0 DIP` two-column Bento toggle row + `8.0 DIP` gap = `+62.0 DIP`) to host `Reduce Motion` and `Do Not Disturb` toggle cards.
  - Add typed Tahoe mini Volume HUD tokens (`VOLUME_HUD_WIDTH_DIP`, `VOLUME_HUD_HEIGHT_DIP`, icon/bar spacing) and localized EN/ZH-CN strings for `Reduce Motion`, `Do Not Disturb`, `System Information…`, `Close All Windows`, `Minimize All Windows`, `Hide Others`, `Force Quit`, and `Volume`/`Muted`.
- **`state.rs`, `dock.rs`, `menubar.rs`, `popover.rs`**:
  - Track `reduce_motion`, `do_not_disturb`, `option_alt_held`, `motion_config`, `drag_drop_hover_index`, and Volume HUD visibility/level/mute state.
  - Lock Dock fisheye magnification to `1.0` and zero vertical icon lift when `reduce_motion == true`; preserve flat running-dot baseline.
  - Render monochrome moon glyph left of Clock text when `do_not_disturb == true`.
  - Render Control Center `400.0 DIP` layout, Tahoe Volume HUD surface, fixed dimmed disabled menu items, live `option_alt_held` alternate text/destructive red `Force Quit` styling, `2`-pulse confirmation flash, and `hit_test_menu_item_at(...)` for Press-Drag-Release.

### 2. `crates/shell-win32`
- **`dock_click.rs` (NEW, exported from `lib.rs`):**
  - Must NOT contain `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA` (enforced by `architecture_lints.rs` filename check for `"dock"`).
  - Separates pure `decide_dock_click(&DockClickInput) -> DockClickPlan` from `execute_dock_click(ops: &mut dyn WindowActionOps, &DockClickInput)` so `macos_behavior_spec.rs` can exhaustively verify all 6 left-click branches and all modifier combinations without mutating live OS windows.
  - Precedence: `Alt + Ctrl/Win + Click` (SingleAppFocus / hide others) -> `Ctrl/Win + Click` (`SHOpenFolderAndSelectItems`) -> `Alt + Click` on foreground (hide current app windows & switch to previous app) -> 6-branch normal left-click (launch + foreground-safe bounce; background unhide + group raise preserving Z-order + focus most recent leaving minimized untouched; foreground reopen no-op; all `IsIconic` restore ONLY 1 most recently minimized; running 0 windows reopen; hidden/other-space restore).
  - App-hidden HWND registry integrates with `explorer_guard::emergency_restore_all()` so `Ctrl+Alt+Shift+Q`, panic, console close, or normal exit unhides all user windows hidden via `Alt+Click` or `Hide Others`.
  - `open_files_with_app(target, &[PathBuf])` invokes dropped files without `SendMessageW(`.
- **`window_tracker.rs`**:
  - Non-cached `usable_desktop_rect(monitor_rect, menubar_h_phys, dock_resting_reserve_phys, dock_auto_hide) -> RECT` used strictly by menu Fill / Left-Half / Right-Half / Center actions and dynamic `compute_window_resize_duration_ms`.
  - `query_should_dodge_maximized_windows(...)` avoids pushing or dodging normal floating windows dragged into the bottom Dock strip, preserving backward compatibility for existing `interaction_fsm.rs` tests.
  - `close_all_app_windows`, `minimize_all_app_windows`, `force_quit_app`, and `cycle_foreground_app_windows(reverse)` filtering strictly to same-PID/app, visible, `!IsIconic`, non-hidden, non-fullscreen windows.
- **`controls.rs`**:
  - `query_system_reduce_motion() -> bool` via `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, ...)` (`reduce_motion = !enabled`). Must contain zero `.get()` calls.
  - `open_system_information()` launching `msinfo32.exe`.
- **`interaction.rs`**:
  - Configurable `autohide_delay_ms` (default `200`, supports `0`), `MENU_PEEK_STRIP_DIP = 2.0`, `DOCK_PEEK_STRIP_DIP = 4.0`, `FullscreenOverlayPeek`.
  - `MenuBarGestureFsm` (`Closed`, `PressedInTitle`, `DragSelecting`, `OpenSticky`) implementing `< 400 ms` click-sticky vs Press-Drag-Release into `PopoverWindow` and horizontal title switching.
  - `DockLongPressTracker` (`450 ms` hold threshold).
- **`explorer_guard.rs`**:
  - `SPI_SETWORKAREA` continues to set `(mon.left, mon.top + menubar_h_phys, mon.right, mon.bottom)`.
  - `emergency_restore_all()` also restores any app windows hidden by `Alt+Click` / `Hide Others`.

### 3. `crates/shell-compositor`
- **`hit_test.rs`, `popover.rs`, `window_style.rs`, `lib.rs`**:
  - Register `Alt + ~` (`VK_OEM_3`, `MOD_ALT`) and `Alt + Shift + ~` hotkeys cleanly with `UnregisterHotKey` on Drop.
  - Enable `DragAcceptFiles(hwnd, TRUE)` on Dock window and emit `WM_DROPFILES` paths + coordinates to `shell-app`.
  - Propagate `WM_MOUSEWHEEL` and Clock `Alt+LeftClick` flags, Dock pointer-down timestamp / `450ms` long-press trigger, and `WM_SETTINGCHANGE` (`SPI_SETCLIENTAREAANIMATION`) notifications.
  - Track pointer capture (`SetCapture`/`ReleaseCapture` or screen cursor) during MenuBar `WM_LBUTTONDOWN` across MenuBar + `PopoverWindow` for Press-Drag-Release item highlighting and release execution.
  - Poll/track `VK_MENU` (`WM_SYSKEYDOWN`/`WM_SYSKEYUP`/`GetAsyncKeyState(VK_MENU)`) live while menus are open so Option alternate labels update instantaneously.
  - Keep Dock and MenuBar `HWND_TOPMOST` over manually dragged windows; add non-activating `VolumeHudWindow` (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_TOPMOST`) below top-right Control Center.

### 4. `crates/shell-app`
- **`main.rs`, `state.rs`, `layout.rs`, `popovers.rs`**:
  - Load and hot-reload `MotionConfig` JSON, synchronize `SPI_GETCLIENTAREAANIMATION` + `WM_SETTINGCHANGE` + Control Center `Reduce Motion` toggle.
  - Route Dock click/modifiers/`WM_DROPFILES`/`450ms` long-press into `dock_click`, MenuBar `MenuBarGestureFsm` into `PopoverWindow` live hover/release, `VK_MENU` changes into active menus, Clock `Alt+Click` to `do_not_disturb`, volume updates to Tahoe mini Volume HUD, and `Alt+~` to `cycle_foreground_app_windows`.

## Risks / Trade-offs

- **External app window hiding (`SW_HIDE`)**: Using `SW_HIDE` on external Win32 windows risks stranding user windows if the shell crashes. Mitigation: every hidden HWND is registered in `ExplorerGuard`'s fail-safe restore registry so `emergency_restore_all()` (panic, console close, `Drop`, `Ctrl+Alt+Shift+Q`) unhides them unconditionally.
- **Cross-HWND Press-Drag-Release capture**: MenuBar and `PopoverWindow` are separate HWNDs. Mitigation: capture on MenuBar `WM_LBUTTONDOWN` and convert screen cursor coordinates into `PopoverWindow` DIP space using `hit_test_menu_item_at(...)`, releasing capture cleanly on `WM_LBUTTONUP` or `WM_CAPTURECHANGED`.
- **Architecture lint constraints**: `architecture_lints.rs` forbids `SendMessageW(`, `.get()` in `controls.rs`, and `SPI_SETWORKAREA` in `*dock*` files. Mitigation: enforce crate boundaries above and run `cargo test -p shell-app --test architecture_lints` at every milestone.
