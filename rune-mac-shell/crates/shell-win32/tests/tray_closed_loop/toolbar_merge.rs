use super::*;
use crate::common::*;

#[test]
fn tray_three_container_merge_dedups_by_hwnd_uid_and_only_drops_dead_buttons() {
    let reg_records = vec![
        NotifyIconRegRecord {
            subkey_name: "1001".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\WeChat\WeChat.exe"),
            uid: Some(1),
            icon_guid: Some("11111111-2222-3333-4444-555555555555".into()),
            is_promoted: false,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "1002".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\TempHelper\helper.exe"),
            uid: Some(7),
            icon_guid: None,
            is_promoted: true,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "1003".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\Steam\steam.exe"),
            uid: Some(10),
            icon_guid: None,
            is_promoted: false,
            initial_tooltip: String::new(),
        },
    ];

    let raw = vec![
        // Overflow copy of (0x100, 1) with rich tooltip & icon
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x100,
            uid: 1,
            callback_message: 0x0401,
            version: NOTIFYICON_VERSION_4,
            hicon: 0xAA01,
            tooltip: "WeChat".into(),
            exe_path: r"C:\Apps\WeChat\WeChat.exe".into(),
            guid: None,
            tb_state: 0x04, // TBSTATE_ENABLED
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: Some(dummy_icon()),
        },
        // Duplicate (0x100, 1) in Container 1 (`SysPagerPromoted`) with sparse fields:
        // must merge into 1 item, upgrade container to SysPagerPromoted, retain tooltip & icon,
        // enrich GUID from registry, and default to is_promoted = true!
        RawToolbarTrayItem {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x100,
            uid: 1,
            callback_message: 0,
            version: 0,
            hicon: 0,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Container 2 (`TrayNotifyDirect`) item whose registry record has `IsPromoted == 1`
        RawToolbarTrayItem {
            container: TrayToolbarContainer::TrayNotifyDirect,
            owner_hwnd: 0x200,
            uid: 7,
            callback_message: 0x8001,
            version: NOTIFYICON_VERSION_3,
            hicon: 0xBB02,
            tooltip: "Temp Helper".into(),
            exe_path: r"C:\Apps\TempHelper\helper.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Container 3 (`OverflowWindow`) surviving item -> Collapsible (`is_promoted == false`, `is_visible == true`)
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x300,
            uid: 10,
            callback_message: 0x0401,
            version: 0,
            hicon: 0xCC03,
            tooltip: "Steam".into(),
            exe_path: r"C:\Apps\Steam\steam.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Same owner_hwnd as Steam (0x300) but DIFFERENT uID (11) -> MUST NOT dedup with (0x300, 10)
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x300,
            uid: 11,
            callback_message: 0x0401,
            version: 0,
            hicon: 0xCC04,
            tooltip: "Steam Secondary".into(),
            exe_path: r"C:\Apps\Steam\steam.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Dropped: third-party button flagged TBSTATE_HIDDEN (`0x08`) in the ONLY container it
        // appears in — a NIS_HIDDEN helper registration (WeChat / NVIDIA secondary icon) that
        // Explorer never renders. Keeping it was the root cause of duplicate tray icons.
        RawToolbarTrayItem {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x400,
            uid: 1,
            callback_message: 0x0401,
            version: 0,
            hicon: 0xDD01,
            tooltip: "Hidden helper (everywhere)".into(),
            exe_path: r"C:\Apps\Hidden\hidden.exe".into(),
            guid: None,
            tb_state: TBSTATE_HIDDEN_FLAG | 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Survivor 4: the same (0x600, 1) is hidden in SysPagerPromoted but VISIBLE in the
        // overflow container -> "visible in at least one container" => kept, folded state visible.
        RawToolbarTrayItem {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x600,
            uid: 1,
            callback_message: 0x0401,
            version: 0,
            hicon: 0,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            tb_state: TBSTATE_HIDDEN_FLAG | 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x600,
            uid: 1,
            callback_message: 0x0601,
            version: 0,
            hicon: 0xDD02,
            tooltip: "Hidden here, visible there".into(),
            exe_path: r"C:\Apps\Visible\visible.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: Some(dummy_icon()),
        },
        // Zombie 2: dead HWND (`!IsWindow`) -> must be filtered out
        RawToolbarTrayItem {
            container: TrayToolbarContainer::TrayNotifyDirect,
            owner_hwnd: 0x500,
            uid: 2,
            callback_message: 0x0401,
            version: 0,
            hicon: 0xEE01,
            tooltip: "Dead HWND Zombie".into(),
            exe_path: r"C:\Apps\Dead\dead.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: false,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Zombie 3: null owner_hwnd -> must be filtered out
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0,
            uid: 3,
            callback_message: 0x0401,
            version: 0,
            hicon: 0,
            tooltip: "Null HWND".into(),
            exe_path: String::new(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
    ];

    let merged: Vec<MergedToolbarTrayItem> = merge_toolbar_tray_items(raw, &reg_records);
    assert_eq!(
        merged.len(),
        5,
        "expected 5 surviving deduplicated items: (0x400, 1) hidden in every container is dropped"
    );
    assert!(
        !merged.iter().any(|m| m.owner_hwnd == 0x400),
        "a button hidden in ALL containers must never survive the merge"
    );

    let wechat = &merged[0];
    assert_eq!(wechat.owner_hwnd, 0x100);
    assert_eq!(wechat.uid, 1);
    assert_eq!(wechat.container, TrayToolbarContainer::SysPagerPromoted);
    assert_eq!(wechat.callback_message, 0x0401);
    assert_eq!(wechat.version, NOTIFYICON_VERSION_4);
    assert_eq!(wechat.hicon, 0xAA01);
    assert_eq!(wechat.tooltip, "WeChat");
    assert!(wechat.icon.is_some());
    assert_eq!(
        wechat.guid.as_deref(),
        Some("11111111-2222-3333-4444-555555555555")
    );
    assert!(
        wechat.is_promoted,
        "SysPagerPromoted item must default to Pinned even if registry IsPromoted == 0"
    );

    let temp_helper = &merged[1];
    assert_eq!(temp_helper.container, TrayToolbarContainer::TrayNotifyDirect);
    assert!(
        temp_helper.is_promoted,
        "TrayNotifyDirect item matching registry IsPromoted == 1 must default to Pinned"
    );

    let steam = &merged[2];
    assert_eq!(steam.container, TrayToolbarContainer::OverflowWindow);
    assert!(!steam.is_promoted, "OverflowWindow item must default to Collapsible");
    let steam_entry = steam.to_tray_entry();
    assert!(
        steam_entry.is_visible,
        "OverflowWindow surviving button must remain visible (not dropped) for Collapsible zone"
    );

    let steam2 = &merged[3];
    assert_eq!((steam2.owner_hwnd, steam2.uid), (0x300, 11));
    assert!(!steam2.is_promoted);

    let half_hidden = &merged[4];
    assert_eq!((half_hidden.owner_hwnd, half_hidden.uid), (0x600, 1));
    assert_eq!(half_hidden.hicon, 0xDD02);
    assert_eq!(half_hidden.callback_message, 0x0601);
    assert!(
        !half_hidden.is_tb_hidden(),
        "a later hidden twin must never clobber the visible record's folded state"
    );
    assert!(
        half_hidden.icon.is_some(),
        "enrichment keeps the richer record's icon"
    );
}


#[test]
fn tray_classifier_keeps_third_party_hidden_buttons_and_filters_only_authoritative_reasons() {
    use shell_win32::tray::{
        NIS_HIDDEN_FLAG, TrayButtonFacts, TrayFilterReason, classify_toolbar_tray_button,
    };

    let keep = |facts: &TrayButtonFacts<'_>| {
        assert_eq!(classify_toolbar_tray_button(facts), None, "must be kept: {facts:?}")
    };
    let drop_is = |facts: &TrayButtonFacts<'_>, want: TrayFilterReason| {
        assert_eq!(
            classify_toolbar_tray_button(facts),
            Some(want),
            "must be filtered with {want:?}: {facts:?}"
        )
    };
    let live = |hwnd_valid: bool, fs_state: u8, dw_state: u32, h_icon: isize| TrayButtonFacts {
        hwnd_valid,
        owner_hwnd: 0x100,
        fs_state,
        dw_state,
        h_icon,
        ..Default::default()
    };

    // 1. Structural zombies.
    drop_is(&live(false, 0x04, 0, 0x1), TrayFilterReason::DeadOwnerHwnd);
    drop_is(
        &TrayButtonFacts {
            owner_hwnd: 0,
            ..live(true, 0x04, 0, 0x1)
        },
        TrayFilterReason::NullOwnerHwnd,
    );
    // 2. Only NIS_HIDDEN (dw_state & 0x01) is an authoritative app-hide signal.
    drop_is(&live(true, 0x04, NIS_HIDDEN_FLAG, 0x1), TrayFilterReason::NisHidden);
    // 3. Empty placeholder: no icon AND TBSTATE_HIDDEN.
    drop_is(
        &live(true, TBSTATE_HIDDEN_FLAG, 0, 0),
        TrayFilterReason::EmptyPlaceholderSlot,
    );
    // hIcon == 0 without TBSTATE_HIDDEN is NOT an empty slot (icon may arrive via NIM_MODIFY).
    keep(&live(true, 0x04, 0, 0));
    // 4. Our own shell.
    drop_is(
        &TrayButtonFacts {
            is_self_shell_app: true,
            ..live(true, 0x04, 0, 0x1)
        },
        TrayFilterReason::SelfShellApp,
    );
    // 5. Explorer-owned internals (already rendered by our native status area).
    drop_is(
        &TrayButtonFacts {
            is_explorer_owner: true,
            ..live(true, TBSTATE_HIDDEN_FLAG, 0, 0x1)
        },
        TrayFilterReason::ExplorerInternalHidden,
    );
    drop_is(
        &TrayButtonFacts {
            is_explorer_owner: true,
            ..live(true, 0x04, 0, 0x1)
        },
        TrayFilterReason::ExplorerChrome,
    );
    keep(&TrayButtonFacts {
        is_explorer_owner: true,
        is_bluetooth: true,
        reg_guid: Some("6da68f06-00f1-4e6e-8158-7f1ffd4f9db9"),
        ..live(true, TBSTATE_HIDDEN_FLAG, 0, 0x1)
    });
    keep(&TrayButtonFacts {
        is_explorer_owner: true,
        is_security_center: true,
        ..live(true, TBSTATE_HIDDEN_FLAG, 0, 0x1)
    });
    // 6. Regression for the real-machine loss: EVERY third-party button survives regardless of
    //    TBSTATE_HIDDEN as long as NIS_HIDDEN is clear (Clash Verge / 火绒 / 汽水音乐 / 罗技 G HUB /
    //    Realtek 喇叭 ...). hIcon == 0 without TBSTATE_HIDDEN is still kept (late NIM_MODIFY icon).
    keep(&live(true, TBSTATE_HIDDEN_FLAG | 0x04, 0, 0x2A));
    keep(&live(true, 0x04, 0, 0x2A));
    keep(&live(true, 0x04, 0, 0));
    // NIS_HIDDEN still wins over everything else for third-party apps.
    drop_is(
        &live(true, TBSTATE_HIDDEN_FLAG | 0x04, NIS_HIDDEN_FLAG, 0x2A),
        TrayFilterReason::NisHidden,
    );
}


#[test]
fn tray_security_center_and_bluetooth_hints_match_zh_and_en_identities() {
    use shell_win32::tray::{is_bluetooth_hint, is_security_center_hint};
    assert!(is_security_center_hint("Windows Security", "", ""));
    assert!(is_security_center_hint("", "", "securityhealthsystray.exe"));
    assert!(is_security_center_hint("安全中心", "HipsTrayWnd", "hipstray.exe"));
    assert!(!is_security_center_hint("Clash Verge", "Clash Verge Window", "clash-verge.exe"));
    assert!(is_bluetooth_hint("蓝牙", ""));
    assert!(is_bluetooth_hint("", "BluetoothNotificationAreaIconWindowClass"));
    assert!(!is_bluetooth_hint("Realtek Audio", "RAVCpl64"));
}


#[test]
fn tray_owner_hwnd_normalization_truncates_wow64_and_sign_extension_garbage() {
    use shell_win32::tray::normalize_tray_owner_hwnd;
    assert_eq!(normalize_tray_owner_hwnd(0x0000_0000_0001_2345), 0x1_2345);
    assert_eq!(normalize_tray_owner_hwnd(0xFFFF_FFFF_8010_1234), 0x8010_1234_usize as isize);
    assert_eq!(normalize_tray_owner_hwnd(0x0000_0001_0002_0003), 0x0002_0003);
    assert_eq!(normalize_tray_owner_hwnd(0), 0);
}


#[test]
fn tray_merge_prefers_non_hidden_record_with_real_hicon_and_reports_collisions() {
    use shell_win32::tray::{TrayToolbarContainer, merge_toolbar_tray_items_with_report};

    let raw = vec![
        // Overflow copy: hidden, no icon, sparse.
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x7FF,
            uid: 9,
            callback_message: 0,
            version: 0,
            hicon: 0,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            tb_state: TBSTATE_HIDDEN_FLAG,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        // Promoted copy: visible, real HICON, decoded pixels, full metadata -> must win.
        RawToolbarTrayItem {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x7FF,
            uid: 9,
            callback_message: 0x8001,
            version: 4,
            hicon: 0xBEEF,
            tooltip: "Clash Verge".into(),
            exe_path: r"C:\Program Files\Clash Verge\clash-verge.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: Some(dummy_icon()),
        },
        // Elevated sibling with EMPTY exe path must NOT collide with (0x7FF, 9) or (0x7FE, 9).
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x7FE,
            uid: 9,
            callback_message: 0x0401,
            version: 0,
            hicon: 0x1,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        RawToolbarTrayItem {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x7FD,
            uid: 9,
            callback_message: 0x0401,
            version: 0,
            hicon: 0x2,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
    ];
    let (merged, report) = merge_toolbar_tray_items_with_report(raw, &[]);
    assert_eq!(
        merged.len(),
        3,
        "siblings with empty exe_path and the same uid must never swallow each other"
    );
    let clash = &merged[0];
    assert_eq!((clash.owner_hwnd, clash.uid), (0x7FF, 9));
    assert_eq!(clash.hicon, 0xBEEF, "non-zero hIcon record must be preferred");
    assert!(clash.icon.is_some());
    assert_eq!(clash.callback_message, 0x8001);
    assert_eq!(clash.tooltip, "Clash Verge");
    assert!(!clash.is_tb_hidden(), "non-hidden record must win");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].preferred_source, Some(TrayToolbarContainer::SysPagerPromoted));
    assert_eq!(report[0].absorbed_from, vec![TrayToolbarContainer::SysPagerPromoted]);
}


#[test]
fn tray_default_is_promoted_source_and_multi_icon_registry_rules() {
    assert!(default_is_promoted_for_source(
        Some(TrayToolbarContainer::SysPagerPromoted),
        None
    ));
    assert!(default_is_promoted_for_source(
        Some(TrayToolbarContainer::SysPagerPromoted),
        Some(false)
    ));
    assert!(default_is_promoted_for_source(
        Some(TrayToolbarContainer::TrayNotifyDirect),
        Some(true)
    ));
    assert!(!default_is_promoted_for_source(
        Some(TrayToolbarContainer::TrayNotifyDirect),
        Some(false)
    ));
    assert!(!default_is_promoted_for_source(
        Some(TrayToolbarContainer::OverflowWindow),
        None
    ));
    assert!(!default_is_promoted_for_source(
        Some(TrayToolbarContainer::OverflowWindow),
        Some(false)
    ));
    assert!(default_is_promoted_for_source(
        Some(TrayToolbarContainer::OverflowWindow),
        Some(true)
    ));
    assert!(default_is_promoted_for_source(None, Some(true)));
    assert!(!default_is_promoted_for_source(None, Some(false)));

    // Multi-icon executable: UID 1 promoted, UID 2 collapsible -> must match each by (exe, UID)
    let reg = vec![
        NotifyIconRegRecord {
            subkey_name: "hr-1".into(),
            resolved_exe: PathBuf::from(r"C:\Program Files\Huorong\HipsTray.exe"),
            uid: Some(1),
            icon_guid: None,
            is_promoted: true,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "hr-2".into(),
            resolved_exe: PathBuf::from(r"C:\Program Files\Huorong\HipsTray.exe"),
            uid: Some(2),
            icon_guid: None,
            is_promoted: false,
            initial_tooltip: String::new(),
        },
    ];
    let raw = vec![
        RawToolbarTrayItem {
            container: TrayToolbarContainer::TrayNotifyDirect,
            owner_hwnd: 0x900,
            uid: 1,
            callback_message: 0x0401,
            version: 0,
            hicon: 1,
            tooltip: "Huorong Main".into(),
            exe_path: r"c:/program files/huorong/hipstray.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
        RawToolbarTrayItem {
            container: TrayToolbarContainer::TrayNotifyDirect,
            owner_hwnd: 0x900,
            uid: 2,
            callback_message: 0x0401,
            version: 0,
            hicon: 2,
            tooltip: "Huorong USB".into(),
            exe_path: r"C:\Program Files\Huorong\HipsTray.exe".into(),
            guid: None,
            tb_state: 0x04,
            hwnd_valid: true,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
            icon: None,
        },
    ];
    let merged = merge_toolbar_tray_items(raw, &reg);
    assert_eq!(merged.len(), 2);
    assert!(merged[0].is_promoted);
    assert!(!merged[1].is_promoted);
}

