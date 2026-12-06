//! Per-message handlers extracted from [`super::menu_surface::menu_surface_subclass_proc`].
//!
//! Each `handle_*` owns one `match umsg` arm verbatim; the proc dispatches to them without
//! reordering side effects. Giant-handler bodies live here so the subclass proc stays a thin,
//! single-responsibility dispatcher and the `WM_CAPTURECHANGED` self-capture guard stays inline
//! in `menu_surface.rs` where the architecture redline pins it.

use std::mem::size_of;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LMENU, VK_MENU,
    VK_RMENU,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::Shell::DefSubclassProc;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, HTCLIENT, HTTRANSPARENT, MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SYSKEYDOWN,
};

use super::geometry::{
    RectPx, client_to_screen_px, decode_lparam_screen_xy, is_vk_down_live,
    modifiers_from_mouse_wparam, screen_to_client_px, validate_and_complete_paint,
};
use super::guards::{
    MK_LBUTTON_MASK, RAW_MOUSE_MOVE_ABSOLUTE_FLAG, decode_wm_dpichanged, decode_wm_windowpos,
    is_applying_dpi_sync, is_repositioning_hwnd, post_wm_app_state_updated,
};
use super::menu_surface::{MenuSurfaceState, decode_setting_change_area};
use super::setting_change::{DisplayChangeKind, SettingChangeEvent};
use crate::MenuSurfaceEvent;

/// `WM_MOUSEACTIVATE`: block activation unless the surface opted in.
pub(super) fn handle_mouse_activate(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if !state.allow_activate {
            return LRESULT(MA_NOACTIVATE as isize);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_NCHITTEST`: resolve `HTCLIENT` / `HTTRANSPARENT` from interactive client rects.
pub(super) fn handle_nchittest(hwnd: HWND, lparam: LPARAM, dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if state.paint_suppressed.load(Ordering::Acquire) {
            return LRESULT(HTTRANSPARENT as isize);
        }
        let (sx, sy) = decode_lparam_screen_xy(lparam.0);
        let mut pt = POINT { x: sx, y: sy };
        let mapped = unsafe { ScreenToClient(hwnd, &mut pt).as_bool() };
        let mut client_rc = RECT::default();
        let (client_w, client_h) = if unsafe { GetClientRect(hwnd, &mut client_rc).is_ok() } {
            (
                (client_rc.right - client_rc.left).max(0),
                (client_rc.bottom - client_rc.top).max(0),
            )
        } else {
            (0, 0)
        };

        if state.menubar_full_client_hit_test.load(Ordering::Acquire) {
            if mapped
                && client_w > 0
                && client_h > 0
                && pt.x >= 0
                && pt.x < client_w
                && pt.y >= 0
                && pt.y < client_h
            {
                return LRESULT(HTCLIENT as isize);
            }
            return LRESULT(HTTRANSPARENT as isize);
        }

        if let Some(rect) = state.interactive_client_rect.load() {
            if !mapped {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let has_extra = state
                .extra_interactive_client_rects
                .try_read()
                .is_ok_and(|extra| !extra.is_empty());
            // Origin-anchored MenuBar bar rects (`left == 0 && top == 0`, unlike inset
            // shadow-margin Popover/Spotlight cards where `left > 0 || top > 0`) union
            // with live `GetClientRect` so a temporarily stale or un-synced width/height
            // never causes click-through inside `(0 <= cx < client_w && 0 <= cy < client_h)`.
            let effective = if !has_extra
                && rect.left == 0
                && rect.top == 0
                && client_w > 0
                && client_h > 0
            {
                RectPx::new(0, 0, rect.right.max(client_w), rect.bottom.max(client_h))
            } else {
                rect
            };
            if effective.contains(pt.x, pt.y) {
                return LRESULT(HTCLIENT as isize);
            }
            if let Ok(extra) = state.extra_interactive_client_rects.try_read()
                && extra.iter().any(|r| r.contains(pt.x, pt.y))
            {
                return LRESULT(HTCLIENT as isize);
            }
            return LRESULT(HTTRANSPARENT as isize);
        }
    }
    LRESULT(HTCLIENT as isize)
}

/// `WM_MOUSEMOVE`: coalesce queued moves, arm leave tracking, emit the latest point.
pub(super) fn handle_mousemove(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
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
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if !state.tracking_mouse_leave.swap(true, Ordering::AcqRel) {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut tme) }.is_err() {
                state.tracking_mouse_leave.store(false, Ordering::Release);
            }
        }
        if state.has_event_hook() {
            let (cx, cy) = decode_lparam_screen_xy(latest_lparam.0);
            let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
            let modifiers = modifiers_from_mouse_wparam(latest_wparam.0);
            let left_button_down = (latest_wparam.0 & MK_LBUTTON_MASK) != 0;
            if !left_button_down && state.drag_capturing.swap(false, Ordering::AcqRel) {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            state.emit(MenuSurfaceEvent::MouseMove {
                client_x: cx,
                client_y: cy,
                screen_x: sx,
                screen_y: sy,
                modifiers,
                left_button_down,
            });
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) }
}

/// `WM_MOUSELEAVE`: clear leave tracking and emit a leave event.
pub(super) fn handle_mouseleave(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        state.tracking_mouse_leave.store(false, Ordering::Release);
        state.emit(MenuSurfaceEvent::MouseLeave);
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_APP_STATE_UPDATED`: clear the coalescing latch and emit `StateUpdated`.
pub(super) fn handle_app_state_updated(dw_ref_data: usize) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        state.state_update_pending.store(false, Ordering::Release);
        state.emit(MenuSurfaceEvent::StateUpdated);
    }
    LRESULT(0)
}

/// `WM_INPUT`: accumulate raw relative mouse dY for live hover sampling.
pub(super) fn handle_raw_input(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if state.raw_input_registered.load(Ordering::Acquire) {
            let mut raw = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            let header_size = size_of::<RAWINPUTHEADER>() as u32;
            let bytes = unsafe {
                GetRawInputData(
                    HRAWINPUT(lparam.0 as *mut _),
                    RID_INPUT,
                    Some((&mut raw as *mut RAWINPUT).cast()),
                    &mut size,
                    header_size,
                )
            };
            if bytes != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
                // SAFETY: `header.dwType == RIM_TYPEMOUSE` guarantees the `mouse` union field is active.
                let mouse = unsafe { raw.data.mouse };
                let is_abs = (mouse.usFlags.0 & RAW_MOUSE_MOVE_ABSOLUTE_FLAG) != 0;
                state.raw_mouse_is_absolute.store(is_abs, Ordering::Release);
                if !is_abs && mouse.lLastY > 0 {
                    state.raw_mouse_dy_px.fetch_add(mouse.lLastY, Ordering::Relaxed);
                }
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_LBUTTONDOWN` / `WM_LBUTTONDBLCLK` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN`: mouse-down hook,
/// optional drag capture, and `MouseDown` emission.
pub(super) fn handle_button_down(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let (cx, cy) = decode_lparam_screen_xy(lparam.0);
        let mouse_cb = state
            .on_mouse_down
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = mouse_cb {
            cb(umsg, cx, cy);
        }
        if (umsg == WM_LBUTTONDOWN || umsg == WM_LBUTTONDBLCLK)
            && state.capture_on_left_down.load(Ordering::Acquire)
        {
            let should_capture = {
                let guard = state
                    .capture_regions
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match guard.as_ref() {
                    Some(regions) => regions.contains_point(cx, cy),
                    None => true,
                }
            };
            if should_capture {
                unsafe {
                    let _ = SetCapture(hwnd);
                }
                state.drag_capturing.store(true, Ordering::Release);
            }
        }
        if state.has_event_hook() {
            let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
            let modifiers = modifiers_from_mouse_wparam(wparam.0);
            state.emit(MenuSurfaceEvent::MouseDown {
                msg: umsg,
                client_x: cx,
                client_y: cy,
                screen_x: sx,
                screen_y: sy,
                modifiers,
            });
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_LBUTTONUP` / `WM_RBUTTONUP`: release capture on left-up and emit `MouseUp`.
pub(super) fn handle_button_up(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if umsg == WM_LBUTTONUP && state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if state.has_event_hook() {
            let (cx, cy) = decode_lparam_screen_xy(lparam.0);
            let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
            let modifiers = modifiers_from_mouse_wparam(wparam.0);
            state.emit(MenuSurfaceEvent::MouseUp {
                msg: umsg,
                client_x: cx,
                client_y: cy,
                screen_x: sx,
                screen_y: sy,
                modifiers,
            });
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_MOUSEWHEEL`: emit a `MouseWheel` event with client-space coordinates.
pub(super) fn handle_mousewheel(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if state.has_event_hook() {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            let (sx, sy) = decode_lparam_screen_xy(lparam.0);
            let (cx, cy) = screen_to_client_px(hwnd, sx, sy);
            let modifiers = modifiers_from_mouse_wparam(wparam.0 & 0xFFFF);
            state.emit(MenuSurfaceEvent::MouseWheel {
                delta,
                client_x: cx,
                client_y: cy,
                screen_x: sx,
                screen_y: sy,
                modifiers,
            });
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_SYSKEYDOWN` / `WM_SYSKEYUP` / `WM_KEYDOWN` / `WM_KEYUP`: live `VK_MENU` (`Alt`) edge tracking.
pub(super) fn handle_key(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let vk = wparam.0 as u16;
        if vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0 {
            let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
            let alt_down = if umsg == WM_KEYDOWN || umsg == WM_SYSKEYDOWN {
                true
            } else if vk == VK_LMENU.0 {
                is_vk_down_live(VK_RMENU)
            } else if vk == VK_RMENU.0 {
                is_vk_down_live(VK_LMENU)
            } else {
                false
            };
            let prev = state.last_alt_down.swap(alt_down, Ordering::AcqRel);
            if prev != alt_down {
                state.emit(MenuSurfaceEvent::AltKeyChanged { alt_down });
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_SETTINGCHANGE`: forward classified setting-change broadcasts.
pub(super) fn handle_setting_change(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        if state.has_event_hook() {
            let action = wparam.0 as u32;
            let area = decode_setting_change_area(lparam);
            state.emit(MenuSurfaceEvent::SettingChange(SettingChangeEvent::from_raw(
                action, area,
            )));
        }
    }
    r
}

/// `WM_PAINT`: validate without painting while repositioning or paint-suppressed.
pub(super) fn handle_paint(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
            || state.is_repositioning_hwnd.load(Ordering::Acquire);
        if repositioning || state.paint_suppressed.load(Ordering::Acquire) {
            validate_and_complete_paint(hwnd);
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

/// `WM_WINDOWPOSCHANGED`: record pending geometry while repositioning.
pub(super) fn handle_windowposchanged(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
            || state.is_repositioning_hwnd.load(Ordering::Acquire);
        if repositioning {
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

/// `WM_SIZE`: record pending size while repositioning.
pub(super) fn handle_size(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
            || state.is_repositioning_hwnd.load(Ordering::Acquire);
        if repositioning {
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

/// `WM_MOVE`: record pending position while repositioning.
pub(super) fn handle_move(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
            || state.is_repositioning_hwnd.load(Ordering::Acquire);
        if repositioning {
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

/// `WM_DPICHANGED`: route to pending-DPI recording or emit a `DpiChanged` display change.
pub(super) fn handle_dpichanged(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        let pending = decode_wm_dpichanged(wparam, lparam);
        let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
            || state.is_repositioning_hwnd.load(Ordering::Acquire);
        if repositioning {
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

/// `WM_DISPLAYCHANGE`: emit a `DisplayChange` display change after default processing.
pub(super) fn handle_displaychange(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    dw_ref_data: usize,
) -> LRESULT {
    let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
    if dw_ref_data != 0 {
        let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
        state.try_emit_display_change(DisplayChangeKind::DisplayChange);
    }
    r
}
