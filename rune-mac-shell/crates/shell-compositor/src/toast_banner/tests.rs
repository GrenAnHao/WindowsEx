use super::*;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT,
    IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_NCHITTEST,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::w;

fn pack_lparam_xy(x: i32, y: i32) -> LPARAM {
    let lx = (x as i16 as u16) as usize;
    let ly = (y as i16 as u16) as usize;
    LPARAM((lx | (ly << 16)) as isize)
}

#[test]
fn placement_anchors_top_right_on_cursor_monitor_without_double_menubar_deduction() {
    // Case 1: Primary 150% DPI monitor whose rcWork already deducted MenuBar (28 * 1.5 = 42px).
    let primary_with_work = CursorMonitorInfo {
        monitor_bounds_px: MonitorBoundsPx::new(0, 0, 2560, 1440),
        work_area_px: MonitorBoundsPx::new(0, 42, 2560, 1440),
        dpi_scale: 1.5,
    };
    let p1 = compute_toast_banner_placement(
        (344.0, 164.0),
        28.0,
        TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
        TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
        TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
        primary_with_work,
    );
    // Right edge: 2560 - round(16 * 1.5) = 2560 - 24 = 2536; width = round(344 * 1.5) = 516.
    assert_eq!(p1.content_rect_px.right, 2536);
    assert_eq!(p1.content_rect_px.width(), 516);
    // Top edge: max(42, 0 + 42) + round(12 * 1.5) = 42 + 18 = 60 (NO double deduction!).
    assert_eq!(p1.content_rect_px.top, 60);
    // Shadow margin = ceil(36 * 1.5) = 54 px on every side.
    assert_eq!(p1.outer_window_rect_px.left, p1.content_rect_px.left - 54);
    assert_eq!(p1.outer_window_rect_px.top, p1.content_rect_px.top - 54);
    assert_eq!(p1.outer_window_rect_px.right, p1.content_rect_px.right + 54);
    assert_eq!(p1.outer_window_rect_px.bottom, p1.content_rect_px.bottom + 54);
    assert!((p1.content_offset_dip.0 - 36.0).abs() < 1e-3);
    assert!((p1.content_offset_dip.1 - 36.0).abs() < 1e-3);

    // Case 2: Left secondary monitor at negative X `[-1920, 0)` @ 100% DPI where rcWork did NOT
    // deduct MenuBar yet (`work.top == monitor.top == 0`).
    let left_secondary = CursorMonitorInfo {
        monitor_bounds_px: MonitorBoundsPx::new(-1920, 0, 0, 1080),
        work_area_px: MonitorBoundsPx::new(-1920, 0, 0, 1080),
        dpi_scale: 1.0,
    };
    let p2 = compute_toast_banner_placement(
        (344.0, 77.0),
        28.0,
        16.0,
        12.0,
        36.0,
        left_secondary,
    );
    // Must sit at right edge of left monitor (`0 - 16 = -16`) and clear MenuBar (`28 + 12 = 40`).
    assert_eq!(p2.content_rect_px.right, -16);
    assert_eq!(p2.content_rect_px.left, -16 - 344);
    assert_eq!(p2.content_rect_px.top, 40);
    assert_eq!(p2.outer_window_rect_px.left, -16 - 344 - 36);
    assert_eq!(p2.outer_window_rect_px.top, 4);
}

#[test]
fn hit_regions_and_backdrop_regions_preserve_shadow_margin_and_10dip_card_gap() {
    let card1 = [36.0, 36.0, 344.0, 77.0];
    let card2 = [36.0, 123.0, 344.0, 77.0]; // 36 + 77 + 10 = 123
    let scale = 1.5;

    let hits = card_dip_rects_to_hit_regions_px(&[card1, card2], scale);
    assert_eq!(hits.len(), 2);
    let regions = InteractiveHitRegions::with_regions(&hits);

    // Shadow margin outside cards -> HTTRANSPARENT (false).
    assert!(!regions.contains_point(10, 10));
    assert!(!regions.contains_point(50, 50)); // 36 * 1.5 = 54
    // Inside card 1 -> HTCLIENT (true).
    assert!(regions.contains_point(100, 100));
    // Inside 10 DIP gap between card 1 (bottom = 113*1.5 = 170) and card 2 (top = 123*1.5 = 184) -> false!
    assert!(!regions.contains_point(200, 177));
    // Inside card 2 -> HTCLIENT (true).
    assert!(regions.contains_point(200, 220));

    // Backdrop regions must be inset by 0.5px physical (0.5 / 1.5 DIP).
    let bd = card_dip_rects_to_backdrop_regions(&[card1, card2], 20.0, scale);
    assert_eq!(bd.len(), 2);
    let inset = 0.5 / scale;
    assert!((bd[0].x - (36.0 + inset)).abs() < 1e-4);
    assert!((bd[0].width - (344.0 - 2.0 * inset)).abs() < 1e-4);
    assert!((bd[0].corner_radius - (20.0 - inset)).abs() < 1e-4);
}

#[test]
fn live_hwnd_toast_banner_styles_click_through_multi_backdrop_and_reduce_transparency() {
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-toast-banner"),
            WS_POPUP,
            0,
            0,
            416,
            280,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut controller = ToastBannerSurfaceController::attach(hwnd.0 as isize)
        .expect("ToastBannerSurfaceController::attach");

    // Starts hidden with 0 fps paint suppression and exact topmost no-activate flags.
    assert!(!controller.is_visible());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 };
    assert_ne!(ex_style & WS_EX_TOPMOST.0, 0, "must have WS_EX_TOPMOST");
    assert_ne!(ex_style & WS_EX_TOOLWINDOW.0, 0, "must have WS_EX_TOOLWINDOW");
    assert_ne!(ex_style & WS_EX_NOACTIVATE.0, 0, "must have WS_EX_NOACTIVATE");
    assert_eq!(ex_style & WS_EX_LAYERED.0, 0, "must NOT set WS_EX_LAYERED");
    assert_eq!(ex_style & WS_EX_TRANSPARENT.0, 0, "must NOT set WS_EX_TRANSPARENT");

    // Backdrop must use Tier 3 notification_banner preset (`blur_sigma = 36.0`).
    let bd = controller.backdrop().expect("HostBackdropController attached");
    assert_eq!(bd.style(), BackdropStyle::notification_banner());
    assert_eq!(bd.style().blur_sigma, 36.0);
    assert!(!bd.is_visible());

    // Present 2 stacked cards at deterministic placement (scale = 1.0).
    let monitor = CursorMonitorInfo {
        monitor_bounds_px: MonitorBoundsPx::new(0, 0, 1920, 1080),
        work_area_px: MonitorBoundsPx::new(0, 28, 1920, 1080),
        dpi_scale: 1.0,
    };
    let placement = compute_toast_banner_placement((344.0, 164.0), 28.0, 16.0, 12.0, 36.0, monitor);
    let card1 = [36.0, 36.0, 344.0, 77.0];
    let card2 = [36.0, 123.0, 344.0, 77.0];

    controller
        .present_or_hide(placement, &[card1, card2], false)
        .expect("present 2 cards");
    assert!(controller.is_visible());
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

    // Live WM_NCHITTEST verification: shadow margin -> HTTRANSPARENT, card 1 -> HTCLIENT,
    // 10 DIP gap -> HTTRANSPARENT, card 2 -> HTCLIENT!
    let query_hit = |cx: i32, cy: i32| -> isize {
        let sx = placement.outer_window_rect_px.left + cx;
        let sy = placement.outer_window_rect_px.top + cy;
        let mut out: usize = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_NCHITTEST,
                WPARAM(0),
                pack_lparam_xy(sx, sy),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                250,
                Some(&mut out),
            )
        };
        assert_ne!(sent.0, 0, "WM_NCHITTEST timed out");
        out as isize
    };

    assert_eq!(query_hit(10, 10), HTTRANSPARENT as isize, "shadow margin must be click-through");
    assert_eq!(query_hit(100, 60), HTCLIENT as isize, "card 1 must be interactive");
    assert_eq!(query_hit(100, 118), HTTRANSPARENT as isize, "10 DIP gap must be click-through");
    assert_eq!(query_hit(100, 150), HTCLIENT as isize, "card 2 must be interactive");

    // Frame-locked `on_frame_drawn` with normal glass -> 2 active HostBackdrop regions!
    controller
        .on_frame_drawn(&[card1, card2], 20.0, 1.0, false)
        .expect("on_frame_drawn normal");
    assert_eq!(controller.backdrop().unwrap().active_region_count(), 2);

    // Frame-locked `on_frame_drawn` with `reduce_transparency = true` -> immediately hides backdrop!
    controller
        .on_frame_drawn(&[card1, card2], 20.0, 1.0, true)
        .expect("on_frame_drawn reduce_transparency");
    assert_eq!(controller.backdrop().unwrap().active_region_count(), 0);
    assert!(!controller.backdrop().unwrap().is_visible());

    // Zero cards -> auto-hides HWND and suppresses paint (0 fps idle).
    controller
        .present_or_hide(placement, &[], false)
        .expect("present 0 cards auto-hide");
    assert!(!controller.is_visible());
    assert!(controller.is_paint_suppressed());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });
    assert!(controller.hit_regions().is_click_through_all());

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn prepare_pending_show_lifts_paint_suppression_shows_hwnd_and_keeps_backdrop_hidden() {
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-toast-banner-pending-show"),
            WS_POPUP,
            0,
            0,
            416,
            149,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut controller = ToastBannerSurfaceController::attach(hwnd.0 as isize)
        .expect("ToastBannerSurfaceController::attach");
    assert!(!controller.is_visible());
    assert!(controller.is_paint_suppressed());
    assert!(unsafe { !IsWindowVisible(hwnd).as_bool() });

    let monitor = CursorMonitorInfo {
        monitor_bounds_px: MonitorBoundsPx::new(0, 0, 1920, 1080),
        work_area_px: MonitorBoundsPx::new(0, 28, 1920, 1080),
        dpi_scale: 1.0,
    };
    let placement =
        compute_toast_banner_placement((344.0, 77.0), 28.0, 16.0, 12.0, 36.0, monitor);

    controller
        .prepare_pending_show(placement)
        .expect("prepare_pending_show");
    assert!(controller.is_visible());
    assert!(
        !controller.is_paint_suppressed(),
        "prepare_pending_show must lift WM_PAINT suppression so Rune pumps Frame 0"
    );
    assert!(unsafe { IsWindowVisible(hwnd).as_bool() });
    assert!(
        controller.hit_regions().is_click_through_all(),
        "pending-show HWND must stay click-through until card rects arrive"
    );
    assert!(
        !controller.backdrop().unwrap().is_visible(),
        "backdrop must remain hidden before card rects arrive"
    );

    // Even if `on_frame_drawn` fires with empty rects before `on_rects_changed`, backdrop stays hidden.
    controller
        .on_frame_drawn(&[], 20.0, 1.0, false)
        .expect("on_frame_drawn with empty rects");
    assert!(!controller.backdrop().unwrap().is_visible());
    assert_eq!(controller.backdrop().unwrap().active_region_count(), 0);

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}
