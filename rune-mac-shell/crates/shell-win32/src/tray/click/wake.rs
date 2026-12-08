//! Existing main-window restoration, UIA bottom-popup relocation, click-reaction observation,
//! and silent tray wake clicks (`send_tray_wake_click`).

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, PostMessageW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_NULL,
    WS_EX_TOPMOST,
};

use crate::tray_popup_detector::compute_tray_popup_anchor_origin;
use crate::window_tracker::{ScreenRectPx, WindowFilterInput, focus_window_hwnd, is_taskbar_eligible_window};
use crate::{Result, ShellWin32Error};

use super::super::core::{probe_toolbar_metadata, relay_tray_click_via_explorer_toolbar};
use super::super::enumerate::{
    classify_tray_helper_window_meta, collect_process_windows, is_plumbing_window_class,
    probe_notify_icon_hwnd_rect, read_hwnd_class, resolve_owner_from_candidates,
    snapshot_running_processes,
};
use super::super::popup_guard::{
    collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered, force_grant_tray_foreground,
    is_tray_menu_hwnd_app_managed, monitor_handle_for_point, monitor_handle_for_rect,
    query_monitor_work_area_for_rect, set_window_pos_topmost_with_foreground_rights,
    snapshot_tray_visible_hwnds_with_pids,
};
use super::super::types::{
    DEFAULT_TRAY_CALLBACK_MSG, TrayClickKind, TrayIconEntry, classify_explorer_allowlisted_guid,
    open_explorer_allowlisted_fallback, parse_guid_str, resolve_notify_icon_exe_path,
};
use super::super::uia::try_invoke_tray_icon_uia;
use super::callbacks::{
    is_pid_uipi_restricted, lookup_learned_rect_query_owner, lookup_verified_tray_callback,
    probe_uipi_tray_callback, record_forwarded_tray_target, record_verified_tray_callback,
};
use super::protocol::{
    normalize_tray_protocol_version, pack_tray_click_messages_with_anchor,
    synthesize_click_anchor_rect,
};

/// Focuses an already-live main window belonging to `pids` without launching a new process.
pub(super) fn focus_existing_tray_window(pids: &[u32]) -> bool {
    let pid_set: HashSet<u32> = pids.iter().copied().filter(|&p| p != 0).collect();
    if pid_set.is_empty() {
        return false;
    }
    let win_map = collect_process_windows(&pid_set);
    let current_pid = unsafe { GetCurrentProcessId() };
    let mut best_main: Option<(u8, HWND, u32, bool)> = None;

    for &pid in &pid_set {
        if pid == current_pid {
            continue;
        }
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if c.is_message_only || !c.is_visible {
                    continue;
                }
                let filter = WindowFilterInput {
                    is_visible: c.is_visible,
                    has_owner: c.has_owner,
                    ex_style: c.ex_style,
                    cloaked: 0,
                    is_own_process: false,
                    class_name: &c.class_name,
                };
                let hwnd = HWND(c.hwnd as *mut c_void);
                if is_taskbar_eligible_window(&filter) {
                    let prio = if c.has_title { 2 } else { 1 };
                    if best_main.is_none_or(|(p, _, _, _)| prio > p) {
                        best_main = Some((prio, hwnd, pid, c.is_iconic));
                    }
                } else if c.has_title
                    && (c.is_iconic || (c.width >= 160 && c.height >= 100))
                    && best_main.is_none()
                {
                    best_main = Some((0, hwnd, pid, c.is_iconic));
                }
            }
        }
    }

    if let Some((_, target_hwnd, target_pid, was_iconic)) = best_main {
        focus_window_hwnd(target_hwnd);
        let still_iconic = unsafe { IsIconic(target_hwnd) }.as_bool();
        let uipi_blocked = is_pid_uipi_restricted(target_pid)
            && (was_iconic || still_iconic || unsafe { GetForegroundWindow() } != target_hwnd);
        return !still_iconic && !uipi_blocked;
    }

    false
}

/// Restores/focuses any live visible or minimized main window belonging to `pids`.
///
/// **Never launches `resolved_exe`**: a tray icon click / double-click must only ever talk to
/// the already-running owner process. Spawning a second instance of a single-instance app (or a
/// stale `exe_path` from `NotifyIconSettings`) is a fake "reaction" the user never asked for.
pub(super) fn wake_tray_application(
    item: &TrayIconEntry,
    resolved_exe: &Path,
    pids: &[u32],
) -> Result<()> {
    if let Some(kind) = classify_explorer_allowlisted_guid(item.guid.as_deref()) {
        return open_explorer_allowlisted_fallback(kind);
    }
    if focus_existing_tray_window(pids) {
        return Ok(());
    }
    Err(ShellWin32Error::NotFound(format!(
        "no live main window to focus for tray item '{}'",
        item.tooltip_or_exe_label(resolved_exe)
    )))
}

impl TrayIconEntry {
    pub(super) fn tooltip_or_exe_label(&self, resolved_exe: &Path) -> String {
        if !self.tooltip.trim().is_empty() {
            self.tooltip.clone()
        } else if !resolved_exe.as_os_str().is_empty() {
            resolved_exe.display().to_string()
        } else {
            self.id.clone()
        }
    }
}

/// Relocates a popup invoked via Explorer's hidden bottom-taskbar `NotifyIconView` UIA element
/// (or spawned off the clicked monitor / overlapping MenuBar / down at `top > bar.bottom + 120`)
/// cleanly beneath `icon_rect_px` on the clicked monitor.
pub(super) fn relocate_bottom_uia_popups_to_menubar(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    anchor_pt_phys: (i32, i32),
    include_win32_menu: bool,
    baseline_visible: &HashSet<isize>,
) {
    let Some(bar_rc) = menubar_rect_px.filter(|r| !r.is_empty()) else {
        return;
    };
    let bar_hmon = monitor_handle_for_rect(bar_rc);
    let work = query_monitor_work_area_for_rect(bar_rc);
    let work_rect = ScreenRectPx::new(work.left, work.top, work.right, work.bottom);
    let icon_rc = synthesize_click_anchor_rect(anchor_pt_phys, Some(bar_rc), icon_rect_px);
    let popups =
        enumerate_live_tray_popups_filtered(tree_pids, include_win32_menu, Some(baseline_visible));
    for p in popups {
        if is_tray_menu_hwnd_app_managed(p.hwnd) {
            continue;
        }
        let popup_hmon = monitor_handle_for_point((
            (p.rect.left + p.rect.right) / 2,
            (p.rect.top + p.rect.bottom) / 2,
        ));
        let off_monitor = bar_hmon != 0 && popup_hmon != 0 && popup_hmon != bar_hmon;
        if off_monitor || p.rect.top < bar_rc.bottom || p.rect.top > bar_rc.bottom + 120 {
            let (target_x, target_y) =
                compute_tray_popup_anchor_origin(p.rect, icon_rc, bar_rc, work_rect);
            if target_x == p.rect.left && target_y == p.rect.top {
                continue;
            }
            let win = HWND(p.hwnd as *mut c_void);
            let needs_topmost = (p.ex_style & WS_EX_TOPMOST.0) == 0;
            if needs_topmost {
                let _ = set_window_pos_topmost_with_foreground_rights(
                    win,
                    target_x,
                    target_y,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                unsafe {
                    let _ = SetWindowPos(
                        win,
                        None,
                        target_x,
                        target_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
}

pub(super) fn has_observable_tray_click_reaction(
    owner_hwnd: HWND,
    initial_fg: HWND,
    tree_pids: &HashSet<u32>,
    baseline_visible: &HashSet<isize>,
    include_win32_menu: bool,
) -> bool {
    if !enumerate_live_tray_popups_filtered(tree_pids, include_win32_menu, Some(baseline_visible))
        .is_empty()
    {
        return true;
    }
    let fg = unsafe { GetForegroundWindow() };
    if !fg.0.is_null() && fg != owner_hwnd && unsafe { IsWindowVisible(fg) }.as_bool() {
        let fg_cls = read_hwnd_class(fg).to_ascii_lowercase();
        if !is_plumbing_window_class(&fg_cls) {
            let mut fg_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            }
            if tree_pids.contains(&fg_pid)
                && (fg != initial_fg || !unsafe { IsIconic(fg) }.as_bool())
            {
                return true;
            }
        }
    }
    snapshot_tray_visible_hwnds_with_pids(tree_pids) != *baseline_visible
}

/// Resolves live tray callback metadata (`hwnd`, `uid`, `callback_message`, `version`, and
/// `ToolbarWindow32` coordinates) without running a desktop-wide `TaskbarCreated` broadcast.
fn resolve_live_tray_wake_target(item: &TrayIconEntry) -> (TrayIconEntry, bool, Vec<u32>, u32, bool) {
    let resolved_exe = resolve_notify_icon_exe_path(&item.exe_name);
    let parsed_guid = item.guid.as_deref().and_then(parse_guid_str);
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
    let mut version_verified = false;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        callback_verified = true;
        version_verified = v_ver_ok;
    }
    effective.version = normalize_tray_protocol_version(effective.version);
    version_verified |= effective.version != 0;

    let mut pids = Vec::new();
    if !resolved_exe.as_os_str().is_empty() {
        let proc_map = snapshot_running_processes();
        pids = proc_map.find_pids(&resolved_exe);
    }

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive && !pids.is_empty() && classify_explorer_allowlisted_guid(item.guid.as_deref()).is_none() {
        let pid_set: HashSet<u32> = pids.iter().copied().collect();
        let win_map = collect_process_windows(&pid_set);
        let uid_probe = (effective.uid != 0).then_some(effective.uid);
        if let Some(found) = resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map) {
            effective.hwnd = found.hwnd;
            effective.uid = found.uid;
            if effective.callback_message == 0 {
                effective.callback_message = found.callback_message;
            }
            if effective.version == 0 && found.version != 0 {
                effective.version = found.version;
            }
        }
    }

    let mut target_pid: u32 = 0;
    let mut target_uipi = false;
    if effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool()
    {
        let hwnd = HWND(effective.hwnd as *mut c_void);
        if !callback_verified || !version_verified || effective.source_toolbar_hwnd == 0 {
            if effective.uid == 0
                && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
            {
                effective.uid = verified_uid;
            }
            if let Some(meta) = probe_toolbar_metadata(effective.hwnd, effective.uid) {
                if meta.callback_message != 0 && !callback_verified {
                    effective.callback_message = meta.callback_message;
                    callback_verified = true;
                }
                if !version_verified {
                    effective.version = normalize_tray_protocol_version(meta.version);
                }
                if meta.source_toolbar_hwnd != 0 && meta.toolbar_command_id != 0 {
                    effective.source_toolbar_hwnd = meta.source_toolbar_hwnd;
                    effective.toolbar_command_id = meta.toolbar_command_id;
                }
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
            } else if !callback_verified {
                let cls = read_hwnd_class(hwnd);
                if let Some((_, cb_msg, def_ver, is_auth)) =
                    classify_tray_helper_window_meta(&cls, false, false, 0, 0)
                {
                    if effective.callback_message == 0
                        || (!is_auth && effective.callback_message == DEFAULT_TRAY_CALLBACK_MSG)
                    {
                        effective.callback_message = cb_msg;
                    }
                    if effective.version == 0 && def_ver != 0 {
                        effective.version = normalize_tray_protocol_version(def_ver);
                    }
                }
            }
        }

        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
        }
        if target_pid != 0 && !pids.contains(&target_pid) {
            pids.push(target_pid);
        }
        target_uipi = is_pid_uipi_restricted(target_pid);
        if target_uipi
            && !callback_verified
            && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
        {
            effective.callback_message = cb;
            callback_verified = true;
            record_verified_tray_callback(
                &effective.id,
                effective.hwnd,
                effective.uid,
                cb,
                effective.version,
                false,
            );
        }
    }

    (effective, callback_verified, pids, target_pid, target_uipi)
}

/// Sends a silent wake click (`LeftClick` or `DoubleClick`) to a running app's system tray icon
/// without warping the physical mouse cursor (`SetCursorPos`) or spawning any new process.
///
/// Honors `force_grant_tray_foreground`, V3/V4 `NIN_SELECT` packing, and automatic UIPI
/// `ERROR_ACCESS_DENIED` relay via `explorer.exe`'s `ToolbarWindow32` (falling back to UIA on
/// `LeftClick` when no `ToolbarWindow32` button exists). Returns `Ok(true)` when the wake signal
/// was delivered.
pub fn send_tray_wake_click(item: &TrayIconEntry, kind: TrayClickKind) -> Result<bool> {
    if !matches!(kind, TrayClickKind::LeftClick | TrayClickKind::DoubleClick) {
        return Err(ShellWin32Error::InvalidState(
            "send_tray_wake_click only supports LeftClick or DoubleClick".into(),
        ));
    }
    let (effective, callback_verified, pids, target_pid, target_uipi) =
        resolve_live_tray_wake_target(item);

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if hwnd_alive && effective.callback_message != 0 {
        let hwnd = HWND(effective.hwnd as *mut c_void);
        let mut tree_pids = collect_tray_entry_tree_pids(&effective);
        for &p in &pids {
            if p != 0 {
                tree_pids.insert(p);
            }
        }
        let _ = force_grant_tray_foreground(hwnd, target_pid, &tree_pids);
        record_forwarded_tray_target(effective.hwnd, &effective.id);

        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let cur_pt = (pt.x, pt.y);
        let messages = pack_tray_click_messages_with_anchor(&effective, kind, cur_pt, cur_pt);
        let mut all_ok = true;
        let mut access_denied = false;
        for msg in messages {
            if let Err(err) = unsafe {
                PostMessageW(
                    Some(hwnd),
                    msg.message,
                    WPARAM(msg.wparam),
                    LPARAM(msg.lparam),
                )
            } {
                all_ok = false;
                access_denied = err.code() == ERROR_ACCESS_DENIED.into();
                break;
            }
        }
        if all_ok {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            }
            return Ok(true);
        }
        if access_denied || target_uipi {
            match relay_tray_click_via_explorer_toolbar(&effective, kind) {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(err) => {
                    crate::logger::log_warn(format!(
                        "tray wake UIPI relay failed id={} err={err}",
                        effective.id
                    ));
                }
            }
        }
    }

    if (kind == TrayClickKind::LeftClick || !callback_verified)
        && try_invoke_tray_icon_uia(&effective, TrayClickKind::LeftClick)
    {
        return Ok(true);
    }

    if let Ok(true) = relay_tray_click_via_explorer_toolbar(&effective, kind) {
        return Ok(true);
    }

    Ok(false)
}
