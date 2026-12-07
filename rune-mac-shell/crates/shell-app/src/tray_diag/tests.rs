use super::*;
use shell_win32::{IconRgba, MergedToolbarTrayItem, TrayFilterReason, TrayIdentityKind, TrayMergeReport};

fn sample_diag() -> TrayToolbarScanDiag {
    let icon = IconRgba {
        width: 2,
        height: 2,
        pixels: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 128],
    };
    TrayToolbarScanDiag {
        explorer_pid: Some(1000),
        explorer_toolbar_pid: Some(1000),
        toolbars: vec![shell_win32::TrayToolbarContainerDiag {
            hwnd: 0x1010A,
            container: TrayToolbarContainer::SysPagerPromoted,
            ancestry: "Shell_TrayWnd > TrayNotifyWnd > SysPager > ToolbarWindow32".into(),
            button_count: 2,
            is_wow64_host: false,
        }],
        buttons: vec![
            TrayButtonDiag {
                container: TrayToolbarContainer::SysPagerPromoted,
                toolbar_hwnd: 0x1010A,
                button_index: 0,
                raw_owner_hwnd: 0x0000_0000_0005_012A,
                owner_hwnd: 0x5012A,
                hwnd_valid: true,
                owner_pid: 4120,
                identity_kind: TrayIdentityKind::ExePath,
                identity: r"C:\Program Files\Clash Verge\clash-verge.exe".into(),
                class_name: "Clash Verge Window".into(),
                uid: 1,
                callback_message: 0x8001,
                version: 4,
                fs_state: 0x0C,
                dw_state: 0,
                h_icon: 0x2005F,
                tooltip: "Clash Verge\nRunning".into(),
                reg_subkey: Some("1234567890123456".into()),
                reg_initial_tooltip: Some("Clash Verge".into()),
                reg_is_promoted: Some(true),
                icon_size: Some((2, 2)),
                icon_opaque_ratio: 0.5,
                outcome: TrayButtonOutcome::Kept { is_promoted: true },
            },
            TrayButtonDiag {
                container: TrayToolbarContainer::SysPagerPromoted,
                toolbar_hwnd: 0x1010A,
                button_index: 1,
                raw_owner_hwnd: 0xFFFF_FFFF_0006_0001,
                owner_hwnd: 0x60001,
                hwnd_valid: true,
                owner_pid: 777,
                identity_kind: TrayIdentityKind::WindowClass,
                identity: "class:HipsTrayWnd".into(),
                class_name: "HipsTrayWnd".into(),
                uid: 421,
                callback_message: 0x0401,
                version: 0,
                fs_state: 0x01,
                dw_state: 1,
                h_icon: 0,
                tooltip: String::new(),
                reg_subkey: None,
                reg_initial_tooltip: None,
                reg_is_promoted: None,
                icon_size: None,
                icon_opaque_ratio: 0.0,
                outcome: TrayButtonOutcome::Filtered(TrayFilterReason::NisHidden),
            },
        ],
        merges: vec![TrayMergeReport {
            owner_hwnd: 0x5012A,
            uid: 1,
            kept_container: TrayToolbarContainer::SysPagerPromoted,
            absorbed_from: vec![TrayToolbarContainer::OverflowWindow],
            preferred_source: Some(TrayToolbarContainer::SysPagerPromoted),
        }],
        merged: vec![MergedToolbarTrayItem {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x5012A,
            uid: 1,
            callback_message: 0x8001,
            version: 4,
            hicon: 0x2005F,
            tooltip: "Clash Verge · Running".into(),
            exe_path: r"C:\Program Files\Clash Verge\clash-verge.exe".into(),
            guid: None,
            icon: Some(icon),
            is_promoted: true,
            tb_state: 0x0C,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        }],
        scan_micros: 412,
    }
}

#[test]
fn list_tray_report_is_one_line_per_button_with_keep_filter_and_icon_details() {
    let report = format_tray_diag_report(&sample_diag());
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines.len(), 6, "summary + 1 container + 2 buttons + 1 merge + 1 final");
    assert!(lines[0].contains("explorer_pid=1000"));
    assert!(lines[0].contains("containers=1 buttons=2 kept=1(pinned=1,collapsible=0) filtered=1 kept_without_icon=0 merges=1"));
    assert!(lines[1].contains("container #0 hwnd=0x0001010A kind=SysPagerPromoted buttons=2 wow64=false"));
    assert!(lines[1].contains("ancestry=\"Shell_TrayWnd > TrayNotifyWnd > SysPager > ToolbarWindow32\""));
    let kept = lines[2];
    assert!(kept.contains("#00 [Kept(Pinned)] container=SysPagerPromoted"));
    assert!(kept.contains("hwnd=0x0005012A raw_hwnd=0x000000000005012A valid=true pid=4120"));
    assert!(kept.contains("uid=1 cb=0x00008001 ver=4 fs_state=0x0C dw_state=0x00000000 hicon=0x0002005F"));
    assert!(kept.contains("icon=2x2 opaque=0.500"));
    assert!(kept.contains("reg=\"1234567890123456\" reg_promoted=1 reg_tip=\"Clash Verge\""));
    assert!(!kept.contains('\n'), "tooltip newlines must be collapsed onto one line");
    let filtered = lines[3];
    assert!(filtered.contains("#01 [Filtered(NisHidden)]"));
    assert!(filtered.contains("raw_hwnd=0xFFFFFFFF00060001"));
    assert!(filtered.contains("class_identity=\"class:HipsTrayWnd\""));
    assert!(filtered.contains("icon=none opaque=0.000"));
    assert!(lines[4].contains("merge hwnd=0x0005012A uid=1 kept=SysPagerPromoted absorbed=[OverflowWindow] preferred=SysPagerPromoted"));
    assert!(lines[5].contains("final #00 Pinned hwnd=0x0005012A uid=1 promoted=true hicon=0x0002005F icon=2x2 opaque=0.500"));
}

#[test]
fn list_tray_report_includes_nis_tier_rows_with_live_gating_decision() {
    let diag = NisScanDiag {
        explorer_reachable: true,
        explorer_tray_rendering: false,
        show_all_tray_icons: false,
        uia_hint_count: 4,
        rows: vec![
            NisRowDiag {
                reg_key: "11836355296814141481".into(),
                exe_path: r"C:\Program Files\Clash Verge\clash-verge.exe".into(),
                uid: 2,
                guid: None,
                reg_is_promoted: Some(true),
                ui_order: Some(2),
                initial_tooltip: "Clash Verge".into(),
                has_icon_snapshot: true,
                icon_size: Some((32, 32)),
                icon_opaque_ratio: 0.612,
                owner_hwnd: 0x103F0,
                rect_verified: false,
                uia_verified: false,
                helper_verified: false,
                dedicated_tray_verified: false,
                process_live_verified: true,
                bluetooth_live_verified: false,
                explorer_allowlisted: false,
                effective_promoted: true,
                included: true,
                filter_reason: None,
            },
            NisRowDiag {
                reg_key: "13128403114128240878".into(),
                exe_path: r"C:\Program Files\Huorong\Sysdiag\bin\ARPProtection.exe".into(),
                uid: 0,
                guid: None,
                reg_is_promoted: None,
                ui_order: Some(32),
                initial_tooltip: "火绒安全-ARP防护".into(),
                has_icon_snapshot: true,
                icon_size: Some((32, 32)),
                icon_opaque_ratio: 0.5,
                owner_hwnd: 0x20404,
                rect_verified: false,
                uia_verified: false,
                helper_verified: false,
                dedicated_tray_verified: false,
                process_live_verified: false,
                bluetooth_live_verified: false,
                explorer_allowlisted: false,
                effective_promoted: false,
                included: false,
                filter_reason: Some("BackgroundNonTrayHelper"),
            },
            NisRowDiag {
                reg_key: "13094419141800810983".into(),
                exe_path: r"E:\Soda Music\3.9.0\SodaMusic.exe".into(),
                uid: 3,
                guid: None,
                reg_is_promoted: None,
                ui_order: Some(6),
                initial_tooltip: "SodaMusic".into(),
                has_icon_snapshot: true,
                icon_size: None,
                icon_opaque_ratio: 0.0,
                owner_hwnd: 0x706CC,
                rect_verified: false,
                uia_verified: false,
                helper_verified: true,
                dedicated_tray_verified: false,
                process_live_verified: true,
                bluetooth_live_verified: false,
                explorer_allowlisted: false,
                effective_promoted: false,
                included: true,
                filter_reason: None,
            },
        ],
        scan_micros: 1830,
    };
    let report = format_nis_diag_report(&diag);
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines.len(), 5, "summary + NOTE + 3 rows");
    assert!(lines[0].contains("nis explorer_reachable=1 tray_rendering=0 show_all=0 uia_hints=4 rows=3"));
    assert!(lines[0].contains("included=2(pinned=1,collapsible=1) excluded=1 included_without_icon=1"));
    assert!(lines[1].contains("tray_rendering") || lines[1].contains("hidden right now"));
    let clash = lines[2];
    assert!(clash.contains("nis #00 [Kept(Pinned)] reg=\"11836355296814141481\""));
    assert!(clash.contains("uid=2 guid=- reg_promoted=1 ui_order=2 hwnd=0x000103F0 rect=0 uia=0 helper=0 dedicated=0 process_live=1"));
    assert!(clash.contains("icon=32x32 opaque=0.612"));
    assert!(clash.contains("tip=\"Clash Verge\""));
    assert!(lines[3].contains("nis #01 [Filtered(BackgroundNonTrayHelper)]"));
    assert!(lines[3].contains("process_live=0"));
    assert!(lines[4].contains("nis #02 [Kept(Collapsible)]"));
    assert!(lines[4].contains("helper=1 dedicated=0 process_live=1 snapshot=1 icon=none opaque=0.000"));
    assert!(!lines[4].contains('\n'));
}

#[test]
fn quote_one_line_escapes_and_collapses() {
    assert_eq!(quote_one_line("a\"b\\c"), "\"a\\\"b\\\\c\"");
    assert_eq!(quote_one_line("x\ny\rz"), "\"x y z\"");
}

#[test]
fn list_tray_realtime_report_prints_revision_hash_blank_and_blinking() {
    let entries = vec![
        TrayIconEntry {
            id: "wechat-1".into(),
            hwnd: 0x5012A,
            uid: 1,
            tooltip: "WeChat".into(),
            is_visible: true,
            is_promoted: false,
            frame_hash: 0,
            frame_revision: 7,
            is_blank_frame: true,
            is_blinking: true,
            ..Default::default()
        },
        TrayIconEntry {
            id: "clash-2".into(),
            hwnd: 0x60100,
            uid: 2,
            tooltip: "Clash".into(),
            is_visible: true,
            is_promoted: true,
            frame_hash: 0xDEAD_BEEF_CAFE_0001,
            frame_revision: 3,
            is_blank_frame: false,
            is_blinking: false,
            ..Default::default()
        },
    ];
    let report = format_realtime_tray_report(&entries);
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("realtime slots=2 blinking=1 blank=1"));
    assert!(lines[1].contains("rt #00 Collapsible"));
    assert!(lines[1].contains("rev=7 hash=0x0000000000000000 blank=1 blinking=1"));
    assert!(lines[2].contains("rt #01 Pinned"));
    assert!(lines[2].contains("rev=3 hash=0xDEADBEEFCAFE0001 blank=0 blinking=0"));
}
