use crate::dock::{
    DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP, DOCK_DRAG_OUT_ALPHA,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_DRAG_THRESHOLD_DIP, DOCK_SHADOW_MARGIN_DIP,
    DOCK_TOOLTIP_ARROW_CLEARANCE_DIP, DOCK_TOOLTIP_GAP_DIP, DOCK_TOOLTIP_HEIGHT_DIP,
    DockAxisSegment, DockAxisSegmentKind, DockFisheyeParams, dock_tooltip_capsule_width_dip,
    solve_dock_fisheye_frame,
};
use crate::motion::{REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_ENTER, SPRING_DOCK_EXIT};
use crate::motion_config::{BouncePolicy, should_trigger_informational_bounce};

use super::dock::{
    BounceState, DOCK_BACKGROUND_RESIDENT_DOT_ALPHA, DOCK_HOVER_SWITCH_HYSTERESIS_DIP,
    DockBoundsDip, DockDragOutcome, DockDragPhase, DockFrameTickResult, DockItemState,
    DockMotionSlot, DockSlotLayout, DockState,
};

impl DockState {
    /// Returns whether a pinned Dock drag gesture is currently active (`> 8.0 DIP` threshold crossed).
    #[inline]
    pub fn is_dragging(&self) -> bool {
        matches!(self.drag.phase, DockDragPhase::Active { .. })
    }

    /// Returns whether a pinned Dock drag gesture is either pending threshold or actively dragging.
    #[inline]
    pub fn is_drag_pending_or_active(&self) -> bool {
        !matches!(self.drag.phase, DockDragPhase::Idle)
    }

    /// Returns whether an active pinned Dock drag is currently above the `60.0 DIP` drag-out unpin threshold.
    #[inline]
    pub fn is_drag_pending_unpin(&self) -> bool {
        matches!(
            self.drag.phase,
            DockDragPhase::Active {
                pending_unpin: true,
                ..
            }
        )
    }

    /// Returns the visual slot index currently being dragged, if an active drag is in progress.
    #[inline]
    pub fn active_drag_slot_index(&self) -> Option<usize> {
        match self.drag.phase {
            DockDragPhase::Active { current_index, .. } => Some(current_index),
            _ => None,
        }
    }

    /// Consumes the post-drag click suppression flag (returning `true` once right after an active
    /// drag completes so pointer-up does not activate or launch the dragged app).
    pub fn take_suppressed_click(&mut self) -> bool {
        if self.drag.suppress_next_click {
            self.drag.suppress_next_click = false;
            self.drag.suppressed_app_id = None;
            true
        } else {
            false
        }
    }

    /// Computes elevated top-layer overlay geometry `(slot_index, x_dip, y_dip, alpha, pending_unpin)`
    /// for the currently dragged pinned icon, or `None` when not actively dragging.
    pub fn drag_overlay_geometry(&self) -> Option<(usize, f32, f32, f32, bool)> {
        let DockDragPhase::Active {
            current_index,
            press_y_dip,
            pointer_x_dip,
            pointer_y_dip,
            grab_offset_x_dip,
            pending_unpin,
            ..
        } = self.drag.phase
        else {
            return None;
        };
        if current_index >= self.items.len() {
            return None;
        }
        let rest = self.current_resting_bounds();
        let metrics = self.scale_metrics();
        let eff = metrics.effective_icon_dip;
        let min_cx = eff * 0.5 + 8.0;
        let max_cx = (self.window_size.0 - eff * 0.5 - 8.0).max(min_cx);
        let center_x = (pointer_x_dip - grab_offset_x_dip).clamp(min_cx, max_cx);
        let overlay_x = center_x - eff * 0.5;

        let resting_icon_top = rest.y + metrics.pad_top_dip + self.hide_spring_y.pos;
        let lift_base = if self.reduce_motion { 0.0 } else { 4.0 };
        let dy_up = (pointer_y_dip - press_y_dip).min(0.0);
        // Clamp top Y >= 16.0 DIP so dragged icon + shadow stay inside the 132 DIP canvas with
        // Alpha == 0 along the outermost top 1px border (guarding `min <= max` for tiny windows).
        let overlay_y =
            (resting_icon_top - lift_base + dy_up).clamp(16.0, resting_icon_top.max(16.0));
        let alpha = if pending_unpin {
            DOCK_DRAG_OUT_ALPHA
        } else {
            1.0
        };
        Some((current_index, overlay_x, overlay_y, alpha, pending_unpin))
    }

    /// Records a primary pointer press at `(window_x_dip, window_y_dip)` as a drag candidate when
    /// it lands on a live app slot (pinned: reorder / drag-out; running or recent: drag-to-pin).
    /// Returns `true` if a candidate was recorded.
    pub fn on_pointer_down_drag(&mut self, window_x_dip: f32, window_y_dip: f32) -> bool {
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        let Some(slot_index) = self.hit_test_slot_dip(window_x_dip, window_y_dip) else {
            self.drag.phase = DockDragPhase::Idle;
            return false;
        };
        self.begin_pinned_press(slot_index, window_x_dip, window_y_dip)
    }

    /// Records a primary pointer press on an already hit-tested `slot_index` as a drag candidate
    /// (`Idle -> Pending`). Pinned apps start a reorder/drag-out gesture; running or recent
    /// (unpinned) apps start a drag-to-pin gesture. Returns `true` only for a live app slot.
    pub fn begin_pinned_press(
        &mut self,
        slot_index: usize,
        window_x_dip: f32,
        window_y_dip: f32,
    ) -> bool {
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        if slot_index < self.items.len() && !self.is_slot_leaving(slot_index) {
            let from_unpinned = !self.items[slot_index].is_pinned;
            let origin_index = if from_unpinned {
                self.live_unpinned_rank(slot_index)
            } else {
                self.live_pinned_rank(slot_index)
            };
            self.drag.phase = DockDragPhase::Pending {
                origin_index,
                app_id: self.items[slot_index].app_id.clone(),
                press_x_dip: window_x_dip,
                press_y_dip: window_y_dip,
                from_unpinned,
            };
            true
        } else {
            self.drag.phase = DockDragPhase::Idle;
            false
        }
    }

    /// Advances the drag FSM on pointer motion `(window_x_dip, window_y_dip)`:
    /// - Enters `Active` once `|dx| > 8.0 || |dy| > 8.0`, suppressing tooltips and invoking
    ///   `on_drag_capture_changed(true)`.
    /// - Pinned drags reorder strictly within the live pinned slot range (`0..pinned_count`) upon
    ///   crossing neighbor resting midpoints and track upward drag-out pending removal
    ///   (`pointer_y_dip < resting_pill.y - 60.0 DIP`).
    /// - Running/recent drags preview the icon inside the pinned zone once the pointer crosses the
    ///   pinned divider (siblings glide apart), then reorder like a pinned icon; moving back right
    ///   past the pinned zone returns it to its original running/recent slot.
    ///
    /// Returns `true` when drag mode is `Active` (consuming normal hover/fisheye/long-press).
    #[allow(clippy::too_many_lines)]
    pub fn on_pointer_move_drag(&mut self, window_x_dip: f32, window_y_dip: f32) -> bool {
        let mut entered_active = false;
        if let DockDragPhase::Pending {
            origin_index: _,
            ref app_id,
            press_x_dip,
            press_y_dip,
            from_unpinned,
        } = self.drag.phase
        {
            let dx = (window_x_dip - press_x_dip).abs();
            let dy = (window_y_dip - press_y_dip).abs();
            if dx <= DOCK_DRAG_THRESHOLD_DIP && dy <= DOCK_DRAG_THRESHOLD_DIP {
                return false;
            }
            let app_id = app_id.clone();
            let Some(cur_idx) = self.find_live_app_index(&app_id) else {
                self.drag.phase = DockDragPhase::Idle;
                return false;
            };
            if self.items[cur_idx].is_pinned == from_unpinned {
                self.drag.phase = DockDragPhase::Idle;
                return false;
            }
            let rest = self.current_resting_bounds();
            let layout = self.compute_slot_layout();
            let slot_cx = rest.x + layout.centers.get(cur_idx).copied().unwrap_or(0.0);
            let half_icon = layout.metrics.effective_icon_dip * 0.5;
            let grab_offset_x_dip = (press_x_dip - slot_cx).clamp(-half_icon, half_icon);
            let pending_unpin =
                !from_unpinned && window_y_dip < rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP;

            let origin_index = if from_unpinned {
                self.live_unpinned_rank(cur_idx)
            } else {
                self.live_pinned_rank(cur_idx)
            };
            self.drag.phase = DockDragPhase::Active {
                origin_index,
                current_index: cur_idx,
                app_id,
                press_x_dip,
                press_y_dip,
                pointer_x_dip: window_x_dip,
                pointer_y_dip: window_y_dip,
                grab_offset_x_dip,
                pending_unpin,
                from_unpinned,
                preview_pinned: false,
            };
            self.is_hovering = false;
            self.active_cursor_x = None;
            self.active_u_c = None;
            self.hovered_index = None;
            self.tooltip_visible = false;
            self.tooltip_opacity.snap(0.0);
            self.current_tooltip_rect = None;
            self.current_tooltip_cx = None;
            self.pointer_x_in_pill = None;
            if self.reduce_motion {
                self.envelope_spring.snap(0.0);
                self.last_u_c = None;
                self.last_pointer_x_in_pill = None;
            } else {
                self.envelope_spring.retarget(0.0);
            }
            entered_active = true;
        }

        if entered_active && let Some(cb) = &self.callbacks.on_drag_capture_changed {
            cb(true);
        }

        let DockDragPhase::Active {
            mut current_index,
            origin_index,
            from_unpinned,
            mut preview_pinned,
            ..
        } = self.drag.phase
        else {
            return false;
        };

        let pending_unpin = !from_unpinned
            && window_y_dip < self.current_resting_bounds().y - DOCK_DRAG_OUT_THRESHOLD_DIP;

        if from_unpinned {
            let in_pinned_zone = self
                .pinned_zone_right_boundary_x()
                .is_some_and(|boundary_x| window_x_dip < boundary_x);
            if in_pinned_zone && !preview_pinned {
                current_index = self.preview_unpinned_drag_as_pinned(current_index, window_x_dip);
                preview_pinned = true;
            } else if !in_pinned_zone && preview_pinned {
                current_index = self.restore_unpinned_drag_slot(current_index, origin_index);
                preview_pinned = false;
            }
        }

        // Collect all live pinned indices strictly within the pinned zone (never crossing into
        // unpinned running apps, the divider, or the Recycle Bin).
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let pinned_indices: Vec<usize> = if !from_unpinned || preview_pinned {
            (0..self.items.len())
                .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
                .collect()
        } else {
            Vec::new()
        };

        if let Some(mut pos) = pinned_indices.iter().position(|&i| i == current_index) {
            // Crossing right neighbor midpoints
            while pos + 1 < pinned_indices.len() {
                let next_idx = pinned_indices[pos + 1];
                let next_cx = rest.x + layout.centers.get(next_idx).copied().unwrap_or(0.0);
                let cur_cx = rest.x + layout.centers.get(current_index).copied().unwrap_or(0.0);
                if window_x_dip > next_cx {
                    self.items.swap(current_index, next_idx);
                    self.slots.swap(current_index, next_idx);
                    if self.reduce_motion {
                        self.slots[current_index].drag_shift_x = 0.0;
                    } else {
                        self.slots[current_index].drag_shift_x += next_cx - cur_cx;
                    }
                    current_index = next_idx;
                    pos += 1;
                } else {
                    break;
                }
            }
            // Crossing left neighbor midpoints
            while pos > 0 {
                let prev_idx = pinned_indices[pos - 1];
                let prev_cx = rest.x + layout.centers.get(prev_idx).copied().unwrap_or(0.0);
                let cur_cx = rest.x + layout.centers.get(current_index).copied().unwrap_or(0.0);
                if window_x_dip < prev_cx {
                    self.items.swap(current_index, prev_idx);
                    self.slots.swap(current_index, prev_idx);
                    if self.reduce_motion {
                        self.slots[current_index].drag_shift_x = 0.0;
                    } else {
                        self.slots[current_index].drag_shift_x += prev_cx - cur_cx;
                    }
                    current_index = prev_idx;
                    pos -= 1;
                } else {
                    break;
                }
            }
        }

        if let DockDragPhase::Active {
            current_index: ref mut slot_cur,
            pointer_x_dip: ref mut px,
            pointer_y_dip: ref mut py,
            pending_unpin: ref mut unpin_flag,
            preview_pinned: ref mut preview_flag,
            ..
        } = self.drag.phase
        {
            *slot_cur = current_index;
            *px = window_x_dip;
            *py = window_y_dip;
            *unpin_flag = pending_unpin;
            *preview_flag = preview_pinned;
        }

        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
        true
    }

    pub(super) fn live_pinned_rank(&self, visual_index: usize) -> usize {
        (0..visual_index.min(self.items.len()))
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .count()
    }

    /// Rank of `visual_index` among live (non-leaving) running/recent (unpinned) app slots.
    pub(super) fn live_unpinned_rank(&self, visual_index: usize) -> usize {
        (0..visual_index.min(self.items.len()))
            .filter(|&i| !self.items[i].is_pinned && !self.is_slot_leaving(i))
            .count()
    }

    /// Resting window-DIP X of the right edge of the pinned zone, used as the drop boundary for
    /// running/recent drags: the pinned divider when unpinned apps follow, else the trailing
    /// divider before Downloads/Trash. With no live pinned app it is the first app's center.
    fn pinned_zone_right_boundary_x(&self) -> Option<f32> {
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let eff = layout.metrics.effective_icon_dip;
        let app_count = self.items.len();
        let center = |i: usize| rest.x + layout.centers.get(i).copied().unwrap_or(0.0);
        let left_edge = |i: usize| center(i) - 0.5 * eff * self.slot_presence(i);
        let right_edge = |i: usize| center(i) + 0.5 * eff * self.slot_presence(i);
        let live = |i: usize| !self.is_slot_leaving(i);
        let last_pinned = (0..app_count)
            .rev()
            .find(|&i| live(i) && self.items[i].is_pinned);
        let first_unpinned = (0..app_count).find(|&i| live(i) && !self.items[i].is_pinned);
        match (last_pinned, first_unpinned) {
            (Some(lp), Some(fu)) => Some(0.5 * (right_edge(lp) + left_edge(fu))),
            (Some(lp), None) => Some(0.5 * (right_edge(lp) + left_edge(app_count))),
            (None, Some(fu)) => Some(center(fu)),
            (None, None) => None,
        }
    }

    /// Moves the dragged running/recent item at `current_index` into the pinned zone at the slot
    /// nearest `window_x_dip`, previewing it as pinned. Returns its new visual index.
    fn preview_unpinned_drag_as_pinned(&mut self, current_index: usize, window_x_dip: f32) -> usize {
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let live_pinned: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .collect();
        let rank = live_pinned
            .iter()
            .filter(|&&i| rest.x + layout.centers.get(i).copied().unwrap_or(0.0) < window_x_dip)
            .count();
        let target = live_pinned
            .get(rank)
            .copied()
            .or_else(|| live_pinned.last().map(|&i| i + 1))
            .unwrap_or(0);
        let target_after_removal = if target > current_index { target - 1 } else { target };
        self.move_item_preserving_visuals(
            current_index,
            |_| target_after_removal,
            |item, slot| {
                item.is_pinned = true;
                slot.was_pinned = true;
            },
        )
    }

    /// Returns a previewed running/recent drag item at `current_index` to its original live
    /// unpinned rank `unpinned_rank` (clamped). Returns its new visual index.
    fn restore_unpinned_drag_slot(&mut self, current_index: usize, unpinned_rank: usize) -> usize {
        self.move_item_preserving_visuals(
            current_index,
            |state| {
                let live = |i: usize| !state.is_slot_leaving(i);
                let unpinned: Vec<usize> = (0..state.items.len())
                    .filter(|&i| live(i) && !state.items[i].is_pinned)
                    .collect();
                unpinned
                    .get(unpinned_rank)
                    .copied()
                    .or_else(|| unpinned.last().map(|&i| i + 1))
                    .or_else(|| {
                        (0..state.items.len())
                            .rev()
                            .find(|&i| live(i) && state.items[i].is_pinned)
                            .map(|i| i + 1)
                    })
                    .unwrap_or(0)
            },
            |item, slot| {
                item.is_pinned = false;
                slot.was_pinned = false;
            },
        )
    }

    /// Moves app item `from` (items + motion slots in lockstep) to the index returned by
    /// `target` (evaluated after removal), applying `mutate` to the moved pair. Every other slot
    /// keeps its on-screen X through `drag_shift_x`, so siblings, dividers' neighbors, and the
    /// trailing utilities glide into their new resting places instead of jumping (snapped under
    /// Reduce Motion). Returns the moved item's new visual index.
    fn move_item_preserving_visuals(
        &mut self,
        from: usize,
        target: impl FnOnce(&Self) -> usize,
        mutate: impl FnOnce(&mut DockItemState, &mut DockMotionSlot),
    ) -> usize {
        if from >= self.items.len() || from >= self.slots.len() {
            return from;
        }
        let _ = self.refresh_live_transforms();
        let old_cx: Vec<f32> = self.slots.iter().map(|slot| slot.last_cx).collect();
        let mut item = self.items.remove(from);
        let mut slot = self.slots.remove(from);
        mutate(&mut item, &mut slot);
        slot.drag_shift_x = 0.0;
        let to = target(self).min(self.items.len());
        self.items.insert(to, item);
        self.slots.insert(to, slot);
        let _ = self.refresh_live_transforms();
        if !self.reduce_motion {
            for (j, slot) in self.slots.iter_mut().enumerate() {
                if j == to {
                    continue;
                }
                let k = if j < to { j } else { j - 1 };
                let old = if k < from { k } else { k + 1 };
                if let Some(&prev_cx) = old_cx.get(old) {
                    slot.drag_shift_x += prev_cx - slot.last_cx;
                }
            }
            let _ = self.refresh_live_transforms();
        }
        to
    }

    /// Restores a dragged pinned item from `current_visual_idx` back to its logical live pinned
    /// rank `target_pin_rank` strictly by swapping along live pinned slots (never crossing over
    /// leaving tombstones or unpinned running apps).
    fn restore_dragged_pinned_slot_to_rank(
        &mut self,
        current_visual_idx: usize,
        target_pin_rank: usize,
    ) {
        let pinned_indices: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .collect();
        let Some(mut cur_pos) = pinned_indices.iter().position(|&i| i == current_visual_idx) else {
            return;
        };
        let target_pos = target_pin_rank.min(pinned_indices.len().saturating_sub(1));
        while cur_pos > target_pos {
            let a = pinned_indices[cur_pos];
            let b = pinned_indices[cur_pos - 1];
            self.items.swap(a, b);
            self.slots.swap(a, b);
            cur_pos -= 1;
        }
        while cur_pos < target_pos {
            let a = pinned_indices[cur_pos];
            let b = pinned_indices[cur_pos + 1];
            self.items.swap(a, b);
            self.slots.swap(a, b);
            cur_pos += 1;
        }
    }

    /// Completes any pending or active Dock drag on pointer-up, releasing pointer capture and
    /// emitting `on_reorder_pin` or `on_unpin_drag_out` atomically once at release.
    pub fn on_pointer_up_drag(&mut self) -> DockDragOutcome {
        let prev_phase = std::mem::replace(&mut self.drag.phase, DockDragPhase::Idle);
        match prev_phase {
            DockDragPhase::Idle | DockDragPhase::Pending { .. } => {
                self.drag.suppress_next_click = false;
                self.drag.suppressed_app_id = None;
                DockDragOutcome::NotDragged
            }
            DockDragPhase::Active {
                origin_index,
                current_index,
                app_id,
                pending_unpin,
                from_unpinned,
                preview_pinned,
                ..
            } => {
                self.drag.suppress_next_click = true;
                self.drag.suppressed_app_id = Some(app_id.clone());
                if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                    cb(false);
                }

                if from_unpinned {
                    return self.finish_unpinned_drag(
                        app_id,
                        origin_index,
                        current_index,
                        preview_pinned,
                    );
                }

                if pending_unpin {
                    // Roll back any temporary horizontal preview swap along live pinned slots so
                    // visual order matches persistent PinStore cleanly until `set_items` reflects
                    // the unpin.
                    self.restore_dragged_pinned_slot_to_rank(current_index, origin_index);
                    for slot in &mut self.slots {
                        slot.drag_shift_x = 0.0;
                    }
                    let _ = self.refresh_live_transforms();
                    self.publish_current_pill_rect();
                    self.sync_animation_active();
                    if let Some(cb) = &self.callbacks.on_unpin_drag_out {
                        cb(&app_id);
                    }
                    DockDragOutcome::Unpinned {
                        app_id,
                        origin_index,
                    }
                } else {
                    if let Some(slot) = self.slots.get_mut(current_index) {
                        slot.drag_shift_x = 0.0;
                    }
                    let _ = self.refresh_live_transforms();
                    self.publish_current_pill_rect();
                    self.sync_animation_active();

                    let from_pin = origin_index;
                    let to_pin = self.live_pinned_rank(current_index);
                    if from_pin != to_pin {
                        if let Some(cb) = &self.callbacks.on_reorder_pin {
                            cb(from_pin, to_pin, &app_id);
                        }
                        DockDragOutcome::Reordered {
                            app_id,
                            from_index: from_pin,
                            to_index: to_pin,
                        }
                    } else {
                        DockDragOutcome::CancelledOrNoOp
                    }
                }
            }
        }
    }

    /// Releases a running/recent drag: inside the pinned zone it stays previewed as pinned and
    /// reports `on_pin_drag_in(app_id, live_pinned_rank)` so `shell-app` persists it at that slot;
    /// anywhere else (or with no pin handler wired) it settles back into its original slot.
    fn finish_unpinned_drag(
        &mut self,
        app_id: String,
        unpinned_rank: usize,
        current_index: usize,
        preview_pinned: bool,
    ) -> DockDragOutcome {
        let pin_cb = self.callbacks.on_pin_drag_in.clone();
        let mut settled_index = current_index;
        if preview_pinned && pin_cb.is_none() {
            settled_index = self.restore_unpinned_drag_slot(current_index, unpinned_rank);
        }
        if let Some(slot) = self.slots.get_mut(settled_index) {
            slot.drag_shift_x = 0.0;
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();

        match pin_cb {
            Some(cb) if preview_pinned => {
                let to_index = self.live_pinned_rank(settled_index);
                cb(&app_id, to_index);
                DockDragOutcome::Pinned { app_id, to_index }
            }
            _ => DockDragOutcome::CancelledOrNoOp,
        }
    }

    /// Cancels any pending or active Dock drag (e.g. on `WM_CAPTURECHANGED`, `WM_CANCELMODE`,
    /// `Escape`, or fullscreen hide), restoring the pre-drag slot order with zero persistence writes.
    pub fn cancel_drag(&mut self) {
        let prev_phase = std::mem::replace(&mut self.drag.phase, DockDragPhase::Idle);
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        if let DockDragPhase::Active {
            origin_index,
            current_index,
            from_unpinned,
            preview_pinned,
            ..
        } = prev_phase
        {
            if !from_unpinned {
                self.restore_dragged_pinned_slot_to_rank(current_index, origin_index);
            } else if preview_pinned {
                self.restore_unpinned_drag_slot(current_index, origin_index);
            }
            for slot in &mut self.slots {
                slot.drag_shift_x = 0.0;
            }
            if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                cb(false);
            }
            let _ = self.refresh_live_transforms();
            self.publish_current_pill_rect();
            self.sync_animation_active();
        }
    }

    /// Returns whether `(window_x, window_y)` in Dock-window DIPs lies inside the current Edge
    /// Hysteresis hit region (`resting_pill_rect` when unhovered; `expanded_pill_rect.inflate(16,
    /// top >= 28, 12)` while actively hovering).
    pub fn is_within_hover_envelope(&self, window_x: f32, window_y: f32) -> bool {
        self.current_pill_hit_rect().contains(window_x, window_y)
    }

    /// Starts an analytic continuous launch bounce on item `index` (used when clicking a closed
    /// Dock app), jumping cleanly until `stop_bounce(index)` or the `6.0s` cap. Suppressed when
    /// `reduce_motion` is `true`.
    pub fn trigger_launch_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: 6.0,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 20.0,
                decay: false,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Triggers an informational Dock attention bounce (`official.dock_bounce_informational_ms`,
    /// default `1000ms`), skipping if `is_foreground_app` or `reduce_motion` is true.
    pub fn trigger_informational_bounce(&mut self, index: usize, is_foreground_app: bool) {
        if self.reduce_motion
            || self.is_slot_leaving(index)
            || !should_trigger_informational_bounce(is_foreground_app)
        {
            return;
        }
        self.sync_slot_count();
        let dur_secs =
            f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0;
        let hop_period = (dur_secs * 0.5).max(0.25);
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: hop_period,
                active_hop_secs: hop_period,
                peak_dip: 18.0,
                decay: true,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Triggers a critical Dock attention bounce according to `official.dock_bounce_critical`.
    pub fn trigger_critical_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        let dur_secs = match self.motion_config.official.dock_bounce_critical {
            BouncePolicy::None => return,
            BouncePolicy::Informational => {
                f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0
            }
            BouncePolicy::ContinuousUntilActivated => f64::INFINITY,
        };
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 18.0,
                decay: dur_secs.is_finite(),
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Starts a 5-hop macOS-style attention bounce (`580 ms` gravity-sine hop + `550 ms` pause,
    /// 5 hops -> finishes cleanly with 0 idle wakeups). When Dock is hidden off-screen, ONLY this
    /// single icon hops above the bottom screen edge while the pill and running dot remain hidden.
    ///
    /// Suppressed (returns `false`) when `reduce_motion` is enabled, when `index` is out of range
    /// or leaving, or when the target app is already active foreground (`items[index].is_active`).
    pub fn start_attention_bounce(&mut self, index: usize) -> bool {
        if self.reduce_motion
            || index >= self.items.len()
            || self.is_slot_leaving(index)
            || self.items[index].is_active
        {
            return false;
        }
        self.sync_slot_count();
        let active_hop_secs =
            (f64::from(self.motion_config.measured.dock_attention_hop_ms) / 1000.0).clamp(0.25, 1.0);
        let cycle_secs = active_hop_secs + 0.55;
        let total_duration =
            f64::from(DOCK_ATTENTION_BOUNCE_HOPS.saturating_sub(1)) * cycle_secs + active_hop_secs;
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration,
                hop_period_secs: cycle_secs,
                active_hop_secs,
                peak_dip: DOCK_ATTENTION_BOUNCE_PEAK_DIP,
                decay: false,
                sine_wave: true,
                peek_above_hidden_dock: true,
            });
            let _ = self.refresh_live_transforms();
            self.sync_animation_active();
            true
        } else {
            false
        }
    }

    /// Convenience wrapper resolving `app_id` among live Dock slots and invoking
    /// [`start_attention_bounce`](Self::start_attention_bounce).
    pub fn start_attention_bounce_for_app(&mut self, app_id: &str) -> bool {
        let Some(idx) = self.find_live_app_index(app_id) else {
            return false;
        };
        self.start_attention_bounce(idx)
    }

    /// Cleanly finishes an active bounce on slot `index` at the end of its current hop (without
    /// snapping mid-air) or stops immediately if currently in the rest pause between hops.
    pub fn finish_bounce_after_current_hop(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index)
            && let Some(b) = slot.bounce_phase
        {
            slot.bounce_phase = trim_bounce_to_end_of_current_hop(b, self.clock_now);
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Convenience wrapper finishing any active bounce for `app_id` at the end of its current hop.
    pub fn finish_bounce_after_current_hop_for_app(&mut self, app_id: &str) {
        if let Some(idx) = self.find_live_app_index(app_id) {
            self.finish_bounce_after_current_hop(idx);
        }
    }

    /// Stops any active bounce animation on slot `index` (e.g., when a critical-alert app activates).
    pub fn stop_bounce(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = None;
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Returns whether any item currently has an active launch bounce animation.
    pub fn has_active_bounce(&self) -> bool {
        self.slots.iter().any(|s| s.bounce_phase.is_some())
    }

    /// Returns whether the Dock fisheye envelope, hide slide, or reduce-motion fade is still animating.
    pub fn is_pill_animating(&self) -> bool {
        !self.envelope_spring.settled
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
    }

    /// Returns whether any Dock animation (fisheye envelope, auto-hide y slide/fade, launch bounce,
    /// slot `presence` entrance/exit, or sibling drag slide) is currently active.
    pub fn is_animating(&self) -> bool {
        !self.envelope_spring.settled
            || (self.envelope_spring.pos - self.envelope_spring.target).abs() > 0.001
            || self.envelope_spring.vel.abs() > 0.001
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
            || self.has_active_bounce()
            || self.has_active_presence_transitions()
            || self.has_active_drag_slide()
    }

    /// Immediately clears Dock hover & tooltip when the cursor exits the Dock surface, retargeting
    /// `envelope_spring` to `0.0` (critically damped `0.15s, zeta = 1.00`) while freezing `last_u_c`
    /// until `E` settles to `0.0` so the horizontal anchor never whips during retraction.
    /// Does not cancel an active captured drag.
    pub fn on_pointer_leave(&mut self) {
        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.pointer_x_in_pill = None;
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        } else if self.last_u_c.is_some()
            || !self.envelope_spring.settled
            || self.envelope_spring.pos > 0.0
        {
            self.envelope_spring.retarget(0.0);
            if self.envelope_spring.settled {
                self.last_u_c = None;
                self.last_pointer_x_in_pill = None;
            }
        } else {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Evaluates the 2D Edge Hysteresis state machine against a client-space DIP cursor sample:
    /// - When `!is_hovering`: activates hover strictly when `(x, y)` enters `resting_pill_rect`.
    /// - When `is_hovering`: remains active across `expanded_pill_rect.inflate(16, top >= 28, 12)`.
    ///
    /// Updates `u_c = (cursor_x - rest_left).clamp(0.0, L)` with zero spring lag, computes the
    /// exact continuous integral fisheye frame and `0ms` hard-snapped tooltip, and publishes all
    /// `Live` handles with zero view rebuilds. Returns `self.is_hovering`.
    pub fn update_hover_pointer_dip(&mut self, cursor_client_dip: Option<(f32, f32)>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        match cursor_client_dip {
            Some((wx, wy)) if wx.is_finite() && wy.is_finite() => {
                let hit_rect = self.current_pill_hit_rect();
                if hit_rect.contains(wx, wy) {
                    self.apply_active_hover_x(wx);
                    true
                } else {
                    if self.is_hovering || self.tooltip_visible {
                        self.on_pointer_leave();
                    }
                    false
                }
            }
            _ => {
                if self.is_hovering || self.tooltip_visible {
                    self.on_pointer_leave();
                }
                false
            }
        }
    }

    fn apply_active_hover_x(&mut self, wx: f32) {
        let layout = self.compute_slot_layout();
        let (segments, total_l) = self.build_axis_segments(&layout);
        let _ = segments;
        let rest_left = self.window_size.0 * 0.5 - total_l * 0.5;
        let u_c = (wx - rest_left).clamp(0.0, total_l.max(0.0));
        let bounds = self.current_resting_bounds();
        let local_x = (wx - bounds.x).clamp(0.0, bounds.width.max(0.0));

        self.is_hovering = true;
        self.active_cursor_x = Some(wx);
        self.active_u_c = Some(u_c);
        self.last_u_c = Some(u_c);
        self.pointer_x_in_pill = Some(local_x);
        self.last_pointer_x_in_pill = Some(local_x);

        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
        } else {
            self.envelope_spring.retarget(1.0);
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Single-pass VSync frame intake for live Win32 mode:
    /// 1. Evaluates 2D Edge Hysteresis against `cursor_client_dip` (fresh `GetCursorPos + ScreenToClient`).
    /// 2. Steps critically damped fisheye envelope (`enter 0.13s / exit 0.15s, zeta = 1.00`), hide
    ///    slide, presence, drag-slide, and bounce springs by `dt_secs`.
    /// 3. Refreshes all pure `f32` `Live` handles + same-frame `0ms` hard-snapped `LiveText` tooltip
    ///    and returns updated `pill_bounds` (for post-Present `HostBackdrop`) & `hit_rect` (for `WM_NCHITTEST`).
    pub fn sample_cursor_for_frame(
        &mut self,
        cursor_client_dip: Option<(f32, f32)>,
        dt_secs: f32,
        now_secs: f64,
    ) -> DockFrameTickResult {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let _ = self.update_hover_pointer_dip(cursor_client_dip);
        let (still_animating, needs_rebuild) = self.step_animations_detailed(dt, now_secs);
        DockFrameTickResult {
            still_animating,
            needs_rebuild,
            is_hovering: self.is_hovering,
            pill_bounds: self.current_animated_bounds(),
            hit_rect: self.current_pill_hit_rect(),
        }
    }

    /// Advances Dock springs, presence transitions, sibling drag slides, and launch bounces by
    /// `dt_secs`, updates `pill_rect` and `hide_offset_y`, invokes `on_bounds_changed` (including
    /// on the final settled frame), and fires `on_animation_active` on `true <-> false` edges.
    pub fn step_animations(&mut self, dt_secs: f32) -> bool {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let next_now = self.clock_now + f64::from(dt);
        self.step_animations_at(dt, next_now)
    }

    pub(crate) fn step_animations_at(&mut self, dt: f32, now: f64) -> bool {
        self.step_animations_detailed(dt, now).0
    }

    pub(super) fn prune_leaving_slots_immediately(&mut self) -> bool {
        let mut pruned = false;
        let mut idx = 0usize;
        while idx < self.items.len() {
            let should_prune = self
                .slots
                .get(idx)
                .is_some_and(|slot| slot.leaving && (self.reduce_motion || slot.presence < 0.02));
            if should_prune {
                self.items.remove(idx);
                self.slots.remove(idx);
                pruned = true;
                if let Some(h) = self.hovered_index {
                    if h == idx {
                        self.hovered_index = None;
                    } else if h > idx {
                        self.hovered_index = Some(h - 1);
                    }
                }
                if let Some(d) = self.drag_drop_hover_index {
                    if d == idx {
                        self.drag_drop_hover_index = None;
                    } else if d > idx {
                        self.drag_drop_hover_index = Some(d - 1);
                    }
                }
                if let DockDragPhase::Active {
                    ref mut current_index,
                    ..
                } = self.drag.phase
                {
                    if *current_index > idx {
                        *current_index -= 1;
                    } else if *current_index == idx {
                        self.drag.phase = DockDragPhase::Idle;
                        if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                            cb(false);
                        }
                    }
                }
            } else {
                idx += 1;
            }
        }
        pruned
    }

    /// Steps all animations and returns `(still_animating, needs_view_rebuild)`.
    pub(crate) fn step_animations_detailed(&mut self, dt: f32, now: f64) -> (bool, bool) {
        self.clock_now = now;
        self.sync_slot_count();

        let mut presence_changed = false;
        let app_count = self.items.len();
        let presence_factor = if dt > 0.0 {
            1.0 - (-dt * 9.0).exp()
        } else {
            0.0
        };
        for slot in self.slots.iter_mut().take(app_count) {
            let target = if slot.leaving { 0.0 } else { 1.0 };
            if self.reduce_motion {
                if slot.leaving {
                    slot.presence = 0.0;
                    presence_changed = true;
                } else if (slot.presence - 1.0).abs() > 0.0 {
                    slot.presence = 1.0;
                    presence_changed = true;
                }
            } else if slot.leaving || (slot.presence - target).abs() > 0.0 {
                let next = slot.presence + (target - slot.presence) * presence_factor;
                if slot.leaving && next < 0.02 {
                    slot.presence = 0.0;
                } else if (next - target).abs() <= 0.002 {
                    slot.presence = target;
                } else {
                    slot.presence = next.clamp(0.0, 1.0);
                }
                presence_changed = true;
            }
        }
        let prev_pinned_vis = self.last_divider_pinned_weight > 0.001;
        let prev_trailing_vis = self.last_divider_trailing_weight > 0.001;
        let pruned = self.prune_leaving_slots_immediately();

        let mut drag_slide_changed = false;
        let slide_factor = if dt > 0.0 {
            1.0 - (-dt * 18.0).exp()
        } else {
            0.0
        };
        for slot in &mut self.slots {
            if slot.drag_shift_x.abs() > 0.0 {
                if self.reduce_motion {
                    slot.drag_shift_x = 0.0;
                } else {
                    slot.drag_shift_x *= 1.0 - slide_factor;
                    if slot.drag_shift_x.abs() <= 0.15 {
                        slot.drag_shift_x = 0.0;
                    }
                }
                drag_slide_changed = true;
            }
        }

        let mut bounce_changed = false;
        for slot in &mut self.slots {
            if let Some(mut b) = slot.bounce_phase {
                bounce_changed = true;
                if self.reduce_motion {
                    slot.bounce_phase = None;
                } else {
                    let start = *b.started_at.get_or_insert(now);
                    if now - start >= b.total_duration {
                        slot.bounce_phase = None;
                    } else {
                        slot.bounce_phase = Some(b);
                    }
                }
            }
        }

        let envelope_spring_curve = if self.envelope_spring.target >= 0.5 {
            self.motion_config.dock_fisheye_enter_spring()
        } else {
            self.motion_config.dock_fisheye_exit_spring()
        };
        let moved_env = self
            .envelope_spring
            .step_with_motion(envelope_spring_curve, dt, self.reduce_motion);
        self.envelope_spring.pos = self.envelope_spring.pos.clamp(0.0, 1.0);
        let default_hide_spring = if self.auto_hidden {
            SPRING_DOCK_EXIT
        } else {
            SPRING_DOCK_ENTER
        };
        let hide_spring = self.hide_spring_override.unwrap_or(default_hide_spring);
        let moved_y = if self.reduce_motion {
            false
        } else {
            self.hide_spring_y.step(hide_spring, dt)
        };
        let moved_hide_fade = if self.reduce_motion && !self.hide_fade_spring.settled {
            let fade_secs =
                (f32::from(self.motion_config.effective_reduce_motion_fade_ms() as u16) / 1000.0)
                    .clamp(0.01, REDUCE_MOTION_MAX_FADE_MS as f32 / 1000.0);
            let moved = self
                .hide_fade_spring
                .step(rune::Spring::new(fade_secs, 0.0), dt);
            if self.hide_fade_spring.settled && self.auto_hidden {
                self.hide_spring_y.snap(self.auto_hide_hidden_offset_y());
            }
            moved
        } else {
            false
        };
        if self.hide_spring_y.settled {
            self.hide_spring_override = None;
        }
        if self.envelope_spring.settled
            && self.envelope_spring.target == 0.0
            && !self.is_hovering
        {
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }

        if moved_env
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let _ = self.refresh_live_transforms();
        }
        let divider_vis_changed = (self.last_divider_pinned_weight > 0.001) != prev_pinned_vis
            || (self.last_divider_trailing_weight > 0.001) != prev_trailing_vis;
        let needs_rebuild = pruned || divider_vis_changed;

        if moved_env
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let current = self.current_animated_bounds();
            self.pill_rect
                .set([current.x, current.y, current.width, current.height]);
            self.hide_offset_y.set([0.0, self.hide_spring_y.pos]);
            let force_settled_report = (moved_env && self.envelope_spring.settled)
                || (moved_y && self.hide_spring_y.settled)
                || (moved_hide_fade && self.hide_fade_spring.settled)
                || ((presence_changed || pruned) && !self.has_active_presence_transitions());
            if force_settled_report {
                self.notify_bounds_exact(current);
            } else {
                self.notify_bounds_if_changed(current);
            }
        }

        self.sync_animation_active();
        (self.is_animating(), needs_rebuild)
    }

    pub(crate) fn sync_animation_active(&mut self) {
        let active = self.is_animating();
        if active != self.last_animation_active {
            self.last_animation_active = active;
            if let Some(cb) = &self.callbacks.on_animation_active {
                cb(active);
            }
        }
    }

    /// Updates pointer hover X (in Dock-window DIPs) and drives the continuous integral fisheye
    /// envelope, per-icon subpixel bounds, divider tracking, pill rect, and `0ms` hard-snapped
    /// `LiveText` tooltip (never requires a view rebuild). Suppressed while dragging.
    pub fn set_hover_window_x(&mut self, window_x_dip: Option<f32>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && window_x_dip.is_some() {
            return false;
        }
        match window_x_dip {
            Some(wx) if wx.is_finite() => {
                self.apply_active_hover_x(wx);
                false
            }
            _ => {
                self.on_pointer_leave();
                false
            }
        }
    }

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
    #[allow(clippy::too_many_lines)]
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

        let eff = metrics.effective_icon_dip;
        let rest_icon_top = bounds.y + metrics.pad_top_dip;
        let current_icon_top = rest_icon_top + hide_y;
        let icon_bottom_y = rest_icon_top + eff;
        let screen_bottom = self.window_size.1;
        let hidden_slide_active = hide_y > 1.0;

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
            let Some(slot) = self.slots.get_mut(i) else {
                continue;
            };
            let mut single_icon_hidden_peek = false;
            let bounce_y = if self.reduce_motion || slot.leaving {
                0.0
            } else {
                slot.bounce_phase.map_or(0.0, |b| {
                    let hidden_peek = b.peek_above_hidden_dock && hidden_slide_active;
                    let Some(start) = b.started_at else {
                        if hidden_peek {
                            single_icon_hidden_peek = true;
                            let edge_align = (screen_bottom + 2.0 - current_icon_top).min(0.0);
                            return edge_align - 8.0;
                        }
                        return -3.0;
                    };
                    let elapsed = (self.clock_now - start).max(0.0);
                    if elapsed >= b.total_duration {
                        0.0
                    } else {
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
                            0.0
                        } else {
                            let u = (in_cycle / active_hop) as f32;
                            let hop = if b.sine_wave {
                                (std::f32::consts::PI * u).sin()
                            } else {
                                4.0 * u * (1.0 - u)
                            };
                            if hidden_peek && hop > 0.005 {
                                single_icon_hidden_peek = true;
                                let edge_align =
                                    (screen_bottom + 2.0 - current_icon_top).min(0.0);
                                let peek_arch =
                                    (eff + DOCK_ATTENTION_BOUNCE_PEAK_DIP) * hop;
                                edge_align - peek_arch
                            } else {
                                -b.peak_dip * envelope * hop
                            }
                        }
                    }
                })
            };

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

        // Same-frame `0ms` Hard-Snap Tooltip directly from the just-solved active slot!
        let dl_idx = self.downloads_stack_slot_index();
        let trash_idx = self.recycle_bin_slot_index();
        if self.is_hovering && !self.auto_hidden && !self.is_dragging() {
            let cursor_x = self
                .active_cursor_x
                .unwrap_or(solved.rest_left + solved.u_c);
            let active = solved
                .active_slot_for_cursor_x(cursor_x, self.hovered_index, DOCK_HOVER_SWITCH_HYSTERESIS_DIP)
                .copied();
            if let Some(active_slot) = active {
                let idx = active_slot.slot_index;
                self.hovered_index = Some(idx);
                let maybe_title = if idx < app_count {
                    self.items.get(idx).map(|item| item.title.clone())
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
                } else {
                    self.tooltip_opacity.snap(0.0);
                    self.tooltip_visible = false;
                    self.current_tooltip_rect = None;
                    self.current_tooltip_cx = None;
                }
            } else {
                self.hovered_index = None;
                self.tooltip_opacity.snap(0.0);
                self.tooltip_visible = false;
                self.current_tooltip_rect = None;
                self.current_tooltip_cx = None;
            }
        } else {
            self.tooltip_opacity.snap(0.0);
            self.tooltip_visible = false;
            self.current_tooltip_rect = None;
            self.current_tooltip_cx = None;
        }

        if let Some((_, ox, oy, alpha_ov, _)) = self.drag_overlay_geometry() {
            self.drag_overlay_offset.snap([ox, oy]);
            self.drag_overlay_opacity.snap(alpha_ov);
        }

        false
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

pub(super) fn trim_bounce_to_end_of_current_hop(mut b: BounceState, now: f64) -> Option<BounceState> {
    let start = b.started_at?;
    let elapsed = (now - start).max(0.0);
    if elapsed >= b.total_duration {
        return None;
    }
    let cycle = b.hop_period_secs.max(0.1);
    let active_hop = b.active_hop_secs.clamp(0.05, cycle);
    let hop_idx = (elapsed / cycle).floor();
    let in_cycle = elapsed - hop_idx * cycle;
    if in_cycle >= active_hop {
        return None;
    }
    b.total_duration = b.total_duration.min(hop_idx * cycle + active_hop);
    Some(b)
}

/// Frame poll hook for `DockState` — steps critically damped `SPRING_DOCK_ENVELOPE_ENTER`
/// (`T = 0.13s, zeta = 1.00`) / `SPRING_DOCK_ENVELOPE_EXIT` (`T = 0.15s, zeta = 1.00`),
/// asymmetric hide springs (`SPRING_DOCK_ENTER` / critically damped `SPRING_DOCK_EXIT`),
/// slot `presence` entrance/exit transitions, sibling drag slides, and launch/attention bounces.
/// Stops requesting wakeups cleanly once settled so idle renders emit 0 Present calls.
pub fn dock_poll(s: &mut DockState, now: f64, tx: &mut rune::Tx) -> bool {
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);
    let step_dt = dt;

    let (still_animating, needs_rebuild) = s.step_animations_detailed(step_dt, now);
    if needs_rebuild {
        // Presence & tombstone layout changes are already smoothly interpolated per-frame;
        // apply layout directly without stacking Rune's secondary layout spring so settling
        // immediately reaches 0 idle wakeups with zero double-easing.
        tx.instant();
    }
    if still_animating {
        if !needs_rebuild {
            tx.live_only();
        }
        tx.wake_at(now + 1.0 / 120.0);
    } else {
        s.last_poll_now = None;
    }
    needs_rebuild
}

/// Single-entry VSync frame poll hook for Win32/DComp hosts (`shell-app`).
///
/// Enables external cursor sampling (disabling high-frequency `WM_MOUSEMOVE` hover writes inside
/// `dock_view`), samples the latest Dock-client cursor coordinates once for the frame, evaluates
/// edge hysteresis + continuous analytical integral fisheye + `0ms` hard-snapped Tooltip in pure
/// `f32`, and returns `true` ONLY when structural view rebuild is required (`false` on all hover,
/// fisheye, and Tooltip updates).
pub fn dock_poll_with_cursor(
    s: &mut DockState,
    cursor_client_dip: Option<(f32, f32)>,
    now: f64,
    tx: &mut rune::Tx,
) -> bool {
    s.set_external_cursor_sampling(true);
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);

    let res = s.sample_cursor_for_frame(cursor_client_dip, dt, now);
    if res.needs_rebuild {
        tx.instant();
    }
    if res.still_animating {
        if !res.needs_rebuild {
            tx.live_only();
        }
        tx.wake_at(now + 1.0 / 120.0);
    } else {
        s.last_poll_now = None;
    }
    res.needs_rebuild
}
