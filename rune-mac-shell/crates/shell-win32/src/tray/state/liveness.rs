//! Liveness rescan predicates, Ghost Hold / blink idle timer progression, pending blink
//! clear absorption, and local drag-reorder layout override absorption for [`TrayState`].

use std::collections::HashSet;
use std::ffi::c_void;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::enumerate::{
    is_entry_registered_in_explorer, is_windows_show_all_tray_icons_enabled,
    snapshot_running_exe_pids,
};
use super::super::types::{
    TRAY_GHOST_HOLD_MS, TrayRuntimeKey, find_bluetooth_notification_area_hwnd,
    is_bluetooth_notification_area_enabled, resolve_notify_icon_exe_path,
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
        // Fast check 4 (every ~3.0s, only if any UIA-only NIS item exists): verify UIA presence.
        if check_explorer_uia_only
            && find_explorer_primary_tray_hwnd().is_some()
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

    pub(in crate::tray) fn advance_proxy_visual_timers(&mut self, now_ms: u64) {
        for (tap_key, rec) in &mut self.tap_items {
            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                if let Some(since) = vis.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    vis.ghost_hold_since_ms = None;
                    let _ = vis.blink.clear_on_click();
                    rec.entry.is_visible = false;
                    rec.entry.is_blinking = false;
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) {
                    rec.entry.is_blinking = false;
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
                    rec.entry.is_visible = false;
                    rec.entry.is_blinking = false;
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) {
                    rec.entry.is_blinking = false;
                }
            }
        }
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
}
