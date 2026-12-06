//! Foreground single-window probes, popup menu detection, and per-monitor fullscreen queries.

use std::mem::size_of;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{PCWSTR, w};

use super::super::enumerate::{
    is_shell_desktop_or_taskbar_class, read_dwm_cloaked, read_window_class,
};
use super::super::events::current_process_id_cached;
use super::monitor_modes::{
    MonitorWindowMode, query_monitor_window_modes, query_window_frame_and_raw_rects,
    read_process_exe_name,
};
use super::predicates::{
    is_bottom_aero_snap_rect, is_fullscreen_window_candidate, is_screenshot_or_overlay_exe,
    is_true_fullscreen_window_on_monitor, is_wallpaper_engine_or_lively_exe,
};

/// Returns `true` if a Win32 native `#32768` popup context menu is currently visible on screen.
pub fn is_native_popup_menu_open() -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(w!("#32768"), PCWSTR::null()) else {
            return false;
        };
        !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool()
    }
}

/// Single-window read-only foreground mode probe (`0` `EnumWindows` calls!) invoked by the main
/// loop on coalesced (`>= 120 ms` cooldown) `FOREGROUND_LOCATION_DIRTY` notifications so `F11`
/// fullscreen toggles and titlebar Maximize/Restore clicks on the active foreground window update
/// `MonitorWindowMode` without scanning any background windows.
pub fn probe_foreground_window_mode(
    ignore_hwnds: &[isize],
) -> Option<(isize, isize, MonitorWindowMode)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return None;
    }
    let fg_raw = fg.0 as isize;
    if fg_raw == 0 || ignore_hwnds.contains(&fg_raw) {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid == 0 || pid == current_process_id_cached() {
        return None;
    }
    if !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
        || read_dwm_cloaked(fg) != 0
    {
        return None;
    }
    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(&class_name)
        || class_name == "SHELLDLL_DefView"
        || class_name == "SysListView32"
    {
        return None;
    }
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(fg, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return None;
    }
    let exe_name = read_process_exe_name(pid);
    if is_screenshot_or_overlay_exe(&exe_name) || is_wallpaper_engine_or_lively_exe(&exe_name) {
        return None;
    }

    let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }

    let rects = query_window_frame_and_raw_rects(fg)?;
    let vis_rc = rects.frame;
    let raw_opt = rects.raw;

    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    let exclusive_d3d = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|quns| quns == QUNS_RUNNING_D3D_FULL_SCREEN);
    let ext_tuple = (vis_rc.left, vis_rc.top, vis_rc.right, vis_rc.bottom);
    let mon_tuple = (
        mi.rcMonitor.left,
        mi.rcMonitor.top,
        mi.rcMonitor.right,
        mi.rcMonitor.bottom,
    );
    let work_tuple = (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom);
    let menubar_px = (mi.rcWork.top - mi.rcMonitor.top).max(28);

    let mode = if is_true_fullscreen_window_on_monitor(
        exclusive_d3d,
        ext_tuple,
        raw_opt,
        mon_tuple,
        mi.rcWork.top,
        menubar_px,
        is_zoomed,
        style,
    ) {
        if exclusive_d3d {
            MonitorWindowMode::ExclusiveD3DFullscreen
        } else {
            MonitorWindowMode::BorderlessFullscreen
        }
    } else {
        let is_noactivate = (ex_style & WS_EX_NOACTIVATE.0) != 0;
        let is_appwindow = (ex_style & WS_EX_APPWINDOW.0) != 0;
        if is_noactivate && !is_appwindow {
            return None;
        }
        if is_zoomed || is_bottom_aero_snap_rect(ext_tuple, work_tuple) {
            MonitorWindowMode::Win11MaximizedOrBottomSnap
        } else {
            MonitorWindowMode::NormalFloating
        }
    };
    Some((fg_raw, hmon.0 as isize, mode))
}

/// Returns `true` when a true fullscreen app, borderless/D3D game, presentation, or F11 browser
/// / fullscreen video occupies the primary monitor.
pub fn is_primary_monitor_fullscreen(ignore_hwnds: &[isize]) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if hmon_primary.is_invalid() {
        return false;
    }
    let Some((_, hmon_fg, mode)) = probe_foreground_window_mode(ignore_hwnds) else {
        return false;
    };
    hmon_fg == (hmon_primary.0 as isize) && mode.is_fullscreen()
}

/// Snapshot of a visible, non-minimized, non-cloaked top-level window evaluated for independent
/// per-monitor fullscreen coverage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullscreenMonitorWindow<'a> {
    pub hwnd: isize,
    pub monitor_id: isize,
    pub class_name: &'a str,
    pub exe_name: &'a str,
    pub style: u32,
    pub ex_style: u32,
    pub window_rect: (i32, i32, i32, i32),
    pub monitor_rect: (i32, i32, i32, i32),
    pub is_own_process: bool,
}

/// Pure evaluator returning deduplicated, sorted `HMONITOR` IDs occupied by at least one genuine
/// fullscreen window (excluding `ignore_hwnds`, own-process windows, shell surfaces, tool windows,
/// screenshot overlays, and normal captioned/maximized windows).
pub fn evaluate_fullscreen_monitor_ids(
    windows: &[FullscreenMonitorWindow<'_>],
    ignore_hwnds: &[isize],
) -> Vec<isize> {
    let mut covered: Vec<isize> = Vec::new();
    for w in windows {
        if w.monitor_id == 0
            || w.is_own_process
            || ignore_hwnds.contains(&w.hwnd)
            || !is_fullscreen_window_candidate(
                w.class_name,
                w.exe_name,
                w.style,
                w.ex_style,
                w.window_rect,
                w.monitor_rect,
            )
        {
            continue;
        }
        if !covered.contains(&w.monitor_id) {
            covered.push(w.monitor_id);
        }
    }
    covered.sort_unstable();
    covered
}

/// Detects all monitors (`HMONITOR` IDs) currently covered by a true fullscreen window
/// (borderless game, F11 browser, presentation, or exclusive D3D fullscreen), independently per
/// monitor while excluding all own-process shell windows and ordinary maximized windows.
pub fn fullscreen_monitor_ids() -> Vec<isize> {
    fullscreen_monitor_ids_ignoring(&[])
}

/// Variant of [`fullscreen_monitor_ids`] that also ignores explicit caller-provided `ignore_hwnds`.
pub fn fullscreen_monitor_ids_ignoring(ignore_hwnds: &[isize]) -> Vec<isize> {
    query_monitor_window_modes(ignore_hwnds)
        .into_iter()
        .filter_map(|(hmon, mode)| mode.is_fullscreen().then_some(hmon))
        .collect()
}

/// Pure per-monitor fullscreen predicate (`true` iff `hmonitor` appears in `fullscreen_monitors`).
#[inline]
pub fn is_monitor_fullscreen(hmonitor: isize, fullscreen_monitors: &[isize]) -> bool {
    hmonitor != 0 && fullscreen_monitors.contains(&hmonitor)
}

/// Determines which monitor currently owns active focus for multi-monitor MenuBar legibility:
/// - If `GetForegroundWindow()` belongs to an external application window, returns its `HMONITOR`.
/// - If `GetForegroundWindow()` is our own shell surface (`own_hwnds`), returns `0` so the caller
///   preserves the current active focus monitor (or updates explicitly on MenuBar click).
/// - If `GetForegroundWindow()` is the desktop (`Progman`/`WorkerW`/`SHELLDLL_DefView`) or empty
///   and `cursor_px` is supplied, resolves `MonitorFromPoint(cursor_px)` so clicking the desktop
///   activates that monitor's MenuBar.
pub fn query_active_focus_monitor(own_hwnds: &[isize], cursor_px: Option<(i32, i32)>) -> isize {
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg_raw == 0 || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        if let Some((cx, cy)) = cursor_px {
            let hm = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
            return if hm.is_invalid() { 0 } else { hm.0 as isize };
        }
        return 0;
    }
    if own_hwnds.contains(&fg_raw) {
        return 0;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid != 0 && pid == unsafe { GetCurrentProcessId() } {
        return 0;
    }
    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(&class_name)
        || class_name == "SHELLDLL_DefView"
        || class_name == "SysListView32"
    {
        if let Some((cx, cy)) = cursor_px {
            let hm = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
            return if hm.is_invalid() { 0 } else { hm.0 as isize };
        }
        let hm = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        return if hm.is_invalid() { 0 } else { hm.0 as isize };
    }
    let hm = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hm.is_invalid() { 0 } else { hm.0 as isize }
}

/// Returns `true` when the active foreground window is a maximized (`IsZoomed`) window belonging
/// to another process on the primary monitor.
pub fn is_foreground_maximized_on_primary(ignore_hwnds: &[isize]) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)) }.as_bool() {
        return false;
    }
    let fg_raw = fg.0 as isize;
    if ignore_hwnds.contains(&fg_raw) {
        return false;
    }

    let mut fg_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
    }
    if fg_pid != 0 && fg_pid == unsafe { GetCurrentProcessId() } {
        return false;
    }

    if !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
        || !unsafe { IsZoomed(fg) }.as_bool()
    {
        return false;
    }
    if read_dwm_cloaked(fg) != 0 {
        return false;
    }

    let class_name = read_window_class(fg);
    if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
        return false;
    }

    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let hmon_fg = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    !hmon_primary.is_invalid() && hmon_fg == hmon_primary
}
