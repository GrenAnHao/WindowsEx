use super::*;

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
