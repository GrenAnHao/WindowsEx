# Apple macOS & Liquid Glass Design Baseline (`rune-mac-shell`)

> **Single Source of Truth:** All pixel/DIP dimensions, continuous squircle corner radii, optical rim falloffs, spring motion parameters, and verification redlines in this document are the supreme design constitution for `rune-mac-shell`. Every numeric constant MUST live in [`crates/shell-ui/src/tokens.rs`](../rune-mac-shell/crates/shell-ui/src/tokens.rs) and [`crates/shell-ui/src/motion.rs`](../rune-mac-shell/crates/shell-ui/src/motion.rs); UI components must never scatter magic numbers.

---

## 1. Continuous Curvature & Corner Concentricity Law

- **Global Superellipse Exponent:** `SQUIRCLE_EXPONENT = 4.0` (continuous $G^2$ squircle, never semicircular stadium pills).
- **Concentricity Equation:** Every nested container pair MUST satisfy:
  $$|R_{\text{outer}} - (R_{\text{inner}} + \text{Padding})| \le 1.0\text{ DIP}$$

| Surface / Pair | $R_{\text{outer}}$ (DIP) | $R_{\text{inner}}$ (DIP) | Padding (DIP) | Error (DIP) |
|---|---:|---:|---:|---:|
| MenuBar Outer Edge -> Active Capsule | `8.0` | `5.0` | `3.0` | `0.0` |
| Floating Dock Pill -> Dock App Icons | `18.0` | `10.0` | `8.0` | `0.0` |
| Popover / Context Menu -> Selected Row | `11.0` | `6.0` | `5.0` | `0.0` |
| Control Center Outer -> Bento Module (`*`) | `20.0` | `11.0` | `10.0` | `1.0` |
| Control Center Module -> Nested Toggle Row | `11.0` | `7.0` | `4.0` | `0.0` |
| Control Center Module -> Language Segment | `11.0` | `8.0` | `3.0` | `0.0` |
| Spotlight Container -> Selected Result Row | `16.0` | `10.0` | `6.0` | `0.0` |
| Tahoe Mini Volume HUD -> Icon Medallion | `14.0` | `6.0` | `8.0` | `0.0` |
| Window Fan Outer -> Preview Card | `16.0` | `8.0` | `8.0` | `0.0` |
| Apps Launcher Outer -> App Grid Tile | `20.0` | `10.0` | `10.0` | `0.0` |

> `(*)` **Design Reconciliation Note (Control Center):** Setting inner module radius to `11.0 DIP` preserves the exact `20.0 DIP` outer radius and `10.0 DIP` outer padding while strictly satisfying the `<= 1.0 DIP` Concentricity Law (`|20.0 - (11.0 + 10.0)| = 1.0 <= 1.0`, whereas `12.0 DIP` would produce a `2.0 DIP` error).

---

## 2. Per-Component Layout & Interaction Specifications

### 2.1 MenuBar
- **Height:** `28.0 DIP`
- **Horizontal Safe Margin:** `12.0 DIP` (left & right)
- **Inner Trigger / Tray Capsule:** Height `22.0 DIP` (`3.0 DIP` top/bottom inset), highlight corner radius `5.0 DIP`.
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
  - Overlay window headroom height: `dock_window_height = (effective_icon_dip * max_scale + 64.0).max(128.0)` (at least `132.0 DIP` at default `44.0 DIP / 1.48x`), bottom-anchored to the display so peak magnified icons and hover tooltips never clip and all 4 outer `1px` canvas borders stay `Alpha == 0`.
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
  - Exact `HSHELL_FLASH` (`0x8006`, rejecting bare `HSHELL_REDRAW` and foreground noise) triggers a 5-hop attention bounce (`1.1 s` cycle = `0.5 s` sine hop + `0.6 s` pause, `5.0 s` per-app debounce, suppressed under `Reduce Motion` or when active, smoothly finishing on activation) and temporarily peeks an auto-hidden Dock for `5500 ms`.
- **Six-Branch Left-Click FSM, Modifiers, Drops & External Isolation:**
  - *Left-Click FSM:* (1) Not running -> launch + optional launch bounce (if enabled, not foreground, Reduce Motion off); (2) Background `>= 1` unminimized -> unhide if hidden, raise ALL unminimized windows preserving relative Z-order, focus most recent as Key, keep minimized untouched; (3) Foreground -> collapse/minimize visible windows via Genie (or reopen no-op when headless/non-minimizable); (4) All `IsIconic` minimized -> restore & focus ONLY 1 most recently minimized window; (5) Running 0 top-level windows -> reopen; (6) Hidden/other-space -> unhide & focus.
  - *Modifiers & Gestures:* `Alt+Click` on foreground -> hide app windows (fail-safe tracked in `ExplorerGuard`) & switch to previous app; `Alt+Ctrl/Win+Click` -> focus target & hide all other normal apps; `Ctrl/Win+Click` -> `SHOpenFolderAndSelectItems`; `450 ms` long-press without drag -> Dock context menu; OLE `IDropTarget` / `WM_DROPFILES` -> open dropped files with target app (triggering launch bounce when non-running and Reduce Motion is off), recycle on Trash, and deny (`DROPEFFECT_NONE`) on Downloads Stack.
  - *External Click Isolation:* Clicking directly on a background window outside the Dock activates and raises ONLY that single window (never group-raises sibling windows).

### 2.3 Popover / Context Menu
- **Geometry:** Width `196.0..=320.0 DIP`, outer radius `11.0 DIP`, container padding `5.0 DIP`, selected row radius `6.0 DIP` (`6 + 5 = 11`).
- **Row Metrics:** Standard row height `24.0 DIP`, left checkmark/icon slot width `20.0 DIP`, main font `13.0 DIP`, right shortcut `12.0 DIP` (`rgba(255, 255, 255, 0.45)`), separator slot height `9.0 DIP` (centered `1px` line `rgba(255, 255, 255, 0.10)`).
- **Confirmation Flash:** Clicking an enabled menu item executes **`45ms` highlight OFF -> `45ms` highlight ON -> `100ms` fadeout** before closing and dispatching.

### 2.4 Control Center
- **Outer Shell:** Fixed width `320.0 DIP`, outer radius `20.0 DIP`, padding `10.0 DIP`, Bento card gap `8.0 DIP`, inner module radius `11.0 DIP`.
- **Module Sizes:**
  - Full-width Sound / Now Playing cards: `300.0 x 68.0 DIP`.
  - Two-column toggle cards (Row 1: Auto-Hide, Desktop Icons, Dark Mode, Glass; Row 2: Reduce Motion, Do Not Disturb): `146.0 x 54.0 DIP` with `28.0 x 28.0 DIP` circular medallion (`#0A84FF` active).
  - Bottom footer row (`42.0 DIP` height -> `400.0 DIP` total): Telemetry card `196.0 DIP` + `8.0 DIP` gap + Language card `96.0 DIP`.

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
- **ProgramData Catalog, Recents & Pin Sync:** Reads strictly from `C:\ProgramData\Microsoft\Windows\Start Menu\Programs` (excluding uninstallers and `.url` web docs, sorted cleanly with Pinyin ordering, zero disk rescan on open), supports 8 localized category chips + real-time substring & Pinyin initial search (non-empty search queries override category chips across all apps), persists up to `6` MRU launches in `%APPDATA%\rune-mac-shell\apps_recent.json` (written on launch only), and supports right-clicking any tile to Pin/Unpin in `PinStore` live without closing the launcher.

### 2.9 Multi-Monitor Floating Secondary Docks
- **Topology & Lifecycle:** Controlled by `secondary_docks` (default `true` in `ShellSettings` v4 and Dock Settings context menu). `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, and setting toggles debounce `400 ms` (`SECONDARY_DOCK_RECONCILE_DEBOUNCE_MS`) and execute deterministic `add / update / remove` reconciliation strictly on Rune's STA UI thread via `rune::open_window` (`dock_secondary_<hmonitor_hex>_<gen>`) and `WindowHandle::close()` while sharing the single process `wgpu::Device`.
- **Single-Writer State & Per-Monitor Isolation:** `ShellRuntime` remains the sole writer for `PinStore`, `RecentAppStore`, `IconOverrideStore`, and `ShellSettingsStore`, broadcasting mirrored items, unread badges, preferences, Recycle Bin state, locale, motion config, and wallpaper dot contrast to every secondary Dock. Each monitor maintains independent DPI scaling, auto-shrink metrics, Smart Auto-Hide, and per-monitor fullscreen detection (a fullscreen app on Monitor B hides and releases only Monitor B's secondary Dock GPU surface while Monitor A remains untouched).
- **Monitor-Aware Popovers & Zero AppBar Redline:** All Dock popovers (context menus, Downloads Stack, Dock Settings, Recycle Bin, Window Fan, and Apps Launcher) anchor cleanly on the triggering monitor's bounds and DPI scale (including negative origins and mixed-DPI setups like `150%` primary + `100%` secondary). Neither primary nor secondary Docks ever call `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA`.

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

## 4. Calibrated Physics Motion & Zero-Lag Cosine-Bell Dock Fisheye

### 4.1 Dock Cosine-Bell Fisheye Model
- Enter/exit envelope `envelope_alpha` (`0.0 <-> 1.0`) is driven by Rune analytic spring `SPRING_DOCK_ENVELOPE` (`T = 0.16s, zeta = 0.95`).
- Horizontal pointer sweep directly computes each icon's magnification weight without per-icon spring lag (zero wave trailing):
  $$w_i = 0.5 \left(1.0 + \cos\!\left(\pi \cdot \min\!\left(1.0, \frac{|x_c - x_i|}{R}\right)\right)\right), \quad R = 130.0\text{ DIP}$$
  $$S_i = E_{\text{icon}} \cdot \bigl(1.0 + \text{envelope\_alpha} \cdot (M_{\max} - 1.0) \cdot w_i\bigr), \quad E_{\text{icon}} \in [24.0, 72.0]\text{ DIP}, \; M_{\max} \in [1.00, 2.00] \text{ (default } 44.0\text{ DIP}, 1.48\text{)}$$
- Capsule height stays locked at `E_icon + 20.0 DIP` (`64.0 DIP` at default `44.0 DIP`) while total horizontal pill width expands symmetrically around the screen center by $\sum (S_i - E_{\text{icon}})$ (strictly `0.0 DIP` expansion when $M_{\max} = 1.00$).
- Magnified icons stay strictly bottom-anchored `4.0 DIP` above the running dot baseline (`offset_y = 0.0`) and grow upward out of the capsule; the hovered `TooltipPill` tracks `10.0 DIP` above the magnified icon's top edge.

### 4.2 Global Spring & Transition Presets (`crates/shell-ui/src/motion.rs`)
| Constant | Parameters | Role |
|---|---|---|
| `SPRING_DOCK_ENVELOPE` | `T = 0.16s, zeta = 0.95` | Dock hover enter/exit envelope (`0.0 <-> 1.0`) |
| `SPRING_DOCK_AUTOHIDE` | `T = 0.26s, zeta = 1.00` | Dock Smart Auto-Hide slide (critical damping, 0 overshoot) |
| `SPRING_DOCK_TOOLTIP_GLIDE` | `T = 0.14s, zeta = 1.00` | Dock TooltipPill glide between hovered icons (snap on first show) |
| `SPRING_FULLSCREEN_SLIDE` | `T = 0.26s, zeta = 1.00` | MenuBar & Dock fullscreen slide out/in before OS window hide (`300ms` settle) |
| `SPRING_PANEL_POP` | `T = 0.20s, zeta = 0.92` | Control Center / Spotlight entrance (`scale 0.96 -> 1.0`) |
| `TRANSITION_MENU_OPEN` | `T = 0.08s` | Fresh MenuBar / context menu open |
| `TRANSITION_MENU_HOVER_SWITCH` | `0.00s` (`Spring::NONE`) | Instant horizontal MenuBar hover-to-switch |

### 4.3 Three-Tier Motion Architecture & Reduce Motion (`crates/shell-ui/src/motion_config.rs`)
All timing parameters are strictly separated by provenance and hot-reloadable via JSON:
1. **Tier 1 (`OfficialConstants`):**
   - `dock_bounce_informational_ms = 1000` (foreground-safe: suppressed when app is already foreground).
   - `dock_bounce_critical = ContinuousUntilActivated`.
   - `window_resize_sec_per_150px = 0.20` (`(abs(max_delta_dip) / 150.0) * 200.0`, clamped to `[120, 450] ms`; `0 ms` under Reduce Motion).
2. **Tier 2 (`MeasuredDefaults`, overridable):**
   - `minimize_genie_ms = 495`, `unminimize_genie_ms = 497` (120 fps ScreenCaptureKit baseline).
   - `dock_autohide_delay_ms = 200` (configurable down to `0`), `dock_autohide_duration_ms = 500`.
3. **Tier 3 (`ShellMotionTunables`, observational transitions):**
   - `menu_confirm_flash_pulses = 1`, `menu_click_vs_drag_ms = 400`, `dock_long_press_ms = 450`, `control_center_transition_ms = 140`, `notification_slide_ms = 220`, `volume_hud_hold_ms = 1200`, `volume_hud_fade_ms = 250`, `reduce_motion_fade_ms = 75` (`<= 80 ms`).
4. **First-Class `Reduce Motion` Policy:**
   - Resolved from OS `SPI_GETCLIENTAREAANIMATION` (`!enabled` -> `true`), live `WM_SETTINGCHANGE`, and Control Center toggle override.
   - When active: transitions snap immediately or use `<= 80 ms` pure opacity fade; Dock cosine-bell fisheye magnification locks to `1.0x`, vertical icon lift/bounce is suppressed, and running dots remain anchored on the bottom baseline.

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
4. **Layer 4 — Resource Soak & Release Redlines (`shell-win32/tests/resource_soak.rs`):** Single `wgpu::Device` & font pipeline (`segoeui.ttf` + `msyh.ttc` face 0), framebuffer release + `IDXGIDevice3::Trim()` on hide, 0 Present frames when idle, 300-cycle 0 GDI / 0 USER handle delta, `< 0.5 ms` 4K Dock fisheye layout average, and Release telemetry target (`Working Set <= 55 MB`, `GDI Objects <= 150`).
