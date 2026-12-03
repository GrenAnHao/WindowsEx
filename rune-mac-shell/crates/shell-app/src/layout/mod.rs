//! Primary-display physical & logical geometry calculations for the MenuBar, Dock,
//! Popover, and Spotlight windows.

use shell_compositor::{MonitorBoundsPx, RectPx};
pub use shell_ui::{DOCK_WINDOW_HEIGHT_DIP, MENUBAR_HEIGHT_DIP};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_PILL_HEIGHT_DIP, DockLayoutConfig, DockScaleMetrics, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, compute_dock_max_canvas_size_dip,
};
use shell_win32::{MonitorMetrics, usable_desktop_rect as win32_usable_desktop_rect};
use windows::Win32::Foundation::RECT;

/// Maximum valid DX12 / wgpu swapchain surface dimension in physical pixels.
pub const MAX_GPU_SURFACE_DIM_PX: u32 = 16_384;

/// Validates swapchain / HWND physical pixel dimensions prior to `SetWindowPos` or `wgpu` surface
/// reconfiguration (`1..=16384` on both axes).
#[inline]
pub const fn validate_surface_size_px(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= MAX_GPU_SURFACE_DIM_PX && height <= MAX_GPU_SURFACE_DIM_PX
}

/// Returns the strictly local client-coordinate interactive rect `(0, 0, client_w, client_h)` for a
/// primary or secondary `MenuBar` window (NEVER includes `mon.left` / `mon.top` screen origin).
#[inline]
pub fn menubar_interactive_client_rect_px(size_px: (u32, u32)) -> RectPx {
    let w = size_px.0.min(MAX_GPU_SURFACE_DIM_PX) as i32;
    let h = size_px.1.min(MAX_GPU_SURFACE_DIM_PX) as i32;
    RectPx::new(0, 0, w, h)
}

/// Shrink hysteresis (in DIPs) before narrowing an already-allocated fixed-capacity Dock window
/// when icons are removed (mouse hover/fisheye sweeps NEVER trigger window resize).
const DOCK_WINDOW_SHRINK_THRESHOLD_DIP: f32 = 128.0;

/// Computes parametric auto-shrink [`DockScaleMetrics`] for a full three-zone [`DockLayoutConfig`]
/// (`Pinned` | `Recent + Running` | `Downloads Stack? + Recycle Bin`) on `monitor_width_dip`.
#[inline]
pub fn dock_scale_metrics_for_layout(
    app_count: usize,
    config: &DockLayoutConfig,
    monitor_width_dip: f32,
) -> DockScaleMetrics {
    DockScaleMetrics::for_layout(app_count, config, monitor_width_dip)
}

/// Computes parametric auto-shrink [`DockScaleMetrics`] for `app_count` Dock apps (+ Recycle Bin)
/// on a primary monitor of logical width `monitor_width_dip` using default unshrunk config.
#[allow(dead_code)]
#[inline]
pub fn dock_scale_metrics_for_app_count(
    app_count: usize,
    monitor_width_dip: f32,
) -> DockScaleMetrics {
    dock_scale_metrics_for_layout(app_count, &DockLayoutConfig::default(), monitor_width_dip)
}

/// Computes fixed maximum-capacity single-HWND Dock canvas dimensions
/// `(width_dip, height_dip, metrics)` for a full three-zone [`DockLayoutConfig`] using the unified
/// analytic-integral capacity formula in `shell_ui::compute_dock_max_canvas_size_dip`:
/// - `width = min(monitor_width, L + M_max * R + 2 * pad_x + 2 * POPOVER_SHADOW_MARGIN_DIP + tooltip_side_margin)`
/// - `height = pill_height + bottom_margin + max_icon_protrusion + tooltip_zone_height + POPOVER_SHADOW_MARGIN_DIP`
///
/// The resulting HWND & `wgpu` SwapChain are allocated once per monitor / icon-capacity change and
/// NEVER resized during mouse hover, fisheye magnification, or tooltip label transitions.
pub fn compute_dock_window_size_dip_for_layout(
    app_count: usize,
    config: &DockLayoutConfig,
    monitor_width_dip: f32,
) -> (f32, f32, DockScaleMetrics) {
    let cfg = config.normalized();
    let max_w = monitor_width_dip.max(320.0);
    let (max_canvas_w, max_canvas_h, metrics) =
        compute_dock_max_canvas_size_dip(app_count, &cfg, max_w);
    let window_h_dip = max_canvas_h.max(DOCK_WINDOW_HEIGHT_DIP).ceil();
    let min_w = 320.0_f32.min(max_w);
    let window_w_dip = max_canvas_w.ceil().clamp(min_w, max_w);
    (window_w_dip, window_h_dip, metrics)
}

/// Computes the centered dynamic Dock window width in logical DIPs for `app_count` Dock apps
/// (+ Recycle Bin), capped at `monitor_width_dip` while preserving `>= 20.0 DIP` transparent outer
/// shadow headroom on both sides when shrunk.
#[allow(dead_code)]
pub fn compute_dock_window_width_dip(app_count: usize, monitor_width_dip: f32) -> f32 {
    compute_dock_window_size_dip_for_layout(app_count, &DockLayoutConfig::default(), monitor_width_dip).0
}

/// Precomputed physical & logical placements for the MenuBar and Dock windows on the primary monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellWindowLayout {
    pub monitor_origin: (i32, i32),
    pub monitor_size_px: (u32, u32),
    pub scale: f64,
    pub menubar_pos_px: (i32, i32),
    pub menubar_size_px: (u32, u32),
    pub menubar_size_dip: (f32, f32),
    pub dock_pos_px: (i32, i32),
    pub dock_size_px: (u32, u32),
    pub dock_size_dip: (f32, f32),
    pub dock_layout_config: DockLayoutConfig,
    pub dock_scale_metrics: DockScaleMetrics,
}

impl ShellWindowLayout {
    /// Returns the primary monitor screen bounds in physical pixels.
    pub fn monitor_bounds_px(&self) -> MonitorBoundsPx {
        MonitorBoundsPx::new(
            self.monitor_origin.0,
            self.monitor_origin.1,
            self.monitor_origin.0 + self.monitor_size_px.0 as i32,
            self.monitor_origin.1 + self.monitor_size_px.1 as i32,
        )
    }

    /// Physical height of the top `28 DIP` MenuBar in pixels.
    #[inline]
    pub fn menubar_height_px(&self) -> i32 {
        self.menubar_size_px.1 as i32
    }

    /// Active parametric Dock scale metrics (auto-shrunk on narrow displays / high app counts).
    #[inline]
    pub const fn dock_scale_metrics(&self) -> DockScaleMetrics {
        self.dock_scale_metrics
    }

    /// Active resting floating Dock pill height in DIPs (`64.0 DIP` whenever
    /// `effective_icon_dip == 44.0`, shrinking proportionally under auto-shrink).
    #[inline]
    pub const fn current_dock_pill_height_dip(&self) -> f32 {
        self.dock_scale_metrics.pill_height_dip
    }

    /// Physical height of the bottom resting Dock safe zone (active pill height + bottom margin) in
    /// pixels, used for read-only Smart Dodge overlap detection and usable desktop workarea subtraction.
    #[inline]
    pub fn dock_resting_bar_height_px(&self) -> i32 {
        dock_resting_reserve_px_for_pill_height(
            self.dock_scale_metrics.pill_height_dip,
            self.scale,
        )
    }

    /// Baseline unshrunk logical height (in DIPs) reserved at the bottom of the screen for a resting
    /// visible Dock (`64.0 + 6.0 = 70.0 DIP`).
    #[allow(dead_code)]
    #[inline]
    pub const fn dock_resting_reserve_dip() -> f32 {
        DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP
    }

    /// Logical width of the primary monitor in DIPs.
    #[inline]
    pub fn monitor_width_dip(&self) -> f32 {
        (self.monitor_size_px.0 as f64 / self.scale) as f32
    }

    /// Logical height of the primary monitor in DIPs.
    pub fn monitor_height_dip(&self) -> f32 {
        (self.monitor_size_px.1 as f64 / self.scale) as f32
    }

    /// Top Y coordinate (in monitor-relative DIPs) of the resting floating Dock squircle pill,
    /// used as `dock_top_y_dip` for `PopoverAnchor::AboveDock`.
    #[allow(dead_code)]
    pub fn dock_top_y_dip(&self) -> f32 {
        (self.monitor_height_dip()
            - self.dock_scale_metrics.pill_height_dip
            - DOCK_BOTTOM_MARGIN_DIP)
            .max(0.0)
    }

    /// Computes dynamic menu-placement usable desktop rect for this primary monitor layout,
    /// subtracting the `28 DIP` MenuBar and (unless `dock_auto_hide` is enabled) the active resting
    /// Dock reserve derived from [`Self::current_dock_pill_height_dip`].
    #[allow(dead_code)]
    pub fn usable_desktop_rect(&self, dock_auto_hide: bool) -> RECT {
        let mon = self.monitor_bounds_px();
        win32_usable_desktop_rect(
            RECT {
                left: mon.left,
                top: mon.top,
                right: mon.right,
                bottom: mon.bottom,
            },
            self.menubar_height_px(),
            self.dock_resting_bar_height_px(),
            dock_auto_hide,
        )
    }

    /// Horizontal offset (in DIPs) of the centered Dock window's left edge relative to the
    /// primary monitor's left edge (`0.0` when full-width).
    #[inline]
    pub fn dock_offset_x_dip(&self) -> f32 {
        ((self.dock_pos_px.0 - self.monitor_origin.0) as f64 / self.scale) as f32
    }

    /// Returns a copy of this layout with updated three-zone [`DockLayoutConfig`] and
    /// [`DockScaleMetrics`] for `app_count` without altering SwapChain window dimensions.
    #[inline]
    pub fn with_dock_scale_metrics_for_layout(
        &self,
        app_count: usize,
        config: DockLayoutConfig,
    ) -> Self {
        let cfg = config.normalized();
        let dock_scale_metrics =
            dock_scale_metrics_for_layout(app_count, &cfg, self.monitor_width_dip());
        Self {
            dock_layout_config: cfg,
            dock_scale_metrics,
            ..*self
        }
    }

    /// Returns a copy of this layout with updated auto-shrink [`DockScaleMetrics`] for `app_count`
    /// without altering the SwapChain window dimensions.
    #[allow(dead_code)]
    #[inline]
    pub fn with_dock_scale_metrics(&self, app_count: usize) -> Self {
        self.with_dock_scale_metrics_for_layout(app_count, self.dock_layout_config)
    }

    /// Returns a copy of this layout with the Dock window dynamically sized (both width and
    /// peak-magnification headroom height) & bottom-centered for `app_count` apps and `config`.
    ///
    /// Enforces the hard bottom-wall invariant: `dock_pos_px.1 + dock_size_px.1 == mon_bottom`
    /// (`0 px` bleed below `mon.rc_monitor.bottom`), keeping all shadow & tooltip headroom strictly
    /// above the bottom edge.
    pub fn with_dock_layout_config(&self, app_count: usize, config: DockLayoutConfig) -> Self {
        let cfg = config.normalized();
        let monitor_w_dip = self.monitor_width_dip();
        let (dock_w_dip, dock_h_dip, dock_scale_metrics) =
            compute_dock_window_size_dip_for_layout(app_count, &cfg, monitor_w_dip);
        let max_w_px = self.monitor_size_px.0.clamp(1, MAX_GPU_SURFACE_DIM_PX) as f64;
        let max_h_px = self.monitor_size_px.1.clamp(1, MAX_GPU_SURFACE_DIM_PX) as f64;
        let dock_w_px = ((dock_w_dip as f64) * self.scale)
            .round()
            .clamp(1.0, max_w_px) as u32;
        let dock_h_px = ((dock_h_dip as f64) * self.scale)
            .round()
            .clamp(1.0, max_h_px) as u32;
        let dock_x_px =
            self.monitor_origin.0 + ((self.monitor_size_px.0 as i32 - dock_w_px as i32) / 2).max(0);
        let mon_bottom = self.monitor_origin.1 + (self.monitor_size_px.1 as i32);
        let dock_y_px = mon_bottom - (dock_h_px as i32);
        let actual_dock_w_dip = (dock_w_px as f64 / self.scale) as f32;
        let actual_dock_h_dip = (dock_h_px as f64 / self.scale) as f32;

        Self {
            dock_pos_px: (dock_x_px, dock_y_px),
            dock_size_px: (dock_w_px, dock_h_px),
            dock_size_dip: (actual_dock_w_dip, actual_dock_h_dip),
            dock_layout_config: cfg,
            dock_scale_metrics,
            ..*self
        }
    }

    /// Returns a copy of this layout with the Dock window dynamically sized & centered for
    /// `app_count` apps (+ Recycle Bin) instead of allocating a full 4K-wide SwapChain.
    #[allow(dead_code)]
    pub fn with_dock_app_count(&self, app_count: usize) -> Self {
        self.with_dock_layout_config(app_count, self.dock_layout_config)
    }

    /// Returns `Some(updated_layout)` if the centered Dock window should resize in width
    /// (grow or shrink past hysteresis) or height (e.g. `dock_icon_size_dip` / `max_scale` change)
    /// for `app_count` and `config`.
    pub fn resize_dock_for_layout_if_needed(
        &self,
        app_count: usize,
        config: DockLayoutConfig,
    ) -> Option<Self> {
        let desired = self.with_dock_layout_config(app_count, config);
        let cur_w = self.dock_size_dip.0;
        let next_w = desired.dock_size_dip.0;
        let needs_grow_w = next_w > cur_w + 1.0;
        let needs_shrink_w = cur_w - next_w >= DOCK_WINDOW_SHRINK_THRESHOLD_DIP;
        let height_changed = (desired.dock_size_dip.1 - self.dock_size_dip.1).abs() > 0.5
            || desired.dock_size_px.1 != self.dock_size_px.1;
        if needs_grow_w || needs_shrink_w || height_changed {
            Some(desired)
        } else {
            None
        }
    }

    /// Returns `Some(updated_layout)` if the centered Dock window should smoothly expand (when
    /// icons exceed current safe width) or shrink (when slack exceeds hysteresis threshold).
    #[allow(dead_code)]
    pub fn resize_dock_if_needed(&self, app_count: usize) -> Option<Self> {
        self.resize_dock_for_layout_if_needed(app_count, self.dock_layout_config)
    }

    /// Default initial physical size for the initially-hidden `PopoverWindow` (card only).
    pub fn initial_popover_size_px(&self) -> (u32, u32) {
        let w = ((CONTROL_CENTER_WIDTH_DIP as f64) * self.scale).ceil().max(1.0) as u32;
        let h = ((CONTROL_CENTER_TOTAL_HEIGHT_DIP as f64) * self.scale)
            .ceil()
            .max(1.0) as u32;
        (w, h)
    }

    /// Initial physical size for `PopoverWindow` including transparent shadow margin headroom on
    /// all 4 sides (`shadow_margin_dip` DIP per edge).
    #[allow(dead_code)]
    pub fn initial_popover_size_with_margin_px(&self, shadow_margin_dip: f32) -> (u32, u32) {
        let m = if shadow_margin_dip.is_finite() && shadow_margin_dip > 0.0 {
            f64::from(shadow_margin_dip)
        } else {
            0.0
        };
        let w = (((CONTROL_CENTER_WIDTH_DIP as f64) + 2.0 * m) * self.scale)
            .ceil()
            .max(1.0) as u32;
        let h = (((CONTROL_CENTER_TOTAL_HEIGHT_DIP as f64) + 2.0 * m) * self.scale)
            .ceil()
            .max(1.0) as u32;
        (w, h)
    }

    /// Default initial physical size for the initially-hidden `SpotlightWindow`.
    pub fn initial_spotlight_size_px(&self) -> (u32, u32) {
        let w = ((SPOTLIGHT_WIDTH_DIP as f64) * self.scale).ceil().max(1.0) as u32;
        let h = (((SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0) as f64) * self.scale)
            .ceil()
            .max(1.0) as u32;
        (w, h)
    }

    /// Physical screen bounding box `(left, top, right, bottom)` for the MenuBar window.
    #[inline]
    pub const fn menubar_rect_px(&self) -> (i32, i32, i32, i32) {
        (
            self.menubar_pos_px.0,
            self.menubar_pos_px.1,
            self.menubar_pos_px.0 + self.menubar_size_px.0 as i32,
            self.menubar_pos_px.1 + self.menubar_size_px.1 as i32,
        )
    }

    /// Physical screen bounding box `(left, top, right, bottom)` for the Dock window.
    #[inline]
    pub const fn dock_rect_px(&self) -> (i32, i32, i32, i32) {
        (
            self.dock_pos_px.0,
            self.dock_pos_px.1,
            self.dock_pos_px.0 + self.dock_size_px.0 as i32,
            self.dock_pos_px.1 + self.dock_size_px.1 as i32,
        )
    }

    /// Returns validated `(x, y, width, height)` physical pixel target bounds for atomic Dock
    /// `SetWindowPos`, enforcing:
    /// - `1 <= width <= 16384` and `1 <= height <= 16384`,
    /// - `y + height == mon_bottom` (`0 px` protrusion below `mon.rc_monitor.bottom`),
    /// - `[x, x + width]` strictly contained within `[mon_left, mon_right]`.
    #[inline]
    pub fn dock_hwnd_target_rect_px(&self) -> Option<(i32, i32, i32, i32)> {
        let mon_left = self.monitor_origin.0;
        let mon_top = self.monitor_origin.1;
        let mon_w = self.monitor_size_px.0.min(MAX_GPU_SURFACE_DIM_PX);
        let mon_h = self.monitor_size_px.1.min(MAX_GPU_SURFACE_DIM_PX);
        if mon_w == 0 || mon_h == 0 {
            return None;
        }
        let w_u32 = self.dock_size_px.0.min(mon_w);
        let h_u32 = self.dock_size_px.1.min(mon_h);
        if !validate_surface_size_px(w_u32, h_u32) {
            return None;
        }
        let w = w_u32 as i32;
        let h = h_u32 as i32;
        let mon_right = mon_left + mon_w as i32;
        let mon_bottom = mon_top + mon_h as i32;
        let max_x = (mon_right - w).max(mon_left);
        let x = self.dock_pos_px.0.clamp(mon_left, max_x);
        // Hard bottom wall: Dock HWND bottom edge MUST sit flush on `mon_bottom` (0 px bleed).
        let y = mon_bottom - h;
        Some((x, y, w, h))
    }

    /// Returns strictly local client-coordinate interactive rect `(0, 0, w, h)` for this monitor's
    /// MenuBar (`WM_NCHITTEST` `ScreenToClient` space, NEVER carrying monitor origin offsets).
    #[inline]
    pub fn menubar_interactive_client_rect_px(&self) -> RectPx {
        menubar_interactive_client_rect_px(self.menubar_size_px)
    }
}

/// Returns `true` when monitor origin, physical resolution, or DPI scale differs materially
/// between two [`ShellWindowLayout`] snapshots.
#[inline]
pub fn monitor_changed(prev: &ShellWindowLayout, next: &ShellWindowLayout) -> bool {
    prev.monitor_origin != next.monitor_origin
        || prev.monitor_size_px != next.monitor_size_px
        || (prev.scale - next.scale).abs() > 1e-4
}

/// Computes pixel-accurate MenuBar and Dock window bounds for a display.
pub fn compute_shell_layout(
    monitor_origin: (i32, i32),
    monitor_size_px: (u32, u32),
    scale: f64,
) -> ShellWindowLayout {
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let width_px = monitor_size_px.0.clamp(1, MAX_GPU_SURFACE_DIM_PX);
    let height_px = monitor_size_px.1.clamp(1, MAX_GPU_SURFACE_DIM_PX);
    let width_dip = (width_px as f64 / effective_scale) as f32;

    let menubar_h_px = ((MENUBAR_HEIGHT_DIP as f64) * effective_scale)
        .round()
        .clamp(1.0, height_px as f64) as u32;
    let dock_h_px = ((DOCK_WINDOW_HEIGHT_DIP as f64) * effective_scale)
        .round()
        .clamp(1.0, height_px as f64) as u32;

    let dock_y = monitor_origin.1 + (height_px as i32) - (dock_h_px as i32);

    ShellWindowLayout {
        monitor_origin,
        monitor_size_px: (width_px, height_px),
        scale: effective_scale,
        menubar_pos_px: monitor_origin,
        menubar_size_px: (width_px, menubar_h_px),
        menubar_size_dip: (width_dip, MENUBAR_HEIGHT_DIP),
        dock_pos_px: (monitor_origin.0, dock_y),
        dock_size_px: (width_px, dock_h_px),
        dock_size_dip: (width_dip, DOCK_WINDOW_HEIGHT_DIP),
        dock_layout_config: DockLayoutConfig::default(),
        dock_scale_metrics: DockScaleMetrics::default_unshrunk(),
    }
}

/// Physical height (in px) reserved at the bottom of a display for a resting Dock with pill height
/// `pill_height_dip` (`pill_height_dip + DOCK_BOTTOM_MARGIN_DIP`) at the given DPI scale.
#[inline]
pub fn dock_resting_reserve_px_for_pill_height(pill_height_dip: f32, scale: f64) -> i32 {
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let effective_pill_h = if pill_height_dip.is_finite() && pill_height_dip > 0.0 {
        pill_height_dip
    } else {
        DOCK_PILL_HEIGHT_DIP
    };
    ((f64::from(effective_pill_h + DOCK_BOTTOM_MARGIN_DIP)) * effective_scale)
        .round()
        .max(1.0) as i32
}

/// Physical height (in px) reserved at the bottom of a display for the baseline unshrunk resting
/// Dock (`DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP`) at the given DPI scale.
#[allow(dead_code)]
#[inline]
pub fn dock_resting_reserve_px_for_scale(scale: f64) -> i32 {
    dock_resting_reserve_px_for_pill_height(DOCK_PILL_HEIGHT_DIP, scale)
}

/// Physical height (in px) reserved at the top of a display for the `28 DIP` MenuBar at `scale`.
#[inline]
pub fn menubar_height_px_for_scale(scale: f64) -> i32 {
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    ((MENUBAR_HEIGHT_DIP as f64) * effective_scale)
        .round()
        .max(1.0) as i32
}

/// Computes [`ShellWindowLayout`] directly from Per-Monitor DPI V2 [`MonitorMetrics`].
pub fn compute_shell_layout_from_metrics(metrics: MonitorMetrics) -> ShellWindowLayout {
    compute_shell_layout(
        metrics.origin_phys,
        (
            metrics.size_phys.0.max(1) as u32,
            metrics.size_phys.1.max(1) as u32,
        ),
        f64::from(metrics.scale),
    )
}

#[cfg(test)]
mod tests;
