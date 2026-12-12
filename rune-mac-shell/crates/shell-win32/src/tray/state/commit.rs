//! Multi-tier tray snapshot reconciliation and commit (`rebuild_and_commit`).

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::window_tracker::normalize_path_key;

use super::super::click::{
    is_hwnd_token_alive, prune_verified_tray_callbacks, record_verified_tray_callback,
    tray_reregister_known_useless,
};
use super::super::core::TrayPollResult;
use super::super::enumerate::{
    ExplorerRectProbeResult, NisItemMeta, NisScanOutput, classify_nis_rows, dedupe_nis_rows,
    deduplicate_shared_chevron_rect_coords, enumerate_notify_icon_settings_cached,
    is_entry_registered_in_explorer, log_nis_merge_drops, lookup_cached_identity_value,
    probe_entry_explorer_rect_status, probe_notify_icon_guid_rect,
    should_include_unmatched_nis_item, snapshot_running_exe_pids,
};
use super::super::types::{
    EXPLORER_SYNC_PROBE_STRIDE, EXPLORER_UIA_ONLY_PROBE_STRIDE, TrayIconEntry, TrayRuntimeKey,
    monotonic_ms_now, parse_guid_str, resolve_notify_icon_exe_path, within_taskbar_created_grace,
};
use super::super::uia::{match_explorer_uia_hint_status, uia_match_exe_stem};
use super::model::{ProxyRectIdentity, TrayState, should_prune_proxy_record, update_proxy_explorer_sync_state};

impl TrayState {
    fn update_proxy_explorer_sync_ticks(
        &mut self,
        explorer_reachable: bool,
        check_explorer_rects: bool,
    ) {
        if !explorer_reachable {
            for rec in self.proxy_items.values_mut() {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                update_proxy_explorer_sync_state(rec, false, false, hwnd_alive);
            }
        } else if check_explorer_rects {
            for rec in self.proxy_items.values_mut() {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                let reg = rec.entry.is_visible && is_entry_registered_in_explorer(&rec.entry);
                update_proxy_explorer_sync_state(rec, true, reg, hwnd_alive);
            }
        }
    }

    fn prune_dead_source_records(&mut self, explorer_reachable: bool) {
        // Prune dead HWNDs (and unbound `hwnd == 0` entries whose process/GUID exited) from proxy
        // and COM/Toolbar entries. Never prune a live `IsWindow(hwnd)` proxy entry solely because
        // hidden Explorer returned `NotRegistered`.
        let has_unbound_proxy_or_com = self.proxy_items.values().any(|r| r.entry.hwnd == 0)
            || self.com_items.values().any(|e| e.hwnd == 0);
        let live_exe_pids_opt = has_unbound_proxy_or_com.then(snapshot_running_exe_pids);
        let is_unbound_entry_dead = |entry: &TrayIconEntry| -> bool {
            if !entry.exe_name.is_empty() {
                let fname = resolve_notify_icon_exe_path(&entry.exe_name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !fname.is_empty()
                    && let Some(ref map) = live_exe_pids_opt
                    && !map.contains_key(&fname)
                {
                    return true;
                }
            }
            if explorer_reachable
                && let Some(guid) = entry.guid.as_deref().and_then(parse_guid_str)
                && !probe_notify_icon_guid_rect(guid)
            {
                return true;
            }
            false
        };

        if !self.hermetic_nis_cache {
            let dead_tap_keys: Vec<String> = self
                .tap_items
                .iter()
                .filter(|(_, rec)| {
                    if rec.entry.hwnd != 0 {
                        !unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool()
                    } else {
                        is_unbound_entry_dead(&rec.entry)
                    }
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in dead_tap_keys {
                self.tap_items.remove(&key);
                self.tap_visuals.remove(&key);
                self.tap_order.retain(|k| k != &key);
            }
        }

        let dead_proxy_keys: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(_, rec)| {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                let unbound_dead = rec.entry.hwnd == 0 && is_unbound_entry_dead(&rec.entry);
                should_prune_proxy_record(rec, hwnd_alive, unbound_dead)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_proxy_keys {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
        }

        let dead_keys: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, e)| {
                if e.hwnd != 0 {
                    !unsafe { IsWindow(Some(HWND(e.hwnd as *mut c_void))) }.as_bool()
                } else {
                    is_unbound_entry_dead(e)
                }
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_keys {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
    }

    fn sync_toolbar_com_items(&mut self, toolbar_only_mode: bool, toolbar_poll: TrayPollResult) {
        if toolbar_only_mode {
            let mut active_ids = Vec::with_capacity(toolbar_poll.entries.len());
            for mut entry in toolbar_poll.entries {
                let id = entry.id.clone();
                active_ids.push(id.clone());
                if let Some(prev) = self.com_items.get(&id) {
                    if entry.exe_name.is_empty() {
                        entry.exe_name = prev.exe_name.clone();
                    }
                    if entry.tooltip.is_empty() {
                        entry.tooltip = prev.tooltip.clone();
                    }
                    if entry.guid.is_none() {
                        entry.guid = prev.guid.clone();
                    }
                }
                // IMPORTANT: Do NOT fall back to `prev.icon` — `TrayScanner` authoritatively
                // owns `IntentionalBlank` / `1200 ms` Ghost Hold blank frames (`icon = None`,
                // `is_blank_frame = true`, `frame_hash = 0`).
                if !self.com_items.contains_key(&id) {
                    self.com_order.push(id.clone());
                }
                self.com_items.insert(id, entry);
            }
            let stale: Vec<String> = self
                .com_items
                .keys()
                .filter(|k| !active_ids.contains(k))
                .cloned()
                .collect();
            for key in stale {
                self.com_items.remove(&key);
                self.com_order.retain(|k| k != &key);
            }
        } else {
            // Evict slots whose `> 1200 ms` Ghost Hold expired in `TrayScanner` even when the
            // owning `HWND` is still alive (`IsWindow == true`).
            self.prune_expired_toolbar_com_slots(&toolbar_poll.removed_slots);
            for entry in toolbar_poll.entries {
                if let Some(existing) = self
                    .com_items
                    .values_mut()
                    .find(|e| e.hwnd == entry.hwnd && e.uid == entry.uid)
                {
                    if existing.callback_message == 0 && entry.callback_message != 0 {
                        existing.callback_message = entry.callback_message;
                    }
                    if existing.version == 0 && entry.version != 0 {
                        existing.version = entry.version;
                    }
                    if existing.exe_name.is_empty() && !entry.exe_name.is_empty() {
                        existing.exe_name = entry.exe_name;
                    }
                    if existing.tooltip.is_empty() && !entry.tooltip.is_empty() {
                        existing.tooltip = entry.tooltip;
                    }
                    if existing.guid.is_none() && entry.guid.is_some() {
                        existing.guid = entry.guid;
                    }
                    if entry.is_promoted {
                        existing.is_promoted = true;
                    }
                    // Always synchronize live frame state from `TrayScanner` (respecting blank frames).
                    existing.icon = entry.icon;
                    existing.frame_hash = entry.frame_hash;
                    existing.frame_revision = entry.frame_revision;
                    existing.is_blank_frame = entry.is_blank_frame;
                    existing.is_blinking = entry.is_blinking;
                } else {
                    let id = entry.id.clone();
                    if !self.com_items.contains_key(&id) {
                        self.com_order.push(id.clone());
                    }
                    self.com_items.insert(id, entry);
                }
            }
        }
    }

    fn apply_forced_nis_promotion(&mut self) {
        let show_all = self.cached_show_all_tray_icons;
        for rec in self.tap_items.values_mut() {
            if let Some(meta) = self
                .cached_nis_items
                .iter()
                .find(|m| Self::entries_match(&rec.entry, &m.entry))
            {
                if meta.is_promoted || show_all {
                    rec.entry.is_promoted = true;
                } else if meta.explicit_reg_promoted == Some(false) {
                    rec.entry.is_promoted = false;
                }
            } else if show_all {
                rec.entry.is_promoted = true;
            }
        }
        for rec in self.proxy_items.values_mut() {
            if let Some(meta) = self
                .cached_nis_items
                .iter()
                .find(|m| Self::entries_match(&rec.entry, &m.entry))
            {
                if meta.is_promoted || show_all {
                    rec.entry.is_promoted = true;
                } else if meta.explicit_reg_promoted == Some(false) {
                    rec.entry.is_promoted = false;
                }
            } else if show_all {
                rec.entry.is_promoted = true;
            }
        }
        for com_entry in self.com_items.values_mut() {
            if let Some(meta) = self
                .cached_nis_items
                .iter()
                .find(|m| Self::entries_match(com_entry, &m.entry))
            {
                if meta.is_promoted || show_all {
                    com_entry.is_promoted = true;
                } else if meta.explicit_reg_promoted == Some(false) {
                    com_entry.is_promoted = false;
                }
            } else if show_all {
                com_entry.is_promoted = true;
            }
        }
    }

    fn prune_after_nis_scan(&mut self, scan: NisScanOutput) {
        let live_proxy_com_guids: HashSet<String> = self
            .tap_items
            .values()
            .filter_map(|r| r.entry.guid.as_deref())
            .chain(self.proxy_items.values().filter_map(|r| r.entry.guid.as_deref()))
            .chain(self.com_items.values().filter_map(|e| e.guid.as_deref()))
            .map(|g| g.trim().trim_matches(['{', '}']).to_ascii_lowercase())
            .collect();
        self.deleted_identities.retain(|tok| {
            if let Some(norm_exe) = tok.strip_prefix("exe:") {
                let fname = Path::new(norm_exe)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                scan.live_exe_names.contains(&fname)
            } else if let Some(guid) = tok.strip_prefix("guid:") {
                scan.live_guids.contains(guid) || live_proxy_com_guids.contains(guid)
            } else {
                is_hwnd_token_alive(tok)
            }
        });
        let mut keep_paths = scan.active_path_keys;
        for rec in self.tap_items.values() {
            if !rec.entry.exe_name.is_empty() {
                keep_paths.insert(rec.entry.exe_name.clone());
                keep_paths.insert(normalize_path_key(Path::new(&rec.entry.exe_name)));
            }
        }
        for rec in self.proxy_items.values() {
            if !rec.entry.exe_name.is_empty() {
                keep_paths.insert(rec.entry.exe_name.clone());
                keep_paths.insert(normalize_path_key(Path::new(&rec.entry.exe_name)));
            }
        }
        for item in self.com_items.values() {
            if !item.exe_name.is_empty() {
                keep_paths.insert(item.exe_name.clone());
                keep_paths.insert(normalize_path_key(Path::new(&item.exe_name)));
            }
        }
        self.path_icon_cache.retain(|k, _| keep_paths.contains(k));

        self.known_nis_exes = scan.known_exe_names;
        self.last_live_nis_exes = scan.live_exe_names;
        self.last_live_nis_pids = scan.live_pids;
        self.nis_pids_by_id = scan.pids_by_id;
        let live_nis_ids: HashSet<&str> = self
            .cached_nis_items
            .iter()
            .map(|m| m.entry.id.as_str())
            .collect();
        self.nis_pids_by_id
            .retain(|id, _| live_nis_ids.contains(id.as_str()));
        self.nis_explorer_reachable = scan.explorer_reachable;
        self.nis_initialized = true;
    }

    fn refresh_nis_cache_and_apply(
        &mut self,
        force_nis_registry_read: bool,
        allow_nis_rescan: bool,
        check_explorer_rects: bool,
        check_explorer_uia_only: bool,
    ) -> bool {
        if !(force_nis_registry_read
            || (allow_nis_rescan
                && self.needs_nis_liveness_rescan(check_explorer_rects, check_explorer_uia_only)))
        {
            return false;
        }
        let mut scan = enumerate_notify_icon_settings_cached(
            &mut self.png_cache,
            &mut self.path_icon_cache,
            self.icon_target_px,
        );
        if scan.probes_honest {
            // Only a scan that saw Explorer's own tray may vouch for a row; the verdict is
            // kept until the next such scan so blind rescans never undo it.
            self.nis_explorer_verified_ids = scan
                .items
                .iter()
                .filter(|m| m.rect_verified || m.uia_verified)
                .map(|m| m.entry.id.clone())
                .collect();
        }
        let dedupe_ctx = self.nis_dedupe_context();
        let scanned_rows = scan.items.len();
        let tombstoned: Vec<String> = scan
            .items
            .iter()
            .filter(|m| self.is_entry_tombstoned(&m.entry))
            .map(|m| m.entry.id.clone())
            .collect();
        let raw_items = std::mem::take(&mut scan.items);
        let candidates: Vec<NisItemMeta> = raw_items
            .into_iter()
            .filter(|m| !self.is_entry_tombstoned(&m.entry))
            .collect();
        let dropped: Vec<String> = classify_nis_rows(&candidates, &dedupe_ctx)
            .iter()
            .zip(&candidates)
            .filter_map(|(v, m)| v.map(|r| format!("{}:{r}", m.entry.id)))
            .collect();
        self.cached_nis_items = dedupe_nis_rows(candidates, &dedupe_ctx);
        if !tombstoned.is_empty() || !dropped.is_empty() {
            crate::logger::log_info(format!(
                "tray nis rescan: rows={scanned_rows} honest={} kept={} tombstoned={tombstoned:?} dropped={dropped:?}",
                scan.probes_honest,
                self.cached_nis_items.len(),
            ));
        }
        self.cached_ui_order_by_identity = std::mem::take(&mut scan.ui_order_by_identity);
        self.cached_promoted_by_identity = std::mem::take(&mut scan.promoted_by_identity);
        self.cached_uia_hints = std::mem::take(&mut scan.uia_hints);
        self.cached_show_all_tray_icons = scan.show_all_tray_icons;
        self.local_order_hints.clear();

        if force_nis_registry_read {
            self.apply_forced_nis_promotion();
        }
        self.prune_after_nis_scan(scan);
        true
    }

    fn lookup_ui_order_hint(&self, entry: &TrayIconEntry) -> Option<usize> {
        self.local_order_hints.get(&entry.id).copied().or_else(|| {
            lookup_cached_identity_value(
                &self.cached_ui_order_by_identity,
                entry.guid.as_deref(),
                &entry.exe_name,
                entry.uid,
            )
        })
    }

    fn merge_all_source_rows(
        &self,
        toolbar_updated_keys: &HashSet<TrayRuntimeKey>,
    ) -> Vec<(TrayIconEntry, Option<usize>, bool)> {
        // Re-judge the cached registry rows against the tap/proxy records that exist RIGHT NOW: an
        // application that just re-registered through the tap/proxy (`NIM_ADD`) immediately ghosts
        // every stale registry row of its window, without waiting for the next registry rescan.
        let dedupe_ctx = self.nis_dedupe_context();
        let merge_verdicts = classify_nis_rows(&self.cached_nis_items, &dedupe_ctx);
        log_nis_merge_drops(&self.cached_nis_items, &merge_verdicts);
        let nis_metas: Vec<NisItemMeta> = self
            .cached_nis_items
            .iter()
            .zip(merge_verdicts)
            .filter(|(_, v)| v.is_none())
            .map(|(m, _)| m.clone())
            .collect();

        // Authoritative priority order:
        //   1. `tap_items` (real-time read-only bypass on Explorer's `Shell_TrayWnd`),
        //   2. `proxy_items` (overlay proxy),
        //   3. `com_items` (`ToolbarWindow32` / `ITrayNotify`),
        //   4. `nis_metas` (`NotifyIconSettings` registry fallback).
        let mut merged_rows: Vec<(TrayIconEntry, Option<usize>, bool)> = self
            .tap_order
            .iter()
            .filter_map(|k| {
                self.tap_items
                    .get(k)
                    .map(|r| (r.entry.clone(), self.lookup_ui_order_hint(&r.entry), false))
            })
            .collect();

        for k in &self.proxy_order {
            if let Some(rec) = self.proxy_items.get(k) {
                if let Some((existing, ui_ord, _)) = merged_rows
                    .iter_mut()
                    .find(|(e, _, _)| Self::entries_match(e, &rec.entry))
                {
                    Self::merge_enrichment(existing, &rec.entry, rec.entry.is_promoted);
                    if ui_ord.is_none() {
                        *ui_ord = self.lookup_ui_order_hint(&rec.entry);
                    }
                } else {
                    let ord = self.lookup_ui_order_hint(&rec.entry);
                    merged_rows.push((rec.entry.clone(), ord, false));
                }
            }
        }

        for k in &self.com_order {
            if let Some(com_entry) = self.com_items.get(k) {
                if self.is_entry_tombstoned(com_entry) {
                    continue;
                }
                if let Some((existing, ui_ord, _)) = merged_rows
                    .iter_mut()
                    .find(|(e, _, _)| Self::entries_match(e, com_entry))
                {
                    let owned_by_tap = self.tap_items.contains_key(&existing.id);
                    Self::merge_enrichment(existing, com_entry, com_entry.is_promoted);
                    if !owned_by_tap {
                        let toolbar_updated =
                            toolbar_updated_keys.contains(&(com_entry.hwnd, com_entry.uid));
                        Self::merge_live_toolbar_frame(existing, com_entry, toolbar_updated);
                    }
                    if ui_ord.is_none() {
                        *ui_ord = self.lookup_ui_order_hint(com_entry);
                    }
                } else {
                    let ord = self.lookup_ui_order_hint(com_entry);
                    merged_rows.push((com_entry.clone(), ord, false));
                }
            }
        }

        self.merge_nis_fallback_rows(nis_metas, &mut merged_rows);
        merged_rows
    }

    fn merge_nis_fallback_rows(
        &self,
        nis_metas: Vec<NisItemMeta>,
        merged_rows: &mut Vec<(TrayIconEntry, Option<usize>, bool)>,
    ) {
        let tap_authoritative =
            self.tap_active && !within_taskbar_created_grace(monotonic_ms_now());
        for meta in nis_metas {
            if self.is_entry_tombstoned(&meta.entry) {
                continue;
            }
            let explicit_demoted = meta.explicit_reg_promoted == Some(false);
            if let Some((existing, ui_ord, demoted)) = merged_rows
                .iter_mut()
                .find(|(e, _, _)| Self::entries_match(e, &meta.entry))
            {
                // A tap/proxy record's identity is exactly what the application registered. A
                // registry row that merely resolves to the same window must never lend it a GUID.
                let unbound_live = existing.guid.is_none()
                    && (self.tap_items.contains_key(&existing.id)
                        || self.proxy_items.contains_key(&existing.id));
                Self::merge_enrichment(existing, &meta.entry, meta.is_promoted);
                if unbound_live {
                    existing.guid = None;
                }
                if ui_ord.is_none() {
                    *ui_ord = meta.ui_order.or_else(|| {
                        lookup_cached_identity_value(
                            &self.cached_ui_order_by_identity,
                            meta.entry.guid.as_deref(),
                            &meta.entry.exe_name,
                            meta.entry.uid,
                        )
                    });
                }
                if explicit_demoted {
                    *demoted = true;
                }
            } else {
                let reregister_useless =
                    tap_authoritative && tray_reregister_known_useless(&meta.entry.exe_name);
                if should_include_unmatched_nis_item(
                    self.strict_live_only,
                    tap_authoritative,
                    reregister_useless,
                    &meta,
                ) {
                    let ord = self
                        .local_order_hints
                        .get(&meta.entry.id)
                        .copied()
                        .or(meta.ui_order)
                        .or_else(|| {
                            lookup_cached_identity_value(
                                &self.cached_ui_order_by_identity,
                                meta.entry.guid.as_deref(),
                                &meta.entry.exe_name,
                                meta.entry.uid,
                            )
                        });
                    merged_rows.push((meta.entry, ord, explicit_demoted));
                }
            }
        }
    }

    fn enrich_live_promotion(
        &mut self,
        merged_rows: &mut [(TrayIconEntry, Option<usize>, bool)],
        explorer_reachable: bool,
        did_nis_scan: bool,
        check_explorer_rects: bool,
    ) {
        // Post-merge live promotion enrichment using each merged icon's live tooltip, `(hwnd, uid)`,
        // GUID, cached Windows 11 `Shell_TrayWnd` UIA hints, and live `Shell_NotifyIconGetRect`
        // (with shared-chevron coordinate deduplication so overflow icons never false-promote).
        // Explicit `IsPromoted == 0` registry demotions are respected so unpinning an icon never
        // bounces back due to stale hidden-`Shell_TrayWnd` rects.
        let mut live_promoted_ids: Vec<TrayIconEntry> = Vec::new();
        for (entry, _, explicit_demoted) in merged_rows.iter_mut() {
            if !entry.is_visible {
                continue;
            }
            if self.cached_show_all_tray_icons {
                entry.is_promoted = true;
                continue;
            }
            if !entry.is_promoted && !*explicit_demoted && !self.cached_uia_hints.is_empty() {
                let exe_stem = uia_match_exe_stem(entry.guid.as_deref(), &entry.exe_name);
                if match_explorer_uia_hint_status(
                    entry.guid.as_deref(),
                    &entry.tooltip,
                    exe_stem,
                    &self.cached_uia_hints,
                )
                .is_primary_taskbar()
                {
                    entry.is_promoted = true;
                    live_promoted_ids.push(entry.clone());
                }
            }
        }
        if explorer_reachable
            && (did_nis_scan || check_explorer_rects)
            && !merged_rows.is_empty()
            && !crate::explorer_guard::is_native_tray_borrowed()
        {
            let mut probes: Vec<ExplorerRectProbeResult> = merged_rows
                .iter()
                .map(|(entry, _, _)| {
                    if entry.is_visible {
                        probe_entry_explorer_rect_status(entry)
                    } else {
                        ExplorerRectProbeResult::NotRegistered
                    }
                })
                .collect();
            deduplicate_shared_chevron_rect_coords(&mut probes);
            for ((entry, _, explicit_demoted), probe) in merged_rows.iter_mut().zip(probes) {
                if entry.is_visible
                    && !entry.is_promoted
                    && !*explicit_demoted
                    && probe.is_visible_on_primary_taskbar()
                {
                    entry.is_promoted = true;
                    live_promoted_ids.push(entry.clone());
                }
            }
        }
        for promoted in &live_promoted_ids {
            for rec in self.tap_items.values_mut() {
                if Self::entries_match(&rec.entry, promoted) {
                    rec.entry.is_promoted = true;
                }
            }
            for rec in self.proxy_items.values_mut() {
                if Self::entries_match(&rec.entry, promoted) {
                    rec.entry.is_promoted = true;
                }
            }
            for com_entry in self.com_items.values_mut() {
                if Self::entries_match(com_entry, promoted) {
                    com_entry.is_promoted = true;
                }
            }
        }
    }

    fn sync_proxy_identities(&mut self, merged_rows: &[(TrayIconEntry, Option<usize>, bool)]) {
        // Sync identity lookup table for `Shell_NotifyIconGetRect` (`dwData == 3`) and `EVENT_OBJECT_DESTROY`
        // liveness watch before visibility filtering so hidden or unbound (`hwnd == 0`) icons remain tracked.
        let build_rect_identity = |e: &TrayIconEntry| -> ProxyRectIdentity {
            let pid = if e.hwnd != 0 {
                let mut p: u32 = 0;
                unsafe {
                    let _ = GetWindowThreadProcessId(HWND(e.hwnd as *mut c_void), Some(&mut p));
                }
                p
            } else {
                self.nis_pids_by_id
                    .get(&e.id)
                    .and_then(|pids| pids.first().copied())
                    .unwrap_or(0)
            };
            let exe_key = if !e.exe_name.is_empty() {
                normalize_path_key(&resolve_notify_icon_exe_path(&e.exe_name))
            } else {
                String::new()
            };
            ProxyRectIdentity {
                id: e.id.clone(),
                hwnd: e.hwnd,
                uid: e.uid,
                guid: e.guid.clone(),
                exe_key,
                pid,
            }
        };
        let mut identities =
            Vec::with_capacity(self.tap_items.len() + self.proxy_items.len() + merged_rows.len());
        for rec in self.tap_items.values() {
            identities.push(build_rect_identity(&rec.entry));
        }
        for rec in self.proxy_items.values() {
            if !self.tap_items.contains_key(&rec.entry.id) {
                identities.push(build_rect_identity(&rec.entry));
            }
        }
        for (e, _, _) in merged_rows {
            if !self.tap_items.contains_key(&e.id) && !self.proxy_items.contains_key(&e.id) {
                identities.push(build_rect_identity(e));
            }
        }
        if let Ok(mut id_guard) = self.proxy_identities.write() {
            *id_guard = identities;
        }

        // Maintain `tracked_pids_by_id` from live identities so kernel `ProcessExitMonitor`
        // notifications can evict icons even after `GetWindowThreadProcessId(dead_hwnd)` returns 0.
        let mut active_ids_for_pids: HashSet<String> = HashSet::new();
        if let Ok(id_guard) = self.proxy_identities.read() {
            for item in id_guard.iter() {
                active_ids_for_pids.insert(item.id.clone());
                if item.pid != 0 {
                    self.tracked_pids_by_id.insert(item.id.clone(), item.pid);
                }
            }
        }
        self.tracked_pids_by_id
            .retain(|id, _| active_ids_for_pids.contains(id));
    }

    fn commit_snapshot_if_changed(&mut self, list: Vec<TrayIconEntry>) -> Option<Vec<TrayIconEntry>> {
        let mut snap = self
            .shared_snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let changed = *snap != list;
        let current_membership: Vec<String> = list.iter().map(|e| e.id.clone()).collect();
        let membership_changed = current_membership != self.last_logged_membership;
        if !self.initial_summary_logged || (changed && membership_changed) {
            self.initial_summary_logged = true;
            self.last_logged_membership = current_membership;
            let explorer_raw = find_explorer_primary_tray_hwnd().map_or(0, |h| h.0 as isize);
            crate::logger::log_info(format!(
                "tray sync summary: explorer=0x{explorer_raw:x} tap={} proxy={} com={} nis_total={} committed={} strict_live={}",
                self.tap_items.len(),
                self.proxy_items.len(),
                self.com_items.len(),
                self.cached_nis_items.len(),
                list.len(),
                self.strict_live_only
            ));
        }
        if !changed {
            return None;
        }
        *snap = list.clone();
        Some(list)
    }

    /// Advances `tray_tap` visual timers & pending local/blink overrides in O(K) memory without
    /// running `ToolbarWindow32` cross-process memory scans; commits only when state changed.
    pub(in crate::tray) fn tick_tap_visual_timers_and_commit(
        &mut self,
        now_ms: u64,
    ) -> Option<Vec<TrayIconEntry>> {
        let mut dirty = self.absorb_pending_local_override();
        dirty |= self.absorb_pending_blink_clears();
        dirty |= self.advance_proxy_visual_timers(now_ms);
        if !dirty {
            return None;
        }
        let empty_keys = HashSet::new();
        let mut merged_rows = self.merge_all_source_rows(&empty_keys);
        self.sync_proxy_identities(&merged_rows);
        merged_rows.retain(|(e, _, _)| e.is_visible);
        let mut seen_ids = HashSet::with_capacity(merged_rows.len());
        merged_rows.retain(|(e, _, _)| seen_ids.insert(e.id.clone()));
        merged_rows.sort_by_key(|(entry, ui_ord, _)| {
            (entry.is_promoted, ui_ord.unwrap_or(usize::MAX))
        });
        let list: Vec<TrayIconEntry> = merged_rows.into_iter().map(|(e, _, _)| e).collect();
        self.commit_snapshot_if_changed(list)
    }

    pub(in crate::tray) fn rebuild_and_commit(
        &mut self,
        toolbar_only_mode: bool,
        force_nis_registry_read: bool,
        allow_nis_rescan: bool,
    ) -> Option<Vec<TrayIconEntry>> {
        let _ = self.absorb_pending_local_override();
        let _ = self.absorb_pending_blink_clears();
        let now_ms = monotonic_ms_now();
        let toolbar_updated_keys: HashSet<TrayRuntimeKey> =
            if !self.tap_active || toolbar_only_mode {
                let toolbar_poll = self.toolbar_scanner.poll_live(now_ms);
                for entry in &toolbar_poll.entries {
                    if entry.callback_message != 0 {
                        record_verified_tray_callback(
                            &entry.id,
                            entry.hwnd,
                            entry.uid,
                            entry.callback_message,
                            entry.version,
                            true,
                        );
                    }
                }
                let keys: HashSet<TrayRuntimeKey> = toolbar_poll
                    .changed_revisions
                    .iter()
                    .map(|(k, _)| *k)
                    .chain(toolbar_poll.blinking_changes.iter().map(|(k, _)| *k))
                    .collect();
                let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
                self.prune_dead_source_records(explorer_reachable);
                self.sync_toolbar_com_items(toolbar_only_mode, toolbar_poll);
                keys
            } else {
                let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
                self.prune_dead_source_records(explorer_reachable);
                HashSet::new()
            };

        // Advance `1200 ms` Ghost Hold expiration & `2.2 s` blink idle auto-clear for Win11
        // `Shell_TrayWnd` proxy items on every `120 ms` tick.
        let _ = self.advance_proxy_visual_timers(now_ms);

        let mut check_explorer_rects = false;
        let mut check_explorer_uia_only = false;
        if allow_nis_rescan && !force_nis_registry_read {
            self.liveness_tick_counter = self.liveness_tick_counter.wrapping_add(1);
            check_explorer_rects =
                self.liveness_tick_counter.is_multiple_of(EXPLORER_SYNC_PROBE_STRIDE);
            check_explorer_uia_only =
                self.liveness_tick_counter.is_multiple_of(EXPLORER_UIA_ONLY_PROBE_STRIDE);
        }

        let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
        self.update_proxy_explorer_sync_ticks(explorer_reachable, check_explorer_rects);

        // Always prune tombstones for destroyed `!IsWindow` HWNDs on every commit so transient
        // tray helper windows never accumulate in `deleted_identities`.
        self.deleted_identities.retain(|tok| {
            if tok.starts_with("hwnd:") {
                is_hwnd_token_alive(tok)
            } else {
                true
            }
        });

        // Refresh Tier 1 (`HKCU\Control Panel\NotifyIconSettings`) for `IsPromoted`, fallback icons,
        // live Explorer UIA primary-tray hints, and Explorer-rect-verified live icons.
        let did_nis_scan = self.refresh_nis_cache_and_apply(
            force_nis_registry_read,
            allow_nis_rescan,
            check_explorer_rects,
            check_explorer_uia_only,
        );
        if self.path_icon_cache.len() > 128 {
            let live_exes: HashSet<&str> = self
                .tap_items
                .values()
                .map(|r| r.entry.exe_name.as_str())
                .chain(self.proxy_items.values().map(|r| r.entry.exe_name.as_str()))
                .chain(self.com_items.values().map(|e| e.exe_name.as_str()))
                .chain(self.cached_nis_items.iter().map(|m| m.entry.exe_name.as_str()))
                .collect();
            self.path_icon_cache
                .retain(|k, _| live_exes.contains(k.as_str()));
        }

        let mut merged_rows = self.merge_all_source_rows(&toolbar_updated_keys);
        self.enrich_live_promotion(
            &mut merged_rows,
            explorer_reachable,
            did_nis_scan,
            check_explorer_rects,
        );
        self.sync_proxy_identities(&merged_rows);

        merged_rows.retain(|(e, _, _)| e.is_visible);

        // Ensure deterministic deduplication by `id` and sort promoted icons LAST (rightmost in UI),
        // preserving Windows 11 `UIOrderList` order within BOTH the collapsible and promoted zones.
        let mut seen_ids = HashSet::with_capacity(merged_rows.len());
        merged_rows.retain(|(e, _, _)| seen_ids.insert(e.id.clone()));
        merged_rows.sort_by_key(|(entry, ui_ord, _)| {
            (entry.is_promoted, ui_ord.unwrap_or(usize::MAX))
        });
        let list: Vec<TrayIconEntry> = merged_rows.into_iter().map(|(e, _, _)| e).collect();
        prune_verified_tray_callbacks(&seen_ids);

        self.commit_snapshot_if_changed(list)
    }
}
