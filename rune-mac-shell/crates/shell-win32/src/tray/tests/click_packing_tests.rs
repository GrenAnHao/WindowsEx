use super::*;

#[test]
fn traydata_version_reads_u_version_and_ignores_dw_state_flags() {
    assert_eq!(size_of::<TrayData64>(), 32);
    // NIS_HIDDEN (1) / NIS_SHAREDICON (2) in dw_state must NOT be misread as protocol version!
    assert_eq!(parse_traydata_version(1, 0), 0);
    assert_eq!(parse_traydata_version(2, 0), 0);
    assert_eq!(parse_traydata_version(3, 0), 0);
    // Genuine v3 / v4 versions in offset +20 (`u_version`) are preserved.
    assert_eq!(parse_traydata_version(0, NOTIFYICON_VERSION_3), NOTIFYICON_VERSION_3);
    assert_eq!(parse_traydata_version(2, NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    assert_eq!(parse_traydata_version(0, NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    // Defensive fallback if shell places v4 in offset +16 while offset +20 is 0.
    assert_eq!(parse_traydata_version(NOTIFYICON_VERSION_4, 0), NOTIFYICON_VERSION_4);
}

#[test]
fn tray_click_packing_legacy_protocol_msg_is_always_u_callback_message() {
    // v0 legacy protocol: EVERY message has Msg == u_callback_message (never a genuine
    // WM_CONTEXTMENU window message); LeftClick is WM_LBUTTONDOWN -> WM_LBUTTONUP (no
    // NIN_SELECT), RightClick is WM_RBUTTONDOWN -> WM_RBUTTONUP, DoubleClick is
    // WM_LBUTTONDBLCLK -> WM_LBUTTONUP; wParam == uID, lParam == event id (no coordinates).
    let item = sample_entry(0, 0x0500);
    assert_eq!(
        pack_tray_params(&item, WM_MOUSEMOVE, (320, 14)),
        (42usize, WM_MOUSEMOVE as isize)
    );
    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, 320, 14);
    assert_eq!(left.len(), 2);
    assert_eq!(
        left[0],
        TrayPackedMessage {
            message: 0x0500,
            wparam: 42,
            lparam: WM_LBUTTONDOWN as isize,
        }
    );
    assert_eq!(left[1].lparam, WM_LBUTTONUP as isize);
    assert!(left.iter().all(|m| m.message == 0x0500));

    let dbl = pack_tray_click_messages(&item, TrayClickKind::DoubleClick, 100, 20);
    assert_eq!(dbl.len(), 2);
    assert_eq!(dbl[0].lparam, WM_LBUTTONDBLCLK as isize);
    assert_eq!(dbl[1].lparam, WM_LBUTTONUP as isize);

    // Strict order: WM_RBUTTONDOWN -> WM_RBUTTONUP (exactly 2 messages, no WM_MOUSEMOVE,
    // no genuine WM_CONTEXTMENU).
    let right = pack_tray_click_messages(&item, TrayClickKind::RightClick, 100, 20);
    assert_eq!(right.len(), 2);
    assert_eq!(right[0].message, 0x0500);
    assert_eq!(right[0].wparam, 42);
    assert_eq!(right[0].lparam, WM_RBUTTONDOWN as isize);
    assert_eq!(right[1].message, 0x0500);
    assert_eq!(right[1].wparam, 42);
    assert_eq!(right[1].lparam, WM_RBUTTONUP as isize);
    assert!(
        right.iter().all(|m| m.message != WM_CONTEXTMENU),
        "WM_CONTEXTMENU (0x007B) must NEVER be used as the Msg argument"
    );

    // v3 protocol: legacy wParam = uID / lParam = event, plus NIN_SELECT (left) and
    // WM_CONTEXTMENU-as-event (right) delivered THROUGH the callback message.
    let v3_item = sample_entry(NOTIFYICON_VERSION_3, 0x0500);
    let v3_left = pack_tray_click_messages(&v3_item, TrayClickKind::LeftClick, 320, 14);
    assert_eq!(v3_left.len(), 3);
    assert_eq!(v3_left[1].lparam, WM_LBUTTONUP as isize);
    assert_eq!(v3_left[2].lparam, NIN_SELECT as isize);
    assert!(v3_left.iter().all(|m| m.message == 0x0500 && m.wparam == 42));
    let v3_right = pack_tray_click_messages(&v3_item, TrayClickKind::RightClick, 320, 14);
    assert_eq!(v3_right.len(), 3);
    assert_eq!(v3_right[2].message, 0x0500, "v3 WM_CONTEXTMENU travels through the callback message");
    assert_eq!(v3_right[2].wparam, 42);
    assert_eq!(v3_right[2].lparam, WM_CONTEXTMENU as isize);
}

/// Byte-level spec: a `uTimeout`-polluted `u_version` (5000 / 10000) MUST use the legacy
/// layout — never the v4 coordinate packing — and every Msg is `u_callback_message`.
#[test]
fn tray_click_packing_polluted_or_zero_version_uses_legacy_layout_exactly() {
    for polluted in [0u32, 1, 2, 5, 5000, 10000] {
        let item = TrayIconEntry {
            id: "spec:7".into(),
            hwnd: 0x0012_3456,
            uid: 7,
            callback_message: 0x8002,
            version: polluted,
            ..Default::default()
        };
        assert!(!tray_uses_v4_protocol(polluted));
        assert_eq!(normalize_tray_protocol_version(polluted), 0);
        let right = pack_tray_click_messages_with_anchor(
            &item,
            TrayClickKind::RightClick,
            (2350, 21),
            (2350, 42),
        );
        assert_eq!(right.len(), 2, "legacy right-click is exactly RBUTTONDOWN + RBUTTONUP");
        for (idx, (m, ev)) in right
            .iter()
            .zip([WM_RBUTTONDOWN, WM_RBUTTONUP])
            .enumerate()
        {
            assert_eq!(m.message, 0x8002, "msg #{idx}: Msg must be u_callback_message");
            assert_eq!(m.wparam, 7, "msg #{idx}: wParam is uID (never coordinates)");
            assert_eq!(m.lparam, ev as isize, "msg #{idx}: lParam is the event id");
        }
        let left = pack_tray_click_messages_with_anchor(
            &item,
            TrayClickKind::LeftClick,
            (2350, 21),
            (2350, 42),
        );
        assert_eq!(left.len(), 2);
        assert_eq!(left[0].lparam, WM_LBUTTONDOWN as isize);
        assert_eq!(left[1].lparam, WM_LBUTTONUP as isize);
        assert!(left.iter().all(|m| m.message == 0x8002 && m.wparam == 7));
    }
    // Only 3 and 4 survive normalization.
    assert_eq!(normalize_tray_protocol_version(NOTIFYICON_VERSION_3), NOTIFYICON_VERSION_3);
    assert_eq!(normalize_tray_protocol_version(NOTIFYICON_VERSION_4), NOTIFYICON_VERSION_4);
    assert!(tray_uses_v4_protocol(4));
    assert!(tray_uses_v3_protocol(3));
    assert!(!tray_uses_v3_protocol(4));
}

/// Byte-level spec (v4): `u_callback_message = 0x8001, u_id = 1, u_version = 4,
/// anchor = (2350, 42)` -> right-click = exactly 3 messages, all with `Msg == 0x8001`
/// (never `0x007B`), the third carrying `wParam == MAKEWPARAM(2350, 42)` and
/// `lParam == MAKELPARAM(0x007B, 1)`.
#[test]
fn tray_click_packing_version4_protocol_byte_exact() {
    let item = TrayIconEntry {
        id: "spec:1".into(),
        hwnd: 0x0012_3456,
        uid: 1,
        callback_message: 0x8001,
        version: NOTIFYICON_VERSION_4,
        ..Default::default()
    };
    let anchor = (2350i32, 42i32);
    let right = pack_tray_click_messages_with_anchor(
        &item,
        TrayClickKind::RightClick,
        (2350, 21),
        anchor,
    );
    assert_eq!(right.len(), 3, "v4 right-click is exactly RBUTTONDOWN + RBUTTONUP + CONTEXTMENU");
    for m in &right {
        assert_eq!(m.message, 0x8001, "Msg must be u_callback_message, never WM_CONTEXTMENU (0x007B)");
        assert_eq!(m.wparam, ((42u16 as usize) << 16) | 2350usize, "wParam == MAKEWPARAM(2350, 42)");
    }
    assert_eq!(right[0].lparam, 0x0001_0204isize, "LOWORD = WM_RBUTTONDOWN, HIWORD = uID");
    assert_eq!(right[1].lparam, 0x0001_0205isize, "LOWORD = WM_RBUTTONUP, HIWORD = uID");
    assert_eq!(right[2].lparam, 0x0001_007Bisize, "lParam == MAKELPARAM(0x007B, 1)");

    let left = pack_tray_click_messages_with_anchor(
        &item,
        TrayClickKind::LeftClick,
        (2350, 21),
        anchor,
    );
    assert_eq!(left.len(), 3, "v4 left-click is exactly LBUTTONDOWN + LBUTTONUP + NIN_SELECT");
    assert!(left.iter().all(|m| m.message == 0x8001));
    assert_eq!(left[0].lparam, 0x0001_0201isize);
    assert_eq!(left[1].lparam, 0x0001_0202isize);
    assert_eq!(left[2].lparam, 0x0001_0400isize, "LOWORD = NIN_SELECT (0x0400)");
    assert_eq!(
        tray_click_event_sequence(&item, TrayClickKind::RightClick),
        vec![WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]
    );
    assert_eq!(
        tray_click_event_sequence(&item, TrayClickKind::LeftClick),
        vec![WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]
    );

    // Negative secondary-monitor coordinates survive the signed 16-bit packing.
    let (w, _) = pack_tray_params(&item, WM_RBUTTONDOWN, (-400, 40));
    assert_eq!(w as u16 as i16, -400);
}

#[test]
fn tray_click_anchor_is_icon_center_at_menubar_bottom_in_physical_pixels() {
    let bar = ScreenRectPx::new(0, 0, 3840, 42);
    let icon = ScreenRectPx::new(3790, 0, 3830, 42);
    // Hover anchor stays flush at the MenuBar bottom edge.
    assert_eq!(compute_tray_anchor_pt_phys(icon, Some(bar)), (3810, 42));
    // Click anchor: icon horizontal center, exactly the MenuBar bottom edge (no inset), so
    // native menus open flush beneath the bar.
    assert_eq!(compute_tray_click_anchor_pt_phys(icon, Some(bar)), (3810, 42));
    // Without a MenuBar rect: fall back to the icon's own bottom edge.
    assert_eq!(compute_tray_click_anchor_pt_phys(icon, None), (3810, 42));
    let tall_icon = ScreenRectPx::new(3790, 4, 3830, 36);
    assert_eq!(compute_tray_click_anchor_pt_phys(tall_icon, Some(bar)), (3810, 42));
    assert_eq!(compute_tray_click_anchor_pt_phys(tall_icon, None), (3810, 36));
    // Icon center + cursor pinning decisions.
    assert_eq!(tray_icon_center_pt_phys(Some(icon)), Some((3810, 21)));
    assert_eq!(tray_icon_center_pt_phys(None), None);
    assert_eq!(tray_icon_center_pt_phys(Some(ScreenRectPx::new(5, 5, 5, 9))), None);
    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (3800, 10), (3810, 21)),
        None,
        "cursor already on the icon must not move"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(Some(icon), (100, 600), (3810, 21)),
        Some((3810, 21)),
        "cursor off the icon is pinned to its center"
    );
    assert_eq!(
        pinned_cursor_pos_for_tray_click(None, (100, 600), (3810, 21)),
        None,
        "no rect -> never move the cursor"
    );
}

#[test]
fn tray_click_packing_version4_protocol_and_default_callback() {
    let item = sample_entry(NOTIFYICON_VERSION_4, 0);
    let right = pack_tray_click_messages(&item, TrayClickKind::RightClick, 1850, 16);
    assert_eq!(right.len(), 3);
    assert_eq!(right[0].message, WM_USER + 1);

    let expected_wparam = ((16u32 << 16) | 1850u32) as usize;
    let expected_rdown_lparam = ((42u32 << 16) | (WM_RBUTTONDOWN & 0xFFFF)) as usize as isize;
    let expected_ctx_lparam = ((42u32 << 16) | (WM_CONTEXTMENU & 0xFFFF)) as usize as isize;

    assert_eq!(right[0].wparam, expected_wparam);
    assert_eq!(right[0].lparam, expected_rdown_lparam);
    assert_eq!(right[2].wparam, expected_wparam);
    assert_eq!(right[2].lparam, expected_ctx_lparam);

    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, 1850, 16);
    assert_eq!(left.len(), 3);
    assert_eq!(
        left[2].lparam,
        ((42u32 << 16) | (NIN_SELECT & 0xFFFF)) as usize as isize
    );
}

#[test]
fn tray_click_packing_handles_negative_multimonitor_coords() {
    let item = sample_entry(NOTIFYICON_VERSION_4, 0x0455);
    let left = pack_tray_click_messages(&item, TrayClickKind::LeftClick, -200, -10);
    let x16 = (-200i16) as u16;
    let y16 = (-10i16) as u16;
    let expected_wparam = (((y16 as u32) << 16) | (x16 as u32)) as usize;
    assert_eq!(left[0].wparam, expected_wparam);
}

#[test]
fn forward_tray_right_click_never_launches_exe_when_unreachable() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let unreachable = TrayIconEntry {
        id: "unreachable:0".into(),
        hwnd: 0,
        uid: 99,
        callback_message: 0,
        version: NOTIFYICON_VERSION_4,
        exe_name: r"C:\Windows\System32\notepad.exe".into(),
        tooltip: "Missing Tray App".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: false,
        ..Default::default()
    };
    let outcome =
        forward_tray_click_at(&unreachable, TrayClickKind::RightClick, (100, 10))
            .expect("unreachable RightClick must return Ok(NotFound) rather than launching");
    assert_eq!(outcome, TrayClickOutcome::NotFound);
}

#[test]
fn v4_popup_open_close_param_packing_and_proxy_mode_default() {
    assert_eq!(TrayProxyMode::default(), TrayProxyMode::Persistent);
    let v4 = sample_entry(NOTIFYICON_VERSION_4, WM_USER + 42);
    let (wp_open, lp_open) = pack_tray_params(&v4, NIN_POPUPOPEN, (640, 24));
    assert_eq!(wp_open, ((24u32 << 16) | 640u32) as usize);
    assert_eq!(
        lp_open as u32,
        ((v4.uid & 0xFFFF) << 16) | (NIN_POPUPOPEN & 0xFFFF)
    );
    let (_wp_close, lp_close) = pack_tray_params(&v4, NIN_POPUPCLOSE, (640, 24));
    assert_eq!(
        lp_close as u32,
        ((v4.uid & 0xFFFF) << 16) | (NIN_POPUPCLOSE & 0xFFFF)
    );

    let v3 = sample_entry(NOTIFYICON_VERSION_3, WM_USER + 1);
    assert!(!forward_tray_hover_leave(&v3, (0, 0)));
}

#[test]
fn pack_tray_click_messages_with_anchor_uses_menubar_bottom_for_contextmenu_and_nin_select() {
    let v4 = sample_entry(NOTIFYICON_VERSION_4, QT_TRAY_CALLBACK_MSG);
    let right_msgs = pack_tray_click_messages_with_anchor(
        &v4,
        TrayClickKind::RightClick,
        (2210, 18),
        (2210, 42),
    );
    // Exactly RBUTTONDOWN -> RBUTTONUP -> WM_CONTEXTMENU, every one through the callback
    // message and anchored at the MenuBar bottom edge (no cursor-coordinate WM_MOUSEMOVE).
    assert_eq!(right_msgs.len(), 3);
    let anchor_wp = (((42i16 as u16 as u32) << 16) | (2210i16 as u16 as u32)) as usize;
    assert!(right_msgs.iter().all(|m| m.message == QT_TRAY_CALLBACK_MSG));
    assert!(right_msgs.iter().all(|m| m.wparam == anchor_wp));
    assert_eq!(right_msgs[2].lparam as u32 & 0xFFFF, WM_CONTEXTMENU);

    let left_msgs = pack_tray_click_messages_with_anchor(
        &v4,
        TrayClickKind::LeftClick,
        (2210, 18),
        (2210, 42),
    );
    assert_eq!(left_msgs.len(), 3);
    assert!(left_msgs.iter().all(|m| m.wparam == anchor_wp));
    assert_eq!(left_msgs[2].lparam as u32 & 0xFFFF, NIN_SELECT);
}

#[test]
fn wake_v4_probe_only_triggers_when_version_unverified_and_zero_without_reaction() {
    use super::super::click::should_probe_v4_wake;
    assert!(should_probe_v4_wake(false, 0, false));
    assert!(!should_probe_v4_wake(false, 0, true));
    assert!(!should_probe_v4_wake(true, 0, false));
    assert!(!should_probe_v4_wake(false, NOTIFYICON_VERSION_4, false));
    assert!(!should_probe_v4_wake(true, NOTIFYICON_VERSION_4, false));
}
