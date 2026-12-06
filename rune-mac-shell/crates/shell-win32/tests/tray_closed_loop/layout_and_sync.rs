use super::*;
use crate::common::*;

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
            r"c:\users\demo\appdata\local\jetbrains\toolbox\bin\jetbrains-toolbox.exe#0".into(),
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
            r"C:\Users\Demo\AppData\Local\JetBrains\Toolbox\bin\jetbrains-toolbox.exe",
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

