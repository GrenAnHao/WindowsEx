# Apple macOS & Liquid Glass Design Baseline (`rune-mac-shell`)

> **Single Source of Truth:** All pixel/DIP dimensions, continuous squircle corner radii, optical rim falloffs, spring motion parameters, and verification redlines in this document are the supreme design constitution for `rune-mac-shell`. Every numeric constant MUST live in [`crates/shell-ui/src/tokens.rs`](../rune-mac-shell/crates/shell-ui/src/tokens.rs), [`crates/shell-ui/src/colors.rs`](../rune-mac-shell/crates/shell-ui/src/colors.rs), [`crates/shell-ui/src/motion.rs`](../rune-mac-shell/crates/shell-ui/src/motion.rs), and [`crates/shell-ui/src/motion_config.rs`](../rune-mac-shell/crates/shell-ui/src/motion_config.rs); UI components must never scatter magic numbers (use `.with_lab_override` for `Optical & Physics Lab` tuning).
> - Optical materials, 4-tier density ladder, arrowed-popover SDF, and accessibility: [`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md)
> - Runtime Desktop Shell contracts (Dock, Tray, Multi-Monitor, Launcher, WPN): [`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md)

---

## 1. Continuous Curvature & Corner Concentricity Law

- **Global Superellipse Exponent:** `SQUIRCLE_EXPONENT = 4.0` (continuous $G^2$ squircle; never semicircular stadium pills `height / 2` unless explicitly capsule-typed).
- **Official Vector Assets:** Official `24×24` centered-`viewBox` SVG icons and system cursors (`Pointers`) must never be replaced with font glyphs or hand-drawn geometric shapes.
- **Concentricity Equation:** Every nested container pair MUST satisfy:
  $$|R_{\text{outer}} - (R_{\text{inner}} + \text{Padding})| \le 1.0\text{ DIP}$$

| Surface / Pair | $R_{\text{outer}}$ (DIP) | $R_{\text{inner}}$ (DIP) | Padding (DIP) | Error (DIP) |
|---|---:|---:|---:|---:|
| MenuBar Outer Frame -> Active Capsule | `14.0` | `12.0` | `2.0` | `0.0` |
| Floating Dock Pill -> Dock App Icons | `18.0` | `10.0` | `8.0` | `0.0` |
| Popover / Context Menu -> Selected Row | `12.0` | `8.0` | `5.0` | `1.0` |
| Control Center Outer -> Bento Module (`*`) | `20.0` | `11.0` | `10.0` | `1.0` |
| Control Center Module -> Nested Toggle Row | `11.0` | `7.0` | `4.0` | `0.0` |
| Control Center Module -> Language Segment | `11.0` | `8.0` | `3.0` | `0.0` |
| Spotlight Container -> Selected Result Row | `16.0` | `10.0` | `6.0` | `0.0` |
| Tahoe Mini Volume HUD -> Icon Medallion | `14.0` | `6.0` | `8.0` | `0.0` |
| Window Fan Outer -> Preview Card | `16.0` | `8.0` | `8.0` | `0.0` |
| Apps Launcher Outer -> App Grid Tile | `20.0` | `10.0` | `10.0` | `0.0` |
| Desktop Toast Banner -> Leading App Icon | `20.0` | `8.0` | `12.0` | `0.0` |

> `(*)` **Design Reconciliation Note (Control Center):** Setting inner module radius to `11.0 DIP` preserves the exact `20.0 DIP` outer radius and `10.0 DIP` outer padding while strictly satisfying the `<= 1.0 DIP` Concentricity Law (`|20.0 - (11.0 + 10.0)| = 1.0 <= 1.0`, whereas `12.0 DIP` would produce a `2.0 DIP` error).

---

## 2. Per-Component Layout & Interaction Specifications

### 2.1 MenuBar
- **Height:** `28.0 DIP`
- **Horizontal Safe Margin:** `12.0 DIP` (left & right)
- **Inner Trigger / Tray Capsule:** Trigger capsule height `24.0 DIP` (`2.0 DIP` top/bottom inset, full-capsule effective corner radius `12.0 DIP`, `MENUBAR_HIGHLIGHT_RADIUS_DIP = 100.0`); System Tray icon slots `24.0 × 22.0 DIP` (see [`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md#4-原生系统托盘shell_notifyicon双区菜单栏与只读旁路tray-readonly-tap)).
- **Dual Backdrop Modes (`MenuBarBackdropMode`) & Adaptive Legibility (WWDC25 219 / 310):**
  - `TahoeTransparent` (default when desktop or non-top-touching windows are visible and `Reduce Transparency` is off): transparent bar with a whisper-subtle vertical legibility scrim (`rgba(0,0,0, 0.16 -> 0.0)` on dark wallpapers / `rgba(255,255,255, 0.16 -> 0.0)` on bright wallpapers), automatic top-strip wallpaper luminance polarity (`> 0.56` switches ink to high-contrast dark, `<= 0.48` restores white ink, reusing the single zero-poll startup/`SPI_SETDESKWALLPAPER` capture), subtle `1px` specular capsule border on hover/active triggers, and `HostBackdrop` visual hidden.
  - `FrostedBar` (auto-enabled when a maximized window touches the top bar, manually toggled, or forced when OS `Reduce Transparency` is active): DirectComposition `HostBackdrop` (`blur_sigma = 20.0`, `saturation = 1.42`) + vertical Liquid Glass sheen fill + `1px` bottom hairline (`rgba(255, 255, 255, 0.08)`), degrading to a solid high-contrast opaque fill (`HostBackdrop` hidden) under `Reduce Transparency`.
- **Tabular Clock, DND & Telemetry Numerals:** All numeric readouts (clock, volume %, `MEM %`, battery %) enforce `'tnum' 1` (Tabular Figures) and stable layout boxes so digit changes never cause horizontal jitter of left-adjacent tray icons. `Alt+Left-Click` on the Clock toggles Do Not Disturb without opening Notification Center and renders a crisp monochrome moon glyph immediately left of the date/time string while active.
- **Dual-Mode Gesture FSM & Live Option (`Alt`) Alternates:**
  - *Mode 1 (Click-Release `< 400 ms`):* stays open in sticky mode; hovering adjacent MenuBar titles switches menus seamlessly.
  - *Mode 2 (Press-Drag-Release):* dragging from MenuBar title into `PopoverWindow` highlights enabled items live; releasing over an enabled item runs confirmation flash + command, while releasing outside or over a disabled item cancels with zero commands executed.
  - *Fixed Disabled Items:* unavailable menu items stay rendered dimmed in-place (never removed/hidden) and ignore hover/click.
  - *Live `VK_MENU` (`Alt`) Alternates:* holding `Alt` swaps `` About -> `System Information…` (`msinfo32.exe`) and removes power/logout confirmation ellipses; `Window` Close/Minimize -> `Close All Windows`/`Minimize All Windows`; `Dock` Hide -> `Hide Others` and Quit -> red destructive `Force Quit`.
  - *Global `Alt+~` (`VK_OEM_3`) Window Cycling:* cycles strictly across same-app, visible, non-minimized (`!IsIconic`), non-hidden, non-fullscreen windows of the foreground application (`Alt+Shift+~` reverses).

### 2.2 Floating Dock
- **Configurable Resting Icon Size & Magnification:**
  - User-configurable baseline icon size: `32.0..=72.0 DIP` (default `44.0 DIP`, clamped in `ShellSettings` v4 and `DockLayoutConfig`), with automatic screen-width overflow auto-shrink down to `DOCK_MIN_ICON_SIZE_DIP = 24.0 DIP` (`>= 16.0 DIP` screen edge margin and `>= 20.0 DIP` transparent outer shadow headroom).
  - User-configurable hover magnification scale: `1.00..=2.00` (default `1.48x`, `100..=200%`); setting `1.00` cleanly disables fisheye magnification and horizontal capsule expansion while preserving tooltips and clicks.
  - Inter-icon gap scales proportionally (`6.0 DIP` at `44.0 DIP`, `~0.136 * effective_icon_dip`), icon corner radius scales smoothly while obeying `|R_outer - (R_inner + Padding)| <= 1.0 DIP` (`n = 4.0` continuous superellipse at every size).
- **Padding & Dynamic Capsule / Window Geometry:**
  - Top padding `pad_top_dip = 8.0 DIP` stays constant across the full `32.0..=72.0 DIP` user-configurable range (scaling down toward `6.0 DIP` only in the `< 32.0 DIP` overflow auto-shrink band, so `pill_height = effective_icon_dip + 20.0` holds cleanly at `32.0 DIP`), symmetric left/right end-cap padding (`10.0 DIP` at `44.0 DIP`), bottom dot zone `12.0 DIP` (`4.0 DIP` icon-to-dot gap + `4.0 x 4.0 DIP` running dot + `4.0 DIP` dot-to-bottom pad).
  - Resting capsule height: `pill_height = effective_icon_dip + 20.0` (`64.0 DIP` at default `44.0 DIP` resting icons), outer continuous squircle corner radius `pill_radius = icon_radius + pad_top` (`18.0 DIP` at `44.0 DIP`), floating `6.0 DIP` above the screen bottom edge.
  - Overlay window headroom height: `dock_window_height = (effective_icon_dip * max_scale + 94.0).max(128.0).ceil()` (`DOCK_WINDOW_HEIGHT_DIP = 160.0 DIP` at default `44.0 DIP / 1.48x`, including `POPOVER_SHADOW_MARGIN_DIP = 36.0 DIP` top shadow headroom + same-canvas arrowed Tooltip), bottom-anchored to the display so peak magnified icons and hover tooltips never clip and all 4 outer `1px` canvas borders stay `Alpha == 0`.
- **Three-Zone Architecture & Dual Vertical Dividers:**
  - **Zone 1 (`Pinned`):** Pinned application slots (`0..pinned_count`) in strict `dock_pins.json` order; horizontal drag-to-reorder and upward `> 60.0 DIP` drag-out unpin are strictly confined to Zone 1.
  - **Divider 1 (`Pinned` | `Recent + Running`):** `1.0 px` vertical line (`~0.82 * effective_icon_dip` tall, `36.0 DIP` at `44.0 DIP`) with symmetric `8.0 DIP` horizontal clearance on left and right, rendered **iff** `pinned_count > 0 && app_count > pinned_count`.
  - **Zone 2 (`Recent + Running`):** Up to 3 MRU recently quit unpinned applications (`dock_recents.json`, no running dot when idle; launching reuses the exact same `app_id` slot in place without jumping) followed by other unpinned running applications sorted ascending by monotonic `first_seen_seq`.
  - **Divider 2 (`Apps` | `Trailing Utilities`):** `1.0 px` vertical line with symmetric `8.0 DIP` clearance on left and right, rendered **iff** `app_count > 0`.
  - **Zone 3 (`Downloads Stack? + Recycle Bin`):** Optional Downloads folder stack (immediately left of Recycle Bin, left-click opens the shared non-activating frosted-glass `PopoverContent::DownloadsStack` listing up to 15 newest visible items + "Open in Explorer", right-click offers Open / Remove from Dock, OLE file drop explicitly returns `DROPEFFECT_NONE`) plus live Recycle Bin.
- **Offline `n = 4.0` Continuous Squircle Icon Tiles & Custom Icon Overrides:**
  - When `icon_tiles = true`, extracted application icons are normalized offline at decode time onto `n = 4.0` continuous superellipse tiles (`SQUIRCLE_EXPONENT = 4.0`, zero per-frame GPU overhead) with unified soft drop shadow (outer `1px` perimeter strictly `Alpha == 0`) and `1.5 px` top-lit specular hairline rim:
    - *Full-bleed square glyphs* (`aspect_diff <= 0.08 && opaque_fill > 0.84`): clipped directly into the centered `n = 4.0` superellipse mask.
    - *Irregular transparent glyphs*: 12-bin dominant-hue sampler (`saturation >= 0.35`, coverage `>= 8%`) generates a soft vertical tinted gradient tile (`10% -> 26%` tint; neutral `#FFFFFF -> #E6E7EC` for achromatic glyphs) and composites the glyph centered at `76%` scale.
  - User-supplied custom image overrides (`.png`, `.ico`, `.jpg`, `.jpeg`, `.bmp` via background-STA `IFileOpenDialog`, persisted in `icon_overrides.json`) bypass tile synthesis via `fit_custom_icon` (transparent-margin trim + aspect-preserving centered fit, unobstructed silhouette); utility icons (Downloads Stack, Recycle Bin) likewise remain unmasked.
- **Contrast-Adaptive Flat Running-Indicator Baseline & Debounced Attention Bounce:**
  - Circular `4.0 x 4.0 DIP` running dots remain locked to the straight bottom baseline (`<= 1px` vertical centroid drift during magnification and bounce); vertical lift/bounce applies strictly to the icon element.
  - Wallpaper bottom-strip luminance is sampled strictly on startup and `WM_SETTINGCHANGE(SPI_SETDESKWALLPAPER)` (zero idle polling) with hysteresis (`> 0.53` switches to high-contrast dark dot fill; `<= 0.45` restores light `#D8FFFFFF` fill).
  - Exact `HSHELL_FLASH` (`0x8006`, rejecting bare `HSHELL_REDRAW` and foreground noise) triggers a 5-hop attention bounce (`1.13 s` cycle = `580 ms` gravity-sine hop + `0.55 s` pause, `5.0 s` per-app debounce, suppressed under `Reduce Motion` or when active, smoothly finishing on activation; full hidden-Dock peek contract in [`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md#12-不可变固定槽位平坦运行点与隐藏态反馈)).
- **Six-Branch Left-Click FSM, Modifiers, Drops & External Isolation:**
  - *Left-Click FSM:* (1) Not running -> launch + optional launch bounce (if enabled, not foreground, Reduce Motion off); (2) Background `>= 1` unminimized -> unhide if hidden, raise ALL unminimized windows preserving relative Z-order, focus most recent as Key, keep minimized untouched; (3) Foreground -> collapse/minimize visible windows via Genie (or reopen no-op when headless/non-minimizable); (4) All `IsIconic` minimized -> restore & focus ONLY 1 most recently minimized window; (5) Running 0 top-level windows -> reopen; (6) Hidden/other-space -> unhide & focus.
  - *Modifiers & Gestures:* `Alt+Click` on foreground -> hide app windows (fail-safe tracked in `ExplorerGuard`) & switch to previous app; `Alt+Ctrl/Win+Click` -> focus target & hide all other normal apps; `Ctrl/Win+Click` -> `SHOpenFolderAndSelectItems`; `450 ms` long-press without drag -> Dock context menu; OLE `IDropTarget` / `WM_DROPFILES` -> open dropped files with target app (triggering launch bounce when non-running and Reduce Motion is off), recycle on Trash, and deny (`DROPEFFECT_NONE`) on Downloads Stack.
  - *External Click Isolation:* Clicking directly on a background window outside the Dock activates and raises ONLY that single window (never group-raises sibling windows).

### 2.3 Popover / Context Menu
- **Geometry:** Width `196.0..=320.0 DIP`, outer radius `12.0 DIP` (`POPOVER_MENU_CORNER_RADIUS_DIP`), container padding `5.0 DIP`, selected row radius `8.0 DIP` (`|12.0 - (8.0 + 5.0)| = 1.0 <= 1.0`).
- **Row Metrics:** Standard row height `24.0 DIP`, leading checkmark gutter `18.0 DIP` (`POPOVER_MENU_ICON_SLOT_WIDTH_DIP = 20.0 DIP`, rendering `✓` when checked and blank when unchecked — never `○` radio circles), main font `13.0 DIP`, right shortcut `12.0 DIP` (`rgba(255, 255, 255, 0.45)`), separator slot height `11.0 DIP` (`POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP`, centered `1px` line `rgba(255, 255, 255, 0.10)`).
- **Confirmation Flash:** Clicking an enabled menu item executes **`45ms` highlight OFF -> `45ms` highlight ON -> `100ms` fadeout** before closing and dispatching.

### 2.4 Control Center
- **Outer Shell:** Fixed `320.0 x 462.0 DIP` (`CONTROL_CENTER_WIDTH_DIP = 320.0`, `CONTROL_CENTER_TOTAL_HEIGHT_DIP = 462.0`), outer radius `20.0 DIP`, padding `10.0 DIP`, Bento card gap `8.0 DIP`, inner module radius `11.0 DIP`.
- **Module Sizes (`10 + 178 + 8 + 54 + 8 + 68 + 8 + 68 + 8 + 42 + 10 = 462.0 DIP`):**
  - Row 1 Bento block (`CC_BENTO_ROW1_HEIGHT_DIP = 178.0 DIP = 54 * 3 + 8 * 2`): Left = 3-row Connectivity Card (`Wired` / `Wireless` / `Bluetooth`, `146.0 x 178.0 DIP`, each row `54.0 DIP`, `32.0 x 32.0 DIP` circular toggle zone, `4.0 DIP` inner pad, `7.0 DIP` row radius); Right = 3 stacked Bento toggle tiles (`Auto-Hide` / `Desktop Icons` / `Do Not Disturb`, `146.0 x 54.0 DIP` each with `28.0 x 28.0 DIP` circular medallion, `#0A84FF` active).
  - Row 2 Bento 2-tile row (`CC_BENTO_ROW2_HEIGHT_DIP = 54.0 DIP`): `Reduce Motion` + `Energy Saver` (`146.0 x 54.0 DIP` each).
  - Full-width Sound & Now Playing cards (`CC_FULL_CARD_WIDTH_DIP = 300.0`, `CC_FULL_CARD_HEIGHT_DIP = 68.0 DIP` × 2).
  - Bottom footer row (`CC_FOOTER_HEIGHT_DIP = 42.0 DIP`): Telemetry card `196.0 DIP` + `8.0 DIP` gap + Language card `96.0 DIP`.
  - Morphing Floating Sheets (`CC_FLOATING_SHEET_WIDTH_DIP = 306.0`, radius `22.0 DIP`, backdrop scale `0.96`, scrim `0.40`, pull-down `12.0 DIP` / push-up `14.0 DIP`).

### 2.5 Tahoe Mini Volume HUD
- **Geometry & Tokens:** Fixed `228.0 x 44.0 DIP`, outer continuous squircle radius `14.0 DIP` (`6 + 8 = 14`), padding `12.0 DIP` horizontal / `8.0 DIP` vertical, `16.0 DIP` speaker icon inside `6.0 DIP` medallion, `6.0 DIP` height (`3.0 DIP` radius) level bar track, anchored `8.0 DIP` below the MenuBar and `12.0 DIP` inset from the right screen edge.
- **Placement & Window Style:** Top-right overlay positioned directly beneath the Control Center anchor (`HWND_TOPMOST`, `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT`), never stealing keyboard focus.
- **Behavior:** Triggered on system volume/mute key changes or MenuBar wheel scroll; displays compact icon + percentage/level bar for `volume_hud_hold_ms` (`1200 ms`) then fades over `volume_hud_fade_ms` (`250 ms`), or `<= 80 ms` pure opacity fade under Reduce Motion.

### 2.6 Spotlight
- **Outer Shell:** Fixed width `680.0 DIP`, horizontally centered, top edge at `20%` of monitor height, outer radius `16.0 DIP`.
- **Metrics:** Search bar height `52.0 DIP` (font `20.0 DIP`), list container padding `6.0 DIP`, result row height `36.0 DIP`, selected row radius `10.0 DIP` (`10 + 6 = 16`), result icon `24.0 x 24.0 DIP`.
- **Focus & Search:** When a calculator expression matches, default focus locks on the calculator banner (`Enter` copies directly; `Down` moves into the application result list). Supports Chinese display names and Pinyin initial acronym search (e.g. `wx` -> `微信`, `jsq` -> `计算器`).

### 2.7 Dock Multi-Window Hover Fan (`PopoverContent::WindowFan`)
- **Trigger & Seam Grace:** Hovering a Dock app icon with `>= 2` open windows opens the non-activating (`WS_EX_NOACTIVATE`) preview flyout at most once per visit after `dock_window_fan_dwell_ms` (`400 ms` default in `ShellMotionTunables`). Moving across the gap from the Dock slot to the flyout card is protected by a `150 ms` seam-crossing grace window (`WINDOW_FAN_SEAM_GRACE_MS`); starting a Dock drag, clicking, opening a context menu, or pressing `Escape` dismisses immediately without reopening until the pointer leaves and re-enters that icon. Single-window (`<= 1`), non-running, and virtual `rune:apps` icons never open a Window Fan.
- **Concentric Geometry & Cards:** Outer radius `16.0 DIP`, padding `8.0 DIP`, inner card radius `8.0 DIP` (`8 + 8 = 16`, `0.0 DIP` concentricity error), horizontal row capped at `WINDOW_FAN_MAX_CARDS = 8` cards (`<= 220 x 140 px` downscaled straight-alpha RGBA thumbnails). Cards render immediately on frame 0 using cached app-icon fallbacks while a single bounded background worker hydrates visible window thumbnails (`capture_window_rgba_thumbnail`) and minimized window snapshots (cached `GenieSnapshotCache` previews) guarded by a monotonic `fan_request_id`.
- **Selection & Reduce Motion:** Clicking a visible card focuses that exact window (`focus_specific_hwnd`); clicking a minimized card restores it via the Genie actor without disturbing sibling windows. Under `Reduce Motion`, the flyout opens via a `<= 80 ms` pure opacity fade with zero spatial scaling.

### 2.8 Dock Apps Launcher (`rune:apps` & `"apps_launcher"` Window)
- **Virtual Dock Pin:** Seeded at index `0` in `dock_pins.json` (`app_id = "rune:apps"`) when `show_apps_launcher = true` (default), rendered as a crisp `n = 4.0` continuous squircle 3×3 grid glyph; supports drag-reorder and drag-out unpin (updating `show_apps_launcher = false`), never shows a running dot, never bounces, and rejects OLE file drops (`DROPEFFECT_NONE`). Right-clicking offers a compact 2-item menu (`Open Apps` / `Remove from Dock`).
- **Frosted-Glass Floating Grid:** Dedicated focusable (`WS_EX_TOOLWINDOW`, `.windowless().release_gpu_when_closed()` -> `0 VRAM / 0 FPS` idle) `698.0 x 540.0 DIP` window (including a dedicated `14.0 DIP` right-edge interactive draggable scrollbar gutter) with outer radius `20.0 DIP`, outer padding `10.0 DIP`, and app tile radius `10.0 DIP` (`10 + 10 = 20`), circular rounded `HostBackdrop` inset `0.5px` inside the `20 DIP` transparent shadow margin, native Rune GPU smooth scrolling with macOS Tahoe soft scroll-edge feathering (`ScrollFade::feather(18.0)`), uniform `256px -> 128px` `apply_squircle_tile` normalized `48.0 DIP` icons, dismissed automatically by `FocusDismissSubclass` (`WA_INACTIVE`) or `Escape`.
- **Four-Source Catalog, Recents & Pin Sync:** Sourced via `SpotlightIndexer::default_scan_roots()` (`SHGetKnownFolderPath` across `CommonPrograms`/`Programs` recursive and `Desktop`/`PublicDesktop` `Depth = 1`, STA 4-tier HD icon pipeline + `ICON_CACHE_VERSION = 2` + `SHIL_JUMBO` normalization; full spec in [`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md#3-apps-launcher-四源目录与-sta-四级高清图标管线)), supports 8 localized category chips + real-time substring & Pinyin initial search (non-empty search overrides category chips), persists up to `6` MRU launches in `%APPDATA%\rune-mac-shell\apps_recent.json` (written on launch only), and supports right-clicking any tile to Pin/Unpin in `PinStore` live without closing.

### 2.9 Multi-Monitor Cardinality (`N` MenuBars + `1` Singleton Migrating Dock)
- **Strict Cardinality:** Hides native `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` across displays; spawns `N` independent per-monitor `MenuBar` instances (`1.0` foreground / `0.55` inactive dimming, reconciled with `MULTI_MONITOR_RECONCILE_DEBOUNCE_MS = 400 ms`) while maintaining **strictly ONE global singleton `Dock` (`HWND` + `wgpu` Swapchain)** tracked by `active_dock_monitor` (migrating via `EdgeSummonGate`; `0 ms` fallback to primary on `WM_DISPLAYCHANGE` hot-unplug). Full topology, `EdgeSummonGate`, per-`HMONITOR` `MonitorWindowMode`, and 6-gate fullscreen contract live in [`docs/SHELL_BEHAVIOR_CONTRACT.md`](SHELL_BEHAVIOR_CONTRACT.md#5-多显示器基数n-menubars--1-单例迁移-dock).
- **Monitor-Aware Popovers & Zero AppBar Redline:** All overlays (context menus, Control Center, Downloads Stack, Window Fan, Apps Launcher, Spotlight, Toast Banner) anchor on the triggering monitor's bounds and DPI scale (including negative origins and mixed-DPI setups). Dock never calls `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA`.

---

## 3. Liquid Glass Material Hierarchy, Edge Optics & Accessibility (Apple HIG / WWDC25 219·356·310·323)

> Detailed engineering matrix, accessibility protocols, code-to-spec index, and new-surface admission checklist: [`docs/APPLE_LIQUID_GLASS_SPEC.md`](APPLE_LIQUID_GLASS_SPEC.md).

- **Prohibited:** Thick uniform grey-white outlines around glass surfaces, flat muddy opaque cards stacked inside translucent panels, or ignoring OS `Reduce Transparency`.
- **Two Functional Liquid Glass Variants + Accessible Solid Fallback (`GlassMaterialVariant`):**
  1. **`Clear` (`BackdropStyle::clear_glass()` — Floating Dock, Frosted MenuBar, Volume HUD):** `blur_sigma = 20.0`, `saturation = 1.42`, subtle top-to-bottom luminous optical gradient (`rgba(26, 27, 34, 0.26)` top -> `rgba(16, 16, 20, 0.22)` bottom in dark mode; `rgba(252, 252, 255, 0.42) -> rgba(240, 241, 246, 0.32)` in light mode).
  2. **`Regular` (`BackdropStyle::regular_glass()` — Popovers, Control Center, Apps Launcher, Spotlight):** `blur_sigma = 26.0`, `saturation = 1.50`, deeper legibility tint with top-lit vertical gradient (`rgba(46, 48, 60, 0.58) -> rgba(34, 36, 46, 0.52)` for Popovers/Control Center/Apps Launcher; `rgba(40, 42, 54, 0.68) -> rgba(30, 32, 42, 0.62)` for Spotlight). Inner Bento cards use subtle top-lit gradient borders (`0.16` top -> `0.05` bottom in dark mode; `0.22 -> 0.08` active) instead of heavy uniform strokes.
  3. **`ReducedTransparency` (OS `EnableTransparency == 0` or `SPI_GETHIGHCONTRAST` live via `WM_SETTINGCHANGE`):** Replaces translucent glass with crisp high-contrast matte fills (`rgba(28, 29, 36, 0.95)` dark / `rgba(246, 247, 250, 0.97)` light), hides DirectComposition `HostBackdrop` blur, forces MenuBar from `TahoeTransparent` to solid opaque mode, and elevates perimeter contrast borders.
- **Required Top-Lit Specular Rim (`<= 1.0px` physical):**
  - Top edge alpha: `0.22` (Dock / Clear) / `0.20` (Popover / Regular)
  - Left/right side alpha: `0.04`
  - Bottom edge alpha: `0.07`
  - Outer contrast ring (`1px / scale`): `rgba(0, 0, 0, 0.26)` on Dock; `rgba(0, 0, 0, 0.28)` (dark) / `0.14` (light) on Popovers/Cards (`0.68` / `0.32` under Reduce Transparency).
  - Floating two-layer shadows (`apply_floating_elevation_shadow`, `POPOVER_SHADOW_MARGIN_DIP = 36.0 DIP`, `POPOVER_SOFT_CLIP_EDGE_DIP = 12.0`, `POPOVER_SOFT_CLIP_BOTTOM_DIP = 14.0`): `FloatingElevation::Popover` `(0, 7, 10.5, 0.24) + (0, 1.5, 2.5, 0.12)`; `FloatingElevation::Panel` `(0, 9, 12.5, 0.28) + (0, 2.0, 3.0, 0.13)` (`0.72x` in light mode) so Gaussian decay finishes cleanly before soft clip.
- **Scroll Edge Effect (`NSScrollEdgeEffectStyle`):** Scrollable content gliding beneath pinned glass headers/footers uses soft linear feathering (`ScrollFade::feather(18.0)` in Apps Launcher) that ramps smoothly with hidden scroll extent.

---

## 4. Calibrated Physics Motion & Continuous Analytical Integral Dock Fisheye

### 4.1 Continuous Analytical Integral Fisheye Model (`X(u)`)
- Enter/exit envelope `envelope_alpha` (`0.0 <-> 1.0`) is driven by strictly critically damped Rune analytic springs `SPRING_DOCK_ENVELOPE` / `SPRING_DOCK_ENVELOPE_ENTER` (`T = 0.13s, zeta = 1.00`) and `SPRING_DOCK_ENVELOPE_EXIT` (`T = 0.15s, zeta = 1.00`).
- Horizontal pointer sweep integrates continuously along $u \in [0, L]$ (including dividers `L_div = 13.0 DIP`, influence radius `DOCK_FISHEYE_RADIUS_DIP = 168.0 DIP`) so icons outside the influence radius and far capsule ends remain **`0.000 px` motionless**, using `f32` subpixel coordinates without `.round()` and mipmapped linear icons inside a pre-allocated max-capacity Dock `HWND` (`0` `SetWindowPos` / `surface.configure` during hover, VSync-batched mouse sampling, same-pass `0 ms` hard-snapped arrowed `TooltipPill`, expanded edge hysteresis `16 / 28 / 12 DIP`).
- Capsule height stays locked at `E_icon + 20.0 DIP` (`64.0 DIP` at default `44.0 DIP`) while magnified icons stay strictly bottom-anchored `4.0 DIP` above the running dot baseline (`offset_y = 0.0`) and grow upward out of the capsule; `TooltipPill` tracks `10.0 DIP` (+ `6.0 DIP` arrow clearance) above the magnified icon's top edge.

### 4.2 Global Spring & Transition Presets (`crates/shell-ui/src/motion.rs`)
All springs preserve instantaneous velocity on mid-flight target interruption (`retarget`, zero snap/reset). Point-click buttons (`Button`, `IconButton`, theme toggles) use single-pipeline critically damped springs (`zeta = 1.00`, snap-and-freeze at `< 0.002`) with locked Flex bounds and integer-aligned vector icons (zero dual-shader branching on `is_animating` / `|val - target| > eps`).

| Constant | Parameters | Role |
|---|---|---|
| `SPRING_DOCK_ENVELOPE` (`_ENTER` / `_EXIT`) | `T = 0.13s` / `0.15s, zeta = 1.00` | Dock hover enter/exit fisheye envelope (critical damping) |
| `SPRING_DOCK_ENTER` | `T = 0.23s, zeta = 0.87` | Dock reveal (`< 1.2%` breathing overshoot) |
| `SPRING_DOCK_EXIT` (`SPRING_DOCK_AUTOHIDE`) | `T = 0.24s, zeta = 1.00` | Dock Smart Auto-Hide / dodge retraction (zero overshoot) |
| `SPRING_DOCK_MIGRATE_RETRACT` / `_PRESENT` | `0.095s, ζ = 1.00` / `0.21s, ζ = 0.86` | Cross-monitor singleton Dock handoff |
| `SPRING_DOCK_TOOLTIP_GLIDE` | `T = 0.14s, zeta = 1.00` | Dock TooltipPill glide (same-pass `0 ms` snap on Dock) |
| `SPRING_FULLSCREEN_SLIDE` | `T = 0.26s, zeta = 1.00` | MenuBar & Dock fullscreen slide (`300ms` settle) |
| `SPRING_TRAY_EXPAND` / `SPRING_TRAY_REORDER` | `0.18s, ζ = 0.94` / `0.14s, ζ = 0.95` | Dual-zone System Tray expand & drag sibling displacement |
| `SPRING_TOAST_ENTER` / `_EXIT` / `_REFLOW` | `0.22s, ζ=0.92` / `0.14s, ζ=1.00` / `0.20s, ζ=0.95` | Desktop WPN Toast Banner entrance, exit & stack reflow |
| `SPRING_PANEL_POP` / `SPRING_CC_FLOATING_SHEET` | `0.20s, ζ = 0.92` / `0.22s, ζ = 0.94` | Control Center / Spotlight (`scale 0.96 -> 1.0`) & floating sheets |
| `SPRING_GLASS_PRESS_DOWN` / `_RELEASE` | `0.10s, ζ = 1.00` / `0.092s, ζ = 1.00` | Interactive Liquid Glass press swell & monotonic release |
| `SPRING_MENUBAR_POLARITY` / `_FOCUS` | `0.28s, ζ = 1.00` / `0.18s, ζ = 1.00` | MenuBar wallpaper polarity blend & inactive display dimming (`0.55`) |
| `TRANSITION_MENU_OPEN` | `T = 0.08s, zeta = 1.00` | Fresh MenuBar / context menu open |
| `TRANSITION_MENU_HOVER_SWITCH` | `0.00s` (`Spring::NONE`) | Instant horizontal MenuBar hover-to-switch |

### 4.3 Three-Tier Motion Architecture & Reduce Motion (`crates/shell-ui/src/motion_config.rs`)
All timing parameters are strictly separated by provenance and hot-reloaded from `%APPDATA%\rune-mac-shell\motion_config.json` (with per-component `Optical & Physics Lab` tuning applied via `.with_lab_override`):
1. **Tier 1 (`OfficialConstants`):**
   - `dock_bounce_informational_ms = 1000` (foreground-safe: suppressed when app is already foreground).
   - `dock_bounce_critical = ContinuousUntilActivated`.
   - `window_resize_sec_per_150px = 0.20` (`(abs(max_delta_dip) / 150.0) * 200.0`, clamped to `[120, 450] ms`; `0 ms` under Reduce Motion).
2. **Tier 2 (`MeasuredDefaults`, overridable):**
   - `minimize_genie_ms = 495`, `unminimize_genie_ms = 497` (120 fps ScreenCaptureKit baseline).
   - `dock_autohide_delay_ms = 200` (configurable down to `0`), `dock_autohide_duration_ms = 500`, `dock_fullscreen_peek_delay_ms = 450`, `dock_attention_hop_ms = 580`, `menubar_fullscreen_exit_delay_ms = 25`.
3. **Tier 3 (`ShellMotionTunables`, observational transitions):**
   - `menu_confirm_flash_pulses = 1`, `menu_click_vs_drag_ms = 400`, `dock_long_press_ms = 450`, `control_center_transition_ms = 140`, `notification_slide_ms = 220`, `volume_hud_hold_ms = 1200`, `volume_hud_fade_ms = 250`, `reduce_motion_fade_ms = 75` (`<= 80 ms`), `dock_window_fan_dwell_ms = 400`, `dock_maximized_policy = SmartDodge`, `dock_monitor_summon_dwell_ms = 200`, `dock_monitor_overpush_dip = 20.0`, `dock_fullscreen_overpush_dip = 26.0`, `dock_autohide_overpush_dip = 4.0`, `dock_autohide_touch_ms = 65`, `dock_autohide_static_dwell_ms = 80`, `dock_sub_overlay_hold_grace_ms = 180`.
4. **First-Class `Reduce Motion` Policy:**
   - Resolved from OS `SPI_GETCLIENTAREAANIMATION` (`!enabled` -> `true`), live `WM_SETTINGCHANGE`, and Control Center toggle override.
   - When active: transitions snap immediately or use `<= 80 ms` pure opacity fade; Dock fisheye magnification locks to `1.0x`, vertical icon lift/bounce is suppressed, and running dots remain anchored on the bottom baseline.

---

## 5. Three-State Window Geometry Separation

1. **Menu Fill / Tile / Center (`usable_desktop_rect()`):** Computed dynamically per monitor (never cached). Top deducts `MENUBAR_HEIGHT_DIP` (`28.0 DIP` scaled); bottom deducts resting Dock height + bottom margin (`64.0 + 6.0 = 70.0 DIP` scaled) when `dock_auto_hide == false`, or extends to full `monitor.bottom` when `dock_auto_hide == true`.
2. **Manual Drag / Resize (`SPI_SETWORKAREA`):** `ExplorerGuard` keeps system workarea at `(mon.left, mon.top + menubar_h, mon.right, mon.bottom)` (NEVER deducts Dock height). Normal floating windows dragged into the bottom Dock zone are never pushed up or constrained out, and the visible Dock remains `HWND_TOPMOST` above them without triggering manual-drag dodging.
3. **True Fullscreen & Overlay Edge Peek:** Fullscreen windows (`covers_entire_monitor`) hide MenuBar and Dock without resizing the fullscreen window. Entering the top `2.0 DIP` strip or dwelling in the bottom `4.0 DIP` strip (+ `dock_autohide_delay_ms`) reveals MenuBar/Dock strictly as `HWND_TOPMOST` overlays.

---

## 6. Four-Layer Automated Acceptance & Performance Redlines

1. **Layer 1 — Static Architecture Lints (`shell-app/tests/architecture_lints.rs`):** Zero bare external `SendMessageW(`, zero `load_system_fonts`, zero `SHAppBarMessage`/`ABE_BOTTOM`/`SPI_SETWORKAREA` in Dock modules, zero blocking WinRT `.get()` in UI/main-thread modules, `GetIconInfo`/`OpenProcess`/`VirtualAllocEx` strictly inside RAII wrappers (`raii.rs`), and all `CONCENTRIC_CORNER_SPECS` within `<= 1.0 DIP`.
2. **Layer 2 — Headless GPU Pixel Probes (`shell-ui/tests/visual_baseline.rs`):** Verified at `scale = 1.0` & `2.0`: Dock capsule horizontal end-cap symmetry (`<= 1px`), 1:1 non-square icon anti-distortion (`<= 1px`), flat running-dot vertical centroid baseline under fisheye (`<= 1px`), and zero hard-clipped shadows (`Alpha == 0` along all 4 outer canvas borders).
3. **Layer 3 — Deterministic Interaction FSM (`shell-win32/tests/interaction_fsm.rs`):** Menu anti-flash-close (`50ms` quick click, `500ms` long press, outside drag release, 3-item hover switch, outside click), 1,000-frame maximized dodge stability (`work_area.bottom == 2160`, 0 oscillation, `4 DIP / 60ms` wake, `180ms` hide, 100% click-through when hidden), and tray `uVersion = 0/3` vs `4` `(wParam, lParam)` packing.
4. **Layer 4 — Resource Soak & Release Redlines (`shell-win32/tests/resource_soak.rs`):** Single `wgpu::Device` & font pipeline (`segoeui.ttf` + `msyh.ttc` face 0), framebuffer release on hide, 0 Present frames when idle, 300-cycle 0 GDI / 0 USER handle delta, `< 0.5 ms` 4K Dock fisheye layout average, and Release telemetry target (`Working Set <= 55 MB`, `GDI Objects <= 150`).

---

## 7. Authentic Interactive Widget, Focus & Overlay Host Contracts

> Spatial budget math, Anti-AI-Slop rules, single-control-source proximity, 10% accent discipline, and natural human UI copy standards are governed by [`.agents/skills/ui-layout-architecture/SKILL.md`](../.agents/skills/ui-layout-architecture/SKILL.md). Component testbenches prioritize 1:1 Figma `Side-by-Side` and `Onion-Skin` comparison canvases; standard `SegmentedControl` active indicators use neutral elevated translucent pills (`rgba(255, 255, 255, 0.20)` in dark mode / crisp white with subtle shadow in light mode).

- **Two-Plane Window `OverlayHost` & Isolated Lanes:**
  - `ContentModalLayer`: Clipped strictly to `y >= titlebar_height` so `Sheet` drop-down scrims **never** dim the window `Titlebar` or `TrafficLights`; `Alert` floats via window shadow without a fullscreen black scrim.
  - `TopmostFloatingLayer`: Hosts `Menu`, submenus, `PopUpButton` menus, `Popover`, `Tooltip`, isolated top-right `NotificationLane`, and isolated bottom-center `SystemHudSlot` — each overlay instance freezes its own anchor so triggering HUD never teleports active notifications.
- **Global Single-Responder `FocusManager`, Seamless Focus Ring & Optical Midline:**
  - Enforce strict single-responder exclusivity across all text inputs, `ComboBox` (single outer focus ring, never an extra inner chevron ring), `PopUpButton`, and `List` / `Table` / `OutlineView` (`6.0 DIP` inset rounded selection; unfocused lists dim selection immediately to neutral grey; never hardcode permanent fake focus rings on static demo samples).
  - Render a seamless `0 px`-gap `3.0 DIP` outer `#007AFF` focus halo (never double separated blue rings), a GPU `2.0 DIP` `#007AFF` cosine-breathing caret (`500 ms` solid hold while typing, `1.0 s` cosine breath when idle — never ASCII `|`), and **single-line optical midline alignment** (`cap_height` / `"Hx中8"` ink-bounds vertical centering shared identically by input text, watermark placeholders, icons, and carets within `<= 1 px`).
- **Real `PopUpButton`, `SegmentedControl` & HIG Dual-Button Order:**
  - `PopUpButton` renders dual `⌃⌄` chevrons and opens a real floating `Menu` 1:1 origin-aligned over the selected `✓` item (never cycle label strings in-place on click).
  - `SegmentedControl` caches per-item measured text `{ x, width }` shared identically by layout, hit-testing, and sliding indicator springs, auto-fades adjacent dividers, and splits `> 6` options into multi-axis groups or a `PopUpButton` so trailing items never overflow or lose hit-testing.
  - Horizontal dual-button dialogs strictly place `[ Cancel ]` on the left and `[ Primary ]` on the right.
