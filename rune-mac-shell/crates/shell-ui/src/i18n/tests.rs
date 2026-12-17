use super::*;

#[test]
fn p1_bilingual_strings_and_menus_cover_recents_stacks_icons_and_sizing() {
    for locale in [UiLocale::ZhCn, UiLocale::ZhTw, UiLocale::ZhHk, UiLocale::EnUs] {
        let s = locale.strings();
        assert!(!s.dock_downloads_label.is_empty());
        assert!(!s.downloads_empty.is_empty());
        assert!(!s.downloads_unreachable.is_empty());
        assert!(!s.menu_open_in_explorer.is_empty());
        assert!(!s.menu_open_downloads.is_empty());
        assert!(!s.menu_show_downloads_stack.is_empty());
        assert!(!s.menu_show_recents.is_empty());
        assert!(!s.menu_remove_from_recents.is_empty());
        assert!(!s.menu_squircle_icon_tiles.is_empty());
        assert!(!s.menu_change_icon.is_empty());
        assert!(!s.menu_reset_icon.is_empty());
        assert!(!s.menu_dock_size_header.is_empty());
        assert!(!s.menu_dock_magnify_header.is_empty());

        let (title, dl_items) = build_downloads_stack_menu(locale);
        assert_eq!(title, s.dock_downloads_label);
        assert_eq!(dl_items[0].effective_id(false), Some("downloads:open"));
        assert_eq!(dl_items[2].effective_id(false), Some("downloads:remove"));

        let cfg_items = build_dock_settings_menu(locale, false, true, true, true, 44, 148);
        assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:show_recents")));
        assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:size:44")));
        assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:magnify:148")));
    }
    assert_ne!(
        ZH_CN_STRINGS.menu_open_in_explorer,
        EN_US_STRINGS.menu_open_in_explorer
    );
    assert_ne!(
        ZH_TW_STRINGS.menu_open_in_explorer,
        ZH_CN_STRINGS.menu_open_in_explorer
    );
    assert_ne!(
        ZH_TW_STRINGS.menu_open_in_explorer,
        EN_US_STRINGS.menu_open_in_explorer
    );
    assert_ne!(ZH_CN_STRINGS.menu_change_icon, EN_US_STRINGS.menu_change_icon);
    assert_ne!(ZH_TW_STRINGS.menu_change_icon, ZH_CN_STRINGS.menu_change_icon);
    assert_ne!(
        ZH_CN_STRINGS.menu_remove_from_recents,
        EN_US_STRINGS.menu_remove_from_recents
    );
    assert_ne!(ZH_HK_STRINGS.cc_network, ZH_TW_STRINGS.cc_network);
    assert_ne!(ZH_HK_STRINGS.trash_empty, ZH_TW_STRINGS.trash_empty);
    assert_eq!(ZH_HK_STRINGS.cc_wired_network, "有線網絡");
}

#[test]
fn p2_bilingual_strings_and_menus_cover_window_fan_apps_launcher_and_secondary_docks() {
    for locale in [UiLocale::ZhCn, UiLocale::ZhTw, UiLocale::ZhHk, UiLocale::EnUs] {
        let s = locale.strings();
        assert!(!s.window_fan_active.is_empty());
        assert!(!s.window_fan_minimized.is_empty());
        assert!(!s.window_fan_untitled.is_empty());
        assert!(!s.dock_apps_label.is_empty());
        assert!(!s.apps_launcher_title.is_empty());
        assert!(!s.apps_search_placeholder.is_empty());
        assert!(!s.apps_recent_header.is_empty());
        assert!(!s.apps_all_header.is_empty());
        assert!(!s.apps_pin_to_dock.is_empty());
        assert!(!s.apps_unpin_from_dock.is_empty());
        assert!(!s.apps_cat_all.is_empty());
        assert!(!s.apps_cat_productivity.is_empty());
        assert!(!s.apps_cat_utilities.is_empty());
        assert!(!s.apps_cat_developer.is_empty());
        assert!(!s.apps_cat_media.is_empty());
        assert!(!s.apps_cat_social.is_empty());
        assert!(!s.apps_cat_games.is_empty());
        assert!(!s.apps_cat_system.is_empty());
        assert!(!s.menu_show_apps_launcher.is_empty());
        assert!(!s.menu_secondary_docks.is_empty());
        assert!(!locale.format_window_count(1).is_empty());
        assert!(!locale.format_window_count(4).is_empty());

        let (apps_title, apps_menu) = build_apps_launcher_dock_menu(locale);
        assert_eq!(apps_title, s.dock_apps_label);
        assert_eq!(apps_menu[0].effective_id(false), Some("apps:open"));
        assert_eq!(apps_menu[2].effective_id(false), Some("apps:remove"));

        let full = build_dock_settings_menu_full(
            locale,
            false,
            true,
            true,
            true,
            true,
            true,
            44,
            148,
            crate::appearance::WindowAnimationStyle::Scale,
            crate::appearance::GlassEffectStyle::LightBlur,
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:show_apps_launcher"))
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:separate_spaces"))
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:sub:win_anim"))
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:sub:glass"))
        );
    }
    assert_eq!(UiLocale::ZhCn.format_window_count(3), "3 个窗口");
    assert_eq!(UiLocale::ZhTw.format_window_count(3), "3 個視窗");
    assert_eq!(UiLocale::EnUs.format_window_count(1), "1 Window");
    assert_eq!(UiLocale::EnUs.format_window_count(3), "3 Windows");
    assert_eq!(UiLocale::ZhTw.trash_label(true, 0), "垃圾桶（空）");
    assert_eq!(UiLocale::ZhTw.trash_label(false, 2), "垃圾桶（2 個項目）");
    assert_eq!(UiLocale::ZhHk.trash_label(true, 0), "廢紙簍（空）");
    assert_eq!(UiLocale::ZhHk.trash_label(false, 2), "廢紙簍（2 個項目）");
    assert_eq!(UiLocale::ZhTw.format_more_notifications(4), "+4 則通知");
    assert_eq!(UiLocale::ZhHk.format_more_notifications(4), "+4 個通知");
    assert_eq!(UiLocale::ZhHk.format_bt_connected_count(2), "已連接 2 部");
    assert_eq!(
        UiLocale::ZhHk.format_wired_connected_speed("2.5 Gbps"),
        "已連接 · 2.5 Gbps"
    );
    assert_eq!(
        format_localized_clock(UiLocale::ZhTw, 11, 26, 4, 10, 31),
        "11月26日 週四 10:31"
    );
    assert_eq!(
        format_localized_clock(UiLocale::ZhHk, 11, 26, 4, 10, 31),
        "11月26日 週四 10:31"
    );
    assert_eq!(UiLocale::from_code("zh-tw"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::from_code("zh-HK"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("zh-MO"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("zh-Hant-MO"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("香港繁體"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("zh-Hant"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::from_code("繁體中文"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::ZhCn.code(), "zh-CN");
    assert_eq!(UiLocale::ZhTw.code(), "zh-TW");
    assert_eq!(UiLocale::ZhHk.code(), "zh-HK");
    assert_eq!(UiLocale::EnUs.code(), "en-US");
}

#[test]
fn centralized_bcp47_negotiation_and_formatters() {
    assert_eq!(
        UiLocale::negotiate_bcp47_list(&["ja-JP", "zh-Hant-MO", "en-US"]),
        Some(UiLocale::ZhHk)
    );
    assert_eq!(
        UiLocale::negotiate_bcp47_list(&["fr-FR", "zh-Hant", "en-US"]),
        Some(UiLocale::ZhTw)
    );
    assert_eq!(
        UiLocale::negotiate_bcp47_list(&["fr-FR"]),
        None
    );

    for &loc in UiLocale::ALL {
        assert_eq!(UiLocale::from_u8(loc.to_u8()), loc);
        assert_eq!(UiLocale::from_code(loc.code()), Some(loc));
        assert!(!loc.native_name().is_empty());
        assert!(!loc.short_label().is_empty());
        assert!(!loc.strings().cc_wifi_password_too_short.is_empty());
        assert!(!loc.strings().menu_language.is_empty());
    }

    assert_eq!(UiLocale::ZhCn.format_relative_file_time(950, 1000), "刚刚");
    assert_eq!(UiLocale::ZhHk.format_relative_file_time(800, 1000), "3 分鐘前");
    assert_eq!(UiLocale::EnUs.format_relative_file_time(2_800, 10_000), "2h ago");
    assert_eq!(
        UiLocale::ZhTw.format_wifi_join_error("Home", "bad", true),
        "無法加入「Home」，密碼可能不正確"
    );
    assert_eq!(
        UiLocale::ZhHk.format_wifi_join_error("Home", "err", false),
        "無法連接到「Home」：err"
    );
    assert_eq!(
        UiLocale::ZhHk.format_menubar_network_tooltip(false, None, false, true, false, false, None),
        "網絡：未連接（無線已關閉）"
    );
    assert_eq!(UiLocale::ZhHk.format_duration(3_600), "1 小時");

    assert_eq!(UiLocale::ZhCn.strings().settings_window_title, "桌面设置");
    assert_eq!(UiLocale::ZhTw.strings().settings_window_title, "桌面設定");
    assert_eq!(UiLocale::ZhHk.strings().settings_window_title, "桌面設定");
    assert_eq!(
        UiLocale::EnUs.strings().settings_window_title,
        "Desktop Settings"
    );
    assert_eq!(
        UiLocale::ZhCn.strings().settings_menubar_tray_hover_bg,
        "悬停焦点显示"
    );

    for &loc in UiLocale::ALL {
        let s = loc.strings();
        assert!(!s.menubar_settings.is_empty());
        assert!(!s.menu_open_full_settings.is_empty());
        assert!(!s.menu_shell_settings.is_empty());
        assert!(!s.cc_open_settings.is_empty());
        assert!(!s.settings_window_title.is_empty());
        assert!(!s.settings_menubar_tray_hover_bg.is_empty());
        assert!(!s.menu_game_mode.is_empty());
        assert!(!s.settings_game_mode.is_empty());
        assert!(!s.settings_game_mode_hint.is_empty());
        assert!(!s.menu_export_issue_log.is_empty());
        assert!(!s.menu_copy_issue_summary.is_empty());
        assert!(!s.settings_sidebar_export_log.is_empty());
        assert!(!s.settings_copy_issue_summary.is_empty());
        assert!(!s.settings_copy_issue_summary_hint.is_empty());
        assert!(!s.settings_copy_issue_summary_btn.is_empty());
        assert!(!s.settings_diag_exported_status.is_empty());
        assert!(!s.settings_diag_copied_status.is_empty());
        assert!(!s.settings_diag_failed_status.is_empty());
        let apple = build_apple_menu_items_with_search_hotkey(loc, false, "Alt+Space");
        assert!(
            !apple
                .iter()
                .any(|it| it.effective_id(false) == Some("apple:shell_settings"))
        );
        let quick = build_settings_menu_items(
            loc,
            QuickSettingsMenuState {
                dock_auto_hide: true,
                dock_magnify_enabled: true,
                launchpad_fullscreen: true,
                menubar_frosted: true,
                stage_manager_enabled: false,
                desktop_icons_visible: true,
                game_mode: true,
                ..Default::default()
            },
        );
        assert!(
            quick
                .iter()
                .any(|it| it.effective_id(false) == Some("settings_menu:dock_autohide"))
        );
        assert!(quick.iter().any(|it| {
            matches!(
                it,
                crate::popover::PopoverMenuItem::Action { id, checked: true, .. }
                    if id == "settings_menu:game_mode"
            )
        }));
        assert!(
            quick
                .iter()
                .any(|it| it.effective_id(false) == Some("settings_menu:export_issue_log"))
        );
        assert!(
            quick
                .iter()
                .any(|it| it.effective_id(false) == Some("settings_menu:copy_issue_summary"))
        );
        assert!(
            quick
                .iter()
                .any(|it| it.effective_id(false) == Some("settings_menu:open_full"))
        );
        let dock_menu = build_dock_settings_menu_full(
            loc,
            false,
            false,
            true,
            true,
            true,
            true,
            48,
            100,
            crate::WindowAnimationStyle::Genie,
            crate::GlassEffectStyle::LiquidGlass,
        );
        assert!(
            dock_menu
                .iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:open_settings"))
        );
    }
}
