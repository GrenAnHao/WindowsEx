use super::*;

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
