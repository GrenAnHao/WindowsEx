use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use windows::Win32::System::Registry::KEY_SET_VALUE;
use windows_registry::{CURRENT_USER, Type};
use crate::window_tracker::normalize_path_key;
use crate::{Result, ShellWin32Error};

use super::enumerate::{reg_read_binary, reg_read_dword, reg_read_sz};
use super::state::format_guid;
use super::types::{NotifyIconRegRecord, TrayIconEntry, mark_self_registry_write_now, normalized_exe_key_from_str, normalized_guid_string, parse_guid_str, resolve_notify_icon_exe_path};

// ---------------------------------------------------------------------------
// Windows Native Registry Sync (`HKCU\Control Panel\NotifyIconSettings`)
// ---------------------------------------------------------------------------

/// Pure matcher selecting which `HKCU\Control Panel\NotifyIconSettings\<subkey>` entries should
/// have their `REG_DWORD` `IsPromoted` value updated for `(exe_path, uid, guid)`.
///
/// Precedence:
/// 1. Exact normalized `IconGuid` match;
/// 2. Exact `ExecutablePath` + `UID` match;
/// 3. Single-icon process fallback matching `ExecutablePath` (only when the registry does not
///    hold multiple distinct icon identities for that executable).
pub fn select_notify_icon_reg_subkeys_for_sync(
    records: &[NotifyIconRegRecord],
    exe_path: &str,
    uid: u32,
    guid: Option<&str>,
) -> Vec<String> {
    if records.is_empty() {
        return Vec::new();
    }

    if let Some(target_guid) = normalized_guid_string(guid) {
        let guid_hits: Vec<String> = records
            .iter()
            .filter(|r| {
                normalized_guid_string(r.icon_guid.as_deref()).as_deref()
                    == Some(target_guid.as_str())
            })
            .map(|r| r.subkey_name.clone())
            .collect();
        if !guid_hits.is_empty() {
            return guid_hits;
        }
    }

    let norm_exe = normalized_exe_key_from_str(exe_path);
    if norm_exe.is_empty() {
        return Vec::new();
    }
    let has_dir_sep = norm_exe.contains('\\') || norm_exe.contains('/');
    let exe_matches = |rec: &NotifyIconRegRecord| -> bool {
        let rec_norm = normalize_path_key(&rec.resolved_exe);
        if rec_norm == norm_exe {
            return true;
        }
        if !has_dir_sep {
            return rec
                .resolved_exe
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|f| f.eq_ignore_ascii_case(&norm_exe));
        }
        false
    };

    let same_exe: Vec<&NotifyIconRegRecord> = records.iter().filter(|r| exe_matches(r)).collect();
    if same_exe.is_empty() {
        return Vec::new();
    }

    // Priority 2: Exact `ExecutablePath` + `UID` match.
    let exact_uid: Vec<String> = same_exe
        .iter()
        .filter(|r| r.uid == Some(uid))
        .map(|r| r.subkey_name.clone())
        .collect();
    if !exact_uid.is_empty() {
        return exact_uid;
    }

    // Priority 3: Single-icon process fallback on `ExecutablePath`.
    let distinct_identities: HashSet<(Option<u32>, Option<String>)> = same_exe
        .iter()
        .map(|r| (r.uid, normalized_guid_string(r.icon_guid.as_deref())))
        .collect();
    if same_exe.len() == 1 || distinct_identities.len() <= 1 {
        return same_exe.iter().map(|r| r.subkey_name.clone()).collect();
    }

    // Also match records with absent/zero UID when caller passed `uid == 0`.
    if uid == 0 {
        let zero_or_none: Vec<String> = same_exe
            .iter()
            .filter(|r| r.uid.is_none() || r.uid == Some(0))
            .map(|r| r.subkey_name.clone())
            .collect();
        if !zero_or_none.is_empty() {
            return zero_or_none;
        }
    }

    Vec::new()
}

/// Reads lightweight metadata (`ExecutablePath`, `UID`, `IconGuid`, `IsPromoted`) for every
/// subkey under `HKCU\Control Panel\NotifyIconSettings` without loading `IconSnapshot` blobs.
pub(super) fn read_notify_icon_reg_metadata() -> Vec<NotifyIconRegRecord> {
    let Ok(root_key) = CURRENT_USER.open(r"Control Panel\NotifyIconSettings") else {
        return Vec::new();
    };
    let Ok(subkeys) = root_key.keys() else {
        return Vec::new();
    };

    let mut records = Vec::new();
    for subkey_name in subkeys.take(512) {
        let Ok(sub_key) = root_key.open(&subkey_name) else {
            continue;
        };

        let Some(raw_exe) = reg_read_sz(&sub_key, "ExecutablePath") else {
            continue;
        };
        let resolved_exe = resolve_notify_icon_exe_path(&raw_exe);
        if resolved_exe.as_os_str().is_empty() {
            continue;
        }
        let uid = reg_read_dword(&sub_key, "UID");
        let icon_guid = reg_read_sz(&sub_key, "IconGuid")
            .as_deref()
            .and_then(parse_guid_str)
            .and_then(|g| format_guid(&g));
        let is_promoted = reg_read_dword(&sub_key, "IsPromoted").unwrap_or(0) == 1;
        let initial_tooltip = reg_read_sz(&sub_key, "InitialTooltip").unwrap_or_default();

        records.push(NotifyIconRegRecord {
            subkey_name,
            resolved_exe,
            uid,
            icon_guid,
            is_promoted,
            initial_tooltip,
        });
    }
    records
}

/// Synchronously updates `REG_DWORD` `IsPromoted` (`1` for Pinned, `0` for Collapsible) under
/// `HKCU\Control Panel\NotifyIconSettings\*` for all subkeys matching `(exe_path, uid, guid)`.
/// Returns the number of registry subkeys updated.
pub fn sync_notify_icon_promoted_sync(
    exe_path: &str,
    uid: u32,
    guid: Option<&str>,
    is_promoted: bool,
) -> Result<usize> {
    let records = read_notify_icon_reg_metadata();
    let targets = select_notify_icon_reg_subkeys_for_sync(&records, exe_path, uid, guid);
    if targets.is_empty() {
        return Ok(0);
    }

    let root_key = CURRENT_USER
        .open(r"Control Panel\NotifyIconSettings")
        .map_err(|err| {
            ShellWin32Error::InvalidState(format!(
                "windows_registry open(NotifyIconSettings) failed: {err}"
            ))
        })?;

    let dword: u32 = u32::from(is_promoted);
    let mut updated = 0usize;
    for subkey_name in targets {
        let sub_key = match root_key.options().access(KEY_SET_VALUE.0).open(&subkey_name) {
            Ok(key) => key,
            Err(err) => {
                crate::logger::log_warn(format!(
                    "tray IsPromoted sync: failed to open subkey '{subkey_name}' for write: {err}"
                ));
                continue;
            }
        };
        mark_self_registry_write_now();
        match sub_key.set_u32("IsPromoted", dword) {
            Ok(()) => {
                mark_self_registry_write_now();
                updated += 1;
            }
            Err(err) => {
                crate::logger::log_warn(format!(
                    "tray IsPromoted sync: set_u32 failed on '{subkey_name}': {err}"
                ));
            }
        }
    }
    Ok(updated)
}

/// Permutes the slots occupied by `pinned_ids` and `collapsible_ids` inside Windows 11's
/// `HKCU\Control Panel\NotifyIconSettings\UIOrderList` (`REG_BINARY` stream of 8-byte LE `u64`
/// subkey IDs) to match the user's new left-to-right MenuBar order while leaving every offline or
/// unrelated subkey ID intact in place.
///
/// Returns `Some(new_bytes)` when the encoded byte sequence changed, or `None` if unchanged/empty.
pub fn rewrite_notify_icon_ui_order_list(
    existing_bytes: &[u8],
    collapsible_ids: &[u64],
    pinned_ids: &[u64],
) -> Option<Vec<u8>> {
    let mut list: Vec<u64> = existing_bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| u64::from_le_bytes(*chunk))
        .collect();

    let apply_zone_order = |target: &mut Vec<u64>, desired: &[u64]| {
        let mut unique = Vec::with_capacity(desired.len());
        let mut seen = HashSet::with_capacity(desired.len());
        for &id in desired {
            if seen.insert(id) {
                unique.push(id);
            }
        }
        if unique.is_empty() {
            return;
        }
        let mut slots: Vec<usize> = target
            .iter()
            .enumerate()
            .filter_map(|(idx, id)| seen.contains(id).then_some(idx))
            .collect();
        let present: HashSet<u64> = slots.iter().map(|&idx| target[idx]).collect();
        for &id in &unique {
            if !present.contains(&id) {
                slots.push(target.len());
                target.push(id);
            }
        }
        if unique.len() <= 1 || slots.len() != unique.len() {
            return;
        }
        for (slot_idx, id) in slots.into_iter().zip(unique) {
            target[slot_idx] = id;
        }
    };

    apply_zone_order(&mut list, pinned_ids);
    apply_zone_order(&mut list, collapsible_ids);

    if list.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(list.len() * 8);
    for id in list {
        out.extend_from_slice(&id.to_le_bytes());
    }
    (out != existing_bytes).then_some(out)
}

/// Synchronously updates `HKCU\Control Panel\NotifyIconSettings\UIOrderList` so Windows 11's
/// taskbar & overflow flyout ordering mirrors the user's MenuBar `(collapsible, pinned)` order.
/// Returns `Ok(true)` when `UIOrderList` was rewritten.
pub fn sync_notify_icon_ui_order_sync(
    collapsible_entries: &[TrayIconEntry],
    pinned_entries: &[TrayIconEntry],
) -> Result<bool> {
    let records = read_notify_icon_reg_metadata();
    if records.is_empty() {
        return Ok(false);
    }

    let collect_subkey_u64s = |entries: &[TrayIconEntry]| -> Vec<u64> {
        let mut out = Vec::with_capacity(entries.len());
        let mut seen = HashSet::with_capacity(entries.len());
        for entry in entries {
            let subkeys = select_notify_icon_reg_subkeys_for_sync(
                &records,
                &entry.exe_name,
                entry.uid,
                entry.guid.as_deref(),
            );
            for sub in subkeys {
                if let Ok(id) = sub.parse::<u64>()
                    && seen.insert(id)
                {
                    out.push(id);
                }
            }
        }
        out
    };

    let collapsible_ids = collect_subkey_u64s(collapsible_entries);
    let pinned_ids = collect_subkey_u64s(pinned_entries);
    if collapsible_ids.is_empty() && pinned_ids.is_empty() {
        return Ok(false);
    }

    let root_key = CURRENT_USER
        .options()
        .read()
        .access(KEY_SET_VALUE.0)
        .open(r"Control Panel\NotifyIconSettings")
        .map_err(|err| {
            ShellWin32Error::InvalidState(format!(
                "windows_registry open(NotifyIconSettings, UIOrderList) failed: {err}"
            ))
        })?;

    let existing = reg_read_binary(&root_key, "UIOrderList");
    let Some(updated_bytes) =
        rewrite_notify_icon_ui_order_list(&existing, &collapsible_ids, &pinned_ids)
    else {
        return Ok(false);
    };

    mark_self_registry_write_now();
    match root_key.set_bytes("UIOrderList", Type::Bytes, &updated_bytes) {
        Ok(()) => {
            mark_self_registry_write_now();
            Ok(true)
        }
        Err(err) => Err(ShellWin32Error::InvalidState(format!(
            "windows_registry set_bytes(UIOrderList) failed: {err}"
        ))),
    }
}

enum RegistryTraySyncJob {
    Promoted {
        exe_path: String,
        uid: u32,
        guid: Option<String>,
        is_promoted: bool,
    },
    Layout {
        moved_promoted: Option<(String, u32, Option<String>, bool)>,
        collapsible: Vec<TrayIconEntry>,
        pinned: Vec<TrayIconEntry>,
    },
}

#[derive(Default)]
struct RegistryTraySyncQueue {
    pending: VecDeque<RegistryTraySyncJob>,
    in_flight: bool,
}

fn registry_tray_sync_queue() -> &'static Mutex<RegistryTraySyncQueue> {
    static QUEUE: OnceLock<Mutex<RegistryTraySyncQueue>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(RegistryTraySyncQueue::default()))
}

fn enqueue_registry_tray_sync_job(job: RegistryTraySyncJob) {
    let queue = registry_tray_sync_queue();
    let should_submit = {
        let mut guard = queue.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending.push_back(job);
        if !guard.in_flight {
            guard.in_flight = true;
            true
        } else {
            false
        }
    };
    if should_submit {
        windows_threading::submit(drain_registry_tray_sync_jobs);
    }
}

fn drain_registry_tray_sync_jobs() {
    let queue = registry_tray_sync_queue();
    loop {
        let job = {
            let mut guard = queue.lock().unwrap_or_else(|e| e.into_inner());
            match guard.pending.pop_front() {
                Some(job) => job,
                None => {
                    guard.in_flight = false;
                    break;
                }
            }
        };
        match job {
            RegistryTraySyncJob::Promoted {
                exe_path,
                uid,
                guid,
                is_promoted,
            } => {
                if let Err(err) =
                    sync_notify_icon_promoted_sync(&exe_path, uid, guid.as_deref(), is_promoted)
                {
                    crate::logger::log_warn(format!(
                        "async NotifyIconSettings IsPromoted sync failed (exe='{exe_path}' uid={uid} promoted={is_promoted}): {err}"
                    ));
                }
            }
            RegistryTraySyncJob::Layout {
                moved_promoted,
                collapsible,
                pinned,
            } => {
                if let Some((exe_path, uid, guid, is_promoted)) = moved_promoted
                    && let Err(err) = sync_notify_icon_promoted_sync(
                        &exe_path,
                        uid,
                        guid.as_deref(),
                        is_promoted,
                    )
                {
                    crate::logger::log_warn(format!(
                        "async NotifyIconSettings IsPromoted sync failed (exe='{exe_path}' uid={uid} promoted={is_promoted}): {err}"
                    ));
                }
                if let Err(err) = sync_notify_icon_ui_order_sync(&collapsible, &pinned) {
                    crate::logger::log_warn(format!(
                        "async NotifyIconSettings UIOrderList sync failed: {err}"
                    ));
                }
            }
        }
    }
}

/// Asynchronously syncs `REG_DWORD` `IsPromoted` (`1` for Pinned, `0` for Collapsible) to
/// `HKCU\Control Panel\NotifyIconSettings\*` on a serialized Windows threadpool worker without
/// blocking the UI. Failures are silently logged.
pub fn sync_notify_icon_promoted_async(
    exe_path: String,
    uid: u32,
    guid: Option<String>,
    is_promoted: bool,
) {
    mark_self_registry_write_now();
    enqueue_registry_tray_sync_job(RegistryTraySyncJob::Promoted {
        exe_path,
        uid,
        guid,
        is_promoted,
    });
}

/// Convenience wrapper around [`sync_notify_icon_promoted_async`] accepting a [`TrayIconEntry`].
pub fn sync_notify_icon_promoted_for_entry_async(entry: &TrayIconEntry, is_promoted: bool) {
    sync_notify_icon_promoted_async(
        entry.exe_name.clone(),
        entry.uid,
        entry.guid.clone(),
        is_promoted,
    );
}

/// Asynchronously syncs a completed MenuBar tray reorder / cross-divider move back to Windows 11
/// (`REG_DWORD` `IsPromoted` on cross-divider transfers + `REG_BINARY` `UIOrderList` for order)
/// on the serialized registry background worker without blocking the UI.
pub fn sync_notify_icon_layout_async(
    moved_entry: Option<(&TrayIconEntry, bool)>,
    collapsible: Vec<TrayIconEntry>,
    pinned: Vec<TrayIconEntry>,
) {
    mark_self_registry_write_now();
    let moved_promoted = moved_entry.map(|(entry, is_promoted)| {
        (
            entry.exe_name.clone(),
            entry.uid,
            entry.guid.clone(),
            is_promoted,
        )
    });
    enqueue_registry_tray_sync_job(RegistryTraySyncJob::Layout {
        moved_promoted,
        collapsible,
        pinned,
    });
}

