//! Closed-loop unit & integration tests for Windows System Tray:
//! 1. 3-container (`SysPagerPromoted` + `TrayNotifyDirect` + `OverflowWindow`) merge, `(hwnd, uID)`
//!    deduplication, and `TBSTATE_HIDDEN` / invalid-HWND zombie filtering;
//! 2. `IsPromoted` & container-source initial partitioning rules;
//! 3. `TrayStableKey` precedence, normalization, and single-icon dynamic `uID` fallback;
//! 4. Dual-zone partitioning, cross-divider `Pinned <-> Collapsible` switching, same-zone reorder,
//!    and offline key preservation;
//! 5. `tray_layout.json` roundtrip, corruption recovery, atomic write, and async coalescing;
//! 6. `HKCU\Control Panel\NotifyIconSettings` `IsPromoted` subkey selector;
//! 7. Screen-anchor click parameter packing (`NIN_SELECT`, `WM_LBUTTONUP`, `WM_CONTEXTMENU`,
//!    `WM_RBUTTONUP`) across v0/v3/v4 and negative multi-monitor coordinates.

use std::path::PathBuf;
use std::time::Duration;

use shell_win32::tray::{
    BLANK_FRAME_HASH, MergedToolbarTrayItem, NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3,
    NotifyIconRegRecord, QT_TRAY_CALLBACK_MSG, RawToolbarSlotSample, RawToolbarTrayItem,
    TBSTATE_HIDDEN_FLAG, TRAY_BLINK_IDLE_CLEAR_MS, TRAY_BLINK_RECHECK_MS, TRAY_GHOST_HOLD_MS,
    TRAY_LAYOUT_SCHEMA_VERSION, TrayClickKind, TrayIconEntry, TrayIconFrame, TrayLayoutConfig,
    TrayLayoutStore, TrayScanner, TrayStableKey, TrayToolbarContainer, TrayZone,
    apply_tray_drag_reorder, apply_tray_zone_lists, classify_tray_helper_window,
    compute_tray_anchor_pt_phys, compute_tray_frame_hash, decode_tray_hicon_frame,
    decode_tray_layout_json, default_is_promoted_for_source, encode_tray_layout_json,
    enumerate_notify_icon_settings, flush_pending_tray_layout_writes, load_tray_layout_from_path,
    merge_toolbar_tray_items, pack_tray_click_messages_with_anchor, partition_tray_icons,
    rewrite_notify_icon_ui_order_list, save_tray_layout_atomic, save_tray_layout_to_path_async,
    select_notify_icon_reg_subkeys_for_sync, sync_tray_layout_with_windows,
};
use shell_win32::{IconRgba, ScreenRectPx};
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICON_VERSION_4};
use shell_win32::{TrayClickOutcome, forward_tray_click_at};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

fn make_entry(
    id: &str,
    hwnd: isize,
    uid: u32,
    exe_name: &str,
    guid: Option<&str>,
    is_promoted: bool,
) -> TrayIconEntry {
    TrayIconEntry {
        id: id.to_string(),
        hwnd,
        uid,
        callback_message: 0x0401,
        version: NOTIFYICON_VERSION_4,
        exe_name: exe_name.to_string(),
        tooltip: id.to_string(),
        icon: None,
        guid: guid.map(str::to_string),
        is_visible: true,
        is_promoted,
        ..Default::default()
    }
}

fn dummy_icon() -> IconRgba {
    IconRgba {
        width: 2,
        height: 2,
        pixels: vec![255u8; 16],
    }
}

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

#[test]
fn tray_stable_key_precedence_normalization_and_dynamic_uid_fallback() {
    // 1. GUID takes priority over exe + uID and normalizes braces/casing.
    let k_guid = TrayStableKey::from_parts(
        Some("{A1B2C3D4-E5F6-1234-5678-9ABCDEF01234}"),
        r"C:\Program Files\App\app.exe",
        42,
        None,
    );
    assert_eq!(k_guid.as_str(), "guid:a1b2c3d4-e5f6-1234-5678-9abcdef01234");
    assert!(k_guid.is_guid());
    assert_eq!(k_guid.exe_fallback_key(), None);
    assert_eq!(
        TrayStableKey::normalize_raw("{A1B2C3D4-E5F6-1234-5678-9ABCDEF01234}"),
        k_guid
    );

    // 2. Without GUID -> lowercase(exe_path)#uID, preserving `#` inside directory names.
    let k_exe = TrayStableKey::from_parts(None, r"C:/Dev/C#/MyTool.exe", 77, None);
    assert_eq!(k_exe.as_str(), r"c:\dev\c#\mytool.exe#77");
    assert!(!k_exe.is_guid());
    assert_eq!(k_exe.exe_fallback_key(), Some(r"c:\dev\c#\mytool.exe"));

    // 3. Single-tray-icon process dynamic uID fallback:
    //    Persisted config remembers `clash-verge.exe#1001` in Pinned at index 0.
    //    After reboot, live icon has dynamic `uID = 59200` and default `is_promoted = false`.
    let persisted = TrayLayoutConfig {
        schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
        pinned_keys: vec![
            r"C:\Program Files\Clash Verge\clash-verge.exe#1001".into(),
            "guid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
        ],
        collapsible_keys: vec![
            r"C:\Program Files\Huorong\HipsTray.exe#1".into(),
            r"C:\Program Files\Huorong\HipsTray.exe#2".into(),
        ],
        is_expanded: true,
    };

    let clash_rebooted = make_entry(
        "clash",
        0x101,
        59200,
        r"C:\Program Files\Clash Verge\clash-verge.exe",
        None,
        false,
    );
    let guid_app = make_entry(
        "guid-app",
        0x102,
        99,
        r"C:\Program Files\SomeApp\app.exe",
        Some("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"),
        false,
    );
    // Multi-icon process where BOTH icons got new dynamic uIDs (901, 902):
    // must NOT falsely collapse onto single-process fallback, keeping their default is_promoted.
    let hr_a = make_entry(
        "hr-a",
        0x103,
        901,
        r"C:\Program Files\Huorong\HipsTray.exe",
        None,
        true,
    );
    let hr_b = make_entry(
        "hr-b",
        0x104,
        902,
        r"C:\Program Files\Huorong\HipsTray.exe",
        None,
        false,
    );

    let part = partition_tray_icons(&[guid_app, clash_rebooted, hr_a, hr_b], &persisted);
    assert!(part.is_expanded);
    let pinned_ids: Vec<&str> = part.pinned.iter().map(|e| e.id.as_str()).collect();
    let collapsible_ids: Vec<&str> = part.collapsible.iter().map(|e| e.id.as_str()).collect();
    // Clash matched slot 0 via single-icon exe fallback, guid-app matched slot 1, hr-a appended as new pinned.
    assert_eq!(pinned_ids, vec!["clash", "guid-app", "hr-a"]);
    assert_eq!(collapsible_ids, vec!["hr-b"]);
    assert!(part.pinned.iter().all(|e| e.is_promoted));
    assert!(part.collapsible.iter().all(|e| !e.is_promoted));

    // 4. Exact match across zones runs BEFORE dynamic uID fallback.
    let exact_vs_fallback_cfg = TrayLayoutConfig {
        schema_version: 1,
        pinned_keys: vec![r"c:\apps\solo.exe#100".into()],
        collapsible_keys: vec![r"c:\apps\solo.exe#200".into()],
        is_expanded: false,
    };
    let solo_200 = make_entry("solo", 0x555, 200, r"C:\Apps\Solo.exe", None, true);
    let part2 = partition_tray_icons(&[solo_200], &exact_vs_fallback_cfg);
    assert!(part2.pinned.is_empty());
    assert_eq!(part2.collapsible.len(), 1);
    assert_eq!(part2.collapsible[0].id, "solo");
}

#[test]
fn tray_cross_divider_switch_same_zone_reorder_empty_zone_and_offline_preservation() {
    let live = vec![
        make_entry("c1", 0x1, 1, r"C:\Apps\C1.exe", None, false),
        make_entry("c2", 0x2, 2, r"C:\Apps\C2.exe", None, false),
        make_entry("p1", 0x3, 3, r"C:\Apps\P1.exe", None, true),
        make_entry("p2", 0x4, 4, r"C:\Apps\P2.exe", None, true),
    ];

    let initial_cfg = TrayLayoutConfig {
        schema_version: 1,
        pinned_keys: vec![
            r"c:\apps\offline-pinned.exe#99".into(),
            r"c:\apps\p1.exe#3".into(),
            r"c:\apps\p2.exe#4".into(),
        ],
        collapsible_keys: vec![
            r"c:\apps\c1.exe#1".into(),
            r"c:\apps\c2.exe#2".into(),
            r"c:\apps\offline-hidden.exe#88".into(),
        ],
        is_expanded: true,
    };

    // 1. Cross-divider drag: `c1` (Collapsible) -> `Pinned` at index 0 (before `p1`).
    let step1 = apply_tray_drag_reorder(&initial_cfg, &live, "c1", TrayZone::Pinned, 0)
        .expect("drag c1 to Pinned");
    assert!(step1.crossed_divider);
    assert!(step1.changed);
    assert_eq!(step1.from_zone, TrayZone::Collapsible);
    assert_eq!(step1.to_zone, TrayZone::Pinned);
    assert_eq!(step1.moved_key.as_str(), r"c:\apps\c1.exe#1");

    let part1 = partition_tray_icons(&live, &step1.config);
    assert_eq!(
        part1.pinned.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["c1", "p1", "p2"]
    );
    assert_eq!(
        part1.collapsible.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["c2"]
    );
    // Offline keys MUST survive intact in their respective zones!
    assert!(step1.config.pinned_keys.contains(&r"c:\apps\offline-pinned.exe#99".to_string()));
    assert!(step1.config.collapsible_keys.contains(&r"c:\apps\offline-hidden.exe#88".to_string()));

    // 2. Same-zone reorder inside `Pinned`: move `p2` (index 2) to index 0.
    let step2 = apply_tray_drag_reorder(&step1.config, &live, "p2", TrayZone::Pinned, 0)
        .expect("reorder p2 in Pinned");
    assert!(!step2.crossed_divider);
    assert!(step2.changed);
    let part2 = partition_tray_icons(&live, &step2.config);
    assert_eq!(
        part2.pinned.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["p2", "c1", "p1"]
    );

    // 3. No-op drop back to identical zone & slot.
    let noop = apply_tray_drag_reorder(&step2.config, &live, "p2", TrayZone::Pinned, 0)
        .expect("noop drop");
    assert!(!noop.crossed_divider);
    assert!(!noop.changed);

    // 4. Drag into an EMPTY Collapsible zone (moving the sole Pinned icon across `│`).
    let single_pinned = vec![make_entry("only", 0x9, 9, r"C:\Apps\Only.exe", None, true)];
    let empty_cfg = TrayLayoutConfig::default();
    let into_empty = apply_tray_drag_reorder(
        &empty_cfg,
        &single_pinned,
        "only",
        TrayZone::Collapsible,
        0,
    )
    .expect("drag into empty collapsible");
    assert!(into_empty.crossed_divider);
    assert!(into_empty.changed);
    let part_empty = partition_tray_icons(&single_pinned, &into_empty.config);
    assert!(part_empty.pinned.is_empty());
    assert_eq!(part_empty.collapsible.len(), 1);
    assert_eq!(part_empty.collapsible[0].id, "only");
    assert!(!part_empty.collapsible[0].is_promoted);

    // 5. `apply_tray_zone_lists` reconciles UI-computed ordered lists & keeps offline keys.
    let reconciled = apply_tray_zone_lists(
        &step2.config,
        &live,
        &["p1".into(), "c2".into()],
        &["c1".into(), "p2".into()],
    );
    let part_rec = partition_tray_icons(&live, &reconciled);
    assert_eq!(
        part_rec.collapsible.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["p1", "c2"]
    );
    assert_eq!(
        part_rec.pinned.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["c1", "p2"]
    );
    assert!(reconciled.pinned_keys.contains(&r"c:\apps\offline-pinned.exe#99".to_string()));
}

#[test]
fn tray_layout_json_roundtrip_corruption_fallback_and_atomic_async_store() {
    let cfg = TrayLayoutConfig {
        schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
        pinned_keys: vec![
            "guid:12345678-90ab-cdef-1234-567890abcdef".into(),
            r"C:\用户\软件\微信\WeChat.exe#1024".into(),
            r"C:\Dev\C#\Tool.exe#7".into(),
        ],
        collapsible_keys: vec![r"C:\Program Files\Steam\steam.exe#1".into()],
        is_expanded: true,
    };

    let json = encode_tray_layout_json(&cfg);
    let decoded = decode_tray_layout_json(&json).expect("decode valid tray_layout.json");
    assert_eq!(decoded, cfg.clone().normalized());

    // Forward-compatibility with extra unknown fields & cross-zone duplicate deduplication.
    let extra_json = r#"{
        "schema_version": 1,
        "unknown_obj": { "nested": [1, 2.5, true, null, "ok"] },
        "is_expanded": false,
        "pinned_keys": ["guid:12345678-90AB-CDEF-1234-567890ABCDEF", "C:/App/A.exe#1"],
        "collapsible_keys": ["c:\\app\\a.exe#1", "C:/App/B.exe#2"]
    }"#;
    let decoded_extra = decode_tray_layout_json(extra_json).expect("decode with unknown fields");
    assert!(!decoded_extra.is_expanded);
    assert_eq!(
        decoded_extra.pinned_keys,
        vec![
            "guid:12345678-90ab-cdef-1234-567890abcdef",
            r"c:\app\a.exe#1",
        ]
    );
    assert_eq!(decoded_extra.collapsible_keys, vec![r"c:\app\b.exe#2"]);

    // Malformed JSON must return Err on decode and gracefully fall back to defaults on file load.
    assert!(decode_tray_layout_json("{broken json").is_err());
    assert!(decode_tray_layout_json(r#"{"pinned_keys": 123}"#).is_err());

    let dir = std::env::temp_dir().join(format!(
        "rune-mac-shell-tray-layout-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    let layout_path = dir.join("tray_layout.json");

    // Missing file -> default config.
    assert_eq!(
        load_tray_layout_from_path(&layout_path),
        TrayLayoutConfig::default()
    );

    // Corrupted file -> default config.
    std::fs::write(&layout_path, b"{not valid json!!!").expect("write corrupt");
    assert_eq!(
        load_tray_layout_from_path(&layout_path),
        TrayLayoutConfig::default()
    );

    // Atomic sync write -> exact roundtrip & zero stray `.tmp.*` files left behind.
    save_tray_layout_atomic(&layout_path, &cfg).expect("atomic save");
    assert_eq!(load_tray_layout_from_path(&layout_path), cfg.clone().normalized());
    let tmp_leftovers: Vec<_> = std::fs::read_dir(&dir)
        .expect("read dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(
        tmp_leftovers.is_empty(),
        "atomic MoveFileExW save must leave zero temporary files behind: {tmp_leftovers:?}"
    );

    // Async coalesced write + TrayLayoutStore end-to-end persistence.
    let mut cfg_v2 = cfg.clone();
    cfg_v2.is_expanded = false;
    cfg_v2.pinned_keys.push(r"C:\Apps\Discord\Discord.exe#5".into());
    save_tray_layout_to_path_async(layout_path.clone(), cfg);
    save_tray_layout_to_path_async(layout_path.clone(), cfg_v2.clone());
    assert!(
        flush_pending_tray_layout_writes(Duration::from_secs(3)),
        "async tray_layout writer must flush within 3s"
    );
    assert_eq!(
        load_tray_layout_from_path(&layout_path),
        cfg_v2.clone().normalized()
    );

    let mut store = TrayLayoutStore::load_at(layout_path.clone());
    assert!(!store.config().is_expanded);
    assert!(store.set_expanded(true));
    assert!(!store.set_expanded(true));
    assert!(flush_pending_tray_layout_writes(Duration::from_secs(3)));
    assert!(load_tray_layout_from_path(&layout_path).is_expanded);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tray_registry_is_promoted_sync_selector_prioritizes_guid_then_exe_uid_then_single_icon() {
    let records = vec![
        NotifyIconRegRecord {
            subkey_name: "guid-sub".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\GuidApp\app.exe"),
            uid: Some(5),
            icon_guid: Some("11111111-2222-3333-4444-555555555555".into()),
            is_promoted: false,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "solo-sub".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\Clash\clash-verge.exe"),
            uid: Some(100),
            icon_guid: None,
            is_promoted: false,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "multi-1".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\Huorong\HipsTray.exe"),
            uid: Some(1),
            icon_guid: None,
            is_promoted: true,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "multi-2".into(),
            resolved_exe: PathBuf::from(r"C:\Apps\Huorong\HipsTray.exe"),
            uid: Some(2),
            icon_guid: None,
            is_promoted: false,
            initial_tooltip: String::new(),
        },
    ];

    // 1. Exact GUID match.
    assert_eq!(
        select_notify_icon_reg_subkeys_for_sync(
            &records,
            r"C:\Other\ignored.exe",
            999,
            Some("{11111111-2222-3333-4444-555555555555}")
        ),
        vec!["guid-sub"]
    );

    // 2. Multi-icon process exact `ExecutablePath` + `UID` match selects ONLY that subkey.
    assert_eq!(
        select_notify_icon_reg_subkeys_for_sync(
            &records,
            r"c:/apps/huorong/hipstray.exe",
            2,
            None
        ),
        vec!["multi-2"]
    );

    // 3. Multi-icon process with unknown `UID` must NOT clobber sibling icons.
    assert!(
        select_notify_icon_reg_subkeys_for_sync(
            &records,
            r"C:\Apps\Huorong\HipsTray.exe",
            999,
            None
        )
        .is_empty()
    );

    // 4. Single-icon process with dynamic `UID` change falls back to `ExecutablePath`.
    assert_eq!(
        select_notify_icon_reg_subkeys_for_sync(
            &records,
            r"C:\Apps\Clash\clash-verge.exe",
            48291,
            None
        ),
        vec!["solo-sub"]
    );
}

#[test]
fn tray_anchor_click_packing_targets_real_menubar_icon_anchor_across_versions_and_monitors() {
    let icon_rc = ScreenRectPx::new(-420, 0, -396, 28);
    let bar_rc = ScreenRectPx::new(-1920, 0, 0, 42);
    let anchor = compute_tray_anchor_pt_phys(icon_rc, Some(bar_rc));
    assert_eq!(anchor, (-408, 42));

    let v4 = TrayIconEntry {
        id: "qt".into(),
        hwnd: 0x1234,
        uid: 0x2A,
        callback_message: QT_TRAY_CALLBACK_MSG,
        version: NOTIFYICON_VERSION_4,
        exe_name: r"C:\Apps\QtApp.exe".into(),
        tooltip: "QtApp".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: true,
        ..Default::default()
    };

    let expected_anchor_wp =
        (((anchor.1 as i16 as u16 as u32) << 16) | (anchor.0 as i16 as u16 as u32)) as usize;

    // v4 left click: exactly LBUTTONDOWN -> LBUTTONUP -> NIN_SELECT, every message through the
    // callback message (never WM_MOUSEMOVE / WM_CONTEXTMENU as the window message id).
    let left = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::LeftClick, (-405, 14), anchor);
    assert_eq!(left.len(), 3);
    assert_eq!((left[0].lparam as usize & 0xFFFF) as u32, WM_LBUTTONDOWN);
    assert_eq!((left[1].lparam as usize & 0xFFFF) as u32, WM_LBUTTONUP);
    assert_eq!(left[1].wparam, expected_anchor_wp, "v4 WM_LBUTTONUP must carry anchor");
    assert_eq!((left[2].lparam as usize & 0xFFFF) as u32, NIN_SELECT);
    assert_eq!(left[2].wparam, expected_anchor_wp, "v4 NIN_SELECT must carry anchor");
    assert_eq!(((left[2].lparam as usize) >> 16) as u32, 0x2A);
    assert!(left.iter().all(|m| m.message == QT_TRAY_CALLBACK_MSG));

    let right = pack_tray_click_messages_with_anchor(&v4, TrayClickKind::RightClick, (-405, 14), anchor);
    assert_eq!(right.len(), 3);
    assert_eq!((right[0].lparam as usize & 0xFFFF) as u32, WM_RBUTTONDOWN);
    assert_eq!((right[1].lparam as usize & 0xFFFF) as u32, WM_RBUTTONUP);
    assert_eq!((right[2].lparam as usize & 0xFFFF) as u32, WM_CONTEXTMENU);
    assert!(right.iter().all(|m| m.wparam == expected_anchor_wp));
    assert_eq!(((right[2].lparam as usize) >> 16) as u32, 0x2A);
    assert!(
        right.iter().all(|m| m.message == QT_TRAY_CALLBACK_MSG && m.message != WM_CONTEXTMENU),
        "WM_CONTEXTMENU must travel inside lParam, never as the Msg argument"
    );

    // Legacy v0: wParam = uID, lParam = msg (no NIN_SELECT, no WM_CONTEXTMENU event at all).
    let mut v0 = v4.clone();
    v0.version = 0;
    let v0_right = pack_tray_click_messages_with_anchor(&v0, TrayClickKind::RightClick, (-405, 14), anchor);
    assert_eq!(v0_right.len(), 2);
    assert_eq!(v0_right[1].wparam, 0x2A);
    assert_eq!(v0_right[1].lparam, WM_RBUTTONUP as isize);
    // A uTimeout-polluted uVersion (10000) is legacy too — never v4 coordinate packing.
    let mut polluted = v4.clone();
    polluted.version = 10_000;
    let polluted_right = pack_tray_click_messages_with_anchor(&polluted, TrayClickKind::RightClick, (-405, 14), anchor);
    assert_eq!(polluted_right.len(), 2);
    assert!(polluted_right.iter().all(|m| m.wparam == 0x2A));
}

#[test]
fn tray_dynamic_uid_cross_divider_move_replaces_stale_uid_without_ghost() {
    let persisted = TrayLayoutConfig {
        schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
        pinned_keys: vec![r"c:\apps\offline.exe#9".into()],
        collapsible_keys: vec![r"c:\apps\clash-verge.exe#100".into()],
        is_expanded: false,
    };

    // Rebooted single-icon process now uses dynamic uID 9999 instead of 100.
    let live = vec![make_entry(
        "clash",
        0x777,
        9999,
        r"C:\Apps\Clash-Verge.exe",
        None,
        false,
    )];

    let commit = apply_tray_drag_reorder(&persisted, &live, "clash", TrayZone::Pinned, 0)
        .expect("cross-divider drag of dynamic-uID icon");
    assert!(commit.crossed_divider);
    assert!(commit.changed);
    assert_eq!(commit.from_zone, TrayZone::Collapsible);
    assert_eq!(commit.to_zone, TrayZone::Pinned);
    assert_eq!(
        commit.config.pinned_keys,
        vec![
            r"c:\apps\clash-verge.exe#9999".to_string(),
            r"c:\apps\offline.exe#9".to_string(),
        ]
    );
    assert!(
        commit.config.collapsible_keys.is_empty(),
        "stale old dynamic-uID key must not remain as a ghost in collapsible_keys: {:?}",
        commit.config.collapsible_keys
    );
}

#[test]
fn tray_bidirectional_sync_with_windows_reconciles_stale_layout_and_rewrites_ui_order_list() {
    // 1. Windows -> MenuBar: stale `tray_layout.json` previously cached `jetbrains-toolbox` in
    //    `collapsible_keys` and reversed the pinned order, plus holds an offline pinned app.
    //    Windows now has `[jetbrains, argus, Weixin, clash]` pinned outside in UIOrderList order
    //    and `[SodaMusic, HipsTray]` inside overflow.
    let stale_cfg = TrayLayoutConfig {
        schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
        pinned_keys: vec![
            r"c:\program files\clash verge\clash-verge.exe#2".into(),
            r"e:\tencent\weixin\weixin.exe#0".into(),
            "guid:dd8eb671-8d57-8ac2-9391-f1402b3ace47".into(),
            r"c:\apps\offline-pinned.exe#1".into(),
        ],
        collapsible_keys: vec![
            r"c:\users\41688\appdata\local\jetbrains\toolbox\bin\jetbrains-toolbox.exe#0".into(),
            r"e:\soda music\3.9.0\sodamusic.exe#3".into(),
            r"c:\program files\huorong\sysdiag\bin\hipstray.exe#421".into(),
        ],
        is_expanded: true,
    };

    let windows_live = vec![
        make_entry("soda", 0x1, 3, r"E:\Soda Music\3.9.0\SodaMusic.exe", None, false),
        make_entry(
            "hips",
            0x2,
            421,
            r"C:\Program Files\Huorong\Sysdiag\bin\HipsTray.exe",
            None,
            false,
        ),
        make_entry(
            "jetbrains",
            0x3,
            0,
            r"C:\Users\41688\AppData\Local\JetBrains\Toolbox\bin\jetbrains-toolbox.exe",
            None,
            true,
        ),
        make_entry(
            "argus",
            0x4,
            0,
            r"C:\Apps\argus-admin.exe",
            Some("DD8EB671-8D57-8AC2-9391-F1402B3ACE47"),
            true,
        ),
        make_entry("weixin", 0x5, 0, r"E:\Tencent\Weixin\Weixin.exe", None, true),
        make_entry(
            "clash",
            0x6,
            2,
            r"C:\Program Files\Clash Verge\clash-verge.exe",
            None,
            true,
        ),
    ];

    let (part, updated_cfg) = sync_tray_layout_with_windows(&stale_cfg, &windows_live);
    let pinned_ids: Vec<&str> = part.pinned.iter().map(|e| e.id.as_str()).collect();
    let collapsible_ids: Vec<&str> = part.collapsible.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        pinned_ids,
        vec!["jetbrains", "argus", "weixin", "clash"],
        "Windows pinned icons and UIOrderList order must override stale tray_layout.json"
    );
    assert_eq!(collapsible_ids, vec!["soda", "hips"]);

    let synced_cfg = updated_cfg.expect("reconciling stale tray_layout.json must emit updated config");
    assert!(
        synced_cfg
            .pinned_keys
            .contains(&r"c:\apps\offline-pinned.exe#1".to_string()),
        "offline persisted keys must survive Windows sync intact"
    );

    // Second pass with identical Windows state is a no-op (no unnecessary disk writes).
    let (_, second_cfg) = sync_tray_layout_with_windows(&synced_cfg, &windows_live);
    assert!(second_cfg.is_none());

    // If Windows later unpins WeChat (`is_promoted = false`), MenuBar immediately moves it inside.
    let mut windows_unpinned_wx = windows_live.clone();
    windows_unpinned_wx[4].is_promoted = false;
    let (part_after_unpin, cfg_after_unpin) =
        sync_tray_layout_with_windows(&synced_cfg, &windows_unpinned_wx);
    assert!(cfg_after_unpin.is_some());
    assert_eq!(
        part_after_unpin
            .pinned
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        vec!["jetbrains", "argus", "clash"]
    );
    assert_eq!(
        part_after_unpin
            .collapsible
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        vec!["soda", "hips", "weixin"]
    );

    // 2. MenuBar -> Windows: `rewrite_notify_icon_ui_order_list` permutes pinned/collapsible
    //    subkey IDs into their new slots while leaving offline and untouched subkeys in place.
    let existing_ids: Vec<u64> = vec![
        100, // offline 0
        10,  // jetbrains (pinned)
        11,  // argus (pinned)
        12,  // hips (collapsible)
        13,  // weixin (pinned)
        14,  // clash (pinned)
        200, // offline 6
    ];
    let mut existing_bytes = Vec::with_capacity(existing_ids.len() * 8);
    for id in &existing_ids {
        existing_bytes.extend_from_slice(&id.to_le_bytes());
    }

    // Reorder pinned to `[clash(14), jetbrains(10), argus(11), weixin(13)]`:
    let rewritten = rewrite_notify_icon_ui_order_list(&existing_bytes, &[12], &[14, 10, 11, 13])
        .expect("reordering pinned icons must rewrite UIOrderList");
    let decoded: Vec<u64> = rewritten
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_le_bytes(*c))
        .collect();
    assert_eq!(
        decoded,
        vec![100, 14, 10, 12, 11, 13, 200],
        "only the pinned slots may permute; offline (100, 200) and hips (12) must remain in place"
    );

    // Re-applying the already-matching order is a no-op (`None`).
    assert!(rewrite_notify_icon_ui_order_list(&rewritten, &[12], &[14, 10, 11, 13]).is_none());
}

#[test]
fn tray_explorer_bluetooth_vs_usb_guid_separation_popblock_and_no_explorer_launch() {
    let bt_guid = "6da68f06-00f1-4e6e-8158-7f1ffd4f9db9";
    let usb_guid = "7820ae78-23e3-4229-82c1-e41cb67d5b9c";

    // Both live under `explorer.exe`, yet must receive distinct `TrayStableKey`s & registry subkeys.
    let bt_entry = make_entry("bt", 0, 0, r"C:\Windows\explorer.exe", Some(bt_guid), false);
    let usb_entry = make_entry("usb", 0, 0, r"C:\Windows\explorer.exe", Some(usb_guid), false);
    let bt_key = TrayStableKey::from_entry(&bt_entry);
    let usb_key = TrayStableKey::from_entry(&usb_entry);
    assert_ne!(bt_key, usb_key);
    assert_eq!(bt_key.as_str(), format!("guid:{bt_guid}"));
    assert_eq!(usb_key.as_str(), format!("guid:{usb_guid}"));

    let reg = vec![
        NotifyIconRegRecord {
            subkey_name: "3292946779051845301".into(),
            resolved_exe: PathBuf::from(r"C:\Windows\explorer.exe"),
            uid: None,
            icon_guid: Some(bt_guid.into()),
            is_promoted: false,
            initial_tooltip: String::new(),
        },
        NotifyIconRegRecord {
            subkey_name: "5926236440430431931".into(),
            resolved_exe: PathBuf::from(r"C:\Windows\explorer.exe"),
            uid: None,
            icon_guid: Some(usb_guid.into()),
            is_promoted: false,
            initial_tooltip: String::new(),
        },
    ];
    assert_eq!(
        select_notify_icon_reg_subkeys_for_sync(&reg, r"C:\Windows\explorer.exe", 0, Some(bt_guid)),
        vec!["3292946779051845301"]
    );
    assert_eq!(
        select_notify_icon_reg_subkeys_for_sync(&reg, r"C:\Windows\explorer.exe", 0, Some(usb_guid)),
        vec!["5926236440430431931"]
    );

    // Full Win11 25H2 order sync with PopBlock, HipsTray, SodaMusic, Antigravity, wallpaper64,
    // RAVCpl64, lghub_system_tray, RadeonSoftware, and Bluetooth preserves exact order.
    let ordered_live = vec![
        make_entry("soda", 0x10, 3, r"E:\Soda Music\3.9.0\SodaMusic.exe", None, false),
        make_entry("hips", 0x11, 421, r"C:\Program Files\Huorong\Sysdiag\bin\HipsTray.exe", None, false),
        make_entry("antigravity", 0x12, 3, r"C:\Users\41688\AppData\Local\Programs\antigravity\Antigravity.exe", None, false),
        make_entry("popblock", 0x13, 421, r"C:\Program Files\Huorong\Sysdiag\bin\PopBlock.exe", None, false),
        make_entry("wallpaper64", 0x14, 1000, r"E:\Steam\wallpaper64.exe", None, false),
        make_entry("rav", 0x15, 128, r"C:\Program Files\Realtek\Audio\HDA\RAVCpl64.exe", None, false),
        make_entry("lghub", 0x16, 532175291, r"C:\Program Files\LGHUB\system_tray\lghub_system_tray.exe", None, false),
        make_entry("radeon", 0x17, 0, r"C:\Program Files\AMD\CNext\RadeonSoftware.exe", Some("80ad1ac6-0000-0000-0000-000000000001"), false),
        bt_entry,
        make_entry("clash", 0x18, 2, r"C:\Program Files\Clash Verge\clash-verge.exe", None, true),
    ];
    let (part, _) = sync_tray_layout_with_windows(&TrayLayoutConfig::default(), &ordered_live);
    let collapsible_ids: Vec<&str> = part.collapsible.iter().map(|e| e.id.as_str()).collect();
    let pinned_ids: Vec<&str> = part.pinned.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        collapsible_ids,
        vec![
            "soda",
            "hips",
            "antigravity",
            "popblock",
            "wallpaper64",
            "rav",
            "lghub",
            "radeon",
            "bt"
        ]
    );
    assert_eq!(pinned_ids, vec!["clash"]);

    // PopBlock helper window classification via public API.
    let (pb_prio, pb_msg) =
        classify_tray_helper_window("HRPOPBLOCK", false, false, 0, 0).expect("HRPOPBLOCK");
    assert_eq!(pb_prio, 97);
    assert_ne!(pb_msg, 0);
    let (pbw_prio, pbw_msg) =
        classify_tray_helper_window("HRPOPBLOCKWND", false, false, 0, 0).expect("HRPOPBLOCKWND");
    assert_eq!(pbw_prio, 97);
    assert_eq!(pbw_msg, pb_msg);

    // A tray click NEVER launches an executable: an unreachable entry (no HWND, no live process)
    // yields `Ok(NotFound)` for every click kind — nothing is spawned and no substitute menu exists.
    let missing = make_entry(
        "missing-app",
        0,
        99,
        r"C:\Windows\System32\definitely-missing-tray-app.exe",
        None,
        false,
    );
    for kind in [TrayClickKind::LeftClick, TrayClickKind::DoubleClick, TrayClickKind::RightClick] {
        let outcome = forward_tray_click_at(&missing, kind, (100, 10))
            .expect("unreachable click must return Ok(NotFound) rather than launching");
        assert_eq!(outcome, TrayClickOutcome::NotFound, "{kind:?} must never launch an exe");
    }
}

#[test]
fn tray_live_nis_enumeration_admits_live_icons_and_blocks_unallowlisted_explorer_chrome() {
    let entries = enumerate_notify_icon_settings();
    for entry in &entries {
        let exe_lower = std::path::Path::new(&entry.exe_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if exe_lower == "explorer.exe" {
            let guid = entry
                .guid
                .as_deref()
                .unwrap_or("")
                .trim()
                .trim_matches(['{', '}'])
                .to_ascii_lowercase();
            assert!(
                guid == "6da68f06-00f1-4e6e-8158-7f1ffd4f9db9"
                    || guid == "7820ae78-23e3-4229-82c1-e41cb67d5b9c",
                "unexpected non-allowlisted explorer.exe tray icon emitted: {entry:?}"
            );
        }
        assert_ne!(
            exe_lower, "officeclicktorun.exe",
            "OfficeClickToRun background helper must not leak as a ghost tray icon"
        );
        assert_ne!(
            exe_lower, "arpprotection.exe",
            "ARPProtection (HideTray) must not leak as a ghost tray icon"
        );
    }
}

fn solid_rgba_icon(r: u8, g: u8, b: u8, a: u8) -> IconRgba {
    let mut pixels = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        pixels.extend_from_slice(&[r, g, b, a]);
    }
    IconRgba {
        width: 4,
        height: 4,
        pixels,
    }
}

fn make_slot_sample(
    owner_hwnd: isize,
    uid: u32,
    raw_hicon: isize,
    i_bitmap: i32,
    dw_state: u32,
    tooltip: &str,
    exe_path: &str,
) -> RawToolbarSlotSample {
    RawToolbarSlotSample {
        container: TrayToolbarContainer::SysPagerPromoted,
        owner_hwnd,
        uid,
        callback_message: 0x0401,
        version: NOTIFYICON_VERSION_4,
        raw_hicon,
        i_bitmap,
        fs_state: 0x04,
        dw_state,
        tooltip: tooltip.to_string(),
        exe_path: exe_path.to_string(),
        guid: None,
        hwnd_valid: true,
        source_toolbar_hwnd: 0,
        toolbar_command_id: 0,
        is_promoted: true,
    }
}

#[test]
fn tray_scanner_intentional_blank_blink_frame_never_falls_back_to_stage_c() {
    let mut scanner = TrayScanner::new(32);
    let wechat_key = (0x5001, 1);
    let green_icon = solid_rgba_icon(0x07, 0xC1, 0x60, 0xFF);
    let green_hash = compute_tray_frame_hash(Some(&green_icon));
    assert_ne!(green_hash, BLANK_FRAME_HASH);
    let fallback_exe_icon = solid_rgba_icon(0xAA, 0xBB, 0xCC, 0xFF);

    let mut stage_c_calls = 0usize;

    // Frame 1 (t = 0 ms): Visible green WeChat icon.
    let s1 = [make_slot_sample(
        wechat_key.0,
        wechat_key.1,
        0x1001,
        10,
        0,
        "微信",
        r"C:\Program Files\Tencent\WeChat\WeChat.exe",
    )];
    let r1 = scanner.poll_with_snapshot(
        0,
        &s1,
        |_| TrayIconFrame::Visible(green_icon.clone()),
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r1.has_visual_change);
    assert_eq!(r1.gdi_decode_count, 1);
    assert_eq!(r1.stage_c_fallback_count, 0);
    assert_eq!(stage_c_calls, 0);
    assert_eq!(r1.entries.len(), 1);
    assert!(r1.entries[0].is_visible);
    assert!(!r1.entries[0].is_blank_frame);
    assert_eq!(r1.entries[0].frame_hash, green_hash);
    assert_eq!(r1.entries[0].frame_revision, 1);
    assert_eq!(r1.entries[0].icon, Some(green_icon.clone()));
    assert!(!r1.entries[0].is_blinking);

    // Frame 2 (t = 400 ms): Intentional transparent blink-off HICON -> MUST stay blank transparent,
    // NEVER invoke Stage C fallback, increment frame_revision, and keep slot in-place.
    let s2 = [make_slot_sample(
        wechat_key.0,
        wechat_key.1,
        0x1002,
        11,
        0,
        "微信",
        r"C:\Program Files\Tencent\WeChat\WeChat.exe",
    )];
    let r2 = scanner.poll_with_snapshot(
        400,
        &s2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r2.has_visual_change);
    assert_eq!(r2.gdi_decode_count, 1);
    assert_eq!(r2.stage_c_fallback_count, 0);
    assert_eq!(
        stage_c_calls, 0,
        "IntentionalBlank blink-off frame is strictly forbidden from triggering Stage C fallback"
    );
    assert_eq!(r2.entries.len(), 1, "slot must remain in-place during blank blink-off frame");
    assert!(r2.entries[0].is_visible);
    assert!(r2.entries[0].is_blank_frame);
    assert_eq!(r2.entries[0].icon, None);
    assert_eq!(r2.entries[0].frame_hash, BLANK_FRAME_HASH);
    assert_eq!(r2.entries[0].frame_revision, 2);
    assert_eq!(r2.changed_revisions, vec![(wechat_key, 2)]);
    assert!(!r2.entries[0].is_blinking, "1 transition is below the >=2 blink threshold");

    // Frame 3 (t = 800 ms): Returns to Visible green icon -> frame_revision increments to 3,
    // Stage C still never called, and 2nd switch within 1.6s sets is_blinking = true.
    let r3 = scanner.poll_with_snapshot(
        800,
        &s1,
        |_| TrayIconFrame::Visible(green_icon.clone()),
        |_| {
            stage_c_calls += 1;
            Some(fallback_exe_icon.clone())
        },
    );
    assert!(r3.has_visual_change);
    assert_eq!(stage_c_calls, 0);
    assert_eq!(r3.entries.len(), 1);
    assert!(!r3.entries[0].is_blank_frame);
    assert_eq!(r3.entries[0].icon, Some(green_icon));
    assert_eq!(r3.entries[0].frame_hash, green_hash);
    assert_eq!(r3.entries[0].frame_revision, 3);
    assert_eq!(r3.changed_revisions, vec![(wechat_key, 3)]);
    assert!(r3.entries[0].is_blinking);
    assert_eq!(r3.blinking_changes, vec![(wechat_key, true)]);
}

#[test]
fn tray_scanner_nis_hidden_blink_and_1200ms_in_place_ghost_hold() {
    let mut scanner = TrayScanner::new(32);
    let left_key = (0x6001, 1);
    let wechat_key = (0x6002, 1);
    let right_key = (0x6003, 1);

    let left_icon = solid_rgba_icon(0x10, 0x20, 0xFF, 0xFF);
    let wechat_icon = solid_rgba_icon(0x07, 0xC1, 0x60, 0xFF);
    let right_icon = solid_rgba_icon(0xFF, 0x80, 0x00, 0xFF);
    let wechat_hash = compute_tray_frame_hash(Some(&wechat_icon));
    let mut stage_c_calls = 0usize;

    let build_samples = |wechat_dw_state: u32| {
        vec![
            make_slot_sample(left_key.0, left_key.1, 0xA1, 1, 0, "Left", r"C:\Apps\Left.exe"),
            make_slot_sample(
                wechat_key.0,
                wechat_key.1,
                0xA2,
                2,
                wechat_dw_state,
                "WeChat",
                r"C:\Apps\WeChat.exe",
            ),
            make_slot_sample(right_key.0, right_key.1, 0xA3, 3, 0, "Right", r"C:\Apps\Right.exe"),
        ]
    };

    let decode_for = |sample: &RawToolbarSlotSample| match sample.owner_hwnd {
        x if x == left_key.0 => TrayIconFrame::Visible(left_icon.clone()),
        x if x == wechat_key.0 => TrayIconFrame::Visible(wechat_icon.clone()),
        _ => TrayIconFrame::Visible(right_icon.clone()),
    };

    // Initial visible frame at t = 0 ms: order [Left, WeChat, Right].
    let r0 = scanner.poll_with_snapshot(0, &build_samples(0), decode_for, |_| {
        stage_c_calls += 1;
        None
    });
    assert_eq!(r0.entries.len(), 3);
    assert_eq!(
        r0.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
        vec![left_key, wechat_key, right_key]
    );
    assert_eq!(stage_c_calls, 0);

    // Toggle NIS_HIDDEN every 450 ms across 3 full blink cycles: slot must NEVER vanish or reorder!
    for cycle in 0..3u64 {
        let hide_t = 450 + cycle * 900;
        let r_hide = scanner.poll_with_snapshot(
            hide_t,
            &build_samples(NIS_HIDDEN_FLAG),
            decode_for,
            |_| {
                stage_c_calls += 1;
                Some(wechat_icon.clone())
            },
        );
        assert_eq!(r_hide.entries.len(), 3, "cycle {cycle}: NIS_HIDDEN must hold in-place");
        assert_eq!(
            r_hide.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
            vec![left_key, wechat_key, right_key],
            "cycle {cycle}: slot order must stay strictly in-place during ghost hold"
        );
        assert!(r_hide.entries[1].is_visible);
        assert!(r_hide.entries[1].is_blank_frame);
        assert_eq!(r_hide.entries[1].icon, None);
        assert_eq!(r_hide.entries[1].frame_hash, BLANK_FRAME_HASH);
        assert!(r_hide.removed_slots.is_empty());
        assert_eq!(r_hide.gdi_decode_count, 0, "NIS_HIDDEN ghost hold needs 0 GDI decodes");
        assert_eq!(stage_c_calls, 0, "previously visible slot must never trigger Stage C");

        let show_t = hide_t + 450;
        let r_show = scanner.poll_with_snapshot(show_t, &build_samples(0), decode_for, |_| {
            stage_c_calls += 1;
            None
        });
        assert_eq!(r_show.entries.len(), 3);
        assert_eq!(
            r_show.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
            vec![left_key, wechat_key, right_key]
        );
        assert!(!r_show.entries[1].is_blank_frame);
        assert_eq!(r_show.entries[1].frame_hash, wechat_hash);
        assert!(r_show.entries[1].icon.is_some());
        assert!(r_show.entries[1].is_blinking);
    }

    // Continuous NIS_HIDDEN starting at t = 3500 ms:
    // - At t = 3500 + 1200 (4700 ms): still held in-place;
    // - At t = 3500 + 1201 (4701 ms): > 1200 ms elapsed -> permanently removed!
    let r_start_hide =
        scanner.poll_with_snapshot(3500, &build_samples(NIS_HIDDEN_FLAG), decode_for, |_| None);
    assert_eq!(r_start_hide.entries.len(), 3);
    assert!(r_start_hide.entries[1].is_blank_frame);

    let r_mid_hide = scanner.poll_with_snapshot(
        3500 + 600,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert_eq!(r_mid_hide.entries.len(), 3);
    assert!(r_mid_hide.entries[1].is_blank_frame);
    assert_eq!(r_mid_hide.gdi_decode_count, 0);
    assert!(!r_mid_hide.has_visual_change, "steady ghost hold must not spuriously wake UI");

    let r_edge_hide = scanner.poll_with_snapshot(
        3500 + TRAY_GHOST_HOLD_MS,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert_eq!(r_edge_hide.entries.len(), 3, "exact 1200 ms boundary stays held in-place");
    assert!(r_edge_hide.removed_slots.is_empty());

    let r_expired = scanner.poll_with_snapshot(
        3500 + TRAY_GHOST_HOLD_MS + 1,
        &build_samples(NIS_HIDDEN_FLAG),
        decode_for,
        |_| None,
    );
    assert!(r_expired.has_visual_change);
    assert_eq!(r_expired.removed_slots, vec![wechat_key]);
    assert_eq!(
        r_expired.entries.iter().map(|e| e.runtime_key()).collect::<Vec<_>>(),
        vec![left_key, right_key]
    );

    // Also verify `InvalidOrMissing` Stage C rule + transient absence recovery vs dead HWND prune:
    let mut scanner2 = TrayScanner::new(32);
    let fresh_key = (0x7001, 1);
    let fallback_icon = solid_rgba_icon(0x22, 0x88, 0xEE, 0xFF);
    let mut fresh_stage_c = 0usize;
    let r_fresh = scanner2.poll_with_snapshot(
        0,
        &[make_slot_sample(fresh_key.0, fresh_key.1, 0, 0, 0, "Fresh", r"C:\Apps\Fresh.exe")],
        |_| TrayIconFrame::InvalidOrMissing,
        |_| {
            fresh_stage_c += 1;
            Some(fallback_icon.clone())
        },
    );
    assert_eq!(fresh_stage_c, 1, "!has_ever_had_visible_icon must run Stage C fallback");
    assert_eq!(r_fresh.entries.len(), 1);
    assert_eq!(r_fresh.entries[0].icon, Some(fallback_icon));

    // Once visible icon arrives, transient disappearance (live HWND) enters 1200 ms Ghost Hold and
    // recovers cleanly even with identical `(raw_hicon, i_bitmap, dw_state)`, whereas `!IsWindow`
    // removes immediately.
    let live_sample = [make_slot_sample(
        fresh_key.0,
        fresh_key.1,
        0xB1,
        4,
        0,
        "Fresh",
        r"C:\Apps\Fresh.exe",
    )];
    let _ = scanner2.poll_with_snapshot(
        100,
        &live_sample,
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| {
            fresh_stage_c += 1;
            None
        },
    );
    let r_absent = scanner2.poll_with_snapshot_and_liveness(
        500,
        &[],
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| None,
        |_| true,
    );
    assert_eq!(r_absent.entries.len(), 1, "transient absence with live HWND must enter Ghost Hold");
    assert!(r_absent.entries[0].is_blank_frame);

    let r_recover = scanner2.poll_with_snapshot_and_liveness(
        950,
        &live_sample,
        |_| TrayIconFrame::Visible(wechat_icon.clone()),
        |_| None,
        |_| true,
    );
    assert_eq!(r_recover.entries.len(), 1);
    assert!(
        !r_recover.entries[0].is_blank_frame,
        "reappearing with identical (hicon, i_bitmap, dw_state) must recover from absence Ghost Hold"
    );
    assert_eq!(r_recover.entries[0].frame_hash, wechat_hash);

    let r_dead = scanner2.poll_with_snapshot_and_liveness(
        1070,
        &[],
        |_| TrayIconFrame::InvalidOrMissing,
        |_| None,
        |_| false,
    );
    assert!(r_dead.entries.is_empty(), "destroyed !IsWindow HWND must prune immediately");
    assert_eq!(r_dead.removed_slots, vec![fresh_key]);
    assert_eq!(fresh_stage_c, 1, "Stage C must never re-run once slot has had a visible icon");
}

#[test]
fn tray_scanner_blink_window_idle_zero_decode_360ms_recheck_and_click_clear() {
    let mut scanner = TrayScanner::new(32);
    let key = (0x8001, 5);
    let icon_a = solid_rgba_icon(0x11, 0xCC, 0x44, 0xFF);
    let icon_b = solid_rgba_icon(0xFF, 0x33, 0x22, 0xFF);
    let hash_a = compute_tray_frame_hash(Some(&icon_a));
    let hash_b = compute_tray_frame_hash(Some(&icon_b));
    assert_ne!(hash_a, hash_b);

    let sample_h1 = [make_slot_sample(key.0, key.1, 0x501, 1, 0, "QQ", r"C:\Apps\QQ.exe")];
    let sample_h2 = [make_slot_sample(key.0, key.1, 0x502, 2, 0, "QQ", r"C:\Apps\QQ.exe")];

    // 1. Initial discovery at t = 0 ms -> 1 decode, not blinking.
    let r0 = scanner.poll_with_snapshot(
        0,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert_eq!(r0.gdi_decode_count, 1);
    assert!(r0.has_visual_change);
    assert!(!r0.entries[0].is_blinking);

    // 2. Idle unchanged polls: 0 GDI allocations & 0 visual changes (0 fps idle).
    for step in 1..=5u64 {
        let r_idle = scanner.poll_with_snapshot(
            step * 120,
            &sample_h1,
            |_| panic!("decode_hicon must NOT be called when idle and unchanged"),
            |_| panic!("stage_c must NOT be called when idle"),
        );
        assert_eq!(r_idle.gdi_decode_count, 0);
        assert_eq!(r_idle.stage_c_fallback_count, 0);
        assert!(!r_idle.has_visual_change);
    }

    // 3. Slow transitions (> 1.6 s apart) must NOT set `is_blinking`.
    let r_slow1 = scanner.poll_with_snapshot(
        1_000,
        &sample_h2,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_slow1.entries[0].is_blinking);

    let r_slow2 = scanner.poll_with_snapshot(
        2_700, // 1700 ms > 1600 ms window
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(
        !r_slow2.entries[0].is_blinking,
        "transitions > 1.6 s apart must not falsely activate is_blinking"
    );

    // 4. >= 2 transitions within 1.6 s -> `is_blinking == true` (start at 4_500 ms so the
    //    earlier 2_700 ms slow transition is outside the 1_600 ms window: 4_500 - 2_700 = 1_800).
    let r_fast1 = scanner.poll_with_snapshot(
        4_500,
        &sample_h2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| None,
    );
    assert!(!r_fast1.entries[0].is_blinking);
    let r_fast2 = scanner.poll_with_snapshot(
        4_900,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(r_fast2.entries[0].is_blinking);
    assert_eq!(r_fast2.blinking_changes, vec![(key, true)]);
    let rev_before_recheck = r_fast2.entries[0].frame_revision;

    // 5. While `is_blinking == true` with unchanged `(raw_hicon, i_bitmap, dw_state)`:
    //    - < 360 ms -> 0 GDI decodes;
    //    - >= 360 ms -> 1 recheck decode that catches rare in-place shared-HICON mutation!
    let r_wait1 = scanner.poll_with_snapshot(
        5_020,
        &sample_h1,
        |_| panic!("must not recheck before 360 ms"),
        |_| None,
    );
    assert_eq!(r_wait1.gdi_decode_count, 0);
    assert!(!r_wait1.has_visual_change);

    let r_wait2 = scanner.poll_with_snapshot(
        5_140,
        &sample_h1,
        |_| panic!("must not recheck before 360 ms"),
        |_| None,
    );
    assert_eq!(r_wait2.gdi_decode_count, 0);
    assert!(!r_wait2.has_visual_change);

    let recheck_t = 4_900 + TRAY_BLINK_RECHECK_MS; // 5260 ms
    let r_recheck_mut = scanner.poll_with_snapshot(
        recheck_t,
        &sample_h1, // identical raw_hicon, i_bitmap, dw_state!
        |_| TrayIconFrame::Visible(icon_b.clone()), // shared HICON mutated in-place!
        |_| None,
    );
    assert_eq!(r_recheck_mut.gdi_decode_count, 1, "360 ms blink recheck must decode");
    assert!(r_recheck_mut.has_visual_change);
    assert_eq!(r_recheck_mut.entries[0].frame_hash, hash_b);
    assert_eq!(r_recheck_mut.entries[0].frame_revision, rev_before_recheck + 1);

    // Recheck at +360 ms with unchanged pixels -> 1 decode, 0 revision bump, has_visual_change == false.
    let r_recheck_same = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_RECHECK_MS,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert_eq!(r_recheck_same.gdi_decode_count, 1);
    assert!(!r_recheck_same.has_visual_change);
    assert_eq!(r_recheck_same.entries[0].frame_revision, rev_before_recheck + 1);

    // 6. 2.2 s (`2200 ms`) without frame_hash change -> `is_blinking` clears to `false`.
    let r_before_idle_clear = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS - 1,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(r_before_idle_clear.entries[0].is_blinking);

    let r_idle_clear = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_idle_clear.entries[0].is_blinking);
    assert_eq!(r_idle_clear.blinking_changes, vec![(key, false)]);
    assert!(r_idle_clear.has_visual_change);

    // After blinking stops, even > 360 ms later -> 0 GDI decodes & 0 visual changes.
    let r_post_idle = scanner.poll_with_snapshot(
        recheck_t + TRAY_BLINK_IDLE_CLEAR_MS + 600,
        &sample_h1,
        |_| panic!("0 GDI decodes expected once is_blinking returns to false"),
        |_| None,
    );
    assert_eq!(r_post_idle.gdi_decode_count, 0);
    assert!(!r_post_idle.has_visual_change);

    // 7. User click immediately clears `is_blinking = false`.
    let _ = scanner.poll_with_snapshot(
        9_000,
        &sample_h2,
        |_| TrayIconFrame::IntentionalBlank,
        |_| None,
    );
    let r_blink_again = scanner.poll_with_snapshot(
        9_400,
        &sample_h1,
        |_| TrayIconFrame::Visible(icon_a.clone()),
        |_| None,
    );
    assert!(r_blink_again.entries[0].is_blinking);

    assert!(scanner.notify_slot_clicked(key));
    assert!(!scanner.notify_slot_clicked(key), "second click is a no-op");
    assert!(!scanner.current_entries()[0].is_blinking);

    let r_after_click = scanner.poll_with_snapshot(
        9_520,
        &sample_h1,
        |_| panic!("click clear must not force GDI decode on unchanged slot"),
        |_| None,
    );
    assert!(!r_after_click.entries[0].is_blinking);
    assert_eq!(r_after_click.blinking_changes, vec![(key, false)]);
    assert!(r_after_click.has_visual_change);

    // A single follow-up switch right after click must NOT re-trigger `is_blinking` because
    // pre-click sliding window timestamps were cleared on click.
    let r_one_after_click = scanner.poll_with_snapshot(
        9_700,
        &sample_h2,
        |_| TrayIconFrame::Visible(icon_b.clone()),
        |_| None,
    );
    assert!(!r_one_after_click.entries[0].is_blinking);
}

#[test]
fn tray_decode_hicon_3state_distinguishes_visible_intentional_blank_and_invalid_gdi_handles() {
    use std::ffi::c_void;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
    use shell_win32::{OwnedHBitmap, OwnedHIcon, OwnedScreenDc};

    // 1. Null & invalid HICON -> InvalidOrMissing.
    assert_eq!(
        decode_tray_hicon_frame(HICON::default(), 32),
        TrayIconFrame::InvalidOrMissing
    );
    assert_eq!(
        decode_tray_hicon_frame(HICON(0xDEAD_BEEFusize as *mut c_void), 32),
        TrayIconFrame::InvalidOrMissing
    );

    let make_test_hicon = |fill_bgra: [u8; 4], all_transparent_mask: bool| -> OwnedHIcon {
        let screen_dc = OwnedScreenDc::acquire().expect("screen dc");
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 16,
                biHeight: -16,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color_bmp = OwnedHBitmap(
            unsafe { CreateDIBSection(Some(screen_dc.0), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
                .expect("CreateDIBSection"),
        );
        let slice = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, 16 * 16 * 4) };
        for px in slice.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&fill_bgra);
        }
        let mask_bytes = [if all_transparent_mask { 0xFFu8 } else { 0x00u8 }; 16 * 2];
        let mask_bmp = OwnedHBitmap(unsafe {
            CreateBitmap(16, 16, 1, 1, Some(mask_bytes.as_ptr() as *const c_void))
        });
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp.0,
            hbmColor: color_bmp.0,
        };
        OwnedHIcon(unsafe { CreateIconIndirect(&info) }.expect("CreateIconIndirect"))
    };

    // 2. Real fully transparent Win32 HICON (WeChat/QQ blink-off icon) -> IntentionalBlank!
    let blank_hicon = make_test_hicon([0, 0, 0, 0], true);
    assert_eq!(
        decode_tray_hicon_frame(blank_hicon.0, 32),
        TrayIconFrame::IntentionalBlank,
        "valid all-transparent Win32 HICON must classify as IntentionalBlank"
    );

    // 3. Real green Win32 HICON -> Visible with non-zero hash!
    let green_hicon = make_test_hicon([0x60, 0xC1, 0x07, 0xFF], false);
    match decode_tray_hicon_frame(green_hicon.0, 32) {
        TrayIconFrame::Visible(icon) => {
            assert_ne!(compute_tray_frame_hash(Some(&icon)), BLANK_FRAME_HASH);
        }
        other => panic!("expected TrayIconFrame::Visible for green HICON, got {other:?}"),
    }

    // 4. Zero GDI handle leak across 60 repeated 3-state decodes (both Visible & IntentionalBlank):
    let (gdi_before, _) = shell_win32::get_gui_resource_counts();
    for _ in 0..30 {
        assert_eq!(
            decode_tray_hicon_frame(blank_hicon.0, 32),
            TrayIconFrame::IntentionalBlank
        );
        assert!(matches!(
            decode_tray_hicon_frame(green_hicon.0, 32),
            TrayIconFrame::Visible(_)
        ));
    }
    let (gdi_after, _) = shell_win32::get_gui_resource_counts();
    assert!(
        gdi_after.saturating_sub(gdi_before) <= 2,
        "GDI handles leaked across 60 3-state tray decodes: before={gdi_before}, after={gdi_after}"
    );
}
