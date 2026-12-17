//! Multi-monitor WorkArea setup and debounced drift repair: primary-monitor top AppBar source
//! anchor + pure-kernel `SPI_SETWORKAREA(flags = 0)` across secondary displays, with surgical
//! recovery strictly for maximized windows intruding into reserved work-area edges.

use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::ops::ControlFlow;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::dpi::DisplayDescriptor;
use crate::explorer_guard::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, capture_original_workarea_once,
    is_native_tray_borrowed, is_workarea_update_in_progress, mark_workarea_modified,
    query_monitor_info, realign_intruding_maximized_windows_on_monitor, set_kernel_workarea_silent,
};
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::{MonitorWindowMode, probe_foreground_window_mode};

use super::policy::{
    SetupMonitorWorkAreasReport, WorkAreaReservationPolicy,
    active_workarea_policy, compute_desired_workarea_for_monitor,
    compute_effective_workarea_for_monitor, compute_menubar_height_px_for_scale,
    is_appbar_monitor_fullscreen, is_workarea_setup_aborted, set_active_workarea_policy,
    set_menubar_workarea_established, should_enforce_policy_workarea,
    should_run_startup_align_for_monitor, should_skip_drift_reconcile_for_fullscreen,
    workarea_engine_state,
};
use super::primary_abm::{
    primary_abm_needs_explorer_rebind, sync_primary_menubar_appbar,
    unregister_primary_menubar_appbar,
};
use super::startup_align::{
    PreExistingStartupSnapshot, align_preexisting_startup_windows, capture_pre_setup_monitors,
    hide_all_native_taskbars_exhaustively, snap_menubar_hwnd_to_monitor_origin,
    snapshot_preexisting_startup_windows,
};

const WORKAREA_DRIFT_SETTLE_MS: u64 = 160;
const WORKAREA_DRIFT_MAX_COALESCE_MS: u64 = 600;
const WORKAREA_DRIFT_COOLDOWN_MS: u64 = 500;
const WORKAREA_TRAY_BORROW_DEFER_MS: u64 = 200;
const MAX_TRAY_VISIBLE_DEFERS: u32 = 3;

#[derive(Default)]
struct TrailingDriftSchedule {
    first_event_ms: u64,
    deadline_ms: u64,
}

static WORKAREA_DRIFT_EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
static LAST_WORKAREA_DRIFT_RECONCILE_MS: AtomicU64 = AtomicU64::new(0);
static WORKAREA_DRIFT_WORKER_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORKAREA_DRIFT_SCHEDULE: OnceLock<Mutex<TrailingDriftSchedule>> = OnceLock::new();
static TRAY_VISIBLE_DEFER_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(test)]
pub(crate) static WORKAREA_DRIFT_RECONCILE_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(crate) fn swap_last_workarea_drift_reconcile_ms_for_test(val: u64) -> u64 {
    LAST_WORKAREA_DRIFT_RECONCILE_MS.swap(val, Ordering::AcqRel)
}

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

fn drifted_desired_workarea(mon: &DisplayDescriptor, policy: &WorkAreaReservationPolicy) -> Option<(RECT, RECT, RECT)> {
    let mon_rect = monitor_rect(mon);
    let mi = query_monitor_info(mon.hmonitor)?;
    let desired = compute_effective_workarea_for_monitor(
        mon_rect, mon.metrics.dpi, mon.hmonitor, mon.is_primary, mi.rcWork.bottom, policy,
    );
    (mi.rcWork != desired).then_some((mon_rect, mi.rcWork, desired))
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

#[inline]
fn primary_menubar_px(dpi: u32, policy: &WorkAreaReservationPolicy) -> i32 {
    let eff_dpi = if dpi == 0 { 96 } else { dpi };
    compute_menubar_height_px_for_scale(policy.menubar_height_dip as f32, eff_dpi as f32 / 96.0)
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

    if let Some(pri_mon) = topology.primary()
        && let Some(pri_hwnd) =
            find_menubar_hwnd_for_monitor(menubar_hwnds_by_monitor, pri_mon.hmonitor, true)
    {
        workarea_engine_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .primary_menubar_hwnd = pri_hwnd;
    }
    if !policy.reserve_top_menubar {
        unregister_primary_menubar_appbar();
    }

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
        let mut applied_abm = false;
        if let Some(raw_hwnd) =
            find_menubar_hwnd_for_monitor(menubar_hwnds_by_monitor, mon.hmonitor, mon.is_primary)
        {
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                snap_menubar_hwnd_to_monitor_origin(hwnd, raw_hwnd, mon.hmonitor, mon_rect);
                if mon.is_primary && policy.reserve_top_menubar {
                    applied_abm = sync_primary_menubar_appbar(
                        raw_hwnd,
                        mon.hmonitor,
                        mon.metrics.dpi,
                        mon_rect,
                        primary_menubar_px(mon.metrics.dpi, &policy),
                        &policy,
                    );
                }
            }
        }
        let mut applied_spi = false;
        if let Some((_, _, desired)) = drifted_desired_workarea(mon, &policy)
            && set_kernel_workarea_silent(desired)
        {
            mark_workarea_modified();
            applied_spi = true;
        }
        if applied_abm || applied_spi {
            report.applied_spi_monitors += 1;
        }
    }
    true
}

fn compute_eligible_startup_align_monitors(
    topology: &MonitorTopology,
    policy: &WorkAreaReservationPolicy,
) -> HashSet<isize> {
    if !policy.reserve_top_menubar {
        return HashSet::new();
    }
    let state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut eligible = HashSet::new();
    for mon in topology.monitors() {
        let mon_rect = monitor_rect(mon);
        let desired = compute_desired_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            policy,
        );
        if should_run_startup_align_for_monitor(
            state.aligned_monitors.get(&mon.hmonitor).copied(),
            mon_rect,
            desired.top,
        ) {
            eligible.insert(mon.hmonitor);
        }
    }
    eligible
}

fn record_established_startup_monitors(
    topology: &MonitorTopology,
    policy: &WorkAreaReservationPolicy,
    startup_snap: &PreExistingStartupSnapshot,
) {
    let live_monitors: HashSet<isize> = topology.monitors().iter().map(|m| m.hmonitor).collect();
    let d3d_fg_hmon = probe_foreground_window_mode(&[])
        .and_then(|(_, hmon, mode)| (mode == MonitorWindowMode::ExclusiveD3DFullscreen).then_some(hmon));
    let mut state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state
        .aligned_monitors
        .retain(|hmon, _| live_monitors.contains(hmon));
    state.drift_breaker.retain_monitors(&live_monitors);
    if !policy.reserve_top_menubar {
        state.aligned_monitors.clear();
        return;
    }
    for mon in topology.monitors() {
        let skip_for_fs = startup_snap
            .pre_setup_true_fullscreen_monitors
            .contains(&mon.hmonitor)
            || d3d_fg_hmon == Some(mon.hmonitor)
            || state.fullscreen_monitors.contains(&mon.hmonitor);
        if skip_for_fs {
            continue;
        }
        let mon_rect = monitor_rect(mon);
        let desired = compute_desired_workarea_for_monitor(
            mon_rect,
            mon.metrics.dpi,
            mon.hmonitor,
            mon.is_primary,
            policy,
        );
        state
            .aligned_monitors
            .insert(mon.hmonitor, (mon_rect, desired.top));
    }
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
    let eligible_align_hmons = compute_eligible_startup_align_monitors(&topology, &policy);
    let startup_snap = if policy.reserve_top_menubar && !eligible_align_hmons.is_empty() {
        snapshot_preexisting_startup_windows(&pre_setup.menubar_px_by_hmon, &eligible_align_hmons)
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
        PreExistingStartupSnapshot {
            candidates: startup_snap.candidates,
            monitors_with_candidates: startup_snap.monitors_with_candidates,
            pre_setup_true_fullscreen_monitors: startup_snap
                .pre_setup_true_fullscreen_monitors
                .clone(),
        },
        &mut report,
    ) {
        report.aborted = true;
        return report;
    }

    let fs_snap = PreExistingStartupSnapshot {
        candidates: Vec::new(),
        monitors_with_candidates: HashSet::new(),
        pre_setup_true_fullscreen_monitors: startup_snap.pre_setup_true_fullscreen_monitors,
    };
    record_established_startup_monitors(&topology, &policy, &fs_snap);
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

fn drift_schedule_state() -> &'static Mutex<TrailingDriftSchedule> {
    WORKAREA_DRIFT_SCHEDULE.get_or_init(|| Mutex::new(TrailingDriftSchedule::default()))
}

/// Computes a bounded trailing-edge debounce deadline in ms so clustered OS signals coalesce up
/// to `max_coalesce_ms` after `first_event_ms` without pulling an already-later deadline earlier.
pub(crate) fn compute_trailing_drift_deadline_ms(
    now_ms: u64,
    first_event_ms: u64,
    cur_deadline_ms: u64,
    delay_ms: u64,
    max_coalesce_ms: u64,
) -> u64 {
    let target = now_ms.saturating_add(delay_ms.max(25));
    let cap = first_event_ms.saturating_add(max_coalesce_ms);
    target.min(cap).max(cur_deadline_ms)
}

fn record_pending_drift_deadline(delay_ms: u64) {
    let now_ms = drift_now_ms();
    let mut sched = drift_schedule_state().lock().unwrap_or_else(|e| e.into_inner());
    if sched.deadline_ms == 0 || sched.first_event_ms == 0 {
        sched.first_event_ms = now_ms;
    }
    sched.deadline_ms = compute_trailing_drift_deadline_ms(
        now_ms,
        sched.first_event_ms,
        sched.deadline_ms,
        delay_ms,
        WORKAREA_DRIFT_MAX_COALESCE_MS,
    );
}

pub(crate) fn schedule_workarea_drift_check_after_ms(delay_ms: u64) {
    if active_workarea_policy().filter(should_enforce_policy_workarea).is_none()
        || crate::window_tracker::is_screenshot_overlay_active_hint()
    {
        return;
    }
    record_pending_drift_deadline(delay_ms);
    if WORKAREA_DRIFT_WORKER_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    if thread::Builder::new()
        .name("shell-win32-workarea-drift".into())
        .spawn(|| {
            struct WorkerGuard;
            impl Drop for WorkerGuard {
                fn drop(&mut self) {
                    WORKAREA_DRIFT_WORKER_ACTIVE.store(false, Ordering::Release);
                }
            }
            let _guard = WorkerGuard;
            loop {
                let now_ms = drift_now_ms();
                let remaining_ms = {
                    let mut sched = drift_schedule_state().lock().unwrap_or_else(|e| e.into_inner());
                    if sched.deadline_ms == 0 {
                        0
                    } else if now_ms < sched.deadline_ms {
                        sched.deadline_ms.saturating_sub(now_ms)
                    } else {
                        *sched = TrailingDriftSchedule::default();
                        u64::MAX
                    }
                };
                if remaining_ms == 0 {
                    WORKAREA_DRIFT_WORKER_ACTIVE.store(false, Ordering::Release);
                    let has_pending = drift_schedule_state()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .deadline_ms
                        != 0;
                    if !has_pending
                        || WORKAREA_DRIFT_WORKER_ACTIVE
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                    {
                        break;
                    }
                    continue;
                }
                if remaining_ms == u64::MAX {
                    reconcile_active_workareas_if_drifted();
                    continue;
                }
                thread::sleep(Duration::from_millis(remaining_ms.clamp(1, WORKAREA_DRIFT_MAX_COALESCE_MS)));
            }
        })
        .is_err()
    {
        WORKAREA_DRIFT_WORKER_ACTIVE.store(false, Ordering::Release);
    }
}

#[inline]
fn is_monitor_in_drift_backoff(hmonitor: isize, now_ms: u64) -> bool {
    workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drift_breaker
        .remaining_backoff_ms(hmonitor, now_ms)
        > 0
}

/// Read-only `0-EnumWindows` check returning `true` when any non-fullscreen monitor's live
/// kernel `rcWork` drifted away from the active [`WorkAreaReservationPolicy`].
pub fn is_active_workarea_drifted_fast() -> bool {
    if is_workarea_update_in_progress()
        || is_native_tray_borrowed()
        || crate::window_tracker::is_screenshot_overlay_active_hint()
        || crate::window_tracker::is_effective_drag_active()
    {
        return false;
    }
    let Some(policy) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return false;
    };
    let now_ms = drift_now_ms();
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let need_primary_rebind = primary_abm_needs_explorer_rebind(&policy);
    let mut aligned_hmons = Vec::new();
    let mut any_drifted = false;
    for mon in MonitorTopology::enumerate_live().monitors() {
        if is_appbar_monitor_fullscreen(mon.hmonitor) {
            continue;
        }
        if drifted_desired_workarea(mon, &policy).is_some()
            || (mon.is_primary && need_primary_rebind)
        {
            if !is_monitor_in_drift_backoff(mon.hmonitor, now_ms) {
                any_drifted = true;
            }
        } else {
            aligned_hmons.push(mon.hmonitor);
        }
    }
    if !aligned_hmons.is_empty() {
        let mut state = workarea_engine_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for hmon in aligned_hmons {
            state.drift_breaker.note_aligned(hmon);
        }
    }
    any_drifted
}

/// Fast path notified by window-ecology probes when an already-retrieved `MONITORINFO` reveals
/// `rcWork.top` reset to `<= mon.top + 1` (`0` extra Win32 calls when aligned or fullscreen).
pub(crate) fn notify_observed_monitor_workarea(hmonitor: isize, mon_top: i32, work_top: i32) {
    if hmonitor == 0
        || work_top > mon_top.saturating_add(1)
        || is_workarea_update_in_progress()
        || crate::window_tracker::is_screenshot_overlay_active_hint()
        || crate::window_tracker::is_effective_drag_active()
        || is_appbar_monitor_fullscreen(hmonitor)
        || is_monitor_in_drift_backoff(hmonitor, drift_now_ms())
    {
        return;
    }
    let Some(policy) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return;
    };
    if policy.reserve_top_menubar {
        schedule_workarea_drift_check_after_ms(WORKAREA_DRIFT_SETTLE_MS);
    }
}

/// Coalesced, debounced background check repairing `rcWork` drift (`90 ms` settle window).
pub fn schedule_debounced_workarea_drift_check() {
    schedule_workarea_drift_check_after_ms(WORKAREA_DRIFT_SETTLE_MS);
}

fn for_each_drifted_monitor<F>(policy: &WorkAreaReservationPolicy, mut on_drifted: F)
where
    F: FnMut(&DisplayDescriptor, RECT, RECT, bool) -> ControlFlow<()>,
{
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let need_primary_rebind = primary_abm_needs_explorer_rebind(policy);
    let mut live_modes_opt: Option<BTreeMap<isize, MonitorWindowMode>> = None;
    let mut fg_fs_opt: Option<Option<isize>> = None;
    for mon in MonitorTopology::enumerate_live().monitors() {
        let drift_opt = drifted_desired_workarea(mon, policy);
        let mon_needs_rebind = mon.is_primary && need_primary_rebind;
        let (pre_work, desired) = match drift_opt {
            Some((_, pre_w, des)) => (pre_w, des),
            None if mon_needs_rebind => {
                let Some(mi) = query_monitor_info(mon.hmonitor) else {
                    continue;
                };
                let des = compute_effective_workarea_for_monitor(
                    monitor_rect(mon),
                    mon.metrics.dpi,
                    mon.hmonitor,
                    mon.is_primary,
                    mi.rcWork.bottom,
                    policy,
                );
                (mi.rcWork, des)
            }
            None => continue,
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
        if !skip && on_drifted(mon, pre_work, desired, drift_opt.is_some()).is_break() {
            break;
        }
    }
}

/// Repairs any non-fullscreen monitor whose live kernel `rcWork` drifted from the active
/// [`WorkAreaReservationPolicy`] (or whose primary top AppBar needs Explorer re-registration),
/// surgically realigning strictly those maximized windows that intruded into the reserved strip.
///
/// Defers cleanly across active `with_native_tray_borrow`, window drags, and fullscreen
/// screenshot/screen-recording yield sessions, and halts cleanly when a monitor trips the
/// contestation circuit breaker (without auto-rearming periodic wakeups).
pub fn reconcile_active_workareas_if_drifted() {
    #[cfg(test)]
    WORKAREA_DRIFT_RECONCILE_CALLS.fetch_add(1, Ordering::AcqRel);
    let Some(_wa_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return;
    };
    let Some(policy) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return;
    };
    if crate::window_tracker::is_screenshot_overlay_active_hint() {
        return;
    }
    if is_native_tray_borrowed() || crate::window_tracker::is_effective_drag_active() {
        schedule_workarea_drift_check_after_ms(WORKAREA_TRAY_BORROW_DEFER_MS);
        return;
    }
    if policy.hide_native_taskbars && crate::explorer_guard::any_tracked_tray_visible() {
        let defers = TRAY_VISIBLE_DEFER_COUNT.fetch_add(1, Ordering::AcqRel);
        if defers < MAX_TRAY_VISIBLE_DEFERS {
            schedule_workarea_drift_check_after_ms(WORKAREA_TRAY_BORROW_DEFER_MS);
            return;
        }
    }
    TRAY_VISIBLE_DEFER_COUNT.store(0, Ordering::Release);
    let now_ms = drift_now_ms();
    let prev_ms = LAST_WORKAREA_DRIFT_RECONCILE_MS.load(Ordering::Acquire);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < WORKAREA_DRIFT_COOLDOWN_MS {
        let remaining = WORKAREA_DRIFT_COOLDOWN_MS.saturating_sub(now_ms.saturating_sub(prev_ms));
        schedule_workarea_drift_check_after_ms(remaining.max(25));
        return;
    }
    LAST_WORKAREA_DRIFT_RECONCILE_MS.store(now_ms, Ordering::Release);

    let pri_hwnd = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .primary_menubar_hwnd;

    for_each_drifted_monitor(&policy, |mon, pre_work, desired, had_workarea_drift| {
        let hmon = mon.hmonitor;
        let (allowed, trip_backoff_ms) = {
            let mut state = workarea_engine_state()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state
                .drift_breaker
                .allow_drift_repair_with_backoff(hmon, desired, now_ms)
        };
        if !allowed {
            if let Some(backoff_ms) = trip_backoff_ms {
                crate::logger::log_warn(format!(
                    "workarea drift circuit breaker tripped for hmon=0x{hmon:x}; pausing repair for {backoff_ms} ms"
                ));
                crate::logger::log_event(
                    "workarea_contest",
                    format!(
                        "hmon=0x{hmon:x} backoff_ms={backoff_ms} pre=({},{},{},{}) desired=({},{},{},{})",
                        pre_work.left,
                        pre_work.top,
                        pre_work.right,
                        pre_work.bottom,
                        desired.left,
                        desired.top,
                        desired.right,
                        desired.bottom
                    ),
                );
            }
            return ControlFlow::Continue(());
        }
        let vertical_intrusion = had_workarea_drift
            && ((policy.reserve_top_menubar && pre_work.top < desired.top)
                || (policy.reserve_bottom_dock && pre_work.bottom > desired.bottom));
        let mut repaired = false;
        if mon.is_primary && policy.reserve_top_menubar && pri_hwnd != 0 {
            repaired |= sync_primary_menubar_appbar(
                pri_hwnd,
                hmon,
                mon.metrics.dpi,
                monitor_rect(mon),
                primary_menubar_px(mon.metrics.dpi, &policy),
                &policy,
            );
        }
        if drifted_desired_workarea(mon, &policy).is_some() && set_kernel_workarea_silent(desired) {
            repaired = true;
        }
        if repaired {
            mark_workarea_modified();
            let post_work = query_monitor_info(hmon).map(|mi| mi.rcWork);
            let workarea_stuck = post_work.is_some_and(|post| {
                (!policy.reserve_top_menubar || post.top >= desired.top.saturating_sub(1))
                    && (!policy.reserve_bottom_dock || post.bottom <= desired.bottom.saturating_add(1))
            });
            if !workarea_stuck {
                let trip_ms = {
                    let mut state = workarea_engine_state()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    state.drift_breaker.trip_immediately(hmon, desired, now_ms)
                };
                if let Some(wait_ms) = trip_ms {
                    crate::logger::log_warn(format!(
                        "workarea SPI_SETWORKAREA did not stick for hmon=0x{hmon:x}; pausing repair for {wait_ms} ms"
                    ));
                    crate::logger::log_event(
                        "workarea_contest",
                        format!(
                            "reason=spi_not_stuck hmon=0x{hmon:x} backoff_ms={wait_ms} pre=({},{},{},{}) desired=({},{},{},{})",
                            pre_work.left,
                            pre_work.top,
                            pre_work.right,
                            pre_work.bottom,
                            desired.left,
                            desired.top,
                            desired.right,
                            desired.bottom
                        ),
                    );
                }
                return ControlFlow::Continue(());
            }
            let realigned = if vertical_intrusion
                && !crate::window_tracker::is_effective_drag_active()
            {
                realign_intruding_maximized_windows_on_monitor(hmon, desired)
            } else {
                0
            };
            crate::logger::log_event(
                "workarea_drift",
                format!(
                    "repaired hmon=0x{hmon:x} pre=({},{},{},{}) desired=({},{},{},{}) realigned_zoomed={realigned}",
                    pre_work.left,
                    pre_work.top,
                    pre_work.right,
                    pre_work.bottom,
                    desired.left,
                    desired.top,
                    desired.right,
                    desired.bottom
                ),
            );
        }
        ControlFlow::Continue(())
    });
}
