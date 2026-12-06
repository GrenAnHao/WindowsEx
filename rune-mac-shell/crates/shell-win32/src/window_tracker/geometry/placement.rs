//! Usable-desktop rectangle computation and menu-driven window placement onto it.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindow, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetWindowPos, ShowWindow,
};

use crate::{Result, ShellWin32Error};

// ---------------------------------------------------------------------------
// Usable Desktop Geometry (Fill / Tile / Center) & Resize Animator
// ---------------------------------------------------------------------------

/// Computes the dynamic, non-cached usable desktop rectangle for menu window placement actions
/// (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`).
///
/// - `top = monitor_rect.top + menubar_h_phys`
/// - `bottom = if dock_auto_hide { monitor_rect.bottom } else { monitor_rect.bottom - dock_resting_reserve_phys }`
/// - `left = monitor_rect.left`, `right = monitor_rect.right`
///
/// Note: System `SPI_SETWORKAREA` deliberately keeps `bottom == monitor_rect.bottom` so manual
/// window drags into the bottom Dock zone are never pushed up; only menu-driven placement uses
/// [`usable_desktop_rect`].
#[inline]
pub fn usable_desktop_rect(
    monitor_rect: RECT,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let top = (monitor_rect.top + menubar_h_phys.max(0)).min(monitor_rect.bottom.saturating_sub(1));
    let reserve = if dock_auto_hide {
        0
    } else {
        dock_resting_reserve_phys.max(0)
    };
    let bottom = (monitor_rect.bottom - reserve).max(top + 1);
    RECT {
        left: monitor_rect.left,
        top,
        right: monitor_rect.right.max(monitor_rect.left + 1),
        bottom,
    }
}

/// Computes menu-driven usable desktop bounds on `target_monitor` (`monitor_rect`):
/// - Top MenuBar height (`menubar_h_phys`) is deducted on ALL monitors.
/// - Bottom resting Dock reserve (`dock_resting_reserve_phys`) is deducted ONLY when
///   `target_monitor == active_dock_monitor && !dock_auto_hide`; all other monitors extend flush
///   to `monitor_rect.bottom`.
#[inline]
pub fn usable_desktop_rect_for_monitor(
    target_monitor: isize,
    monitor_rect: RECT,
    active_dock_monitor: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let suppress_dock_reserve = dock_auto_hide || target_monitor != active_dock_monitor;
    usable_desktop_rect(
        monitor_rect,
        menubar_h_phys,
        dock_resting_reserve_phys,
        suppress_dock_reserve,
    )
}

/// Queries live monitor bounds for `hwnd` (never cached) and computes
/// [`usable_desktop_rect_for_monitor`] respecting which monitor currently hosts the singleton Dock.
pub fn query_usable_desktop_rect_for_hwnd_on_active_dock(
    hwnd: isize,
    active_dock_monitor: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let hmon = if hwnd != 0 {
        unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    };
    let target_hmon = hmon.0 as isize;
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    usable_desktop_rect_for_monitor(
        target_hmon,
        mon_rc,
        active_dock_monitor,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    )
}

/// Queries live monitor bounds for `hwnd` (never cached) and computes [`usable_desktop_rect`].
pub fn query_usable_desktop_rect_for_hwnd(
    hwnd: isize,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    let hmon = if hwnd != 0 {
        unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    usable_desktop_rect(
        mon_rc,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    )
}

/// Queries live primary monitor bounds (never cached) and computes [`usable_desktop_rect`].
pub fn query_primary_usable_desktop_rect(
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> RECT {
    query_usable_desktop_rect_for_hwnd(0, menubar_h_phys, dock_resting_reserve_phys, dock_auto_hide)
}

/// Window placement presets evaluated against [`usable_desktop_rect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopWindowPlacement {
    Fill,
    LeftHalf,
    RightHalf,
    Center75Percent,
}

/// Computes target Win32 `SetWindowPos` outer bounds inside `usable_rect`, compensating for
/// DWM invisible frame border `frame_insets` `(left, top, right, bottom)`.
pub fn compute_usable_desktop_window_rect(
    usable_rect: RECT,
    placement: DesktopWindowPlacement,
    frame_insets: (i32, i32, i32, i32),
) -> RECT {
    let wl = usable_rect.left;
    let wt = usable_rect.top;
    let wr = usable_rect.right.max(wl + 1);
    let wb = usable_rect.bottom.max(wt + 1);
    let w = wr - wl;
    let h = wb - wt;

    let (vis_l, vis_t, vis_r, vis_b) = match placement {
        DesktopWindowPlacement::Fill => (wl, wt, wr, wb),
        DesktopWindowPlacement::LeftHalf => (wl, wt, wl + w / 2, wb),
        DesktopWindowPlacement::RightHalf => (wl + w / 2, wt, wr, wb),
        DesktopWindowPlacement::Center75Percent => {
            let target_w = ((w as f32) * 0.75).round() as i32;
            let target_h = ((h as f32) * 0.75).round() as i32;
            let l = wl + (w - target_w) / 2;
            let t = wt + (h - target_h) / 2;
            (l, t, l + target_w, t + target_h)
        }
    };

    let (il, it, ir, ib) = frame_insets;
    RECT {
        left: vis_l - il,
        top: vis_t - it,
        right: vis_r + ir,
        bottom: vis_b + ib,
    }
}


fn query_dwm_frame_insets_for_hwnd(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win_rc = RECT::default();
    let mut ext_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
        return (0, 0, 0, 0);
    }
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    if hr.is_err() {
        return (0, 0, 0, 0);
    }
    (
        (ext_rc.left - win_rc.left).max(0),
        (ext_rc.top - win_rc.top).max(0),
        (win_rc.right - ext_rc.right).max(0),
        (win_rc.bottom - ext_rc.bottom).max(0),
    )
}

/// Applies `placement` (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`) to `hwnd` using
/// live [`query_usable_desktop_rect_for_hwnd`] bounds (respecting Dock resting height when
/// `dock_auto_hide == false`, and full bottom when `dock_auto_hide == true`).
pub fn apply_window_placement_on_usable_desktop(
    hwnd_raw: isize,
    placement: DesktopWindowPlacement,
    menubar_h_phys: i32,
    dock_resting_reserve_phys: i32,
    dock_auto_hide: bool,
) -> Result<RECT> {
    if hwnd_raw == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd_raw:#x} is not a valid window"
        )));
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        // Minimized window: use single-command atomic restore (never fires SW_RESTORE + SC_RESTORE).
        let _ = crate::dock_click::restore_minimized_window_atomic(hwnd_raw);
    } else if unsafe { IsZoomed(hwnd) }.as_bool() {
        // Non-iconic maximized window: unmaximize once before positioning (no SC_RESTORE).
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let usable = query_usable_desktop_rect_for_hwnd(
        hwnd_raw,
        menubar_h_phys,
        dock_resting_reserve_phys,
        dock_auto_hide,
    );
    let insets = query_dwm_frame_insets_for_hwnd(hwnd);
    let target = compute_usable_desktop_window_rect(usable, placement, insets);
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            target.left,
            target.top,
            (target.right - target.left).max(1),
            (target.bottom - target.top).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetWindowPos(usable_desktop)", e))?;
    Ok(target)
}

