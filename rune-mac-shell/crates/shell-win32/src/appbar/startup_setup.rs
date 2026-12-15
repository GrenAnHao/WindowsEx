//! One-shot multi-monitor per-MenuBar AppBar setup and interior-seam static work-area coordination.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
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
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, SystemParametersInfoW, WS_CAPTION,
};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, capture_original_workarea_once, compute_menubar_height_px_for_scale,
    mark_workarea_modified, refresh_maximized_windows_on_monitor, register_appbar_hwnd,
    unregister_appbar_hwnd,
};
use crate::monitor_topology::MonitorTopology;

use super::geometry::{
    PreExistingStartupAlignAction, WorkAreaReservationPolicy, apply_abm_query_and_setpos_with,
    compute_desired_workarea_for_monitor, compute_preexisting_startup_align_action,
    should_register_abm_appbar_for_monitor,
};
use super::startup_align::{
    PreExistingStartupSnapshot, PreExistingStartupWindow,
    claim_and_align_preexisting_for_active_epoch_with, hide_all_native_taskbars_exhaustively,
    read_window_extended_bounds_px, realign_preexisting_maximized_hwnd_once,
    shift_preexisting_floating_hwnd_once, snapshot_preexisting_startup_windows,
};
use super::subclass::{
    AbnReentrancyGuard, PerMonitorAppBarEntry, WM_MENUBAR_APPBAR_CALLBACK,
    active_workarea_policy, is_appbar_monitor_fullscreen, is_workarea_setup_aborted,
    menubar_appbar_registry, set_active_workarea_policy, unregister_menubar_appbar_hwnd,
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
    policy: WorkAreaReservationPolicy,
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

        let desired_top_px = if ctx.policy.reserve_top_menubar {
            menubar_px
        } else {
            0
        };
        let has_dock = ctx.policy.dock_monitor_hmon == mon.hmonitor
            || (ctx.policy.dock_monitor_hmon == 0 && mon.is_primary);
        let desired_bottom_px = if ctx.policy.reserve_bottom_dock && has_dock {
            ctx.policy.dock_reserve_px.max(0)
        } else {
            0
        };

        let already_registered = {
            let reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.entries_by_hwnd
                .get(&raw_hwnd)
                .is_some_and(|e| e.abm_registered)
        };

        let use_abm = should_register_abm_appbar_for_monitor(
            mon.is_primary,
            ctx.hide_native_taskbars,
        ) && ctx.policy.reserve_top_menubar;

        let mut abm_ok = already_registered && use_abm;
        if already_registered && !use_abm {
            unregister_menubar_appbar_hwnd(raw_hwnd);
        }
        if use_abm && !already_registered {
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
                if abm_ok && use_abm && !already_registered {
                    unregister_menubar_appbar_hwnd(raw_hwnd);
                }
                return false;
            }
            reg.entries_by_hwnd.insert(
                raw_hwnd,
                PerMonitorAppBarEntry {
                    hmonitor: mon.hmonitor,
                    is_primary: mon.is_primary,
                    mon_rect,
                    bar_rect,
                    desired_top_px,
                    desired_bottom_px,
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
    _pre_setup: &PreSetupMonitors,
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
        let mon_rect = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let mut desired = compute_desired_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            &ctx.policy,
        );
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        if !ctx.hide_native_taskbars {
            desired.bottom = mi.rcWork.bottom.min(desired.bottom).max(desired.top + 1);
        }
        if mi.rcWork != desired {
            let _wa_guard = crate::explorer_guard::WorkAreaReentrancyGuard::try_enter();
            let mut work_rect = desired;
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
                let _ = refresh_maximized_windows_on_monitor(mon.hmonitor, desired);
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
    if !ctx.policy.reserve_top_menubar || startup_snap.candidates.is_empty() {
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

/// Executes strict one-shot static multi-monitor WorkArea setup honoring [`WorkAreaReservationPolicy`].
///
/// Always ensures `bottom == mon.bottom` whenever `policy.reserve_bottom_dock == false` (and on
/// every display that does not host the Dock), and `top == mon.top` when
/// `policy.reserve_top_menubar == false`.
pub fn setup_monitor_workareas_once_with_policy(
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
    policy: WorkAreaReservationPolicy,
    stop_flag: Option<&AtomicBool>,
) -> SetupMonitorWorkAreasReport {
    let mut report = SetupMonitorWorkAreasReport {
        topology_epoch,
        ..Default::default()
    };
    if topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (policy.hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        report.aborted = true;
        return report;
    }

    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let _ = capture_original_workarea_once();
    let topology = MonitorTopology::enumerate_live();
    let pre_setup = capture_pre_setup_monitors(&topology, policy.menubar_height_dip);
    let startup_snap = if policy.reserve_top_menubar {
        snapshot_preexisting_startup_windows(&pre_setup.menubar_px_by_hmon)
    } else {
        PreExistingStartupSnapshot::default()
    };

    if policy.hide_native_taskbars {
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

    if !claim_topology_epoch_and_prune_stale(topology_epoch, menubar_hwnds_by_monitor) {
        report.aborted = true;
        return report;
    }
    set_active_workarea_policy(Some(policy));

    let ctx = SetupEpochContext {
        topology: &topology,
        topology_epoch,
        menubar_hwnds_by_monitor,
        menubar_height_dip: policy.menubar_height_dip,
        hide_native_taskbars: policy.hide_native_taskbars,
        policy,
        stop_flag,
    };

    let _setup_abn_guard = AbnReentrancyGuard::try_enter();
    if !register_per_monitor_appbar_entries(&ctx, &pre_setup, &startup_snap, &mut report)
        || (report.registered_appbars > 0 && !wait_for_interior_seam_settle(&ctx))
        || !apply_interior_seam_spi_fallback(&ctx, &pre_setup, &startup_snap, &mut report)
    {
        report.aborted = true;
        return report;
    }
    drop(_setup_abn_guard);

    if !align_preexisting_startup_windows(&ctx, &pre_setup, startup_snap, &mut report) {
        report.aborted = true;
        return report;
    }

    report
}

/// Backward-compatible entry point defaulting to `reserve_top_menubar = true, reserve_bottom_dock = false`.
pub fn setup_monitor_workareas_once(
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
    menubar_height_dip: u32,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> SetupMonitorWorkAreasReport {
    let policy = WorkAreaReservationPolicy {
        reserve_top_menubar: true,
        menubar_height_dip,
        reserve_bottom_dock: false,
        dock_monitor_hmon: 0,
        dock_reserve_px: 0,
        hide_native_taskbars,
    };
    setup_monitor_workareas_once_with_policy(
        topology_epoch,
        menubar_hwnds_by_monitor,
        policy,
        stop_flag,
    )
}

const WORKAREA_DRIFT_COOLDOWN_MS: u64 = 500;
static WORKAREA_DRIFT_EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
static LAST_WORKAREA_DRIFT_RECONCILE_MS: AtomicU64 = AtomicU64::new(0);
static DEBOUNCED_WORKAREA_DRIFT_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(crate) static WORKAREA_DRIFT_RECONCILE_CALLS: AtomicU64 = AtomicU64::new(0);

fn drift_now_ms() -> u64 {
    let start = WORKAREA_DRIFT_EPOCH.get_or_init(std::time::Instant::now);
    (start.elapsed().as_millis() as u64).max(1)
}

#[inline]
pub(super) fn should_skip_drift_reconcile_for_fullscreen(
    appbar_fs: bool,
    live_mode_fs: bool,
    fg_entering_or_active_fs: bool,
) -> bool {
    appbar_fs || live_mode_fs || fg_entering_or_active_fs
}

fn foreground_window_entering_fullscreen_on_monitor(target_hmon: isize, mon_rect: RECT) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null()
        || !unsafe { IsWindow(Some(fg)) }.as_bool()
        || !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
    {
        return false;
    }
    let fg_hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if fg_hmon.is_invalid() || (fg_hmon.0 as isize) != target_hmon {
        return false;
    }
    let mut raw_rc = RECT::default();
    if unsafe { GetWindowRect(fg, &mut raw_rc) }.is_err() {
        return false;
    }
    let frame_rc = read_window_extended_bounds_px(fg).map_or(raw_rc, |(_, ext_rc)| ext_rc);
    if frame_rc.top > mon_rect.top.saturating_add(1) {
        return false;
    }
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let is_standard_overhanging_zoomed = (style & WS_CAPTION.0) == WS_CAPTION.0
        && raw_rc.top <= mon_rect.top.saturating_sub(4);
    (style & WS_CAPTION.0) == 0 || !is_standard_overhanging_zoomed
}

/// Coalesced, debounced background check repairing `rcWork` drift (`500 ms` settle window).
///
/// Safe to invoke when native tray borrows release or on `WM_SETTINGCHANGE(SPI_SETWORKAREA)`
/// without running synchronously inside WinEvent hooks or fighting `F11` fullscreen transitions.
pub fn schedule_debounced_workarea_drift_check() {
    if !are_shell_taskbars_hidden() {
        return;
    }
    if DEBOUNCED_WORKAREA_DRIFT_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    if thread::Builder::new()
        .name("shell-win32-workarea-drift".into())
        .spawn(|| {
            struct ResetPending;
            impl Drop for ResetPending {
                fn drop(&mut self) {
                    DEBOUNCED_WORKAREA_DRIFT_PENDING.store(false, Ordering::Release);
                }
            }
            let _reset = ResetPending;
            thread::sleep(Duration::from_millis(WORKAREA_DRIFT_COOLDOWN_MS));
            reconcile_active_workareas_if_drifted();
        })
        .is_err()
    {
        DEBOUNCED_WORKAREA_DRIFT_PENDING.store(false, Ordering::Release);
    }
}

/// Repairs any monitor whose live kernel `rcWork` drifted from the currently active
/// [`WorkAreaReservationPolicy`] (for instance after Explorer transiently wakes `Shell_TrayWnd`
/// during a tray UIAutomation borrow and leaves a 48px bottom taskbar reservation behind).
pub fn reconcile_active_workareas_if_drifted() {
    #[cfg(test)]
    WORKAREA_DRIFT_RECONCILE_CALLS.fetch_add(1, Ordering::AcqRel);
    let Some(_wa_guard) = crate::explorer_guard::WorkAreaReentrancyGuard::try_enter() else {
        return;
    };
    let Some(policy) = active_workarea_policy() else {
        return;
    };
    if !policy.hide_native_taskbars || !are_shell_taskbars_hidden() {
        return;
    }
    let now_ms = drift_now_ms();
    let prev_ms = LAST_WORKAREA_DRIFT_RECONCILE_MS.load(Ordering::Acquire);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < WORKAREA_DRIFT_COOLDOWN_MS {
        return;
    }
    LAST_WORKAREA_DRIFT_RECONCILE_MS.store(now_ms, Ordering::Release);

    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let live_modes = crate::window_tracker::query_monitor_window_modes(&[]);
    let topology = MonitorTopology::enumerate_live();
    for mon in topology.monitors() {
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rect = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let appbar_fs = is_appbar_monitor_fullscreen(mon.hmonitor);
        let live_fs = live_modes
            .get(&mon.hmonitor)
            .is_some_and(|m| m.is_fullscreen());
        let fg_fs = foreground_window_entering_fullscreen_on_monitor(mon.hmonitor, mon_rect);
        if should_skip_drift_reconcile_for_fullscreen(appbar_fs, live_fs, fg_fs) {
            continue;
        }
        let desired = compute_desired_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            &policy,
        );
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        if mi.rcWork != desired {
            let mut work_rect = desired;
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
                let _ = refresh_maximized_windows_on_monitor(mon.hmonitor, desired);
            }
        }
    }
}