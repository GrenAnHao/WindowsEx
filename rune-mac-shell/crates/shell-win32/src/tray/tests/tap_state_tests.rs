use super::*;
use crate::tray::tap_protocol::{TAP_NIF_GUID, TapIconRgba};

fn make_hermetic_state() -> TrayState {
    TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: true,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: Vec::new(),
        nis_explorer_verified_ids: HashSet::new(),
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
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(Vec::new())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    }
}

#[test]
fn tap_authoritative_merge_handles_incremental_flags_state_mask_version_and_delete() {
    let mut state = make_hermetic_state();
    let hwnd: isize = 0x0042_1234;
    let uid: u32 = 9;

    // Seed a stale NIS row with wrong guessed callback/tooltip but persisted `is_promoted = true`.
    state.cached_nis_items.push(NisItemMeta {
        entry: TrayIconEntry {
            id: format!("hwnd:{hwnd:#x}:uid:{uid}"),
            hwnd,
            uid,
            callback_message: 0x0401,
            version: 0,
            exe_name: r"C:\Apps\WeChat\WeChat.exe".into(),
            tooltip: "Stale Registry Tip".into(),
            is_visible: true,
            is_promoted: true,
            ..Default::default()
        },
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: Some(3),
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: false,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: true,
    });

    // 1. NIM_ADD from tap with authoritative callback, tooltip, and straight RGBA icon.
    let red_2x2 = TapIconRgba {
        width: 2,
        height: 2,
        pixels: vec![
            255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
        ],
    };
    let add = TapNotifyIcon {
        dw_message: TAP_NIM_ADD,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
        u_callback_message: 0x0499,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "微信".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: Some(red_2x2),
    };
    let (list, balloon) = state.apply_tap_event(&add, r"C:\Apps\WeChat\WeChat.exe".into());
    assert!(balloon.is_none());
    let list = list.expect("NIM_ADD must commit snapshot");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].callback_message, 0x0499);
    assert_eq!(list[0].tooltip, "微信");
    assert!(list[0].is_promoted, "must preserve persisted NIS promoted zone");
    assert_eq!(list[0].icon.as_ref().map(|i| (i.width, i.height)), Some((2, 2)));

    // 2. NIM_SETVERSION upgrades protocol version to NOTIFYICON_VERSION_4.
    let set_ver = TapNotifyIcon {
        dw_message: TAP_NIM_SETVERSION,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: 0,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: NOTIFYICON_VERSION_4,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list, _) = state.apply_tap_event(&set_ver, String::new());
    let list = list.expect("NIM_SETVERSION must commit updated version");
    assert_eq!(list[0].version, NOTIFYICON_VERSION_4);
    assert_eq!(list[0].callback_message, 0x0499);

    // 3. NIM_MODIFY with NIF_STATE + NIS_HIDDEN hides icon (even with stale NIS row present).
    let hide = TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_STATE,
        u_callback_message: 0,
        dw_state: TAP_NIS_HIDDEN,
        dw_state_mask: TAP_NIS_HIDDEN,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list, _) = state.apply_tap_event(&hide, String::new());
    let list = list.expect("hiding icon must commit empty visible list");
    assert!(list.is_empty(), "hidden tap icon must not reappear via NIS");

    // 4. NIM_MODIFY clearing NIS_HIDDEN restores visibility while keeping tip/callback/version.
    let show = TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_STATE,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: TAP_NIS_HIDDEN,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list, _) = state.apply_tap_event(&show, String::new());
    let list = list.expect("unhiding icon must restore it");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].tooltip, "微信");
    assert_eq!(list[0].callback_message, 0x0499);
    assert_eq!(list[0].version, NOTIFYICON_VERSION_4);

    // 5. NIF_INFO emits ShellTrayBalloonEvent for both non-empty show and empty-body withdraw.
    let show_balloon = TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_INFO,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0x1,
        guid_bytes: None,
        tip: String::new(),
        info: "收到新消息".into(),
        info_title: "微信".into(),
        icon_rgba: None,
    };
    let (_, balloon_ev) = state.apply_tap_event(&show_balloon, String::new());
    let balloon_ev = balloon_ev.expect("NIF_INFO must emit ShellTrayBalloonEvent");
    assert_eq!(balloon_ev.owner_hwnd, hwnd);
    assert_eq!(balloon_ev.uid, uid);
    assert_eq!(balloon_ev.callback_message, 0x0499);
    assert_eq!(balloon_ev.protocol_version, NOTIFYICON_VERSION_4);
    assert_eq!(balloon_ev.title, "微信");
    assert_eq!(balloon_ev.body, "收到新消息");
    assert!(balloon_ev.icon_rgba.is_some());

    let withdraw_balloon = TapNotifyIcon {
        info: String::new(),
        info_title: String::new(),
        ..show_balloon
    };
    let (_, withdraw_ev) = state.apply_tap_event(&withdraw_balloon, String::new());
    let withdraw_ev = withdraw_ev.expect("empty NIF_INFO must emit withdraw event");
    assert!(withdraw_ev.body.is_empty());

    // 6. NIM_DELETE removes the icon cleanly.
    let del = TapNotifyIcon {
        dw_message: TAP_NIM_DELETE,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_GUID,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list, _) = state.apply_tap_event(&del, String::new());
    assert_eq!(list.unwrap_or_default().len(), 0);
}

#[test]
fn remove_tap_owner_evicts_crashed_app_icons() {
    let mut state = make_hermetic_state();
    let hwnd: isize = 0x0055_0001;
    let add = TapNotifyIcon {
        dw_message: TAP_NIM_ADD,
        uid: 1,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP,
        u_callback_message: 0x0401,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "Crashed App".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list, _) = state.apply_tap_event(&add, r"C:\Apps\Crash.exe".into());
    assert_eq!(list.unwrap().len(), 1);

    let after_crash = state.remove_tap_owner(hwnd).expect("crash eviction commits");
    assert!(after_crash.is_empty());
}

#[test]
fn tap_delta_tip_modify_preserves_icon_and_keeps_blink_off_intact() {
    use crate::tray::tap_protocol::{TAP_NIF_ICON, TAP_NIF_TIP};

    let mut state = make_hermetic_state();
    let hwnd: isize = 0x0066_0001;
    let uid: u32 = 12;
    let blue = TapIconRgba {
        width: 2,
        height: 2,
        pixels: vec![
            0, 122, 255, 255, 0, 122, 255, 255, 0, 122, 255, 255, 0, 122, 255, 255,
        ],
    };
    let add = TapNotifyIcon {
        dw_message: TAP_NIM_ADD,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
        u_callback_message: 0x0455,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "CPU 10%".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: Some(blue),
    };
    let (list1, _) = state.apply_tap_event(&add, r"C:\Apps\Argus.exe".into());
    let list1 = list1.expect("NIM_ADD commits");
    let initial_hash = list1[0].frame_hash;
    let initial_rev = list1[0].frame_revision;
    assert_ne!(initial_hash, BLANK_FRAME_HASH);
    assert!(!list1[0].is_blank_frame);
    assert!(list1[0].icon.is_some());

    // Delta NIM_MODIFY with `NIF_ICON` stripped by `SlotDeduper` (`u_flags = TAP_NIF_TIP`,
    // `icon_rgba = None`): must update tooltip while preserving pixels, hash, revision, and
    // straight_icon_rgba for future balloons.
    let tip_delta = TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_TIP,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "CPU 11%".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list2, _) = state.apply_tap_event(&tip_delta, String::new());
    let list2 = list2.expect("tooltip change commits");
    assert_eq!(list2[0].tooltip, "CPU 11%");
    assert_eq!(list2[0].frame_hash, initial_hash);
    assert_eq!(list2[0].frame_revision, initial_rev);
    assert!(!list2[0].is_blank_frame);
    assert!(list2[0].icon.is_some());
    assert!(
        state
            .tap_items
            .get(&list2[0].id)
            .and_then(|r| r.straight_icon_rgba.as_ref())
            .is_some()
    );

    // Explicit blink-off (`u_flags` retains `TAP_NIF_ICON`, `icon_rgba = None`) MUST still enter
    // intentional blank state.
    let blink_off = TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid,
        owner_hwnd: hwnd as i64,
        u_flags: TAP_NIF_ICON,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    };
    let (list3, _) = state.apply_tap_event(&blink_off, String::new());
    let list3 = list3.expect("explicit NIF_ICON + None enters blank frame");
    assert!(list3[0].is_blank_frame);
    assert!(list3[0].icon.is_none());
    assert_eq!(list3[0].frame_hash, BLANK_FRAME_HASH);
}
