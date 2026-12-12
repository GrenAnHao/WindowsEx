//! Deterministic per-monitor Stage Manager grouping state machine (`StageManagerEngine`).
//!
//! Pure Rust with zero Win32 dependencies: outputs declarative [`StageEffect`] instructions so
//! the Win32/DComp orchestrator executes zero-flicker cloak/uncloak, 3D flight transitions, and
//! Z-Order restoration cleanly.

use std::collections::{HashMap, HashSet};

pub use super::fsm_types::{
    MonitorStageLayoutHint, MonitorWorkspace, STAGE_DESKTOP_REVEAL_MAX_MOVE_PX,
    STAGE_DOCK_SNAP_BAND_DIP, STAGE_DRAG_OUT_MERGE_DIP, STAGE_FLIGHT_LANDING_GUARD_MS,
    STAGE_FLIGHT_START_GUARD_MS, STAGE_SELF_MUTATION_GUARD_MS, STAGE_SIDEBAR_MAX_VISIBLE_GROUPS,
    StageEffect, StageGroup, StageId, StageManagerConfig, StageMoveContext, StageWindowRecord,
};

/// Multi-monitor Stage Manager grouping & transition engine.
#[derive(Debug)]
pub struct StageManagerEngine {
    pub config: StageManagerConfig,
    next_stage_id: StageId,
    pub workspaces: HashMap<String, MonitorWorkspace>,
    pub windows: HashMap<isize, StageWindowRecord>,
    pub move_contexts: HashMap<isize, StageMoveContext>,
    pub(super) self_mutations: HashMap<isize, u64>,
}

impl Default for StageManagerEngine {
    fn default() -> Self {
        Self::new(StageManagerConfig::default())
    }
}

impl StageManagerEngine {
    pub fn new(config: StageManagerConfig) -> Self {
        Self {
            config,
            next_stage_id: 1,
            workspaces: HashMap::new(),
            windows: HashMap::new(),
            move_contexts: HashMap::new(),
            self_mutations: HashMap::new(),
        }
    }

    pub(super) fn alloc_stage_id(&mut self) -> StageId {
        let id = self.next_stage_id;
        self.next_stage_id += 1;
        id
    }

    /// Returns `true` when `hwnd` is registered in the managed Stage Manager window pool.
    #[inline]
    pub fn is_tracked(&self, hwnd: isize) -> bool {
        self.windows.contains_key(&hwnd)
    }

    /// Returns all tracked HWNDs belonging to process `pid`.
    pub fn hwnds_for_pid(&self, pid: u32) -> Vec<isize> {
        if pid == 0 {
            return Vec::new();
        }
        self.windows
            .iter()
            .filter_map(|(&hwnd, rec)| (rec.owner_pid == pid).then_some(hwnd))
            .collect()
    }

    /// Registers a `150 ms` echo-suppression window for `hwnds` before Win32 style/focus calls.
    pub fn mark_self_mutation(&mut self, hwnds: &[isize], now_ms: u64) {
        self.mark_self_mutation_for(hwnds, now_ms, STAGE_SELF_MUTATION_GUARD_MS);
    }

    /// Registers an explicit self-mutation suppression duration (`duration_ms`) for `hwnds`,
    /// preserving any existing later deadline.
    pub fn mark_self_mutation_for(&mut self, hwnds: &[isize], now_ms: u64, duration_ms: u64) {
        let expiry = now_ms.saturating_add(duration_ms);
        for &h in hwnds {
            if h != 0 {
                let entry = self.self_mutations.entry(h).or_insert(expiry);
                if expiry > *entry {
                    *entry = expiry;
                }
            }
        }
    }

    /// Records flight transition timestamp for external foreground echo self-healing.
    pub fn mark_transition_started(&mut self, monitor: &str, now_ms: u64) {
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            ws.transition_in_progress = true;
            ws.transition_started_ms = now_ms;
        }
    }

    /// Renews self-mutation echo suppression right before flight landing calls
    /// `reveal_incoming_group_atomically` + `SetForegroundWindow`, and clears
    /// `transition_in_progress`.
    pub fn on_flight_landing(&mut self, monitor: &str, incoming_hwnds: &[isize], now_ms: u64) {
        if let Some(ws) = self.workspaces.get_mut(monitor) {
            ws.transition_in_progress = false;
            ws.transition_started_ms = 0;
        }
        self.mark_self_mutation_for(incoming_hwnds, now_ms, STAGE_FLIGHT_LANDING_GUARD_MS);
        self.enforce_disjoint_stage_invariant(monitor);
    }

    /// Updates Stage Manager configuration live and reconciles desktop-reveal / same-app grouping.
    pub fn apply_config_update(&mut self, new_cfg: StageManagerConfig, now_ms: u64) -> Vec<StageEffect> {
        let prev_cfg = std::mem::replace(&mut self.config, new_cfg);
        let mut effects = Vec::new();
        if !self.config.enabled {
            return effects;
        }

        let monitors: Vec<String> = self.workspaces.keys().cloned().collect();
        if prev_cfg.click_wallpaper_to_reveal_desktop && !self.config.click_wallpaper_to_reveal_desktop {
            for mon in &monitors {
                let reveal_sid = self
                    .workspaces
                    .get_mut(mon)
                    .and_then(|ws| {
                        let sid = ws.desktop_revealed_stage.take()?;
                        if ws.active_stage.is_none() && ws.groups.contains_key(&sid) {
                            let slot = ws.sidebar_lru.iter().position(|&id| id == sid);
                            Some((sid, slot))
                        } else {
                            None
                        }
                    });
                if let Some((sid, slot)) = reveal_sid {
                    effects.extend(self.switch_monitor_to_stage(mon, sid, slot, true));
                }
            }
        }

        if !prev_cfg.group_same_app_windows_together && self.config.group_same_app_windows_together {
            for mon in &monitors {
                let matching_sids: Vec<StageId> = {
                    let Some(ws) = self.workspaces.get(mon) else {
                        continue;
                    };
                    let Some(active_sid) = ws.active_stage else {
                        self.coalesce_same_app_sidebar_groups(mon);
                        continue;
                    };
                    let Some(active_g) = ws.groups.get(&active_sid) else {
                        self.coalesce_same_app_sidebar_groups(mon);
                        continue;
                    };
                    ws.sidebar_lru
                        .iter()
                        .copied()
                        .filter(|sid| {
                            ws.groups.get(sid).is_some_and(|g| {
                                g.app_keys
                                    .iter()
                                    .any(|k| !k.is_empty() && active_g.app_keys.contains(k))
                            })
                        })
                        .collect()
                };
                for sid in matching_sids {
                    self.mark_transition_started(mon, now_ms);
                    effects.extend(self.merge_stage_into_active(mon, sid));
                }
                self.coalesce_same_app_sidebar_groups(mon);
            }
        }
        effects
    }

    /// Returns `true` while Windows echo events for `hwnd` are suppressed inside the `150 ms` guard.
    pub fn is_self_mutated(&mut self, hwnd: isize, now_ms: u64) -> bool {
        self.self_mutations.retain(|_, &mut exp| exp > now_ms);
        self.self_mutations.get(&hwnd).is_some_and(|&exp| exp > now_ms)
    }

    /// Ensures workspace for `device` exists and updates any tracked window records.
    pub fn upsert_window(&mut self, rec: StageWindowRecord) -> Vec<StageEffect> {
        let hwnd = rec.hwnd;
        let device = rec.monitor_device.clone();
        let app_key = rec.app_key.clone();
        let mut effects = Vec::new();

        if let Some(prev) = self.windows.get(&hwnd).cloned() {
            let mon_changed = prev.monitor_device != device;
            let mut merged = rec;
            if !mon_changed {
                merged.origin_stage_id = prev.origin_stage_id;
            }
            if merged.pre_drag_rect_dip.is_none() {
                merged.pre_drag_rect_dip = prev.pre_drag_rect_dip;
            }
            for p in prev.owned_popups {
                if p != 0 && !merged.owned_popups.contains(&p) {
                    merged.owned_popups.push(p);
                }
            }
            if merged.is_minimized
                && prev.desktop_rect_dip.width() >= 32.0
                && prev.desktop_rect_dip.height() >= 32.0
            {
                merged.desktop_rect_dip = prev.desktop_rect_dip;
            }
            let next_dpi = merged.dpi_scale;
            self.windows.insert(hwnd, merged);
            if mon_changed {
                effects.extend(self.move_window_across_monitors(
                    hwnd,
                    &prev.monitor_device,
                    &device,
                    next_dpi,
                ));
            }
            return effects;
        }

        self.windows.insert(hwnd, rec);
        let ws = self
            .workspaces
            .entry(device.clone())
            .or_insert_with(|| MonitorWorkspace::new(device.clone()));
        if !self.config.enabled {
            let sid = self.find_or_create_group_id_for_upsert(&device, &app_key);
            if let Some(ws) = self.workspaces.get_mut(&device)
                && let Some(g) = ws.groups.get_mut(&sid)
                && !g.contains_hwnd(hwnd)
            {
                g.windows.push(hwnd);
                if !g.app_keys.contains(&app_key) {
                    g.app_keys.push(app_key);
                }
            }
            self.enforce_disjoint_stage_invariant(&device);
            return effects;
        }

        if self.config.group_same_app_windows_together
            && !app_key.is_empty()
            && let Some(existing_sid) = ws.find_group_for_app(&app_key)
        {
            ws.desktop_revealed_stage = None;
            ws.last_stowed_stage = None;
            if Some(existing_sid) == ws.active_stage {
                if let Some(g) = ws.groups.get_mut(&existing_sid)
                    && !g.contains_hwnd(hwnd)
                {
                    g.windows.push(hwnd);
                }
                self.enforce_disjoint_stage_invariant(&device);
                return effects;
            }
            if let Some(g) = ws.groups.get_mut(&existing_sid)
                && !g.contains_hwnd(hwnd)
            {
                g.windows.push(hwnd);
            }
            return self.switch_monitor_to_stage(&device, existing_sid, None, false);
        }

        if ws.active_stage.is_none() {
            let sid = self.alloc_stage_id();
            let Some(ws) = self.workspaces.get_mut(&device) else {
                return effects;
            };
            ws.desktop_revealed_stage = None;
            ws.last_stowed_stage = None;
            ws.groups.insert(
                sid,
                StageGroup {
                    id: sid,
                    app_keys: vec![app_key],
                    windows: vec![hwnd],
                },
            );
            ws.active_stage = Some(sid);
            self.enforce_disjoint_stage_invariant(&device);
            return effects;
        }

        // Open as a new foreground stage and push the previous active stage to sidebar slot 0.
        let sid = self.alloc_stage_id();
        let Some(ws) = self.workspaces.get_mut(&device) else {
            return effects;
        };
        ws.groups.insert(
            sid,
            StageGroup {
                id: sid,
                app_keys: vec![app_key],
                windows: vec![hwnd],
            },
        );
        self.switch_monitor_to_stage(&device, sid, None, false)
    }

    fn find_or_create_group_id_for_upsert(&mut self, device: &str, app_key: &str) -> StageId {
        if self.config.group_same_app_windows_together
            && let Some(ws) = self.workspaces.get(device)
            && let Some(sid) = ws.find_group_for_app(app_key)
        {
            return sid;
        }
        let sid = self.alloc_stage_id();
        let ws = self
            .workspaces
            .entry(device.to_string())
            .or_insert_with(|| MonitorWorkspace::new(device.to_string()));
        ws.groups.insert(
            sid,
            StageGroup {
                id: sid,
                app_keys: vec![app_key.to_string()],
                windows: Vec::new(),
            },
        );
        if ws.active_stage.is_none() {
            ws.active_stage = Some(sid);
        } else {
            ws.push_sidebar_front(sid);
        }
        sid
    }

    /// Removes a destroyed window cleanly from its monitor group and restores fallback focus.
    pub fn remove_window(&mut self, hwnd: isize) -> Vec<StageEffect> {
        let Some(rec) = self.windows.remove(&hwnd) else {
            return Vec::new();
        };
        self.move_contexts.remove(&hwnd);
        self.self_mutations.remove(&hwnd);
        let Some(ws) = self.workspaces.get_mut(&rec.monitor_device) else {
            return Vec::new();
        };
        let Some(gid) = ws.find_group_for_hwnd(hwnd) else {
            return Vec::new();
        };
        let mut group_emptied = false;
        let was_active = ws.active_stage == Some(gid);
        if let Some(g) = ws.groups.get_mut(&gid) {
            g.windows.retain(|&h| h != hwnd);
            group_emptied = g.is_empty();
        }
        self.refresh_group_app_keys(&rec.monitor_device, gid);
        if let Some(ws) = self.workspaces.get_mut(&rec.monitor_device) {
            if group_emptied {
                ws.remove_empty_group(gid);
            }
            if was_active && ws.active_stage.is_none()
                && let Some(next_id) = ws.sidebar_lru.pop_front()
            {
                return self.switch_monitor_to_stage(&rec.monitor_device, next_id, None, true);
            }
        }
        Vec::new()
    }

    /// Handles external foreground activation (`Alt+Tab`, taskbar/launcher wake, etc.) with
    /// `self_mutation`, `STAGE_FLIGHT_START_GUARD_MS` transition timeout self-healing, and
    /// multi-window active stage focus cohesion (clicking between sibling active-stage windows never
    /// kicks any companion out).
    pub fn on_external_foreground(&mut self, hwnd: isize, now_ms: u64) -> Vec<StageEffect> {
        if !self.config.enabled || self.is_self_mutated(hwnd, now_ms) {
            return Vec::new();
        }
        let Some(rec) = self.windows.get(&hwnd).cloned() else {
            return Vec::new();
        };
        let Some(ws) = self.workspaces.get_mut(&rec.monitor_device) else {
            return Vec::new();
        };
        if now_ms < ws.suppress_external_fg_until_ms {
            return Vec::new();
        }
        if ws.transition_in_progress {
            if ws.transition_started_ms == 0 {
                ws.transition_started_ms = now_ms;
            } else if now_ms.saturating_sub(ws.transition_started_ms) >= STAGE_FLIGHT_START_GUARD_MS
            {
                ws.transition_in_progress = false;
                ws.transition_started_ms = 0;
            }
        }
        if ws.transition_in_progress {
            return Vec::new();
        }
        ws.desktop_revealed_stage = None;
        ws.last_stowed_stage = None;
        let Some(target_sid) = ws.find_group_for_hwnd(hwnd) else {
            return Vec::new();
        };
        if let Some(g) = ws.groups.get_mut(&target_sid) {
            g.windows.retain(|&h| h != hwnd);
            g.windows.push(hwnd);
        }
        if ws.active_stage == Some(target_sid) {
            self.enforce_disjoint_stage_invariant(&rec.monitor_device);
            return Vec::new();
        }
        self.switch_monitor_to_stage(&rec.monitor_device, target_sid, None, false)
    }

    /// Handles clicking sidebar slot `slot_idx` on `monitor`:
    /// - Normal click: **In-Place Slot Swap** (outgoing `active_stage` takes the exact vacated
    ///   `slot_idx` position so sibling slots stay rock-steady).
    /// - `Shift + Click`: merges that sidebar group directly into `active_stage`.
    pub fn click_sidebar_slot(
        &mut self,
        monitor: &str,
        slot_idx: usize,
        shift_held: bool,
    ) -> Vec<StageEffect> {
        if !self.config.enabled {
            return Vec::new();
        }
        let Some((lru_idx, target_sid)) = self.workspaces.get(monitor).and_then(|ws| {
            let lru_idx = ws.visible_slot_to_lru_index(slot_idx)?;
            let sid = *ws.sidebar_lru.get(lru_idx)?;
            Some((lru_idx, sid))
        }) else {
            return Vec::new();
        };
        if shift_held {
            return self.merge_stage_into_active(monitor, target_sid);
        }
        self.switch_monitor_to_stage(monitor, target_sid, Some(lru_idx), true)
    }

    /// Handles dragging a sidebar slot outward toward the desktop (`drag_dist_dip > 48.0`):
    /// merges the dragged group into `active_stage` without dismissing active windows.
    pub fn drag_sidebar_slot_out(
        &mut self,
        monitor: &str,
        slot_idx: usize,
        drag_dist_dip: f32,
    ) -> Vec<StageEffect> {
        if !self.config.enabled || drag_dist_dip <= STAGE_DRAG_OUT_MERGE_DIP {
            return Vec::new();
        }
        let Some(target_sid) = self
            .workspaces
            .get(monitor)
            .and_then(|ws| ws.visible_sidebar_ids().get(slot_idx).copied())
        else {
            return Vec::new();
        };
        self.merge_stage_into_active(monitor, target_sid)
    }

    /// Merges two sidebar groups cleanly (`src_slot` windows placed onto top of `dst_slot`).
    pub fn merge_sidebar_slots(
        &mut self,
        monitor: &str,
        src_slot: usize,
        dst_slot: usize,
    ) -> Vec<StageEffect> {
        if !self.config.enabled || src_slot == dst_slot {
            return Vec::new();
        }
        let Some(ws) = self.workspaces.get_mut(monitor) else {
            return Vec::new();
        };
        let vis = ws.visible_sidebar_ids();
        let Some(&src_sid) = vis.get(src_slot) else {
            return Vec::new();
        };
        let Some(&dst_sid) = vis.get(dst_slot) else {
            return Vec::new();
        };
        if src_sid == dst_sid {
            return Vec::new();
        }
        let Some(src_group) = ws.groups.remove(&src_sid) else {
            return Vec::new();
        };
        ws.sidebar_lru.retain(|&id| id != src_sid);
        if let Some(dst_group) = ws.groups.get_mut(&dst_sid) {
            for h in src_group.windows {
                if !dst_group.contains_hwnd(h) {
                    dst_group.windows.push(h);
                }
            }
            for k in src_group.app_keys {
                if !k.is_empty() && !dst_group.app_keys.contains(&k) {
                    dst_group.app_keys.push(k);
                }
            }
        }
        self.enforce_disjoint_stage_invariant(monitor);
        Vec::new()
    }

    /// Returns `true` when `active_stage` and all `sidebar_lru` groups on `monitor` have strictly
    /// disjoint HWND sets and no duplicate slot memberships.
    pub fn is_disjoint_invariant_valid(&self, monitor: &str) -> bool {
        let Some(ws) = self.workspaces.get(monitor) else {
            return true;
        };
        let mut active_set = HashSet::new();
        if let Some(aid) = ws.active_stage {
            if ws.sidebar_lru.contains(&aid) {
                return false;
            }
            if let Some(g) = ws.groups.get(&aid) {
                for &h in &g.windows {
                    if !active_set.insert(h) {
                        return false;
                    }
                }
            }
        }
        let mut seen = active_set;
        for &sid in &ws.sidebar_lru {
            let Some(g) = ws.groups.get(&sid) else {
                continue;
            };
            for &h in &g.windows {
                if !seen.insert(h) {
                    return false;
                }
            }
        }
        true
    }
}
