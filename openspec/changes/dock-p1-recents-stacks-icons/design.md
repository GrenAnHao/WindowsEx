# Design: Dock Batch 2 (P1) — Recent Apps, Downloads Stack, Icon Tiles & Custom Icons, and Sizing Polish

## Context

See `proposal.md` for motivation. Batch 2 builds directly on Batch 1's parametric `DockScaleMetrics`, `presence` slot animation, and `PinStore` ordering:
- `ShellSettings` in `crates/shell-win32/src/dock_store.rs` currently uses `schema_version = 3` and atomic JSON serialization with a custom zero-dependency JSON parser (`JsonCursor`).
- `crates/shell-win32/src/icons.rs` already decodes 256px straight/premultiplied RGBA icons via WIC/Shell/MRT and caches them in `IconCache` (`shell-app`'s `UiIconStore`).
- `crates/shell-app/src/popovers.rs` already hosts a single shared non-activating frosted-glass `PopoverWindow` (`WS_EX_NOACTIVATE`) with `PopoverAnchor::AboveDock`, so Downloads Stack menus reuse it with zero new HWNDs or GPU surfaces.
- `crates/shell-win32/src/explorer_guard.rs` already implements `capture_desktop_wallpaper_bgra` and `compute_bgra_mean_luma`, allowing zero-polling wallpaper luminance sampling without `MacDock`'s 30fps WGC screen capture.

## Goals / Non-Goals

**Goals:**
- Extend Dock layout cleanly to three visual zones (`Pinned` | `Recent + Running` | `Downloads Stack + Trash`) with automatic dual `1px` vertical dividers and symmetric `8.0 DIP` divider margins.
- Persist Recent Apps (`<= 3`), Downloads Stack settings, Squircle Icon Tiles toggle, Icon Overrides map, and Dock resting size / magnification factor atomically with backward-compatible migration from `schema_version = 3` to `4`.
- Normalize extracted app icons offline at decode time onto `n = 4.0` continuous squircle tiles (zero per-frame GPU/CPU shader overhead), while keeping custom user PNG overrides crisp and unmasked.
- Provide zero-I/O contrast-adaptive running dots driven only on startup and `WM_SETTINGCHANGE(SPI_SETDESKWALLPAPER)`.

**Non-Goals:**
- Thumbnail fan-stack icon synthesis on the Downloads folder icon (rendered with clean system folder icon; rich recent-file list lives in the glass popover).
- Live 30fps WGC per-window pixel readback under the Dock (DirectComposition `HostBackdrop` remains our hardware glass pipeline; dot contrast samples wallpaper luminance + active `FrostedBar`/theme state).
- Full macOS Settings app window (new toggles and sizing controls integrate cleanly into the Dock blank-area context menu, item context menus, and `settings.json` with hot-reload; Control Center remains compact at `400.0 DIP` unless expanded later).

## Decisions

### 1. Settings Schema v4 & Recent Apps Storage Separation
- **Decision:** Bump `SHELL_SETTINGS_SCHEMA_VERSION` from `3` to `4` in `crates/shell-win32/src/dock_store.rs`, adding optional-defaulted fields to `ShellSettings`:
  - `show_recents: bool` (default `true`)
  - `downloads_stack: bool` (default `true`)
  - `downloads_folder: Option<String>` (default `None` -> `FOLDERID_Downloads`)
  - `icon_tiles: bool` (default `true`)
  - `dock_icon_size_dip: u32` (default `44`, clamped `32..=72`)
  - `dock_magnify_percent: u32` (default `148` representing `1.48x`, clamped `100..=200`)
  - Keep `icon_overrides: HashMap<String, String>` and `recent_apps: Vec<RecentAppRecord>` in dedicated atomic JSON files (`%APPDATA%\rune-mac-shell\icon_overrides.json` and `dock_recents.json`) rather than overloading `settings.json`.
- **Rationale / Alternatives:** Keeping `dock_recents.json` separate prevents frequent app-quit events from rewriting user settings, mirrors existing `dock_pins.json` / `badge_seen.json` modularity, and keeps `ShellSettings` integer/boolean serialization clean and lossless.

### 2. Three-Zone Layout & Dual Vertical Dividers
- **Decision:** Generalize `compute_dock_pill_bounds_with_trash` and `dock_view` in `crates/shell-ui/src/dock.rs` to accept a `DockLayoutConfig { base_icon_dip, max_scale, pinned_count, trailing_utility_count }` where `trailing_utility_count` is `1` (Trash only) or `2` (Downloads Stack + Trash).
  - Divider 1 (between Pinned and Recent/Running): rendered iff `pinned_count > 0 && app_count > pinned_count`, `1px × (0.82 * effective_icon_dip)` with symmetric `8.0 DIP` margins.
  - Divider 2 (before Trailing Utilities): always rendered iff `app_count > 0`, separating apps from `[Downloads Stack?, Recycle Bin]`.
  - `DockOrderTracker::merge` appends persisted `recent_apps` (when `show_recents == true` and not already pinned) into the unpinned zone before active unpinned windows; if a recent app launches, it reuses the exact same `app_id` slot in place and sets `is_running = true`.

### 3. Offline Squircle Tile Normalization (`n = 4.0`) & Custom Icon Overrides
- **Decision:** Add `apply_squircle_tile(src: &IconRgba, out_px: u32) -> IconRgba` and `fit_custom_icon(src: &IconRgba, out_px: u32) -> IconRgba` in `crates/shell-win32/src/icons.rs`:
  - `apply_squircle_tile` uses superellipse exponent `n = 4.0` (matching `SQUIRCLE_EXPONENT` in `docs/MACOS_DESIGN_BASELINE.md`, rather than `MacDock`'s `5.0`) so icon tiles are mathematically concentric with the `n = 4.0` Dock pill!
  - Compute opaque bounding box (`alpha > 40`) and fill ratio (`alpha > 200`): if `aspect_diff <= 0.08 && fill > 0.84`, crop into the `n = 4.0` squircle mask; otherwise sample a 12-bin hue histogram (`sat >= 0.35`, coverage `>= 8%`) for a soft vertical gradient tile (top 10% tint -> bottom 26% tint; neutral `#FFFFFF -> #E6E7EC` for achromatic glyphs), composite glyph centered at `76%` scale, and add a subtle `1.5px` top-lit specular rim.
  - Add `pick_icon_file(owner_hwnd: isize) -> Option<PathBuf>` using COM `IFileOpenDialog` (`*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk`), invoked on a background STA thread so the main UI loop never blocks while the modal dialog is open.
  - Custom image overrides (`.png/.ico/.jpg/.bmp`) decode via WIC and run `fit_custom_icon` (transparent-margin trim + centered fit, no tile background), whereas executable overrides (`.exe/.dll/.lnk`) run `extract_icon_from_path`.
- **Rationale:** Performing tile synthesis once during icon extraction/caching costs zero per-frame GPU/CPU work and keeps Rune's texture atlas simple.

### 4. Downloads Stack Popover Reuse
- **Decision:** Add `PopoverContent::DownloadsStack { folder_path, items: Vec<DownloadsStackItem>, is_zh }` to `crates/shell-ui/src/popover.rs` and `list_recent_folder_items(dir: &Path, limit: usize) -> Vec<FolderStackEntry>` in `crates/shell-win32`.
  - Clicking the Downloads Stack icon enumerates the folder on a short background worker (avoiding UI thread disk stall on slow/network folders), populates the shared `PopoverWindow` anchored at `PopoverAnchor::AboveDock`, and opens clicked items via `open_path_safely`.
  - OLE `DropTarget` hit-testing maps the Downloads Stack slot to `DropZoneEffect::None`.

### 5. Zero-Polling Contrast-Adaptive Running Dots & Attention Bounce
- **Decision:**
  - Sample desktop wallpaper bottom-strip luminance once at startup and on `WM_SETTINGCHANGE(SPI_SETDESKWALLPAPER)` using existing `capture_desktop_wallpaper_bgra` + `compute_bgra_mean_luma`; apply hysteresis (`dark_dots = true` when `luma > 0.53`, switches back to `false` when `luma <= 0.45`) and pass `use_dark_running_dots: bool` into `DockState`.
  - In `crates/shell-win32/src/window_tracker.rs`, ensure `SHELLHOOK` checks exact `code == HSHELL_FLASH` (`0x8006`), apply a `5.0 s` per-app debounce in `ShellRuntime`, trigger `state.start_attention_bounce(slot)` (5 hops of `1.1 s` cycle with `0.5 s` sine hop + `0.6 s` pause, suppressed under `Reduce Motion` or when app is foreground), and call `runtime.peek_dock_for_ms(5500)` when auto-hidden.

## Risks / Trade-offs

- **[Risk] `IFileOpenDialog` spawned from Dock context menu could lock or freeze the UI thread if called synchronously** → **Mitigation:** Always spawn a dedicated short-lived STA worker thread for `pick_icon_file(0)`, then post the chosen path back to `ShellRuntime` to persist and hot-reload the icon texture.
- **[Risk] Configurable `dock_icon_size_dip` up to `72 DIP` changes `DOCK_PILL_HEIGHT_DIP` and `DOCK_WINDOW_HEIGHT_DIP` headroom** → **Mitigation:** Derive `pill_height = effective_icon_dip + 20.0` (`8 DIP` top + `12 DIP` bottom dot zone) and `dock_window_height = (effective_icon_dip * max_scale + 64.0).max(128.0)` dynamically in `ShellWindowLayout` and `DockCompositorState::reconfigure_layout`, updating `usable_desktop_rect()` dynamically per monitor.
- **[Risk] Slow or unreachable custom `downloads_folder` (e.g. disconnected network drive)** → **Mitigation:** Perform directory enumeration off the UI thread with graceful fallback to an empty/error row plus "Open in Explorer".

## Migration Plan

`ShellSettingsStore::load_or_default` reads `schema_version = 3` files seamlessly, filling all new v4 fields with conservative macOS defaults (`show_recents = true`, `downloads_stack = true`, `icon_tiles = true`, `dock_icon_size_dip = 44`, `dock_magnify_percent = 148`) and bumping `schema_version` on next save.
