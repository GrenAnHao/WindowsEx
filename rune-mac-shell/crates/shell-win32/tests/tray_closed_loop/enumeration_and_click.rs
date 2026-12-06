use super::*;
use crate::common::*;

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
        make_entry("antigravity", 0x12, 3, r"C:\Users\Demo\AppData\Local\Programs\antigravity\Antigravity.exe", None, false),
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

