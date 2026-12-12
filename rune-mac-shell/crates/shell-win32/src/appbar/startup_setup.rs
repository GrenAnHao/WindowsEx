//! One-shot multi-monitor per-MenuBar AppBar setup and interior-seam static work-area coordination.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_SETPOS, APPBARDATA, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHAppBarMessage, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SPI_SETWORKAREA,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, SystemParametersInfoW,
};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, capture_original_workarea_once, compute_menubar_height_px_for_scale,
    mark_workarea_modified, register_appbar_hwnd, unregister_appbar_hwnd,
};
use crate::monitor_topology::MonitorTopology;

use super::geometry::{
    PreExistingStartupAlignAction, apply_abm_query_and_setpos_with,
    compute_preexisting_startup_align_action,
};
use super::startup_align::{
    PreExistingStartupSnapshot, PreExistingStartupWindow,
    claim_and_align_preexisting_for_active_epoch_with, hide_all_native_taskbars_exhaustively,
    read_window_extended_bounds_px, realign_preexisting_maximized_hwnd_once,
    shift_preexisting_floating_hwnd_once, snapshot_preexisting_startup_windows,
};
use super::subclass::{
    AbnReentrancyGuard, PerMonitorAppBarEntry, WM_MENUBAR_APPBAR_CALLBACK,
    is_appbar_monitor_fullscreen, is_workarea_setup_aborted, menubar_appbar_registry,
    unregister_menubar_appbar_hwnd,
};

const INTERIOR_SEAM_FALLBACK_DELAY_MS: u64 = 120;
/// Evaluates whether a pre-existing `IsZoomed` window is `TrueFullscreen` during Step 4 of
/// [`setup_monitor_workareas_once`] (immediately after silent `SPI_SETWORKAREA(flags = 0)` /
/// `ABM_SETPOS` updated kernel `mi.rcWork.top` before already-maximized windows were notified).
///
/// Uses `pre_setup_work_top` (`mi.rcWork.top` captured BEFORE `setup_monitor_workareas_once`
/// mutated `rcWork`) so a regular `Win+↑` maximized window (`IsZoomed && (raw.top <= mon.top - 4 ||
/// WS_THICKFRAME) && WS_CAPTION`) on an unreserved monitor (e.g. stacked bottom secondary
/// `y = 1440` or auto-hidden native taskbar) is accurately aligned rather than misclassified as
/// `TrueFullscreen`, while genuine `F11` / borderless / D3D fullscreen windows remain 100% untouched.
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
    crate::window_tracker::is_true_fullscreen_window_on_monitor(
        d3d_fullscreen_on_monitor,
        ext_rect,
        raw_window_rect,
        monitor_rect,
        pre_setup_work_top,
        menubar_px,
        is_zoomed,
        style,
    )
}

/// Summary report returned by [`setup_monitor_workareas_once`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SetupMonitorWorkAreasReport {
    pub topology_epoch: u64,
    pub aborted: bool,
    pub hidden_tray_count: usize,
    pub registered_appbars: usize,
    pub fallback_spi_monitors: usize,
    pub realigned_zoomed_windows: usize,
    pub realigned_floating_windows: usize,
}

struct SetupEpochContext<'a> {
    topology: &'a MonitorTopology,
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &'a [(isize, isize)],
    menubar_height_dip: u32,
    hide_native_taskbars: bool,
    stop_flag: Option<&'a AtomicBool>,
}

struct PreSetupMonitors {
    menubar_px_by_hmon: HashMap<isize, i32>,
    work_top_by_hmon: HashMap<isize, i32>,
}

struct StartupAlignRuntime<'a> {
    pre_setup_true_fs: &'a HashSet<isize>,
    d3d_fs_active: bool,
    fg_raw: isize,
    current_pid: u32,
}

fn capture_pre_setup_monitors(topology: &MonitorTopology, menubar_height_dip: u32) -> PreSetupMonitors {
    let mut menubar_px_by_hmon = HashMap::with_capacity(topology.len());
    let mut work_top_by_hmon = HashMap::with_capacity(topology.len());
    for mon in topology.monitors() {
        let px = compute_menubar_height_px_for_scale(menubar_height_dip as f32, mon.metrics.scale);
        menubar_px_by_hmon.insert(mon.hmonitor, px);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work_top = if mon.hmonitor != 0
            && unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() }
        {
            mi.rcWork.top
        } else {
            mon.metrics.work_rect_px.1
        };
        work_top_by_hmon.insert(mon.hmonitor, work_top);
    }
    PreSetupMonitors {
        menubar_px_by_hmon,
        work_top_by_hmon,
    }
}

fn claim_topology_epoch_and_prune_stale(
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
) -> bool {
    let active_mb_hwnds: HashSet<isize> = menubar_hwnds_by_monitor
        .iter()
        .filter_map(|&(_, hwnd)| (hwnd != 0).then_some(hwnd))
        .collect();
    let stale_hwnds_opt: Option<Vec<isize>> = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if topology_epoch < reg.topology_epoch {
            None
        } else {
            reg.topology_epoch = topology_epoch;
            reg.active_setup_epoch = topology_epoch;
            reg.abn_guard.reset_for_epoch(topology_epoch);
            reg.zoomed_once
                .prune_older_epochs(topology_epoch.saturating_sub(2));
            Some(
                reg.entries_by_hwnd
                    .keys()
                    .copied()
                    .filter(|h| !active_mb_hwnds.contains(h))
                    .collect(),
            )
        }
    };
    let Some(stale_hwnds) = stale_hwnds_opt else {
        return false;
    };
    for stale in stale_hwnds {
        unregister_menubar_appbar_hwnd(stale);
    }
    true
}

fn query_live_d3d_fullscreen_monitor() -> (bool, isize) {
    let live_d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        .unwrap_or(false);
    let live_fg_hmon = if live_d3d_fs_active {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() {
            unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize
        } else {
            0
        }
    } else {
        0
    };
    (live_d3d_fs_active, live_fg_hmon)
}

fn snap_menubar_hwnd_to_monitor_origin(hwnd: HWND, raw_hwnd: isize, hmonitor: isize, mon_rect: RECT) {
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
                hwnd,
                None,
                mon_rect.left,
                mon_rect.top,
                0,
                0,
                SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_NOSENDCHANGING
                    | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

fn register_per_monitor_appbar_entries(
    ctx: &SetupEpochContext<'_>,
    pre_setup: &PreSetupMonitors,
    startup_snap: &PreExistingStartupSnapshot,
    report: &mut SetupMonitorWorkAreasReport,
) -> bool {
    let (live_d3d_fs_active, live_fg_hmon) = query_live_d3d_fullscreen_monitor();
    for mon in ctx.topology.monitors() {
        if is_workarea_setup_aborted(ctx.topology_epoch, ctx.hide_native_taskbars, ctx.stop_flag) {
            return false;
        }
        let skip_for_fs = startup_snap
            .pre_setup_true_fullscreen_monitors
            .contains(&mon.hmonitor)
            || (live_d3d_fs_active && mon.hmonitor == live_fg_hmon)
            || (!startup_snap.monitors_with_candidates.contains(&mon.hmonitor)
                && is_appbar_monitor_fullscreen(mon.hmonitor));
        if skip_for_fs {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rect = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let menubar_px = pre_setup
            .menubar_px_by_hmon
            .get(&mon.hmonitor)
            .copied()
            .unwrap_or_else(|| {
                compute_menubar_height_px_for_scale(
                    ctx.menubar_height_dip as f32,
                    mon.metrics.scale,
                )
            });
        let bar_rect = RECT {
            left: mon_rect.left,
            top: mon_rect.top,
            right: mon_rect.right,
            bottom: mon_rect.top.saturating_add(menubar_px),
        };

        let mb_hwnd_raw = ctx
            .menubar_hwnds_by_monitor
            .iter()
            .find_map(|&(hmon, hwnd)| (hmon == mon.hmonitor && hwnd != 0).then_some(hwnd))
            .or_else(|| {
                mon.is_primary.then(|| {
                    ctx.menubar_hwnds_by_monitor
                        .iter()
                        .find_map(|&(hmon, hwnd)| (hmon == 0 && hwnd != 0).then_some(hwnd))
                })?
            });

        let Some(raw_hwnd) = mb_hwnd_raw else {
            continue;
        };
        let hwnd = HWND(raw_hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            continue;
        }

        // Verify independent MenuBar HWND sits at exact `(mon.left, mon.top)` (never `.max(0)`!).
        snap_menubar_hwnd_to_monitor_origin(hwnd, raw_hwnd, mon.hmonitor, mon_rect);

        let already_registered = {
            let reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.entries_by_hwnd
                .get(&raw_hwnd)
                .is_some_and(|e| e.abm_registered)
        };

        let mut abm_ok = already_registered;
        if !already_registered {
            register_appbar_hwnd(raw_hwnd);
            let mut new_abd = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                uCallbackMessage: WM_MENUBAR_APPBAR_CALLBACK,
                uEdge: ABE_TOP,
                rc: bar_rect,
                lParam: LPARAM(0),
            };
            abm_ok = unsafe { SHAppBarMessage(ABM_NEW, &mut new_abd) } != 0;
            if !abm_ok {
                unregister_appbar_hwnd(raw_hwnd);
            }
        }

        {
            let mut reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if reg.active_setup_epoch != ctx.topology_epoch {
                drop(reg);
                if abm_ok && !already_registered {
                    unregister_menubar_appbar_hwnd(raw_hwnd);
                }
                return false;
            }
            reg.entries_by_hwnd.insert(
                raw_hwnd,
                PerMonitorAppBarEntry {
                    hmonitor: mon.hmonitor,
                    mon_rect,
                    bar_rect,
                    menubar_px,
                    hide_native_taskbars: ctx.hide_native_taskbars,
                    abm_registered: abm_ok,
                },
            );
        }

        if abm_ok {
            let _ = apply_abm_query_and_setpos_with(
                hwnd,
                WM_MENUBAR_APPBAR_CALLBACK,
                bar_rect,
                |abd| unsafe {
                    let _ = SHAppBarMessage(ABM_QUERYPOS, abd);
                },
                |abd| unsafe {
                    let _ = SHAppBarMessage(ABM_SETPOS, abd);
                },
            );
            mark_workarea_modified();
            report.registered_appbars += 1;
        }
    }
    true
}

fn wait_for_interior_seam_settle(ctx: &SetupEpochContext<'_>) -> bool {
    let mut waited_ms = 0u64;
    while waited_ms < INTERIOR_SEAM_FALLBACK_DELAY_MS {
        if is_workarea_setup_aborted(ctx.topology_epoch, ctx.hide_native_taskbars, ctx.stop_flag) {
            return false;
        }
        let step = (INTERIOR_SEAM_FALLBACK_DELAY_MS - waited_ms).min(15);
        thread::sleep(Duration::from_millis(step));
        waited_ms += step;
    }
    !is_workarea_setup_aborted(ctx.topology_epoch, ctx.hide_native_taskbars, ctx.stop_flag)
}

fn apply_interior_seam_spi_fallback(
    ctx: &SetupEpochContext<'_>,
    pre_setup: &PreSetupMonitors,
    startup_snap: &PreExistingStartupSnapshot,
    report: &mut SetupMonitorWorkAreasReport,
) -> bool {
    let live_d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        .unwrap_or(false);
    let live_fg_hmon = if live_d3d_fs_active {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() {
            unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize
        } else {
            0
        }
    } else {
        0
    };
    for mon in ctx.topology.monitors() {
        if is_workarea_setup_aborted(ctx.topology_epoch, ctx.hide_native_taskbars, ctx.stop_flag) {
            return false;
        }
        let skip_for_fs = startup_snap
            .pre_setup_true_fullscreen_monitors
            .contains(&mon.hmonitor)
            || (live_d3d_fs_active && mon.hmonitor == live_fg_hmon)
            || (!startup_snap.monitors_with_candidates.contains(&mon.hmonitor)
                && is_appbar_monitor_fullscreen(mon.hmonitor));
        if skip_for_fs {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let menubar_px = pre_setup
            .menubar_px_by_hmon
            .get(&mon.hmonitor)
            .copied()
            .unwrap_or_else(|| {
                compute_menubar_height_px_for_scale(
                    ctx.menubar_height_dip as f32,
                    mon.metrics.scale,
                )
            });
        let required_top = t.saturating_add(menubar_px).min(b.saturating_sub(1));
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        let bottom_residual_claim = ctx.hide_native_taskbars && mi.rcWork.bottom < b.saturating_sub(2);
        if mi.rcWork.top < required_top || bottom_residual_claim {
            let mut work_rect = RECT {
                left: l,
                top: required_top,
                right: r,
                bottom: if ctx.hide_native_taskbars {
                    b
                } else {
                    mi.rcWork.bottom.max(required_top + 1)
                },
            };
            if unsafe {
                SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some(&mut work_rect as *mut RECT as *mut c_void),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_ok()
            {
                mark_workarea_modified();
                report.fallback_spi_monitors += 1;
            }
        }
    }
    true
}

fn align_single_startup_candidate(
    ctx: &SetupEpochContext<'_>,
    pre_setup: &PreSetupMonitors,
    runtime: &StartupAlignRuntime<'_>,
    item: PreExistingStartupWindow,
    report: &mut SetupMonitorWorkAreasReport,
) {
    let raw_hwnd = item.hwnd;
    let hwnd = HWND(raw_hwnd as *mut c_void);
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == runtime.current_pid {
        return;
    }
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return;
    }
    let hmon_id = hmon.0 as isize;
    if runtime.pre_setup_true_fs.contains(&hmon_id)
        || (runtime.d3d_fs_active && raw_hwnd == runtime.fg_raw)
        || (hmon_id != item.initial_hmon && is_appbar_monitor_fullscreen(hmon_id))
    {
        return;
    }
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
        return;
    }
    let Some(&menubar_px) = pre_setup.menubar_px_by_hmon.get(&hmon_id) else {
        return;
    };
    let Some((raw_rc, ext_rc)) = read_window_extended_bounds_px(hwnd) else {
        return;
    };
    let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let pre_setup_work_top = pre_setup
        .work_top_by_hmon
        .get(&hmon_id)
        .copied()
        .unwrap_or(mi.rcWork.top);
    let is_true_fs = is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
        runtime.d3d_fs_active && raw_hwnd == runtime.fg_raw,
        (ext_rc.left, ext_rc.top, ext_rc.right, ext_rc.bottom),
        Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        (
            mi.rcMonitor.left,
            mi.rcMonitor.top,
            mi.rcMonitor.right,
            mi.rcMonitor.bottom,
        ),
        pre_setup_work_top,
        menubar_px,
        is_zoomed && item.was_zoomed_before_setup,
        style,
    );
    let action = compute_preexisting_startup_align_action(
        is_zoomed,
        is_true_fs,
        style,
        ex_style,
        raw_rc,
        ext_rc,
        mi.rcMonitor,
        mi.rcWork,
        menubar_px,
    );
    match action {
        PreExistingStartupAlignAction::Skip => {}
        PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect,
            required_ext_top,
        } => {
            if claim_and_align_preexisting_for_active_epoch_with(
                raw_hwnd,
                ctx.topology_epoch,
                ctx.hide_native_taskbars,
                ctx.stop_flag,
                |target| {
                    realign_preexisting_maximized_hwnd_once(
                        HWND(target as *mut c_void),
                        target_raw_rect,
                        required_ext_top,
                    )
                },
            ) {
                report.realigned_zoomed_windows += 1;
            }
        }
        PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
            target_raw_rect,
            resize_height,
        } => {
            if claim_and_align_preexisting_for_active_epoch_with(
                raw_hwnd,
                ctx.topology_epoch,
                ctx.hide_native_taskbars,
                ctx.stop_flag,
                |target| {
                    shift_preexisting_floating_hwnd_once(
                        HWND(target as *mut c_void),
                        target_raw_rect,
                        resize_height,
                    )
                },
            ) {
                report.realigned_floating_windows += 1;
            }
        }
    }
}

fn align_preexisting_startup_windows(
    ctx: &SetupEpochContext<'_>,
    pre_setup: &PreSetupMonitors,
    startup_snap: PreExistingStartupSnapshot,
    report: &mut SetupMonitorWorkAreasReport,
) -> bool {
    if startup_snap.candidates.is_empty() {
        return true;
    }
    let runtime = StartupAlignRuntime {
        pre_setup_true_fs: &startup_snap.pre_setup_true_fullscreen_monitors,
        d3d_fs_active: unsafe { SHQueryUserNotificationState() }
            .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false),
        fg_raw: unsafe { GetForegroundWindow() }.0 as isize,
        current_pid: unsafe { GetCurrentProcessId() },
    };

    for item in startup_snap.candidates {
        if is_workarea_setup_aborted(ctx.topology_epoch, ctx.hide_native_taskbars, ctx.stop_flag) {
            return false;
        }
        align_single_startup_candidate(ctx, pre_setup, &runtime, item, report);
    }
    true
}

/// Executes strict one-shot static multi-monitor WorkArea setup for `topology_epoch`:
/// 1. Exhaustively hides `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` instances (registered in
///    `emergency_restore_all`);
/// 2. Verifies each monitor's independent top-level `MenuBar` `HWND` sits at exact
///    `(mon.rc_monitor.left, mon.rc_monitor.top)` (preserving negative-X left origins like `-1920`
///    and positive stacked origins like `1440` with zero `.max(0)` clamping);
/// 3. Locks `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, registers per-monitor `ABM_NEW` +
///    `ABM_QUERYPOS` + forced `abd.rc = bar_rect` + `ABM_SETPOS` on each `MenuBar` `HWND`, then
///    after a single `120 ms` one-shot delay silently applies `SPI_SETWORKAREA(flags = 0)` on any
///    monitor whose `mi.rcWork.top < mon.top + menubar_px` (e.g. interior shared top seam);
/// 4. Realigns pre-existing non-`TrueFullscreen` windows (both `IsZoomed` maximized windows and
///    floating/half-snapped windows whose visible top intrudes above `mon.top + menubar_px`),
///    guarded by `HashSet<(isize, u64)>` (`<= 1` per `(hwnd, topology_epoch)`) strictly outside
///    `menubar_appbar_registry`.
pub fn setup_monitor_workareas_once(
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
    menubar_height_dip: u32,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> SetupMonitorWorkAreasReport {
    let mut report = SetupMonitorWorkAreasReport {
        topology_epoch,
        ..Default::default()
    };
    if topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        report.aborted = true;
        return report;
    }

    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let _ = capture_original_workarea_once();
    let topology = MonitorTopology::enumerate_live();
    let pre_setup = capture_pre_setup_monitors(&topology, menubar_height_dip);

    // Snapshot pre-existing maximized + top-overlapping floating windows AND pre-existing genuine
    // TrueFullscreen monitors BEFORE mutating `rcWork`, preventing Frame-0 mid-setup fullscreen
    // misclassification races during the 120 ms settle delay.
    let startup_snap = snapshot_preexisting_startup_windows(&pre_setup.menubar_px_by_hmon);

    // 1. Wait for `TaskbarKeepHiddenGuard`'s initial `ABM_SETSTATE(ABS_AUTOHIDE)` if in flight,
    //    then hide primary `Shell_TrayWnd` and ALL `Shell_SecondaryTrayWnd` instances so Explorer
    //    cannot asynchronously wipe stacked secondary `rcWork` after our 120 ms fallback.
    if hide_native_taskbars {
        crate::explorer_guard::wait_for_native_taskbar_autohide_settled(
            Duration::from_millis(600),
            stop_flag,
        );
        if stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) || !are_shell_taskbars_hidden() {
            report.aborted = true;
            return report;
        }
        report.hidden_tray_count = hide_all_native_taskbars_exhaustively();
    }

    // Prune stale AppBar HWNDs that are no longer part of the active topology, and atomically
    // claim `active_setup_epoch = topology_epoch` (rejecting out-of-order older epochs).
    if !claim_topology_epoch_and_prune_stale(topology_epoch, menubar_hwnds_by_monitor) {
        report.aborted = true;
        return report;
    }

    let ctx = SetupEpochContext {
        topology: &topology,
        topology_epoch,
        menubar_hwnds_by_monitor,
        menubar_height_dip,
        hide_native_taskbars,
        stop_flag,
    };

    // Hold `AbnReentrancyGuard` across the entire `ABM_SETPOS` + `120 ms` settle + one-shot
    // `SPI_SETWORKAREA` window so self-echoed `ABN_POSCHANGED` messages arriving on the UI thread
    // before the 120 ms interior-seam fallback never consume the `<= 1` per-epoch retry budget.
    let _setup_abn_guard = AbnReentrancyGuard::try_enter();
    if !register_per_monitor_appbar_entries(&ctx, &pre_setup, &startup_snap, &mut report)
        || !wait_for_interior_seam_settle(&ctx)
        || !apply_interior_seam_spi_fallback(&ctx, &pre_setup, &startup_snap, &mut report)
    {
        report.aborted = true;
        return report;
    }
    drop(_setup_abn_guard);

    // 4. One-Shot startup alignment strictly for pre-existing non-`TrueFullscreen` windows (BOTH
    //    `IsZoomed` maximized windows and floating/half-snapped windows whose visible top edge
    //    intrudes above `mon.top + menubar_px`), capped at `<= 1` per `(hwnd, topology_epoch)` via
    //    `HashSet<(isize, u64)>` and executed strictly outside `menubar_appbar_registry` mutex.
    if !align_preexisting_startup_windows(&ctx, &pre_setup, startup_snap, &mut report) {
        report.aborted = true;
        return report;
    }

    report
}