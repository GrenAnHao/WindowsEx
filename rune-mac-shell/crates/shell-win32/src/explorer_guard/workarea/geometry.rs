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

use super::super::guard::find_all_tray_hwnds;
use super::super::tray_guard::{is_explorer_exe_hwnd, is_own_process_hwnd};
use super::registry::{are_shell_taskbars_hidden, registry};

/// Maximum top work-area inset (px) that can correspond to a stale `rune-mac-shell` MenuBar
/// reservation (28 DIP up to 300% DPI = 84 px).
pub(super) const STALE_MENUBAR_TOP_INSET_MAX_PX: i32 = 84;

/// Pure sanitizer preventing stale MenuBar top reservations (e.g. after a crash or fast instance
/// handoff) from poisoning the captured pre-shell baseline `rcWork`.
///
/// If `work_rc.top` sits `1..=STALE_MENUBAR_TOP_INSET_MAX_PX` below `mon_rc.top` and no external
/// top-docked bar occupies that strip, snaps `top` back to `mon_rc.top` while preserving the
/// bottom/side taskbar reservations untouched.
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
/// monitor `rcWork` rectangles once before any shell taskbar hiding or AppBar modifications occur.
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

/// Refreshes saved baseline monitor work areas on `WM_DISPLAYCHANGE` so mid-session
/// monitor resolution or hot-plug changes never restore stale coordinates on exit,
/// while preserving untouched monitors' original pre-shell `rcWork`.
pub(crate) fn refresh_original_workarea_for_display_change(work_rect: RECT) {
    if work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return;
    }
    let all_monitors = query_all_monitor_workareas();
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut active_set = Vec::with_capacity(all_monitors.len());
    for (hmon, mon_rc, live_work, is_primary) in all_monitors {
        active_set.push(hmon);
        let unchanged_mon = reg.original_monitor_rects.get(&hmon).copied() == Some(mon_rc);
        if unchanged_mon
            && let Some(prev_work) = reg.original_monitor_workareas.get(&hmon).copied()
            && prev_work.left >= mon_rc.left
            && prev_work.top >= mon_rc.top
            && prev_work.right <= mon_rc.right
            && prev_work.bottom <= mon_rc.bottom
        {
            if is_primary {
                reg.original_workarea = Some(prev_work);
            }
            continue;
        }
        reg.original_monitor_rects.insert(hmon, mon_rc);
        if is_primary {
            reg.original_workarea = Some(work_rect);
            reg.original_monitor_workareas.insert(hmon, work_rect);
        } else {
            let bottom = query_visible_bottom_taskbar_top_on_monitor(&mon_rc)
                .unwrap_or(mon_rc.bottom);
            let baseline = RECT {
                left: mon_rc.left,
                top: mon_rc.top,
                right: mon_rc.right,
                bottom: bottom.max(mon_rc.top + 1),
            };
            if live_work.right > live_work.left && live_work.bottom > live_work.top {
                reg.original_monitor_workareas.insert(hmon, baseline);
            }
        }
    }
    reg.original_monitor_workareas
        .retain(|hmon, _| active_set.contains(hmon));
    reg.original_monitor_rects
        .retain(|hmon, _| active_set.contains(hmon));
    drop(reg);
    if are_shell_taskbars_hidden() {
        crate::explorer_guard::notify_tray_guard_display_change();
    }
}

pub(super) fn query_visible_bottom_taskbar_top_on_monitor(mon_rc: &RECT) -> Option<i32> {
    if are_shell_taskbars_hidden() {
        return None;
    }
    let mon_mid_y = mon_rc.top + (mon_rc.bottom - mon_rc.top) / 2;
    for raw in find_all_tray_hwnds() {
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            continue;
        }
        let mut tray_rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut tray_rc) }.is_err() {
            continue;
        }
        if tray_rc.top > mon_mid_y
            && tray_rc.top < mon_rc.bottom
            && tray_rc.bottom >= mon_rc.bottom - 4
            && tray_rc.right > mon_rc.left
            && tray_rc.left < mon_rc.right
        {
            return Some(tray_rc.top);
        }
    }
    None
}

/// Pure physical MenuBar height computation from logical DIP height and effective DPI (`96 = 100%`).
#[inline]
pub fn compute_menubar_height_px(height_dip: u32, dpi: u32) -> i32 {
    let effective_dpi = if dpi == 0 { 96 } else { dpi };
    let scale = (effective_dpi as f32) / 96.0;
    ((height_dip as f32) * scale).round().max(1.0) as i32
}

/// Pure physical MenuBar height computation from logical DIP height and monitor `dpi_scale`.
#[inline]
pub fn compute_menubar_height_px_for_scale(height_dip: f32, dpi_scale: f32) -> i32 {
    let effective_scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    (height_dip.max(0.0) * effective_scale).round().max(1.0) as i32
}

/// Pure per-monitor MenuBar WorkArea target computed for a display descriptor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorWorkAreaTarget {
    pub hmonitor: isize,
    pub is_primary: bool,
    pub monitor_rect: RECT,
    pub desired_work_rect: RECT,
    pub menubar_px: i32,
}

/// Computes the exact physical `rcWork` for a single display `mon`, strictly preserving its
/// virtual-desktop origin (including negative `left` on left displays and positive `top` on lower
/// stacked displays) and deducting ONLY its own DPI-scaled top MenuBar height.
pub fn compute_monitor_menubar_work_rect(
    mon: &crate::dpi::DisplayDescriptor,
    height_dip: u32,
    visible_bottom_taskbar_top: Option<i32>,
) -> MonitorWorkAreaTarget {
    let (left, top, right, bottom) = mon.metrics.monitor_rect_px();
    let scale = if mon.metrics.scale.is_finite() && mon.metrics.scale > 0.0 {
        mon.metrics.scale
    } else if mon.metrics.dpi > 0 {
        (mon.metrics.dpi as f32) / 96.0
    } else {
        1.0
    };
    let menubar_px = compute_menubar_height_px_for_scale(height_dip as f32, scale);
    let monitor_rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    let work_top = top.saturating_add(menubar_px).min(bottom.saturating_sub(1));
    let work_bottom = match visible_bottom_taskbar_top {
        Some(tray_top) if tray_top > work_top && tray_top <= bottom => tray_top,
        _ => bottom,
    };
    let desired_work_rect = RECT {
        left,
        top: work_top,
        right,
        bottom: work_bottom,
    };
    MonitorWorkAreaTarget {
        hmonitor: mon.hmonitor,
        is_primary: mon.is_primary,
        monitor_rect,
        desired_work_rect,
        menubar_px,
    }
}

/// Computes MenuBar-deducted `rcWork` targets for every display in `topology`.
pub fn compute_topology_menubar_work_rects(
    topology: &crate::monitor_topology::MonitorTopology,
    height_dip: u32,
) -> Vec<MonitorWorkAreaTarget> {
    topology
        .monitors()
        .iter()
        .map(|mon| compute_monitor_menubar_work_rect(mon, height_dip, None))
        .collect()
}

/// Diagnostic classification of whether a monitor's live `rcWork` drifted from its MenuBar-deducted
/// target (used by `WM_SETTINGCHANGE(SPI_SETWORKAREA)` & `WM_DISPLAYCHANGE` anti-reset guards).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorkAreaDriftReason {
    /// Live `rcWork` matches `desired_work` cleanly.
    None,
    /// Suppressed because `is_workarea_update_in_progress()` is `true` (breaks self-excitation).
    SuppressedSelfUpdate,
    /// Suppressed because this monitor currently hosts a true fullscreen window.
    SuppressedFullscreen,
    /// System or Explorer reset `rcWork.top` above `monitor_rect.top + menubar_px`.
    TopResetBySystem { actual_top: i32, required_top: i32 },
    /// Bottom or side edge drifted from `desired_work` (e.g. residual taskbar claim).
    BottomOrSideDrifted { actual: RECT, desired: RECT },
}

impl WorkAreaDriftReason {
    #[inline]
    pub const fn needs_reapply(self) -> bool {
        matches!(
            self,
            Self::TopResetBySystem { .. } | Self::BottomOrSideDrifted { .. }
        )
    }

    #[inline]
    pub const fn is_top_reset(self) -> bool {
        matches!(self, Self::TopResetBySystem { .. })
    }
}

/// Pure evaluator classifying whether `current_work` on a monitor drifted from `desired_work`,
/// checking `current_work.top < monitor_rect.top + menubar_px` and honoring self-update suppression
/// and fullscreen exemption.
pub fn evaluate_monitor_workarea_drift(
    monitor_rect: RECT,
    current_work: RECT,
    desired_work: RECT,
    menubar_px: i32,
    update_in_progress: bool,
    is_fullscreen: bool,
) -> WorkAreaDriftReason {
    if update_in_progress {
        return WorkAreaDriftReason::SuppressedSelfUpdate;
    }
    if is_fullscreen {
        return WorkAreaDriftReason::SuppressedFullscreen;
    }
    let required_top = monitor_rect
        .top
        .saturating_add(menubar_px.max(1))
        .min(monitor_rect.bottom.saturating_sub(1));
    if current_work.top < required_top {
        return WorkAreaDriftReason::TopResetBySystem {
            actual_top: current_work.top,
            required_top,
        };
    }
    if current_work != desired_work {
        return WorkAreaDriftReason::BottomOrSideDrifted {
            actual: current_work,
            desired: desired_work,
        };
    }
    WorkAreaDriftReason::None
}

/// Pure multi-monitor drift scanner across `topology`, returning every non-fullscreen display whose
/// `rcWork` drifted (or empty immediately when `update_in_progress` is `true`).
pub fn find_drifted_monitors(
    topology: &crate::monitor_topology::MonitorTopology,
    height_dip: u32,
    fullscreen_monitors: &[isize],
    update_in_progress: bool,
) -> Vec<(MonitorWorkAreaTarget, WorkAreaDriftReason)> {
    if update_in_progress {
        return Vec::new();
    }
    let mut drifted = Vec::new();
    for mon in topology.monitors() {
        let target = compute_monitor_menubar_work_rect(mon, height_dip, None);
        let (wl, wt, wr, wb) = mon.metrics.work_rect_px;
        let current_work = RECT {
            left: wl,
            top: wt,
            right: wr,
            bottom: wb,
        };
        let is_fs = fullscreen_monitors.contains(&mon.hmonitor);
        let reason = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            current_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            is_fs,
        );
        if reason.needs_reapply() {
            drifted.push((target, reason));
        }
    }
    drifted
}
