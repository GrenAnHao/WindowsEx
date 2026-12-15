//! Full 4-locale localization (`zh-CN` / `zh-TW` / `zh-HK` / `en-US`) for all `shell-ui`
//! surfaces and helper menu/clock/Spotlight strings for `shell-app`.

mod en_us;
mod format;
mod locale;
mod menus;
mod strings;
mod zh_cn;
mod zh_hk;
mod zh_tw;

pub use en_us::EN_US_STRINGS;
pub use locale::{UiLocale, format_localized_clock};
pub use menus::{
    QuickSettingsMenuState, build_apple_menu_items, build_apple_menu_items_with_search_hotkey,
    build_apps_launcher_dock_menu, build_dock_settings_menu, build_dock_settings_menu_full,
    build_downloads_stack_menu, build_settings_menu_items, build_trash_menu,
    build_widget_card_context_menu, build_widgets_menu_items, build_window_menu_items,
    build_workspace_menu_items,
};
pub use strings::I18nStrings;
pub use zh_cn::ZH_CN_STRINGS;
pub use zh_hk::ZH_HK_STRINGS;
pub use zh_tw::ZH_TW_STRINGS;

#[cfg(test)]
mod tests;
