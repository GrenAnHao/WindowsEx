//! Apple macOS HIG-compliant `DockView`: floating continuous squircle glass pill,
//! zero-lag cosine-bell fisheye magnification with Rune analytic envelope spring, launch bounce,
//! flat running dots, macOS vertical divider + live Recycle Bin, Smart Auto-Hide slide, and
//! hovering `TooltipPill`.

use std::f32::consts::PI;

use macos_kit::materials::liquid_glass_spec_for_tier;
use macos_kit::tokens::glass::DOCK_GLASS_PRESET;
use macos_kit::{GlassBackdropMode, GlassTier, MacTheme};
use rune::{
    Align, Anim, CartoucheSpec, Color, Cx, El, FigmaBlendMode, Icon, InnerShadowSpec,
    LiquidGlassSpec, PointerEvent, Shadow, SurfaceFit, TextStyle, Transition, Tx, col, el, icon,
    row, text,
};

use crate::colors::{
    GlassMaterialVariant, accent_blue, adaptive_running_dot_color,
    apply_dock_liquid_glass_rim_with_accessibility, apply_glass_surface, dock_divider_color,
    fallback_monogram, fallback_tile_gradient, srgb_rgba,
};
use crate::i18n::UiLocale;
use crate::motion::{
    GLASS_PRESS_DOCK_ICON_SCALE, REDUCE_MOTION_MAX_FADE_MS, SPRING_GLASS_PRESS_DOWN,
    SPRING_GLASS_PRESS_RELEASE,
};
use crate::state::{
    DockBoundsDip, DockItemState, DockState, DownloadsStackViewState, RecycleBinViewState,
};
pub use crate::tokens::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_ATTENTION_BOUNCE_CYCLE_SECS, DOCK_ATTENTION_BOUNCE_HOP_SECS,
    DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP, DOCK_AUTO_HIDE_OFFSET_Y_DIP,
    DOCK_BADGE_FONT_SIZE_DIP, DOCK_BADGE_HEIGHT_DIP, DOCK_BADGE_MIN_WIDTH_DIP,
    DOCK_BOTTOM_MARGIN_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_HEIGHT_DIP, DOCK_DIVIDER_SIDE_MARGIN_DIP,
    DOCK_DIVIDER_SLOT_SPAN_DIP, DOCK_DIVIDER_WIDTH_DIP, DOCK_DOT_GAP_DIP,
    DOCK_DOT_LIGHT_LUMA_HIGH, DOCK_DOT_LIGHT_LUMA_LOW, DOCK_DOT_SIZE_DIP, DOCK_DRAG_OUT_ALPHA,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_DRAG_THRESHOLD_DIP,
    DOCK_FISHEYE_MAX_SCALE as DOCK_MAX_SCALE, DOCK_FISHEYE_RADIUS_DIP,
    DOCK_HOVER_HYSTERESIS_BOTTOM_DIP, DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP,
    DOCK_ICON_BASE_SIZE_DIP, DOCK_ICON_CORNER_RADIUS_DIP, DOCK_ICON_GAP_DIP,
    DOCK_MAX_MAGNIFY_SCALE, DOCK_MIN_ICON_SIZE_DIP, DOCK_MIN_MAGNIFY_SCALE,
    DOCK_MIN_WINDOW_HEIGHT_DIP, DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP,
    DOCK_PILL_HEIGHT_DIP, DOCK_SCREEN_EDGE_MARGIN_DIP, DOCK_SHADOW_MARGIN_DIP,
    DOCK_TOOLTIP_ARROW_CLEARANCE_DIP, DOCK_TOOLTIP_GAP_DIP, DOCK_TOOLTIP_HEIGHT_DIP,
    DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_PAD_X_DIP, DOCK_TOOLTIP_RADIUS_DIP,
    DOCK_TOOLTIP_SIDE_MARGIN_DIP, DOCK_WINDOW_HEADROOM_EXTRA_DIP, DOCK_WINDOW_HEIGHT_DIP,
};
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;

/// Three-zone Dock layout configuration shared across `shell-ui`, `shell-app`, and
/// `shell-compositor`:
/// - Zone 1 (`0..pinned_count`): Pinned apps
/// - Divider 1 (`1px`, symmetric `8.0 DIP` margins): rendered iff `pinned_count > 0 && app_count > pinned_count`
/// - Zone 2 (`pinned_count..app_count`): Recent + unpinned running apps
/// - Divider 2 (`1px`, symmetric `8.0 DIP` margins): rendered iff `app_count > 0`
/// - Zone 3 (`trailing_utility_count`): `[Downloads Stack?, Recycle Bin]` (`1` or `2` slots)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockLayoutConfig {
    pub base_icon_dip: f32,
    pub max_scale: f32,
    pub pinned_count: usize,
    pub trailing_utility_count: usize,
}

impl Default for DockLayoutConfig {
    fn default() -> Self {
        Self {
            base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
            max_scale: DOCK_MAX_SCALE,
            pinned_count: 0,
            trailing_utility_count: 1,
        }
    }
}

impl DockLayoutConfig {
    /// Returns a clamped copy honoring the user-configurable resting icon size (`32.0..=72.0 DIP`),
    /// hover magnification (`1.0..=2.0`), and trailing utility slot count (`1..=2`).
    #[inline]
    pub fn normalized(self) -> Self {
        let base_icon_dip = if self.base_icon_dip.is_finite() {
            self.base_icon_dip
                .clamp(DOCK_CONFIG_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP)
        } else {
            DOCK_ICON_BASE_SIZE_DIP
        };
        let max_scale = if self.max_scale.is_finite() {
            self.max_scale
                .clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
        } else {
            DOCK_MAX_SCALE
        };
        Self {
            base_icon_dip,
            max_scale,
            pinned_count: self.pinned_count,
            trailing_utility_count: self.trailing_utility_count.clamp(1, 2),
        }
    }

    /// Returns `true` when Divider 1 (between Pinned and Recent/Running) is visible.
    #[inline]
    pub fn has_pinned_divider(&self, app_count: usize) -> bool {
        self.pinned_count > 0 && app_count > self.pinned_count
    }

    /// Returns `true` when Divider 2 (before Downloads Stack / Recycle Bin) is visible.
    #[inline]
    pub fn has_trailing_divider(&self, app_count: usize) -> bool {
        app_count > 0
    }

    /// Total number of `1px` vertical dividers rendered on the Dock (`0`, `1`, or `2`).
    #[inline]
    pub fn divider_count(&self, app_count: usize) -> usize {
        usize::from(self.has_pinned_divider(app_count))
            + usize::from(self.has_trailing_divider(app_count))
    }

    /// Total number of icon slots across all three zones (`app_count + trailing_utility_count`).
    #[inline]
    pub fn total_slots(&self, app_count: usize) -> usize {
        app_count + self.trailing_utility_count.clamp(1, 2)
    }
}

/// Computes the required logical Dock overlay window height in DIPs to accommodate peak hover
/// magnification, same-canvas tooltip headroom, bottom zone, and full `POPOVER_SHADOW_MARGIN_DIP`
/// (`36.0 DIP`) without clipping:
/// `dock_window_height = (effective_icon_dip * max_scale + 94.0).max(128.0).ceil()`.
#[inline]
pub fn compute_dock_window_height_dip(effective_icon_dip: f32, max_scale: f32) -> f32 {
    let eff = if effective_icon_dip.is_finite() {
        effective_icon_dip.clamp(DOCK_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP)
    } else {
        DOCK_ICON_BASE_SIZE_DIP
    };
    let scale = if max_scale.is_finite() {
        max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
    } else {
        DOCK_MAX_SCALE
    };
    (eff * scale + DOCK_WINDOW_HEADROOM_EXTRA_DIP)
        .max(DOCK_MIN_WINDOW_HEIGHT_DIP)
        .ceil()
}

/// Computes the fixed maximum-capacity logical Dock canvas size `(width_dip, height_dip, metrics)`
/// for a full three-zone [`DockLayoutConfig`] on a display of logical width `monitor_width_dip`.
///
/// Pre-allocating the single Dock HWND / `wgpu` SwapChain to this size guarantees **0 `SetWindowPos`**
/// and **0 `surface.configure`** calls throughout hover sweep, fisheye expansion, and tooltip text
/// switching:
/// - `width = min(monitor_width_dip, L + M_max * R + 2 * end_cap_pad + 2 * POPOVER_SHADOW_MARGIN_DIP + DOCK_TOOLTIP_SIDE_MARGIN_DIP)`
/// - `height = (eff * max_scale + DOCK_WINDOW_HEADROOM_EXTRA_DIP).max(DOCK_MIN_WINDOW_HEIGHT_DIP).ceil()`
pub fn compute_dock_max_canvas_size_dip(
    app_count: usize,
    config: &DockLayoutConfig,
    monitor_width_dip: f32,
) -> (f32, f32, DockScaleMetrics) {
    let cfg = config.normalized();
    let max_w = if monitor_width_dip.is_finite() && monitor_width_dip > 0.0 {
        monitor_width_dip.max(320.0)
    } else {
        1920.0
    };
    let metrics = DockScaleMetrics::for_layout(app_count, &cfg, max_w);
    let window_h_dip = metrics.window_height_dip(cfg.max_scale);
    let total_slots = cfg.total_slots(app_count).max(1);
    let divider_count = cfg
        .divider_count(app_count)
        .min(total_slots.saturating_sub(1));
    let rest_axis_l = (total_slots as f32) * (metrics.effective_icon_dip + metrics.icon_gap_dip)
        + (divider_count as f32) * metrics.divider_slot_span_dip();
    let end_cap_pad = metrics.end_cap_pad_x_dip();
    let max_extra = (cfg.max_scale - 1.0).max(0.0);
    let radius = metrics.fisheye_radius_dip();
    let raw_w = rest_axis_l
        + max_extra * radius
        + 2.0 * end_cap_pad
        + 2.0 * POPOVER_SHADOW_MARGIN_DIP
        + DOCK_TOOLTIP_SIDE_MARGIN_DIP;
    let min_w = (rest_axis_l + 2.0 * end_cap_pad + 2.0 * DOCK_SHADOW_MARGIN_DIP)
        .min(max_w)
        .max(320.0);
    let window_w_dip = raw_w.ceil().clamp(min_w, max_w);
    (window_w_dip, window_h_dip, metrics)
}

/// Parametric Dock geometry metrics derived from monitor width, slot count, and configured resting
/// icon size. Preserves the Corner Concentricity Law (`|R_outer - (R_inner + Padding)| <= 1.0 DIP`),
/// `n = 4.0` continuous squircle corners, `>= 20.0 DIP` transparent outer shadow headroom, and the
/// flat `4x4 DIP` running-dot bottom baseline at every auto-shrunk size (`24.0..=base_icon_dip`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockScaleMetrics {
    pub base_icon_dip: f32,
    pub effective_icon_dip: f32,
    pub icon_gap_dip: f32,
    pub icon_radius_dip: f32,
    pub pad_x_dip: f32,
    pub pad_top_dip: f32,
    pub pad_bottom_dip: f32,
    pub dot_gap_dip: f32,
    pub dot_size_dip: f32,
    pub divider_width_dip: f32,
    pub divider_height_dip: f32,
    pub divider_side_margin_dip: f32,
    pub divider_extra_span_dip: f32,
    pub pill_height_dip: f32,
    pub pill_radius_dip: f32,
    pub is_shrunk: bool,
}

impl Default for DockScaleMetrics {
    fn default() -> Self {
        Self::default_unshrunk()
    }
}

impl DockScaleMetrics {
    /// Returns the baseline unshrunk HIG metrics (`44.0 DIP` icons, `64.0 DIP` pill height,
    /// `18.0 DIP` outer squircle radius).
    #[inline]
    pub const fn default_unshrunk() -> Self {
        Self {
            base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
            effective_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
            icon_gap_dip: DOCK_ICON_GAP_DIP,
            icon_radius_dip: DOCK_ICON_CORNER_RADIUS_DIP,
            pad_x_dip: DOCK_PAD_X_DIP,
            pad_top_dip: DOCK_PAD_TOP_DIP,
            pad_bottom_dip: DOCK_PAD_BOTTOM_DIP,
            dot_gap_dip: DOCK_DOT_GAP_DIP,
            dot_size_dip: DOCK_DOT_SIZE_DIP,
            divider_width_dip: DOCK_DIVIDER_WIDTH_DIP,
            divider_height_dip: DOCK_DIVIDER_HEIGHT_DIP,
            divider_side_margin_dip: DOCK_DIVIDER_SIDE_MARGIN_DIP,
            divider_extra_span_dip: DOCK_DIVIDER_EXTRA_SPAN_DIP,
            pill_height_dip: DOCK_PILL_HEIGHT_DIP,
            pill_radius_dip: DOCK_CORNER_RADIUS_DIP,
            is_shrunk: false,
        }
    }

    fn from_effective_icon(base_icon_dip: f32, effective_icon_dip: f32, is_shrunk: bool) -> Self {
        let base = if base_icon_dip.is_finite() {
            base_icon_dip.clamp(DOCK_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP)
        } else {
            DOCK_ICON_BASE_SIZE_DIP
        };
        let eff = effective_icon_dip.clamp(DOCK_MIN_ICON_SIZE_DIP, base);
        if !is_shrunk && (eff - DOCK_ICON_BASE_SIZE_DIP).abs() < 1e-4 {
            return Self::default_unshrunk();
        }

        let icon_gap_dip = (eff * (DOCK_ICON_GAP_DIP / DOCK_ICON_BASE_SIZE_DIP)).clamp(2.0, 7.0);
        let icon_radius_dip =
            (eff * (DOCK_ICON_CORNER_RADIUS_DIP / DOCK_ICON_BASE_SIZE_DIP)).clamp(6.0, 18.0);
        // Keep `pad_top_dip = 8.0` so `pill_height_dip = effective_icon_dip + 20.0` holds across
        // every configurable (`32..=72 DIP`) and auto-shrunk (`24..=72 DIP`) size while keeping
        // `concentricity_error_top_dip() == 0.0` and `concentricity_error_side_dip() <= 1.0`.
        let pad_top_dip = DOCK_PAD_TOP_DIP;
        let pill_radius_dip = icon_radius_dip + pad_top_dip;
        let pad_x_dip = pad_top_dip + 1.0;
        let divider_side_margin_dip = if is_shrunk {
            let shrink_ratio = (eff / DOCK_ICON_BASE_SIZE_DIP).min(1.0);
            (DOCK_DIVIDER_SIDE_MARGIN_DIP * shrink_ratio).max(icon_gap_dip + 1.0)
        } else {
            DOCK_DIVIDER_SIDE_MARGIN_DIP
        };
        let divider_width_dip = DOCK_DIVIDER_WIDTH_DIP;
        let divider_height_dip = (eff * (DOCK_DIVIDER_HEIGHT_DIP / DOCK_ICON_BASE_SIZE_DIP))
            .round()
            .max(18.0);
        let divider_extra_span_dip =
            divider_side_margin_dip * 2.0 + divider_width_dip - icon_gap_dip;
        let pill_height_dip =
            pad_top_dip + eff + DOCK_DOT_GAP_DIP + DOCK_DOT_SIZE_DIP + DOCK_PAD_BOTTOM_DIP;

        Self {
            base_icon_dip: base,
            effective_icon_dip: eff,
            icon_gap_dip,
            icon_radius_dip,
            pad_x_dip,
            pad_top_dip,
            pad_bottom_dip: DOCK_PAD_BOTTOM_DIP,
            dot_gap_dip: DOCK_DOT_GAP_DIP,
            dot_size_dip: DOCK_DOT_SIZE_DIP,
            divider_width_dip,
            divider_height_dip,
            divider_side_margin_dip,
            divider_extra_span_dip,
            pill_height_dip,
            pill_radius_dip,
            is_shrunk,
        }
    }

    /// Computes auto-shrunk Dock metrics for `slot_count` total slots (apps + optional Recycle Bin)
    /// on a display/canvas of logical width `monitor_width_dip` with `0` or `1` divider.
    ///
    /// Keeps at least `max(16.0 DIP screen edge margin, 20.0 DIP shadow margin)` clear on both left
    /// and right sides whenever `DOCK_MIN_ICON_SIZE_DIP` (`24.0 DIP`) fits inside the monitor.
    pub fn for_monitor(
        base_icon_dip: f32,
        slot_count: usize,
        has_divider: bool,
        monitor_width_dip: f32,
    ) -> Self {
        Self::for_monitor_with_dividers(
            base_icon_dip,
            slot_count,
            usize::from(has_divider),
            monitor_width_dip,
        )
    }

    /// Computes auto-shrunk Dock metrics for `slot_count` total slots and `divider_count` (`0..=2`)
    /// `1px` vertical dividers on a monitor/canvas of logical width `monitor_width_dip`.
    pub fn for_monitor_with_dividers(
        base_icon_dip: f32,
        slot_count: usize,
        divider_count: usize,
        monitor_width_dip: f32,
    ) -> Self {
        let base = if base_icon_dip.is_finite() {
            base_icon_dip.clamp(DOCK_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP)
        } else {
            DOCK_ICON_BASE_SIZE_DIP
        };
        let slots = slot_count.max(1);
        let divs = divider_count.min(slots.saturating_sub(1));
        let full = Self::from_effective_icon(base, base, false);
        if !monitor_width_dip.is_finite() || monitor_width_dip <= 0.0 {
            return full;
        }

        let side_reserve = DOCK_SCREEN_EDGE_MARGIN_DIP.max(DOCK_SHADOW_MARGIN_DIP);
        let max_pill_w = (monitor_width_dip - side_reserve * 2.0).max(0.0);
        if full.pill_width_for_slots_and_dividers(slots, divs) <= max_pill_w + 1e-3 {
            return full;
        }

        let gap_ratio = DOCK_ICON_GAP_DIP / DOCK_ICON_BASE_SIZE_DIP;
        let denom = (slots as f32) + (slots.saturating_sub(1) as f32) * gap_ratio;
        let div_est = (divs as f32) * DOCK_DIVIDER_EXTRA_SPAN_DIP;
        let mut eff = ((max_pill_w - DOCK_PAD_X_DIP * 2.0 - div_est) / denom)
            .floor()
            .clamp(DOCK_MIN_ICON_SIZE_DIP, base);

        // Step up to the largest integer DIP strictly below `base` that still fits inside `max_pill_w`.
        while eff + 1.0 < base {
            let next = Self::from_effective_icon(base, eff + 1.0, true);
            if next.pill_width_for_slots_and_dividers(slots, divs) <= max_pill_w + 1e-3 {
                eff += 1.0;
            } else {
                break;
            }
        }
        while eff > DOCK_MIN_ICON_SIZE_DIP {
            let cand = Self::from_effective_icon(base, eff, true);
            if cand.pill_width_for_slots_and_dividers(slots, divs) <= max_pill_w + 1e-3 {
                return cand;
            }
            eff = (eff - 1.0).max(DOCK_MIN_ICON_SIZE_DIP);
        }

        Self::from_effective_icon(base, DOCK_MIN_ICON_SIZE_DIP, true)
    }

    /// Computes auto-shrunk Dock metrics for a full three-zone [`DockLayoutConfig`].
    #[inline]
    pub fn for_layout(
        app_count: usize,
        config: &DockLayoutConfig,
        monitor_width_dip: f32,
    ) -> Self {
        let cfg = config.normalized();
        Self::for_monitor_with_dividers(
            cfg.base_icon_dip,
            cfg.total_slots(app_count),
            cfg.divider_count(app_count),
            monitor_width_dip,
        )
    }

    /// Returns the total resting pill width in DIPs for `slot_count` settled slots (`presence = 1.0`)
    /// with `0` or `1` vertical divider.
    #[inline]
    pub fn pill_width_for_slots(&self, slot_count: usize, has_divider: bool) -> f32 {
        self.pill_width_for_slots_and_dividers(slot_count, usize::from(has_divider))
    }

    /// Returns the total resting pill width in DIPs for `slot_count` settled slots (`presence = 1.0`)
    /// and `divider_count` (`0..=2`) `1px` vertical dividers.
    #[inline]
    pub fn pill_width_for_slots_and_dividers(
        &self,
        slot_count: usize,
        divider_count: usize,
    ) -> f32 {
        let slots = slot_count.max(1);
        let divs = divider_count.min(slots.saturating_sub(1));
        let div_span = (divs as f32) * self.divider_extra_span_dip;
        self.pad_x_dip * 2.0
            + (slots as f32) * self.effective_icon_dip
            + (slots.saturating_sub(1) as f32) * self.icon_gap_dip
            + div_span
    }

    /// Returns the required logical Dock window height in DIPs for these metrics and `max_scale`.
    #[inline]
    pub fn window_height_dip(&self, max_scale: f32) -> f32 {
        compute_dock_window_height_dip(self.effective_icon_dip, max_scale)
    }

    /// Horizontal outer end-cap padding added outside `[X(0), X(L)]` (`pad_x_dip - 0.5 * icon_gap_dip`)
    /// so resting first/last icon outer edges sit exactly `pad_x_dip` (`10.0 DIP`) inside the pill.
    #[inline]
    pub fn end_cap_pad_x_dip(&self) -> f32 {
        (self.pad_x_dip - 0.5 * self.icon_gap_dip).max(0.0)
    }

    /// Resting span `L_div` of one vertical divider slot along the continuous fisheye axis `u`
    /// (`13.0 DIP` at default `44.0 DIP` icons, proportional when shrunk).
    #[inline]
    pub fn divider_slot_span_dip(&self) -> f32 {
        self.divider_extra_span_dip.max(self.divider_width_dip + 2.0)
    }

    /// Continuous integral fisheye influence radius `R` in DIPs (`168.0 DIP` at default `44.0 DIP`
    /// icons, scaled proportionally for custom or auto-shrunk sizes).
    #[inline]
    pub fn fisheye_radius_dip(&self) -> f32 {
        if (self.effective_icon_dip - DOCK_ICON_BASE_SIZE_DIP).abs() < 1e-4 {
            DOCK_FISHEYE_RADIUS_DIP
        } else {
            (DOCK_FISHEYE_RADIUS_DIP * (self.effective_icon_dip / DOCK_ICON_BASE_SIZE_DIP))
                .clamp(72.0, 260.0)
        }
    }

    /// Extra horizontal margin per side around the divider inside a `gap(icon_gap_dip)` row.
    #[inline]
    pub fn divider_mx_dip(&self) -> f32 {
        (self.divider_side_margin_dip - self.icon_gap_dip).max(0.0)
    }

    /// Concentricity error `|R_outer - (R_inner + pad_top)|` in DIPs (always `<= 1.0 DIP`).
    #[inline]
    pub fn concentricity_error_top_dip(&self) -> f32 {
        (self.pill_radius_dip - (self.icon_radius_dip + self.pad_top_dip)).abs()
    }

    /// Concentricity error `|R_outer - (R_inner + pad_x)|` in DIPs.
    #[inline]
    pub fn concentricity_error_side_dip(&self) -> f32 {
        (self.pill_radius_dip - (self.icon_radius_dip + self.pad_x_dip)).abs()
    }

    /// Resting horizontal center X of slot `slot_index` (`0..app_count` apps, `app_count` Recycle
    /// Bin) relative to the Dock pill's left edge under these metrics (single-divider legacy helper).
    #[inline]
    pub fn slot_center_x(&self, slot_index: usize, app_count: usize) -> f32 {
        self.slot_center_x_for_layout(slot_index, app_count, 0)
    }

    /// Resting horizontal center X of slot `slot_index` under a three-zone layout (`pinned_count`
    /// pinned apps, `app_count - pinned_count` recent/unpinned apps, trailing utilities).
    #[inline]
    pub fn slot_center_x_for_layout(
        &self,
        slot_index: usize,
        app_count: usize,
        pinned_count: usize,
    ) -> f32 {
        let base = self.pad_x_dip
            + (slot_index as f32) * (self.effective_icon_dip + self.icon_gap_dip)
            + self.effective_icon_dip * 0.5;
        let has_pinned_div = pinned_count > 0 && app_count > pinned_count;
        let mut extra = 0.0_f32;
        if has_pinned_div && slot_index >= pinned_count {
            extra += self.divider_extra_span_dip;
        }
        if app_count > 0 && slot_index >= app_count {
            extra += self.divider_extra_span_dip;
        }
        base + extra
    }
}

/// Formats an unread count into macOS badge pill text (`1..=99` exact digits, `>= 100` -> `"99+"`).
#[inline]
pub fn format_dock_badge_label(count: u32) -> Option<String> {
    if count == 0 {
        None
    } else if count >= 100 {
        Some("99+".to_string())
    } else {
        Some(count.to_string())
    }
}

fn dock_unread_badge(app_id: &str, label: &str, icon_size_dip: f32, key_prefix: &str) -> El {
    let badge_w = match label.len() {
        0 | 1 => DOCK_BADGE_MIN_WIDTH_DIP,
        2 => 22.0,
        _ => 27.0,
    };
    let badge_x = icon_size_dip - badge_w + 3.0;
    row()
        .key(format!("{key_prefix}-badge-{app_id}"))
        .absolute(badge_x, -2.0)
        .size(badge_w, DOCK_BADGE_HEIGHT_DIP)
        .center()
        .radius(DOCK_BADGE_HEIGHT_DIP * 0.5)
        .fill(srgb_rgba(255, 59, 48, 1.0))
        .border(1.0, Color::WHITE.alpha(0.28))
        .box_shadow(Shadow::core_animation(
            0.0,
            2.0,
            5.0,
            Color::BLACK.alpha(0.40),
        ))
        .inert()
        .child(
            text(label)
                .font(TextStyle::new(DOCK_BADGE_FONT_SIZE_DIP, 700.0).features("'tnum' 1"))
                .color(Color::WHITE),
        )
}

/// Legacy Gaussian sigma constant retained for compatibility; active fisheye uses
/// continuous analytical integral magnification (`DOCK_FISHEYE_RADIUS_DIP = 168.0 DIP`).
pub const DOCK_GAUSSIAN_SIGMA_DIP: f32 = 72.0;

/// Additional horizontal span introduced by the `1px` vertical divider compared to a standard icon
/// gap, matching the continuous axis divider slot span `L_div = 13.0 DIP`:
/// `(9.0 + 1.0 + 9.0) - 6.0 = 13.0 DIP`.
pub const DOCK_DIVIDER_EXTRA_SPAN_DIP: f32 =
    DOCK_DIVIDER_SIDE_MARGIN_DIP * 2.0 + DOCK_DIVIDER_WIDTH_DIP - DOCK_ICON_GAP_DIP;

/// Canonical typography style shared by Dock tooltip rendering and one-time text-width caching.
#[inline]
pub fn dock_tooltip_text_style() -> TextStyle {
    TextStyle::new(12.0, 560.0)
}

/// Measures single-line Dock tooltip text `(width_dip, height_dip)` via Rune's font shaper.
/// Callers must invoke this ONLY on item title / locale changes and cache per slot.
#[inline]
pub fn measure_dock_tooltip_text_dip(label: &str) -> (f32, f32) {
    if label.is_empty() {
        return (0.0, 14.0);
    }
    let (w, h) = rune::text::measure(label, &[], dock_tooltip_text_style(), None);
    (w.max(0.0), h.max(12.0))
}

/// Computes the exact capsule width in DIPs for a cached tooltip text width.
#[inline]
pub fn dock_tooltip_capsule_width_dip(text_w_dip: f32) -> f32 {
    (text_w_dip + DOCK_TOOLTIP_PAD_X_DIP * 2.0).max(DOCK_TOOLTIP_MIN_WIDTH_DIP)
}

static TRASH_EMPTY_ICON: Icon = Icon {
    name: "dock-trash-empty",
    view: 24.0,
    body: r#"<path d="M5 7h14M9.2 7V5.3a1.3 1.3 0 0 1 1.3-1.3h3a1.3 1.3 0 0 1 1.3 1.3V7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M6.8 7l1 11.4a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6L17.2 7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10.2 10.5v5.8M13.8 10.5v5.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

static TRASH_FULL_ICON: Icon = Icon {
    name: "dock-trash-full",
    view: 24.0,
    body: r#"<path d="M5 7.2h14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M8.5 7.2c.6-1.8 2.1-2.8 3.5-2.8s2.9 1 3.5 2.8" fill="currentColor" opacity="0.65"/><path d="M6.8 7.2l1 11.2a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6l1-11.2H6.8z" fill="currentColor" opacity="0.28"/><path d="M6.8 7.2l1 11.2a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6l1-11.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10.2 10.5v5.8M13.8 10.5v5.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

static DOWNLOADS_STACK_ICON: Icon = Icon {
    name: "dock-downloads-stack",
    view: 24.0,
    body: r#"<path d="M3.5 6.8A2 2 0 0 1 5.5 4.8h4.2l1.8 2h7A2 2 0 0 1 20.5 8.8v8.4a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V6.8z" fill="currentColor" opacity="0.24"/><path d="M3.5 6.8A2 2 0 0 1 5.5 4.8h4.2l1.8 2h7A2 2 0 0 1 20.5 8.8v8.4a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V6.8z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M12 10.2v5.4m0 0l-2.3-2.3M12 15.6l2.3-2.3" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Returns the resting horizontal center of app icon `index` relative to the Dock pill's left edge.
#[inline]
pub fn dock_icon_center_x(index: usize) -> f32 {
    DOCK_PAD_X_DIP
        + index as f32 * (DOCK_ICON_BASE_SIZE_DIP + DOCK_ICON_GAP_DIP)
        + DOCK_ICON_BASE_SIZE_DIP * 0.5
}

/// Returns the resting horizontal center of any Dock slot (`0..app_count` for apps, `app_count`
/// for the trailing Recycle Bin after the `1px` vertical divider) relative to the pill's left edge.
#[inline]
pub fn dock_slot_center_x(slot_index: usize, app_count: usize) -> f32 {
    if slot_index < app_count || app_count == 0 {
        dock_icon_center_x(slot_index)
    } else {
        dock_icon_center_x(slot_index) + DOCK_DIVIDER_EXTRA_SPAN_DIP
    }
}

/// Returns the resting horizontal center of any Dock slot under explicit [`DockScaleMetrics`].
#[inline]
pub fn dock_slot_center_x_with_metrics(
    slot_index: usize,
    app_count: usize,
    metrics: &DockScaleMetrics,
) -> f32 {
    metrics.slot_center_x(slot_index, app_count)
}

/// Pure helper computing the exact resting floating Dock squircle pill bounds in DIPs for
/// `item_count` app icons (without divider/Recycle Bin — preserved for Phase 1 math compatibility).
pub fn compute_dock_pill_bounds(
    window_width_dip: f32,
    window_height_dip: f32,
    item_count: usize,
) -> DockBoundsDip {
    let items_width = if item_count == 0 {
        DOCK_ICON_BASE_SIZE_DIP
    } else {
        item_count as f32 * DOCK_ICON_BASE_SIZE_DIP
            + (item_count.saturating_sub(1)) as f32 * DOCK_ICON_GAP_DIP
    };
    let width = (DOCK_PAD_X_DIP * 2.0 + items_width).min(window_width_dip.max(0.0));
    let height = DOCK_PILL_HEIGHT_DIP;
    let x = ((window_width_dip - width) * 0.5).max(0.0);
    let y = (window_height_dip - DOCK_BOTTOM_MARGIN_DIP - height).max(0.0);
    DockBoundsDip {
        x,
        y,
        width,
        height,
        radius: DOCK_CORNER_RADIUS_DIP,
    }
}

/// Pure helper computing the resting floating Dock squircle pill bounds in DIPs using explicit
/// [`DockScaleMetrics`] (supporting auto-shrink on narrow displays / high item counts).
pub fn compute_dock_pill_bounds_with_metrics(
    window_width_dip: f32,
    window_height_dip: f32,
    app_count: usize,
    metrics: &DockScaleMetrics,
) -> DockBoundsDip {
    let total_icons = app_count + 1;
    let content_width = metrics.pill_width_for_slots(total_icons, app_count > 0);
    let width = content_width.min(window_width_dip.max(0.0));
    let height = metrics.pill_height_dip;
    let x = ((window_width_dip - width) * 0.5).max(0.0);
    let y = (window_height_dip - DOCK_BOTTOM_MARGIN_DIP - height).max(0.0);
    DockBoundsDip {
        x,
        y,
        width,
        height,
        radius: metrics.pill_radius_dip,
    }
}

/// Pure helper computing the resting floating Dock squircle pill bounds in DIPs for a full
/// three-zone [`DockLayoutConfig`] (`Pinned` | `Recent + Running` | `Downloads Stack? + Trash`)
/// with precomputed [`DockScaleMetrics`].
pub fn compute_dock_pill_bounds_for_layout_with_metrics(
    window_width_dip: f32,
    window_height_dip: f32,
    app_count: usize,
    config: &DockLayoutConfig,
    metrics: &DockScaleMetrics,
) -> DockBoundsDip {
    let cfg = config.normalized();
    let total_icons = cfg.total_slots(app_count);
    let divider_count = cfg.divider_count(app_count);
    let content_width = metrics.pill_width_for_slots_and_dividers(total_icons, divider_count);
    let width = content_width.min(window_width_dip.max(0.0));
    let height = metrics.pill_height_dip;
    let x = ((window_width_dip - width) * 0.5).max(0.0);
    let y = (window_height_dip - DOCK_BOTTOM_MARGIN_DIP - height).max(0.0);
    DockBoundsDip {
        x,
        y,
        width,
        height,
        radius: metrics.pill_radius_dip,
    }
}

/// Pure helper computing the resting floating Dock squircle pill bounds in DIPs for a full
/// three-zone [`DockLayoutConfig`], automatically shrinking down to `24.0 DIP` if needed.
pub fn compute_dock_pill_bounds_for_layout(
    window_width_dip: f32,
    window_height_dip: f32,
    app_count: usize,
    config: &DockLayoutConfig,
) -> DockBoundsDip {
    let metrics = DockScaleMetrics::for_layout(app_count, config, window_width_dip);
    compute_dock_pill_bounds_for_layout_with_metrics(
        window_width_dip,
        window_height_dip,
        app_count,
        config,
        &metrics,
    )
}

/// Pure helper computing the exact resting floating Dock squircle pill bounds in DIPs for
/// `app_count` application icons PLUS the `1px` vertical divider (with symmetric side margins when
/// `app_count > 0`) and trailing Recycle Bin slot, automatically shrinking via [`DockScaleMetrics`]
/// whenever the unshrunk capsule would overflow `window_width_dip`.
///
/// Shared by `shell-ui`, `shell-app`, and `shell-compositor` to keep DirectComposition
/// `HostBackdrop` squircle clipping and `WM_NCHITTEST` hit regions pixel-locked to the Dock pill.
pub fn compute_dock_pill_bounds_with_trash(
    window_width_dip: f32,
    window_height_dip: f32,
    app_count: usize,
) -> DockBoundsDip {
    let metrics = DockScaleMetrics::for_monitor(
        DOCK_ICON_BASE_SIZE_DIP,
        app_count + 1,
        app_count > 0,
        window_width_dip,
    );
    compute_dock_pill_bounds_with_metrics(window_width_dip, window_height_dip, app_count, &metrics)
}

/// Evaluates the cosine-bell magnification weight `w(dx) in [0.0, 1.0]` at horizontal distance
/// `dx_dip` using influence radius `R = DOCK_FISHEYE_RADIUS_DIP` (`168.0 DIP`):
/// `w(dx) = 0.5 * (1.0 + cos(pi * min(1.0, |dx| / R)))`.
#[inline]
pub fn cosine_bell_weight(dx_dip: f32) -> f32 {
    let u = (dx_dip.abs() / DOCK_FISHEYE_RADIUS_DIP).min(1.0);
    0.5 * (1.0 + (PI * u).cos())
}

/// Evaluates full-envelope (`E = 1.0`) cosine-bell magnification factor at horizontal distance
/// `dx_dip` (`1.0..=DOCK_MAX_SCALE`).
#[inline]
pub fn gaussian_magnification(dx_dip: f32) -> f32 {
    1.0 + (DOCK_MAX_SCALE - 1.0) * cosine_bell_weight(dx_dip)
}

/// Odd-symmetric smooth analytical integral displacement kernel `D(v)` for signed resting-axis
/// displacement `du = u - u_c` and influence radius `R = radius_dip`:
/// - `v = (du / R).clamp(-1.0, 1.0)`
/// - `D(v) = 0.5 * R * (v + sin(PI * v) / PI)`
///
/// Exact derivative `dD/du = 0.5 * (1 + cos(PI * v))` for `|v| <= 1` and `0` for `|v| >= 1`:
/// - `D(0) == 0` guarantees exact zero slip under the cursor (`X(u_c) == rest_left + u_c`).
/// - `D(-1) == -0.5 * R` and `D(+1) == +0.5 * R` guarantee `0.000 DIP` far-end drift outside `R`.
#[inline]
pub fn fisheye_displacement_kernel(du: f32, radius_dip: f32) -> f32 {
    if !du.is_finite() || !radius_dip.is_finite() || radius_dip <= 1e-6 {
        return 0.0;
    }
    let v = (du / radius_dip).clamp(-1.0, 1.0);
    0.5 * radius_dip * (v + (PI * v).sin() / PI)
}

/// Exact analytical coordinate map `X(u)` from continuous resting axis `u in [0, L]` to subpixel
/// floating-point canvas X coordinate (zero `.round()` / `.floor()`):
/// `X(u) = rest_left + u + E * M_max * D((u - u_c) / R)`.
#[inline]
pub fn fisheye_map_x(
    u: f32,
    u_c: f32,
    rest_left: f32,
    envelope: f32,
    max_extra_scale: f32,
    radius_dip: f32,
) -> f32 {
    let e = if envelope.is_finite() {
        envelope.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let m = if max_extra_scale.is_finite() {
        max_extra_scale.max(0.0)
    } else {
        0.0
    };
    if e <= 0.0 || m <= 0.0 || radius_dip <= 1e-6 {
        return rest_left + u;
    }
    rest_left + u + e * m * fisheye_displacement_kernel(u - u_c, radius_dip)
}

/// Segment kind placed seamlessly along the continuous Dock resting axis `u in [0, L]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockAxisSegmentKind {
    /// Application or trailing utility icon slot (`0..total_slots`).
    Icon { slot_index: usize },
    /// Vertical zone divider (`id = 0` for Pinned|Running, `id = 1` for Apps|Trailing).
    Divider { id: u8 },
}

/// One contiguous interval `[u_i, u_{i+1}]` along the continuous Dock resting axis `u in [0, L]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockAxisSegment {
    pub kind: DockAxisSegmentKind,
    /// Resting axis span `L_i` (`(base_icon + base_gap) * presence` for icons, `L_div * weight` for dividers).
    pub rest_span_dip: f32,
    /// Slot presence / divider weight in `[0.0, 1.0]`.
    pub presence: f32,
    /// Whether this icon slot is a departing tombstone excluded from hover/click targeting.
    pub leaving: bool,
}

/// Complete parametric specification for the continuous analytical integral Dock fisheye solver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockFisheyeParams {
    pub base_icon_dip: f32,
    pub base_gap_dip: f32,
    pub divider_span_dip: f32,
    pub end_cap_pad_x_dip: f32,
    pub radius_dip: f32,
    /// Maximum extra magnification `M_max = max_scale - 1.0` (e.g. `0.48` or `0.50`).
    pub max_extra_scale: f32,
    pub pill_top_y: f32,
    pub pill_height_dip: f32,
    pub pill_radius_dip: f32,
    pub pad_top_dip: f32,
    pub dot_gap_dip: f32,
    pub dot_size_dip: f32,
    pub divider_width_dip: f32,
    pub divider_height_dip: f32,
}

impl DockFisheyeParams {
    /// Builds [`DockFisheyeParams`] from active [`DockScaleMetrics`], `max_scale`, and `pill_top_y`.
    #[inline]
    pub fn from_metrics(metrics: &DockScaleMetrics, max_scale: f32, pill_top_y: f32) -> Self {
        let clamped_max = if max_scale.is_finite() {
            max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
        } else {
            DOCK_MAX_SCALE
        };
        Self {
            base_icon_dip: metrics.effective_icon_dip,
            base_gap_dip: metrics.icon_gap_dip,
            divider_span_dip: metrics.divider_slot_span_dip(),
            end_cap_pad_x_dip: metrics.end_cap_pad_x_dip(),
            radius_dip: metrics.fisheye_radius_dip(),
            max_extra_scale: (clamped_max - 1.0).max(0.0),
            pill_top_y,
            pill_height_dip: metrics.pill_height_dip,
            pill_radius_dip: metrics.pill_radius_dip,
            pad_top_dip: metrics.pad_top_dip,
            dot_gap_dip: metrics.dot_gap_dip,
            dot_size_dip: metrics.dot_size_dip,
            divider_width_dip: metrics.divider_width_dip,
            divider_height_dip: metrics.divider_height_dip,
        }
    }
}

/// Solved subpixel `f32` geometry for a single Dock icon slot in canvas DIP coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockSolvedSlot {
    pub slot_index: usize,
    pub u0: f32,
    pub u1: f32,
    pub x0: f32,
    pub x1: f32,
    pub cx: f32,
    pub k: f32,
    pub icon_size: f32,
    pub icon_x: f32,
    pub icon_y: f32,
    pub gap_dip: f32,
    pub dot_x: f32,
    pub dot_y: f32,
    pub presence: f32,
    pub leaving: bool,
}

/// Solved subpixel `f32` geometry for a vertical zone divider (`width` stays unmagnified `1.0 DIP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockSolvedDivider {
    pub id: u8,
    pub u0: f32,
    pub u1: f32,
    pub x0: f32,
    pub x1: f32,
    pub cx: f32,
    pub width: f32,
    pub height: f32,
    pub x: f32,
    pub y: f32,
    pub weight: f32,
}

/// Same-frame `0ms` hard-snapped tooltip geometry solved from the active icon slot.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSolvedTooltip {
    pub slot_index: usize,
    pub label: String,
    pub cx: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text_w: f32,
    pub text_h: f32,
}

/// Complete single-pass subpixel `f32` geometric solution for one Dock frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSolvedFrame {
    pub rest_left: f32,
    pub total_rest_span_l: f32,
    pub u_c: f32,
    pub envelope: f32,
    pub x_start: f32,
    pub x_end: f32,
    pub pill_left: f32,
    pub pill_right: f32,
    pub pill_top: f32,
    pub pill_height: f32,
    pub pill_radius: f32,
    pub slots: Vec<DockSolvedSlot>,
    pub dividers: Vec<DockSolvedDivider>,
}

impl DockSolvedFrame {
    /// Returns the exact outer glass pill rectangle `[pill_left, pill_top, pill_right - pill_left, pill_height]`.
    #[inline]
    pub fn pill_bounds(&self) -> DockBoundsDip {
        DockBoundsDip {
            x: self.pill_left,
            y: self.pill_top,
            width: (self.pill_right - self.pill_left).max(0.0),
            height: self.pill_height,
            radius: self.pill_radius,
        }
    }

    /// Looks up the active icon slot hit by `cursor_x` (pure `f32`, excluding `leaving` slots),
    /// clamping to the first/last live icon when `cursor_x` lies in the end-cap or edge hysteresis band.
    pub fn active_slot_for_cursor_x(
        &self,
        cursor_x: f32,
        prev_hovered: Option<usize>,
        switch_hysteresis_dip: f32,
    ) -> Option<&DockSolvedSlot> {
        let mut live_first: Option<&DockSolvedSlot> = None;
        let mut live_last: Option<&DockSolvedSlot> = None;
        let mut best: Option<(&DockSolvedSlot, f32)> = None;

        for slot in &self.slots {
            if slot.leaving {
                continue;
            }
            if live_first.is_none() {
                live_first = Some(slot);
            }
            live_last = Some(slot);
            if cursor_x >= slot.x0 && cursor_x <= slot.x1 {
                best = Some((slot, (slot.cx - cursor_x).abs()));
                break;
            }
            let dist = (slot.cx - cursor_x).abs();
            if best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((slot, dist));
            }
        }

        if cursor_x < self.x_start {
            return live_first;
        }
        if cursor_x > self.x_end {
            return live_last;
        }
        let (best_slot, best_dist) = best?;
        if switch_hysteresis_dip > 0.0
            && let Some(cur_idx) = prev_hovered
            && cur_idx != best_slot.slot_index
            && let Some(cur_slot) = self
                .slots
                .iter()
                .find(|s| s.slot_index == cur_idx && !s.leaving)
        {
            let cur_dist = (cur_slot.cx - cursor_x).abs();
            if cur_dist - best_dist < switch_hysteresis_dip {
                return Some(cur_slot);
            }
        }
        Some(best_slot)
    }
}

/// Evaluates the complete Apple continuous analytical integral fisheye geometry in pure `f32`
/// subpixel coordinates with zero `.round()` / `.floor()` quantization.
pub fn solve_dock_fisheye_frame(
    canvas_width_dip: f32,
    segments: &[DockAxisSegment],
    params: &DockFisheyeParams,
    u_c: Option<f32>,
    envelope: f32,
) -> DockSolvedFrame {
    let total_rest_span_l: f32 = segments
        .iter()
        .map(|seg| seg.rest_span_dip.max(0.0))
        .sum();
    let rest_left = canvas_width_dip * 0.5 - total_rest_span_l * 0.5;
    let u_c_val = u_c
        .map(|u| u.clamp(0.0, total_rest_span_l))
        .unwrap_or(total_rest_span_l * 0.5);
    let eff_env = if u_c.is_some() {
        envelope.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let m = params.max_extra_scale.max(0.0);
    let r = params.radius_dip;

    let x_start = fisheye_map_x(0.0, u_c_val, rest_left, eff_env, m, r);
    let x_end = fisheye_map_x(total_rest_span_l, u_c_val, rest_left, eff_env, m, r);
    let pill_left = x_start - params.end_cap_pad_x_dip;
    let pill_right = x_end + params.end_cap_pad_x_dip;

    let icon_bottom_y = params.pill_top_y + params.pad_top_dip + params.base_icon_dip;
    let dot_y = icon_bottom_y + params.dot_gap_dip;
    let div_y = params.pill_top_y
        + params.pad_top_dip
        + (params.base_icon_dip - params.divider_height_dip) * 0.5;

    let mut slots = Vec::with_capacity(segments.len());
    let mut dividers = Vec::with_capacity(2);

    let mut u = 0.0_f32;
    for seg in segments {
        let span = seg.rest_span_dip.max(0.0);
        let u0 = u;
        let u1 = u + span;
        u = u1;

        let x0 = fisheye_map_x(u0, u_c_val, rest_left, eff_env, m, r);
        let x1 = fisheye_map_x(u1, u_c_val, rest_left, eff_env, m, r);
        let cx = 0.5 * (x0 + x1);

        match seg.kind {
            DockAxisSegmentKind::Icon { slot_index } => {
                let k = if span > 1e-6 { (x1 - x0) / span } else { 1.0 };
                let p = seg.presence.clamp(0.0, 1.0);
                let icon_size = params.base_icon_dip * p * k;
                let icon_x = cx - 0.5 * icon_size;
                let icon_y = icon_bottom_y - icon_size;
                let gap_dip = (x1 - x0) - icon_size;
                let dot_x = cx - 0.5 * params.dot_size_dip;
                slots.push(DockSolvedSlot {
                    slot_index,
                    u0,
                    u1,
                    x0,
                    x1,
                    cx,
                    k,
                    icon_size,
                    icon_x,
                    icon_y,
                    gap_dip,
                    dot_x,
                    dot_y,
                    presence: p,
                    leaving: seg.leaving,
                });
            }
            DockAxisSegmentKind::Divider { id } => {
                let width = params.divider_width_dip;
                let height = params.divider_height_dip;
                dividers.push(DockSolvedDivider {
                    id,
                    u0,
                    u1,
                    x0,
                    x1,
                    cx,
                    width,
                    height,
                    x: cx - 0.5 * width,
                    y: div_y,
                    weight: seg.presence.clamp(0.0, 1.0),
                });
            }
        }
    }

    DockSolvedFrame {
        rest_left,
        total_rest_span_l,
        u_c: u_c_val,
        envelope: eff_env,
        x_start,
        x_end,
        pill_left,
        pill_right,
        pill_top: params.pill_top_y,
        pill_height: params.pill_height_dip,
        pill_radius: params.pill_radius_dip,
        slots,
        dividers,
    }
}

/// Computes `(scale, offset_x, offset_y)` per icon for a pointer at `pointer_x_in_pill` (DIPs
/// relative to the resting pill's left edge) for `item_count` uniform app icons at full envelope.
pub fn compute_dock_fisheye(
    item_count: usize,
    pointer_x_in_pill: Option<f32>,
) -> Vec<(f32, f32, f32)> {
    let centers: Vec<f32> = (0..item_count).map(dock_icon_center_x).collect();
    compute_dock_fisheye_with_envelope(&centers, pointer_x_in_pill, 1.0)
}

/// Computes `(scale, offset_x, offset_y)` across `app_count` apps PLUS the trailing Recycle Bin
/// (`len == app_count + 1`) at full envelope (`1.0`).
pub fn compute_dock_fisheye_with_trash(
    app_count: usize,
    pointer_x_in_pill: Option<f32>,
) -> Vec<(f32, f32, f32)> {
    let total = app_count + 1;
    let centers: Vec<f32> = (0..total)
        .map(|i| dock_slot_center_x(i, app_count))
        .collect();
    compute_dock_fisheye_with_envelope(&centers, pointer_x_in_pill, 1.0)
}

/// Computes `(scale, offset_x, offset_y)` per slot from resting slot centers `centers`, cursor
/// position `pointer_x_in_pill`, and the analytic spring enter/exit `envelope_alpha` (`0.0..=1.0`).
pub fn compute_dock_fisheye_with_envelope(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_with_envelope_scaled(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        DOCK_ICON_BASE_SIZE_DIP,
    )
}

/// Computes `(scale, offset_x, offset_y)` per slot for an explicit `effective_icon_dip`.
pub fn compute_dock_fisheye_with_envelope_scaled(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_with_envelope_and_scale(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        effective_icon_dip,
        DOCK_MAX_SCALE,
    )
}

/// Computes the opacity multiplier for Dock hide slide progress (`progress = y / hidden_offset`),
/// fading smoothly `1.0 -> 0.0` across the final tail `80%..100%` of hide travel so trailing shadow
/// bleed never lingers at the screen edge.
#[inline]
pub fn dock_hide_opacity_for_progress(progress: f32) -> f32 {
    if !progress.is_finite() || progress <= 0.80 {
        1.0
    } else if progress >= 1.0 {
        0.0
    } else {
        ((1.0 - progress) / 0.20).clamp(0.0, 1.0)
    }
}

/// Evaluates pointer-anchored continuous analytical integral fisheye transforms
/// `(scale, offset_x, offset_y)`, `total_extra`, and `anchor_shift` directly from resting slot
/// centers `centers` using `fisheye_map_x`.
pub fn compute_dock_fisheye_anchored_with_envelope_and_scale(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
    max_scale: f32,
) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let count = centers.len();
    if count == 0 {
        return (Vec::new(), 0.0, 0.0);
    }
    let alpha = envelope_alpha.clamp(0.0, 1.0);
    let clamped_max_scale = if max_scale.is_finite() {
        max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE)
    } else {
        DOCK_MAX_SCALE
    };
    let Some(px) = pointer_x_in_pill else {
        return (vec![(1.0, 0.0, 0.0); count], 0.0, 0.0);
    };
    let max_extra = (clamped_max_scale - 1.0).max(0.0);
    if alpha <= 1e-6 || max_extra <= 1e-6 {
        return (vec![(1.0, 0.0, 0.0); count], 0.0, 0.0);
    }

    let icon_dip = if effective_icon_dip.is_finite() && effective_icon_dip > 0.0 {
        effective_icon_dip
    } else {
        DOCK_ICON_BASE_SIZE_DIP
    };
    let gap_dip = (icon_dip * (DOCK_ICON_GAP_DIP / DOCK_ICON_BASE_SIZE_DIP)).clamp(2.0, 7.0);
    let slot_span = icon_dip + gap_dip;
    let radius = if (icon_dip - DOCK_ICON_BASE_SIZE_DIP).abs() < 1e-4 {
        DOCK_FISHEYE_RADIUS_DIP
    } else {
        (DOCK_FISHEYE_RADIUS_DIP * (icon_dip / DOCK_ICON_BASE_SIZE_DIP)).clamp(72.0, 260.0)
    };
    let axis_origin = centers[0] - 0.5 * slot_span;
    let axis_end = centers[count - 1] + 0.5 * slot_span;
    let total_l = (axis_end - axis_origin).max(slot_span);
    let u_c = (px - axis_origin).clamp(0.0, total_l);

    let x_start = fisheye_map_x(0.0, u_c, axis_origin, alpha, max_extra, radius);
    let x_end = fisheye_map_x(total_l, u_c, axis_origin, alpha, max_extra, radius);
    let total_extra = (x_end - x_start) - total_l;
    let anchor_shift = axis_origin - x_start;

    let mut result = Vec::with_capacity(count);
    for &cx in centers {
        let u0 = (cx - 0.5 * slot_span) - axis_origin;
        let u1 = (cx + 0.5 * slot_span) - axis_origin;
        let x0 = fisheye_map_x(u0, u_c, axis_origin, alpha, max_extra, radius);
        let x1 = fisheye_map_x(u1, u_c, axis_origin, alpha, max_extra, radius);
        let k = (x1 - x0) / slot_span;
        let new_cx = 0.5 * (x0 + x1);
        result.push((k, new_cx - cx, 0.0));
    }
    (result, total_extra, anchor_shift)
}

/// Computes `(scale, offset_x, offset_y)` per slot for an explicit `effective_icon_dip` and
/// configurable hover magnification `max_scale` (`1.0..=2.0`).
pub fn compute_dock_fisheye_with_envelope_and_scale(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    effective_icon_dip: f32,
    max_scale: f32,
) -> Vec<(f32, f32, f32)> {
    compute_dock_fisheye_anchored_with_envelope_and_scale(
        centers,
        pointer_x_in_pill,
        envelope_alpha,
        effective_icon_dip,
        max_scale,
    )
    .0
}

/// Computes the exact horizontal offset of the `1px` vertical divider between `app_count - 1` and
/// `app_count` so it sits centered inside the continuous integral divider interval.
pub fn dock_divider_offset_x(fisheye: &[(f32, f32, f32)], app_count: usize) -> f32 {
    dock_divider_offset_x_scaled(fisheye, app_count, DOCK_ICON_BASE_SIZE_DIP)
}

/// Computes the exact horizontal offset of the `1px` vertical divider under an explicit
/// `effective_icon_dip`.
pub fn dock_divider_offset_x_scaled(
    fisheye: &[(f32, f32, f32)],
    app_count: usize,
    effective_icon_dip: f32,
) -> f32 {
    if app_count == 0 || fisheye.len() <= app_count {
        return 0.0;
    }
    let icon_dip = if effective_icon_dip.is_finite() && effective_icon_dip > 0.0 {
        effective_icon_dip
    } else {
        DOCK_ICON_BASE_SIZE_DIP
    };
    let (scale_before, offset_before, _) = fisheye[app_count - 1];
    let (scale_after, offset_after, _) = fisheye[app_count];
    let left_edge_shift = offset_before + 0.5 * icon_dip * (scale_before - 1.0);
    let right_edge_shift = offset_after - 0.5 * icon_dip * (scale_after - 1.0);
    0.5 * (left_edge_shift + right_edge_shift)
}

/// Builds the calibrated Windows 11 DirectComposition `HostBackdrop`-aware Liquid Glass spec for
/// `dock-pill-bg` (`DOCK_GLASS_PRESET`: `4355:11429` Light / `4355:11466` Dark, Track 3 `T3-P1-16`).
///
/// - Sets `frost_radius = 0.0` (Windows 11 DComp `HostBackdrop` supplies desktop blur behind the
///   transparent Dock HWND) and `corner_smoothing = 0.6` (`CONTINUOUS_K`), staying geometry-locked
///   with `HostBackdropController::update_region`.
/// - Calibrates the 3-layer Figma blend stack (`LUMINOSITY` + `LINEAR_BURN` + `LIGHTEN`) so the
///   translucent Dock pill preserves `HostBackdrop` alpha translucency (`~70..105 / 255`).
/// - Wires the exact symmetric top/bottom `(0, ±2.5) r=1.5 sp=-2.5 #808080 LINEAR_DODGE`
///   clear-coat specular highlight bands.
pub fn dock_liquid_glass_spec(dark: bool) -> LiquidGlassSpec {
    let p = DOCK_GLASS_PRESET;
    let spec_rgb = 0x80 as f32 / 255.0;
    let base_fills = if dark {
        [
            (
                [0x24 as f32 / 255.0, 0x26 as f32 / 255.0, 0x30 as f32 / 255.0, 0.24],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.10],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.06], FigmaBlendMode::Lighten),
        ]
    } else {
        [
            (
                [0xF2 as f32 / 255.0, 0xF4 as f32 / 255.0, 0xF8 as f32 / 255.0, 0.28],
                FigmaBlendMode::Luminosity,
            ),
            (
                [0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0x1A as f32 / 255.0, 0.06],
                FigmaBlendMode::LinearBurn,
            ),
            ([1.0, 1.0, 1.0, 0.08], FigmaBlendMode::Lighten),
        ]
    };
    LiquidGlassSpec {
        corner_smoothing: p.corner_smoothing,
        frost_radius: 0.0,
        refraction: p.refraction,
        depth: p.depth,
        dispersion: p.dispersion,
        splay: p.splay,
        light_angle_deg: p.light_angle_deg,
        light_intensity: p.light_intensity,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills,
        inner_shadows: [
            Some(InnerShadowSpec {
                offset_y: -2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
            Some(InnerShadowSpec {
                offset_y: 2.5,
                blur_radius: 1.5,
                spread: -2.5,
                color: [spec_rgb, spec_rgb, spec_rgb, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
        ],
        inside_stroke: None,
        cartouche: None,
        lip_bezel: false,
        reduce_transparency: false,
        high_contrast: false,
        dark_mode: dark,
        physical: None,
    }
}

/// Builds a pure `f32` subpixel vertical Dock zone divider (`dock-divider-pinned` or `dock-divider`)
/// positioned directly via `live_rect` (`[cx - 0.5, y, 1.0, height]`) with unmagnified `1.0 DIP` width.
/// Uses macOS 27 `#404040 LINEAR_DODGE` (`T3-P1-17`) over Liquid Glass when `!reduce_transparency`,
/// falling back to solid high-contrast `dock_divider_color(dark)` under `Reduce Transparency`.
fn dock_divider_el(
    key: &'static str,
    live_rect: &rune::Live<[f32; 4]>,
    live_opacity: &rune::Live<f32>,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let base = el()
        .key(key)
        .absolute(0.0, 0.0)
        .size(DOCK_DIVIDER_WIDTH_DIP, DOCK_DIVIDER_HEIGHT_DIP)
        .live_rect(live_rect)
        .radius(0.5)
        .live_opacity(live_opacity)
        .transition(Transition::none())
        .inert();
    if reduce_transparency {
        base.fill(dock_divider_color(dark))
    } else {
        // Equivalent to Figma `#404040 @ 1.0 LINEAR_DODGE` (`+0x40/255` additive lift), expressed
        // as `#FFFFFF @ (0x40/255)` so W3C Porter-Duff preserves HostBackdrop transparency instead
        // of forcing an opaque `alpha = 1.0` dark line over translucent DComp glass.
        base.vibrant_blend(
            srgb_rgba(0xFF, 0xFF, 0xFF, 0x40 as f32 / 255.0),
            FigmaBlendMode::LinearDodge,
        )
    }
}

/// Declarative pure-`f32` subpixel Rune view for the floating macOS HIG Dock.
///
/// All dynamic Dock primitives (`dock-pill-bg`, icons `dock-btn-*`, running dots `dock-dot-*`,
/// vertical dividers `dock-divider*`, and same-canvas `0ms` hard-snapped `dock-tooltip-capsule` /
/// `dock-tooltip-label`) bypass Flex/Taffy layout completely via `.absolute(0.0, 0.0)` + `Live`
/// bindings under `.pixel_snap(false)` for zero staircasing, zero view rebuilds on hover, and
/// exact continuous analytical integral geometry.
pub fn dock_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
    let dark = s.dark;
    let layout = s.compute_slot_layout();
    let metrics = layout.metrics;

    // Sync logical DPI scale for 1-physical-pixel hairline rim optics.
    let dpi_scale = cx.env().scale.max(0.5);

    // 1. Floating Dock glass squircle background driven directly in pure `f32` by `s.pill_rect`
    //    (`[pill_left, pill_top + hide_y, pill_right - pill_left, pill_height]`), staying
    //    subpixel-locked with DirectComposition `HostBackdrop`.
    let base_pill = el()
        .key("dock-pill-bg")
        .absolute(0.0, 0.0)
        .size(1.0, 1.0)
        .live_rect(&s.pill_rect)
        .radius(metrics.pill_radius_dip)
        .continuous_corners();
    let styled_pill = if s.reduce_transparency {
        apply_glass_surface(base_pill, GlassMaterialVariant::Clear, dark, true)
    } else {
        base_pill.liquid_glass(dock_liquid_glass_spec(dark))
    };
    let glass_pill = apply_dock_liquid_glass_rim_with_accessibility(
        styled_pill,
        dpi_scale,
        dark,
        s.reduce_transparency,
    )
    .box_shadow(Shadow::core_animation(
        0.0,
        6.0,
        14.0,
        Color::BLACK.alpha(0.32),
    ))
    .box_shadow(Shadow::core_animation(
        0.0,
        1.0,
        3.0,
        Color::BLACK.alpha(0.20),
    ))
    .live_opacity(&s.pill_hide_opacity)
    .hit();

    // 2. Direct absolute-positioned Dock canvas layer (`dock-pill-origin`) restoring `(0, 0)`
    //    window DIP coordinates inside the 1 DIP soft shadow clip. Zero Flex/Taffy layout for
    //    icons, dots, or dividers!
    let mut origin_layer = el()
        .key("dock-pill-origin")
        .absolute(-1.0, -1.0)
        .size(s.window_size.0, s.window_size.1)
        .child(glass_pill);

    // Vertical dividers (width locked to 1.0 DIP, centered at `0.5 * (X(u_j) + X(u_{j+1}))`).
    if layout.pinned_divider_before_idx.is_some() && layout.pinned_divider_weight > 0.001 {
        origin_layer = origin_layer.child(dock_divider_el(
            "dock-divider-pinned",
            &s.divider_pinned_rect,
            &s.divider_pinned_opacity,
            dark,
            s.reduce_transparency,
        ));
    }
    if !s.items.is_empty() && layout.trailing_divider_weight > 0.001 {
        origin_layer = origin_layer.child(dock_divider_el(
            "dock-divider",
            &s.divider_trailing_rect,
            &s.divider_trailing_opacity,
            dark,
            s.reduce_transparency,
        ));
    }

    // Application icons + independent flat-baseline `4x4 DIP` running dots (`(cx - 2.0, dot_y)`).
    let active_drag_idx = s.active_drag_slot_index();
    for (idx, item) in s.items.iter().enumerate() {
        let slot = s.slots.get(idx);
        let presence = s.slot_presence(idx);
        let leaving = s.is_slot_leaving(idx);
        let is_dragged = active_drag_idx == Some(idx);
        let is_drop_target = !leaving && s.drag_drop_hover_index == Some(idx);

        let (icon_el, dot_el) = dock_icon_and_dot(
            item,
            slot,
            &metrics,
            presence,
            leaving,
            is_dragged,
            dark,
            s.use_dark_running_dots,
            s.reduce_motion,
            is_drop_target,
        );
        origin_layer = origin_layer.child(dot_el).child(icon_el);
    }

    // Optional Downloads Stack folder slot immediately left of Recycle Bin.
    if let Some(dl_idx) = s.downloads_stack_slot_index() {
        let dl_slot = s.slots.get(dl_idx);
        let (dl_icon, dl_dot) = downloads_stack_icon_and_dot(
            dl_idx,
            &s.downloads_stack,
            s.locale,
            dl_slot,
            &metrics,
            s.reduce_motion,
        );
        origin_layer = origin_layer.child(dl_dot).child(dl_icon);
    }

    // Live Recycle Bin slot at the right end of the Dock.
    let trash_idx = s.recycle_bin_slot_index();
    let trash_slot = s.slots.get(trash_idx);
    let trash_drop_target = s.drag_drop_hover_index == Some(trash_idx);
    let (trash_icon, trash_dot) = recycle_bin_icon_and_dot(
        trash_idx,
        &s.recycle_bin,
        s.locale,
        trash_slot,
        &metrics,
        dark,
        s.reduce_motion,
        trash_drop_target,
    );
    origin_layer = origin_layer.child(trash_dot).child(trash_icon);

    // 3. Same-canvas `0ms` hard-snapped arrowed `TooltipPill` + pre-cached `LiveText` label.
    //    Zero horizontal spring lag, zero Taffy relayout, zero view rebuild on icon switch!
    let tooltip_theme = MacTheme {
        dark,
        reduce_transparency: s.reduce_transparency,
        reduce_motion: s.reduce_motion,
        dpi_scale,
        backdrop_mode: GlassBackdropMode::InWindowBlur,
        ..MacTheme::default()
    };
    let mut tooltip_spec = liquid_glass_spec_for_tier(
        GlassTier::Popover,
        &tooltip_theme,
        Some(CartoucheSpec {
            edge: 1,
            offset: 0.0,
            corner_anchored: false,
        }),
        1.0,
    );
    if !s.reduce_transparency {
        tooltip_spec.frost_radius = 0.0;
        tooltip_spec.base_fills[0] = if dark {
            ([24.0 / 255.0, 24.0 / 255.0, 30.0 / 255.0, 0.88], FigmaBlendMode::Normal)
        } else {
            ([248.0 / 255.0, 248.0 / 255.0, 252.0 / 255.0, 0.92], FigmaBlendMode::Normal)
        };
        tooltip_spec.unified_drop_shadow = Some((4.0, 8.0));
    }
    let tooltip_capsule = el()
        .key("dock-tooltip-capsule")
        .absolute(0.0, 0.0)
        .size(DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_HEIGHT_DIP)
        .live_rect(&s.tooltip_rect)
        .live_opacity(&s.tooltip_opacity)
        .radius(DOCK_TOOLTIP_RADIUS_DIP)
        .continuous_corners()
        .liquid_glass(tooltip_spec)
        .transition(Transition::none())
        .inert();

    let tooltip_label = text(" ")
        .key("dock-tooltip-label")
        .absolute(0.0, 0.0)
        .size(DOCK_TOOLTIP_MIN_WIDTH_DIP, DOCK_TOOLTIP_HEIGHT_DIP)
        .live_rect(&s.tooltip_label_rect)
        .live_opacity(&s.tooltip_opacity)
        .live_text(&s.tooltip_live_text)
        .font(dock_tooltip_text_style())
        .color(if dark {
            Color::WHITE.alpha(0.95)
        } else {
            Color::BLACK.alpha(0.88)
        })
        .transition(Transition::none())
        .inert();
    origin_layer = origin_layer.child(tooltip_capsule).child(tooltip_label);

    // Wrap `origin_layer` in a `1.0 DIP`-inset soft edge fade (`6 DIP` sides, `4 DIP` top/bottom —
    // strictly outside the pill, icons, running dots, and tooltip) so every outer `1px` canvas
    // border fades cleanly to exact `Alpha == 0` across all DPI scales.
    let clip_w = (s.window_size.0 - 2.0).max(0.0);
    let clip_h = (s.window_size.1 - 2.0).max(0.0);
    let migration_fade_spring = if s.reduce_motion && s.migration_fade_ms > 0 {
        rune::Spring::new(
            (s.migration_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS) as f32) / 1000.0,
            0.0,
        )
    } else {
        rune::Spring::NONE
    };
    let dock_content_layer = el()
        .key("dock-pill-shadow-clip")
        .absolute(1.0, 1.0)
        .size(clip_w, clip_h)
        .clip_fade(6.0, 4.0, 6.0, 4.0)
        .live_opacity(s.migration_opacity.smooth(migration_fade_spring))
        .child(origin_layer);

    // 4. Transparent full-capacity Dock canvas with `.pixel_snap(false)` disabling all device-pixel
    //    rounding across the entire Dock subtree, `.clip_rounded(0.0)` enforcing strict hardware
    //    clipping along `[0, 0, canvas_w, canvas_h]` so downward internal hide (`translate_y > 0`)
    //    leaks `0 px` below the canvas bottom edge, and `.motion(Spring::NONE)` so DockState's own
    //    critically damped springs and pure `f32` `Live` handles own 100% of Dock motion.
    let mut root = el()
        .key("dock-root")
        .pixel_snap(false)
        .motion(rune::Spring::NONE)
        .transition(Transition::none())
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .hit()
        .on_layout(|state: &mut DockState, rect: [f32; 4]| {
            if rect[2] > 0.0 && rect[3] > 0.0 {
                state.set_window_size(rect[2], rect[3]);
            }
        })
        .on_pointer_move_local(|state: &mut DockState, ev: PointerEvent, tx: &mut Tx| {
            if state.is_drag_pending_or_active() && state.on_pointer_move_drag(ev.window_x, ev.window_y) {
                if state.is_animating() {
                    tx.wake_at(state.clock_now + 1.0 / 120.0);
                }
                return;
            }
            if state.uses_external_cursor_sampling() {
                // Live Win32 mode samples the latest cursor once per VSync frame inside
                // `dock_poll_with_cursor`, eliminating 500-1000Hz WM_MOUSEMOVE rebuild floods.
                tx.live_only();
                return;
            }
            state.update_hover_pointer_dip(Some((ev.window_x, ev.window_y)));
            tx.live_only();
            if state.is_animating() {
                tx.wake_at(state.clock_now + 1.0 / 120.0);
            }
        })
        .on_hover_change(|state: &mut DockState, inside: bool, tx: &mut Tx| {
            if !inside && !state.uses_external_cursor_sampling() {
                state.on_pointer_leave();
                tx.live_only();
                if state.is_animating() {
                    tx.wake_at(state.clock_now + 1.0 / 120.0);
                }
            }
        })
        .child(dock_content_layer);

    // 5. Elevated top-layer dragged icon rendered AFTER sibling icons so it always paints on top.
    if let Some((drag_idx, _, _, _, pending_unpin)) = s.drag_overlay_geometry()
        && let Some(item) = s.items.get(drag_idx)
    {
        let eff = metrics.effective_icon_dip;
        let drag_scale = if s.reduce_motion {
            1.0
        } else if pending_unpin {
            0.94
        } else {
            1.06
        };
        let visual = build_dock_icon_visual(
            item,
            eff,
            metrics.icon_radius_dip,
            true,
            "dock-drag",
        );
        let overlay = el()
            .key(format!("dock-drag-overlay-{}", item.app_id))
            .absolute(0.0, 0.0)
            .size(eff, eff)
            .origin(0.5, 0.5)
            .scale(drag_scale)
            .live_offset(&s.drag_overlay_offset)
            .live_opacity(&s.drag_overlay_opacity)
            .transition(Transition::none())
            .inert()
            .child(visual);
        root = root.child(overlay);
    }

    root
}

fn build_dock_icon_visual(
    item: &DockItemState,
    size_dip: f32,
    radius_dip: f32,
    show_badge: bool,
    key_prefix: &str,
) -> El {
    let mut base = if item.has_icon {
        // Render extracted RGBA icons using strict aspect-ratio-preserving `SurfaceFit::Fit`
        // (`contain`) centered inside the square slot without corner clipping or a rectangular
        // box shadow so transparent & non-square silhouettes keep exact 1:1 proportions.
        el().key(format!("{key_prefix}-img-{}", item.app_id))
            .size(size_dip, size_dip)
            .pixels_fit(&item.icon, SurfaceFit::Fit)
            .surface_anchor(Align::Center, Align::Center)
    } else if item.is_virtual_apps_launcher() {
        // Clean macOS-style 3x3 colorful grid fallback inside an `n = 4.0` continuous squircle
        // tile before `shell-win32::build_apps_launcher_icon` hydrates the pixel texture.
        let cell = (size_dip * 0.175).clamp(4.0, 12.0);
        let gap = (size_dip * 0.075).clamp(2.0, 5.5);
        let cell_r = (cell * 0.28).max(1.2);
        let palette = [
            [
                srgb_rgba(255, 95, 86, 0.98),
                srgb_rgba(255, 189, 46, 0.98),
                srgb_rgba(40, 205, 65, 0.98),
            ],
            [
                srgb_rgba(50, 173, 230, 0.98),
                srgb_rgba(10, 132, 255, 0.98),
                srgb_rgba(94, 92, 230, 0.98),
            ],
            [
                srgb_rgba(191, 90, 242, 0.98),
                srgb_rgba(255, 55, 95, 0.98),
                srgb_rgba(255, 159, 10, 0.98),
            ],
        ];
        let mut grid = col().gap(gap).center();
        for row_colors in palette {
            let mut r = row().gap(gap).center();
            for c in row_colors {
                r = r.child(el().size(cell, cell).radius(cell_r).fill(c));
            }
            grid = grid.child(r);
        }
        el().key(format!("{key_prefix}-fallback-{}", item.app_id))
            .size(size_dip, size_dip)
            .center()
            .radius(radius_dip)
            .continuous_corners()
            .gradient(srgb_rgba(46, 52, 68, 0.96), srgb_rgba(24, 28, 40, 0.98))
            .border_gradient(1.0, Color::WHITE.alpha(0.24), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(grid)
    } else {
        let (top, bottom) = fallback_tile_gradient(&item.app_id);
        let letter = fallback_monogram(&item.title, &item.app_id);
        let font_sz = (20.0 * (size_dip / DOCK_ICON_BASE_SIZE_DIP)).clamp(10.0, 36.0);
        el().key(format!("{key_prefix}-fallback-{}", item.app_id))
            .size(size_dip, size_dip)
            .center()
            .radius(radius_dip)
            .continuous_corners()
            .gradient(top, bottom)
            .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(
                text(letter)
                    .font(TextStyle::new(font_sz, 680.0))
                    .color(Color::WHITE.alpha(0.95))
                    .transition(Transition::none()),
            )
    };
    base = base.transition(Transition::none());

    if show_badge && let Some(badge_label) = format_dock_badge_label(item.unread_count) {
        base = base.child(dock_unread_badge(
            &item.app_id,
            &badge_label,
            size_dip,
            key_prefix,
        ));
    }
    base
}

#[allow(clippy::too_many_arguments)]
fn dock_icon_and_dot(
    item: &DockItemState,
    slot: Option<&crate::state::DockMotionSlot>,
    metrics: &DockScaleMetrics,
    presence: f32,
    leaving: bool,
    is_dragged: bool,
    dark: bool,
    use_dark_running_dots: bool,
    reduce_motion: bool,
    is_drop_target: bool,
) -> (El, El) {
    let eff = metrics.effective_icon_dip;
    let p = presence.clamp(0.0, 1.0);

    let icon_element = if is_dragged {
        el().key(format!("dock-ghost-{}", item.app_id))
            .absolute(0.0, 0.0)
            .size(eff, eff)
            .opacity(0.0)
            .transition(Transition::none())
            .inert()
    } else {
        let icon_visual = build_dock_icon_visual(
            item,
            eff,
            metrics.icon_radius_dip,
            p >= 0.5 && !leaving,
            "dock",
        );

        let mut interactive_icon = el()
            .key(format!("dock-btn-{}", item.app_id))
            .role("button")
            .label(item.title.clone())
            .absolute(0.0, 0.0)
            .size(eff, eff)
            .origin(0.5, 1.0)
            .transition(Transition::none())
            .press_scale(if reduce_motion || leaving {
                1.0
            } else {
                GLASS_PRESS_DOCK_ICON_SCALE
            })
            .press_motion(
                if reduce_motion || leaving {
                    Anim::INSTANT
                } else {
                    SPRING_GLASS_PRESS_DOWN.into()
                },
                if reduce_motion || leaving {
                    Anim::INSTANT
                } else {
                    SPRING_GLASS_PRESS_RELEASE.into()
                },
            )
            .child(icon_visual);

        if leaving {
            interactive_icon = interactive_icon.inert();
        } else {
            let app_id_click = item.app_id.clone();
            let app_id_sec = item.app_id.clone();
            interactive_icon = interactive_icon
                .hit()
                .on_press_tx(move |state: &mut DockState, tx: &mut Tx| {
                    if state.is_dragging() || state.take_suppressed_click() {
                        return;
                    }
                    if let Some(current_idx) = state.find_live_app_index(&app_id_click) {
                        let (is_running, is_virtual_apps) = state
                            .items
                            .get(current_idx)
                            .map_or((false, false), |entry| {
                                (entry.is_running, entry.is_virtual_apps_launcher())
                            });
                        if !is_running && !is_virtual_apps && !state.reduce_motion {
                            state.trigger_launch_bounce(current_idx);
                            tx.wake_at(state.clock_now + 1.0 / 120.0);
                        }
                        if let Some(cb) = &state.callbacks.on_click_app {
                            cb(&app_id_click);
                        }
                    }
                })
                .on_secondary_press(move |state: &mut DockState, _pt, _| {
                    if state.is_dragging() {
                        return;
                    }
                    if let Some(current_idx) = state.find_live_app_index(&app_id_sec) {
                        let anchor_x = state.slot_anchor_x_dip(current_idx);
                        if let Some(cb) = &state.callbacks.on_secondary_click_app {
                            cb(&app_id_sec, anchor_x);
                        }
                    }
                });
        }

        if is_drop_target {
            interactive_icon = interactive_icon
                .radius(metrics.icon_radius_dip)
                .continuous_corners()
                .fill(accent_blue().alpha(0.22))
                .border(1.5, accent_blue().alpha(0.95));
        }

        if let Some(motion) = slot {
            interactive_icon = interactive_icon
                .live_offset(&motion.icon_pos)
                .live_scale(&motion.scale)
                .live_opacity(&motion.icon_opacity);
        }

        interactive_icon
    };

    // Running indicator dot (`4x4 DIP` circular luminosity dot placed at pure `f32`
    // `(cx - 2.0, dot_y)` via `live_rect`, completely decoupled from icon lift/bounce and Flex).
    let dot_visible = item.is_running && !item.is_virtual_apps_launcher();
    let dot_color = if item.is_flashing {
        srgb_rgba(255, 196, 72, 0.96)
    } else {
        adaptive_running_dot_color(item.is_active, dark, use_dark_running_dots)
    };
    let mut dot = el()
        .key(format!("dock-dot-{}", item.app_id))
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .radius(metrics.dot_size_dip * 0.5)
        .fill(dot_color)
        .transition(Transition::none())
        .inert();
    if let Some(motion) = slot {
        dot = dot.live_rect(&motion.dot_rect);
        dot = if dot_visible {
            dot.live_opacity(&motion.dot_opacity)
        } else {
            dot.opacity(0.0)
        };
    } else if !dot_visible {
        dot = dot.opacity(0.0);
    }

    (icon_element, dot)
}

#[allow(clippy::too_many_arguments)]
fn downloads_stack_icon_and_dot(
    slot_idx: usize,
    stack: &DownloadsStackViewState,
    locale: UiLocale,
    slot: Option<&crate::state::DockMotionSlot>,
    metrics: &DockScaleMetrics,
    reduce_motion: bool,
) -> (El, El) {
    let icon_sz = metrics.effective_icon_dip;
    let icon_visual = if stack.has_icon {
        el().key("dock-img-downloads-stack")
            .size(icon_sz, icon_sz)
            .pixels_fit(&stack.icon, SurfaceFit::Fit)
            .surface_anchor(Align::Center, Align::Center)
    } else {
        let glyph_sz = (24.0 * (icon_sz / DOCK_ICON_BASE_SIZE_DIP)).clamp(14.0, 38.0);
        el().key("dock-fallback-downloads-stack")
            .size(icon_sz, icon_sz)
            .center()
            .radius(metrics.icon_radius_dip)
            .continuous_corners()
            .gradient(srgb_rgba(94, 200, 255, 0.96), srgb_rgba(29, 130, 230, 0.98))
            .border_gradient(1.0, Color::WHITE.alpha(0.28), Color::WHITE.alpha(0.08))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(icon(&DOWNLOADS_STACK_ICON, glyph_sz).color(Color::WHITE.alpha(0.96)))
    };

    let mut interactive_icon = el()
        .key("dock-btn-downloads-stack")
        .role("button")
        .label(stack.tooltip_text_for(locale))
        .absolute(0.0, 0.0)
        .size(icon_sz, icon_sz)
        .origin(0.5, 1.0)
        .transition(Transition::none())
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_DOCK_ICON_SCALE
        })
        .press_motion(
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_DOWN.into()
            },
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_RELEASE.into()
            },
        )
        .hit()
        .on_press(move |state: &mut DockState| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_downloads_stack_click {
                cb(false, anchor_x);
            }
        })
        .on_secondary_press(move |state: &mut DockState, _pt, _| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_downloads_stack_click {
                cb(true, anchor_x);
            }
        })
        .child(icon_visual);

    let mut dot_spacer = el()
        .key("dock-dot-downloads-stack")
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .opacity(0.0)
        .transition(Transition::none())
        .inert();

    if let Some(motion) = slot {
        interactive_icon = interactive_icon
            .live_offset(&motion.icon_pos)
            .live_scale(&motion.scale)
            .live_opacity(&motion.icon_opacity);
        dot_spacer = dot_spacer.live_rect(&motion.dot_rect);
    }

    (interactive_icon, dot_spacer)
}

#[allow(clippy::too_many_arguments)]
fn recycle_bin_icon_and_dot(
    slot_idx: usize,
    trash: &RecycleBinViewState,
    locale: UiLocale,
    slot: Option<&crate::state::DockMotionSlot>,
    metrics: &DockScaleMetrics,
    dark: bool,
    reduce_motion: bool,
    is_drop_target: bool,
) -> (El, El) {
    let icon_sz = metrics.effective_icon_dip;
    let icon_visual = if trash.has_icon {
        el().key("dock-img-recycle-bin")
            .size(icon_sz, icon_sz)
            .pixels_fit(&trash.icon, SurfaceFit::Fit)
            .surface_anchor(Align::Center, Align::Center)
    } else {
        let (top, bottom) = if trash.is_empty || trash.item_count == 0 {
            (srgb_rgba(148, 158, 174, 0.88), srgb_rgba(88, 96, 112, 0.92))
        } else {
            (srgb_rgba(176, 186, 202, 0.94), srgb_rgba(104, 114, 132, 0.96))
        };
        let glyph = if trash.is_empty || trash.item_count == 0 {
            &TRASH_EMPTY_ICON
        } else {
            &TRASH_FULL_ICON
        };
        let glyph_sz = (24.0 * (icon_sz / DOCK_ICON_BASE_SIZE_DIP)).clamp(14.0, 38.0);
        el().key("dock-fallback-recycle-bin")
            .size(icon_sz, icon_sz)
            .center()
            .radius(metrics.icon_radius_dip)
            .continuous_corners()
            .gradient(top, bottom)
            .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(icon(glyph, glyph_sz).color(if dark {
                Color::WHITE.alpha(0.95)
            } else {
                srgb_rgba(24, 24, 30, 0.90)
            }))
    };

    let mut interactive_icon = el()
        .key("dock-btn-recycle-bin")
        .role("button")
        .label(trash.tooltip_text_for(locale))
        .absolute(0.0, 0.0)
        .size(icon_sz, icon_sz)
        .origin(0.5, 1.0)
        .transition(Transition::none())
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_DOCK_ICON_SCALE
        })
        .press_motion(
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_DOWN.into()
            },
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_RELEASE.into()
            },
        )
        .hit()
        .on_press(move |state: &mut DockState| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_recycle_bin_click {
                cb(false, anchor_x);
            }
        })
        .on_secondary_press(move |state: &mut DockState, _pt, _| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_recycle_bin_click {
                cb(true, anchor_x);
            }
        })
        .child(icon_visual);

    if is_drop_target {
        interactive_icon = interactive_icon
            .radius(metrics.icon_radius_dip)
            .continuous_corners()
            .fill(accent_blue().alpha(0.22))
            .border(1.5, accent_blue().alpha(0.95));
    }

    let mut dot_spacer = el()
        .key("dock-dot-recycle-bin")
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .opacity(0.0)
        .transition(Transition::none())
        .inert();

    if let Some(motion) = slot {
        interactive_icon = interactive_icon
            .live_offset(&motion.icon_pos)
            .live_scale(&motion.scale)
            .live_opacity(&motion.icon_opacity);
        dot_spacer = dot_spacer.live_rect(&motion.dot_rect);
    }

    (interactive_icon, dot_spacer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_hig_capsule_constants_and_auto_hide_clearance() {
        assert_eq!(DOCK_ICON_BASE_SIZE_DIP, 44.0);
        assert_eq!(DOCK_PAD_TOP_DIP, 8.0);
        assert_eq!(DOCK_DOT_GAP_DIP, 4.0);
        assert_eq!(DOCK_DOT_SIZE_DIP, 4.0);
        assert_eq!(DOCK_PAD_BOTTOM_DIP, 4.0);
        const { assert!(DOCK_PAD_BOTTOM_DIP >= 4.0) };
        assert_eq!(DOCK_PAD_X_DIP, 10.0);
        assert_eq!(DOCK_CORNER_RADIUS_DIP, 18.0);
        assert_eq!(DOCK_DIVIDER_HEIGHT_DIP, 36.0);
        assert_eq!(DOCK_DIVIDER_SLOT_SPAN_DIP, 13.0);
        assert_eq!(DOCK_DIVIDER_SIDE_MARGIN_DIP, 9.0);
        assert_eq!(DOCK_PILL_HEIGHT_DIP, 64.0);
        assert_eq!(DOCK_WINDOW_HEIGHT_DIP, 160.0);

        // Resting pill top + auto-hide slide clears full window height plus upward shadow bleed (>= 8 DIP).
        let rest = compute_dock_pill_bounds_with_trash(1440.0, DOCK_WINDOW_HEIGHT_DIP, 8);
        assert_eq!(
            rest.y,
            DOCK_WINDOW_HEIGHT_DIP - DOCK_BOTTOM_MARGIN_DIP - DOCK_PILL_HEIGHT_DIP
        );
        assert_eq!(rest.y, 90.0);
        assert_eq!(rest.height, 64.0);
        assert_eq!(rest.radius, 18.0);
        assert!(
            rest.y + DOCK_AUTO_HIDE_OFFSET_Y_DIP >= DOCK_WINDOW_HEIGHT_DIP + 8.0,
            "auto-hide slide must clear window bottom and upward shadow bleed"
        );

        // Peak 1.48x fisheye icon (bottom-anchored with 0 lift) + 10 DIP tooltip gap + 6 DIP arrow clearance + 24 DIP tooltip + 36 DIP shadow headroom fits inside window.
        let peak_icon_top =
            rest.y + DOCK_PAD_TOP_DIP - DOCK_ICON_BASE_SIZE_DIP * (DOCK_MAX_SCALE - 1.0);
        let peak_tooltip_top = peak_icon_top
            - DOCK_TOOLTIP_GAP_DIP
            - DOCK_TOOLTIP_ARROW_CLEARANCE_DIP
            - DOCK_TOOLTIP_HEIGHT_DIP;
        assert!(
            peak_tooltip_top >= POPOVER_SHADOW_MARGIN_DIP,
            "tooltip headroom too tight at peak fisheye: top={peak_tooltip_top}"
        );
    }

    #[test]
    fn dock_horizontal_padding_is_symmetric_around_apps_divider_and_trash() {
        let bounds = compute_dock_pill_bounds_with_trash(1440.0, DOCK_WINDOW_HEIGHT_DIP, 6);
        let first_left = dock_slot_center_x(0, 6) - DOCK_ICON_BASE_SIZE_DIP * 0.5;
        let last_app_right = dock_slot_center_x(5, 6) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
        let trash_left = dock_slot_center_x(6, 6) - DOCK_ICON_BASE_SIZE_DIP * 0.5;
        let trash_right = dock_slot_center_x(6, 6) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
        assert!((first_left - DOCK_PAD_X_DIP).abs() < 1e-4);
        assert!(((bounds.width - trash_right) - DOCK_PAD_X_DIP).abs() < 1e-4);
        // Divider channel = 8.0 (left margin) + 1.0 (divider) + 8.0 (right margin) = 17.0 DIP.
        assert!((trash_left - last_app_right - (DOCK_DIVIDER_SIDE_MARGIN_DIP * 2.0 + DOCK_DIVIDER_WIDTH_DIP)).abs() < 1e-4);
    }

    #[test]
    fn dock_reduce_motion_disables_fisheye_and_bounce_while_drag_drop_keeps_dot_baseline() {
        let mut items = vec![
            DockItemState::new("finder", "Finder"),
            DockItemState::new("notes", "Notes"),
        ];
        items[0].is_running = true;
        items[1].is_running = true;
        let mut state = DockState::new(
            items,
            crate::state::DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_reduce_motion(true);
        let rest = state.current_resting_bounds();

        let mut rt = rune::Runtime::new(
            state,
            dock_view,
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.5),
        );
        rt.poll = Some(crate::state::dock_poll);
        rt.frame(0.0);
        let dot0_y = rt.presented("dock-dot-finder").expect("dot0").0[1];

        let (nx, ny) = rt.find("dock-btn-notes").expect("notes btn");
        rt.pointer_move(nx, ny);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        // Fisheye width does not expand under Reduce Motion.
        assert!((rt.state.current_animated_bounds().width - rest.width).abs() < 1e-3);
        rt.state.trigger_launch_bounce(1);
        assert!(!rt.state.has_active_bounce());

        // Drag-drop highlight & unread red badge do not shift running-dot baseline.
        rt.update(|state, _| {
            state.items[0].unread_count = 128;
            state.set_drag_drop_hover_index(Some(0));
        });
        rt.frame(1.0 / 60.0);
        let dot0_after = rt.presented("dock-dot-finder").expect("dot0 after").0[1];
        assert!((dot0_after - dot0_y).abs() < 1e-3);
        assert!(rt.presented("dock-badge-finder").is_some());
        assert_eq!(format_dock_badge_label(0), None);
        assert_eq!(format_dock_badge_label(7).as_deref(), Some("7"));
        assert_eq!(format_dock_badge_label(128).as_deref(), Some("99+"));
    }

    #[test]
    fn dock_autoshrink_10_to_40_items_preserves_concentricity_shadow_margin_and_flat_dot_baseline()
    {
        assert_eq!(DOCK_MIN_ICON_SIZE_DIP, 24.0);
        assert_eq!(DOCK_SCREEN_EDGE_MARGIN_DIP, 16.0);
        assert_eq!(DOCK_DRAG_OUT_THRESHOLD_DIP, 60.0);

        for monitor_w in [1280.0_f32, 1440.0, 1920.0] {
            let mut prev_eff = DOCK_ICON_BASE_SIZE_DIP;
            for app_count in 10..=40 {
                let total_slots = app_count + 1;
                let m = DockScaleMetrics::for_monitor(
                    DOCK_ICON_BASE_SIZE_DIP,
                    total_slots,
                    true,
                    monitor_w,
                );
                assert!(
                    m.effective_icon_dip >= DOCK_MIN_ICON_SIZE_DIP
                        && m.effective_icon_dip <= DOCK_ICON_BASE_SIZE_DIP,
                    "monitor={monitor_w}, apps={app_count}: effective={} out of [24, 44]",
                    m.effective_icon_dip
                );
                // Monotonically non-increasing as app_count grows.
                assert!(
                    m.effective_icon_dip <= prev_eff + 1e-4,
                    "monitor={monitor_w}, apps={app_count}: effective grew from {prev_eff} to {}",
                    m.effective_icon_dip
                );
                prev_eff = m.effective_icon_dip;

                // Corner Concentricity Law: |R_outer - (R_inner + pad)| <= 1.0 DIP at every size.
                assert!(
                    m.concentricity_error_top_dip() <= crate::tokens::CONCENTRICITY_MAX_ERROR_DIP + 1e-4,
                    "top concentricity violated at apps={app_count}: err={}",
                    m.concentricity_error_top_dip()
                );
                if m.is_shrunk {
                    assert!(
                        m.concentricity_error_side_dip()
                            <= crate::tokens::CONCENTRICITY_MAX_ERROR_DIP + 1e-4,
                        "side concentricity violated at apps={app_count}: err={}",
                        m.concentricity_error_side_dip()
                    );
                }
                // Continuous squircle radius never collapses into semicircular stadium pill (height / 2).
                assert!(m.pill_radius_dip < m.pill_height_dip * 0.5);

                // Bounds fit within monitor with >= 20.0 DIP transparent outer shadow margin on both sides.
                let bounds =
                    compute_dock_pill_bounds_with_trash(monitor_w, DOCK_WINDOW_HEIGHT_DIP, app_count);
                assert!(
                    bounds.x >= DOCK_SHADOW_MARGIN_DIP - 1e-3,
                    "monitor={monitor_w}, apps={app_count}: left shadow margin clipped (x={})",
                    bounds.x
                );
                assert!(
                    monitor_w - (bounds.x + bounds.width) >= DOCK_SHADOW_MARGIN_DIP - 1e-3,
                    "monitor={monitor_w}, apps={app_count}: right shadow margin clipped (right={})",
                    bounds.x + bounds.width
                );
                assert!((bounds.radius - m.pill_radius_dip).abs() < 1e-4);
            }

            // Shrunk at 40 items on 1280 & 1440 DIP displays, and restores cleanly to 44.0 at 10 items.
            if monitor_w <= 1440.0 {
                let shrunk = DockScaleMetrics::for_monitor(DOCK_ICON_BASE_SIZE_DIP, 41, true, monitor_w);
                assert!(shrunk.is_shrunk);
                assert!(shrunk.effective_icon_dip < DOCK_ICON_BASE_SIZE_DIP);
            }
            let restored =
                DockScaleMetrics::for_monitor(DOCK_ICON_BASE_SIZE_DIP, 11, true, monitor_w);
            assert!(!restored.is_shrunk);
            assert_eq!(restored.effective_icon_dip, DOCK_ICON_BASE_SIZE_DIP);
        }

        // Verify flat 4x4 running-dot bottom baseline in Rune layout under heavy auto-shrink (32 items @ 1280 DIP).
        let items: Vec<DockItemState> = (0..32)
            .map(|i| {
                let mut it = DockItemState::new(format!("app-{i}"), format!("App {i}"));
                it.is_pinned = i < 12;
                it.is_running = true;
                it
            })
            .collect();
        let state = DockState::new(
            items,
            crate::state::DockCallbacks::default(),
            (1280.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        assert!(state.effective_icon_dip() < DOCK_ICON_BASE_SIZE_DIP);
        assert!(state.effective_icon_dip() >= DOCK_MIN_ICON_SIZE_DIP);

        let mut rt = rune::Runtime::new(
            state,
            dock_view,
            (1280.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.5),
        );
        rt.frame(0.0);
        let dot0_y = rt.presented("dock-dot-app-0").expect("dot 0").0[1];
        for i in 1..32 {
            let dot_y = rt
                .presented(&format!("dock-dot-app-{i}"))
                .unwrap_or_else(|| panic!("dot {i}"))
                .0[1];
            assert!(
                (dot_y - dot0_y).abs() < 1e-3,
                "running dot {i} drifted from baseline under auto-shrink: {dot_y} vs {dot0_y}"
            );
        }
    }

    #[test]
    fn dock_p1_sizing_32_to_72_preserves_concentricity_pill_height_window_height_and_dual_dividers()
    {
        for base in [32.0_f32, 36.0, 44.0, 56.0, 68.0, 72.0] {
            for max_scale in [1.0_f32, 1.25, 1.48, 2.0] {
                let cfg = DockLayoutConfig {
                    base_icon_dip: base,
                    max_scale,
                    pinned_count: 4,
                    trailing_utility_count: 2,
                };
                assert!(cfg.has_pinned_divider(7));
                assert!(cfg.has_trailing_divider(7));
                assert_eq!(cfg.divider_count(7), 2);
                assert_eq!(cfg.total_slots(7), 9);

                let m = DockScaleMetrics::for_layout(7, &cfg, 1920.0);
                assert!(!m.is_shrunk);
                assert!((m.effective_icon_dip - base).abs() < 1e-4);
                assert!(
                    (m.pill_height_dip - (m.effective_icon_dip + 20.0)).abs() < 1e-4,
                    "pill_height must equal eff + 20.0 at base={base}, got {}",
                    m.pill_height_dip
                );
                assert!(m.concentricity_error_top_dip() <= 1.0 + 1e-4);
                if (base - DOCK_ICON_BASE_SIZE_DIP).abs() > 1e-4 {
                    assert!(m.concentricity_error_side_dip() <= 1.0 + 1e-4);
                }
                assert!(m.pill_radius_dip < m.pill_height_dip * 0.5);
                assert!((m.divider_side_margin_dip - DOCK_DIVIDER_SIDE_MARGIN_DIP).abs() < 1e-4);

                let win_h = m.window_height_dip(max_scale);
                let expected_h = (m.effective_icon_dip * max_scale + DOCK_WINDOW_HEADROOM_EXTRA_DIP)
                    .max(DOCK_MIN_WINDOW_HEIGHT_DIP)
                    .ceil();
                assert!((win_h - expected_h).abs() < 1e-4);

                let bounds = compute_dock_pill_bounds_for_layout(1920.0, win_h, 7, &cfg);
                assert!(bounds.x >= DOCK_SHADOW_MARGIN_DIP - 1e-3);
                assert!(1920.0 - (bounds.x + bounds.width) >= DOCK_SHADOW_MARGIN_DIP - 1e-3);
                assert!((bounds.height - (base + 20.0)).abs() < 1e-4);

                // Verify symmetric dual-divider channels and end-cap symmetry.
                let first_left =
                    m.slot_center_x_for_layout(0, 7, 4) - m.effective_icon_dip * 0.5;
                let last_pinned_right =
                    m.slot_center_x_for_layout(3, 7, 4) + m.effective_icon_dip * 0.5;
                let first_recent_left =
                    m.slot_center_x_for_layout(4, 7, 4) - m.effective_icon_dip * 0.5;
                let last_app_right =
                    m.slot_center_x_for_layout(6, 7, 4) + m.effective_icon_dip * 0.5;
                let dl_left = m.slot_center_x_for_layout(7, 7, 4) - m.effective_icon_dip * 0.5;
                let trash_right =
                    m.slot_center_x_for_layout(8, 7, 4) + m.effective_icon_dip * 0.5;
                let div_channel = m.divider_side_margin_dip * 2.0 + m.divider_width_dip;
                assert!((first_left - m.pad_x_dip).abs() < 1e-3);
                assert!(((bounds.width - trash_right) - m.pad_x_dip).abs() < 1e-3);
                assert!((first_recent_left - last_pinned_right - div_channel).abs() < 1e-3);
                assert!((dl_left - last_app_right - div_channel).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn dock_p1_magnify_1_0_disables_fisheye_cleanly() {
        let centers: Vec<f32> = (0..6).map(dock_icon_center_x).collect();
        let res = compute_dock_fisheye_with_envelope_and_scale(
            &centers,
            Some(centers[2]),
            1.0,
            44.0,
            1.0,
        );
        for &(scale, ox, oy) in &res {
            assert!((scale - 1.0).abs() < 1e-5);
            assert!(ox.abs() < 1e-5);
            assert!(oy.abs() < 1e-5);
        }

        let boosted = compute_dock_fisheye_with_envelope_and_scale(
            &centers,
            Some(centers[2]),
            1.0,
            56.0,
            2.0,
        );
        // Under continuous integral fisheye, the centered slot averages 0.5*(1+cos(pi*v)) across
        // its full resting span `L_i`, yielding `1.95..=2.0` with exact zero horizontal slip.
        assert!(boosted[2].0 > 1.95 && boosted[2].0 <= 2.0);
        assert!(boosted[2].1.abs() < 1e-5);
    }

    #[test]
    fn dock_icons_load_as_linear_light_mipmaps_not_streaming_rgba() {
        let mut raw = vec![0u8; 128 * 128 * 4];
        for y in 0..128u32 {
            for x in 0..128u32 {
                let v = if (x + y) % 2 == 0 { 240u8 } else { 20u8 };
                let idx = ((y * 128 + x) * 4) as usize;
                raw[idx] = v;
                raw[idx + 1] = v;
                raw[idx + 2] = v;
                raw[idx + 3] = 255;
            }
        }
        let item = DockItemState::with_straight_rgba("test.mip", "MipTest", 128, 128, raw);
        assert!(item.has_icon);
        assert_eq!(item.icon.size(), (128, 128));
        // `Pixels::with_rgba` returns `None` exclusively for mip-backed handles (`FrameData::Mips`),
        // while `to_rgba()` decodes back to `(128, 128)` cleanly.
        assert!(
            item.icon.with_rgba(|w, h, _| (w, h)).is_none(),
            "Dock icons must populate mipmapped FrameData::Mips instead of un-mipmapped streaming RGBA"
        );
        let (rw, rh, bytes) = item.icon.to_rgba().expect("mip-backed Pixels::to_rgba");
        assert_eq!((rw, rh), (128, 128));
        assert_eq!(bytes.len(), 128 * 128 * 4);
    }

    #[test]
    fn dock_liquid_glass_spec_matches_symmetric_clear_coat_and_dcomp_frost() {
        for dark in [false, true] {
            let spec = dock_liquid_glass_spec(dark);
            assert_eq!(spec.frost_radius, 0.0, "Win11 HostBackdrop supplies blur");
            assert!((spec.corner_smoothing - 0.6).abs() < 1e-5);
            assert!((spec.refraction - 0.70).abs() < 1e-5);
            assert!((spec.depth - 30.0).abs() < 1e-5);
            let top = spec.inner_shadows[0].expect("top specular band");
            let bot = spec.inner_shadows[1].expect("bottom specular band");
            assert!((top.offset_y - (-2.5)).abs() < 1e-5);
            assert!((bot.offset_y - 2.5).abs() < 1e-5);
            assert!((top.blur_radius - 1.5).abs() < 1e-5 && (bot.blur_radius - 1.5).abs() < 1e-5);
            assert!((top.spread - (-2.5)).abs() < 1e-5 && (bot.spread - (-2.5)).abs() < 1e-5);
            assert_eq!(top.blend, FigmaBlendMode::LinearDodge);
            assert_eq!(bot.blend, FigmaBlendMode::LinearDodge);
            let expected_c = 0x80 as f32 / 255.0;
            assert!((top.color[0] - expected_c).abs() < 1e-4);
            assert!((bot.color[0] - expected_c).abs() < 1e-4);
        }
    }
}
