//! Multi-monitor compositor regression tests (Modules 1.1, 1.2, 1.3, 2.2, 4.3, 5):
//!
//! 1. Signed `i16 -> i32` `LPARAM` decoding on negative-X / positive-Y secondary monitors.
//! 2. Lock-free `RepositionGuard` / `is_repositioning_hwnd` blocking synchronous `WM_DPICHANGED`,
//!    `WM_WINDOWPOSCHANGED`, `WM_SIZE`, and `WM_MOVE` reentrancy while deferring updates to
//!    `PendingDpiSlot`, plus clean next-frame `notify_window_geometry_sync` without re-dirtying.
//! 3. `WM_PAINT` calling `ValidateRect(Some(hwnd), None)` on every hidden/repositioning early
//!    return across `ClickThroughSubclass`, `MenuSurfaceSubclass`, and `FocusDismissSubclass`.
//! 4. Secondary `MenuBar` `WM_NCHITTEST` hit-testing on Left Secondary `[-1920, 0, 0, 28]`
//!    (`(-960, 12)`) and Bottom Secondary `[0, 1440, 1920, 1468]` (`(600, 1452)`), verifying local
//!    client-rect matching and defensive normalization against accidental screen-space rects.
//! 5. `HostBackdropController::set_bounds_clip_px` root visual clipping for Dock internal hide.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use shell_compositor::{
    BackdropRegion, BackdropStyle, ClickThroughSubclass, DisplayChangeKind, FocusDismissSubclass,
    HostBackdropController, InteractiveHitRegions, MAX_SAFE_WINDOW_EXTENT_PX, MenuSurfaceSubclass,
    PendingDpiReposition, PendingGeometryChange, RectPx, RepositionGuard,
    configure_menubar_overlay_window, decode_lparam_screen_xy,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost, get_window_rect_px,
    has_window_transparent_ex_style, is_repositioning_hwnd, is_window_topmost,
    notify_window_geometry_sync, notify_window_geometry_sync_at, reposition_window_px_atomic,
    set_menubar_fullscreen_hidden, set_shell_overlay_fullscreen_hidden,
    should_reconcile_post_dpi_rect, strip_window_transparent_ex_style,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetUpdateRect, InvalidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GWLP_USERDATA, GWLP_WNDPROC,
    GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSENDCHANGING, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WA_INACTIVE, WINDOW_STYLE, WINDOWPOS, WM_ACTIVATE, WM_DPICHANGED, WM_MOVE, WM_NCHITTEST,
    WM_PAINT, WM_SIZE, WM_WINDOWPOSCHANGED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::w;

struct DestroyGuard(HWND);
impl Drop for DestroyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn create_popup_hwnd(title: windows_core::PCWSTR, x: i32, y: i32, w: i32, h: i32) -> DestroyGuard {
    const SS_NOTIFY: u32 = 0x0100;
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            title,
            WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    DestroyGuard(hwnd)
}

#[inline]
fn pack_signed_xy_lparam(x: i32, y: i32) -> LPARAM {
    let lo = (x as i16 as u16) as usize;
    let hi = (y as i16 as u16) as usize;
    LPARAM(((hi << 16) | lo) as isize)
}

#[derive(Default)]
struct SpyCounters {
    dpi_changed: AtomicUsize,
    windowpos_changed: AtomicUsize,
    size: AtomicUsize,
    moved: AtomicUsize,
    paint: AtomicUsize,
    last_dpi: AtomicUsize,
    last_size_w: AtomicUsize,
    last_size_h: AtomicUsize,
}

unsafe extern "system" fn spy_base_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
            as *const SpyCounters
    };
    if !ptr.is_null() {
        let counters = unsafe { &*ptr };
        match msg {
            WM_DPICHANGED => {
                counters.dpi_changed.fetch_add(1, Ordering::Relaxed);
                counters
                    .last_dpi
                    .store(wparam.0 & 0xFFFF, Ordering::Relaxed);
                return LRESULT(0);
            }
            WM_WINDOWPOSCHANGED => {
                counters.windowpos_changed.fetch_add(1, Ordering::Relaxed);
                return LRESULT(0);
            }
            WM_SIZE => {
                counters.size.fetch_add(1, Ordering::Relaxed);
                counters
                    .last_size_w
                    .store((lparam.0 & 0xFFFF) as usize, Ordering::Relaxed);
                counters
                    .last_size_h
                    .store(((lparam.0 >> 16) & 0xFFFF) as usize, Ordering::Relaxed);
                return LRESULT(0);
            }
            WM_MOVE => {
                counters.moved.fetch_add(1, Ordering::Relaxed);
                return LRESULT(0);
            }
            WM_PAINT => {
                counters.paint.fetch_add(1, Ordering::Relaxed);
                // Base proc validates so DefWindowProcW does not repaint.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct SpyWndProcGuard {
    hwnd: HWND,
    prev_proc: isize,
    prev_user: isize,
    _counters: Box<SpyCounters>,
}

impl SpyWndProcGuard {
    fn attach(hwnd: HWND) -> Self {
        let counters = Box::new(SpyCounters::default());
        let ptr = (&*counters) as *const SpyCounters as isize;
        let prev_user = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr) };
        let prev_proc = unsafe {
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, spy_base_wnd_proc as *const () as isize)
        };
        Self {
            hwnd,
            prev_proc,
            prev_user,
            _counters: counters,
        }
    }

    fn counters(&self) -> &SpyCounters {
        &self._counters
    }
}

impl Drop for SpyWndProcGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = SetWindowLongPtrW(self.hwnd, GWLP_WNDPROC, self.prev_proc);
            let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, self.prev_user);
        }
    }
}

#[test]
fn negative_x_lparam_decoding_preserves_signed_multimonitor_coords() {
    let cases = [
        (-960, 1079),
        (-1920, 0),
        (-1, 1452),
        (-1920, -1080),
        (600, 1452),
        (2559, 1439),
        (0, 0),
        (i32::from(i16::MIN), i32::from(i16::MAX)),
        (i32::from(i16::MAX), i32::from(i16::MIN)),
    ];
    for (x, y) in cases {
        let lp = pack_signed_xy_lparam(x, y);
        assert_eq!(
            decode_lparam_screen_xy(lp.0),
            (x, y),
            "signed decode failed for ({x}, {y}) with lparam=0x{:x}",
            lp.0
        );
        // Also ensure upper 32-bit sign-extension noise on 64-bit isize never corrupts decoding.
        #[cfg(target_pointer_width = "64")]
        {
            let noisy = ((lp.0 as u64) | 0xFFFF_FFFF_0000_0000u64) as isize;
            assert_eq!(
                decode_lparam_screen_xy(noisy),
                (x, y),
                "64-bit upper-bits sign-extension corrupted ({x}, {y})"
            );
        }
    }
}

#[test]
fn reposition_guard_blocks_wm_dpichanged_and_geometry_reentrancy_and_queues_dirty_slot() {
    let win = create_popup_hwnd(w!("test-reposition-guard-dock"), 0, 1280, 1200, 132);
    let spy = SpyWndProcGuard::attach(win.0);
    let hwnd_raw = win.0.0 as isize;

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(100, 40, 1100, 124)]);
    let sub = ClickThroughSubclass::install(hwnd_raw, regions).expect("install dock subclass");
    let display_events = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));
    let display_events_cb = Arc::clone(&display_events);
    sub.set_display_change_hook(Some(Arc::new(move |kind| {
        display_events_cb.lock().expect("lock").push(kind);
    })));
    let slot = sub.pending_dpi_slot();

    assert!(!is_repositioning_hwnd(hwnd_raw));
    assert!(!sub.is_repositioning_hwnd());

    // Nested RepositionGuard scoping: dropping inner must keep guard active until outer drops.
    {
        let _outer = RepositionGuard::enter(hwnd_raw);
        assert!(is_repositioning_hwnd(hwnd_raw));
        assert!(sub.is_repositioning_hwnd());
        {
            let _inner = RepositionGuard::enter(hwnd_raw);
            assert!(is_repositioning_hwnd(hwnd_raw));
        }
        assert!(
            is_repositioning_hwnd(hwnd_raw),
            "outer RepositionGuard must remain active after inner guard drops"
        );

        let suggested = RECT {
            left: -1920,
            top: 948,
            right: 0,
            bottom: 1080,
        };
        let packed_96_dpi = ((96usize) << 16) | 96usize;
        let wp = WINDOWPOS {
            hwnd: win.0,
            hwndInsertAfter: HWND::default(),
            x: -1920,
            y: 948,
            cx: 1920,
            cy: 132,
            flags: SWP_NOACTIVATE | SWP_NOZORDER,
        };
        let size_lparam = LPARAM(((132usize << 16) | 1920usize) as isize);
        let move_lparam = pack_signed_xy_lparam(-1920, 948);

        unsafe {
            let r_dpi = SendMessageW(
                win.0,
                WM_DPICHANGED,
                Some(WPARAM(packed_96_dpi)),
                Some(LPARAM((&suggested as *const RECT) as isize)),
            );
            assert_eq!(r_dpi.0, 0);

            let r_wp = SendMessageW(
                win.0,
                WM_WINDOWPOSCHANGED,
                Some(WPARAM(0)),
                Some(LPARAM((&wp as *const WINDOWPOS) as isize)),
            );
            assert_eq!(r_wp.0, 0);

            let r_sz = SendMessageW(win.0, WM_SIZE, Some(WPARAM(0)), Some(size_lparam));
            assert_eq!(r_sz.0, 0);

            let r_mv = SendMessageW(win.0, WM_MOVE, Some(WPARAM(0)), Some(move_lparam));
            assert_eq!(r_mv.0, 0);
        }

        // Zero synchronous reentrancy into base WndProc / winit or display_change callbacks!
        assert_eq!(spy.counters().dpi_changed.load(Ordering::Relaxed), 0);
        assert_eq!(spy.counters().windowpos_changed.load(Ordering::Relaxed), 0);
        assert_eq!(spy.counters().size.load(Ordering::Relaxed), 0);
        assert_eq!(spy.counters().moved.load(Ordering::Relaxed), 0);
        assert!(display_events.lock().expect("lock").is_empty());

        // Attempting geometry sync while RepositionGuard is still held must be rejected cleanly.
        assert!(notify_window_geometry_sync(hwnd_raw, 1920, 132, Some(96)).is_err());
    }

    assert!(!is_repositioning_hwnd(hwnd_raw));
    assert!(!sub.is_repositioning_hwnd());

    // Lock-free dirty slot captured exact DPI, negative-X suggested_rect, and geometry.
    assert!(slot.has_pending_dpi_change());
    assert!(slot.has_pending_geometry_change());
    let pending_dpi = sub
        .take_pending_dpi_change()
        .expect("pending WM_DPICHANGED must be queued");
    assert_eq!(
        pending_dpi,
        PendingDpiReposition {
            dpi_x: 96,
            dpi_y: 96,
            suggested_rect: Some(RectPx::new(-1920, 948, 0, 1080)),
        }
    );
    assert!((pending_dpi.dpi_scale() - 1.0).abs() < 1e-6);
    assert_eq!(sub.take_pending_dpi_change(), None);

    let pending_geom = sub
        .take_pending_geometry_change()
        .expect("pending geometry change must be queued");
    assert_eq!(
        pending_geom,
        PendingGeometryChange {
            pos_px: Some((-1920, 948)),
            size_px: Some((1920, 132)),
        }
    );
    assert_eq!(sub.take_pending_geometry_change(), None);

    // Next clean frame: `notify_window_geometry_sync` delivers clean WM_DPICHANGED + WM_SIZE to
    // base WndProc WITHOUT re-dirtying `PendingDpiSlot` or firing `on_display_change`!
    notify_window_geometry_sync(hwnd_raw, 1920, 132, Some(96))
        .expect("notify_window_geometry_sync must succeed once guard exited");
    assert_eq!(spy.counters().dpi_changed.load(Ordering::Relaxed), 1);
    assert_eq!(spy.counters().last_dpi.load(Ordering::Relaxed), 96);
    assert_eq!(spy.counters().size.load(Ordering::Relaxed), 1);
    assert_eq!(spy.counters().last_size_w.load(Ordering::Relaxed), 1920);
    assert_eq!(spy.counters().last_size_h.load(Ordering::Relaxed), 132);
    assert!(
        !slot.has_pending_dpi_change(),
        "DpiSyncGuard must prevent notify_window_geometry_sync from re-dirtying PendingDpiSlot"
    );
    assert!(
        display_events.lock().expect("lock").is_empty(),
        "DpiSyncGuard must prevent notify_window_geometry_sync from re-firing on_display_change"
    );

    // Bounds validation on `reposition_window_px_atomic` & `notify_window_geometry_sync`.
    assert!(reposition_window_px_atomic(hwnd_raw, -1920, 948, 0, 132).is_err());
    assert!(reposition_window_px_atomic(hwnd_raw, -1920, 948, 1920, 0).is_err());
    assert!(
        reposition_window_px_atomic(hwnd_raw, -1920, 948, MAX_SAFE_WINDOW_EXTENT_PX + 1, 132)
            .is_err()
    );
    assert!(notify_window_geometry_sync(hwnd_raw, 0, 132, None).is_err());
    assert!(
        notify_window_geometry_sync(hwnd_raw, 1920, MAX_SAFE_WINDOW_EXTENT_PX + 1, None).is_err()
    );

    // Valid atomic reposition moves HWND under RepositionGuard (zero base WM_WINDOWPOSCHANGED).
    let prev_wp_count = spy.counters().windowpos_changed.load(Ordering::Relaxed);
    reposition_window_px_atomic(hwnd_raw, -1920, 948, 1920, 132)
        .expect("reposition_window_px_atomic left secondary");
    assert_eq!(
        spy.counters().windowpos_changed.load(Ordering::Relaxed),
        prev_wp_count,
        "reposition_window_px_atomic must suppress synchronous WM_WINDOWPOSCHANGED into base proc"
    );

    drop(sub);
    drop(spy);
}

#[test]
fn menu_surface_subclass_reposition_guard_defers_dpi_and_suppresses_reentrancy() {
    let win = create_popup_hwnd(w!("test-reposition-guard-menubar"), 0, 0, 2560, 42);
    let spy = SpyWndProcGuard::attach(win.0);
    let hwnd_raw = win.0.0 as isize;

    let display_events = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));
    let display_events_cb = Arc::clone(&display_events);
    let sub = MenuSurfaceSubclass::install(
        hwnd_raw,
        false,
        None,
        Some(Arc::new(move |kind| {
            display_events_cb.lock().expect("lock").push(kind);
        })),
    )
    .expect("install MenuSurfaceSubclass");

    sub.set_repositioning_hwnd(true);
    assert!(sub.is_repositioning_hwnd());

    let suggested = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 28,
    };
    let packed_96 = ((96usize) << 16) | 96usize;
    unsafe {
        let _ = SendMessageW(
            win.0,
            WM_DPICHANGED,
            Some(WPARAM(packed_96)),
            Some(LPARAM((&suggested as *const RECT) as isize)),
        );
        let _ = SendMessageW(
            win.0,
            WM_MOVE,
            Some(WPARAM(0)),
            Some(pack_signed_xy_lparam(-1920, 0)),
        );
    }

    assert_eq!(spy.counters().dpi_changed.load(Ordering::Relaxed), 0);
    assert_eq!(spy.counters().moved.load(Ordering::Relaxed), 0);
    assert!(display_events.lock().expect("lock").is_empty());

    sub.set_repositioning_hwnd(false);
    assert_eq!(
        sub.take_pending_dpi_change(),
        Some(PendingDpiReposition {
            dpi_x: 96,
            dpi_y: 96,
            suggested_rect: Some(RectPx::new(-1920, 0, 0, 28)),
        })
    );
    assert_eq!(
        sub.take_pending_geometry_change(),
        Some(PendingGeometryChange {
            pos_px: Some((-1920, 0)),
            size_px: None,
        })
    );

    drop(sub);
    drop(spy);
}

#[test]
fn wm_paint_validates_update_rect_in_hidden_and_repositioning_states() {
    // 1. ClickThroughSubclass (Dock)
    {
        let win = create_popup_hwnd(w!("test-wmpaint-dock"), 100, 100, 600, 132);
        let spy = SpyWndProcGuard::attach(win.0);
        unsafe {
            let _ = ShowWindow(win.0, SW_SHOWNOACTIVATE);
        }
        let hwnd_raw = win.0.0 as isize;
        let sub = ClickThroughSubclass::install(hwnd_raw, InteractiveHitRegions::new())
            .expect("install dock");

        // Case A: Repositioning state -> ValidateRect called, base WndProc sees 0 WM_PAINT.
        {
            let _guard = RepositionGuard::enter(hwnd_raw);
            unsafe {
                assert!(InvalidateRect(Some(win.0), None, false).as_bool());
                assert!(
                    GetUpdateRect(win.0, None, false).as_bool(),
                    "update region must be dirty after InvalidateRect"
                );
                let r = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
                assert_eq!(r.0, 0);
                assert!(
                    !GetUpdateRect(win.0, None, false).as_bool(),
                    "Dock WM_PAINT while repositioning MUST call ValidateRect to prevent 100% CPU loop"
                );
            }
            assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 0);
        }

        // Case B: Hidden (`paint_suppressed = true`) -> ValidateRect called, base WndProc sees 0 WM_PAINT.
        sub.set_paint_suppressed(true);
        assert!(sub.is_paint_suppressed());
        unsafe {
            assert!(InvalidateRect(Some(win.0), None, false).as_bool());
            assert!(GetUpdateRect(win.0, None, false).as_bool());
            let r = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
            assert_eq!(r.0, 0);
            assert!(
                !GetUpdateRect(win.0, None, false).as_bool(),
                "Dock WM_PAINT while paint_suppressed MUST call ValidateRect"
            );
        }
        assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 0);

        // Case C: Visible normal state -> WM_PAINT forwards to base WndProc.
        sub.set_paint_suppressed(false);
        unsafe {
            assert!(InvalidateRect(Some(win.0), None, false).as_bool());
            let _ = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 1);

        drop(sub);
        drop(spy);
    }

    // 2. MenuSurfaceSubclass (MenuBar / Popover / Spotlight)
    {
        let win = create_popup_hwnd(w!("test-wmpaint-menubar"), 100, 100, 600, 28);
        let spy = SpyWndProcGuard::attach(win.0);
        unsafe {
            let _ = ShowWindow(win.0, SW_SHOWNOACTIVATE);
        }
        let hwnd_raw = win.0.0 as isize;
        let sub = MenuSurfaceSubclass::install(hwnd_raw, false, None, None).expect("install menu");

        sub.set_paint_suppressed(true);
        unsafe {
            assert!(InvalidateRect(Some(win.0), None, false).as_bool());
            assert!(GetUpdateRect(win.0, None, false).as_bool());
            let r = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
            assert_eq!(r.0, 0);
            assert!(
                !GetUpdateRect(win.0, None, false).as_bool(),
                "MenuSurface WM_PAINT while paint_suppressed MUST call ValidateRect"
            );
        }
        assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 0);

        sub.set_paint_suppressed(false);
        {
            let _guard = RepositionGuard::enter(hwnd_raw);
            unsafe {
                assert!(InvalidateRect(Some(win.0), None, false).as_bool());
                let r = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
                assert_eq!(r.0, 0);
                assert!(
                    !GetUpdateRect(win.0, None, false).as_bool(),
                    "MenuSurface WM_PAINT while repositioning MUST call ValidateRect"
                );
            }
            assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 0);
        }

        drop(sub);
        drop(spy);
    }

    // 3. FocusDismissSubclass (Spotlight) during RepositionGuard
    {
        let win = create_popup_hwnd(w!("test-wmpaint-focusdismiss"), 100, 100, 680, 420);
        let spy = SpyWndProcGuard::attach(win.0);
        unsafe {
            let _ = ShowWindow(win.0, SW_SHOWNOACTIVATE);
        }
        let hwnd_raw = win.0.0 as isize;
        let dismiss_count = Arc::new(AtomicUsize::new(0));
        let dismiss_cb = Arc::clone(&dismiss_count);
        let sub = FocusDismissSubclass::install(
            hwnd_raw,
            Arc::new(move || {
                dismiss_cb.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .expect("install FocusDismissSubclass");

        {
            let _guard = RepositionGuard::enter(hwnd_raw);
            unsafe {
                assert!(InvalidateRect(Some(win.0), None, false).as_bool());
                let r = SendMessageW(win.0, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
                assert_eq!(r.0, 0);
                assert!(
                    !GetUpdateRect(win.0, None, false).as_bool(),
                    "FocusDismissSubclass WM_PAINT while repositioning MUST call ValidateRect"
                );
                let _ = SendMessageW(
                    win.0,
                    WM_ACTIVATE,
                    Some(WPARAM(WA_INACTIVE as usize)),
                    Some(LPARAM(0)),
                );
            }
            assert_eq!(spy.counters().paint.load(Ordering::Relaxed), 0);
            assert_eq!(
                dismiss_count.load(Ordering::Relaxed),
                0,
                "WA_INACTIVE during cross-monitor RepositionGuard must not spuriously dismiss Spotlight"
            );
        }

        drop(sub);
        drop(spy);
    }
}

#[test]
fn secondary_menubar_negative_x_and_positive_y_nchittest_never_clicks_through() {
    // Left Secondary MenuBar: virtual desktop rect [-1920, 0, 0, 28] (1920x28 @ 100% DPI).
    {
        let left_bar = create_popup_hwnd(w!("test-menubar-left-secondary"), -1920, 0, 1920, 28);
        unsafe {
            SetWindowPos(
                left_bar.0,
                None,
                -1920,
                0,
                1920,
                28,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
            )
            .expect("position left secondary menubar");
        }
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            assert!(ClientToScreen(left_bar.0, &mut origin).as_bool());
        }
        assert_eq!(
            (origin.x, origin.y),
            (-1920, 0),
            "left secondary MenuBar client origin must be at (-1920, 0)"
        );

        let sub = MenuSurfaceSubclass::install(left_bar.0.0 as isize, false, None, None)
            .expect("install left MenuSurfaceSubclass");

        // 1. Default (`None` -> whole-window HTCLIENT): (-960, 12) hits HTCLIENT.
        let hit_default = unsafe {
            SendMessageW(
                left_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(-960, 12)),
            )
        };
        assert_eq!(hit_default.0, HTCLIENT as isize);

        // 2. Explicit local client rect `(0, 0, 1920, 28)` via `set_interactive_client_size`:
        sub.set_interactive_client_size(1920, 28);
        assert_eq!(sub.interactive_client_rect(), Some(RectPx::new(0, 0, 1920, 28)));
        for (sx, sy) in [(-1920, 0), (-960, 12), (-1, 27)] {
            let ht = unsafe {
                SendMessageW(
                    left_bar.0,
                    WM_NCHITTEST,
                    Some(WPARAM(0)),
                    Some(pack_signed_xy_lparam(sx, sy)),
                )
            };
            assert_eq!(
                ht.0, HTCLIENT as isize,
                "left secondary MenuBar point ({sx}, {sy}) must hit HTCLIENT, never HTTRANSPARENT"
            );
        }
        // Just below MenuBar bottom (`y = 28`) -> HTTRANSPARENT.
        let outside = unsafe {
            SendMessageW(
                left_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(-960, 28)),
            )
        };
        assert_eq!(outside.0, HTTRANSPARENT as isize);

        // 3. Defensive normalization if a caller passes screen-space `[-1920, 0, 0, 28]`:
        sub.set_interactive_client_rect(Some(RectPx::new(-1920, 0, 0, 28)));
        assert_eq!(
            sub.interactive_client_rect(),
            Some(RectPx::new(0, 0, 1920, 28)),
            "screen-space negative-X rect must normalize to local client (0, 0, 1920, 28)"
        );
        let hit_rescued = unsafe {
            SendMessageW(
                left_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(-960, 12)),
            )
        };
        assert_eq!(hit_rescued.0, HTCLIENT as isize);
        drop(sub);
    }

    // Bottom Secondary MenuBar: virtual desktop rect [0, 1440, 1920, 1468] (1920x28 @ 100% DPI).
    {
        let bottom_bar =
            create_popup_hwnd(w!("test-menubar-bottom-secondary"), 0, 1440, 1920, 28);
        unsafe {
            SetWindowPos(
                bottom_bar.0,
                None,
                0,
                1440,
                1920,
                28,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
            )
            .expect("position bottom secondary menubar");
        }
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            assert!(ClientToScreen(bottom_bar.0, &mut origin).as_bool());
        }
        assert_eq!(
            (origin.x, origin.y),
            (0, 1440),
            "bottom secondary MenuBar client origin must be at (0, 1440)"
        );

        let sub = MenuSurfaceSubclass::install(bottom_bar.0.0 as isize, false, None, None)
            .expect("install bottom MenuSurfaceSubclass");

        // 1. Local client rect `(0, 0, 1920, 28)` hits `(600, 1452)`, `(0, 1440)`, `(1919, 1467)`.
        sub.set_interactive_client_rect(Some(RectPx::new(0, 0, 1920, 28)));
        for (sx, sy) in [(0, 1440), (600, 1452), (1919, 1467)] {
            let ht = unsafe {
                SendMessageW(
                    bottom_bar.0,
                    WM_NCHITTEST,
                    Some(WPARAM(0)),
                    Some(pack_signed_xy_lparam(sx, sy)),
                )
            };
            assert_eq!(
                ht.0, HTCLIENT as isize,
                "bottom secondary MenuBar point ({sx}, {sy}) must hit HTCLIENT"
            );
        }
        let outside = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1468)),
            )
        };
        assert_eq!(outside.0, HTTRANSPARENT as isize);

        // 2. Defensive normalization if a caller passes screen-space `[0, 1440, 1920, 1468]`:
        sub.set_interactive_client_rect(Some(RectPx::new(0, 1440, 1920, 1468)));
        assert_eq!(
            sub.interactive_client_rect(),
            Some(RectPx::new(0, 0, 1920, 28)),
            "screen-space positive-Y rect must normalize to local client (0, 0, 1920, 28)"
        );
        let hit_rescued = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1452)),
            )
        };
        assert_eq!(hit_rescued.0, HTCLIENT as isize);

        // 3. Temporarily stale/undersized origin-anchored rect `(0, 0, 400, 28)` must union with
        //    live `GetClientRect` (`1920x28`) so `(600, 1452)` -> client `(600, 12)` still hits HTCLIENT!
        sub.set_interactive_client_rect(Some(RectPx::new(0, 0, 400, 28)));
        let hit_stale_rescued = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1452)),
            )
        };
        assert_eq!(
            hit_stale_rescued.0, HTCLIENT as isize,
            "stale origin-anchored MenuBar rect must fall back to live GetClientRect and return HTCLIENT"
        );

        // 4. Explicit full-client MenuBar hit-test mode unconditionally intercepts [0..w, 0..h)
        //    while hidden (`paint_suppressed = true`) returns HTTRANSPARENT.
        sub.set_menubar_full_client_hit_test(true);
        assert!(sub.is_menubar_full_client_hit_test());
        let hit_full = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1452)),
            )
        };
        assert_eq!(hit_full.0, HTCLIENT as isize);
        let outside_full = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1468)),
            )
        };
        assert_eq!(outside_full.0, HTTRANSPARENT as isize);

        sub.set_paint_suppressed(true);
        let hidden_ht = unsafe {
            SendMessageW(
                bottom_bar.0,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_signed_xy_lparam(600, 1452)),
            )
        };
        assert_eq!(hidden_ht.0, HTTRANSPARENT as isize);
        sub.set_paint_suppressed(false);
        drop(sub);
    }
}

#[test]
fn visible_primary_and_secondary_menubars_forbid_ws_ex_transparent_and_share_identical_backdrop() {
    let primary = create_popup_hwnd(w!("test-mb-primary-ex"), 0, 0, 2560, 42);
    let left_sec = create_popup_hwnd(w!("test-mb-left-ex"), -1920, 0, 1920, 28);
    let bottom_sec = create_popup_hwnd(w!("test-mb-bottom-ex"), 0, 1440, 1920, 28);

    for (label, hwnd, w, h, scale) in [
        ("primary", primary.0, 2560.0_f32, 42.0_f32, 1.5_f32),
        ("left-secondary", left_sec.0, 1920.0, 28.0, 1.0),
        ("bottom-secondary", bottom_sec.0, 1920.0, 28.0, 1.0),
    ] {
        let raw = hwnd.0 as isize;
        configure_menubar_overlay_window(raw).expect("configure_menubar_overlay_window");
        assert!(
            !has_window_transparent_ex_style(raw),
            "{label} MenuBar must never carry WS_EX_TRANSPARENT after configure"
        );
        assert!(is_window_topmost(raw), "{label} MenuBar must be topmost");

        let mut bd =
            HostBackdropController::attach_with_style(raw, BackdropStyle::dock_and_menubar())
                .expect("attach HostBackdropController");
        assert_eq!(
            bd.style(),
            BackdropStyle::dock_and_menubar(),
            "{label} MenuBar must carry 100% identical BackdropStyle to primary"
        );
        let region = BackdropRegion::new(0.0, 0.0, w / scale, h / scale, 0.0);
        bd.update_region(region, scale)
            .expect("update_region on MenuBar");
        assert!(
            bd.is_visible(),
            "{label} MenuBar HostBackdrop must remain visible"
        );

        // Simulate stray `WS_EX_TRANSPARENT` injected during fullscreen hide -> restore MUST strip it!
        set_menubar_fullscreen_hidden(raw, true, Some(&mut bd), None).expect("fullscreen hide");
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as isize);
        }
        assert!(has_window_transparent_ex_style(raw));

        set_menubar_fullscreen_hidden(raw, false, Some(&mut bd), Some((region, scale)))
            .expect("fullscreen restore");
        assert!(
            !has_window_transparent_ex_style(raw),
            "{label} MenuBar fullscreen restore MUST strip WS_EX_TRANSPARENT"
        );
        assert!(bd.is_visible());

        // Also verify `ensure_shell_overlay_topmost`, `ensure_menubar_overlay_topmost_interactive`,
        // `set_shell_overlay_fullscreen_hidden(false)`, and `strip_window_transparent_ex_style`.
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as isize);
        }
        ensure_shell_overlay_topmost(raw).expect("ensure_shell_overlay_topmost");
        assert!(!has_window_transparent_ex_style(raw));

        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as isize);
        }
        ensure_menubar_overlay_topmost_interactive(raw)
            .expect("ensure_menubar_overlay_topmost_interactive");
        assert!(!has_window_transparent_ex_style(raw));

        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT.0) as isize);
        }
        set_shell_overlay_fullscreen_hidden(raw, false, Some(&mut bd), Some((region, scale)))
            .expect("set_shell_overlay_fullscreen_hidden restore");
        assert!(!has_window_transparent_ex_style(raw));
        assert!(!strip_window_transparent_ex_style(raw).expect("idempotent strip"));
    }
}

#[test]
fn host_backdrop_root_bounds_clip_prevents_dock_bleed() {
    let win = create_popup_hwnd(w!("test-backdrop-root-clip"), 0, 1280, 1200, 132);
    let mut bd = HostBackdropController::attach_with_style(
        win.0.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach HostBackdropController");

    assert_eq!(bd.bounds_clip_size_px(), None);
    bd.set_bounds_clip_px(1200.0, 132.0)
        .expect("set_bounds_clip_px");
    assert_eq!(bd.bounds_clip_size_px(), Some((1200, 132)));

    // Simulate Dock sliding downward (`translate_y > 0`) partially past canvas bottom `y = 132`.
    let retracted_region = BackdropRegion::new(300.0, 108.0, 600.0, 64.0, 18.0);
    bd.update_region(retracted_region, 1.0)
        .expect("update_region during retract");
    assert!(bd.is_visible());

    // Resize bounds clip in-place (reuses RoundedRectangleGeometry without leaking).
    bd.set_bounds_clip_px(1920.0, 132.0)
        .expect("resize bounds clip");
    assert_eq!(bd.bounds_clip_size_px(), Some((1920, 132)));

    bd.clear_bounds_clip().expect("clear_bounds_clip");
    assert_eq!(bd.bounds_clip_size_px(), None);
}

#[test]
fn cross_dpi_notify_window_geometry_sync_recovers_from_winit_wm_dpichanged_double_rescale() {
    // 1. Pure predicate matrix:
    //    - 150% -> 100%: winit shrinks an already-100% Dock HWND `(1120x196)` to `(747x131)`.
    assert!(should_reconcile_post_dpi_rect(
        (-1520, 884, -400, 1080),
        (-1520, 884, -773, 1015),
        (-1520, 884, -400, 1080),
        false,
    ));
    //    - 100% -> 150%: winit blows up an already-150% Dock HWND `(1680x294)` to `(2520x441)`
    //      and nudges `(left, top)`.
    assert!(should_reconcile_post_dpi_rect(
        (440, 1146, 2120, 1440),
        (440, 1000, 2960, 1441),
        (440, 1146, 2120, 1440),
        false,
    ));
    //    - No-op base proc (does not mutate HWND rect on WM_DPICHANGED) under non-strict mode -> false.
    assert!(!should_reconcile_post_dpi_rect(
        (0, 0, 160, 28),
        (0, 0, 160, 28),
        (0, 0, 1920, 132),
        false,
    ));
    //    - Strict mode always reconciles any mismatch against explicit target rect.
    assert!(should_reconcile_post_dpi_rect(
        (0, 0, 160, 28),
        (0, 0, 160, 28),
        (-1520, 884, -400, 1080),
        true,
    ));
    assert!(!should_reconcile_post_dpi_rect(
        (-1520, 884, -400, 1080),
        (-1520, 884, -400, 1080),
        (-1520, 884, -400, 1080),
        true,
    ));

    // 2. Live HWND test with a simulated winit `WM_DPICHANGED` base WndProc that multiplies the
    //    current HWND size by `new_dpi / cached_dpi` (exact `winit::platform_impl::windows`
    //    behavior that clipped the Dock to top ~17 px + left 66.7% on 150% -> 100% migration!).
    struct SimWinitState {
        old_proc: isize,
        cached_dpi: AtomicUsize,
        last_size_w: AtomicUsize,
        last_size_h: AtomicUsize,
        dpi_hits: AtomicUsize,
    }

    unsafe extern "system" fn sim_winit_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SimWinitState;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let st = unsafe { &*ptr };
        match msg {
            WM_DPICHANGED => {
                st.dpi_hits.fetch_add(1, Ordering::Relaxed);
                let new_dpi = ((wparam.0 >> 16) & 0xFFFF).max(48);
                let old_dpi = st.cached_dpi.swap(new_dpi, Ordering::AcqRel).max(48);
                if new_dpi != old_dpi
                    && let Some(cur) = get_window_rect_px(hwnd.0 as isize)
                {
                    let scaled_w = ((cur.width() as f64) * (new_dpi as f64) / (old_dpi as f64))
                        .round()
                        .max(1.0) as i32;
                    let scaled_h = ((cur.height() as f64) * (new_dpi as f64) / (old_dpi as f64))
                        .round()
                        .max(1.0) as i32;
                    let nudge_x = if new_dpi > old_dpi { 12 } else { 0 };
                    let nudge_y = if new_dpi > old_dpi { -18 } else { 0 };
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            cur.left + nudge_x,
                            cur.top + nudge_y,
                            scaled_w,
                            scaled_h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                return LRESULT(0);
            }
            WM_SIZE => {
                st.last_size_w
                    .store((lparam.0 & 0xFFFF) as usize, Ordering::Relaxed);
                st.last_size_h
                    .store(((lparam.0 >> 16) & 0xFFFF) as usize, Ordering::Relaxed);
            }
            _ => {}
        }
        if st.old_proc != 0 {
            let prev: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                unsafe { std::mem::transmute(st.old_proc) };
            unsafe { prev(hwnd, msg, wparam, lparam) }
        } else {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }

    // Start on 150% DPI (`cached_dpi = 144`), then Phase 1 atomically positions the Dock HWND at
    // its 100% target rect `(120, 240, 1120x196)`.
    let win = create_popup_hwnd(w!("test-cross-dpi-winit-reconcile"), 120, 240, 1120, 196);
    let hwnd_raw = win.0.0 as isize;
    let sim = Box::new(SimWinitState {
        old_proc: 0,
        cached_dpi: AtomicUsize::new(144),
        last_size_w: AtomicUsize::new(0),
        last_size_h: AtomicUsize::new(0),
        dpi_hits: AtomicUsize::new(0),
    });
    let sim_ptr = Box::into_raw(sim);
    let prev_proc = unsafe {
        SetWindowLongPtrW(win.0, GWLP_USERDATA, sim_ptr as isize);
        SetWindowLongPtrW(win.0, GWLP_WNDPROC, sim_winit_wndproc as *const () as isize)
    };
    unsafe {
        (*sim_ptr).old_proc = prev_proc;
    }

    let regions = InteractiveHitRegions::new();
    let sub = ClickThroughSubclass::install(hwnd_raw, regions)
        .expect("install ClickThroughSubclass");
    let slot = sub.pending_dpi_slot();

    // Case A: 150% -> 100% (`notify_window_geometry_sync_at`). SimWinit shrinks HWND to `747x131`,
    // and `notify_window_geometry_sync_at` MUST snap HWND back to exact `1120x196` at `(120, 240)`
    // before delivering `WM_SIZE(1120, 196)`, leaving zero spurious `PendingDpiSlot` self-echo.
    notify_window_geometry_sync_at(hwnd_raw, 120, 240, 1120, 196, Some(96))
        .expect("notify_window_geometry_sync_at 150->100");
    assert_eq!(
        get_window_rect_px(hwnd_raw),
        Some(RectPx::new(120, 240, 120 + 1120, 240 + 196)),
        "150% -> 100% migration must NOT leave Dock HWND double-shrunk to 747x131"
    );
    unsafe {
        assert_eq!((*sim_ptr).dpi_hits.load(Ordering::Relaxed), 1);
        assert_eq!((*sim_ptr).last_size_w.load(Ordering::Relaxed), 1120);
        assert_eq!((*sim_ptr).last_size_h.load(Ordering::Relaxed), 196);
    }
    assert!(
        !slot.has_pending_dpi_change() && !slot.has_pending_geometry_change(),
        "DpiSyncGuard must suppress self-echo PendingDpiSlot writes during snap-back"
    );

    // Case B: 100% -> 150% (`notify_window_geometry_sync_at`). First Phase-1 move to 150% target
    // `(80, 180, 1440x240)` under RepositionGuard, drain slot, then Phase-2 sync to 144 DPI.
    reposition_window_px_atomic(hwnd_raw, 80, 180, 1440, 240)
        .expect("Phase-1 atomic reposition to 150% target");
    let _ = sub.take_pending_dpi_change();
    let _ = sub.take_pending_geometry_change();

    notify_window_geometry_sync_at(hwnd_raw, 80, 180, 1440, 240, Some(144))
        .expect("notify_window_geometry_sync_at 100->150");
    assert_eq!(
        get_window_rect_px(hwnd_raw),
        Some(RectPx::new(80, 180, 80 + 1440, 180 + 240)),
        "100% -> 150% migration must NOT leave Dock HWND double-grown/nudged"
    );
    unsafe {
        assert_eq!((*sim_ptr).dpi_hits.load(Ordering::Relaxed), 2);
        assert_eq!((*sim_ptr).last_size_w.load(Ordering::Relaxed), 1440);
        assert_eq!((*sim_ptr).last_size_h.load(Ordering::Relaxed), 240);
    }
    assert!(
        !slot.has_pending_dpi_change() && !slot.has_pending_geometry_change(),
        "DpiSyncGuard must suppress self-echo PendingDpiSlot writes on 100% -> 150%"
    );

    // Case C: Standard `notify_window_geometry_sync` (implicit origin) also recovers from shrink.
    reposition_window_px_atomic(hwnd_raw, 120, 240, 1120, 196)
        .expect("reposition before implicit-origin sync");
    let _ = sub.take_pending_dpi_change();
    let _ = sub.take_pending_geometry_change();
    notify_window_geometry_sync(hwnd_raw, 1120, 196, Some(96))
        .expect("notify_window_geometry_sync 150->100");
    assert_eq!(
        get_window_rect_px(hwnd_raw),
        Some(RectPx::new(120, 240, 120 + 1120, 240 + 196)),
        "implicit-origin notify_window_geometry_sync must also restore exact pre-sync rect"
    );

    drop(sub);
    unsafe {
        SetWindowLongPtrW(win.0, GWLP_WNDPROC, prev_proc);
        SetWindowLongPtrW(win.0, GWLP_USERDATA, 0);
        drop(Box::from_raw(sim_ptr));
    }
}
