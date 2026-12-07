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
    IsWindow, PostThreadMessageW, SPI_SETWORKAREA, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WM_QUIT,
};
use windows::core::BOOL;

use super::super::guard::find_all_tray_hwnds;
use super::super::tray_guard::{
    TRAY_GUARD_THREAD_ID, WORKAREA_EPOCH, clear_tracked_tray_hwnds,
    find_explorer_primary_tray_hwnd, mark_autohide_settled,
};
use super::enforce::notify_explorer_workarea_nonblocking;
use super::registry::{
    HID_SHELL_WINDOWS, WorkAreaReentrancyGuard, registry, run_extra_emergency_restore_hooks,
};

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

/// Restores the saved pre-shell `rcWork` rectangles for **ALL** displays (primary AND every
/// secondary monitor) if modified, returning every restored `(hmonitor, original_rc_work)`.
///
/// Always updates kernel work areas with flags `0` under `PER_MONITOR_AWARE_V2` (NEVER synchronous
/// `SPIF_SENDCHANGE` and NEVER `HWND_BROADCAST` `SPI_SETWORKAREA`), notifying Explorer directly
/// via non-blocking `SendNotifyMessageW` on exit.
pub fn restore_all_original_workareas(_synchronous_broadcast: bool) -> Vec<(isize, RECT)> {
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

    let _reentrancy_guard = WorkAreaReentrancyGuard::try_enter();
    let mut restored = Vec::with_capacity(per_monitor.len() + 1);
    for (hmon, mut rect) in per_monitor {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            continue;
        }
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        restored.push((hmon, rect));
    }

    if let Some(mut orig_rect) = orig_opt
        && orig_rect.right > orig_rect.left
        && orig_rect.bottom > orig_rect.top
    {
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut orig_rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        if !restored.iter().any(|(_, r)| *r == orig_rect) {
            let primary_hmon =
                unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
            restored.push((primary_hmon.0 as isize, orig_rect));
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
    crate::appbar::emergency_clear_menubar_appbars();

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

    // 2. Restore original taskbar auto-hide/always-on-top state via ABM_SETSTATE.
    restore_original_tray_state();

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

    // 4. Restore original work areas for ALL monitors (primary + every secondary monitor).
    let _ = restore_all_original_workareas(false);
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
