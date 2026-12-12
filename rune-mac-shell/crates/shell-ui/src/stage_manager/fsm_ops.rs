//! Secondary `StageManagerEngine` transition handlers split from [`super::fsm`] to keep every
//! module focused and well within the crate's source-size budget.

use std::collections::HashSet;

use super::fsm::StageManagerEngine;
use super::fsm_types::{
    MonitorStageLayoutHint, MonitorWorkspace, STAGE_DESKTOP_REVEAL_MAX_MOVE_PX,
    STAGE_DOCK_SNAP_BAND_DIP, StageEffect, StageGroup, StageId, StageMoveContext,
};
use super::matrix3d::{Rect2D, SidebarEdge};

impl StageManagerEngine {
    /// Minimizing one window in a multi-window active stage detaches ONLY that window into its own
    /// sidebar group while keeping sibling windows on stage untouched; minimizing the LAST active
    /// window cleanly reveals an empty desktop (`active_stage = None`) without popping background groups.
    pub fn on_minimize_started(&mut self, hwnd: isize, now_ms: u64) -> Vec<StageEffect> {
        if !self.config.enabled || self.is_self_mutated(hwnd, now_ms) {
            return Vec::new();
        }
        let Some(rec) = self.windows.get(&hwnd).cloned() else {
            return Vec::new();
        };
        let Some(ws) = self.workspaces.get(&rec.monitor_device) else {
            return Vec::new();
        };
        let Some(active_sid) = ws.active_stage else {
            return Vec::new();
        };
        let Some(active_group) = ws.groups.get(&active_sid) else {
            return Vec::new();
        };
        if !active_group.contains_hwnd(hwnd) {
            return Vec::new();
        }

        if active_group.windows.len() > 1 {
            let Some(ws_mut) = self.workspaces.get_mut(&rec.monitor_device) else {
                return Vec::new();
            };
            if let Some(g) = ws_mut.groups.get_mut(&active_sid) {
                g.windows.retain(|&h| h != hwnd);
            }
            if self
                .stash_windows_honoring_origins(&rec.monitor_device, &[hwnd], None, false)
                .is_none()
            {
                return Vec::new();
            }
            self.refresh_group_app_keys(&rec.monitor_device, active_sid);
            let full = self.expand_with_popups(&[hwnd]);
            return vec![
                StageEffect::MarkSelfMutation(full.clone()),
                StageEffect::CloakWindowGroup {
                    monitor: rec.monitor_device,
                    hwnds: full,
                },
            ];
        }

        // Last window on stage minimized -> stow (honoring origin_stage_id) & keep empty desktop!
        if self.has_live_origin_target(&rec.monitor_device, &[hwnd], Some(active_sid)) {
            if let Some(ws_mut) = self.workspaces.get_mut(&rec.monitor_device) {
                ws_mut.active_stage = None;
                ws_mut.groups.remove(&active_sid);
                ws_mut.suppress_external_fg_until_ms = now_ms.saturating_add(250);
            }
            let stowed = self.stash_windows_honoring_origins(&rec.monitor_device, &[hwnd], None, false);
            if let Some(ws_mut) = self.workspaces.get_mut(&rec.monitor_device) {
                ws_mut.last_stowed_stage = stowed;
            }
        } else {
            let Some(ws_mut) = self.workspaces.get_mut(&rec.monitor_device) else {
                return Vec::new();
            };
            ws_mut.active_stage = None;
            ws_mut.last_stowed_stage = Some(active_sid);
            ws_mut.suppress_external_fg_until_ms = now_ms.saturating_add(250);
            ws_mut.push_sidebar_front(active_sid);
        }
        let full = self.expand_with_popups(&[hwnd]);
        vec![
            StageEffect::MarkSelfMutation(full.clone()),
            StageEffect::CloakWindowGroup {
                monitor: rec.monitor_device,
                hwnds: full,
            },
        ]
    }

    /// Records the source monitor and pre-drag bounds when a window drag begins.
    pub fn on_move_size_started(&mut self, hwnd: isize, pre_drag_rect_dip: Rect2D) {
        if let Some(rec) = self.windows.get_mut(&hwnd) {
            rec.pre_drag_rect_dip = Some(pre_drag_rect_dip);
            self.move_contexts.insert(
                hwnd,
                StageMoveContext {
                    hwnd,
                    src_monitor: rec.monitor_device.clone(),
                    pre_drag_rect_dip,
                },
            );
        }
    }

    /// Completes drag-end assuming move-only drag (`is_resizing = false`).
    pub fn on_move_size_ended(
        &mut self,
        hwnd: isize,
        dst_monitor: &str,
        dst_dpi_scale: f32,
        cursor_dip: (f32, f32),
        final_rect_dip: Rect2D,
        layout_hint: Option<&MonitorStageLayoutHint>,
    ) -> Vec<StageEffect> {
        self.on_move_size_ended_with_resize_flag(
            hwnd,
            dst_monitor,
            dst_dpi_scale,
            cursor_dip,
            final_rect_dip,
            layout_hint,
            false,
        )
    }

    /// Completes drag-end with explicit border-resize exemption (`is_resizing`): only pure window
    /// drags absorbed into the sidebar zone join/split groups (and restore pre-drag bounds).
    #[allow(clippy::too_many_arguments)]
    pub fn on_move_size_ended_with_resize_flag(
        &mut self,
        hwnd: isize,
        dst_monitor: &str,
        dst_dpi_scale: f32,
        cursor_dip: (f32, f32),
        final_rect_dip: Rect2D,
        layout_hint: Option<&MonitorStageLayoutHint>,
        is_resizing: bool,
    ) -> Vec<StageEffect> {
        let (in_snap_band, target_slot) = match layout_hint {
            Some(hint)
                if hint.device == dst_monitor
                    && is_inside_sidebar_snap_band(hint.work_rect_dip, hint.edge, cursor_dip.0) =>
            {
                let slot = hint
                    .slot_rects_dip
                    .iter()
                    .position(|r| r.contains(cursor_dip.0, cursor_dip.1));
                (true, slot)
            }
            _ => (false, None),
        };
        self.on_move_size_ended_with_explicit_drop(
            hwnd,
            dst_monitor,
            dst_dpi_scale,
            final_rect_dip,
            in_snap_band,
            target_slot,
            is_resizing,
        )
    }

    /// Completes drag-end using pre-validated physical screen drop band & slot index.
    #[allow(clippy::too_many_arguments)]
    pub fn on_move_size_ended_with_explicit_drop(
        &mut self,
        hwnd: isize,
        dst_monitor: &str,
        dst_dpi_scale: f32,
        final_rect_dip: Rect2D,
        in_snap_band: bool,
        explicit_target_slot: Option<usize>,
        is_resizing: bool,
    ) -> Vec<StageEffect> {
        let move_ctx = self.move_contexts.remove(&hwnd);
        let Some(rec) = self.windows.get_mut(&hwnd) else {
            return Vec::new();
        };
        rec.desktop_rect_dip = final_rect_dip;
        let src_mon = move_ctx
            .as_ref()
            .map(|c| c.src_monitor.clone())
            .unwrap_or_else(|| rec.monitor_device.clone());
        let pre_drag_rect = move_ctx
            .as_ref()
            .map(|c| c.pre_drag_rect_dip)
            .or(rec.pre_drag_rect_dip)
            .unwrap_or(final_rect_dip);

        let mut effects = Vec::new();
        if dst_monitor != src_mon {
            effects.extend(self.move_window_across_monitors(
                hwnd,
                &src_mon,
                dst_monitor,
                dst_dpi_scale,
            ));
        }

        if !self.config.enabled || is_resizing || !in_snap_band {
            return effects;
        }

        if let Some(r) = self.windows.get_mut(&hwnd) {
            r.desktop_rect_dip = pre_drag_rect;
            r.pre_drag_rect_dip = None;
        }
        effects.push(StageEffect::RestorePreDragBounds {
            hwnd,
            rect_dip: pre_drag_rect,
        });
        effects.extend(self.detach_window_into_sidebar(hwnd, dst_monitor, explicit_target_slot));
        effects
    }

    /// Handles empty desktop wallpaper click (`move_px < 4.0`): toggles Desktop Reveal.
    pub fn on_desktop_wallpaper_click(
        &mut self,
        monitor: &str,
        pointer_move_px: f32,
    ) -> Vec<StageEffect> {
        if !self.config.enabled
            || !self.config.click_wallpaper_to_reveal_desktop
            || pointer_move_px >= STAGE_DESKTOP_REVEAL_MAX_MOVE_PX
        {
            return Vec::new();
        }
        let active_info = self.workspaces.get(monitor).and_then(|ws| {
            ws.active_stage.map(|aid| {
                let raw_back = ws.groups.get(&aid).map(|g| g.windows.clone()).unwrap_or_default();
                let raw_front = ws.groups.get(&aid).map(StageGroup::windows_front_to_back).unwrap_or_default();
                (aid, raw_back, raw_front)
            })
        });
        if let Some((active_sid, raw_back, raw_front)) = active_info {
            let dest_sid = if self.has_live_origin_target(monitor, &raw_back, Some(active_sid)) {
                if let Some(ws) = self.workspaces.get_mut(monitor) {
                    ws.active_stage = None;
                    ws.groups.remove(&active_sid);
                }
                self.stash_windows_honoring_origins(monitor, &raw_back, None, false)
            } else {
                if let Some(ws) = self.workspaces.get_mut(monitor) {
                    ws.active_stage = None;
                    ws.push_sidebar_front(active_sid);
                }
                Some(active_sid)
            };
            if let Some(ws) = self.workspaces.get_mut(monitor) {
                ws.desktop_revealed_stage = dest_sid;
                ws.last_stowed_stage = dest_sid;
                ws.transition_in_progress = true;
            }
            let hwnds = self.expand_with_popups(&raw_front);
            return vec![
                StageEffect::MarkSelfMutation(hwnds.clone()),
                StageEffect::BeginFlightTransition {
                    monitor: monitor.to_string(),
                    incoming_slot: None,
                    incoming_hwnds: Vec::new(),
                    outgoing_hwnds: hwnds,
                },
            ];
        }
        let recall = self.workspaces.get_mut(monitor).and_then(|ws| {
            let candidate = ws
                .desktop_revealed_stage
                .take()
                .or_else(|| ws.last_stowed_stage.take())
                .or_else(|| ws.sidebar_lru.front().copied());
            candidate.and_then(|saved_sid| {
                if ws.groups.contains_key(&saved_sid) {
                    let slot = ws.sidebar_lru.iter().position(|&id| id == saved_sid);
                    Some((saved_sid, slot))
                } else {
                    None
                }
            })
        });
        if let Some((saved_sid, slot)) = recall {
            return self.switch_monitor_to_stage(monitor, saved_sid, slot, true);
        }
        Vec::new()
    }

    /// Prunes dead windows inside `sid` before activation and removes empty ghost groups cleanly.
    pub fn retain_alive_windows_in_group(
        &mut self,
        monitor: &str,
        sid: StageId,
        mut is_alive: impl FnMut(isize, u32) -> bool,
    ) -> Vec<isize> {
        let candidates: Vec<(isize, u32)> = {
            let Some(ws) = self.workspaces.get(monitor) else {
                return Vec::new();
            };
            let Some(g) = ws.groups.get(&sid) else {
                return Vec::new();
            };
            g.windows
                .iter()
                .map(|&h| (h, self.windows.get(&h).map_or(0, |r| r.owner_pid)))
                .collect()
        };
        let dead: Vec<isize> = candidates
            .into_iter()
            .filter(|&(h, pid)| !is_alive(h, pid))
            .map(|(h, _)| h)
            .collect();
        if dead.is_empty() {
            return Vec::new();
        }
        for &h in &dead {
            self.windows.remove(&h);
            self.move_contexts.remove(&h);
            self.self_mutations.remove(&h);
        }
        if let Some(ws) = self.workspaces.get_mut(monitor)
            && let Some(g) = ws.groups.get_mut(&sid)
        {
            g.windows.retain(|h| !dead.contains(h));
        }
        self.refresh_group_app_keys(monitor, sid);
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            ws.remove_empty_group(sid);
        }
        dead
    }

    /// Guards sidebar slot activation against dead ghost groups so clicking a vanished app removes
    /// its ghost card immediately WITHOUT hiding currently active desktop windows.
    pub fn activate_stage_on_monitor_checked(
        &mut self,
        monitor: &str,
        vis_slot_idx: usize,
        shift_held: bool,
        is_alive: impl FnMut(isize, u32) -> bool,
    ) -> (Vec<isize>, Vec<StageEffect>) {
        if !self.config.enabled {
            return (Vec::new(), Vec::new());
        }
        let target_sid = {
            let Some(ws) = self.workspaces.get(monitor) else {
                return (Vec::new(), Vec::new());
            };
            let Some(&sid) = ws.visible_sidebar_ids().get(vis_slot_idx) else {
                return (Vec::new(), Vec::new());
            };
            sid
        };
        let dead = self.retain_alive_windows_in_group(monitor, target_sid, is_alive);
        let still_exists = self
            .workspaces
            .get(monitor)
            .and_then(|ws| ws.groups.get(&target_sid))
            .is_some_and(|g| !g.is_empty());
        if !still_exists {
            return (dead, Vec::new());
        }
        let eff = if shift_held {
            self.merge_stage_into_active(monitor, target_sid)
        } else {
            let lru_pos = self
                .workspaces
                .get(monitor)
                .and_then(|ws| ws.sidebar_lru.iter().position(|&id| id == target_sid));
            self.switch_monitor_to_stage(monitor, target_sid, lru_pos, true)
        };
        (dead, eff)
    }

    /// Dock click stash for active foreground apps: folds the foreground app back into the
    /// sidebar via the unified Stage Manager 3D flight path (bypassing Dock Genie completely).
    pub fn eject_or_stash_active_app(
        &mut self,
        monitor: &str,
        app_key: &str,
        now_ms: u64,
    ) -> Vec<StageEffect> {
        if !self.config.enabled {
            return Vec::new();
        }
        let (active_sid, matching, all_len) = {
            let Some(ws) = self.workspaces.get(monitor) else {
                return Vec::new();
            };
            let Some(aid) = ws.active_stage else {
                return Vec::new();
            };
            let Some(g) = ws.groups.get(&aid) else {
                return Vec::new();
            };
            let matched: Vec<isize> = g
                .windows
                .iter()
                .copied()
                .filter(|h| self.windows.get(h).is_some_and(|r| r.app_key == app_key))
                .collect();
            (aid, matched, g.windows.len())
        };
        if matching.is_empty() {
            return Vec::new();
        }
        let use_origin = self.has_live_origin_target(monitor, &matching, Some(active_sid));
        let outgoing_hwnds = self.expand_with_popups(&matching);
        let dest_sid = if matching.len() >= all_len && use_origin {
            if let Some(ws) = self.workspaces.get_mut(monitor) {
                ws.active_stage = None;
                ws.desktop_revealed_stage = None;
                ws.groups.remove(&active_sid);
                ws.suppress_external_fg_until_ms = now_ms.saturating_add(250);
            }
            let dest = self.stash_windows_honoring_origins(monitor, &matching, None, false);
            if let Some(ws) = self.workspaces.get_mut(monitor) {
                ws.last_stowed_stage = dest;
            }
            dest
        } else if matching.len() >= all_len {
            if let Some(ws) = self.workspaces.get_mut(monitor) {
                ws.active_stage = None;
                ws.desktop_revealed_stage = None;
                ws.last_stowed_stage = Some(active_sid);
                ws.suppress_external_fg_until_ms = now_ms.saturating_add(250);
                ws.push_sidebar_front(active_sid);
                ws.clamp_scroll_offset();
            }
            Some(active_sid)
        } else {
            if let Some(ws) = self.workspaces.get_mut(monitor)
                && let Some(g) = ws.groups.get_mut(&active_sid)
            {
                g.windows.retain(|h| !matching.contains(h));
            }
            let dest = self.stash_windows_honoring_origins(monitor, &matching, None, false);
            self.refresh_group_app_keys(monitor, active_sid);
            dest
        };
        self.mark_transition_started(monitor, now_ms);
        self.enforce_disjoint_stage_invariant(monitor);
        let dst_vis_slot = dest_sid
            .and_then(|did| {
                self.workspaces
                    .get(monitor)
                    .and_then(|ws| ws.visible_sidebar_ids().iter().position(|&id| id == did))
            })
            .or(Some(0));
        vec![
            StageEffect::MarkSelfMutation(outgoing_hwnds.clone()),
            StageEffect::BeginFlightTransition {
                monitor: monitor.to_string(),
                incoming_slot: dst_vis_slot,
                incoming_hwnds: Vec::new(),
                outgoing_hwnds,
            },
        ]
    }

    /// Dock click integration when Stage Manager is active:
    /// - Normal click on a background app switches its group onto the stage.
    /// - `Alt + Click` pulls a running app's frontmost window directly into `active_stage`.
    pub fn on_dock_app_click(
        &mut self,
        monitor: &str,
        app_key: &str,
        alt_held: bool,
    ) -> Vec<StageEffect> {
        if !self.config.enabled || app_key.is_empty() {
            return Vec::new();
        }
        let bg_target = self.workspaces.get(monitor).and_then(|ws| {
            ws.sidebar_lru.iter().enumerate().find_map(|(pos, &sid)| {
                ws.groups
                    .get(&sid)
                    .is_some_and(|g| g.app_keys.iter().any(|k| k == app_key))
                    .then_some((sid, pos))
            })
        });
        if alt_held {
            return match bg_target {
                Some((sid, _)) => self.merge_stage_into_active(monitor, sid),
                None => Vec::new(),
            };
        }
        if let Some(active_focus) = self.promote_active_stage_app_frontmost(monitor, app_key) {
            return active_focus;
        }
        match bg_target {
            Some((target_sid, slot)) => {
                self.switch_monitor_to_stage(monitor, target_sid, Some(slot), false)
            }
            None => Vec::new(),
        }
    }

    /// Turns Stage Manager off and emits `ShowWindowGroup` effects to restore all cloaked groups.
    pub fn disable_all(&mut self) -> Vec<StageEffect> {
        self.config.enabled = false;
        let mut effects = Vec::new();
        let monitors: Vec<String> = self.workspaces.keys().cloned().collect();
        for mon in monitors {
            self.enforce_disjoint_stage_invariant(&mon);
            let Some(ws) = self.workspaces.get_mut(&mon) else {
                continue;
            };
            ws.desktop_revealed_stage = None;
            ws.transition_in_progress = false;
            ws.transition_started_ms = 0;
            let mut to_show = Vec::new();
            for &sid in &ws.sidebar_lru {
                if let Some(g) = ws.groups.get(&sid) {
                    to_show.extend_from_slice(&g.windows);
                }
            }
            let expanded = self.expand_with_popups(&to_show);
            if !expanded.is_empty() {
                effects.push(StageEffect::MarkSelfMutation(expanded.clone()));
                effects.push(StageEffect::ShowWindowGroup {
                    monitor: mon,
                    hwnds: expanded,
                    focus_hwnd: None,
                });
            }
        }
        effects
    }

    /// Enables Stage Manager and cloaks every background group outside each monitor's `active_stage`.
    pub fn enable_all(&mut self) -> Vec<StageEffect> {
        self.config.enabled = true;
        let mut effects = Vec::new();
        let monitors: Vec<String> = self.workspaces.keys().cloned().collect();
        for mon in monitors {
            self.enforce_disjoint_stage_invariant(&mon);
            let Some(ws) = self.workspaces.get_mut(&mon) else {
                continue;
            };
            if ws.active_stage.is_none()
                && let Some(first) = ws.sidebar_lru.pop_front()
            {
                ws.active_stage = Some(first);
            }
            let mut to_cloak = Vec::new();
            for &sid in &ws.sidebar_lru {
                if Some(sid) != ws.active_stage
                    && let Some(g) = ws.groups.get(&sid)
                {
                    to_cloak.extend_from_slice(&g.windows);
                }
            }
            let expanded = self.expand_with_popups(&to_cloak);
            if !expanded.is_empty() {
                effects.push(StageEffect::MarkSelfMutation(expanded.clone()));
                effects.push(StageEffect::CloakWindowGroup {
                    monitor: mon,
                    hwnds: expanded,
                });
            }
        }
        effects
    }

    pub(super) fn switch_monitor_to_stage(
        &mut self,
        monitor: &str,
        target_sid: StageId,
        vacated_slot_idx: Option<usize>,
        in_place_swap: bool,
    ) -> Vec<StageEffect> {
        let Some(prep) =
            self.prepare_switch_outgoing(monitor, target_sid, vacated_slot_idx, in_place_swap)
        else {
            return Vec::new();
        };
        let (prev_active, routed_to_origin, target_pos, outgoing_raw) = (
            prep.prev_active,
            prep.routed_to_origin,
            prep.target_pos,
            prep.outgoing_raw,
        );
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        ws.desktop_revealed_stage = None;
        if !routed_to_origin {
            ws.sidebar_lru.retain(|&id| id != target_sid);
            if let Some(old_sid) = prev_active {
                ws.sidebar_lru.retain(|&id| id != old_sid);
                if in_place_swap {
                    let insert_idx = vacated_slot_idx
                        .or(target_pos)
                        .unwrap_or(0)
                        .min(ws.sidebar_lru.len());
                    ws.sidebar_lru.insert(insert_idx, old_sid);
                } else {
                    ws.sidebar_lru.push_front(old_sid);
                    ws.scroll_offset = 0;
                }
            }
            ws.active_stage = Some(target_sid);
        }
        ws.transition_in_progress = true;
        self.enforce_disjoint_stage_invariant(monitor);

        let Some(ws) = self.workspaces.get(monitor) else {
            return Vec::new();
        };
        let vis_incoming_slot = if in_place_swap {
            vacated_slot_idx
                .or(target_pos)
                .and_then(|pos| pos.checked_sub(ws.scroll_offset))
                .filter(|&v| v < super::fsm_types::STAGE_SIDEBAR_MAX_VISIBLE_GROUPS)
        } else if prev_active.is_some() && !routed_to_origin {
            Some(0)
        } else {
            target_pos
                .and_then(|pos| pos.checked_sub(ws.scroll_offset))
                .filter(|&v| v < super::fsm_types::STAGE_SIDEBAR_MAX_VISIBLE_GROUPS)
        };
        let incoming_raw = ws
            .groups
            .get(&target_sid)
            .map(StageGroup::windows_front_to_back)
            .unwrap_or_default();

        let incoming_hwnds = self.expand_with_popups(&incoming_raw);
        let outgoing_hwnds = self.expand_with_popups(&outgoing_raw);
        let mut all_mut = incoming_hwnds.clone();
        all_mut.extend_from_slice(&outgoing_hwnds);
        vec![
            StageEffect::MarkSelfMutation(all_mut),
            StageEffect::BeginFlightTransition {
                monitor: monitor.to_string(),
                incoming_slot: vis_incoming_slot,
                incoming_hwnds,
                outgoing_hwnds,
            },
        ]
    }

    pub(super) fn merge_stage_into_active(
        &mut self,
        monitor: &str,
        src_sid: StageId,
    ) -> Vec<StageEffect> {
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        let Some(active_sid) = ws.active_stage else {
            return self.switch_monitor_to_stage(monitor, src_sid, None, false);
        };
        if active_sid == src_sid {
            return Vec::new();
        }
        let Some(src_group) = ws.groups.remove(&src_sid) else {
            return Vec::new();
        };
        ws.sidebar_lru.retain(|&id| id != src_sid);
        ws.desktop_revealed_stage = None;
        ws.last_stowed_stage = None;
        ws.transition_in_progress = true;
        let incoming_raw = src_group.windows_front_to_back();
        let incoming_copy = src_group.windows.clone();
        let existing_active_hwnds = ws
            .groups
            .get(&active_sid)
            .map(|g| g.windows.clone())
            .unwrap_or_default();
        if let Some(active) = ws.groups.get_mut(&active_sid) {
            for h in &src_group.windows {
                if !active.contains_hwnd(*h) {
                    active.windows.push(*h);
                }
            }
            for k in src_group.app_keys {
                if !active.app_keys.contains(&k) {
                    active.app_keys.push(k);
                }
            }
        }
        self.enforce_disjoint_stage_invariant(monitor);
        self.clear_origin_stage_ids(&incoming_copy);

        let mut effects = Vec::new();
        let mut occupied_origins: Vec<(f32, f32)> = existing_active_hwnds
            .iter()
            .filter_map(|h| self.windows.get(h))
            .map(|r| (r.desktop_rect_dip.left, r.desktop_rect_dip.top))
            .collect();
        for &h in &incoming_raw {
            if let Some(rec) = self.windows.get_mut(&h) {
                let overlaps = occupied_origins.iter().any(|&(ox, oy)| {
                    (rec.desktop_rect_dip.left - ox).abs() < 12.0
                        && (rec.desktop_rect_dip.top - oy).abs() < 12.0
                });
                if overlaps {
                    let nudged = Rect2D::from_xywh(
                        rec.desktop_rect_dip.left + 28.0,
                        rec.desktop_rect_dip.top + 24.0,
                        rec.desktop_rect_dip.width(),
                        rec.desktop_rect_dip.height(),
                    );
                    rec.desktop_rect_dip = nudged;
                    effects.push(StageEffect::RestorePreDragBounds {
                        hwnd: h,
                        rect_dip: nudged,
                    });
                }
                occupied_origins.push((rec.desktop_rect_dip.left, rec.desktop_rect_dip.top));
            }
        }

        let incoming_hwnds = self.expand_with_popups(&incoming_raw);
        effects.push(StageEffect::MarkSelfMutation(incoming_hwnds.clone()));
        effects.push(StageEffect::BeginFlightTransition {
            monitor: monitor.to_string(),
            incoming_slot: None,
            incoming_hwnds,
            outgoing_hwnds: Vec::new(),
        });
        effects
    }

    pub(super) fn move_window_across_monitors(
        &mut self,
        hwnd: isize,
        src_mon: &str,
        dst_mon: &str,
        dst_dpi_scale: f32,
    ) -> Vec<StageEffect> {
        let app_key = self
            .windows
            .get_mut(&hwnd)
            .map(|rec| {
                rec.monitor_device = dst_mon.to_string();
                rec.dpi_scale = dst_dpi_scale;
                rec.origin_stage_id = None;
                rec.app_key.clone()
            })
            .unwrap_or_default();

        let mut was_cloaked_in_src_sidebar = false;
        if let Some(src_ws) = self.workspaces.get_mut(src_mon)
            && let Some(src_gid) = src_ws.find_group_for_hwnd(hwnd)
        {
            was_cloaked_in_src_sidebar =
                self.config.enabled && src_ws.active_stage != Some(src_gid);
            if let Some(g) = src_ws.groups.get_mut(&src_gid) {
                g.windows.retain(|&h| h != hwnd);
            }
            self.refresh_group_app_keys(src_mon, src_gid);
            if let Some(src_ws) = self.workspaces.get_mut(src_mon) {
                src_ws.remove_empty_group(src_gid);
            }
        }

        let dst_active_sid = self.workspaces.get(dst_mon).and_then(|ws| ws.active_stage);
        let sid = if let Some(active) = dst_active_sid {
            active
        } else {
            let new_id = self.alloc_stage_id();
            let dst_ws = self
                .workspaces
                .entry(dst_mon.to_string())
                .or_insert_with(|| MonitorWorkspace::new(dst_mon.to_string()));
            dst_ws.groups.insert(
                new_id,
                StageGroup {
                    id: new_id,
                    app_keys: Vec::new(),
                    windows: Vec::new(),
                },
            );
            dst_ws.active_stage = Some(new_id);
            new_id
        };
        let dst_ws = self
            .workspaces
            .entry(dst_mon.to_string())
            .or_insert_with(|| MonitorWorkspace::new(dst_mon.to_string()));
        if let Some(g) = dst_ws.groups.get_mut(&sid) {
            if !g.contains_hwnd(hwnd) {
                g.windows.push(hwnd);
            }
            if !app_key.is_empty() && !g.app_keys.contains(&app_key) {
                g.app_keys.push(app_key);
            }
        }
        self.enforce_disjoint_stage_invariant(dst_mon);
        let mut out = vec![StageEffect::RefreshMonitorDpi {
            hwnd,
            monitor: dst_mon.to_string(),
            dpi_scale: dst_dpi_scale,
        }];
        if was_cloaked_in_src_sidebar {
            let expanded = self.expand_with_popups(&[hwnd]);
            out.push(StageEffect::MarkSelfMutation(expanded.clone()));
            out.push(StageEffect::ShowWindowGroup {
                monitor: dst_mon.to_string(),
                hwnds: expanded,
                focus_hwnd: Some(hwnd),
            });
        }
        out
    }

    pub(super) fn detach_window_into_sidebar(
        &mut self,
        hwnd: isize,
        monitor: &str,
        target_slot: Option<usize>,
    ) -> Vec<StageEffect> {
        let app_key = self
            .windows
            .get(&hwnd)
            .map(|r| r.app_key.clone())
            .unwrap_or_default();
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        let Some(src_sid) = ws.find_group_for_hwnd(hwnd) else {
            return Vec::new();
        };
        let was_active = ws.active_stage == Some(src_sid);
        if let Some(g) = ws.groups.get_mut(&src_sid) {
            g.windows.retain(|&h| h != hwnd);
        }
        self.refresh_group_app_keys(monitor, src_sid);
        let mut src_became_empty = false;
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            src_became_empty = ws.groups.get(&src_sid).is_some_and(StageGroup::is_empty);
            ws.remove_empty_group(src_sid);
        }

        let target_sid_opt = target_slot.and_then(|idx| {
            self.workspaces
                .get(monitor)
                .and_then(|ws| ws.visible_sidebar_ids().get(idx).copied())
        });
        let dst_sid = if let Some(existing) = target_sid_opt {
            existing
        } else {
            let new_sid = self.alloc_stage_id();
            let Some(ws) = self.workspaces.get_mut(monitor) else {
                return Vec::new();
            };
            ws.groups.insert(
                new_sid,
                StageGroup {
                    id: new_sid,
                    app_keys: Vec::new(),
                    windows: Vec::new(),
                },
            );
            ws.push_sidebar_front(new_sid);
            new_sid
        };

        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        if was_active && src_became_empty {
            ws.active_stage = None;
            ws.last_stowed_stage = Some(dst_sid);
        }
        if let Some(g) = ws.groups.get_mut(&dst_sid) {
            if !g.contains_hwnd(hwnd) {
                g.windows.push(hwnd);
            }
            if !app_key.is_empty() && !g.app_keys.contains(&app_key) {
                g.app_keys.push(app_key);
            }
        }
        let dst_slot_pos = ws
            .visible_sidebar_ids()
            .iter()
            .position(|&id| id == dst_sid);
        self.enforce_disjoint_stage_invariant(monitor);
        let expanded = self.expand_with_popups(&[hwnd]);
        vec![
            StageEffect::MarkSelfMutation(expanded.clone()),
            StageEffect::BeginFlightTransition {
                monitor: monitor.to_string(),
                incoming_slot: dst_slot_pos,
                incoming_hwnds: Vec::new(),
                outgoing_hwnds: expanded,
            },
        ]
    }

    pub(super) fn enforce_disjoint_stage_invariant(&mut self, monitor: &str) {
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return;
        };
        let mut owned: HashSet<isize> = HashSet::new();
        let active_id = ws.active_stage;

        if let Some(aid) = active_id {
            if let Some(g) = ws.groups.get_mut(&aid) {
                g.windows.retain(|h| owned.insert(*h));
            }
            if ws.groups.get(&aid).is_none_or(StageGroup::is_empty) {
                ws.active_stage = None;
                ws.groups.remove(&aid);
            }
            ws.sidebar_lru.retain(|&id| id != aid);
        }

        let mut seen_lru = HashSet::new();
        ws.sidebar_lru.retain(|id| seen_lru.insert(*id));
        let lru_snapshot: Vec<StageId> = ws.sidebar_lru.iter().copied().collect();
        for sid in lru_snapshot {
            if let Some(g) = ws.groups.get_mut(&sid) {
                g.windows.retain(|h| owned.insert(*h));
            }
            if ws.groups.get(&sid).is_none_or(StageGroup::is_empty) {
                ws.sidebar_lru.retain(|&id| id != sid);
                ws.groups.remove(&sid);
            }
        }

        let mut live_ids: HashSet<StageId> = ws.sidebar_lru.iter().copied().collect();
        if let Some(aid) = ws.active_stage {
            live_ids.insert(aid);
        }
        if let Some(did) = ws.desktop_revealed_stage {
            live_ids.insert(did);
        }
        ws.groups.retain(|id, g| live_ids.contains(id) && !g.is_empty());
        ws.clamp_scroll_offset();

        let refresh_ids: Vec<StageId> = ws.groups.keys().copied().collect();
        for gid in refresh_ids {
            self.refresh_group_app_keys(monitor, gid);
        }
    }

    pub(super) fn refresh_group_app_keys(&mut self, monitor: &str, gid: StageId) {
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        let hwnds = self
            .workspaces
            .get(monitor)
            .and_then(|ws| ws.groups.get(&gid))
            .map(|g| g.windows.clone())
            .unwrap_or_default();
        for h in hwnds {
            if let Some(rec) = self.windows.get(&h)
                && !rec.app_key.is_empty()
                && seen.insert(rec.app_key.clone())
            {
                keys.push(rec.app_key.clone());
            }
        }
        if let Some(ws) = self.workspaces.get_mut(monitor)
            && let Some(g) = ws.groups.get_mut(&gid)
        {
            g.app_keys = keys;
        }
    }

    pub(super) fn expand_with_popups(&self, hwnds: &[isize]) -> Vec<isize> {
        let mut out = Vec::with_capacity(hwnds.len());
        let mut seen = HashSet::new();
        for &h in hwnds {
            if seen.insert(h) {
                out.push(h);
            }
            if let Some(rec) = self.windows.get(&h) {
                for &p in &rec.owned_popups {
                    if p != 0 && seen.insert(p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }
}

fn is_inside_sidebar_snap_band(
    work_rect_dip: Rect2D,
    edge: SidebarEdge,
    cursor_x_dip: f32,
) -> bool {
    match edge {
        SidebarEdge::Left => cursor_x_dip <= work_rect_dip.left + STAGE_DOCK_SNAP_BAND_DIP,
        SidebarEdge::Right => cursor_x_dip >= work_rect_dip.right - STAGE_DOCK_SNAP_BAND_DIP,
    }
}
