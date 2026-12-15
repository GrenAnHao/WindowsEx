//! Pure-kernel `SPI_SETWORKAREA(flags = 0)` multi-monitor WorkArea setup and debounced silent
//! drift repair (`0` AppBar `ABM_NEW` registrations, `0` `HWND_BROADCAST`, and `0` background
//! external window coordinate mutations).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    SPI_SETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::explorer_guard::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, capture_original_workarea_once,
    mark_workarea_modified,
};
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::MonitorWindowMode;

use super::policy::{
    SetupMonitorWorkAreasReport, WorkAreaReservationPolicy, active_workarea_policy,
    compute_effective_workarea_for_monitor, compute_menubar_height_px_for_scale,
    is_appbar_monitor_fullscreen, is_workarea_setup_aborted, set_active_workarea_policy,
    set_menubar_workarea_established, should_enforce_policy_workarea,
    should_skip_drift_reconcile_for_fullscreen, workarea_engine_state,
};
use super::startup_align::{
    PreExistingStartupSnapshot, align_preexisting_startup_windows, capture_pre_setup_monitors,
    hide_all_native_taskbars_exhaustively, read_window_extended_bounds_px,
    snap_menubar_hwnd_to_monitor_origin, snapshot_preexisting_startup_windows,
};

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

fn claim_topology_epoch(topology_epoch: u64) -> bool {
    let mut state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if topology_epoch < state.topology_epoch {
        return false;
    }
    state.topology_epoch = topology_epoch;
    state.active_setup_epoch = topology_epoch;
    state
        .zoomed_once
        .prune_older_epochs(topology_epoch.saturating_sub(2));
    true
}

fn query_live_d3d_fullscreen_monitor() -> (bool, isize) {
    let live_d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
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

fn find_menubar_hwnd_for_monitor(
    menubar_hwnds_by_monitor: &[(isize, isize)],
    hmonitor: isize,
    is_primary: bool,
) -> Option<isize> {
    menubar_hwnds_by_monitor
        .iter()
        .find_map(|&(hmon, hwnd)| (hmon == hmonitor && hwnd != 0).then_some(hwnd))
        .or_else(|| {
            is_primary.then(|| {
                menubar_hwnds_by_monitor
                    .iter()
                    .find_map(|&(hmon, hwnd)| (hmon == 0 && hwnd != 0).then_some(hwnd))
            })?
        })
}

fn apply_kernel_workareas_all_monitors(
    topology: &MonitorTopology,
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
    policy: WorkAreaReservationPolicy,
    stop_flag: Option<&AtomicBool>,
    startup_snap: &PreExistingStartupSnapshot,
    report: &mut SetupMonitorWorkAreasReport,
) -> bool {
    let (live_d3d_fs_active, live_fg_hmon) = query_live_d3d_fullscreen_monitor();
    let _wa_guard = WorkAreaReentrancyGuard::try_enter();

    for mon in topology.monitors() {
        if is_workarea_setup_aborted(topology_epoch, policy.hide_native_taskbars, stop_flag) {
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
        if let Some(raw_hwnd) =
            find_menubar_hwnd_for_monitor(menubar_hwnds_by_monitor, mon.hmonitor, mon.is_primary)
        {
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                snap_menubar_hwnd_to_monitor_origin(hwnd, raw_hwnd, mon.hmonitor, mon_rect);
            }
        }

        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        let desired = compute_effective_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            mi.rcWork.bottom,
            &policy,
        );
        if mi.rcWork == desired {
            continue;
        }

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
            report.applied_spi_monitors += 1;
        }
    }
    true
}

/// Executes strict one-shot static multi-monitor pure-kernel `SPI_SETWORKAREA(flags = 0)` setup
/// honoring [`WorkAreaReservationPolicy`] (`0` `SHAppBarMessage(ABM_NEW)` registrations).
///
/// Updates [`set_menubar_workarea_established`] to `policy.reserve_top_menubar` upon completion.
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

    if !claim_topology_epoch(topology_epoch) {
        report.aborted = true;
        return report;
    }
    set_active_workarea_policy(Some(policy));

    if !apply_kernel_workareas_all_monitors(
        &topology,
        topology_epoch,
        menubar_hwnds_by_monitor,
        policy,
        stop_flag,
        &startup_snap,
        &mut report,
    ) || !align_preexisting_startup_windows(
        topology_epoch,
        policy,
        stop_flag,
        &pre_setup,
        startup_snap,
        &mut report,
    ) {
        report.aborted = true;
        return report;
    }

    set_menubar_workarea_established(policy.reserve_top_menubar);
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
    setup_monitor_workareas_once_with_policy(
        topology_epoch,
        menubar_hwnds_by_monitor,
        WorkAreaReservationPolicy {
            reserve_top_menubar: true,
            menubar_height_dip,
            reserve_bottom_dock: false,
            dock_monitor_hmon: 0,
            dock_reserve_px: 0,
            hide_native_taskbars,
        },
        stop_flag,
    )
}

fn foreground_window_entering_fullscreen_on_monitor(
    target_hmon: isize,
    mon_rect: RECT,
    work_top: i32,
    menubar_px: i32,
) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null()
        || !unsafe { IsWindow(Some(fg)) }.as_bool()
        || !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
    {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let mut class_buf = [0u16; 96];
    let cls_len = unsafe { GetClassNameW(fg, &mut class_buf) } as usize;
    let class_name = crate::utf16_slice_to_string(&class_buf[..cls_len]);
    if crate::window_tracker::is_shell_desktop_or_taskbar_class(&class_name) {
        return false;
    }
    let ex_style = unsafe { GetWindowLongPtrW(fg, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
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
    let ext_rc = read_window_extended_bounds_px(fg).map_or(raw_rc, |(_, ext)| ext);
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    let is_zoomed = unsafe { IsZoomed(fg) }.as_bool();
    let d3d_fs = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
    crate::window_tracker::is_true_fullscreen_window_on_monitor(
        d3d_fs,
        (ext_rc.left, ext_rc.top, ext_rc.right, ext_rc.bottom),
        Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
        (mon_rect.left, mon_rect.top, mon_rect.right, mon_rect.bottom),
        work_top,
        menubar_px,
        is_zoomed,
        style,
    )
}

fn should_skip_drift_monitor(
    hmonitor: isize,
    mon_rect: RECT,
    work_top: i32,
    menubar_px: i32,
    live_modes: &BTreeMap<isize, MonitorWindowMode>,
) -> bool {
    let appbar_fs = is_appbar_monitor_fullscreen(hmonitor);
    let live_fs = live_modes
        .get(&hmonitor)
        .is_some_and(|m| m.is_fullscreen());
    let fg_fs = foreground_window_entering_fullscreen_on_monitor(
        hmonitor, mon_rect, work_top, menubar_px,
    );
    should_skip_drift_reconcile_for_fullscreen(appbar_fs, live_fs, fg_fs)
}

/// Coalesced, debounced background check repairing `rcWork` drift (`500 ms` settle window).
pub fn schedule_debounced_workarea_drift_check() {
    let Some(policy) = active_workarea_policy() else {
        return;
    };
    if !should_enforce_policy_workarea(&policy) {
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

fn for_each_drifted_monitor<F>(policy: &WorkAreaReservationPolicy, mut on_drifted: F)
where
    F: FnMut(RECT) -> ControlFlow<()>,
{
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut live_modes_opt: Option<BTreeMap<isize, MonitorWindowMode>> = None;
    let topology = MonitorTopology::enumerate_live();
    for mon in topology.monitors() {
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rect = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let desired = compute_effective_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            mi.rcWork.bottom,
            policy,
        );
        if mi.rcWork == desired {
            continue;
        }
        let menubar_px = compute_menubar_height_px_for_scale(
            policy.menubar_height_dip as f32,
            mon.metrics.scale,
        );
        let live_modes = live_modes_opt
            .get_or_insert_with(|| crate::window_tracker::query_monitor_window_modes(&[]));
        if should_skip_drift_monitor(mon.hmonitor, mon_rect, mi.rcWork.top, menubar_px, live_modes) {
            continue;
        }
        if on_drifted(desired).is_break() {
            break;
        }
    }
}

/// Silently repairs any non-fullscreen monitor whose live kernel `rcWork` drifted from the active
/// [`WorkAreaReservationPolicy`] via `SPI_SETWORKAREA(flags = 0)`.
///
/// Strictly executes **0** external window coordinate mutations (`0` `SetWindowPlacement`, `0`
/// `SetWindowPos`, `0` `refresh_maximized_windows_on_monitor`, `0` `SHAppBarMessage`).
pub fn reconcile_active_workareas_if_drifted() {
    #[cfg(test)]
    WORKAREA_DRIFT_RECONCILE_CALLS.fetch_add(1, Ordering::AcqRel);
    let Some(_wa_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return;
    };
    let Some(policy) = active_workarea_policy() else {
        return;
    };
    if !should_enforce_policy_workarea(&policy) {
        return;
    }
    let now_ms = drift_now_ms();
    let prev_ms = LAST_WORKAREA_DRIFT_RECONCILE_MS.load(Ordering::Acquire);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < WORKAREA_DRIFT_COOLDOWN_MS {
        return;
    }
    LAST_WORKAREA_DRIFT_RECONCILE_MS.store(now_ms, Ordering::Release);

    for_each_drifted_monitor(&policy, |desired| {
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
        }
        ControlFlow::Continue(())
    });
}
