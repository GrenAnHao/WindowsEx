//! `Shell_TrayWnd` `WM_COPYDATA` proxy event ingestion (`upsert_from_proxy`).

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::icons::IconRgba;
use crate::window_tracker::normalize_path_key;

use super::super::click::{
    attach_version_to_verified_callback, forget_tray_reregister_useless,
    record_verified_tray_callback,
};
use super::super::core::{TrayIconFrame, compute_tray_frame_hash};
use super::super::enumerate::{
    find_notify_icon_snapshot_icon, is_entry_registered_in_explorer,
};
use super::super::proxy::{ParsedShellTrayEvent, is_excluded_proxy_exe};
use super::super::types::{
    BLANK_FRAME_HASH, NIF_ICON_FLAG, NIF_MESSAGE_FLAG, NIF_STATE_FLAG, NIF_TIP_FLAG,
    NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3, TRAY_GHOST_HOLD_MS, TrayIconEntry,
    explorer_tray_is_rendering, monotonic_ms_now, within_taskbar_created_grace,
};
use super::super::uia::{
    LAST_MODIFY_LABEL_LEARN_MS, learned_overflow_tray_labels, normalized_exe_label_key,
    persist_tray_label,
};
use super::matching::preserve_evicted_nis_hints;
use super::model::{
    NisDeleteEvictionInput, ProxyTrayRecord, TrayState, format_guid, make_tray_id,
    nis_delete_evicts_row,
};

struct ProxyVisualArgs<'a> {
    key: &'a str,
    ev: &'a ParsedShellTrayEvent,
    decoded_frame: Option<TrayIconFrame>,
    prev: Option<&'a TrayIconEntry>,
    guid_str: Option<&'a str>,
    resolved_exe: &'a str,
    requested_visible: bool,
    now_ms: u64,
}

struct ProxyMetadataFields {
    resolved_exe: String,
    callback_message: u32,
    version: u32,
    tooltip: String,
    requested_visible: bool,
    guid_str: Option<String>,
}

impl TrayState {
    pub(in crate::tray) fn find_proxy_key(
        &self,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
    ) -> String {
        let preferred = make_tray_id(hwnd, uid, guid_str);
        if self.proxy_items.contains_key(&preferred) {
            return preferred;
        }
        if let Some(g) = guid_str
            && let Some((existing_key, _)) = self
                .proxy_items
                .iter()
                .find(|(_, rec)| rec.entry.guid.as_deref() == Some(g))
        {
            return existing_key.clone();
        }
        if hwnd != 0
            && let Some((existing_key, _)) = self
                .proxy_items
                .iter()
                .find(|(_, rec)| rec.entry.hwnd == hwnd && rec.entry.uid == uid)
        {
            return existing_key.clone();
        }
        preferred
    }

    fn resolve_deleted_proxy_exe(
        &self,
        exe_name: String,
        removed_proxy: Option<&ProxyTrayRecord>,
        hwnd: isize,
        guid_str: Option<&str>,
    ) -> String {
        if !exe_name.is_empty() {
            return exe_name;
        }
        if let Some(exe) = removed_proxy
            .map(|r| r.entry.exe_name.clone())
            .filter(|s| !s.is_empty())
        {
            return exe;
        }
        if let Some(exe) = self
            .cached_nis_items
            .iter()
            .find(|m| {
                !m.entry.exe_name.is_empty()
                    && ((guid_str.is_some() && m.entry.guid.as_deref() == guid_str)
                        || (hwnd != 0 && m.entry.hwnd == hwnd))
            })
            .map(|m| m.entry.exe_name.clone())
        {
            return exe;
        }
        if let Some(exe) = self
            .com_items
            .values()
            .find(|item| {
                !item.exe_name.is_empty()
                    && ((guid_str.is_some() && item.guid.as_deref() == guid_str)
                        || (hwnd != 0 && item.hwnd == hwnd))
            })
            .map(|item| item.exe_name.clone())
        {
            return exe;
        }
        self.proxy_identities
            .read()
            .ok()
            .and_then(|ids| {
                ids.iter()
                    .find(|id| {
                        !id.exe_key.is_empty()
                            && ((guid_str.is_some() && id.guid.as_deref() == guid_str)
                                || (hwnd != 0 && id.hwnd == hwnd))
                    })
                    .map(|id| id.exe_key.clone())
            })
            .unwrap_or_default()
    }

    fn handle_proxy_delete(
        &mut self,
        key: &str,
        ev: &ParsedShellTrayEvent,
        guid_str: Option<&str>,
        exe_name: String,
    ) -> Option<Vec<TrayIconEntry>> {
        let removed_proxy = self.proxy_items.remove(key);
        if removed_proxy.is_some() {
            self.proxy_order.retain(|k| k != key);
        }
        self.proxy_visuals.remove(key);
        // Transient `TaskbarCreated` re-registration cycle: the application (still running — it is
        // the caller of this very `Shell_NotifyIcon`) answers our synthetic broadcast with
        // `NIM_DELETE` + `NIM_ADD`. While Explorer's tray is hidden its registration state cannot be
        // probed, and the follow-up `NIM_ADD` may bypass the proxy (Explorer re-stacks its own
        // `Shell_TrayWnd` on top while absorbing the burst). On XAML-only trays there is no
        // `ToolbarWindow32` to re-discover the button, so evicting + tombstoning the durable
        // `NotifyIconSettings` row here lost 火绒 / Realtek / 汽水音乐 until the app restarted.
        // Keep the registry row (zone, order, snapshot) and only drop the proxy record; a matching
        // `NIM_ADD` that does reach us simply re-creates the proxy record and merges back.
        let transient_rereg =
            within_taskbar_created_grace(monotonic_ms_now()) && !explorer_tray_is_rendering();
        if transient_rereg {
            crate::logger::log_info(format!(
                "tray proxy NIM_DELETE hwnd=0x{:x} uid={} exe='{}' treated as TaskbarCreated re-registration (registry row kept)",
                ev.hwnd, ev.uid, exe_name
            ));
            return self.rebuild_and_commit(false, false, false);
        }
        let effective_exe = self.resolve_deleted_proxy_exe(
            exe_name,
            removed_proxy.as_ref(),
            ev.hwnd,
            guid_str,
        );
        let norm_del_exe = normalize_path_key(Path::new(&effective_exe));
        // A transient `NIM_DELETE` of ONE icon must never evict or tombstone its siblings:
        // look for any OTHER icon of the same executable across EVERY source (proxy records
        // registered through our `Shell_TrayWnd` proxy, Explorer `ToolbarWindow32` rows and
        // cached `NotifyIconSettings` rows) — not only `proxy_items`, which misses apps whose
        // icons were all registered before the shell started (registry-only rows).
        let has_sibling_icon =
            self.has_sibling_icon_across_sources(&norm_del_exe, ev.hwnd, ev.uid, guid_str, false);
        let exe_for_tombstone = if has_sibling_icon {
            ""
        } else {
            effective_exe.as_str()
        };
        for tok in Self::identity_tokens(ev.hwnd, ev.uid, guid_str, exe_for_tombstone) {
            self.deleted_identities.insert(tok);
        }

        let matching_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, item)| {
                (guid_str.is_some() && item.guid.as_deref() == guid_str)
                    || (ev.hwnd != 0 && item.hwnd == ev.hwnd && item.uid == ev.uid)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for ck in matching_com {
            self.com_items.remove(&ck);
            self.com_order.retain(|k| k != &ck);
        }

        // `explorer_deleted_same_exe` below trusts `Shell_NotifyIconGetRect`; it is only meaningful
        // while Explorer's XAML tray is actually rendered (hidden tray => every row "missing").
        let explorer_rendering = explorer_tray_is_rendering();
        let mut evicted_nis_tokens: Vec<String> = Vec::new();
        let ui_order_map = &mut self.cached_ui_order_by_identity;
        let promoted_map = &mut self.cached_promoted_by_identity;
        self.cached_nis_items.retain(|meta| {
            let same_exe = !norm_del_exe.is_empty()
                && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe;
            let should_evict = nis_delete_evicts_row(&NisDeleteEvictionInput {
                row_hwnd: meta.entry.hwnd,
                row_uid: meta.entry.uid,
                row_has_guid: meta.entry.guid.is_some(),
                row_guid_matches_deleted: guid_str.is_some()
                    && meta.entry.guid.as_deref() == guid_str,
                row_same_exe: same_exe,
                del_hwnd: ev.hwnd,
                del_uid: ev.uid,
                del_has_guid: guid_str.is_some(),
                has_sibling_icon,
                explorer_rendering,
                row_registered_in_explorer: explorer_rendering
                    && same_exe
                    && !has_sibling_icon
                    && is_entry_registered_in_explorer(&meta.entry),
            });
            if should_evict {
                // Preserve `UIOrderList` and explicit `IsPromoted` metadata across transient
                // `NIM_DELETE` + `NIM_ADD` cycles (e.g. Wallpaper Engine `wallpaper64` on
                // `TaskbarCreated`) so re-added proxy icons keep their original order & zone.
                preserve_evicted_nis_hints(ui_order_map, promoted_map, meta);
                evicted_nis_tokens.extend(Self::identity_tokens(
                    meta.entry.hwnd,
                    meta.entry.uid,
                    meta.entry.guid.as_deref(),
                    &meta.entry.exe_name,
                ));
                if !has_sibling_icon
                    && !norm_del_exe.is_empty()
                    && meta.entry.hwnd == 0
                    && meta.entry.guid.is_none()
                {
                    evicted_nis_tokens.push(format!("exe:{norm_del_exe}"));
                }
            }
            !should_evict
        });
        for tok in evicted_nis_tokens {
            self.deleted_identities.insert(tok);
        }

        self.rebuild_and_commit(false, false, false)
    }

    fn handle_proxy_set_version(
        &mut self,
        key: &str,
        ev: &ParsedShellTrayEvent,
        guid_str: Option<&str>,
    ) -> Option<Vec<TrayIconEntry>> {
        let mut updated_any = false;
        if let Some(ver) = ev.version {
            if let Some(rec) = self.proxy_items.get_mut(key) {
                if rec.entry.version != ver {
                    rec.entry.version = ver;
                    updated_any = true;
                }
                // The proxy record's callback is authoritative (learned from the application's
                // own `NIM_ADD` / `NIM_MODIFY`), so the version binds to it directly.
                record_verified_tray_callback(
                    &rec.entry.id,
                    rec.entry.hwnd,
                    rec.entry.uid,
                    rec.entry.callback_message,
                    ver,
                    true,
                );
            }
            for meta in &mut self.cached_nis_items {
                if (guid_str.is_some() && meta.entry.guid.as_deref() == guid_str)
                    || (ev.hwnd != 0 && meta.entry.hwnd == ev.hwnd && meta.entry.uid == ev.uid)
                {
                    if meta.entry.version != ver {
                        meta.entry.version = ver;
                        updated_any = true;
                    }
                    // A registry row carries NO callback: its `callback_message` is the generic
                    // `WM_USER + 1` guess. Binding the version to that guess (and stamping it
                    // `verified`) overwrote — under the very same `hwnd:` key — the REAL callback
                    // the application's `NIM_ADD` had just taught us, so every later click was
                    // posted to `0x401` with "verified" confidence (Gemini, Realtek, every
                    // `NIM_SETVERSION` caller). Only an already-verified callback may receive
                    // the version.
                    attach_version_to_verified_callback(&meta.entry, ver);
                }
            }
        }
        if updated_any {
            return self.rebuild_and_commit(false, false, false);
        }
        None
    }

    fn maybe_learn_registry_tooltip_on_modify(
        ev: &ParsedShellTrayEvent,
        resolved_exe: &str,
        tooltip: &str,
    ) {
        if ev.dw_message == NIM_MODIFY.0
            && (ev.flags & NIF_TIP_FLAG) != 0
            && !tooltip.trim().is_empty()
        {
            // `NIM_MODIFY` for an icon we only know from the registry (no proxy record): the
            // application itself announces its CURRENT tooltip — exactly the label Explorer's
            // overflow flyout shows for it (e.g. xgTrayIcon.exe -> " Incredibuild Agent -
            // Unsubscribed"). Remember it, so the Explorer-delivered click can match by label.
            let key = normalized_exe_label_key(resolved_exe);
            if !key.is_empty() {
                persist_tray_label(resolved_exe, tooltip);
                if let Ok(mut map) = learned_overflow_tray_labels().write()
                    && map.len() < 256
                {
                    map.insert((ev.hwnd, ev.uid), tooltip.to_string());
                }
                let now_ms = monotonic_ms_now();
                let last = LAST_MODIFY_LABEL_LEARN_MS.load(Ordering::Acquire);
                if last == 0 || now_ms.saturating_sub(last) > 10_000 {
                    let _ = LAST_MODIFY_LABEL_LEARN_MS.compare_exchange(
                        last,
                        now_ms,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    crate::logger::log_info(format!(
                        "tray proxy NIM_MODIFY tooltip learned for registry-only icon hwnd=0x{:x} uid={} exe='{}' tip={:?}",
                        ev.hwnd, ev.uid, resolved_exe, tooltip
                    ));
                }
            }
        } else if ev.dw_message == NIM_MODIFY.0 {
            let now_ms = monotonic_ms_now();
            let last = LAST_MODIFY_LABEL_LEARN_MS.load(Ordering::Acquire);
            if last == 0 || now_ms.saturating_sub(last) > 10_000 {
                let _ = LAST_MODIFY_LABEL_LEARN_MS.compare_exchange(
                    last,
                    now_ms,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                crate::logger::log_info(format!(
                    "tray proxy NIM_MODIFY dropped for registry-only icon hwnd=0x{:x} uid={} flags=0x{:x} cb=0x{:x} ver={:?} tip={:?} exe='{}'",
                    ev.hwnd, ev.uid, ev.flags, ev.callback_message, ev.version, tooltip, resolved_exe
                ));
            }
        }
    }

    fn resolve_proxy_icon_visual(
        &mut self,
        args: ProxyVisualArgs<'_>,
    ) -> (&'static str, Option<IconRgba>, bool, bool, u64) {
        let ProxyVisualArgs {
            key,
            ev,
            decoded_frame,
            prev,
            guid_str,
            resolved_exe,
            requested_visible,
            now_ms,
        } = args;
        let fallback_stage_c_needed = match &decoded_frame {
            Some(TrayIconFrame::InvalidOrMissing) => {
                !self
                    .proxy_visuals
                    .get(key)
                    .is_some_and(|v| v.has_ever_had_visible_icon)
                    && prev.and_then(|e| e.icon.as_ref()).is_none()
            }
            None => {
                requested_visible
                    && !prev.is_some_and(|p| p.is_blank_frame)
                    && prev.and_then(|e| e.icon.as_ref()).is_none()
                    && !self
                        .proxy_visuals
                        .get(key)
                        .is_some_and(|v| v.ghost_hold_since_ms.is_some())
            }
            Some(TrayIconFrame::Visible(_)) | Some(TrayIconFrame::IntentionalBlank) => false,
        };
        let stage_c_icon = if fallback_stage_c_needed {
            // An app re-registering after TaskbarCreated often sends NIM_ADD with NIF_MESSAGE
            // only (QQ) and never re-posts its current icon: the icon Explorer last snapshotted
            // for THIS registration (NotifyIconSettings IconSnapshot) is the real tray glyph,
            // while the executable's own icon is a different picture (the purple clash-verge.exe
            // icon instead of the status icon).
            find_notify_icon_snapshot_icon(
                if ev.hwnd != 0 {
                    ev.hwnd
                } else {
                    prev.map(|e| e.hwnd).unwrap_or(0)
                },
                ev.uid,
                guid_str,
                self.icon_target_px,
            )
            .or_else(|| self.resolve_cached_path_icon(resolved_exe))
        } else {
            None
        };

        let visual = self.proxy_visuals.entry(key.to_string()).or_default();
        let frame_kind = match decoded_frame.as_ref() {
            Some(TrayIconFrame::Visible(_)) => "visible",
            Some(TrayIconFrame::IntentionalBlank) => "blank",
            Some(TrayIconFrame::InvalidOrMissing) => "invalid",
            None => "none",
        };
        let (icon, is_blank_frame, is_visible, frame_hash) = match decoded_frame {
            Some(TrayIconFrame::Visible(ic)) => {
                let h = compute_tray_frame_hash(Some(&ic));
                if h != BLANK_FRAME_HASH {
                    visual.has_ever_had_visible_icon = true;
                    visual.last_visible_icon = Some(ic.clone());
                    visual.ghost_hold_since_ms = None;
                    (Some(ic), false, requested_visible, h)
                } else {
                    visual.ghost_hold_since_ms = None;
                    (None, true, requested_visible, BLANK_FRAME_HASH)
                }
            }
            Some(TrayIconFrame::IntentionalBlank) => {
                // STRICTLY FORBIDDEN to trigger Stage C fallback on intentional blank blink frames.
                visual.ghost_hold_since_ms = None;
                (None, true, requested_visible, BLANK_FRAME_HASH)
            }
            Some(TrayIconFrame::InvalidOrMissing) => {
                if visual.has_ever_had_visible_icon {
                    let since = *visual.ghost_hold_since_ms.get_or_insert(now_ms);
                    let still_held = now_ms.saturating_sub(since) <= TRAY_GHOST_HOLD_MS;
                    (None, true, still_held, BLANK_FRAME_HASH)
                } else {
                    let ic = prev.and_then(|e| e.icon.clone()).or(stage_c_icon);
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, requested_visible, h)
                }
            }
            None => {
                if !requested_visible && visual.has_ever_had_visible_icon {
                    let since = *visual.ghost_hold_since_ms.get_or_insert(now_ms);
                    let still_held = now_ms.saturating_sub(since) <= TRAY_GHOST_HOLD_MS;
                    (None, true, still_held, BLANK_FRAME_HASH)
                } else if requested_visible && visual.ghost_hold_since_ms.is_some() {
                    visual.ghost_hold_since_ms = None;
                    let ic = visual
                        .last_visible_icon
                        .clone()
                        .or_else(|| prev.and_then(|e| e.icon.clone()));
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, true, h)
                } else if prev.is_some_and(|p| p.is_blank_frame) {
                    (None, true, requested_visible, BLANK_FRAME_HASH)
                } else {
                    let ic = prev.and_then(|e| e.icon.clone()).or(stage_c_icon);
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, requested_visible, h)
                }
            }
        };
        (frame_kind, icon, is_blank_frame, is_visible, frame_hash)
    }

    fn prepare_proxy_upsert_fields(
        &mut self,
        ev: &ParsedShellTrayEvent,
        decoded_frame: Option<&TrayIconFrame>,
        exe_name: String,
        guid_str: Option<String>,
        explorer_accepted: bool,
        prev: Option<&TrayIconEntry>,
    ) -> Option<ProxyMetadataFields> {
        // Never allow a trailing `NIM_MODIFY` after `NIM_DELETE` (or a `NIM_MODIFY` rejected by
        // Explorer for an unknown icon) to clear deletion tombstones and resurrect a closed icon.
        if ev.dw_message == NIM_MODIFY.0
            && prev.is_none()
            && (self.is_id_tombstoned(ev.hwnd, ev.uid, guid_str.as_deref()) || !explorer_accepted)
        {
            // Exception: a NIM_MODIFY that carries a decodable NIF_ICON from a live caller window
            // is a full refresh of an icon Explorer refuses to vouch for — e.g. an application
            // that was running before the shell and never re-registered with us (an elevated
            // owner's windows cannot receive our TaskbarCreated broadcast: UIPI blocks it), so
            // Explorer's hidden tray answers 0 for every one of its updates. Dropping them left
            // such icons frozen on their registry snapshot (Clash Verge stuck on the purple
            // startup icon after toggling TUN). Accept it as the live registration instead.
            let carries_icon = (ev.flags & NIF_ICON_FLAG) != 0
                && matches!(decoded_frame, Some(TrayIconFrame::Visible(_)));
            let caller_alive = ev.hwnd != 0
                && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool();
            if self.is_id_tombstoned(ev.hwnd, ev.uid, guid_str.as_deref())
                || !(carries_icon && caller_alive)
            {
                return None;
            }
        }

        let resolved_exe = if !exe_name.is_empty() {
            exe_name
        } else {
            prev.map(|e| e.exe_name.clone()).unwrap_or_default()
        };
        if !resolved_exe.is_empty() && is_excluded_proxy_exe(&resolved_exe, guid_str.as_deref()) {
            return None;
        }

        let callback_message = if (ev.flags & NIF_MESSAGE_FLAG) != 0 && ev.callback_message != 0 {
            ev.callback_message
        } else {
            prev.map(|e| e.callback_message).unwrap_or(0)
        };
        let mut version = prev.map(|e| e.version).unwrap_or(0);
        if version == 0
            && ev.dw_message == NIM_ADD.0
            && let Some(v) = ev.version
            && (v == NOTIFYICON_VERSION_3 || v == NOTIFYICON_VERSION_4)
        {
            version = v;
        }
        let tooltip = if (ev.flags & NIF_TIP_FLAG) != 0 {
            match ev.tooltip.as_deref() {
                Some(t) if !t.is_empty() => t.to_string(),
                _ => prev.map(|e| e.tooltip.clone()).unwrap_or_default(),
            }
        } else {
            prev.map(|e| e.tooltip.clone()).unwrap_or_default()
        };
        let requested_visible = if (ev.flags & NIF_STATE_FLAG) != 0
            && let (Some(st), Some(mask)) = (ev.dw_state, ev.dw_state_mask)
            && (mask & NIS_HIDDEN_FLAG) != 0
        {
            (st & NIS_HIDDEN_FLAG) == 0
        } else {
            prev.map(|e| e.is_visible).unwrap_or(true)
        };

        if prev.is_none() {
            Self::maybe_learn_registry_tooltip_on_modify(ev, &resolved_exe, &tooltip);
        }

        if ev.dw_message == NIM_ADD.0 {
            // Seed hand-off: the application just announced its CURRENT registration. Any
            // Explorer seed row (ToolbarWindow32 snapshot) still belonging to this owner pid
            // but describing ANOTHER (hwnd, uid, guid) is a stale registration (the app
            // re-created its tray window) and would render as a duplicate icon.
            self.retire_explorer_seed_rows_of_owner(ev.hwnd, ev.uid, guid_str.as_deref());
        }
        if ev.dw_message == NIM_ADD.0 || (prev.is_some() && requested_visible) {
            self.clear_tombstones_on_upsert(
                ev.hwnd,
                ev.uid,
                guid_str.as_deref(),
                &resolved_exe,
                ev.dw_message == NIM_ADD.0,
            );
        }

        Some(ProxyMetadataFields {
            resolved_exe,
            callback_message,
            version,
            tooltip,
            requested_visible,
            guid_str,
        })
    }

    pub(in crate::tray) fn upsert_from_proxy(
        &mut self,
        ev: &ParsedShellTrayEvent,
        decoded_frame: Option<TrayIconFrame>,
        exe_name: String,
        explorer_accepted: bool,
    ) -> Option<Vec<TrayIconEntry>> {
        let guid_str = ev.guid.as_ref().and_then(format_guid);
        if ev.hwnd == 0 && guid_str.is_none() {
            return None;
        }
        if !exe_name.is_empty() && is_excluded_proxy_exe(&exe_name, guid_str.as_deref()) {
            return None;
        }
        let key = self.find_proxy_key(ev.hwnd, ev.uid, guid_str.as_deref());

        if ev.dw_message == NIM_DELETE.0 {
            return self.handle_proxy_delete(&key, ev, guid_str.as_deref(), exe_name);
        }
        if ev.dw_message == NIM_SETFOCUS.0 {
            return None;
        }
        if ev.dw_message == NIM_SETVERSION.0 {
            return self.handle_proxy_set_version(&key, ev, guid_str.as_deref());
        }
        if ev.dw_message != NIM_ADD.0 && ev.dw_message != NIM_MODIFY.0 {
            return None;
        }

        let prev = self.proxy_items.get(&key).map(|r| r.entry.clone());
        let fields = self.prepare_proxy_upsert_fields(
            ev,
            decoded_frame.as_ref(),
            exe_name,
            guid_str,
            explorer_accepted,
            prev.as_ref(),
        )?;

        let now_ms = monotonic_ms_now();
        let (frame_kind, icon, is_blank_frame, is_visible, frame_hash) = self
            .resolve_proxy_icon_visual(ProxyVisualArgs {
                key: &key,
                ev,
                decoded_frame,
                prev: prev.as_ref(),
                guid_str: fields.guid_str.as_deref(),
                resolved_exe: &fields.resolved_exe,
                requested_visible: fields.requested_visible,
                now_ms,
            });

        let matching_com_rev = self
            .com_items
            .values()
            .filter(|e| {
                (fields.guid_str.is_some() && e.guid == fields.guid_str)
                    || (ev.hwnd != 0 && e.hwnd == ev.hwnd && e.uid == ev.uid)
            })
            .map(|e| e.frame_revision)
            .max()
            .unwrap_or(0);
        let visual = self.proxy_visuals.entry(key.clone()).or_default();
        let (frame_revision, is_blinking) = if let Some(ref prev_entry) = prev {
            let mut rev = prev_entry.frame_revision.max(matching_com_rev).max(1);
            if frame_hash != prev_entry.frame_hash {
                rev = rev.saturating_add(1);
                let _ = visual.blink.record_transition(now_ms);
            }
            (rev, visual.blink.is_blinking)
        } else {
            (matching_com_rev.saturating_add(1).max(1), false)
        };

        let final_hwnd = if ev.hwnd != 0 {
            ev.hwnd
        } else {
            prev.as_ref().map(|e| e.hwnd).unwrap_or(0)
        };
        if (ev.flags & NIF_MESSAGE_FLAG) != 0 && fields.callback_message != 0 {
            let explicit_ver_in_add = ev.dw_message == NIM_ADD.0
                && matches!(
                    ev.version,
                    Some(NOTIFYICON_VERSION_3 | NOTIFYICON_VERSION_4)
                );
            record_verified_tray_callback(
                &key,
                final_hwnd,
                ev.uid,
                fields.callback_message,
                fields.version,
                explicit_ver_in_add,
            );
            // The application registers through our proxy with a real callback: it does cooperate.
            forget_tray_reregister_useless(&fields.resolved_exe);
        }

        let merged_guid = fields
            .guid_str
            .or_else(|| prev.as_ref().and_then(|e| e.guid.clone()));
        let initial_promoted = self.resolve_initial_promoted(
            prev.as_ref().map(|e| e.is_promoted).unwrap_or(false),
            merged_guid.as_deref(),
            final_hwnd,
            ev.uid,
            &fields.resolved_exe,
            &fields.tooltip,
        );

        let entry = TrayIconEntry {
            id: key.clone(),
            hwnd: final_hwnd,
            uid: ev.uid,
            callback_message: fields.callback_message,
            version: fields.version,
            exe_name: fields.resolved_exe,
            tooltip: fields.tooltip,
            icon,
            guid: merged_guid,
            is_visible,
            is_promoted: initial_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        let prev_synced = self
            .proxy_items
            .get(&key)
            .is_some_and(|r| r.explorer_synced);
        if !self.proxy_items.contains_key(&key) {
            self.proxy_order.push(key.clone());
        }
        crate::logger::log_info(format!(
            "tray proxy upsert {} hwnd=0x{:x} uid={} flags=0x{:x} frame={} icon={} blank={} blinking={} rev={} hash={:#x} visible={} prev={}",
            if ev.dw_message == NIM_ADD.0 { "NIM_ADD" } else { "NIM_MODIFY" },
            final_hwnd,
            ev.uid,
            ev.flags,
            frame_kind,
            entry.icon.as_ref().map(|i| (i.width, i.height)).map(|(w, h)| format!("{w}x{h}")).unwrap_or_else(|| "-".into()),
            entry.is_blank_frame,
            entry.is_blinking,
            entry.frame_revision,
            entry.frame_hash,
            entry.is_visible,
            prev.is_some(),
        ));
        self.proxy_items.insert(
            key,
            ProxyTrayRecord {
                entry,
                explorer_synced: prev_synced,
                explorer_missing_ticks: 0,
            },
        );
        self.rebuild_and_commit(false, false, false)
    }
}
