//! Shared identity tokenization, tombstone filtering, NIS deduplication context, seed
//! retirement, cross-source entry matching, enrichment, and promotion helpers for [`TrayState`].

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use crate::icons::{IconRgba, extract_tray_stage_c_fallback_icon};
use crate::window_tracker::normalize_path_key;

use super::super::core::compute_tray_frame_hash;
use super::super::enumerate::{
    NisDedupeContext, NisItemMeta, lookup_cached_identity_value,
};
use super::super::tap_protocol::TAP_NIS_HIDDEN;
use super::super::types::{
    BLANK_FRAME_HASH, TrayIconEntry, classify_explorer_allowlisted_guid, normalized_guid_string,
    resolve_notify_icon_exe_path,
};
use super::super::uia::{match_explorer_uia_hint_status, uia_match_exe_stem};
use super::model::TrayState;

pub(super) fn preserve_evicted_nis_hints(
    ui_order_map: &mut HashMap<String, usize>,
    promoted_map: &mut HashMap<String, bool>,
    meta: &NisItemMeta,
) {
    let norm_evicted_exe =
        normalize_path_key(&resolve_notify_icon_exe_path(&meta.entry.exe_name));
    let norm_evicted_guid = normalized_guid_string(meta.entry.guid.as_deref());
    if let Some(ord) = meta.ui_order {
        if let Some(ref g) = norm_evicted_guid {
            ui_order_map.entry(format!("guid:{g}")).or_insert(ord);
        }
        if !norm_evicted_exe.is_empty() {
            ui_order_map
                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                .or_insert(ord);
            if meta.explorer_allowlisted_guid.is_none() {
                ui_order_map
                    .entry(format!("exe:{norm_evicted_exe}"))
                    .or_insert(ord);
            }
        }
    }
    if let Some(promo) = meta.explicit_reg_promoted {
        if let Some(ref g) = norm_evicted_guid {
            promoted_map.entry(format!("guid:{g}")).or_insert(promo);
        }
        if !norm_evicted_exe.is_empty() {
            promoted_map
                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                .or_insert(promo);
            if meta.explorer_allowlisted_guid.is_none() {
                promoted_map
                    .entry(format!("exe:{norm_evicted_exe}"))
                    .or_insert(promo);
            }
        }
    }
}

impl TrayState {
    pub(in crate::tray) fn identity_tokens(
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
        exe_name: &str,
    ) -> Vec<String> {
        let mut out = Vec::with_capacity(2);
        if let Some(g) = guid_str
            && !g.is_empty()
        {
            out.push(format!(
                "guid:{}",
                g.trim().trim_matches(['{', '}']).to_ascii_lowercase()
            ));
        }
        if hwnd != 0 {
            out.push(format!("hwnd:{hwnd:#x}:uid:{uid}"));
        }
        // Only fall back to an executable-wide token when neither `guid` nor `hwnd` identifies
        // the specific tray icon, preventing a transient `NIM_DELETE` from tombstoning sibling
        // or recreated icons of the same process.
        if out.is_empty() {
            let norm_exe = normalize_path_key(Path::new(exe_name));
            if !norm_exe.is_empty() {
                out.push(format!("exe:{norm_exe}"));
            }
        }
        out
    }

    /// Live proxy registrations in the shape
    /// [`classify_nis_rows`](super::super::enumerate::classify_nis_rows) compares them against
    /// the cached registry rows.
    pub(in crate::tray) fn nis_dedupe_context(&self) -> NisDedupeContext {
        let mut ctx = NisDedupeContext {
            explorer_verified_ids: self.nis_explorer_verified_ids.clone(),
            ..Default::default()
        };
        for rec in self.tap_items.values() {
            let e = &rec.entry;
            if !e.is_visible {
                // Explicitly hidden via `NIS_HIDDEN`: suppress matching exact NIS row so a hidden
                // app icon does not reappear through stale registry snapshots.
                if (rec.dw_state & TAP_NIS_HIDDEN) != 0 {
                    if let Some(g) =
                        normalized_guid_string(e.guid.as_deref()).filter(|g| !g.is_empty())
                    {
                        ctx.proxy_guids.insert(g);
                    } else if e.hwnd != 0 {
                        ctx.proxy_slots.insert((e.hwnd, e.uid));
                    }
                }
                continue;
            }
            record_visible_entry_in_dedupe_ctx(&mut ctx, e);
        }
        for rec in self.proxy_items.values() {
            if !rec.entry.is_visible {
                continue;
            }
            record_visible_entry_in_dedupe_ctx(&mut ctx, &rec.entry);
        }
        ctx
    }

    pub(in crate::tray) fn is_entry_tombstoned(&self, entry: &TrayIconEntry) -> bool {
        if self.deleted_identities.is_empty() {
            return false;
        }
        Self::identity_tokens(entry.hwnd, entry.uid, entry.guid.as_deref(), &entry.exe_name)
            .iter()
            .any(|tok| self.deleted_identities.contains(tok))
    }

    pub(in crate::tray) fn set_tap_active(&mut self, active: bool) {
        self.tap_active = active;
    }

    /// Seed hand-off on a live `NIM_ADD`: drops every Explorer seed row (`com_items`, i.e. the
    /// `ToolbarWindow32` snapshot) whose owner belongs to the same process as `live_hwnd` but
    /// describes a different `(hwnd, uid, guid)` registration. When an application answers
    /// `TaskbarCreated` by re-creating its tray window, the old seed row would otherwise linger
    /// next to the fresh live record as a duplicate icon.
    pub(in crate::tray) fn retire_explorer_seed_rows_of_owner(
        &mut self,
        live_hwnd: isize,
        live_uid: u32,
        live_guid: Option<&str>,
    ) {
        if live_hwnd == 0 {
            return;
        }
        let mut owner_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(
                HWND(live_hwnd as *mut c_void),
                Some(&mut owner_pid),
            );
        }
        if owner_pid == 0 {
            return;
        }
        let live_probe = TrayIconEntry {
            hwnd: live_hwnd,
            uid: live_uid,
            guid: live_guid.map(str::to_string),
            ..Default::default()
        };
        let stale: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, com)| {
                if com.hwnd == 0 || (com.hwnd == live_hwnd && com.uid == live_uid) {
                    return false;
                }
                let mut pid: u32 = 0;
                unsafe {
                    let _ = GetWindowThreadProcessId(
                        HWND(com.hwnd as *mut c_void),
                        Some(&mut pid),
                    );
                }
                pid == owner_pid && !Self::entries_match(com, &live_probe)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            crate::logger::log_info(format!(
                "tray seed retired: Explorer seed row '{key}' superseded by live NIM_ADD of pid {owner_pid}"
            ));
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
    }

    pub(in crate::tray) fn resolve_cached_path_icon(&mut self, exe_path: &str) -> Option<IconRgba> {
        if exe_path.is_empty() {
            return None;
        }
        let target_px = self.icon_target_px;
        self.path_icon_cache
            .entry(exe_path.to_string())
            .or_insert_with(|| {
                extract_tray_stage_c_fallback_icon(0, Some(Path::new(exe_path)), target_px)
            })
            .clone()
    }

    pub(in crate::tray) fn is_id_tombstoned(
        &self,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
    ) -> bool {
        if self.deleted_identities.is_empty() {
            return false;
        }
        if let Some(g) = guid_str
            && !g.is_empty()
        {
            let g_tok = format!(
                "guid:{}",
                g.trim().trim_matches(['{', '}']).to_ascii_lowercase()
            );
            if self.deleted_identities.contains(&g_tok) {
                return true;
            }
        }
        hwnd != 0
            && self
                .deleted_identities
                .contains(&format!("hwnd:{hwnd:#x}:uid:{uid}"))
    }

    pub(in crate::tray) fn entries_match(a: &TrayIconEntry, b: &TrayIconEntry) -> bool {
        if a.id == b.id {
            return true;
        }
        if let (Some(ga), Some(gb)) = (&a.guid, &b.guid) {
            return ga == gb;
        }
        if a.hwnd != 0 && b.hwnd != 0 && a.hwnd == b.hwnd {
            if a.uid == b.uid {
                return true;
            }
            if a.uid != 0 && b.uid != 0 {
                return false;
            }
        }
        let na = normalize_path_key(Path::new(&a.exe_name));
        let nb = normalize_path_key(Path::new(&b.exe_name));
        if na.ends_with(r"\explorer.exe") && (a.guid.is_some() || b.guid.is_some()) {
            return false;
        }
        !na.is_empty()
            && na == nb
            && (a.hwnd == 0 || b.hwnd == 0 || a.uid == 0 || b.uid == 0 || a.uid == b.uid)
    }

    pub(in crate::tray) fn merge_enrichment(
        dst: &mut TrayIconEntry,
        src: &TrayIconEntry,
        is_promoted: bool,
    ) {
        if is_promoted {
            dst.is_promoted = true;
        }
        // NEVER overwrite an intentional blank blink-off frame or ghost-held blank frame with a
        // stale Tier-1 `NotifyIconSettings` static snapshot!
        if dst.icon.is_none() && !dst.is_blank_frame && src.icon.is_some() {
            dst.icon = src.icon.clone();
            if dst.frame_hash == BLANK_FRAME_HASH {
                dst.frame_hash = compute_tray_frame_hash(dst.icon.as_ref());
            }
            if dst.frame_revision == 0 && dst.frame_hash != BLANK_FRAME_HASH {
                dst.frame_revision = src.frame_revision.max(1);
            }
        }
        if src.is_blinking {
            dst.is_blinking = true;
        }
        if dst.tooltip.is_empty() && !src.tooltip.is_empty() {
            dst.tooltip = src.tooltip.clone();
        }
        if dst.exe_name.is_empty() && !src.exe_name.is_empty() {
            dst.exe_name = src.exe_name.clone();
        }
        if dst.hwnd == 0 && src.hwnd != 0 {
            dst.hwnd = src.hwnd;
            dst.uid = src.uid;
        }
        if dst.callback_message == 0 && src.callback_message != 0 {
            dst.callback_message = src.callback_message;
        }
        if dst.version == 0 && src.version != 0 {
            dst.version = src.version;
        }
        if dst.guid.is_none() && src.guid.is_some() {
            dst.guid = src.guid.clone();
        }
    }

    /// Propagates live `TrayScanner` (`ToolbarWindow32`) frame state (`icon`, `frame_hash`,
    /// `frame_revision`, `is_blank_frame`, `is_blinking`) onto a matching `proxy_items` row when
    /// `NIM_MODIFY` bypassed the `Shell_TrayWnd` proxy and updated Explorer's toolbar directly.
    pub(in crate::tray) fn merge_live_toolbar_frame(
        dst: &mut TrayIconEntry,
        src: &TrayIconEntry,
        toolbar_updated: bool,
    ) {
        if toolbar_updated || src.frame_revision > dst.frame_revision {
            dst.icon = src.icon.clone();
            dst.frame_hash = src.frame_hash;
            dst.frame_revision = src.frame_revision;
            dst.is_blank_frame = src.is_blank_frame;
            dst.is_blinking = src.is_blinking;
        }
    }

    pub(super) fn clear_tombstones_on_upsert(
        &mut self,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
        resolved_exe: &str,
        is_add: bool,
    ) {
        for tok in Self::identity_tokens(hwnd, uid, guid_str, resolved_exe) {
            self.deleted_identities.remove(&tok);
        }
        if is_add && !resolved_exe.is_empty() {
            let norm_add_exe = normalize_path_key(Path::new(resolved_exe));
            if !norm_add_exe.is_empty() {
                self.deleted_identities.remove(&format!("exe:{norm_add_exe}"));
            }
        }
    }

    pub(super) fn has_sibling_icon_across_sources(
        &self,
        norm_del_exe: &str,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
        include_tap: bool,
    ) -> bool {
        if norm_del_exe.is_empty() {
            return false;
        }
        let is_deleted_identity = |h: isize, u: u32, g: Option<&str>| {
            (guid_str.is_some() && g == guid_str) || (hwnd != 0 && h == hwnd && u == uid)
        };
        let in_tap = include_tap
            && self.tap_items.values().any(|rec| {
                rec.entry.is_visible
                    && normalize_path_key(Path::new(&rec.entry.exe_name)) == norm_del_exe
                    && !is_deleted_identity(
                        rec.entry.hwnd,
                        rec.entry.uid,
                        rec.entry.guid.as_deref(),
                    )
            });
        in_tap
            || self.proxy_items.values().any(|rec| {
                rec.entry.is_visible
                    && normalize_path_key(Path::new(&rec.entry.exe_name)) == norm_del_exe
                    && !is_deleted_identity(
                        rec.entry.hwnd,
                        rec.entry.uid,
                        rec.entry.guid.as_deref(),
                    )
            })
            || self.com_items.values().any(|item| {
                normalize_path_key(Path::new(&item.exe_name)) == norm_del_exe
                    && !is_deleted_identity(item.hwnd, item.uid, item.guid.as_deref())
            })
            || self.cached_nis_items.iter().any(|meta| {
                let row_guid = meta.entry.guid.as_deref();
                // Only an IDENTIFIABLE registry row (bound `hwnd` or GUID, and a real
                // `uid` or GUID) proves a distinct sibling icon; unbound (`hwnd == 0`)
                // and `uid == 0` placeholder rows describe the very icon being deleted.
                let identifiable = (meta.entry.hwnd != 0 || row_guid.is_some())
                    && (meta.entry.uid != 0 || row_guid.is_some());
                identifiable
                    && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe
                    && !is_deleted_identity(meta.entry.hwnd, meta.entry.uid, row_guid)
            })
    }

    pub(super) fn resolve_initial_promoted(
        &self,
        prev_promoted: bool,
        merged_guid: Option<&str>,
        final_hwnd: isize,
        uid: u32,
        resolved_exe: &str,
        tooltip: &str,
    ) -> bool {
        let norm_exe_for_promo = if resolved_exe.is_empty() {
            String::new()
        } else {
            normalize_path_key(Path::new(resolved_exe))
        };
        let is_explorer_allowlisted =
            classify_explorer_allowlisted_guid(merged_guid).is_some();
        let exe_stem_for_promo = uia_match_exe_stem(merged_guid, resolved_exe);
        prev_promoted
            || self.cached_show_all_tray_icons
            || lookup_cached_identity_value(
                &self.cached_promoted_by_identity,
                merged_guid,
                resolved_exe,
                uid,
            )
            .unwrap_or(false)
            || self.cached_nis_items.iter().any(|m| {
                m.is_promoted
                    && ((merged_guid.is_some() && m.entry.guid.as_deref() == merged_guid)
                        || (final_hwnd != 0 && m.entry.hwnd == final_hwnd && m.entry.uid == uid)
                        || (!is_explorer_allowlisted
                            && !norm_exe_for_promo.is_empty()
                            && normalize_path_key(Path::new(&m.entry.exe_name))
                                == norm_exe_for_promo
                            && (m.entry.uid == 0 || uid == 0 || m.entry.uid == uid)))
            })
            || match_explorer_uia_hint_status(
                merged_guid,
                tooltip,
                exe_stem_for_promo,
                &self.cached_uia_hints,
            )
            .is_primary_taskbar()
    }
}

fn record_visible_entry_in_dedupe_ctx(ctx: &mut NisDedupeContext, e: &TrayIconEntry) {
    let file_name = Path::new(&e.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let norm_exe = normalize_path_key(Path::new(&e.exe_name));
    if !file_name.is_empty() {
        ctx.proxy_file_names.insert(file_name.clone());
    }
    if !norm_exe.is_empty() {
        ctx.proxy_exes.insert(norm_exe);
    }
    match normalized_guid_string(e.guid.as_deref()).filter(|g| !g.is_empty()) {
        Some(g) => {
            ctx.proxy_guids.insert(g);
        }
        None => {
            if e.hwnd != 0 {
                ctx.proxy_slots.insert((e.hwnd, e.uid));
            }
            if !file_name.is_empty() {
                ctx.proxy_exe_uids.insert((file_name, e.uid));
            }
        }
    }
}
