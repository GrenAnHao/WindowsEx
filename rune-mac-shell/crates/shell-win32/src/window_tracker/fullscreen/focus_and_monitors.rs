//! Foreground single-window probes, popup menu detection, and per-monitor focus queries.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, IsZoomed, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
};
use windows::core::{PCWSTR, w};

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, read_window_class};
use super::super::events::current_process_id_cached;
use super::monitor_modes::{
    MonitorWindowMode, is_capture_overlay_excluded_from_ecology, query_visible_external_pid,
    query_window_frame_and_raw_rects, query_window_monitor_rects, read_process_exe_name,
};
use super::predicates::{
    is_bottom_aero_snap_rect, is_excluded_tool_or_transparent, is_menubar_workarea_established,
    is_screenshot_or_overlay_exe, is_true_fullscreen_window_on_monitor_for_class,
    is_wallpaper_engine_or_lively_exe,
};

/// Returns `true` if a Win32 native `#32768` popup context menu is currently visible on screen.
pub fn is_native_popup_menu_open() -> bool {
    unsafe {
        FindWindowW(w!("#32768"), PCWSTR::null()).is_ok_and(|hwnd| {
            !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool()
        })
    }
}

#[inline]
fn monitor_from_pt(x: i32, y: i32, flags: windows::Win32::Graphics::Gdi::MONITOR_FROM_FLAGS) -> isize {
    let hm = unsafe { MonitorFromPoint(POINT { x, y }, flags) };
    if hm.is_invalid() { 0 } else { hm.0 as isize }
}

/// Single-window read-only foreground mode probe (`0` `EnumWindows` calls!).
pub fn probe_foreground_window_mode(ignore_hwnds: &[isize]) -> Option<(isize, isize, MonitorWindowMode)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg.is_invalid()
        || fg_raw == 0
        || fg_raw == super::super::events::active_screenshot_overlay_hwnd_hint()
        || ignore_hwnds.contains(&fg_raw)
        || !unsafe { IsWindow(Some(fg)) }.as_bool()
    {
        return None;
    }
    let pid = query_visible_external_pid(fg, current_process_id_cached())?;
    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(&class_name) { return None; }
    let (style, ex_style) = (unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32, unsafe { GetWindowLongPtrW(fg, GWL_EXSTYLE) } as u32);
    if is_excluded_tool_or_transparent(ex_style) { return None; }
    let exe_name = read_process_exe_name(pid);
    if is_screenshot_or_overlay_exe(&exe_name) || is_wallpaper_engine_or_lively_exe(&exe_name) { return None; }
    let (hmon_id, mon_tuple, work_tuple) = query_window_monitor_rects(fg)?;
    let (vis_rc, raw_opt) = query_window_frame_and_raw_rects(fg)?;
    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    let exclusive_d3d = unsafe { SHQueryUserNotificationState() }.is_ok_and(|q| q == QUNS_RUNNING_D3D_FULL_SCREEN);
    let ext_tuple = (vis_rc.left, vis_rc.top, vis_rc.right, vis_rc.bottom);
    if is_capture_overlay_excluded_from_ecology(
        &class_name,
        &exe_name,
        style,
        ex_style,
        (ext_tuple, raw_opt, mon_tuple),
        exclusive_d3d,
    ) {
        return None;
    }
    crate::appbar::notify_observed_monitor_workarea(hmon_id, mon_tuple.1, work_tuple.1);
    let mode = if is_true_fullscreen_window_on_monitor_for_class(
        exclusive_d3d, &class_name, ext_tuple, raw_opt, mon_tuple, work_tuple,
        (work_tuple.1 - mon_tuple.1).max(28), is_zoomed, style, is_menubar_workarea_established(),
    ) {
        if exclusive_d3d { MonitorWindowMode::ExclusiveD3DFullscreen } else { MonitorWindowMode::BorderlessFullscreen }
    } else if (ex_style & WS_EX_NOACTIVATE.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
        return None;
    } else if is_zoomed || is_bottom_aero_snap_rect(ext_tuple, work_tuple) {
        MonitorWindowMode::Win11MaximizedOrBottomSnap
    } else {
        MonitorWindowMode::NormalFloating
    };
    Some((fg_raw, hmon_id, mode))
}

/// Returns `true` when a true fullscreen app occupies the primary monitor.
pub fn is_primary_monitor_fullscreen(ignore_hwnds: &[isize]) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hmon_primary = monitor_from_pt(0, 0, MONITOR_DEFAULTTOPRIMARY);
    hmon_primary != 0 && probe_foreground_window_mode(ignore_hwnds).is_some_and(|(_, hmon_fg, mode)| hmon_fg == hmon_primary && mode.is_fullscreen())
}

/// Pure per-monitor fullscreen predicate (`true` iff `hmonitor` appears in `fullscreen_monitors`).
#[inline]
pub fn is_monitor_fullscreen(hmonitor: isize, fullscreen_monitors: &[isize]) -> bool {
    hmonitor != 0 && fullscreen_monitors.contains(&hmonitor)
}

/// Determines which monitor currently owns active focus for multi-monitor MenuBar legibility.
pub fn query_active_focus_monitor(own_hwnds: &[isize], cursor_px: Option<(i32, i32)>) -> isize {
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return cursor_px.map_or(0, |(x, y)| monitor_from_pt(x, y, MONITOR_DEFAULTTONEAREST));
    }
    if own_hwnds.contains(&fg_raw) { return 0; }
    let mut pid = 0u32;
    unsafe { let _ = GetWindowThreadProcessId(fg, Some(&mut pid)); }
    if pid != 0 && pid == unsafe { GetCurrentProcessId() } { return 0; }
    if is_shell_desktop_or_taskbar_class(&read_window_class(fg)) {
        return cursor_px.map_or_else(|| monitor_from_pt(0, 0, MONITOR_DEFAULTTOPRIMARY), |(x, y)| monitor_from_pt(x, y, MONITOR_DEFAULTTONEAREST));
    }
    let hm = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hm.is_invalid() { 0 } else { hm.0 as isize }
}

/// Privacy-safe foreground window summary (never reads window title or clipboard).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundWindowDiag {
    pub hwnd: isize,
    pub hmonitor: isize,
    pub class_name: String,
    pub exe_name: String,
    pub is_zoomed: bool,
    pub frame_rect: (i32, i32, i32, i32),
}

/// Read-only privacy-safe foreground window snapshot for diagnostic dumps (`0` title queries).
pub fn query_foreground_window_diag() -> Option<ForegroundWindowDiag> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let fg = unsafe { GetForegroundWindow() };
    let hwnd = fg.0 as isize;
    if fg.is_invalid() || hwnd == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    let class_name = read_window_class(fg);
    let exe_name = if pid != 0 {
        read_process_exe_name(pid)
    } else {
        String::new()
    };
    let hmonitor = query_window_monitor_rects(fg).map_or(0, |(h, _, _)| h);
    let frame_rect = query_window_frame_and_raw_rects(fg)
        .map_or((0, 0, 0, 0), |(rc, _)| (rc.left, rc.top, rc.right, rc.bottom));
    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    Some(ForegroundWindowDiag {
        hwnd,
        hmonitor,
        class_name,
        exe_name,
        is_zoomed,
        frame_rect,
    })
}

/// Returns `true` when the active foreground window is maximized on the primary monitor.
pub fn is_foreground_maximized_on_primary(ignore_hwnds: &[isize]) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg.0.is_null() || ignore_hwnds.contains(&fg_raw) || !unsafe { IsWindow(Some(fg)) }.as_bool() { return false; }
    if query_visible_external_pid(fg, unsafe { GetCurrentProcessId() }).is_none() || !unsafe { IsZoomed(fg) }.as_bool() || is_shell_desktop_or_taskbar_class(&read_window_class(fg)) {
        return false;
    }
    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let hmon_fg = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    !hmon_primary.is_invalid() && hmon_fg == hmon_primary
}
