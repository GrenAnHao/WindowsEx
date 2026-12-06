use crate::state::DockBoundsDip;
use crate::tokens::{
    DOCK_BOTTOM_MARGIN_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_HEIGHT_DIP, DOCK_DIVIDER_SIDE_MARGIN_DIP,
    DOCK_DIVIDER_WIDTH_DIP, DOCK_DOT_GAP_DIP, DOCK_DOT_SIZE_DIP,
    DOCK_FISHEYE_MAX_SCALE as DOCK_MAX_SCALE, DOCK_FISHEYE_RADIUS_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_ICON_CORNER_RADIUS_DIP, DOCK_ICON_GAP_DIP, DOCK_MAX_MAGNIFY_SCALE,
    DOCK_MIN_ICON_SIZE_DIP, DOCK_MIN_MAGNIFY_SCALE, DOCK_MIN_WINDOW_HEIGHT_DIP,
    DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP, DOCK_PILL_HEIGHT_DIP,
    DOCK_SCREEN_EDGE_MARGIN_DIP, DOCK_SHADOW_MARGIN_DIP, DOCK_TOOLTIP_SIDE_MARGIN_DIP,
    DOCK_WINDOW_HEADROOM_EXTRA_DIP, POPOVER_SHADOW_MARGIN_DIP,
};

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

/// Additional horizontal span introduced by the `1px` vertical divider compared to a standard icon
/// gap, matching the continuous axis divider slot span `L_div = 13.0 DIP`:
/// `(9.0 + 1.0 + 9.0) - 6.0 = 13.0 DIP`.
pub const DOCK_DIVIDER_EXTRA_SPAN_DIP: f32 =
    DOCK_DIVIDER_SIDE_MARGIN_DIP * 2.0 + DOCK_DIVIDER_WIDTH_DIP - DOCK_ICON_GAP_DIP;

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
/// `item_count` app icons (without divider/Recycle Bin 鈥?preserved for Phase 1 math compatibility).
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
