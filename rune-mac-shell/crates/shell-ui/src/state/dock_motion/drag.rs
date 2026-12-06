use crate::dock::DOCK_DRAG_OUT_ALPHA;
use crate::dock::DOCK_DRAG_OUT_THRESHOLD_DIP;
use crate::dock::DOCK_DRAG_THRESHOLD_DIP;

use super::super::dock::{
    DockBoundsDip, DockDragOutcome, DockDragPhase, DockItemState, DockMotionSlot, DockSlotLayout,
    DockState,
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
    pub fn on_pointer_move_drag(&mut self, window_x_dip: f32, window_y_dip: f32) -> bool {
        if let Some(early) = self.promote_pending_drag_to_active(window_x_dip, window_y_dip) {
            return early;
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

        current_index = self.swap_dragged_pinned_across_neighbors(
            window_x_dip,
            current_index,
            &pinned_indices,
            &rest,
            &layout,
        );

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

    fn promote_pending_drag_to_active(
        &mut self,
        window_x_dip: f32,
        window_y_dip: f32,
    ) -> Option<bool> {
        let DockDragPhase::Pending {
            origin_index: _,
            ref app_id,
            press_x_dip,
            press_y_dip,
            from_unpinned,
        } = self.drag.phase
        else {
            return None;
        };
        let dx = (window_x_dip - press_x_dip).abs();
        let dy = (window_y_dip - press_y_dip).abs();
        if dx <= DOCK_DRAG_THRESHOLD_DIP && dy <= DOCK_DRAG_THRESHOLD_DIP {
            return Some(false);
        }
        let app_id = app_id.clone();
        let Some(cur_idx) = self.find_live_app_index(&app_id) else {
            self.drag.phase = DockDragPhase::Idle;
            return Some(false);
        };
        if self.items[cur_idx].is_pinned == from_unpinned {
            self.drag.phase = DockDragPhase::Idle;
            return Some(false);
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
        if let Some(cb) = &self.callbacks.on_drag_capture_changed {
            cb(true);
        }
        None
    }

    fn swap_dragged_pinned_across_neighbors(
        &mut self,
        window_x_dip: f32,
        mut current_index: usize,
        pinned_indices: &[usize],
        rest: &DockBoundsDip,
        layout: &DockSlotLayout,
    ) -> usize {
        let Some(mut pos) = pinned_indices.iter().position(|&i| i == current_index) else {
            return current_index;
        };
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
        current_index
    }

    pub(in crate::state) fn live_pinned_rank(&self, visual_index: usize) -> usize {
        (0..visual_index.min(self.items.len()))
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .count()
    }

    /// Rank of `visual_index` among live (non-leaving) running/recent (unpinned) app slots.
    pub(in crate::state) fn live_unpinned_rank(&self, visual_index: usize) -> usize {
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
}
