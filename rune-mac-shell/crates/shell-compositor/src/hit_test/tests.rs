use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU;
use windows::Win32::UI::WindowsAndMessaging::{
    HTCLIENT, HTTRANSPARENT, MA_NOACTIVATE, SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION,
    SPI_SETUIEFFECTS, SPI_SETWORKAREA, WM_DROPFILES, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONDOWN, WM_SETTINGCHANGE,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

use super::*;

#[test]
fn rect_px_from_dip_scales_exact_and_fractional() {
    let r = RectPx::from_dip(100.0, 20.0, 480.0, 64.0, 1.5);
    assert_eq!(r, RectPx::new(150, 30, 870, 126));
    assert_eq!(r.width(), 720);
    assert_eq!(r.height(), 96);
    assert!(!r.is_empty());

    // Fractional boundaries expand conservatively (floor left/top, ceil right/bottom).
    let frac = RectPx::from_dip(10.2, 5.8, 20.3, 10.1, 1.0);
    assert_eq!(frac, RectPx::new(10, 5, 31, 16));

    // Zero/negative size yields empty rect.
    assert!(RectPx::from_dip(10.0, 10.0, 0.0, 50.0, 2.0).is_empty());
    assert!(RectPx::from_dip(10.0, 10.0, 50.0, -4.0, 2.0).is_empty());

    // Invalid DPI scale falls back to 1.0 instead of panicking or producing NaN.
    assert_eq!(
        RectPx::from_dip(12.0, 24.0, 100.0, 40.0, 0.0),
        RectPx::new(12, 24, 112, 64)
    );
    assert_eq!(
        RectPx::from_dip(12.0, 24.0, 100.0, 40.0, f32::NAN),
        RectPx::new(12, 24, 112, 64)
    );
}

#[test]
fn rect_px_half_open_boundary_semantics() {
    let r = RectPx::new(100, 50, 300, 120);
    // Inclusive left/top edges.
    assert!(r.contains(100, 50));
    assert!(r.contains(299, 119));
    assert!(r.contains(200, 80));

    // Exclusive right/bottom edges and outside pixels.
    assert!(!r.contains(99, 50));
    assert!(!r.contains(100, 49));
    assert!(!r.contains(300, 50));
    assert!(!r.contains(100, 120));
    assert!(!r.contains(300, 120));
}

#[test]
fn interactive_hit_regions_air_click_through_and_updates() {
    let regions = InteractiveHitRegions::new();
    // Empty region set -> every point is transparent air.
    assert!(!regions.contains_point(0, 0));
    assert!(!regions.contains_point(500, 80));

    // Dock pill + hover tooltip pill regions.
    let dock_pill = RectPx::from_dip(300.0, 62.0, 400.0, 60.0, 2.0);
    let tooltip = RectPx::from_dip(460.0, 18.0, 80.0, 26.0, 2.0);
    regions.set_regions(&[dock_pill, tooltip]);

    // Inside Dock pill -> interactive.
    assert!(regions.contains_point(600, 124));
    assert!(regions.contains_point(1000, 200));
    assert!(regions.contains_point(1399, 243));

    // Air directly left/right/above/below Dock pill -> click-through!
    assert!(!regions.contains_point(599, 200));
    assert!(!regions.contains_point(1400, 200));
    assert!(!regions.contains_point(700, 123));
    assert!(!regions.contains_point(1000, 244));

    // Inside hover tooltip -> interactive.
    assert!(regions.contains_point(950, 50));
    // Gap between tooltip bottom (88) and Dock pill top (124) -> click-through air.
    assert!(!regions.contains_point(950, 100));

    // Clearing returns to 100% air.
    regions.clear();
    assert!(!regions.contains_point(1000, 200));
}

#[test]
fn bottom_wake_strip_and_auto_hide_hit_region_switching() {
    let strip = RectPx::bottom_wake_strip(1920, 128, 4);
    assert_eq!(strip, RectPx::new(0, 124, 1920, 128));
    assert!(strip.contains(0, 124));
    assert!(strip.contains(960, 127));
    assert!(!strip.contains(960, 123));

    // Oversized strip clamps to window height; non-positive inputs return empty.
    assert_eq!(RectPx::bottom_wake_strip(1920, 128, 300), RectPx::new(0, 0, 1920, 128));
    assert!(RectPx::bottom_wake_strip(1920, 128, 0).is_empty());
    assert!(RectPx::bottom_wake_strip(0, 128, 4).is_empty());

    let centered = RectPx::centered_bottom_wake_strip(1920, 128, 600, 4);
    assert_eq!(centered, RectPx::new(660, 124, 1260, 128));
    assert!(centered.contains(960, 126));
    assert!(!centered.contains(100, 126));

    // Switch InteractiveHitRegions between Dock pill and bottom 4px wake strip.
    let regions = InteractiveHitRegions::new();
    let dock_pill = RectPx::new(660, 56, 1260, 120);
    regions.set_single_region(dock_pill);
    assert!(regions.contains_point(960, 90));
    assert!(!regions.contains_point(100, 126));

    regions.set_single_region(strip);
    assert!(!regions.contains_point(960, 90));
    assert!(regions.contains_point(100, 126));
    assert!(regions.contains_point(960, 127));
}

#[test]
fn decode_lparam_handles_negative_multimonitor_coords() {
    // (-120, -45) encoded as signed 16-bit pairs in LPARAM.
    let x: i16 = -120;
    let y: i16 = -45;
    let packed = ((y as u16 as usize) << 16) | (x as u16 as usize);
    assert_eq!(decode_lparam_screen_xy(packed as isize), (-120, -45));

    let pos_packed = ((1080u16 as usize) << 16) | (1920u16 as usize);
    assert_eq!(decode_lparam_screen_xy(pos_packed as isize), (1920, 1080));
}

#[test]
fn live_hwnd_click_through_subclass_and_ncdestroy_cleanup() {
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HTCLIENT, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    // `SS_NOTIFY` (0x0100) makes the built-in STATIC class return `HTCLIENT` instead of
    // `HTTRANSPARENT` when `DefSubclassProc` delegates interactive pixels.
    const SS_NOTIFY: u32 = 0x0100;
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-hittest"),
            WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
            100,
            100,
            600,
            128,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(150, 40, 450, 120)]);
    let subclass =
        ClickThroughSubclass::install(hwnd.0 as isize, regions.clone()).expect("install");

    let pack_client = |cx: i32, cy: i32| -> LPARAM {
        let mut pt = POINT { x: cx, y: cy };
        unsafe {
            assert!(ClientToScreen(hwnd, &mut pt).as_bool());
        }
        let packed = ((pt.y as i16 as u16 as usize) << 16) | (pt.x as i16 as u16 as usize);
        LPARAM(packed as isize)
    };

    // Left air, upper air, right air -> HTTRANSPARENT (-1).
    for (cx, cy) in [(20, 80), (300, 10), (550, 80)] {
        let res = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
        assert_eq!(res.0, HTTRANSPARENT as isize, "air ({cx}, {cy}) must be HTTRANSPARENT");
    }

    // Inside Dock pill -> explicit HTCLIENT (1), and WM_MOUSEACTIVATE -> MA_NOACTIVATE (3).
    let hit = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(300, 80))) };
    assert_eq!(hit.0, HTCLIENT as isize, "pill center must be HTCLIENT");
    let ma = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(ma.0, MA_NOACTIVATE as isize, "Dock must never steal activation");

    // Destroy HWND while `subclass` is still live -> exercises WM_NCDESTROY single-reclaim path,
    // followed by Drop (must not double-free or panic).
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(subclass);
}

#[test]
fn hidden_dock_nchittest_returns_httransparent_everywhere_including_bottom_edge() {
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HTCLIENT, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    const SS_NOTIFY: u32 = 0x0100;
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-hidden-hittest"),
            WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
            100,
            100,
            600,
            132,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(150, 40, 450, 126)]);
    let subclass =
        ClickThroughSubclass::install(hwnd.0 as isize, regions.clone()).expect("install");

    let pack_client = |cx: i32, cy: i32| -> LPARAM {
        let mut pt = POINT { x: cx, y: cy };
        unsafe {
            assert!(ClientToScreen(hwnd, &mut pt).as_bool());
        }
        let packed = ((pt.y as i16 as u16 as usize) << 16) | (pt.x as i16 as u16 as usize);
        LPARAM(packed as isize)
    };

    // Visible state: pill center is interactive (`HTCLIENT`).
    let visible_hit =
        unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(300, 90))) };
    assert_eq!(visible_hit.0, HTCLIENT as isize);

    // Hidden state (`click_through_all = true`): EVERY pixel across the entire Dock HWND
    // (including former pill center AND the bottom 4px edge!) MUST return HTTRANSPARENT (-1).
    regions.set_click_through_all(true);
    for (cx, cy) in [
        (0, 0),
        (300, 90),
        (300, 125),
        (0, 131),
        (300, 128),
        (300, 130),
        (300, 131),
        (599, 131),
    ] {
        let res =
            unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
        assert_eq!(
            res.0, HTTRANSPARENT as isize,
            "hidden Dock must return HTTRANSPARENT at ({cx}, {cy})"
        );
    }

    // Also verify cleared regions with `click_through_all = false` still returns HTTRANSPARENT everywhere.
    regions.clear();
    regions.set_click_through_all(false);
    for (cx, cy) in [(300, 90), (300, 128), (300, 131)] {
        let res =
            unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
        assert_eq!(res.0, HTTRANSPARENT as isize);
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(subclass);
}

#[test]
fn live_hwnd_menu_surface_subclass_and_click_through_ex_style() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, SendMessageW,
        WINDOW_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        WS_POPUP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-menusurface"),
            WINDOW_STYLE(WS_POPUP.0),
            40,
            40,
            400,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let raw = hwnd.0 as isize;
    crate::configure_shell_overlay_window(raw).expect("configure_shell_overlay_window");
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    assert_ne!(ex & WS_EX_LAYERED.0, 0, "WS_EX_LAYERED must be set");
    assert_eq!(ex & WS_EX_TRANSPARENT.0, 0, "WS_EX_TRANSPARENT must be cleared");

    let clicks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clicks_cb = Arc::clone(&clicks);
    let sub = MenuSurfaceSubclass::install(
        raw,
        false,
        Some(Arc::new(move |_, _, _| {
            clicks_cb.fetch_add(1, Ordering::Relaxed);
        })),
        None,
    )
    .expect("MenuSurfaceSubclass::install");

    let ht = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(ht.0, HTCLIENT as isize);
    let ma = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(ma.0, MA_NOACTIVATE as isize);
    let _ = unsafe { SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(LPARAM(0))) };
    assert_eq!(clicks.load(Ordering::Relaxed), 1);

    crate::sync_window_click_through_ex_style(raw, true).expect("enable click-through");
    assert_ne!(
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TRANSPARENT.0,
        0
    );
    crate::sync_window_click_through_ex_style(raw, false).expect("disable click-through");
    assert_eq!(
        (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TRANSPARENT.0,
        0
    );

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn contains_point_falls_back_lock_free_when_writer_holds_lock() {
    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(100, 50, 500, 120)]);
    // Hold write lock actively to simulate concurrent writer contention.
    let _write_guard = regions.regions.write().expect("write lock");

    // Must NOT deadlock: falls back immediately to the lock-free atomic bounding box.
    assert!(regions.contains_point(250, 80));
    assert!(!regions.contains_point(50, 80));
    assert!(!regions.contains_point(250, 20));
}

#[test]
fn drag_threshold_uses_axis_aligned_8dip_boundary_across_dpi_scales() {
    assert_eq!(DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, 8.0);
    for (scale, max_within_px) in [(1.0_f32, 8_i32), (1.25, 10), (1.5, 12), (2.0, 16)] {
        // Exactly 8.0 DIP along X, Y, or both axes stays within threshold (<= 8.0 DIP).
        assert!(!exceeds_drag_threshold(max_within_px, 0, scale));
        assert!(!exceeds_drag_threshold(-max_within_px, 0, scale));
        assert!(!exceeds_drag_threshold(0, max_within_px, scale));
        assert!(!exceeds_drag_threshold(max_within_px, max_within_px, scale));
        // 1px past 8.0 DIP on either axis exceeds threshold (> 8.0 DIP).
        assert!(exceeds_drag_threshold(max_within_px + 1, 0, scale));
        assert!(exceeds_drag_threshold(-(max_within_px + 1), 0, scale));
        assert!(exceeds_drag_threshold(0, max_within_px + 1, scale));
        assert!(exceeds_drag_threshold(0, -(max_within_px + 1), scale));
    }
}

#[test]
fn dock_450ms_long_press_fires_when_held_still_and_cancels_on_drag() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-longpress"),
            WINDOW_STYLE(WS_POPUP.0 | 0x0100),
            0,
            0,
            600,
            128,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let regions = InteractiveHitRegions::with_regions(&[RectPx::new(100, 40, 500, 120)]);
    let sub = ClickThroughSubclass::install_with_events(
        hwnd.0 as isize,
        regions,
        false,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");

    let pack_client = |cx: i32, cy: i32| -> LPARAM {
        let packed = ((cy as i16 as u16 as usize) << 16) | (cx as i16 as u16 as usize);
        LPARAM(packed as isize)
    };

    // 1. Hold still and fire 450ms timer -> LongPress event emitted!
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client(220, 80)));
        let _ = SendMessageW(
            hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client(220, 80)));
    }

    {
        let recorded = events.lock().expect("lock");
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, DockSurfaceEvent::PointerDown { client_x_px: 220, client_y_px: 80, .. })),
            "expected PointerDown: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|e| matches!(
                e,
                DockSurfaceEvent::LongPress {
                    client_x_px: 220,
                    client_y_px: 80,
                    held_ms,
                    ..
                } if *held_ms >= u64::from(DOCK_LONG_PRESS_MS)
            )),
            "expected LongPress: {recorded:?}"
        );
    }

    // 2. Press and drag > 8 DIP -> timer firing must NOT emit LongPress!
    events.lock().expect("lock").clear();
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client(220, 80)));
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(pack_client(280, 80)));
        let _ = SendMessageW(
            hwnd,
            WM_TIMER,
            Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client(280, 80)));
    }

    {
        let recorded = events.lock().expect("lock");
        assert!(
            !recorded.iter().any(|e| matches!(e, DockSurfaceEvent::LongPress { .. })),
            "dragged press must cancel LongPress: {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, DockSurfaceEvent::PointerUp { dragged: true, .. })),
            "expected PointerUp(dragged: true): {recorded:?}"
        );
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn decode_utf16_helpers_truncate_at_nul_and_respect_bounds() {
    let with_nul: Vec<u16> = "ImmersiveColorSet\0trailing".encode_utf16().collect();
    assert_eq!(decode_utf16_nul_truncated(&with_nul), "ImmersiveColorSet");
    assert_eq!(decode_utf16_nul_truncated(&[0u16, b'a' as u16]), "");
    assert_eq!(decode_utf16_nul_truncated(&[]), "");

    let no_nul: Vec<u16> = "VisualEffects".encode_utf16().collect();
    assert_eq!(decode_utf16_nul_truncated(&no_nul), "VisualEffects");

    // SAFETY: Null pointer and bounded stack slices are valid inputs for the helper.
    unsafe {
        assert_eq!(decode_utf16_ptr_bounded(std::ptr::null(), 16), None);
        assert_eq!(decode_utf16_ptr_bounded(with_nul.as_ptr(), 0), None);
        assert_eq!(
            decode_utf16_ptr_bounded(with_nul.as_ptr(), 64),
            Some("ImmersiveColorSet".to_string())
        );
        assert_eq!(
            decode_utf16_ptr_bounded(with_nul.as_ptr(), 9),
            Some("Immersive".to_string())
        );
        let empty_nul = [0u16];
        assert_eq!(decode_utf16_ptr_bounded(empty_nul.as_ptr(), 8), None);
    }
}

#[test]
fn dock_wm_dropfiles_decodes_paths_and_client_coords() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::UI::Shell::DROPFILES;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_ACCEPTFILES,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::{BOOL, w};

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-dropfiles"),
            WINDOW_STYLE(WS_POPUP.0 | 0x0100),
            0,
            0,
            600,
            128,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let sub = ClickThroughSubclass::install_with_events(
        hwnd.0 as isize,
        InteractiveHitRegions::new(),
        true,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("install_with_events");

    assert!(sub.is_file_drop_enabled());
    let ex = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
        ) as u32
    };
    assert_ne!(ex & WS_EX_ACCEPTFILES.0, 0, "DragAcceptFiles must set WS_EX_ACCEPTFILES");

    // Construct a Win32 DROPFILES HDROP block with 2 UTF-16 paths and drop point (240, 88).
    let mut wide_files: Vec<u16> = Vec::new();
    for path in ["C:\\temp\\alpha.txt", "C:\\temp\\beta.pdf"] {
        wide_files.extend(path.encode_utf16());
        wide_files.push(0);
    }
    wide_files.push(0); // double-NUL terminator

    let header_bytes = size_of::<DROPFILES>();
    let total_bytes = header_bytes + wide_files.len() * size_of::<u16>();
    let hdrop_mem = unsafe { GlobalAlloc(GHND, total_bytes) }.expect("GlobalAlloc");
    assert!(!hdrop_mem.is_invalid());
    unsafe {
        let mem = GlobalLock(hdrop_mem) as *mut u8;
        assert!(!mem.is_null());
        let df = DROPFILES {
            pFiles: header_bytes as u32,
            pt: POINT { x: 240, y: 88 },
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        std::ptr::write(mem as *mut DROPFILES, df);
        std::ptr::copy_nonoverlapping(
            wide_files.as_ptr() as *const u8,
            mem.add(header_bytes),
            wide_files.len() * size_of::<u16>(),
        );
        let _ = GlobalUnlock(hdrop_mem);

        // `WM_DROPFILES` handler calls `DragFinish(hdrop)` which frees `hdrop_mem`.
        let _ = SendMessageW(
            hwnd,
            WM_DROPFILES,
            Some(WPARAM(hdrop_mem.0 as usize)),
            Some(LPARAM(0)),
        );
    }

    let recorded = events.lock().expect("lock");
    assert_eq!(recorded.len(), 1);
    match &recorded[0] {
        DockSurfaceEvent::DropFiles(ev) => {
            assert_eq!(
                ev.paths,
                vec![
                    PathBuf::from("C:\\temp\\alpha.txt"),
                    PathBuf::from("C:\\temp\\beta.pdf")
                ]
            );
            assert_eq!(ev.client_x_px, 240);
            assert_eq!(ev.client_y_px, 88);
            assert!(ev.dpi_scale > 0.0);
            assert!((ev.client_x_dip - (240.0 / ev.dpi_scale)).abs() < 0.01);
            assert!((ev.client_y_dip - (88.0 / ev.dpi_scale)).abs() < 0.01);
        }
        other => panic!("expected DropFiles event, got {other:?}"),
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn menu_surface_wheel_capture_drag_alt_and_setting_change() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-menu-events"),
            WINDOW_STYLE(WS_POPUP.0),
            100,
            0,
            800,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let events = Arc::new(Mutex::new(Vec::<MenuSurfaceEvent>::new()));
    let events_cb = Arc::clone(&events);
    let sub = MenuSurfaceSubclass::install_with_events(
        hwnd.0 as isize,
        false,
        None,
        None,
        Some(Arc::new(move |ev| {
            events_cb.lock().expect("lock").push(ev);
        })),
    )
    .expect("MenuSurfaceSubclass::install_with_events");
    sub.set_capture_on_left_down(true);

    // 1. WM_MOUSEWHEEL (+120 delta) -> forwarded cleanly with screen & client coords.
    let wheel_wp = WPARAM(((120_i16 as u16 as usize) << 16) | MK_CONTROL_MASK);
    let wheel_lp = LPARAM((((14_i16 as u16 as usize) << 16) | (250_i16 as u16 as usize)) as isize);
    unsafe {
        let _ = SendMessageW(hwnd, WM_MOUSEWHEEL, Some(wheel_wp), Some(wheel_lp));
    }

    // 2. Press-drag-release capture across window bounds.
    let press_lp = LPARAM((((10_i16 as u16 as usize) << 16) | (40_i16 as u16 as usize)) as isize);
    let drag_lp = LPARAM((((160_i16 as u16 as usize) << 16) | (50_i16 as u16 as usize)) as isize);
    unsafe {
        let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(MK_LBUTTON_MASK)), Some(press_lp));
        assert!(sub.is_drag_capturing());
        let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(MK_LBUTTON_MASK)), Some(drag_lp));
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(drag_lp));
        assert!(!sub.is_drag_capturing());
    }

    // 3. Live VK_MENU transitions via WM_SYSKEYDOWN / WM_SYSKEYUP.
    unsafe {
        let _ = SendMessageW(hwnd, WM_SYSKEYDOWN, Some(WPARAM(VK_MENU.0 as usize)), Some(LPARAM(0)));
        let _ = SendMessageW(hwnd, WM_SYSKEYUP, Some(WPARAM(VK_MENU.0 as usize)), Some(LPARAM(0)));
    }

    // 4. WM_SETTINGCHANGE(SPI_SETCLIENTAREAANIMATION) -> Reduce Motion signal.
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_SETTINGCHANGE,
            Some(WPARAM(SPI_SETCLIENTAREAANIMATION.0 as usize)),
            Some(LPARAM(0)),
        );
    }

    let recorded = events.lock().expect("lock");
    assert!(
        recorded.iter().any(|e| matches!(
            e,
            MenuSurfaceEvent::MouseWheel {
                delta: 120,
                screen_x: 250,
                screen_y: 14,
                modifiers,
                ..
            } if modifiers.ctrl
        )),
        "expected MouseWheel: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|e| matches!(
            e,
            MenuSurfaceEvent::MouseMove {
                client_x: 50,
                client_y: 160,
                left_button_down: true,
                ..
            }
        )),
        "expected captured MouseMove below MenuBar: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|e| matches!(
            e,
            MenuSurfaceEvent::MouseUp {
                client_x: 50,
                client_y: 160,
                ..
            }
        )),
        "expected MouseUp release: {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .any(|e| matches!(e, MenuSurfaceEvent::AltKeyChanged { alt_down: true })),
        "expected AltKeyChanged(true): {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .any(|e| matches!(e, MenuSurfaceEvent::AltKeyChanged { alt_down: false })),
        "expected AltKeyChanged(false): {recorded:?}"
    );
    assert!(
        recorded.iter().any(|e| matches!(
            e,
            MenuSurfaceEvent::SettingChange(sc)
                if sc.kind == SettingChangeKind::ClientAreaAnimation && sc.affects_reduce_motion()
        )),
        "expected SettingChange(ClientAreaAnimation): {recorded:?}"
    );

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn setting_change_detects_reduce_transparency_broadcasts() {
    let color_set = SettingChangeEvent {
        action: 0,
        area: Some("ImmersiveColorSet".into()),
        kind: SettingChangeKind::Other(0),
    };
    assert!(color_set.affects_reduce_transparency());

    let high_contrast = SettingChangeEvent {
        action: 0x0043,
        area: None,
        kind: SettingChangeKind::Other(0x0043),
    };
    assert!(high_contrast.affects_reduce_transparency());

    let visual_fx = SettingChangeEvent {
        action: 0,
        area: Some("VisualEffects".into()),
        kind: SettingChangeKind::Other(0),
    };
    assert!(visual_fx.affects_reduce_transparency());

    let unrelated = SettingChangeEvent {
        action: 0x002F,
        area: Some("Environment".into()),
        kind: SettingChangeKind::WorkArea,
    };
    assert!(!unrelated.affects_reduce_transparency());
}

#[test]
fn setting_change_detects_spi_setanimation_client_area_windowmetrics_and_generic_broadcast() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_core::w;

    // 1. Pure classification matrix for `SettingChangeEvent::from_raw` / `affects_window_animations`.
    let client_area = SettingChangeEvent::from_raw(SPI_SETCLIENTAREAANIMATION.0, None);
    assert_eq!(client_area.kind, SettingChangeKind::ClientAreaAnimation);
    assert!(client_area.affects_window_animations());
    assert!(client_area.affects_reduce_motion());

    let min_animate = SettingChangeEvent::from_raw(SPI_SETANIMATION.0, None);
    assert_eq!(min_animate.kind, SettingChangeKind::WindowAnimation);
    assert!(min_animate.affects_window_animations());
    assert!(min_animate.affects_reduce_motion());

    let ui_effects = SettingChangeEvent::from_raw(SPI_SETUIEFFECTS.0, None);
    assert!(ui_effects.affects_window_animations());
    assert!(ui_effects.affects_reduce_motion());

    let window_metrics = SettingChangeEvent::from_raw(0, Some("WindowMetrics".into()));
    assert!(window_metrics.affects_window_animations());
    assert!(window_metrics.affects_reduce_motion());

    let generic_zero = SettingChangeEvent::from_raw(0, None);
    assert!(generic_zero.affects_window_animations());
    assert!(generic_zero.affects_reduce_motion());

    let generic_empty = SettingChangeEvent::from_raw(0, Some(String::new()));
    assert!(generic_empty.affects_window_animations());

    let visual_fx = SettingChangeEvent::from_raw(0, Some("VisualEffects".into()));
    assert!(visual_fx.affects_window_animations());

    let color_set = SettingChangeEvent::from_raw(0, Some("ImmersiveColorSet".into()));
    assert!(!color_set.affects_window_animations());
    assert!(color_set.affects_reduce_transparency());

    let env_change = SettingChangeEvent::from_raw(0, Some("Environment".into()));
    assert!(!env_change.affects_window_animations());

    let work_area = SettingChangeEvent::from_raw(SPI_SETWORKAREA.0, None);
    assert_eq!(work_area.kind, SettingChangeKind::WorkArea);
    assert!(!work_area.affects_window_animations());

    // 2. Live `MenuSurfaceSubclass` `WM_SETTINGCHANGE` broadcast dispatch.
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-settingchange-anim"),
            WINDOW_STYLE(WS_POPUP.0),
            0,
            0,
            400,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let received = Arc::new(Mutex::new(Vec::<SettingChangeEvent>::new()));
    let received_cb = Arc::clone(&received);
    let sub = MenuSurfaceSubclass::install_with_events(
        hwnd.0 as isize,
        false,
        None,
        None,
        Some(Arc::new(move |ev| {
            if let MenuSurfaceEvent::SettingChange(sc) = ev {
                received_cb.lock().expect("lock").push(sc);
            }
        })),
    )
    .expect("MenuSurfaceSubclass::install_with_events");

    let window_metrics_utf16: Vec<u16> = "WindowMetrics\0".encode_utf16().collect();
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_SETTINGCHANGE,
            Some(WPARAM(SPI_SETANIMATION.0 as usize)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETTINGCHANGE,
            Some(WPARAM(SPI_SETCLIENTAREAANIMATION.0 as usize)),
            Some(LPARAM(0)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETTINGCHANGE,
            Some(WPARAM(0)),
            Some(LPARAM(window_metrics_utf16.as_ptr() as isize)),
        );
        let _ = SendMessageW(hwnd, WM_SETTINGCHANGE, Some(WPARAM(0)), Some(LPARAM(0)));
    }

    let events = received.lock().expect("lock");
    assert_eq!(events.len(), 4, "expected 4 WM_SETTINGCHANGE events: {events:?}");
    assert_eq!(events[0].kind, SettingChangeKind::WindowAnimation);
    assert!(events[0].affects_window_animations() && events[0].affects_reduce_motion());
    assert_eq!(events[1].kind, SettingChangeKind::ClientAreaAnimation);
    assert!(events[1].affects_window_animations() && events[1].affects_reduce_motion());
    assert_eq!(events[2].area.as_deref(), Some("WindowMetrics"));
    assert!(events[2].affects_window_animations() && events[2].affects_reduce_motion());
    assert_eq!(events[3].action, 0);
    assert_eq!(events[3].area, None);
    assert!(events[3].affects_window_animations() && events[3].affects_reduce_motion());

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(sub);
}

#[test]
fn dock_and_menubar_wm_mouseactivate_unconditionally_return_ma_noactivate_while_spotlight_activates()
{
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HTCAPTION, MA_ACTIVATE, SendMessageW, WINDOW_STYLE,
        WS_EX_APPWINDOW, WS_POPUP,
    };
    use windows_core::w;

    let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };

    // 1. Dock: `configure_shell_overlay_window` + `ClickThroughSubclass`.
    let dock_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-dock-ma"),
            WINDOW_STYLE(WS_POPUP.0 | 0x0100),
            100,
            600,
            500,
            80,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW dock")
    };
    let dock_raw = dock_hwnd.0 as isize;
    crate::configure_shell_overlay_window(dock_raw).expect("configure_shell_overlay_window");
    assert!(crate::has_window_no_activate_ex_style(dock_raw));
    let dock_sub = ClickThroughSubclass::install(
        dock_raw,
        InteractiveHitRegions::with_regions(&[RectPx::new(0, 0, 500, 80)]),
    )
    .expect("ClickThroughSubclass::install");

    // 2. MenuBar: `configure_menubar_overlay_window` + `MenuSurfaceSubclass(allow_activate=false)`.
    let menubar_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-menubar-ma"),
            WINDOW_STYLE(WS_POPUP.0 | 0x0100),
            0,
            0,
            800,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW menubar")
    };
    let mb_raw = menubar_hwnd.0 as isize;
    crate::configure_menubar_overlay_window(mb_raw).expect("configure_menubar_overlay_window");
    assert!(crate::has_window_no_activate_ex_style(mb_raw));
    let mb_sub = MenuSurfaceSubclass::install(mb_raw, false, None, None)
        .expect("MenuSurfaceSubclass::install menubar");
    assert!(!mb_sub.allows_activate());

    // 3. Spotlight / AppsLauncher: `configure_spotlight_window` + `MenuSurfaceSubclass(allow_activate=true)`.
    let spotlight_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            w!("shell-compositor-test-spotlight-ma"),
            WINDOW_STYLE(WS_POPUP.0 | 0x0100),
            200,
            200,
            600,
            400,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW spotlight")
    };
    let sp_raw = spotlight_hwnd.0 as isize;
    crate::configure_spotlight_window(sp_raw).expect("configure_spotlight_window");
    assert!(!crate::has_window_no_activate_ex_style(sp_raw));
    let sp_sub = MenuSurfaceSubclass::install(sp_raw, true, None, None)
        .expect("MenuSurfaceSubclass::install spotlight");
    assert!(sp_sub.allows_activate());

    let lparams = [
        LPARAM(0),
        LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize),
        LPARAM((((WM_RBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize),
        LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCAPTION as usize)) as isize),
    ];
    for lp in lparams {
        let dock_res =
            unsafe { SendMessageW(dock_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(lp)) };
        assert_eq!(
            dock_res.0, MA_NOACTIVATE as isize,
            "Dock must unconditionally return MA_NOACTIVATE for lparam=0x{:x}",
            lp.0
        );
        let mb_res =
            unsafe { SendMessageW(menubar_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(lp)) };
        assert_eq!(
            mb_res.0, MA_NOACTIVATE as isize,
            "MenuBar must unconditionally return MA_NOACTIVATE for lparam=0x{:x}",
            lp.0
        );
    }

    // Spotlight must preserve normal activation semantics (`DefSubclassProc` -> `MA_ACTIVATE`).
    let sp_lp = LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize);
    let sp_res =
        unsafe { SendMessageW(spotlight_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(sp_lp)) };
    assert_eq!(
        sp_res.0, MA_ACTIVATE as isize,
        "Spotlight (allow_activate = true) must preserve normal click activation"
    );

    unsafe {
        let _ = DestroyWindow(spotlight_hwnd);
        let _ = DestroyWindow(menubar_hwnd);
        let _ = DestroyWindow(dock_hwnd);
    }
    drop(sp_sub);
    drop(mb_sub);
    drop(dock_sub);
}
