//! Background anti-drift detection and reconciliation for per-monitor MenuBar `rcWork` and
//! maximized windows (including transient `Shell_TrayWnd` wakes and `ABN_POSCHANGED` caps).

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
use windows::Win32::UI::Shell::{
    ABM_QUERYPOS, ABM_SETPOS, QUNS_RUNNING_D3D_FULL_SCREEN, SHAppBarMessage,
    SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    SPI_SETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, compute_menubar_height_px_for_scale, mark_workarea_modified,
    refresh_maximized_windows_on_monitor,
};
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::MonitorWindowMode;

use super::geometry::{
    WorkAreaReservationPolicy, apply_abm_query_and_setpos_with,
    compute_desired_workarea_for_monitor,
};
use super::startup_align::read_window_extended_bounds_px;
use super::subclass::{
    AbnReentrancyGuard, WM_MENUBAR_APPBAR_CALLBACK, active_workarea_policy,
    is_appbar_monitor_fullscreen, menubar_appbar_registry,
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

#[inline]
pub(super) fn should_skip_drift_reconcile_for_fullscreen(
    appbar_fs: bool,
    live_mode_fs: bool,
    fg_entering_or_active_fs: bool,
) -> bool {
    appbar_fs || live_mode_fs || fg_entering_or_active_fs
}

#[inline]
pub(super) fn should_enforce_policy_workarea(policy: &WorkAreaReservationPolicy) -> bool {
    (policy.hide_native_taskbars && are_shell_taskbars_hidden())
        || (!policy.hide_native_taskbars && policy.reserve_top_menubar)
}

#[inline]
pub(super) fn compute_expected_drift_workarea(
    mon_rect: RECT,
    dpi: u32,
    hmonitor: isize,
    is_primary: bool,
    current_work_bottom: i32,
    policy: &WorkAreaReservationPolicy,
) -> RECT {
    let mut desired =
        compute_desired_workarea_for_monitor(mon_rect, dpi, hmonitor, is_primary, policy);
    if !policy.hide_native_taskbars {
        desired.bottom = current_work_bottom
            .min(desired.bottom)
            .max(desired.top.saturating_add(1));
    }
    desired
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
        .get_key_value(&hmonitor)
        .is_some_and(|(_, m)| m.is_fullscreen());
    let fg_fs = foreground_window_entering_fullscreen_on_monitor(
        hmonitor, mon_rect, work_top, menubar_px,
    );
    should_skip_drift_reconcile_for_fullscreen(appbar_fs, live_fs, fg_fs)
}

fn lookup_registered_primary_appbar(hmonitor: isize) -> Option<(HWND, RECT)> {
    let reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.entries_by_hwnd.iter().find_map(|(&raw_hwnd, entry)| {
        (entry.hmonitor == hmonitor && entry.is_primary && entry.abm_registered)
            .then_some((HWND(raw_hwnd as *mut c_void), entry.bar_rect))
    })
}

/// Coalesced, debounced background check repairing `rcWork` drift (`500 ms` settle window).
///
/// Safe to invoke when native tray borrows release, when `Shell_TrayWnd` wakes transiently, or on
/// `WM_SETTINGCHANGE(SPI_SETWORKAREA)` without running synchronously inside WinEvent hooks.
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
    F: FnMut(isize, bool, RECT, MONITORINFO) -> ControlFlow<()>,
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
        let desired = compute_expected_drift_workarea(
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
        if on_drifted(mon.hmonitor, mon.is_primary, desired, mi).is_break() {
            break;
        }
    }
}

/// Read-only check returning `true` when any non-fullscreen display's live `rcWork` drifted
/// away from the active [`WorkAreaReservationPolicy`].
pub fn is_active_workarea_drifted() -> bool {
    if crate::explorer_guard::is_workarea_update_in_progress() {
        return false;
    }
    let Some(policy) = active_workarea_policy() else {
        return false;
    };
    if !should_enforce_policy_workarea(&policy) {
        return false;
    }
    let mut drifted = false;
    for_each_drifted_monitor(&policy, |_, _, _, _| {
        drifted = true;
        ControlFlow::Break(())
    });
    drifted
}

/// Repairs any monitor whose live kernel `rcWork` drifted from the currently active
/// [`WorkAreaReservationPolicy`] (for instance after Explorer transiently wakes `Shell_TrayWnd`
/// and overwrites top/bottom `rcWork`).
pub fn reconcile_active_workareas_if_drifted() {
    #[cfg(test)]
    WORKAREA_DRIFT_RECONCILE_CALLS.fetch_add(1, Ordering::AcqRel);
    let Some(_wa_guard) = crate::explorer_guard::WorkAreaReentrancyGuard::try_enter() else {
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

    for_each_drifted_monitor(&policy, |hmonitor, is_primary, desired, mut mi| {
        let mut repaired = false;
        if is_primary
            && policy.reserve_top_menubar
            && mi.rcWork.top != desired.top
            && let Some((ab_hwnd, bar_rect)) = lookup_registered_primary_appbar(hmonitor)
            && unsafe { IsWindow(Some(ab_hwnd)) }.as_bool()
            && let Some(_abn_guard) = AbnReentrancyGuard::try_enter()
        {
            let _ = apply_abm_query_and_setpos_with(
                ab_hwnd,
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
            let _ = unsafe { GetMonitorInfoW(HMONITOR(hmonitor as *mut c_void), &mut mi) };
            repaired = mi.rcWork == desired;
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
                repaired = true;
            }
        }

        if repaired {
            let _ = refresh_maximized_windows_on_monitor(hmonitor, desired);
        }
        ControlFlow::Continue(())
    });
}
