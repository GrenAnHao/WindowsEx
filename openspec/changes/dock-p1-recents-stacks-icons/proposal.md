# Proposal: Dock Batch 2 (P1) — Recent Apps, Downloads Stack, Icon Tiles & Custom Icons, and Sizing Polish

## Why

Once P0 core Dock interactions are complete, `rune-mac-shell`'s Dock still lacks several signature macOS Sequoia / Tahoe everyday features and visual refinements observed in `MacDock`: a dedicated Recent Apps section for quickly reopening recently quit unpinned apps, a Downloads folder stack beside the Recycle Bin, visual unification for heterogeneous Windows app icons via continuous squircle tiles and per-item custom icon overrides, user-configurable Dock resting size and magnification scale, and contrast-adaptive running dots with polished attention bouncing. Delivering these in Batch 2 elevates visual cohesion and daily productivity without compromising DirectComposition GPU glass or zero-I/O efficiency.

## What Changes

- Add an optional **Recent Apps** zone (up to 3 most recently quit unpinned apps, persisted under `%APPDATA%\rune-mac-shell\`) separated from Pinned apps by a dedicated vertical divider; launching a recent app reuses its slot in place, and context menus expose "Remove from Recents" plus a toggle to show/hide Recents.
- Add an optional **Downloads Stack** item immediately to the left of the Recycle Bin (defaulting to `FOLDERID_Downloads` with optional custom folder override); clicking opens a non-activating frosted-glass `PopoverWindow` listing the 15 most recently modified/created non-hidden items plus "Open in Explorer", and right-clicking offers Open / Remove from Dock.
- Add optional **Squircle Icon Tiles** (normalizing square icons with `n = 4.0` continuous superellipse masking and framing irregular transparent icons on dominant-hue soft gradient tiles) and per-item **Custom Icon Overrides** (`Change Icon…` via native `IFileOpenDialog` and `Reset Icon`, preserving user-supplied transparent PNG silhouettes without adding tile backgrounds).
- Expose user-configurable **Dock Icon Size** (`32..=72 DIP`, default `44.0 DIP`) and **Magnification Factor** (`1.0..=2.0`, default `1.48`) in `ShellSettings` with live hot-reconfiguration of concentric radii, pill dimensions, SwapChain bounds, and hit-test regions.
- Refine Dock visual polish: contrast-adaptive running dots with luminance hysteresis (strictly locked to the flat bottom baseline) and 5-second debounced `HSHELL_FLASH` attention bounce that temporarily peeks an auto-hidden Dock.

## Capabilities

### New Capabilities
- `dock-recents-zone`: Configurable Recent Apps section tracking up to 3 recently quit unpinned applications with in-place launch reuse, persistence, and automatic divider placement.
- `dock-folder-stacks`: Configurable Downloads folder stack beside the Recycle Bin with glass popover listing of recent files, Explorer handoff, and safe drag-drop rejection.
- `dock-icon-tiles-and-overrides`: Optional continuous squircle icon tile normalization and persistent per-app custom icon selection and reset.
- `dock-sizing-and-visual-polish`: Configurable live-applied Dock icon size and magnification settings, contrast-adaptive running indicators on a flat baseline, and debounced attention bounce with auto-hide peek.

### Modified Capabilities
<!-- None: no baseline specs exist under openspec/specs/ yet. -->

## Impact

- **`crates/shell-win32`**: `dock_store.rs` (`ShellSettings` schema v4 with `show_recents`, `downloads_stack`, `downloads_folder`, `icon_tiles`, `icon_overrides`, `dock_icon_size_dip`, `dock_magnify_scale`, plus recent apps persistence), `icons.rs` (continuous squircle tile generator, dominant-hue sampling, `IFileOpenDialog` icon picker, custom image decode), `controls.rs` / new folder stack helper (`SHGetKnownFolderPath(FOLDERID_Downloads)`, non-hidden top-15 listing).
- **`crates/shell-ui`**: `tokens.rs`, `state.rs`, `dock.rs`, `popover.rs`, `i18n.rs` (three-zone layout with dual vertical dividers, Downloads Stack slot & popover list view, dynamic size/magnify metrics, adaptive dot contrast, attention bounce phase).
- **`crates/shell-app`**: `main.rs`, `state.rs`, `layout.rs`, `popovers.rs` (recent-quit tracking, Downloads stack menu & actions, icon override reload, Control Center / Dock blank-area context menu toggles, live size/magnify reconfiguration).
- **`docs/MACOS_DESIGN_BASELINE.md`**: Document configurable Dock icon size/magnification bounds, dual-divider spacing, and squircle tile optical rules.
