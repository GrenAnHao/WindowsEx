//! Declarative macOS-style Global Settings window (`740 × 520 DIP`) for `shell-ui`.

mod controls;
mod sections;
mod state;
mod view;

#[cfg(test)]
mod tests;

pub use state::{
    SettingsBoolCallback, SettingsGridCallback, SettingsTab, SettingsU32Callback,
    SettingsWindowCallbacks, SettingsWindowState,
};
pub use view::settings_window_view;
