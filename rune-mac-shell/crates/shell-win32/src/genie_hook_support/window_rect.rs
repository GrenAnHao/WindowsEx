use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, GetWindowRect, IsWindow, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

/// Queries the restored screen-pixel bounds `(x_px, y_px, w_px, h_px, was_maximized)` for
/// a minimized/hidden window using `GetWindowPlacement` (`rcNormalPosition` + `WPF_RESTORETOMAXIMIZED`).
pub fn query_window_restore_rect(hwnd_raw: isize) -> Option<(i32, i32, i32, i32, bool)> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut wp) }.ok()?;
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    let work = mi.rcWork;
    let was_maximized = (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0;
    if was_maximized {
        let w = (work.right - work.left).max(120);
        let h = (work.bottom - work.top).max(90);
        return Some((work.left, work.top, w, h, true));
    }
    let r = wp.rcNormalPosition;
    let w = (r.right - r.left).max(120);
    let h = (r.bottom - r.top).max(90);
    let mon_w = (mi.rcMonitor.right - mi.rcMonitor.left).max(320);
    let mon_h = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(240);
    let ox = work.left - mi.rcMonitor.left;
    let oy = work.top - mi.rcMonitor.top;
    let x = (r.left + ox).clamp(work.left, (work.right - 120).max(work.left));
    let y = (r.top + oy).clamp(work.top, (work.bottom - 90).max(work.top));
    Some((x, y, w.min(mon_w), h.min(mon_h), false))
}

/// Raw `GetWindowPlacement` normal rect `(x, y, w, h)` in screen pixels (no clamping, no
/// maximize override): where Windows puts `hwnd` back in its normal state. `rcNormalPosition` is
/// in workspace coordinates, so it is shifted by the monitor's work-area offset
/// (`MonitorFromWindow` resolves an iconic window through its pre-minimize rect).
pub fn query_window_normal_rect_px(hwnd_raw: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut wp) }.ok()?;
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    let r = wp.rcNormalPosition;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let ox = mi.rcWork.left - mi.rcMonitor.left;
    let oy = mi.rcWork.top - mi.rcMonitor.top;
    Some((r.left + ox, r.top + oy, w, h))
}

/// [`query_window_normal_rect_px`] only while `hwnd` rests at its normal placement (window rect
/// equals it). `None` when maximized or snapped: their placement can change while the window
/// itself stays put, so a later delta against it would move the Genie sheet the wrong way.
pub fn query_resting_normal_rect_px(hwnd_raw: isize) -> Option<(i32, i32, i32, i32)> {
    let normal = query_window_normal_rect_px(hwnd_raw)?;
    let mut rc = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd_raw as *mut c_void), &mut rc) }.ok()?;
    (normal == (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)).then_some(normal)
}
