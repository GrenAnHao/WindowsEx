use super::*;

#[test]
fn known_folder_notify_icon_path_resolution() {
    let clash = resolve_notify_icon_exe_path(
        r"{6D809377-6AF0-444B-8957-A3773F02200E}\Clash Verge\clash-verge.exe",
    );
    let clash_lower = clash.to_string_lossy().to_lowercase();
    assert!(clash_lower.ends_with(r"\clash verge\clash-verge.exe"));
    assert!(clash_lower.contains("program files"));

    let x86 = resolve_notify_icon_exe_path(
        r"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Steam\steam.exe",
    );
    let x86_lower = x86.to_string_lossy().to_lowercase();
    assert!(x86_lower.ends_with(r"\steam\steam.exe"));

    let sys32 = resolve_notify_icon_exe_path(
        r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\SecurityHealthSystray.exe",
    );
    assert!(
        sys32
            .to_string_lossy()
            .to_lowercase()
            .ends_with(r"\system32\securityhealthsystray.exe")
    );

    let win = resolve_notify_icon_exe_path(
        r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\explorer.exe",
    );
    assert!(
        win.to_string_lossy()
            .to_lowercase()
            .ends_with(r"\windows\explorer.exe")
    );

    let direct = resolve_notify_icon_exe_path(r"C:\Tools\Everything\Everything.exe");
    assert_eq!(direct, PathBuf::from(r"C:\Tools\Everything\Everything.exe"));
}

#[test]
fn tray_helper_window_classifier_maps_tao_and_native_classes() {
    assert_eq!(
        classify_tray_helper_window("tray_icon_window", true, false, 0, 0),
        Some((100, TAO_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("tao_event_loop", true, false, 0, 0),
        Some((88, TAO_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("Electron_SystemTrayWindow", false, false, 0, 0),
        Some((98, ELECTRON_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("Qt652QWindowToolSaveBits", false, false, 0, 0),
        Some((96, QT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("QTrayIconMessageWindowClass", false, false, 0, 0),
        Some((96, QT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("WindowsForms10.Window.8.app.0.1", false, false, 0, 0),
        Some((92, WINFORMS_TRAY_CALLBACK_MSG))
    );
    // Visible WinForms top-level app window must NOT be misclassified as a tray helper.
    assert_eq!(
        classify_tray_helper_window("WindowsForms10.Window.8.app.0.1", false, true, 800, 600),
        None
    );
    assert_eq!(
        classify_tray_helper_window("vguiPopupWindow", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("EVERYTHING_TASKBAR_NOTIFICATION", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("HipsTray", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("HRTrayWnd", false, false, 0, 0),
        Some((95, DEFAULT_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("WUIconClass", false, false, 0, 0),
        Some((97, WU_TRAY_CALLBACK_MSG))
    );
    assert_eq!(
        classify_tray_helper_window("MSCTFIME UI", true, false, 0, 0),
        None
    );
}

#[test]
fn tray_helper_selection_prefers_dedicated_message_window_over_ime_and_chrome() {
    let mut win_map = HashMap::new();
    win_map.insert(
        777u32,
        vec![
            CandidateWindow {
                hwnd: 0x1001,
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
                hwnd: 0x1002,
                class_name: "Chrome_WidgetWin_1".into(),
                is_message_only: false,
                is_visible: true,
                is_iconic: false,
                has_owner: false,
                has_title: true,
                ex_style: 0,
                width: 1200,
                height: 800,
            },
            CandidateWindow {
                hwnd: 0x1003,
                class_name: "tray_icon_window".into(),
                is_message_only: true,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: false,
                ex_style: 0,
                width: 0,
                height: 0,
            },
        ],
    );

    let owner = select_best_tray_helper_candidate(
        &[777],
        9,
        ExplorerRectProbeResult::RegisteredInOverflow,
        &win_map,
    )
    .expect("should pick dedicated tray_icon_window");
    assert_eq!(owner.hwnd, 0x1003);
    assert_eq!(owner.uid, 9);
    assert_eq!(owner.callback_message, TAO_TRAY_CALLBACK_MSG);
    assert!(owner.rect_probe.is_registered());
}

#[test]
fn strict_live_only_keeps_proven_live_and_rejects_ghost_registry_entries() {
    let make_meta = |id: &str,
                     hwnd: isize,
                     is_promoted: bool,
                     explicit_reg_promoted: Option<bool>,
                     rect: bool,
                     uia: bool,
                     helper: bool,
                     dedicated: bool,
                     has_snapshot: bool| {
        NisItemMeta {
            is_promoted,
            explicit_reg_promoted,
            ui_order: None,
            rect_verified: rect,
            uia_verified: uia,
            helper_verified: helper,
            dedicated_tray_verified: dedicated,
            has_icon_snapshot: has_snapshot,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: false,
            entry: TrayIconEntry {
                id: id.into(),
                hwnd,
                uid: 1,
                callback_message: 0,
                version: 0,
                exe_name: format!(r"C:\Apps\{id}.exe"),
                tooltip: id.into(),
                icon: None,
                guid: None,
                is_visible: true,
                is_promoted,
                ..Default::default()
            },
        }
    };

    let elevated_rect = make_meta("argus-admin", 0, true, Some(true), true, false, false, false, true);
    let uia_only = make_meta("HipsTray", 0, false, Some(false), false, true, false, false, true);
    let overflow_helper = make_meta("PixPin", 0x2000, false, None, false, false, true, false, true);
    let popblock_helper = make_meta("PopBlock", 0x2001, false, None, false, false, true, false, true);
    let clash_helper = make_meta("clash-verge", 0x2002, true, Some(true), false, false, true, false, true);
    let soda_helper = make_meta("SodaMusic", 0x2003, false, None, false, false, true, false, true);
    let antigravity_helper = make_meta("Antigravity", 0x2004, false, None, false, false, true, false, true);
    let rav_dedicated = make_meta("RAVCpl64", 0x2005, false, None, false, false, false, true, true);
    let lghub_dedicated = make_meta("lghub_system_tray", 0x2006, false, None, false, false, false, true, true);
    let promoted_desktop = make_meta("CustomPinnedApp", 0x2007, true, Some(true), false, false, false, false, true);
    let ghost_office = make_meta("OfficeClickToRun", 0x3000, true, Some(true), false, false, false, false, false);
    let ghost_arp = make_meta("ARPProtection", 0x3001, false, None, false, false, false, false, true);
    let ghost_generic = make_meta("RandomBackgroundSvc", 0x3002, false, None, false, false, false, false, true);

    assert!(should_include_unmatched_nis_item(true, false, false, &elevated_rect));
    assert!(should_include_unmatched_nis_item(true, false, false, &uia_only));
    assert!(should_include_unmatched_nis_item(true, true, false, &elevated_rect));
    assert!(should_include_unmatched_nis_item(true, true, false, &uia_only));
    // When tap is NOT authoritative (`tap_authoritative == false`, e.g. degraded / TaskbarCreated
    // grace), helper classes and dedicated tray executables are admitted as fallback.
    assert!(should_include_unmatched_nis_item(true, false, false, &overflow_helper));
    assert!(should_include_unmatched_nis_item(true, false, false, &popblock_helper));
    assert!(should_include_unmatched_nis_item(true, false, false, &clash_helper));
    assert!(should_include_unmatched_nis_item(true, false, false, &soda_helper));
    assert!(should_include_unmatched_nis_item(true, false, false, &antigravity_helper));
    assert!(should_include_unmatched_nis_item(true, false, false, &rav_dedicated));
    assert!(should_include_unmatched_nis_item(true, false, false, &lghub_dedicated));
    assert!(should_include_unmatched_nis_item(true, false, false, &promoted_desktop));
    // Once tap is authoritative (`tap_authoritative == true` after grace), unmatched registry
    // rows lacking Explorer rect/UIA proof are rejected unless `reregister_useless == true`.
    assert!(!should_include_unmatched_nis_item(true, true, false, &overflow_helper));
    assert!(!should_include_unmatched_nis_item(true, true, false, &popblock_helper));
    assert!(!should_include_unmatched_nis_item(true, true, false, &clash_helper));
    assert!(!should_include_unmatched_nis_item(true, true, false, &soda_helper));
    assert!(!should_include_unmatched_nis_item(true, true, false, &antigravity_helper));
    assert!(!should_include_unmatched_nis_item(true, true, false, &rav_dedicated));
    assert!(!should_include_unmatched_nis_item(true, true, false, &lghub_dedicated));
    assert!(!should_include_unmatched_nis_item(true, true, false, &promoted_desktop));
    let mut process_live_ghost = make_meta("AMDInstallManager", 0x2008, false, None, false, false, false, false, true);
    process_live_ghost.process_live_verified = true;
    assert!(should_include_unmatched_nis_item(true, false, false, &process_live_ghost));
    assert!(!should_include_unmatched_nis_item(true, true, false, &process_live_ghost));
    // Apps known to ignore `TaskbarCreated` (`reregister_useless == true`) keep heuristic fallback.
    assert!(should_include_unmatched_nis_item(true, true, true, &lghub_dedicated));
    assert!(should_include_unmatched_nis_item(true, true, true, &process_live_ghost));
    assert!(!should_include_unmatched_nis_item(true, true, true, &ghost_arp));
    // Ghosts: OfficeClickToRun (even if promoted without live rect/UIA), ARPProtection
    // (HideTray + non-authoritative class), and unpromoted generic background helpers.
    assert!(!should_include_unmatched_nis_item(true, false, false, &ghost_office));
    assert!(!should_include_unmatched_nis_item(true, true, false, &ghost_office));
    assert!(!should_include_unmatched_nis_item(true, false, false, &ghost_arp));
    assert!(!should_include_unmatched_nis_item(true, true, false, &ghost_arp));
    assert!(!should_include_unmatched_nis_item(true, false, false, &ghost_generic));
    assert!(!should_include_unmatched_nis_item(true, true, false, &ghost_generic));
    assert!(should_include_unmatched_nis_item(false, false, false, &ghost_generic));
}

#[test]
fn framework_tray_helper_classes_resolve_exact_callback_and_version() {
    let qt6 = classify_tray_helper_window_meta(
        "Qt653QTrayIconMessageWindowClass",
        false,
        false,
        0,
        0,
    )
    .expect("Qt6 tray helper class");
    assert_eq!(qt6.1, QT_TRAY_CALLBACK_MSG);
    assert_eq!(qt6.1, 0x8065);
    assert_eq!(qt6.2, NOTIFYICON_VERSION_4);
    assert!(qt6.3);

    let chromium =
        classify_tray_helper_window_meta("Chrome_StatusTrayWindow", false, false, 0, 0)
            .expect("Chromium tray class");
    assert_eq!(chromium.1, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(chromium.1, 0x8001);
    assert!(chromium.3);

    let awt = classify_tray_helper_window_meta("SunAwtToolkit", false, false, 0, 0)
        .expect("AWT tray class");
    assert_eq!(awt.1, AWT_TRAY_CALLBACK_MSG);
    assert_eq!(awt.1, 0x0B33);
    assert!(awt.3);

    let tao = classify_tray_helper_window_meta("tray_icon_window", false, false, 0, 0)
        .expect("tao tray class");
    assert_eq!(tao.1, TAO_TRAY_CALLBACK_MSG);
    assert!(tao.3);

    let wpf = classify_tray_helper_window_meta("WPFTaskbarIcon_abc", false, false, 0, 0)
        .expect("WPF TaskbarIcon");
    assert_eq!(wpf.2, NOTIFYICON_VERSION_4);
    assert!(wpf.3);

    let generic = classify_tray_helper_window_meta("CustomHiddenWnd", false, false, 0, 0)
        .expect("generic 0x0 helper");
    assert_eq!(generic.1, DEFAULT_TRAY_CALLBACK_MSG);
    assert!(!generic.3);
}

#[test]
fn electron_sciter_huorong_and_winforms_classes_resolve_accurate_protocols() {
    let electron_host = classify_tray_helper_window_meta(
        "Electron_NotifyIconHostWindow",
        true,
        false,
        0,
        0,
    )
    .expect("Electron NotifyIconHostWindow");
    assert_eq!(electron_host.1, CHROMIUM_TRAY_CALLBACK_MSG);
    assert_eq!(electron_host.1, 0x8001);
    assert!(electron_host.3);

    let sciter =
        classify_tray_helper_window_meta("SciterTrayCallback", false, false, 0, 0)
            .expect("SciterTrayCallback");
    assert_eq!(sciter.1, SCITER_TRAY_CALLBACK_MSG);
    assert_eq!(sciter.1, 0x0FC6);
    assert!(sciter.3);

    let hr_main = classify_tray_helper_window_meta("HRMAINTRAY", false, false, 0, 0)
        .expect("Huorong HRMAINTRAY");
    let expected_hr = unsafe { RegisterWindowMessageW(w!("WM_HRMAINTRAY")) };
    assert_eq!(hr_main.1, expected_hr);
    assert!(hr_main.3);

    let jb_tray =
        classify_tray_helper_window_meta("TRAY", false, false, 0, 0).expect("JetBrains TRAY");
    assert_eq!(jb_tray.1, DEFAULT_TRAY_CALLBACK_MSG);
    assert!(jb_tray.3);

    let winforms = classify_tray_helper_window_meta(
        "WindowsForms10.Window.8.app.0.1",
        false,
        false,
        0,
        0,
    )
    .expect("WinForms helper");
    assert_eq!(winforms.1, WINFORMS_TRAY_CALLBACK_MSG);
    assert!(
        !winforms.3,
        "WinForms 0x0 ParkingWindow must not be marked authoritative without rect/UIA proof"
    );

    let wu = classify_tray_helper_window_meta("WUIconClass", false, false, 0, 0)
        .expect("Windows Update WUIconClass");
    assert_eq!(wu, (97, WU_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_4, true));
    assert_eq!(wu.1, WM_USER + 3);
}

#[test]
fn wu_icon_class_selected_over_plumbing_and_generic_windows() {
    let mut win_map = HashMap::new();
    win_map.insert(
        25328u32,
        vec![
            CandidateWindow {
                hwnd: 0x1001,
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
                hwnd: 0x1002,
                class_name: "SomeGenericHiddenWindow".into(),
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
                hwnd: 0x1003,
                class_name: "WUIconClass".into(),
                is_message_only: false,
                is_visible: false,
                is_iconic: false,
                has_owner: false,
                has_title: false,
                ex_style: 0,
                width: 0,
                height: 0,
            },
        ],
    );
    let owner = select_best_tray_helper_candidate(
        &[25328],
        0,
        ExplorerRectProbeResult::RegisteredInOverflow,
        &win_map,
    )
    .expect("WUIconClass owner must be selected");
    assert_eq!(owner.hwnd, 0x1003);
    assert_eq!(owner.callback_message, WU_TRAY_CALLBACK_MSG);
    assert_eq!(owner.version, NOTIFYICON_VERSION_4);
    assert!(owner.authoritative_class);
}

#[test]
fn win11_explorer_rect_size_probe_recognizes_s_false_overflow_sentinel() {
    assert_eq!(
        classify_explorer_rect_size_lresult(false, 0x0018_0018),
        ExplorerRectSizeProbe::NotRegistered
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, 0),
        ExplorerRectSizeProbe::NotRegistered
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, (-1isize) as usize),
        ExplorerRectSizeProbe::NotRegistered
    );
    // Critical Win11 `shell32!Shell_NotifyIconGetRect` (`RVA 0x1e1e10`) contract:
    // `0x0000_0000_FFFF_FFFF` (`u32::MAX as usize`) means `S_FALSE` (live registered icon
    // collapsed in overflow / hidden taskbar), NOT failure!
    assert_eq!(
        classify_explorer_rect_size_lresult(true, u32::MAX as usize),
        ExplorerRectSizeProbe::CollapsedInOverflow
    );
    assert_eq!(
        classify_explorer_rect_size_lresult(true, (24usize << 16) | 32usize),
        ExplorerRectSizeProbe::VisibleSize {
            width: 32,
            height: 24,
        }
    );
}

#[test]
fn process_session_check_rejects_session0_and_inaccessible_system_services() {
    assert!(!process_matches_desktop_session(Some(1), None));
    assert!(!process_matches_desktop_session(Some(1), Some(0)));
    assert!(!process_matches_desktop_session(Some(1), Some(2)));
    assert!(process_matches_desktop_session(Some(1), Some(1)));
    assert!(process_matches_desktop_session(None, None));
    assert!(process_matches_desktop_session(Some(0), None));

    // Live kernel verification: our own process belongs to our desktop session, whereas
    // Session-0 SYSTEM (PID 4) must be rejected when our desktop session is non-zero.
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();
    assert!(is_pid_in_current_desktop_session(self_pid, self_session));
    if self_session.is_some() {
        assert!(
            !is_pid_in_current_desktop_session(4, self_session),
            "Session-0 SYSTEM PID 4 must never be admitted as a desktop session process"
        );
    }
}

#[test]
fn win11_ui_order_list_and_show_all_flags_resolve_accurately() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&13309770545632320373u64.to_le_bytes());
    bytes.extend_from_slice(&11836355296814141481u64.to_le_bytes());
    bytes.extend_from_slice(&13309770545632320373u64.to_le_bytes()); // duplicate keeps first slot
    bytes.extend_from_slice(&[0xAA, 0xBB, 0xCC]); // trailing partial bytes ignored

    let order = parse_notify_icon_ui_order_list(&bytes);
    assert_eq!(order.len(), 2);
    assert_eq!(order.get("13309770545632320373"), Some(&0));
    assert_eq!(order.get("11836355296814141481"), Some(&1));

    assert!(resolve_windows_show_all_tray_icons(Some(0), None));
    assert!(resolve_windows_show_all_tray_icons(Some(1), Some(0)));
    assert!(!resolve_windows_show_all_tray_icons(Some(1), None));
    assert!(!resolve_windows_show_all_tray_icons(None, Some(1)));
    assert!(!resolve_windows_show_all_tray_icons(None, None));
}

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
    assert_eq!(default_tooltip_for_explorer_guid_locale(ExplorerAllowlistedTrayGuid::Bluetooth, SystemLocale::ZhTw), "藍牙");
    assert_eq!(default_tooltip_for_explorer_guid_locale(ExplorerAllowlistedTrayGuid::Bluetooth, SystemLocale::ZhHk), "藍牙");
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, true), "安全删除硬件");
    assert_eq!(default_tooltip_for_explorer_guid(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, false), "Safely Remove Hardware");
    assert_eq!(default_tooltip_for_explorer_guid_locale(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::ZhTw), "安全地移除硬體");
    assert_eq!(default_tooltip_for_explorer_guid_locale(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::ZhHk), "安全地移除硬件");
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
    assert!(!should_include_unmatched_nis_item(true, false, false, &usb_ghost));
    assert!(!should_include_unmatched_nis_item(true, true, false, &usb_ghost));
    assert!(!should_include_unmatched_nis_item(false, false, false, &usb_ghost));
    assert!(should_include_unmatched_nis_item(true, false, false, &usb_live_rect));
    assert!(should_include_unmatched_nis_item(true, true, false, &usb_live_rect));
    assert!(should_include_unmatched_nis_item(true, false, false, &usb_live_uia));
    assert!(should_include_unmatched_nis_item(true, true, false, &usb_live_uia));

    let bt_disabled = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, false, false, false);
    let bt_hwnd_live = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, false, false, true);
    let bt_rect_live = make_explorer_meta(ExplorerAllowlistedTrayGuid::Bluetooth, true, false, false);
    assert!(!should_include_unmatched_nis_item(true, false, false, &bt_disabled));
    assert!(!should_include_unmatched_nis_item(true, true, false, &bt_disabled));
    assert!(should_include_unmatched_nis_item(true, false, false, &bt_hwnd_live));
    assert!(should_include_unmatched_nis_item(true, true, false, &bt_hwnd_live));
    assert!(should_include_unmatched_nis_item(true, false, false, &bt_rect_live));
    assert!(should_include_unmatched_nis_item(true, true, false, &bt_rect_live));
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
        !should_include_unmatched_nis_item(true, false, false, &arp_helper_ghost),
        "ARPProtection.exe must be rejected even with helper_verified=true when HideTray (!rect && !uia)"
    );
    assert!(
        !should_include_unmatched_nis_item(true, true, false, &arp_helper_ghost),
        "ARPProtection.exe must stay rejected without rect/UIA proof when tap is authoritative"
    );
    arp_helper_ghost.rect_verified = true;
    assert!(
        should_include_unmatched_nis_item(true, false, false, &arp_helper_ghost),
        "ARPProtection.exe IS admitted once HideTray is turned off and Explorer rect_verified=true"
    );
    assert!(
        should_include_unmatched_nis_item(true, true, false, &arp_helper_ghost),
        "ARPProtection.exe IS admitted once HideTray is turned off even when tap is authoritative"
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
        let inc_fallback = should_include_unmatched_nis_item(true, false, false, m);
        let inc_tap = should_include_unmatched_nis_item(true, true, false, m);
        eprintln!(
            "  SCAN_ITEM inc_fb={} inc_tap={} ord={:?} promo={} exp_p={:?} rect={} uia={} helper={} ded={} snap={} bt={} icon={} hwnd=0x{:x} uid={} id={} exe={}",
            inc_fallback,
            inc_tap,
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
