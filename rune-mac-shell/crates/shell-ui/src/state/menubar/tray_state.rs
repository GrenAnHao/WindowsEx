use std::collections::HashSet;

use crate::tokens::{
    MENUBAR_LEFT_CLUSTER_MIN_W_DIP, MENUBAR_RIGHT_GUTTER_DIP, MENUBAR_SAFE_MARGIN_X_DIP,
    MENUBAR_STATUS_CLUSTER_W_DIP, MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP,
    MENUBAR_TRAY_CHEVRON_GAP_DIP, MENUBAR_TRAY_CHEVRON_W_DIP, MENUBAR_TRAY_COLLAPSED_MAX,
    MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP, MENUBAR_TRAY_ITEM_GAP_DIP, MENUBAR_TRAY_ITEM_W_DIP,
};
use crate::tray_strip::{TrayDragPhase, TrayTooltipCommand};

use super::super::tray::TrayIconViewItem;
use super::state::MenuBarState;

impl MenuBarState {
    /// Returns the currently hovered System Tray icon id, if any.
    #[inline]
    pub fn hovered_tray_id(&self) -> Option<&str> {
        self.tray_tooltip.hovered()
    }

    /// Replaces the set of tray icon IDs known to render custom hover flyouts (`750ms` fallback
    /// tooltip dwell), allowing `shell-app` to sync adaptive detection without Win32 types.
    pub fn set_known_custom_flyout_ids(&mut self, ids: HashSet<String>) {
        self.known_custom_flyout_ids = ids;
    }

    /// Marks or unmarks a single tray icon ID as having a known custom hover flyout.
    pub fn mark_known_custom_flyout_id(&mut self, id: impl Into<String>, known: bool) {
        let id = id.into();
        if known {
            self.known_custom_flyout_ids.insert(id);
        } else {
            self.known_custom_flyout_ids.remove(&id);
        }
    }

    /// Returns `true` if `id` is currently known to open a custom hover flyout.
    #[inline]
    pub fn is_known_custom_flyout_id(&self, id: &str) -> bool {
        self.known_custom_flyout_ids.contains(id)
    }

    /// Preempts and locks out the built-in tray tooltip for the remainder of the current hover
    /// cycle, immediately emitting a `0 ms` hard-hide if a tooltip is currently shown.
    pub fn suppress_current_tray_tooltip_hover(&mut self) -> bool {
        if let Some(cmd) = self.tray_tooltip.suppress_current_hover() {
            self.emit_tray_tooltip_hide_command(cmd);
            true
        } else {
            false
        }
    }

    /// Handles a mouse button press (left/right/middle) over the tray area: immediately hard-hides
    /// any visible built-in tooltip and locks out the current hover cycle.
    pub fn on_tray_mouse_button_down(&mut self) -> bool {
        if let Some(cmd) = self.tray_tooltip.on_mouse_button_down() {
            self.emit_tray_tooltip_hide_command(cmd);
            true
        } else {
            false
        }
    }

    /// Dispatches a `Hide` or `HardHide` command from [`TrayTooltipFsm`] to `MenuBarCallbacks`.
    pub(crate) fn emit_tray_tooltip_hide_command(&self, cmd: TrayTooltipCommand) {
        match cmd {
            TrayTooltipCommand::HardHide => {
                if let Some(ref cb) = self.callbacks.on_tray_tooltip_hard_hide {
                    cb();
                } else if let Some(ref cb) = self.callbacks.on_tray_hover {
                    cb(None);
                }
            }
            TrayTooltipCommand::Hide => {
                if let Some(ref cb) = self.callbacks.on_tray_hover {
                    cb(None);
                }
            }
            TrayTooltipCommand::Show { .. } => {}
        }
    }

    /// Returns the normalized `[0.0, 1.0]` System Tray expand/collapse animation progress.
    #[inline]
    pub fn tray_expand_progress(&self) -> f32 {
        if self.tray_anim_armed {
            self.tray_anim.pos.clamp(0.0, 1.0)
        } else if self.tray_expanded {
            1.0
        } else {
            0.0
        }
    }

    /// Returns `true` while the System Tray expand/collapse spring animation is in flight.
    #[inline]
    pub fn tray_animating(&self) -> bool {
        self.tray_anim_armed && !self.tray_anim.settled
    }

    /// Returns the IDs of `Collapsible` tray icons that currently have `is_blinking == true`,
    /// preserving their original left-to-right display order without mutating persistent zones.
    pub fn active_blinking_collapsible_ids(&self, max_capacity: usize) -> Vec<String> {
        let (collapsible, _) = self.partitioned_tray_items(max_capacity);
        collapsible
            .into_iter()
            .filter(|item| item.is_blinking)
            .map(|item| item.id.clone())
            .collect()
    }

    /// Returns the normalized `[0.0, 1.0]` collapsed Auto-Peek animation progress (`0.0` when
    /// full expand/drag is active or no collapsible icon is blinking/retracting).
    #[inline]
    pub fn tray_peek_progress(&self) -> f32 {
        if self.tray_expanded || self.tray_expand_progress() > 0.0 || self.is_tray_dragging() {
            0.0
        } else if self.tray_peek_anim_armed {
            self.tray_peek_anim.pos.clamp(0.0, 1.0)
        } else {
            let cap = self.tray_capacity();
            let has_blinking = self
                .partitioned_tray_items(cap)
                .0
                .iter()
                .any(|item| item.is_blinking);
            if has_blinking { 1.0 } else { 0.0 }
        }
    }

    /// Returns `true` while the collapsed Auto-Peek reveal/retraction spring is in flight.
    #[inline]
    pub fn tray_peek_animating(&self) -> bool {
        !self.tray_expanded
            && !self.tray_animating()
            && !self.is_tray_dragging()
            && self.tray_peek_anim_armed
            && !self.tray_peek_anim.settled
    }

    /// Returns `true` when at least one `Collapsible` tray icon is currently projected into the
    /// collapsed strip via Auto-Peek (either actively blinking or smoothly retracting).
    #[inline]
    pub fn tray_has_auto_peek(&self) -> bool {
        self.tray_peek_progress() > 0.0
    }

    /// Selects the subset of `collapsible` items currently projected into the collapsed strip via
    /// Auto-Peek (active `is_blinking == true` items, or retracting `tray_peek_last_ids` while
    /// `tray_peek_anim` glides `1.0 -> 0.0`), preserving left-to-right order and never mutating
    /// `is_promoted`.
    pub fn tray_auto_peek_items<'a>(
        &'a self,
        collapsible: &[&'a TrayIconViewItem],
    ) -> Vec<&'a TrayIconViewItem> {
        let active: Vec<&'a TrayIconViewItem> = collapsible
            .iter()
            .copied()
            .filter(|item| item.is_blinking)
            .collect();
        if !active.is_empty() {
            return active;
        }
        if self.tray_peek_anim_armed && self.tray_peek_anim.pos > 1e-4 {
            return collapsible
                .iter()
                .copied()
                .filter(|item| self.tray_peek_last_ids.iter().any(|id| id == &item.id))
                .collect();
        }
        Vec::new()
    }

    /// Updates `tray_peek_anim` and `tray_peek_last_ids` after tray item or blink-state changes
    /// while preserving mid-flight spring velocity (or snapping immediately under `reduce_motion`).
    fn reconcile_tray_auto_peek_from(&mut self, prev_progress: f32, prev_ids: Vec<String>) {
        let cap = self.tray_capacity();
        let (collapsible, _) = self.partitioned_tray_items(cap);
        let active_ids: Vec<String> = collapsible
            .iter()
            .filter(|item| item.is_blinking)
            .map(|item| item.id.clone())
            .collect();
        let collapsible_id_set: HashSet<&str> =
            collapsible.iter().map(|item| item.id.as_str()).collect();

        if !active_ids.is_empty() {
            self.tray_peek_last_ids = active_ids.clone();
        } else {
            let mut retracting: Vec<String> = prev_ids
                .into_iter()
                .filter(|id| collapsible_id_set.contains(id.as_str()))
                .collect();
            if retracting.is_empty() {
                retracting = self
                    .tray_peek_last_ids
                    .iter()
                    .filter(|id| collapsible_id_set.contains(id.as_str()))
                    .cloned()
                    .collect();
            }
            self.tray_peek_last_ids = retracting;
        }

        if self.tray_expanded || self.tray_expand_progress() > 0.0 || self.is_tray_dragging() {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
            return;
        }

        let target = if !active_ids.is_empty() { 1.0 } else { 0.0 };
        if target == 0.0 && self.tray_peek_last_ids.is_empty() {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
            return;
        }

        if self.reduce_motion {
            self.tray_peek_anim.snap(target);
            self.tray_peek_anim_armed = false;
            if target <= 0.0 {
                self.tray_peek_last_ids.clear();
            }
            return;
        }

        if self.tray_peek_anim_armed {
            // Preserve instantaneous spring velocity on mid-flight target reversals.
            if (self.tray_peek_anim.target - target).abs() > 1e-4 {
                self.tray_peek_anim.retarget(target);
            }
        } else if (prev_progress - target).abs() > 1e-4 {
            self.tray_peek_anim.snap(prev_progress);
            self.tray_peek_anim_armed = true;
            self.tray_peek_anim.retarget(target);
        } else {
            self.tray_peek_anim.snap(target);
        }
    }

    /// Sets `is_blinking` for tray item `id` without mutating persistent zone ownership and arms
    /// collapsed Auto-Peek reveal/retraction smoothly (or snaps immediately under `reduce_motion`).
    pub fn set_tray_item_blinking(&mut self, id: &str, blinking: bool) -> bool {
        let prev_progress = self.tray_peek_progress();
        let prev_ids = self.active_blinking_collapsible_ids(self.tray_capacity());
        let mut updated = false;
        for item in &mut self.tray_items {
            if item.id == id && item.is_blinking != blinking {
                item.is_blinking = blinking;
                updated = true;
            }
        }
        if updated {
            self.reconcile_tray_auto_peek_from(prev_progress, prev_ids);
            self.prune_stale_tray_geometry();
        }
        updated
    }

    /// Immediately clears `is_blinking = false` for tray item `id` (e.g. on user left/right click)
    /// and retracts Auto-Peek smoothly if no other collapsible icons remain blinking.
    pub fn clear_tray_item_blinking(&mut self, id: &str) -> bool {
        self.set_tray_item_blinking(id, false)
    }

    /// Returns `true` when an active (`>= 4.0 DIP`) System Tray drag-reorder session is in flight.
    #[inline]
    pub fn is_tray_dragging(&self) -> bool {
        matches!(self.tray_drag, TrayDragPhase::Active(_))
    }

    /// Returns `true` when either a pending press (`< 4.0 DIP`) or active drag session is active.
    #[inline]
    pub fn is_tray_press_or_drag_active(&self) -> bool {
        !matches!(self.tray_drag, TrayDragPhase::Idle)
    }

    /// Returns `true` if `id` is currently the actively dragged tray icon.
    #[inline]
    pub fn is_tray_item_dragged(&self, id: &str) -> bool {
        matches!(&self.tray_drag, TrayDragPhase::Active(sess) if sess.id == id)
    }

    /// Returns `true` while any sibling icon or `│` divider displacement spring is still moving.
    #[inline]
    pub fn tray_reorder_animating(&self) -> bool {
        self.tray_slot_springs.values().any(|s| !s.settled)
            || self.tray_divider_spring.is_some_and(|s| !s.settled)
    }

    /// Physical last-resort capacity for a MenuBar width (DIPs).
    ///
    /// There is **no count-based truncation**: every live tray icon is laid out while the expanded
    /// strip physically fits next to the left cluster (App Name hidden) and the status cluster. Only
    /// when `n * pitch + chrome + gutter + status + left_min + margins` would literally overflow the
    /// bar (e.g. 35 icons on a 1280 DIP bar) does this bound clamp the rendered set — it is >= 30
    /// icons on any `>= 1280 DIP` bar and >= 17 on any `>= 960 DIP` bar.
    #[inline]
    pub fn physical_tray_capacity_for_width(bar_w: f32, has_battery: bool) -> usize {
        Self::physical_tray_capacity_for_width_with_gap(
            bar_w,
            has_battery,
            MENUBAR_TRAY_ITEM_GAP_DIP,
        )
    }

    /// Explicit-spacing variant of [`Self::physical_tray_capacity_for_width`].
    #[inline]
    pub fn physical_tray_capacity_for_width_with_gap(
        bar_w: f32,
        has_battery: bool,
        item_gap_dip: f32,
    ) -> usize {
        let gap = if item_gap_dip.is_finite() {
            item_gap_dip.clamp(
                crate::tokens::MENUBAR_TRAY_MIN_SPACING_DIP,
                crate::tokens::MENUBAR_TRAY_MAX_SPACING_DIP,
            )
        } else {
            MENUBAR_TRAY_ITEM_GAP_DIP
        };
        let pitch = MENUBAR_TRAY_ITEM_W_DIP + gap;
        let chrome = MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP
            + MENUBAR_TRAY_CHEVRON_W_DIP
            + MENUBAR_TRAY_CHEVRON_GAP_DIP;
        let status = if has_battery {
            MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP
        } else {
            MENUBAR_STATUS_CLUSTER_W_DIP
        };
        let reserved = MENUBAR_LEFT_CLUSTER_MIN_W_DIP
            + MENUBAR_SAFE_MARGIN_X_DIP * 2.0
            + MENUBAR_RIGHT_GUTTER_DIP
            + status
            + chrome;
        let avail = (bar_w - reserved).max(0.0);
        ((avail / pitch).floor() as usize).max(MENUBAR_TRAY_COLLAPSED_MAX)
    }

    /// [`Self::physical_tray_capacity_for_width_with_gap`] for this MenuBar's live width / battery state.
    #[inline]
    pub fn tray_capacity(&self) -> usize {
        Self::physical_tray_capacity_for_width_with_gap(
            self.window_width_dip,
            self.battery_percent.is_some(),
            self.effective_tray_item_gap_dip(),
        )
    }

    /// Partitions `tray_items` into `(collapsible, pinned)` slices in left-to-right display order.
    ///
    /// When `tray_zones_explicit` is set OR at least one item has `is_promoted == true`, items are
    /// partitioned strictly by `is_promoted` (either side may legitimately have `0` items!).
    /// Otherwise (legacy callers/tests with all `is_promoted == false`), the trailing
    /// `MENUBAR_TRAY_COLLAPSED_MAX` items act as pinned and earlier items act as collapsible.
    ///
    /// `max_capacity` is the physical overflow bound from [`Self::tray_capacity`] — never a
    /// hardcoded icon cap — and only clamps when the strip cannot physically fit on screen.
    pub fn partitioned_tray_items(
        &self,
        max_capacity: usize,
    ) -> (Vec<&TrayIconViewItem>, Vec<&TrayIconViewItem>) {
        let has_explicit =
            self.tray_zones_explicit || self.tray_items.iter().any(|item| item.is_promoted);
        if has_explicit {
            let pinned: Vec<&TrayIconViewItem> = self
                .tray_items
                .iter()
                .filter(|item| item.is_promoted)
                .take(max_capacity)
                .collect();
            let coll_cap = max_capacity.saturating_sub(pinned.len());
            let all_coll: Vec<&TrayIconViewItem> = self
                .tray_items
                .iter()
                .filter(|item| !item.is_promoted)
                .collect();
            let skip = all_coll.len().saturating_sub(coll_cap);
            (all_coll[skip..].to_vec(), pinned)
        } else {
            let total = self.tray_items.len();
            let pinned_count = total.min(MENUBAR_TRAY_COLLAPSED_MAX).min(max_capacity);
            let cap = total.min(max_capacity);
            let coll_count = cap.saturating_sub(pinned_count);
            let pinned_start = total.saturating_sub(pinned_count);
            let coll_start = pinned_start.saturating_sub(coll_count);
            (
                self.tray_items[coll_start..pinned_start].iter().collect(),
                self.tray_items[pinned_start..].iter().collect(),
            )
        }
    }

    /// Sets `tray_expanded` with `SPRING_TRAY_EXPAND` (`0.18s, zeta = 0.94`, or instant snap under
    /// `reduce_motion`), optionally emitting `on_tray_expand_changed`.
    pub fn set_tray_expanded_animated(
        &mut self,
        expanded: bool,
        now: f64,
        notify_callback: bool,
    ) -> Option<TrayTooltipCommand> {
        let cur = self.tray_expand_progress();
        self.tray_expanded = expanded;
        if self.tray_expanded {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
        } else {
            let cap = self.tray_capacity();
            let (collapsible, pinned) = self.partitioned_tray_items(cap);
            let mut keep_ids: HashSet<String> =
                pinned.into_iter().map(|item| item.id.clone()).collect();
            for item in collapsible {
                if item.is_blinking {
                    keep_ids.insert(item.id.clone());
                }
            }
            let collapsed_ids: Vec<String> = self
                .tray_rects
                .keys()
                .filter(|k| !keep_ids.contains(k.as_str()))
                .cloned()
                .collect();
            for id in collapsed_ids {
                self.tray_rects.remove(&id);
                self.tray_anchors.remove(&id);
                if let Some(ref cb) = self.callbacks.on_tray_rect {
                    cb(Some(id.as_str()), [0.0; 4]);
                }
            }
        }
        let target = if self.tray_expanded { 1.0 } else { 0.0 };
        if self.reduce_motion {
            self.tray_anim.snap(target);
            self.tray_anim_armed = false;
        } else {
            if !self.tray_anim_armed {
                self.tray_anim.snap(cur);
            }
            self.tray_anim_armed = true;
            self.tray_anim.retarget(target);
        }
        if notify_callback && let Some(ref cb) = self.callbacks.on_tray_expand_changed {
            cb(self.tray_expanded);
        }
        self.tray_tooltip.set_suppressed(self.tray_animating(), now)
    }

    /// Toggles `tray_expanded`, arms `SPRING_TRAY_EXPAND` (`0.18s, zeta = 0.94`), notifies
    /// `on_tray_expand_changed`, and suppresses tray tooltips until the animation settles.
    pub fn toggle_tray_expanded(&mut self, now: f64) -> Option<TrayTooltipCommand> {
        let next = !self.tray_expanded;
        self.set_tray_expanded_animated(next, now, true)
    }

    /// Snaps the System Tray expand/collapse animation progress directly to `p` in `[0.0, 1.0]`
    /// (used by headless snapshot tests to inspect intermediate animation frames without poll).
    pub fn set_tray_expand_progress(&mut self, p: f32) {
        self.tray_anim_armed = true;
        self.tray_anim.snap(p.clamp(0.0, 1.0));
    }

    /// Replaces `tray_items` in explicit dual-zone mode (`!is_promoted` = Collapsible,
    /// `is_promoted` = Pinned, supporting 0-item partitions) and prunes stale rects.
    pub fn set_tray_items_explicit(&mut self, items: Vec<TrayIconViewItem>) {
        self.tray_zones_explicit = true;
        self.set_tray_items(items);
    }

    /// Replaces `tray_items` from explicit `(collapsible, pinned)` lists (automatically setting
    /// `is_promoted` flags and `tray_zones_explicit = true`).
    pub fn set_tray_partitioned_items(
        &mut self,
        mut collapsible: Vec<TrayIconViewItem>,
        mut pinned: Vec<TrayIconViewItem>,
    ) {
        for item in &mut collapsible {
            item.is_promoted = false;
        }
        for item in &mut pinned {
            item.is_promoted = true;
        }
        collapsible.extend(pinned);
        self.tray_zones_explicit = true;
        self.set_tray_items(collapsible);
    }

    /// Replaces `tray_items` and prunes stale `tray_anchors`, `tray_rects`, and hovered tooltip
    /// state for any tray icon IDs no longer present in `items` (or hidden collapsed overflow IDs).
    pub fn set_tray_items(&mut self, items: Vec<TrayIconViewItem>) {
        let prev_peek_progress = self.tray_peek_progress();
        let prev_peek_ids = self.active_blinking_collapsible_ids(self.tray_capacity());
        self.tray_items = items;
        if let TrayDragPhase::Active(ref sess) = self.tray_drag
            && !self.tray_items.iter().any(|i| i.id == sess.id)
        {
            let _ = self.cancel_tray_drag(self.last_tray_poll_now.unwrap_or(0.0));
        }
        self.reconcile_tray_auto_peek_from(prev_peek_progress, prev_peek_ids);
        self.prune_stale_tray_geometry();
    }

    /// Prunes `tray_anchors` and `tray_rects` entries that no longer correspond to active
    /// `tray_items` (or hidden non-peeking collapsible items while collapsed).
    pub fn prune_stale_tray_geometry(&mut self) {
        let keep_expanded = self.tray_expanded || self.tray_animating() || self.is_tray_dragging();
        let cap = self.tray_capacity();
        let valid_ids: HashSet<String> = if keep_expanded {
            self.tray_items.iter().map(|item| item.id.clone()).collect()
        } else {
            let (collapsible, pinned) = self.partitioned_tray_items(cap);
            let mut ids: HashSet<String> =
                pinned.into_iter().map(|item| item.id.clone()).collect();
            if self.tray_peek_progress() > 0.0 {
                for item in self.tray_auto_peek_items(&collapsible) {
                    ids.insert(item.id.clone());
                }
            }
            ids
        };
        let all_item_ids: HashSet<&str> =
            self.tray_items.iter().map(|item| item.id.as_str()).collect();

        if let Some(hovered) = self.tray_tooltip.hovered().map(str::to_owned)
            && !all_item_ids.contains(hovered.as_str())
        {
            self.tray_tooltip.leave_icon(&hovered);
        }

        let stale_rect_ids: Vec<String> = self
            .tray_rects
            .keys()
            .filter(|k| !valid_ids.contains(k.as_str()))
            .cloned()
            .collect();
        for id in stale_rect_ids {
            self.tray_rects.remove(&id);
            self.tray_anchors.remove(&id);
            if let Some(ref cb) = self.callbacks.on_tray_rect {
                cb(Some(id.as_str()), [0.0; 4]);
            }
        }
        self.tray_anchors
            .retain(|k, _| valid_ids.contains(k.as_str()));
    }
}
