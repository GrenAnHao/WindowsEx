//! Stage 5 real event-driven Windows system status services (0 Hz idle polling).
//!
//! Subsystems covered (all WinRT async `.join()` calls execute strictly inside the OS MTA thread
//! pool via [`super::thread_pool::submit_mta`] / [`super::thread_pool::run_mta_blocking`], never on
//! the UI/STA thread):
//! - [`power`]: battery charge, charging state, AC/DC, Energy Saver status (`PowerManager`).
//! - [`network`]: connectivity level, Wi-Fi vs Ethernet, signal bars, SSID (`NetworkInformation`).
//! - [`radios`]: Wi-Fi and Bluetooth radio availability, `StateChanged`, async `set_radio_enabled`.
//! - [`media`]: GSMTC session tracking, album-art decoding, and async transport controls.

mod cover_palette;
mod media;
mod network;
mod power;
mod radios;

pub use cover_palette::{extract_soda_cover_palette, friendly_media_app_name};
pub use media::{
    MediaTransportAction, MediaWatcher, SMTC_POST_ACTION_RECALIBRATE_MS, skip_next, skip_previous,
    toggle_play_pause,
};
pub use network::{NetworkWatcher, read_network_status};
pub use power::{PowerWatcher, derive_power_state, read_power_status};
pub use radios::{
    RadioToggleCallback, RadioWatcher, SystemRadioKind, read_bluetooth_status_blocking,
    read_wifi_radio_enabled_on_mta, set_radio_enabled, set_radio_enabled_with_callback,
};
#[cfg(test)]
use radios::should_subscribe_radio_state_changed;

#[cfg(test)]
mod tests;
