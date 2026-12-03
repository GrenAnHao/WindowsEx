
#[test]
fn explorer_rect_probe_classifies_primary_vs_overflow_and_dedups_chevron_coords() {
    let primary_tray = Some(RECT {
        left: 0,
        top: 1368,
        right: 2560,
        bottom: 1440,
    });
    let visible_overflow = Some(RECT {
        left: 2100,
        top: 1200,
        right: 2360,
        bottom: 1350,
    });
    let pack_xy = |x: i16, y: i16| -> usize {
        ((y as u16 as usize) << 16) | (x as u16 as usize)
    };

    let pinned_a = classify_explorer_rect_probe(
        ExplorerRectSizeProbe::VisibleSize { width: 32, height: 48 },
        true,
        pack_xy(2220, 1380),
        primary_tray,
        visible_overflow,
    );
    assert_eq!(
        pinned_a,
        ExplorerRectProbeResult::VisibleOnPrimaryTaskbar {
            x: 2220,
            y: 1380,
            width: 32,
            height: 48,
        }
    );

    let in_open_overflow = classify_explorer_rect_probe(
        ExplorerRectSizeProbe::VisibleSize { width: 32, height: 32 },
        true,
        pack_xy(2150, 1240),
        primary_tray,
        visible_overflow,
    );
    assert_eq!(in_open_overflow, ExplorerRectProbeResult::RegisteredInOverflow);

    let collapsed = classify_explorer_rect_probe(
        ExplorerRectSizeProbe::CollapsedInOverflow,
        false,
        0,
        primary_tray,
        None,
    );
    assert_eq!(collapsed, ExplorerRectProbeResult::RegisteredInOverflow);

    let bad_pos = classify_explorer_rect_probe(
        ExplorerRectSizeProbe::VisibleSize { width: 32, height: 32 },
        false,
        0,
        primary_tray,
        None,
    );
    assert_eq!(bad_pos, ExplorerRectProbeResult::NotRegistered);

    // Two icons reporting the exact same chevron `(2180, 1380)` must both downgrade to
    // `RegisteredInOverflow`, while the unique pinned icon `(2220, 1380)` stays promoted.
    let mut probes = vec![
        pinned_a,
        ExplorerRectProbeResult::VisibleOnPrimaryTaskbar {
            x: 2180,
            y: 1380,
            width: 32,
            height: 48,
        },
        ExplorerRectProbeResult::VisibleOnPrimaryTaskbar {
            x: 2180,
            y: 1380,
            width: 32,
            height: 48,
        },
    ];
    deduplicate_shared_chevron_rect_coords(&mut probes);
    assert!(probes[0].is_visible_on_primary_taskbar());
    assert_eq!(probes[1], ExplorerRectProbeResult::RegisteredInOverflow);
    assert_eq!(probes[2], ExplorerRectProbeResult::RegisteredInOverflow);
}

#[test]
fn resolve_effective_nis_promoted_honors_live_primary_sibling_and_global_flags() {
    assert!(resolve_effective_nis_promoted(Some(true), false, false, false, false));
    assert!(!resolve_effective_nis_promoted(Some(false), false, false, false, false));
    // Absent `IsPromoted` on winning subkey inherits sibling subkey's `IsPromoted == 1`
    // or live Explorer primary-taskbar proof (`Shell_TrayWnd` UIA / rect).
    assert!(resolve_effective_nis_promoted(None, true, false, false, false));
    assert!(resolve_effective_nis_promoted(None, false, true, false, false));
    assert!(resolve_effective_nis_promoted(None, false, false, true, false));
    assert!(!resolve_effective_nis_promoted(None, false, false, false, false));
    // Explicit `IsPromoted == 0` MUST NOT bounce back due to a stale sibling key or stale
    // hidden-`Shell_TrayWnd` UIA/rect coordinates after the user unpins an icon!
    assert!(!resolve_effective_nis_promoted(Some(false), true, false, false, false));
    assert!(!resolve_effective_nis_promoted(Some(false), false, true, false, false));
    assert!(!resolve_effective_nis_promoted(Some(false), false, false, true, false));
    // Global Windows "show all tray icons" setting promotes everything.
    assert!(resolve_effective_nis_promoted(Some(false), false, false, false, true));
}

#[test]
fn proxy_and_com_live_promotion_enrichment_and_ui_order_sorting() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let h_a = unsafe {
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
    .expect("create message-only test window A");
    let h_b = unsafe {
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
    .expect("create message-only test window B");

    let mut state = empty_tray_state_for_test();
    state.cached_uia_hints = vec![
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:0".into(),
            name_lower: "微信".into(),
            in_primary_tray: true,
        },
        ExplorerUiaTrayHint {
            auto_id_lower: "notifyitem:1".into(),
            name_lower: "clash verge".into(),
            in_primary_tray: false,
        },
    ];
    state.cached_nis_items = vec![
        NisItemMeta {
            is_promoted: true,
            explicit_reg_promoted: Some(true),
            ui_order: Some(2),
            rect_verified: true,
            uia_verified: false,
            helper_verified: false,
            dedicated_tray_verified: false,
            has_icon_snapshot: false,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: "nis:second".into(),
                hwnd: 0,
                uid: 0,
                callback_message: 0,
                version: 0,
                exe_name: r"C:\Apps\Second\Second.exe".into(),
                tooltip: "Second".into(),
                icon: None,
                guid: None,
                is_visible: true,
                is_promoted: true,
                ..Default::default()
            },
        },
        NisItemMeta {
            is_promoted: true,
            explicit_reg_promoted: Some(true),
            ui_order: Some(0),
            rect_verified: true,
            uia_verified: false,
            helper_verified: false,
            dedicated_tray_verified: false,
            has_icon_snapshot: false,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: "nis:first".into(),
                hwnd: 0,
                uid: 0,
                callback_message: 0,
                version: 0,
                exe_name: r"C:\Apps\First\First.exe".into(),
                tooltip: "First".into(),
                icon: None,
                guid: None,
                is_visible: true,
                is_promoted: true,
                ..Default::default()
            },
        },
    ];

    // 1. Proxy NIM_ADD with live tooltip "微信" matches PrimaryTaskbar UIA hint -> promoted!
    let add_wechat = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: h_a.0 as isize,
        uid: 1,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("微信".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(&add_wechat, None, r"E:\Tencent\Weixin\Weixin.exe".into(), true);

    // 2. Proxy NIM_ADD with live tooltip "Clash Verge" matches OverflowOnly hint -> NOT promoted!
    let add_clash = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: h_b.0 as isize,
        uid: 2,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("Clash Verge".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let committed = state
        .upsert_from_proxy(&add_clash, None, r"C:\Apps\Clash\clash-verge.exe".into(), true)
        .expect("upsert_from_proxy must emit snapshot");

    let wechat = committed
        .iter()
        .find(|e| e.hwnd == h_a.0 as isize)
        .expect("WeChat present");
    let clash = committed
        .iter()
        .find(|e| e.hwnd == h_b.0 as isize)
        .expect("Clash present");
    assert!(wechat.is_promoted, "PrimaryTaskbar UIA hint must promote WeChat");
    assert!(!clash.is_promoted, "OverflowOnly UIA hint must NOT promote Clash");

    // Promoted icons must be sorted by `UIOrderList` ascending (`nis:first` order 0 before `nis:second` order 2).
    let promoted_ids: Vec<&str> = committed
        .iter()
        .filter(|e| e.is_promoted)
        .map(|e| e.id.as_str())
        .collect();
    let pos_first = promoted_ids.iter().position(|id| *id == "nis:first").unwrap();
    let pos_second = promoted_ids.iter().position(|id| *id == "nis:second").unwrap();
    assert!(
        pos_first < pos_second,
        "promoted icons must preserve Windows 11 UIOrderList order: {promoted_ids:?}"
    );

    // 3. `upsert_from_notify` with `dw_preference == 2` must promote even when already present!
    let mut tip_utf16: Vec<u16> = "Clash Verge\0".encode_utf16().collect();
    let mut exe_utf16: Vec<u16> = r"C:\Apps\Clash\clash-verge.exe\0".encode_utf16().collect();
    let notify_item_initial = NotifyItem {
        psz_exe_name: exe_utf16.as_mut_ptr(),
        psz_tip: tip_utf16.as_mut_ptr(),
        h_icon: HICON::default(),
        h_wnd: h_b,
        dw_preference: 0,
        u_id: 2,
        guid_item: GUID::zeroed(),
    };
    let _ = state.upsert_from_notify(NIM_ADD.0, &notify_item_initial);
    let notify_item_promoted = NotifyItem {
        dw_preference: 2,
        ..notify_item_initial
    };
    let after_com = state
        .upsert_from_notify(NIM_MODIFY.0, &notify_item_promoted)
        .expect("dw_preference=2 update on existing COM item must promote and emit");
    let clash_after = after_com
        .iter()
        .find(|e| e.hwnd == h_b.0 as isize)
        .expect("Clash after COM update");
    assert!(
        clash_after.is_promoted,
        "ITrayNotify dw_preference == 2 must promote existing tray icon"
    );

    unsafe {
        let _ = DestroyWindow(h_a);
        let _ = DestroyWindow(h_b);
    }
}

#[test]
fn local_layout_override_updates_tracker_state_and_prevents_nim_modify_revert() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let h_wx = unsafe {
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
    .expect("create WeChat dummy hwnd");
    let h_jb = unsafe {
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
    .expect("create JetBrains dummy hwnd");

    let mut state = empty_tray_state_for_test();
    let add_wx = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: h_wx.0 as isize,
        uid: 0,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("微信".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let add_jb = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: h_jb.0 as isize,
        uid: 0,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("JetBrains Toolbox".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: None,
    };
    let _ = state.upsert_from_proxy(&add_wx, None, r"E:\Tencent\Weixin\Weixin.exe".into(), true);
    let initial = state
        .upsert_from_proxy(
            &add_jb,
            None,
            r"C:\Apps\JetBrains\jetbrains-toolbox.exe".into(),
            true,
        )
        .expect("initial snapshot");

    // User drags JetBrains Toolbox to Pinned (index 1) and keeps WeChat in Collapsible (index 0).
    let mut wx_entry = initial
        .iter()
        .find(|e| e.hwnd == h_wx.0 as isize)
        .unwrap()
        .clone();
    let mut jb_entry = initial
        .iter()
        .find(|e| e.hwnd == h_jb.0 as isize)
        .unwrap()
        .clone();
    wx_entry.is_promoted = false;
    jb_entry.is_promoted = true;
    *state
        .pending_local_override
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(vec![
        LocalTrayLayoutEntry {
            entry: wx_entry,
            ui_order: 0,
        },
        LocalTrayLayoutEntry {
            entry: jb_entry,
            ui_order: 1,
        },
    ]);

    // Even if JetBrains immediately sends a `NIM_MODIFY` before the async registry write
    // completes, `rebuild_and_commit` drains `pending_local_override` and keeps it Pinned!
    let mod_jb = ParsedShellTrayEvent {
        dw_message: NIM_MODIFY.0,
        tooltip: Some("JetBrains Toolbox (1 update)".into()),
        ..add_jb
    };
    let after_mod = state
        .upsert_from_proxy(
            &mod_jb,
            None,
            r"C:\Apps\JetBrains\jetbrains-toolbox.exe".into(),
            true,
        )
        .expect("NIM_MODIFY after local drag must commit");
    let jb_after = after_mod
        .iter()
        .find(|e| e.hwnd == h_jb.0 as isize)
        .expect("JetBrains present");
    let wx_after = after_mod
        .iter()
        .find(|e| e.hwnd == h_wx.0 as isize)
        .expect("WeChat present");
    assert!(
        jb_after.is_promoted,
        "pending local drag override must keep JetBrains Pinned across immediate NIM_MODIFY"
    );
    assert!(
        !wx_after.is_promoted,
        "WeChat must stay Collapsible after local override"
    );

    unsafe {
        let _ = DestroyWindow(h_wx);
        let _ = DestroyWindow(h_jb);
    }
}

#[test]
fn explorer_rect_probe_uses_wparam_hwnd_and_falls_back_uid_candidates() {
    let hwnd: isize = 0x0012_3456;
    let (wp, buf) = build_explorer_rect_probe_payload(hwnd, 421, GUID::zeroed(), 2);
    assert_eq!(
        wp,
        WPARAM(hwnd as usize),
        "Win11 25H2 shell32!Shell_NotifyIconGetRect passes WPARAM(hwnd), not WPARAM(0)"
    );
    assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), SHELL_TRAY_DATA_SIGNATURE);
    assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 2);
    assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()), 32);
    assert_eq!(u32::from_le_bytes(buf[16..20].try_into().unwrap()), 0x0012_3456);
    assert_eq!(u32::from_le_bytes(buf[20..24].try_into().unwrap()), 421);

    let guid = parse_guid_str(EXPLORER_BLUETOOTH_TRAY_GUID).expect("BT guid");
    let (wp_guid, _) = build_explorer_rect_probe_payload(0, 0, guid, 2);
    assert_eq!(wp_guid, WPARAM(0));

    let (c1, n1) = rect_probe_uid_candidates(Some(421));
    assert_eq!(&c1[..n1], &[421, 0, 1, 2, 3]);
    let (c2, n2) = rect_probe_uid_candidates(Some(2));
    assert_eq!(&c2[..n2], &[2, 0, 1, 3]);
    let (c3, n3) = rect_probe_uid_candidates(Some(0));
    assert_eq!(&c3[..n3], &[0, 1, 2, 3, 100, 101]);
    let (c4, n4) = rect_probe_uid_candidates(None);
    assert_eq!(&c4[..n4], &[0, 1, 2, 3, 100, 101]);
}

#[test]
fn popblock_dedicated_tray_and_arp_ghost_classification() {
    let pb1 = classify_tray_helper_window_meta("HRPOPBLOCK", false, false, 0, 0)
        .expect("HRPOPBLOCK must be classified");
    let pb2 = classify_tray_helper_window_meta("HRPOPBLOCKWND", false, false, 0, 0)
        .expect("HRPOPBLOCKWND must be classified");
    let expected_pb_msg = huorong_popblock_tray_callback_msg();
    assert_eq!(pb1.1, expected_pb_msg);
    assert_eq!(pb2.1, expected_pb_msg);
    assert!(pb1.3 && pb2.3, "PopBlock helper classes must be authoritative");

    // ARPProtection's window class is NOT an authoritative tray helper class.
    let arp_win = classify_tray_helper_window_meta("ARPProtection", false, false, 0, 0)
        .expect("0x0 fallback only");
    assert!(!arp_win.3, "ARPProtection must never be marked authoritative");

    // Dedicated tray executables vs non-tray background helpers.
    assert!(is_dedicated_tray_exe("lghub_system_tray.exe"));
    assert!(is_dedicated_tray_exe("ravcpl64.exe"));
    assert!(is_dedicated_tray_exe("vmware-tray.exe"));
    assert!(is_dedicated_tray_exe("hipstray.exe"));
    assert!(!is_dedicated_tray_exe("arpprotection.exe"));
    assert!(!is_dedicated_tray_exe("officeclicktorun.exe"));
    assert!(!is_dedicated_tray_exe("explorer.exe"));

    // Non-0x0 hidden MFC / WinUI window fallback for dedicated tray exes (skips plumbing).
    let mut win_map: HashMap<u32, Vec<CandidateWindow>> = HashMap::new();
    win_map.insert(
        777,
        vec![
            CandidateWindow {
                hwnd: 0x10,
                class_name: "Default IME".into(),
                is_message_only: false,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: false,
                ex_style: 0,
                width: 0,
                height: 0,
            },
            CandidateWindow {
                hwnd: 0x20,
                class_name: "AfxFrameOrView140su".into(),
                is_message_only: false,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: true,
                ex_style: 0,
                width: 640,
                height: 480,
            },
        ],
    );
    let fallback = select_dedicated_tray_fallback_owner(
        &[777],
        128,
        ExplorerRectProbeResult::NotRegistered,
        &win_map,
    )
    .expect("RAVCpl64 hidden MFC window must resolve as dedicated tray owner");
    assert_eq!(fallback.hwnd, 0x20);
    assert_eq!(fallback.uid, 128);
}

#[test]
fn explorer_allowlist_bluetooth_vs_safely_remove_hardware_and_dedup_key() {
    let bt = format!("{{{}}}", EXPLORER_BLUETOOTH_TRAY_GUID.to_ascii_uppercase());
    let usb = format!("{{{}}}", EXPLORER_SAFELY_REMOVE_HARDWARE_GUID.to_ascii_uppercase());
    let volume = "{7820AE73-23E3-4229-82C1-E41CB67D5B9C}";
    let network = "{7820AE74-23E3-4229-82C1-E41CB67D5B9C}";

    assert!(!is_excluded_tray_exe("explorer.exe", Some(&bt), false, false));
    assert!(!is_excluded_tray_exe("explorer.exe", Some(&usb), false, false));
    assert!(is_excluded_tray_exe("explorer.exe", Some(volume), true, true));
    assert!(is_excluded_tray_exe("explorer.exe", Some(network), true, true));
    assert!(is_excluded_tray_exe("explorer.exe", None, true, true));

    assert!(!is_excluded_proxy_exe(r"C:\Windows\explorer.exe", Some(&bt)));
    assert!(!is_excluded_proxy_exe(r"C:\Windows\explorer.exe", Some(&usb)));
    assert!(is_excluded_proxy_exe(r"C:\Windows\explorer.exe", Some(volume)));
    assert!(is_excluded_proxy_exe(r"C:\Windows\explorer.exe", None));

    // Dedup key prevents Bluetooth & Safely Remove Hardware (both `explorer.exe`) and
    // multi-UID apps from overwriting each other.
    let k_bt = nis_candidate_dedup_key(Some(&bt), r"c:\windows\explorer.exe", "explorer.exe", None);
    let k_usb = nis_candidate_dedup_key(Some(&usb), r"c:\windows\explorer.exe", "explorer.exe", None);
    assert_ne!(k_bt, k_usb);
    assert_eq!(k_bt, format!("guid:{EXPLORER_BLUETOOTH_TRAY_GUID}"));
    assert_eq!(k_usb, format!("guid:{EXPLORER_SAFELY_REMOVE_HARDWARE_GUID}"));

    let k_u1 = nis_candidate_dedup_key(None, r"c:\apps\multi.exe", "multi.exe", Some(1));
    let k_u2 = nis_candidate_dedup_key(None, r"c:\apps\multi.exe", "multi.exe", Some(2));
    let k_none = nis_candidate_dedup_key(None, r"c:\apps\multi.exe", "multi.exe", None);
    assert_eq!(k_u1, r"c:\apps\multi.exe#1");
    assert_eq!(k_u2, r"c:\apps\multi.exe#2");
    assert_eq!(k_none, r"c:\apps\multi.exe");

    // Bluetooth registry default: absent (`None`) or non-zero -> enabled; explicit `0` -> disabled.
    assert!(is_bluetooth_notification_area_enabled_value(None));
    assert!(is_bluetooth_notification_area_enabled_value(Some(1)));
    assert!(!is_bluetooth_notification_area_enabled_value(Some(0)));

    // Default localized tooltips & click fallback targets (never launching explorer.exe!).
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::Bluetooth, true), "蓝牙");
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::Bluetooth, false), "Bluetooth");
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, true), "安全删除硬件");
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, false), "Safely Remove Hardware");
    assert_eq!(
        explorer_allowlisted_fallback_target(ExplorerAllowlistedTrayGuid::Bluetooth),
        ("ms-settings:bluetooth", None)
    );

    // Liveness gating:
    // - Safely Remove Hardware STRICTLY requires rect_verified || uia_verified (zero ghost!).
    let make_explorer_meta = |kind: ExplorerAllowlistedTrayGuid, rect: bool, uia: bool, bt_live: bool| {
        let guid = match kind {
            ExplorerAllowlistedTrayGuid::Bluetooth => EXPLORER_BLUETOOTH_TRAY_GUID,
            ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => EXPLORER_SAFELY_REMOVE_HARDWARE_GUID,
        };
        NisItemMeta {
            is_promoted: false,
            explicit_reg_promoted: None,
            ui_order: Some(46),
            rect_verified: rect,
            uia_verified: uia,
            helper_verified: true, // even if mistakenly set, explorer allowlist ignores generic helper flag
            dedicated_tray_verified: false,
            has_icon_snapshot: true,
            explorer_allowlisted_guid: Some(kind),
            bluetooth_live_verified: bt_live,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: format!("guid:{guid}"),
                hwnd: 0,
                uid: 0,
                callback_message: 0,
                version: 0,
                exe_name: r"C:\Windows\explorer.exe".into(),
                tooltip: default_tooltip_for_explorer_guid(kind, true).into(),
                icon: None,
                guid: Some(guid.into()),
                is_visible: true,
                is_promoted: false,
                ..Default::default()
            },
        }
    };

    let usb_ghost = make_explorer_meta(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, false, false, false);
    let usb_live_rect = make_explorer_meta(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, true, false, false);
    let usb_live_uia = make_explorer_meta(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, false, true, false);
    assert!(!should_include_unmatched_nis_item(true, true, &usb_ghost));
    assert!(!should_include_unmatched_nis_item(false, true, &usb_ghost));
    assert!(should_include_unmatched_nis_item(true, true, &usb_live_rect));
    assert!(should_include_unmatched_nis_item(true, true, &usb_live_uia));

    let bt_disabled = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, false, false, false);
    let bt_hwnd_live = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, false, false, true);
    let bt_rect_live = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, true, false, false);
    assert!(!should_include_unmatched_nis_item(true, true, &bt_disabled));
    assert!(should_include_unmatched_nis_item(true, true, &bt_hwnd_live));
    assert!(should_include_unmatched_nis_item(true, true, &bt_rect_live));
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

#[test]
fn taskbar_created_filter_copydata_timeouts_and_self_write_debounce_rules() {
    // TaskbarCreated filter skips self, explorer, and lively*, allows real tray apps.
    assert!(should_skip_taskbar_created_target(0, 100, 200, ""));
    assert!(should_skip_taskbar_created_target(100, 100, 200, "shell-app.exe"));
    assert!(should_skip_taskbar_created_target(200, 100, 200, "explorer.exe"));
    assert!(should_skip_taskbar_created_target(201, 100, 200, "explorer.exe"));
    assert!(should_skip_taskbar_created_target(300, 100, 200, "lively.exe"));
    assert!(should_skip_taskbar_created_target(301, 100, 200, "livelywpf.exe"));
    assert!(!should_skip_taskbar_created_target(400, 100, 200, "wallpaper64.exe"));
    assert!(!should_skip_taskbar_created_target(401, 100, 200, "sodamusic.exe"));

    // COPYDATA forwarding timeouts.
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_APPBAR), 1000);
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_TRAY_NOTIFY), 200);
    assert_eq!(explorer_copydata_timeout_ms(COPYDATA_TRAY_GET_RECT), 40);

    // Self-write registry debounce window (250 ms).
    assert_eq!(remaining_self_write_debounce_ms(0, 1000, SELF_REGISTRY_WRITE_DEBOUNCE_MS), 0);
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1000, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        250
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1180, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        70
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1250, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        0
    );
    assert_eq!(
        remaining_self_write_debounce_ms(1000, 1500, SELF_REGISTRY_WRITE_DEBOUNCE_MS),
        0
    );
}

#[test]
fn verifier_edge_cases_explorer_uia_stem_bluetooth_dblclk_and_arp_early_gate() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // 1. Allowlisted `explorer.exe` GUIDs must never false-match or false-promote against
    //    an unrelated PrimaryTaskbar UIA element whose name contains `"explorer"` (e.g.
    //    "Process Explorer") in `upsert_from_proxy`, `rebuild_and_commit`, or UIA hints.
    assert_eq!(
        uia_match_exe_stem(Some(EXPLORER_BLUETOOTH_TRAY_GUID), r"C:\Windows\explorer.exe"),
        ""
    );
    assert_eq!(
        uia_match_exe_stem(
            Some(EXPLORER_SAFELY_REMOVE_HARDWARE_GUID),
            r"C:\Windows\explorer.exe"
        ),
        ""
    );
    assert_eq!(
        uia_match_exe_stem(None, r"C:\Apps\Clash Verge\clash-verge.exe"),
        "clash-verge"
    );

    let proc_exp_hints = vec![ExplorerUiaTrayHint {
        auto_id_lower: "notifyitem:99".into(),
        name_lower: "process explorer - cpu 4%".into(),
        in_primary_tray: true,
    }];
    assert_eq!(
        match_explorer_uia_hint_status(
            Some(EXPLORER_BLUETOOTH_TRAY_GUID),
            "蓝牙",
            "explorer",
            &proc_exp_hints
        ),
        ExplorerUiaMatch::None
    );

    let bt_hwnd = unsafe {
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
    .expect("create dummy Bluetooth HWND");
    let mut state = empty_tray_state_for_test();
    state.cached_uia_hints = proc_exp_hints;
    let bt_guid_parsed = parse_guid_str(EXPLORER_BLUETOOTH_TRAY_GUID).expect("bt guid");
    let bt_add = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0,
        cb_size: 976,
        hwnd: bt_hwnd.0 as isize,
        uid: 0,
        flags: NIF_MESSAGE_FLAG | NIF_TIP_FLAG | NIF_GUID_FLAG,
        callback_message: WM_USER + 1,
        hicon: 0,
        tooltip: Some("蓝牙".into()),
        dw_state: None,
        dw_state_mask: None,
        version: None,
        guid: Some(bt_guid_parsed),
    };
    let committed = state
        .upsert_from_proxy(&bt_add, None, r"C:\Windows\explorer.exe".into(), true)
        .expect("Bluetooth NIM_ADD should commit");
    let bt_entry = committed
        .iter()
        .find(|e| e.guid.as_deref() == Some(EXPLORER_BLUETOOTH_TRAY_GUID))
        .expect("Bluetooth icon present");
    assert!(
        !bt_entry.is_promoted,
        "Bluetooth must NOT be falsely promoted by an unrelated 'Process Explorer' PrimaryTaskbar UIA hint"
    );
    unsafe {
        let _ = DestroyWindow(bt_hwnd);
    }

    // 2. Bluetooth `LeftClick` and `DoubleClick` fallback predicate when `posted_cleanly`
    //    produced no observable popup/menu reaction.
    assert!(should_fallback_explorer_bluetooth_after_post(
        Some(ExplorerAllowlistedTrayGuid::Bluetooth),
        TrayClickKind::LeftClick,
        false
    ));
    assert!(should_fallback_explorer_bluetooth_after_post(
        Some(ExplorerAllowlistedTrayGuid::Bluetooth),
        TrayClickKind::DoubleClick,
        false
    ));
    assert!(!should_fallback_explorer_bluetooth_after_post(
        Some(ExplorerAllowlistedTrayGuid::Bluetooth),
        TrayClickKind::DoubleClick,
        true
    ));
    assert!(!should_fallback_explorer_bluetooth_after_post(
        Some(ExplorerAllowlistedTrayGuid::Bluetooth),
        TrayClickKind::RightClick,
        false
    ));
    assert!(!should_fallback_explorer_bluetooth_after_post(
        Some(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware),
        TrayClickKind::DoubleClick,
        false
    ));
    assert!(!should_fallback_explorer_bluetooth_after_post(
        None,
        TrayClickKind::DoubleClick,
        false
    ));

    // 3. `ARPProtection.exe` (`HideTray`) must be rejected even if `helper_verified == true`
    //    (e.g. a hidden window matching a generic tray class substring) unless proven live by
    //    Explorer `rect_verified` or `uia_verified`.
    let mut arp_helper_ghost = NisItemMeta {
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: None,
        rect_verified: false,
        uia_verified: false,
        helper_verified: true,
        dedicated_tray_verified: false,
        has_icon_snapshot: true,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
        entry: TrayIconEntry {
            id: "nis:arp-ghost".into(),
            hwnd: 0x5555,
            uid: 0,
            callback_message: WM_USER + 1,
            version: 0,
            exe_name: r"C:\Program Files\Huorong\Sysdiag\bin\ARPProtection.exe".into(),
            tooltip: "火绒安全-ARP防护".into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
    };
    assert!(
        !should_include_unmatched_nis_item(true, true, &arp_helper_ghost),
        "ARPProtection.exe must be rejected even with helper_verified=true when HideTray (!rect && !uia)"
    );
    assert!(
        !should_include_unmatched_nis_item(true, false, &arp_helper_ghost),
        "ARPProtection.exe must stay rejected without rect/UIA proof even if explorer_reachable=false"
    );
    arp_helper_ghost.rect_verified = true;
    assert!(
        should_include_unmatched_nis_item(true, true, &arp_helper_ghost),
        "ARPProtection.exe IS admitted once HideTray is turned off and Explorer rect_verified=true"
    );
}

#[test]
fn diag_dump_live_nis_rows() {
    let explorer_hwnd = find_explorer_primary_tray_hwnd();
    eprintln!("DIAG explorer_hwnd={explorer_hwnd:?} self_session={:?}", current_desktop_session_id());
    let wts = crate::raii::enumerate_wts_processes();
    eprintln!("DIAG wts_count={:?}", wts.as_ref().map(Vec::len));
    let proc_map = snapshot_running_processes();
    eprintln!(
        "DIAG proc_map: by_full_path={} by_file_name={}",
        proc_map.by_full_path.len(),
        proc_map.by_file_name.len()
    );
    let raw_entries = read_all_notify_icon_reg_entries();
    eprintln!("DIAG raw_entries={}", raw_entries.len());
    let mut png_cache = HashMap::new();
    let mut path_cache = HashMap::new();
    let scan = enumerate_notify_icon_settings_cached(&mut png_cache, &mut path_cache, 32);
    eprintln!(
        "DIAG scan.items={} explorer_reachable={} uia_hints={}",
        scan.items.len(),
        scan.explorer_reachable,
        scan.uia_hints.len()
    );
    for raw in &raw_entries {
        let pids = proc_map.find_pids(&raw.resolved_exe);
        if !pids.is_empty() {
            eprintln!(
                "  RAW_LIVE key={} ord={:?} promo={:?} uid={:?} guid={:?} snap={} pids={:?} exe={}",
                raw.reg_key,
                raw.ui_order,
                raw.explicit_is_promoted,
                raw.uid,
                raw.icon_guid,
                raw.icon_snapshot.len(),
                pids,
                raw.resolved_exe.display()
            );
        }
    }
    for m in &scan.items {
        let inc_reach = should_include_unmatched_nis_item(true, true, m);
        let inc_unreach = should_include_unmatched_nis_item(true, false, m);
        eprintln!(
            "  SCAN_ITEM inc_r={} inc_u={} ord={:?} promo={} exp_p={:?} rect={} uia={} helper={} ded={} snap={} bt={} icon={} hwnd=0x{:x} uid={} id={} exe={}",
            inc_reach,
            inc_unreach,
            m.ui_order,
            m.is_promoted,
            m.explicit_reg_promoted,
            m.rect_verified,
            m.uia_verified,
            m.helper_verified,
            m.dedicated_tray_verified,
            m.has_icon_snapshot,
            m.bluetooth_live_verified,
            m.entry.icon.is_some(),
            m.entry.hwnd,
            m.entry.uid,
            m.entry.id,
            m.entry.exe_name
        );
    }
    let _com = ComGuard::init_sta();
    let test_state = Arc::new(Mutex::new(empty_tray_state_for_test()));
    let cb_obj = Box::into_raw(Box::new(NotificationCbObject {
        vtable: &NOTIFICATION_CB_VTBL,
        ref_count: AtomicU32::new(1),
        state: Arc::clone(&test_state),
    }));
    let conn = unsafe { TrayNotifyConnection::try_connect(cb_obj as *mut c_void) };
    eprintln!("DIAG COM TrayNotifyConnection::try_connect is_some={}", conn.is_some());
    if let Some(c) = conn {
        unsafe { c.disconnect() };
    }
    unsafe { cb_release(cb_obj as *mut c_void) };
    let trk = TrayTracker::start_with_proxy(|_| {}, false, true, false).expect("start_with_proxy");
    let snap = trk.snapshot();
    eprintln!("DIAG TrayTracker(strict=true) snapshot len={}", snap.len());
    for e in &snap {
        eprintln!("  TRK id={} promo={} vis={} hwnd=0x{:x} uid={} exe={}", e.id, e.is_promoted, e.is_visible, e.hwnd, e.uid, e.exe_name);
    }
    drop(trk);
}

#[test]
fn tray_state_live_toolbar_merge_removed_slots_prune_and_proxy_ghost_expiry() {
    let mut state = empty_tray_state_for_test();
    let green = IconRgba {
        width: 2,
        height: 2,
        pixels: [0x07, 0xC1, 0x60, 0xFF].repeat(4),
    };
    let nis_static = IconRgba {
        width: 2,
        height: 2,
        pixels: [0xAA, 0xBB, 0xCC, 0xFF].repeat(4),
    };
    let green_hash = compute_tray_frame_hash(Some(&green));
    let nis_hash = compute_tray_frame_hash(Some(&nis_static));

    // 1. `!toolbar_only_mode` pruning: `prune_expired_toolbar_com_slots` evicts a slot whose
    //    `> 1200 ms` Ghost Hold expired in `TrayScanner` even while `hwnd` is still alive.
    let kept_key = "hwnd:0x100:uid:1".to_string();
    let expired_key = "hwnd:0x200:uid:2".to_string();
    state.com_items.insert(
        kept_key.clone(),
        TrayIconEntry {
            id: kept_key.clone(),
            hwnd: 0x100,
            uid: 1,
            is_visible: true,
            ..Default::default()
        },
    );
    state.com_items.insert(
        expired_key.clone(),
        TrayIconEntry {
            id: expired_key.clone(),
            hwnd: 0x200,
            uid: 2,
            is_visible: true,
            is_blank_frame: true,
            ..Default::default()
        },
    );
    state.com_order = vec![kept_key.clone(), expired_key.clone()];
    state.prune_expired_toolbar_com_slots(&[(0x200, 2)]);
    assert!(state.com_items.contains_key(&kept_key));
    assert!(!state.com_items.contains_key(&expired_key));
    assert_eq!(state.com_order, vec![kept_key]);

    // 2. `merge_live_toolbar_frame` propagates a newer toolbar blank/blinking frame onto a
    //    stale `proxy_items` entry, while Tier-1 NIS `merge_enrichment` never overwrites it.
    let mut merged_proxy = TrayIconEntry {
        id: "hwnd:0x300:uid:1".into(),
        hwnd: 0x300,
        uid: 1,
        icon: Some(green.clone()),
        frame_hash: green_hash,
        frame_revision: 1,
        is_visible: true,
        is_blank_frame: false,
        is_blinking: false,
        ..Default::default()
    };
    let toolbar_blank = TrayIconEntry {
        id: "hwnd:0x300:uid:1".into(),
        hwnd: 0x300,
        uid: 1,
        icon: None,
        frame_hash: BLANK_FRAME_HASH,
        frame_revision: 2,
        is_visible: true,
        is_blank_frame: true,
        is_blinking: true,
        ..Default::default()
    };
    TrayState::merge_live_toolbar_frame(&mut merged_proxy, &toolbar_blank, true);
    assert!(merged_proxy.is_blank_frame);
    assert_eq!(merged_proxy.icon, None);
    assert_eq!(merged_proxy.frame_hash, BLANK_FRAME_HASH);
    assert_eq!(merged_proxy.frame_revision, 2);
    assert!(merged_proxy.is_blinking);

    // Tier-1 NIS static snapshot MUST NOT clobber the active blank frame.
    let nis_entry = TrayIconEntry {
        id: "nis:wechat".into(),
        hwnd: 0x300,
        uid: 1,
        icon: Some(nis_static),
        frame_hash: nis_hash,
        frame_revision: 1,
        is_visible: true,
        ..Default::default()
    };
    TrayState::merge_enrichment(&mut merged_proxy, &nis_entry, false);
    assert!(merged_proxy.is_blank_frame);
    assert_eq!(merged_proxy.icon, None);
    assert_eq!(merged_proxy.frame_hash, BLANK_FRAME_HASH);

    // Newer proxy revision (`rev = 5`) must NOT be clobbered by stale toolbar (`rev = 2`).
    merged_proxy.icon = Some(green.clone());
    merged_proxy.frame_hash = green_hash;
    merged_proxy.frame_revision = 5;
    merged_proxy.is_blank_frame = false;
    TrayState::merge_live_toolbar_frame(&mut merged_proxy, &toolbar_blank, false);
    assert_eq!(merged_proxy.frame_revision, 5);
    assert!(!merged_proxy.is_blank_frame);
    assert_eq!(merged_proxy.icon, Some(green));

    // 3. Proxy Ghost Hold expiry (> 1200 ms) clears BOTH `is_visible` and `is_blinking`.
    let pkey = "hwnd:0x400:uid:1".to_string();
    state.proxy_items.insert(
        pkey.clone(),
        ProxyTrayRecord {
            entry: TrayIconEntry {
                id: pkey.clone(),
                hwnd: 0x400,
                uid: 1,
                is_visible: true,
                is_blank_frame: true,
                is_blinking: true,
                ..Default::default()
            },
            explorer_synced: false,
            explorer_missing_ticks: 0,
        },
    );
    let mut vis = ProxyVisualState {
        has_ever_had_visible_icon: true,
        last_visible_icon: None,
        ghost_hold_since_ms: Some(1_000),
        blink: TrayBlinkTracker::default(),
    };
    vis.blink.is_blinking = true;
    vis.blink.last_transition_ms = Some(1_000);
    state.proxy_visuals.insert(pkey.clone(), vis);

    state.advance_proxy_visual_timers(1_000 + TRAY_GHOST_HOLD_MS);
    assert!(state.proxy_items[&pkey].entry.is_visible);
    assert!(state.proxy_items[&pkey].entry.is_blinking);

    state.advance_proxy_visual_timers(1_000 + TRAY_GHOST_HOLD_MS + 1);
    assert!(!state.proxy_items[&pkey].entry.is_visible);
    assert!(!state.proxy_items[&pkey].entry.is_blinking);
    assert!(!state.proxy_visuals[&pkey].blink.is_blinking);
}








/// `SysShadow` (the drop shadow of a `#32768` menu or tooltip) is pure decoration: it must
/// never be classified as an activatable tray popup — `SetForegroundWindow` on it closes the
/// application's context menu the instant it appears (Incredibuild Agent / every classic Win32
/// tray app with a shadowed menu).
#[test]
fn tray_popup_classifier_never_treats_menu_drop_shadow_as_activatable_popup() {
    assert!(is_plumbing_window_class("sysshadow"));
    assert!(!is_tray_popup_or_flyout_candidate(
        "SysShadow",
        WS_POPUP.0,
        WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0 | WS_EX_TOPMOST.0,
        false,
        212,
        375,
        1707,
        960,
    ));
    assert!(is_tray_popup_or_flyout_candidate(
        "#32768",
        WS_POPUP.0,
        0x0,
        false,
        212,
        370,
        1707,
        960,
    ));
    assert!(is_tray_popup_or_flyout_candidate(
        "Chrome_WidgetWin_1",
        WS_POPUP.0,
        WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0,
        false,
        300,
        240,
        1707,
        960,
    ));
}

/// The on-demand `TaskbarCreated` re-registration is a strict no-op without a live proxy and
/// is rate-limited while one exists.
#[test]
fn tray_ondemand_reregister_is_noop_without_proxy_and_rate_limited() {
    assert!(ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) == 0, "tests never run a live proxy");
    assert!(!request_tray_apps_reregister_via_proxy(monotonic_ms_now()));
    assert_eq!(TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS, 3_000);
    assert_eq!(TRAY_ONDEMAND_REREGISTER_WAIT_MS, 800);
    assert_eq!(TRAY_UIA_OVERFLOW_WAIT_MS, 1_400);
}

/// The native-tray borrow suspends every keep-hidden re-hide path and always releases, even
/// when the borrowed section panics.
#[test]
fn native_tray_borrow_suspends_guard_and_releases_on_panic() {
    assert!(!crate::explorer_guard::is_native_tray_borrowed());
    crate::explorer_guard::with_native_tray_borrow(|| {
        assert!(crate::explorer_guard::is_native_tray_borrowed());
        crate::explorer_guard::rehide_visible_taskbars();
        assert!(crate::explorer_guard::is_native_tray_borrowed());
    });
    assert!(!crate::explorer_guard::is_native_tray_borrowed());
    let result = std::panic::catch_unwind(|| {
        crate::explorer_guard::with_native_tray_borrow(|| {
            panic!("borrowed section failed");
        });
    });
    assert!(result.is_err());
    assert!(
        !crate::explorer_guard::is_native_tray_borrowed(),
        "a panic inside the borrow must still release it"
    );
}

/// Regression (live 2026-12-02: Gemini, Realtek): `NIM_SETVERSION` must bind the version to the
/// callback the application's `NIM_ADD` ALREADY verified — never to the registry row's
/// `WM_USER + 1` guess, which used to overwrite the real callback under the same `hwnd:` key
/// and stamp it `verified`, so every later click was posted to `0x401`.
#[test]
fn nim_setversion_never_replaces_learned_callback_with_registry_default() {
    // `rebuild_and_commit` prunes verified rows whose `hwnd:` token is not a live window, so
    // the registrations must be backed by real (message-only) windows.
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let make_live_window = || {
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("tray-test"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
            .expect("message-only STATIC window")
    };
    let live1 = make_live_window();
    let live2 = make_live_window();
    let hw1 = live1.0 as isize;
    let hw2 = live2.0 as isize;
    let hw_key1 = format!("hwnd:{hw1:#x}:uid:1");
    let hw_key2 = format!("hwnd:{hw2:#x}:uid:9");
    const REAL_CB: u32 = 0x8000; // WM_APP — what the application really registered
    let nis_meta = |id: &str, hwnd: isize, uid: u32| NisItemMeta {
        entry: TrayIconEntry {
            id: id.into(),
            hwnd,
            uid,
            callback_message: DEFAULT_TRAY_CALLBACK_MSG,
            version: 0,
            exe_name: r"C:\Apps\Gemini.exe".into(),
            tooltip: "Gemini".into(),
            is_visible: true,
            ..Default::default()
        },
        is_promoted: false,
        explicit_reg_promoted: None,
        ui_order: None,
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: true,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: false,
    };
    let mut state = empty_tray_state_for_test();
    state
        .cached_nis_items
        .push(nis_meta("nis:regression-setversion", hw1, 1));
    let ev = |dw_message: u32, flags: u32, callback_message: u32, version: Option<u32>| {
        ParsedShellTrayEvent {
            dw_message,
            cb_size: 976,
            hwnd: hw1,
            uid: 1,
            flags,
            callback_message,
            hicon: 0,
            tooltip: Some("Gemini".into()),
            dw_state: None,
            dw_state_mask: None,
            version,
            guid: None,
        }
    };
    let _ = state.upsert_from_proxy(
        &ev(NIM_ADD.0, NIF_MESSAGE_FLAG | NIF_TIP_FLAG, REAL_CB, None),
        None,
        r"C:\Apps\Gemini.exe".into(),
        true,
    );
    let _ = state.upsert_from_proxy(
        &ev(NIM_SETVERSION.0, 0, 0, Some(NOTIFYICON_VERSION_4)),
        None,
        r"C:\Apps\Gemini.exe".into(),
        true,
    );

    let by_hwnd = TrayIconEntry {
        id: hw_key1.clone(),
        hwnd: hw1,
        uid: 1,
        ..Default::default()
    };
    assert_eq!(
        lookup_verified_tray_callback(&by_hwnd),
        Some((REAL_CB, NOTIFYICON_VERSION_4, true))
    );
    let registry_row = TrayIconEntry {
        id: "nis:regression-setversion".into(),
        hwnd: hw1,
        uid: 1,
        ..Default::default()
    };
    assert_eq!(
        lookup_verified_tray_callback(&registry_row),
        Some((REAL_CB, NOTIFYICON_VERSION_4, true)),
        "the registry row must inherit the REAL callback + version, never its own WM_USER + 1 guess"
    );

    // A `NIM_SETVERSION` whose callback was never observed must NOT conjure a "verified"
    // entry out of the registry guess.
    let mut state2 = empty_tray_state_for_test();
    state2
        .cached_nis_items
        .push(nis_meta("nis:regression-unverified", hw2, 9));
    let set_version_only = ParsedShellTrayEvent {
        dw_message: NIM_SETVERSION.0,
        cb_size: 976,
        hwnd: hw2,
        uid: 9,
        flags: 0,
        callback_message: 0,
        hicon: 0,
        tooltip: None,
        dw_state: None,
        dw_state_mask: None,
        version: Some(NOTIFYICON_VERSION_4),
        guid: None,
    };
    let _ = state2.upsert_from_proxy(&set_version_only, None, String::new(), true);
    for id in ["nis:regression-unverified".to_string(), hw_key2.clone()] {
        assert_eq!(
            lookup_verified_tray_callback(&TrayIconEntry {
                id: id.clone(),
                hwnd: hw2,
                uid: 9,
                ..Default::default()
            }),
            None,
            "no callback was ever observed for {id}"
        );
    }

    if let Ok(mut table) = verified_tray_callbacks().write() {
        for key in [
            hw_key1.as_str(),
            "nis:regression-setversion",
            hw_key2.as_str(),
            "nis:regression-unverified",
        ] {
            table.remove(key);
        }
    }
    unsafe {
        let _ = DestroyWindow(live1);
        let _ = DestroyWindow(live2);
    }
}

#[test]
fn attach_version_requires_an_already_verified_callback() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let live = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("tray-test"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
        .expect("message-only STATIC window");
    let hw = live.0 as isize;
    let registry_row = TrayIconEntry {
        id: "nis:attach-unverified".into(),
        hwnd: hw,
        uid: 3,
        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
        ..Default::default()
    };
    assert!(!attach_version_to_verified_callback(
        &registry_row,
        NOTIFYICON_VERSION_4
    ));
    assert_eq!(lookup_verified_tray_callback(&registry_row), None);

    record_verified_tray_callback(&format!("hwnd:{hw:#x}:uid:3"), hw, 3, 0x4c8, 0, false);
    assert!(attach_version_to_verified_callback(
        &registry_row,
        NOTIFYICON_VERSION_4
    ));
    assert_eq!(
        lookup_verified_tray_callback(&registry_row),
        Some((0x4c8, NOTIFYICON_VERSION_4, true)),
        "the version binds to the verified 0x4c8, not to the row's WM_USER + 1 guess"
    );
    if let Ok(mut table) = verified_tray_callbacks().write() {
        table.remove(&format!("hwnd:{hw:#x}:uid:3"));
        table.remove("nis:attach-unverified");
    }
    unsafe {
        let _ = DestroyWindow(live);
    }
}

/// Explorer answers size / position as two LRESULTs; collapsed icons answer `0xFFFFFFFF`.
#[test]
fn decode_explorer_rect_lresults_decodes_size_and_position() {
    let size = 24usize | (24usize << 16);
    let pos = 100usize | (200usize << 16);
    let rc = decode_explorer_rect_lresults(true, size, true, pos).unwrap();
    assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (100, 200, 124, 224));
    // Negative (monitor left / above the primary) coordinates travel as i16.
    let pos_neg = 0xFFFBusize | (0xFFF6usize << 16);
    let rc = decode_explorer_rect_lresults(true, size, true, pos_neg).unwrap();
    assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (-5, -10, 19, 14));
    assert_eq!(
        decode_explorer_rect_lresults(true, u32::MAX as usize, true, pos),
        None,
        "collapsed in overflow"
    );
    assert_eq!(decode_explorer_rect_lresults(false, size, true, pos), None);
    assert_eq!(decode_explorer_rect_lresults(true, 0, true, pos), None);
    assert_eq!(decode_explorer_rect_lresults(true, size, true, usize::MAX), None);
    assert_eq!(
        decode_explorer_rect_lresults(true, 12usize, true, pos),
        None,
        "zero height"
    );
}

/// Explorer reports the icon's glyph rect while the UIA element covers the whole button.
#[test]
fn tray_uia_rect_matches_glyph_against_button_bounds() {
    let glyph = RECT {
        left: 100,
        top: 300,
        right: 124,
        bottom: 324,
    };
    let button = RECT {
        left: 90,
        top: 290,
        right: 134,
        bottom: 334,
    };
    assert!(tray_uia_rect_matches(glyph, button));
    assert!(tray_uia_rect_matches(glyph, glyph));
    let neighbor = RECT {
        left: 140,
        top: 290,
        right: 184,
        bottom: 334,
    };
    assert!(!tray_uia_rect_matches(glyph, neighbor));
    let row_below = RECT {
        left: 100,
        top: 400,
        right: 124,
        bottom: 424,
    };
    assert!(!tray_uia_rect_matches(glyph, row_below));
}

/// Option B (user decision 2026-12-02): an application that ignored the on-demand
/// `TaskbarCreated` broadcast is remembered PER EXECUTABLE, for good, across shell restarts —
/// so neither the 800 ms wait nor the tray reshuffle ever repeats for it. A later proxy
/// registration with a callback drops the memory again.
#[test]
fn tray_reregister_useless_memory_is_per_exe_and_persists_across_restart() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!(
        "rune-tray-appdata-test-{}-{}",
        std::process::id(),
        monotonic_ms_now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    *TEST_APP_DATA_DIR.lock().unwrap() = Some(dir.clone());
    reset_persisted_tray_caches_for_test();

    let xg = r"E:\Program Files (x86)\IncrediBuild\xgTrayIcon.exe";
    let steam = r"E:\Steam\steam.exe";
    assert!(!tray_reregister_known_useless(xg));
    assert!(!tray_reregister_known_useless(steam));
    assert!(!tray_reregister_known_useless(""), "empty path never matches");

    mark_tray_reregister_useless(xg);
    assert!(tray_reregister_known_useless(xg));
    assert!(
        tray_reregister_known_useless(r"e:\PROGRAM FILES (X86)\incredibuild\xgtrayicon.exe  "),
        "match is case / surrounding-space insensitive"
    );
    assert!(!tray_reregister_known_useless(steam), "memory is per executable");

    // The file is written asynchronously off the click path.
    let file = dir.join("tray_reregister_useless.txt");
    let mut written = false;
    for _ in 0..40 {
        if file.exists() {
            written = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(written, "tray_reregister_useless.txt must be written");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        text.trim(),
        "e:\\program files (x86)\\incredibuild\\xgtrayicon.exe"
    );

    // "Shell restart": in-memory caches are gone, the file is what remains.
    reset_persisted_tray_caches_for_test();
    assert!(tray_reregister_known_useless(xg), "memory survives a restart");
    assert!(!tray_reregister_known_useless(steam));

    // The application later registers through the proxy with a callback -> memory dropped,
    // and that is persisted too (wait for the rewrite).
    forget_tray_reregister_useless(xg);
    assert!(!tray_reregister_known_useless(xg));
    let mut emptied = false;
    for _ in 0..40 {
        if std::fs::read_to_string(&file)
            .map(|t| t.trim().is_empty())
            .unwrap_or(false)
        {
            emptied = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(emptied, "forgetting must rewrite the file");
    reset_persisted_tray_caches_for_test();
    assert!(!tray_reregister_known_useless(xg));

    *TEST_APP_DATA_DIR.lock().unwrap() = None;
    reset_persisted_tray_caches_for_test();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tray_overflow_uia_tunables_are_bounded() {
    assert_eq!(TRAY_UIA_OVERFLOW_WAIT_MS, 1_400);
    assert_eq!(TRAY_UIA_XAML_READY_WAIT_MS, 1_200);
    const { assert!(TRAY_UIA_OVERFLOW_FAST_POLL_MS < TRAY_UIA_OVERFLOW_POLL_MS) };
}

#[test]
fn zz_probe_live_hidden_overflow() {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOW};
    let primary = find_explorer_primary_tray_hwnd().expect("explorer tray");
    let ov = || unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null()) }.unwrap_or_default();
    let workarea = || { let mut rc = RECT::default(); unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(windows::Win32::UI::WindowsAndMessaging::SPI_GETWORKAREA, 0, Some(&mut rc as *mut RECT as *mut c_void), windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); } (rc.left, rc.top, rc.right, rc.bottom) };
    eprintln!("PROBE start: taskbar visible={} ex=0x{:x} workarea={:?} gemini_hwnd_alive={} xg_hwnd_alive={}", unsafe { IsWindowVisible(primary) }.as_bool(), unsafe { GetWindowLongPtrW(primary, GWL_EXSTYLE) }, workarea(), unsafe { IsWindow(Some(HWND(0x1b0d52isize as *mut c_void))) }.as_bool(), unsafe { IsWindow(Some(HWND(0x10716isize as *mut c_void))) }.as_bool());
    let menubar = ScreenRectPx::new(0, 0, 2560, 42);
    let icon = ScreenRectPx::new(1812, 0, 1844, 42);
    let anchor = compute_tray_click_anchor_pt_phys(icon, Some(menubar));
    let cases: Vec<(&str, isize, u32, &str, &str, u32, u32)> = vec![
        ("Gemini", 0x1b0d52, 1, r"C:\Users\41688\AppData\Local\Google\Gemini\app-1.21.1\GeminiAppLauncher.exe", "Gemini", 0x8000, 4),
        ("xgTrayIcon", 0x10716, 0, r"E:\Program Files (x86)\IncrediBuild\xgTrayIcon.exe", "xgTrayIcon", 0, 0),
    ];
    let stop = AtomicBool::new(false);
    let wa_stop = Arc::new(stop);
    let wa_stop2 = Arc::clone(&wa_stop);
    let primary_raw = primary.0 as isize;
    let wa_thread = thread::spawn(move || {
        let primary_t = HWND(primary_raw as *mut c_void);
        let mut last = workarea(); let mut changes = 0; let mut vis = 0;
        while !wa_stop2.load(Ordering::Acquire) {
            let now = workarea();
            if now != last { changes += 1; eprintln!("PROBE workarea change #{changes}: {last:?} -> {now:?}"); last = now; }
            if unsafe { IsWindowVisible(primary_t) }.as_bool() { vis += 1; }
            thread::sleep(Duration::from_millis(5));
        }
        eprintln!("PROBE workarea monitor: changes={changes} visible_polls={vis}");
    });
    for (name, hwnd_raw, uid, exe, tip, cb, ver) in cases {
        if name == "xgTrayIcon" {
            // Mimic the shell's steady state: taskbar hidden long enough for XAML to unload.
            unsafe { let _ = ShowWindow(primary, SW_HIDE); }
            thread::sleep(Duration::from_millis(1500));
            eprintln!("PROBE taskbar hidden: visible={} overflow_visible={}", unsafe { IsWindowVisible(primary) }.as_bool(), unsafe { IsWindowVisible(ov()) }.as_bool());
        } else {
            record_verified_tray_callback(&format!("hwnd:0x{hwnd_raw:x}:uid:{uid}"), hwnd_raw, uid, cb, ver, true);
        }
        let entry = TrayIconEntry { id: format!("hwnd:0x{hwnd_raw:x}:uid:{uid}"), hwnd: hwnd_raw, uid, callback_message: cb, version: ver, exe_name: exe.into(), tooltip: tip.into(), is_visible: true, ..Default::default() };
        let tree_pids = collect_tray_entry_tree_pids(&entry);
        let t0 = Instant::now();
        let outcome = forward_tray_click_at_anchor(&entry, TrayClickKind::RightClick, anchor.0, anchor.1, Some(menubar), Some(icon));
        eprintln!("PROBE {name}: outcome={:?} after {}ms", outcome.map(|o| format!("{o:?}")), t0.elapsed().as_millis());
        let mut alive = 0;
        for i in 0..12 {
            thread::sleep(Duration::from_millis(100));
            let popups = enumerate_live_tray_popups_filtered(&tree_pids, true, None);
            if tray_owner_thread_in_menu_mode(hwnd_raw) || !popups.is_empty() { alive += 1; }
            if i == 11 { eprintln!("PROBE {name}: menu alive {alive}/12 (popups={:?})", popups.iter().map(|p| (p.hwnd, p.is_win32_menu, p.rect.top)).collect::<Vec<_>>()); }
        }
        eprintln!("PROBE {name}: after click taskbar visible={} ex=0x{:x} overflow visible={}", unsafe { IsWindowVisible(primary) }.as_bool(), unsafe { GetWindowLongPtrW(primary, GWL_EXSTYLE) }, unsafe { IsWindowVisible(ov()) }.as_bool());
        let _ = cancel_active_tray_popup_guard();
        force_dismiss_lingering_tray_popups(hwnd_raw, &tree_pids, &[], &HashSet::new(), u64::MAX);
        unsafe { let _ = SendMessageTimeoutW(HWND(hwnd_raw as *mut c_void), WM_CANCELMODE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 40, None); }
        thread::sleep(Duration::from_millis(1200));
    }
    wa_stop.store(true, Ordering::Release);
    let _ = wa_thread.join();
    eprintln!("PROBE end (before restore): taskbar visible={} overflow visible={} ex=0x{:x} workarea={:?}", unsafe { IsWindowVisible(primary) }.as_bool(), unsafe { IsWindowVisible(ov()) }.as_bool(), unsafe { GetWindowLongPtrW(primary, GWL_EXSTYLE) }, workarea());
    unsafe { let _ = ShowWindow(primary, SW_SHOW); }
    if let Ok(mut t) = verified_tray_callbacks().write() { t.remove("hwnd:0x1b0d52:uid:1"); }
}
/// Order matching between the flyout's elements and our committed overflow entries, with the
/// realistic 2026-12-02 layouts observed live.
#[test]
fn overflow_anchor_order_match_locates_unlabelled_entry_between_its_anchors() {
    // Strict layout: two tooltip-less icons plus an unregistered app elsewhere must not stop
    // `xgTrayIcon` (whose registry row only knows its executable name) from being located
    // between its label anchors `Steam` and `网易UU远程`.
    let flyout: Vec<Option<&str>> = vec![
        None,                      // tooltip-less icon
        Some("vmware"),            // 没有正在运行的虚拟机
        Some("huorong"),
        None,                      // tooltip-less icon
        Some("gemini"),
        Some("popblock"),
        None,                      // 完美世界竞技平台 — not in our list
        Some("steam"),
        None,                      // <- Incredibuild Agent (xgTrayIcon's icon)
        Some("gameviewer"),        // 网易UU远程
        Some("wallpaper"),
    ];
    let named_strict: Vec<bool> = vec![false, true, true, false, true, true, false, true, true, true, true];
    let order: Vec<&str> = vec![
        "soda", "vmware", "huorong", "antigravity", "gemini", "popblock", "steam", "xgTrayIcon",
        "gameviewer", "wallpaper",
    ];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "xgTrayIcon", true),
        Some(8),
        "exactly one unclaimed element between the Steam and GameViewer anchors"
    );
    // Already label-matched targets never reach order matching, and the pure function refuses
    // them too (an anchor cannot be inside its own gap).
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "steam", false),
        None
    );
    // Two unlabelled entries between the same anchors pair by order (weaker, still exact).
    let order2: Vec<&str> = vec!["steam", "xgTrayIcon", "argus", "gameviewer"];
    let flyout2: Vec<Option<&str>> = vec![Some("steam"), None, None, Some("gameviewer")];
    let named2: Vec<bool> = vec![true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout2, &named2, &order2, "xgTrayIcon", true),
        Some(1)
    );
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout2, &named2, &order2, "argus", true),
        Some(2)
    );
    // Count mismatch with TWO named unclaimed elements: ambiguous, refuse.
    let flyout3: Vec<Option<&str>> = vec![Some("steam"), None, None, None, Some("gameviewer")];
    let named3: Vec<bool> = vec![true, true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout3, &named3, &order2, "xgTrayIcon", true),
        None
    );
    // Live 20:01 layout: `DeepSeek Harness` sits between Steam and GameViewer in OUR order
    // but has no element there (registered through our proxy only), leaving exactly one named
    // unclaimed element — the relaxed rule accepts it for a label-unknown target ...
    let flyout4: Vec<Option<&str>> = vec![Some("steam"), None, Some("gameviewer")];
    let named4: Vec<bool> = vec![true, true, true];
    let order4: Vec<&str> = vec!["steam", "deepseek", "xgTrayIcon", "gameviewer"];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named4, &order4, "xgTrayIcon", true),
        Some(1)
    );
    // ... but never for a target that HAS a usable label, nor when the single element is unnamed.
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named4, &order4, "deepseek", false),
        None
    );
    let named5: Vec<bool> = vec![true, false, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout4, &named5, &order4, "xgTrayIcon", true),
        None
    );
    // An element inside the gap claimed by an entry outside it refuses to guess.
    let flyout6: Vec<Option<&str>> = vec![Some("steam"), Some("soda"), None, Some("gameviewer")];
    let named6: Vec<bool> = vec![true, true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout6, &named6, &order, "xgTrayIcon", true),
        None
    );
    // Explorer's order disagreeing with ours (anchors inverted) refuses to guess.
    let flyout7: Vec<Option<&str>> = vec![Some("gameviewer"), None, Some("steam")];
    let named7: Vec<bool> = vec![true, true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout7, &named7, &order2, "xgTrayIcon", true),
        None
    );
    // No anchor on one side refuses to guess.
    let flyout8: Vec<Option<&str>> = vec![None, Some("steam")];
    let named8: Vec<bool> = vec![true, true];
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout8, &named8, &order2, "xgTrayIcon", true),
        None
    );
    assert_eq!(
        match_overflow_entry_by_anchors(&flyout, &named_strict, &order, "unknown-id", true),
        None
    );
}

/// The persisted label file is line based; multi-line / tab / backslash tooltips must survive
/// an escape -> unescape round trip unchanged.
#[test]
fn tray_label_file_roundtrips_multiline_tooltips() {
    let label = " 火绒安全软件\r\n版本号：6.0.13.2\tC:\\Apps\\\u{200e}x";
    assert_eq!(unescape_tray_label(&escape_tray_label(label)), label);
    assert_eq!(escape_tray_label("a\\b\nc\td"), "a\\\\b\\nc\\td");
    assert_eq!(unescape_tray_label("a\\\\b\\nc\\td"), "a\\b\nc\td");
    assert_eq!(unescape_tray_label("trailing\\"), "trailing\\");
    assert_eq!(unescape_tray_label("unknown\\q"), "unknown\\q");
    assert_eq!(normalized_exe_label_key(" E:\\Program Files (x86)\\IncrediBuild\\xgTrayIcon.exe "), "e:\\program files (x86)\\incredibuild\\xgtrayicon.exe");
}

#[test]
fn zz_probe_live_rect_states() {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};
    let real = HWND(0x10148isize as *mut c_void);
    eprintln!("RECT find_explorer_primary_tray_hwnd -> 0x{:x} (real explorer tray is 0x10148, proxy is the shell's)", find_explorer_primary_tray_hwnd().map(|h| h.0 as isize).unwrap_or(0));
    let ov = unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null()) }.unwrap_or_default();
    let cases: Vec<(&str, isize, u32)> = vec![("xg", 0x10716, 0), ("steam", 0x4a0cd6, 1), ("vmware", 0x10730, 0), ("Gemini", 0x1b0d52, 1), ("DeepSeek", 0x2c010bc, 3), ("GameViewer", 0x20540, 1), ("Everything", 0x303ee, 0)];
    let dump = |label: &str| {
        let (tray_rc, ov_rc) = query_explorer_rect_probe_context(real);
        eprintln!("RECT {label}: taskbar_rect={:?} overflow_rect={:?} taskbar_vis={} ov_vis={}", tray_rc.map(|r| (r.left, r.top, r.right, r.bottom)), ov_rc.map(|r| (r.left, r.top, r.right, r.bottom)), unsafe { IsWindowVisible(real) }.as_bool(), unsafe { IsWindowVisible(ov) }.as_bool());
        for (name, hwnd, uid) in &cases {
            let (sz_ok, sz) = send_explorer_rect_probe(real, *hwnd, *uid, GUID::zeroed(), 2);
            let (pos_ok, pos) = send_explorer_rect_probe(real, *hwnd, *uid, GUID::zeroed(), 1);
            let size_probe = classify_explorer_rect_size_lresult(sz_ok, sz);
            let full = classify_explorer_rect_probe(size_probe, pos_ok, pos, tray_rc, ov_rc);
            eprintln!("RECT   {name}: size=({sz_ok},0x{sz:x}) pos=({pos_ok},0x{pos:x}) -> {full:?}");
        }
    };
    dump("hidden (steady state)");
    let ex0 = unsafe { GetWindowLongPtrW(ov, GWL_EXSTYLE) };
    unsafe { SetWindowLongPtrW(ov, GWL_EXSTYLE, ex0 | WS_EX_LAYERED.0 as isize); let _ = SetLayeredWindowAttributes(ov, COLORREF(0), 0, LWA_ALPHA); let _ = ShowWindow(ov, SW_SHOWNOACTIVATE); }
    if let Some(b) = find_explorer_tray_content_bridge(ov) { unsafe { let _ = ShowWindow(b, SW_SHOWNOACTIVATE); } }
    thread::sleep(Duration::from_millis(300));
    dump("flyout presented");
    unsafe { let _ = ShowWindow(ov, SW_HIDE); SetWindowLongPtrW(ov, GWL_EXSTYLE, ex0); let _ = SetLayeredWindowAttributes(ov, COLORREF(0), 255, LWA_ALPHA); }
}

/// While we present Explorer's taskbar / flyout ourselves, nothing Explorer reports about its
/// layout may be interpreted: rect probes answer the neutral "registered, in overflow", uid
/// discovery is suspended and the tray counts as not rendering — otherwise one synchronous
/// scan overlapping the ~100 ms borrow promoted every icon without `IsPromoted = 0`.
#[test]
fn native_tray_borrow_makes_explorer_layout_answers_neutral() {
    crate::explorer_guard::with_native_tray_borrow(|| {
        assert_eq!(
            probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed()),
            ExplorerRectProbeResult::RegisteredInOverflow
        );
        assert_eq!(
            probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed()),
            ExplorerRectProbeResult::RegisteredInOverflow,
            "stable across calls inside the borrow"
        );
        assert!(!probe_explorer_notify_icon_rect_status(0x7AB3_0001, 7, GUID::zeroed())
            .is_visible_on_primary_taskbar());
        let dead = HWND(0x7AB3_0001usize as *mut c_void);
        assert_eq!(probe_notify_icon_hwnd_rect_status(dead, None), None);
        assert!(!explorer_tray_is_rendering());
    });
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

/// Registry rows: Explorer appends a NEW `NotifyIconSettings` row per re-registration, and all
/// of them pass the per-executable liveness gate. One icon identity => one row.
#[test]
fn dedupe_nis_rows_keeps_one_row_per_identity_and_drops_explorer_chrome() {
    fn row(id: &str, exe: &str, uid: u32, guid: Option<&str>, live: bool) -> NisItemMeta {
        NisItemMeta {
            entry: TrayIconEntry {
                id: id.into(),
                hwnd: 0,
                uid,
                guid: guid.map(str::to_string),
                exe_name: exe.into(),
                ..Default::default()
            },
            is_promoted: false,
            explicit_reg_promoted: None,
            ui_order: None,
            rect_verified: false,
            uia_verified: false,
            helper_verified: false,
            dedicated_tray_verified: false,
            has_icon_snapshot: true,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: live,
        }
    }
    let qq = r"E:\Tencent\QQNT\QQ.exe";
    let wx = r"E:\Tencent\Weixin\Weixin.exe";
    let explorer = r"C:\Windows\explorer.exe";
    let rows = vec![
        row("nis:qq-old", qq, 3, None, true), // stale (dead hwnd) but process alive
        row("nis:qq-new", qq, 3, None, true),  // the live re-registration
        row("nis:wx-main", wx, 0, None, true), // WeChat legitimately owns two icons (uid 0 / 1)
        row("nis:wx-helper", wx, 1, None, true),
        row("nis:vol", explorer, 0, Some("{7820AE73-23E3-4229-82C1-E41CB67D5B9C}"), true),
        row("nis:net", explorer, 0, Some("{7820AE74-23E3-4229-82C1-E41CB67D5B9C}"), true),
        row("nis:pwr", explorer, 0, Some("{7820AE75-23E3-4229-82C1-E41CB67D5B9C}"), true),
        row("nis:bt", explorer, 0, Some("{6DA68F06-00F1-4E6E-8158-7F1FFD4F9DB9}"), true),
    ];
    let kept: Vec<String> = dedupe_nis_rows(rows, &NisDedupeContext::default())
        .into_iter()
        .map(|m| m.entry.id)
        .collect();
    assert_eq!(
        kept,
        vec![
            "nis:qq-old".to_string(), // equal liveness => earlier registry row wins
            "nis:wx-main".to_string(),
            "nis:wx-helper".to_string(),
            "nis:bt".to_string(),
        ],
        "one QQ row, both WeChat icons, Bluetooth kept, volume/network/power dropped"
    );

    // A more alive duplicate displaces the stale one.
    let mut stale = row("nis:qq-stale", qq, 3, None, false);
    let mut live = row("nis:qq-live", qq, 3, None, false);
    live.rect_verified = true;
    stale.entry.hwnd = 0x7AB3_0FFF; // not a real window => owner not alive
    let kept: Vec<String> = dedupe_nis_rows(vec![stale, live], &NisDedupeContext::default())
        .into_iter()
        .map(|m| m.entry.id)
        .collect();
    assert_eq!(kept, vec!["nis:qq-live".to_string()]);
}

/// Windowless ghost rows: Explorer keeps the registry row of an icon the application deleted
/// (or of an application that re-registered under a new `uid`); as long as the executable
/// keeps running such a row passes the per-executable liveness gate with no proof and no
/// owner window at all. It MUST NOT render once the executable has a row Explorer verified
/// or a live proxy record (that was the duplicate WeChat / NVIDIA icon), and MUST render
/// when nothing else represents the application.
#[test]
fn dedupe_nis_rows_drops_windowless_ghost_rows_of_running_executables() {
    fn row(id: &str, uid: u32) -> NisItemMeta {
        NisItemMeta {
            entry: TrayIconEntry {
                id: id.into(),
                hwnd: 0,
                uid,
                exe_name: r"E:\Tencent\Weixin\Weixin.exe".into(),
                ..Default::default()
            },
            is_promoted: false,
            explicit_reg_promoted: None,
            ui_order: None,
            rect_verified: false,
            uia_verified: false,
            helper_verified: true,
            dedicated_tray_verified: true,
            has_icon_snapshot: true,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: true,
        }
    }
    // Weixin.exe running, its CURRENT icon (uid 3) verified by Explorer: the windowless rows
    // of older launches (uid 1, uid 2) are ghosts.
    let ctx = NisDedupeContext {
        explorer_verified_ids: HashSet::from(["nis:wx-new".to_string()]),
        ..Default::default()
    };
    let kept: Vec<String> = dedupe_nis_rows(
        vec![row("nis:wx-new", 3), row("nis:wx-old1", 1), row("nis:wx-old2", 2)],
        &ctx,
    )
    .into_iter()
    .map(|m| m.entry.id)
    .collect();
    assert_eq!(kept, vec!["nis:wx-new".to_string()]);

    // No verified registry row, but the application registered live through our proxy.
    let ctx = NisDedupeContext {
        proxy_file_names: HashSet::from(["weixin.exe".to_string()]),
        ..Default::default()
    };
    let kept: Vec<String> = dedupe_nis_rows(vec![row("nis:wx-old1", 1), row("nis:wx-old2", 2)], &ctx)
        .into_iter()
        .map(|m| m.entry.id)
        .collect();
    assert!(kept.is_empty());

    // Nothing represents the application at all: dropping the row would make a legitimately
    // running application's icon vanish.
    let kept: Vec<String> = dedupe_nis_rows(vec![row("nis:wx-only", 1)], &NisDedupeContext::default())
        .into_iter()
        .map(|m| m.entry.id)
        .collect();
    assert_eq!(kept, vec!["nis:wx-only".to_string()]);
}

fn nis_row(id: &str, hwnd: isize, uid: u32, exe: &str, guid: Option<&str>, tooltip: &str, icon: Option<&IconRgba>) -> NisItemMeta {
    NisItemMeta {
        entry: TrayIconEntry {
            id: id.into(),
            hwnd,
            uid,
            exe_name: exe.into(),
            tooltip: tooltip.into(),
            guid: guid.map(str::to_string),
            icon: icon.cloned(),
            frame_hash: compute_tray_frame_hash(icon),
            is_visible: true,
            ..Default::default()
        },
        is_promoted: guid.is_some(),
        explicit_reg_promoted: None,
        ui_order: None,
        rect_verified: false,
        uia_verified: false,
        helper_verified: true,
        dedicated_tray_verified: false,
        has_icon_snapshot: icon.is_some(),
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: true,
    }
}

/// WeChat on the reporting machine: three `NotifyIconSettings` rows (one GUID-less `uid = 0`
/// row for the live icon, one row per GUID of former versions) all resolve to the same tray
/// window, all "rect verified" by the live icon, byte-identical snapshots — and ONE native
/// icon. A GUID row is a registration of its own only while Explorer answers for that GUID
/// or the app re-registered exactly this GUID through our proxy; otherwise it is a stale
/// registration beside the live icon of the same slot and MUST NOT render.
#[test]
fn classify_nis_rows_drops_stale_guid_rows_beside_the_live_icon_of_the_same_slot() {
    let icon = IconRgba { width: 2, height: 2, pixels: vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255] };
    let wx = r"E:\Tencent\Weixin\Weixin.exe";
    let live = nis_row("nis:wx-live", 0x50B8E, 0, wx, None, "Weixin", Some(&icon));
    let stale_6663 = nis_row("guid:66636163-6438-3838-6137-633336616136", 0x50B8E, 0, wx, Some("{66636163-6438-3838-6137-633336616136}"), "", Some(&icon));
    let stale_f915 = nis_row("guid:f915b2dc-3f33-4112-8006-438f93d7a316", 0x50B8E, 0, wx, Some("{F915B2DC-3F33-4112-8006-438F93D7A316}"), "", Some(&icon));
    let rows = vec![live.clone(), stale_6663.clone(), stale_f915.clone()];

    // Seed scan with Explorer's tray visible: the GUID-less row is verified, the GUID probes
    // are not. Without the GUID rows the executable would render ONE icon.
    let honest = NisDedupeContext {
        explorer_verified_ids: HashSet::from(["nis:wx-live".to_string()]),
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&rows, &honest);
    assert_eq!(verdicts[0], None, "the live GUID-less row stays");
    assert_eq!(verdicts[1], Some("GuidGhostOfOccupiedSlot"));
    assert_eq!(verdicts[2], Some("GuidGhostOfOccupiedSlot"));

    // Blind rescan (native tray hidden => no probe answers): same verdict — the slot is shared
    // with a surviving GUID-less row, nothing depends on probes.
    let verdicts = classify_nis_rows(&rows, &NisDedupeContext::default());
    assert_eq!(verdicts, vec![None, Some("GuidGhostOfOccupiedSlot"), Some("GuidGhostOfOccupiedSlot")]);

    // The application re-registered through our proxy (registry path is a bare `Weixin.exe`,
    // proxy path is full; blind rescan resolved the rows to another window of the process):
    // the proxy record's slot / executable+uid ghosts the stale rows all the same.
    let proxy = NisDedupeContext {
        proxy_slots: HashSet::from([(0x50B8E, 0)]),
        proxy_exe_uids: HashSet::from([("weixin.exe".to_string(), 0)]),
        proxy_file_names: HashSet::from(["weixin.exe".to_string()]),
        ..Default::default()
    };
    let moved = vec![
        nis_row("guid:66636163-6438-3838-6137-633336616136", 0x50C0, 0, "Weixin.exe", Some("{66636163-6438-3838-6137-633336616136}"), "", Some(&icon)),
    ];
    assert_eq!(
        classify_nis_rows(&moved, &proxy)[0],
        Some("GuidGhostOfOccupiedSlot"),
        "same executable + uid as a GUID-less proxy record => stale"
    );
    let verdicts = classify_nis_rows(&rows, &proxy);
    assert_eq!(verdicts, vec![None, Some("GuidGhostOfOccupiedSlot"), Some("GuidGhostOfOccupiedSlot")]);

    // A GUID icon that IS live survives: Explorer answers for its GUID …
    let ctx = NisDedupeContext {
        explorer_verified_ids: HashSet::from(["guid:66636163-6438-3838-6137-633336616136".to_string(), "nis:wx-live".to_string()]),
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&rows, &ctx);
    assert_eq!(verdicts[1], None, "a GUID Explorer answers for is a live registration of its own");
    assert_eq!(verdicts[2], Some("GuidGhostOfOccupiedSlot"));
    // … or the application re-registered exactly this GUID through our proxy.
    let ctx = NisDedupeContext {
        proxy_guids: HashSet::from(["66636163-6438-3838-6137-633336616136".to_string()]),
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&rows, &ctx);
    assert_eq!(verdicts[1], None);
    assert_eq!(verdicts[2], Some("GuidGhostOfOccupiedSlot"));

    // Mirror image: a stale GUID-less row beside a GUID icon Explorer verified in the same
    // slot must not render either (one window, one uid, one icon).
    let stale_plain = nis_row("nis:wx-stale", 0x50B8E, 0, wx, None, "Weixin", Some(&icon));
    let ctx = NisDedupeContext {
        explorer_verified_ids: HashSet::from(["guid:f915b2dc-3f33-4112-8006-438f93d7a316".to_string()]),
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&[stale_plain, stale_f915.clone()], &ctx);
    assert_eq!(verdicts, vec![Some("GhostOfVerifiedGuidSlot"), None]);

    // An application whose single icon is GUID-registered and not proxied (elevated owner,
    // UIPI-shielded from our TaskbarCreated) keeps its row: nothing occupies its slot.
    let alone = nis_row("guid:dd8eb671-8d57-8ac2-9391-f1402b3ace47", 0x4208, 0, r"C:\Program Files\Argus Privileged\argus-admin.exe", Some("{dd8eb671-8d57-8ac2-9391-f1402b3ace47}"), "Argus", Some(&icon));
    assert_eq!(classify_nis_rows(&[alone], &NisDedupeContext::default())[0], None);
}

/// NVIDIA on the reporting machine: `Display.NvContainer\NVDisplay.Container.exe` (DriverStore)
/// and `NVIDIA Corporation\NvContainer\nvcontainer.exe`, same `UID` 1051, same tooltip,
/// byte-identical snapshots, both processes running, ONE native icon. Two executables with
/// the same icon fingerprint are one icon whose executable moved.
#[test]
fn classify_nis_rows_keeps_one_icon_per_fingerprint_across_executables() {
    let icon = IconRgba { width: 2, height: 2, pixels: vec![0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255] };
    let other = IconRgba { width: 2, height: 2, pixels: vec![0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255] };
    let nvdisp = r"C:\Windows\System32\DriverStore\FileRepository\nvlt.inf_amd64_a1b2\Display.NvContainer\NVDisplay.Container.exe";
    let nvcont = r"C:\Program Files\NVIDIA Corporation\NvContainer\nvcontainer.exe";
    let a = nis_row("nis:6257850812415866182", 0x420822, 1051, nvdisp, None, "NVIDIA 设置", Some(&icon));
    let mut b = nis_row("nis:7338703182766143300", 0x9607B0, 1051, nvcont, None, "NVIDIA 设置", Some(&icon));
    b.process_live_verified = false;
    // Unprovable (overflow icons answer "not registered" on 26200): one icon, the most alive row.
    let verdicts = classify_nis_rows(&[a.clone(), b.clone()], &NisDedupeContext::default());
    assert_eq!(verdicts, vec![None, Some("DuplicateFingerprint")]);
    // Different image or tooltip or uid => unrelated icons, both stay.
    let c = nis_row("nis:c", 0x9607B0, 1051, nvcont, None, "NVIDIA 设置", Some(&other));
    assert_eq!(classify_nis_rows(&[a.clone(), c.clone()], &NisDedupeContext::default()), vec![None, None]);
    let d = nis_row("nis:d", 0x9607B0, 1052, nvcont, None, "NVIDIA 设置", Some(&icon));
    assert_eq!(classify_nis_rows(&[a.clone(), d.clone()], &NisDedupeContext::default()), vec![None, None]);
    let e = nis_row("nis:e", 0x9607B0, 1051, nvcont, None, "", Some(&icon));
    assert_eq!(classify_nis_rows(&[a.clone(), e.clone()], &NisDedupeContext::default()), vec![None, None]);
    // Both verified by Explorer (two live icons): mirror Explorer.
    let ctx = NisDedupeContext {
        explorer_verified_ids: HashSet::from([a.entry.id.clone(), b.entry.id.clone()]),
        ..Default::default()
    };
    assert_eq!(classify_nis_rows(&[a, b], &ctx), vec![None, None]);
}

/// `douyin_tray` 8.8.0 and 8.0.0 rows after an in-place upgrade: GUID-less rows that resolve
/// to the same `(hwnd, uid)` slot are one icon (Explorer identifies it by that pair alone),
/// whichever directory the registry path names.
#[test]
fn classify_nis_rows_keeps_one_guid_less_row_per_slot() {
    let icon = IconRgba { width: 2, height: 2, pixels: vec![255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255] };
    let new = nis_row("nis:dy-880", 0x3100, 1, r"C:\Apps\douyin\8.8.0\douyin_tray.exe", None, "douyin", Some(&icon));
    let old = nis_row("nis:dy-800", 0x3100, 1, r"C:\Apps\douyin\8.0.0\douyin_tray.exe", None, "douyin", Some(&icon));
    let verdicts = classify_nis_rows(&[new.clone(), old.clone()], &NisDedupeContext::default());
    assert_eq!(verdicts, vec![None, Some("DuplicateSlot")]);
    // A different uid is a different icon of the same window.
    let sibling = nis_row("nis:dy-2", 0x3100, 2, r"C:\Apps\douyin\8.8.0\douyin_tray.exe", None, "douyin", Some(&icon));
    assert_eq!(classify_nis_rows(&[new, sibling], &NisDedupeContext::default()), vec![None, None]);
    assert_eq!(old.entry.uid, 1);
}

/// End-to-end through the tracker: the live `NIM_ADD` of an application that keeps stale GUID
/// rows beside its GUID-less icon must leave exactly ONE icon in the committed list, and the
/// proxy record must keep the identity the application registered (never borrow a GUID).
#[test]
fn live_nim_add_ghosts_stale_guid_rows_of_the_same_window_without_a_rescan() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let live = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("guidghost"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    }
    .unwrap();
    let hwnd = live.0 as isize;
    let icon = IconRgba { width: 2, height: 2, pixels: vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255] };
    let exe = r"C:\Tencent\Weixin\Weixin.exe";
    let mut state = empty_tray_state_for_test();
    state.cached_nis_items = vec![
        nis_row("nis:wx-live", hwnd, 0, exe, None, "Weixin", Some(&icon)),
        nis_row("guid:66636163-6438-3838-6137-633336616136", hwnd, 0, exe, Some("{66636163-6438-3838-6137-633336616136}"), "", Some(&icon)),
        nis_row("guid:f915b2dc-3f33-4112-8006-438f93d7a316", hwnd, 0, exe, Some("{F915B2DC-3F33-4112-8006-438F93D7A316}"), "", Some(&icon)),
    ];
    // Registry rows only (shell not running yet): one icon.
    let committed = state.rebuild_and_commit(false, false, false).expect("seed commit");
    assert_eq!(committed.len(), 1, "stale GUID rows must not render: {committed:?}");

    // The application answers TaskbarCreated: NIM_ADD (hwnd, 0) without NIF_GUID.
    let add = ParsedShellTrayEvent {
        dw_message: NIM_ADD.0, cb_size: 956, hwnd, uid: 0, flags: NIF_ICON_FLAG,
        callback_message: 0x8385, hicon: 0x9999, tooltip: Some("Weixin".into()),
        dw_state: None, dw_state_mask: None, version: Some(4), guid: None,
    };
    let committed = state
        .upsert_from_proxy(&add, Some(TrayIconFrame::Visible(icon.clone())), exe.into(), true)
        .expect("NIM_ADD commits");
    assert_eq!(committed.len(), 1, "exactly one icon after the live registration: {committed:?}");
    assert_eq!(committed[0].hwnd, hwnd);
    assert_eq!(committed[0].uid, 0);
    assert_eq!(committed[0].guid, None, "a proxy record never borrows the GUID of a stale registry row");
    assert_eq!(state.proxy_items.len(), 1);

    unsafe { let _ = DestroyWindow(live); }
}
/// A third-party toolbar button that is `TBSTATE_HIDDEN` in EVERY container is an
/// `NIS_HIDDEN` helper icon (second WeChat / NVIDIA icon) and must be dropped; the same
/// button visible in at least one container survives.
#[test]
fn toolbar_merge_drops_buttons_hidden_in_every_container() {
    use TrayToolbarContainer::{OverflowWindow, SysPagerPromoted};
    let raw = |container, owner_hwnd, uid, tb_state| RawToolbarTrayItem {
        container,
        owner_hwnd,
        uid,
        callback_message: WM_USER + 1,
        version: 0,
        hicon: 1,
        tooltip: String::new(),
        exe_path: r"C:\Apps\Weixin.exe".into(),
        guid: None,
        tb_state,
        hwnd_valid: true,
        icon: None,
        source_toolbar_hwnd: 0x1000,
        toolbar_command_id: uid,
    };
    let merged = merge_toolbar_tray_items(
        vec![
            raw(SysPagerPromoted, 0x100, 1, 0x04), // visible main icon
            raw(OverflowWindow, 0x100, 1, TBSTATE_HIDDEN_FLAG), // same icon, hidden in overflow
            raw(SysPagerPromoted, 0x200, 2, TBSTATE_HIDDEN_FLAG), // helper: hidden here …
            raw(OverflowWindow, 0x200, 2, TBSTATE_HIDDEN_FLAG), // … and hidden there => dropped
        ],
        &[],
    );
    let ids: Vec<(isize, u32)> = merged.iter().map(|m| (m.owner_hwnd, m.uid)).collect();
    assert_eq!(ids, vec![(0x100, 1)]);
    assert!(!merged[0].is_tb_hidden());
}

/// `tray_layout.json`: order-preserving de-duplication of both key lists, and a key may never
/// live in both zones — stale duplicate WeChat keys on disk heal at load time.
#[test]
fn tray_layout_normalized_dedupes_keys_and_resolves_zone_conflicts() {
    let cfg = TrayLayoutConfig {
        schema_version: 1,
        is_expanded: true,
        pinned_keys: vec![
            r"c:\apps\weixin.exe#1".into(),
            r"c:\apps\weixin.exe#1".into(), // duplicate
            r"c:\apps\clash.exe#2".into(),
        ],
        collapsible_keys: vec![
            r"c:\apps\clash.exe#2".into(), // already pinned => dropped here
            r"c:\apps\qq.exe#3".into(),
            r"c:\apps\qq.exe#3".into(), // duplicate
            String::new(),                 // junk
        ],
    }
    .normalized();
    assert_eq!(
        cfg.pinned_keys,
        vec![r"c:\apps\weixin.exe#1".to_string(), r"c:\apps\clash.exe#2".to_string()]
    );
    assert_eq!(cfg.collapsible_keys, vec![r"c:\apps\qq.exe#3".to_string()]);
}

/// An app that was running before the shell and never re-registered with us (e.g. an elevated
/// owner whose windows UIPI shields from our `TaskbarCreated` broadcast) keeps posting
/// `NIM_MODIFY` updates that Explorer's hidden tray answers with 0. Such an update MUST be
/// adopted as the live registration when it carries a decodable icon — dropping it froze the
/// icon on its registry snapshot (Clash Verge stuck purple after toggling TUN). A modify
/// WITHOUT an icon is still dropped so the application re-sends a full `NIM_ADD`.
#[test]
fn unknown_nim_modify_with_icon_from_live_caller_is_adopted_even_if_explorer_rejects_it() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    let live = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("modify"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    }
    .unwrap();
    let exe = r"C:\Program Files\Clash Verge\clash-verge.exe";
    let icon_a = IconRgba { width: 2, height: 2, pixels: vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255] };
    let icon_b = IconRgba { width: 2, height: 2, pixels: vec![0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255] };
    let nis_meta = NisItemMeta {
        entry: TrayIconEntry {
            id: "nis:clash-seed".into(), hwnd: 0, uid: 2, callback_message: 0, version: 0,
            exe_name: exe.into(), tooltip: "clash-verge".into(), icon: Some(icon_a.clone()),
            frame_hash: compute_tray_frame_hash(Some(&icon_a)), frame_revision: 1,
            is_visible: true, ..Default::default()
        },
        is_promoted: true, explicit_reg_promoted: Some(true), ui_order: None,
        rect_verified: true, uia_verified: false, helper_verified: false,
        dedicated_tray_verified: false, has_icon_snapshot: true,
        explorer_allowlisted_guid: None, bluetooth_live_verified: false, process_live_verified: true,
    };
    let modify = |flags: u32| ParsedShellTrayEvent {
        dw_message: NIM_MODIFY.0, cb_size: 956, hwnd: live.0 as isize, uid: 2, flags,
        callback_message: 0x1772, hicon: 0x9999, tooltip: Some("clash-verge".into()),
        dw_state: None, dw_state_mask: None, version: None, guid: None,
    };

    // Explorer answers 0 (accepted = false): WITH an icon the update is adopted.
    let mut state = empty_tray_state_for_test();
    state.cached_nis_items.push(nis_meta.clone());
    state.rebuild_and_commit(false, false, false).expect("seed commit");
    let committed = state
        .upsert_from_proxy(&modify(NIF_ICON_FLAG), Some(TrayIconFrame::Visible(icon_b.clone())), exe.into(), false)
        .expect("icon-bearing NIM_MODIFY must be adopted even when Explorer rejects it");
    let row = committed.iter().find(|e| e.exe_name == exe).expect("row");
    assert_eq!(row.icon.as_ref().map(|i| i.pixels.clone()), Some(icon_b.pixels.clone()), "the live icon replaces the stale registry snapshot");
    assert_eq!(row.hwnd, live.0 as isize, "the registry seed merged into the adopted live record");

    // WITHOUT an icon and rejected by Explorer: dropped (the app will re-send NIM_ADD).
    let mut state2 = empty_tray_state_for_test();
    state2.cached_nis_items.push(nis_meta);
    state2.rebuild_and_commit(false, false, false).expect("seed commit 2");
    assert!(state2.upsert_from_proxy(&modify(NIF_TIP_FLAG), None, exe.into(), false).is_none());

    unsafe { let _ = DestroyWindow(live); }
}
