//! Hidden primary AppBar helper `HWND` window procedure, work-area drift guard, and reposition loop.

use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetWindowRect, IsWindow, IsWindowVisible, KillTimer,
    PostQuitMessage, SPI_SETWORKAREA, SetTimer, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_NCDESTROY, WM_PAINT, WM_SETTINGCHANGE, WM_TIMER,
};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, capture_original_workarea_once, compute_monitor_menubar_work_rect,
    enforce_all_monitors_menubar_workarea_verified, evaluate_monitor_workarea_drift,
    guard_workarea_against_reset, is_workarea_update_in_progress, mark_workarea_modified,
    query_monitor_workarea, refresh_original_workarea_for_display_change, rehide_visible_taskbars,
    restore_all_original_workareas, unregister_appbar_hwnd,
};
use crate::monitor_topology::MonitorTopology;

use super::geometry::{
    ABN_POSCHANGED_COOLDOWN, AppBarRect, MAX_IMMEDIATE_TOP_RESET_REWRITES_PER_WINDOW,
    TOP_RESET_BURST_WINDOW, WorkAreaGuardAction, compute_top_appbar_rect,
    decide_workarea_guard_action, should_register_abm_appbar_for_monitor,
};
use super::host::{
    ACTIVE_APPBAR_HWND, AppBarAppliedState, AppBarApplyGuard, AppBarWindowState,
    WM_APPBAR_CALLBACK, WM_APPBAR_REPOSITION, borrow_appbar_state, invoke_appbar_callback,
    send_abm_remove_with, take_appbar_state,
};

/// One-shot post-settle verification timer fired after cooldown to catch any delayed Explorer
/// taskbar work-area re-clamp and immediately re-lock all monitors' `rcWork`.
pub(super) const VERIFY_WORKAREA_TIMER_ID: usize = 0xAB01;
const VERIFY_WORKAREA_DELAY_MS: u32 = 650;
unsafe fn query_primary_monitor_and_dpi(hwnd: HWND) -> (RECT, u32) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_y > 0
    {
        dpi_y
    } else {
        let win_dpi = unsafe { GetDpiForWindow(hwnd) };
        if win_dpi > 0 { win_dpi } else { 96 }
    };

    (rc, dpi)
}

fn query_visible_bottom_taskbar_top(mon_rc: &RECT) -> Option<i32> {
    let tray = crate::explorer_guard::find_explorer_primary_tray_hwnd()?;
    if !unsafe { IsWindowVisible(tray) }.as_bool() {
        return None;
    }
    let mut tray_rc = RECT::default();
    if unsafe { GetWindowRect(tray, &mut tray_rc) }.is_err() {
        return None;
    }
    let mon_mid_y = mon_rc.top + (mon_rc.bottom - mon_rc.top) / 2;
    if tray_rc.top > mon_mid_y
        && tray_rc.top < mon_rc.bottom
        && tray_rc.bottom >= mon_rc.bottom - 4
        && tray_rc.right > mon_rc.left
        && tray_rc.left < mon_rc.right
    {
        Some(tray_rc.top)
    } else {
        None
    }
}

fn topology_monitor_signatures(topology: &MonitorTopology) -> Vec<(isize, RECT, u32)> {
    topology
        .monitors()
        .iter()
        .map(|m| {
            let (l, t, r, b) = m.metrics.monitor_rect_px();
            let dpi = if m.metrics.dpi == 0 { 96 } else { m.metrics.dpi };
            (
                m.hmonitor,
                RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                dpi,
            )
        })
        .collect()
}

pub(super) unsafe fn apply_top_appbar_position(hwnd: HWND, state: &AppBarWindowState, notify: bool) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if !state.registered.load(Ordering::Acquire) || state.in_apply.swap(true, Ordering::AcqRel) {
        return;
    }
    let _apply_guard = AppBarApplyGuard(&state.in_apply);

    let _ = capture_original_workarea_once();
    let topology = MonitorTopology::enumerate_live();
    let (primary_hmon, mon_rc, dpi) = if let Some(p) = topology.primary() {
        let (l, t, r, b) = p.metrics.monitor_rect_px();
        let d = if p.metrics.dpi == 0 { 96 } else { p.metrics.dpi };
        (
            p.hmonitor,
            RECT {
                left: l,
                top: t,
                right: r,
                bottom: b,
            },
            d,
        )
    } else {
        let (rc, d) = unsafe { query_primary_monitor_and_dpi(hwnd) };
        (0, rc, d)
    };
    let desired = compute_top_appbar_rect(
        mon_rc.left,
        mon_rc.top,
        mon_rc.right,
        state.height_dip,
        dpi,
    );
    let desired_height_px = desired.height();

    // NEVER register or call `SHAppBarMessage(ABM_SETPOS)` on secondary monitors (nor on primary
    // when native Windows taskbars are hidden), because Explorer's hidden taskbar AppBar engine
    // asynchronously resets negative-X / stacked secondary monitors' `rcWork.top` back to
    // `rcMonitor.top`. All displays are governed directly via kernel-level `SPI_SETWORKAREA`.
    if should_register_abm_appbar_for_monitor(true, are_shell_taskbars_hidden()) {
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: WM_APPBAR_CALLBACK,
            uEdge: ABE_TOP,
            rc: RECT {
                left: desired.left,
                top: desired.top,
                right: desired.right,
                bottom: desired.bottom,
            },
            ..Default::default()
        };

        unsafe {
            let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            // Per Win32 AppBar spec, re-assert desired thickness from the adjusted top edge.
            abd.rc.bottom = abd.rc.top.saturating_add(desired_height_px);
            let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
        mark_workarea_modified();

        // Abort immediately if `WM_CLOSE` / `DestroyWindow` ran re-entrantly during `SHAppBarMessage`.
        if !state.registered.load(Ordering::Acquire) || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
    }

    // Kernel-level per-monitor `SPI_SETWORKAREA` + `GetMonitorInfoW` top/bottom read-back
    // verification + MenuBar clearance enforcement across non-fullscreen monitors (ZERO `HWND_BROADCAST`).
    let skip_fs = crate::window_tracker::fullscreen_monitor_ids();
    let _ = enforce_all_monitors_menubar_workarea_verified(state.height_dip, &skip_fs);
    if are_shell_taskbars_hidden() {
        rehide_visible_taskbars();
    }

    let monitor_sigs = topology_monitor_signatures(&topology);
    *state.applied.borrow_mut() = AppBarAppliedState {
        last_applied_monitors: monitor_sigs,
        last_applied_at: Some(Instant::now()),
    };

    if !state.registered.load(Ordering::Acquire) || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }

    // Schedule a one-shot post-cooldown verification timer so if explorer.exe asynchronously
    // re-adjusts rcWork on ANY monitor right after startup/display-change, we immediately re-lock.
    unsafe {
        let _ = SetTimer(
            Some(hwnd),
            VERIFY_WORKAREA_TIMER_ID,
            VERIFY_WORKAREA_DELAY_MS,
            None,
        );
    }

    let applied = AppBarRect {
        left: mon_rc.left,
        top: mon_rc.top,
        right: mon_rc.right,
        bottom: mon_rc.top + desired_height_px,
        dpi,
        height_dip: state.height_dip,
    };

    {
        let mut guard = state.shared_rect.write().unwrap_or_else(|e| e.into_inner());
        *guard = applied;
    }
    {
        let mut all_rects = Vec::with_capacity(topology.len().max(1));
        all_rects.push((primary_hmon, applied));
        for mon in topology.monitors().iter().filter(|m| !m.is_primary) {
            let (l, t, r, _) = mon.metrics.monitor_rect_px();
            let sec_dpi = if mon.metrics.dpi == 0 { 96 } else { mon.metrics.dpi };
            all_rects.push((
                mon.hmonitor,
                compute_top_appbar_rect(l, t, r, state.height_dip, sec_dpi),
            ));
        }
        *state
            .shared_all_rects
            .write()
            .unwrap_or_else(|e| e.into_inner()) = all_rects;
    }
    {
        *state
            .shared_all_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner()) = vec![hwnd.0 as isize];
    }

    drop(_apply_guard);
    if notify && let Some(cb) = state.on_change.clone() {
        invoke_appbar_callback(&cb, applied);
    }
}

unsafe fn handle_workarea_guard_event(
    hwnd: HWND,
    state: &AppBarWindowState,
    ignore_bottom_cooldown: bool,
) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if is_workarea_update_in_progress()
        || !state.registered.load(Ordering::Acquire)
        || state.in_apply.load(Ordering::Acquire)
    {
        return;
    }
    let topology = MonitorTopology::enumerate_live();
    let current_sigs = topology_monitor_signatures(&topology);
    let (prev_sigs, elapsed) = {
        let applied = state.applied.borrow();
        (
            applied.last_applied_monitors.clone(),
            applied.last_applied_at.map(|t| t.elapsed()),
        )
    };
    let topology_changed = prev_sigs != current_sigs;
    let fullscreen_monitors = crate::window_tracker::fullscreen_monitor_ids();

    let mut any_top_reset = false;
    let mut any_other_drift = false;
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
        let visible_tray = if !are_shell_taskbars_hidden() && mon.is_primary {
            query_visible_bottom_taskbar_top(&mon_rc)
        } else {
            None
        };
        let target = compute_monitor_menubar_work_rect(mon, state.height_dip, visible_tray);
        let Some(cur_work) = query_monitor_workarea(mon.hmonitor) else {
            continue;
        };
        let drift = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            cur_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            false,
        );
        if drift.is_top_reset() {
            any_top_reset = true;
        } else if drift.needs_reapply() {
            any_other_drift = true;
        }
    }

    let burst_exceeded = {
        let burst = *state.top_reset_burst.borrow();
        match burst.0 {
            Some(window_start) if window_start.elapsed() < TOP_RESET_BURST_WINDOW => {
                burst.1 >= MAX_IMMEDIATE_TOP_RESET_REWRITES_PER_WINDOW
            }
            _ => false,
        }
    };

    let effective_elapsed = if ignore_bottom_cooldown {
        Some(ABN_POSCHANGED_COOLDOWN)
    } else {
        elapsed
    };
    match decide_workarea_guard_action(
        topology_changed,
        any_top_reset,
        any_other_drift,
        is_workarea_update_in_progress(),
        effective_elapsed,
        burst_exceeded,
    ) {
        WorkAreaGuardAction::NoOp => {
            if any_top_reset || any_other_drift {
                unsafe {
                    let _ = SetTimer(
                        Some(hwnd),
                        VERIFY_WORKAREA_TIMER_ID,
                        VERIFY_WORKAREA_DELAY_MS,
                        None,
                    );
                }
            }
        }
        WorkAreaGuardAction::RewriteWorkAreaOnly => {
            if any_top_reset {
                let mut burst = state.top_reset_burst.borrow_mut();
                match burst.0 {
                    Some(start) if start.elapsed() < TOP_RESET_BURST_WINDOW => {
                        burst.1 = burst.1.saturating_add(1);
                    }
                    _ => {
                        *burst = (Some(Instant::now()), 1);
                    }
                }
            }
            let _ = guard_workarea_against_reset(state.height_dip, &fullscreen_monitors);
            if are_shell_taskbars_hidden() {
                rehide_visible_taskbars();
            }
            state.applied.borrow_mut().last_applied_at = Some(Instant::now());
        }
        WorkAreaGuardAction::FullRepositionAll => unsafe {
            apply_top_appbar_position(hwnd, state, true);
        },
    }
}

unsafe fn reclaim_and_remove_appbar_state(hwnd: HWND) {
    if let Some(state) = unsafe { take_appbar_state(hwnd) } {
        state
            .shared_all_rects
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        state
            .shared_all_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if state.registered.swap(false, Ordering::AcqRel) {
            send_abm_remove_with(hwnd, |abd| unsafe {
                let _ = SHAppBarMessage(ABM_REMOVE, abd);
            });
        }
    }
}

unsafe fn handle_display_change(hwnd: HWND) {
    if !is_workarea_update_in_progress()
        && let Some(state) = unsafe { borrow_appbar_state(hwnd) }
        && state.registered.load(Ordering::Acquire)
    {
        unsafe {
            let (mon_rc, _) = query_primary_monitor_and_dpi(hwnd);
            let baseline_bottom =
                query_visible_bottom_taskbar_top(&mon_rc).unwrap_or(mon_rc.bottom);
            refresh_original_workarea_for_display_change(RECT {
                left: mon_rc.left,
                top: mon_rc.top,
                right: mon_rc.right,
                bottom: baseline_bottom,
            });
            apply_top_appbar_position(hwnd, &state, true);
        }
    }
}

unsafe fn handle_reposition_or_dpi_change(hwnd: HWND, clear_pending: bool) {
    let Some(state) = (unsafe { borrow_appbar_state(hwnd) }) else {
        return;
    };
    if clear_pending {
        state.reposition_pending.store(false, Ordering::Release);
    }
    if !state.registered.load(Ordering::Acquire) {
        return;
    }
    let topology = MonitorTopology::enumerate_live();
    let current_sigs = topology_monitor_signatures(&topology);
    let prev_sigs = state.applied.borrow().last_applied_monitors.clone();
    let mut any_workarea_mismatch = prev_sigs != current_sigs;
    if !any_workarea_mismatch {
        let fullscreen_monitors = crate::window_tracker::fullscreen_monitor_ids();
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
            let visible_tray = if !are_shell_taskbars_hidden() && mon.is_primary {
                query_visible_bottom_taskbar_top(&mon_rc)
            } else {
                None
            };
            let target = compute_monitor_menubar_work_rect(mon, state.height_dip, visible_tray);
            if query_monitor_workarea(mon.hmonitor) != Some(target.desired_work_rect) {
                any_workarea_mismatch = true;
                break;
            }
        }
    }
    if any_workarea_mismatch {
        unsafe {
            apply_top_appbar_position(hwnd, &state, true);
        }
    }
}

unsafe fn handle_appbar_close(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
    }
    // Detach `GWLP_USERDATA` and clear `registered` BEFORE `SHAppBarMessage(ABM_REMOVE)`
    // so synchronous `WM_SETTINGCHANGE(SPI_SETWORKAREA)` / `ABN_POSCHANGED` callbacks
    // pumped during `ABM_REMOVE` never alias `AppBarWindowState` or re-clamp `rcWork`.
    unsafe {
        reclaim_and_remove_appbar_state(hwnd);
    }
    let _ = ACTIVE_APPBAR_HWND.compare_exchange(
        hwnd.0 as isize,
        0,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
    unregister_appbar_hwnd(hwnd.0 as isize);
    if !are_shell_taskbars_hidden() {
        let _ = restore_all_original_workareas(true);
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

unsafe fn handle_appbar_ncdestroy(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
    }
    unregister_appbar_hwnd(hwnd.0 as isize);
    unsafe {
        reclaim_and_remove_appbar_state(hwnd);
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub(super) unsafe extern "system" fn appbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        appbar_wnd_proc_inner(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn appbar_wnd_proc_inner(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APPBAR_CALLBACK => {
            if wparam.0 as u32 == ABN_POSCHANGED
                && let Some(state) = unsafe { borrow_appbar_state(hwnd) }
            {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, false);
                }
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wparam.0 as u32 == SPI_SETWORKAREA.0 => {
            if let Some(state) = unsafe { borrow_appbar_state(hwnd) } {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, false);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == VERIFY_WORKAREA_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_appbar_state(hwnd) } {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, true);
                }
                if are_shell_taskbars_hidden() {
                    rehide_visible_taskbars();
                }
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            unsafe { handle_display_change(hwnd) };
            LRESULT(0)
        }
        WM_APPBAR_REPOSITION | WM_DPICHANGED => {
            unsafe { handle_reposition_or_dpi_change(hwnd, msg == WM_APPBAR_REPOSITION) };
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe { handle_appbar_close(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => unsafe { handle_appbar_ncdestroy(hwnd, msg, wparam, lparam) },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}