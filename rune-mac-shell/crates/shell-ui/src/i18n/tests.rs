use super::*;

#[test]
fn p1_bilingual_strings_and_menus_cover_recents_stacks_icons_and_sizing() {
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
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
    assert_ne!(ZH_CN_STRINGS.menu_change_icon, EN_US_STRINGS.menu_change_icon);
    assert_ne!(
        ZH_CN_STRINGS.menu_remove_from_recents,
        EN_US_STRINGS.menu_remove_from_recents
    );
}

#[test]
fn p2_bilingual_strings_and_menus_cover_window_fan_apps_launcher_and_secondary_docks() {
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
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
            locale, false, true, true, true, true, true, 44, 148,
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:show_apps_launcher"))
        );
        assert!(
            full.iter()
                .any(|it| it.effective_id(false) == Some("dock_cfg:separate_spaces"))
        );
    }
    assert_eq!(UiLocale::ZhCn.format_window_count(3), "3 个窗口");
    assert_eq!(UiLocale::EnUs.format_window_count(1), "1 Window");
    assert_eq!(UiLocale::EnUs.format_window_count(3), "3 Windows");
}
