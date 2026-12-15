use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetShellWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    HWND_BROADCAST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SMTO_ABORTIFHUNG, SMTO_NORMAL,
    SMTO_NOTIMEOUTIFNOTHUNG, SPI_SETWORKAREA, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW,
    SendNotifyMessageW, SetWindowPlacement, SetWindowPos, SystemParametersInfoW, WINDOWPLACEMENT,
    WM_SETTINGCHANGE, WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use crate::utf16_slice_to_string;

use super::super::guard::find_all_tray_hwnds;
use super::super::tray_guard::WORKAREA_EPOCH;
use super::geometry::{
    MonitorWorkAreaTarget, capture_original_workarea_once, compute_menubar_height_px_for_scale,
    compute_monitor_menubar_work_rect, evaluate_monitor_workarea_drift, query_monitor_workarea,
    query_primary_workarea, query_visible_bottom_taskbar_top_on_monitor,
};
use super::registry::{
    WorkAreaReentrancyGuard, is_workarea_update_in_progress, mark_workarea_modified,
};

/// Maximum per-window timeout (ms) for asynchronous `HWND_BROADCAST` `WM_SETTINGCHANGE`
/// notifications dispatched off the UI thread (replaces synchronous 5,000 ms `SPIF_SENDCHANGE`).
#[allow(dead_code)]
pub(in crate::explorer_guard) const SETTING_CHANGE_BROADCAST_TIMEOUT_MS: u32 = 80;

#[allow(dead_code)]
struct SettingChangeBroadcastQueue {
    pending: Vec<u32>,
    in_flight: bool,
}

#[allow(dead_code)]
static SETTING_CHANGE_BROADCASTER: OnceLock<Mutex<SettingChangeBroadcastQueue>> = OnceLock::new();

#[allow(dead_code)]
fn setting_change_queue() -> &'static Mutex<SettingChangeBroadcastQueue> {
    SETTING_CHANGE_BROADCASTER.get_or_init(|| {
        Mutex::new(SettingChangeBroadcastQueue {
            pending: Vec::with_capacity(4),
            in_flight: false,
        })
    })
}

/// Dispatches `WM_SETTINGCHANGE` for non-WorkArea `spi_action` (e.g. `SPI_SETANIMATION.0` or `0`)
/// asynchronously on the Windows MTA threadpool (`windows_threading::submit`) via
/// `SendMessageTimeoutW(..., 80 ms)`, coalescing bursts without keeping an idle OS thread.
///
/// Explicitly blocks `SPI_SETWORKAREA.0` from ever reaching `HWND_BROADCAST` so Explorer's hidden
/// taskbars are never woken to overwrite secondary monitors' `rcWork`.
pub fn broadcast_setting_change_async(spi_action: u32) {
    if spi_action == SPI_SETWORKAREA.0 {
        return;
    }
    let queue_lock = setting_change_queue();
    let should_submit = {
        let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.pending.contains(&spi_action) {
            state.pending.push(spi_action);
        }
        if state.in_flight {
            false
        } else {
            state.in_flight = true;
            true
        }
    };
    if should_submit {
        windows_threading::submit(move || {
            loop {
                let pending = {
                    let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if state.pending.is_empty() {
                        state.in_flight = false;
                        break;
                    }
                    std::mem::take(&mut state.pending)
                };
                for action in pending {
                    // NEVER broadcast SPI_SETWORKAREA to HWND_BROADCAST: doing so wakes
                    // explorer.exe's hidden Shell_TrayWnd / Shell_SecondaryTrayWnd and causes
                    // Explorer to reset secondary monitors' rcWork.top back to rcMonitor.top.
                    if action == SPI_SETWORKAREA.0 {
                        continue;
                    }
                    unsafe {
                        let _ = SendMessageTimeoutW(
                            HWND_BROADCAST,
                            WM_SETTINGCHANGE,
                            WPARAM(action as usize),
                            LPARAM(0),
                            SMTO_ABORTIFHUNG | SMTO_NOTIMEOUTIFNOTHUNG,
                            SETTING_CHANGE_BROADCAST_TIMEOUT_MS,
                            None,
                        );
                    }
                }
            }
        });
    }
}

/// Returns `true` when `spi_action` is permitted for asynchronous `HWND_BROADCAST` (`SPI_SETWORKAREA`
/// is strictly forbidden from `HWND_BROADCAST`).
#[inline]
pub const fn is_spi_action_allowed_for_hwnd_broadcast(spi_action: u32) -> bool {
    spi_action != SPI_SETWORKAREA.0
}

/// Notifies Explorer's tray & shell windows directly via `SendNotifyMessageW` (0 ms wait, NEVER
/// `HWND_BROADCAST`) strictly during shell shutdown/restoration so Windows Explorer reclaims its
/// restored native desktop geometry cleanly.
pub(super) fn notify_explorer_workarea_nonblocking() {
    unsafe {
        for raw in find_all_tray_hwnds() {
            let tray = HWND(raw as *mut c_void);
            if !tray.0.is_null() && IsWindow(Some(tray)).as_bool() {
                let _ = SendNotifyMessageW(
                    tray,
                    WM_SETTINGCHANGE,
                    WPARAM(SPI_SETWORKAREA.0 as usize),
                    LPARAM(0),
                );
            }
        }
        let shell = GetShellWindow();
        if !shell.0.is_null() && IsWindow(Some(shell)).as_bool() {
            let _ = SendNotifyMessageW(
                shell,
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
        }
    }
}

/// Read-back verification report for a single monitor's `SPI_SETWORKAREA` call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorWorkAreaApplyReport {
    pub hmonitor: isize,
    pub is_primary: bool,
    pub monitor_rect: RECT,
    pub desired_work_rect: RECT,
    pub verified_work_rect: Option<RECT>,
    pub spi_ok: bool,
    pub verified_top_matches: bool,
    pub verified_bottom_matches: bool,
    pub retries: u8,
}

const MAX_WORKAREA_VERIFY_RETRIES: u8 = 2;

/// Applies `SPI_SETWORKAREA` for `target` under `PER_MONITOR_AWARE_V2` and immediately verifies
/// via `GetMonitorInfoW` that BOTH `mi.rcWork.top == target.desired_work_rect.top` AND
/// `mi.rcWork.bottom == target.desired_work_rect.bottom` (retrying up to 2 times and logging an
/// error diagnostic if kernel read-back still mismatches). Caller MUST hold
/// [`WorkAreaReentrancyGuard`] and `ThreadDpiAwarenessGuard::enter_per_monitor_v2()`.
fn apply_monitor_workarea_verified_inner(
    target: MonitorWorkAreaTarget,
) -> (MonitorWorkAreaApplyReport, bool) {
    let required_top = target.desired_work_rect.top;
    let required_bottom = target.desired_work_rect.bottom;
    let before = query_monitor_workarea(target.hmonitor);
    if before == Some(target.desired_work_rect) {
        return (
            MonitorWorkAreaApplyReport {
                hmonitor: target.hmonitor,
                is_primary: target.is_primary,
                monitor_rect: target.monitor_rect,
                desired_work_rect: target.desired_work_rect,
                verified_work_rect: before,
                spi_ok: true,
                verified_top_matches: true,
                verified_bottom_matches: true,
                retries: 0,
            },
            false,
        );
    }

    let mut spi_ok = false;
    let mut verified_work_rect = before;
    let mut verified_top_matches = false;
    let mut verified_bottom_matches = false;
    let mut retries = 0u8;

    for attempt in 0..=MAX_WORKAREA_VERIFY_RETRIES {
        retries = attempt;
        let mut rc = target.desired_work_rect;
        spi_ok = unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut rc as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();

        verified_work_rect = query_monitor_workarea(target.hmonitor);
        verified_top_matches = verified_work_rect.is_some_and(|w| w.top == required_top);
        verified_bottom_matches = verified_work_rect.is_some_and(|w| w.bottom == required_bottom);
        if spi_ok
            && verified_top_matches
            && verified_bottom_matches
            && verified_work_rect == Some(target.desired_work_rect)
        {
            break;
        }
        if attempt < MAX_WORKAREA_VERIFY_RETRIES {
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    if spi_ok {
        mark_workarea_modified();
        WORKAREA_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
    if !spi_ok || !verified_top_matches || !verified_bottom_matches {
        crate::logger::log_error(format!(
            "explorer_guard SPI_SETWORKAREA readback mismatch hmonitor=0x{:x} primary={} mon=({},{},{},{}) desired=({},{},{},{}) readback={:?} spi_ok={} top_ok={} bottom_ok={} retries={}",
            target.hmonitor,
            target.is_primary,
            target.monitor_rect.left,
            target.monitor_rect.top,
            target.monitor_rect.right,
            target.monitor_rect.bottom,
            target.desired_work_rect.left,
            target.desired_work_rect.top,
            target.desired_work_rect.right,
            target.desired_work_rect.bottom,
            verified_work_rect.map(|r| (r.left, r.top, r.right, r.bottom)),
            spi_ok,
            verified_top_matches,
            verified_bottom_matches,
            retries
        ));
    }

    (
        MonitorWorkAreaApplyReport {
            hmonitor: target.hmonitor,
            is_primary: target.is_primary,
            monitor_rect: target.monitor_rect,
            desired_work_rect: target.desired_work_rect,
            verified_work_rect,
            spi_ok,
            verified_top_matches,
            verified_bottom_matches,
            retries,
        },
        spi_ok,
    )
}

/// Enforces `work_rect` on the monitor identified by `hmonitor` via kernel `SPI_SETWORKAREA`
/// (`flags = 0`, under `PER_MONITOR_AWARE_V2`, with immediate `GetMonitorInfoW` top & bottom
/// verification and ZERO `HWND_BROADCAST`).
pub fn enforce_monitor_workarea(hmonitor: isize, work_rect: RECT) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if hmonitor == 0 || work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return false;
    }
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return true;
    };
    let _ = capture_original_workarea_once();
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mon_rc, is_primary) = if unsafe {
        GetMonitorInfoW(HMONITOR(hmonitor as *mut c_void), &mut mi).as_bool()
    } {
        (mi.rcMonitor, (mi.dwFlags & 1) != 0)
    } else {
        (work_rect, false)
    };
    let target = MonitorWorkAreaTarget {
        hmonitor,
        is_primary,
        monitor_rect: mon_rc,
        desired_work_rect: work_rect,
        menubar_px: (work_rect.top - mon_rc.top).max(1),
    };
    let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
    report.spi_ok && report.verified_top_matches && report.verified_bottom_matches
}

/// Enforces `work_rect` on the primary monitor via kernel `SystemParametersInfoW(SPI_SETWORKAREA)`
/// (`flags = 0`, under `PER_MONITOR_AWARE_V2`, with immediate `GetMonitorInfoW` read-back
/// verification and ZERO `HWND_BROADCAST`).
pub fn enforce_primary_workarea(work_rect: RECT) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return false;
    }
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return true;
    };
    let _ = capture_original_workarea_once();
    if query_primary_workarea() == Some(work_rect) {
        return true;
    }
    let primary_hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if !primary_hmon.is_invalid()
        && unsafe { GetMonitorInfoW(primary_hmon, &mut mi).as_bool() }
    {
        mi.rcMonitor
    } else {
        work_rect
    };
    let target = MonitorWorkAreaTarget {
        hmonitor: primary_hmon.0 as isize,
        is_primary: true,
        monitor_rect: mon_rc,
        desired_work_rect: work_rect,
        menubar_px: (work_rect.top - mon_rc.top).max(1),
    };
    let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
    report.spi_ok && report.verified_top_matches
}

/// Enforces per-monitor kernel `SPI_SETWORKAREA` (`flags = 0`, under `PER_MONITOR_AWARE_V2`,
/// ZERO `HWND_BROADCAST`) deducting ONLY each display's own DPI-scaled top MenuBar height across
/// EVERY attached monitor (primary + all secondary monitors) and verifies `rcWork.top` &
/// `rcWork.bottom` via `GetMonitorInfoW`.
pub fn apply_monitor_workareas(
    menubar_height_dip: f32,
    skip_fullscreen_monitors: &HashSet<isize>,
) -> Vec<MonitorWorkAreaApplyReport> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return Vec::new();
    };
    let _ = capture_original_workarea_once();
    let topology = crate::monitor_topology::MonitorTopology::enumerate_live();
    let mut reports = Vec::with_capacity(topology.len());

    for mon in topology.monitors() {
        if skip_fullscreen_monitors.contains(&mon.hmonitor) {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rc = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let visible_tray_top = query_visible_bottom_taskbar_top_on_monitor(&mon_rc);
        let menubar_px = compute_menubar_height_px_for_scale(menubar_height_dip, mon.metrics.scale);
        let work_top = t.saturating_add(menubar_px).min(b.saturating_sub(1));
        let work_bottom = match visible_tray_top {
            Some(tray_top) if tray_top > work_top && tray_top <= b => tray_top,
            _ => b,
        };
        let target = MonitorWorkAreaTarget {
            hmonitor: mon.hmonitor,
            is_primary: mon.is_primary,
            monitor_rect: mon_rc,
            desired_work_rect: RECT {
                left: l,
                top: work_top,
                right: r,
                bottom: work_bottom,
            },
            menubar_px,
        };
        let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
        reports.push(report);
    }

    reports
}

/// Enforces per-monitor kernel `SPI_SETWORKAREA` deducting ONLY the top MenuBar height on EVERY
/// attached display (primary AND all secondary monitors, under `PER_MONITOR_AWARE_V2`, respecting
/// each monitor's own DPI scale and virtual-desktop origin) and verifies every display via
/// `GetMonitorInfoW` (ZERO `HWND_BROADCAST`).
pub fn enforce_all_monitors_menubar_workarea_verified(
    height_dip: u32,
    skip_fullscreen_monitors: &[isize],
) -> Vec<MonitorWorkAreaApplyReport> {
    let skip_set: HashSet<isize> = skip_fullscreen_monitors.iter().copied().collect();
    apply_monitor_workareas(height_dip as f32, &skip_set)
}

/// One-shot kernel `SPI_SETWORKAREA` repair helper under `PER_MONITOR_AWARE_V2` (`flags = 0`,
/// ZERO `HWND_BROADCAST`, ZERO external window coordinate mutation).
pub fn guard_workarea_against_reset(
    height_dip: u32,
    fullscreen_monitors: &[isize],
) -> Vec<MonitorWorkAreaApplyReport> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if is_workarea_update_in_progress() {
        return Vec::new();
    }
    let topology = crate::monitor_topology::MonitorTopology::enumerate_live();
    let mut targets_to_repair = Vec::new();

    for mon in topology.monitors() {
        if fullscreen_monitors.contains(&mon.hmonitor) {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rc = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let visible_tray_top = query_visible_bottom_taskbar_top_on_monitor(&mon_rc);
        let target = compute_monitor_menubar_work_rect(mon, height_dip, visible_tray_top);
        let Some(current_work) = query_monitor_workarea(mon.hmonitor) else {
            continue;
        };
        let drift = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            current_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            false,
        );
        if drift.needs_reapply() {
            targets_to_repair.push(target);
        }
    }

    if targets_to_repair.is_empty() {
        return Vec::new();
    }

    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return Vec::new();
    };
    let _ = capture_original_workarea_once();

    let mut reports = Vec::with_capacity(targets_to_repair.len());
    for target in targets_to_repair {
        let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
        reports.push(report);
    }
    reports
}

/// Enforces per-monitor `SPI_SETWORKAREA` deducting ONLY the top MenuBar height on every
/// attached monitor (primary AND secondary: `top = mon.top + round(height_dip * dpi_scale)`,
/// `bottom = mon.bottom`). Returns the number of monitors updated or already aligned.
pub fn enforce_all_monitors_menubar_workarea(height_dip: u32) -> usize {
    let reports = enforce_all_monitors_menubar_workarea_verified(height_dip, &[]);
    reports
        .iter()
        .filter(|r| r.verified_top_matches || r.spi_ok)
        .count()
}

/// Pure helper computing the exact `SetWindowPos` rectangle `(x, y, width, height)` for a
/// currently maximized (`IsZoomed`) window so its visible DWM extended frame aligns flush with
/// `target_work` without clipping or leaving invisible-border margins around the edges.
pub fn compute_zoomed_window_pos_rect(
    target_work: RECT,
    window_rect: RECT,
    extended_frame_rect: Option<RECT>,
) -> (i32, i32, i32, i32) {
    const MAX_BORDER_INSET_PX: i32 = 24;
    let (inset_l, inset_t, inset_r, inset_b) = match extended_frame_rect {
        Some(ext) if ext.right > ext.left && ext.bottom > ext.top => (
            (ext.left - window_rect.left).clamp(0, MAX_BORDER_INSET_PX),
            (ext.top - window_rect.top).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.right - ext.right).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.bottom - ext.bottom).clamp(0, MAX_BORDER_INSET_PX),
        ),
        _ => (0, 0, 0, 0),
    };

    let left = target_work.left - inset_l;
    let top = target_work.top - inset_t;
    let right = target_work.right + inset_r;
    let bottom = target_work.bottom + inset_b;
    (left, top, (right - left).max(1), (bottom - top).max(1))
}

/// Immediately refreshes all currently visible, maximized (`IsZoomed != 0`) top-level application
/// windows on the primary monitor so they snap flush to `target_work`.
pub fn refresh_maximized_windows(target_work: RECT) -> usize {
    if target_work.right <= target_work.left || target_work.bottom <= target_work.top {
        return 0;
    }

    let primary_hmon = unsafe {
        MonitorFromPoint(
            POINT {
                x: target_work.left.saturating_add(1),
                y: target_work.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    refresh_maximized_windows_on_monitor(primary_hmon.0 as isize, target_work)
}

fn read_extended_frame_rect(hwnd: HWND) -> Option<RECT> {
    let mut ext_rc = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
    .then_some(ext_rc)
}

fn is_zoomed_window_fullscreen(
    hwnd: HWND,
    win_hmon: HMONITOR,
    win_rc: RECT,
    vis: RECT,
    style: u32,
    target_work: RECT,
) -> bool {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(win_hmon, &mut mi).as_bool() } {
        return false;
    }
    let d3d_fs = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        && {
            let fg = unsafe { GetForegroundWindow() };
            !fg.0.is_null() && unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } == win_hmon
        };
    let pre_work_top = if target_work.top > mi.rcMonitor.top {
        mi.rcMonitor.top
    } else {
        mi.rcWork.top
    };
    let menubar_px = (target_work.top - mi.rcMonitor.top).max(28);
    let _ = hwnd;
    crate::window_tracker::is_true_fullscreen_window_on_monitor(
        d3d_fs,
        (vis.left, vis.top, vis.right, vis.bottom),
        Some((win_rc.left, win_rc.top, win_rc.right, win_rc.bottom)),
        (
            mi.rcMonitor.left,
            mi.rcMonitor.top,
            mi.rcMonitor.right,
            mi.rcMonitor.bottom,
        ),
        pre_work_top,
        menubar_px,
        true,
        style,
    )
}

fn apply_zoomed_window_realign(
    hwnd: HWND,
    target_work: RECT,
    target_rect: (i32, i32, i32, i32),
    fallback_rc: RECT,
) -> bool {
    let _ = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            30,
            None,
        )
    };

    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let mut did_refresh = unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok()
        && unsafe { SetWindowPlacement(hwnd, &wp) }.is_ok();

    let after_vis = read_extended_frame_rect(hwnd).unwrap_or_else(|| {
        let mut raw_after = fallback_rc;
        let _ = unsafe { GetWindowRect(hwnd, &mut raw_after) };
        raw_after
    });

    let (x, y, w, h) = target_rect;
    if (after_vis.top < target_work.top.saturating_sub(2)
        || after_vis.bottom > target_work.bottom.saturating_add(2))
        && unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            )
        }
        .is_ok()
    {
        did_refresh = true;
    }

    did_refresh
}

/// Immediately refreshes all currently visible, maximized (`IsZoomed != 0`) top-level application
/// windows belonging to monitor `target_hmonitor` so they snap flush to `target_work`.
pub fn refresh_maximized_windows_on_monitor(target_hmonitor: isize, target_work: RECT) -> usize {
    if target_hmonitor == 0
        || target_work.right <= target_work.left
        || target_work.bottom <= target_work.top
    {
        return 0;
    }

    let current_pid = unsafe { GetCurrentProcessId() };

    struct RefreshCtx {
        current_pid: u32,
        target_hmon: isize,
        target_work: RECT,
        refreshed: usize,
    }

    unsafe extern "system" fn enum_zoomed_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut RefreshCtx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || !unsafe { IsZoomed(hwnd) }.as_bool()
        {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.current_pid {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let _ = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
        };
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 96];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
        let class_name = utf16_slice_to_string(&class_buf[..cls_len]);
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "XamlExplorerHostIslandWindow"
        ) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }

        let win_hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if win_hmon.is_invalid() || (win_hmon.0 as isize) != ctx.target_hmon {
            return BOOL(1);
        }

        let mut win_rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
            return BOOL(1);
        }
        let ext_opt = read_extended_frame_rect(hwnd);
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if (style & WS_CAPTION.0) == 0 {
            return BOOL(1);
        }
        let vis = ext_opt.unwrap_or(win_rc);
        if is_zoomed_window_fullscreen(hwnd, win_hmon, win_rc, vis, style, ctx.target_work) {
            return BOOL(1);
        }

        let target_rect @ (x, y, w, h) =
            compute_zoomed_window_pos_rect(ctx.target_work, win_rc, ext_opt);
        let already_inside_work = vis.top >= ctx.target_work.top.saturating_sub(1)
            && vis.bottom <= ctx.target_work.bottom.saturating_add(1);
        if win_rc.left == x
            && win_rc.top == y
            && (win_rc.right - win_rc.left) == w
            && (win_rc.bottom - win_rc.top) == h
            && already_inside_work
        {
            return BOOL(1);
        }

        if apply_zoomed_window_realign(hwnd, ctx.target_work, target_rect, win_rc) {
            ctx.refreshed += 1;
        }
        BOOL(1)
    }

    let mut ctx = RefreshCtx {
        current_pid,
        target_hmon: target_hmonitor,
        target_work,
        refreshed: 0,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_zoomed_proc),
            LPARAM(&mut ctx as *mut RefreshCtx as isize),
        );
    }
    ctx.refreshed
}

/// Hints the Windows Memory Manager to trim cold startup/teardown pages from the current process's
/// working set (`SetProcessWorkingSetSizeEx(GetCurrentProcess(), -1, -1, 0)`), returning unused
/// one-time initialization slabs (DX12 shader setup, DirectWrite font tables, ICU metadata) to the
/// OS standby list without capping active working-set growth.
pub fn trim_process_working_set() -> bool {
    unsafe {
        SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        )
        .is_ok()
    }
}
