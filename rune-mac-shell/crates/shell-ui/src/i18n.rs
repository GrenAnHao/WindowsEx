//! Full bilingual localization (`zh-CN` <-> `en-US`) for all `shell-ui` surfaces and
//! helper menu/clock/Spotlight strings for `shell-app`.

mod en_us;
mod locale;
mod menus;
mod strings;
mod zh_cn;

pub use en_us::EN_US_STRINGS;
pub use locale::{UiLocale, format_localized_clock};
pub use menus::{
    build_apple_menu_items, build_apple_menu_items_with_search_hotkey,
    build_apps_launcher_dock_menu, build_dock_settings_menu, build_dock_settings_menu_full,
    build_downloads_stack_menu, build_trash_menu, build_window_menu_items,
    build_workspace_menu_items,
};
pub use strings::I18nStrings;
pub use zh_cn::ZH_CN_STRINGS;

#[cfg(test)]
mod tests;
