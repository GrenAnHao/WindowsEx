use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::window_tracker::normalize_path_key;

use super::super::proxy::is_excluded_proxy_exe;
use super::super::types::{BLANK_FRAME_HASH, ExplorerAllowlistedTrayGuid, TrayIconEntry, normalized_guid_string};
use super::windows::is_background_non_tray_helper_exe;

#[derive(Clone)]
pub(in crate::tray) struct NisItemMeta {
    pub(in crate::tray) is_promoted: bool,
    pub(in crate::tray) explicit_reg_promoted: Option<bool>,
    pub(in crate::tray) ui_order: Option<usize>,
    pub(in crate::tray) rect_verified: bool,
    pub(in crate::tray) uia_verified: bool,
    pub(in crate::tray) helper_verified: bool,
    pub(in crate::tray) dedicated_tray_verified: bool,
    pub(in crate::tray) has_icon_snapshot: bool,
    pub(in crate::tray) explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
    pub(in crate::tray) bluetooth_live_verified: bool,
    /// The exact `ExecutablePath` is running in this session with at least one window and the row
    /// carries an Explorer-written `IconSnapshot`. This is the last-resort liveness proof on XAML-only
    /// trays (Win11 26100+ without `ToolbarWindow32`) whenever Explorer's own rect / UIA answers are
    /// unavailable because our shell keeps `Shell_TrayWnd` hidden.
    pub(in crate::tray) process_live_verified: bool,
    pub(in crate::tray) entry: TrayIconEntry,
}

#[inline]
pub(in crate::tray) fn should_include_unmatched_nis_item(
    strict_live_only: bool,
    tap_authoritative: bool,
    reregister_useless: bool,
    meta: &NisItemMeta,
) -> bool {
    // Allowlisted `explorer.exe` user-system GUIDs enforce dedicated ghost-free liveness gates:
    // - Safely Remove Hardware (`{7820ae78-...}`): strictly requires `rect_verified || uia_verified`
    //   so no ghost appears when no removable USB device is attached.
    // - Bluetooth (`{6da68f06-...}`): requires `rect_verified || uia_verified || bluetooth_live_verified`
    //   (`HKCU\Control Panel\Bluetooth\"Notification Area Icon" != 0` AND live
    //   `BluetoothNotificationAreaIconWindowClass` HWND).
    if let Some(kind) = meta.explorer_allowlisted_guid {
        return match kind {
            ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => {
                meta.rect_verified || meta.uia_verified
            }
            ExplorerAllowlistedTrayGuid::Bluetooth => {
                meta.rect_verified || meta.uia_verified || meta.bluetooth_live_verified
            }
        };
    }
    if !strict_live_only {
        return true;
    }
    if meta.rect_verified || meta.uia_verified {
        return true;
    }
    // Once `tray_tap.dll` has finished the `TaskbarCreated` re-registration grace period, live
    // tray icons appear via `tap_items`. Unmatched registry rows cannot be proven alive by
    // heuristic guesses unless the executable is known to ignore `TaskbarCreated`.
    if tap_authoritative && !reregister_useless {
        return false;
    }
    let file_name_lower = Path::new(&meta.entry.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Background / optional-tray helpers (`ARPProtection.exe` with `HideTray`, `OfficeClickToRun.exe`,
    // etc.) MUST require direct Explorer rect/UIA proof and never sneak in via helper-window or
    // promoted fallbacks.
    if is_background_non_tray_helper_exe(&file_name_lower) {
        return false;
    }
    // Do NOT discard `helper_verified` when `explorer_reachable == true`: hiding `Shell_TrayWnd`
    // (`SW_HIDE`) or keeping Win11's overflow island closed causes `GetScreenRectFromXamlElement`
    // and UIA to return empty even for active tray icons (`clash-verge`, `SodaMusic`, `HipsTray`,
    // `Antigravity`, `PopBlock`).
    if meta.helper_verified || meta.dedicated_tray_verified {
        return true;
    }
    // Last resort: the owning process is alive with windows and Explorer recorded an icon snapshot for
    // this row. Never let an active icon vanish merely because no helper-window heuristic knows its
    // framework class (e.g. Antigravity) or because the hidden native tray cannot be rect-probed.
    if meta.process_live_verified {
        return true;
    }
    meta.explicit_reg_promoted == Some(true)
        && (meta.entry.hwnd != 0 || meta.has_icon_snapshot)
}

/// Identity key of one registry row: `guid:<IconGuid>` when Explorer registered the icon by
/// GUID (explorer's own volume / network / power / Bluetooth icons all share `uid == 0`, so
/// the executable + uid pair would wrongly collapse them into one), else
/// `exe_uid:<normalized exe>#<uid>`.
fn nis_row_keys(entry: &TrayIconEntry) -> Vec<String> {
    if let Some(g) = normalized_guid_string(entry.guid.as_deref()).filter(|g| !g.is_empty()) {
        return vec![format!("guid:{g}")];
    }
    let norm_exe = normalize_path_key(Path::new(&entry.exe_name));
    if norm_exe.is_empty() {
        Vec::new()
    } else {
        vec![format!("exe_uid:{norm_exe}#{}", entry.uid)]
    }
}

/// How "alive" a registry row is. Higher wins a duplicate group: Explorer-verified
/// (rect / UIA) > live owner window > process running > Bluetooth notification icon live. Pure
/// in-memory / `IsWindow` work only: it runs on every commit on the tracker thread.
fn nis_row_liveness(meta: &NisItemMeta) -> u8 {
    let owner_alive = nis_owner_alive(meta);
    (u8::from(meta.rect_verified || meta.uia_verified) << 1)
        | (u8::from(owner_alive) << 2)
        | (u8::from(meta.process_live_verified) << 3)
        | (u8::from(meta.bluetooth_live_verified) << 4)
}

/// Live registrations that [`classify_nis_rows`] compares registry rows against.
#[derive(Default)]
pub(in crate::tray) struct NisDedupeContext {
    /// `(hwnd, uid)` of visible proxy records that were registered WITHOUT a GUID.
    pub(in crate::tray) proxy_slots: HashSet<(isize, u32)>,
    /// Normalized GUIDs of visible proxy records.
    pub(in crate::tray) proxy_guids: HashSet<String>,
    /// `(lowercased executable file name, uid)` of visible proxy records registered WITHOUT a
    /// GUID. Registry paths are not always full paths (WeChat's row is literally `Weixin.exe`),
    /// so the executable is bridged by file name rather than by normalized path.
    pub(in crate::tray) proxy_exe_uids: HashSet<(String, u32)>,
    /// Lowercased executable file names of visible proxy records.
    pub(in crate::tray) proxy_file_names: HashSet<String>,
    /// Normalized executable paths of visible proxy records.
    pub(in crate::tray) proxy_exes: HashSet<String>,
    /// Registry rows Explorer verified (rect / UIA) during the latest scan that ran while its
    /// native tray was rendering. Kept across the blind rescans that follow (hidden
    /// `Shell_TrayWnd` => every probe answers "not registered") so a verdict is never undone.
    pub(in crate::tray) explorer_verified_ids: HashSet<String>,
}

#[inline]
fn nis_owner_alive(m: &NisItemMeta) -> bool {
    m.entry.hwnd != 0 && unsafe { IsWindow(Some(HWND(m.entry.hwnd as *mut c_void))) }.as_bool()
}

#[inline]
fn nis_file_name_lower(m: &NisItemMeta) -> String {
    Path::new(&m.entry.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

#[inline]
fn nis_norm_guid(m: &NisItemMeta) -> Option<String> {
    normalized_guid_string(m.entry.guid.as_deref()).filter(|g| !g.is_empty())
}

#[inline]
fn nis_slot(m: &NisItemMeta) -> (isize, u32) {
    (m.entry.hwnd, m.entry.uid)
}

#[inline]
fn nis_is_proven(m: &NisItemMeta, ctx: &NisDedupeContext) -> bool {
    // Represented by a proxy record of the SAME identity: a GUID row only by a record carrying
    // that GUID (a GUID-less record in the same slot is a different, live icon), a GUID-less row
    // by a GUID-less record in the same slot.
    let proxied = match nis_norm_guid(m) {
        Some(g) => ctx.proxy_guids.contains(&g),
        None => m.entry.hwnd != 0 && ctx.proxy_slots.contains(&nis_slot(m)),
    };
    proxied || ctx.explorer_verified_ids.contains(&m.entry.id)
}

#[inline]
fn nis_loses_to(scores: &[u8], i: usize, j: usize) -> bool {
    scores[j] > scores[i] || (scores[j] == scores[i] && j < i)
}

fn apply_nis_identity_rule(
    items: &[NisItemMeta],
    scores: &[u8],
    verdict: &mut [Option<&'static str>],
) {
    let keys: Vec<Vec<String>> = items.iter().map(|m| nis_row_keys(&m.entry)).collect();
    for i in 0..items.len() {
        if keys[i].is_empty() {
            continue;
        }
        for j in 0..items.len() {
            if i == j || keys[j].is_empty() {
                continue;
            }
            if keys[i].iter().any(|k| keys[j].contains(k)) && nis_loses_to(scores, i, j) {
                verdict[i] = Some("DuplicateIdentity");
                break;
            }
        }
    }
}

fn apply_nis_slot_rule(
    items: &[NisItemMeta],
    scores: &[u8],
    verdict: &mut [Option<&'static str>],
) {
    for i in 0..items.len() {
        if verdict[i].is_some() || nis_norm_guid(&items[i]).is_some() || items[i].entry.hwnd == 0 {
            continue;
        }
        for j in 0..items.len() {
            if i == j || verdict[j].is_some() || nis_norm_guid(&items[j]).is_some() {
                continue;
            }
            if nis_slot(&items[j]) == nis_slot(&items[i]) && nis_loses_to(scores, i, j) {
                verdict[i] = Some("DuplicateSlot");
                break;
            }
        }
    }
}

fn apply_nis_guid_ghost_rule(
    items: &[NisItemMeta],
    ctx: &NisDedupeContext,
    verdict: &mut [Option<&'static str>],
) {
    let non_guid_slots: HashSet<(isize, u32)> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && nis_norm_guid(m).is_none() && m.entry.hwnd != 0)
        .map(|(_, m)| nis_slot(m))
        .collect();
    let verified_guid_slots: HashSet<(isize, u32)> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            verdict[*i].is_none()
                && nis_norm_guid(m).is_some()
                && nis_is_proven(m, ctx)
                && m.entry.hwnd != 0
        })
        .map(|(_, m)| nis_slot(m))
        .collect();
    for (i, m) in items.iter().enumerate() {
        if verdict[i].is_some() || m.entry.hwnd == 0 {
            continue;
        }
        match nis_norm_guid(m) {
            Some(_) if nis_is_proven(m, ctx) => {}
            Some(_) => {
                let occupied =
                    ctx.proxy_slots.contains(&nis_slot(m)) || non_guid_slots.contains(&nis_slot(m));
                let same_proxy_exe = ctx
                    .proxy_exe_uids
                    .contains(&(nis_file_name_lower(m), m.entry.uid));
                if occupied || same_proxy_exe {
                    verdict[i] = Some("GuidGhostOfOccupiedSlot");
                }
            }
            None if !nis_is_proven(m, ctx) && verified_guid_slots.contains(&nis_slot(m)) => {
                verdict[i] = Some("GhostOfVerifiedGuidSlot");
            }
            None => {}
        }
    }
}

fn apply_nis_fingerprint_rule(
    items: &[NisItemMeta],
    ctx: &NisDedupeContext,
    scores: &[u8],
    verdict: &mut [Option<&'static str>],
) {
    let mut groups: HashMap<(u32, String, u64), Vec<usize>> = HashMap::new();
    for (i, m) in items.iter().enumerate() {
        if verdict[i].is_some()
            || m.entry.tooltip.trim().is_empty()
            || m.entry.icon.is_none()
            || m.entry.frame_hash == BLANK_FRAME_HASH
        {
            continue;
        }
        groups
            .entry((m.entry.uid, m.entry.tooltip.trim().to_string(), m.entry.frame_hash))
            .or_default()
            .push(i);
    }
    for (_, members) in groups {
        if members.len() < 2 {
            continue;
        }
        let paths: HashSet<String> = members
            .iter()
            .map(|&i| normalize_path_key(Path::new(&items[i].entry.exe_name)))
            .collect();
        // Same executable: already one identity (rule 1). Every member verified live: mirror
        // Explorer and keep them all.
        if paths.len() < 2 || members.iter().all(|&i| nis_is_proven(&items[i], ctx)) {
            continue;
        }
        let winner = members
            .iter()
            .copied()
            .max_by_key(|&i| (scores[i], usize::MAX - i))
            .unwrap_or(members[0]);
        for &i in &members {
            if i != winner {
                verdict[i] = Some("DuplicateFingerprint");
            }
        }
    }
}

fn apply_nis_windowless_ghost_rule(
    items: &[NisItemMeta],
    ctx: &NisDedupeContext,
    verdict: &mut [Option<&'static str>],
) {
    let file_names_with_proof: HashSet<String> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && nis_is_proven(m, ctx))
        .map(|(_, m)| nis_file_name_lower(m))
        .chain(ctx.proxy_file_names.iter().cloned())
        .filter(|f| !f.is_empty())
        .collect();
    let exes_with_proof: HashSet<String> = items
        .iter()
        .enumerate()
        .filter(|(i, m)| verdict[*i].is_none() && nis_is_proven(m, ctx))
        .map(|(_, m)| normalize_path_key(Path::new(&m.entry.exe_name)))
        .chain(ctx.proxy_exes.iter().cloned())
        .filter(|e| !e.is_empty())
        .collect();
    for (i, m) in items.iter().enumerate() {
        if verdict[i].is_some() || nis_is_proven(m, ctx) || nis_owner_alive(m) {
            continue;
        }
        let f = nis_file_name_lower(m);
        let e = normalize_path_key(Path::new(&m.entry.exe_name));
        if (!f.is_empty() && file_names_with_proof.contains(&f))
            || (!e.is_empty() && exes_with_proof.contains(&e))
        {
            verdict[i] = Some("WindowlessGhost");
        }
    }
}

/// Decides, for every `NotifyIconSettings` row, whether it describes a tray icon of its own.
/// Returns one verdict per row: `None` keeps it, `Some(reason)` drops it.
///
/// Explorer never deletes a registry row. Every re-registration under a new identity (a fresh
/// GUID after an application update, the executable's path after a driver upgrade, a second
/// copy in another directory) appends a row while the previous one survives, and as long as the
/// executable keeps running the stale row passes every per-executable liveness gate. Each stale
/// row then rendered as a second copy of the application's live icon. A row therefore has to
/// prove that it is a registration of its OWN:
///
/// * **Rule 1 — identity**: rows sharing `IconGuid` (or normalized executable + `UID`) are one
///   icon; the most alive row wins.
/// * **Rule 2 — slot**: Explorer identifies a GUID-less icon by `(hwnd, uid)` alone, so two
///   GUID-less rows resolving to the same slot are one icon (`douyin_tray` 8.8.0 / 8.0.0).
/// * **Rule 3 — GUID ghosts**: a GUID row is live only while Explorer answers for that GUID or
///   the application re-registered exactly this GUID through our proxy. Otherwise it is a stale
///   registration that merely shares the window (and `uid`) of a live icon — WeChat keeps one
///   such row per historical GUID beside its live `(hwnd, 0)` icon. The mirror image (a stale
///   GUID-less row beside a GUID icon Explorer verified in the same slot) is dropped as well.
/// * **Rule 4 — fingerprint**: rows of DIFFERENT executables with the same `UID`, tooltip and
///   icon pixels are one icon whose executable moved (DriverStore `NVDisplay.Container.exe` to
///   `NVIDIA Corporation\NvContainer\nvcontainer.exe`); both processes keep running.
/// * **Rule 5 — windowless ghosts**: a row with no proof and no owner window at all is dropped
///   once its executable has a verified row or a live proxy record.
///
/// `explorer.exe` rows are reduced elsewhere to the allowlisted user-facing GUIDs.
pub(in crate::tray) fn classify_nis_rows(
    items: &[NisItemMeta],
    ctx: &NisDedupeContext,
) -> Vec<Option<&'static str>> {
    let mut verdict = vec![None; items.len()];
    let scores: Vec<u8> = items.iter().map(nis_row_liveness).collect();

    apply_nis_identity_rule(items, &scores, &mut verdict);
    apply_nis_slot_rule(items, &scores, &mut verdict);
    apply_nis_guid_ghost_rule(items, ctx, &mut verdict);
    apply_nis_fingerprint_rule(items, ctx, &scores, &mut verdict);
    apply_nis_windowless_ghost_rule(items, ctx, &mut verdict);

    verdict
}

thread_local! {
    static LOGGED_NIS_MERGE_DROPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Diagnostics only: registry rows the commit-time re-judgement drops because of the proxy
/// records that exist right now (e.g. stale GUID rows ghosted by a live `NIM_ADD`). Logged once
/// per changed set so the 120 ms tracker cadence never spams.
pub(in crate::tray) fn log_nis_merge_drops(
    items: &[NisItemMeta],
    verdicts: &[Option<&'static str>],
) {
    let dropped: Vec<String> = items
        .iter()
        .zip(verdicts)
        .filter_map(|(m, v)| v.map(|r| format!("{}:{r}", m.entry.id)))
        .collect();
    LOGGED_NIS_MERGE_DROPS.with(|cell| {
        let mut logged = cell.borrow_mut();
        if *logged != dropped {
            if !dropped.is_empty() {
                crate::logger::log_info(format!("tray nis commit-time drops: {dropped:?}"));
            }
            *logged = dropped;
        }
    });
}

/// Keeps ONE registry row per tray icon — see [`classify_nis_rows`] — and drops Explorer's own
/// non-user-facing icons (volume `{7820AE73-…}`, network `{7820AE74-…}`, power `{7820AE75-…}`,
/// already rendered by the MenuBar's own status area).
pub(in crate::tray) fn dedupe_nis_rows(
    items: Vec<NisItemMeta>,
    ctx: &NisDedupeContext,
) -> Vec<NisItemMeta> {
    let verdicts = classify_nis_rows(&items, ctx);
    items
        .into_iter()
        .zip(verdicts)
        .filter(|(meta, v)| {
            v.is_none() && !is_excluded_proxy_exe(&meta.entry.exe_name, meta.entry.guid.as_deref())
        })
        .map(|(meta, _)| meta)
        .collect()
}
