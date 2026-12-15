use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::*;
use crate::hit_test::RectPx;

fn z(hwnd: isize, desktop: bool, self_w: bool, topmost: bool, cloaked: bool) -> TopLevelZEntry {
    TopLevelZEntry {
        hwnd,
        is_visible: true,
        is_topmost: topmost,
        is_cloaked_or_minimized: cloaked,
        is_desktop_host: desktop,
        is_self_widgets: self_w,
    }
}

#[test]
fn hit_rects_and_half_pixel_inset_backdrop_conversion() {
    let hit_px = widget_hit_rects_dip_to_px(&[[24.0, 44.0, 160.0, 160.0]], 1.5);
    assert_eq!(hit_px.len(), 1);
    assert_eq!(
        (hit_px[0].left, hit_px[0].top, hit_px[0].width()),
        (36, 66, 240)
    );
    let regions = widget_backdrop_specs_to_regions(
        &[
            ([24.0, 44.0, 160.0, 160.0], 22.0, false),
            ([204.0, 44.0, 160.0, 160.0], 22.0, true),
        ],
        2.0,
    );
    assert_eq!(regions.len(), 1);
    assert!(
        (regions[0].x - 24.25).abs() < 1e-4 && (regions[0].corner_radius - 21.75).abs() < 1e-4
    );
}

#[test]
fn zorder_plan_places_between_lowest_visible_app_and_desktop_host() {
    let entries = [
        z(1, false, false, true, false),  // Dock (topmost)
        z(2, false, false, false, false), // VS Code
        z(3, false, false, false, false), // Chrome
        z(4, true, false, false, false),  // WorkerW / Progman
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::InsertAfter(3)
    );
}

#[test]
fn zorder_plan_returns_already_correct_when_properly_sandwiched() {
    let entries = [
        z(1, false, false, true, false),
        z(2, false, false, false, false),
        z(9, false, true, false, false), // self widgets
        z(3, false, false, false, true), // minimized below self does not block
        z(4, true, false, false, false),
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::AlreadyCorrect
    );
}

#[test]
fn zorder_plan_rescues_widgets_buried_behind_progman_or_workerw() {
    let entries = [
        z(2, false, false, false, false),
        z(4, true, false, false, false), // WorkerW raised above widgets
        z(9, false, true, false, false), // self widgets sunk behind wallpaper
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::InsertAfter(2)
    );
}

#[test]
fn zorder_plan_handles_win_d_raised_workerw_with_top_of_nontopmost() {
    let entries = [
        z(1, false, false, true, false), // MenuBar topmost
        z(4, true, false, false, false), // WorkerW raised above apps after Win+D
        z(2, false, false, false, false), // App behind WorkerW
        z(9, false, true, false, false),  // self widgets behind WorkerW
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::TopOfNonTopmost
    );
}

#[test]
fn zorder_plan_ignores_cloaked_and_minimized_stage_windows_on_empty_desktop() {
    let entries = [
        z(1, false, false, true, false),
        z(5, false, false, false, true), // cloaked app by Stage Manager
        z(9, false, true, false, false),
        z(6, false, false, false, true),
        z(4, true, false, false, false),
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::AlreadyCorrect
    );

    let initial = [
        z(1, false, false, true, false),
        z(5, false, false, false, true),
        z(4, true, false, false, false),
        z(9, false, true, false, false),
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&initial),
        DesktopWidgetsZOrderPlan::TopOfNonTopmost
    );
}

#[test]
fn zorder_plan_anchors_above_highest_desktop_host_in_dual_workerw_progman_stack() {
    let entries = [
        z(2, false, false, false, false),
        z(9, false, true, false, false),
        z(10, true, false, false, false), // WorkerW(SHELLDLL_DefView)
        z(11, true, false, false, false), // WorkerW(wallpaper)
        z(12, true, false, false, false), // Progman
    ];
    assert_eq!(
        compute_desktop_widgets_zorder_plan(&entries),
        DesktopWidgetsZOrderPlan::AlreadyCorrect
    );
}

#[test]
fn live_hwnd_desktop_widgets_cross_thread_click_through_and_drag_guards() {
    use std::mem::zeroed;
    use std::sync::mpsc;
    use std::time::Duration;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetLayeredWindowAttributes,
        GetWindowLongPtrW, GWL_EXSTYLE, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MSG,
        PeekMessageW, PM_REMOVE, RegisterClassExW, SendMessageW, SetWindowPos, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, WindowFromPoint, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST,
        WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
    };
    use windows_core::w;

    struct BgThreadGuard {
        stop: Arc<AtomicBool>,
        join: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for BgThreadGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    struct DestroyGuard(HWND);
    impl Drop for DestroyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    unsafe extern "system" fn bg_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCHITTEST {
            return LRESULT(HTCLIENT as isize);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn probe_window_from_other_thread(pt: POINT) -> isize {
        let handle = std::thread::spawn(move || unsafe { WindowFromPoint(pt).0 as isize });
        let mut msg = MSG::default();
        while !handle.is_finished() {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        handle.join().expect("probe thread")
    }

    let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };

    // 1. Spawn a background-thread window simulating explorer.exe's desktop host.
    let stop_bg = Arc::new(AtomicBool::new(false));
    let stop_bg_clone = Arc::clone(&stop_bg);
    let (bg_tx, bg_rx) = mpsc::sync_channel::<isize>(1);
    let bg_join = std::thread::spawn(move || unsafe {
        let bg_hinst = GetModuleHandleW(None).expect("GetModuleHandleW");
        let cls_name = w!("ShellCompositorDesktopBgProbe");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(bg_wnd_proc),
            hInstance: bg_hinst.into(),
            lpszClassName: cls_name,
            ..zeroed()
        };
        let _ = RegisterClassExW(&wc);
        let bg = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            cls_name,
            w!("bg"),
            WS_POPUP | WS_VISIBLE,
            120,
            120,
            300,
            300,
            None,
            None,
            Some(bg_hinst.into()),
            None,
        )
        .expect("create bg HWND");
        let _ = bg_tx.send(bg.0 as isize);
        let mut msg = MSG::default();
        while !stop_bg_clone.load(Ordering::Acquire) {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = DestroyWindow(bg);
    });
    let _bg_guard = BgThreadGuard {
        stop: stop_bg,
        join: Some(bg_join),
    };
    let bg_raw = bg_rx.recv().expect("bg HWND");

    // 2. Create the widget surface window and attach DesktopWidgetsSurfaceController.
    let fg = DestroyGuard(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-desktop-widgets"),
            WS_POPUP,
            120,
            120,
            300,
            300,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("create fg HWND")
    });
    let fg_raw = fg.0.0 as isize;
    let wake = DesktopWidgetsSurfaceWakeHandle::new(1.0);
    let mut ctrl = DesktopWidgetsSurfaceController::attach(
        fg_raw,
        wake.clone(),
        Arc::new(|| {}),
        None,
    )
    .expect("DesktopWidgetsSurfaceController::attach");

    let ex0 = unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32;
    assert_ne!(ex0 & WS_EX_LAYERED.0, 0, "must enable WS_EX_LAYERED");
    assert_ne!(ex0 & WS_EX_TRANSPARENT.0, 0, "must start with WS_EX_TRANSPARENT");
    assert_ne!(ex0 & WS_EX_TOOLWINDOW.0, 0);
    assert_ne!(ex0 & WS_EX_NOACTIVATE.0, 0);
    assert_ne!(ex0 & WS_EX_NOREDIRECTIONBITMAP.0, 0);
    assert_eq!(ex0 & WS_EX_TOPMOST.0, 0);
    assert_eq!(ex0 & WS_EX_APPWINDOW.0, 0);

    let mut cr = COLORREF(0);
    let mut alpha = 0u8;
    let mut lwa_flags = Default::default();
    unsafe {
        GetLayeredWindowAttributes(fg.0, Some(&mut cr), Some(&mut alpha), Some(&mut lwa_flags))
            .expect("GetLayeredWindowAttributes");
    }
    assert_eq!(alpha, 255);
    assert_eq!(lwa_flags, LWA_ALPHA);

    // 3. Present surface at (120, 120, 420, 420) with a single card rect client (20..180, 20..180)
    //    -> screen (140..300, 140..300), and place fg directly above bg in topmost band for test isolation.
    ctrl.apply_pending_on_ui_thread(
        Some(DesktopWidgetsSurfaceTarget {
            visible: true,
            rect_px: RectPx::new(120, 120, 420, 420),
            hit_rects_dip: vec![[20.0, 20.0, 160.0, 160.0]],
            reduce_transparency: false,
            force_zorder_check: false,
        }),
        false,
    )
    .expect("apply_pending show");
    let needs_sync = ctrl
        .sync_frame_drawn_ui(
            &[[20.0, 20.0, 160.0, 160.0]],
            &[],
            &[([20.0, 20.0, 160.0, 160.0], 22.0, false)],
            1.0,
            false,
        )
        .expect("sync_frame_drawn_ui with HostBackdrop + WS_EX_LAYERED");
    assert!(!needs_sync);
    {
        let _guard = crate::hit_test::RepositionGuard::enter(fg_raw);
        unsafe {
            SetWindowPos(
                fg.0,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOACTIVATE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOOWNERZORDER,
            )
            .expect("place fg above bg for test isolation");
        }
    }

    let empty_pt = POINT { x: 350, y: 350 };
    let card_pt = POINT { x: 200, y: 200 };
    let empty_lparam = LPARAM((((empty_pt.y as u32) & 0xFFFF) << 16 | ((empty_pt.x as u32) & 0xFFFF)) as isize);
    let card_lparam = LPARAM((((card_pt.y as u32) & 0xFFFF) << 16 | ((card_pt.x as u32) & 0xFFFF)) as isize);

    // Empty desktop area passes through cross-thread to bg_hwnd.
    assert_eq!(probe_window_from_other_thread(empty_pt), bg_raw);

    // Cursor enters card -> WS_EX_TRANSPARENT cleared, cross-thread hits fg_hwnd, WM_NCHITTEST returns HTCLIENT.
    assert!(wake.sync_click_through_for_cursor(Some((card_pt.x, card_pt.y)), false, false));
    assert_eq!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    assert_eq!(probe_window_from_other_thread(card_pt), fg_raw);
    assert_eq!(
        unsafe { SendMessageW(fg.0, WM_NCHITTEST, Some(WPARAM(0)), Some(card_lparam)).0 },
        HTCLIENT as isize
    );

    // Cursor moves out -> WM_NCHITTEST synchronously restores WS_EX_TRANSPARENT and returns HTTRANSPARENT.
    assert_eq!(
        unsafe { SendMessageW(fg.0, WM_NCHITTEST, Some(WPARAM(0)), Some(empty_lparam)).0 },
        HTTRANSPARENT as isize
    );
    assert_ne!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    assert_eq!(probe_window_from_other_thread(empty_pt), bg_raw);

    // Desktop rubber-band selection dragging into card area must NOT hijack mouse (stays click-through).
    assert!(!wake.sync_click_through_for_cursor(Some((card_pt.x, card_pt.y)), true, false));
    assert_ne!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    assert_eq!(probe_window_from_other_thread(card_pt), bg_raw);

    // Drag initiated inside card keeps surface interactive even outside card rect until button release.
    assert!(wake.sync_click_through_for_cursor(Some((card_pt.x, card_pt.y)), false, false));
    assert_eq!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    unsafe {
        let _ = SendMessageW(fg.0, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(LPARAM(0)));
    }
    assert!(wake.sync_click_through_for_cursor(Some((empty_pt.x, empty_pt.y)), true, false));
    assert_eq!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0,
        "pointer drag originating inside card must stay interactive outside card until button up"
    );
    unsafe {
        let _ = SendMessageW(fg.0, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(!wake.sync_click_through_for_cursor(Some((empty_pt.x, empty_pt.y)), false, false));
    assert_ne!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );

    // Editable regions enable click-to-type focus cleanly inside the notepad box while
    // non-editable clicks and hide() immediately restore WS_EX_NOACTIVATE.
    let edit_sync = ctrl
        .sync_frame_drawn_ui(
            &[[20.0, 20.0, 160.0, 160.0]],
            &[[30.0, 30.0, 100.0, 100.0]],
            &[([20.0, 20.0, 160.0, 160.0], 22.0, false)],
            1.0,
            false,
        )
        .expect("sync editable region");
    assert!(!edit_sync);
    let inside_edit_lparam = LPARAM(((80_u32 & 0xFFFF) << 16 | (80_u32 & 0xFFFF)) as isize);
    let outside_edit_lparam = LPARAM(((25_u32 & 0xFFFF) << 16 | (25_u32 & 0xFFFF)) as isize);
    unsafe {
        let _ = SendMessageW(fg.0, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(inside_edit_lparam));
        let _ = SendMessageW(fg.0, WM_LBUTTONUP, Some(WPARAM(0)), Some(inside_edit_lparam));
    }
    assert!(wake.is_keyboard_focus_active());
    assert_eq!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0,
        0,
        "clicking editable region clears WS_EX_NOACTIVATE so Win32 IME & keyboard work"
    );
    unsafe {
        let _ = SendMessageW(fg.0, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(outside_edit_lparam));
        let _ = SendMessageW(fg.0, WM_LBUTTONUP, Some(WPARAM(0)), Some(outside_edit_lparam));
    }
    assert!(!wake.is_keyboard_focus_active());
    assert_ne!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0,
        0,
        "clicking outside editable region restores WS_EX_NOACTIVATE"
    );

    // Hiding surface clears visible flag and keeps WS_EX_TRANSPARENT enabled.
    ctrl.hide().expect("hide");
    assert!(!ctrl.is_visible());
    assert_ne!(
        unsafe { GetWindowLongPtrW(fg.0, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    drop(ctrl);
}
