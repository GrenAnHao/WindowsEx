//! Active fullscreen screenshot/region-capture overlay detection across all connected monitors.

use std::collections::HashSet;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowRect, IsWindow,
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, read_window_class};
use super::monitor_modes::{
    has_shelldll_defview_child, is_window_behind_desktop_or_wallpaper, query_visible_external_pid, read_process_exe_name,
};
use super::predicates::{
    exe_filename_lower, is_capture_tool_exe, is_wallpaper_engine_or_lively_exe,
    rect_covers_monitor_with_tolerance,
};

const SCREENSHOT_CLASS_PATTERNS: [&str; 15] = [
    "snapshotwnd", "screenshotwnd", "screencapture", "snipping", "wxscreenshot", "qqscreenshot",
    "pixpin", "snipaste", "screenrecord", "regioncapture", "captureoverlay", "capturewnd",
    "recordingoverlay", "evcapture", "bandicam",
];

const NON_SCREENSHOT_SYSTEM_SHELL_EXES: [&str; 10] = [
    "explorer.exe",
    "dwm.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "textinputhost.exe",
    "lockapp.exe",
    "widgets.exe",
    "applicationframehost.exe",
];

/// Returns `true` when `exe_name` is a built-in Windows shell/compositor host that renders
/// Aero Snap glass previews, Task View, or XAML chrome rather than a user screenshot tool.
#[inline]
pub fn is_non_screenshot_system_shell_exe(exe_name: &str) -> bool {
    NON_SCREENSHOT_SYSTEM_SHELL_EXES.contains(&exe_filename_lower(exe_name).as_str())
}

#[inline]
fn is_excluded_shell_or_non_screenshot_exe(class_name: &str, exe_name: &str) -> bool {
    is_shell_desktop_or_taskbar_class(class_name)
        || (is_non_screenshot_system_shell_exe(exe_name) && !is_screenshot_overlay_class(class_name))
        || is_wallpaper_engine_or_lively_exe(exe_name)
}

/// Top-to-bottom Z-order candidate inspected by [`detect_active_screenshot_overlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotOverlayProbe<'a> {
    pub hwnd: isize, pub is_visible: bool, pub is_iconic: bool, pub is_own_process: bool, pub cloaked: u32,
    pub class_name: &'a str, pub exe_name: &'a str, pub style: u32, pub ex_style: u32,
    pub window_rect: (i32, i32, i32, i32), pub is_behind_desktop_or_wallpaper: bool,
}

/// Aggregated result of active fullscreen screenshot overlay detection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScreenshotOverlayState {
    pub active: bool, pub primary_hwnd: isize, pub is_topmost: bool, pub covered_monitors: Vec<isize>,
}

/// Returns `true` when `class_name` matches a known screenshot/region-capture overlay class.
#[inline]
pub fn is_screenshot_overlay_class(class_name: &str) -> bool {
    let lower = class_name.trim().to_ascii_lowercase();
    !lower.is_empty() && SCREENSHOT_CLASS_PATTERNS.iter().any(|pat| lower.contains(pat))
}

/// Unified predicate deciding whether an external window covering one or more displays is a
/// screenshot / screen-recording selection or capture overlay (never a normal fullscreen app).
#[inline]
pub fn is_fullscreen_capture_overlay_candidate(
    class_name: &str,
    exe_name: &str,
    style: u32,
    ex_style: u32,
    covers_monitor: bool,
    covers_multiple_monitors: bool,
) -> bool {
    if !covers_monitor
        || (ex_style & WS_EX_TRANSPARENT.0) != 0
        || is_excluded_shell_or_non_screenshot_exe(class_name, exe_name)
    {
        return false;
    }
    if is_capture_tool_exe(exe_name) || is_screenshot_overlay_class(class_name) {
        return true;
    }
    let borderless = (style & WS_CAPTION.0) == 0;
    if covers_multiple_monitors && borderless {
        return true;
    }
    if (ex_style & WS_EX_TOPMOST.0) != 0 {
        let is_tool = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let has_appwindow = (ex_style & WS_EX_APPWINDOW.0) != 0;
        let is_layered = (ex_style & WS_EX_LAYERED.0) != 0;
        return is_tool || (borderless && (!has_appwindow || is_layered));
    }
    false
}

pub type MonitorRectEntry = (isize, (i32, i32, i32, i32));
type ScreenshotEnumCandidate = (isize, u32, u32, (i32, i32, i32, i32), String, String, bool);

/// Pure, unit-testable detector evaluating whether an external window forms a screenshot overlay.
pub fn detect_active_screenshot_overlay(
    windows: &[ScreenshotOverlayProbe<'_>], monitor_rects: &[MonitorRectEntry], ignore_hwnds: &[isize],
) -> ScreenshotOverlayState {
    if monitor_rects.is_empty() { return ScreenshotOverlayState::default(); }
    let (mut state, mut seen_monitors) = (ScreenshotOverlayState::default(), HashSet::new());
    for w in windows {
        if !w.is_visible || w.is_iconic || w.cloaked != 0 || w.is_own_process || ignore_hwnds.contains(&w.hwnd)
            || w.is_behind_desktop_or_wallpaper
        {
            continue;
        }
        let matching_mons: Vec<isize> = monitor_rects.iter()
            .filter_map(|&(hmon, mon_rc)| rect_covers_monitor_with_tolerance(w.window_rect, mon_rc, 2).then_some(hmon))
            .collect();
        if !is_fullscreen_capture_overlay_candidate(
            w.class_name,
            w.exe_name,
            w.style,
            w.ex_style,
            !matching_mons.is_empty(),
            matching_mons.len() >= 2,
        ) {
            continue;
        }
        let topmost = (w.ex_style & WS_EX_TOPMOST.0) != 0;
        if !state.active || (state.is_topmost && !topmost) {
            state.active = true;
            state.primary_hwnd = w.hwnd;
            state.is_topmost = topmost;
        }
        for hmon in matching_mons {
            if seen_monitors.insert(hmon) { state.covered_monitors.push(hmon); }
        }
    }
    state
}

fn all_monitor_rect_entries() -> Vec<MonitorRectEntry> {
    crate::dpi::enumerate_all_monitor_metrics().into_iter().map(|d| {
        let m = d.metrics;
        (d.hmonitor, (m.origin_phys.0, m.origin_phys.1, m.origin_phys.0 + m.size_phys.0, m.origin_phys.1 + m.size_phys.1))
    }).collect()
}

struct ScreenshotEnumState<'a> {
    current_pid: u32, seen_desktop_host: bool, monitor_rects: Vec<MonitorRectEntry>,
    ignore_hwnds: &'a [isize], candidates: Vec<ScreenshotEnumCandidate>,
}

unsafe extern "system" fn enum_screenshot_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut ScreenshotEnumState<'_>) };
    let raw = hwnd.0 as isize;
    if raw == 0 || scan.ignore_hwnds.contains(&raw) { return BOOL(1); }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) != 0 { return BOOL(1); }
    let Some(pid) = query_visible_external_pid(hwnd, scan.current_pid) else { return BOOL(1); };
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() { return BOOL(1); }
    let win_rc = (rc.left, rc.top, rc.right, rc.bottom);
    if !scan.monitor_rects.iter().any(|&(_, mon_rc)| rect_covers_monitor_with_tolerance(win_rc, mon_rc, 2)) { return BOOL(1); }
    let class_name = read_window_class(hwnd);
    if matches!(class_name.as_str(), "Progman" | "WorkerW") && !scan.seen_desktop_host && has_shelldll_defview_child(hwnd) {
        scan.seen_desktop_host = true;
    }
    if is_shell_desktop_or_taskbar_class(&class_name) { return BOOL(1); }
    let exe_name = read_process_exe_name(pid);
    if is_excluded_shell_or_non_screenshot_exe(&class_name, &exe_name) { return BOOL(1); }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let behind = is_window_behind_desktop_or_wallpaper(hwnd, scan.seen_desktop_host);
    scan.candidates.push((raw, style, ex_style, win_rc, class_name, exe_name, behind));
    BOOL(1)
}

/// Live single-pass Win32 query detecting whether an external fullscreen screenshot overlay is active.
pub fn query_active_screenshot_overlay(ignore_hwnds: &[isize]) -> ScreenshotOverlayState {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let monitor_rects = all_monitor_rect_entries();
    if monitor_rects.is_empty() { return ScreenshotOverlayState::default(); }
    let mut scan = ScreenshotEnumState {
        current_pid: unsafe { GetCurrentProcessId() }, seen_desktop_host: false,
        monitor_rects, ignore_hwnds, candidates: Vec::new(),
    };
    unsafe { let _ = EnumWindows(Some(enum_screenshot_proc), LPARAM(&mut scan as *mut ScreenshotEnumState<'_> as isize)); }
    let probes: Vec<ScreenshotOverlayProbe<'_>> = scan.candidates.iter().map(|c| ScreenshotOverlayProbe {
        hwnd: c.0, is_visible: true, is_iconic: false, is_own_process: false, cloaked: 0,
        class_name: &c.4, exe_name: &c.5, style: c.1, ex_style: c.2, window_rect: c.3, is_behind_desktop_or_wallpaper: c.6,
    }).collect();
    detect_active_screenshot_overlay(&probes, &scan.monitor_rects, ignore_hwnds)
}

/// Fast single-HWND liveness check used while Screenshot Yield Mode is active.
pub fn is_screenshot_overlay_hwnd_still_active(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 { return false; }
    let hwnd = HWND(hwnd_raw as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || query_visible_external_pid(hwnd, 0).is_none()
        || (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0) != 0
    {
        return false;
    }
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() && {
        let win_rc = (rc.left, rc.top, rc.right, rc.bottom);
        all_monitor_rect_entries().into_iter().any(|(_, m)| rect_covers_monitor_with_tolerance(win_rc, m, 2))
    }
}
