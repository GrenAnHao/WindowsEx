//! Persistent Dock Pin Storage (`PinStore` at `%APPDATA%\rune-mac-shell\dock_pins.json`)
//! and Live Windows Recycle Bin status, 256px icon extraction, open, and empty APIs.

mod icon_overrides;
mod json;
mod pins;
mod recents;
mod recycle_bin;
mod settings;
#[cfg(test)]
mod tests;

pub use icon_overrides::{
    IconOverrideStore, decode_icon_overrides_json, encode_icon_overrides_json,
};
pub(crate) use json::{atomic_write_json_file, json_escape_str};
pub use json::{atomic_write_bytes_file, atomic_write_text_file};
pub use pins::{PinStore, decode_pins_json, encode_pins_json};
pub use recents::{
    APPS_LAUNCHER_APP_ID, AppsRecentRecord, AppsRecentStore, MAX_APPS_LAUNCHER_RECENTS,
    MAX_RECENT_APPS, RECENT_STORE_SAVE_DEBOUNCE_MS, RecentAppRecord, RecentAppStore,
    decode_apps_recent_json, decode_recents_json, encode_apps_recent_json, encode_recents_json,
};
pub use recycle_bin::{
    AsyncRecycleBinWatcher, RecycleBinStatus, empty_recycle_bin, extract_recycle_bin_icon,
    initial_recycle_bin_status, open_recycle_bin, query_recycle_bin, query_recycle_bin_async,
    query_recycle_bin_channel,
};
pub use settings::{
    DEFAULT_DOCK_ICON_SIZE_DIP, DEFAULT_DOCK_MAGNIFY_PERCENT, DEFAULT_GAME_MODE,
    DEFAULT_GLASS_BLUR_STRENGTH, DEFAULT_GLASS_REFRACTION_STRENGTH, DEFAULT_LAUNCHPAD_COLUMNS,
    DEFAULT_LAUNCHPAD_FULLSCREEN, DEFAULT_LAUNCHPAD_ROWS, DEFAULT_MENUBAR_FROSTED_BAR,
    DEFAULT_MENUBAR_TRAY_HOVER_BG, DEFAULT_MENUBAR_TRAY_SPACING_DIP, DEFAULT_RESERVE_DOCK_WORKAREA,
    DEFAULT_RESERVE_MENUBAR_WORKAREA, GlassEffectStyle, MAX_DOCK_ICON_SIZE_DIP,
    MAX_DOCK_MAGNIFY_PERCENT, MAX_GLASS_BLUR_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH,
    MAX_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_ROWS, MAX_MENUBAR_TRAY_SPACING_DIP,
    MIN_DOCK_ICON_SIZE_DIP, MIN_DOCK_MAGNIFY_PERCENT, MIN_GLASS_BLUR_STRENGTH,
    MIN_GLASS_REFRACTION_STRENGTH, MIN_LAUNCHPAD_COLUMNS, MIN_LAUNCHPAD_ROWS,
    MIN_MENUBAR_TRAY_SPACING_DIP, SHELL_SETTINGS_SCHEMA_VERSION, ShellSettings, ShellSettingsStore,
    WindowAnimationStyle, decode_settings_json, encode_settings_json,
};
