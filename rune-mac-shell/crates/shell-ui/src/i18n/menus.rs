use shell_widget_ir::{WidgetAppearancePolicy, WidgetRenderMode, WidgetSize};

use crate::popover::PopoverMenuItem;

use super::UiLocale;
use super::strings::I18nStrings;
use crate::appearance::{GlassEffectStyle, WindowAnimationStyle};

/// Builds localized Apple/Shell dropdown menu items covering every Windows `Win+X` Quick Link
/// capability alongside Rune Shell controls, with `search_hotkey` displayed beside `Search…`.
pub fn build_apple_menu_items_with_search_hotkey(
    locale: UiLocale,
    dock_auto_hide: bool,
    search_hotkey: &str,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    let system_tools = vec![
        PopoverMenuItem::action("apple:installed_apps", s.menu_installed_apps),
        PopoverMenuItem::action("apple:power_options", s.menu_power_options),
        PopoverMenuItem::action("apple:system_about", s.menu_system_about),
        PopoverMenuItem::action("apple:network_connections", s.menu_network_connections)
            .alt("apple:network_adapters", s.menu_network_adapters),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:device_manager", s.menu_device_manager),
        PopoverMenuItem::action("apple:disk_management", s.menu_disk_management),
        PopoverMenuItem::action("apple:event_viewer", s.menu_event_viewer),
        PopoverMenuItem::action("apple:computer_management", s.menu_computer_management),
    ];
    let power_submenu = vec![
        PopoverMenuItem::action("apple:sleep", s.menu_sleep)
            .alt("apple:sleep_direct", s.menu_sleep_direct),
        PopoverMenuItem::action("apple:restart", s.menu_restart)
            .alt("apple:restart_direct", s.menu_restart),
        PopoverMenuItem::action("apple:shutdown", s.menu_shutdown)
            .alt("apple:shutdown_direct", s.menu_shutdown),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:sign_out", s.menu_sign_out)
            .alt("apple:sign_out_direct", s.menu_sign_out),
    ];
    let mut search_item = PopoverMenuItem::action("apple:search", s.menu_search)
        .alt("apple:win_search", s.menu_windows_search);
    if !search_hotkey.trim().is_empty() {
        search_item = search_item.shortcut(search_hotkey);
    }
    vec![
        PopoverMenuItem::action("apple:about", s.menu_about_pc)
            .alt("apple:system_info", s.menu_system_info),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:settings", s.menu_system_settings).shortcut("Win+I"),
        PopoverMenuItem::action("apple:taskmgr", s.menu_task_manager)
            .shortcut("Ctrl+Shift+Esc"),
        PopoverMenuItem::action("apple:explorer", s.menu_file_explorer).shortcut("Win+E"),
        PopoverMenuItem::action("apple:terminal", s.menu_terminal),
        PopoverMenuItem::action("apple:terminal_admin", s.menu_terminal_admin),
        PopoverMenuItem::submenu("apple:sub:system_tools", s.menu_system_tools, system_tools),
        PopoverMenuItem::Separator,
        search_item,
        PopoverMenuItem::action("apple:run", s.menu_run).shortcut("Win+R"),
        PopoverMenuItem::action("apple:desktop", s.menu_show_desktop).shortcut("Win+D"),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:lock", s.menu_lock_screen)
            .shortcut("Win+L")
            .alt("apple:lock_direct", s.menu_lock_screen_direct),
        PopoverMenuItem::submenu(
            "apple:sub:power",
            s.menu_power_or_sign_out,
            power_submenu,
        ),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:quit", s.menu_quit_shell)
            .shortcut("Ctrl+Alt+Shift+Q"),
    ]
}

/// Builds localized Apple/Shell dropdown menu items using `shell-app`'s canonical action IDs,
/// with embedded `Option/Alt` alternate labels (`System Information…`, direct Lock/Sleep) and
/// cascading `System Tools` / `Shut Down or Sign Out` Win+X submenus.
pub fn build_apple_menu_items(locale: UiLocale, dock_auto_hide: bool) -> Vec<PopoverMenuItem> {
    build_apple_menu_items_with_search_hotkey(locale, dock_auto_hide, "Alt+Space")
}

/// Builds localized `Window` dropdown menu items using `shell-app`'s canonical action IDs,
/// with embedded `Option/Alt` alternates (`Minimize All Windows`, `Close All Windows`).
pub fn build_window_menu_items(
    locale: UiLocale,
    has_target: bool,
    topmost: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("win:tile_left", s.menu_tile_left).enabled(has_target),
        PopoverMenuItem::action("win:tile_right", s.menu_tile_right).enabled(has_target),
        PopoverMenuItem::action("win:center_75", s.menu_center_75).enabled(has_target),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("win:maximize", s.menu_maximize).enabled(has_target),
        PopoverMenuItem::action("win:minimize", s.menu_minimize)
            .enabled(has_target)
            .alt("win:minimize_all", s.menu_minimize_all_windows),
        PopoverMenuItem::action("win:topmost", s.menu_always_on_top)
            .checked(topmost)
            .enabled(has_target),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("win:close", s.menu_close_window)
            .shortcut("Alt+F4")
            .enabled(has_target)
            .alt("win:close_all", s.menu_close_all_windows),
        PopoverMenuItem::action("win:force_quit", s.menu_force_quit_process)
            .destructive(true)
            .enabled(has_target),
    ]
}

/// Builds localized `Workspace` dropdown menu items using `shell-app`'s canonical action IDs.
pub fn build_workspace_menu_items(
    locale: UiLocale,
    hotkey_label: &str,
    dock_auto_hide: bool,
    desktop_icons_visible: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("ws:spotlight", s.menu_spotlight_search).shortcut(hotkey_label),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("ws:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("ws:desktop_icons", s.menu_show_desktop_icons)
            .checked(desktop_icons_visible),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("ws:taskmgr", s.menu_task_manager),
        PopoverMenuItem::action("ws:settings", s.menu_system_settings),
    ]
}

/// Builds localized Dock Trash / Recycle Bin context menu `(title, items)` using `shell-app`'s
/// canonical action IDs (`trash:open`, `trash:empty`).
pub fn build_trash_menu(
    locale: UiLocale,
    is_empty: bool,
    item_count: u64,
) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = locale.trash_label(is_empty, item_count);
    let items = vec![
        PopoverMenuItem::action("trash:open", s.menu_open_trash),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("trash:empty", s.menu_empty_trash)
            .destructive(true)
            .enabled(!is_empty && item_count > 0),
    ];
    (title, items)
}

/// Builds localized Dock Downloads Stack context menu `(title, items)` with canonical action IDs
/// (`downloads:open`, `downloads:remove`).
pub fn build_downloads_stack_menu(locale: UiLocale) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = s.dock_downloads_label.to_string();
    let items = vec![
        PopoverMenuItem::action("downloads:open", s.menu_open_downloads),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("downloads:remove", s.menu_remove_from_dock),
    ];
    (title, items)
}

/// Builds localized Dock blank-area preferences context menu covering Auto-Hide, Recent Apps,
/// Downloads Stack, Squircle Icon Tiles, and Icon Size / Magnification presets.
pub fn build_dock_settings_menu(
    locale: UiLocale,
    dock_auto_hide: bool,
    show_recents: bool,
    downloads_stack: bool,
    icon_tiles: bool,
    icon_size_dip: u32,
    magnify_percent: u32,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("dock_cfg:open_settings", s.menu_shell_settings),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("dock_cfg:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("dock_cfg:show_recents", s.menu_show_recents).checked(show_recents),
        PopoverMenuItem::action("dock_cfg:downloads_stack", s.menu_show_downloads_stack)
            .checked(downloads_stack),
        PopoverMenuItem::action("dock_cfg:icon_tiles", s.menu_squircle_icon_tiles)
            .checked(icon_tiles),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_size_header.to_string()),
        PopoverMenuItem::action("dock_cfg:size:36", s.menu_dock_size_small)
            .checked(icon_size_dip <= 38),
        PopoverMenuItem::action("dock_cfg:size:44", s.menu_dock_size_medium)
            .checked((39..=50).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:56", s.menu_dock_size_large)
            .checked((51..=62).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:68", s.menu_dock_size_xlarge)
            .checked(icon_size_dip >= 63),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_magnify_header.to_string()),
        PopoverMenuItem::action("dock_cfg:magnify:100", s.menu_dock_magnify_off)
            .checked(magnify_percent <= 105),
        PopoverMenuItem::action("dock_cfg:magnify:125", s.menu_dock_magnify_subtle)
            .checked((106..=136).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:148", s.menu_dock_magnify_default)
            .checked((137..=164).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:180", s.menu_dock_magnify_strong)
            .checked(magnify_percent >= 165),
    ]
}

/// Builds localized context menu `(title, items)` for the virtual `rune:apps` Dock icon
/// (`apps:open`, `apps:remove`).
pub fn build_apps_launcher_dock_menu(locale: UiLocale) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = s.dock_apps_label.to_string();
    let items = vec![
        PopoverMenuItem::action("apps:open", s.menu_open_apps_launcher),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apps:remove", s.menu_remove_from_dock),
    ];
    (title, items)
}

/// Builds localized Dock blank-area preferences context menu covering Auto-Hide, Recent Apps,
/// Downloads Stack, Apps Launcher icon, Multi-Monitor Secondary Docks, Squircle Icon Tiles, and
/// Icon Size / Magnification presets.
#[allow(clippy::too_many_arguments)]
pub fn build_dock_settings_menu_full(
    locale: UiLocale,
    dock_auto_hide: bool,
    show_recents: bool,
    downloads_stack: bool,
    show_apps_launcher: bool,
    secondary_docks: bool,
    icon_tiles: bool,
    icon_size_dip: u32,
    magnify_percent: u32,
    window_animation_style: WindowAnimationStyle,
    glass_effect_style: GlassEffectStyle,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("dock_cfg:open_settings", s.menu_shell_settings),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("dock_cfg:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("dock_cfg:show_recents", s.menu_show_recents).checked(show_recents),
        PopoverMenuItem::action("dock_cfg:downloads_stack", s.menu_show_downloads_stack)
            .checked(downloads_stack),
        PopoverMenuItem::action("dock_cfg:show_apps_launcher", s.menu_show_apps_launcher)
            .checked(show_apps_launcher),
        PopoverMenuItem::action("dock_cfg:separate_spaces", s.menu_secondary_docks)
            .checked(secondary_docks),
        PopoverMenuItem::action("dock_cfg:icon_tiles", s.menu_squircle_icon_tiles)
            .checked(icon_tiles),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_size_header.to_string()),
        PopoverMenuItem::action("dock_cfg:size:36", s.menu_dock_size_small)
            .checked(icon_size_dip <= 38),
        PopoverMenuItem::action("dock_cfg:size:44", s.menu_dock_size_medium)
            .checked((39..=50).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:56", s.menu_dock_size_large)
            .checked((51..=62).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:68", s.menu_dock_size_xlarge)
            .checked(icon_size_dip >= 63),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_magnify_header.to_string()),
        PopoverMenuItem::action("dock_cfg:magnify:100", s.menu_dock_magnify_off)
            .checked(magnify_percent <= 105),
        PopoverMenuItem::action("dock_cfg:magnify:125", s.menu_dock_magnify_subtle)
            .checked((106..=136).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:148", s.menu_dock_magnify_default)
            .checked((137..=164).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:180", s.menu_dock_magnify_strong)
            .checked(magnify_percent >= 165),
        PopoverMenuItem::Separator,
        build_window_anim_submenu(s, "dock_cfg:sub:win_anim", window_animation_style),
        build_glass_effect_submenu(s, "dock_cfg:sub:glass", glass_effect_style),
    ]
}

fn build_window_anim_submenu(
    s: &I18nStrings,
    submenu_id: &str,
    active: WindowAnimationStyle,
) -> PopoverMenuItem {
    PopoverMenuItem::submenu(
        submenu_id,
        s.cc_window_animation_heading,
        vec![
            PopoverMenuItem::action("dock_cfg:win_anim:genie", s.cc_anim_genie)
                .checked(active == WindowAnimationStyle::Genie),
            PopoverMenuItem::action("dock_cfg:win_anim:scale", s.cc_anim_scale)
                .checked(active == WindowAnimationStyle::Scale),
            PopoverMenuItem::action("dock_cfg:win_anim:fade", s.cc_anim_fade)
                .checked(active == WindowAnimationStyle::Fade),
            PopoverMenuItem::action("dock_cfg:win_anim:off", s.cc_anim_off)
                .checked(active == WindowAnimationStyle::Off),
        ],
    )
}

fn build_glass_effect_submenu(
    s: &I18nStrings,
    submenu_id: &str,
    active: GlassEffectStyle,
) -> PopoverMenuItem {
    PopoverMenuItem::submenu(
        submenu_id,
        s.cc_glass_effect_heading,
        vec![
            PopoverMenuItem::action("dock_cfg:glass:liquid_glass", s.cc_glass_liquid)
                .checked(active == GlassEffectStyle::LiquidGlass),
            PopoverMenuItem::action("dock_cfg:glass:light_blur", s.cc_glass_light_blur)
                .checked(active == GlassEffectStyle::LightBlur),
            PopoverMenuItem::action("dock_cfg:glass:translucent", s.cc_glass_translucent)
                .checked(active == GlassEffectStyle::Translucent),
            PopoverMenuItem::action("dock_cfg:glass:solid", s.cc_glass_solid)
                .checked(active == GlassEffectStyle::Solid),
        ],
    )
}

/// Snapshot of live shell preferences rendered inside the top MenuBar `"Settings"` menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuickSettingsMenuState {
    pub glass_style: GlassEffectStyle,
    pub window_anim_style: WindowAnimationStyle,
    pub reduce_motion: bool,
    pub dock_auto_hide: bool,
    pub dock_magnify_enabled: bool,
    pub launchpad_fullscreen: bool,
    pub menubar_frosted: bool,
    pub stage_manager_enabled: bool,
    pub desktop_icons_visible: bool,
    pub game_mode: bool,
}

/// Builds localized MenuBar `"Settings"` quick-settings items plus the full Settings launcher.
pub fn build_settings_menu_items(
    locale: UiLocale,
    state: QuickSettingsMenuState,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        build_glass_effect_submenu(s, "settings_menu:sub:glass", state.glass_style),
        build_window_anim_submenu(s, "settings_menu:sub:win_anim", state.window_anim_style),
        PopoverMenuItem::action("settings_menu:reduce_motion", s.settings_reduce_motion)
            .checked(state.reduce_motion),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("settings_menu:dock_autohide", s.menu_dock_autohide)
            .checked(state.dock_auto_hide),
        PopoverMenuItem::action("settings_menu:dock_magnify", s.menu_dock_magnify_toggle)
            .checked(state.dock_magnify_enabled),
        PopoverMenuItem::action("settings_menu:launchpad_fullscreen", s.menu_launchpad_fullscreen)
            .checked(state.launchpad_fullscreen),
        PopoverMenuItem::action("settings_menu:menubar_frosted", s.menu_menubar_frosted)
            .checked(state.menubar_frosted),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("settings_menu:stage_manager", s.cc_stage_manager)
            .checked(state.stage_manager_enabled),
        PopoverMenuItem::action("settings_menu:desktop_icons", s.menu_show_desktop_icons)
            .checked(state.desktop_icons_visible),
        PopoverMenuItem::action("settings_menu:game_mode", s.menu_game_mode)
            .checked(state.game_mode),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("settings_menu:export_issue_log", s.menu_export_issue_log),
        PopoverMenuItem::action("settings_menu:copy_issue_summary", s.menu_copy_issue_summary),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("settings_menu:open_full", s.menu_open_full_settings),
    ]
}

/// Builds localized MenuBar `"Widgets"` dropdown items covering Widget Gallery, appearance mode
/// presets, Show Desktop Widgets toggle, Dev Mode toggle (`Ctrl+Shift+D`), reload, and scripts folder.
pub fn build_widgets_menu_items(
    locale: UiLocale,
    policy: WidgetAppearancePolicy,
    show_desktop_widgets: bool,
    dev_mode: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("widgets:gallery", s.menu_widgets_add),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("widgets:toggle_desktop", s.menu_widgets_show_desktop)
            .checked(show_desktop_widgets),
        PopoverMenuItem::Header(s.menu_widgets_mode_header.to_string()),
        PopoverMenuItem::action("widgets:mode:auto", s.menu_widgets_mode_auto)
            .checked(policy == WidgetAppearancePolicy::Auto),
        PopoverMenuItem::action("widgets:mode:full", s.menu_widgets_mode_full)
            .checked(policy == WidgetAppearancePolicy::AlwaysFullColor),
        PopoverMenuItem::action("widgets:mode:vibrant", s.menu_widgets_mode_vibrant)
            .checked(policy == WidgetAppearancePolicy::AlwaysVibrant),
        PopoverMenuItem::action("widgets:mode:clear", s.menu_widgets_mode_clear)
            .checked(policy == WidgetAppearancePolicy::AlwaysClear),
        PopoverMenuItem::action("widgets:mode:tinted", s.menu_widgets_mode_tinted)
            .checked(policy == WidgetAppearancePolicy::AlwaysTinted),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("widgets:dev_mode", s.menu_widgets_dev_mode)
            .checked(dev_mode)
            .shortcut("Ctrl+Shift+D"),
        PopoverMenuItem::action("widgets:reload_all", s.menu_widgets_reload_all),
        PopoverMenuItem::action("widgets:open_folder", s.menu_widgets_open_folder),
    ]
}

/// Builds localized right-click context menu for one desktop widget card or Smart Stack.
pub fn build_widget_card_context_menu(
    locale: UiLocale,
    card_id: u64,
    size: WidgetSize,
    supported_sizes: &[WidgetSize],
    is_stack: bool,
    mode_override: Option<WidgetRenderMode>,
    dev_mode: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    let desktop_sizes = [
        (WidgetSize::Small, "small", s.menu_widgets_size_s),
        (WidgetSize::Medium, "medium", s.menu_widgets_size_m),
        (WidgetSize::Large, "large", s.menu_widgets_size_l),
        (WidgetSize::XLarge, "xlarge", s.menu_widgets_size_xl),
    ];
    let mut size_items: Vec<PopoverMenuItem> = desktop_sizes
        .iter()
        .filter(|(sz, _, _)| supported_sizes.contains(sz))
        .map(|(sz, id, lbl)| {
            PopoverMenuItem::action(format!("wcard:{card_id}:size:{id}"), *lbl)
                .checked(size == *sz)
        })
        .collect();
    if size_items.is_empty()
        && let Some((_, id, lbl)) = desktop_sizes.iter().find(|(sz, _, _)| *sz == size)
    {
        size_items.push(
            PopoverMenuItem::action(format!("wcard:{card_id}:size:{id}"), *lbl).checked(true),
        );
    }
    let mode_items = vec![
        PopoverMenuItem::action(
            format!("wcard:{card_id}:mode:auto"),
            s.menu_widgets_mode_follow_global,
        )
        .checked(mode_override.is_none()),
        PopoverMenuItem::action(format!("wcard:{card_id}:mode:full"), s.menu_widgets_mode_full)
            .checked(mode_override == Some(WidgetRenderMode::FullColor)),
        PopoverMenuItem::action(
            format!("wcard:{card_id}:mode:vibrant"),
            s.menu_widgets_mode_vibrant,
        )
        .checked(mode_override == Some(WidgetRenderMode::Vibrant)),
        PopoverMenuItem::action(format!("wcard:{card_id}:mode:clear"), s.menu_widgets_mode_clear)
            .checked(mode_override == Some(WidgetRenderMode::Clear)),
        PopoverMenuItem::action(format!("wcard:{card_id}:mode:tinted"), s.menu_widgets_mode_tinted)
            .checked(mode_override == Some(WidgetRenderMode::Tinted)),
    ];

    let mut items = Vec::new();
    items.push(PopoverMenuItem::action(
        format!("wcard:{card_id}:edit_settings"),
        s.menu_widgets_edit_settings,
    ));
    if is_stack || !size.is_accessory() {
        items.push(PopoverMenuItem::action(
            format!("wcard:{card_id}:edit_stack"),
            s.menu_widgets_edit_stack,
        ));
    }
    items.push(PopoverMenuItem::Separator);
    items.push(PopoverMenuItem::submenu(
        format!("wcard:{card_id}:sub_size"),
        s.menu_widgets_size_submenu,
        size_items,
    ));
    items.push(PopoverMenuItem::submenu(
        format!("wcard:{card_id}:sub_mode"),
        s.menu_widgets_mode_header,
        mode_items,
    ));
    if dev_mode {
        items.push(PopoverMenuItem::action(
            format!("wcard:{card_id}:inspect"),
            s.menu_widgets_inspect,
        ));
        items.push(PopoverMenuItem::action(
            format!("wcard:{card_id}:reload"),
            s.widget_dev_reload,
        ));
    }
    items.push(PopoverMenuItem::Separator);
    items.push(PopoverMenuItem::action("widgets:gallery", s.menu_widgets_add));
    items.push(PopoverMenuItem::Separator);
    items.push(
        PopoverMenuItem::action(format!("wcard:{card_id}:remove"), s.menu_widgets_remove)
            .destructive(true),
    );
    items
}
