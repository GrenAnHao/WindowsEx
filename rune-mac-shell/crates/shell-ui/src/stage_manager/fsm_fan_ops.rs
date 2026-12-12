//! Origin-stage reunion memory, single-window extraction from expanded sidebar fan groups,
//! and same-side sidebar drag merge / split / reorder transitions (1:1 with `macos_3d_1.html`).

use super::fsm::StageManagerEngine;
use super::fsm_types::{
    STAGE_SIDEBAR_MAX_VISIBLE_GROUPS, StageEffect, StageGroup, StageId,
};

pub(super) struct SwitchOutgoingPrep {
    pub(super) prev_active: Option<StageId>,
    pub(super) routed_to_origin: bool,
    pub(super) target_pos: Option<usize>,
    pub(super) outgoing_raw: Vec<isize>,
}

impl StageManagerEngine {
    /// Stashes `hwnds_back_to_front` into `monitor`'s sidebar while honoring any live
    /// `origin_stage_id` so single-extracted windows automatically return to their original group.
    pub(super) fn stash_windows_honoring_origins(
        &mut self,
        monitor: &str,
        hwnds_back_to_front: &[isize],
        vacated_slot: Option<usize>,
        in_place_swap: bool,
    ) -> Option<StageId> {
        if hwnds_back_to_front.is_empty() {
            return None;
        }
        let mut remaining_new_group = Vec::new();
        let mut primary_dest = None;
        let mut touched_groups = Vec::new();

        for &h in hwnds_back_to_front {
            let orig_opt = self.windows.get(&h).and_then(|r| r.origin_stage_id);
            let can_rejoin = orig_opt.and_then(|orig_sid| {
                let ws = self.workspaces.get(monitor)?;
                if ws.sidebar_lru.contains(&orig_sid) && ws.groups.contains_key(&orig_sid) {
                    Some(orig_sid)
                } else {
                    None
                }
            });
            if let Some(orig_sid) = can_rejoin {
                if let Some(ws) = self.workspaces.get_mut(monitor)
                    && let Some(g) = ws.groups.get_mut(&orig_sid)
                    && !g.contains_hwnd(h)
                {
                    g.windows.push(h);
                }
                if let Some(rec) = self.windows.get_mut(&h) {
                    rec.origin_stage_id = None;
                }
                touched_groups.push(orig_sid);
                primary_dest = Some(orig_sid);
            } else {
                remaining_new_group.push(h);
            }
        }

        for sid in touched_groups {
            self.refresh_group_app_keys(monitor, sid);
        }

        if !remaining_new_group.is_empty() {
            let new_sid = self.alloc_stage_id();
            let ws = self.workspaces.get_mut(monitor)?;
            ws.groups.insert(
                new_sid,
                StageGroup {
                    id: new_sid,
                    app_keys: Vec::new(),
                    windows: remaining_new_group.clone(),
                },
            );
            if in_place_swap {
                let idx = vacated_slot.unwrap_or(0).min(ws.sidebar_lru.len());
                ws.sidebar_lru.insert(idx, new_sid);
            } else {
                ws.push_sidebar_front(new_sid);
            }
            for &h in &remaining_new_group {
                if let Some(rec) = self.windows.get_mut(&h) {
                    rec.origin_stage_id = None;
                }
            }
            self.refresh_group_app_keys(monitor, new_sid);
            primary_dest = Some(new_sid);
        }

        self.enforce_disjoint_stage_invariant(monitor);
        primary_dest
    }

    /// Routes outgoing `old_sid` windows back to their `origin_stage_id` when live; returns
    /// `Some((routed_to_origin, outgoing_raw_front_to_back))` or `None` if monitor/target invalid.
    pub(super) fn prepare_switch_outgoing(
        &mut self,
        monitor: &str,
        target_sid: StageId,
        vacated_slot_idx: Option<usize>,
        in_place_swap: bool,
    ) -> Option<SwitchOutgoingPrep> {
        let (prev_active, target_pos, target_hwnds, old_hwnds) = {
            let ws = self.workspaces.get(monitor)?;
            if !ws.groups.contains_key(&target_sid) || ws.active_stage == Some(target_sid) {
                return None;
            }
            let pos = ws.sidebar_lru.iter().position(|&id| id == target_sid);
            let th = ws
                .groups
                .get(&target_sid)
                .map(|g| g.windows.clone())
                .unwrap_or_default();
            let oh = ws
                .active_stage
                .and_then(|aid| ws.groups.get(&aid))
                .map(|g| g.windows.clone())
                .unwrap_or_default();
            (ws.active_stage, pos, th, oh)
        };
        self.clear_origin_stage_ids(&target_hwnds);
        let outgoing_front: Vec<isize> = old_hwnds.iter().copied().rev().collect();
        let routed = prev_active.is_some()
            && self.has_live_origin_target(monitor, &old_hwnds, Some(target_sid));
        if routed {
            if let (Some(old_sid), Some(ws)) = (prev_active, self.workspaces.get_mut(monitor)) {
                ws.sidebar_lru.retain(|&id| id != target_sid);
                ws.active_stage = Some(target_sid);
                ws.groups.remove(&old_sid);
            }
            let _ = self.stash_windows_honoring_origins(
                monitor,
                &old_hwnds,
                vacated_slot_idx.or(target_pos),
                in_place_swap,
            );
        }
        Some(SwitchOutgoingPrep {
            prev_active,
            routed_to_origin: routed,
            target_pos,
            outgoing_raw: outgoing_front,
        })
    }

    /// Returns `true` when any HWND in `hwnds` currently carries a live `origin_stage_id` still
    /// present in `sidebar_lru` (and distinct from `excluded_sid`).
    pub(super) fn has_live_origin_target(
        &self,
        monitor: &str,
        hwnds: &[isize],
        excluded_sid: Option<StageId>,
    ) -> bool {
        let Some(ws) = self.workspaces.get(monitor) else {
            return false;
        };
        hwnds.iter().any(|h| {
            self.windows
                .get(h)
                .and_then(|r| r.origin_stage_id)
                .is_some_and(|orig| {
                    Some(orig) != excluded_sid
                        && ws.sidebar_lru.contains(&orig)
                        && ws.groups.contains_key(&orig)
                })
        })
    }

    /// Clears `origin_stage_id` on every HWND in `hwnds` (called on whole-group activation or
    /// drag-merge into the foreground stage).
    pub(super) fn clear_origin_stage_ids(&mut self, hwnds: &[isize]) {
        for &h in hwnds {
            if let Some(rec) = self.windows.get_mut(&h) {
                rec.origin_stage_id = None;
            }
        }
    }

    /// Activates ONE specific child window (`target_hwnd`) out of an expanded multi-window group,
    /// leaving sibling windows in place and recording `origin_stage_id = src_sid` for reunion.
    pub fn activate_single_window_from_stage_checked(
        &mut self,
        monitor: &str,
        vis_slot_idx: usize,
        target_hwnd: isize,
        shift_held: bool,
        is_alive: impl FnMut(isize, u32) -> bool,
    ) -> (Vec<isize>, Vec<StageEffect>) {
        if !self.config.enabled {
            return (Vec::new(), Vec::new());
        }
        let Some(src_sid) = self
            .workspaces
            .get(monitor)
            .and_then(|ws| ws.visible_sidebar_ids().get(vis_slot_idx).copied())
        else {
            return (Vec::new(), Vec::new());
        };
        let dead = self.retain_alive_windows_in_group(monitor, src_sid, is_alive);
        let group_state = self
            .workspaces
            .get(monitor)
            .and_then(|ws| ws.groups.get(&src_sid))
            .map(|g| (g.windows.len(), g.contains_hwnd(target_hwnd)));
        let Some((len, contains)) = group_state else {
            return (dead, Vec::new());
        };
        if len <= 1 || !contains {
            let eff = if shift_held {
                self.merge_stage_into_active(monitor, src_sid)
            } else {
                let lru_pos = self
                    .workspaces
                    .get(monitor)
                    .and_then(|ws| ws.sidebar_lru.iter().position(|&id| id == src_sid));
                self.switch_monitor_to_stage(monitor, src_sid, lru_pos, true)
            };
            return (dead, eff);
        }

        if let Some(ws) = self.workspaces.get_mut(monitor) {
            ws.desktop_revealed_stage = None;
            if let Some(g) = ws.groups.get_mut(&src_sid) {
                g.windows.retain(|&h| h != target_hwnd);
            }
        }
        self.refresh_group_app_keys(monitor, src_sid);

        if shift_held {
            let eff = self.extract_single_merge_into_active(monitor, vis_slot_idx, target_hwnd);
            return (dead, eff);
        }

        let outgoing_raw = self
            .workspaces
            .get_mut(monitor)
            .and_then(|ws| {
                ws.active_stage.take().and_then(|old_sid| {
                    ws.groups.remove(&old_sid).map(|g| g.windows)
                })
            })
            .unwrap_or_default();
        if !outgoing_raw.is_empty() {
            let _ = self.stash_windows_honoring_origins(monitor, &outgoing_raw, None, false);
        }

        let new_sid = self.alloc_stage_id();
        let app_key = self
            .windows
            .get(&target_hwnd)
            .map(|r| r.app_key.clone())
            .unwrap_or_default();
        if let Some(rec) = self.windows.get_mut(&target_hwnd) {
            rec.origin_stage_id = Some(src_sid);
        }
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            ws.groups.insert(
                new_sid,
                StageGroup {
                    id: new_sid,
                    app_keys: if app_key.is_empty() {
                        Vec::new()
                    } else {
                        vec![app_key]
                    },
                    windows: vec![target_hwnd],
                },
            );
            ws.active_stage = Some(new_sid);
            ws.transition_in_progress = true;
        }
        self.enforce_disjoint_stage_invariant(monitor);

        let incoming_hwnds = self.expand_with_popups(&[target_hwnd]);
        let outgoing_front: Vec<isize> = outgoing_raw.into_iter().rev().collect();
        let outgoing_hwnds = self.expand_with_popups(&outgoing_front);
        let mut all_mut = incoming_hwnds.clone();
        all_mut.extend_from_slice(&outgoing_hwnds);
        let eff = vec![
            StageEffect::MarkSelfMutation(all_mut),
            StageEffect::BeginFlightTransition {
                monitor: monitor.to_string(),
                incoming_slot: Some(vis_slot_idx),
                incoming_hwnds,
                outgoing_hwnds,
            },
        ];
        (dead, eff)
    }

    fn extract_single_merge_into_active(
        &mut self,
        monitor: &str,
        vis_slot_idx: usize,
        target_hwnd: isize,
    ) -> Vec<StageEffect> {
        let app_key = self
            .windows
            .get_mut(&target_hwnd)
            .map(|rec| {
                rec.origin_stage_id = None;
                rec.app_key.clone()
            })
            .unwrap_or_default();
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        let active_sid = match ws.active_stage {
            Some(aid) => aid,
            None => {
                let new_sid = self.alloc_stage_id();
                let Some(ws_mut) = self.workspaces.get_mut(monitor) else {
                    return Vec::new();
                };
                ws_mut.groups.insert(
                    new_sid,
                    StageGroup {
                        id: new_sid,
                        app_keys: Vec::new(),
                        windows: Vec::new(),
                    },
                );
                ws_mut.active_stage = Some(new_sid);
                new_sid
            }
        };
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        ws.transition_in_progress = true;
        if let Some(g) = ws.groups.get_mut(&active_sid) {
            if !g.contains_hwnd(target_hwnd) {
                g.windows.push(target_hwnd);
            }
            if !app_key.is_empty() && !g.app_keys.contains(&app_key) {
                g.app_keys.push(app_key);
            }
        }
        self.enforce_disjoint_stage_invariant(monitor);
        let incoming_hwnds = self.expand_with_popups(&[target_hwnd]);
        vec![
            StageEffect::MarkSelfMutation(incoming_hwnds.clone()),
            StageEffect::BeginFlightTransition {
                monitor: monitor.to_string(),
                incoming_slot: Some(vis_slot_idx),
                incoming_hwnds,
                outgoing_hwnds: Vec::new(),
            },
        ]
    }

    /// Merges a whole sidebar group (`single_hwnd = None`) or one child window (`Some(h)`)
    /// into another visible sidebar slot `dst_slot`.
    pub fn merge_sidebar_window_into_slot(
        &mut self,
        monitor: &str,
        src_slot: usize,
        single_hwnd: Option<isize>,
        dst_slot: usize,
    ) -> Vec<StageEffect> {
        if !self.config.enabled || src_slot == dst_slot {
            return Vec::new();
        }
        let Some(ws) = self.workspaces.get(monitor) else {
            return Vec::new();
        };
        let vis = ws.visible_sidebar_ids();
        let (Some(&src_sid), Some(&dst_sid)) = (vis.get(src_slot), vis.get(dst_slot)) else {
            return Vec::new();
        };
        if src_sid == dst_sid {
            return Vec::new();
        }
        let Some(h) = single_hwnd else {
            let moved: Vec<isize> = ws
                .groups
                .get(&src_sid)
                .map(|g| g.windows.clone())
                .unwrap_or_default();
            self.clear_origin_stage_ids(&moved);
            return self.merge_sidebar_slots(monitor, src_slot, dst_slot);
        };
        if !ws.groups.get(&src_sid).is_some_and(|g| g.contains_hwnd(h)) {
            return Vec::new();
        }
        if let Some(ws_mut) = self.workspaces.get_mut(monitor) {
            if let Some(src_g) = ws_mut.groups.get_mut(&src_sid) {
                src_g.windows.retain(|&w| w != h);
            }
            if let Some(dst_g) = ws_mut.groups.get_mut(&dst_sid)
                && !dst_g.contains_hwnd(h)
            {
                dst_g.windows.push(h);
            }
            ws_mut.remove_empty_group(src_sid);
        }
        if let Some(rec) = self.windows.get_mut(&h) {
            rec.origin_stage_id = None;
        }
        self.enforce_disjoint_stage_invariant(monitor);
        Vec::new()
    }

    /// Splits a single child window out of a multi-window group into its own sidebar group at `gap_insert_vis_idx`.
    pub fn split_sidebar_window_to_gap(
        &mut self,
        monitor: &str,
        src_slot: usize,
        single_hwnd: isize,
        gap_insert_vis_idx: usize,
    ) {
        if !self.config.enabled {
            return;
        }
        let Some((src_sid, insert_lru_idx, src_len, contains)) =
            self.workspaces.get(monitor).and_then(|ws| {
                let vis = ws.visible_sidebar_ids();
                let sid = *vis.get(src_slot)?;
                let g = ws.groups.get(&sid)?;
                let max_off = ws
                    .sidebar_lru
                    .len()
                    .saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
                let off = ws.scroll_offset.min(max_off);
                let idx = (off + gap_insert_vis_idx).min(ws.sidebar_lru.len());
                Some((sid, idx, g.windows.len(), g.contains_hwnd(single_hwnd)))
            })
        else {
            return;
        };
        if !contains {
            return;
        }
        if src_len <= 1 {
            self.reorder_sidebar_slot_to_gap(monitor, src_slot, gap_insert_vis_idx);
            return;
        }
        let new_sid = self.alloc_stage_id();
        let app_key = self
            .windows
            .get_mut(&single_hwnd)
            .map(|r| {
                r.origin_stage_id = None;
                r.app_key.clone()
            })
            .unwrap_or_default();
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            if let Some(src_g) = ws.groups.get_mut(&src_sid) {
                src_g.windows.retain(|&w| w != single_hwnd);
            }
            ws.groups.insert(
                new_sid,
                StageGroup {
                    id: new_sid,
                    app_keys: if app_key.is_empty() {
                        Vec::new()
                    } else {
                        vec![app_key]
                    },
                    windows: vec![single_hwnd],
                },
            );
            let idx = insert_lru_idx.min(ws.sidebar_lru.len());
            ws.sidebar_lru.insert(idx, new_sid);
        }
        self.enforce_disjoint_stage_invariant(monitor);
    }

    /// Reorders a sidebar group vertically to `gap_insert_vis_idx` on `monitor`.
    pub fn reorder_sidebar_slot_to_gap(
        &mut self,
        monitor: &str,
        src_slot: usize,
        gap_insert_vis_idx: usize,
    ) {
        if !self.config.enabled {
            return;
        }
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return;
        };
        let Some(old_lru_idx) = ws.visible_slot_to_lru_index(src_slot) else {
            return;
        };
        let max_off = ws
            .sidebar_lru
            .len()
            .saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        let off = ws.scroll_offset.min(max_off);
        let raw_dst = (off + gap_insert_vis_idx).min(ws.sidebar_lru.len());
        let Some(sid) = ws.sidebar_lru.remove(old_lru_idx) else {
            return;
        };
        let adj = if raw_dst > old_lru_idx {
            raw_dst.saturating_sub(1)
        } else {
            raw_dst
        };
        let target = adj.min(ws.sidebar_lru.len());
        ws.sidebar_lru.insert(target, sid);
        self.enforce_disjoint_stage_invariant(monitor);
    }

    /// Pulls either a single child window (`Some(h)`) or a whole group (`None`) from sidebar to active desktop stage.
    pub fn drag_sidebar_window_out_to_desktop(
        &mut self,
        monitor: &str,
        src_slot: usize,
        single_hwnd: Option<isize>,
    ) -> Vec<StageEffect> {
        if !self.config.enabled {
            return Vec::new();
        }
        let Some(single_h) = single_hwnd else {
            return self.drag_sidebar_slot_out(monitor, src_slot, 999.0);
        };
        let src_sid_and_len = self.workspaces.get(monitor).and_then(|ws| {
            let sid = *ws.visible_sidebar_ids().get(src_slot)?;
            let g = ws.groups.get(&sid)?;
            Some((sid, g.windows.len(), g.contains_hwnd(single_h)))
        });
        let Some((src_sid, len, contains)) = src_sid_and_len else {
            return Vec::new();
        };
        if !contains {
            return Vec::new();
        }
        if len <= 1 {
            return self.drag_sidebar_slot_out(monitor, src_slot, 999.0);
        }
        if let Some(ws) = self.workspaces.get_mut(monitor)
            && let Some(src_g) = ws.groups.get_mut(&src_sid)
        {
            src_g.windows.retain(|&w| w != single_h);
        }
        self.refresh_group_app_keys(monitor, src_sid);
        self.extract_single_merge_into_active(monitor, src_slot, single_h)
    }

    /// Promotes windows belonging to `app_key` inside `active_stage` to frontmost Z-order when
    /// already present on stage (e.g. Dock click on a companion app inside a mixed active group).
    pub(super) fn promote_active_stage_app_frontmost(
        &mut self,
        monitor: &str,
        app_key: &str,
    ) -> Option<Vec<StageEffect>> {
        let active_sid = self.workspaces.get(monitor)?.active_stage?;
        let matched: Vec<isize> = {
            let g = self.workspaces.get(monitor)?.groups.get(&active_sid)?;
            if !g.app_keys.iter().any(|k| k == app_key) {
                return None;
            }
            g.windows
                .iter()
                .copied()
                .filter(|h| self.windows.get(h).is_some_and(|r| r.app_key == app_key))
                .collect()
        };
        if matched.is_empty() {
            return None;
        }
        let all_ordered = {
            let ws = self.workspaces.get_mut(monitor)?;
            let g = ws.groups.get_mut(&active_sid)?;
            g.windows.retain(|h| !matched.contains(h));
            g.windows.extend_from_slice(&matched);
            g.windows.clone()
        };
        let focus = matched.last().copied();
        let expanded = self.expand_with_popups(&all_ordered);
        Some(vec![
            StageEffect::MarkSelfMutation(expanded.clone()),
            StageEffect::ShowWindowGroup {
                monitor: monitor.to_string(),
                hwnds: expanded,
                focus_hwnd: focus,
            },
        ])
    }

    /// Coalesces distinct background sidebar groups sharing an `app_key` when "All at Once"
    /// (`group_same_app_windows_together`) is toggled back on, keeping newer windows in front.
    pub(super) fn coalesce_same_app_sidebar_groups(&mut self, monitor: &str) {
        let lru_order: Vec<StageId> = match self.workspaces.get(monitor) {
            Some(ws) => ws.sidebar_lru.iter().copied().collect(),
            None => return,
        };
        let mut kept: Vec<StageId> = Vec::with_capacity(lru_order.len());
        let mut absorbed_hwnds: Vec<isize> = Vec::new();
        for sid in lru_order {
            let keys: Vec<String> = self
                .workspaces
                .get(monitor)
                .and_then(|ws| ws.groups.get(&sid))
                .map(|g| g.app_keys.clone())
                .unwrap_or_default();
            let target_earlier = kept.iter().copied().find(|earlier_id| {
                self.workspaces
                    .get(monitor)
                    .and_then(|ws| ws.groups.get(earlier_id))
                    .is_some_and(|eg| {
                        keys.iter()
                            .any(|k| !k.is_empty() && eg.app_keys.contains(k))
                    })
            });
            if let Some(dst_sid) = target_earlier {
                if let Some(ws) = self.workspaces.get_mut(monitor)
                    && let Some(src_g) = ws.groups.remove(&sid)
                {
                    ws.sidebar_lru.retain(|&id| id != sid);
                    absorbed_hwnds.extend_from_slice(&src_g.windows);
                    if let Some(dst_g) = ws.groups.get_mut(&dst_sid) {
                        let mut older_first = Vec::with_capacity(
                            src_g.windows.len() + dst_g.windows.len(),
                        );
                        for h in src_g.windows {
                            if !dst_g.contains_hwnd(h) {
                                older_first.push(h);
                            }
                        }
                        older_first.extend_from_slice(&dst_g.windows);
                        dst_g.windows = older_first;
                    }
                }
            } else {
                kept.push(sid);
            }
        }
        if !absorbed_hwnds.is_empty() {
            self.clear_origin_stage_ids(&absorbed_hwnds);
            self.enforce_disjoint_stage_invariant(monitor);
        }
    }
}
