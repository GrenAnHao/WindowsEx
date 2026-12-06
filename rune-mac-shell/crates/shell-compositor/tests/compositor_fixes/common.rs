//! Shared imports and helpers for the `compositor_fixes` integration test topic modules.

pub(crate) use std::sync::atomic::{AtomicBool, Ordering};
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::time::{Duration, Instant};

pub(crate) use shell_compositor::{
    BackdropRegion, BackdropStyle, ClickThroughSubclass, DOCK_ANIM_TIMER_ID,
    DOCK_ANIM_TIMER_INTERVAL_MS, DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, DOCK_LONG_PRESS_TIMER_ID,
    DisplayChangeKind, DockDragCaptureCancelReason, DockSurfaceEvent, HostBackdropController,
    InteractiveHitRegions, MenuDragTarget, MenuSurfaceEvent, MenuSurfaceSubclass, MonitorBoundsPx,
    OutsideClickDismissGuard, OutsideClickDismissOptions, PopoverAnchor, PopoverDismissTarget,
    RectPx, WM_APP_STATE_UPDATED, compute_popover_rect_px,
    expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale, hide_overlay_window,
    hide_volume_hud_window, hit_test_menubar_and_popover_rects,
    hit_test_menubar_and_popover_with_card_px, post_wm_app_state_updated,
    set_shell_overlay_fullscreen_hidden, show_popover_window_with_margin, show_volume_hud_window,
    sync_cursor_screen_point,
};
pub(crate) use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
pub(crate) use windows::Win32::Graphics::Gdi::ClientToScreen;
pub(crate) use windows::Win32::System::LibraryLoader::GetModuleHandleW;
pub(crate) use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
pub(crate) use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_WNDPROC,
    GetForegroundWindow, GetWindowRect, HTCLIENT, HTTRANSPARENT, IsWindowVisible, MSG, PM_REMOVE,
    PeekMessageW, PostMessageW, SendMessageW, SetWindowLongPtrW, TranslateMessage, WINDOW_STYLE,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_TIMER, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
pub(crate) use windows_core::w;

pub(crate) const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

pub(crate) fn create_test_hwnd(title: windows_core::PCWSTR, x: i32, y: i32, w_px: i32, h_px: i32) -> HWND {
    const SS_NOTIFY: u32 = 0x0100;
    unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            title,
            WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
            x,
            y,
            w_px,
            h_px,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    }
}

pub(crate) fn pump_window_messages(hwnd: HWND) {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}

pub(crate) fn pack_client_xy(x: i32, y: i32) -> LPARAM {
    let packed = ((y as i16 as u16 as usize) << 16) | (x as i16 as u16 as usize);
    LPARAM(packed as isize)
}

pub(crate) fn pack_screen_from_client(hwnd: HWND, cx: i32, cy: i32) -> LPARAM {
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        assert!(ClientToScreen(hwnd, &mut pt).as_bool());
    }
    pack_client_xy(pt.x, pt.y)
}
