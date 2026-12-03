# Design: Dock Batch 3 (P2) — Multi-Window Hover Fan, Dock Apps Launcher, and Multi-Monitor Secondary Docks

## Context

See `proposal.md` for motivation. Batch 3 builds atop Batch 1 (`DockScaleMetrics`, `presence` animations, drag reorder) and Batch 2 (`ShellSettings` v4, three-zone Dock layout, `PopoverContent::DownloadsStack`, offline `n = 4.0` squircle icon generation) and directly leverages existing `rune-mac-shell` infrastructure:
- **Rune multi-window engine (`vendor/rune/crates/rune/src/window/spec.rs`)**: `rune::try_run_windows_with_args` runs all windows on a single shared `wgpu::Device` and exposes UI-thread `rune::open_window<S>(WindowSpec<S>) -> WindowHandle`, `WindowHandle::close()`, `WindowHandle::show()`/`hide()`, and `App::release_gpu_when_closed()`.
- **Shared non-activating `PopoverWindow` (`crates/shell-app/src/popovers.rs`)**: Already manages `WS_EX_NOACTIVATE` glass overlays anchored via `PopoverAnchor::AboveDock` with seam-crossing grace patterns (proven on MenuBar tray hover flyouts).
- **Window snapshot capture (`crates/shell-win32/src/genie_hook.rs`)**: Already implements `capture_window_bgra(hwnd)` (`PrintWindow(PW_RENDERFULLCONTENT)`) and caches pre-minimize BGRA snapshots for minimized windows.
- **Application indexer (`crates/shell-win32/src/indexer.rs`)**: `SpotlightIndexer` already indexes installed Start Menu / packaged apps in memory with substring, fuzzy, and Chinese Pinyin initial search.
- **Per-instance compositor bindings (`crates/shell-compositor`)**: Both `HostBackdropController` and `ClickThroughSubclass` (using atomic `NEXT_SUBCLASS_ID`) are already per-HWND instances with no global Dock HWND singleton (only `MENUBAR_COMPOSITOR_SLOT` is global).

## Goals / Non-Goals

**Goals:**
- Deliver hover-dwell multi-window visual preview cards (`Window Fan`) with zero new persistent HWNDs by reusing `PopoverWindow`, honoring `motion_config.json` and `Reduce Motion`.
- Deliver a pinnable `rune:apps` Dock Apps Launcher opening a macOS 26–style floating frosted-glass Apps browser that reuses `SpotlightIndexer` (zero duplicate disk scans) and releases GPU memory completely when closed (`release_gpu_when_closed()`).
- Deliver hot-pluggable floating DirectComposition secondary Docks on non-primary displays via UI-thread `rune::open_window` / `WindowHandle::close()`, preserving single `wgpu::Device`, per-monitor DPI & fullscreen isolation, single-writer persistence, and strictly zero `ABE_BOTTOM` / `SPI_SETWORKAREA` calls.

**Non-Goals:**
- Secondary MenuBars on non-primary displays (explicitly out of scope for Dock Batch 3).
- Continuous 60fps DWM live-video thumbnail mirroring inside the Window Fan (one-shot downscaled capture on dwell open + cached pre-minimize Genie bitmap keeps GPU/CPU idle overhead near zero).
- Fullscreen multi-page macOS Launchpad takeover (compact frosted-glass floating Apps window matches macOS 26 and `MacDock`'s lightweight workflow).

## Decisions

### 1. Window Fan (`PopoverContent::WindowFan`) on Shared `PopoverWindow`
- **Decision:** Add `dock_window_fan_dwell_ms: u32` (default `400`) to `ShellMotionTunables` in `crates/shell-ui/src/motion_config.rs` and add `PopoverContent::WindowFan { app_id, app_name, windows: Vec<WindowFanCard>, is_zh }` to `crates/shell-ui/src/popover.rs`.
  - **Trigger & once-per-visit state:** Track `(hovered_slot, dwell_started_at, fan_shown_for_visit, active_fan_request_id)` in `ShellRuntime` / `DockState`. When `windows.len() >= 2`, no drag/context menu is active, and dwell exceeds `dock_window_fan_dwell_ms`, open `PopoverContent::WindowFan` at `PopoverAnchor::AboveDock` for the hovered icon's monitor and horizontal center.
  - **One-shot asynchronous thumbnail capture:** Spawn a single bounded worker job per `fan_request_id` (capped at `<= 8` visible cards) that calls `capture_window_bgra(hwnd)` for unminimized windows or fetches `genie_hook`'s cached pre-minimize bitmap for minimized windows, downscales to `<= 220×140 px` RGBA, and pushes textures into `PopoverState` only if `fan_request_id` still matches. If capture fails (DRM/UIPI), cards render crisp app icon + window title + active/minimized badge immediately on frame 0 without blocking open latency.
  - **Seam-crossing grace & dismissal:** Reuse `PopoverController`'s seam-grace pattern (`150 ms` grace while pointer travels from Dock slot rect to `PopoverController::active_card_rect_px()`) and dismiss immediately on pointer exit from both regions, `PointerDown` on Dock, drag start, context menu open, or `Escape`.
  - **Selection action:** Clicking a non-minimized card calls `activate_specific_window(hwnd)`; clicking a minimized card triggers the existing Genie restore path (`restore_window_with_genie_or_instant` honoring `Reduce Motion`) and closes the fan.
- **Rationale:** Reusing `PopoverWindow` (`WS_EX_NOACTIVATE`) eliminates duplicate glass HWNDs, automatically inherits closed-contour bezel & `>= 20 DIP` shadow margin invariants, and guarantees foreground keyboard focus is never stolen.

### 2. Apps Launcher Virtual Pin (`rune:apps`) & Lazy `apps_launcher` Rune Window
- **Decision:**
  - **Virtual Dock slot:** Represent the Apps Launcher as a pinned item with `app_id = "rune:apps"` (enabled via `ShellSettings::show_apps_launcher: bool`, default `true`), seeded near the front of `PinStore` when enabled and freely reorderable or unpinnable like any pinned app. Generate its icon offline in `crates/shell-win32/src/icons.rs` (`build_apps_launcher_icon(size_px)`) as a centered 3×3 colorful rounded-square grid inside an `n = 4.0` continuous squircle tile.
  - **Dedicated lazy Rune window:** Register `"apps_launcher"` alongside `"spotlight"` in `crates/shell-app/src/main.rs` with `release_gpu_when_closed()`, `WS_EX_TOOLWINDOW`, focusable (`no_activate = false`), and `HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover())`. When closed, Rune tears down its GPU surface so idle VRAM overhead is `0` and frame rate is `0 FPS`.
  - **Shared `SpotlightIndexer` + deterministic categories:** Extend `SpotlightEntry` in `crates/shell-win32/src/indexer.rs` with `category: AppCategory` (`All`, `Productivity`, `Utilities`, `Developer`, `Media`, `Social`, `Games`, `System`) classified once during indexing from Start Menu folder segments and keyword rules, and expose `list_apps_snapshot()` / `search_apps_localized(query, category, is_zh)` so opening the Apps Launcher never scans disk.
  - **Incremental icon decode & recent launches:** Decode visible grid tile icons lazily via `UiIconStore` (capped per batch to prevent open stutter) and persist up to 6 recent launches in `%APPDATA%\rune-mac-shell\apps_recent.json` (atomic write strictly on launch). Right-clicking a tile shows "Pin to Dock" / "Unpin from Dock", mutating `ShellRuntime`'s `PinStore` directly.
- **Rationale:** Sharing `SpotlightIndexer` avoids duplicating `MacDock`'s separate Start Menu / UWP scanner and preserves zero idle I/O; matching `"spotlight"`'s `release_gpu_when_closed()` lifecycle guarantees zero persistent VRAM cost when the browser is closed.

### 3. Multi-Monitor Secondary Docks via UI-Thread `rune::open_window` & `SecondaryDockManager`
- **Decision:**
  - **Multi-monitor enumeration (`crates/shell-win32/src/dpi.rs`):** Add `DisplayDescriptor { hmonitor: isize, metrics: MonitorMetrics, is_primary: bool }` and `enumerate_all_monitor_metrics() -> Vec<DisplayDescriptor>` via `EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor(MDT_EFFECTIVE_DPI)`.
  - **Per-monitor fullscreen detection (`crates/shell-win32/src/window_tracker.rs`):** Add `fullscreen_monitor_ids() -> Vec<isize>` checking visible non-shell fullscreen windows per display via `MonitorFromWindow` + `rect_covers_monitor`, replacing primary-only assumptions for Dock visibility.
  - **UI-thread dynamic lifecycle (`crates/shell-app`):** Introduce `SecondaryDockManager` storing `HashMap<isize, SecondaryDockInstance>`, where each instance holds:
    - unique Rune window key `format!("dock_secondary_{:x}_{}", hmonitor, generation)` (monotonic `generation: u64` eliminates key collisions during asynchronous teardown),
    - its own `WindowHandle` and `AppHandle<DockState>`,
    - its own `Arc<Mutex<DockCompositorState>>` (dedicated `HostBackdropController` + `ClickThroughSubclass` + `InteractiveHitRegions`),
    - independent `AutoHideState`, `fullscreen_hidden: bool`, and `DisplayDescriptor`.
  - **Debounced reconciliation (`400 ms`):** `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, and `ShellSettings::secondary_docks` toggles set an atomic `reconcile_due_at` deadline and wake the primary Dock poll loop. Exclusively on the UI thread (`dock_poll`), `SecondaryDockManager::reconcile` diffs live non-primary `DisplayDescriptor`s against active instances:
    - Added monitor → spawn via `rune::open_window(spec)` (`release_gpu_when_closed()`, `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, zero `SHAppBarMessage` / `ABE_BOTTOM`).
    - Changed geometry/DPI → call `DockCompositorState::reconfigure_layout` + `SetWindowPos` on that instance's HWND.
    - Removed monitor or `secondary_docks == false` → drop `HostBackdropController` + `ClickThroughSubclass`, call `WindowHandle::close()`, and remove from the map.
  - **Single-writer state broadcast & monitor-aware popovers:** Every secondary Dock forwards user interactions (clicks, drags, pin/unpin, context menu, Window Fan, Downloads Stack) to the single `ShellRuntime` with its originating `DisplayDescriptor`. `ShellRuntime` performs all persistent writes once and fans out read-only `DockState` updates to primary + all secondary `AppHandle<DockState>`s. `PopoverAnchor::AboveDock` gains `monitor: MonitorMetrics` so the single shared `PopoverWindow` relocates and DPI-scales cleanly above whichever monitor's Dock triggered it.
- **Rationale:** Using Rune's built-in UI-thread `rune::open_window` keeps every secondary Dock on the single shared `wgpu::Device` with identical DirectComposition `HostBackdrop` glass and `WM_NCHITTEST` click-through pipelines, avoiding separate processes or duplicated GPU contexts.

## Risks / Trade-offs

- **[Risk] Calling `rune::open_window` from a background Win32 hook or worker thread fails silently because `OPENED` is UI-thread-local** → **Mitigation:** Hook/settings threads only write an atomic `reconcile_due_at` timestamp and wake `dock_handle`; all `rune::open_window` and `WindowHandle::close` calls run strictly inside the UI-thread `dock_poll` callback, guarded by unit tests on pure diff/reconciliation planning.
- **[Risk] Reusing a Rune window key while a torn-down secondary Dock is still finishing close could drop a rapid reconnect** → **Mitigation:** Pair `hmonitor` with a monotonic `generation: u64` in every secondary Dock window key.
- **[Risk] Moving shared `PopoverWindow` between mixed-DPI monitors (e.g., 100% ↔ 150%) could miscompute physical bounds or DComp clip** → **Mitigation:** Store `monitor: MonitorMetrics` inside `PopoverAnchor::AboveDock` and recompute physical position, size, and `HostBackdropController::update_region` using `monitor.scale` before showing.
- **[Risk] Capturing thumbnails for many windows on Window Fan dwell could stall UI or spike GDI memory** → **Mitigation:** Execute `capture_window_bgra` on a single dedicated background job capped at `<= 8` cards (`<= 220×140 px`), reuse cached Genie pre-minimize snapshots for minimized windows, and drop stale completions via monotonic `fan_request_id`.
- **[Risk] Multi-monitor VRAM footprint across 3+ monitors** → **Mitigation:** Share one `wgpu::Device`, keep `0 FPS` when idle, and call `WindowHandle::hide()` / release surface when fullscreen hides a monitor's Dock or `secondary_docks` is off.
- **[Risk] Accidental AppBar/workarea regression on secondary monitors** → **Mitigation:** Extend `crates/shell-app/tests/architecture_lints.rs` to assert that secondary Dock modules contain zero references to `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA`.

## Migration Plan

- Add `secondary_docks: bool` (default `true`) and `show_apps_launcher: bool` (default `true`) with backward-compatible optional JSON defaults in `ShellSettings` (preserving seamless upgrade from Batch 1/2 `settings.json` files).
- Add `dock_window_fan_dwell_ms: u32` (default `400`) to `ShellMotionTunables` (`#[serde(default)]` preserves existing `motion_config.json` files transparently).
- Store recent Apps Launcher launches in a dedicated `%APPDATA%\rune-mac-shell\apps_recent.json` file; existing `dock_pins.json` files remain valid and gain `rune:apps` dynamically only when `show_apps_launcher == true` and not explicitly dismissed by the user.
