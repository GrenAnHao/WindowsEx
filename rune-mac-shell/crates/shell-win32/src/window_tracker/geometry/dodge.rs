//! Side-effect-free Smart Dodge detection and its `EnumWindows`-backed primary-monitor scans.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
};
use windows::core::BOOL;

use super::super::enumerate::{
    WindowFilterInput, is_shell_desktop_or_taskbar_class, is_taskbar_eligible_window,
    read_dwm_cloaked, read_window_class,
};
use super::super::fullscreen::rect_covers_monitor;
use super::resize::ScreenRectPx;

/// Returns `true` if any non-minimized, non-cloaked, taskbar-eligible window on the primary
/// monitor is maximized or overlaps the bottom `dock_zone_px` strip of the primary monitor.
pub fn is_bottom_dock_obstructed(dock_zone_px: i32) -> bool {
    let hmon_primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon_primary, &mut mi) }.as_bool() {
        return false;
    }

    let mon = mi.rcMonitor;
    let zone_top = mon.bottom - dock_zone_px.max(1);
    let current_pid = unsafe { GetCurrentProcessId() };

    struct ObstructCheck {
        current_pid: u32,
        hmon_primary: isize,
        mon: RECT,
        zone_top: i32,
        obstructed: bool,
    }

    unsafe extern "system" fn check_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ObstructCheck) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let is_own_process = host_pid == ctx.current_pid;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let cloaked = read_dwm_cloaked(hwnd);
        let class_name = read_window_class(hwnd);

        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) };
        if win_mon.0 as isize == ctx.hmon_primary && unsafe { IsZoomed(hwnd) }.as_bool() {
            ctx.obstructed = true;
            return BOOL(0);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }

        let horiz_overlap = rc.right > ctx.mon.left && rc.left < ctx.mon.right;
        let vert_overlap = rc.bottom > ctx.zone_top && rc.top < ctx.mon.bottom;
        if horiz_overlap && vert_overlap {
            ctx.obstructed = true;
            return BOOL(0);
        }

        BOOL(1)
    }

    let mut ctx = ObstructCheck {
        current_pid,
        hmon_primary: hmon_primary.0 as isize,
        mon,
        zone_top,
        obstructed: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(check_proc),
            LPARAM(&mut ctx as *mut ObstructCheck as isize),
        );
    }
    ctx.obstructed
}

/// Primary-monitor geometry inputs for side-effect-free Smart Dodge detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockDodgeContext {
    /// Physical primary monitor bounds (`MONITORINFO::rcMonitor`).
    pub monitor_rc: ScreenRectPx,
    /// Physical top MenuBar height in pixels (`(MENUBAR_HEIGHT_DIP * scale).round()`).
    pub menubar_height_phys: i32,
    /// Physical screen horizontal span `(left_px, right_px)` of the Dock's resting pill.
    pub dock_resting_x_range: (i32, i32),
    /// Physical safe-zone height above `monitor_rc.bottom` occupied by the resting Dock
    /// (`((DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP) * scale).round()`).
    pub dock_resting_bar_height_phys: i32,
}

/// Read-only snapshot of a visible, non-minimized, non-cloaked top-level external app window
/// ordered in Z-order from topmost to bottommost (as yielded by `EnumWindows`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DodgeWindowCandidate {
    pub hwnd: isize,
    pub is_foreground: bool,
    pub is_zoomed: bool,
    pub is_on_primary_monitor: bool,
    /// `DWMWA_EXTENDED_FRAME_BOUNDS` (falling back to `GetWindowRect` only if DWM fails).
    pub frame_rect: ScreenRectPx,
}

/// Returns `true` when `rect` spans the primary monitor's work-area height below the top MenuBar
/// (`rect.bottom >= monitor_rc.bottom - 2` AND `rect.top <= monitor_rc.top + menubar_height_phys + 2`)
/// and horizontally overlaps `monitor_rc`.
#[inline]
pub const fn rect_spans_workarea_height(
    rect: ScreenRectPx,
    monitor_rc: ScreenRectPx,
    menubar_height_phys: i32,
) -> bool {
    if rect.is_empty() || monitor_rc.is_empty() {
        return false;
    }
    let horiz_on_monitor = rect.right > monitor_rc.left && rect.left < monitor_rc.right;
    let spans_vertical = rect.bottom >= monitor_rc.bottom - 2
        && rect.top <= monitor_rc.top + menubar_height_phys + 2;
    horiz_on_monitor && spans_vertical
}

/// Returns `true` when `fg_rect` intersects the Dock's resting pill horizontally AND vertically
/// encroaches into the Dock's resting safe zone
/// (`fg_rect.bottom > monitor_rc.bottom - dock_resting_bar_height_phys`).
#[inline]
pub const fn rect_overlaps_dock_resting_zone(
    fg_rect: ScreenRectPx,
    ctx: &DockDodgeContext,
) -> bool {
    if fg_rect.is_empty() || ctx.monitor_rc.is_empty() {
        return false;
    }
    let (dock_left, dock_right) = ctx.dock_resting_x_range;
    if dock_right <= dock_left {
        return false;
    }
    let safe_height = if ctx.dock_resting_bar_height_phys > 0 {
        ctx.dock_resting_bar_height_phys
    } else {
        0
    };
    let dock_safe_top = ctx.monitor_rc.bottom - safe_height;
    let horiz_intersects = fg_rect.right > dock_left && fg_rect.left < dock_right;
    let vert_encroaches = fg_rect.bottom > dock_safe_top && fg_rect.top < ctx.monitor_rc.bottom;
    horiz_intersects && vert_encroaches
}

/// Pure, side-effect-free Smart Dodge decision evaluated over filtered Z-ordered external windows:
///
/// Returns `true` (`should_dodge_windows`) when EITHER:
/// - **(a) Fullscreen or Maximized:** the foreground window on the primary monitor, or the topmost
///   visible app window on the primary monitor, has `is_zoomed == true` OR its extended frame
///   bounds span the work-area height (`rect.bottom >= monitor.bottom - 2 && rect.top <= monitor.top + menubar_h + 2`).
/// - **(b) Bottom-edge overlap (Overlap Dodge):** the active foreground window's extended frame
///   bounds intersect the Dock's resting pill horizontally AND vertically encroach into the Dock's
///   resting safe zone (`fg_rect.bottom > monitor.bottom - dock_resting_bar_height_phys`).
pub fn evaluate_should_dodge_windows(
    ctx: &DockDodgeContext,
    candidates: &[DodgeWindowCandidate],
) -> bool {
    if ctx.monitor_rc.is_empty() || candidates.is_empty() {
        return false;
    }

    let fg_primary = candidates
        .iter()
        .find(|c| c.is_foreground && c.is_on_primary_monitor && !c.frame_rect.is_empty());
    let topmost_primary = candidates
        .iter()
        .find(|c| c.is_on_primary_monitor && !c.frame_rect.is_empty());

    // (a) Fullscreen or Maximized on primary monitor.
    for cand in [fg_primary, topmost_primary].into_iter().flatten() {
        if cand.is_zoomed
            || rect_spans_workarea_height(
                cand.frame_rect,
                ctx.monitor_rc,
                ctx.menubar_height_phys,
            )
        {
            return true;
        }
    }

    // (b) Active foreground window bottom-edge overlap with Dock resting pill safe zone.
    if let Some(fg) = candidates
        .iter()
        .find(|c| c.is_foreground && !c.frame_rect.is_empty())
        && rect_overlaps_dock_resting_zone(fg.frame_rect, ctx)
    {
        return true;
    }

    false
}

/// Side-effect-free, read-only Win32 query determining whether the bottom Dock should enter
/// Smart Dodge mode (`should_dodge_windows`).
///
/// Strictly read-only: NEVER writes to system WorkArea or repositions external windows.
/// Enumerates visible, non-minimized (`!IsIconic`), non-cloaked (`DWMWA_CLOAKED == 0`) top-level
/// external application windows, excluding our own shell HWNDs (`ignore_hwnds` and current PID)
/// and desktop/taskbar classes (`Progman`, `WorkerW`, `Shell_TrayWnd`, etc.).
pub fn query_should_dodge_windows(ctx: &DockDodgeContext, ignore_hwnds: &[isize]) -> bool {
    if ctx.monitor_rc.is_empty() {
        return false;
    }

    let hmon_primary = unsafe {
        MonitorFromPoint(
            POINT {
                x: ctx.monitor_rc.left.saturating_add(1),
                y: ctx.monitor_rc.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let current_pid = unsafe { GetCurrentProcessId() };

    struct DodgeScan<'a> {
        current_pid: u32,
        fg_raw: isize,
        hmon_primary: isize,
        ignore_hwnds: &'a [isize],
        candidates: Vec<DodgeWindowCandidate>,
    }

    unsafe extern "system" fn scan_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut DodgeScan<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0 || scan.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        if host_pid == 0 || host_pid == scan.current_pid {
            return BOOL(1);
        }

        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }

        let class_name = read_window_class(hwnd);
        if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let frame_rect = ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom);
        if frame_rect.is_empty() {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let is_on_primary_monitor =
            !win_mon.is_invalid() && (win_mon.0 as isize) == scan.hmon_primary;
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();

        scan.candidates.push(DodgeWindowCandidate {
            hwnd: raw,
            is_foreground: raw == scan.fg_raw,
            is_zoomed,
            is_on_primary_monitor,
            frame_rect,
        });
        BOOL(1)
    }

    let mut scan = DodgeScan {
        current_pid,
        fg_raw,
        hmon_primary: hmon_primary.0 as isize,
        ignore_hwnds,
        candidates: Vec::with_capacity(16),
    };
    unsafe {
        let _ = EnumWindows(
            Some(scan_proc),
            LPARAM(&mut scan as *mut DodgeScan<'_> as isize),
        );
    }

    evaluate_should_dodge_windows(ctx, &scan.candidates)
}


// ---------------------------------------------------------------------------
// Maximized/Fullscreen-Only Dock Dodge (Separating Manual Drag from Auto-Hide)
// ---------------------------------------------------------------------------

/// Pure Dock dodge predicate that ONLY dodges true fullscreen windows (`rect_covers_monitor`)
/// or maximized windows (`is_zoomed` / `rect_spans_workarea_height` when `dodge_maximized == true`).
///
/// Unlike [`evaluate_should_dodge_windows`], manually positioned floating windows dragged into
/// the bottom Dock strip NEVER cause the Dock to auto-hide or push away (`HWND_TOPMOST` Dock
/// overlays them cleanly).
pub fn evaluate_should_dodge_maximized_windows(
    ctx: &DockDodgeContext,
    candidates: &[DodgeWindowCandidate],
    dodge_maximized: bool,
) -> bool {
    if ctx.monitor_rc.is_empty() || candidates.is_empty() {
        return false;
    }
    let mon = (
        ctx.monitor_rc.left,
        ctx.monitor_rc.top,
        ctx.monitor_rc.right,
        ctx.monitor_rc.bottom,
    );
    let fg_primary = candidates
        .iter()
        .find(|c| c.is_foreground && c.is_on_primary_monitor && !c.frame_rect.is_empty());
    let topmost_primary = candidates
        .iter()
        .find(|c| c.is_on_primary_monitor && !c.frame_rect.is_empty());

    for cand in [fg_primary, topmost_primary].into_iter().flatten() {
        let win = (
            cand.frame_rect.left,
            cand.frame_rect.top,
            cand.frame_rect.right,
            cand.frame_rect.bottom,
        );
        if rect_covers_monitor(win, mon) {
            return true;
        }
        if dodge_maximized
            && (cand.is_zoomed
                || rect_spans_workarea_height(
                    cand.frame_rect,
                    ctx.monitor_rc,
                    ctx.menubar_height_phys,
                ))
        {
            return true;
        }
    }
    false
}

fn scan_dodge_candidates(ctx: &DockDodgeContext, ignore_hwnds: &[isize]) -> Vec<DodgeWindowCandidate> {
    if ctx.monitor_rc.is_empty() {
        return Vec::new();
    }
    let hmon_primary = unsafe {
        MonitorFromPoint(
            POINT {
                x: ctx.monitor_rc.left.saturating_add(1),
                y: ctx.monitor_rc.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let current_pid = unsafe { GetCurrentProcessId() };

    struct DodgeScan<'a> {
        current_pid: u32,
        fg_raw: isize,
        hmon_primary: isize,
        ignore_hwnds: &'a [isize],
        candidates: Vec<DodgeWindowCandidate>,
    }

    unsafe extern "system" fn scan_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut DodgeScan<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0 || scan.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        if host_pid == 0 || host_pid == scan.current_pid {
            return BOOL(1);
        }

        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }

        let class_name = read_window_class(hwnd);
        if is_shell_desktop_or_taskbar_class(class_name.as_str()) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        let got_ext = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if !got_ext && unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let frame_rect = ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom);
        if frame_rect.is_empty() {
            return BOOL(1);
        }

        let win_mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let is_on_primary_monitor =
            !win_mon.is_invalid() && (win_mon.0 as isize) == scan.hmon_primary;
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();

        scan.candidates.push(DodgeWindowCandidate {
            hwnd: raw,
            is_foreground: raw == scan.fg_raw,
            is_zoomed,
            is_on_primary_monitor,
            frame_rect,
        });
        BOOL(1)
    }

    let mut scan = DodgeScan {
        current_pid,
        fg_raw,
        hmon_primary: hmon_primary.0 as isize,
        ignore_hwnds,
        candidates: Vec::with_capacity(16),
    };
    unsafe {
        let _ = EnumWindows(
            Some(scan_proc),
            LPARAM(&mut scan as *mut DodgeScan<'_> as isize),
        );
    }
    scan.candidates
}

/// Live Win32 query checking ONLY true fullscreen / maximized windows (never floating manual drags).
pub fn query_should_dodge_maximized_windows(
    ctx: &DockDodgeContext,
    ignore_hwnds: &[isize],
    dodge_maximized: bool,
) -> bool {
    let candidates = scan_dodge_candidates(ctx, ignore_hwnds);
    evaluate_should_dodge_maximized_windows(ctx, &candidates, dodge_maximized)
}
