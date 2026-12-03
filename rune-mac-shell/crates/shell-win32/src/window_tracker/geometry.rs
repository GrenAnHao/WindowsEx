use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
};
use windows::core::BOOL;

use crate::{Result, ShellWin32Error};

use super::enumerate::{
    WindowFilterInput, is_shell_desktop_or_taskbar_class, is_taskbar_eligible_window,
    read_dwm_cloaked, read_window_class,
};
use super::fullscreen::rect_covers_monitor;

/// Returns the current cursor position in physical screen pixels `(x, y)` for Dock Auto-Hide edge wake.
pub fn get_cursor_pos_px() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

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

/// Physical screen-space rectangle `(left, top, right, bottom)` for pure read-only window geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRectPx {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    #[inline]
    pub const fn width(&self) -> i32 {
        if self.right > self.left {
            self.right - self.left
        } else {
            0
        }
    }

    #[inline]
    pub const fn height(&self) -> i32 {
        if self.bottom > self.top {
            self.bottom - self.top
        } else {
            0
        }
    }

    #[inline]
    pub const fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    #[inline]
    pub const fn contains(&self, pt: (i32, i32)) -> bool {
        self.contains_point(pt.0, pt.1)
    }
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

/// Default minimum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MIN_MS: u32 = 120;
/// Default maximum window resize animation duration in ms.
pub const DEFAULT_WINDOW_RESIZE_MAX_MS: u32 = 450;
/// Official macOS window resize pacing constant (`0.20s` per `150 DIP` of max edge/dimension delta).
pub const OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX: f32 = 0.20;

/// Computes dynamic window resize duration (`(max_delta_dip / 150.0) * (sec_per_150px * 1000.0)`
/// clamped to `[min_ms, max_ms]`, or `0` when `reduce_motion == true`).
pub fn compute_window_resize_duration_ms_from_rects(
    from: RECT,
    to: RECT,
    dpi: u32,
    sec_per_150px: f32,
    min_ms: u32,
    max_ms: u32,
    reduce_motion: bool,
) -> u32 {
    if reduce_motion {
        return 0;
    }
    let from_w = from.right - from.left;
    let from_h = from.bottom - from.top;
    let to_w = to.right - to.left;
    let to_h = to.bottom - to.top;
    let max_delta_px = (to.left - from.left)
        .abs()
        .max((to.top - from.top).abs())
        .max((to.right - from.right).abs())
        .max((to.bottom - from.bottom).abs())
        .max((to_w - from_w).abs())
        .max((to_h - from_h).abs());
    let scale = if dpi == 0 { 1.0 } else { (dpi as f32) / 96.0 };
    let max_delta_dip = (max_delta_px as f32) / scale;
    let raw_ms = (max_delta_dip / 150.0) * (sec_per_150px.max(0.0) * 1000.0);
    let lo = min_ms.min(max_ms) as f32;
    let hi = min_ms.max(max_ms) as f32;
    raw_ms.round().clamp(lo, hi) as u32
}

/// Convenience wrapper using official `0.20s / 150 DIP` and `[120ms, 450ms]` bounds.
pub fn compute_window_resize_duration_ms(
    from: RECT,
    to: RECT,
    dpi: u32,
    reduce_motion: bool,
) -> u32 {
    compute_window_resize_duration_ms_from_rects(
        from,
        to,
        dpi,
        OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX,
        DEFAULT_WINDOW_RESIZE_MIN_MS,
        DEFAULT_WINDOW_RESIZE_MAX_MS,
        reduce_motion,
    )
}

/// Linearly / ease-out interpolates between `from` and `to` at normalized progress `t in [0.0, 1.0]`.
#[inline]
pub fn interpolate_window_rect(from: RECT, to: RECT, t: f32) -> RECT {
    let clamped = t.clamp(0.0, 1.0);
    let lerp = |a: i32, b: i32| -> i32 { (a as f32 + ((b - a) as f32) * clamped).round() as i32 };
    RECT {
        left: lerp(from.left, to.left),
        top: lerp(from.top, to.top),
        right: lerp(from.right, to.right),
        bottom: lerp(from.bottom, to.bottom),
    }
}

/// Deterministic window resize/tile interpolator driven by dynamic duration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowResizeAnimator {
    from: RECT,
    to: RECT,
    duration_ms: u32,
    start_ms: u64,
}

impl WindowResizeAnimator {
    pub fn new(from: RECT, to: RECT, duration_ms: u32, start_ms: u64) -> Self {
        Self {
            from,
            to,
            duration_ms,
            start_ms,
        }
    }

    pub fn from_rects(
        from: RECT,
        to: RECT,
        dpi: u32,
        start_ms: u64,
        reduce_motion: bool,
    ) -> Self {
        let duration_ms = compute_window_resize_duration_ms(from, to, dpi, reduce_motion);
        Self::new(from, to, duration_ms, start_ms)
    }

    pub const fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    pub const fn target_rect(&self) -> RECT {
        self.to
    }

    /// Samples `(interpolated_rect, is_finished)` at monotonic timestamp `now_ms`.
    pub fn sample(&self, now_ms: u64) -> (RECT, bool) {
        if self.duration_ms == 0 {
            return (self.to, true);
        }
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed >= self.duration_ms as u64 {
            return (self.to, true);
        }
        let linear = (elapsed as f32) / (self.duration_ms as f32);
        // Smooth cubic ease-out: 1 - (1 - t)^3
        let inv = 1.0 - linear;
        let eased = 1.0 - inv * inv * inv;
        (interpolate_window_rect(self.from, self.to, eased), false)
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
