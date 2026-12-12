//! Hover owner resolution and throttled/immediate `WM_MOUSEMOVE` + `NIN_POPUPOPEN` /
//! `NIN_POPUPCLOSE` forwarding to system tray icon owners.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, IsWindow, PostMessageW, WM_MOUSEMOVE,
};

use crate::window_tracker::ScreenRectPx;
use super::super::core::probe_toolbar_metadata;
use super::super::enumerate::{
    classify_tray_helper_window_meta, collect_process_windows, probe_notify_icon_hwnd_rect,
    read_hwnd_class, resolve_owner_from_candidates, snapshot_running_processes,
};
use super::super::popup_guard::collect_tray_entry_tree_pids;
use super::super::types::{
    DEFAULT_TRAY_CALLBACK_MSG, NIN_POPUPCLOSE, NIN_POPUPOPEN, TRAY_HOVER_THROTTLE_MS, TrayIconEntry,
    parse_guid_str, resolve_notify_icon_exe_path,
};
use super::callbacks::{
    is_pid_uipi_restricted, lookup_learned_rect_query_owner, lookup_verified_tray_callback,
    probe_uipi_tray_callback, record_forwarded_tray_target, record_verified_tray_callback,
};
use super::protocol::{pack_tray_params, tray_uses_v4_protocol};

static LAST_TRAY_HOVER: Mutex<Option<(String, Instant)>> = Mutex::new(None);
static LAST_TRAY_POPUP_OPENED: Mutex<Option<String>> = Mutex::new(None);

const HOVER_TARGET_CACHE_TTL: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct CachedHoverTarget {
    cached_at: Instant,
    input_hwnd: isize,
    input_uid: u32,
    input_cb: u32,
    resolved: Option<(isize, TrayIconEntry, bool)>,
}

fn hover_target_cache() -> &'static Mutex<HashMap<String, CachedHoverTarget>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedHoverTarget>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolves and validates a live non-self Win32 tray callback `HWND`, enriched [`TrayIconEntry`],
/// and whether `uVersion` was authoritatively verified from `WM_COPYDATA` or `ToolbarWindow32`.
fn resolve_tray_hover_target_entry(item: &TrayIconEntry) -> Option<(HWND, TrayIconEntry, bool)> {
    let now = Instant::now();
    if let Ok(guard) = hover_target_cache().lock()
        && let Some(hit) = guard.get(&item.id)
        && hit.input_hwnd == item.hwnd
        && hit.input_uid == item.uid
        && hit.input_cb == item.callback_message
        && now.saturating_duration_since(hit.cached_at) < HOVER_TARGET_CACHE_TTL
    {
        match &hit.resolved {
            None => return None,
            Some((raw_h, eff, ver_ok)) => {
                let h = HWND(*raw_h as *mut c_void);
                if unsafe { IsWindow(Some(h)) }.as_bool() {
                    return Some((h, eff.clone(), *ver_ok));
                }
            }
        }
    }

    let fresh = resolve_tray_hover_target_entry_uncached(item);
    if let Ok(mut guard) = hover_target_cache().lock() {
        if guard.len() >= 128 {
            guard.retain(|_, v| now.saturating_duration_since(v.cached_at) < HOVER_TARGET_CACHE_TTL);
        }
        guard.insert(
            item.id.clone(),
            CachedHoverTarget {
                cached_at: now,
                input_hwnd: item.hwnd,
                input_uid: item.uid,
                input_cb: item.callback_message,
                resolved: fresh
                    .as_ref()
                    .map(|(h, eff, ver_ok)| (h.0 as isize, eff.clone(), *ver_ok)),
            },
        );
    }
    fresh
}

fn resolve_tray_hover_target_entry_uncached(
    item: &TrayIconEntry,
) -> Option<(HWND, TrayIconEntry, bool)> {
    let mut effective = item.clone();
    if (effective.hwnd == 0
        || !unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool())
        && let Some((learned_hwnd, learned_uid)) = lookup_learned_rect_query_owner(&effective.id)
    {
        effective.hwnd = learned_hwnd;
        if effective.uid == 0 {
            effective.uid = learned_uid;
        }
    }

    let mut callback_verified = false;
    let mut version_verified = effective.version != 0;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        callback_verified = true;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        version_verified |= v_ver_ok;
    }

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive {
        let resolved_exe = resolve_notify_icon_exe_path(&effective.exe_name);
        if !resolved_exe.as_os_str().is_empty() {
            let pids = snapshot_running_processes().find_pids(&resolved_exe);
            if !pids.is_empty() {
                let pid_set: HashSet<u32> = pids.iter().copied().collect();
                let win_map = collect_process_windows(&pid_set);
                let parsed_guid = effective.guid.as_deref().and_then(parse_guid_str);
                let uid_probe = (effective.uid != 0).then_some(effective.uid);
                if let Some(found) =
                    resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map)
                {
                    effective.hwnd = found.hwnd;
                    effective.uid = found.uid;
                    super::resolve::apply_helper_class_meta(
                        &mut effective,
                        callback_verified,
                        &mut version_verified,
                        found.callback_message,
                        found.version,
                        found.authoritative_class,
                    );
                }
            }
        }
    }

    if effective.hwnd == 0 {
        return None;
    }
    let hwnd = HWND(effective.hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    if !callback_verified {
        if effective.uid == 0
            && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
        {
            effective.uid = verified_uid;
        }
        if let Some(meta) = probe_toolbar_metadata(effective.hwnd, effective.uid) {
            if meta.callback_message != 0 {
                effective.callback_message = meta.callback_message;
                callback_verified = true;
            }
            effective.version = meta.version;
            version_verified = true;
            if callback_verified {
                record_verified_tray_callback(
                    &effective.id,
                    effective.hwnd,
                    effective.uid,
                    effective.callback_message,
                    effective.version,
                    true,
                );
            }
        }
    }
    if effective.callback_message == 0
        || (!callback_verified && effective.callback_message == DEFAULT_TRAY_CALLBACK_MSG)
        || effective.version == 0
    {
        let cls = read_hwnd_class(hwnd);
        if let Some((_, cb_msg, def_ver, is_auth)) =
            classify_tray_helper_window_meta(&cls, false, false, 0, 0)
        {
            super::resolve::apply_helper_class_meta(
                &mut effective,
                callback_verified,
                &mut version_verified,
                cb_msg,
                def_ver,
                is_auth,
            );
        }
    }
    let mut target_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
    }
    if target_pid == 0 || target_pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    if !callback_verified
        && is_pid_uipi_restricted(target_pid)
        && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
    {
        effective.callback_message = cb;
        record_verified_tray_callback(
            &effective.id,
            effective.hwnd,
            effective.uid,
            cb,
            effective.version,
            false,
        );
    }
    if effective.callback_message == 0 {
        return None;
    }
    record_forwarded_tray_target(effective.hwnd, &item.id);
    Some((hwnd, effective, version_verified))
}

/// Returns `true` when `item` resolves to a live cross-process tray callback `HWND` capable of
/// receiving `WM_MOUSEMOVE` / `NIN_POPUPOPEN` hover notifications.
pub fn can_receive_tray_hover(item: &TrayIconEntry) -> bool {
    resolve_tray_hover_target_entry(item).is_some()
}

/// Resolved Win32 process & owner-window identity for a hovered system tray icon, used to seed
/// [`crate::tray_popup_detector::ExternalTrayPopupDetector`] and
/// [`crate::window_tracker::set_tray_hover_winevent_watch`].
#[derive(Debug, Clone)]
pub struct TrayHoverOwnerContext {
    pub owner_pid: u32,
    pub owner_hwnd: isize,
    pub tree_pids: HashSet<u32>,
    pub effective_version: u32,
    pub version_verified: bool,
}

/// Resolves the live Win32 owner `HWND`, owning PID, expanded process-tree PIDs, and effective
/// `uVersion` for a [`TrayIconEntry`].
pub fn resolve_tray_hover_owner_context(item: &TrayIconEntry) -> Option<TrayHoverOwnerContext> {
    let (owner_hwnd, effective_entry, version_verified) =
        if let Some((hwnd, effective, verified)) = resolve_tray_hover_target_entry(item) {
            (hwnd.0 as isize, effective, verified)
        } else {
            (item.hwnd, item.clone(), item.version != 0)
        };

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut owner_pid: u32 = 0;
    if owner_hwnd != 0 {
        let h = HWND(owner_hwnd as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut owner_pid));
            }
        }
    }
    if owner_pid == self_pid {
        owner_pid = 0;
    }

    let mut tree_pids = collect_tray_entry_tree_pids(&effective_entry);
    if owner_pid != 0 {
        tree_pids.insert(owner_pid);
    } else if let Some(&first_pid) = tree_pids.iter().next() {
        owner_pid = first_pid;
    }

    if owner_pid == 0 && owner_hwnd == 0 && tree_pids.is_empty() {
        return None;
    }

    Some(TrayHoverOwnerContext {
        owner_pid,
        owner_hwnd,
        tree_pids,
        effective_version: effective_entry.version,
        version_verified,
    })
}

fn publish_hover_rect(hwnd: HWND, effective: &TrayIconEntry, icon_rect_px: Option<ScreenRectPx>) {
    if let Some(rect) = icon_rect_px.filter(|r| !r.is_empty()) {
        let rect_hwnd = if effective.hwnd != 0 {
            effective.hwnd
        } else {
            hwnd.0 as isize
        };
        super::super::tap_rects::publish_tray_anchor_rect(
            rect_hwnd,
            effective.uid,
            effective.guid.as_deref(),
            rect,
        );
    }
}

/// Unthrottled `t = 0 ms` forwarding of initial `WM_MOUSEMOVE` to a system tray icon owner `HWND`
/// upon entering the icon slot, guaranteeing the entry frame is never dropped by a previous icon's
/// `35 ms` micro-move throttle and resetting stale `LAST_TRAY_POPUP_OPENED` state for the upcoming
/// `t = 200 ms` `NIN_POPUPOPEN`.
pub fn forward_tray_hover_move_immediate(
    item: &TrayIconEntry,
    screen_pt_phys: (i32, i32),
    icon_rect_px: Option<ScreenRectPx>,
) -> bool {
    let Some((hwnd, effective, _)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };
    publish_hover_rect(hwnd, &effective, icon_rect_px);

    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        *guard = Some((item.id.clone(), Instant::now()));
    }
    if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock()
        && open_guard.as_deref() == Some(effective.id.as_str())
    {
        *open_guard = None;
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok()
}

#[inline]
pub(crate) fn should_throttle_tray_hover(
    last_slot: &mut Option<(String, Instant)>,
    item_id: &str,
    now: Instant,
) -> bool {
    if let Some((ref last_id, last_at)) = *last_slot
        && last_id == item_id
        && now.saturating_duration_since(last_at) < Duration::from_millis(TRAY_HOVER_THROTTLE_MS)
    {
        return true;
    }
    *last_slot = Some((item_id.to_owned(), now));
    false
}

/// Throttled forwarding of live `WM_MOUSEMOVE` to a system tray icon owner `HWND` as the pointer
/// enters and moves across a MenuBar tray slot (waking custom app hover flyout timers immediately
/// without prematurely firing `NIN_POPUPOPEN` during fast cursor sweeps).
pub fn forward_tray_hover_move(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    let now = Instant::now();
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock()
        && should_throttle_tray_hover(&mut guard, &item.id, now)
    {
        return true;
    }

    let Some((hwnd, effective, _)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok()
}

/// Sends a fresh `WM_MOUSEMOVE` at `cursor_pt_phys` plus `NIN_POPUPOPEN` (`0x0406`) anchored at
/// `anchor_pt_phys` (for `NOTIFYICON_VERSION_4` icons AND already-running icons whose `uVersion`
/// was not observed via `WM_COPYDATA` / `ToolbarWindow32`) once hover dwell establishes.
pub fn forward_tray_hover_open(
    item: &TrayIconEntry,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    icon_rect_px: Option<ScreenRectPx>,
) -> bool {
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };
    publish_hover_rect(hwnd, &effective, icon_rect_px);

    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        *guard = Some((item.id.clone(), Instant::now()));
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, cursor_pt_phys);
    let posted_move = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok();

    let try_popup_open = tray_uses_v4_protocol(effective.version)
        || (effective.version == 0 && !version_verified);
    if try_popup_open {
        let should_open = if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock() {
            if open_guard.as_deref() == Some(effective.id.as_str()) {
                false
            } else {
                *open_guard = Some(effective.id.clone());
                true
            }
        } else {
            true
        };
        if should_open {
            let mut v4_view = effective.clone();
            v4_view.version = NOTIFYICON_VERSION_4;
            let (wp_open, lp_open) = pack_tray_params(&v4_view, NIN_POPUPOPEN, anchor_pt_phys);
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    effective.callback_message,
                    WPARAM(wp_open),
                    LPARAM(lp_open),
                )
            };
            if effective.version == 0 && effective.uid != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        effective.callback_message,
                        WPARAM(effective.uid as usize),
                        LPARAM(NIN_POPUPOPEN as isize),
                    )
                };
            }
        }
    }
    posted_move
}

/// Throttled forwarding of `WM_MOUSEMOVE` (and `NIN_POPUPOPEN` for `NOTIFYICON_VERSION_4`) to a
/// system tray icon owner `HWND` via `PostMessageW` when the cursor hovers in the MenuBar.
pub fn forward_tray_hover(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    let now = Instant::now();
    let mut entered_new_item = true;
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        if let Some((ref last_id, last_at)) = *guard
            && last_id == &effective.id
        {
            entered_new_item = false;
            if now.duration_since(last_at) < Duration::from_millis(TRAY_HOVER_THROTTLE_MS) {
                return true;
            }
        }
        *guard = Some((effective.id.clone(), now));
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    let posted_move = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok();
    if entered_new_item
        && (tray_uses_v4_protocol(effective.version)
            || (effective.version == 0 && !version_verified))
    {
        if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock() {
            *open_guard = Some(effective.id.clone());
        }
        let mut v4_view = effective.clone();
        v4_view.version = NOTIFYICON_VERSION_4;
        let (wp_open, lp_open) = pack_tray_params(&v4_view, NIN_POPUPOPEN, screen_pt_phys);
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                effective.callback_message,
                WPARAM(wp_open),
                LPARAM(lp_open),
            )
        };
    }
    posted_move
}

/// Sends outside-icon `WM_MOUSEMOVE` and `NIN_POPUPCLOSE` (`0x0407`) to a `NOTIFYICON_VERSION_4`
/// (or unverified-version) tray icon owner when the cursor leaves the hovered tray slot cleanly.
pub fn forward_tray_hover_leave(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock()
        && guard
            .as_ref()
            .is_some_and(|(last_id, _)| last_id == &item.id)
    {
        *guard = None;
    }
    if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock()
        && open_guard.as_deref() == Some(item.id.as_str())
    {
        *open_guard = None;
    }
    if item.version > 0 && item.version < NOTIFYICON_VERSION_4 {
        return false;
    }
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };
    if effective.version > 0 && effective.version < NOTIFYICON_VERSION_4 {
        return false;
    }
    if effective.version == 0 && version_verified {
        return false;
    }
    let (wp_move, lp_move) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wp_move),
            LPARAM(lp_move),
        )
    };
    let mut v4_view = effective.clone();
    v4_view.version = NOTIFYICON_VERSION_4;
    let (wp_close, lp_close) = pack_tray_params(&v4_view, NIN_POPUPCLOSE, screen_pt_phys);
    let ok = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wp_close),
            LPARAM(lp_close),
        )
    }
    .is_ok();
    if effective.version == 0 && effective.uid != 0 {
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                effective.callback_message,
                WPARAM(effective.uid as usize),
                LPARAM(NIN_POPUPCLOSE as isize),
            )
        };
    }
    ok
}
