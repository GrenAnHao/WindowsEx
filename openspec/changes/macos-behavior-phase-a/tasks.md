# Tasks: `macos-behavior-phase-a`

## 1. `shell-ui` Motion Config, Tokens, and Views

- [x] 1.1 Create `crates/shell-ui/src/motion_config.rs` with `OfficialConstants`, `MeasuredDefaults`, `ShellMotionTunables`, `MotionConfig`, JSON hot-reload (`load_from_json_str`), `compute_window_resize_duration_ms`, and `should_trigger_informational_bounce`; export from `lib.rs` and verify unit tests pass.
- [x] 1.2 Extend `crates/shell-ui/src/motion.rs` to support `reduce_motion` spatial snapping / `<= 80ms` pure opacity fade while preserving existing spring presets; verify `cargo test -p shell-ui --lib` passes.
- [x] 1.3 Update `crates/shell-ui/src/tokens.rs` (`CONTROL_CENTER_TOTAL_HEIGHT_DIP = 400.0`, Tahoe mini Volume HUD tokens) and `crates/shell-ui/src/i18n.rs` (EN/ZH-CN strings for Reduce Motion, Do Not Disturb, Option alternates, Volume HUD); verify `tokens::tests::all_concentric_corner_specs_satisfy_baseline_law` passes.
- [x] 1.4 Update `crates/shell-ui/src/state.rs`, `dock.rs`, `menubar.rs`, and `popover.rs` for Reduce Motion (disabled Dock fisheye/lift, baseline running dots), Clock DND moon glyph, fixed dimmed disabled menu items, live `option_alt_held` alternate/destructive items, `hit_test_menu_item_at`, `2`-pulse confirmation flash, Control Center `400.0 DIP` toggles, and Tahoe mini Volume HUD; update `tests/snapshots.rs` & `tests/visual_baseline.rs` and verify `cargo test -p shell-ui; cargo clippy -p shell-ui --all-targets -- -D warnings` pass with 0 warnings.

## 2. `shell-win32` FSMs, Geometry, and Win32 Guards

- [x] 2.1 Create `crates/shell-win32/src/dock_click.rs` implementing `WindowActionOps`, `decide_dock_click` (all 6 left-click branches + modifier matrix + app-hidden tracking), `reveal_in_explorer` (`SHOpenFolderAndSelectItems`), and `open_files_with_app`, keeping zero `SHAppBarMessage`/`ABE_BOTTOM`/`SPI_SETWORKAREA`/`SendMessageW(` calls; export from `lib.rs` and verify unit tests pass.
- [x] 2.2 Update `crates/shell-win32/src/window_tracker.rs` with non-cached `usable_desktop_rect()`, Fill/Tile/Center layout helpers, `query_should_dodge_maximized_windows`, `CloseAllWindows`/`MinimizeAllWindows`/`ForceQuitApp`, and `cycle_foreground_app_windows` (`Alt+~`); verify unit tests pass.
- [x] 2.3 Update `crates/shell-win32/src/controls.rs` (`query_system_reduce_motion` via `SPI_GETCLIENTAREAANIMATION`, `open_system_information` via `msinfo32.exe` with zero `.get()` calls) and `explorer_guard.rs` (restore `Alt+Click`/`Hide Others` hidden HWNDs in `emergency_restore_all()`, keep `SPI_SETWORKAREA` top-only); verify unit tests pass.
- [x] 2.4 Update `crates/shell-win32/src/interaction.rs` with `MenuBarGestureFsm`, `DockLongPressTracker` (`450ms`), configurable `autohide_delay_ms`, and `FullscreenOverlayPeek` (`2 DIP` top / `4 DIP` bottom); verify `cargo test -p shell-win32 --lib; cargo clippy -p shell-win32 --lib -- -D warnings` pass.

## 3. `shell-compositor` Surfaces, Input Capture, and Hotkeys

- [x] 3.1 Update `crates/shell-compositor/src/hit_test.rs`, `popover.rs`, `window_style.rs`, and `lib.rs` to register `Alt+~`/`Alt+Shift+~` (`VK_OEM_3`), enable `DragAcceptFiles`/`WM_DROPFILES` on Dock, forward `WM_MOUSEWHEEL`, Clock `Alt+Click` flags, Dock `450ms` long-press, and `WM_SETTINGCHANGE`.
- [x] 3.2 Implement cross-HWND Press-Drag-Release capture tracking across MenuBar and `PopoverWindow`, live `VK_MENU` (`Alt`) state tracking, `HWND_TOPMOST` Dock/MenuBar preservation over manually dragged windows, and non-activating `VolumeHudWindow` overlay; verify `cargo test -p shell-compositor; cargo clippy -p shell-compositor --all-targets -- -D warnings` pass.

## 4. `shell-app` Integration and Spec Verification Gate

- [x] 4.1 Wire `MotionConfig` JSON hot-reload, `Reduce Motion` sync (`SPI_GETCLIENTAREAANIMATION` + `WM_SETTINGCHANGE` + Control Center), `dock_click` + `WM_DROPFILES` + `450ms` long-press, `usable_desktop_rect()` Fill/Tile/Center + resize duration, dual-mode `MenuBarGestureFsm` + live `VK_MENU` alternates, Clock `Alt+Click` DND, Tahoe mini Volume HUD, and `Alt+~` in `crates/shell-app/src/{main,state,layout,popovers}.rs`.
- [x] 4.2 Create `crates/shell-win32/tests/macos_behavior_spec.rs` verifying all requirements across `motion-config`, `dock-interaction`, `window-geometry`, and `menubar-gestures` (3-tier config, Reduce Motion, 6-branch Dock FSM + modifier matrix, external window isolation, `usable_desktop_rect` vs `SPI_SETWORKAREA` vs fullscreen peek, dual-mode MenuBar FSM, fixed disabled items, live `Alt` alternates, Clock DND, Volume HUD, `Alt+~`).
- [x] 4.3 Run full workspace verification in `E:\Coding\WindowsEx\rune-mac-shell`: `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --workspace --release`, plus headless GPU snapshots (`--snap`) inspected via `read_file` to confirm 0 visual defects and 0 warnings.
