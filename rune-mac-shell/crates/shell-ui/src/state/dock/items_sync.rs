use std::collections::HashMap;

use super::super::dock_motion::trim_bounce_to_end_of_current_hop;
use super::types::{DockDragPhase, DockItemState, DockMotionSlot, DockState};

impl DockState {
    /// Replaces the Dock items list by diffing previous vs incoming `app_id` sequences:
    /// - Preserves live spring handles & bounces for continuing apps (including in-place Recent ->
    ///   Running promotion with the same `app_id` so the slot never jumps or pops).
    /// - Initializes newly added unpinned apps at `presence = 0.0` (or `1.0` under `Reduce Motion`).
    /// - Retains removed items in-place as `leaving = true` tombstones until `presence < 0.02`
    ///   (or prunes immediately under `Reduce Motion`).
    /// - Preserves in-flight pinned drag preview ordering if an active drag is currently underway.
    pub fn set_items(&mut self, mut incoming: Vec<DockItemState>) {
        // A running/recent icon previewed inside the pinned zone mid-drag stays pinned in the
        // preview until release, even though the tracker still reports it as unpinned.
        if let DockDragPhase::Active {
            ref app_id,
            from_unpinned: true,
            preview_pinned: true,
            ..
        } = self.drag.phase
        {
            for item in incoming.iter_mut().filter(|item| item.app_id == *app_id) {
                item.is_pinned = true;
            }
        }
        self.sync_slot_count();
        let prev_app_count = self.items.len();
        let trailing_slots = self.slots.split_off(prev_app_count.min(self.slots.len()));
        let prev_items = std::mem::take(&mut self.items);
        let prev_slots = std::mem::take(&mut self.slots);

        let mut prev_entries: Vec<(usize, Option<(DockItemState, DockMotionSlot)>)> = prev_items
            .into_iter()
            .zip(prev_slots)
            .enumerate()
            .map(|(i, pair)| (i, Some(pair)))
            .collect();

        let mut prev_index_by_id: HashMap<String, usize> =
            HashMap::with_capacity(prev_entries.len());
        for (idx, (_, entry)) in prev_entries.iter().enumerate() {
            if let Some((item, _)) = entry {
                prev_index_by_id.insert(item.app_id.clone(), idx);
            }
        }

        let ordered_incoming = self.order_incoming_items_preserving_drag(incoming, &prev_entries);

        let mut next_items = Vec::with_capacity(ordered_incoming.len());
        let mut next_slots =
            Vec::with_capacity(ordered_incoming.len() + self.trailing_utility_count());

        for item in ordered_incoming {
            if let Some(&old_pos) = prev_index_by_id.get(&item.app_id)
                && let Some((_, mut old_slot)) = prev_entries[old_pos].1.take()
            {
                old_slot.leaving = false;
                old_slot.was_pinned = item.is_pinned;
                if item.is_active
                    && let Some(b) = old_slot.bounce_phase
                    && b.sine_wave
                {
                    old_slot.bounce_phase =
                        trim_bounce_to_end_of_current_hop(b, self.clock_now);
                }
                if self.reduce_motion {
                    old_slot.presence = 1.0;
                    old_slot.opacity.snap(1.0);
                    old_slot.drag_shift_x = 0.0;
                }
                next_items.push(item);
                next_slots.push(old_slot);
            } else {
                let mut slot = DockMotionSlot {
                    was_pinned: item.is_pinned,
                    ..DockMotionSlot::default()
                };
                if !item.is_pinned && !self.reduce_motion {
                    slot.presence = 0.0;
                    slot.opacity.snap(0.0);
                } else {
                    slot.presence = 1.0;
                    slot.opacity.snap(1.0);
                }
                next_items.push(item);
                next_slots.push(slot);
            }
        }

        self.retain_leaving_tombstones(prev_entries, &mut next_items, &mut next_slots);

        next_slots.extend(trailing_slots);
        self.items = next_items;
        self.slots = next_slots;
        self.sync_slot_count();

        self.resync_drag_indices_after_set_items();

        let max_valid_slot = self.total_slot_count().saturating_sub(1);
        if let Some(hover_idx) = self.hovered_index
            && (hover_idx > max_valid_slot || self.is_slot_leaving(hover_idx))
        {
            self.hovered_index = None;
        }
        if let Some(drop_idx) = self.drag_drop_hover_index
            && !self.accepts_file_drop_at_slot(drop_idx)
        {
            self.drag_drop_hover_index = None;
        }

        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
        if !self.is_hovering && self.envelope_spring.pos <= 1e-4 {
            let bounds = self.current_resting_bounds();
            self.current_pill_x = bounds.x;
            self.current_pill_w = bounds.width;
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// If a pinned drag is currently active, preserves the live in-flight pinned preview order
    /// while keeping the exact `incoming` relative order (`first_seen_seq`) for all unpinned and
    /// newly added items.
    fn order_incoming_items_preserving_drag(
        &self,
        incoming: Vec<DockItemState>,
        prev_entries: &[(usize, Option<(DockItemState, DockMotionSlot)>)],
    ) -> Vec<DockItemState> {
        if !self.is_dragging() {
            return incoming;
        }
        let mut incoming_by_id: HashMap<String, DockItemState> =
            HashMap::with_capacity(incoming.len());
        let mut incoming_order: Vec<String> = Vec::with_capacity(incoming.len());
        for item in incoming {
            incoming_order.push(item.app_id.clone());
            incoming_by_id.insert(item.app_id.clone(), item);
        }
        let mut pinned_out = Vec::with_capacity(incoming_order.len());
        for (_, entry) in prev_entries {
            if let Some((old_item, old_slot)) = entry
                && old_item.is_pinned
                && !old_slot.leaving
                && let Some(updated) = incoming_by_id.remove(&old_item.app_id)
            {
                if updated.is_pinned {
                    pinned_out.push(updated);
                } else {
                    // Became unpinned externally while dragging: return to map so it keeps its
                    // exact `incoming` unpinned order.
                    incoming_by_id.insert(updated.app_id.clone(), updated);
                }
            }
        }
        let mut unpinned_out = Vec::new();
        for id in incoming_order {
            if let Some(item) = incoming_by_id.remove(&id) {
                if item.is_pinned {
                    pinned_out.push(item);
                } else {
                    unpinned_out.push(item);
                }
            }
        }
        pinned_out.extend(unpinned_out);
        pinned_out
    }

    /// Retains removed items in-place as `leaving = true` tombstones unless Reduce Motion is on.
    fn retain_leaving_tombstones(
        &self,
        prev_entries: Vec<(usize, Option<(DockItemState, DockMotionSlot)>)>,
        next_items: &mut Vec<DockItemState>,
        next_slots: &mut Vec<DockMotionSlot>,
    ) {
        if self.reduce_motion {
            return;
        }
        for (old_idx, maybe_pair) in prev_entries {
            if let Some((mut old_item, mut old_slot)) = maybe_pair
                && old_slot.presence >= 0.02
            {
                old_slot.was_pinned = old_item.is_pinned || old_slot.was_pinned;
                old_item.is_pinned = false;
                old_item.is_running = false;
                old_item.is_active = false;
                old_item.is_flashing = false;
                old_slot.leaving = true;
                old_slot.bounce_phase = None;
                old_slot.drag_shift_x = 0.0;
                let insert_at = old_idx.min(next_items.len());
                next_items.insert(insert_at, old_item);
                next_slots.insert(insert_at, old_slot);
            }
        }
    }

    /// Re-syncs pending/active drag indices after tombstone insertion or external refreshes.
    /// `origin_index` stores the tombstone-immune live pinned rank (`0..pinned_count`), while
    /// `current_index` tracks the live visual index in `self.items`.
    fn resync_drag_indices_after_set_items(&mut self) {
        let pending_target = match &self.drag.phase {
            DockDragPhase::Pending {
                app_id,
                from_unpinned,
                ..
            } => Some((app_id.clone(), *from_unpinned)),
            _ => None,
        };
        if let Some((target_id, from_unpinned)) = pending_target {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned != from_unpinned && !self.slots[i].leaving)
                    .then_some(i)
            });
            if let Some(found_idx) = found {
                let rank = if from_unpinned {
                    self.live_unpinned_rank(found_idx)
                } else {
                    self.live_pinned_rank(found_idx)
                };
                if let DockDragPhase::Pending {
                    ref mut origin_index,
                    ..
                } = self.drag.phase
                {
                    *origin_index = rank;
                }
            } else {
                self.drag.phase = DockDragPhase::Idle;
            }
        }

        let active_target = match &self.drag.phase {
            DockDragPhase::Active {
                app_id,
                from_unpinned,
                preview_pinned,
                ..
            } => Some((
                app_id.clone(),
                !*from_unpinned || *preview_pinned,
                *from_unpinned,
            )),
            _ => None,
        };
        if let Some((target_id, expect_pinned, from_unpinned)) = active_target {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned == expect_pinned && !self.slots[i].leaving)
                    .then_some(i)
            });
            if let Some(found_idx) = found {
                let live_pinned = self.pinned_count();
                if let DockDragPhase::Active {
                    ref mut origin_index,
                    ref mut current_index,
                    ..
                } = self.drag.phase
                {
                    *current_index = found_idx;
                    if !from_unpinned {
                        *origin_index = (*origin_index).min(live_pinned.saturating_sub(1));
                    }
                }
            } else {
                self.drag.phase = DockDragPhase::Idle;
                if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                    cb(false);
                }
            }
        }
    }
}
