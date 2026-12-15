//! Global macOS-style System Settings window (`740 × 520 DIP`, focusable, release-on-close).

mod controller;
mod window;

pub use controller::{SettingsWindowController, build_settings_window_callbacks};
