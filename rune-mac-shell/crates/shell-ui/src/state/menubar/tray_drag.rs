use std::collections::HashMap;

use crate::motion::AnalyticSpring1D;
use crate::tokens::{MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP};
use crate::tray_strip::{
    PendingTrayPress, TrayDragPhase, TrayDragSession, TrayPointerUpOutcome, TrayReorderCommit,
    TrayZone, build_tray_reorder_commit, compute_dual_zone_tray_geometry_ex_with_gap,
    compute_dual_zone_tray_geometry_with_gap, compute_tray_drag_preview_layout_with_gap,
    compute_tray_drag_target_with_gap, should_activate_tray_drag,
};

use super::super::tray::{TrayClickEvent, TrayIconViewItem};
use super::state::MenuBarState;

impl MenuBarState {
    /// Records a primary pointer-down on tray icon `id` (`PendingTrayPress`) without firing any
    /// external click callback (`4.0 DIP` click-vs-drag disambiguation), while immediately
    /// hard-hiding any visible built-in tooltip and locking out the current hover cycle.
    pub fn begin_tray_press(
        &mut self,
        id: &str,
        down_x_dip: f32,
        down_y_dip: f32,
        clicks: u32,
    ) -> bool {
        let _ = self.on_tray_mouse_button_down();
        let cap = self.tray_capacity();
        let (collapsible, pinned) = self.partitioned_tray_items(cap);
        let found = pinned
            .iter()
            .position(|it| it.id == id)
            .map(|idx| (TrayZone::Pinned, idx))
            .or_else(|| {
                collapsible
                    .iter()
                    .position(|it| it.id == id)
                    .map(|idx| (TrayZone::Collapsible, idx))
            });
        let Some((origin_zone, origin_index)) = found else {
            return false;
        };

        let expand_progress = self.tray_expand_progress();
        let peek_items = self.tray_auto_peek_items(&collapsible);
        let peek_progress = self.tray_peek_progress();
        let auto_peek_active =
            !self.tray_expanded && expand_progress <= 0.0 && !peek_items.is_empty() && peek_progress > 0.0;

        let has_chevron = !self.tray_items.is_empty()
            && (!collapsible.is_empty()
                || self.tray_expanded
                || expand_progress > 0.0
                || auto_peek_active
                || self.tray_zones_explicit);
        let item_gap_dip = self.effective_tray_item_gap_dip();
        let (base_geom, slot_rel_x) = if auto_peek_active {
            let geom = compute_dual_zone_tray_geometry_ex_with_gap(
                0.0,
                pinned.len(),
                peek_items.len(),
                has_chevron,
                peek_progress,
                0.0,
                false,
                false,
                item_gap_dip,
            );
            let rel_x = match origin_zone {
                TrayZone::Pinned => geom
                    .pinned
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
                TrayZone::Collapsible => peek_items
                    .iter()
                    .position(|it| it.id == id)
                    .and_then(|pi| geom.overflow.get(pi))
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
            };
            (geom, rel_x)
        } else {
            let geom = compute_dual_zone_tray_geometry_with_gap(
                0.0,
                pinned.len(),
                collapsible.len(),
                has_chevron,
                expand_progress,
                0.0,
                false,
                item_gap_dip,
            );
            let rel_x = match origin_zone {
                TrayZone::Pinned => geom
                    .pinned
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
                TrayZone::Collapsible => geom
                    .overflow
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
            };
            (geom, rel_x)
        };
        let _ = base_geom;

        let icon_rect_dip = self.tray_rects.get(id).copied().unwrap_or([
            down_x_dip - MENUBAR_TRAY_ITEM_W_DIP * 0.5,
            (MENUBAR_HEIGHT_DIP - MENUBAR_TRAY_ITEM_H_DIP) * 0.5,
            MENUBAR_TRAY_ITEM_W_DIP,
            MENUBAR_TRAY_ITEM_H_DIP,
        ]);
        let tray_right_edge_dip = if let Some(strip) = self.tray_strip_rect
            && strip[2] > 0.5
        {
            strip[0] + strip[2]
        } else if icon_rect_dip[2] > 0.5 {
            icon_rect_dip[0] - slot_rel_x
        } else {
            down_x_dip - (slot_rel_x + MENUBAR_TRAY_ITEM_W_DIP * 0.5)
        };

        self.tray_drag = TrayDragPhase::Pending(PendingTrayPress {
            id: id.to_string(),
            origin_zone,
            origin_index,
            down_x_dip,
            down_y_dip,
            tray_right_edge_dip,
            icon_rect_dip,
            clicks,
        });
        true
    }

    /// Updates an active or pending tray press on pointer move.
    ///
    /// - Horizontal travel `< 4.0 DIP`: remains `Pending` (no drag, no displacement).
    /// - Horizontal travel `>= 4.0 DIP`: promotes to [`TrayDragSession`], auto-expands `│` +
    ///   collapsible zone if currently collapsed, hides tooltips/flyouts, engages mouse capture,
    ///   and retargets sibling + divider springs (`SPRING_TRAY_REORDER`).
    pub fn update_tray_drag(&mut self, cursor_x_dip: f32, cursor_y_dip: f32, now: f64) -> bool {
        if !cursor_x_dip.is_finite() || !cursor_y_dip.is_finite() {
            return false;
        }
        match &self.tray_drag {
            TrayDragPhase::Idle => return false,
            TrayDragPhase::Pending(press) => {
                if !should_activate_tray_drag(press.down_x_dip, cursor_x_dip) {
                    return false;
                }
                let press = press.clone();
                let cap = self.tray_capacity();
                let (collapsible_ids, pinned_ids): (Vec<String>, Vec<String>) = {
                    let (collapsible, pinned) = self.partitioned_tray_items(cap);
                    (
                        collapsible.into_iter().map(|it| it.id.clone()).collect(),
                        pinned.into_iter().map(|it| it.id.clone()).collect(),
                    )
                };

                let item_gap_dip = self.effective_tray_item_gap_dip();
                let init_geom = compute_dual_zone_tray_geometry_with_gap(
                    0.0,
                    pinned_ids.len(),
                    collapsible_ids.len(),
                    true,
                    1.0,
                    0.0,
                    true,
                    item_gap_dip,
                );
                self.tray_slot_springs.clear();
                for (id, rect) in collapsible_ids.iter().zip(init_geom.overflow.iter()) {
                    if *id != press.id {
                        self.tray_slot_springs
                            .insert(id.clone(), AnalyticSpring1D::new(rect[0]));
                    }
                }
                for (id, rect) in pinned_ids.iter().zip(init_geom.pinned.iter()) {
                    if *id != press.id {
                        self.tray_slot_springs
                            .insert(id.clone(), AnalyticSpring1D::new(rect[0]));
                    }
                }
                self.tray_divider_spring = init_geom.divider.map(|d| AnalyticSpring1D::new(d[0]));

                let rest_collapsible_ids: Vec<String> = collapsible_ids
                    .into_iter()
                    .filter(|id| *id != press.id)
                    .collect();
                let rest_pinned_ids: Vec<String> = pinned_ids
                    .into_iter()
                    .filter(|id| *id != press.id)
                    .collect();

                let auto_expanded_for_drag = !self.tray_expanded;
                if auto_expanded_for_drag {
                    let _ = self.set_tray_expanded_animated(true, now, false);
                }
                if let Some(cmd) = self.tray_tooltip.leave_zone() {
                    self.emit_tray_tooltip_hide_command(cmd);
                }
                let _ = self.tray_tooltip.set_suppressed(true, now);
                if let Some(ref move_cb) = self.callbacks.on_tray_pointer_move {
                    move_cb(None);
                }

                let cursor_rel = cursor_x_dip - press.tray_right_edge_dip;
                let (target_zone, target_index) = compute_tray_drag_target_with_gap(
                    0.0,
                    rest_collapsible_ids.len(),
                    rest_pinned_ids.len(),
                    press.origin_zone,
                    press.origin_index,
                    cursor_rel,
                    item_gap_dip,
                );

                let session = TrayDragSession {
                    id: press.id,
                    origin_zone: press.origin_zone,
                    origin_index: press.origin_index,
                    target_zone,
                    target_index,
                    down_x_dip: press.down_x_dip,
                    down_y_dip: press.down_y_dip,
                    tray_right_edge_dip: press.tray_right_edge_dip,
                    cursor_x_dip,
                    cursor_y_dip,
                    auto_expanded_for_drag,
                    rest_collapsible_ids,
                    rest_pinned_ids,
                };
                self.retarget_tray_drag_springs(&session);
                self.tray_drag = TrayDragPhase::Active(session);
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(true);
                }
                return true;
            }
            TrayDragPhase::Active(_) => {}
        }

        let item_gap_dip = self.effective_tray_item_gap_dip();
        let updated_session = if let TrayDragPhase::Active(ref mut sess) = self.tray_drag {
            sess.cursor_x_dip = cursor_x_dip;
            sess.cursor_y_dip = cursor_y_dip;
            let cursor_rel = cursor_x_dip - sess.tray_right_edge_dip;
            let (next_zone, next_index) = compute_tray_drag_target_with_gap(
                0.0,
                sess.rest_collapsible_ids.len(),
                sess.rest_pinned_ids.len(),
                sess.target_zone,
                sess.target_index,
                cursor_rel,
                item_gap_dip,
            );
            sess.target_zone = next_zone;
            sess.target_index = next_index;
            Some(sess.clone())
        } else {
            None
        };
        if let Some(sess) = updated_session {
            self.retarget_tray_drag_springs(&sess);
            true
        } else {
            false
        }
    }

    fn retarget_tray_drag_springs(&mut self, session: &TrayDragSession) {
        let preview = compute_tray_drag_preview_layout_with_gap(
            0.0,
            session,
            true,
            1.0,
            0.0,
            self.effective_tray_item_gap_dip(),
        );
        let rm = self.reduce_motion;
        for (id, &target_x) in &preview.item_target_x {
            self.tray_slot_springs
                .entry(id.clone())
                .and_modify(|sp| sp.set_target_with_motion(target_x, rm))
                .or_insert_with(|| AnalyticSpring1D::new(target_x));
        }
        if let Some(div_x) = preview.divider_target_x {
            match self.tray_divider_spring.as_mut() {
                Some(sp) => sp.set_target_with_motion(div_x, rm),
                None => self.tray_divider_spring = Some(AnalyticSpring1D::new(div_x)),
            }
        }
    }

    /// Concludes a tray press or drag gesture on primary pointer-up:
    /// - `Pending` (`< 4.0 DIP`): emits [`TrayPointerUpOutcome::Click`] and invokes `on_tray_click`.
    /// - `Active` (`>= 4.0 DIP`): commits new partition & order, releases capture, collapses if
    ///   temporarily auto-expanded, and invokes `on_tray_reorder`.
    pub fn finish_tray_press_or_drag(
        &mut self,
        cursor_x_dip: f32,
        cursor_y_dip: f32,
        now: f64,
    ) -> TrayPointerUpOutcome {
        match std::mem::take(&mut self.tray_drag) {
            TrayDragPhase::Idle => TrayPointerUpOutcome::None,
            TrayDragPhase::Pending(press) => {
                let dx = (cursor_x_dip - press.down_x_dip).abs();
                let dy = (cursor_y_dip - press.down_y_dip).abs();
                let in_vertical_band = dy <= MENUBAR_HEIGHT_DIP + 12.0;
                if dx >= crate::tokens::MENUBAR_TRAY_DRAG_THRESHOLD_DIP || !in_vertical_band {
                    return TrayPointerUpOutcome::None;
                }
                let _ = self.suppress_current_tray_tooltip_hover();
                let event = if press.clicks >= 2 && press.clicks.is_multiple_of(2) {
                    TrayClickEvent::DoubleClick
                } else {
                    TrayClickEvent::LeftClick
                };
                self.tray_rects
                    .insert(press.id.clone(), press.icon_rect_dip);
                self.tray_anchors.insert(
                    press.id.clone(),
                    press.icon_rect_dip[0] + press.icon_rect_dip[2] * 0.5,
                );
                if let Some(ref cb) = self.callbacks.on_tray_click {
                    cb(&press.id, event);
                }
                let _ = self.clear_tray_item_blinking(&press.id);
                TrayPointerUpOutcome::Click {
                    id: press.id,
                    event,
                    icon_rect_dip: press.icon_rect_dip,
                }
            }
            TrayDragPhase::Active(mut session) => {
                if cursor_x_dip.is_finite() && cursor_y_dip.is_finite() {
                    session.cursor_x_dip = cursor_x_dip;
                    session.cursor_y_dip = cursor_y_dip;
                    let cursor_rel = cursor_x_dip - session.tray_right_edge_dip;
                    let (z, idx) = compute_tray_drag_target_with_gap(
                        0.0,
                        session.rest_collapsible_ids.len(),
                        session.rest_pinned_ids.len(),
                        session.target_zone,
                        session.target_index,
                        cursor_rel,
                        self.effective_tray_item_gap_dip(),
                    );
                    session.target_zone = z;
                    session.target_index = idx;
                }
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(false);
                }
                self.tray_slot_springs.clear();
                self.tray_divider_spring = None;
                let _ = self.tray_tooltip.set_suppressed(false, now);

                if let Some(commit) = build_tray_reorder_commit(&session) {
                    self.apply_tray_reorder_commit(&commit);
                    if !commit.keep_expanded {
                        let _ = self.set_tray_expanded_animated(false, now, false);
                    }
                    self.prune_stale_tray_geometry();
                    if let Some(ref cb) = self.callbacks.on_tray_reorder {
                        cb(&commit);
                    }
                    TrayPointerUpOutcome::DragCommitted(commit)
                } else {
                    if session.auto_expanded_for_drag {
                        let _ = self.set_tray_expanded_animated(false, now, false);
                    }
                    TrayPointerUpOutcome::DragNoOp {
                        id: session.id,
                        restore_collapsed: session.auto_expanded_for_drag,
                    }
                }
            }
        }
    }

    /// Applies a [`TrayReorderCommit`] immediately to `self.tray_items` in explicit dual-zone mode,
    /// preserving all live `Pixels` textures and tooltips.
    fn apply_tray_reorder_commit(&mut self, commit: &TrayReorderCommit) {
        let mut by_id: HashMap<String, TrayIconViewItem> = self
            .tray_items
            .drain(..)
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut next = Vec::with_capacity(by_id.len());
        for id in &commit.collapsible_ids {
            if let Some(mut item) = by_id.remove(id) {
                item.is_promoted = false;
                next.push(item);
            }
        }
        for id in &commit.pinned_ids {
            if let Some(mut item) = by_id.remove(id) {
                item.is_promoted = true;
                next.push(item);
            }
        }
        for (_, item) in by_id {
            next.push(item);
        }
        self.tray_items = next;
        self.tray_zones_explicit = true;
    }

    /// Cancels any pending press or active drag session (e.g. Escape / `WM_CAPTURECHANGED`).
    pub fn cancel_tray_drag(&mut self, now: f64) -> bool {
        match std::mem::take(&mut self.tray_drag) {
            TrayDragPhase::Idle => false,
            TrayDragPhase::Pending(_) => true,
            TrayDragPhase::Active(session) => {
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(false);
                }
                self.tray_slot_springs.clear();
                self.tray_divider_spring = None;
                let _ = self.tray_tooltip.set_suppressed(false, now);
                if session.auto_expanded_for_drag {
                    let _ = self.set_tray_expanded_animated(false, now, false);
                }
                true
            }
        }
    }
}
