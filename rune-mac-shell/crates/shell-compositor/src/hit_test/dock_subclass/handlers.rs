//! Per-message handlers extracted from [`super::subclass::subclass_proc`].

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Shell::{DefSubclassProc, DragAcceptFiles, HDROP, RemoveWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    HTCLIENT, HTTRANSPARENT, KillTimer, MSG, PM_REMOVE, PeekMessageW, SetTimer, WM_MOUSEMOVE,
};

use crate::window_style::get_hwnd_dpi_scale;

use super::super::geometry::{
    client_to_screen_px, decode_lparam_screen_xy, modifiers_from_mouse_wparam,
    sync_cursor_screen_point, validate_and_complete_paint,
};
use super::super::guards::{
    DOCK_ANIM_TIMER_ID, DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, DOCK_LONG_PRESS_MS,
    DOCK_LONG_PRESS_TIMER_ID, MK_LBUTTON_MASK, decode_wm_dpichanged, decode_wm_windowpos,
    is_applying_dpi_sync, is_repositioning_hwnd, post_wm_app_state_updated,
};
use super::super::setting_change::DisplayChangeKind;
use super::capture::{
    arm_mouse_leave_tracking, reconcile_hover_after_capture_end, release_capture_if_held,
};
use super::drop_files::decode_drop_files;
use super::events::{DockDragCaptureCancelReason, DockSurfaceEvent};
use super::state::{DockPressState, SubclassState};
use super::subclass::subclass_proc;

#[inline]
pub(in crate::hit_test) fn exceeds_drag_threshold(dx: i32, dy: i32, scale: f32) -> bool {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let dx_dip = (dx as f32).abs() / safe_scale;
    let dy_dip = (dy as f32).abs() / safe_scale;
    dx_dip > DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP || dy_dip > DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP
}

fn clear_hover_and_notify(hwnd: HWND, state: &SubclassState, post_update_if_vsync: bool) {
    if state.dock_hovered.swap(false, Ordering::AcqRel) {
        state.pointer_dirty.store(true, Ordering::Release);
        state.emit(DockSurfaceEvent::PointerLeave);
        if post_update_if_vsync
            && state.vsync_hover_sampling.load(Ordering::Acquire)
            && !state.state_update_pending.load(Ordering::Acquire)
        {
            let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
        }
    }
}

fn is_repositioning(hwnd: HWND, state: &SubclassState) -> bool {
    is_repositioning_hwnd(hwnd.0 as isize) || state.is_repositioning_hwnd.load(Ordering::Acquire)
}

pub(super) fn handle_nchittest(hwnd: HWND, lparam: LPARAM, dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        // SAFETY: `dw_ref_data` is a live `Arc::into_raw` pointer owned by this subclass
        // until `RemoveWindowSubclass` completes.
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if state.regions.is_click_through_all() {
            if state.pointer_drag_capturing.swap(false, Ordering::AcqRel) {
                release_capture_if_held(hwnd, true);
                state.emit_drag_cancel(DockDragCaptureCancelReason::CancelMode);
            }
            state.tracking_mouse_leave.store(false, Ordering::Release);
            clear_hover_and_notify(hwnd, state, true);
            return LRESULT(HTTRANSPARENT as isize);
        }
        let (sx, sy) = decode_lparam_screen_xy(lparam.0);
        let mut pt = POINT { x: sx, y: sy };
        // SAFETY: `hwnd` is the active window receiving `WM_NCHITTEST`; `pt` is valid.
        if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
            return if state.regions.contains_point(pt.x, pt.y) {
                LRESULT(HTCLIENT as isize)
            } else {
                if !state.pointer_drag_capturing.load(Ordering::Acquire) {
                    clear_hover_and_notify(hwnd, state, true);
                }
                LRESULT(HTTRANSPARENT as isize)
            };
        }
        if !state.pointer_drag_capturing.load(Ordering::Acquire) {
            clear_hover_and_notify(hwnd, state, true);
        }
    }
    LRESULT(HTTRANSPARENT as isize)
}

pub(super) fn handle_left_button_down(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    let mut sync_winit_pos = false;
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.has_active_press.store(true, Ordering::Release);
        sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
        let (cx, cy) = decode_lparam_screen_xy(lparam.0);
        let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
        let scale = state.cached_dpi_scale(hwnd);
        let modifiers = modifiers_from_mouse_wparam(wparam.0);
        let timestamp_ms = state.elapsed_ms();
        if state.long_press_enabled.load(Ordering::Acquire) {
            if let Ok(mut guard) = state.active_press.lock() {
                *guard = Some(DockPressState {
                    down_client_px: (cx, cy),
                    down_physical_cursor_px: sync_cursor_screen_point(),
                    down_at: Instant::now(),
                    modifiers,
                    moved_beyond_threshold: false,
                    long_press_fired: false,
                });
            }
            unsafe {
                let _ = SetTimer(
                    Some(hwnd),
                    DOCK_LONG_PRESS_TIMER_ID,
                    DOCK_LONG_PRESS_MS,
                    None,
                );
            }
        }
        state.emit(DockSurfaceEvent::PointerDown {
            client_x_px: cx,
            client_y_px: cy,
            client_x_dip: cx as f32 / scale,
            client_y_dip: cy as f32 / scale,
            screen_x: sx,
            screen_y: sy,
            modifiers,
            timestamp_ms,
        });
    }
    if sync_winit_pos {
        // Ensure winit/Rune's cached pointer position matches the click coordinate when
        // passive hover `WM_MOUSEMOVE` storms were absorbed by the VSync fast path.
        unsafe {
            let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_mouse_move(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        let left_down = (wparam.0 & MK_LBUTTON_MASK) != 0;
        if state.vsync_hover_sampling.load(Ordering::Acquire)
            && !left_down
            && !state.regions.is_click_through_all()
            && !state.pointer_drag_capturing.load(Ordering::Acquire)
            && !state.has_active_press.load(Ordering::Acquire)
        {
            // Lock-free, zero-PeekMessageW <0.02 ms VSync hover fast path: mark dirty and
            // request a single coalesced next-frame wakeup; the display tick samples latest
            // `GetCursorPos` + `ScreenToClient` once per VSync instead of blocking on
            // 500–1000 Hz mouse bursts.
            state.dock_hovered.store(true, Ordering::Release);
            arm_mouse_leave_tracking(hwnd, state);
            state.pointer_dirty.store(true, Ordering::Release);
            if !state.anim_timer_active.load(Ordering::Acquire)
                && !state.state_update_pending.load(Ordering::Acquire)
            {
                let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            }
            return LRESULT(0);
        }
    }
    let mut latest_wparam = wparam;
    let mut latest_lparam = lparam;
    let mut peeked = MSG::default();
    while unsafe {
        PeekMessageW(&mut peeked, Some(hwnd), WM_MOUSEMOVE, WM_MOUSEMOVE, PM_REMOVE).as_bool()
    } {
        latest_wparam = peeked.wParam;
        latest_lparam = peeked.lParam;
    }
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if state.regions.is_click_through_all() {
            if state.pointer_drag_capturing.swap(false, Ordering::AcqRel) {
                release_capture_if_held(hwnd, true);
                state.emit_drag_cancel(DockDragCaptureCancelReason::CancelMode);
            }
            state.tracking_mouse_leave.store(false, Ordering::Release);
            clear_hover_and_notify(hwnd, state, false);
            return unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) };
        }

        let drag_capturing = state.pointer_drag_capturing.load(Ordering::Acquire);
        let active_press = state.has_active_press.load(Ordering::Acquire);
        if !drag_capturing {
            state.dock_hovered.store(true, Ordering::Release);
            arm_mouse_leave_tracking(hwnd, state);
        }
        let (cx, cy) = decode_lparam_screen_xy(latest_lparam.0);
        let scale = state.cached_dpi_scale(hwnd);
        let mut cancel_timer = false;
        if active_press
            && let Ok(mut guard) = state.active_press.lock()
            && let Some(press) = guard.as_mut()
            && !press.moved_beyond_threshold
            && exceeds_drag_threshold(
                cx - press.down_client_px.0,
                cy - press.down_client_px.1,
                scale,
            )
        {
            press.moved_beyond_threshold = true;
            cancel_timer = true;
        }
        if cancel_timer {
            unsafe {
                let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
            }
        }
        let has_hook = state
            .on_event
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        if has_hook {
            let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
            let modifiers = modifiers_from_mouse_wparam(latest_wparam.0);
            state.emit(DockSurfaceEvent::PointerMove {
                client_x_px: cx,
                client_y_px: cy,
                client_x_dip: cx as f32 / scale,
                client_y_dip: cy as f32 / scale,
                screen_x: sx,
                screen_y: sy,
                modifiers,
            });
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) }
}

pub(super) fn handle_mouse_leave(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.tracking_mouse_leave.store(false, Ordering::Release);
        if !state.pointer_drag_capturing.load(Ordering::Acquire) {
            state.dock_hovered.store(false, Ordering::Release);
            state.pointer_dirty.store(true, Ordering::Release);
            state.emit(DockSurfaceEvent::PointerLeave);
            if state.vsync_hover_sampling.load(Ordering::Acquire)
                && !state.state_update_pending.load(Ordering::Acquire)
            {
                let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_left_button_up(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    let mut sync_winit_pos = false;
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.has_active_press.store(false, Ordering::Release);
        sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
        unsafe {
            let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
        }
        // Unconditionally release drag capture BEFORE emitting PointerUp so Win32's
        // synchronous `WM_CAPTURECHANGED` does not emit a spurious cancel notification
        // and downstream handlers never observe stuck mouse capture.
        let was_drag_capturing = state.pointer_drag_capturing.swap(false, Ordering::AcqRel);
        if was_drag_capturing {
            release_capture_if_held(hwnd, true);
        }
        let press = state
            .active_press
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        let (cx, cy) = decode_lparam_screen_xy(lparam.0);
        let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
        let scale = state.cached_dpi_scale(hwnd);
        let modifiers = modifiers_from_mouse_wparam(wparam.0);
        let (held_ms, dragged) = match press {
            Some(p) => (
                p.down_at.elapsed().as_millis() as u64,
                was_drag_capturing
                    || p.moved_beyond_threshold
                    || exceeds_drag_threshold(
                        cx - p.down_client_px.0,
                        cy - p.down_client_px.1,
                        scale,
                    ),
            ),
            None => (0, was_drag_capturing),
        };
        state.emit(DockSurfaceEvent::PointerUp {
            client_x_px: cx,
            client_y_px: cy,
            client_x_dip: cx as f32 / scale,
            client_y_dip: cy as f32 / scale,
            screen_x: sx,
            screen_y: sy,
            modifiers,
            held_ms,
            dragged,
        });
        if was_drag_capturing {
            reconcile_hover_after_capture_end(hwnd, state, Some((cx, cy)));
        }
    }
    if sync_winit_pos {
        unsafe {
            let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_other_mouse_button(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
    is_button_down: bool,
) -> LRESULT {
    let mut sync_winit_pos = false;
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
        if is_button_down {
            state.has_active_press.store(false, Ordering::Release);
            unsafe {
                let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
            }
            if let Ok(mut guard) = state.active_press.lock() {
                *guard = None;
            }
        }
    }
    if sync_winit_pos {
        unsafe {
            let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

fn handle_unexpected_capture_cancel(
    hwnd: HWND,
    dw_ref_data: usize,
    reason: DockDragCaptureCancelReason,
) {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.has_active_press.store(false, Ordering::Release);
        unsafe {
            let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
        }
        if let Ok(mut guard) = state.active_press.lock() {
            *guard = None;
        }
        let was_capturing = state.pointer_drag_capturing.swap(false, Ordering::AcqRel);
        // In real Win32 external capture loss, `GetCapture()` is already the new window so
        // this check is false; for synthetic `WM_CAPTURECHANGED(0, 0)` it guarantees no
        // leftover thread capture remains bound to `hwnd`.
        release_capture_if_held(hwnd, false);
        if was_capturing {
            state.emit_drag_cancel(reason);
            reconcile_hover_after_capture_end(hwnd, state, None);
        }
    }
}

pub(super) fn handle_capture_changed(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    // Ignore synchronous self-capture notifications (`lParam == hwnd`), e.g. when winit
    // and `ClickThroughSubclass` both call `SetCapture(hwnd)` on the same Dock HWND.
    if lparam.0 == hwnd.0 as isize {
        return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
    }
    handle_unexpected_capture_cancel(hwnd, dw_ref_data, DockDragCaptureCancelReason::CaptureChanged);
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_cancel_mode(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    handle_unexpected_capture_cancel(hwnd, dw_ref_data, DockDragCaptureCancelReason::CancelMode);
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_long_press_timer(hwnd: HWND, dw_ref_data: usize) -> LRESULT {
    unsafe {
        let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
    }
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        let scale = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
        let event_payload = if let Ok(mut guard) = state.active_press.lock()
            && let Some(press) = guard.as_mut()
            && !press.moved_beyond_threshold
            && !press.long_press_fired
        {
            let physical_drifted = press
                .down_physical_cursor_px
                .zip(sync_cursor_screen_point())
                .is_some_and(|((dsx, dsy), (csx, csy))| {
                    exceeds_drag_threshold(csx - dsx, csy - dsy, scale)
                });
            if physical_drifted {
                press.moved_beyond_threshold = true;
                None
            } else {
                press.long_press_fired = true;
                let (cx, cy) = press.down_client_px;
                let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                let held_ms = press
                    .down_at
                    .elapsed()
                    .as_millis()
                    .max(u128::from(DOCK_LONG_PRESS_MS)) as u64;
                Some(DockSurfaceEvent::LongPress {
                    client_x_px: cx,
                    client_y_px: cy,
                    client_x_dip: cx as f32 / scale,
                    client_y_dip: cy as f32 / scale,
                    screen_x: sx,
                    screen_y: sy,
                    modifiers: press.modifiers,
                    held_ms,
                })
            }
        } else {
            None
        };
        if let Some(ev) = event_payload {
            state.emit(ev);
        }
    }
    LRESULT(0)
}

pub(super) fn handle_anim_timer(dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.emit(DockSurfaceEvent::AnimTick);
    }
    LRESULT(0)
}

pub(super) fn handle_state_updated(dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.state_update_pending.store(false, Ordering::Release);
        state.emit(DockSurfaceEvent::StateUpdated);
    }
    LRESULT(0)
}

pub(super) fn handle_drop_files(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 && wparam.0 != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        let drop_ev = decode_drop_files(hwnd, HDROP(wparam.0 as *mut _));
        state.emit(DockSurfaceEvent::DropFiles(drop_ev));
        return LRESULT(0);
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_paint(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if is_repositioning(hwnd, state) || state.paint_suppressed.load(Ordering::Acquire) {
            validate_and_complete_paint(hwnd);
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_windowposchanged(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if is_repositioning(hwnd, state) {
            if !is_applying_dpi_sync(hwnd.0 as isize) {
                let geom = decode_wm_windowpos(lparam);
                state.pending_dpi.record_geometry_change(geom.pos_px, geom.size_px);
                let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            }
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_size(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if is_repositioning(hwnd, state) {
            if !is_applying_dpi_sync(hwnd.0 as isize) {
                let w = (lparam.0 & 0xFFFF) as u16 as i32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u16 as i32;
                state.pending_dpi.record_geometry_change(None, Some((w, h)));
                let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            }
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_move(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        if is_repositioning(hwnd, state) {
            if !is_applying_dpi_sync(hwnd.0 as isize) {
                let (x, y) = decode_lparam_screen_xy(lparam.0);
                state.pending_dpi.record_geometry_change(Some((x, y)), None);
                let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            }
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_dpichanged(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        let pending = decode_wm_dpichanged(wparam, lparam);
        let live_scale = if pending.dpi_x > 0 || pending.dpi_y > 0 {
            pending.dpi_scale()
        } else {
            get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5)
        };
        state.update_cached_dpi_scale(live_scale);
        if is_repositioning(hwnd, state) {
            // Record lock-free dirty slot and swallow synchronous WM_DPICHANGED while
            // cross-monitor SetWindowPos is in flight, blocking winit/Windows bounce-back
            // SetWindowPos ping-pong across x = 0.
            state.pending_dpi.record_dpi_change(pending);
            let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
            return LRESULT(0);
        }
        if is_applying_dpi_sync(hwnd.0 as isize) {
            return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
        }
        state.pending_dpi.record_dpi_change(pending);
        let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
        state.try_emit_display_change(DisplayChangeKind::DpiChanged);
        return r;
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

pub(super) fn handle_displaychange(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const SubclassState) };
        state.try_emit_display_change(DisplayChangeKind::DisplayChange);
    }
    r
}

pub(super) fn handle_ncdestroy(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    // SAFETY: Cleanly uninstall this subclass before the HWND disappears.
    unsafe {
        let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
        let _ = KillTimer(Some(hwnd), DOCK_ANIM_TIMER_ID);
        let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), uid_subclass);
    }
    if dw_ref_data != 0 {
        // SAFETY: `dw_ref_data` was produced by `Arc::into_raw` in `install`.
        let state_ptr = dw_ref_data as *const SubclassState;
        let (was_capturing, cancel_cb) = unsafe {
            (*state_ptr).has_active_press.store(false, Ordering::Release);
            let was = (*state_ptr)
                .pointer_drag_capturing
                .swap(false, Ordering::AcqRel);
            let cb = (*state_ptr).take_drag_cancel_hook();
            (*state_ptr).clear_hooks();
            (*state_ptr).anim_timer_active.store(false, Ordering::Release);
            if let Ok(mut guard) = (*state_ptr).anim_timer_period.lock() {
                *guard = None;
            }
            if (*state_ptr).file_drop_enabled.load(Ordering::Acquire) {
                DragAcceptFiles(hwnd, false);
            }
            (was, cb)
        };
        release_capture_if_held(hwnd, was_capturing);
        if was_capturing && let Some(cb) = cancel_cb {
            cb(DockDragCaptureCancelReason::Teardown);
        }
        let already_detached = unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
        if !already_detached {
            // SAFETY: `detached` transitioned `false -> true` exactly once.
            unsafe {
                drop(Arc::from_raw(state_ptr));
            }
        }
    }
    // SAFETY: Forward `WM_NCDESTROY` down the subclass chain.
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}
