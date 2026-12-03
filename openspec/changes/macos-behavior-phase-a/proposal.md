# Proposal: Align `rune-mac-shell` with Authoritative macOS Sequoia / Tahoe Behavior

## Why

`rune-mac-shell` already establishes Apple Liquid Glass geometry, concentric squircle tokens, DirectComposition `HostBackdrop` rendering, and Explorer fail-safe guards, but several runtime interaction flows still diverge from authentic macOS behavior (for example, foreground Dock clicks, manual drag workarea boundaries, press-drag-release MenuBar tracking, live `Option` (`Alt`) alternates, hardcoded timings, and missing first-class `Reduce Motion` support). Aligning the shell with the verified macOS Sequoia / macOS 26 Tahoe behavior specification (`c:\Users\41688\Downloads\macOS桌面壳层操作与动画逻辑.md`) eliminates these Windows-style leaks and establishes a single deterministic, spec-driven behavioral contract.

## What Changes

- Introduce a 3-tier `motion_config` schema (`OfficialConstants`, `MeasuredDefaults`, `ShellMotionTunables`) with JSON hot-reload and first-class `Reduce Motion` tracking (`SPI_GETCLIENTAREAANIMATION`, `WM_SETTINGCHANGE`, and Control Center override).
- Replace partial Dock click handling with the full 6-branch macOS Dock left-click FSM, modifier matrix (`Alt+Click`, `Alt+Ctrl/Win+Click`, `Ctrl/Win+Click`), `450ms` long-press context menu, `WM_DROPFILES` drop-to-open, and external window click isolation.
- Enforce 3-state window geometry separation: dynamic non-cached `usable_desktop_rect()` exclusively for menu Fill/Tile/Center commands, `SPI_SETWORKAREA` excluding only the MenuBar so manual drags may enter the Dock zone under `HWND_TOPMOST` Dock glass, and true fullscreen overlay edge peek (`2 DIP` top / `4 DIP` bottom + delay).
- Upgrade MenuBar and overlay interactions: dual-mode click-sticky and press-drag-release MenuBar FSM, fixed dimmed disabled menu items, live `VK_MENU` (`Alt`) alternate items across Apple/Window/Dock menus, Clock `Alt+Click` Do Not Disturb toggle with moon indicator, Tahoe top-right non-activating mini Volume HUD, and global `Alt+~` (`VK_OEM_3`) same-app window cycling.
- Expand Control Center height from `338.0 DIP` to `400.0 DIP` in `tokens.rs`, `popover.rs`, and `docs/MACOS_DESIGN_BASELINE.md` to host the `Reduce Motion` and `Do Not Disturb` Bento toggles.

## Capabilities

### New Capabilities
- `motion-config`: Three-tier motion configuration, JSON hot-reload, dynamic window resize timing, and first-class Reduce Motion behavior across UI and compositor surfaces.
- `dock-interaction`: Six-branch Dock left-click activation FSM, modifier matrix (`Alt`, `Ctrl/Win`), `450ms` long-press menu, `WM_DROPFILES` drop-to-open, and external click window isolation.
- `window-geometry`: Three-state desktop geometry separation across menu-driven `usable_desktop_rect()` tiling, unobstructed manual drag under `HWND_TOPMOST` Dock, and fullscreen overlay peek.
- `menubar-gestures`: Dual-mode MenuBar press-drag-release FSM, fixed disabled items, live `VK_MENU` (`Alt`) alternate menus, Clock DND toggle, Tahoe mini Volume HUD, and global `Alt+~` window cycling.

### Modified Capabilities
<!-- None: no existing specs exist under openspec/specs/. -->

## Impact

- **`crates/shell-ui`**: `motion_config.rs` (new), `motion.rs`, `tokens.rs`, `i18n.rs`, `state.rs`, `dock.rs`, `menubar.rs`, `popover.rs`, `tests/snapshots.rs`.
- **`crates/shell-win32`**: `dock_click.rs` (new), `window_tracker.rs`, `controls.rs`, `interaction.rs`, `explorer_guard.rs`, `tests/macos_behavior_spec.rs` (new gate).
- **`crates/shell-compositor`**: `hit_test.rs`, `popover.rs`, `window_style.rs`, `lib.rs` (hotkeys, `WM_DROPFILES`, capture drag-tracking, live `VK_MENU`, `WM_SETTINGCHANGE`, Volume HUD overlay).
- **`crates/shell-app`**: `main.rs`, `state.rs`, `layout.rs`, `popovers.rs`, wiring all new events, hot-reload config, and DND/Reduce Motion state.
- **`docs/MACOS_DESIGN_BASELINE.md`**: Updated design constitution covering 3-tier motion, Dock/MenuBar/Geometry contracts, and `400.0 DIP` Control Center height.
