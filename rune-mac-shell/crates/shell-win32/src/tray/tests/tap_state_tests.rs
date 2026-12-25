use super::*;
use std::time::{Duration, Instant};
use crate::ScreenRectPx;
use crate::raii::OwnedHandle;
use crate::tray::tap_protocol::{
    TAP_NIF_GUID, TRAY_TAP_MAX_RECTS, TRAY_TAP_RECTS_MAGIC, TRAY_TAP_SHM_VERSION, TapIconRgba,
    tray_tap_rects_shm_name,
};
use crate::tray::tap_rects::{
    TrayTapRectEntry, TrayTapRectTable, publish_tray_anchor_rect, upsert_rect_entry,
    with_tap_rect_answers_suspended,
};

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

#[test]
fn overlapped_named_pipe_connect_completes_ready_across_helper_frame() {
    use super::super::tap_client::{
        TestPipeWaitOutcome, arm_tap_pipe, test_create_manual_reset_event,
        test_wait_for_overlapped_connect,
    };
    use crate::raii::OwnedHandle;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows::Win32::Foundation::{ERROR_PIPE_BUSY, GENERIC_WRITE, GetLastError};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::OVERLAPPED;
    use windows::Win32::System::Pipes::WaitNamedPipeW;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::core::{HSTRING, PCWSTR};

    fn arm_in_callee(
        pipe_name: &str,
        io_event: windows::Win32::Foundation::HANDLE,
        connect_ov: &mut OVERLAPPED,
    ) -> (OwnedHandle, bool) {
        arm_tap_pipe(pipe_name, io_event, connect_ov).expect("arm_tap_pipe")
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pipe_name = format!(
        r"\\.\pipe\rune-mac-shell-tray-tap-test-{}-{nanos}",
        unsafe { GetCurrentProcessId() }
    );
    let stop_event = test_create_manual_reset_event(None).expect("stop event");
    let io_event = test_create_manual_reset_event(None).expect("io event");

    let mut connect_ov = OVERLAPPED::default();
    let (pipe, already_connected) = arm_in_callee(&pipe_name, io_event.0, &mut connect_ov);

    let client_pipe_name = pipe_name.clone();
    let join_handle = std::thread::spawn(move || {
        let wide = HSTRING::from(client_pipe_name.as_str());
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            } {
                Ok(h) => {
                    let _owned = OwnedHandle::from_raw(h);
                    return true;
                }
                Err(_) if Instant::now() < deadline => {
                    if unsafe { GetLastError() } == ERROR_PIPE_BUSY {
                        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), 50) };
                    } else {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                Err(_) => return false,
            }
        }
    });

    if !already_connected {
        let outcome = test_wait_for_overlapped_connect(
            pipe.0,
            io_event.0,
            stop_event.0,
            &connect_ov,
            Instant::now() + Duration::from_secs(3),
        );
        assert_eq!(outcome, TestPipeWaitOutcome::Ready);
    }

    assert!(join_handle.join().expect("client thread finished"));
}

#[test]
fn tap_active_outside_grace_drops_unverified_ghost_nis_rows() {
    let mut state = make_hermetic_state();
    // Helper-only ghost NIS row (no rect_verified / uia_verified).
    state.cached_nis_items.push(NisItemMeta {
        entry: TrayIconEntry {
            id: "nis:16854221836391842812".into(),
            hwnd: 0,
            uid: 420,
            exe_name: r"C:\Program Files\Huorong\Sysdiag\bin\HipsTray.exe".into(),
            tooltip: "火绒U盘防护".into(),
            is_visible: true,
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
    });
    // Rect-verified NIS row must still survive.
    state.cached_nis_items.push(NisItemMeta {
        entry: TrayIconEntry {
            id: "nis:verified".into(),
            hwnd: 0,
            uid: 1,
            exe_name: r"C:\Apps\Verified.exe".into(),
            tooltip: "Verified".into(),
            is_visible: true,
            ..Default::default()
        },
        is_promoted: true,
        explicit_reg_promoted: Some(true),
        ui_order: Some(1),
        rect_verified: true,
        uia_verified: false,
        helper_verified: false,
        dedicated_tray_verified: false,
        has_icon_snapshot: true,
        explorer_allowlisted_guid: None,
        bluetooth_live_verified: false,
        process_live_verified: true,
    });

    // Ensure grace window is expired relative to monotonic_ms_now() and tap_active == true.
    let list = state
        .rebuild_and_commit(false, false, false)
        .expect("rebuild should commit");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "nis:verified");
}

#[test]
fn rtpr_rect_upsert_preserves_distinct_guids_and_evicts_lru_after_32_slots() {
    let mut entries = Vec::new();
    let shared_hwnd = 0x4455_6677isize as i64;
    let guid_a = [1u8; 16];
    let guid_b = [2u8; 16];

    upsert_rect_entry(
        &mut entries,
        TrayTapRectEntry {
            hwnd: shared_hwnd,
            uid: 0,
            has_guid: 1,
            guid: guid_a,
            left: 100,
            top: 0,
            right: 124,
            bottom: 24,
        },
    );
    upsert_rect_entry(
        &mut entries,
        TrayTapRectEntry {
            hwnd: shared_hwnd,
            uid: 0,
            has_guid: 1,
            guid: guid_b,
            left: 128,
            top: 0,
            right: 152,
            bottom: 24,
        },
    );
    assert_eq!(
        entries.len(),
        2,
        "distinct GUID entries sharing an HWND must both remain cached"
    );
    assert_eq!(entries[0].guid, guid_b);
    assert_eq!(entries[1].guid, guid_a);

    // Fill past TRAY_TAP_MAX_RECTS (32) with distinct (hwnd, uid) slots; guid_a becomes LRU and drops.
    for idx in 0..TRAY_TAP_MAX_RECTS as u32 {
        upsert_rect_entry(
            &mut entries,
            TrayTapRectEntry {
                hwnd: 0x9000 + i64::from(idx),
                uid: idx + 1,
                has_guid: 0,
                guid: [0u8; 16],
                left: 200 + idx as i32,
                top: 4,
                right: 224 + idx as i32,
                bottom: 28,
            },
        );
    }
    assert_eq!(entries.len(), TRAY_TAP_MAX_RECTS);
    assert!(
        !entries.iter().any(|e| e.has_guid != 0 && e.guid == guid_a),
        "LRU guid_a must be evicted once capacity exceeds 32"
    );
}

#[test]
fn publish_tray_anchor_rect_roundtrips_rtpr_shm_and_skips_empty_or_unidentified() {
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::core::HSTRING;

    let _serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Empty rect and unidentified (hwnd=0, guid=None) are ignored cleanly.
    publish_tray_anchor_rect(0, 0, None, ScreenRectPx::new(10, 0, 34, 24));
    publish_tray_anchor_rect(0x1234, 7, None, ScreenRectPx::default());

    let guid_str = "80ad1ac6-360c-4a59-a644-b10371cb3cf7";
    let expected_rect = ScreenRectPx::new(1420, 1080, 1444, 1104);
    publish_tray_anchor_rect(0x000D_0C9E, 9, Some(guid_str), expected_rect);

    let pid = unsafe { GetCurrentProcessId() };
    let wide = HSTRING::from(tray_tap_rects_shm_name(pid));
    let raw_map = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, &wide) }
        .expect("RTPR shared memory must be created after non-empty publish");
    let map = OwnedHandle::from_raw(raw_map).expect("valid SHM handle");
    let view = unsafe {
        MapViewOfFile(
            map.0,
            FILE_MAP_READ,
            0,
            0,
            std::mem::size_of::<TrayTapRectTable>(),
        )
    };
    assert!(!view.Value.is_null());
    let table = unsafe { std::ptr::read_volatile(view.Value as *const TrayTapRectTable) };
    unsafe {
        let _ = UnmapViewOfFile(view);
    }

    assert_eq!(table.magic, TRAY_TAP_RECTS_MAGIC);
    assert_eq!(table.version, TRAY_TAP_SHM_VERSION);
    assert_eq!(table.seq % 2, 0);
    assert!(table.count >= 1);
    let active_len = (table.count as usize).min(table.entries.len());
    let head = table.entries[..active_len]
        .iter()
        .copied()
        .find(|e| e.hwnd == 0x000D_0C9E && e.uid == 9)
        .expect("published RTPR entry for (0x000D_0C9E, 9) must exist");
    assert_eq!(head.hwnd, 0x000D_0C9E);
    assert_eq!(head.uid, 9);
    assert_eq!(head.has_guid, 1);
    assert_eq!(head.left, expected_rect.left);
    assert_eq!(head.top, expected_rect.top);
    assert_eq!(head.right, expected_rect.right);
    assert_eq!(head.bottom, expected_rect.bottom);
}

#[test]
fn with_tap_rect_answers_suspended_hides_and_restores_rtpr_shm_including_on_panic() {
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::core::HSTRING;

    let _serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let guid_str = "7820ae81-23e3-4229-82c1-e41cb67d5b9c";
    let expected_rect = ScreenRectPx::new(1620, 6, 1644, 30);
    publish_tray_anchor_rect(0x000A_0010, 0x8001, Some(guid_str), expected_rect);

    let read_table = || -> TrayTapRectTable {
        let pid = unsafe { GetCurrentProcessId() };
        let wide = HSTRING::from(tray_tap_rects_shm_name(pid));
        let raw_map = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, &wide) }
            .expect("RTPR shared memory must exist");
        let map = OwnedHandle::from_raw(raw_map).expect("valid SHM handle");
        let view = unsafe {
            MapViewOfFile(
                map.0,
                FILE_MAP_READ,
                0,
                0,
                std::mem::size_of::<TrayTapRectTable>(),
            )
        };
        assert!(!view.Value.is_null());
        let table = unsafe { std::ptr::read_volatile(view.Value as *const TrayTapRectTable) };
        unsafe {
            let _ = UnmapViewOfFile(view);
        }
        table
    };

    let before = read_table();
    assert!(before.count >= 1);
    assert_eq!(before.seq % 2, 0);

    with_tap_rect_answers_suspended(|| {
        let inside = read_table();
        assert_eq!(inside.count, 0, "RTPR must report 0 entries while suspended");
        assert_eq!(inside.seq % 2, 0, "seqlock must remain even while suspended");
    });

    let after_normal = read_table();
    assert_eq!(after_normal.count, before.count);
    let normal_entry = after_normal.entries
        [..(after_normal.count as usize).min(after_normal.entries.len())]
        .iter()
        .copied()
        .find(|e| e.hwnd == 0x000A_0010 && e.uid == 0x8001)
        .expect("RTPR entry for (0x000A_0010, 0x8001) must be restored");
    assert_eq!(normal_entry.left, expected_rect.left);

    let panic_res = std::panic::catch_unwind(|| {
        with_tap_rect_answers_suspended(|| {
            let inside = read_table();
            assert_eq!(inside.count, 0);
            panic!("simulated probe panic");
        });
    });
    assert!(panic_res.is_err());

    let after_panic = read_table();
    assert_eq!(
        after_panic.count, before.count,
        "Drop guard must restore RTPR entries even after a panic"
    );
    let panic_entry = after_panic.entries
        [..(after_panic.count as usize).min(after_panic.entries.len())]
        .iter()
        .copied()
        .find(|e| e.hwnd == 0x000A_0010 && e.uid == 0x8001)
        .expect("Drop guard must restore exact (0x000A_0010, 0x8001) RTPR entry after panic");
    assert_eq!(panic_entry.left, expected_rect.left);
    assert_eq!(after_panic.seq % 2, 0);
}

#[test]
fn overlapped_io_guard_cancels_and_drains_pending_read_on_panic_unwind() {
    use windows::Win32::Foundation::{ERROR_IO_PENDING, GetLastError};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
        ReadFile,
    };
    use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows::core::HSTRING;

    let pipe_name = format!(
        r"\\.\pipe\rune-mac-shell-ov-guard-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let pipe = crate::tray::tap_client::test_create_tap_named_pipe(&pipe_name)
        .expect("create overlapped named pipe");
    let io_ev = crate::tray::tap_client::test_create_manual_reset_event(None).expect("io event");
    let stop_ev =
        crate::tray::tap_client::test_create_manual_reset_event(None).expect("stop event");
    let mut connect_ov = OVERLAPPED::default();
    let already =
        crate::tray::tap_client::test_start_overlapped_connect(pipe.0, io_ev.0, &mut connect_ov)
            .expect("start overlapped connect");

    let wide = HSTRING::from(&pipe_name);
    let client_raw = unsafe {
        CreateFileW(
            &wide,
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .expect("connect client to named pipe");
    let _client = OwnedHandle::from_raw(client_raw).expect("valid client handle");

    if !already {
        let out = crate::tray::tap_client::test_wait_for_overlapped_connect(
            pipe.0,
            io_ev.0,
            stop_ev.0,
            &connect_ov,
            Instant::now() + Duration::from_secs(2),
        );
        assert_eq!(
            out,
            crate::tray::tap_client::TestPipeWaitOutcome::Ready
        );
    }

    // Issue a real pending overlapped ReadFile into a stack buffer inside catch_unwind, then
    // panic before disarming OverlappedIoGuard: Drop MUST cancel and drain the kernel I/O before
    // the stack frame unwinds.
    let unwind_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut stack_buf = [0xA5u8; 64];
        let mut read_ov = OVERLAPPED {
            hEvent: io_ev.0,
            ..Default::default()
        };
        let _guard = crate::tray::tap_client::TestOverlappedIoGuard::arm(pipe.0, &read_ov);
        let mut got = 0u32;
        let read_res = unsafe {
            ReadFile(
                pipe.0,
                Some(&mut stack_buf[..]),
                Some(&mut got),
                Some(&mut read_ov),
            )
        };
        assert!(read_res.is_err());
        assert_eq!(unsafe { GetLastError() }, ERROR_IO_PENDING);
        panic!("simulated unwind with pending kernel ReadFile");
    }));
    assert!(unwind_res.is_err());

    // Verify no still-pending I/O remains on `pipe` by issuing and cleanly cancelling a fresh read.
    let mut probe_buf = [0u8; 16];
    let mut probe_ov = OVERLAPPED {
        hEvent: io_ev.0,
        ..Default::default()
    };
    {
        let _probe_guard = crate::tray::tap_client::TestOverlappedIoGuard::arm(pipe.0, &probe_ov);
        let mut got = 0u32;
        let _ = unsafe {
            ReadFile(
                pipe.0,
                Some(&mut probe_buf[..]),
                Some(&mut got),
                Some(&mut probe_ov),
            )
        };
    }
    let mut transferred = 0u32;
    let still_pending = unsafe { GetOverlappedResult(pipe.0, &probe_ov, &mut transferred, false) }
        .err()
        .is_some_and(|_| unsafe { GetLastError() } == ERROR_IO_PENDING);
    assert!(!still_pending, "OverlappedIoGuard::drop must drain pending kernel I/O");
}

#[test]
fn high_bit_32bit_hwnd_normalizes_identically_in_tap_event_and_nim_delete() {
    use crate::tray::tap_protocol::{
        TAP_NIF_ICON, TAP_NIF_MESSAGE, TAP_NIF_TIP, TAP_NIM_ADD, TAP_NIM_DELETE, TapNotifyIcon,
    };

    let mut state = make_hermetic_state();
    // 32-bit HWND with bit 31 set (`0x8001_2345`): `tray-tap-dll` sign-extends 4-byte wire handles
    // to `-0x7FFE_DCBB_i64`, while Win32 APIs / NIS / Toolbar zero-extend to `0x8001_2345_isize`.
    let sign_extended_wire_hwnd = (0x8001_2345_u32 as i32) as i64;
    assert!(sign_extended_wire_hwnd < 0);
    let expected_host_hwnd = 0x8001_2345_usize as isize;

    let add_ev = TapNotifyIcon {
        dw_message: TAP_NIM_ADD,
        uid: 42,
        owner_hwnd: sign_extended_wire_hwnd,
        u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
        u_callback_message: 0x8001,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 4,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "32-bit High-Bit App".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: Some(TapIconRgba {
            width: 2,
            height: 2,
            pixels: vec![255; 16],
        }),
    };
    assert!(
        state
            .apply_tap_event(&add_ev, r"C:\Apps\App32.exe".into())
            .0
            .is_some()
    );
    assert_eq!(state.tap_items.len(), 1);
    let stored = state.tap_items.values().next().expect("stored tap item");
    assert_eq!(stored.entry.hwnd, expected_host_hwnd);

    let del_ev = TapNotifyIcon {
        dw_message: TAP_NIM_DELETE,
        uid: 42,
        owner_hwnd: sign_extended_wire_hwnd,
        u_flags: 0,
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
    assert!(
        state
            .apply_tap_event(&del_ev, String::new())
            .0
            .is_some()
    );
    assert!(
        state.tap_items.is_empty(),
        "TAP_NIM_DELETE with negative sign-extended 32-bit HWND must match and remove the entry"
    );
}

#[test]
fn should_throttle_tray_hover_gates_within_35ms_and_allows_distinct_or_elapsed() {
    let mut slot = None;
    let t0 = Instant::now();
    assert!(!crate::tray::click::should_throttle_tray_hover(
        &mut slot, "tray:app_a", t0
    ));
    assert!(crate::tray::click::should_throttle_tray_hover(
        &mut slot,
        "tray:app_a",
        t0 + Duration::from_millis(10)
    ));
    assert!(!crate::tray::click::should_throttle_tray_hover(
        &mut slot,
        "tray:app_b",
        t0 + Duration::from_millis(12)
    ));
    assert!(!crate::tray::click::should_throttle_tray_hover(
        &mut slot,
        "tray:app_b",
        t0 + Duration::from_millis(50)
    ));
}

#[test]
fn tap_nim_add_ignores_u_timeout_or_version_and_defers_version_verification_to_setversion() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;
    use crate::tray::click::lookup_verified_tray_callback;
    use crate::tray::tap_protocol::{
        TAP_NIF_ICON, TAP_NIF_MESSAGE, TAP_NIF_TIP, TAP_NIM_ADD, TAP_NIM_MODIFY,
        TAP_NIM_SETVERSION, TapNotifyIcon,
    };
    use crate::tray::types::NOTIFYICON_VERSION_3;

    struct DummyHwnd(HWND);
    impl Drop for DummyHwnd {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let make_dummy = || {
        DummyHwnd(
            unsafe {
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
            .expect("create message-only test window"),
        )
    };
    let dummy_v4 = make_dummy();
    let dummy_v3 = make_dummy();

    let mut state = make_hermetic_state();
    let make_ev = |dw_message, owner_hwnd, uid, u_flags, u_timeout_or_version| TapNotifyIcon {
        dw_message,
        uid,
        owner_hwnd,
        u_flags,
        u_callback_message: 0x04C8,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "AMD Software".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: Some(TapIconRgba {
            width: 2,
            height: 2,
            pixels: vec![255; 16],
        }),
    };

    // 1. NIM_ADD with uVersion = 4 must leave version unverified (0, false).
    let hwnd_v4 = dummy_v4.0.0 as isize as i64;
    let list = state
        .apply_tap_event(
            &make_ev(
                TAP_NIM_ADD,
                hwnd_v4,
                77,
                TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
                NOTIFYICON_VERSION_4,
            ),
            r"C:\Program Files\AMD\CNext\CNext\RadeonSoftware.exe".into(),
        )
        .0
        .expect("TAP_NIM_ADD v4 must commit");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].version, 0);
    assert_eq!(lookup_verified_tray_callback(&list[0]), Some((0x04C8, 0, false)));

    // 2. NIM_ADD with uVersion = 3 must also leave version unverified (0, false).
    let hwnd_v3 = dummy_v3.0.0 as isize as i64;
    let list = state
        .apply_tap_event(
            &make_ev(
                TAP_NIM_ADD,
                hwnd_v3,
                78,
                TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
                NOTIFYICON_VERSION_3,
            ),
            r"C:\Apps\LegacyV3.exe".into(),
        )
        .0
        .expect("TAP_NIM_ADD v3 must commit");
    let v3_entry = list
        .iter()
        .find(|e| e.hwnd == hwnd_v3 as isize)
        .expect("v3 entry present");
    assert_eq!(v3_entry.version, 0);
    assert_eq!(lookup_verified_tray_callback(v3_entry), Some((0x04C8, 0, false)));

    // 3. Explicit NIM_SETVERSION verifies NOTIFYICON_VERSION_4.
    let list = state
        .apply_tap_event(
            &make_ev(TAP_NIM_SETVERSION, hwnd_v4, 77, 0, NOTIFYICON_VERSION_4),
            String::new(),
        )
        .0
        .expect("TAP_NIM_SETVERSION must commit");
    let v4_entry = list
        .iter()
        .find(|e| e.hwnd == hwnd_v4 as isize)
        .expect("v4 entry present");
    assert_eq!(v4_entry.version, NOTIFYICON_VERSION_4);
    assert_eq!(
        lookup_verified_tray_callback(v4_entry),
        Some((0x04C8, NOTIFYICON_VERSION_4, true))
    );

    // 4. Subsequent NIM_MODIFY with timeout=3000 must preserve verified NOTIFYICON_VERSION_4.
    let v4_id = v4_entry.id.clone();
    let mut mod_ev = make_ev(TAP_NIM_MODIFY, hwnd_v4, 77, TAP_NIF_MESSAGE, 3000);
    mod_ev.icon_rgba = None;
    let _ = state.apply_tap_event(&mod_ev, String::new());
    let v4_entry = &state
        .tap_items
        .get(&v4_id)
        .expect("v4 entry present after modify")
        .entry;
    assert_eq!(v4_entry.version, NOTIFYICON_VERSION_4);
    assert_eq!(
        lookup_verified_tray_callback(v4_entry),
        Some((0x04C8, NOTIFYICON_VERSION_4, true))
    );
}
