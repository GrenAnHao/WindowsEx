//! Startup native taskbar hiding and one-shot pre-existing window alignment helpers.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    IsWindow, IsWindowVisible, IsZoomed, SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE,
    SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SetWindowPlacement,
    SetWindowPos, ShowWindow, ShowWindowAsync, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use crate::explorer_guard::{
    are_shell_taskbars_hidden, cloak_tray_hwnd_transparent, effective_zoomed_visible_rect,
    find_all_tray_hwnds, is_explorer_exe_hwnd, is_tracked_tray_hwnd,
    notify_tray_guard_display_change, query_monitor_info, read_window_raw_and_ext_rects,
    record_tracked_tray_hwnd, rect_tuple, register_hidden_hwnd,
    send_workarea_setting_change_and_placement_with, shell_owner_pid,
};
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::{
    is_screenshot_or_overlay_exe, is_shell_desktop_or_taskbar_class,
    is_true_fullscreen_window_on_monitor_with_policy, is_wallpaper_engine_or_lively_exe,
    query_process_exe_and_aumid, query_visible_external_pid, read_window_class,
};

use super::policy::{
    PreExistingStartupAlignAction, SetupMonitorWorkAreasReport, WorkAreaReservationPolicy,
    compute_menubar_height_px_for_scale, compute_preexisting_startup_align_action,
    is_appbar_monitor_fullscreen, is_preexisting_floating_overlap_candidate,
    is_workarea_setup_aborted, workarea_engine_state,
};
#[cfg(test)]
use super::policy::{PreExistingZoomedCandidate, try_claim_preexisting_zoomed_realign};

/// Evaluates whether a pre-existing `IsZoomed` window is `TrueFullscreen` during startup alignment
/// using `pre_setup_work_top` captured BEFORE kernel `SPI_SETWORKAREA` mutated `rcWork`.
///
/// Explicitly passes `menubar_workarea_established = false` so hot-plug (`epoch >= 2`) setup
/// evaluates each monitor's pre-setup state without being poisoned by an earlier epoch's global
/// establishment flag.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
    d3d_fullscreen_on_monitor: bool,
    ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
    pre_setup_work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    style: u32,
) -> bool {
    crate::window_tracker::is_true_fullscreen_window_on_monitor_with_policy(
        d3d_fullscreen_on_monitor,
        ext_rect,
        raw_window_rect,
        monitor_rect,
        (
            monitor_rect.0,
            pre_setup_work_top,
            monitor_rect.2,
            monitor_rect.3,
        ),
        menubar_px,
        is_zoomed,
        style,
        false,
    )
}

#[cfg(test)]
pub(super) fn claim_and_realign_zoomed_unlocked_with<F: FnOnce(isize) -> bool>(
    cand: PreExistingZoomedCandidate,
    align_fn: F,
) -> bool {
    let should = {
        let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
        try_claim_preexisting_zoomed_realign(&mut st.zoomed_once, cand)
    };
    should && align_fn(cand.hwnd)
}

#[cfg(test)]
pub(super) fn claim_and_realign_zoomed_for_active_epoch_with<F: FnOnce(isize) -> bool>(
    cand: PreExistingZoomedCandidate,
    hmon_id: isize,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool {
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
        || cand.topology_epoch == 0
    {
        return false;
    }
    let should = {
        let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
        st.active_setup_epoch == cand.topology_epoch
            && !(hmon_id != 0 && st.fullscreen_monitors.contains(&hmon_id))
            && try_claim_preexisting_zoomed_realign(&mut st.zoomed_once, cand)
    };
    should && align_fn(cand.hwnd)
}

/// Epoch-fenced claim-and-execute helper for one-shot startup alignment (`<= 1` per
/// `(hwnd, topology_epoch)`), dropping the state mutex BEFORE calling Win32 APIs.
pub(super) fn claim_and_align_preexisting_for_active_epoch_with<F: FnOnce(isize) -> bool>(
    raw_hwnd: isize,
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool {
    if raw_hwnd == 0
        || topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return false;
    }
    let should = {
        let mut st = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
        st.active_setup_epoch == topology_epoch && st.zoomed_once.try_claim(raw_hwnd, topology_epoch)
    };
    should && align_fn(raw_hwnd)
}

pub(super) fn hide_all_native_taskbars_exhaustively() -> usize {
    let mut hidden_count = 0usize;
    let mut newly_tracked_or_hid = false;
    for raw in find_all_tray_hwnds() {
        if raw == 0 {
            continue;
        }
        if !is_tracked_tray_hwnd(raw) {
            newly_tracked_or_hid = true;
        }
        record_tracked_tray_hwnd(raw);
        register_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        let _ = cloak_tray_hwnd_transparent(hwnd);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                hidden_count += 1;
                if IsWindowVisible(hwnd).as_bool() {
                    newly_tracked_or_hid = true;
                    let _ = ShowWindowAsync(hwnd, SW_HIDE);
                    let _ = SetWindowPos(
                        hwnd, None, 0, 0, 0, 0,
                        SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    );
                    if IsWindowVisible(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
        }
    }
    if newly_tracked_or_hid {
        notify_tray_guard_display_change();
    }
    hidden_count
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PreExistingStartupWindow {
    pub(super) hwnd: isize,
    pub(super) initial_hmon: isize,
    pub(super) was_zoomed_before_setup: bool,
}

#[derive(Debug, Default)]
pub(super) struct PreExistingStartupSnapshot {
    pub(super) candidates: Vec<PreExistingStartupWindow>,
    pub(super) monitors_with_candidates: HashSet<isize>,
    pub(super) pre_setup_true_fullscreen_monitors: HashSet<isize>,
}

pub(super) struct PreSetupMonitors {
    pub(super) menubar_px_by_hmon: HashMap<isize, i32>,
    pub(super) work_top_by_hmon: HashMap<isize, i32>,
}

struct StartupAlignRuntime<'a> {
    pre_setup_true_fs: &'a HashSet<isize>,
    d3d_fs_active: bool,
    fg_raw: isize,
    current_pid: u32,
}

pub(super) fn capture_pre_setup_monitors(
    topology: &MonitorTopology,
    menubar_height_dip: u32,
) -> PreSetupMonitors {
    let mut menubar_px_by_hmon = HashMap::with_capacity(topology.len());
    let mut work_top_by_hmon = HashMap::with_capacity(topology.len());
    for mon in topology.monitors() {
        let px = compute_menubar_height_px_for_scale(menubar_height_dip as f32, mon.metrics.scale);
        menubar_px_by_hmon.insert(mon.hmonitor, px);
        let work_top = query_monitor_info(mon.hmonitor).map_or(mon.metrics.work_rect_px.1, |mi| mi.rcWork.top);
        work_top_by_hmon.insert(mon.hmonitor, work_top);
    }
    PreSetupMonitors { menubar_px_by_hmon, work_top_by_hmon }
}

pub(super) fn snap_menubar_hwnd_to_monitor_origin(hwnd: HWND, raw_hwnd: isize, hmonitor: isize, mon_rect: RECT) {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return;
    }
    let mut mb_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut mb_rc) }.is_ok()
        && ((mb_rc.left - mon_rect.left).abs() > 1 || (mb_rc.top - mon_rect.top).abs() > 1)
    {
        crate::logger::log_warn(format!(
            "menubar HWND 0x{raw_hwnd:x} origin=({},{}) drifted from monitor 0x{:x} origin=({},{}); snapping without .max(0)",
            mb_rc.left, mb_rc.top, hmonitor, mon_rect.left, mon_rect.top
        ));
        unsafe {
            let _ = SetWindowPos(
                hwnd, None, mon_rect.left, mon_rect.top, 0, 0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

fn is_excluded_overlay_process(pid: u32) -> bool {
    query_process_exe_and_aumid(pid).0.as_deref().and_then(|p| p.to_str()).is_some_and(|exe| {
        is_screenshot_or_overlay_exe(exe) || is_wallpaper_engine_or_lively_exe(exe)
    })
}

#[inline]
fn is_d3d_exclusive_fullscreen() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

pub(super) fn snapshot_preexisting_startup_windows(
    menubar_px_by_hmon: &HashMap<isize, i32>,
    eligible_align_hmons: &HashSet<isize>,
) -> PreExistingStartupSnapshot {
    if eligible_align_hmons.is_empty() {
        return PreExistingStartupSnapshot::default();
    }
    struct ScanCtx<'a> {
        current_pid: u32,
        fg_raw: isize,
        d3d_fs_active: bool,
        menubar_px_by_hmon: &'a HashMap<isize, i32>,
        eligible_align_hmons: &'a HashSet<isize>,
        out: PreExistingStartupSnapshot,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx<'_>) };
        let raw = hwnd.0 as isize;
        let Some(pid) = (raw != 0).then(|| query_visible_external_pid(hwnd, ctx.current_pid)).flatten() else {
            return BOOL(1);
        };
        if is_shell_desktop_or_taskbar_class(&read_window_class(hwnd)) {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0
            || (ex_style & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)) == (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
        {
            return BOOL(1);
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let hmon_id = if hmon.is_invalid() { 0 } else { hmon.0 as isize };
        if !ctx.eligible_align_hmons.contains(&hmon_id) {
            return BOOL(1);
        }
        let Some(mi) = query_monitor_info(hmon_id) else {
            return BOOL(1);
        };
        let Some((raw_rc, ext_rc)) = read_window_raw_and_ext_rects(hwnd) else {
            return BOOL(1);
        };
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let mb_px = ctx.menubar_px_by_hmon.get(&hmon_id).copied().unwrap_or(28);
        let d3d_hit = ctx.d3d_fs_active && raw == ctx.fg_raw;
        let required_top = mi.rcMonitor.top.saturating_add(mb_px.max(1));
        let potentially_overlapping = is_zoomed
            || d3d_hit
            || (ext_rc.top < required_top.saturating_sub(1) && ext_rc.top >= mi.rcMonitor.top.saturating_sub(16));
        if !potentially_overlapping || is_excluded_overlay_process(pid) {
            return BOOL(1);
        }

        if is_true_fullscreen_window_on_monitor_with_policy(
            d3d_hit, rect_tuple(ext_rc), Some(rect_tuple(raw_rc)), rect_tuple(mi.rcMonitor),
            rect_tuple(mi.rcWork), mb_px, is_zoomed, style, false,
        ) {
            ctx.out.pre_setup_true_fullscreen_monitors.insert(hmon_id);
            return BOOL(1);
        }
        if is_zoomed || is_preexisting_floating_overlap_candidate(false, false, style, ex_style, ext_rc, mi.rcMonitor, mb_px) {
            ctx.out.candidates.push(PreExistingStartupWindow {
                hwnd: raw, initial_hmon: hmon_id, was_zoomed_before_setup: is_zoomed,
            });
            ctx.out.monitors_with_candidates.insert(hmon_id);
        }
        BOOL(1)
    }

    let mut ctx = ScanCtx {
        current_pid: unsafe { GetCurrentProcessId() },
        fg_raw: unsafe { GetForegroundWindow() }.0 as isize,
        d3d_fs_active: is_d3d_exclusive_fullscreen(),
        menubar_px_by_hmon,
        eligible_align_hmons,
        out: PreExistingStartupSnapshot::default(),
    };
    unsafe { let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx<'_> as isize)); }
    ctx.out
}

fn realign_preexisting_maximized_hwnd_once(
    h: HWND,
    target_raw_rect: RECT,
    required_ext_top: i32,
    send_setting_change: bool,
) -> bool {
    let (mut any_ok, wp_opt) =
        send_workarea_setting_change_and_placement_with(h, send_setting_change);
    let still_overlapping = |hwnd: HWND| {
        read_window_raw_and_ext_rects(hwnd).is_some_and(|(raw, ext)| {
            effective_zoomed_visible_rect(raw, ext).top < required_ext_top.saturating_sub(2)
        })
    };
    if !still_overlapping(h) {
        return any_ok;
    }
    let w = target_raw_rect.right.saturating_sub(target_raw_rect.left).max(1);
    let height = target_raw_rect.bottom.saturating_sub(target_raw_rect.top).max(1);
    if unsafe {
        SetWindowPos(
            h, None, target_raw_rect.left, target_raw_rect.top, w, height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        )
    }.is_ok() {
        any_ok = true;
    }
    if !still_overlapping(h) {
        return any_ok;
    }
    if let Some(wp) = wp_opt && unsafe { IsZoomed(h) }.as_bool() {
        let mut wp_restore = wp;
        wp_restore.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        let _ = unsafe { SetWindowPlacement(h, &wp_restore) };
        let mut wp_max = wp;
        wp_max.showCmd = SW_SHOWMAXIMIZED.0 as u32;
        if unsafe { SetWindowPlacement(h, &wp_max) }.is_ok() {
            any_ok = true;
        }
    }
    any_ok
}

fn shift_preexisting_floating_hwnd_once(h: HWND, target_raw_rect: RECT, resize_height: bool) -> bool {
    let w = target_raw_rect.right.saturating_sub(target_raw_rect.left).max(1);
    let height = target_raw_rect.bottom.saturating_sub(target_raw_rect.top).max(1);
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if !resize_height { flags |= SWP_NOSIZE; }
    unsafe { SetWindowPos(h, None, target_raw_rect.left, target_raw_rect.top, w, height, flags) }.is_ok()
}

fn align_single_startup_candidate(
    topology_epoch: u64,
    policy: WorkAreaReservationPolicy,
    stop_flag: Option<&AtomicBool>,
    pre_setup: &PreSetupMonitors,
    runtime: &StartupAlignRuntime<'_>,
    item: PreExistingStartupWindow,
    report: &mut SetupMonitorWorkAreasReport,
) {
    let raw_hwnd = item.hwnd;
    let hwnd = HWND(raw_hwnd as *mut c_void);
    let Some(pid) = query_visible_external_pid(hwnd, runtime.current_pid) else {
        return;
    };
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let hmon_id = if hmon.is_invalid() { 0 } else { hmon.0 as isize };
    if hmon_id == 0
        || runtime.pre_setup_true_fs.contains(&hmon_id)
        || (runtime.d3d_fs_active && raw_hwnd == runtime.fg_raw)
        || (hmon_id != item.initial_hmon && is_appbar_monitor_fullscreen(hmon_id))
    {
        return;
    }
    let (Some(mi), Some(&menubar_px), Some((raw_rc, ext_rc))) = (
        query_monitor_info(hmon_id),
        pre_setup.menubar_px_by_hmon.get(&hmon_id),
        read_window_raw_and_ext_rects(hwnd),
    ) else {
        return;
    };
    let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let pre_setup_work_top = pre_setup.work_top_by_hmon.get(&hmon_id).copied().unwrap_or(mi.rcWork.top);
    let is_true_fs = is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        runtime.d3d_fs_active && raw_hwnd == runtime.fg_raw,
        rect_tuple(ext_rc), Some(rect_tuple(raw_rc)), rect_tuple(mi.rcMonitor),
        pre_setup_work_top, menubar_px, is_zoomed && item.was_zoomed_before_setup, style,
    );
    match compute_preexisting_startup_align_action(
        is_zoomed, is_true_fs, style, ex_style, raw_rc, ext_rc, mi.rcMonitor, mi.rcWork, menubar_px,
    ) {
        PreExistingStartupAlignAction::Skip => {}
        PreExistingStartupAlignAction::RealignMaximized { target_raw_rect, required_ext_top } => {
            let is_explorer_win = shell_owner_pid().is_some_and(|sp| sp == pid) || is_explorer_exe_hwnd(hwnd);
            if claim_and_align_preexisting_for_active_epoch_with(
                raw_hwnd, topology_epoch, policy.hide_native_taskbars, stop_flag,
                |t| realign_preexisting_maximized_hwnd_once(HWND(t as *mut c_void), target_raw_rect, required_ext_top, !is_explorer_win),
            ) {
                report.realigned_zoomed_windows += 1;
            }
        }
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar { target_raw_rect, resize_height } => {
            if claim_and_align_preexisting_for_active_epoch_with(
                raw_hwnd, topology_epoch, policy.hide_native_taskbars, stop_flag,
                |t| shift_preexisting_floating_hwnd_once(HWND(t as *mut c_void), target_raw_rect, resize_height),
            ) {
                report.realigned_floating_windows += 1;
            }
        }
    }
}

pub(super) fn align_preexisting_startup_windows(
    topology_epoch: u64,
    policy: WorkAreaReservationPolicy,
    stop_flag: Option<&AtomicBool>,
    pre_setup: &PreSetupMonitors,
    startup_snap: PreExistingStartupSnapshot,
    report: &mut SetupMonitorWorkAreasReport,
) -> bool {
    if !policy.reserve_top_menubar || startup_snap.candidates.is_empty() {
        return true;
    }
    let runtime = StartupAlignRuntime {
        pre_setup_true_fs: &startup_snap.pre_setup_true_fullscreen_monitors,
        d3d_fs_active: is_d3d_exclusive_fullscreen(),
        fg_raw: unsafe { GetForegroundWindow() }.0 as isize,
        current_pid: unsafe { GetCurrentProcessId() },
    };
    for item in startup_snap.candidates {
        if is_workarea_setup_aborted(topology_epoch, policy.hide_native_taskbars, stop_flag) {
            return false;
        }
        align_single_startup_candidate(topology_epoch, policy, stop_flag, pre_setup, &runtime, item, report);
    }
    true
}
