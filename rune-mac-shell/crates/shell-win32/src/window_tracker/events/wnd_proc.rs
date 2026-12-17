//! Tracker hidden-window `WndProc` message dispatch, incremental WinEvent processing,
//! timers, and debounced coalescing.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{SHChangeNotification_Lock, SHChangeNotification_Unlock};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GetForegroundWindow, GetWindowRect,
    HSHELL_REDRAW, HSHELL_WINDOWACTIVATED, HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED, IsIconic,
    IsWindow, KillTimer, PostQuitMessage, SetTimer, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_NCDESTROY, WM_PAINT, WM_TIMER,
};

use super::super::enumerate::read_window_title_nonblocking;
use super::coalescing::{
    CoalescedWinEventBatch, FRAME_BIT_FOREGROUND, FRAME_COALESCE_TIMER_ID, GEOMETRY_COALESCE_MS,
    GEOMETRY_TIMER_ID, HSHELL_FLASH, HSHELL_RUDEAPPACTIVATED, RECONCILE_TIMER_ID,
    REFRESH_DEBOUNCE_MS, REFRESH_TIMER_ID, SHELL_CHANGE_COALESCE_MS, SHELL_CHANGE_FOLLOWUP_MS,
    SHELL_CHANGE_FOLLOWUP_TIMER_ID, SHELL_CHANGE_TIMER_ID, SINGLE_REPROBE_TIMER_ID,
    WINEVENT_FRAME_COALESCE_MS, WM_TRACKER_GEOMETRY, WM_TRACKER_REFRESH, WM_TRACKER_SHELL_CHANGE,
    WM_TRACKER_WINEVENT, frame_event_bit, record_geometry_rect_change,
    resolve_flash_event_for_snapshot,
};
use super::hooks::{
    QueuedWinEvent, WINEVENT_GEOMETRY_PENDING, drain_incremental_win_events,
    mark_pending_geometry_full_scan, set_pending_moved_with_size_flag,
    take_drag_start_size_changed,
};
use super::state::{
    TrackerWindowState, borrow_tracker_state, emit_foreground_changed_if_new,
    invoke_tracker_callback, needs_liveness_rescan, rebuild_snapshot_from_registry,
    recompute_full_snapshot, remove_single_hwnd_from_registry, take_tracker_state,
    upsert_single_hwnd_in_registry,
};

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

unsafe fn arm_or_flush_frame_coalescer(
    tracker_hwnd: HWND,
    state: &TrackerWindowState,
    bits: u32,
    fg_hwnd: isize,
) {
    let should_arm = {
        let mut inner = state.inner.borrow_mut();
        if fg_hwnd != 0 {
            inner.flashing_hwnds.remove(&fg_hwnd);
        }
        inner.frame_coalescer.record_bits(bits, fg_hwnd, 0)
    };
    if should_arm {
        let armed = unsafe { IsWindow(Some(tracker_hwnd)) }.as_bool()
            && unsafe {
                SetTimer(
                    Some(tracker_hwnd),
                    FRAME_COALESCE_TIMER_ID,
                    WINEVENT_FRAME_COALESCE_MS,
                    None,
                )
            } != 0;
        if !armed {
            let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
            if let Some(batch) = batch {
                unsafe { apply_coalesced_frame_batch(tracker_hwnd, state, batch) };
            }
        }
    }
}

unsafe fn apply_coalesced_frame_batch(
    tracker_hwnd: HWND,
    state: &TrackerWindowState,
    batch: CoalescedWinEventBatch,
) {
    if batch.foreground && batch.last_foreground_hwnd != 0 {
        let missing = !state
            .inner
            .borrow()
            .registry
            .contains(batch.last_foreground_hwnd);
        if missing {
            let _ = unsafe {
                upsert_single_hwnd_in_registry(tracker_hwnd, state, batch.last_foreground_hwnd)
            };
        }
    }
    if batch.has_minimize_transition() {
        let hwnds = state.inner.borrow().registry.hwnds();
        let mut inner = state.inner.borrow_mut();
        for raw in hwnds {
            let iconic = unsafe { IsIconic(HWND(raw as *mut c_void)) }.as_bool();
            let _ = inner.registry.update_minimized(raw, iconic);
        }
    }
    rebuild_snapshot_from_registry(state, true);
    if batch.has_minimize_transition()
        && let Some(ref cb) = state.on_geometry_change
    {
        invoke_tracker_callback(|| cb());
    }
}

unsafe fn process_incremental_win_event(
    tracker_hwnd: HWND,
    state: &TrackerWindowState,
    ev: QueuedWinEvent,
) -> bool {
    match ev.event {
        EVENT_SYSTEM_FOREGROUND => {
            emit_foreground_changed_if_new(state, ev.hwnd, ev.pid);
            unsafe {
                arm_or_flush_frame_coalescer(tracker_hwnd, state, FRAME_BIT_FOREGROUND, ev.hwnd);
            }
            false
        }
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
            if ev.hwnd != 0 {
                let is_min = ev.event == EVENT_SYSTEM_MINIMIZESTART;
                let _ = state.inner.borrow_mut().registry.update_minimized(ev.hwnd, is_min);
            }
            unsafe {
                arm_or_flush_frame_coalescer(tracker_hwnd, state, frame_event_bit(ev.event), 0);
            }
            false
        }
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
            let check_app_hidden = ev.event == EVENT_OBJECT_HIDE;
            let removed = remove_single_hwnd_from_registry(state, ev.hwnd, check_app_hidden);
            let fg_was_target = state
                .snapshot
                .read()
                .map(|s| s.foreground.hwnd == ev.hwnd && ev.hwnd != 0)
                .unwrap_or(false);
            removed || fg_was_target
        }
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
            unsafe { upsert_single_hwnd_in_registry(tracker_hwnd, state, ev.hwnd) }
        }
        EVENT_OBJECT_NAMECHANGE => {
            if ev.hwnd == 0 {
                return false;
            }
            let tracked = state.inner.borrow().registry.contains(ev.hwnd);
            if tracked {
                let title = read_window_title_nonblocking(HWND(ev.hwnd as *mut c_void));
                let title_changed = state.inner.borrow_mut().registry.update_title(ev.hwnd, title);
                let is_fg = state
                    .snapshot
                    .read()
                    .map(|s| s.foreground.hwnd == ev.hwnd)
                    .unwrap_or(false);
                title_changed || is_fg
            } else {
                unsafe { upsert_single_hwnd_in_registry(tracker_hwnd, state, ev.hwnd) }
            }
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            if ev.hwnd != 0 {
                let mut rc = RECT::default();
                let size_changed =
                    if unsafe { GetWindowRect(HWND(ev.hwnd as *mut c_void), &mut rc) }.is_ok() {
                        let cur_w = (rc.right - rc.left).max(0);
                        let cur_h = (rc.bottom - rc.top).max(0);
                        let mut inner = state.inner.borrow_mut();
                        let (_, map_size_changed) = record_geometry_rect_change(
                            &mut inner.last_geometry_rects,
                            ev.hwnd,
                            (rc.left, rc.top, rc.right, rc.bottom),
                        );
                        take_drag_start_size_changed(ev.hwnd, cur_w, cur_h)
                            .unwrap_or(map_size_changed)
                    } else {
                        false
                    };
                set_pending_moved_with_size_flag(ev.hwnd, size_changed);
            }
            mark_pending_geometry_full_scan();
            unsafe { trigger_geometry_change(tracker_hwnd, state) };
            false
        }
        _ => false,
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
                        if unsafe { upsert_single_hwnd_in_registry(hwnd, state, target_hwnd) } {
                            rebuild_snapshot_from_registry(state, true);
                        }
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
                emit_foreground_changed_if_new(state, target_hwnd, 0);
                let missing = !state.inner.borrow().registry.contains(target_hwnd);
                if missing {
                    let _ = unsafe { upsert_single_hwnd_in_registry(hwnd, state, target_hwnd) };
                }
            }
            rebuild_snapshot_from_registry(state, true);
        }
        HSHELL_WINDOWCREATED => {
            if target_hwnd != 0
                && unsafe { upsert_single_hwnd_in_registry(hwnd, state, target_hwnd) }
            {
                rebuild_snapshot_from_registry(state, true);
            }
        }
        HSHELL_WINDOWDESTROYED => {
            if target_hwnd != 0 {
                let removed = remove_single_hwnd_from_registry(state, target_hwnd, false);
                let fg_was_target = state
                    .snapshot
                    .read()
                    .map(|s| s.foreground.hwnd == target_hwnd)
                    .unwrap_or(false);
                if removed || fg_was_target {
                    rebuild_snapshot_from_registry(state, true);
                }
            }
        }
        HSHELL_REDRAW
            if target_hwnd != 0 && state.inner.borrow().registry.contains(target_hwnd) =>
        {
            let title = read_window_title_nonblocking(HWND(target_hwnd as *mut c_void));
            if state
                .inner
                .borrow_mut()
                .registry
                .update_title(target_hwnd, title)
            {
                rebuild_snapshot_from_registry(state, true);
            }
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
                set_pending_moved_with_size_flag(target_raw, true);
            }
        } else if target_raw != 0 && event == EVENT_SYSTEM_MOVESIZEEND {
            let target = HWND(target_raw as *mut c_void);
            let mut rc = RECT::default();
            let size_changed = if unsafe { GetWindowRect(target, &mut rc) }.is_ok() {
                let cur_w = (rc.right - rc.left).max(0);
                let cur_h = (rc.bottom - rc.top).max(0);
                let rect = (rc.left, rc.top, rc.right, rc.bottom);
                let mut inner = state.inner.borrow_mut();
                let (_, map_size_changed) =
                    record_geometry_rect_change(&mut inner.last_geometry_rects, target_raw, rect);
                take_drag_start_size_changed(target_raw, cur_w, cur_h).unwrap_or(map_size_changed)
            } else {
                false
            };
            set_pending_moved_with_size_flag(target_raw, size_changed);
            mark_pending_geometry_full_scan();
        }
        unsafe { trigger_geometry_change(hwnd, &state) };
    }
}

unsafe fn handle_winevent_message(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
        let (mut batch, overflow) = drain_incremental_win_events();
        if wparam.0 != 0 {
            batch.push(QueuedWinEvent {
                event: wparam.0 as u32,
                hwnd: lparam.0,
                pid: 0,
            });
        }
        if overflow {
            recompute_full_snapshot(&state, true, true);
        } else {
            let mut needs_rebuild = false;
            for ev in batch {
                if unsafe { process_incremental_win_event(hwnd, &state, ev) } {
                    needs_rebuild = true;
                }
            }
            if needs_rebuild {
                rebuild_snapshot_from_registry(&state, true);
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
                    unsafe { apply_coalesced_frame_batch(hwnd, &state, batch) };
                }
            }
            true
        }
        SINGLE_REPROBE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SINGLE_REPROBE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let targets: Vec<isize> = state
                    .inner
                    .borrow_mut()
                    .pending_single_reprobes
                    .drain()
                    .collect();
                let mut changed = false;
                for raw in targets {
                    if unsafe { upsert_single_hwnd_in_registry(hwnd, &state, raw) } {
                        changed = true;
                    }
                }
                if changed {
                    rebuild_snapshot_from_registry(&state, true);
                }
            }
            true
        }
        RECONCILE_TIMER_ID => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && needs_liveness_rescan(&state.snapshot)
            {
                recompute_full_snapshot(&state, true, true);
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
                rebuild_snapshot_from_registry(&state, true);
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
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        tracker_wnd_proc_inner(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn tracker_wnd_proc_inner(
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
            unsafe { handle_winevent_message(hwnd, wparam, lparam) };
            LRESULT(0)
        }
        WM_TRACKER_REFRESH => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.refresh_pending.store(false, Ordering::Release);
                if wparam.0 != 0 {
                    let fresh_pins = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
                    state.inner.borrow_mut().pinned = fresh_pins;
                }
                recompute_full_snapshot(&state, true, true);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                recompute_full_snapshot(&state, true, true);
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
