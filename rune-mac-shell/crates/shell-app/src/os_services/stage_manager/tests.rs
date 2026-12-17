//! Unit tests for `crates/shell-app/src/os_services/stage_manager/`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::{
    Rect2D, SidebarEdge, StageAnimMode, StageEffect, StageManagerConfig, StageManagerEngine,
    StageSpringPreset, StageWindowRecord,
};
use shell_win32::{LayeredWindowOps, SavedLayeredAttributes, WS_EX_LAYERED_BIT};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_FOCUS, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, OBJID_CLIENT,
    OBJID_CURSOR, OBJID_VSCROLL, OBJID_WINDOW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TRANSPARENT,
};

use super::bus::{BusEvent, LockFreeShellBus, SeamBarrierSnapshot, SeamBarrierZone};
use super::cloak::{
    CloakStrategy, FlightHandoffPolicy, MinimizeCloakPath, choose_flight_handoff_policy,
    choose_flight_handoff_policy_for_surface, choose_minimize_cloak_path,
    is_dcomp_layered_unreliable_window, reveal_self_heal_window_with_ops,
    sanitize_captured_orig_ex_style, select_cloak_strategy, select_cloak_strategy_for_surface,
};
use super::drag_freeze::{
    DragFreezeSampleOutcome, DragFreezeSession, precompute_monitor_drop_zone,
};
use super::drag_overlay::{DragIntent, classify_drag_intent_at_start};
use super::filter::{
    WindowEligibility, WindowFilterInput, classify_window_eligibility, is_stage_manageable_window,
};
use super::flight_wnd::STAGE_FLIGHT_WINDOW_EX_STYLE;
use super::icon_extractor::{
    IconArrayAllocator, fix_24bit_alpha_and_premultiply_bgra, resize_premul_bgra_bilinear,
    straight_rgba_to_premul_bgra_128,
};
use super::mouse_hook::{
    STAGE_SYNTHETIC_MOUSE_TAG, SeamHookAction, SeamPointerInput, SeamSpeedBumpState,
};
use super::process_watch::{
    StageDockRoute, WindowLivenessSnapshot, decide_stage_dock_click_route,
    is_managed_window_alive_snapshot,
};
use super::service::{decode_stage_config_json, encode_stage_config_json};
use super::shm_watchdog::{
    STAGE_WATCHDOG_CAPACITY, WAL_STATE_ARMED, WAL_STATE_EMPTY, WatchdogShmTable,
};
use super::topology::{
    MonitorGeoInput, build_multi_monitor_topology, clamp_window_rect_to_monitor_work_area,
    compute_rdp_guide_pill_rects, is_sidebar_occluded, resolve_safe_monitor_for_window,
};
use super::wgc_capture::{
    StageTextureBindingKind, compute_full_res_target_size, is_valid_non_black_capture,
    select_stage_texture_tier,
};
use super::winevent_pump::{STAGE_WINEVENT_HOOK_RANGES, filter_stage_winevent_for_bus};

fn base_filter_input() -> WindowFilterInput {
    WindowFilterInput {
        hwnd: 0x1234,
        is_valid_window: true,
        is_visible: true,
        is_iconic: false,
        is_dwm_cloaked: false,
        is_stage_cloaked: false,
        style: 0x10CF_0000,
        ex_style: 0x0000_0100,
        width_px: 1000,
        height_px: 700,
        is_own_shell_hwnd: false,
        class_name: "Chrome_WidgetWin_1".into(),
        process_name_lower: "chrome".into(),
        title: "Google Chrome".into(),
        is_root_window: true,
        has_tasklist_deleted_prop: false,
        is_fullscreen_transparent_mask: false,
        owner_hwnd: None,
    }
}

#[test]
fn three_monitor_topology_auto_mirrors_and_detects_occlusion_and_rdp_pill() {
    let mons = vec![
        MonitorGeoInput {
            device: "LEFT".into(),
            monitor_rect_phys: (-1920, 0, 0, 1080),
            work_rect_phys: (-1920, 32, 0, 1080),
            dpi: 96,
            scale: 1.0,
        },
        MonitorGeoInput {
            device: "CENTER".into(),
            monitor_rect_phys: (0, 0, 2560, 1440),
            work_rect_phys: (0, 40, 2560, 1440),
            dpi: 120,
            scale: 1.25,
        },
        // 2px micro gap from CENTER edge + staggered Y overlapping >= 15%.
        MonitorGeoInput {
            device: "RIGHT".into(),
            monitor_rect_phys: (2562, 100, 4482, 1180),
            work_rect_phys: (2562, 132, 4482, 1180),
            dpi: 96,
            scale: 1.0,
        },
    ];

    let topo = build_multi_monitor_topology(&mons, false);
    assert_eq!(topo[0].edge, SidebarEdge::Left);
    assert!(topo[0].barrier.is_none());
    assert_eq!(topo[1].edge, SidebarEdge::Left);
    assert!(topo[1].barrier.is_some());
    let b_center = topo[1].barrier.unwrap();
    assert_eq!(b_center.seam_top_phys, 48);
    assert_eq!(b_center.seam_bottom_phys, 1432);
    // RIGHT monitor left edge shares seam with CENTER -> automatically mirrors to RIGHT free edge!
    assert_eq!(topo[2].edge, SidebarEdge::Right);
    assert!(topo[2].barrier.is_none());

    // Force Left on all monitors forces RIGHT onto its interior seam and activates its barrier!
    let forced = build_multi_monitor_topology(&mons, true);
    assert_eq!(forced[2].edge, SidebarEdge::Left);
    assert!(forced[2].barrier.is_some());

    // Occlusion check in 185 DIP band + RDP pill sizes.
    let work = topo[2].work_rect_dip;
    assert!(is_sidebar_occluded(&[Rect2D::from_xywh(work.right - 120.0, 200.0, 400.0, 300.0)], work, SidebarEdge::Right));
    assert!(!is_sidebar_occluded(&[Rect2D::from_xywh(work.left + 100.0, 200.0, 400.0, 300.0)], work, SidebarEdge::Right));

    let (vis, hit) = compute_rdp_guide_pill_rects(work, SidebarEdge::Right);
    assert!((vis.width() - 4.5).abs() < 1e-4 && (vis.height() - 84.0).abs() < 1e-4);
    assert!((hit.width() - 14.0).abs() < 1e-4 && (hit.height() - 160.0).abs() < 1e-4);
}

#[test]
fn seam_speed_bump_enforces_threshold_bleed_cooldown_and_four_exemptions() {
    let snap = SeamBarrierSnapshot {
        enabled: true,
        is_rdp_session: false,
        is_elevated_drag_exempt: false,
        barriers: vec![SeamBarrierZone {
            mon_idx: 1,
            edge: SidebarEdge::Left,
            seam_x_phys: 0,
            seam_top_phys: 40,
            seam_bottom_phys: 1040,
            dpi_scale_milli: 1000, // 56px threshold
        }],
    };
    let pt = |x, y, lmb_down, ctrl_or_alt_down, extra_info, now_ms| SeamPointerInput {
        x,
        y,
        lmb_down,
        ctrl_or_alt_down,
        extra_info,
        now_ms,
    };
    let mut bump = SeamSpeedBumpState::default();
    assert_eq!(bump.on_mouse_move(pt(10, 500, false, false, 0, 100), &snap), SeamHookAction::PassThrough);

    // Light crossing (-20px) pins cleanly and starts 110ms dwell.
    assert!(matches!(
        bump.on_mouse_move(pt(-20, 500, false, false, 0, 120), &snap),
        SeamHookAction::PinAtSeam { pin_x: 0, pin_y: 500, start_dwell_mon: Some(1) }
    ));

    // All 4 exemptions pass cleanly without pinning:
    assert_eq!(bump.on_mouse_move(pt(-10, 500, true, false, 0, 125), &snap), SeamHookAction::PassThrough);
    assert_eq!(bump.on_mouse_move(pt(-10, 500, false, true, 0, 130), &snap), SeamHookAction::PassThrough);
    assert_eq!(bump.on_mouse_move(pt(-10, 500, false, false, STAGE_SYNTHETIC_MOUSE_TAG, 135), &snap), SeamHookAction::PassThrough);
    let mut rdp_snap = snap.clone();
    rdp_snap.is_rdp_session = true;
    assert_eq!(bump.on_mouse_move(pt(-10, 500, false, false, 0, 140), &rdp_snap), SeamHookAction::PassThrough);

    // Re-enter cleanly: -30px pins, then pushing another -35px breaks threshold (>56) and enters 400ms cooldown.
    let _ = bump.on_mouse_move(pt(5, 500, false, false, 0, 200), &snap);
    assert!(matches!(bump.on_mouse_move(pt(-30, 500, false, false, 0, 210), &snap), SeamHookAction::PinAtSeam { .. }));
    assert_eq!(bump.on_mouse_move(pt(-35, 500, false, false, 0, 220), &snap), SeamHookAction::BreakThrough);
    // Inside 400ms cooldown -> immediate pass through.
    assert_eq!(bump.on_mouse_move(pt(-10, 500, false, false, 0, 400), &snap), SeamHookAction::PassThrough);
}

#[test]
fn filter_protects_snipaste_ime_tray_toolwindow_and_binds_owned_popups() {
    let normal = base_filter_input();
    assert_eq!(classify_window_eligibility(&normal), WindowEligibility::ManagedTopLevel);

    let mut snipaste = base_filter_input();
    snipaste.process_name_lower = "snipaste".into();
    assert!(matches!(classify_window_eligibility(&snipaste), WindowEligibility::Excluded(_)));

    let mut ime = base_filter_input();
    ime.class_name = "MSCTFIME UI".into();
    assert!(matches!(classify_window_eligibility(&ime), WindowEligibility::Excluded(_)));

    let mut tray = base_filter_input();
    tray.class_name = "Shell_TrayWnd".into();
    assert!(matches!(classify_window_eligibility(&tray), WindowEligibility::Excluded(_)));

    let mut tool = base_filter_input();
    tool.ex_style = 0x0000_0080; // WS_EX_TOOLWINDOW
    assert!(matches!(classify_window_eligibility(&tool), WindowEligibility::Excluded(_)));

    let mut dialog = base_filter_input();
    dialog.hwnd = 0x5678;
    dialog.owner_hwnd = Some(0x1234);
    assert_eq!(classify_window_eligibility(&dialog), WindowEligibility::OwnedPopup { owner_hwnd: 0x1234 });
}

#[test]
fn stage_manager_config_json_roundtrip_and_fallback() {
    let cfg = StageManagerConfig {
        enabled: true,
        show_recent_apps_sidebar: false,
        click_wallpaper_to_reveal_desktop: true,
        group_same_app_windows_together: false,
        force_left_on_all_monitors: true,
        anim_mode: StageAnimMode::Arc,
        spring_preset: StageSpringPreset::Bouncy,
    };
    let json = encode_stage_config_json(&cfg);
    assert_eq!(decode_stage_config_json(&json), cfg);
    assert_eq!(decode_stage_config_json("{corrupt"), StageManagerConfig::default());
}

#[test]
fn wal_shm_table_concurrent_arm_release_and_recovery_are_atomic() {
    // Allocate `WatchdogShmTable` safely on heap and initialize in place (`init_in_place`).
    let mut table_box = Box::<WatchdogShmTable>::new(unsafe { std::mem::zeroed() });
    table_box.init_in_place(4242);
    let table: Arc<WatchdogShmTable> = Arc::from(table_box);

    let mut handles = Vec::new();
    for t in 0..4usize {
        let tb = Arc::clone(&table);
        handles.push(thread::spawn(move || {
            for i in 0..16isize {
                let hwnd = ((t as isize + 1) * 1000) + i + 1;
                assert!(tb.wal_arm_slot(hwnd, 0x100, 1, 255));
                if i % 2 == 0 {
                    assert!(tb.wal_release_slot(hwnd));
                }
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    // Half of the 64 windows (32) remained armed; drain_and_restore recovers all 32 atomically.
    let mut recovered = Vec::new();
    let count = table.drain_and_restore_with(|hwnd, ex, flags, lwa| {
        recovered.push((hwnd, ex, flags, lwa));
    });
    assert_eq!(count, 32);
    assert_eq!(recovered.len(), 32);
    assert_eq!(table.count.load(std::sync::atomic::Ordering::Acquire), 0);
    for slot in &table.slots[..STAGE_WATCHDOG_CAPACITY] {
        assert_eq!(slot.state.load(std::sync::atomic::Ordering::Acquire), WAL_STATE_EMPTY);
        assert_ne!(slot.state.load(std::sync::atomic::Ordering::Acquire), WAL_STATE_ARMED);
    }
}

#[test]
fn icon_allocator_handles_refcount_dedup_and_64_slot_lru_eviction() {
    let mut alloc = IconArrayAllocator::new(64);
    let mut first_slices = Vec::new();
    for i in 0..64 {
        let key = format!("app_{i}");
        let (s, need_upload) = alloc.acquire_or_allocate(&key);
        assert!(need_upload);
        first_slices.push(s);
    }
    assert_eq!(alloc.active_entries(), 64);

    // Re-acquiring existing key hits same slice without re-upload.
    let (s0, need_up0) = alloc.acquire_or_allocate("app_0");
    assert_eq!(s0, first_slices[0]);
    assert!(!need_up0);
    // Drop both refs on app_0? Actually test releasing app_1 completely so app_1 is unreferenced LRU.
    alloc.release_ref("app_1");

    // Allocating app_64 must evict unreferenced `app_1` cleanly (`slice == first_slices[1]`).
    let (s64, need_up64) = alloc.acquire_or_allocate("app_64");
    assert!(need_up64);
    assert_eq!(s64, first_slices[1]);
    assert_eq!(alloc.slice_for_key("app_1"), None);
    assert_eq!(alloc.slice_for_key("app_64"), Some(s64));
}

#[test]
fn icon_24bit_alpha_self_heal_premultiply_and_bilinear_resize() {
    // Legacy 2x2 24-bit BGRA icon with all alpha == 0 and a 1bpp AND mask where (1,1) is transparent (bit = 1).
    let mut bgra = vec![
        100, 150, 200, 0, // (0,0) mask bit 0 -> opaque
        50, 100, 150, 0,  // (1,0) mask bit 0 -> opaque
        20, 40, 60, 0,    // (0,1) mask bit 0 -> opaque
        255, 255, 255, 0, // (1,1) mask bit 1 -> transparent!
    ];
    // Stride for 2px wide is aligned to 2 bytes (WORD): row 0 = 0b00_000000, row 1 = 0b01_000000 (bit 6 = x=1).
    let mask = [0b0000_0000u8, 0, 0b0100_0000u8, 0];
    fix_24bit_alpha_and_premultiply_bgra(&mut bgra, Some(&mask), 2, 2);
    assert_eq!(bgra[3], 255);
    assert_eq!(&bgra[12..16], &[0, 0, 0, 0]);

    // Straight 50% alpha premultiply check:
    let mut half = vec![200, 100, 50, 128];
    fix_24bit_alpha_and_premultiply_bgra(&mut half, None, 1, 1);
    assert!(half[0] <= 101 && half[0] >= 99);
    assert!(half[3] == 128);

    // Bilinear upsample 2x2 -> 4x4 preserves valid finite premultiplied pixels.
    let upsampled = resize_premul_bgra_bilinear(&bgra, 2, 2, 4, 4);
    assert_eq!(upsampled.len(), 4 * 4 * 4);
}

#[test]
fn flight_window_permanently_carries_ws_ex_transparent() {
    assert_ne!(STAGE_FLIGHT_WINDOW_EX_STYLE & WS_EX_TRANSPARENT.0, 0);
    assert_ne!(STAGE_FLIGHT_WINDOW_EX_STYLE & WS_EX_NOREDIRECTIONBITMAP.0, 0);
    assert_ne!(STAGE_FLIGHT_WINDOW_EX_STYLE & WS_EX_NOACTIVATE.0, 0);
}

#[test]
fn filter_rejects_pre_minimized_windows_and_cloak_protects_ulw_wechat() {
    let mut pre_minimized = base_filter_input();
    pre_minimized.is_iconic = true;
    pre_minimized.is_stage_cloaked = false;
    assert_eq!(
        classify_window_eligibility(&pre_minimized),
        WindowEligibility::Excluded("minimized_in_dock")
    );

    let mut stage_cloaked_fallback = base_filter_input();
    stage_cloaked_fallback.is_iconic = true;
    stage_cloaked_fallback.is_stage_cloaked = true;
    assert_eq!(
        classify_window_eligibility(&stage_cloaked_fallback),
        WindowEligibility::ManagedTopLevel
    );

    assert_eq!(
        select_cloak_strategy(WS_EX_LAYERED_BIT, false, false),
        CloakStrategy::MinimizedWithSavedRect
    );
    assert_eq!(
        select_cloak_strategy(0, false, true),
        CloakStrategy::MinimizedWithSavedRect
    );
    assert_eq!(
        select_cloak_strategy(WS_EX_NOREDIRECTIONBITMAP.0 as isize, false, false),
        CloakStrategy::MinimizedWithSavedRect
    );
    assert_eq!(select_cloak_strategy(0, false, false), CloakStrategy::LayeredAlpha);
    assert_eq!(
        choose_minimize_cloak_path(true),
        MinimizeCloakPath::PostSysCommandFirst
    );
    assert_eq!(
        choose_minimize_cloak_path(false),
        MinimizeCloakPath::ShowWindowAsyncFirst
    );
}

#[test]
fn filter_admits_borderless_ws_popup_main_windows_and_rejects_masks() {
    let mut wechat = base_filter_input();
    wechat.process_name_lower = "weixin".into();
    wechat.class_name = "Qt51514QWindowIcon".into();
    wechat.title = "微信".into();
    wechat.style = 0x9400_0000; // WS_POPUP | WS_VISIBLE | WS_CLIPSIBLINGS
    wechat.ex_style = 0;
    wechat.width_px = 920;
    wechat.height_px = 680;
    assert_eq!(is_stage_manageable_window(&wechat), WindowEligibility::ManagedTopLevel);

    let mut tiny_popup = wechat.clone();
    tiny_popup.title.clear();
    tiny_popup.width_px = 180;
    tiny_popup.height_px = 120;
    assert!(matches!(classify_window_eligibility(&tiny_popup), WindowEligibility::Excluded(_)));

    let mut non_root = base_filter_input();
    non_root.is_root_window = false;
    assert!(matches!(classify_window_eligibility(&non_root), WindowEligibility::Excluded(_)));

    let mut deleted = base_filter_input();
    deleted.has_tasklist_deleted_prop = true;
    assert!(matches!(classify_window_eligibility(&deleted), WindowEligibility::Excluded(_)));

    let mut mask = base_filter_input();
    mask.is_fullscreen_transparent_mask = true;
    assert!(matches!(classify_window_eligibility(&mask), WindowEligibility::Excluded(_)));
}

#[test]
fn three_monitor_topology_tolerates_6px_gap_and_toggles_force_left() {
    let mons = vec![
        MonitorGeoInput {
            device: "CENTER".into(),
            monitor_rect_phys: (0, 0, 2560, 1440),
            work_rect_phys: (0, 40, 2560, 1440),
            dpi: 120,
            scale: 1.25,
        },
        MonitorGeoInput {
            device: "RIGHT".into(),
            monitor_rect_phys: (2566, 0, 4486, 1080),
            work_rect_phys: (2566, 32, 4486, 1080),
            dpi: 96,
            scale: 1.0,
        },
    ];
    let mirrored = build_multi_monitor_topology(&mons, false);
    assert_eq!(mirrored[1].edge, SidebarEdge::Right);

    let forced = build_multi_monitor_topology(&mons, true);
    assert_eq!(forced[1].edge, SidebarEdge::Left);
    assert!(forced[1].barrier.is_some());
}

#[test]
fn wgc_non_black_capture_validator_rejects_black_and_accepts_dark_ui() {
    let (w, h) = (64u32, 48u32);
    // Border strip bright only at top edge, dead black inside -> rejected.
    let mut border_black = vec![0u8; (w * h * 4) as usize];
    for x in 0..w as usize {
        let off = x * 4;
        border_black[off..off + 4].copy_from_slice(&[200, 200, 200, 255]);
    }
    assert!(!is_valid_non_black_capture(&border_black, w, h));

    // Dark IDE UI with subtle editor chrome/text variation inside center -> accepted.
    let mut dark_ui = vec![0u8; (w * h * 4) as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let off = (y * w as usize + x) * 4;
            let val = if (14..=24).contains(&y) && (14..=44).contains(&x) { 82 } else { 24 };
            dark_ui[off..off + 4].copy_from_slice(&[val + 8, val + 4, val, 255]);
        }
    }
    assert!(is_valid_non_black_capture(&dark_ui, w, h));
}

#[test]
fn straight_rgba_to_premul_bgra_128_resizes_and_premultiplies_cleanly() {
    let rgba = vec![
        200, 100, 50, 128, // semi-transparent warm coral
        200, 100, 50, 128,
        200, 100, 50, 128,
        200, 100, 50, 128,
    ];
    let bgra = straight_rgba_to_premul_bgra_128(2, 2, &rgba).expect("128x128 icon conversion");
    assert_eq!(bgra.len(), 128 * 128 * 4);
    // Premultiplied BGRA order: B ~ 25, G ~ 50, R ~ 100, A = 128.
    assert!((24..=26).contains(&bgra[0]));
    assert!((49..=51).contains(&bgra[1]));
    assert!((99..=101).contains(&bgra[2]));
    assert_eq!(bgra[3], 128);
}

#[test]
fn choose_flight_handoff_policy_distinguishes_standard_prewarm_vs_ulw_hold180ms() {
    assert_eq!(
        choose_flight_handoff_policy(0, false, false, true),
        FlightHandoffPolicy::PreWarmedStandard
    );
    assert_eq!(
        choose_flight_handoff_policy(WS_EX_LAYERED_BIT, false, false, true),
        FlightHandoffPolicy::NonPrewarmableHold180ms
    );
    assert_eq!(
        choose_flight_handoff_policy(0, false, true, true),
        FlightHandoffPolicy::NonPrewarmableHold180ms
    );
}

#[derive(Default)]
struct MockLayeredOps {
    ex_styles: Mutex<HashMap<isize, isize>>,
    lwa: Mutex<HashMap<isize, SavedLayeredAttributes>>,
}

impl LayeredWindowOps for MockLayeredOps {
    fn is_window(&self, hwnd: isize) -> bool {
        self.ex_styles.lock().unwrap().contains_key(&hwnd)
    }

    fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
        self.ex_styles.lock().unwrap().get(&hwnd).copied()
    }

    fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
        self.ex_styles.lock().unwrap().insert(hwnd, ex_style);
        true
    }

    fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
        self.lwa.lock().unwrap().get(&hwnd).copied()
    }

    fn set_layered_attributes(&self, hwnd: isize, color_key: u32, alpha: u8, flags: u32) -> bool {
        self.lwa
            .lock()
            .unwrap()
            .insert(hwnd, SavedLayeredAttributes { color_key, alpha, flags });
        true
    }
}

#[test]
fn ghost_card_elimination_bypasses_eligibility_releases_wal_and_blocks_aba_reuse() {
    // 1) Eligibility filter rejects invisible/destroyed windows (`WinDestroy`/`WinHide` MUST check
    //    `engine.is_tracked(hwnd)` first instead of calling `is_stage_manageable_window`).
    let mut destroyed = base_filter_input();
    destroyed.hwnd = 0x9001;
    destroyed.is_valid_window = false;
    destroyed.is_visible = false;
    assert_eq!(
        is_stage_manageable_window(&destroyed),
        WindowEligibility::Excluded("invisible_or_non_root")
    );

    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    let r = Rect2D::from_xywh(200.0, 100.0, 900.0, 620.0);
    eng.upsert_window(StageWindowRecord {
        hwnd: 0x9001,
        owner_pid: 4321,
        monitor_device: "MON1".into(),
        app_key: "ghost".into(),
        desktop_rect_dip: r,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    });
    eng.upsert_window(StageWindowRecord {
        hwnd: 0x9002,
        owner_pid: 5555,
        monitor_device: "MON1".into(),
        app_key: "active".into(),
        desktop_rect_dip: r,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    });
    assert!(eng.is_tracked(0x9001));

    let mut tbl = Box::<WatchdogShmTable>::new(unsafe { std::mem::zeroed() });
    tbl.init_in_place(100);
    assert!(tbl.wal_arm_slot(0x9001, 0x100, 1, 255));

    // Purge clears tracked group, sidebar becomes empty, and WAL slot resets cleanly.
    let _ = eng.remove_window(0x9001);
    assert!(tbl.unregister_after_reveal(0x9001));
    assert!(!eng.is_tracked(0x9001));
    assert!(eng.workspaces["MON1"].sidebar_lru.is_empty());
    assert_eq!(tbl.count.load(std::sync::atomic::Ordering::Acquire), 0);

    // 2) ABA reuse guard (`cur_pid != expected_pid` or native DWM cloak / ITaskList_Deleted -> dead).
    assert!(is_managed_window_alive_snapshot(
        WindowLivenessSnapshot {
            is_window: true,
            cur_pid: 4321,
            is_visible: true,
            has_tasklist_deleted: false,
            is_native_dwm_cloaked: false,
        },
        4321
    ));
    assert!(!is_managed_window_alive_snapshot(
        WindowLivenessSnapshot {
            is_window: true,
            cur_pid: 9999,
            is_visible: true,
            has_tasklist_deleted: false,
            is_native_dwm_cloaked: false,
        },
        4321
    ));
    assert!(!is_managed_window_alive_snapshot(
        WindowLivenessSnapshot {
            is_window: true,
            cur_pid: 4321,
            is_visible: false,
            has_tasklist_deleted: false,
            is_native_dwm_cloaked: false,
        },
        4321
    ));

    // 3) `hwnds_for_pid` cleans every window owned by a killed PID (`taskkill /F`).
    assert_eq!(eng.hwnds_for_pid(5555), vec![0x9002]);
}

#[test]
fn titlebar_drag_locks_move_intent_against_aero_snap_resize_and_merges_slot1() {
    let orig_px = (200, 100, 1400, 900); // width = 1200 px
    // Titlebar grab `(600, 120)` locks TitlebarMove; 10px outer border `(204, 400)` gives BorderResize.
    let intent = classify_drag_intent_at_start((600, 120), orig_px, 1.0);
    assert_eq!(intent, DragIntent::TitlebarMove);
    assert_eq!(
        classify_drag_intent_at_start((204, 400), orig_px, 1.0),
        DragIntent::BorderResize
    );

    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    let r_orig = Rect2D::from_xywh(200.0, 100.0, 1200.0, 800.0);
    let rec = |hwnd: isize, key: &str| StageWindowRecord {
        hwnd,
        owner_pid: 100 + hwnd as u32,
        monitor_device: "RIGHT".into(),
        app_key: key.into(),
        desktop_rect_dip: r_orig,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    };
    eng.upsert_window(rec(1, "slot0_app"));
    eng.upsert_window(rec(2, "slot1_app"));
    eng.upsert_window(rec(3, "gemini"));
    let target_slot1_sid = eng.workspaces["RIGHT"].visible_sidebar_ids()[1];

    // Drop near left edge x = 12 AFTER Aero Snap stretched width 1200 -> 1280; intent stays Move!
    eng.on_move_size_started(3, r_orig);
    let eff = eng.on_move_size_ended_with_explicit_drop(
        3,
        "RIGHT",
        1.0,
        Rect2D::from_xywh(0.0, 0.0, 1280.0, 1400.0),
        true,
        Some(1),
        intent == DragIntent::BorderResize,
    );
    assert!(eff.iter().any(|e| matches!(
        e,
        StageEffect::RestorePreDragBounds { hwnd: 3, rect_dip } if *rect_dip == r_orig
    )));
    assert!(eng.workspaces["RIGHT"].groups[&target_slot1_sid].contains_hwnd(3));
}

#[test]
fn dock_delegation_prevents_genie_and_blocks_minus32000_drift_to_left_monitor() {
    // 1) Dock click on active foreground window delegates to StageManager (0 Genie launches).
    assert_eq!(
        decide_stage_dock_click_route(true, false, true, false, true),
        StageDockRoute::StageStashActiveApp
    );
    assert_eq!(
        decide_stage_dock_click_route(true, false, false, true, false),
        StageDockRoute::StageActivateOrPull { alt_held: false }
    );

    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    eng.upsert_window(StageWindowRecord {
        hwnd: 77,
        owner_pid: 700,
        monitor_device: "RIGHT_PRIMARY".into(),
        app_key: "antigravity".into(),
        desktop_rect_dip: Rect2D::from_xywh(100.0, 60.0, 1200.0, 820.0),
        dpi_scale: 1.5,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    });
    let stash = eng.eject_or_stash_active_app("RIGHT_PRIMARY", "antigravity", 100);
    assert!(stash.iter().any(|e| matches!(
        e,
        StageEffect::BeginFlightTransition { outgoing_hwnds, .. } if outgoing_hwnds.contains(&77)
    )));
    assert_eq!(eng.workspaces["RIGHT_PRIMARY"].active_stage, None);
    assert_eq!(eng.workspaces["RIGHT_PRIMARY"].sidebar_lru.len(), 1);

    // 2) Dual monitor: Left [-1920..0] + Right [0..2560]; IsIconic (-32000, -32000) NEVER drifts!
    let mons = vec![
        MonitorGeoInput {
            device: "LEFT_SEC".into(),
            monitor_rect_phys: (-1920, 0, 0, 1080),
            work_rect_phys: (-1920, 32, 0, 1080),
            dpi: 96,
            scale: 1.0,
        },
        MonitorGeoInput {
            device: "RIGHT_PRIMARY".into(),
            monitor_rect_phys: (0, 0, 2560, 1440),
            work_rect_phys: (0, 50, 2560, 1340),
            dpi: 144,
            scale: 1.5,
        },
    ];
    let sentinel = (-32000, -32000, -31840, -31972);
    let saved_right = (150, 90, 1950, 1250);
    assert_eq!(
        resolve_safe_monitor_for_window(&mons, Some("RIGHT_PRIMARY"), true, sentinel, None),
        "RIGHT_PRIMARY"
    );
    assert_eq!(
        resolve_safe_monitor_for_window(&mons, None, true, sentinel, Some(saved_right)),
        "RIGHT_PRIMARY"
    );

    // 3) Self-heal restores LWA_ALPHA = 255 & strips WS_EX_TRANSPARENT + transient WS_EX_LAYERED.
    let ops = MockLayeredOps::default();
    ops.ex_styles.lock().unwrap().insert(
        77,
        (WS_EX_APPWINDOW.0 | WS_EX_TRANSPARENT.0) as isize | WS_EX_LAYERED_BIT,
    );
    ops.lwa.lock().unwrap().insert(
        77,
        SavedLayeredAttributes { color_key: 0, alpha: 1, flags: 2 },
    );
    let clean_ex = sanitize_captured_orig_ex_style(WS_EX_APPWINDOW.0 as isize);
    assert!(reveal_self_heal_window_with_ops(&ops, 77, Some(clean_ex), None));
    assert_eq!(ops.lwa.lock().unwrap()[&77].alpha, 255);
    assert_eq!(ops.ex_styles.lock().unwrap()[&77], WS_EX_APPWINDOW.0 as isize);

    // 4) Work-area clamp pulls drifted window back inside right primary work area.
    assert_eq!(
        clamp_window_rect_to_monitor_work_area(
            (-1800, 100, -600, 900),
            Some(saved_right),
            mons[1].work_rect_phys
        ),
        Some(saved_right)
    );
}

#[test]
fn wgc_dual_tier_selects_full_res_for_flight_and_caps_2560() {
    assert_eq!(
        select_stage_texture_tier(true, true, true),
        Some(StageTextureBindingKind::FlightFullRes1To1)
    );
    assert_eq!(
        select_stage_texture_tier(false, true, true),
        Some(StageTextureBindingKind::SidebarMip512)
    );
    assert_eq!(compute_full_res_target_size(2200, 1400), (2200, 1400));
    assert_eq!(compute_full_res_target_size(3840, 2160), (2560, 1440));
}

#[test]
fn stage_winevent_ranges_exclude_location_change_and_drop_child_controls() {
    for ev in [
        EVENT_OBJECT_REORDER,
        EVENT_OBJECT_FOCUS,
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_OBJECT_NAMECHANGE,
    ] {
        for &(lo, hi) in &STAGE_WINEVENT_HOOK_RANGES {
            assert!(
                !(lo..=hi).contains(&ev),
                "Stage Manager WinEvent range 0x{lo:04X}..=0x{hi:04X} must NEVER include 0x{ev:04X}"
            );
        }
    }
    for blocked_ev in 0x8004_u32..=0x8016_u32 {
        assert!(
            !STAGE_WINEVENT_HOOK_RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&blocked_ev)),
            "broad range 0x8004..=0x8016 must stay completely excluded (hit 0x{blocked_ev:04X})"
        );
    }

    assert!(filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZESTART, 0x101, OBJID_CLIENT.0, 0).is_none());
    assert!(filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZESTART, 0x101, OBJID_CURSOR.0, 0).is_none());
    assert!(filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZESTART, 0x101, OBJID_VSCROLL.0, 0).is_none());
    assert!(filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZESTART, 0x101, OBJID_WINDOW.0, 1).is_none());
    assert!(filter_stage_winevent_for_bus(EVENT_OBJECT_LOCATIONCHANGE, 0x101, OBJID_WINDOW.0, CHILDID_SELF as i32).is_none());
    assert!(matches!(
        filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZESTART, 0x101, OBJID_WINDOW.0, CHILDID_SELF as i32),
        Some(BusEvent::WinMoveSizeStart(0x101))
    ));
    assert!(matches!(
        filter_stage_winevent_for_bus(EVENT_SYSTEM_MOVESIZEEND, 0x101, OBJID_WINDOW.0, CHILDID_SELF as i32),
        Some(BusEvent::WinMoveSizeEnd(0x101))
    ));

    assert!(!shell_compositor::is_raw_mouse_button_packet(0));
    assert!(shell_compositor::is_raw_mouse_button_packet(
        shell_compositor::RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
    ));
    assert!(shell_compositor::is_raw_mouse_button_packet(
        shell_compositor::RI_MOUSE_RIGHT_BUTTON_DOWN_FLAG
    ));
    assert!(shell_compositor::is_raw_mouse_button_packet(
        shell_compositor::RI_MOUSE_MIDDLE_BUTTON_DOWN_FLAG
    ));

    let bus = LockFreeShellBus::new().expect("bus");
    bus.set_wgc_drag_paused(true);
    bus.mark_wgc_slot_dirty(2);
    assert_eq!(bus.take_wgc_dirty_mask(), 0);
    bus.set_wgc_drag_paused(false);
    bus.mark_wgc_slot_dirty(2);
    assert_eq!(bus.take_wgc_dirty_mask(), 1u64 << 2);
}

#[test]
fn drag_freeze_center_screen_500_moves_zero_side_effects_and_single_post_drop_dodge() {
    let dz = precompute_monitor_drop_zone(
        "MON1".into(),
        (0, 0, 2560, 1440),
        (0, 34, 2560, 1344),
        SidebarEdge::Left,
        1.0,
        vec![(16, 200, 166, 320), (16, 336, 166, 456)],
    );
    let mut sess = DragFreezeSession::new(
        0x5050,
        "MON1".into(),
        (600, 180, 1800, 960),
        DragIntent::TitlebarMove,
        vec![dz.clone()],
        HashMap::from([("MON1".into(), false)]),
    );

    for step in 0..500 {
        let t = step as f32 / 499.0;
        let x = (1400.0 + (500.0 - 1400.0) * t).round() as i32;
        let y = (600.0 + (500.0 - 600.0) * t).round() as i32;
        assert_eq!(sess.on_cursor_sample((x, y)), DragFreezeSampleOutcome::NoOp);
    }
    assert_eq!(sess.redraw_requests, 0);
    assert_eq!(sess.occlusion_recomputes, 0);
    assert!(!sess.flight_canvas_shown);
    assert_eq!(sess.wgc_triggers, 0);

    let entered = sess.on_cursor_sample((120, 380));
    assert!(matches!(
        entered,
        DragFreezeSampleOutcome::SidebarHighlightChanged {
            in_snap_band: true,
            target_slot: Some(1),
            ..
        }
    ));
    assert_eq!(sess.redraw_requests, 1);
    assert!(!sess.flight_canvas_shown);
    assert_eq!(sess.finish_drag_and_recompute_occlusion(), 1);

    let mut resize_sess = DragFreezeSession::new(
        0x5051,
        "MON1".into(),
        (600, 180, 1800, 960),
        DragIntent::BorderResize,
        vec![dz],
        HashMap::from([("MON1".into(), false)]),
    );
    assert_eq!(resize_sess.on_cursor_sample((80, 400)), DragFreezeSampleOutcome::NoOp);
    assert_eq!(resize_sess.redraw_requests, 0);
}

#[test]
fn monitor_sidebar_anim_state_preset_pulse_and_zero_idle_convergence() {
    let mut anim = super::sidebar_fan::MonitorSidebarAnimState::new(StageSpringPreset::Apple);
    assert!(!anim.any_active());
    assert!((anim.fan_springs[0].stiffness - 368.0).abs() < 1e-3);

    anim.mag_springs[1].set_target(1.0);
    anim.fan_springs[0].set_target(1.0);
    assert!(anim.any_active());

    for _ in 0..300 {
        let _ = anim.tick(1.0 / 60.0, false);
    }
    assert!(!anim.any_active(), "all normalized fan and mag springs must settle cleanly to 0 fps");
}

#[test]
fn filter_excludes_snowshot_recording_panels_and_unowned_borderless_topmost_overlays() {
    let mut snow_no_app = base_filter_input();
    snow_no_app.process_name_lower = "snow_shot".into();
    snow_no_app.ex_style = 0x0000_0008; // WS_EX_TOPMOST
    snow_no_app.style = 0x9600_0000; // WS_POPUP | WS_VISIBLE
    snow_no_app.owner_hwnd = None;
    assert_eq!(
        classify_window_eligibility(&snow_no_app),
        WindowEligibility::Excluded("protected_overlay_utility")
    );

    let mut snow_app = snow_no_app.clone();
    snow_app.ex_style |= WS_EX_APPWINDOW.0;
    assert_eq!(
        classify_window_eligibility(&snow_app),
        WindowEligibility::Excluded("protected_overlay_utility")
    );

    for stem in ["obs64", "screenclippinghost", "sharex"] {
        let mut rec_tool = base_filter_input();
        rec_tool.process_name_lower = stem.into();
        rec_tool.ex_style |= WS_EX_APPWINDOW.0;
        assert_eq!(
            classify_window_eligibility(&rec_tool),
            WindowEligibility::Excluded("protected_overlay_utility"),
            "expected overlay/recorder {stem} to stay excluded"
        );
    }

    let mut unknown_floating_bar = base_filter_input();
    unknown_floating_bar.process_name_lower = "custom_toolbar".into();
    unknown_floating_bar.style = 0x9400_0000; // WS_POPUP without WS_CAPTION
    unknown_floating_bar.ex_style = 0x0000_0008; // WS_EX_TOPMOST without WS_EX_APPWINDOW
    unknown_floating_bar.owner_hwnd = None;
    assert_eq!(
        classify_window_eligibility(&unknown_floating_bar),
        WindowEligibility::Excluded("topmost_transient")
    );

    let mut always_on_top_app = base_filter_input();
    always_on_top_app.style = 0x10CF_0000; // includes WS_CAPTION
    always_on_top_app.ex_style = 0x0000_0008; // WS_EX_TOPMOST
    always_on_top_app.owner_hwnd = None;
    assert_eq!(
        classify_window_eligibility(&always_on_top_app),
        WindowEligibility::ManagedTopLevel
    );
}

#[test]
fn dcomp_chromium_windows_route_to_minimized_cloak_and_non_prewarmable_hold() {
    assert!(is_dcomp_layered_unreliable_window("Chrome_WidgetWin_1", false));
    assert!(!is_dcomp_layered_unreliable_window("CabinetWClass", false));
    assert!(is_dcomp_layered_unreliable_window("CustomClass", true));

    assert_eq!(
        select_cloak_strategy_for_surface(0, false, false, true),
        CloakStrategy::MinimizedWithSavedRect
    );
    assert_eq!(
        choose_flight_handoff_policy_for_surface(0, false, false, true, true),
        FlightHandoffPolicy::NonPrewarmableHold180ms
    );

    assert_eq!(
        select_cloak_strategy_for_surface(0, false, false, false),
        CloakStrategy::LayeredAlpha
    );
    assert_eq!(
        choose_flight_handoff_policy_for_surface(0, false, false, false, true),
        FlightHandoffPolicy::PreWarmedStandard
    );
}

#[test]
fn filter_admits_stage_cloaked_layered_alpha_fullscreen_windows() {
    let mut cloaked_max = base_filter_input();
    cloaked_max.ex_style = (WS_EX_TRANSPARENT.0 as isize | WS_EX_LAYERED_BIT) as u32;
    cloaked_max.is_fullscreen_transparent_mask = true;
    cloaked_max.is_stage_cloaked = false;
    assert_eq!(
        classify_window_eligibility(&cloaked_max),
        WindowEligibility::Excluded("fullscreen_transparent_mask")
    );

    cloaked_max.is_stage_cloaked = true;
    assert_eq!(
        classify_window_eligibility(&cloaked_max),
        WindowEligibility::ManagedTopLevel,
        "LayeredAlpha-cloaked maximized windows must never be dropped as external transparent masks"
    );
}

#[test]
fn resolve_landing_zorder_preserves_back_to_front_stack_and_frontmost_focus() {
    let r = Rect2D::from_xywh(140.0, 70.0, 1000.0, 680.0);
    let rec = |hwnd: isize| StageWindowRecord {
        hwnd,
        owner_pid: 900,
        monitor_device: "MON1".into(),
        app_key: "chrome".into(),
        desktop_rect_dip: r,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    };
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: true,
        ..Default::default()
    });
    eng.upsert_window(rec(10)); // backmost
    eng.upsert_window(rec(20)); // middle
    eng.upsert_window(rec(30)); // frontmost leader
    eng.windows.get_mut(&20).unwrap().owned_popups.push(201);

    // Even if springs finished in scrambled order `[30, 10, 20]`, landing order MUST be back-to-front
    // `[10, 20, 201, 30]` and `focus_hwnd` MUST be `Some(30)` (frontmost leader, never `10`).
    let (ordered, focus) =
        super::flight_ctrl::resolve_landing_zorder_and_focus(&eng, "MON1", &[30, 10, 20]);
    assert_eq!(ordered, vec![10, 20, 201, 30]);
    assert_eq!(focus, Some(30));
}

#[test]
fn bus_reduce_motion_override_and_theme_event_roundtrip() {
    let bus = LockFreeShellBus::new().expect("bus");
    assert!(!bus.is_reduce_motion_override());
    bus.set_reduce_motion_override(true);
    assert!(bus.is_reduce_motion_override());
    bus.post(BusEvent::ThemeOrMotionChanged);
    assert!(matches!(bus.try_pop_event(), Some(BusEvent::ThemeOrMotionChanged)));
    bus.set_reduce_motion_override(false);
    assert!(!bus.is_reduce_motion_override());
}

#[test]
fn live_stage_rect_sync_detects_maximize_occlusion_and_restore_without_location_hook() {
    use super::service_events::{active_stage_rects_from_engine, apply_live_stage_rect_update};

    let work = Rect2D::from_xywh(0.0, 28.0, 1920.0, 1052.0);
    let windowed = Rect2D::from_xywh(340.0, 120.0, 1000.0, 720.0);
    let maximized = work;
    let left_snap = Rect2D::from_xywh(0.0, 28.0, 960.0, 1052.0);

    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        ..Default::default()
    });
    eng.upsert_window(StageWindowRecord {
        hwnd: 0x4242,
        owner_pid: 700,
        monitor_device: "MON1".into(),
        app_key: "browser".into(),
        desktop_rect_dip: windowed,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    });
    assert!(!is_sidebar_occluded(
        &active_stage_rects_from_engine(&eng, "MON1"),
        work,
        SidebarEdge::Left
    ));

    // Maximizing an already-open windowed app updates `desktop_rect_dip` and reports newly occluded.
    assert_eq!(
        apply_live_stage_rect_update(&mut eng, 0x4242, maximized, work, SidebarEdge::Left),
        Some(("MON1".to_string(), true))
    );
    assert!(is_sidebar_occluded(
        &active_stage_rects_from_engine(&eng, "MON1"),
        work,
        SidebarEdge::Left
    ));

    // No-op subpixel repeat returns `None` (avoids redundant redraws).
    assert_eq!(
        apply_live_stage_rect_update(&mut eng, 0x4242, maximized, work, SidebarEdge::Left),
        None
    );

    // Restoring back to centered windowed bounds clears occlusion so sidebar reappears.
    assert_eq!(
        apply_live_stage_rect_update(&mut eng, 0x4242, windowed, work, SidebarEdge::Left),
        Some(("MON1".to_string(), false))
    );
    assert!(!is_sidebar_occluded(
        &active_stage_rects_from_engine(&eng, "MON1"),
        work,
        SidebarEdge::Left
    ));

    // Snapping left half over the 185 DIP sidebar strip also transitions occluded `false -> true`.
    assert_eq!(
        apply_live_stage_rect_update(&mut eng, 0x4242, left_snap, work, SidebarEdge::Left),
        Some(("MON1".to_string(), true))
    );
}

#[test]
fn external_pointer_down_skips_when_no_popover_open_and_never_prunes_dead_windows() {
    use super::bus::BusEvent;
    use super::service::should_prune_before_bus_event;
    use super::winevent_pump::should_post_external_pointer_down;
    use shell_compositor::RI_MOUSE_LEFT_BUTTON_DOWN_FLAG;

    // 1. Winevent pump ignores external pointer-down completely while no popover is open.
    assert!(!should_post_external_pointer_down(
        true,
        false,
        RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
    ));
    assert!(should_post_external_pointer_down(
        true,
        true,
        RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
    ));
    assert!(!should_post_external_pointer_down(
        false,
        true,
        RI_MOUSE_LEFT_BUTTON_DOWN_FLAG
    ));

    // 2. Even if an ExternalPointerDown arrives while a popover is open, it NEVER triggers
    //    `prune_dead_windows` (0 DWM window bounds scans on LBUTTONDOWN).
    assert!(!should_prune_before_bus_event(
        &BusEvent::ExternalPointerDown { pt_phys: (120, 80) },
        false
    ));
    assert!(!should_prune_before_bus_event(
        &BusEvent::WinMoveSizeStart(0x1234),
        false
    ));
    assert!(should_prune_before_bus_event(
        &BusEvent::WinShow(0x1234),
        false
    ));
}

#[test]
fn post_drag_wgc_skips_recapture_on_pure_move_and_debounces_1200ms_on_resize() {
    use super::drag_freeze::{STAGE_RESIZE_WGC_DEBOUNCE_MS, classify_post_drag_wgc_plan};

    const { assert!(STAGE_RESIZE_WGC_DEBOUNCE_MS >= 1200); }
    assert_eq!(classify_post_drag_wgc_plan((1000, 700), (1000, 700)), None);
    assert_eq!(
        classify_post_drag_wgc_plan((1000, 700), (1180, 700)),
        Some(std::time::Duration::from_millis(STAGE_RESIZE_WGC_DEBOUNCE_MS))
    );
    assert_eq!(
        classify_post_drag_wgc_plan((1000, 700), (1000, 820)),
        Some(std::time::Duration::from_millis(STAGE_RESIZE_WGC_DEBOUNCE_MS))
    );
}

#[test]
fn stage_winevent_pump_suppresses_bus_forwarding_when_stage_disabled() {
    assert!(!super::winevent_pump::should_forward_stage_winevent(false));
    assert!(super::winevent_pump::should_forward_stage_winevent(true));
}

#[test]
fn filter_excludes_screen_recorder_masks_and_transparent_appwindows_while_preserving_stage_cloaked() {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_TOPMOST, WS_POPUP};

    // 1. Click-through recording border with WS_EX_APPWINDOW must be excluded unless Stage-cloaked.
    let mut transparent_app = base_filter_input();
    transparent_app.style = WS_POPUP.0;
    transparent_app.ex_style = WS_EX_TRANSPARENT.0 | WS_EX_APPWINDOW.0 | (WS_EX_LAYERED_BIT as u32);
    assert_eq!(
        classify_window_eligibility(&transparent_app),
        WindowEligibility::Excluded("click_through_transparent")
    );
    transparent_app.is_stage_cloaked = true;
    assert_eq!(
        classify_window_eligibility(&transparent_app),
        WindowEligibility::ManagedTopLevel
    );

    // 2. Third-party topmost borderless layered recorder overlay with WS_EX_APPWINDOW is excluded.
    let mut layered_topmost = base_filter_input();
    layered_topmost.style = WS_POPUP.0;
    layered_topmost.ex_style = WS_EX_TOPMOST.0 | WS_EX_APPWINDOW.0 | (WS_EX_LAYERED_BIT as u32);
    layered_topmost.class_name = "Qt650QWindowIcon".into();
    layered_topmost.process_name_lower = "mystudiorecorder".into();
    assert_eq!(
        classify_window_eligibility(&layered_topmost),
        WindowEligibility::Excluded("topmost_transient")
    );

    // 3. Known screen recorders are unconditionally excluded even with standard window flags.
    for proc_name in ["evcapture", "apowerrec", "xunjieluping"] {
        let mut rec = base_filter_input();
        rec.process_name_lower = proc_name.into();
        assert_eq!(
            classify_window_eligibility(&rec),
            WindowEligibility::Excluded("protected_overlay_utility")
        );
    }
}
