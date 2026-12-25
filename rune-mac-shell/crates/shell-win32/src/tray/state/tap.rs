//! Real-time `tray_tap.dll` `Shell_NotifyIconW` event ingestion (`apply_tap_event`) and
//! crashed-owner eviction (`remove_tap_owner`).

use std::path::Path;

use crate::icons::IconRgba;
use crate::window_tracker::normalize_path_key;

use super::super::click::{
    attach_version_to_verified_callback, forget_tray_reregister_useless,
    normalize_tray_protocol_version, record_verified_tray_callback,
};
use super::super::core::compute_tray_frame_hash;
use super::super::enumerate::{
    find_notify_icon_snapshot_icon, is_entry_registered_in_explorer, sanitize_tray_tooltip,
};
use super::super::proxy::is_excluded_proxy_exe;
use super::super::tap_protocol::{
    TAP_NIF_ICON, TAP_NIF_INFO, TAP_NIF_MESSAGE, TAP_NIF_STATE, TAP_NIF_TIP, TAP_NIM_ADD,
    TAP_NIM_DELETE, TAP_NIM_MODIFY, TAP_NIM_SETFOCUS, TAP_NIM_SETVERSION, TAP_NIS_HIDDEN,
    TapNotifyIcon, guid_from_windows_bytes,
};
use super::super::types::{
    BLANK_FRAME_HASH, ShellTrayBalloonEvent, TrayIconEntry,
    explorer_tray_is_rendering, monotonic_ms_now, within_taskbar_created_grace,
};
use super::matching::preserve_evicted_nis_hints;
use super::model::{NisDeleteEvictionInput, TapTrayRecord, TrayState, format_guid, make_tray_id, nis_delete_evicts_row};

type TapResolvedVisual = (
    Option<IconRgba>,
    bool,
    bool,
    u64,
    Option<(u32, u32, Vec<u8>)>,
);

struct TapVisualArgs<'a> {
    key: &'a str,
    ev: &'a TapNotifyIcon,
    prev: Option<&'a TrayIconEntry>,
    final_hwnd: isize,
    merged_guid: Option<&'a str>,
    resolved_exe: &'a str,
    requested_visible: bool,
    straight_icon_rgba: Option<(u32, u32, Vec<u8>)>,
}

struct TapMetadataFields {
    resolved_exe: String,
    next_dw_state: u32,
    requested_visible: bool,
    callback_message: u32,
    version: u32,
    tooltip: String,
    final_hwnd: isize,
    merged_guid: Option<String>,
}

impl TrayState {
    pub(in crate::tray) fn find_tap_key(
        &self,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
    ) -> String {
        let preferred = make_tray_id(hwnd, uid, guid_str);
        if self.tap_items.contains_key(&preferred) {
            return preferred;
        }
        if let Some(g) = guid_str
            && let Some((existing_key, _)) = self
                .tap_items
                .iter()
                .find(|(_, rec)| rec.entry.guid.as_deref() == Some(g))
        {
            return existing_key.clone();
        }
        if hwnd != 0
            && let Some((existing_key, _)) = self
                .tap_items
                .iter()
                .find(|(_, rec)| rec.entry.hwnd == hwnd && rec.entry.uid == uid)
        {
            return existing_key.clone();
        }
        preferred
    }

    fn handle_tap_delete(
        &mut self,
        key: &str,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
        exe_name: String,
    ) -> (Option<Vec<TrayIconEntry>>, Option<ShellTrayBalloonEvent>) {
        let removed_tap = self.tap_items.remove(key);
        if removed_tap.is_some() {
            self.tap_order.retain(|k| k != key);
        }
        self.tap_visuals.remove(key);

        let proxy_key = self.find_proxy_key(hwnd, uid, guid_str);
        if self.proxy_items.remove(&proxy_key).is_some() {
            self.proxy_order.retain(|k| k != &proxy_key);
        }
        self.proxy_visuals.remove(&proxy_key);

        let transient_rereg =
            within_taskbar_created_grace(monotonic_ms_now()) && !explorer_tray_is_rendering();
        if transient_rereg {
            crate::logger::log_info(format!(
                "tray tap NIM_DELETE hwnd=0x{hwnd:x} uid={uid} exe='{exe_name}' treated as TaskbarCreated re-registration (registry row kept)",
            ));
            return (self.rebuild_and_commit(false, false, false), None);
        }

        let effective_exe = if !exe_name.is_empty() {
            exe_name
        } else if let Some(exe) = removed_tap
            .as_ref()
            .map(|r| r.entry.exe_name.clone())
            .filter(|s| !s.is_empty())
        {
            exe
        } else {
            self.cached_nis_items
                .iter()
                .find(|m| {
                    !m.entry.exe_name.is_empty()
                        && ((guid_str.is_some() && m.entry.guid.as_deref() == guid_str)
                            || (hwnd != 0 && m.entry.hwnd == hwnd))
                })
                .map(|m| m.entry.exe_name.clone())
                .unwrap_or_default()
        };
        let norm_del_exe = normalize_path_key(Path::new(&effective_exe));
        let has_sibling_icon =
            self.has_sibling_icon_across_sources(&norm_del_exe, hwnd, uid, guid_str, true);

        let exe_for_tombstone = if has_sibling_icon {
            ""
        } else {
            effective_exe.as_str()
        };
        for tok in Self::identity_tokens(hwnd, uid, guid_str, exe_for_tombstone) {
            self.deleted_identities.insert(tok);
        }

        let matching_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, item)| {
                (guid_str.is_some() && item.guid.as_deref() == guid_str)
                    || (hwnd != 0 && item.hwnd == hwnd && item.uid == uid)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for ck in matching_com {
            self.com_items.remove(&ck);
            self.com_order.retain(|k| k != &ck);
        }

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
                del_hwnd: hwnd,
                del_uid: uid,
                del_has_guid: guid_str.is_some(),
                has_sibling_icon,
                explorer_rendering,
                row_registered_in_explorer: explorer_rendering
                    && same_exe
                    && !has_sibling_icon
                    && is_entry_registered_in_explorer(&meta.entry),
            });
            if should_evict {
                preserve_evicted_nis_hints(ui_order_map, promoted_map, meta);
                evicted_nis_tokens.extend(Self::identity_tokens(
                    meta.entry.hwnd,
                    meta.entry.uid,
                    meta.entry.guid.as_deref(),
                    &meta.entry.exe_name,
                ));
            }
            !should_evict
        });
        for tok in evicted_nis_tokens {
            self.deleted_identities.insert(tok);
        }

        (self.rebuild_and_commit(false, false, false), None)
    }

    fn handle_tap_set_version(
        &mut self,
        key: &str,
        hwnd: isize,
        uid: u32,
        guid_str: Option<&str>,
        raw_ver: u32,
    ) -> (Option<Vec<TrayIconEntry>>, Option<ShellTrayBalloonEvent>) {
        let ver = normalize_tray_protocol_version(raw_ver);
        let mut updated_any = false;
        if let Some(rec) = self.tap_items.get_mut(key) {
            if rec.entry.version != ver {
                rec.entry.version = ver;
                updated_any = true;
            }
            if rec.entry.callback_message != 0 {
                record_verified_tray_callback(
                    &rec.entry.id,
                    rec.entry.hwnd,
                    rec.entry.uid,
                    rec.entry.callback_message,
                    ver,
                    true,
                );
            }
        }
        let proxy_key = self.find_proxy_key(hwnd, uid, guid_str);
        if let Some(rec) = self.proxy_items.get_mut(&proxy_key) {
            if rec.entry.version != ver {
                rec.entry.version = ver;
                updated_any = true;
            }
            if rec.entry.callback_message != 0 {
                record_verified_tray_callback(
                    &rec.entry.id,
                    rec.entry.hwnd,
                    rec.entry.uid,
                    rec.entry.callback_message,
                    ver,
                    true,
                );
            }
        }
        for meta in &mut self.cached_nis_items {
            if (guid_str.is_some() && meta.entry.guid.as_deref() == guid_str)
                || (hwnd != 0 && meta.entry.hwnd == hwnd && meta.entry.uid == uid)
            {
                if meta.entry.version != ver {
                    meta.entry.version = ver;
                    updated_any = true;
                }
                attach_version_to_verified_callback(&meta.entry, ver);
            }
        }
        let commit = if updated_any {
            self.rebuild_and_commit(false, false, false)
        } else {
            None
        };
        (commit, None)
    }

    fn resolve_tap_icon_visual(&mut self, args: TapVisualArgs<'_>) -> TapResolvedVisual {
        let TapVisualArgs {
            key,
            ev,
            prev,
            final_hwnd,
            merged_guid,
            resolved_exe,
            requested_visible,
            mut straight_icon_rgba,
        } = args;
        if (ev.u_flags & TAP_NIF_ICON) != 0 {
            let has_visible_before = {
                let visual = self.tap_visuals.entry(key.to_string()).or_default();
                if let Some(ref tap_ic) = ev.icon_rgba {
                    let premul = IconRgba::from_straight_rgba(
                        tap_ic.width as u32,
                        tap_ic.height as u32,
                        &tap_ic.pixels,
                    );
                    let h = compute_tray_frame_hash(Some(&premul));
                    if h != BLANK_FRAME_HASH {
                        visual.has_ever_had_visible_icon = true;
                        visual.last_visible_icon = Some(premul.clone());
                        visual.ghost_hold_since_ms = None;
                        straight_icon_rgba = Some((
                            tap_ic.width as u32,
                            tap_ic.height as u32,
                            tap_ic.pixels.clone(),
                        ));
                        return (
                            Some(premul),
                            false,
                            requested_visible,
                            h,
                            straight_icon_rgba,
                        );
                    }
                    visual.ghost_hold_since_ms = None;
                    return (
                        None,
                        true,
                        requested_visible,
                        BLANK_FRAME_HASH,
                        straight_icon_rgba,
                    );
                }
                if visual.has_ever_had_visible_icon {
                    // DLL sets `has_icon_rgba = 0` when an app swaps in a fully transparent
                    // blink-off icon (`all(a == 0)`): preserve intentional blank frame without
                    // Stage-C fallback.
                    visual.ghost_hold_since_ms = None;
                    true
                } else {
                    false
                }
            };
            if has_visible_before {
                return (
                    None,
                    true,
                    requested_visible,
                    BLANK_FRAME_HASH,
                    straight_icon_rgba,
                );
            }
            let fallback_icon = prev.and_then(|e| e.icon.clone()).or_else(|| {
                if self.hermetic_nis_cache {
                    None
                } else {
                    find_notify_icon_snapshot_icon(
                        final_hwnd,
                        ev.uid,
                        merged_guid,
                        self.icon_target_px,
                    )
                    .or_else(|| self.resolve_cached_path_icon(resolved_exe))
                }
            });
            let h = compute_tray_frame_hash(fallback_icon.as_ref());
            return (
                fallback_icon,
                false,
                requested_visible,
                h,
                straight_icon_rgba,
            );
        }

        {
            let visual = self.tap_visuals.entry(key.to_string()).or_default();
            if !requested_visible {
                // Explicit `NIS_HIDDEN` via `NIF_STATE` hides the icon immediately.
                visual.ghost_hold_since_ms = None;
                let ic = prev.and_then(|e| e.icon.clone());
                let h = compute_tray_frame_hash(ic.as_ref());
                return (ic, false, false, h, straight_icon_rgba);
            }
            if prev.is_some_and(|p| p.is_blank_frame) {
                return (None, true, true, BLANK_FRAME_HASH, straight_icon_rgba);
            }
        }
        let ic = prev.and_then(|e| e.icon.clone()).or_else(|| {
            if self.hermetic_nis_cache {
                None
            } else {
                find_notify_icon_snapshot_icon(final_hwnd, ev.uid, merged_guid, self.icon_target_px)
                    .or_else(|| self.resolve_cached_path_icon(resolved_exe))
            }
        });
        let h = compute_tray_frame_hash(ic.as_ref());
        (ic, false, true, h, straight_icon_rgba)
    }

    fn prepare_tap_upsert_fields(
        &mut self,
        ev: &TapNotifyIcon,
        exe_name: String,
        hwnd: isize,
        guid_str: Option<String>,
        prev_rec: Option<&TapTrayRecord>,
    ) -> Option<TapMetadataFields> {
        let prev = prev_rec.map(|r| &r.entry);
        // Resolve executable path (prefer live PID query -> previous tap record -> matching NIS/COM/Proxy).
        let resolved_exe = if !exe_name.is_empty() {
            exe_name
        } else if let Some(exe) = prev.map(|e| e.exe_name.clone()).filter(|s| !s.is_empty()) {
            exe
        } else {
            self.cached_nis_items
                .iter()
                .find(|m| {
                    !m.entry.exe_name.is_empty()
                        && ((guid_str.is_some() && m.entry.guid == guid_str)
                            || (hwnd != 0
                                && m.entry.hwnd == hwnd
                                && (m.entry.uid == ev.uid || m.entry.uid == 0)))
                })
                .map(|m| m.entry.exe_name.clone())
                .unwrap_or_default()
        };
        if !resolved_exe.is_empty() && is_excluded_proxy_exe(&resolved_exe, guid_str.as_deref()) {
            return None;
        }

        if ev.dw_message == TAP_NIM_ADD {
            self.retire_explorer_seed_rows_of_owner(hwnd, ev.uid, guid_str.as_deref());
        }

        let prev_dw_state = prev_rec.map(|r| r.dw_state).unwrap_or(0);
        let next_dw_state = if (ev.u_flags & TAP_NIF_STATE) != 0 {
            let mask = ev.dw_state_mask;
            (prev_dw_state & !mask) | (ev.dw_state & mask)
        } else {
            prev_dw_state
        };
        let requested_visible = (next_dw_state & TAP_NIS_HIDDEN) == 0;

        if ev.dw_message == TAP_NIM_ADD || (prev.is_some() && requested_visible) {
            self.clear_tombstones_on_upsert(
                hwnd,
                ev.uid,
                guid_str.as_deref(),
                &resolved_exe,
                ev.dw_message == TAP_NIM_ADD,
            );
        }

        let callback_message = if (ev.u_flags & TAP_NIF_MESSAGE) != 0 && ev.u_callback_message != 0
        {
            ev.u_callback_message
        } else {
            prev.map(|e| e.callback_message).unwrap_or(0)
        };
        // Per Win32 `NOTIFYICONDATAW` (matching `proxy/wire.rs`), the `uTimeout`/`uVersion` union
        // is a protocol version ONLY for `NIM_SETVERSION` (handled in `handle_tap_set_version`).
        // Reading it during `NIM_ADD` misclassifies legacy double-click-only icons (e.g. AMD
        // Radeon Software) as verified v4 and suppresses left-click double-click escalation.
        let version = prev.map(|e| e.version).unwrap_or(0);

        let tooltip = if (ev.u_flags & TAP_NIF_TIP) != 0 {
            let cleaned = sanitize_tray_tooltip(&ev.tip);
            if !cleaned.is_empty() {
                cleaned
            } else {
                prev.map(|e| e.tooltip.clone()).unwrap_or_default()
            }
        } else {
            prev.map(|e| e.tooltip.clone()).unwrap_or_default()
        };

        let final_hwnd = if hwnd != 0 {
            hwnd
        } else {
            prev.map(|e| e.hwnd).unwrap_or(0)
        };
        let merged_guid = guid_str.or_else(|| prev.and_then(|e| e.guid.clone()));

        Some(TapMetadataFields {
            resolved_exe,
            next_dw_state,
            requested_visible,
            callback_message,
            version,
            tooltip,
            final_hwnd,
            merged_guid,
        })
    }

    /// Merges an authoritative `Shell_NotifyIconW` event received from `tray_tap.dll` into
    /// [`TrayState`], returning `(optional_updated_snapshot, optional_balloon_event)`.
    pub(in crate::tray) fn apply_tap_event(
        &mut self,
        ev: &TapNotifyIcon,
        exe_name: String,
    ) -> (Option<Vec<TrayIconEntry>>, Option<ShellTrayBalloonEvent>) {
        let hwnd = super::super::core::normalize_tray_owner_hwnd(ev.owner_hwnd as u64);
        let guid_str = ev
            .guid_bytes
            .as_ref()
            .map(guid_from_windows_bytes)
            .and_then(|g| format_guid(&g));
        if hwnd == 0 && guid_str.is_none() {
            return (None, None);
        }
        if !exe_name.is_empty() && is_excluded_proxy_exe(&exe_name, guid_str.as_deref()) {
            return (None, None);
        }

        let key = self.find_tap_key(hwnd, ev.uid, guid_str.as_deref());

        if ev.dw_message == TAP_NIM_DELETE {
            return self.handle_tap_delete(&key, hwnd, ev.uid, guid_str.as_deref(), exe_name);
        }
        if ev.dw_message == TAP_NIM_SETFOCUS {
            return (None, None);
        }
        if ev.dw_message == TAP_NIM_SETVERSION {
            return self.handle_tap_set_version(
                &key,
                hwnd,
                ev.uid,
                guid_str.as_deref(),
                ev.u_timeout_or_version,
            );
        }
        if ev.dw_message != TAP_NIM_ADD && ev.dw_message != TAP_NIM_MODIFY {
            return (None, None);
        }

        let prev_rec = self.tap_items.get(&key).cloned();
        let prev = prev_rec.as_ref().map(|r| &r.entry);
        let Some(fields) =
            self.prepare_tap_upsert_fields(ev, exe_name, hwnd, guid_str, prev_rec.as_ref())
        else {
            return (None, None);
        };

        let now_ms = monotonic_ms_now();
        let initial_straight = prev_rec
            .as_ref()
            .and_then(|r| r.straight_icon_rgba.clone());
        let (icon, is_blank_frame, is_visible, frame_hash, straight_icon_rgba) = self
            .resolve_tap_icon_visual(TapVisualArgs {
                key: &key,
                ev,
                prev,
                final_hwnd: fields.final_hwnd,
                merged_guid: fields.merged_guid.as_deref(),
                resolved_exe: &fields.resolved_exe,
                requested_visible: fields.requested_visible,
                straight_icon_rgba: initial_straight,
            });

        let visual = self.tap_visuals.entry(key.clone()).or_default();
        let (frame_revision, is_blinking) = if let Some(prev_entry) = prev {
            let mut rev = prev_entry.frame_revision.max(1);
            if frame_hash != prev_entry.frame_hash {
                rev = rev.saturating_add(1);
                let _ = visual.blink.record_transition(now_ms);
            }
            (rev, visual.blink.is_blinking)
        } else {
            (1, false)
        };

        if (ev.u_flags & TAP_NIF_MESSAGE) != 0 && fields.callback_message != 0 {
            // `NIM_ADD` / `NIM_MODIFY` never verify `uVersion`; passing `false` preserves any
            // prior `version_verified = true` from `NIM_SETVERSION` inside
            // `record_verified_tray_callback` without falsely verifying unversioned icons.
            record_verified_tray_callback(
                &key,
                fields.final_hwnd,
                ev.uid,
                fields.callback_message,
                fields.version,
                false,
            );
            if !fields.resolved_exe.is_empty() {
                forget_tray_reregister_useless(&fields.resolved_exe);
            }
        }

        let initial_promoted = self.resolve_initial_promoted(
            prev.map(|e| e.is_promoted).unwrap_or(false),
            fields.merged_guid.as_deref(),
            fields.final_hwnd,
            ev.uid,
            &fields.resolved_exe,
            &fields.tooltip,
        );

        let balloon_event = if (ev.u_flags & TAP_NIF_INFO) != 0 {
            let balloon_icon = straight_icon_rgba.clone().or_else(|| {
                icon.as_ref()
                    .map(|ic| (ic.width, ic.height, ic.to_straight_rgba()))
            });
            Some(ShellTrayBalloonEvent {
                owner_hwnd: fields.final_hwnd,
                uid: ev.uid,
                callback_message: fields.callback_message,
                protocol_version: fields.version,
                exe_name: fields.resolved_exe.clone(),
                title: ev.info_title.clone(),
                body: ev.info.clone(),
                info_flags: ev.dw_info_flags,
                icon_rgba: balloon_icon,
            })
        } else {
            None
        };

        let entry = TrayIconEntry {
            id: key.clone(),
            hwnd: fields.final_hwnd,
            uid: ev.uid,
            callback_message: fields.callback_message,
            version: fields.version,
            exe_name: fields.resolved_exe,
            tooltip: fields.tooltip,
            icon,
            guid: fields.merged_guid,
            is_visible,
            is_promoted: initial_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        if !self.tap_items.contains_key(&key) {
            self.tap_order.push(key.clone());
        }
        self.tap_items.insert(
            key,
            TapTrayRecord {
                entry,
                dw_state: fields.next_dw_state,
                straight_icon_rgba,
            },
        );
        let commit = self.rebuild_and_commit(false, false, false);
        (commit, balloon_event)
    }

    /// Removes all authoritative tap (and matching proxy/COM) entries owned by a crashed `HWND`.
    pub(in crate::tray) fn remove_tap_owner(&mut self, owner_hwnd: isize) -> Option<Vec<TrayIconEntry>> {
        if owner_hwnd == 0 {
            return None;
        }
        let dead_tap: Vec<String> = self
            .tap_items
            .iter()
            .filter(|(_, rec)| rec.entry.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        let dead_proxy: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(_, rec)| rec.entry.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        let dead_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, item)| item.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        if dead_tap.is_empty() && dead_proxy.is_empty() && dead_com.is_empty() {
            return None;
        }
        for key in dead_tap {
            self.tap_items.remove(&key);
            self.tap_visuals.remove(&key);
            self.tap_order.retain(|k| k != &key);
        }
        for key in dead_proxy {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
        }
        for key in dead_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
        self.cached_nis_items
            .retain(|meta| meta.entry.hwnd != owner_hwnd);
        self.rebuild_and_commit(false, false, false)
    }
}
