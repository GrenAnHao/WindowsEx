//! Strongly typed Apple macOS & Liquid Glass design tokens (`docs/MACOS_DESIGN_BASELINE.md`).
//!
//! All component geometry, corner radii, optical rim falloffs, font sizes, and layout budgets
//! are centralized here so UI rendering code stays free of magic numbers.

// ---------------------------------------------------------------------------
// Global Curvature & Corner Concentricity Law
// ---------------------------------------------------------------------------

/// Global continuous superellipse exponent (`n = 4.0`) for all macOS squircle containers.
pub const SQUIRCLE_EXPONENT: f32 = 4.0;

/// Maximum permitted error (`|R_outer - (R_inner + Padding)|`) in DIPs under the Corner
/// Concentricity Law.
pub const CONCENTRICITY_MAX_ERROR_DIP: f32 = 1.0;

/// Auditable nested corner-radius relationship verified by automated architecture lints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConcentricCornerSpec {
    pub name: &'static str,
    pub r_outer: f32,
    pub r_inner: f32,
    pub padding: f32,
}

impl ConcentricCornerSpec {
    #[inline]
    pub const fn error_dip(self) -> f32 {
        (self.r_outer - (self.r_inner + self.padding)).abs()
    }
}

// ---------------------------------------------------------------------------
// Liquid Glass Edge Optics
// ---------------------------------------------------------------------------

/// Top-lit specular rim top-edge alpha (`<= 1.0px` stroke).
pub const LIQUID_GLASS_RIM_TOP_ALPHA: f32 = 0.22;
/// Top-lit specular rim left/right edge alpha.
pub const LIQUID_GLASS_RIM_SIDE_ALPHA: f32 = 0.04;
/// Top-lit specular rim bottom edge alpha.
pub const LIQUID_GLASS_RIM_BOTTOM_ALPHA: f32 = 0.07;
/// Specular rim border width in physical/logical stroke units (`<= 1.0px`).
pub const LIQUID_GLASS_RIM_STROKE_PX: f32 = 1.0;

// ---------------------------------------------------------------------------
// 4-Tier Optical Material Density Ladder & Input 3-State Surface Tokens
// ---------------------------------------------------------------------------

/// Tier 1 (`TransientLens` — Switch/Slider active thumbs & Optical Lab Free Lens) blur range (px).
pub const OPTICAL_TIER1_BLUR_SIGMA_MIN_PX: f32 = 0.0;
pub const OPTICAL_TIER1_BLUR_SIGMA_MAX_PX: f32 = 2.0;
/// Tier 1 (`TransientLens`) crystal-clear dark tint (`rgba(255, 255, 255, 0.03)`).
pub const OPTICAL_TIER1_TINT_DARK_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.03];
/// Tier 1 (`TransientLens`) crystal-clear light tint (`rgba(255, 255, 255, 0.05)`).
pub const OPTICAL_TIER1_TINT_LIGHT_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.05];

/// Tier 2 (`FloatingMenuAndPopover` — `MacMenu`, `ContextMenu`, `PopUpButton` dropdown,
/// `MacPopover`, `MacTooltip`) Gaussian blur sigma in DIPs (`28.0 px`).
pub const OPTICAL_TIER2_BLUR_SIGMA_PX: f32 = 28.0;
/// Tier 2 (`FloatingMenuAndPopover`) dark tint (`rgba(30, 30, 36, 0.78)`).
pub const OPTICAL_TIER2_TINT_DARK_SRGB: [f32; 4] = [30.0 / 255.0, 30.0 / 255.0, 36.0 / 255.0, 0.78];
/// Tier 2 (`FloatingMenuAndPopover`) light tint (`rgba(246, 246, 249, 0.84)`).
pub const OPTICAL_TIER2_TINT_LIGHT_SRGB: [f32; 4] =
    [246.0 / 255.0, 246.0 / 255.0, 249.0 / 255.0, 0.84];
/// Tier 2 dark-mode vibrancy saturation multiplier (`1.5x`).
pub const OPTICAL_TIER2_VIBRANCY_SATURATION_DARK: f32 = 1.5;
/// Tier 2 micro bevel highlight width in DIPs (`3.0 DIP`).
pub const OPTICAL_TIER2_MICRO_BEVEL_DIP: f32 = 3.0;
/// Tier 2 outer dark contrast ring thickness in DIPs (`0.5 DIP`).
pub const OPTICAL_TIER2_OUTER_RING_DIP: f32 = 0.5;
/// Tier 2 outer dark contrast ring alpha in Dark Mode (`0.32`).
pub const OPTICAL_TIER2_OUTER_RING_ALPHA_DARK: f32 = 0.32;
/// Tier 2 outer dark contrast ring alpha in Light Mode (`0.14`).
pub const OPTICAL_TIER2_OUTER_RING_ALPHA_LIGHT: f32 = 0.14;
/// Tier 2 top inner specular highlight thickness in DIPs (`0.5 DIP`).
pub const OPTICAL_TIER2_TOP_HIGHLIGHT_DIP: f32 = 0.5;
/// Tier 2 top inner specular highlight alpha in Dark Mode (`0.22`).
pub const OPTICAL_TIER2_TOP_HIGHLIGHT_ALPHA_DARK: f32 = 0.22;
/// Tier 2 top inner specular highlight alpha in Light Mode (`0.60`).
pub const OPTICAL_TIER2_TOP_HIGHLIGHT_ALPHA_LIGHT: f32 = 0.60;

/// Tier 3 (`ModalPanelAndSheet` — `MacSaveDialog`, `MacSheet`, `NotificationBanner`, `MiniHud`)
/// Gaussian blur sigma in DIPs (`36.0 px`).
pub const OPTICAL_TIER3_BLUR_SIGMA_PX: f32 = 36.0;
/// Tier 3 (`ModalPanelAndSheet`) dark tint (`rgba(36, 36, 42, 0.88)`).
pub const OPTICAL_TIER3_TINT_DARK_SRGB: [f32; 4] = [36.0 / 255.0, 36.0 / 255.0, 42.0 / 255.0, 0.88];
/// Tier 3 (`ModalPanelAndSheet`) light tint (`rgba(248, 248, 250, 0.91)`).
pub const OPTICAL_TIER3_TINT_LIGHT_SRGB: [f32; 4] =
    [248.0 / 255.0, 248.0 / 255.0, 250.0 / 255.0, 0.91];

/// Tier 4 (`SystemAlert` — `MacAlert` modal & inline alert) Gaussian blur sigma in DIPs (`42.0 px`).
pub const OPTICAL_TIER4_BLUR_SIGMA_PX: f32 = 42.0;
/// Tier 4 (`SystemAlert`) dark tint (`rgba(42, 42, 48, 0.94)`).
pub const OPTICAL_TIER4_TINT_DARK_SRGB: [f32; 4] = [42.0 / 255.0, 42.0 / 255.0, 48.0 / 255.0, 0.94];
/// Tier 4 (`SystemAlert`) light tint (`rgba(250, 250, 252, 0.96)`).
pub const OPTICAL_TIER4_TINT_LIGHT_SRGB: [f32; 4] =
    [250.0 / 255.0, 250.0 / 255.0, 252.0 / 255.0, 0.96];

/// Module 6 smoked frosted input surface blur sigma in DIPs (`12.0 px`).
pub const INPUT_BLUR_SIGMA_PX: f32 = 12.0;
/// Module 6 input `Rest` surface fill & sheen (Dark: `rgba(20,22,28,0.58)` + white `0.07`;
/// Light: `rgba(255,255,255,0.74)` + black `0.04`).
pub const INPUT_REST_FILL_DARK_SRGB: [f32; 4] = [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 0.58];
pub const INPUT_REST_SHEEN_DARK_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.07];
pub const INPUT_REST_FILL_LIGHT_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.74];
pub const INPUT_REST_SHEEN_LIGHT_SRGB: [f32; 4] = [0.0, 0.0, 0.0, 0.04];
/// Module 6 input `Hovered` surface fill & sheen (Dark: `rgba(28,30,38,0.66)` + white `0.10`).
pub const INPUT_HOVER_FILL_DARK_SRGB: [f32; 4] = [28.0 / 255.0, 30.0 / 255.0, 38.0 / 255.0, 0.66];
pub const INPUT_HOVER_SHEEN_DARK_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.10];
pub const INPUT_HOVER_FILL_LIGHT_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.84];
pub const INPUT_HOVER_SHEEN_LIGHT_SRGB: [f32; 4] = [0.0, 0.0, 0.0, 0.05];
/// Module 6 input `Focused` surface fill & sheen (Dark: `rgba(34,36,46,0.88)`; Light: `rgba(255,255,255,0.96)`).
pub const INPUT_FOCUS_FILL_DARK_SRGB: [f32; 4] = [34.0 / 255.0, 36.0 / 255.0, 46.0 / 255.0, 0.88];
pub const INPUT_FOCUS_SHEEN_DARK_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.08];
pub const INPUT_FOCUS_FILL_LIGHT_SRGB: [f32; 4] = [1.0, 1.0, 1.0, 0.96];
pub const INPUT_FOCUS_SHEEN_LIGHT_SRGB: [f32; 4] = [0.0, 0.0, 0.0, 0.02];
/// Module 6 input recessed top inner shadow & crisp border tokens.
pub const INPUT_TOP_INNER_SHADOW_DIP: f32 = 1.0;
pub const INPUT_TOP_INNER_SHADOW_ALPHA_DARK: f32 = 0.28;
pub const INPUT_TOP_INNER_SHADOW_ALPHA_LIGHT: f32 = 0.08;
pub const INPUT_BORDER_WIDTH_DIP: f32 = 0.5;
pub const INPUT_BORDER_ALPHA_REST_DARK: f32 = 0.14;
pub const INPUT_BORDER_ALPHA_HOVER_DARK: f32 = 0.24;
pub const INPUT_BORDER_ALPHA_FOCUS_DARK: f32 = 0.28;
pub const INPUT_BORDER_ALPHA_REST_LIGHT: f32 = 0.14;
pub const INPUT_BORDER_ALPHA_HOVER_LIGHT: f32 = 0.24;
pub const INPUT_BORDER_ALPHA_FOCUS_LIGHT: f32 = 0.26;

// ---------------------------------------------------------------------------
// MenuBar Tokens
// ---------------------------------------------------------------------------

/// Total height of the top macOS-style MenuBar in DIPs.
pub const MENUBAR_HEIGHT_DIP: f32 = 28.0;
/// Left & right safe horizontal margin inside the MenuBar in DIPs.
pub const MENUBAR_SAFE_MARGIN_X_DIP: f32 = 12.0;
/// Height of inner MenuBar interactive trigger & tray capsules in DIPs (`2.0 DIP` vertical inset
/// inside the `28.0 DIP` non-notch desktop MenuBar, matching Figma's `24.0pt` MenuBar item row).
pub const MENUBAR_CAPSULE_HEIGHT_DIP: f32 = 24.0;
/// Official macOS 27 `Selection` capsule height in Figma's `45pt` notch template (`552:10835`).
pub const MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP: f32 = 25.0;
/// Vertical inset above/below inner `24 DIP` capsules inside the `28 DIP` MenuBar (`2.0 DIP`).
pub const MENUBAR_CAPSULE_INSET_Y_DIP: f32 = (MENUBAR_HEIGHT_DIP - MENUBAR_CAPSULE_HEIGHT_DIP) * 0.5;
/// Full Tahoe capsule highlight corner radius for MenuBar buttons and tray items (`100.0 DIP`,
/// clamped by Rune's pill SDF to `MENUBAR_CAPSULE_HEIGHT_DIP * 0.5 = 12.0 DIP`).
pub const MENUBAR_HIGHLIGHT_RADIUS_DIP: f32 = 100.0;
/// Effective rendered corner radius of a `24 DIP` full-capsule MenuBar highlight (`h / 2 = 12.0 DIP`).
pub const MENUBAR_CAPSULE_EFFECTIVE_RADIUS_DIP: f32 = MENUBAR_CAPSULE_HEIGHT_DIP * 0.5;
/// Implied MenuBar outer corner frame radius for concentric inner `12.0 DIP` capsules (`12 + 2 = 14`).
pub const MENUBAR_OUTER_CORNER_RADIUS_DIP: f32 = MENUBAR_HEIGHT_DIP * 0.5;
/// DirectComposition `HostBackdrop` blur standard deviation in `FrostedBar` mode.
pub const MENUBAR_BLUR_SIGMA_DIP: f32 = 20.0;
/// Bottom `1px` hairline alpha when MenuBar renders in `FrostedBar` mode.
pub const MENUBAR_HAIRLINE_ALPHA: f32 = 0.08;
/// Legacy (single-zone) fallback: number of trailing System Tray icons that act as pinned when
/// no explicit dual-zone partition is available. Never a display cap in explicit dual-zone mode.
pub const MENUBAR_TRAY_COLLAPSED_MAX: usize = 6;
/// Estimated left cluster width (`` + App Name + `Window` + `Workspace` + safe margins, DIPs) when
/// the window title is hidden; the title budget is derived from the remainder.
pub const MENUBAR_LEFT_CLUSTER_FULL_W_DIP: f32 = 305.0;
/// Minimum left cluster width (`` + `Window` + `Workspace` + safe margins, DIPs) once the App Name
/// label has been hidden to make room for a wide expanded System Tray strip.
pub const MENUBAR_LEFT_CLUSTER_MIN_W_DIP: f32 = 214.0;
/// Right status cluster width (Network + Control Center + Clock, DIPs) without a battery indicator.
pub const MENUBAR_STATUS_CLUSTER_W_DIP: f32 = 202.0;
/// Right status cluster width (Network + Battery + Control Center + Clock, DIPs) with a battery indicator.
pub const MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP: f32 = 274.0;
/// Fixed gutter (DIPs) between the tray hairline separator and the status cluster.
pub const MENUBAR_RIGHT_GUTTER_DIP: f32 = 9.0;
/// Width of each interactive System Tray icon slot in DIPs.
pub const MENUBAR_TRAY_ITEM_W_DIP: f32 = 24.0;
/// Height of each interactive System Tray icon and chevron capsule in DIPs.
pub const MENUBAR_TRAY_ITEM_H_DIP: f32 = 22.0;
/// Horizontal gap between adjacent System Tray icons in DIPs.
pub const MENUBAR_TRAY_ITEM_GAP_DIP: f32 = 1.0;
/// Width of the System Tray collapse/expand chevron button in DIPs.
pub const MENUBAR_TRAY_CHEVRON_W_DIP: f32 = 22.0;
/// Horizontal gap between the chevron button and the tray strip in DIPs.
pub const MENUBAR_TRAY_CHEVRON_GAP_DIP: f32 = 1.0;
/// Width of the vertical translucent divider `│` separating Collapsible and Pinned tray zones (DIPs).
pub const MENUBAR_TRAY_DIVIDER_W_DIP: f32 = 1.0;
/// Height of the vertical translucent divider `│` separating Collapsible and Pinned tray zones (DIPs).
pub const MENUBAR_TRAY_DIVIDER_H_DIP: f32 = 14.0;
/// Alpha of the vertical translucent divider `│` separating Collapsible and Pinned tray zones (`0.22`).
pub const MENUBAR_TRAY_DIVIDER_ALPHA: f32 = 0.22;
/// Symmetric horizontal clear margin on each side of the `1px` tray divider `│` (DIPs).
pub const MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP: f32 = 4.0;
/// Total horizontal slot span reserved for the vertical tray divider `│` (`4 + 1 + 4 = 9.0 DIP`).
pub const MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP: f32 =
    MENUBAR_TRAY_DIVIDER_W_DIP + MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP * 2.0;
/// Guaranteed drop-target placeholder width (DIPs) on the empty side of `│` when expanded or dragging.
pub const MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP: f32 = 22.0;
/// Resting translucent fill alpha for an empty tray partition drop target zone.
pub const MENUBAR_TRAY_EMPTY_DROP_ZONE_ALPHA: f32 = 0.08;
/// Highlighted translucent fill alpha when an active drag targets an empty tray partition zone.
pub const MENUBAR_TRAY_EMPTY_DROP_ZONE_ACTIVE_ALPHA: f32 = 0.18;
/// Subtle border alpha framing an empty tray partition drop target zone.
pub const MENUBAR_TRAY_EMPTY_DROP_ZONE_BORDER_ALPHA: f32 = 0.20;
/// Corner radius (DIPs) of an empty tray partition drop target pill.
pub const MENUBAR_TRAY_EMPTY_DROP_ZONE_RADIUS_DIP: f32 = 6.0;
/// Horizontal pointer travel threshold (DIPs) disambiguating tray click (`< 4.0`) vs drag (`>= 4.0`).
pub const MENUBAR_TRAY_DRAG_THRESHOLD_DIP: f32 = 4.0;
/// Elevated lift scale factor (`1.12x`) applied to the actively dragged tray icon.
pub const MENUBAR_TRAY_DRAG_LIFT_SCALE: f32 = 1.12;
/// Vertical drop-shadow offset (DIPs) beneath the lifted dragged tray icon.
pub const MENUBAR_TRAY_DRAG_SHADOW_OFFSET_Y_DIP: f32 = 2.0;
/// Gaussian drop-shadow blur radius (DIPs) beneath the lifted dragged tray icon.
pub const MENUBAR_TRAY_DRAG_SHADOW_BLUR_DIP: f32 = 6.0;
/// Soft drop-shadow opacity beneath the lifted dragged tray icon.
pub const MENUBAR_TRAY_DRAG_SHADOW_ALPHA: f32 = 0.28;
/// Hover dwell time in seconds before initially showing a tray tooltip bubble (`550ms`,
/// intentionally `150ms` after Windows' default `400ms` `SPI_GETMOUSEHOVERTIME`).
pub const MENUBAR_TRAY_TOOLTIP_DWELL_S: f64 = 0.550;
/// Reset dwell time in seconds when sliding between adjacent tray icons (`480ms`, forbidding
/// `0ms`/`50ms` instant scrub switching so third-party custom hover flyouts can open first).
pub const MENUBAR_TRAY_TOOLTIP_SWITCH_S: f64 = 0.480;
/// Fallback dwell time in seconds for tray icons already known to open custom hover flyouts
/// (`750ms`), preventing premature built-in tooltip flashes while slow custom panels load.
pub const MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S: f64 = 0.750;
/// Hover capsule overlay alpha on dark MenuBar items.
pub const MENUBAR_HOVER_ALPHA: f32 = 0.14;
/// Press capsule overlay alpha on dark MenuBar items.
pub const MENUBAR_PRESS_ALPHA: f32 = 0.22;
/// Higher-contrast hover capsule fill alpha for System Tray icons & chevron on dark MenuBar.
pub const MENUBAR_TRAY_HOVER_ALPHA: f32 = 0.22;
/// Higher-contrast press capsule fill alpha for System Tray icons & chevron on dark MenuBar.
pub const MENUBAR_TRAY_PRESS_ALPHA: f32 = 0.30;
/// Crisp hover hairline border alpha for System Tray icons & chevron on dark MenuBar.
pub const MENUBAR_TRAY_HOVER_BORDER_ALPHA: f32 = 0.20;
/// Crisp press hairline border alpha for System Tray icons & chevron on dark MenuBar.
pub const MENUBAR_TRAY_PRESS_BORDER_ALPHA: f32 = 0.28;
/// Volume delta per mouse wheel notch over the MenuBar volume indicator.
pub const MENUBAR_VOLUME_SCROLL_STEP: i8 = 4;

// ---------------------------------------------------------------------------
// Floating Dock Tokens
// ---------------------------------------------------------------------------

/// Full Dock transparent overlay window height in DIPs (`(44.0 * 1.48 + 94.0).ceil() = 160.0 DIP`:
/// bottom margin + pill + peak 1.48x magnification + 10 DIP gap + 6 DIP arrow + 24 DIP tooltip +
/// 36 DIP `POPOVER_SHADOW_MARGIN_DIP` top headroom).
pub const DOCK_WINDOW_HEIGHT_DIP: f32 = 160.0;
/// Distance between the floating Dock pill's bottom edge and the screen bottom in DIPs.
pub const DOCK_BOTTOM_MARGIN_DIP: f32 = 6.0;
/// Continuous squircle corner radius (`n = 4.0`) of the Dock outer glass pill in DIPs (`10 + 8 = 18`).
pub const DOCK_CORNER_RADIUS_DIP: f32 = 18.0;
/// Symmetric horizontal end-cap padding inside the Dock pill in DIPs.
pub const DOCK_PAD_X_DIP: f32 = 10.0;
/// Top inner padding inside the Dock pill in DIPs.
pub const DOCK_PAD_TOP_DIP: f32 = 8.0;
/// Bottom inner padding below the running dot in DIPs (`4.0 gap + 4.0 dot + 4.0 pad = 12.0`).
pub const DOCK_PAD_BOTTOM_DIP: f32 = 4.0;
/// Resting square icon size in DIPs.
pub const DOCK_ICON_BASE_SIZE_DIP: f32 = 44.0;
/// Continuous squircle corner radius of each resting `44x44` Dock icon in DIPs.
pub const DOCK_ICON_CORNER_RADIUS_DIP: f32 = 10.0;
/// Resting horizontal gap between adjacent Dock icons in DIPs.
pub const DOCK_ICON_GAP_DIP: f32 = 6.0;
/// Width of the macOS vertical divider separating Dock zones in DIPs (never magnifies).
pub const DOCK_DIVIDER_WIDTH_DIP: f32 = 1.0;
/// Height of the macOS vertical divider in DIPs.
pub const DOCK_DIVIDER_HEIGHT_DIP: f32 = 36.0;
/// Resting span `L_div` of a vertical divider slot along the continuous fisheye axis `u` (`13.0 DIP`).
pub const DOCK_DIVIDER_SLOT_SPAN_DIP: f32 = 13.0;
/// Left/right clear margin around the vertical Dock divider at rest in DIPs:
/// `0.5 * (L_div + icon_gap - divider_width) = 0.5 * (13.0 + 6.0 - 1.0) = 9.0 DIP`.
pub const DOCK_DIVIDER_SIDE_MARGIN_DIP: f32 = 9.0;
/// Vertical gap between icon bottom and running indicator dot in DIPs.
pub const DOCK_DOT_GAP_DIP: f32 = 4.0;
/// Diameter of the circular running indicator dot in DIPs.
pub const DOCK_DOT_SIZE_DIP: f32 = 4.0;
/// Resting Dock pill height (`8 + 44 + 4 + 4 + 4 = 64.0 DIP`).
pub const DOCK_PILL_HEIGHT_DIP: f32 = DOCK_PAD_TOP_DIP
    + DOCK_ICON_BASE_SIZE_DIP
    + DOCK_DOT_GAP_DIP
    + DOCK_DOT_SIZE_DIP
    + DOCK_PAD_BOTTOM_DIP;
/// Continuous analytical integral fisheye influence radius `R` in DIPs (`3.0 * 56.0 = 168.0 DIP`).
pub const DOCK_FISHEYE_RADIUS_DIP: f32 = 168.0;
/// Peak fisheye magnification factor `1.0 + M_max` (`1.48x` default).
pub const DOCK_FISHEYE_MAX_SCALE: f32 = 1.48;
/// Vertical clearance between the hovered magnified icon top edge and the `TooltipPill` bottom.
pub const DOCK_TOOLTIP_GAP_DIP: f32 = 10.0;
/// Additional clearance reserved below the tooltip body for the unified bottom arrow tip.
pub const DOCK_TOOLTIP_ARROW_CLEARANCE_DIP: f32 = 6.0;
/// Tooltip capsule height in DIPs.
pub const DOCK_TOOLTIP_HEIGHT_DIP: f32 = 24.0;
/// Horizontal inner padding inside the same-canvas Dock tooltip capsule (`11.0 DIP` per side).
pub const DOCK_TOOLTIP_PAD_X_DIP: f32 = 11.0;
/// Extra horizontal tooltip clearance reserved across the fixed max-capacity Dock HWND (`48.0 DIP` per side).
pub const DOCK_TOOLTIP_SIDE_MARGIN_DIP: f32 = 96.0;
/// Minimum Dock tooltip capsule width in DIPs (`>= 2 * (7 * 1.25 + 11 + 5 + 2)`).
pub const DOCK_TOOLTIP_MIN_WIDTH_DIP: f32 = 56.0;
/// Tooltip capsule corner radius in DIPs.
pub const DOCK_TOOLTIP_RADIUS_DIP: f32 = 7.0;
/// Horizontal edge hysteresis inflation (DIPs) around the expanded Dock pill while hovering.
pub const DOCK_HOVER_HYSTERESIS_X_DIP: f32 = 16.0;
/// Top edge hysteresis inflation (DIPs) above the expanded Dock pill while hovering.
pub const DOCK_HOVER_HYSTERESIS_TOP_DIP: f32 = 28.0;
/// Bottom edge hysteresis inflation (DIPs) below the expanded Dock pill while hovering.
pub const DOCK_HOVER_HYSTERESIS_BOTTOM_DIP: f32 = 12.0;
/// Vertical slide offset applied when Smart Auto-Hide slides the Dock completely below the screen,
/// clearing pill height + bottom margin + full `POPOVER_SHADOW_MARGIN_DIP` (`36.0 DIP`) shadow bleed.
pub const DOCK_AUTO_HIDE_OFFSET_Y_DIP: f32 =
    DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP + POPOVER_SHADOW_MARGIN_DIP;
/// Height of the macOS red Dock unread badge pill in DIPs.
pub const DOCK_BADGE_HEIGHT_DIP: f32 = 17.0;
/// Minimum width of a circular 1-digit macOS Dock unread badge pill in DIPs.
pub const DOCK_BADGE_MIN_WIDTH_DIP: f32 = 17.0;
/// Font size of bold tabular unread count digits inside the Dock badge pill in DIPs.
pub const DOCK_BADGE_FONT_SIZE_DIP: f32 = 10.5;
/// Minimum effective resting Dock icon size in DIPs under screen-width overflow auto-shrink.
pub const DOCK_MIN_ICON_SIZE_DIP: f32 = 24.0;
/// Minimum horizontal clearance (DIPs) reserved on each left/right monitor edge before auto-shrink.
pub const DOCK_SCREEN_EDGE_MARGIN_DIP: f32 = 16.0;
/// Minimum transparent outer shadow headroom (DIPs, `>= 20.0 DIP`) reserved on each side of the
/// Dock pill so outer elevation shadows fade to exact `Alpha == 0` on the outermost `1px` perimeter.
pub const DOCK_SHADOW_MARGIN_DIP: f32 = 20.0;
/// Pointer drag displacement threshold (DIPs) required before a pinned Dock press enters drag mode.
pub const DOCK_DRAG_THRESHOLD_DIP: f32 = 8.0;
/// Upward pointer distance (DIPs) above the resting Dock pill top edge that arms drag-out unpin.
pub const DOCK_DRAG_OUT_THRESHOLD_DIP: f32 = 60.0;
/// Opacity applied to a dragged pinned Dock icon while armed for drag-out unpin removal.
pub const DOCK_DRAG_OUT_ALPHA: f32 = 0.45;
/// Minimum user-configurable resting Dock icon size in DIPs (`32.0..=72.0 DIP`).
pub const DOCK_CONFIG_MIN_ICON_SIZE_DIP: f32 = 32.0;
/// Maximum user-configurable resting Dock icon size in DIPs (`32.0..=72.0 DIP`).
pub const DOCK_CONFIG_MAX_ICON_SIZE_DIP: f32 = 72.0;
/// Minimum user-configurable cosine-bell hover magnification factor (`1.0` disables fisheye).
pub const DOCK_MIN_MAGNIFY_SCALE: f32 = 1.0;
/// Maximum user-configurable cosine-bell hover magnification factor (`2.0`).
pub const DOCK_MAX_MAGNIFY_SCALE: f32 = 2.0;
/// Minimum logical Dock overlay window height in DIPs (`(eff * max_scale + 94.0).max(128.0).ceil()`).
pub const DOCK_MIN_WINDOW_HEIGHT_DIP: f32 = 128.0;
/// Vertical headroom reserve added above `effective_icon_dip * max_scale` for bottom zone (`18`),
/// same-canvas tooltip zone (`40`), and `POPOVER_SHADOW_MARGIN_DIP` (`36`) = `94.0 DIP`.
pub const DOCK_WINDOW_HEADROOM_EXTRA_DIP: f32 = DOCK_BOTTOM_MARGIN_DIP
    + DOCK_PAD_BOTTOM_DIP
    + DOCK_DOT_SIZE_DIP
    + DOCK_DOT_GAP_DIP
    + DOCK_TOOLTIP_GAP_DIP
    + DOCK_TOOLTIP_ARROW_CLEARANCE_DIP
    + DOCK_TOOLTIP_HEIGHT_DIP
    + POPOVER_SHADOW_MARGIN_DIP;
/// Number of hops in a standard Dock attention bounce (`HSHELL_FLASH`).
pub const DOCK_ATTENTION_BOUNCE_HOPS: u32 = 5;
/// Full attention bounce cycle period in seconds (`0.58 s` gravity-sine hop + `0.55 s` pause = `1.13 s`).
pub const DOCK_ATTENTION_BOUNCE_CYCLE_SECS: f64 = 1.13;
/// Active gravity-sine hop duration within each attention bounce cycle (`580 ms`).
pub const DOCK_ATTENTION_BOUNCE_HOP_SECS: f64 = 0.58;
/// Peak upward lift (DIPs) during an attention bounce hop.
pub const DOCK_ATTENTION_BOUNCE_PEAK_DIP: f32 = 18.0;
/// Upper luminance hysteresis threshold switching running dots to dark high-contrast fill (`> 0.53`).
pub const DOCK_DOT_LIGHT_LUMA_HIGH: f32 = 0.53;
/// Lower luminance hysteresis threshold switching running dots back to light fill (`<= 0.45`).
pub const DOCK_DOT_LIGHT_LUMA_LOW: f32 = 0.45;
/// Canonical virtual Dock `app_id` for the pinnable Apps Launcher icon (`rune:apps`).
pub const DOCK_APPS_LAUNCHER_APP_ID: &str = "rune:apps";
/// Width of the frosted-glass Downloads Stack popover in DIPs.
pub const DOWNLOADS_STACK_POPOVER_WIDTH_DIP: f32 = 272.0;
/// Maximum number of recent files/folders displayed inside the Downloads Stack popover.
pub const DOWNLOADS_STACK_MAX_ITEMS: usize = 15;
/// Header row height inside the Downloads Stack popover in DIPs.
pub const DOWNLOADS_STACK_HEADER_HEIGHT_DIP: f32 = 30.0;
/// Standard file/folder entry row height inside the Downloads Stack popover in DIPs.
pub const DOWNLOADS_STACK_ROW_HEIGHT_DIP: f32 = 28.0;
/// Footer "Open in Explorer" action row height inside the Downloads Stack popover in DIPs.
pub const DOWNLOADS_STACK_FOOTER_HEIGHT_DIP: f32 = 30.0;

// ---------------------------------------------------------------------------
// Window Fan Popover Tokens
// ---------------------------------------------------------------------------

/// Maximum number of window preview cards rendered horizontally in a Window Fan flyout.
pub const WINDOW_FAN_MAX_CARDS: usize = 8;
/// Outer corner radius of the frosted-glass Window Fan flyout (`8 + 8 = 16 DIP`).
pub const WINDOW_FAN_CORNER_RADIUS_DIP: f32 = 16.0;
/// Outer container padding inside the Window Fan flyout in DIPs.
pub const WINDOW_FAN_PADDING_DIP: f32 = 8.0;
/// Header bar height (app name + window count) inside the Window Fan flyout in DIPs.
pub const WINDOW_FAN_HEADER_HEIGHT_DIP: f32 = 24.0;
/// Vertical gap between the Window Fan header and card strip in DIPs.
pub const WINDOW_FAN_HEADER_GAP_DIP: f32 = 6.0;
/// Default resting width of each horizontal Window Fan preview card in DIPs.
pub const WINDOW_FAN_CARD_WIDTH_DIP: f32 = 176.0;
/// Minimum compressed card width when 6..=8 cards share the horizontal strip in DIPs.
pub const WINDOW_FAN_CARD_MIN_WIDTH_DIP: f32 = 118.0;
/// Height of each Window Fan preview card in DIPs.
pub const WINDOW_FAN_CARD_HEIGHT_DIP: f32 = 142.0;
/// Horizontal gap between adjacent Window Fan preview cards in DIPs.
pub const WINDOW_FAN_CARD_GAP_DIP: f32 = 8.0;
/// Corner radius of each Window Fan preview card (`8 + 8 = 16 DIP` concentric with outer shell).
pub const WINDOW_FAN_CARD_RADIUS_DIP: f32 = 8.0;
/// Inner padding inside each Window Fan preview card in DIPs.
pub const WINDOW_FAN_CARD_PAD_DIP: f32 = 6.0;
/// Preview thumbnail viewport height inside a Window Fan card in DIPs.
pub const WINDOW_FAN_THUMB_HEIGHT_DIP: f32 = 102.0;
/// Corner radius of the thumbnail preview well inside a Window Fan card in DIPs.
pub const WINDOW_FAN_THUMB_RADIUS_DIP: f32 = 5.0;
/// Footer title row height inside a Window Fan card in DIPs.
pub const WINDOW_FAN_TITLE_HEIGHT_DIP: f32 = 22.0;
/// Maximum horizontal card-strip flyout width in DIPs before individual card widths compress.
pub const WINDOW_FAN_MAX_WIDTH_DIP: f32 = 1060.0;
/// Preferred resting width of each arc-fanned floating preview card in DIPs.
pub const WINDOW_FAN_ARC_CARD_WIDTH_DIP: f32 = 216.0;
/// Default height/width aspect ratio for arc-fanned window cards when live aspect is unavailable.
pub const WINDOW_FAN_ARC_DEFAULT_ASPECT: f32 = 0.62;
/// Minimum clamped height/width aspect ratio for arc-fanned window cards.
pub const WINDOW_FAN_ARC_MIN_ASPECT: f32 = 0.50;
/// Maximum clamped height/width aspect ratio for arc-fanned window cards.
pub const WINDOW_FAN_ARC_MAX_ASPECT: f32 = 0.78;
/// Radius (DIPs) of the imaginary circle on which the fanned cards sit.
pub const WINDOW_FAN_ARC_RADIUS_DIP: f32 = 640.0;
/// Maximum angular step (degrees) between adjacent arc-fanned cards.
pub const WINDOW_FAN_ARC_MAX_STEP_DEG: f32 = 12.0;
/// Maximum total angular spread (degrees) across the arc-fanned hand of cards.
pub const WINDOW_FAN_ARC_MAX_SPREAD_DEG: f32 = 64.0;
/// Radial outward hover lift distance (DIPs) when a fanned card is hovered.
pub const WINDOW_FAN_ARC_LIFT_DIP: f32 = 30.0;
/// Continuous squircle corner radius (DIPs) for arc-fanned floating preview cards.
pub const WINDOW_FAN_ARC_CORNER_RADIUS_DIP: f32 = 12.0;
/// Scale multiplier applied to the hovered card at full lift.
pub const WINDOW_FAN_ARC_HOVER_SCALE: f32 = 1.07;
/// Fraction of card tilt straightened when lifted on hover.
pub const WINDOW_FAN_ARC_HOVER_STRAIGHTEN: f32 = 0.30;
/// Height (DIPs) of the dark bottom title gradient scrim inside each fanned card.
pub const WINDOW_FAN_ARC_TITLE_FADE_DIP: f32 = 44.0;
/// Internal margin (DIPs) inside the transparent arc stage ensuring lifted corners never clip.
pub const WINDOW_FAN_ARC_STAGE_PAD_DIP: f32 = 12.0;

// ---------------------------------------------------------------------------
// Battery Popover Card Tokens (Concentric 20 = 8 + 12)
// ---------------------------------------------------------------------------

/// Fixed logical width (DIPs) of the MenuBar Battery popover card (`330.0 DIP`).
pub const BATTERY_POPOVER_WIDTH_DIP: f32 = 330.0;
/// Baseline logical height (DIPs) of the Battery popover card when health metrics are visible.
pub const BATTERY_POPOVER_HEIGHT_DIP: f32 = 278.0;
/// Outer inner padding inside the Battery popover card (`12.0 DIP`).
pub const BATTERY_POPOVER_PAD_DIP: f32 = 12.0;
/// Horizontal gap between the 3 power-flow tiles (`6.0 DIP`).
pub const BATTERY_POPOVER_TILE_GAP_DIP: f32 = 6.0;
/// Fixed height of each power-flow tile in DIPs.
pub const BATTERY_POPOVER_TILE_HEIGHT_DIP: f32 = 64.0;
/// Concentric corner radius of inner power-flow tiles (`8.0 DIP`, `8 + 12 = 20`).
pub const BATTERY_POPOVER_TILE_RADIUS_DIP: f32 = 8.0;
/// Segmented power breakdown bar height (`6.0 DIP`).
pub const BATTERY_POPOVER_BAR_HEIGHT_DIP: f32 = 6.0;

// ---------------------------------------------------------------------------
// Apps Launcher Floating Window Tokens
// ---------------------------------------------------------------------------

/// Fixed logical width of the macOS 26-style frosted-glass Apps Launcher card in DIPs
/// (`10*2 + 6*104 + 5*8 + 14(scrollbar gutter) = 698.0 DIP`).
pub const APPS_LAUNCHER_WIDTH_DIP: f32 = 698.0;
/// Fixed logical height of the Apps Launcher card in DIPs.
pub const APPS_LAUNCHER_HEIGHT_DIP: f32 = 540.0;
/// Outer corner radius of the Apps Launcher glass card (`10 + 10 = 20 DIP`).
pub const APPS_LAUNCHER_CORNER_RADIUS_DIP: f32 = 20.0;
/// Outer inner padding inside the Apps Launcher glass card (`10.0 DIP`).
pub const APPS_LAUNCHER_PADDING_DIP: f32 = 10.0;
/// Concentric inner surface corner radius inside the Apps Launcher (`10.0 DIP`, error `0.0`).
pub const APPS_LAUNCHER_INNER_RADIUS_DIP: f32 = 10.0;
/// Top search input capsule height in DIPs.
pub const APPS_LAUNCHER_SEARCH_HEIGHT_DIP: f32 = 40.0;
/// Category filter chip strip height in DIPs.
pub const APPS_LAUNCHER_CHIPS_HEIGHT_DIP: f32 = 30.0;
/// Recently Launched section total height (label + up to 6 tiles) in DIPs.
pub const APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP: f32 = 96.0;
/// Section label row height above the main application grid in DIPs.
pub const APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP: f32 = 22.0;
/// Number of tile columns in the Apps Launcher application grid.
pub const APPS_LAUNCHER_GRID_COLUMNS: usize = 6;
/// Individual application tile width in DIPs (`6*104 + 5*8 = 664`).
pub const APPS_LAUNCHER_TILE_WIDTH_DIP: f32 = 104.0;
/// Individual application tile height in DIPs.
pub const APPS_LAUNCHER_TILE_HEIGHT_DIP: f32 = 90.0;
/// Horizontal and vertical gap between application grid tiles in DIPs.
pub const APPS_LAUNCHER_TILE_GAP_DIP: f32 = 8.0;
/// Dedicated right-side interactive scrollbar track gutter width in DIPs.
pub const APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP: f32 = 14.0;
/// Square icon container size rendered inside each Apps Launcher grid tile in DIPs
/// (squircle visual footprint = `88%` = `42.2 DIP` + soft drop shadow headroom).
pub const APPS_LAUNCHER_TILE_ICON_SIZE_DIP: f32 = 48.0;
/// Maximum number of apps displayed in the Recently Launched row.
pub const APPS_LAUNCHER_MAX_RECENT: usize = 6;

// ---------------------------------------------------------------------------
// Popover & Context Menu Tokens
// ---------------------------------------------------------------------------

/// Minimum width of a dropdown / context menu popover in DIPs.
pub const POPOVER_MENU_MIN_WIDTH_DIP: f32 = 196.0;
/// Maximum width of a dropdown / context menu popover in DIPs.
pub const POPOVER_MENU_MAX_WIDTH_DIP: f32 = 320.0;
/// Continuous squircle outer corner radius for dropdown / context menus (`4353:2522`: `12.0 DIP`).
pub const POPOVER_MENU_CORNER_RADIUS_DIP: f32 = 12.0;
/// Container inner padding (top/bottom/left/right) for dropdown menus in DIPs (`5.0 DIP`).
pub const POPOVER_MENU_PADDING_DIP: f32 = 5.0;
/// Highlighted/selected menu row squircle corner radius in DIPs (`685:23679`: `8.0 DIP`,
/// `|12.0 - (8.0 + 5.0)| = 1.0 <= 1.0`).
pub const POPOVER_MENU_ROW_RADIUS_DIP: f32 = 8.0;
/// Standard interactive menu item row height in DIPs.
pub const POPOVER_MENU_ROW_HEIGHT_DIP: f32 = 24.0;
/// Menu section header row height in DIPs.
pub const POPOVER_MENU_HEADER_HEIGHT_DIP: f32 = 22.0;
/// Menu title row height in DIPs.
pub const POPOVER_MENU_TITLE_HEIGHT_DIP: f32 = 24.0;
/// Vertical gap between menu rows in DIPs.
pub const POPOVER_MENU_ITEM_GAP_DIP: f32 = 0.0;
/// Fixed left status/checkmark/icon slot width in DIPs.
pub const POPOVER_MENU_ICON_SLOT_WIDTH_DIP: f32 = 20.0;
/// Primary menu item font size in DIPs.
pub const POPOVER_MENU_FONT_SIZE_DIP: f32 = 13.0;
/// Right-aligned keyboard shortcut font size in DIPs.
pub const POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP: f32 = 12.0;
/// Opacity for right-aligned menu keyboard shortcut hints (`rgba(255,255,255,0.45)`).
pub const POPOVER_SHORTCUT_ALPHA: f32 = 0.45;
/// Vertical height of a menu separator slot in DIPs (`4353:3151`: `11.0 DIP`, centered `1px` line).
pub const POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP: f32 = 11.0;
/// Opacity for horizontal hairline separators (`rgba(255,255,255,0.10)`).
pub const POPOVER_SEPARATOR_ALPHA: f32 = 0.10;
/// Continuous squircle corner radius for lightweight tray tooltips (`7 DIP`).
pub const POPOVER_TOOLTIP_CORNER_RADIUS_DIP: f32 = 7.0;

// ---------------------------------------------------------------------------
// Control Center & About PC Tokens
// ---------------------------------------------------------------------------

/// Fixed outer width of Control Center in DIPs.
pub const CONTROL_CENTER_WIDTH_DIP: f32 = 320.0;
/// Outer squircle corner radius of Control Center (`20.0 DIP`).
pub const POPOVER_CORNER_RADIUS_DIP: f32 = 20.0;
/// Outer padding inside Control Center (`10.0 DIP`).
pub const CC_PAD_DIP: f32 = 10.0;
/// Bento grid gap between Control Center modules (`8.0 DIP`).
pub const CC_GAP_DIP: f32 = 8.0;
/// Inner Bento module squircle corner radius (`11.0 DIP`, `|20 - (11 + 10)| = 1.0 <= 1.0`).
pub const CC_MODULE_RADIUS_DIP: f32 = 11.0;
/// Full-width Sound / Media module width (`320 - 10*2 = 300.0 DIP`).
pub const CC_FULL_CARD_WIDTH_DIP: f32 = CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0;
/// Full-width Sound / Media module height (`68.0 DIP`).
pub const CC_FULL_CARD_HEIGHT_DIP: f32 = 68.0;
/// Two-column toggle / connectivity card width (`(300 - 8) / 2 = 146.0 DIP`).
pub const CC_BENTO_COL_W_DIP: f32 = 146.0;
/// Two-column toggle card height (`54.0 DIP`).
pub const CC_TOGGLE_CARD_HEIGHT_DIP: f32 = 54.0;
/// Horizontal inner padding inside 2-column Control Center toggle cards (`8.0 DIP`).
pub const CC_TOGGLE_PAD_X_DIP: f32 = 8.0;
/// Gap between the circular medallion and label column inside toggle cards (`7.0 DIP`).
pub const CC_TOGGLE_GAP_DIP: f32 = 7.0;
/// Primary title font size inside Control Center toggle cards (`12.0 DIP`).
pub const CC_TOGGLE_TITLE_FONT_SIZE_DIP: f32 = 12.0;
/// Subtitle font size inside Control Center toggle cards (`10.5 DIP`).
pub const CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP: f32 = 10.5;
/// Row 1 Bento block height (`54 * 3 + 8 * 2 = 178.0 DIP`):
/// Left = 3-row Connectivity Card (`Wired` / `Wireless` / `Bluetooth`);
/// Right = 3 stacked Bento toggle tiles (`Auto-Hide` / `Desktop Icons` / `Do Not Disturb`).
pub const CC_BENTO_ROW1_HEIGHT_DIP: f32 =
    CC_TOGGLE_CARD_HEIGHT_DIP * 3.0 + CC_GAP_DIP * 2.0;
/// Row 2 Bento 2-tile row height (`54.0 DIP`: symmetric `Reduce Motion` + `Energy Saver`).
pub const CC_BENTO_ROW2_HEIGHT_DIP: f32 = CC_TOGGLE_CARD_HEIGHT_DIP;
/// Left circular status medallion size inside Control Center toggle tiles (`28.0 x 28.0 DIP`).
pub const CC_MEDALLION_SIZE_DIP: f32 = 28.0;
/// Left circular interactive toggle zone size inside Connectivity rows (`32.0 x 32.0 DIP`).
pub const CC_CONNECTIVITY_CIRCLE_SIZE_DIP: f32 = 32.0;
/// Inner connectivity row padding inside the `11.0 DIP` Bento module (`4.0 DIP`).
pub const CC_CONNECTIVITY_PAD_DIP: f32 = 4.0;
/// Vertical gap between the 3 Connectivity capsule rows (`4.0 DIP`).
pub const CC_CONNECTIVITY_ROW_GAP_DIP: f32 = 4.0;
/// Exact height of each Connectivity capsule row (`(178 - 8 - 8) / 3 = 54.0 DIP`).
pub const CC_CONNECTIVITY_ROW_HEIGHT_DIP: f32 =
    (CC_BENTO_ROW1_HEIGHT_DIP - CC_CONNECTIVITY_PAD_DIP * 2.0 - CC_CONNECTIVITY_ROW_GAP_DIP * 2.0)
        / 3.0;
/// Inner connectivity hover row corner radius (`7.0 DIP`, `7 + 4 = 11`).
pub const CC_CONNECTIVITY_ROW_RADIUS_DIP: f32 = 7.0;
/// Pointer movement slop threshold (DIPs) distinguishing tap (`< 5.0`) from drag/pull.
pub const CC_GESTURE_CLICK_SLOP_DIP: f32 = 5.0;
/// Downward pull distance (DIPs) on any connectivity/sound row that triggers iOS floating sheet reveal.
pub const CC_PULL_DOWN_OPEN_THRESHOLD_DIP: f32 = 12.0;
/// Upward push distance (DIPs) on a floating sheet header that collapses it back into the Bento grid.
pub const CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP: f32 = 14.0;
/// Net width (DIPs) of an iOS Morphing Floating Sheet centered above Control Center (`306.0 DIP`).
pub const CC_FLOATING_SHEET_WIDTH_DIP: f32 = 306.0;
/// Width (DIPs) of the standalone MenuBar Network Switcher popover (`306.0 DIP`).
pub const NETWORK_POPOVER_WIDTH_DIP: f32 = 306.0;
/// Height (DIPs) of the standalone MenuBar Network Switcher popover (`418.0 DIP`).
pub const NETWORK_POPOVER_HEIGHT_DIP: f32 = 418.0;
/// Continuous superellipse corner radius (DIPs) of an iOS Morphing Floating Sheet (`22.0 DIP`).
pub const CC_FLOATING_SHEET_RADIUS_DIP: f32 = 22.0;
/// Scale applied to the background Control Center Bento grid while a floating sheet is open (`0.96`).
pub const CC_FLOATING_SHEET_BACKDROP_SCALE: f32 = 0.96;
/// Dimming scrim opacity covering the scaled background Bento grid (`rgba(0, 0, 0, 0.40)`).
pub const CC_FLOATING_SHEET_SCRIM_ALPHA: f32 = 0.40;
/// Floating sheet top iOS grabber pill width (`36.0 DIP`).
pub const CC_FLOATING_SHEET_GRABBER_W_DIP: f32 = 36.0;
/// Floating sheet top iOS grabber pill height (`4.0 DIP`).
pub const CC_FLOATING_SHEET_GRABBER_H_DIP: f32 = 4.0;
/// Floating sheet header circular master toggle diameter (`36.0 DIP`).
pub const CC_FLOATING_SHEET_HEADER_CIRCLE_DIP: f32 = 36.0;
/// Language toggle outer padding (`3.0 DIP`) around `8.0 DIP` pill segments (`8 + 3 = 11`).
pub const CC_LANG_PAD_DIP: f32 = 3.0;
/// Active language segment corner radius (`8.0 DIP`).
pub const CC_LANG_SEGMENT_RADIUS_DIP: f32 = 8.0;
/// Bottom footer telemetry + language row height (`42.0 DIP`, total height = `462.0 DIP`).
pub const CC_FOOTER_HEIGHT_DIP: f32 = 42.0;
/// Footer telemetry pill width (`172.0 DIP`, `172 + 8 + 120 = 300.0 DIP`).
pub const CC_TELEMETRY_PILL_W_DIP: f32 = 172.0;
/// Footer language pill width (`120.0 DIP`).
pub const CC_LOCALE_PILL_W_DIP: f32 = 120.0;
/// Fixed Control Center baseline height in DIPs (`10 + 178 + 8 + 54 + 8 + 68 + 8 + 68 + 8 + 42 + 10 = 462.0`).
pub const CONTROL_CENTER_TOTAL_HEIGHT_DIP: f32 = CC_PAD_DIP * 2.0
    + CC_BENTO_ROW1_HEIGHT_DIP
    + CC_GAP_DIP
    + CC_BENTO_ROW2_HEIGHT_DIP
    + CC_GAP_DIP
    + CC_FULL_CARD_HEIGHT_DIP
    + CC_GAP_DIP
    + CC_FULL_CARD_HEIGHT_DIP
    + CC_GAP_DIP
    + CC_FOOTER_HEIGHT_DIP;
/// Fixed width of the About This PC summary card in DIPs.
pub const ABOUT_PC_WIDTH_DIP: f32 = 336.0;
/// Fixed height of the About This PC summary card in DIPs.
pub const ABOUT_PC_HEIGHT_DIP: f32 = 264.0;

// ---------------------------------------------------------------------------
// Tahoe Mini Volume HUD Tokens
// ---------------------------------------------------------------------------

/// Width of the top-right Tahoe Mini Volume HUD capsule in DIPs.
pub const VOLUME_HUD_WIDTH_DIP: f32 = 228.0;
/// Height of the top-right Tahoe Mini Volume HUD capsule in DIPs.
pub const VOLUME_HUD_HEIGHT_DIP: f32 = 44.0;
/// Outer continuous squircle corner radius of the Tahoe Mini Volume HUD (`6 + 8 = 14 DIP`).
pub const VOLUME_HUD_CORNER_RADIUS_DIP: f32 = 14.0;
/// Horizontal padding inside the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_PAD_X_DIP: f32 = 12.0;
/// Vertical padding inside the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_PAD_Y_DIP: f32 = 8.0;
/// Speaker icon size inside the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_ICON_SIZE_DIP: f32 = 16.0;
/// Inner icon medallion corner radius inside the Tahoe Mini Volume HUD (`6.0 DIP`).
pub const VOLUME_HUD_ICON_BOX_RADIUS_DIP: f32 = 6.0;
/// Progress bar track height inside the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_TRACK_HEIGHT_DIP: f32 = 6.0;
/// Progress bar track corner radius inside the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_TRACK_RADIUS_DIP: f32 = 3.0;
/// Top anchor offset below the MenuBar for the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_MARGIN_TOP_DIP: f32 = 8.0;
/// Right anchor inset from the screen edge for the Tahoe Mini Volume HUD in DIPs.
pub const VOLUME_HUD_MARGIN_RIGHT_DIP: f32 = 12.0;

// ---------------------------------------------------------------------------
// Spotlight Tokens
// ---------------------------------------------------------------------------

/// Fixed logical width of the Spotlight overlay card in DIPs.
pub const SPOTLIGHT_WIDTH_DIP: f32 = 680.0;
/// Vertical placement of Spotlight's top edge as a fraction of monitor height (`20%`).
pub const SPOTLIGHT_TOP_RATIO: f32 = 0.20;
/// Continuous `n = 4.0` squircle outer corner radius of Spotlight (`10 + 6 = 16`).
pub const SPOTLIGHT_CORNER_RADIUS_DIP: f32 = 16.0;
/// Height of the Spotlight search bar row in DIPs.
pub const SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP: f32 = 52.0;
/// Search bar input font size in DIPs.
pub const SPOTLIGHT_SEARCH_FONT_SIZE_DIP: f32 = 20.0;
/// Height of the live calculator result banner in DIPs.
pub const SPOTLIGHT_CALC_ROW_HEIGHT_DIP: f32 = 48.0;
/// List container inner padding around result rows (`6.0 DIP`).
pub const SPOTLIGHT_LIST_PADDING_DIP: f32 = 6.0;
/// Height of each ranked Spotlight result row (`36.0 DIP`).
pub const SPOTLIGHT_RESULT_ROW_HEIGHT_DIP: f32 = 36.0;
/// Vertical gap between Spotlight result rows (`2.0 DIP`).
pub const SPOTLIGHT_RESULTS_ROW_GAP_DIP: f32 = 2.0;
/// Selected Spotlight result row squircle corner radius (`10.0 DIP`, `10 + 6 = 16`).
pub const SPOTLIGHT_RESULT_ROW_RADIUS_DIP: f32 = 10.0;
/// Ranked result row icon size (`24.0 x 24.0 DIP`).
pub const SPOTLIGHT_ICON_SIZE_DIP: f32 = 24.0;
/// Result row icon corner radius (`6.0 DIP`).
pub const SPOTLIGHT_ICON_RADIUS_DIP: f32 = 6.0;
/// Maximum number of ranked result rows displayed simultaneously.
pub const SPOTLIGHT_MAX_VISIBLE_RESULTS: usize = 8;

/// Uniform invisible outer margin reserved around floating overlay cards (`Menu`,
/// `ControlCenter`, `AboutThisPC`, `Spotlight`, `AppsLauncher`, `VolumeHud`, `ToastBanner`) so
/// 2-layer elevation shadows decay cleanly to `< 1 LSB` well before `clip_fade` and remain strictly
/// `Alpha == 0` on the outermost 1px HWND perimeter with zero rectangular cutoff halo.
pub const POPOVER_SHADOW_MARGIN_DIP: f32 = 36.0;

// ---------------------------------------------------------------------------
// Desktop Toast Notification Banner Tokens (macOS 27 Tier 3 Liquid Glass)
// ---------------------------------------------------------------------------

/// Fixed logical width of a floating macOS 27 desktop toast notification banner in DIPs (`344.0`).
pub const TOAST_BANNER_WIDTH_DIP: f32 = 344.0;
/// Minimum natural height of a single desktop toast banner card in DIPs (`64.0`).
pub const TOAST_BANNER_MIN_HEIGHT_DIP: f32 = 64.0;
/// Canonical initial/1-line-body height of a desktop toast banner card in DIPs (`77.0`).
pub const TOAST_BANNER_DEFAULT_HEIGHT_DIP: f32 = 77.0;
/// Continuous Apple squircle corner radius (`sm = 0.6`) of a desktop toast banner card (`20.0`).
pub const TOAST_BANNER_CORNER_RADIUS_DIP: f32 = 20.0;
/// Left inner padding inside a desktop toast banner card in DIPs (`12.0`).
pub const TOAST_BANNER_PAD_LEFT_DIP: f32 = 12.0;
/// Top inner padding inside a desktop toast banner card in DIPs (`12.0`).
pub const TOAST_BANNER_PAD_TOP_DIP: f32 = 12.0;
/// Right inner padding inside a desktop toast banner card in DIPs (`14.0`).
pub const TOAST_BANNER_PAD_RIGHT_DIP: f32 = 14.0;
/// Bottom inner padding inside a desktop toast banner card in DIPs (`12.0`).
pub const TOAST_BANNER_PAD_BOTTOM_DIP: f32 = 12.0;
/// Horizontal gap between app icon and text column inside a desktop toast banner in DIPs (`10.0`).
pub const TOAST_BANNER_CONTENT_GAP_DIP: f32 = 10.0;
/// Square app icon size rendered on the leading edge of a desktop toast banner (`36.0 × 36.0 DIP`).
pub const TOAST_BANNER_ICON_SIZE_DIP: f32 = 36.0;
/// Concentric squircle corner radius of the leading app icon (`8.0 DIP`, `8 + 12 = 20`).
pub const TOAST_BANNER_ICON_RADIUS_DIP: f32 = 8.0;
/// Vertical gap separating stacked desktop toast banners (`10.0 DIP`, matches `NotificationLane`).
pub const TOAST_BANNER_STACK_GAP_DIP: f32 = 10.0;
/// Right screen edge inset locking desktop toast banners to the monitor top-right (`16.0 DIP`).
pub const TOAST_BANNER_MARGIN_RIGHT_DIP: f32 = 16.0;
/// Top gap below the MenuBar locking desktop toast banners cleanly beneath the top bar (`12.0 DIP`).
pub const TOAST_BANNER_TOP_GAP_DIP: f32 = 12.0;
/// Horizontal slide-in / slide-out travel along the top-right X axis (`24.0 DIP`).
pub const TOAST_BANNER_SLIDE_X_DIP: f32 = 24.0;
/// Diameter of the top-left hover close pill (`×`) in DIPs (`20.0`).
pub const TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP: f32 = 20.0;
/// Top-left overhang offset (DIPs) of the hover close pill relative to the card corner (`-4.0`).
pub const TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP: f32 = -4.0;
/// Default auto-dismiss lifetime (seconds) for an unhovered desktop toast banner (`5.0 s`).
pub const TOAST_BANNER_DEFAULT_LIFETIME_SECS: f32 = 5.0;

// ---------------------------------------------------------------------------
// iPadOS-Style Bottom Home Indicator Tokens
// ---------------------------------------------------------------------------

/// Resting visual width of the bottom Home Indicator capsule in DIPs (`134.0 DIP`).
pub const HOME_INDICATOR_WIDTH_DIP: f32 = 134.0;
/// Visual height of the bottom Home Indicator capsule in DIPs (`5.0 DIP`).
pub const HOME_INDICATOR_HEIGHT_DIP: f32 = 5.0;
/// Full pill corner radius of the bottom Home Indicator capsule in DIPs (`2.5 DIP`).
pub const HOME_INDICATOR_RADIUS_DIP: f32 = 2.5;
/// Breathing clearance between capsule bottom edge and monitor bottom edge in DIPs (`7.0 DIP`).
pub const HOME_INDICATOR_BOTTOM_GAP_DIP: f32 = 7.0;
/// Outer stroke width framing the adaptive Home Indicator capsule in DIPs (`1.0 DIP`).
pub const HOME_INDICATOR_STROKE_WIDTH_DIP: f32 = 1.0;
/// Subtle bottom drop-shadow blur radius of the Home Indicator capsule in DIPs (`4.0 DIP`).
pub const HOME_INDICATOR_SHADOW_BLUR_DIP: f32 = 4.0;
/// Ergonomic `HTCLIENT` pointer trigger width centered on the capsule in DIPs (`168.0 DIP`).
pub const HOME_INDICATOR_HIT_WIDTH_DIP: f32 = 168.0;
/// Ergonomic `HTCLIENT` pointer trigger height flush against monitor bottom in DIPs (`16.0 DIP`).
pub const HOME_INDICATOR_HIT_HEIGHT_DIP: f32 = 16.0;
/// Lightweight topmost non-activating `HomeIndicatorWindow` logical width in DIPs (`180.0 DIP`).
pub const HOME_INDICATOR_WINDOW_WIDTH_DIP: f32 = 180.0;
/// Lightweight topmost non-activating `HomeIndicatorWindow` logical height in DIPs (`20.0 DIP`).
pub const HOME_INDICATOR_WINDOW_HEIGHT_DIP: f32 = 20.0;
/// Initial horizontal capsule width (DIPs) when emerging from screen bottom as Dock retracts.
pub const HOME_INDICATOR_EMERGE_START_WIDTH_DIP: f32 = 96.0;
/// Initial vertical downward offset (DIPs) when emerging from screen bottom as Dock retracts.
pub const HOME_INDICATOR_EMERGE_OFFSET_Y_DIP: f32 = 8.0;
/// Target expanded width (DIPs) when morphing horizontally into the waking Dock (`90 ms`).
pub const HOME_INDICATOR_WAKE_EXPAND_WIDTH_DIP: f32 = 184.0;
/// Initial high-clarity guidance opacity held for `2.5 s` after Dock retracts (`0.80`).
pub const HOME_INDICATOR_ACTIVE_OPACITY: f32 = 0.80;
/// Resting non-intrusive opacity under normal / maximized windows (`0.42`).
pub const HOME_INDICATOR_IDLE_OPACITY: f32 = 0.42;
/// Resting ultra-subtle opacity under normal `TrueFullscreen` windows with visible cursor (`0.28`).
pub const HOME_INDICATOR_FULLSCREEN_IDLE_OPACITY: f32 = 0.28;
/// Initial active hold duration (seconds) at `0.80` opacity before dimming (`2.5 s`).
pub const HOME_INDICATOR_IDLE_DELAY_SECS: f32 = 2.5;
/// Smooth dimming duration (seconds) from active `0.80` to idle `0.42`/`0.28` (`300 ms`).
pub const HOME_INDICATOR_IDLE_FADE_SECS: f32 = 0.30;
/// Wake morph expand + fade duration (seconds) when pointer triggers Dock reveal (`90 ms`).
pub const HOME_INDICATOR_WAKE_FADE_SECS: f32 = 0.090;
/// Soft fade-out duration (seconds) when immersive fullscreen game/video auto-hide engages (`140 ms`).
pub const HOME_INDICATOR_IMMERSIVE_FADE_SECS: f32 = 0.140;
/// Dock hide-retraction progress threshold (`60%`) at which the Home Indicator begins emerging.
pub const HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS: f32 = 0.60;
/// Default maximum number of concurrently active desktop toast banners (`3`).
pub const TOAST_BANNER_DEFAULT_MAX_ACTIVE: usize = 3;
/// Width of the soft edge fade inside `POPOVER_SHADOW_MARGIN_DIP` for horizontal/top sides.
pub const POPOVER_SOFT_CLIP_EDGE_DIP: f32 = 12.0;
/// Width of the soft edge fade at the bottom of the expanded floating window shadow box.
pub const POPOVER_SOFT_CLIP_BOTTOM_DIP: f32 = 14.0;
/// Ambient vertical drop-shadow offset (DIPs) beneath compact floating popovers/menus.
pub const POPOVER_SHADOW_OFFSET_Y_DIP: f32 = 7.0;
/// Ambient Gaussian drop-shadow radius (DIPs) beneath compact floating popovers/menus.
pub const POPOVER_SHADOW_BLUR_DIP: f32 = 10.5;
/// Ambient drop-shadow opacity beneath dark-mode compact floating popovers (`rgba(0, 0, 0, 0.24)`).
pub const POPOVER_SHADOW_ALPHA: f32 = 0.24;
/// Tight contact vertical drop-shadow offset (DIPs) anchoring compact floating popovers/menus.
pub const POPOVER_CONTACT_SHADOW_OFFSET_Y_DIP: f32 = 1.5;
/// Tight contact Gaussian radius (DIPs) anchoring compact floating popovers/menus.
pub const POPOVER_CONTACT_SHADOW_BLUR_DIP: f32 = 2.5;
/// Tight contact drop-shadow opacity beneath dark-mode compact popovers (`rgba(0, 0, 0, 0.12)`).
pub const POPOVER_CONTACT_SHADOW_ALPHA: f32 = 0.12;
/// Ambient vertical drop-shadow offset (DIPs) beneath larger floating panels (`ControlCenter`,
/// `AppsLauncher`, `Spotlight`).
pub const PANEL_SHADOW_OFFSET_Y_DIP: f32 = 9.0;
/// Ambient Gaussian drop-shadow radius (DIPs) beneath larger floating panels.
pub const PANEL_SHADOW_BLUR_DIP: f32 = 12.5;
/// Ambient drop-shadow opacity beneath dark-mode floating panels (`rgba(0, 0, 0, 0.28)`).
pub const PANEL_SHADOW_ALPHA: f32 = 0.28;
/// Tight contact vertical drop-shadow offset (DIPs) beneath larger floating panels.
pub const PANEL_CONTACT_SHADOW_OFFSET_Y_DIP: f32 = 2.0;
/// Tight contact Gaussian radius (DIPs) beneath larger floating panels.
pub const PANEL_CONTACT_SHADOW_BLUR_DIP: f32 = 3.0;
/// Tight contact drop-shadow opacity beneath dark-mode floating panels (`rgba(0, 0, 0, 0.13)`).
pub const PANEL_CONTACT_SHADOW_ALPHA: f32 = 0.13;
/// Outer 1px dark contour contrast outline opacity (`rgba(0, 0, 0, 0.28)`).
pub const POPOVER_OUTLINE_ALPHA: f32 = 0.28;
/// Top opacity of the continuous 1px inner specular highlight (`rgba(255, 255, 255, 0.20)`).
pub const POPOVER_INNER_BEZEL_TOP_ALPHA: f32 = 0.20;
/// Bottom opacity of the continuous 1px inner specular highlight (`rgba(255, 255, 255, 0.07)`).
pub const POPOVER_INNER_BEZEL_BOTTOM_ALPHA: f32 = 0.07;

/// All nested corner-radius specifications enforced against the Corner Concentricity Law.
pub const CONCENTRIC_CORNER_SPECS: &[ConcentricCornerSpec] = &[
    ConcentricCornerSpec {
        name: "menubar_capsule",
        r_outer: MENUBAR_OUTER_CORNER_RADIUS_DIP,
        r_inner: MENUBAR_CAPSULE_EFFECTIVE_RADIUS_DIP,
        padding: MENUBAR_CAPSULE_INSET_Y_DIP,
    },
    ConcentricCornerSpec {
        name: "dock_pill_icons",
        r_outer: DOCK_CORNER_RADIUS_DIP,
        r_inner: DOCK_ICON_CORNER_RADIUS_DIP,
        padding: DOCK_PAD_TOP_DIP,
    },
    ConcentricCornerSpec {
        name: "popover_menu_row",
        r_outer: POPOVER_MENU_CORNER_RADIUS_DIP,
        r_inner: POPOVER_MENU_ROW_RADIUS_DIP,
        padding: POPOVER_MENU_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "control_center_module",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: CC_MODULE_RADIUS_DIP,
        padding: CC_PAD_DIP,
    },
    ConcentricCornerSpec {
        name: "control_center_nested_row",
        r_outer: CC_MODULE_RADIUS_DIP,
        r_inner: CC_CONNECTIVITY_ROW_RADIUS_DIP,
        padding: CC_CONNECTIVITY_PAD_DIP,
    },
    ConcentricCornerSpec {
        name: "control_center_lang_segment",
        r_outer: CC_MODULE_RADIUS_DIP,
        r_inner: CC_LANG_SEGMENT_RADIUS_DIP,
        padding: CC_LANG_PAD_DIP,
    },
    ConcentricCornerSpec {
        name: "spotlight_result_row",
        r_outer: SPOTLIGHT_CORNER_RADIUS_DIP,
        r_inner: SPOTLIGHT_RESULT_ROW_RADIUS_DIP,
        padding: SPOTLIGHT_LIST_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "volume_hud",
        r_outer: VOLUME_HUD_CORNER_RADIUS_DIP,
        r_inner: VOLUME_HUD_ICON_BOX_RADIUS_DIP,
        padding: VOLUME_HUD_PAD_Y_DIP,
    },
    ConcentricCornerSpec {
        name: "window_fan_card",
        r_outer: WINDOW_FAN_CORNER_RADIUS_DIP,
        r_inner: WINDOW_FAN_CARD_RADIUS_DIP,
        padding: WINDOW_FAN_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "apps_launcher_inner",
        r_outer: APPS_LAUNCHER_CORNER_RADIUS_DIP,
        r_inner: APPS_LAUNCHER_INNER_RADIUS_DIP,
        padding: APPS_LAUNCHER_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "toast_banner_icon",
        r_outer: TOAST_BANNER_CORNER_RADIUS_DIP,
        r_inner: TOAST_BANNER_ICON_RADIUS_DIP,
        padding: TOAST_BANNER_PAD_TOP_DIP,
    },
    ConcentricCornerSpec {
        name: "battery_popover_tile",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: BATTERY_POPOVER_TILE_RADIUS_DIP,
        padding: BATTERY_POPOVER_PAD_DIP,
    },
    ConcentricCornerSpec {
        name: "desktop_widget_card",
        r_outer: 22.0,
        r_inner: 8.0,
        padding: 14.0,
    },
];

// Compile-time invariants enforced unconditionally during `cargo check` / compilation:
const _: () = {
    assert!(SQUIRCLE_EXPONENT == 4.0);
    assert!(OPTICAL_TIER1_BLUR_SIGMA_MAX_PX <= 2.0);
    assert!(OPTICAL_TIER1_TINT_DARK_SRGB[3] <= 0.05);
    assert!(OPTICAL_TIER1_TINT_LIGHT_SRGB[3] <= 0.05);

    // 4-tier optical density monotonicity (blur sigma and light/dark opacity).
    assert!(OPTICAL_TIER1_BLUR_SIGMA_MAX_PX < OPTICAL_TIER2_BLUR_SIGMA_PX);
    assert!(OPTICAL_TIER2_BLUR_SIGMA_PX < OPTICAL_TIER3_BLUR_SIGMA_PX);
    assert!(OPTICAL_TIER3_BLUR_SIGMA_PX < OPTICAL_TIER4_BLUR_SIGMA_PX);
    assert!(OPTICAL_TIER1_TINT_DARK_SRGB[3] < OPTICAL_TIER2_TINT_DARK_SRGB[3]);
    assert!(OPTICAL_TIER2_TINT_DARK_SRGB[3] < OPTICAL_TIER3_TINT_DARK_SRGB[3]);
    assert!(OPTICAL_TIER3_TINT_DARK_SRGB[3] < OPTICAL_TIER4_TINT_DARK_SRGB[3]);
    assert!(OPTICAL_TIER1_TINT_LIGHT_SRGB[3] < OPTICAL_TIER2_TINT_LIGHT_SRGB[3]);
    assert!(OPTICAL_TIER2_TINT_LIGHT_SRGB[3] < OPTICAL_TIER3_TINT_LIGHT_SRGB[3]);
    assert!(OPTICAL_TIER3_TINT_LIGHT_SRGB[3] < OPTICAL_TIER4_TINT_LIGHT_SRGB[3]);

    // Input 3-state smoked surface opacity monotonicity (Rest < Hover < Focused).
    assert!(INPUT_REST_FILL_DARK_SRGB[3] < INPUT_HOVER_FILL_DARK_SRGB[3]);
    assert!(INPUT_HOVER_FILL_DARK_SRGB[3] < INPUT_FOCUS_FILL_DARK_SRGB[3]);
    assert!(INPUT_REST_FILL_LIGHT_SRGB[3] < INPUT_HOVER_FILL_LIGHT_SRGB[3]);
    assert!(INPUT_HOVER_FILL_LIGHT_SRGB[3] < INPUT_FOCUS_FILL_LIGHT_SRGB[3]);

    // Shadow margin must stay >= 2.5 * max(blur_radius) so Gaussians decay to < 1 LSB before clip.
    assert!(POPOVER_SHADOW_MARGIN_DIP >= 2.5 * POPOVER_SHADOW_BLUR_DIP);
    assert!(POPOVER_SHADOW_MARGIN_DIP >= 2.5 * PANEL_SHADOW_BLUR_DIP);

    // Control Center exact spatial budget math.
    assert!(CONTROL_CENTER_TOTAL_HEIGHT_DIP == 462.0);
    assert!(CC_BENTO_COL_W_DIP * 2.0 + CC_GAP_DIP == CC_FULL_CARD_WIDTH_DIP);
    assert!(CC_TELEMETRY_PILL_W_DIP + CC_GAP_DIP + CC_LOCALE_PILL_W_DIP == CC_FULL_CARD_WIDTH_DIP);

    // Concentric corner equation across every registered pair.
    let mut i = 0;
    while i < CONCENTRIC_CORNER_SPECS.len() {
        assert!(CONCENTRIC_CORNER_SPECS[i].error_dip() <= CONCENTRICITY_MAX_ERROR_DIP);
        i += 1;
    }
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_concentric_corner_specs_satisfy_baseline_law() {
        for spec in CONCENTRIC_CORNER_SPECS {
            let err = spec.error_dip();
            assert!(
                err <= CONCENTRICITY_MAX_ERROR_DIP,
                "concentricity violated for {}: R_outer={}, R_inner={}, pad={}, err={err}",
                spec.name,
                spec.r_outer,
                spec.r_inner,
                spec.padding
            );
        }
        assert_eq!(CONTROL_CENTER_TOTAL_HEIGHT_DIP, 462.0);
        assert_eq!(CC_BENTO_ROW1_HEIGHT_DIP, 178.0);
        assert_eq!(CC_CONNECTIVITY_ROW_HEIGHT_DIP, 54.0);
        assert_eq!(DOCK_PILL_HEIGHT_DIP, 64.0);
    }
}
