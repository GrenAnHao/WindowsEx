//! Primary-monitor `SHAppBarMessage(ABM_NEW, ABE_TOP)` source anchor, lightweight UI-thread
//! `SetWindowSubclass` callback (`ABN_POSCHANGED` + `TaskbarCreated` + `WM_NCDESTROY`), and
//! automatic Explorer-restart re-registration.
//!
//! Secondary monitors (`!is_primary`) NEVER register `ABM_NEW` / `ABM_SETPOS` because Explorer's
//! multi-monitor AppBar handler asynchronously resets negative-origin or vertically stacked
//! secondary `rcWork.top` back to `rcMonitor.top`.

use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA,
    DefSubclassProc, RemoveWindowSubclass, SHAppBarMessage, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, RegisterWindowMessageW, WM_NCDESTROY, WM_USER,
};
use windows::core::w;

use crate::explorer_guard::{
    is_native_tray_borrowed, is_workarea_update_in_progress, mark_workarea_modified,
    query_monitor_info, register_appbar_hwnd, shell_owner_pid, unregister_appbar_hwnd,
};

use super::policy::{
    WorkAreaReservationPolicy, active_workarea_policy, compute_effective_workarea_for_monitor,
    is_appbar_monitor_fullscreen, should_enforce_policy_workarea,
};

/// Callback message posted by Explorer to the primary MenuBar `HWND` for `ABN_*` notifications.
pub const WM_MENUBAR_APPBAR_CALLBACK: u32 = WM_USER + 0x181;

/// Unique `SetWindowSubclass` identifier (`"RMAB"`) for the primary MenuBar AppBar listener.
const MENUBAR_APPBAR_SUBCLASS_ID: usize = 0x524D_4142;

static ABN_REENTRANT_LOCK: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: OnceLock<u32> = OnceLock::new();
static PRIMARY_ABM_STATE: OnceLock<Mutex<PrimaryAbmEntry>> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default)]
struct PrimaryAbmEntry {
    hwnd: isize,
    hmonitor: isize,
    dpi: u32,
    bar_rect: RECT,
    registered: bool,
    shell_pid: Option<u32>,
}

struct AbnReentrancyGuard;

impl AbnReentrancyGuard {
    #[inline]
    fn try_enter() -> Option<Self> {
        ABN_REENTRANT_LOCK
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for AbnReentrancyGuard {
    fn drop(&mut self) {
        ABN_REENTRANT_LOCK.store(false, Ordering::Release);
    }
}

fn primary_abm_state() -> &'static Mutex<PrimaryAbmEntry> {
    PRIMARY_ABM_STATE.get_or_init(|| Mutex::new(PrimaryAbmEntry::default()))
}

#[inline]
fn taskbar_created_msg() -> u32 {
    *TASKBAR_CREATED_MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Pure policy predicate: returns `true` strictly when the primary monitor should register an
/// `ABE_TOP` AppBar with `explorer.exe` (`is_primary`, top MenuBar reservation enabled, live
/// `explorer.exe` `Shell_TrayWnd` owner present, and standalone tray proxy inactive).
#[inline]
pub const fn should_use_primary_abm_appbar(
    is_primary: bool,
    reserve_top_menubar: bool,
    explorer_shell_pid: Option<u32>,
    has_own_tray_proxy: bool,
) -> bool {
    is_primary && reserve_top_menubar && explorer_shell_pid.is_some() && !has_own_tray_proxy
}

/// Pure re-registration predicate: returns `true` when `ABM_NEW` must be issued (initial
/// registration, primary MenuBar `HWND` replacement, or `explorer.exe` PID change after restart).
#[inline]
pub const fn needs_primary_abm_reregister(
    registered: bool,
    registered_hwnd: isize,
    target_hwnd: isize,
    registered_shell_pid: Option<u32>,
    current_shell_pid: Option<u32>,
) -> bool {
    if !registered || registered_hwnd != target_hwnd {
        return true;
    }
    match (registered_shell_pid, current_shell_pid) {
        (Some(reg_pid), Some(cur_pid)) => reg_pid != cur_pid,
        _ => true,
    }
}

/// Executes the `ABM_QUERYPOS` -> clamp `abd.rc = bar_rect` -> `ABM_SETPOS` handshake so
/// Explorer's internal AppBar layout engine never collapses or offsets the top MenuBar strip.
pub fn apply_abm_query_and_setpos_with<Q, S>(
    hwnd: HWND,
    callback_msg: u32,
    bar_rect: RECT,
    mut query_fn: Q,
    mut setpos_fn: S,
) -> RECT
where
    Q: FnMut(&mut APPBARDATA),
    S: FnMut(&mut APPBARDATA),
{
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback_msg,
        uEdge: ABE_TOP,
        rc: bar_rect,
        ..Default::default()
    };
    query_fn(&mut abd);
    abd.rc = bar_rect;
    setpos_fn(&mut abd);
    abd.rc
}

fn send_abm_remove_unlocked(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    unregister_appbar_hwnd(raw_hwnd);
    let _abn_guard = AbnReentrancyGuard::try_enter();
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: HWND(raw_hwnd as *mut c_void),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

/// Installs the lightweight UI-thread `SetWindowSubclass` on the primary MenuBar `HWND` to
/// observe `ABN_POSCHANGED`, real `TaskbarCreated` Explorer restarts, and `WM_NCDESTROY`.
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

/// Unregisters the primary MenuBar AppBar from `explorer.exe` (`ABM_REMOVE`) if currently active.
pub fn unregister_primary_menubar_appbar() {
    let prev_registered_hwnd = {
        let mut entry = primary_abm_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = entry.registered.then_some(entry.hwnd);
        entry.registered = false;
        entry.shell_pid = None;
        prev
    };
    if let Some(raw) = prev_registered_hwnd.filter(|&h| h != 0) {
        send_abm_remove_unlocked(raw);
    }
}

fn unregister_primary_menubar_hwnd_if_matches(raw_hwnd: isize) {
    let should_remove = {
        let mut entry = primary_abm_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if entry.hwnd != raw_hwnd {
            false
        } else {
            let was_reg = entry.registered;
            *entry = PrimaryAbmEntry::default();
            was_reg
        }
    };
    if should_remove {
        send_abm_remove_unlocked(raw_hwnd);
    }
}

/// Clears in-memory primary AppBar tracking during `emergency_restore_all` while leaving
/// `ExplorerGuard`'s `registered_appbars` intact for ordered `ABM_REMOVE` teardown.
pub(super) fn clear_primary_abm_state_for_emergency() {
    let mut entry = primary_abm_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *entry = PrimaryAbmEntry::default();
}

/// Returns `true` when the primary MenuBar has a live `HWND` under an active `reserve_top_menubar`
/// policy whose `ABM_NEW` registration must be (re-)bound to the current `explorer.exe` instance.
pub(super) fn primary_abm_needs_explorer_rebind(policy: &WorkAreaReservationPolicy) -> bool {
    if !policy.reserve_top_menubar {
        return false;
    }
    let snap = *primary_abm_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if snap.hwnd == 0 || !unsafe { IsWindow(Some(HWND(snap.hwnd as *mut c_void))) }.as_bool() {
        return false;
    }
    let live_pid = shell_owner_pid();
    let has_proxy = crate::tray::has_active_tray_proxy();
    should_use_primary_abm_appbar(true, true, live_pid, has_proxy)
        && needs_primary_abm_reregister(
            snap.registered,
            snap.hwnd,
            snap.hwnd,
            snap.shell_pid,
            live_pid,
        )
}

/// Registers or updates the primary MenuBar `ABE_TOP` AppBar with `explorer.exe` (`ABM_NEW` +
/// `ABM_QUERYPOS` + `ABM_SETPOS`) so Explorer's internal work-area layout preserves `menubar_px`.
pub(super) fn sync_primary_menubar_appbar(
    raw_hwnd: isize,
    hmonitor: isize,
    dpi: u32,
    mon_rect: RECT,
    menubar_px: i32,
    policy: &WorkAreaReservationPolicy,
) -> bool {
    if raw_hwnd == 0 || mon_rect.right <= mon_rect.left || mon_rect.bottom <= mon_rect.top {
        return false;
    }
    let hwnd = HWND(raw_hwnd as *mut c_void);
    let live_pid = shell_owner_pid();
    let has_proxy = crate::tray::has_active_tray_proxy();
    let hwnd_alive = unsafe { IsWindow(Some(hwnd)) }.as_bool();
    if !hwnd_alive
        || !should_use_primary_abm_appbar(true, policy.reserve_top_menubar, live_pid, has_proxy)
    {
        unregister_primary_menubar_appbar();
        if policy.reserve_top_menubar && hwnd_alive {
            let mut entry = primary_abm_state()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entry.hwnd = raw_hwnd;
            entry.hmonitor = hmonitor;
            entry.dpi = dpi;
        }
        return false;
    }

    let bar_rect = RECT {
        left: mon_rect.left,
        top: mon_rect.top,
        right: mon_rect.right,
        bottom: mon_rect
            .top
            .saturating_add(menubar_px.max(1))
            .min(mon_rect.bottom.saturating_sub(1)),
    };

    let (stale_prev_hwnd, need_new, same_geometry) = {
        let entry = primary_abm_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let stale = (entry.registered && entry.hwnd != 0 && entry.hwnd != raw_hwnd)
            .then_some(entry.hwnd);
        let need = needs_primary_abm_reregister(
            entry.registered,
            entry.hwnd,
            raw_hwnd,
            entry.shell_pid,
            live_pid,
        );
        let same_geom = !need
            && entry.hmonitor == hmonitor
            && entry.dpi == dpi
            && entry.bar_rect == bar_rect;
        (stale, need, same_geom)
    };

    if let Some(old_hwnd) = stale_prev_hwnd {
        send_abm_remove_unlocked(old_hwnd);
    }

    let _abn_guard = AbnReentrancyGuard::try_enter();
    if need_new {
        register_appbar_hwnd(raw_hwnd);
        let mut new_abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: WM_MENUBAR_APPBAR_CALLBACK,
            ..Default::default()
        };
        let added = unsafe { SHAppBarMessage(ABM_NEW, &mut new_abd) } != 0;
        if !added {
            unregister_appbar_hwnd(raw_hwnd);
            let mut entry = primary_abm_state()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entry.hwnd = raw_hwnd;
            entry.hmonitor = hmonitor;
            entry.dpi = dpi;
            entry.registered = false;
            entry.shell_pid = None;
            return false;
        }
    } else if same_geometry {
        let aligned = query_monitor_info(hmonitor).is_some_and(|mi| {
            let expected = compute_effective_workarea_for_monitor(
                mi.rcMonitor,
                dpi,
                hmonitor,
                true,
                mi.rcWork.bottom,
                policy,
            );
            mi.rcWork == expected
        });
        if aligned {
            return true;
        }
    }

    let applied_rc = apply_abm_query_and_setpos_with(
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
    if applied_rc != bar_rect {
        crate::logger::log_event(
            "workarea_abm_mismatch",
            format!(
                "hmon=0x{hmonitor:x} dpi={dpi} wanted=({},{},{},{}) applied=({},{},{},{})",
                bar_rect.left,
                bar_rect.top,
                bar_rect.right,
                bar_rect.bottom,
                applied_rc.left,
                applied_rc.top,
                applied_rc.right,
                applied_rc.bottom
            ),
        );
    }
    mark_workarea_modified();

    let mut entry = primary_abm_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *entry = PrimaryAbmEntry {
        hwnd: raw_hwnd,
        hmonitor,
        dpi,
        bar_rect,
        registered: true,
        shell_pid: live_pid,
    };
    true
}

fn handle_abn_poschanged(fallback_hmon: isize) {
    if ABN_REENTRANT_LOCK.load(Ordering::Acquire)
        || is_workarea_update_in_progress()
        || is_native_tray_borrowed()
        || crate::window_tracker::is_screenshot_overlay_active_hint()
        || crate::window_tracker::is_effective_drag_active()
    {
        return;
    }
    let Some(policy) = active_workarea_policy().filter(should_enforce_policy_workarea) else {
        return;
    };
    if !policy.reserve_top_menubar {
        return;
    }
    let (hmon, cached_dpi) = {
        let entry = primary_abm_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let resolved_hmon = if entry.hmonitor != 0 {
            entry.hmonitor
        } else {
            fallback_hmon
        };
        (resolved_hmon, entry.dpi)
    };
    if hmon == 0 || is_appbar_monitor_fullscreen(hmon) {
        return;
    }
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let dpi = crate::dpi::query_live_monitor_dpi(hmon)
        .or_else(|| (cached_dpi != 0).then_some(cached_dpi))
        .unwrap_or(96);
    let Some(mi) = query_monitor_info(hmon) else {
        return;
    };
    let expected = compute_effective_workarea_for_monitor(
        mi.rcMonitor,
        dpi,
        hmon,
        true,
        mi.rcWork.bottom,
        &policy,
    );
    if mi.rcWork == expected {
        return;
    }
    super::engine::schedule_debounced_workarea_drift_check();
}

fn handle_taskbar_created(raw_hwnd: isize) {
    if crate::tray::has_active_tray_proxy() {
        return;
    }
    let live_pid = shell_owner_pid();
    let should_schedule = {
        let mut entry = primary_abm_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if entry.hwnd != raw_hwnd || (entry.registered && entry.shell_pid == live_pid) {
            false
        } else {
            entry.registered = false;
            entry.shell_pid = None;
            true
        }
    };
    if should_schedule {
        super::engine::schedule_debounced_workarea_drift_check();
    }
}

unsafe extern "system" fn menubar_appbar_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        if umsg == WM_MENUBAR_APPBAR_CALLBACK {
            if (wparam.0 as u32) == ABN_POSCHANGED {
                handle_abn_poschanged(dw_ref_data as isize);
            }
            return LRESULT(0);
        }
        if umsg == WM_NCDESTROY {
            unregister_primary_menubar_hwnd_if_matches(hwnd.0 as isize);
            unsafe {
                let _ = RemoveWindowSubclass(
                    hwnd,
                    Some(menubar_appbar_subclass_proc),
                    MENUBAR_APPBAR_SUBCLASS_ID,
                );
                return DefSubclassProc(hwnd, umsg, wparam, lparam);
            }
        }
        let tb_created = taskbar_created_msg();
        if tb_created != 0 && umsg == tb_created {
            handle_taskbar_created(hwnd.0 as isize);
        }
        unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
    }))
    .unwrap_or(LRESULT(0))
}
