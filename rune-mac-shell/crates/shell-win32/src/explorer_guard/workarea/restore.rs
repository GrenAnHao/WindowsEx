use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_REMOVE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, IsWindowVisible, PostThreadMessageW, SPI_SETWORKAREA, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetWindowPos, ShowWindow, ShowWindowAsync, SystemParametersInfoW, WM_QUIT,
};
use windows::core::BOOL;

use super::super::guard::find_all_tray_hwnds;
use super::super::tray_guard::{
    TRAY_GUARD_RUNNING, TRAY_GUARD_THREAD_ID, WORKAREA_EPOCH, clear_tracked_tray_hwnds,
    find_explorer_primary_tray_hwnd, mark_autohide_settled,
};
use super::enforce::{
    notify_explorer_workarea_nonblocking, refresh_maximized_windows,
    refresh_maximized_windows_on_monitor,
};
use super::geometry::{
    STALE_MENUBAR_TOP_INSET_MAX_PX, has_external_top_docked_bar_on_monitor,
    query_all_monitor_workareas, query_monitor_workarea, sanitize_captured_monitor_workarea,
};
use super::registry::{
    HID_SHELL_WINDOWS, WorkAreaReentrancyGuard, registry, run_extra_emergency_restore_hooks,
};

/// Bounded wait for `TaskbarKeepHiddenGuard` thread exit after posting `WM_QUIT` so restoration
/// `ShowWindow(SW_SHOW)` calls can never race an in-flight `hide_tray_window_async`.
pub(crate) fn wait_for_tray_guard_exit(timeout_ms: u64) -> bool {
    if !TRAY_GUARD_RUNNING.load(Ordering::Acquire) {
        return true;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    while TRAY_GUARD_RUNNING.load(Ordering::Acquire) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    true
}

/// Applies `SPI_SETWORKAREA` with read-back verification (up to 2 retries) for a single display.
fn apply_restore_workarea_verified(hmon: isize, mut rect: RECT) -> bool {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }
    for attempt in 0..=2u8 {
        let spi_ok = unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        if hmon == 0 {
            return spi_ok;
        }
        if let Some(readback) = query_monitor_workarea(hmon)
            && readback.top == rect.top
            && readback.bottom == rect.bottom
        {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    false
}

/// Captures `Shell_TrayWnd`'s original `ABM_GETSTATE` value (once) and switches the native
/// Windows taskbar to `ABS_AUTOHIDE` via `SHAppBarMessage(ABM_SETSTATE)` so `explorer.exe`
/// releases its fixed ~48 DIP bottom WorkArea reservation on primary & secondary monitors.
pub(in crate::explorer_guard) fn backup_and_enable_native_taskbar_autohide() {
    let Some(tray_hwnd) = find_explorer_primary_tray_hwnd() else {
        return;
    };

    let mut get_abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tray_hwnd,
        ..Default::default()
    };
    let original_state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut get_abd) };

    // Record the original state BEFORE mutating Explorer so panic / crash / Ctrl+C always restores it.
    {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if reg.original_tray_state.is_none() {
            reg.original_tray_state = Some(original_state);
        }
    }

    if (original_state & (ABS_AUTOHIDE as usize)) == 0 {
        {
            let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            reg.tray_state_modified = true;
        }
        let mut set_abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: tray_hwnd,
            lParam: LPARAM((original_state | (ABS_AUTOHIDE as usize)) as isize),
            ..Default::default()
        };
        unsafe {
            let _ = SHAppBarMessage(ABM_SETSTATE, &mut set_abd);
        }
    }
}

/// Restores `Shell_TrayWnd`'s original `SHAppBarMessage(ABM_SETSTATE)` value if modified.
/// Idempotent and safe to invoke from normal exit, `Drop`, panic hook, console Ctrl+C, or hotkey.
pub fn restore_original_tray_state() {
    let orig_opt = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.tray_state_modified {
            return;
        }
        reg.tray_state_modified = false;
        reg.original_tray_state.take()
    };

    let Some(original_state) = orig_opt else {
        return;
    };
    let Some(tray_hwnd) = find_explorer_primary_tray_hwnd() else {
        return;
    };

    let mut set_abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tray_hwnd,
        lParam: LPARAM(original_state as isize),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut set_abd);
    }
}

/// Clamps a saved `rcWork` candidate to a live monitor's `rcMonitor` bounds, falling back to
/// `mon_rc` when the saved rectangle no longer intersects `mon_rc` cleanly after a resolution/DPI
/// or display-origin change.
pub(crate) fn clamp_workarea_to_monitor(rect: RECT, mon_rc: RECT) -> RECT {
    if mon_rc.right <= mon_rc.left || mon_rc.bottom <= mon_rc.top {
        return rect;
    }
    let clamped = RECT {
        left: rect.left.clamp(mon_rc.left, mon_rc.right),
        top: rect.top.clamp(mon_rc.top, mon_rc.bottom),
        right: rect.right.clamp(mon_rc.left, mon_rc.right),
        bottom: rect.bottom.clamp(mon_rc.top, mon_rc.bottom),
    };
    if clamped.right > clamped.left && clamped.bottom > clamped.top {
        clamped
    } else {
        mon_rc
    }
}

/// Restores the saved pre-shell `rcWork` rectangles for **ALL** displays (primary AND every
/// secondary monitor) if modified, returning every restored `(hmonitor, original_rc_work)`.
///
/// Always updates kernel work areas with flags `0` under `PER_MONITOR_AWARE_V2` (NEVER synchronous
/// `SPIF_SENDCHANGE` and NEVER `HWND_BROADCAST` `SPI_SETWORKAREA`), notifying Explorer directly
/// via non-blocking `SendNotifyMessageW` on exit.
pub fn restore_all_original_workareas(_synchronous_broadcast: bool) -> Vec<(isize, RECT)> {
    crate::appbar::set_menubar_workarea_established(false);
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let (orig_opt, per_monitor) = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.workarea_modified {
            return Vec::new();
        }
        reg.workarea_modified = false;
        let cloned_per_mon: Vec<(isize, RECT)> = reg
            .original_monitor_workareas
            .iter()
            .map(|(&h, &r)| (h, r))
            .collect();
        (reg.original_workarea, cloned_per_mon)
    };

    let live_monitors = query_all_monitor_workareas();
    let _reentrancy_guard = WorkAreaReentrancyGuard::try_enter();
    let mut restored = Vec::with_capacity(per_monitor.len() + 1);
    for (hmon, rect) in per_monitor {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            continue;
        }
        let effective_rect = if let Some(&(_, mon_rc, _, _)) =
            live_monitors.iter().find(|(h, _, _, _)| *h == hmon)
        {
            clamp_workarea_to_monitor(rect, mon_rc)
        } else if !live_monitors.is_empty() && hmon != 0 {
            // Monitor was detached before exit; never push its stale coordinates to SPI_SETWORKAREA.
            continue;
        } else {
            rect
        };
        let _ = apply_restore_workarea_verified(hmon, effective_rect);
        restored.push((hmon, effective_rect));
    }

    if let Some(orig_rect) = orig_opt
        && orig_rect.right > orig_rect.left
        && orig_rect.bottom > orig_rect.top
    {
        let primary_hmon =
            unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let primary_raw = primary_hmon.0 as isize;
        let effective_primary = if let Some(&(_, mon_rc, _, _)) = live_monitors
            .iter()
            .find(|(h, _, _, is_primary)| *h == primary_raw || *is_primary)
        {
            clamp_workarea_to_monitor(orig_rect, mon_rc)
        } else {
            orig_rect
        };
        let _ = apply_restore_workarea_verified(primary_raw, effective_primary);
        if !restored.iter().any(|(_, r)| *r == effective_primary) {
            restored.push((primary_raw, effective_primary));
        }
    }

    if !restored.is_empty() {
        WORKAREA_EPOCH.fetch_add(1, Ordering::AcqRel);
        notify_explorer_workarea_nonblocking();
    }

    restored
}

/// Restores the saved pre-shell primary & secondary monitor `SPI_GETWORKAREA` rectangles if modified.
///
/// Always updates kernel work areas with flags `0` (NEVER synchronous `SPIF_SENDCHANGE`) so a hung
/// third-party top-level window can never stall clean exit or `emergency_restore_all` for 5,000 ms.
/// When `synchronous_broadcast` is `false` (panic / Ctrl+C / emergency paths), sends a non-blocking
/// `SendNotifyMessageW(HWND_BROADCAST, ...)`; when `true`, notifies Explorer immediately via
/// `SendNotifyMessageW` and dispatches the bounded 80 ms `SendMessageTimeoutW(HWND_BROADCAST, ...)`
/// asynchronously on the background worker thread.
pub fn restore_original_workarea(synchronous_broadcast: bool) -> Option<RECT> {
    crate::appbar::set_menubar_workarea_established(false);
    let orig_primary = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.workarea_modified {
            return None;
        }
        reg.original_workarea
    };
    let restored = restore_all_original_workareas(synchronous_broadcast);
    if orig_primary.is_some() {
        orig_primary
    } else {
        restored.first().map(|(_, r)| *r)
    }
}

/// Idempotently restores the Windows desktop & taskbar in exact lossless order:
/// 1. Unregisters every tracked AppBar across all monitors (`SHAppBarMessage(ABM_REMOVE)`),
/// 2. Restores `Shell_TrayWnd`'s original `SHAppBarMessage(ABM_SETSTATE)`,
/// 3. Shows every hidden Explorer/desktop HWND (`ShowWindow(..., SW_SHOW)`),
/// 4. Restores **every** monitor's original `rcWork` (`SPI_SETWORKAREA`).
///
/// Safe to invoke from any thread, panic hook, console control handler, hotkey
/// handler, or `Drop` implementation.
pub fn emergency_restore_all() {
    crate::appbar::emergency_clear_menubar_workareas();

    // Restore Windows minimize animation (`SPI_SETANIMATION`) and any cloaked (`LWA_ALPHA = 1`)
    // windows before releasing overlays.
    crate::genie_hook::restore_system_minimize_animation();
    crate::genie_guards::emergency_restore_min_animate();
    crate::genie_guards::emergency_restore_all_layered_cloaks();

    // Run extra registered restoration hooks (e.g. WPN native toast suppression restoration).
    run_extra_emergency_restore_hooks();

    // Signal any attached read-only `tray_tap.dll` Watchdog inside `explorer.exe` to detach and
    // unload cleanly BEFORE restoring taskbar visibility / AppBar state.
    crate::tray::emergency_stop_tray_tap();

    // Destroy any active `Shell_TrayWnd` proxy FIRST so Explorer is the sole `Shell_TrayWnd`
    // before restoring taskbar state and visibility.
    let had_tray_proxy = crate::tray::has_active_tray_proxy();
    crate::tray::emergency_destroy_tray_proxy();

    // Disarm the event-driven keep-hidden hook FIRST so restoration never races re-hiding.
    let was_hidden = HID_SHELL_WINDOWS.swap(false, Ordering::AcqRel);
    mark_autohide_settled(true);
    let tray_guard_tid = TRAY_GUARD_THREAD_ID.swap(0, Ordering::AcqRel);
    if tray_guard_tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tray_guard_tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    // Wait for `TaskbarKeepHiddenGuard` thread exit BEFORE calling `SW_SHOW` so an in-flight
    // `hide_tray_window_async` can never re-hide `Shell_SecondaryTrayWnd` after restoration.
    let _ = wait_for_tray_guard_exit(250);
    clear_tracked_tray_hwnds();

    let (hidden, appbars) = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        (
            std::mem::take(&mut reg.hidden_hwnds),
            std::mem::take(&mut reg.registered_appbars),
        )
    };

    // 1. Remove our top MenuBar AppBar FIRST so Explorer can reclaim its layout cleanly.
    for raw in appbars {
        remove_single_appbar(raw);
    }

    // 2. Restore original taskbar auto-hide/always-on-top state via ABM_SETSTATE and clear
    //    any persistent transparent cloaks BEFORE showing taskbars.
    restore_original_tray_state();
    super::super::tray_cloak::drain_all_cloaked_tray_baselines_and_restore();

    // 3. Show hidden Explorer taskbar and desktop icon windows.
    for raw in hidden {
        restore_single_hwnd(raw);
    }
    let _ = crate::dock_click::restore_all_app_hidden_windows();

    // Defensive sweep: if ExplorerGuard previously hid taskbars, ensure primary &
    // secondary tray windows are visible even if a crash occurred mid-engage.
    if was_hidden {
        for raw in find_all_tray_hwnds() {
            restore_single_hwnd(raw);
        }
    }

    // Hand the tray back: every application registered its icon with OUR (now destroyed)
    // `Shell_TrayWnd` proxy, so Explorer's native tray is empty until they re-register. One
    // non-blocking `TaskbarCreated` broadcast makes them do so immediately.
    if had_tray_proxy {
        crate::tray::broadcast_taskbar_created();
    }

    // 4. Restore original work areas for ALL monitors (primary + every secondary monitor) and
    // refresh maximized windows on each restored monitor so no top MenuBar gap lingers.
    let restored_workareas = restore_all_original_workareas(false);
    for (hmon, orig_work) in restored_workareas {
        if hmon != 0 {
            let _ = refresh_maximized_windows_on_monitor(hmon, orig_work);
        } else {
            let _ = refresh_maximized_windows(orig_work);
        }
    }
}

/// Summary returned by [`restore_desktop_environment_now`] (`shell-app --restore`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesktopRestoreReport {
    pub shown_tray_hwnds: usize,
    pub restored_monitors: usize,
    pub refreshed_windows: usize,
}

/// Standalone, idempotent desktop recovery (`shell-app --restore`): never terminates
/// `explorer.exe`; shows every hidden `Shell_TrayWnd` / `Shell_SecondaryTrayWnd`, clears any
/// orphaned MenuBar top work-area inset across all displays back to `rcMonitor.top`, notifies
/// Explorer non-blockingly, and refreshes maximized windows on repaired monitors.
pub fn restore_desktop_environment_now() -> DesktopRestoreReport {
    crate::appbar::set_menubar_workarea_established(false);
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut report = DesktopRestoreReport::default();

    super::super::tray_cloak::drain_all_cloaked_tray_baselines_and_restore();
    for raw in find_all_tray_hwnds() {
        let hwnd = HWND(raw as *mut c_void);
        let was_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let was_cloaked_orphan = super::super::tray_cloak::repair_orphaned_tray_cloak(hwnd);
        restore_single_hwnd(raw);
        if !was_visible || was_cloaked_orphan {
            report.shown_tray_hwnds += 1;
        }
    }

    let _reentrancy_guard = WorkAreaReentrancyGuard::try_enter();
    let mut repaired: Vec<(isize, RECT)> = Vec::new();
    for (hmon, mon_rc, work_rc, _) in query_all_monitor_workareas() {
        let top_inset = work_rc.top.saturating_sub(mon_rc.top);
        if top_inset <= 0 || top_inset > STALE_MENUBAR_TOP_INSET_MAX_PX {
            continue;
        }
        let has_ext = has_external_top_docked_bar_on_monitor(mon_rc, work_rc.top);
        let clean = sanitize_captured_monitor_workarea(mon_rc, work_rc, has_ext);
        if clean != work_rc && apply_restore_workarea_verified(hmon, clean) {
            report.restored_monitors += 1;
            repaired.push((hmon, clean));
        }
    }

    if report.shown_tray_hwnds > 0 || report.restored_monitors > 0 {
        WORKAREA_EPOCH.fetch_add(1, Ordering::AcqRel);
        notify_explorer_workarea_nonblocking();
    }
    for (hmon, clean) in repaired {
        report.refreshed_windows += refresh_maximized_windows_on_monitor(hmon, clean);
    }
    report
}

pub(in crate::explorer_guard) fn restore_single_hwnd(raw: isize) {
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }
    }
}

pub(in crate::explorer_guard) fn remove_single_appbar(raw: isize) {
    if raw == 0 {
        return;
    }
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: HWND(raw as *mut c_void),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

pub(in crate::explorer_guard) unsafe extern "system" fn console_ctrl_handler(
    ctrl_type: u32,
) -> BOOL {
    match ctrl_type {
        CTRL_C_EVENT
        | CTRL_BREAK_EVENT
        | CTRL_CLOSE_EVENT
        | CTRL_LOGOFF_EVENT
        | CTRL_SHUTDOWN_EVENT => {
            emergency_restore_all();
        }
        _ => {}
    }
    // Return FALSE so default termination still proceeds after we have restored Explorer.
    BOOL(0)
}
