# Proposal: Dock Batch 3 (P2) — Multi-Window Hover Fan, Dock Apps Launcher, and Multi-Monitor Secondary Docks

## Why

After Batch 1 (P0 interactions) and Batch 2 (P1 Recents, Stacks, Tiles & Sizing), power users with multi-window workflows and multi-monitor workstations still face three macOS parity gaps: switching among multiple windows of one app from the Dock requires right-clicking or `Alt+~` instead of hovering to pick a window visually, launching installed apps via mouse from the Dock requires invoking keyboard `Alt+Space` Spotlight rather than clicking a Dock Apps/Launchpad icon, and secondary monitors lack a floating Dock for local window management and bottom-edge peek. Batch 3 closes these advanced workflow gaps while preserving `rune-mac-shell`'s single GPU device, zero-I/O idle posture, and zero-`ABE_BOTTOM` safety guarantees.

## What Changes

- Add a **Multi-Window Hover Fan** triggered when hovering for a configurable dwell delay (`400 ms` default in `motion_config.json`) over any Dock icon with `>= 2` windows, presenting a frosted-glass window picker card above the icon where clicking activates visible windows or Genie-restores minimized windows.
- Add an optional **Apps Launcher** entry pinned on the Dock (virtual item `rune:apps` with a custom continuous-squircle 3×3 grid icon) that opens a macOS 26–style frosted-glass floating Apps window reusing `SpotlightIndexer` (instant typing search, Pinyin initials, category filter chips, recently launched row, and right-click "Pin to Dock" integration) without duplicating filesystem scans.
- Add optional **Multi-Monitor Secondary Docks** (`secondary_docks` setting, default `true` when `>= 2` monitors exist) that dynamically spawn, reconcile, and tear down independent floating DirectComposition Dock windows on secondary displays across hot-plug and DPI changes, with per-monitor fullscreen hiding, per-monitor DPI scaling, shared mirrored configuration (primary-only persistence writes), and strictly zero `ABE_BOTTOM` AppBar registration on any monitor.

## Capabilities

### New Capabilities
- `dock-window-fan`: Hover-dwell multi-window preview and selection flyout above multi-window Dock icons with Genie restore handoff and clean suppression during drags or context menus.
- `dock-apps-launcher`: Pinnable Dock Apps launcher icon and frosted-glass floating Apps browser window with category filtering, instant bilingual/Pinyin search, recent launches, and one-click Pin to Dock.
- `dock-multi-monitor`: Hot-pluggable floating Dock instances on secondary displays with per-monitor DPI/fullscreen independence, mirrored settings, and zero AppBar workarea intrusion.

### Modified Capabilities
<!-- None: no baseline specs exist under openspec/specs/ yet. -->

## Impact

- **`crates/shell-win32`**: `dpi.rs` (multi-monitor enumeration `enumerate_all_monitor_metrics()` with stable `HMONITOR` IDs and per-monitor DPI), `window_tracker.rs` (per-monitor fullscreen rect detection `fullscreen_monitor_id()`), `dock_store.rs` (`secondary_docks`, `show_apps_launcher`, recent launcher history), `indexer.rs` (category classification & incremental icon loading shared with Spotlight).
- **`crates/shell-compositor`**: `backdrop.rs`, `hit_test.rs` (multi-Dock `HostBackdropController` & `ClickThroughSubclass` instance management without sharing mutable HWND globals).
- **`crates/shell-ui`**: `motion_config.rs` (`dock_window_fan_dwell_ms`), `state.rs`, `dock.rs`, `popover.rs`, new `apps_launcher.rs` view (Apps grid, category chips, search header, keyboard & wheel scrolling, Reduce Motion compliance).
- **`crates/shell-app`**: `main.rs`, `layout.rs`, `state.rs`, `popovers.rs` (dynamic multi-window Rune lifecycle for secondary Docks and Apps launcher window, 400ms display hot-plug reconciliation, per-monitor fullscreen/auto-hide loops, Window Fan dwell coordinator).
- **Resource & Safety Redlines Preserved**: Shared single `wgpu::Device` across all secondary Docks and Apps window, zero `ABE_BOTTOM` on primary or secondary displays, GPU framebuffer release on hide/fullscreen, zero idle I/O and 0 FPS idle rendering.
