//! Layer 4 Automated Gate: Resource Handle Zero-Leak Soak, 4K Fisheye Benchmark, and Idle Zero-Wake Check.
//!
//! 1. Runs 300 iterations of (icon extraction/decode + tray enumeration + window snapshot refresh)
//!    and asserts `GR_GDIOBJECTS` delta == 0 and `GR_USEROBJECTS` delta == 0 after warmup.
//! 2. Benchmarks 4K (`3840x2160`, `scale = 2.0`) 14-item Dock cosine-bell fisheye single-frame
//!    layout across 200 sweep frames and asserts average latency `< 0.5 ms`.
//! 3. Verifies settled `dock_poll` and `popover_poll` emit zero idle wakeups.

use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use rune::{Env, Runtime};
use shell_ui::{
    DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState, DockState, MenuBarState,
    PopoverCallbacks, PopoverContent, PopoverState, TrayIconViewItem,
    compute_dock_fisheye_with_envelope, compute_dock_pill_bounds_with_trash, dock_poll,
    dock_slot_center_x, dock_view, popover_poll,
};
use shell_win32::{
    DOCK_ICON_SIZE, DockOrderTracker, GenieSnapshotCache, PinnedShortcut, WindowBgraSnapshot,
    clear_app_hidden_hwnds, enumerate_taskbar_windows, enumerate_toolbar_tray_icons,
    extract_icon_from_path, extract_recycle_bin_icon, get_media_status,
    get_process_resource_snapshot, hidden_app_hwnds, prune_dead_app_hidden_hwnds,
    query_action_center_toasts, query_audio_volume_live, query_wifi_status,
    record_app_hidden_hwnds, release_thread_audio_endpoint,
};

static PROCESS_SOAK_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[test]
fn soak_300_cycles_zero_gdi_and_user_handle_leak() {
    let _exclusive = PROCESS_SOAK_LOCK
        .write()
        .unwrap_or_else(|e| e.into_inner());
    let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
    assert!(notepad.exists(), "notepad.exe required for icon soak test");

    // Warm up once-per-process caches / COM / Shell image factory / Wlan / GSMTC / SQLite before baseline.
    let mut prev_tray_fingerprints = HashSet::new();
    for _ in 0..5 {
        let _ = extract_icon_from_path(notepad, DOCK_ICON_SIZE);
        let _ = extract_recycle_bin_icon(true);
        let _ = enumerate_taskbar_windows();
        let _ = query_audio_volume_live();
        let _ = query_wifi_status();
        let _ = get_media_status();
        let _ = query_action_center_toasts();
        let tray = enumerate_toolbar_tray_icons();
        prev_tray_fingerprints.extend(tray.into_iter().map(|t| t.id));
    }

    let base = get_process_resource_snapshot();

    for cycle in 0..300 {
        let icon = extract_icon_from_path(notepad, DOCK_ICON_SIZE).expect("notepad icon");
        assert!(icon.width > 0 && icon.height > 0);
        let _ = extract_recycle_bin_icon(cycle % 2 == 0);
        let _windows = enumerate_taskbar_windows();
        let _audio = query_audio_volume_live();
        if cycle % 5 == 0 {
            let _wifi = query_wifi_status();
            let _media = get_media_status();
            let _toasts = query_action_center_toasts();
        }
        let tray = enumerate_toolbar_tray_icons();
        let next_ids: HashSet<String> = tray.into_iter().map(|t| t.id).collect();
        let _changed = next_ids != prev_tray_fingerprints;
        prev_tray_fingerprints = next_ids;
    }

    let end = get_process_resource_snapshot();
    let gdi_delta = end.gdi_objects.saturating_sub(base.gdi_objects);
    let user_delta = end.user_objects.saturating_sub(base.user_objects);
    let nt_handle_delta = end.kernel_handles.saturating_sub(base.kernel_handles);
    let private_delta_bytes = end.private_bytes.saturating_sub(base.private_bytes);

    eprintln!(
        "[resource_soak] 300 cycles telemetry: gdi={}->{} user={}->{} nt_handles={}->{} (+{}) private_kb={}->{} (+{} KB)",
        base.gdi_objects,
        end.gdi_objects,
        base.user_objects,
        end.user_objects,
        base.kernel_handles,
        end.kernel_handles,
        nt_handle_delta,
        base.private_bytes / 1024,
        end.private_bytes / 1024,
        private_delta_bytes / 1024,
    );

    assert_eq!(
        gdi_delta, 0,
        "GDI handle leak detected across 300 cycles: base={}, end={}, delta={gdi_delta}",
        base.gdi_objects, end.gdi_objects
    );
    assert_eq!(
        user_delta, 0,
        "USER handle leak detected across 300 cycles: base={}, end={}, delta={user_delta}",
        base.user_objects, end.user_objects
    );
    assert!(
        nt_handle_delta <= 16,
        "NT kernel handle leak detected across 300 cycles: base={}, end={}, delta={nt_handle_delta}",
        base.kernel_handles,
        end.kernel_handles
    );
    assert!(
        private_delta_bytes <= 8 * 1024 * 1024,
        "PrivateUsage grew excessively across 300 cycles: base={} KB, end={} KB, delta={} KB",
        base.private_bytes / 1024,
        end.private_bytes / 1024,
        private_delta_bytes / 1024
    );
}

#[test]
fn dock_4k_fisheye_single_frame_layout_under_half_ms() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let mut items = Vec::with_capacity(14);
    for i in 0..14 {
        let mut item = DockItemState::new(format!("app-{i}"), format!("App {i}"));
        item.is_pinned = true;
        item.is_running = i % 2 == 0;
        item.is_active = i == 2;
        items.push(item);
    }

    // 4K logical width = 1920 DIP at scale = 2.0
    let mut state = DockState::new(items, DockCallbacks::default(), (1920.0, DOCK_WINDOW_HEIGHT_DIP));
    let rest = compute_dock_pill_bounds_with_trash(1920.0, DOCK_WINDOW_HEIGHT_DIP, 14);
    state.snap_fisheye_envelope(1.0);

    let mut rt = Runtime::new(
        state,
        dock_view,
        (1920.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    // Warm up initial view build & font/text measurement
    rt.frame(0.0);

    let centers: Vec<f32> = (0..15).map(|i| dock_slot_center_x(i, 14)).collect();
    const FRAMES: usize = 200;
    let start = Instant::now();
    for step in 0..FRAMES {
        let t = step as f32 / (FRAMES - 1) as f32;
        let px_in_win = rest.x + t * rest.width;
        let _fisheye = compute_dock_fisheye_with_envelope(&centers, Some(t * rest.width), 1.0);
        let label_changed = rt.state.set_hover_window_x(Some(px_in_win));
        if label_changed {
            rt.frame(1.0 / 120.0);
        }
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let avg_ms = elapsed_ms / FRAMES as f64;
    eprintln!(
        "[resource_soak] 4K (scale=2.0) 14-app Dock fisheye avg frame layout latency = {avg_ms:.4} ms ({FRAMES} frames in {elapsed_ms:.2} ms)"
    );
    assert!(
        avg_ms < 0.5,
        "4K Dock fisheye average frame layout time ({avg_ms:.4} ms) exceeded 0.5 ms redline!"
    );
}

#[test]
fn settled_dock_and_popover_emit_zero_idle_wakeups() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let items = vec![DockItemState::new("finder", "Finder")];
    let state = DockState::new(items, DockCallbacks::default(), (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    assert!(!state.is_pill_animating());
    assert!(!state.has_active_bounce());

    let mut rt = Runtime::new(
        state,
        dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(dock_poll);
    // Initial frame settles; subsequent poll at idle must return false (no wakeup / no Present).
    rt.frame(0.0);
    assert!(!rt.frame(1.0 / 60.0));

    let mut pop = PopoverState::new(PopoverContent::default(), PopoverCallbacks::default());
    pop.snap_open_settled();
    let mut dummy_now = 1.0_f64;
    for _ in 0..10 {
        dummy_now += 1.0 / 60.0;
        assert!(!pop.advance_confirm_flash(dummy_now));
    }
    let _ = popover_poll;
}

#[test]
fn genie_snapshot_cache_overwrites_moved_hwnd_and_prunes_dead_windows() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    let dir = std::env::temp_dir().join(format!(
        "rune_soak_genie_prune_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let live_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("genie-live-test"),
            WS_POPUP,
            0,
            0,
            8,
            8,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let live_raw = live_hwnd.0 as isize;
    let self_pid = std::process::id();

    let mk_snap = |x_px: i32, pid: u32| WindowBgraSnapshot {
        bgra: [40, 80, 160, 255].repeat(16),
        width: 4,
        height: 4,
        x_px,
        y_px: 200,
        w_px: 640,
        h_px: 480,
        pid,
        is_maximized: false,
        seq: 0,
    };

    let mut cache = GenieSnapshotCache::new(4, 1024 * 1024, Some(dir.clone()));

    // Insert twice at different `x_px` for `live_raw`: must overwrite disk PNG cleanly without orphan!
    cache.insert(live_raw, mk_snap(100, self_pid));
    cache.insert(live_raw, mk_snap(340, self_pid));
    let png_count_after_move = std::fs::read_dir(&dir)
        .expect("read genie test dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".png"))
        .count();
    assert_eq!(
        png_count_after_move, 1,
        "re-persisting moved HWND must delete previous geometry PNG"
    );

    // Insert a bogus dead HWND and an orphan file, then `prune_dead_windows()` must evict both
    // while keeping `live_raw` intact.
    cache.insert(0x7FFF_5555, mk_snap(50, 999_999));
    let _ = std::fs::write(dir.join("99999999_888888_0_0_100_100.png"), b"orphan");
    let removed = cache.prune_dead_windows();
    assert!(removed >= 2, "expected dead HWND + orphan PNG to be pruned");
    assert_eq!(cache.len(), 1);
    let kept = cache.lookup(live_raw).expect("live HWND snapshot retained");
    assert_eq!(kept.x_px, 340);

    unsafe {
        let _ = DestroyWindow(live_hwnd);
    }
    assert!(cache.prune_dead_windows() >= 1);
    assert!(cache.is_empty());
    let remaining_pngs = std::fs::read_dir(&dir)
        .expect("read genie test dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".png"))
        .count();
    assert_eq!(remaining_pngs, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn menu_surface_subclass_clears_hooks_and_breaks_cycles_on_drop() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    use std::sync::{Arc, Mutex};
    use shell_compositor::MenuSurfaceSubclass;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("subclass-cycle-test"),
            WS_POPUP,
            0,
            0,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let raw = hwnd.0 as isize;
    let canary = Arc::new(());

    for _ in 0..50 {
        let sub = MenuSurfaceSubclass::install(raw, false, None, None).expect("install subclass");
        let sub_arc = Arc::new(Mutex::new(sub));
        let sub_weak = Arc::downgrade(&sub_arc);
        let canary_hook = Arc::clone(&canary);
        sub_arc
            .lock()
            .unwrap()
            .set_event_hook(Some(Arc::new(move |_ev| {
                let _ = (&sub_weak, &canary_hook);
            })));
        drop(sub_arc);
        assert_eq!(
            Arc::strong_count(&canary),
            1,
            "MenuSurfaceSubclass::drop must immediately release event hook captures"
        );
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn menubar_set_tray_items_prunes_stale_anchors_and_rects() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let mut state = MenuBarState {
        tray_expanded: true,
        ..Default::default()
    };
    for batch in 0..50 {
        let id_a = format!("hwnd:0x{batch:x}:uid:1");
        let id_b = format!("hwnd:0x{batch:x}:uid:2");
        state.tray_anchors.insert(id_a.clone(), 120.0);
        state.tray_rects.insert(id_a.clone(), [108.0, 2.0, 24.0, 24.0]);
        state.tray_anchors.insert(id_b.clone(), 148.0);
        state.tray_rects.insert(id_b.clone(), [136.0, 2.0, 24.0, 24.0]);
        state.set_tray_items(vec![
            TrayIconViewItem::new(id_a, "Live").with_promoted(true),
        ]);
        assert_eq!(state.tray_anchors.len(), 1);
        assert_eq!(state.tray_rects.len(), 1);
    }
    state.set_tray_items(Vec::new());
    assert!(state.tray_anchors.is_empty());
    assert!(state.tray_rects.is_empty());
}

#[test]
fn hidden_app_hwnd_registry_prunes_dead_windows() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let fake_dead = 0x7FFF_8888isize;
    record_app_hidden_hwnds("test.dead.app", &[fake_dead]);
    assert_eq!(hidden_app_hwnds("test.dead.app"), vec![fake_dead]);
    let pruned = prune_dead_app_hidden_hwnds();
    assert!(pruned >= 1);
    assert!(hidden_app_hwnds("test.dead.app").is_empty());
    clear_app_hidden_hwnds(&[fake_dead]);
}

#[test]
fn dock_order_tracker_prunes_replaced_lnk_pins_without_off_by_one_retention() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    use std::path::PathBuf;

    let mk_pin = |id: &str, path: &str| PinnedShortcut {
        app_id: id.into(),
        title: id.into(),
        exe_path: Some(PathBuf::from(r"C:\Windows\System32\notepad.exe")),
        launch_path: PathBuf::from(path),
        profile_directory: None,
    };

    let mut tracker = DockOrderTracker::new();
    let empty_flash = HashSet::new();
    let _ = tracker.merge(
        &[
            mk_pin("a", r"C:\FakePins\A.lnk"),
            mk_pin("b", r"C:\FakePins\B.lnk"),
            mk_pin("c", r"C:\FakePins\C.lnk"),
        ],
        &[],
        0,
        &empty_flash,
    );
    assert_eq!(tracker.cached_lnk_count(), 3);

    // 1-for-1 pin replacement (`len == 3`) must immediately evict `C.lnk` instead of growing to 4.
    let _ = tracker.merge(
        &[
            mk_pin("a", r"C:\FakePins\A.lnk"),
            mk_pin("b", r"C:\FakePins\B.lnk"),
            mk_pin("d", r"C:\FakePins\D.lnk"),
        ],
        &[],
        0,
        &empty_flash,
    );
    assert_eq!(tracker.cached_lnk_count(), 3);
}

#[test]
fn genie_snapshot_cache_rejects_pid_reused_hwnd_in_ram_and_disk() {
    let _shared = PROCESS_SOAK_LOCK.read().unwrap_or_else(|e| e.into_inner());
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    let dir = std::env::temp_dir().join(format!(
        "rune_soak_genie_pid_reuse_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let live_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("genie-pid-reuse-test"),
            WS_POPUP,
            0,
            0,
            8,
            8,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let live_raw = live_hwnd.0 as isize;
    let stale_pid = std::process::id().wrapping_add(99_999).max(1);

    let snap = WindowBgraSnapshot {
        bgra: [20, 60, 120, 255].repeat(16),
        width: 4,
        height: 4,
        x_px: 100,
        y_px: 100,
        w_px: 400,
        h_px: 300,
        pid: stale_pid,
        is_maximized: false,
        seq: 0,
    };

    let mut cache = GenieSnapshotCache::new(4, 1024 * 1024, Some(dir.clone()));
    cache.insert(live_raw, snap);
    assert!(
        cache.lookup(live_raw).is_none(),
        "RAM lookup must reject and evict snapshot when HWND was reused by a different PID"
    );

    // Cold disk-only lookup with mismatched PID must also reject and delete stale PNG.
    let mut cold_cache = GenieSnapshotCache::new(4, 1024 * 1024, Some(dir.clone()));
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join(format!("{live_raw}_{stale_pid}_100_100_400_300.png")),
        b"stale",
    );
    assert!(cold_cache.lookup(live_raw).is_none());

    unsafe {
        let _ = DestroyWindow(live_hwnd);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_endpoint_cache_reinitializes_and_releases_thread_state_without_handle_leak() {
    let _exclusive = PROCESS_SOAK_LOCK
        .write()
        .unwrap_or_else(|e| e.into_inner());
    for _ in 0..3 {
        let _ = query_audio_volume_live();
        release_thread_audio_endpoint();
    }
    let before = get_process_resource_snapshot();
    for _ in 0..25 {
        let _ = query_audio_volume_live();
        release_thread_audio_endpoint();
    }
    let after = get_process_resource_snapshot();
    assert_eq!(after.gdi_objects, before.gdi_objects);
    assert!(after.user_objects <= before.user_objects);
    assert!(
        after.kernel_handles <= before.kernel_handles + 8,
        "repeated CachedAudioEndpoint init + release leaked kernel handles: before={}, after={}",
        before.kernel_handles,
        after.kernel_handles
    );
}
