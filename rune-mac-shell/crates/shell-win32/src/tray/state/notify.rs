//! `INotificationCb` COM callback event ingestion (`upsert_from_notify`).

use std::path::Path;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY};

use crate::icons::{IconRgba, extract_tray_stage_c_fallback_icon};

use super::super::core::{TrayIconFrame, compute_tray_frame_hash, decode_tray_hicon_frame};
use super::super::enumerate::{find_notify_icon_snapshot_icon, sanitize_tray_tooltip};
use super::super::tracker::NotifyItem;
use super::super::types::{BLANK_FRAME_HASH, TrayIconEntry, resolve_notify_icon_exe_path};
use super::model::{TrayState, format_guid, make_tray_id, read_pwstr};

impl TrayState {
    fn decode_notify_item_icon(
        &self,
        item: &NotifyItem,
        hwnd_raw: isize,
        guid: Option<&str>,
        exe_name: &str,
        existing: Option<&TrayIconEntry>,
    ) -> (Option<IconRgba>, bool, u64) {
        let target_px = self.icon_target_px;
        let decoded_frame = if !item.h_icon.0.is_null() {
            decode_tray_hicon_frame(item.h_icon, target_px)
        } else {
            TrayIconFrame::InvalidOrMissing
        };
        match decoded_frame {
            TrayIconFrame::Visible(ic) => {
                let h = compute_tray_frame_hash(Some(&ic));
                if h == BLANK_FRAME_HASH {
                    (None, true, BLANK_FRAME_HASH)
                } else {
                    (Some(ic), false, h)
                }
            }
            TrayIconFrame::IntentionalBlank => (None, true, BLANK_FRAME_HASH),
            TrayIconFrame::InvalidOrMissing => {
                // Explorer did not hand us a live `hIcon` (tooltip / preference-only change).
                // Prefer the icon Explorer itself last snapshotted for THIS registration
                // (`NotifyIconSettings\\<id>\\IconSnapshot` — the real tray icon in its last
                // state, e.g. an agent's "unsubscribed" glyph) over the executable's generic
                // stage-C icon, which is a different picture altogether.
                let snapshot_icon = self.cached_nis_items.iter().find(|meta| {
                    meta.entry.hwnd == hwnd_raw
                        && (meta.entry.uid == item.u_id || meta.entry.uid == 0 || item.u_id == 0)
                        && (guid.is_none()
                            || meta.entry.guid.is_none()
                            || meta.entry.guid.as_deref() == guid)
                        && meta.entry.icon.is_some()
                });
                let snapshot_icon = match snapshot_icon {
                    Some(meta) => meta.entry.icon.clone(),
                    None => {
                        // The registry scan has not run yet: read just this row's snapshot now.
                        find_notify_icon_snapshot_icon(hwnd_raw, item.u_id, guid, target_px)
                    }
                };
                let ic = existing
                    .and_then(|e| e.icon.clone())
                    .or(snapshot_icon)
                    .or_else(|| {
                        let exe_path = (!exe_name.is_empty()).then(|| Path::new(exe_name));
                        extract_tray_stage_c_fallback_icon(hwnd_raw, exe_path, target_px)
                    });
                let h = compute_tray_frame_hash(ic.as_ref());
                (ic, false, h)
            }
        }
    }

    pub(in crate::tray) fn upsert_from_notify(
        &mut self,
        dw_message: u32,
        item: &NotifyItem,
    ) -> Option<Vec<TrayIconEntry>> {
        let hwnd_raw = item.h_wnd.0 as isize;
        let guid = format_guid(&item.guid_item);
        let id = make_tray_id(hwnd_raw, item.u_id, guid.as_deref());

        if dw_message == NIM_DELETE.0 {
            let prev = self.com_items.remove(&id);
            self.com_order.retain(|k| k != &id);
            let del_exe = prev.map(|p| p.exe_name).unwrap_or_default();
            for tok in Self::identity_tokens(hwnd_raw, item.u_id, guid.as_deref(), &del_exe) {
                self.deleted_identities.insert(tok);
            }
            self.cached_nis_items.retain(|meta| {
                let guid_hit = guid.is_some() && meta.entry.guid == guid;
                let hwnd_hit =
                    hwnd_raw != 0 && meta.entry.hwnd == hwnd_raw && meta.entry.uid == item.u_id;
                !(guid_hit || hwnd_hit)
            });
            return self.rebuild_and_commit(false, false, true);
        }

        if dw_message != NIM_ADD.0 && dw_message != NIM_MODIFY.0 {
            return None;
        }

        if hwnd_raw == 0 && guid.is_none() {
            return None;
        }

        let raw_exe = unsafe { read_pwstr(item.psz_exe_name) };
        let exe_name = if raw_exe.is_empty() {
            String::new()
        } else {
            resolve_notify_icon_exe_path(&raw_exe)
                .to_string_lossy()
                .to_string()
        };
        let tooltip = sanitize_tray_tooltip(&unsafe { read_pwstr(item.psz_tip) });

        let existing = self.com_items.get(&id).cloned();
        let (icon, is_blank_frame, frame_hash) = self.decode_notify_item_icon(
            item,
            hwnd_raw,
            guid.as_deref(),
            &exe_name,
            existing.as_ref(),
        );
        let frame_revision = if let Some(ref prev) = existing {
            let base = prev.frame_revision.max(1);
            if frame_hash != prev.frame_hash {
                base.saturating_add(1)
            } else {
                base
            }
        } else {
            1
        };

        let (callback_message, version, prev_promoted) = existing
            .as_ref()
            .map(|e| (e.callback_message, e.version, e.is_promoted))
            .unwrap_or((0, 0, false));
        let is_promoted =
            prev_promoted || item.dw_preference == 2 || self.cached_show_all_tray_icons;

        let is_visible = item.dw_preference != 1;
        if dw_message == NIM_ADD.0 || is_visible {
            for tok in Self::identity_tokens(hwnd_raw, item.u_id, guid.as_deref(), &exe_name) {
                self.deleted_identities.remove(&tok);
            }
        }

        let entry = TrayIconEntry {
            id: id.clone(),
            hwnd: hwnd_raw,
            uid: item.u_id,
            callback_message,
            version,
            exe_name: if exe_name.is_empty() {
                existing
                    .as_ref()
                    .map(|e| e.exe_name.clone())
                    .unwrap_or_default()
            } else {
                exe_name
            },
            tooltip: if tooltip.is_empty() {
                existing
                    .as_ref()
                    .map(|e| e.tooltip.clone())
                    .unwrap_or_default()
            } else {
                tooltip
            },
            icon,
            guid,
            is_visible,
            is_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking: existing.as_ref().is_some_and(|e| e.is_blinking),
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        if !self.com_items.contains_key(&id) {
            self.com_order.push(id.clone());
        }
        self.com_items.insert(id, entry);
        self.rebuild_and_commit(false, false, true)
    }
}
