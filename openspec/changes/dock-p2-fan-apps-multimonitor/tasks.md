# Tasks: Dock Batch 3 (P2) — Multi-Window Hover Fan, Dock Apps Launcher, and Multi-Monitor Secondary Docks

## 1. Multi-Monitor Win32 Primitives, Indexer Categories & Settings Extensions (`shell-win32`)

- [x] 1.1 Add `DisplayDescriptor { hmonitor: isize, metrics: MonitorMetrics, is_primary: bool }` and `enumerate_all_monitor_metrics() -> Vec<DisplayDescriptor>` (`EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor`) in `crates/shell-win32/src/dpi.rs` with deterministic coordinate/DPI unit tests (`cargo test -p shell-win32 dpi`).
- [x] 1.2 Add `fullscreen_monitor_ids() -> Vec<isize>` in `crates/shell-win32/src/window_tracker.rs` to detect true fullscreen windows independently per `HMONITOR` without false positives on shell windows or maximized windows; add geometry unit tests (`cargo test -p shell-win32 window_tracker`).
- [x] 1.3 Extend `SpotlightEntry` and `SpotlightIndexer` in `crates/shell-win32/src/indexer.rs` with deterministic `AppCategory` classification (`All`, `Productivity`, `Utilities`, `Developer`, `Media`, `Social`, `Games`, `System`), `list_apps_snapshot()`, and `search_apps_localized(query, category, is_zh)` reusing the existing in-memory index; add classification and Pinyin filter unit tests (`cargo test -p shell-win32 indexer`).
- [x] 1.4 Extend `ShellSettings` in `crates/shell-win32/src/dock_store.rs` with `secondary_docks: bool` (`true`) and `show_apps_launcher: bool` (`true`), add atomic `AppsRecentStore` (`%APPDATA%\rune-mac-shell\apps_recent.json`, max 6 MRU), and add offline `build_apps_launcher_icon(size_px: u32) -> IconRgba` (`n = 4.0` continuous squircle with 3×3 colorful grid) in `crates/shell-win32/src/icons.rs`; add unit tests (`cargo test -p shell-win32 dock_store` & `cargo test -p shell-win32 icons`).

## 2. Motion Config, Window Fan View & Apps Launcher UI (`shell-ui`)

- [x] 2.1 Add `dock_window_fan_dwell_ms: u32` (default `400`) to `ShellMotionTunables` in `crates/shell-ui/src/motion_config.rs` with JSON hot-reload backward-compatibility and `Reduce Motion` tests (`cargo test -p shell-ui motion_config`).
- [x] 2.2 Add `PopoverContent::WindowFan { app_id, app_name, windows: Vec<WindowFanCard>, is_zh }` in `crates/shell-ui/src/popover.rs` with horizontal card layout (`<= 8` cards, title + thumbnail/icon fallback + active/minimized indicator), hover highlight, click hit-testing, and bilingual labels in `crates/shell-ui/src/i18n.rs`; add layout and hit-test unit tests (`cargo test -p shell-ui popover`).
- [x] 2.3 Create `crates/shell-ui/src/apps_launcher.rs` implementing `AppsLauncherState`, `AppsLauncherCallbacks`, and `apps_launcher_view` (frosted-glass container, immediate search input header, category filter chips, Recently Launched row, scrollable multi-column app grid, arrow-key/Enter selection, wheel scroll, right-click "Pin to Dock" / "Unpin from Dock", and Reduce Motion compliance); add state navigation and filtering unit tests (`cargo test -p shell-ui apps_launcher`).

## 3. Window Fan Dwell Coordinator & Thumbnail Worker (`shell-app`)

- [x] 3.1 Implement hover-dwell Window Fan tracking in `crates/shell-app/src/state.rs` and `crates/shell-app/src/popovers.rs`: trigger once per hover visit after `dock_window_fan_dwell_ms` for icons with `>= 2` windows, suppress during drags/context menus/single-window icons, preserve focus (`WS_EX_NOACTIVATE`), and enforce `150 ms` seam-crossing grace between Dock slot and fan card rect; add state-machine unit tests (`cargo test -p shell-app`).
- [x] 3.2 Implement bounded asynchronous thumbnail capture (`<= 8` cards, downscaled to `<= 220×140 px`) using `capture_window_bgra` for visible windows and cached pre-minimize snapshots from `genie_hook` for minimized windows with monotonic `fan_request_id` cancellation and clean icon fallback; wire card click to `activate_specific_window` (visible) or Genie/instant restore (minimized).

## 4. Apps Launcher Window Integration (`shell-app`)

- [x] 4.1 Wire virtual pinned item `rune:apps` into `PinStore` seeding, Dock icon resolution (`build_apps_launcher_icon`), reorder/unpin persistence, and Dock blank-area context menu toggle in `crates/shell-app/src/state.rs` and `crates/shell-app/src/main.rs`.
- [x] 4.2 Register the dedicated `"apps_launcher"` Rune window in `crates/shell-app/src/main.rs` with `release_gpu_when_closed()`, `HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover())`, focus-loss / `Escape` dismissal, lazy `UiIconStore` tile texture hydration from `SpotlightIndexer`, `AppsRecentStore` launch tracking, and live Pin/Unpin callbacks routed to `ShellRuntime`; add controller unit tests (`cargo test -p shell-app`).

## 5. Multi-Monitor Secondary Docks, Architecture Lints & Documentation (`shell-app` & `docs`)

- [x] 5.1 Implement `SecondaryDockManager` and pure reconciliation diff planner (`SecondaryDockPlan`: add / update / remove) in `crates/shell-app` using UI-thread `rune::open_window` (`dock_secondary_<hmonitor>_<gen>`, `release_gpu_when_closed()`, `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`), per-instance `DockCompositorState` (`HostBackdropController` + `ClickThroughSubclass`), and `400 ms` debounced reconciliation on `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, and `secondary_docks` toggle; add diff-planner unit tests (`cargo test -p shell-app`).
- [x] 5.2 Wire per-monitor `fullscreen_monitor_ids()` hiding (releasing only the covered monitor's Dock GPU surface), per-monitor auto-hide and magnification loops, single-writer `ShellRuntime` state broadcast to all secondary `AppHandle<DockState>`s, and monitor-aware `PopoverAnchor::AboveDock { monitor, .. }` positioning so context menus, Downloads Stack, and Window Fan anchor cleanly at each monitor's DPI scale.
- [x] 5.3 Extend `crates/shell-app/tests/architecture_lints.rs` to assert zero `SHAppBarMessage` / `ABE_BOTTOM` / `SPI_SETWORKAREA` references across all primary and secondary Dock modules, and update `docs/MACOS_DESIGN_BASELINE.md` with Window Fan dwell/geometry rules, Apps Launcher glass specifications, and multi-monitor secondary Dock invariants (`cargo test -p shell-app --test architecture_lints`).

## 6. Visual Verification & Workspace Release Gate

- [x] 6.1 Render headless GPU PNG snapshots covering Window Fan multi-card glass flyout (with active, minimized, and fallback cards), Apps Launcher frosted-glass window (search + category chips + recent row + grid), and mixed-DPI secondary Dock layout; inspect every PNG via `read_file` to verify zero clipping, crisp concentric squircles, and `Alpha == 0` outer canvas perimeter.
- [x] 6.2 Run the full workspace verification gate (`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --workspace --release`) and verify zero warnings, passing `architecture_lints`, and zero idle I/O / 0 FPS idle posture across all windows.
