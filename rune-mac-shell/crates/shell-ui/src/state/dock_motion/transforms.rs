use crate::dock::{
    DOCK_ATTENTION_BOUNCE_PEAK_DIP, DOCK_SHADOW_MARGIN_DIP, DOCK_TOOLTIP_ARROW_CLEARANCE_DIP,
    DOCK_TOOLTIP_GAP_DIP, DOCK_TOOLTIP_HEIGHT_DIP, DockAxisSegment, DockAxisSegmentKind,
    DockFisheyeParams, DockScaleMetrics, DockSolvedFrame, dock_tooltip_capsule_width_dip,
    solve_dock_fisheye_frame,
};

use super::super::dock::{
    DOCK_BACKGROUND_RESIDENT_DOT_ALPHA, DOCK_HOVER_SWITCH_HYSTERESIS_DIP, DockBoundsDip,
    DockMotionSlot, DockSlotLayout, DockState,
};

impl DockState {
    pub(crate) fn sync_slot_count(&mut self) {
        let total_slots = self.total_slot_count();
        if self.slots.len() < total_slots {
            self.slots
                .resize_with(total_slots, DockMotionSlot::default);
        } else if self.slots.len() > total_slots {
            self.slots.truncate(total_slots);
        }
    }

    /// Builds the seamless continuous resting axis `u in [0, L]` (pinned apps, Divider 1,
    /// recent/running apps, Divider 2, optional Downloads Stack, Recycle Bin) and returns
    /// `(segments, total_rest_span_l)`.
    pub(crate) fn build_axis_segments(&self, layout: &DockSlotLayout) -> (Vec<DockAxisSegment>, f32) {
        let metrics = layout.metrics;
        let app_count = self.items.len();
        let slot_unit = metrics.effective_icon_dip + metrics.icon_gap_dip;
        let div_unit = metrics.divider_slot_span_dip();
        let mut segments = Vec::with_capacity(self.total_slot_count() + 2);
        let mut total_l = 0.0_f32;

        for i in 0..app_count {
            if layout.pinned_divider_before_idx == Some(i) && layout.pinned_divider_weight > 0.001 {
                let span = div_unit * layout.pinned_divider_weight;
                segments.push(DockAxisSegment {
                    kind: DockAxisSegmentKind::Divider { id: 0 },
                    rest_span_dip: span,
                    presence: layout.pinned_divider_weight,
                    leaving: false,
                });
                total_l += span;
            }
            let p = self.slot_presence(i);
            let span = slot_unit * p;
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Icon { slot_index: i },
                rest_span_dip: span,
                presence: p,
                leaving: self.is_slot_leaving(i),
            });
            total_l += span;
        }

        if app_count > 0 && layout.trailing_divider_weight > 0.001 {
            let span = div_unit * layout.trailing_divider_weight;
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Divider { id: 1 },
                rest_span_dip: span,
                presence: layout.trailing_divider_weight,
                leaving: false,
            });
            total_l += span;
        }

        if let Some(dl_idx) = self.downloads_stack_slot_index() {
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Icon { slot_index: dl_idx },
                rest_span_dip: slot_unit,
                presence: 1.0,
                leaving: false,
            });
            total_l += slot_unit;
        }

        let trash_idx = self.recycle_bin_slot_index();
        segments.push(DockAxisSegment {
            kind: DockAxisSegmentKind::Icon {
                slot_index: trash_idx,
            },
            rest_span_dip: slot_unit,
            presence: 1.0,
            leaving: false,
        });
        total_l += slot_unit;

        (segments, total_l)
    }

    /// Evaluates the Apple continuous analytical integral fisheye geometry in pure `f32` subpixel
    /// coordinates and latches all `Live` handles (`pill_rect`, dividers, per-slot `icon_pos`,
    /// `scale`, `dot_rect`, `dot_opacity`, `icon_opacity`, and same-frame `0ms` hard-snapped
    /// `LiveText` tooltip) with zero `.round()` quantization and zero view rebuilds.
    pub(crate) fn refresh_live_transforms(&mut self) -> bool {
        self.sync_slot_count();
        let app_count = self.items.len();
        let layout = self.compute_slot_layout();
        let metrics = layout.metrics;
        let bounds = self.current_resting_bounds();
        let (segments, total_l) = self.build_axis_segments(&layout);

        let effective_u_c = if self.is_dragging() {
            None
        } else {
            self.active_u_c.or(self.last_u_c)
        };
        let alpha = if self.reduce_motion || self.is_dragging() {
            0.0
        } else {
            self.envelope_spring.pos.clamp(0.0, 1.0)
        };

        let mut params = DockFisheyeParams::from_metrics(&metrics, self.max_scale, bounds.y);
        // Preserve >= DOCK_SHADOW_MARGIN_DIP transparent outer margin on crowded auto-shrunk
        // canvases via a layout-constant damping factor (independent of `u_c`, so zero-slip and
        // far-end stasis invariants remain exact).
        let max_possible_extra = params.max_extra_scale * params.radius_dip;
        let avail_extra = (self.window_size.0
            - DOCK_SHADOW_MARGIN_DIP * 2.0
            - (total_l + 2.0 * params.end_cap_pad_x_dip))
            .max(0.0);
        if max_possible_extra > avail_extra && max_possible_extra > 1e-4 {
            let damp = (avail_extra / max_possible_extra).clamp(0.0, 1.0);
            params.max_extra_scale *= damp;
        }

        let solved = solve_dock_fisheye_frame(
            self.window_size.0,
            &segments,
            &params,
            effective_u_c,
            alpha,
        );

        let hide_y = self.hide_spring_y.pos;
        self.current_pill_x = solved.pill_left;
        self.current_pill_w = (solved.pill_right - solved.pill_left).max(0.0);
        self.pill_rect.set([
            self.current_pill_x,
            bounds.y + hide_y,
            self.current_pill_w,
            bounds.height,
        ]);

        self.last_divider_pinned_weight = if layout.pinned_divider_before_idx.is_some() {
            layout.pinned_divider_weight
        } else {
            0.0
        };
        self.last_divider_trailing_weight = if app_count > 0 {
            layout.trailing_divider_weight
        } else {
            0.0
        };
        let hide_alpha = self.sync_pill_hide_opacity_handles();

        self.apply_solved_dividers(&solved, hide_y);
        self.apply_solved_slots(&solved, &layout, &bounds, hide_y, hide_alpha);

        let icon_bottom_y = bounds.y + metrics.pad_top_dip + metrics.effective_icon_dip;
        self.update_hover_tooltip_from_solved(
            &solved,
            &metrics,
            &params,
            icon_bottom_y,
            hide_y,
            alpha,
        );

        if let Some((_, ox, oy, alpha_ov, _)) = self.drag_overlay_geometry() {
            self.drag_overlay_offset.snap([ox, oy]);
            self.drag_overlay_opacity.snap(alpha_ov);
        }

        false
    }

    fn apply_solved_dividers(&self, solved: &DockSolvedFrame, hide_y: f32) {
        let div_scale = if self.pixel_scale.is_finite() && self.pixel_scale > 0.0 {
            self.pixel_scale
        } else {
            1.0
        };
        for div in &solved.dividers {
            // Snap divider center X to physical pixel centers `(x_px.floor() + 0.5)` so thin 1px
            // vertical hairlines never shimmer across half-pixels at 125%/150% DPI.
            let cx_px = (div.x + div.width * 0.5) * div_scale;
            let snapped_x_dip = ((cx_px.floor() + 0.5) - 0.5 * div.width * div_scale) / div_scale;
            let rect = [snapped_x_dip, div.y + hide_y, div.width, div.height];
            if div.id == 0 {
                self.divider_pinned_rect.set(rect);
            } else {
                self.divider_trailing_rect.set(rect);
            }
        }
    }

    fn apply_solved_slots(
        &mut self,
        solved: &DockSolvedFrame,
        layout: &DockSlotLayout,
        bounds: &DockBoundsDip,
        hide_y: f32,
        hide_alpha: f32,
    ) {
        let app_count = self.items.len();
        let metrics = layout.metrics;
        let eff = metrics.effective_icon_dip;
        let rest_icon_top = bounds.y + metrics.pad_top_dip;
        let icon_bottom_y = rest_icon_top + eff;

        for solved_slot in &solved.slots {
            let i = solved_slot.slot_index;
            let dot_state_alpha = if i < app_count {
                self.items.get(i).map_or(0.0, |item| {
                    if item.is_virtual_apps_launcher() {
                        0.0
                    } else if item.is_running {
                        1.0
                    } else if item.is_background_tray_resident {
                        DOCK_BACKGROUND_RESIDENT_DOT_ALPHA
                    } else {
                        0.0
                    }
                })
            } else {
                1.0
            };
            let clock_now = self.clock_now;
            let screen_bottom = self.window_size.1;
            let reduce_motion = self.reduce_motion;
            let Some(slot) = self.slots.get_mut(i) else {
                continue;
            };
            let (bounce_y, single_icon_hidden_peek) = eval_slot_bounce_y(
                slot,
                clock_now,
                reduce_motion,
                eff,
                rest_icon_top,
                hide_y,
                screen_bottom,
            );

            let slot_alpha = if i < app_count {
                solved_slot.presence
            } else {
                1.0
            };
            let icon_alpha = if single_icon_hidden_peek {
                slot_alpha
            } else {
                slot_alpha * hide_alpha
            };
            let dot_alpha = slot_alpha * hide_alpha * dot_state_alpha;
            let draw_scale = solved_slot.k * slot_alpha;
            let cx = solved_slot.cx + slot.drag_shift_x;
            let rest_cx = bounds.x
                + layout
                    .centers
                    .get(i)
                    .copied()
                    .unwrap_or_else(|| metrics.slot_center_x(i, app_count));
            let total_ox = cx - rest_cx;

            // With `.origin(0.5, 1.0)` on an `eff x eff` box at `icon_pos`, scaling by `draw_scale`
            // lands the icon strictly at `[cx - 0.5 * size_i, icon_bottom_y - size_i + bounce_y + hide_y]`.
            let icon_pos = [cx - 0.5 * eff, icon_bottom_y - eff + bounce_y + hide_y];
            let dot_rect = [
                cx - 0.5 * metrics.dot_size_dip,
                solved_slot.dot_y + hide_y,
                metrics.dot_size_dip,
                metrics.dot_size_dip,
            ];

            slot.scale.set(draw_scale);
            slot.icon_pos.set(icon_pos);
            slot.dot_rect.set(dot_rect);
            slot.dot_opacity.set(dot_alpha);
            slot.icon_opacity.set(icon_alpha);
            slot.offset_x.set([total_ox, 0.0]);
            slot.icon_lift.set([0.0, bounce_y]);
            slot.opacity.set(slot_alpha);

            slot.last_cx = cx;
            slot.last_x0 = solved_slot.x0 + slot.drag_shift_x;
            slot.last_x1 = solved_slot.x1 + slot.drag_shift_x;
            slot.last_scale = draw_scale;
            slot.last_icon_size = solved_slot.icon_size;
            slot.last_icon_y = solved_slot.icon_y + bounce_y + hide_y;
            slot.last_offset_x = total_ox;
            slot.last_icon_lift_y = bounce_y;
            slot.last_icon_opacity = icon_alpha;
            slot.last_dot_opacity = dot_alpha;
        }
    }

    fn update_hover_tooltip_from_solved(
        &mut self,
        solved: &DockSolvedFrame,
        metrics: &DockScaleMetrics,
        params: &DockFisheyeParams,
        icon_bottom_y: f32,
        hide_y: f32,
        alpha: f32,
    ) {
        let app_count = self.items.len();
        let eff = metrics.effective_icon_dip;
        let dl_idx = self.downloads_stack_slot_index();
        let trash_idx = self.recycle_bin_slot_index();
        if self.is_hovering && !self.auto_hidden && !self.is_dragging() {
            let cursor_x = if self.effective_hover_x_smoothing() {
                solved.rest_left + solved.u_c
            } else {
                self.active_cursor_x
                    .unwrap_or(solved.rest_left + solved.u_c)
            };
            let active = solved
                .active_slot_for_cursor_x(cursor_x, self.hovered_index, DOCK_HOVER_SWITCH_HYSTERESIS_DIP)
                .copied();
            if let Some(active_slot) = active {
                let idx = active_slot.slot_index;
                self.hovered_index = Some(idx);
                let maybe_title = if self.tooltip_suppressed_by_popover {
                    None
                } else if idx < app_count {
                    self.items
                        .get(idx)
                        .filter(|item| item.window_count == 0 || item.is_virtual_apps_launcher())
                        .map(|item| item.title.clone())
                } else if dl_idx == Some(idx) {
                    Some(self.downloads_stack.tooltip_text_for(self.locale))
                } else if idx == trash_idx {
                    Some(self.recycle_bin.tooltip_text_for(self.locale))
                } else {
                    None
                };
                if let Some(title) = maybe_title {
                    let (text_w, text_h) = self.cached_tooltip_text_size(&title);
                    let tooltip_w = dock_tooltip_capsule_width_dip(text_w);
                    let min_x = 8.0_f32;
                    let max_x = (self.window_size.0 - tooltip_w - 8.0).max(min_x);
                    let tooltip_x = (active_slot.cx - tooltip_w * 0.5).clamp(min_x, max_x);

                    let active_top_y = icon_bottom_y + hide_y - active_slot.icon_size;
                    let envelope_peak_top_y = icon_bottom_y + hide_y
                        - eff * (1.0 + alpha * params.max_extra_scale);
                    let anchor_top_y = active_top_y.min(envelope_peak_top_y);
                    let tooltip_y = (anchor_top_y
                        - DOCK_TOOLTIP_GAP_DIP
                        - DOCK_TOOLTIP_ARROW_CLEARANCE_DIP
                        - DOCK_TOOLTIP_HEIGHT_DIP)
                        .max(8.0);

                    let label_x = tooltip_x + (tooltip_w - text_w) * 0.5;
                    let label_y = tooltip_y + (DOCK_TOOLTIP_HEIGHT_DIP - text_h) * 0.5;

                    if self.tooltip_label != title {
                        self.tooltip_label = title;
                        self.tooltip_live_text.set(self.tooltip_label.as_str());
                    }
                    let cap_rect = [tooltip_x, tooltip_y, tooltip_w, DOCK_TOOLTIP_HEIGHT_DIP];
                    self.tooltip_rect.snap(cap_rect);
                    self.tooltip_label_rect
                        .snap([label_x, label_y, text_w + 2.0, text_h + 2.0]);
                    self.tooltip_opacity.snap(1.0);
                    self.tooltip_visible = true;
                    self.current_tooltip_rect = Some(cap_rect);
                    self.current_tooltip_cx = Some(tooltip_x + tooltip_w * 0.5);
                    return;
                }
            } else {
                self.hovered_index = None;
            }
        }
        if self.reduce_motion || self.is_dragging() {
            self.tooltip_opacity.snap(0.0);
        } else {
            self.tooltip_opacity.set(0.0);
        }
        self.tooltip_visible = false;
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
    }

    pub(crate) fn publish_current_pill_rect(&mut self) {
        let current = self.current_animated_bounds();
        self.pill_rect
            .set([current.x, current.y, current.width, current.height]);
        self.hide_offset_y.set([0.0, self.hide_spring_y.pos]);
        self.notify_bounds_if_changed(current);
    }

    pub(crate) fn notify_bounds_exact(&mut self, bounds: DockBoundsDip) {
        if self.last_reported_bounds != Some(bounds) {
            self.last_reported_bounds = Some(bounds);
            if let Some(cb) = &self.callbacks.on_bounds_changed {
                cb(bounds);
            }
        }
    }

    pub(crate) fn notify_bounds_if_changed(&mut self, bounds: DockBoundsDip) {
        let changed = self.last_reported_bounds.is_none_or(|prev| {
            (prev.x - bounds.x).abs() > 0.01
                || (prev.y - bounds.y).abs() > 0.01
                || (prev.width - bounds.width).abs() > 0.01
                || (prev.height - bounds.height).abs() > 0.01
                || (prev.radius - bounds.radius).abs() > 0.05
        });
        if changed {
            self.last_reported_bounds = Some(bounds);
            if let Some(cb) = &self.callbacks.on_bounds_changed {
                cb(bounds);
            }
        }
    }
}

fn eval_slot_bounce_y(
    slot: &DockMotionSlot,
    clock_now: f64,
    reduce_motion: bool,
    eff: f32,
    rest_icon_top: f32,
    hide_y: f32,
    screen_bottom: f32,
) -> (f32, bool) {
    if reduce_motion || slot.leaving {
        return (0.0, false);
    }
    let Some(b) = slot.bounce_phase else {
        return (0.0, false);
    };
    let current_icon_top = rest_icon_top + hide_y;
    let hidden_slide_active = hide_y > 1.0;
    let hidden_peek = b.peek_above_hidden_dock && hidden_slide_active;
    let Some(start) = b.started_at else {
        if hidden_peek {
            let edge_align = (screen_bottom + 2.0 - current_icon_top).min(0.0);
            return (edge_align - 8.0, true);
        }
        return (-3.0, false);
    };
    let elapsed = (clock_now - start).max(0.0);
    if elapsed >= b.total_duration {
        return (0.0, false);
    }
    let envelope = if b.decay && b.total_duration.is_finite() {
        let phase = (elapsed / b.total_duration).clamp(0.0, 1.0) as f32;
        (1.0 - phase).powf(1.25)
    } else {
        1.0
    };
    let period = b.hop_period_secs.max(0.1);
    let active_hop = b.active_hop_secs.clamp(0.05, period);
    let in_cycle = elapsed % period;
    if in_cycle >= active_hop {
        return (0.0, false);
    }
    let u = (in_cycle / active_hop) as f32;
    let hop = if b.sine_wave {
        (std::f32::consts::PI * u).sin()
    } else {
        4.0 * u * (1.0 - u)
    };
    if hidden_peek && hop > 0.005 {
        let edge_align = (screen_bottom + 2.0 - current_icon_top).min(0.0);
        let peek_arch = (eff + DOCK_ATTENTION_BOUNCE_PEAK_DIP) * hop;
        (edge_align - peek_arch, true)
    } else {
        (-b.peak_dip * envelope * hop, false)
    }
}
