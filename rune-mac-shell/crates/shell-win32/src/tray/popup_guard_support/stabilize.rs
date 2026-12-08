use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    PostMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageTimeoutW, SetWindowPos, WM_CANCELMODE, WM_NULL, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
};

use crate::tray_popup_detector::compute_tray_popup_anchor_origin;
use crate::window_tracker::ScreenRectPx;

use super::super::click::activate_custom_tray_popup;
use super::super::enumerate::read_hwnd_class;
use super::super::types::TrayIconEntry;
use super::discovery::{
    monitor_handle_for_point, monitor_handle_for_rect, query_monitor_bounds_for_rect,
    query_monitor_work_area_for_rect,
};
use super::foreground::is_tray_menu_hwnd_app_managed;
use super::{
    ACTIVE_TRAY_POPUP_GUARD_GEN, ACTIVE_TRAY_POPUP_GUARD_IS_HOVER, ACTIVE_TRAY_POPUP_GUARD_TID,
    cancel_active_tray_popup_guard_with_kind, collect_tray_entry_tree_pids,
    enumerate_live_tray_popups_filtered, query_monitor_bounds_near, record_transient_tray_popups,
    set_window_pos_topmost_with_foreground_rights,
};

/// Computes the clamped `(x, y)` top-left position for a third-party tray popup/menu window so it
/// never overlaps the top `MenuBar` strip (`[menubar_rect.top, menubar_rect.bottom)`), never spawns
/// offscreen above `monitor.top` (`y < 0` when apps assume a bottom taskbar and subtract popup
/// height from `rc.top == 0`), and stays inside `monitor` bounds.
pub fn compute_clamped_tray_popup_origin(
    popup_rect: ScreenRectPx,
    menubar_rect: ScreenRectPx,
    monitor: RECT,
) -> Option<(i32, i32)> {
    if popup_rect.is_empty() || menubar_rect.is_empty() {
        return None;
    }
    let w = (popup_rect.right - popup_rect.left).max(1);
    let h = (popup_rect.bottom - popup_rect.top).max(1);
    let min_x = monitor.left + 4;
    let max_x = (monitor.right - 4 - w).max(min_x);
    let mut next_x = popup_rect.left.clamp(min_x, max_x);
    let mut next_y = popup_rect.top;

    let horizontally_on_menubar_monitor =
        popup_rect.right > menubar_rect.left && popup_rect.left < menubar_rect.right;
    let min_y = if horizontally_on_menubar_monitor && menubar_rect.top <= monitor.top + 12 {
        menubar_rect.bottom
    } else {
        monitor.top + 4
    };

    // Push any popup whose top edge lands inside the MenuBar OR offscreen above `min_y`
    // (including `y < 0` bottom-taskbar flyout formulas) cleanly flush with `min_y`.
    if next_y < min_y {
        next_y = min_y;
    }

    let max_y = (monitor.bottom - 4 - h).max(min_y);
    if next_y > max_y {
        next_y = max_y;
    }
    next_x = next_x.clamp(min_x, max_x);

    if next_x != popup_rect.left || next_y != popup_rect.top {
        Some((next_x, next_y))
    } else {
        None
    }
}

fn compute_click_or_hover_reposition(
    popup: &super::LiveTrayPopupWindow,
    bar_rc: ScreenRectPx,
    icon_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
) -> Option<(i32, i32)> {
    if !include_any_win32_menu {
        let mon = query_monitor_bounds_near((
            (popup.rect.left + popup.rect.right) / 2,
            (popup.rect.top + popup.rect.bottom) / 2,
        ));
        return compute_clamped_tray_popup_origin(popup.rect, bar_rc, mon);
    }
    if is_tray_menu_hwnd_app_managed(popup.hwnd) {
        return None;
    }
    let popup_hmon = monitor_handle_for_point((
        (popup.rect.left + popup.rect.right) / 2,
        (popup.rect.top + popup.rect.bottom) / 2,
    ));
    let bar_hmon = monitor_handle_for_rect(bar_rc);
    let off_clicked_monitor = popup_hmon != 0 && bar_hmon != 0 && popup_hmon != bar_hmon;
    if let Some(icon_rc) = icon_rect_px.filter(|r| !r.is_empty()) {
        if off_clicked_monitor || popup.rect.top < bar_rc.bottom {
            let work = query_monitor_work_area_for_rect(bar_rc);
            let work_rect = ScreenRectPx::new(work.left, work.top, work.right, work.bottom);
            let next = compute_tray_popup_anchor_origin(popup.rect, icon_rc, bar_rc, work_rect);
            return (next.0 != popup.rect.left || next.1 != popup.rect.top).then_some(next);
        }
        return None;
    }
    let mon = if off_clicked_monitor {
        query_monitor_bounds_for_rect(bar_rc)
    } else {
        query_monitor_bounds_near((
            (popup.rect.left + popup.rect.right) / 2,
            (popup.rect.top + popup.rect.bottom) / 2,
        ))
    };
    compute_clamped_tray_popup_origin(popup.rect, bar_rc, mon)
}

pub(in crate::tray) fn stabilize_tray_popups_with_icon(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
    excluded_hwnds: Option<&HashSet<isize>>,
) -> Vec<isize> {
    if tree_pids.is_empty() && !include_any_win32_menu {
        return Vec::new();
    }
    let popups = enumerate_live_tray_popups_filtered(
        tree_pids,
        include_any_win32_menu,
        excluded_hwnds,
    );
    // Iterate bottom-to-top (`rev()`) because `EnumWindows` yields windows top-to-bottom: when
    // promoting multiple non-topmost popups (e.g. a parent menu and its cascading submenu) to
    // `HWND_TOPMOST` on first discovery, bottom-to-top promotion keeps child submenus strictly on
    // top of parent menus!
    let hwnds: Vec<isize> = popups.iter().map(|p| p.hwnd).collect();
    for p in popups.iter().rev() {
        let h = HWND(p.hwnd as *mut c_void);
        let needs_topmost = (p.ex_style & WS_EX_TOPMOST.0) == 0 && !p.is_app_window;
        if let Some(bar_rc) = menubar_rect_px {
            if let Some((nx, ny)) =
                compute_click_or_hover_reposition(p, bar_rc, icon_rect_px, include_any_win32_menu)
            {
                unsafe {
                    if needs_topmost {
                        let _ = set_window_pos_topmost_with_foreground_rights(
                            h,
                            nx,
                            ny,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    } else {
                        // Preserve relative Z-order among already-`WS_EX_TOPMOST` cascading
                        // `#32768` submenus while clamping coordinates below the MenuBar.
                        let _ = SetWindowPos(
                            h,
                            None,
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            } else if needs_topmost {
                // Only promote to `HWND_TOPMOST` once when `WS_EX_TOPMOST` is absent; calling
                // `SetWindowPos(HWND_TOPMOST)` unconditionally on already-topmost popups emits
                // `EVENT_OBJECT_LOCATIONCHANGE` in a tight loop and buries child submenus.
                let _ = set_window_pos_topmost_with_foreground_rights(
                    h,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        // Never activate a native `#32768` menu (foregrounding the menu window itself deactivates
        // its owner and ends `TrackPopupMenu` instantly) nor an app main window. Custom popups
        // (Qt / Electron / CEF menus & flyouts) are activated so they receive deactivation and
        // close themselves when the user clicks elsewhere.
        if activate_popup
            && !p.is_win32_menu
            && !p.is_app_window
            && (p.ex_style & WS_EX_NOACTIVATE.0) == 0
        {
            activate_custom_tray_popup(h, p.pid);
        }
    }
    if !hwnds.is_empty() {
        record_transient_tray_popups(&hwnds);
    }
    hwnds
}

pub(in crate::tray) fn stabilize_tray_popups_with_pids(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
    excluded_hwnds: Option<&HashSet<isize>>,
) -> Vec<isize> {
    stabilize_tray_popups_with_icon(
        tree_pids,
        menubar_rect_px,
        None,
        include_any_win32_menu,
        activate_popup,
        excluded_hwnds,
    )
}

/// Variant of [`stabilize_tray_app_popups`] that skips `excluded_hwnds` (pre-existing visible app
/// windows captured via [`super::snapshot_tray_app_visible_hwnds`] before hover/click).
pub fn stabilize_tray_app_popups_excluding(
    item: &TrayIconEntry,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
    excluded_hwnds: &HashSet<isize>,
) -> Vec<isize> {
    let tree_pids = collect_tray_entry_tree_pids(item);
    stabilize_tray_popups_with_pids(
        &tree_pids,
        menubar_rect_px,
        include_any_win32_menu,
        activate_popup,
        Some(excluded_hwnds),
    )
}

/// Inspects live popup/menu/flyout windows belonging to `item`'s process tree, repositions any
/// popup overlapping `menubar_rect_px` cleanly flush below `menubar_rect_px.bottom`, optionally
/// promotes/activates context-menu popups, and returns the live popup `HWND`s discovered.
pub fn stabilize_tray_app_popups(
    item: &TrayIconEntry,
    menubar_rect_px: Option<ScreenRectPx>,
    include_any_win32_menu: bool,
    activate_popup: bool,
) -> Vec<isize> {
    let tree_pids = collect_tray_entry_tree_pids(item);
    stabilize_tray_popups_with_pids(
        &tree_pids,
        menubar_rect_px,
        include_any_win32_menu,
        activate_popup,
        None,
    )
}

pub(in crate::tray) fn force_dismiss_lingering_tray_popups(
    owner_hwnd: isize,
    tree_pids: &HashSet<u32>,
    tracked_popups: &[isize],
    baseline_visible: &HashSet<isize>,
    session_gen: u64,
) {
    if ACTIVE_TRAY_POPUP_GUARD_GEN.load(Ordering::Acquire) != session_gen {
        return;
    }
    let current = enumerate_live_tray_popups_filtered(tree_pids, true, Some(baseline_visible));
    let mut targets: Vec<(isize, bool)> = current
        .iter()
        .map(|p| (p.hwnd, p.is_win32_menu))
        .collect();
    for &raw in tracked_popups {
        if raw != 0
            && !baseline_visible.contains(&raw)
            && !targets.iter().any(|&(h, _)| h == raw)
        {
            let h = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool() {
                let is_menu = read_hwnd_class(h) == "#32768";
                targets.push((raw, is_menu));
            }
        }
    }
    if targets.is_empty() {
        return;
    }

    // Explorer-faithful, NON-destructive dismissal:
    // - Native `#32768` menus: ask the menu's owning GUI thread to leave its modal menu loop with
    //   `WM_CANCELMODE` (exactly what the system does when the owner loses activation).
    // - Custom popups / hover flyouts own their lifetime (`NIN_POPUPCLOSE`, deactivation, their own
    //   cursor timers). We never fake `WM_ACTIVATE(WA_INACTIVE)` / `WM_KILLFOCUS` / `Esc`, never
    //   `WM_CLOSE` and never `SW_HIDE` them: those fake messages desynchronised focus state in apps
    //   whose main window was mistaken for a popup (perceived as a frozen app) and permanently
    //   destroyed reusable singleton flyouts.
    let mut cancelled_owner_threads: HashSet<u32> = HashSet::new();
    for &(raw, is_menu) in &targets {
        if !is_menu {
            continue;
        }
        let h = HWND(raw as *mut c_void);
        let tid = unsafe { GetWindowThreadProcessId(h, None) };
        if tid != 0 && cancelled_owner_threads.insert(tid) {
            let mut gti = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(tid, &mut gti) }.is_ok() {
                for menu_owner in [gti.hwndMenuOwner, gti.hwndActive] {
                    if !menu_owner.0.is_null() && unsafe { IsWindow(Some(menu_owner)) }.as_bool() {
                        unsafe {
                            let _ = SendMessageTimeoutW(
                                menu_owner,
                                WM_CANCELMODE,
                                WPARAM(0),
                                LPARAM(0),
                                SMTO_ABORTIFHUNG,
                                40,
                                None,
                            );
                            let _ = PostMessageW(Some(menu_owner), WM_NULL, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            }
        }
        unsafe {
            let _ = SendMessageTimeoutW(
                h,
                WM_CANCELMODE,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                None,
            );
        }
    }

    if !cancelled_owner_threads.is_empty() && owner_hwnd != 0 {
        let oh = HWND(owner_hwnd as *mut c_void);
        let owner_tid = unsafe { GetWindowThreadProcessId(oh, None) };
        if owner_tid != 0
            && !cancelled_owner_threads.contains(&owner_tid)
            && unsafe { IsWindow(Some(oh)) }.as_bool()
        {
            unsafe {
                let _ = SendMessageTimeoutW(
                    oh,
                    WM_CANCELMODE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    40,
                    None,
                );
                let _ = PostMessageW(Some(oh), WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Dismisses any lingering transient custom hover flyout belonging to `item` (excluding
/// `baseline_visible` windows) once the pointer has left both the tray icon and the flyout,
/// without ever cancelling an active click-triggered context-menu session guard.
pub fn dismiss_lingering_hover_popups_excluding(
    item: &TrayIconEntry,
    baseline_visible: &HashSet<isize>,
) {
    if ACTIVE_TRAY_POPUP_GUARD_TID.load(Ordering::Acquire) != 0
        && !ACTIVE_TRAY_POPUP_GUARD_IS_HOVER.load(Ordering::Acquire)
    {
        return;
    }
    let tree_pids = collect_tray_entry_tree_pids(item);
    if tree_pids.is_empty() {
        return;
    }
    let current = enumerate_live_tray_popups_filtered(&tree_pids, false, Some(baseline_visible));
    if current.is_empty() {
        return;
    }
    let session_gen = cancel_active_tray_popup_guard_with_kind(true);
    let tracked: Vec<isize> = current.iter().map(|p| p.hwnd).collect();
    force_dismiss_lingering_tray_popups(
        item.hwnd,
        &tree_pids,
        &tracked,
        baseline_visible,
        session_gen,
    );
}
