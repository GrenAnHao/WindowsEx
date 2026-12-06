//! Unified Native Wifi (`wlanapi`) + WinRT `Radio` Wi-Fi service for `rune-mac-shell`.
//!
//! Responsibility split:
//! - [`client`]: cached `WlanOpenHandle(2)` session, RAII [`WlanMemGuard`], UTF-16 & adapter helpers.
//! - [`types`]: pure-Rust Wi-Fi DTOs, link-state classification, security/auth enums, PHY ranking.
//! - [`profile_xml`]: `WLANProfile` v1 & EAP-PEAP XML builders with immediate secret zeroization.
//! - [`scan`]: live summary, on-demand `WlanScan`, network enumeration, SSID deduplication/pinning.
//! - [`radio`]: two-step Wi-Fi radio toggle (WinRT `Radio` -> `WlanSetInterface` fallback).
//! - [`connect`]: connect, disconnect, forget profile, and 25s wrong-password auto-cleanup.
//! - [`acm_watcher`]: RAII `WlanRegisterNotification(WLAN_NOTIFICATION_SOURCE_ACM)` watcher.

mod acm_watcher;
mod client;
mod connect;
mod profile_xml;
mod radio;
mod scan;
mod types;

pub use acm_watcher::WifiAcmWatcher;
pub use client::{WlanClientHandle, WlanMemGuard};
pub use connect::{
    add_and_connect_enterprise_wifi, add_and_connect_personal_wifi, connect_saved_wifi_profile,
    disconnect_wifi, forget_wifi_profile, format_wlan_reason,
};
pub use profile_xml::{
    build_eap_peap_profile_xml, build_eap_peap_user_xml, build_eap_user_xml_wide_and_wipe_password,
    build_personal_profile_xml, build_personal_profile_xml_wide_and_wipe_key, zeroize_bytes,
    zeroize_utf16,
};
#[allow(unused_imports)]
pub use radio::WifiRadioReconciledCallback;
pub use radio::{set_wifi_radio_enabled_async, set_wifi_radio_enabled_on_mta};
pub use scan::{
    list_available_wifi_networks, list_available_wifi_networks_async,
    merge_and_sort_wifi_networks, query_has_internet_hint, read_wifi_summary,
    refresh_wifi_summary_async, trigger_wifi_scan_once_async,
};
pub use types::{
    NetworkLinkState, WIFI_CONNECT_TIMEOUT, WifiAcmEvent, WifiConnectionDetails,
    WifiEnterpriseAuth, WifiNetworkEntry, WifiSecurity, WifiSummarySnapshot,
    classify_network_link_state,
};

// Items shared with the test module (not part of the public API).
#[cfg(test)]
use client::utf16_slice_to_string;
#[cfg(test)]
use scan::try_acquire_wifi_refresh_guard;

#[cfg(test)]
mod tests;
