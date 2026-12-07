use super::*;

#[test]
fn nim_delete_tombstone_evicts_cached_nis_and_resurrects_on_nim_add() {
    let dummy_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("create message-only test window");
    let hwnd: isize = dummy_hwnd.0 as isize;
    let uid: u32 = 3;
    let id = make_tray_id(hwnd, uid, None);
    let initial_entry = TrayIconEntry {
        id: id.clone(),
        hwnd,
        uid,
        callback_message: CHROMIUM_TRAY_CALLBACK_MSG,
        version: 0,
        exe_name: r"C:\Apps\SodaMusic.exe".into(),
        tooltip: "汽水音乐".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    let mut state = TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: vec![NisItemMeta {
            entry: initial_entry.clone(),
            is_promoted: true,
            explicit_reg_promoted: Some(true),
            ui_order: None,
            rect_verified: true,
            uia_verified: false,
            helper_verified: true,
            dedicated_tray_verified: false,
            has_icon_snapshot: false,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
        }],
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override: Arc::new(Mutex::new(None)),
        pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(vec![initial_entry])),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    };

    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let after_del = state
        .upsert_from_proxy(&del_ev, None, r"C:\Apps\SodaMusic.exe".into(), true)
        .expect("NIM_DELETE on cached NIS item must emit updated snapshot");
    assert!(
        after_del.is_empty(),
        "NIM_DELETE must purge cached_nis_items and not resurrect deleted icon"
    );
    assert!(
        state.is_entry_tombstoned(&TrayIconEntry {
            id: id.clone(),
            hwnd,
            uid,
            callback_message: 0,
            version: 0,
            exe_name: r"C:\Apps\SodaMusic.exe".into(),
            tooltip: String::new(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        }),
        "deleted icon identity must remain tombstoned until re-added"
    );

    // Trailing `NIM_MODIFY` during shutdown after `NIM_DELETE` must NEVER resurrect the icon!
    let stray_mod_ev = ParsedShellTrayEvent {
        dw_message: NIM_MODIFY.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: NIF_TIP_FLAG,
        callback_message: 0,
        hicon: 0,
        tooltip: Some("汽水音乐 - 正在退出".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    assert!(
        state
            .upsert_from_proxy(&stray_mod_ev, None, r"C:\Apps\SodaMusic.exe".into(), false)
            .is_none(),
        "trailing NIM_MODIFY after NIM_DELETE must not resurrect tombstoned icon"
    );
    assert!(state.shared_snapshot.read().unwrap().is_empty());

    let add_ev = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd,
        uid,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: CHROMIUM_TRAY_CALLBACK_MSG,
        hicon: 0,
        tooltip: Some("汽水音乐".into()),
        dw_state: Some(0),
        dw_state_mask: Some(NIS_HIDDEN_FLAG),
        version: Some(NOTIFYICON_VERSION_4),
        guid: None,
    };
    let after_add = state
        .upsert_from_proxy(&add_ev, None, r"C:\Apps\SodaMusic.exe".into(), true)
        .expect("NIM_ADD must clear deletion tombstone and publish icon");
    assert_eq!(after_add.len(), 1);
    assert_eq!(after_add[0].callback_message, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(after_add[0].version, NOTIFYICON_VERSION_4);

    unsafe {
        let _ = DestroyWindow(dummy_hwnd);
    }
}

/// Pure `NIM_DELETE` eviction matrix: a transient delete of one icon never wipes a sibling
/// of the same executable, regardless of whether Explorer's tray is rendering.
#[test]
fn nis_delete_eviction_matrix_preserves_siblings_and_prunes_single_icon_apps() {
    let base = NisDeleteEvictionInput {
        row_hwnd: 0x1001,
        row_uid: 1,
        row_has_guid: true,
        row_guid_matches_deleted: false,
        row_same_exe: true,
        del_hwnd: 0x1001,
        del_uid: 99,
        del_has_guid: false,
        has_sibling_icon: true,
        explorer_rendering: true,
        row_registered_in_explorer: false,
    };
    // Sibling uid=1 of the deleted uid=99: kept even though Explorer renders and the fake
    // hwnd is not registered (this is exactly the regression scenario).
    assert!(!nis_delete_evicts_row(&base));
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        explorer_rendering: false,
        ..base
    }));
    // Exact identity is always evicted: hwnd + uid.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_uid: 99,
        ..base
    }));
    // Exact identity via GUID.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_guid_matches_deleted: true,
        del_has_guid: true,
        ..base
    }));
    // Unbound `uid == 0` placeholder row for the same hwnd is evicted (no GUID on the row).
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_uid: 0,
        row_has_guid: false,
        ..base
    }));
    // Single-icon app (no sibling anywhere): while Explorer renders and no longer reports the
    // icon, the stale same-exe row is evicted.
    let single = NisDeleteEvictionInput {
        has_sibling_icon: false,
        ..base
    };
    assert!(nis_delete_evicts_row(&single));
    // ...but never while Explorer's tray is hidden (every probe answers "missing" then).
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        explorer_rendering: false,
        ..single
    }));
    // ...and never while Explorer still reports the icon as registered.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_registered_in_explorer: true,
        ..single
    }));
    // Unbound (hwnd == 0) row of a single-icon app is evicted on a delete by hwnd as well.
    assert!(nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_hwnd: 0,
        row_has_guid: false,
        ..single
    }));
    // A sibling keeps that unbound row alive.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_hwnd: 0,
        row_has_guid: false,
        ..base
    }));
    // Different executable: never touched.
    assert!(!nis_delete_evicts_row(&NisDeleteEvictionInput {
        row_same_exe: false,
        ..single
    }));
}

#[test]
fn proxy_nim_delete_of_transient_uid_preserves_sibling_nis_icon_of_same_exe() {
    let main_nis = NisItemMeta {
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: None,
        rect_verified: true,
        uia_verified: true,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "guid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
            hwnd: 0x1001,
            uid: 1,
            callback_message: 0x8001,
            version: NOTIFYICON_VERSION_4,
            exe_name: r"C:\Apps\MultiTray\MultiTray.exe".into(),
            tooltip: "MultiTray Main".into(),
            icon: None,
            guid: Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into()),
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
    };
    let mut state = TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: vec![main_nis],
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override: Arc::new(Mutex::new(None)),
        pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(Vec::new())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    };

    // Deleting a transient secondary notification icon (`hwnd = 0x1001, uid = 99`) when
    // `proxy_items` has no sibling record MUST NOT wipe out `uid = 1` in `cached_nis_items`.
    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 0,
        hwnd: 0x1001,
        uid: 99,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(
        &del_ev,
        None,
        r"C:\Apps\MultiTray\MultiTray.exe".into(),
        true,
    );
    assert_eq!(
        state.cached_nis_items.len(),
        1,
        "NIM_DELETE of transient uid=99 must preserve main uid=1 NIS icon of the same exe"
    );
    assert_eq!(state.cached_nis_items[0].entry.uid, 1);
}

#[test]
fn proxy_nim_delete_with_hwnd_evicts_unbound_and_zero_uid_cached_nis_items() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let exe = r"C:\Apps\Everything\Everything.exe";
    let unbound_nis = NisItemMeta {
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "nis:everything-unbound".into(),
            hwnd: 0,
            uid: 0,
            callback_message: 0,
            version: 0,
            exe_name: exe.into(),
            tooltip: "Everything".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
    };
    let zero_uid_nis = NisItemMeta {
        is_promoted: false,
        explicit_reg_promoted: Some(false),
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "nis:everything-zero-uid".into(),
            hwnd: 0x4444,
            uid: 0,
            callback_message: WM_USER + 1,
            version: 0,
            exe_name: exe.into(),
            tooltip: "Everything".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: false,
            ..Default::default()
        },
    };

    let mut state = TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: vec![unbound_nis, zero_uid_nis],
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override: Arc::new(Mutex::new(None)),
        pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
        nis_initialized: true,
        nis_explorer_reachable: true,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(Vec::new())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    };

    // Even if `resolve_exe_path_for_hwnd` returned empty (process exiting / elevated) and
    // `ev.uid` differs from `0`, `NIM_DELETE` recovers `effective_exe` from `cached_nis_items`
    // and evicts both the matching `uid == 0` entry and the unbound `hwnd == 0` entry.
    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 976,
        hwnd: 0x4444,
        uid: 100,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(&del_ev, None, String::new(), true);
    assert!(
        state.cached_nis_items.is_empty(),
        "NIM_DELETE must evict both unbound (hwnd=0) and zero-uid NIS entries of the same exe"
    );
    let norm_exe = normalize_path_key(Path::new(exe));
    assert!(
        state
            .deleted_identities
            .contains(&format!("exe:{norm_exe}")),
        "evicted unbound NIS entry must tombstone exe key until NIM_ADD"
    );

    // Fresh NIM_ADD from the same exe must clear the `exe:` tombstone.
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let live_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("EverythingReadd"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let add_ev = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: live_hwnd.0 as isize,
        uid: 100,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("Everything".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let after_add = state
        .upsert_from_proxy(&add_ev, None, exe.into(), true)
        .expect("NIM_ADD must commit recreated icon");
    assert_eq!(after_add.len(), 1);
    assert!(
        !state
            .deleted_identities
            .contains(&format!("exe:{norm_exe}")),
        "NIM_ADD must clear exe tombstone"
    );
    unsafe {
        let _ = DestroyWindow(live_hwnd);
    }
}

#[test]
fn wallpaper64_nim_delete_then_nim_add_preserves_ui_order_list_index() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let wp_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("create wallpaper64 test hwnd");

    let wp_exe = r"E:\Steam\steamapps\common\wallpaper_engine\bin\wallpaper64.exe";
    let radeon_exe = r"C:\Program Files\AMD\CNext\CNext\RadeonSoftware.exe";
    let raw_entries = vec![
        RawNotifyIconRegEntry {
            reg_key: "10024".into(),
            reg_order: 10024,
            ui_order: Some(24),
            resolved_exe: PathBuf::from(wp_exe),
            uid: Some(1000),
            icon_guid: None,
            parsed_guid: None,
            initial_tooltip: "Wallpaper Engine".into(),
            explicit_is_promoted: Some(false),
            icon_snapshot: Vec::new(),
        },
        RawNotifyIconRegEntry {
            reg_key: "10043".into(),
            reg_order: 10043,
            ui_order: Some(43),
            resolved_exe: PathBuf::from(radeon_exe),
            uid: Some(1),
            icon_guid: Some("80ad1ac6-0000-0000-0000-000000000001".into()),
            parsed_guid: None,
            initial_tooltip: "AMD Software".into(),
            explicit_is_promoted: Some(false),
            icon_snapshot: Vec::new(),
        },
    ];
    let (order_map, promo_map) = build_nis_identity_order_and_promoted_maps(&raw_entries);

    let mut state = empty_tray_state_for_test();
    state.cached_ui_order_by_identity = order_map;
    state.cached_promoted_by_identity = promo_map;
    state.cached_nis_items = vec![
        NisItemMeta {
            is_promoted: false,
            explicit_reg_promoted: Some(false),
            ui_order: Some(24),
            rect_verified: false,
            uia_verified: false,
            helper_verified: true,
            dedicated_tray_verified: false,
            has_icon_snapshot: true,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: "nis:10024".into(),
                hwnd: wp_hwnd.0 as isize,
                uid: 1000,
                callback_message: WM_USER + 1,
                version: 0,
                exe_name: wp_exe.into(),
                tooltip: "Wallpaper Engine".into(),
                icon: None,
                guid: None,
                is_visible: true,
                is_promoted: false,
                ..Default::default()
            },
        },
        NisItemMeta {
            is_promoted: false,
            explicit_reg_promoted: Some(false),
            ui_order: Some(43),
            rect_verified: true,
            uia_verified: false,
            helper_verified: false,
            dedicated_tray_verified: false,
            has_icon_snapshot: true,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: "guid:80ad1ac6-0000-0000-0000-000000000001".into(),
                hwnd: 0,
                uid: 1,
                callback_message: 0,
                version: 0,
                exe_name: radeon_exe.into(),
                tooltip: "AMD Software".into(),
                icon: None,
                guid: Some("80ad1ac6-0000-0000-0000-000000000001".into()),
                is_visible: true,
                is_promoted: false,
                ..Default::default()
            },
        },
    ];

    // Wallpaper Engine handles `TaskbarCreated` with `NIM_DELETE` followed by `NIM_ADD`:
    let del_ev = ParsedShellTrayEvent {
        dw_message: NIM_DELETE.0,
        cb_size: 976,
        hwnd: wp_hwnd.0 as isize,
        uid: 1000,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(&del_ev, None, wp_exe.into(), true);

    let add_ev = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: wp_hwnd.0 as isize,
        uid: 1000,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("Wallpaper Engine".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let committed = state
        .upsert_from_proxy(&add_ev, None, wp_exe.into(), true)
        .expect("NIM_ADD must commit recreated wallpaper64 icon");
    let pos_wp = committed
        .iter()
        .position(|e| e.exe_name.eq_ignore_ascii_case(wp_exe))
        .expect("wallpaper64 present");
    let pos_radeon = committed
        .iter()
        .position(|e| e.exe_name.eq_ignore_ascii_case(radeon_exe))
        .expect("RadeonSoftware present");
    assert!(
        pos_wp < pos_radeon,
        "wallpaper64 (UIOrder=24) must remain before RadeonSoftware (UIOrder=43) after NIM_DELETE+NIM_ADD; got order {:?}",
        committed.iter().map(|e| &e.tooltip).collect::<Vec<_>>()
    );

    unsafe {
        let _ = DestroyWindow(wp_hwnd);
    }
}

/// Seed hand-off: a `ToolbarWindow32` seed row of pid P must vanish the moment the SAME
/// process re-registers through `NIM_ADD` with a new `(hwnd, uid)` (TaskbarCreated
/// re-creation), so the tray never shows two icons for one application.
#[test]
fn seed_handoff_retires_explorer_seed_rows_superseded_by_live_nim_add() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let live_a = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("seed"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    }
    .unwrap();
    let live_b = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("live"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    }
    .unwrap();
    let exe = r"C:\Program Files\Tencent\Weixin\Weixin.exe";
    let mut state = empty_tray_state_for_test();
    let seed = TrayIconEntry {
        id: "hwnd:0x1:uid:1".into(),
        hwnd: live_a.0 as isize,
        uid: 1,
        callback_message: 0x401,
        version: 0,
        exe_name: exe.into(),
        tooltip: "WeChat (seed)".into(),
        is_visible: true,
        ..Default::default()
    };
    let seed_key = seed.id.clone();
    state.com_items.insert(seed_key.clone(), seed);
    state.com_order.push(seed_key.clone());
    let seed_commit = state.rebuild_and_commit(false, false, false).expect("seed commit");
    assert_eq!(seed_commit.iter().filter(|e| e.exe_name == exe).count(), 1);

    // Same process (this test owns both windows), brand-new tray identity.
    let add = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 956,
        hwnd: live_b.0 as isize,
        uid: 9,
        flags: NIF_MESSAGE_FLAG | NIF_ICON_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 0x77,
        hicon: 0,
        tooltip: Some("WeChat".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let icon = IconRgba {
        width: 2,
        height: 2,
        pixels: vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255],
    };
    let committed = state
        .upsert_from_proxy(&add, Some(TrayIconFrame::Visible(icon)), exe.into(), true)
        .expect("live NIM_ADD commits");
    assert!(
        !state.com_items.contains_key(&seed_key),
        "the Explorer seed row of the same pid must be retired"
    );
    assert!(
        !state.com_order.contains(&seed_key),
        "retired seed row must leave the commit order too"
    );
    assert_eq!(
        committed.iter().filter(|e| e.exe_name == exe).count(),
        1,
        "exactly one visible icon for the application"
    );
    let live = committed.iter().find(|e| e.exe_name == exe).unwrap();
    assert_eq!((live.hwnd, live.uid), (live_b.0 as isize, 9));
    assert_eq!(live.callback_message, WM_USER + 0x77);
    unsafe {
        let _ = DestroyWindow(live_a);
        let _ = DestroyWindow(live_b);
    }
}

#[test]
fn tray_state_evict_exited_pids_clears_ghost_icons_without_nis_rescan() {
    let mut state = empty_tray_state_for_test();
    let nis_id = "nis:ghost_app_row".to_string();
    let entry = TrayIconEntry {
        id: nis_id.clone(),
        hwnd: 0,
        uid: 1,
        exe_name: r"C:\Apps\GhostApp.exe".into(),
        tooltip: "GhostApp".into(),
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };
    state.cached_nis_items.push(NisItemMeta {
        entry,
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: Some(0),
        rect_verified: false,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: true,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: true,
    });
    state.nis_pids_by_id.insert(nis_id.clone(), vec![4242, 4243]);
    state.last_live_nis_pids.extend([4242, 4243]);

    let initial = state
        .rebuild_and_commit(false, false, false)
        .expect("seed commit");
    assert_eq!(initial.len(), 1);
    let monitored = state.collect_monitored_pids();
    assert!(monitored.contains(&4242) && monitored.contains(&4243));

    // Exiting only one of two sibling PIDs keeps the icon alive while removing that PID.
    assert!(state.evict_exited_pids(&[4242]).is_none());
    assert_eq!(state.cached_nis_items.len(), 1);
    assert_eq!(state.nis_pids_by_id.get(&nis_id), Some(&vec![4243]));

    // Exiting the final PID immediately evicts the ghost icon in memory without NIS/UIA rescan.
    let updated = state
        .evict_exited_pids(&[4243])
        .expect("final pid exit must immediately emit updated snapshot");
    assert!(updated.is_empty());
    assert!(state.cached_nis_items.is_empty());
    assert!(!state.nis_pids_by_id.contains_key(&nis_id));
}
