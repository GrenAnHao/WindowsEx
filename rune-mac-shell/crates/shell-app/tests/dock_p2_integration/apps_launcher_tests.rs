use crate::*;

#[test]
fn apps_launcher_virtual_pin_search_override_recents_and_live_pin_sync() {
    let pins = vec![make_pin("app.edge", "Edge"), make_pin("app.term", "Terminal")];
    let entries = vec![
        make_multi_window_entry("app.edge", "Edge", true, 1),
        make_multi_window_entry("app.term", "Terminal", true, 0),
    ];
    let fx = build_p2_runtime("apps_launcher", pins, entries);

    // 1. Virtual `rune:apps` seeding at index 0, preserving drag-reordered position, and toggling off.
    {
        let mut ps = fx.runtime.pin_store.lock().unwrap();
        assert!(sync_apps_launcher_pin(&mut ps, true, UiLocale::ZhCn));
        assert_eq!(ps.pins()[0].app_id, APPS_LAUNCHER_APP_ID);
        // Drag-reorder `rune:apps` to index 2 and re-sync -> index 2 must be preserved!
        assert!(ps.move_pin(0, 2).unwrap());
        assert!(!sync_apps_launcher_pin(&mut ps, true, UiLocale::ZhCn));
        assert_eq!(ps.pins()[2].app_id, APPS_LAUNCHER_APP_ID);
    }
    fx.runtime.sync_raw_apps_from_pins();
    fx.runtime.rebuild_and_push_dock_items();

    // Virtual `rune:apps` renders with built-in 3x3 icon and forces running/active/unread off.
    let built = fx.runtime.build_dock_items_for_entries(
        &fx.runtime.dock_entries.read().unwrap().clone(),
    );
    let apps_item = built
        .iter()
        .find(|i| is_virtual_apps_launcher_id(&i.app_id))
        .expect("rune:apps in Dock items");
    assert!(apps_item.has_icon);
    assert!(!apps_item.is_running);
    assert!(!apps_item.is_active);
    assert_eq!(apps_item.unread_count, 0);

    // Dragging out `rune:apps` unpins it AND disables `show_apps_launcher`.
    fx.runtime.unpin_dock_app_from_drag(APPS_LAUNCHER_APP_ID);
    assert!(!fx.runtime.show_apps_launcher_enabled());
    assert!(
        !fx.runtime
            .pin_store
            .lock()
            .unwrap()
            .is_pinned(APPS_LAUNCHER_APP_ID)
    );
    // Turning `show_apps_launcher` back ON restores it at index 0.
    fx.runtime.set_show_apps_launcher(true);
    assert!(fx.runtime.show_apps_launcher_enabled());
    assert_eq!(
        fx.runtime.pin_store.lock().unwrap().pins()[0].app_id,
        APPS_LAUNCHER_APP_ID
    );

    // 2. Search-overrides-category rule (`#40`): non-empty query overrides active category chip!
    let catalog = vec![
        SpotlightEntry {
            id: "dev.vscode".into(),
            title: "Visual Studio Code".into(),
            subtitle: "Developer".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Developer,
            launch_path: Some(PathBuf::from("C:\\Apps\\Code.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        SpotlightEntry {
            id: "social.wechat".into(),
            title: "微信".into(),
            subtitle: "Social".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Social,
            launch_path: Some(PathBuf::from("C:\\Apps\\WeChat.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        SpotlightEntry {
            id: "media.spotify".into(),
            title: "Spotify".into(),
            subtitle: "Media".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Media,
            launch_path: Some(PathBuf::from("C:\\Apps\\Spotify.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
    ];
    let dev_only = filter_apps_for_launcher(
        &fx.runtime,
        &catalog,
        "",
        AppsLauncherCategory::Developer,
        true,
    );
    assert_eq!(dev_only.len(), 1);
    assert_eq!(dev_only[0].id, "dev.vscode");

    // Non-empty Pinyin query "wx" while Developer chip is selected MUST still find "微信" (Social)!
    let cross_cat = filter_apps_for_launcher(
        &fx.runtime,
        &catalog,
        "wx",
        AppsLauncherCategory::Developer,
        true,
    );
    assert_eq!(
        cross_cat.len(),
        1,
        "non-empty search query must override active category chip across all installed apps"
    );
    assert_eq!(cross_cat[0].id, "social.wechat");

    // 3. `AppsRecentStore` MRU launch history caps at 6 and promotes duplicates to index 0.
    for i in 0..8 {
        fx.runtime.record_apps_launcher_launch(AppsRecentRecord {
            id: format!("app.{i}"),
            title: format!("App {i}"),
            launch_path: Some(PathBuf::from(format!("C:\\Apps\\app_{i}.exe"))),
            icon_path: None,
            aumid: None,
        });
    }
    let recents = fx.runtime.apps_recent_records();
    assert_eq!(recents.len(), 6);
    assert_eq!(recents[0].id, "app.7");
    fx.runtime.record_apps_launcher_launch(AppsRecentRecord {
        id: "app.3".into(),
        title: "App 3".into(),
        launch_path: Some(PathBuf::from("C:\\Apps\\app_3.exe")),
        icon_path: None,
        aumid: None,
    });
    assert_eq!(fx.runtime.apps_recent_records()[0].id, "app.3");

    // 4. Live Pin / Unpin from Apps Launcher updates `PinStore` and `pinned_app_id_set`, and
    //    `resolve_pinned_launcher_item_ids` preserves mixed-case IDs AND pre-existing Dock pins
    //    matched solely by `launch_path` when syncing `AppsLauncherState::set_pinned_app_ids`.
    assert!(fx.runtime.pin_app_from_apps_launcher(make_pin("Dev.VSCode", "VS Code")));
    assert!(fx.runtime.pinned_app_id_set().contains("dev.vscode"));

    let mixed_catalog = vec![
        // Pre-existing Dock pin `app.edge` has launch_path `C:\Apps\app.edge.exe`, while Start
        // Menu catalog uses a different mixed-case ID `StartMenu.MicrosoftEdge` with same path!
        SpotlightEntry {
            id: "StartMenu.MicrosoftEdge".into(),
            title: "Microsoft Edge".into(),
            subtitle: "Productivity".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Productivity,
            launch_path: Some(PathBuf::from("C:\\Apps\\app.edge.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        // Mixed-case catalog ID matching pinned `Dev.VSCode`
        SpotlightEntry {
            id: "Dev.VSCode".into(),
            title: "Visual Studio Code".into(),
            subtitle: "Developer".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Developer,
            launch_path: Some(PathBuf::from("C:\\Apps\\Dev.VSCode.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
        // Unpinned app
        SpotlightEntry {
            id: "Media.Spotify".into(),
            title: "Spotify".into(),
            subtitle: "Media".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Media,
            launch_path: Some(PathBuf::from("C:\\Apps\\Spotify.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        },
    ];
    let mixed_recents = vec![AppsRecentRecord {
        id: "Recent.EdgeTile".into(),
        title: "Edge".into(),
        launch_path: Some(PathBuf::from("C:\\Apps\\app.edge.exe")),
        icon_path: None,
        aumid: None,
    }];
    let normalized_pins = fx.runtime.pinned_app_id_set();
    let matched_ids =
        resolve_pinned_launcher_item_ids(&mixed_catalog, &mixed_recents, &normalized_pins);
    let mut ui_launcher = AppsLauncherState::new(AppsLauncherCallbacks::default());
    ui_launcher.set_all_apps(vec![
        AppsLauncherItem::new(
            "StartMenu.MicrosoftEdge",
            "Microsoft Edge",
            AppsLauncherCategory::Productivity,
        ),
        AppsLauncherItem::new("Dev.VSCode", "VS Code", AppsLauncherCategory::Developer),
        AppsLauncherItem::new("Media.Spotify", "Spotify", AppsLauncherCategory::Media),
    ]);
    ui_launcher.set_recent_apps(vec![AppsLauncherItem::new(
        "Recent.EdgeTile",
        "Edge",
        AppsLauncherCategory::Productivity,
    )]);
    ui_launcher.set_pinned_app_ids(&matched_ids);
    assert!(
        ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "StartMenu.MicrosoftEdge")
            .unwrap()
            .is_pinned,
        "pre-existing Dock pin matched by launch_path must keep is_pinned=true after live toggle"
    );
    assert!(
        ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "Dev.VSCode")
            .unwrap()
            .is_pinned,
        "mixed-case app ID must keep is_pinned=true after live toggle"
    );
    assert!(
        !ui_launcher
            .all_apps
            .iter()
            .find(|i| i.id == "Media.Spotify")
            .unwrap()
            .is_pinned
    );
    assert!(
        ui_launcher.recent_apps[0].is_pinned,
        "recent tile matched by launch_path must keep is_pinned=true"
    );

    assert!(fx.runtime.unpin_app_from_apps_launcher("Dev.VSCode", None));
    assert!(!fx.runtime.pinned_app_id_set().contains("dev.vscode"));

    // 5. Mixed-DPI Apps Launcher card placement (150% primary + negative-origin 100% secondary).
    let primary_mon = MonitorMetrics {
        origin_phys: (0, 0),
        size_phys: (2880, 1800),
        work_rect_px: (0, 0, 2880, 1800),
        dpi: 144,
        scale: 1.5,
        size_dip: (1920.0, 1200.0),
    };
    let card_primary = compute_apps_launcher_card_rect_px(primary_mon, 64.0);
    assert!(card_primary.left >= 0 && card_primary.right <= 2880);
    assert!(card_primary.top >= 0 && card_primary.bottom < 1800);
    assert_eq!(
        card_primary.width(),
        (APPS_LAUNCHER_WIDTH_DIP * 1.5).round() as i32
    );

    let sec_mon = MonitorMetrics {
        origin_phys: (-1920, 0),
        size_phys: (1920, 1080),
        work_rect_px: (-1920, 0, 0, 1080),
        dpi: 96,
        scale: 1.0,
        size_dip: (1920.0, 1080.0),
    };
    let card_sec = compute_apps_launcher_card_rect_px(sec_mon, 64.0);
    assert!(card_sec.left >= -1920 && card_sec.right <= 0);
    assert!(card_sec.top >= 0 && card_sec.bottom < 1080);
    assert_eq!(card_sec.width(), APPS_LAUNCHER_WIDTH_DIP.round() as i32);
}

