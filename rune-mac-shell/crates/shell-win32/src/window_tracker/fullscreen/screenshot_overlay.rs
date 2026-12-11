//! Active fullscreen screenshot/region-capture overlay detection across all connected monitors.
//!
//! Used by shell overlays (`MenuBar`, `Dock`, `HomeIndicator`, `Popover`, `Spotlight`, `Toast`,
//! `StageManager`) to yield `HWND_TOPMOST` Z-order cleanly beneath fullscreen screenshot masks
//! (WeChat/Weixin, QQ, Snipaste, PixPin, ShareX, Windows Snipping Tool / `ScreenClippingHost`,
//! FastStone, Flameshot, etc.) without hiding shell UI elements or stealing mouse drags.

use std::collections::HashSet;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use super::super::enumerate::{
    is_shell_desktop_or_taskbar_class, read_dwm_cloaked, read_window_class,
};
use super::monitor_modes::{
    find_desktop_defview_host_hwnd, is_window_behind_desktop_or_wallpaper, read_process_exe_name,
};
use super::predicates::{
    is_known_screenshot_tool_exe, is_wallpaper_engine_or_lively_exe,
    rect_covers_monitor_with_tolerance,
};

const SCREENSHOT_CLASS_PATTERNS: [&str; 8] = [
    "snapshotwnd",
    "screenshotwnd",
    "screencapture",
    "snipping",
    "wxscreenshot",
    "qqscreenshot",
    "pixpin",
    "snipaste",
];

/// Top-to-bottom Z-order candidate inspected by [`detect_active_screenshot_overlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotOverlayProbe<'a> {
    pub hwnd: isize,
    pub is_visible: bool,
    pub is_iconic: bool,
    pub is_own_process: bool,
    pub cloaked: u32,
    pub class_name: &'a str,
    pub exe_name: &'a str,
    pub style: u32,
    pub ex_style: u32,
    pub window_rect: (i32, i32, i32, i32),
    pub is_behind_desktop_or_wallpaper: bool,
}

/// Aggregated result of active fullscreen screenshot overlay detection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScreenshotOverlayState {
    pub active: bool,
    pub primary_hwnd: isize,
    pub is_topmost: bool,
    pub covered_monitors: Vec<isize>,
}

/// Returns `true` when `class_name` matches a known screenshot/region-capture overlay class.
#[inline]
pub fn is_screenshot_overlay_class(class_name: &str) -> bool {
    let lower = class_name.trim().to_ascii_lowercase();
    !lower.is_empty()
        && SCREENSHOT_CLASS_PATTERNS
            .iter()
            .any(|pat| lower.contains(pat))
}

fn classify_screenshot_candidate(w: &ScreenshotOverlayProbe<'_>) -> bool {
    if is_known_screenshot_tool_exe(w.exe_name) || is_screenshot_overlay_class(w.class_name) {
        return true;
    }
    let is_topmost = (w.ex_style & WS_EX_TOPMOST.0) != 0;
    if !is_topmost {
        return false;
    }
    let is_tool = (w.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_borderless_no_taskbar =
        (w.style & WS_CAPTION.0) == 0 && (w.ex_style & WS_EX_APPWINDOW.0) == 0;
    is_tool || is_borderless_no_taskbar
}

/// Pure, unit-testable detector evaluating whether any visible non-transparent external window
/// forms an active fullscreen screenshot overlay covering at least one monitor (`±2 px`).
///
/// Rejects `WS_EX_TRANSPARENT` click-through HUDs/filters, desktop/wallpaper/shell classes,
/// non-fullscreen floating pins/stickers, DWM-cloaked reusable screenshot hosts, and own windows.
pub type MonitorRectEntry = (isize, (i32, i32, i32, i32));
type ScreenshotEnumCandidate = (isize, u32, u32, (i32, i32, i32, i32), String, String, bool);

pub fn detect_active_screenshot_overlay(
    windows: &[ScreenshotOverlayProbe<'_>],
    monitor_rects: &[MonitorRectEntry],
    ignore_hwnds: &[isize],
) -> ScreenshotOverlayState {
    if monitor_rects.is_empty() {
        return ScreenshotOverlayState::default();
    }
    let mut state = ScreenshotOverlayState::default();
    let mut seen_monitors = HashSet::new();

    for w in windows {
        if !w.is_visible
            || w.is_iconic
            || w.cloaked != 0
            || w.is_own_process
            || ignore_hwnds.contains(&w.hwnd)
            || w.is_behind_desktop_or_wallpaper
            || is_shell_desktop_or_taskbar_class(w.class_name)
            || is_wallpaper_engine_or_lively_exe(w.exe_name)
        {
            continue;
        }
        // Interactive screenshot selection windows must capture mouse drags (never WS_EX_TRANSPARENT).
        if (w.ex_style & WS_EX_TRANSPARENT.0) != 0 {
            continue;
        }
        let matching_mons: Vec<isize> = monitor_rects
            .iter()
            .filter_map(|&(hmon, mon_rc)| {
                rect_covers_monitor_with_tolerance(w.window_rect, mon_rc, 2).then_some(hmon)
            })
            .collect();
        if matching_mons.is_empty() || !classify_screenshot_candidate(w) {
            continue;
        }

        let topmost = (w.ex_style & WS_EX_TOPMOST.0) != 0;
        if !state.active {
            state.active = true;
            state.primary_hwnd = w.hwnd;
            state.is_topmost = topmost;
        } else if state.is_topmost && !topmost {
            // Track any non-topmost screenshot window as explicit Z-order anchor fallback.
            state.primary_hwnd = w.hwnd;
            state.is_topmost = false;
        }
        for hmon in matching_mons {
            if seen_monitors.insert(hmon) {
                state.covered_monitors.push(hmon);
            }
        }
    }

    state
}

struct ScreenshotEnumState<'a> {
    current_pid: u32,
    defview_host_hwnd: isize,
    seen_desktop_defview: bool,
    monitor_rects: Vec<MonitorRectEntry>,
    ignore_hwnds: &'a [isize],
    candidates: Vec<ScreenshotEnumCandidate>,
}

unsafe extern "system" fn enum_screenshot_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut ScreenshotEnumState<'_>) };
    let raw = hwnd.0 as isize;
    if raw == 0 {
        return BOOL(1);
    }
    if raw == scan.defview_host_hwnd {
        scan.seen_desktop_defview = true;
        return BOOL(1);
    }
    if scan.ignore_hwnds.contains(&raw) {
        return BOOL(1);
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == scan.current_pid {
        return BOOL(1);
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
        return BOOL(1);
    }
    let win_rc = (rc.left, rc.top, rc.right, rc.bottom);
    if !scan
        .monitor_rects
        .iter()
        .any(|&(_, mon_rc)| rect_covers_monitor_with_tolerance(win_rc, mon_rc, 2))
    {
        return BOOL(1);
    }
    if read_dwm_cloaked(hwnd) != 0 {
        return BOOL(1);
    }
    let class_name = read_window_class(hwnd);
    if class_name == "Progman" && scan.defview_host_hwnd == 0 {
        scan.seen_desktop_defview = true;
    }
    if is_shell_desktop_or_taskbar_class(&class_name) {
        return BOOL(1);
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let behind_desktop = is_window_behind_desktop_or_wallpaper(hwnd, scan.seen_desktop_defview);
    let exe_name = read_process_exe_name(pid);
    scan.candidates
        .push((raw, style, ex_style, win_rc, class_name, exe_name, behind_desktop));
    BOOL(1)
}

/// Live Win32 query detecting whether an external fullscreen screenshot overlay is currently active.
///
/// Prunes by visibility, `WS_EX_TRANSPARENT`, and monitor coverage BEFORE querying DWM cloaking
/// or process image names so steady-state calls add negligible overhead.
pub fn query_active_screenshot_overlay(ignore_hwnds: &[isize]) -> ScreenshotOverlayState {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let monitor_rects: Vec<(isize, (i32, i32, i32, i32))> = crate::dpi::enumerate_all_monitor_metrics()
        .into_iter()
        .map(|d| {
            let m = d.metrics;
            (
                d.hmonitor,
                (
                    m.origin_phys.0,
                    m.origin_phys.1,
                    m.origin_phys.0 + m.size_phys.0,
                    m.origin_phys.1 + m.size_phys.1,
                ),
            )
        })
        .collect();
    if monitor_rects.is_empty() {
        return ScreenshotOverlayState::default();
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    let defview_host_hwnd = find_desktop_defview_host_hwnd();
    let mut scan = ScreenshotEnumState {
        current_pid,
        defview_host_hwnd,
        seen_desktop_defview: false,
        monitor_rects,
        ignore_hwnds,
        candidates: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_screenshot_proc),
            LPARAM(&mut scan as *mut ScreenshotEnumState<'_> as isize),
        );
    }
    let probes: Vec<ScreenshotOverlayProbe<'_>> = scan
        .candidates
        .iter()
        .map(|c| ScreenshotOverlayProbe {
            hwnd: c.0,
            is_visible: true,
            is_iconic: false,
            is_own_process: false,
            cloaked: 0,
            class_name: &c.4,
            exe_name: &c.5,
            style: c.1,
            ex_style: c.2,
            window_rect: c.3,
            is_behind_desktop_or_wallpaper: c.6,
        })
        .collect();
    detect_active_screenshot_overlay(&probes, &scan.monitor_rects, ignore_hwnds)
}

/// Fast single-HWND liveness check used while Screenshot Yield Mode is active.
pub fn is_screenshot_overlay_hwnd_still_active(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        || unsafe { IsIconic(hwnd) }.as_bool()
        || read_dwm_cloaked(hwnd) != 0
    {
        return false;
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
        return false;
    }
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
        return false;
    }
    let win_rc = (rc.left, rc.top, rc.right, rc.bottom);
    crate::dpi::enumerate_all_monitor_metrics()
        .into_iter()
        .any(|d| {
            let m = d.metrics;
            rect_covers_monitor_with_tolerance(
                win_rc,
                (
                    m.origin_phys.0,
                    m.origin_phys.1,
                    m.origin_phys.0 + m.size_phys.0,
                    m.origin_phys.1 + m.size_phys.1,
                ),
                2,
            )
        })
}
