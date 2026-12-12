//! Liveness rescan predicates, Ghost Hold / blink idle timer progression, pending blink
//! clear absorption, and local drag-reorder layout override absorption for [`TrayState`].

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::explorer_guard::{find_explorer_primary_tray_hwnd, shell_owner_pid};
use crate::process_monitor::is_process_alive;
use crate::window_tracker::current_process_id_cached;

use super::super::enumerate::{
    is_entry_registered_in_explorer, is_windows_show_all_tray_icons_enabled,
    snapshot_running_exe_pids,
};
use super::super::types::{
    TRAY_GHOST_HOLD_MS, TrayIconEntry, TrayRuntimeKey, explorer_tray_is_rendering,
    find_bluetooth_notification_area_hwnd, is_bluetooth_notification_area_enabled,
    resolve_notify_icon_exe_path,
};
use super::super::uia::{
    matches_explorer_uia_hint, query_explorer_live_uia_tray_hints, uia_match_exe_stem,
};
use super::model::{TrayClearBlinkTarget, TrayState};

impl TrayState {
    pub(in crate::tray) fn needs_nis_liveness_rescan(
        &self,
        check_explorer_rects: bool,
        check_explorer_uia_only: bool,
    ) -> bool {
        if self.hermetic_nis_cache {
            return false;
        }
        if !self.nis_initialized {
            return true;
        }
        if is_windows_show_all_tray_icons_enabled() != self.cached_show_all_tray_icons {
            return true;
        }
        // Fast check 1: did any previously discovered tray helper HWND close?
        for meta in &self.cached_nis_items {
            if meta.entry.hwnd != 0
                && !unsafe { IsWindow(Some(HWND(meta.entry.hwnd as *mut c_void))) }.as_bool()
            {
                return true;
            }
        }
        // Fast check 2: zero-I/O process-name + exact PID snapshot intersected with both
        // `known_nis_exes` and every currently cached NIS item's executable name.
        if !self.known_nis_exes.is_empty() || !self.cached_nis_items.is_empty() {
            let running_map = snapshot_running_exe_pids();
            for meta in &self.cached_nis_items {
                if !meta.entry.exe_name.is_empty() {
                    let fname = resolve_notify_icon_exe_path(&meta.entry.exe_name)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !fname.is_empty() && !running_map.contains_key(&fname) {
                        return true;
                    }
                }
            }
            if !self.known_nis_exes.is_empty() {
                let mut current_live_exes = HashSet::new();
                let mut current_live_pids = HashSet::new();
                for exe in &self.known_nis_exes {
                    if let Some(pids) = running_map.get(exe) {
                        current_live_exes.insert(exe.clone());
                        for &p in pids {
                            current_live_pids.insert(p);
                        }
                    }
                }
                if current_live_exes != self.last_live_nis_exes
                    || current_live_pids != self.last_live_nis_pids
                {
                    return true;
                }
            }
        }
        // Fast check 3 (every ~1.5s when Explorer is reachable): verify that previously
        // Explorer-rect-verified NIS items are still registered in Explorer, and that
        // Bluetooth's registry + `BluetoothNotificationAreaIconWindowClass` liveness holds.
        if check_explorer_rects && find_explorer_primary_tray_hwnd().is_some() {
            for meta in &self.cached_nis_items {
                if meta.rect_verified && !is_entry_registered_in_explorer(&meta.entry) {
                    return true;
                }
                if meta.bluetooth_live_verified
                    && (!is_bluetooth_notification_area_enabled()
                        || find_bluetooth_notification_area_hwnd(&[]).is_none())
                {
                    return true;
                }
            }
        }
        // Fast check 4 (every ~3.0s, only while Explorer's own tray is actually rendering and any
        // UIA-only NIS item exists): verify UIA presence without ever borrowing or scanning a
        // hidden Explorer XAML tree.
        if check_explorer_uia_only
            && explorer_tray_is_rendering()
            && self
                .cached_nis_items
                .iter()
                .any(|m| m.uia_verified && !m.rect_verified)
        {
            let hints = query_explorer_live_uia_tray_hints();
            for meta in &self.cached_nis_items {
                if meta.uia_verified && !meta.rect_verified {
                    let exe_stem =
                        uia_match_exe_stem(meta.entry.guid.as_deref(), &meta.entry.exe_name);
                    if !matches_explorer_uia_hint(
                        meta.entry.guid.as_deref(),
                        &meta.entry.tooltip,
                        exe_stem,
                        &hints,
                    ) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(in crate::tray) fn prune_expired_toolbar_com_slots(
        &mut self,
        removed_slots: &[TrayRuntimeKey],
    ) {
        if removed_slots.is_empty() {
            return;
        }
        let removed_set: HashSet<TrayRuntimeKey> = removed_slots.iter().copied().collect();
        let expired_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, e)| removed_set.contains(&(e.hwnd, e.uid)))
            .map(|(k, _)| k.clone())
            .collect();
        for key in expired_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
    }

    pub(in crate::tray) fn advance_proxy_visual_timers(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for (tap_key, rec) in &mut self.tap_items {
            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                if let Some(since) = vis.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    vis.ghost_hold_since_ms = None;
                    let _ = vis.blink.clear_on_click();
                    if rec.entry.is_visible || rec.entry.is_blinking {
                        rec.entry.is_visible = false;
                        rec.entry.is_blinking = false;
                        changed = true;
                    }
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) && rec.entry.is_blinking {
                    rec.entry.is_blinking = false;
                    changed = true;
                }
            }
        }
        for (proxy_key, rec) in &mut self.proxy_items {
            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                if let Some(since) = vis.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    vis.ghost_hold_since_ms = None;
                    let _ = vis.blink.clear_on_click();
                    if rec.entry.is_visible || rec.entry.is_blinking {
                        rec.entry.is_visible = false;
                        rec.entry.is_blinking = false;
                        changed = true;
                    }
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) && rec.entry.is_blinking {
                    rec.entry.is_blinking = false;
                    changed = true;
                }
            }
        }
        changed
    }

    pub(in crate::tray) fn absorb_pending_blink_clears(&mut self) -> bool {
        let targets = {
            let mut guard = self
                .pending_blink_clears
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.is_empty() {
                return false;
            }
            std::mem::take(&mut *guard)
        };
        let mut cleared_any = false;
        for target in targets {
            match target {
                TrayClearBlinkTarget::RuntimeKey(key) => {
                    cleared_any |= self.toolbar_scanner.notify_slot_clicked(key);
                    for (tap_key, rec) in &mut self.tap_items {
                        if rec.entry.hwnd == key.0 && rec.entry.uid == key.1 {
                            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for (proxy_key, rec) in &mut self.proxy_items {
                        if rec.entry.hwnd == key.0 && rec.entry.uid == key.1 {
                            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for com_entry in self.com_items.values_mut() {
                        if com_entry.hwnd == key.0
                            && com_entry.uid == key.1
                            && com_entry.is_blinking
                        {
                            com_entry.is_blinking = false;
                            cleared_any = true;
                        }
                    }
                }
                TrayClearBlinkTarget::EntryId(id) => {
                    cleared_any |= self.toolbar_scanner.notify_entry_id_clicked(&id);
                    for (tap_key, rec) in &mut self.tap_items {
                        if rec.entry.id == id || tap_key == &id {
                            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for (proxy_key, rec) in &mut self.proxy_items {
                        if rec.entry.id == id || proxy_key == &id {
                            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for com_entry in self.com_items.values_mut() {
                        if com_entry.id == id && com_entry.is_blinking {
                            com_entry.is_blinking = false;
                            cleared_any = true;
                        }
                    }
                }
            }
        }
        cleared_any
    }

    pub(in crate::tray) fn absorb_pending_local_override(&mut self) -> bool {
        let pending = self
            .pending_local_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(overrides) = pending else {
            return false;
        };
        self.local_order_hints.clear();
        for ov in &overrides {
            self.local_order_hints
                .insert(ov.entry.id.clone(), ov.ui_order);
            for rec in self.tap_items.values_mut() {
                if Self::entries_match(&rec.entry, &ov.entry) {
                    rec.entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(rec.entry.id.clone(), ov.ui_order);
                }
            }
            for rec in self.proxy_items.values_mut() {
                if Self::entries_match(&rec.entry, &ov.entry) {
                    rec.entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(rec.entry.id.clone(), ov.ui_order);
                }
            }
            for com_entry in self.com_items.values_mut() {
                if Self::entries_match(com_entry, &ov.entry) {
                    com_entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(com_entry.id.clone(), ov.ui_order);
                }
            }
            for meta in &mut self.cached_nis_items {
                if Self::entries_match(&meta.entry, &ov.entry) {
                    meta.is_promoted = ov.entry.is_promoted;
                    meta.entry.is_promoted = ov.entry.is_promoted;
                    meta.explicit_reg_promoted = Some(ov.entry.is_promoted);
                    meta.ui_order = Some(ov.ui_order);
                    self.local_order_hints
                        .insert(meta.entry.id.clone(), ov.ui_order);
                }
            }
        }
        true
    }

    /// Collects all non-Explorer, non-self process IDs currently backing known tray icons so
    /// [`ProcessExitMonitor`](crate::process_monitor::ProcessExitMonitor) can watch them via
    /// kernel `PROCESS_SYNCHRONIZE` handles without polling.
    pub(in crate::tray) fn collect_monitored_pids(&self) -> HashSet<u32> {
        let self_pid = current_process_id_cached();
        let explorer_pid = shell_owner_pid().unwrap_or(0);
        let mut out = HashSet::new();
        let mut insert_if_watchable = |pid: u32| {
            if pid != 0 && pid != self_pid && (explorer_pid == 0 || pid != explorer_pid) {
                out.insert(pid);
            }
        };
        for &pid in self.tracked_pids_by_id.values() {
            insert_if_watchable(pid);
        }
        for pids in self.nis_pids_by_id.values() {
            for &pid in pids {
                insert_if_watchable(pid);
            }
        }
        for &pid in &self.last_live_nis_pids {
            insert_if_watchable(pid);
        }
        out
    }

    /// Immediately evicts all tray entries owned by `exited_pids` (kernel-notified via
    /// `ProcessExitMonitor`) using pure in-memory bookkeeping — zero Toolhelp32 snapshots, zero
    /// registry scans, zero cross-process UIA, and zero Explorer borrows.
    pub(in crate::tray) fn evict_exited_pids(
        &mut self,
        exited_pids: &[u32],
    ) -> Option<Vec<TrayIconEntry>> {
        if exited_pids.is_empty() {
            return None;
        }
        let exited: HashSet<u32> = exited_pids.iter().copied().filter(|&p| p != 0).collect();
        if exited.is_empty() {
            return None;
        }
        let mut evicted_any = false;
        let is_dead_entry = |id: &str, hwnd: isize, tracked_pids: &HashMap<String, u32>| -> bool {
            if let Some(&pid) = tracked_pids.get(id)
                && exited.contains(&pid)
            {
                return true;
            }
            hwnd != 0 && !unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
        };

        let dead_tap: Vec<String> = self
            .tap_items
            .iter()
            .filter(|(k, rec)| is_dead_entry(k, rec.entry.hwnd, &self.tracked_pids_by_id))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_tap {
            self.tap_items.remove(&key);
            self.tap_visuals.remove(&key);
            self.tap_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let dead_proxy: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(k, rec)| is_dead_entry(k, rec.entry.hwnd, &self.tracked_pids_by_id))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_proxy {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let dead_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(k, entry)| is_dead_entry(k, entry.hwnd, &self.tracked_pids_by_id))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let mut evicted_nis_ids: Vec<String> = Vec::new();
        self.cached_nis_items.retain(|meta| {
            let id = &meta.entry.id;
            let mut should_evict = false;
            if let Some(pids) = self.nis_pids_by_id.get_mut(id) {
                let had_pids = !pids.is_empty();
                pids.retain(|p| !exited.contains(p));
                if had_pids && pids.is_empty() {
                    should_evict = true;
                }
            }
            if !should_evict {
                let has_remaining_nis_pid = self
                    .nis_pids_by_id
                    .get(id)
                    .is_some_and(|pids| !pids.is_empty());
                if !has_remaining_nis_pid
                    && is_dead_entry(id, meta.entry.hwnd, &self.tracked_pids_by_id)
                {
                    should_evict = true;
                }
            }
            if should_evict {
                evicted_nis_ids.push(id.clone());
                evicted_any = true;
            }
            !should_evict
        });
        for id in evicted_nis_ids {
            self.nis_pids_by_id.remove(&id);
            self.tracked_pids_by_id.remove(&id);
        }

        self.last_live_nis_pids.retain(|p| !exited.contains(p));

        if evicted_any {
            self.rebuild_and_commit(false, false, false)
        } else {
            None
        }
    }

    /// Immediately evicts tray entries whose exact owner `HWND` was destroyed without running a
    /// full `NotifyIconSettings` / UIA rescan.
    pub(in crate::tray) fn evict_destroyed_hwnds(
        &mut self,
        destroyed_hwnds: &[isize],
    ) -> Option<Vec<TrayIconEntry>> {
        if destroyed_hwnds.is_empty() {
            return None;
        }
        let dead_hwnds: HashSet<isize> = destroyed_hwnds
            .iter()
            .copied()
            .filter(|&h| h != 0 && !unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool())
            .collect();
        if dead_hwnds.is_empty() {
            return None;
        }
        let mut evicted_any = false;

        let dead_tap: Vec<String> = self
            .tap_items
            .iter()
            .filter(|(_, rec)| dead_hwnds.contains(&rec.entry.hwnd))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_tap {
            self.tap_items.remove(&key);
            self.tap_visuals.remove(&key);
            self.tap_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let dead_proxy: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(_, rec)| dead_hwnds.contains(&rec.entry.hwnd))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_proxy {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let dead_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, e)| dead_hwnds.contains(&e.hwnd))
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
            self.tracked_pids_by_id.remove(&key);
            evicted_any = true;
        }

        let before_nis = self.cached_nis_items.len();
        self.cached_nis_items.retain(|meta| {
            let remove = dead_hwnds.contains(&meta.entry.hwnd);
            if remove {
                self.nis_pids_by_id.remove(&meta.entry.id);
                self.tracked_pids_by_id.remove(&meta.entry.id);
            }
            !remove
        });
        if self.cached_nis_items.len() != before_nis {
            evicted_any = true;
        }

        if evicted_any {
            self.rebuild_and_commit(false, false, false)
        } else {
            None
        }
    }

    /// Lightweight in-memory liveness check for `WM_TRAY_CHECK_LIVENESS` / `check_liveness_now()`:
    /// probes only already-known owner HWNDs (`IsWindow`) and known owner PIDs via zero-polling
    /// `is_process_alive` (`PROCESS_SYNCHRONIZE`), never triggering full `NotifyIconSettings`
    /// scans, cross-process UIA walks, or Explorer borrows.
    pub(in crate::tray) fn check_known_liveness_fast(&mut self) -> Option<Vec<TrayIconEntry>> {
        let mut dead_pids: Vec<u32> = Vec::new();
        let mut checked_pids: HashSet<u32> = HashSet::new();
        for &pid in self
            .tracked_pids_by_id
            .values()
            .chain(self.nis_pids_by_id.values().flatten())
        {
            if pid != 0 && checked_pids.insert(pid) && is_process_alive(pid) == Some(false) {
                dead_pids.push(pid);
            }
        }
        let mut latest = if !dead_pids.is_empty() {
            self.evict_exited_pids(&dead_pids)
        } else {
            None
        };

        let dead_hwnds: Vec<isize> = self
            .tap_items
            .values()
            .map(|r| r.entry.hwnd)
            .chain(self.proxy_items.values().map(|r| r.entry.hwnd))
            .chain(self.com_items.values().map(|e| e.hwnd))
            .chain(self.cached_nis_items.iter().map(|m| m.entry.hwnd))
            .filter(|&h| h != 0 && !unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool())
            .collect();
        if !dead_hwnds.is_empty()
            && let Some(list) = self.evict_destroyed_hwnds(&dead_hwnds)
        {
            latest = Some(list);
        }
        latest
    }
}
