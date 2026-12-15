use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, IsWindowVisible, SPI_GETWORKAREA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::BOOL;

use super::super::tray_guard::{is_explorer_exe_hwnd, is_own_process_hwnd};
use super::registry::registry;

/// Maximum top work-area inset (px) that can correspond to a stale `rune-mac-shell` MenuBar
/// reservation (28 DIP up to 300% DPI = 84 px).
pub(super) const STALE_MENUBAR_TOP_INSET_MAX_PX: i32 = 84;

/// Pure sanitizer preventing stale MenuBar top reservations (e.g. after a crash or fast instance
/// handoff) from poisoning the captured pre-shell baseline `rcWork`.
pub fn sanitize_captured_monitor_workarea(
    mon_rc: RECT,
    mut work_rc: RECT,
    has_external_top_bar: bool,
) -> RECT {
    if work_rc.right <= work_rc.left || work_rc.bottom <= work_rc.top {
        return mon_rc;
    }
    let top_inset = work_rc.top.saturating_sub(mon_rc.top);
    if !has_external_top_bar && top_inset > 0 && top_inset <= STALE_MENUBAR_TOP_INSET_MAX_PX {
        work_rc.top = mon_rc.top;
    }
    work_rc
}

/// Returns `true` when any visible third-party (non-self, non-Explorer) top-level window spans at
/// least half of `mon_rc`'s width along the top inset strip `[mon_rc.top, top_band_bottom]`.
pub(super) fn has_external_top_docked_bar_on_monitor(mon_rc: RECT, top_band_bottom: i32) -> bool {
    if top_band_bottom <= mon_rc.top || mon_rc.right <= mon_rc.left {
        return false;
    }
    struct TopBarProbeCtx {
        mon_rc: RECT,
        top_band_bottom: i32,
        found: bool,
    }
    unsafe extern "system" fn enum_top_bar_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if hwnd.0.is_null() || lparam.0 == 0 {
            return BOOL(1);
        }
        let ctx = unsafe { &mut *(lparam.0 as *mut TopBarProbeCtx) };
        if ctx.found
            || is_own_process_hwnd(hwnd)
            || is_explorer_exe_hwnd(hwnd)
            || !unsafe { IsWindowVisible(hwnd).as_bool() }
        {
            return BOOL(1);
        }
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let overlap_w = rc.right.min(ctx.mon_rc.right) - rc.left.max(ctx.mon_rc.left);
        let mon_w = ctx.mon_rc.right - ctx.mon_rc.left;
        if overlap_w >= mon_w / 2
            && rc.top <= ctx.mon_rc.top + 4
            && rc.bottom >= ctx.top_band_bottom - 4
            && rc.bottom <= ctx.top_band_bottom + 8
        {
            ctx.found = true;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut ctx = TopBarProbeCtx {
        mon_rc,
        top_band_bottom,
        found: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_top_bar_proc),
            LPARAM(&mut ctx as *mut TopBarProbeCtx as isize),
        );
    }
    ctx.found
}

/// Queries the current live primary monitor work area via `SystemParametersInfoW(SPI_GETWORKAREA)`.
pub fn query_primary_workarea() -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut rc = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && rc.right > rc.left && rc.bottom > rc.top {
        Some(rc)
    } else {
        None
    }
}

/// Enumerates live `(hmonitor, rc_monitor, rc_work, is_primary)` across all physical displays.
pub fn query_all_monitor_workareas() -> Vec<(isize, RECT, RECT, bool)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    unsafe extern "system" fn enum_wa_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        if hmon.is_invalid() || lparam.0 == 0 {
            return BOOL(1);
        }
        let out = unsafe { &mut *(lparam.0 as *mut Vec<(isize, RECT, RECT, bool)>) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            let is_primary = (mi.dwFlags & 1) != 0;
            out.push((hmon.0 as isize, mi.rcMonitor, mi.rcWork, is_primary));
        }
        BOOL(1)
    }

    let mut out = Vec::with_capacity(4);
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_wa_proc),
            LPARAM(&mut out as *mut Vec<(isize, RECT, RECT, bool)> as isize),
        );
    }
    out
}

/// Queries live `rcWork` for a specific `hmonitor` (`MONITORINFO::rcWork`).
pub fn query_monitor_workarea(hmonitor: isize) -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if hmonitor == 0 {
        return None;
    }
    let hmon = HMONITOR(hmonitor as *mut c_void);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() }
        && mi.rcWork.right > mi.rcWork.left
        && mi.rcWork.bottom > mi.rcWork.top
    {
        Some(mi.rcWork)
    } else {
        None
    }
}

/// Captures the original primary monitor `SPI_GETWORKAREA` rectangle and all currently attached
/// monitor `rcWork` rectangles once before any shell taskbar hiding or WorkArea changes occur.
pub fn capture_original_workarea_once() -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let all_monitors = query_all_monitor_workareas();
    let sanitized_monitors: Vec<(isize, RECT, RECT, bool)> = all_monitors
        .into_iter()
        .map(|(hmon, mon_rc, work, is_primary)| {
            let top_inset = work.top.saturating_sub(mon_rc.top);
            let has_ext = top_inset > 0
                && top_inset <= STALE_MENUBAR_TOP_INSET_MAX_PX
                && has_external_top_docked_bar_on_monitor(mon_rc, work.top);
            let clean_work = sanitize_captured_monitor_workarea(mon_rc, work, has_ext);
            (hmon, mon_rc, clean_work, is_primary)
        })
        .collect();
    let live_primary = sanitized_monitors
        .iter()
        .find(|(_, _, _, is_primary)| *is_primary)
        .map(|(_, _, work, _)| *work)
        .or_else(query_primary_workarea);
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut primary_mon_changed = false;
    for (hmon, mon_rc, work, is_primary) in sanitized_monitors {
        if work.right > work.left && work.bottom > work.top {
            let mon_changed = reg.original_monitor_rects.get(&hmon).copied() != Some(mon_rc);
            if mon_changed {
                reg.original_monitor_rects.insert(hmon, mon_rc);
                reg.original_monitor_workareas.insert(hmon, work);
                if is_primary {
                    primary_mon_changed = true;
                }
            } else {
                reg.original_monitor_workareas.entry(hmon).or_insert(work);
                reg.original_monitor_rects.entry(hmon).or_insert(mon_rc);
            }
        }
    }
    if !primary_mon_changed
        && let Some(existing) = reg.original_workarea
    {
        return Some(existing);
    }
    if let Some(rc) = live_primary {
        reg.original_workarea = Some(rc);
        Some(rc)
    } else {
        reg.original_workarea
    }
}
