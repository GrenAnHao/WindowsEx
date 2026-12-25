use crate::dock::{
    DOCK_HOVER_HYSTERESIS_BOTTOM_DIP, DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP,
    measure_dock_tooltip_text_dip,
};

use super::types::{DockBoundsDip, DockState};

impl DockState {
    /// Pre-measures and caches single-line tooltip `(width_dip, height_dip)` for every current
    /// slot label so hovering/sweeping across icons never invokes font shaping per frame.
    pub(crate) fn prewarm_tooltip_widths(&mut self) {
        if self.tooltip_width_cache.len() > 128 {
            self.tooltip_width_cache.clear();
        }
        let mut labels: Vec<String> = self.items.iter().map(|it| it.title.clone()).collect();
        if self.downloads_stack.enabled {
            labels.push(self.downloads_stack.tooltip_text_for(self.locale));
        }
        labels.push(self.recycle_bin.tooltip_text_for(self.locale));
        for label in labels {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.tooltip_width_cache.entry(label)
            {
                let dims = measure_dock_tooltip_text_dip(entry.key());
                entry.insert(dims);
                self.tooltip_measure_count = self.tooltip_measure_count.saturating_add(1);
            }
        }
    }

    #[inline]
    pub(in crate::state) fn cached_tooltip_text_size(&mut self, label: &str) -> (f32, f32) {
        if let Some(&dims) = self.tooltip_width_cache.get(label) {
            return dims;
        }
        let dims = measure_dock_tooltip_text_dip(label);
        self.tooltip_width_cache.insert(label.to_owned(), dims);
        self.tooltip_measure_count = self.tooltip_measure_count.saturating_add(1);
        dims
    }

    /// Returns total number of times font shaping measured a Dock tooltip string (remains constant
    /// during mouse sweeps across cached slot titles).
    #[inline]
    pub fn tooltip_measure_count(&self) -> u64 {
        self.tooltip_measure_count
    }

    /// Returns the active same-canvas hover tooltip text (empty when hidden).
    #[inline]
    pub fn tooltip_label(&self) -> &str {
        if self.tooltip_visible {
            self.tooltip_label.as_str()
        } else {
            ""
        }
    }

    /// Returns the active same-canvas hover tooltip horizontal center X in canvas DIPs, if visible.
    #[inline]
    pub fn tooltip_center_x_dip(&self) -> Option<f32> {
        self.tooltip_visible.then_some(self.current_tooltip_cx).flatten()
    }

    /// Returns the active same-canvas hover tooltip `[x, y, width, height]` in canvas DIPs, if visible.
    #[inline]
    pub fn tooltip_rect_dip(&self) -> Option<[f32; 4]> {
        self.tooltip_visible
            .then_some(self.current_tooltip_rect)
            .flatten()
    }

    /// Returns whether the Dock is currently inside its active Edge Hysteresis hover state.
    #[inline]
    pub fn is_hovering(&self) -> bool {
        self.is_hovering
    }

    /// Enables or disables external VSync single-sample cursor feeding (`dock_poll_with_cursor`).
    #[inline]
    pub fn set_external_cursor_sampling(&mut self, enabled: bool) {
        self.external_cursor_sampling = enabled;
    }

    /// Returns whether external VSync single-sample cursor feeding is active.
    #[inline]
    pub fn uses_external_cursor_sampling(&self) -> bool {
        self.external_cursor_sampling
    }

    /// Enables or disables critically damped horizontal `u_c` smoothing for remote desktop sessions.
    pub fn set_remote_hover_smoothing(&mut self, enabled: bool) {
        let was_enabled = self.remote_hover_smoothing;
        self.remote_hover_smoothing = enabled;
        if was_enabled && !enabled && self.clock_now >= self.hover_coarse_until_secs {
            let target = self.u_c_spring.target;
            self.u_c_spring.snap_to(target);
            if self.is_hovering {
                self.active_u_c = Some(target);
                self.last_u_c = Some(target);
                let _ = self.refresh_live_transforms();
                self.publish_current_pill_rect();
                self.sync_animation_active();
            }
        }
    }

    /// Returns whether explicit remote horizontal hover smoothing is enabled.
    #[inline]
    pub fn remote_hover_smoothing(&self) -> bool {
        self.remote_hover_smoothing
    }

    /// Returns `true` when horizontal fisheye `u_c` interpolation is active (explicit remote mode
    /// or temporary coarse-cadence fallback, suppressed under `Reduce Motion`).
    #[inline]
    pub(crate) fn effective_hover_x_smoothing(&self) -> bool {
        !self.reduce_motion
            && (self.remote_hover_smoothing || self.clock_now < self.hover_coarse_until_secs)
    }

    /// Immediately snaps the fisheye `envelope_alpha` (`0.0..=1.0`) for deterministic headless
    /// snapshots and benchmarks, recomputing all live transforms and capsule bounds in lockstep.
    pub fn snap_fisheye_envelope(&mut self, alpha: f32) {
        self.envelope_spring.snap(alpha.clamp(0.0, 1.0));
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the current fisheye hover envelope multiplier (`0.0..=1.0`).
    #[inline]
    pub fn fisheye_envelope_alpha(&self) -> f32 {
        self.envelope_spring.pos.clamp(0.0, 1.0)
    }

    /// Returns the preserved horizontal pointer coordinate inside the resting Dock pill (if any).
    #[inline]
    pub fn last_pointer_x_in_pill(&self) -> Option<f32> {
        self.last_pointer_x_in_pill
    }

    /// Returns whether the hover tooltip pill is currently visible.
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.tooltip_visible
    }

    /// Returns whether Dock hover tooltips are currently suppressed by an open Dock popover.
    #[inline]
    pub fn is_tooltip_suppressed_by_popover(&self) -> bool {
        self.tooltip_suppressed_by_popover
    }

    /// Suppresses or re-enables Dock hover tooltips while a Dock-anchored popover (e.g. Window
    /// Fan, context menu, or Downloads Stack) is open, returning `true` when tooltip visibility changed.
    pub fn set_tooltip_suppressed_by_popover(&mut self, suppressed: bool) -> bool {
        if self.tooltip_suppressed_by_popover == suppressed {
            return false;
        }
        let was_visible = self.tooltip_visible;
        self.tooltip_suppressed_by_popover = suppressed;
        let _ = self.refresh_live_transforms();
        was_visible != self.tooltip_visible
    }

    /// Returns slot `index`'s latest vertical icon lift/bounce offset in DIPs (negative = upward).
    #[inline]
    pub fn slot_icon_lift_y(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_icon_lift_y)
    }

    /// Returns slot `index`'s latest icon opacity (`0.0..=1.0`).
    #[inline]
    pub fn slot_icon_opacity(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_icon_opacity)
    }

    /// Returns slot `index`'s latest running-indicator dot opacity (`0.0..=1.0`).
    #[inline]
    pub fn slot_dot_opacity(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_dot_opacity)
    }

    /// Returns slot `index`'s latest horizontal fisheye offset in DIPs.
    #[inline]
    pub fn slot_offset_x(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_offset_x)
    }

    /// Returns `true` when Dock is hidden off-screen and at least one app icon is actively jumping
    /// above the screen bottom edge for `HSHELL_FLASH`.
    pub fn has_active_hidden_attention_peek(&self) -> bool {
        self.auto_hidden
            && !self.reduce_motion
            && self
                .slots
                .iter()
                .any(|s| s.bounce_phase.is_some_and(|b| b.peek_above_hidden_dock))
    }

    #[inline]
    pub(super) fn clear_hover_state_immediately(&mut self) {
        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.last_u_c = None;
        self.pointer_x_in_pill = None;
        self.last_pointer_x_in_pill = None;
        self.envelope_spring.snap(0.0);
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
    }

    /// Returns the pure `f32` resting (unmagnified, visible) Dock pill bounds in canvas DIPs
    /// (zero `.round()` / `.floor()` quantization).
    pub fn current_resting_bounds(&self) -> DockBoundsDip {
        let layout = self.compute_slot_layout();
        let width = layout.pill_width;
        let height = layout.metrics.pill_height_dip;
        let x = ((self.window_size.0 - width) * 0.5).max(0.0);
        let y = (self.window_size.1 - crate::dock::DOCK_BOTTOM_MARGIN_DIP - height).max(0.0);
        DockBoundsDip {
            x,
            y,
            width,
            height,
            radius: layout.metrics.pill_radius_dip,
        }
    }

    /// Returns the current live-animated pure `f32` Dock pill bounds in canvas DIPs (matching both
    /// Rune's drawn `dock-pill-bg` and DirectComposition's `HostBackdrop` clip, including Smart
    /// Auto-Hide vertical slide offset, with zero `.round()` quantization).
    pub fn current_animated_bounds(&self) -> DockBoundsDip {
        let rest = self.current_resting_bounds();
        DockBoundsDip {
            x: self.current_pill_x,
            y: rest.y + self.hide_spring_y.pos,
            width: self.current_pill_w,
            height: rest.height,
            radius: rest.radius,
        }
    }

    /// Returns the live interactive client hit rectangle in canvas DIPs for `WM_NCHITTEST` and
    /// `Edge Hysteresis` lock:
    /// - Hidden (`auto_hidden && hide_y > 12`): empty `0x0` rect (100% `HTTRANSPARENT` click-through).
    /// - Resting (`!is_hovering`): exact `resting_pill_rect` (shifted by `hide_y`).
    /// - Hovering (`is_hovering`): live `expanded_pill_rect.inflate(16.0, top_inflate >= 28.0, 12.0)`
    ///   clamped to the canvas bounds so moving across expanded end-caps or magnified icon tops never
    ///   triggers premature `HTTRANSPARENT` / collapse flicker.
    pub fn current_pill_hit_rect(&self) -> DockBoundsDip {
        let rest = self.current_resting_bounds();
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            return DockBoundsDip {
                x: rest.x,
                y: self.window_size.1,
                width: 0.0,
                height: 0.0,
                radius: rest.radius,
            };
        }
        if !self.is_hovering {
            let y0 = (rest.y + self.hide_spring_y.pos).max(0.0);
            let y1 = (rest.y + self.hide_spring_y.pos + rest.height)
                .min(self.window_size.1.max(y0));
            return DockBoundsDip {
                x: rest.x,
                y: y0,
                width: rest.width,
                height: (y1 - y0).max(0.0),
                radius: rest.radius,
            };
        }
        let metrics = self.scale_metrics();
        let expanded = self.current_animated_bounds();
        let top_inflate = DOCK_HOVER_HYSTERESIS_TOP_DIP
            .max(metrics.effective_icon_dip * (self.max_scale - 1.0).max(0.0) + 6.0);
        let inflated = expanded.inflate(
            DOCK_HOVER_HYSTERESIS_X_DIP,
            top_inflate,
            DOCK_HOVER_HYSTERESIS_BOTTOM_DIP,
        );
        let x0 = inflated.x.max(0.0);
        let y0 = inflated.y.max(0.0);
        let x1 = (inflated.x + inflated.width).min(self.window_size.0.max(x0));
        let y1 = (inflated.y + inflated.height).min(self.window_size.1.max(y0));
        DockBoundsDip {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
            radius: expanded.radius,
        }
    }

    /// Computes the exact horizontal center `anchor_x_dip` in Dock-window DIPs for any Dock slot
    /// (`0..items.len()` for apps, optional Downloads Stack, and trailing Recycle Bin), accounting
    /// for auto-shrink, slot `presence`, and live continuous integral fisheye spread.
    pub fn slot_anchor_x_dip(&self, slot_index: usize) -> f32 {
        if let Some(slot) = self.slots.get(slot_index)
            && slot.last_x1 > slot.last_x0
        {
            return slot.last_cx;
        }
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let base_cx = layout
            .centers
            .get(slot_index)
            .copied()
            .unwrap_or_else(|| layout.metrics.slot_center_x(slot_index, self.items.len()));
        let ox = self
            .slots
            .get(slot_index)
            .map_or(0.0, |slot| slot.last_offset_x);
        rest.x + base_cx + ox
    }

    /// Hit-tests `(window_x_dip, window_y_dip)` against live Dock slots (`0..items.len()` apps,
    /// optional Downloads Stack, and trailing Recycle Bin), strictly excluding departing
    /// `leaving == true` tombstones and vertical divider blank areas.
    pub fn hit_test_slot_dip(&self, window_x_dip: f32, window_y_dip: f32) -> Option<usize> {
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            return None;
        }
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let cur_y = rest.y + self.hide_spring_y.pos;
        let headroom = layout.metrics.effective_icon_dip * (self.max_scale - 1.0).max(0.6);
        if window_y_dip < (cur_y - headroom).max(0.0) || window_y_dip > cur_y + rest.height {
            return None;
        }
        let min_x = rest.x.min(self.current_pill_x) - 8.0;
        let max_x = (rest.x + rest.width).max(self.current_pill_x + self.current_pill_w) + 8.0;
        if window_x_dip < min_x || window_x_dip > max_x {
            return None;
        }

        let total = self.total_slot_count();
        for i in 0..total {
            if i < self.items.len() && self.is_slot_leaving(i) {
                continue;
            }
            if let Some(slot) = self.slots.get(i)
                && slot.last_x1 > slot.last_x0
                && window_x_dip >= slot.last_x0
                && window_x_dip <= slot.last_x1
            {
                return Some(i);
            }
        }
        None
    }

    /// Hit-tests `(window_x_dip, window_y_dip)` and returns the live non-leaving app's `app_id`,
    /// returning `None` for leaving tombstones, Recycle Bin, or empty space.
    pub fn hit_test_app_id_dip(&self, window_x_dip: f32, window_y_dip: f32) -> Option<&str> {
        let idx = self.hit_test_slot_dip(window_x_dip, window_y_dip)?;
        if idx < self.items.len() && !self.is_slot_leaving(idx) {
            self.items.get(idx).map(|it| it.app_id.as_str())
        } else {
            None
        }
    }
}
