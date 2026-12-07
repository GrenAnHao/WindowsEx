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
    DEFAULT_DOCK_ICON_SIZE_DIP, DEFAULT_DOCK_MAGNIFY_PERCENT, MAX_DOCK_ICON_SIZE_DIP,
    MAX_DOCK_MAGNIFY_PERCENT, MIN_DOCK_ICON_SIZE_DIP, MIN_DOCK_MAGNIFY_PERCENT,
    SHELL_SETTINGS_SCHEMA_VERSION, ShellSettings, ShellSettingsStore, decode_settings_json,
    encode_settings_json,
};
