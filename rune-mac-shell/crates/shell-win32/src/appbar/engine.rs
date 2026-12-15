//! Pure-kernel `SPI_SETWORKAREA(flags = 0)` multi-monitor WorkArea setup and debounced silent
//! drift repair (`0` AppBar `ABM_NEW` registrations, `0` `HWND_BROADCAST`, and `0` background
//! external window coordinate mutations).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::dpi::DisplayDescriptor;
use crate::explorer_guard::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, capture_original_workarea_once,
    mark_workarea_modified, query_monitor_info, set_kernel_workarea_silent,
};
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::{MonitorWindowMode, probe_foreground_window_mode};

use super::policy::{
    SetupMonitorWorkAreasReport, WorkAreaReservationPolicy, active_workarea_policy,
    compute_effective_workarea_for_monitor, is_appbar_monitor_fullscreen,
    is_workarea_setup_aborted, set_active_workarea_policy, set_menubar_workarea_established,
    should_enforce_policy_workarea, should_skip_drift_reconcile_for_fullscreen,
    workarea_engine_state,
};
use super::startup_align::{
    PreExistingStartupSnapshot, align_preexisting_startup_windows, capture_pre_setup_monitors,
    hide_all_native_taskbars_exhaustively, snap_menubar_hwnd_to_monitor_origin,
    snapshot_preexisting_startup_windows,
};

const WORKAREA_DRIFT_COOLDOWN_MS: u64 = 500;
static WORKAREA_DRIFT_EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
static LAST_WORKAREA_DRIFT_RECONCILE_MS: AtomicU64 = AtomicU64::new(0);
static DEBOUNCED_WORKAREA_DRIFT_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(crate) static WORKAREA_DRIFT_RECONCILE_CALLS: AtomicU64 = AtomicU64::new(0);

fn drift_now_ms() -> u64 {
    (WORKAREA_DRIFT_EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64).max(1)
}

fn claim_topology_epoch(topology_epoch: u64) -> bool {
    let mut state = workarea_engine_state().lock().unwrap_or_else(|e| e.into_inner());
    if topology_epoch < state.topology_epoch {
        return false;
    }
    state.topology_epoch = topology_epoch;
    state.active_setup_epoch = topology_epoch;
    state.zoomed_once.prune_older_epochs(topology_epoch.saturating_sub(2));
    true
}

#[inline]
fn monitor_rect(mon: &DisplayDescriptor) -> RECT {
    let (left, top, right, bottom) = mon.metrics.monitor_rect_px();
    RECT { left, top, right, bottom }
}

fn drifted_desired_workarea(mon: &DisplayDescriptor, policy: &WorkAreaReservationPolicy) -> Option<(RECT, RECT)> {
    let mon_rect = monitor_rect(mon);
    let mi = query_monitor_info(mon.hmonitor)?;
    let desired = compute_effective_workarea_for_monitor(
        mon_rect, mon.metrics.dpi, mon.hmonitor, mon.is_primary, mi.rcWork.bottom, policy,
    );
    (mi.rcWork != desired).then_some((mon_rect, desired))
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
    let d3d_fg_hmon = probe_foreground_window_mode(&[])
        .and_then(|(_, hmon, mode)| (mode == MonitorWindowMode::ExclusiveD3DFullscreen).then_some(hmon));
    let _wa_guard = WorkAreaReentrancyGuard::try_enter();

    for mon in topology.monitors() {
        if is_workarea_setup_aborted(topology_epoch, policy.hide_native_taskbars, stop_flag) {
            return false;
        }
        let skip_for_fs = startup_snap.pre_setup_true_fullscreen_monitors.contains(&mon.hmonitor)
            || d3d_fg_hmon == Some(mon.hmonitor)
            || (!startup_snap.monitors_with_candidates.contains(&mon.hmonitor)
                && is_appbar_monitor_fullscreen(mon.hmonitor));
        if skip_for_fs {
            continue;
        }
        let mon_rect = monitor_rect(mon);
        if let Some(raw_hwnd) =
            find_menubar_hwnd_for_monitor(menubar_hwnds_by_monitor, mon.hmonitor, mon.is_primary)
        {
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                snap_menubar_hwnd_to_monitor_origin(hwnd, raw_hwnd, mon.hmonitor, mon_rect);
            }
        }
        if let Some((_, desired)) = drifted_desired_workarea(mon, &policy)
            && set_kernel_workarea_silent(desired)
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

/// Coalesced, debounced background check repairing `rcWork` drift (`500 ms` settle window).
pub fn schedule_debounced_workarea_drift_check() {
    let Some(_) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return;
    };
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
    let mut fg_fs_opt: Option<Option<isize>> = None;
    for mon in MonitorTopology::enumerate_live().monitors() {
        let Some((_, desired)) = drifted_desired_workarea(mon, policy) else {
            continue;
        };
        let live_modes = live_modes_opt
            .get_or_insert_with(|| crate::window_tracker::query_monitor_window_modes(&[]));
        let fg_fs_hmon = *fg_fs_opt.get_or_insert_with(|| {
            probe_foreground_window_mode(&[]).and_then(|(_, h, m)| m.is_fullscreen().then_some(h))
        });
        let skip = should_skip_drift_reconcile_for_fullscreen(
            is_appbar_monitor_fullscreen(mon.hmonitor),
            live_modes.get(&mon.hmonitor).is_some_and(|m| m.is_fullscreen()),
            fg_fs_hmon == Some(mon.hmonitor),
        );
        if !skip && on_drifted(desired).is_break() {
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
    let Some(policy) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return;
    };
    let now_ms = drift_now_ms();
    let prev_ms = LAST_WORKAREA_DRIFT_RECONCILE_MS.load(Ordering::Acquire);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < WORKAREA_DRIFT_COOLDOWN_MS {
        return;
    }
    LAST_WORKAREA_DRIFT_RECONCILE_MS.store(now_ms, Ordering::Release);

    for_each_drifted_monitor(&policy, |desired| {
        if set_kernel_workarea_silent(desired) {
            mark_workarea_modified();
        }
        ControlFlow::Continue(())
    });
}
