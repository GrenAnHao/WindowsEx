//! Per-monitor MenuBar subclass hook, registry state, fullscreen fencing, and `ABN_POSCHANGED` handling.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::UI::Shell::{
    ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, DefSubclassProc, RemoveWindowSubclass,
    SHAppBarMessage, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, SPI_SETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    WM_NCDESTROY, WM_USER,
};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, is_workarea_update_in_progress, mark_workarea_modified,
    refresh_maximized_windows_on_monitor, unregister_appbar_hwnd,
};

use super::geometry::{
    AbnPosChangedDecision, AbnPosChangedGuard, WorkAreaReservationPolicy,
    ZoomedPlacementOnceGuard, apply_abm_query_and_setpos_with,
    should_register_abm_appbar_for_monitor,
};
#[cfg(test)]
use super::geometry::{PreExistingZoomedCandidate, try_claim_preexisting_zoomed_realign};
use super::host::send_abm_remove_with;

/// Callback message routed to each per-monitor `MenuBar` `HWND`'s AppBar subclass.
pub const WM_MENUBAR_APPBAR_CALLBACK: u32 = WM_USER + 0x181;
const MENUBAR_APPBAR_SUBCLASS_ID: usize = 0x524D_4142;

static ABN_REENTRANT_LOCK: AtomicBool = AtomicBool::new(false);

pub(super) struct AbnReentrancyGuard;

impl AbnReentrancyGuard {
    #[inline]
    pub(super) fn try_enter() -> Option<Self> {
        (!ABN_REENTRANT_LOCK.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for AbnReentrancyGuard {
    fn drop(&mut self) {
        ABN_REENTRANT_LOCK.store(false, Ordering::Release);
    }
}

/// Claims `candidate` inside `menubar_appbar_registry`, immediately releases the registry mutex,
/// and only then invokes `align_fn(hwnd)` outside the lock so cross-process Win32 calls can never
/// stall `handle_menubar_abn_poschanged` or UI-thread fullscreen state updates.
#[cfg(test)]
pub(super) fn claim_and_realign_zoomed_unlocked_with<F>(cand: PreExistingZoomedCandidate, align_fn: F) -> bool
where
    F: FnOnce(isize) -> bool,
{
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        try_claim_preexisting_zoomed_realign(&mut reg.zoomed_once, cand)
    };
    if should_align {
        align_fn(cand.hwnd)
    } else {
        false
    }
}

/// Epoch-fenced variant of `claim_and_realign_zoomed_unlocked_with` used by tests and legacy
/// callers: atomically verifies `reg.active_setup_epoch == cand.topology_epoch` and
/// `!reg.fullscreen_monitors.contains(&hmon_id)` under the registry lock, claims
/// `(hwnd, topology_epoch)` in `zoomed_once`, drops the lock, and only then runs `align_fn`.
#[cfg(test)]
pub(super) fn claim_and_realign_zoomed_for_active_epoch_with<F>(
    cand: PreExistingZoomedCandidate,
    hmon_id: isize,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize) -> bool,
{
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
        || cand.topology_epoch == 0
    {
        return false;
    }
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if reg.active_setup_epoch != cand.topology_epoch
            || (hmon_id != 0 && reg.fullscreen_monitors.contains(&hmon_id))
        {
            false
        } else {
            try_claim_preexisting_zoomed_realign(&mut reg.zoomed_once, cand)
        }
    };
    if should_align {
        align_fn(cand.hwnd)
    } else {
        false
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PerMonitorAppBarEntry {
    pub(super) hmonitor: isize,
    pub(super) is_primary: bool,
    pub(super) mon_rect: RECT,
    pub(super) bar_rect: RECT,
    pub(super) desired_top_px: i32,
    pub(super) desired_bottom_px: i32,
    pub(super) hide_native_taskbars: bool,
    pub(super) abm_registered: bool,
}

#[derive(Default)]
pub(super) struct MenuBarAppBarRegistry {
    pub(super) topology_epoch: u64,
    pub(super) active_setup_epoch: u64,
    pub(super) entries_by_hwnd: HashMap<isize, PerMonitorAppBarEntry>,
    pub(super) fullscreen_monitors: HashSet<isize>,
    pub(super) abn_guard: AbnPosChangedGuard,
    pub(super) zoomed_once: ZoomedPlacementOnceGuard,
    pub(super) active_workarea_policy: Option<WorkAreaReservationPolicy>,
}

static MENUBAR_APPBAR_REGISTRY: OnceLock<Mutex<MenuBarAppBarRegistry>> = OnceLock::new();

pub(super) fn menubar_appbar_registry() -> &'static Mutex<MenuBarAppBarRegistry> {
    MENUBAR_APPBAR_REGISTRY.get_or_init(|| Mutex::new(MenuBarAppBarRegistry::default()))
}

#[inline]
pub(super) fn is_workarea_setup_aborted(
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> bool {
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return true;
    }
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_setup_epoch
        != topology_epoch
}

/// Mirrors the live set of `HMONITOR` handles currently in `TrueFullscreen` so `ABN_POSCHANGED`
/// and one-shot WorkArea fallbacks strictly obey Iron Law 2 (never touching `rcWork` on a
/// fullscreen display).
pub fn set_appbar_fullscreen_monitors(monitors: &[isize]) {
    let mut reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.fullscreen_monitors.clear();
    for &hmon in monitors {
        if hmon != 0 {
            reg.fullscreen_monitors.insert(hmon);
        }
    }
}

/// Returns `true` when `hmonitor` is currently marked as hosting a `TrueFullscreen` window.
pub fn is_appbar_monitor_fullscreen(hmonitor: isize) -> bool {
    if hmonitor == 0 {
        return false;
    }
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fullscreen_monitors
        .contains(&hmonitor)
}

pub(crate) fn set_active_workarea_policy(policy: Option<WorkAreaReservationPolicy>) {
    let mut reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.active_workarea_policy = policy;
}

pub(crate) fn active_workarea_policy() -> Option<WorkAreaReservationPolicy> {
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_workarea_policy
}

/// Clears in-memory per-MenuBar AppBar state during `emergency_restore_all` (`ABM_REMOVE` is
/// executed by `ExplorerGuard` across `registered_appbars`), invalidating `active_setup_epoch` so
/// any in-flight background `setup_monitor_workareas_once` aborts immediately with 0 mutations.
pub(crate) fn emergency_clear_menubar_appbars() {
    let mut reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.active_setup_epoch = 0;
    reg.entries_by_hwnd.clear();
    reg.fullscreen_monitors.clear();
    reg.abn_guard.retried_in_epoch.clear();
    reg.active_workarea_policy = None;
}

/// Unregisters a single `MenuBar` `HWND`'s AppBar reservation (`SHAppBarMessage(ABM_REMOVE)`)
/// when its monitor is unplugged or window is torn down.
pub fn unregister_menubar_appbar_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let was_registered = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries_by_hwnd
            .remove(&hwnd)
            .is_some_and(|e| e.abm_registered)
    };
    unregister_appbar_hwnd(hwnd);
    if was_registered {
        let hwnd_win = HWND(hwnd as *mut c_void);
        send_abm_remove_with(hwnd_win, |abd| unsafe {
            let _ = SHAppBarMessage(ABM_REMOVE, abd);
        });
    }
}

/// Installs the lightweight stacked `SetWindowSubclass` on a primary or secondary `MenuBar` `HWND`
/// so it handles `WM_MENUBAR_APPBAR_CALLBACK` (`ABN_POSCHANGED`) with equality short-circuit and
/// cleans up on `WM_NCDESTROY`. Must be called on the `HWND`'s owning UI thread.
pub fn install_menubar_appbar_subclass(hwnd: isize, hmonitor: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd_win = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
        return false;
    }
    unsafe {
        SetWindowSubclass(
            hwnd_win,
            Some(menubar_appbar_subclass_proc),
            MENUBAR_APPBAR_SUBCLASS_ID,
            hmonitor as usize,
        )
        .as_bool()
    }
}

unsafe extern "system" fn menubar_appbar_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    _dw_ref_data: usize,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match umsg {
        WM_MENUBAR_APPBAR_CALLBACK => {
            if wparam.0 as u32 == ABN_POSCHANGED {
                handle_menubar_abn_poschanged(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unregister_menubar_appbar_hwnd(hwnd.0 as isize);
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(menubar_appbar_subclass_proc), uid_subclass);
                DefSubclassProc(hwnd, umsg, wparam, lparam)
            }
        }
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }))
    .unwrap_or(LRESULT(0))
}

pub(super) fn handle_menubar_abn_poschanged(hwnd: HWND) {
    let raw_hwnd = hwnd.0 as isize;
    if raw_hwnd == 0 {
        return;
    }
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let entry_and_epoch = {
        let reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries_by_hwnd
            .get(&raw_hwnd)
            .copied()
            .map(|e| (e, reg.topology_epoch))
    };
    let Some((entry, epoch)) = entry_and_epoch else {
        return;
    };
    if !entry.abm_registered || entry.hmonitor == 0 {
        return;
    }

    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(HMONITOR(entry.hmonitor as *mut c_void), &mut mi).as_bool() } {
        return;
    }

    // Fast-path 4-edge equality short-circuit BEFORE touching re-entrancy locks or retry counters:
    // ONLY short-circuit when BOTH top AND bottom (and left/right) match `expected_rc`, so a
    // hidden-taskbar bottom 48px reclaim by Explorer is repaired immediately!
    let exp_top = entry
        .mon_rect
        .top
        .saturating_add(entry.desired_top_px.max(0))
        .min(entry.mon_rect.bottom.saturating_sub(1));
    let exp_bottom = if entry.hide_native_taskbars {
        entry
            .mon_rect
            .bottom
            .saturating_sub(entry.desired_bottom_px.max(0))
            .max(exp_top.saturating_add(1))
    } else {
        mi.rcWork.bottom.max(exp_top.saturating_add(1))
    };
    let expected_rc = RECT {
        left: entry.mon_rect.left,
        top: exp_top,
        right: entry.mon_rect.right,
        bottom: exp_bottom,
    };
    if mi.rcWork == expected_rc {
        return;
    }

    let reentrant_guard = AbnReentrancyGuard::try_enter();
    let blocked = reentrant_guard.is_none() || is_workarea_update_in_progress();
    let decision = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let is_fs = reg.fullscreen_monitors.contains(&entry.hmonitor);
        reg.abn_guard.decide_with_workarea_rect(
            entry.hmonitor,
            epoch,
            mi.rcWork,
            expected_rc,
            blocked,
            is_fs,
        )
    };
    if decision != AbnPosChangedDecision::RetryOnce {
        if decision == AbnPosChangedDecision::CappedMaxOncePerEpoch {
            super::workarea_drift::schedule_debounced_workarea_drift_check();
        }
        return;
    }

    if entry.abm_registered
        && entry.desired_top_px > 0
        && should_register_abm_appbar_for_monitor(entry.is_primary, entry.hide_native_taskbars)
    {
        let _ = apply_abm_query_and_setpos_with(
            hwnd,
            WM_MENUBAR_APPBAR_CALLBACK,
            entry.bar_rect,
            |abd| unsafe {
                let _ = SHAppBarMessage(ABM_QUERYPOS, abd);
            },
            |abd| unsafe {
                let _ = SHAppBarMessage(ABM_SETPOS, abd);
            },
        );
        mark_workarea_modified();
    }

    // Verify all 4 edges (especially repairing `rcWork.bottom` when Explorer claims 48px or
    // `rcWork.top` on interior seams), applying silent kernel `SPI_SETWORKAREA(flags = 0)` once.
    let mut mi_after = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(HMONITOR(entry.hmonitor as *mut c_void), &mut mi_after).as_bool() }
        && (mi_after.rcWork.top != expected_rc.top || mi_after.rcWork.bottom != expected_rc.bottom)
    {
        let mut work_rect = expected_rc;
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
            let _ = refresh_maximized_windows_on_monitor(entry.hmonitor, expected_rc);
        }
    }
}