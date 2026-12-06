//! Tracker hidden-window `WndProc` message dispatch, timers, and debounced coalescing.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{SHChangeNotification_Lock, SHChangeNotification_Unlock};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MOVESIZEEND, GetForegroundWindow, GetWindowRect, HSHELL_REDRAW,
    HSHELL_WINDOWACTIVATED, HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED, IsWindow, KillTimer,
    PostQuitMessage, SetTimer, WM_CLOSE, WM_DESTROY, WM_NCDESTROY, WM_PAINT, WM_TIMER,
};

use super::coalescing::{
    FRAME_COALESCE_TIMER_ID, GEOMETRY_COALESCE_MS, GEOMETRY_TIMER_ID, HSHELL_FLASH,
    HSHELL_RUDEAPPACTIVATED, LIFECYCLE_COALESCE_MS, LIFECYCLE_SETTLE_MS,
    LIFECYCLE_SETTLE_TIMER_ID, LIFECYCLE_TIMER_ID, REFRESH_DEBOUNCE_MS, REFRESH_TIMER_ID,
    SHELL_CHANGE_COALESCE_MS, SHELL_CHANGE_FOLLOWUP_MS, SHELL_CHANGE_FOLLOWUP_TIMER_ID,
    SHELL_CHANGE_TIMER_ID, WINEVENT_FRAME_COALESCE_MS, WM_TRACKER_GEOMETRY, WM_TRACKER_REFRESH,
    WM_TRACKER_SHELL_CHANGE, WM_TRACKER_WINEVENT, frame_event_bit, is_focus_or_minimize_win_event,
    is_geometry_win_event, is_lifecycle_win_event, record_geometry_rect_change,
    resolve_flash_event_for_snapshot,
};
use super::hooks::{
    PENDING_GENIE_RECAPTURE_HWND, WINEVENT_DEBOUNCE_PENDING, WINEVENT_FRAME_EVENT_BITS,
    WINEVENT_FRAME_FOREGROUND_HWND, WINEVENT_FRAME_PENDING, WINEVENT_GEOMETRY_PENDING,
    WINEVENT_LIFECYCLE_PENDING,
};
use super::state::{
    TrackerWindowState, borrow_tracker_state, invoke_tracker_callback, needs_liveness_rescan,
    recompute_snapshot, take_tracker_state,
};

unsafe fn trigger_fast_lifecycle_sync(hwnd: HWND, state: &TrackerWindowState) {
    let run_leading = {
        let mut inner = state.inner.borrow_mut();
        if !inner.lifecycle_timer_armed {
            inner.lifecycle_timer_armed = true;
            inner.lifecycle_trailing_dirty = false;
            true
        } else {
            inner.lifecycle_trailing_dirty = true;
            false
        }
    };
    if run_leading {
        recompute_snapshot(state, true);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), LIFECYCLE_TIMER_ID, LIFECYCLE_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().lifecycle_timer_armed = false;
        }
    }
    // Schedule a one-shot 65ms post-lifecycle settle check so apps that finish `SW_HIDE` /
    // teardown tens of milliseconds after an initial close/minimize click sync immediately.
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        unsafe {
            let _ = SetTimer(
                Some(hwnd),
                LIFECYCLE_SETTLE_TIMER_ID,
                LIFECYCLE_SETTLE_MS,
                None,
            );
        }
    }
}

unsafe fn trigger_geometry_change(hwnd: HWND, state: &TrackerWindowState) {
    let Some(ref cb) = state.on_geometry_change else {
        return;
    };
    let fire_leading = state.inner.borrow_mut().geometry_coalescer.on_event();
    if fire_leading {
        invoke_tracker_callback(|| cb());
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), GEOMETRY_TIMER_ID, GEOMETRY_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().geometry_coalescer.timer_armed = false;
        }
    }
}

unsafe fn schedule_debounced_refresh(hwnd: HWND, state: &TrackerWindowState) {
    let should_arm = {
        let mut inner = state.inner.borrow_mut();
        if !inner.timer_armed {
            inner.timer_armed = true;
            true
        } else {
            false
        }
    };
    if should_arm
        && (!unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), REFRESH_TIMER_ID, REFRESH_DEBOUNCE_MS, None) } == 0)
    {
        state.inner.borrow_mut().timer_armed = false;
    }
}

unsafe fn handle_shellhook_message(
    hwnd: HWND,
    state: &TrackerWindowState,
    code: u32,
    target_hwnd: isize,
) {
    match code {
        HSHELL_FLASH => {
            if target_hwnd != 0 {
                let live_fg = unsafe { GetForegroundWindow() }.0 as isize;
                if live_fg != target_hwnd {
                    state.inner.borrow_mut().flashing_hwnds.insert(target_hwnd);
                    let mut flash_event = {
                        let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                        resolve_flash_event_for_snapshot(&guard, target_hwnd)
                    };
                    if let Some(ref ev) = flash_event
                        && ev.app_id.is_none()
                    {
                        recompute_snapshot(state, true);
                        let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                        flash_event = resolve_flash_event_for_snapshot(&guard, target_hwnd);
                    }
                    if let (Some(ev), Some(cb)) = (flash_event, state.on_flash.as_ref()) {
                        invoke_tracker_callback(|| cb(&ev));
                    }
                }
            }
            unsafe { schedule_debounced_refresh(hwnd, state) };
        }
        HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED => {
            if target_hwnd != 0 {
                state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
            }
            unsafe { trigger_fast_lifecycle_sync(hwnd, state) };
        }
        HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED => {
            if code == HSHELL_WINDOWDESTROYED && target_hwnd != 0 {
                state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
            }
            unsafe { trigger_fast_lifecycle_sync(hwnd, state) };
        }
        HSHELL_REDRAW => {
            unsafe { schedule_debounced_refresh(hwnd, state) };
        }
        _ => {}
    }
}

unsafe fn handle_geometry_message(hwnd: HWND, event: u32, target_raw: isize) {
    WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
        if target_raw != 0 && event == EVENT_OBJECT_LOCATIONCHANGE {
            let target = HWND(target_raw as *mut c_void);
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(target, &mut rc) }.is_err() {
                return;
            }
            let rect = (rc.left, rc.top, rc.right, rc.bottom);
            let (rect_changed, size_changed) = {
                let mut inner = state.inner.borrow_mut();
                record_geometry_rect_change(&mut inner.last_geometry_rects, target_raw, rect)
            };
            if !rect_changed {
                return;
            }
            if size_changed {
                PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
            }
        } else if target_raw != 0 && event == EVENT_SYSTEM_MOVESIZEEND {
            PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
        }
        unsafe { trigger_geometry_change(hwnd, &state) };
    }
}

unsafe fn handle_winevent_message(hwnd: HWND, event: u32, target_raw: isize) {
    if is_focus_or_minimize_win_event(event) {
        WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
        let mut bits = WINEVENT_FRAME_EVENT_BITS.swap(0, Ordering::AcqRel);
        bits |= frame_event_bit(event);
        let mut fg_hwnd = WINEVENT_FRAME_FOREGROUND_HWND.swap(0, Ordering::AcqRel);
        if event == EVENT_SYSTEM_FOREGROUND && target_raw != 0 {
            fg_hwnd = target_raw;
        }
        if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
            let should_arm = {
                let mut inner = state.inner.borrow_mut();
                if fg_hwnd != 0 {
                    inner.flashing_hwnds.remove(&fg_hwnd);
                }
                inner.frame_coalescer.record_bits(bits, fg_hwnd, 0)
            };
            if should_arm {
                let armed = unsafe { IsWindow(Some(hwnd)) }.as_bool()
                    && unsafe {
                        SetTimer(
                            Some(hwnd),
                            FRAME_COALESCE_TIMER_ID,
                            WINEVENT_FRAME_COALESCE_MS,
                            None,
                        )
                    } != 0;
                if !armed {
                    let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                    if let Some(batch) = batch {
                        recompute_snapshot(&state, true);
                        if batch.has_minimize_transition()
                            && let Some(ref cb) = state.on_geometry_change
                        {
                            invoke_tracker_callback(|| cb());
                        }
                    }
                }
            }
        }
        return;
    }

    if is_lifecycle_win_event(event) {
        WINEVENT_LIFECYCLE_PENDING.store(false, Ordering::Release);
    } else {
        WINEVENT_DEBOUNCE_PENDING.store(false, Ordering::Release);
    }
    if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
        if is_lifecycle_win_event(event) {
            unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
        } else {
            unsafe { schedule_debounced_refresh(hwnd, &state) };
            if is_geometry_win_event(event) {
                if event == EVENT_SYSTEM_MOVESIZEEND && target_raw != 0 {
                    let mut rc = RECT::default();
                    if unsafe { GetWindowRect(HWND(target_raw as *mut c_void), &mut rc) }.is_ok() {
                        let mut inner = state.inner.borrow_mut();
                        let _ = record_geometry_rect_change(
                            &mut inner.last_geometry_rects,
                            target_raw,
                            (rc.left, rc.top, rc.right, rc.bottom),
                        );
                    }
                    PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                }
                unsafe { trigger_geometry_change(hwnd, &state) };
            }
        }
    }
}

unsafe fn handle_shell_change_message(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    if wparam.0 != 0 {
        unsafe {
            let mut ppidl: *mut *mut ITEMIDLIST = std::ptr::null_mut();
            let mut event_id: i32 = 0;
            let lock = SHChangeNotification_Lock(
                HANDLE(wparam.0 as *mut c_void),
                lparam.0 as u32,
                Some(&mut ppidl),
                Some(&mut event_id),
            );
            if !lock.is_invalid() {
                let _ = SHChangeNotification_Unlock(lock);
            }
        }
    }
    if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
        let fire_leading = {
            let mut inner = state.inner.borrow_mut();
            if !inner.shell_change_timer_armed {
                inner.shell_change_timer_armed = true;
                true
            } else {
                false
            }
        };
        if fire_leading {
            if let Some(ref cb) = state.on_shell_change {
                invoke_tracker_callback(|| cb());
            }
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
                || unsafe {
                    SetTimer(
                        Some(hwnd),
                        SHELL_CHANGE_TIMER_ID,
                        SHELL_CHANGE_COALESCE_MS,
                        None,
                    )
                } == 0
            {
                state.inner.borrow_mut().shell_change_timer_armed = false;
            }
        }
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = SetTimer(
                    Some(hwnd),
                    SHELL_CHANGE_FOLLOWUP_TIMER_ID,
                    SHELL_CHANGE_FOLLOWUP_MS,
                    None,
                );
            }
        }
    }
}

unsafe fn handle_tracker_timer(hwnd: HWND, timer_id: usize) -> bool {
    match timer_id {
        FRAME_COALESCE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                if let Some(batch) = batch {
                    recompute_snapshot(&state, true);
                    if batch.has_minimize_transition()
                        && let Some(ref cb) = state.on_geometry_change
                    {
                        invoke_tracker_callback(|| cb());
                    }
                    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                        unsafe {
                            let _ = SetTimer(
                                Some(hwnd),
                                LIFECYCLE_SETTLE_TIMER_ID,
                                LIFECYCLE_SETTLE_MS,
                                None,
                            );
                        }
                    }
                }
            }
            true
        }
        LIFECYCLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let run_trailing = {
                    let mut inner = state.inner.borrow_mut();
                    inner.lifecycle_timer_armed = false;
                    std::mem::replace(&mut inner.lifecycle_trailing_dirty, false)
                };
                if run_trailing {
                    recompute_snapshot(&state, true);
                }
            }
            true
        }
        GEOMETRY_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let fire_trailing = state.inner.borrow_mut().geometry_coalescer.on_timer_elapsed();
                if fire_trailing
                    && let Some(ref cb) = state.on_geometry_change
                {
                    invoke_tracker_callback(|| cb());
                }
            }
            true
        }
        LIFECYCLE_SETTLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_SETTLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && needs_liveness_rescan(&state.snapshot)
            {
                recompute_snapshot(&state, true);
            }
            true
        }
        SHELL_CHANGE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().shell_change_timer_armed = false;
                if let Some(ref cb) = state.on_shell_change {
                    invoke_tracker_callback(|| cb());
                }
            }
            true
        }
        SHELL_CHANGE_FOLLOWUP_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && let Some(ref cb) = state.on_shell_change
            {
                invoke_tracker_callback(|| cb());
            }
            true
        }
        REFRESH_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().timer_armed = false;
                recompute_snapshot(&state, true);
            }
            true
        }
        _ => false,
    }
}

pub(in super::super) unsafe extern "system" fn tracker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        let _ = unsafe { take_tracker_state(hwnd) };
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
        && msg == state.wm_shellhook
        && state.wm_shellhook != 0
    {
        unsafe { handle_shellhook_message(hwnd, &state, wparam.0 as u32, lparam.0) };
        return LRESULT(0);
    }

    match msg {
        WM_TRACKER_GEOMETRY => {
            unsafe { handle_geometry_message(hwnd, wparam.0 as u32, lparam.0) };
            LRESULT(0)
        }
        WM_TRACKER_WINEVENT => {
            unsafe { handle_winevent_message(hwnd, wparam.0 as u32, lparam.0) };
            LRESULT(0)
        }
        WM_TRACKER_REFRESH => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.refresh_pending.store(false, Ordering::Release);
                if wparam.0 != 0 {
                    let fresh_pins = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
                    state.inner.borrow_mut().pinned = fresh_pins;
                }
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_TRACKER_SHELL_CHANGE => {
            unsafe { handle_shell_change_message(hwnd, wparam, lparam) };
            LRESULT(0)
        }
        WM_TIMER if unsafe { handle_tracker_timer(hwnd, wparam.0) } => LRESULT(0),
        WM_CLOSE | WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
