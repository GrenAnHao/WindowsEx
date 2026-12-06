//! Event-driven WinRT `NetworkInformation` + Native Wifi unified network status service
//! (0 Hz idle polling, Win11 24H2 Location-Permission resilient).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};

use super::super::NetworkStatusSnapshot;
use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::{MtaComGuard, submit_mta};
use super::super::wifi::{self, NetworkLinkState};

/// IANA interface type for IEEE 802.11 Wireless LAN (`IF_TYPE_IEEE80211`).
const IANA_TYPE_WIFI: u32 = 71;
/// IANA interface type for Ethernet (`IF_TYPE_ETHERNET_CSMACD`).
const IANA_TYPE_ETHERNET: u32 = 6;

/// Reads the live internet/network connection snapshot combining the unified Win11 24H2-safe
/// Native Wifi (`wlanapi` + `GetNetworkConnectivityHint`) verdict with WinRT `NetworkInformation`
/// metadata.
///
/// Even when Windows 11 24H2+ Location Services are disabled (causing `current_connection` and
/// `WlanConnectionProfileDetails` to fail), a connected WLAN adapter stays classified as
/// `NetworkLinkState::Wifi(100)` (`is_wifi = true, signal_bars = Some(3)`) rather than `Offline`
/// or `Cable`.
pub fn read_network_status() -> NetworkStatusSnapshot {
    let _com = MtaComGuard::enter();
    let wifi_summary = wifi::read_wifi_summary();

    let winrt_profile = NetworkInformation::GetInternetConnectionProfile().ok();
    let winrt_iana = winrt_profile
        .as_ref()
        .and_then(|p| p.NetworkAdapter().ok())
        .and_then(|a| a.IanaInterfaceType().ok())
        .unwrap_or(0);
    let winrt_level = winrt_profile
        .as_ref()
        .and_then(|p| p.GetNetworkConnectivityLevel().ok())
        .unwrap_or(NetworkConnectivityLevel::None);
    let winrt_ssid = if winrt_iana == IANA_TYPE_WIFI {
        winrt_profile
            .as_ref()
            .and_then(|p| p.WlanConnectionProfileDetails().ok())
            .and_then(|wlan| wlan.GetConnectedSsid().ok())
            .map(|s| s.to_string().trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let profile_name = winrt_profile
        .as_ref()
        .and_then(|p| p.ProfileName().ok())
        .map(|s| s.to_string().trim().to_string())
        .filter(|s| !s.is_empty());

    let link_state = wifi_summary.link_state;
    let wifi_connected = link_state.is_wifi();
    let is_wifi = wifi_connected;
    let is_ethernet = matches!(link_state, NetworkLinkState::Cable)
        || (!is_wifi
            && winrt_iana == IANA_TYPE_ETHERNET
            && winrt_level != NetworkConnectivityLevel::None);
    let connected = match link_state {
        NetworkLinkState::Wifi(_) | NetworkLinkState::NoInternet(_) | NetworkLinkState::Cable => {
            true
        }
        NetworkLinkState::Offline => winrt_level != NetworkConnectivityLevel::None,
    };

    let signal_quality = match link_state {
        NetworkLinkState::Wifi(q) | NetworkLinkState::NoInternet(q) => Some(q),
        NetworkLinkState::Cable | NetworkLinkState::Offline => None,
    };
    let signal_bars = link_state.arcs_lit();
    let ssid = wifi_summary
        .current
        .as_ref()
        .map(|c| c.ssid.clone())
        .filter(|s| !s.is_empty())
        .or(winrt_ssid);

    NetworkStatusSnapshot {
        connected,
        wifi_connected,
        is_wifi,
        is_ethernet,
        has_wifi_adapter: wifi_summary.has_adapter,
        wifi_radio_on: wifi_summary.software_radio_on,
        signal_bars,
        signal_quality,
        link_state,
        ssid,
        profile_name,
    }
}

/// Event-driven watcher for `NetworkInformation::NetworkStatusChanged` (0 Hz idle polling).
pub struct NetworkWatcher {
    stopped: Arc<AtomicBool>,
    token: Arc<Mutex<Option<i64>>>,
}

impl NetworkWatcher {
    /// Subscribes to `NetworkStatusChanged` on the MTA pool and emits an initial snapshot.
    pub fn start(emit: Arc<dyn Fn(NetworkStatusSnapshot) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let token = Arc::new(Mutex::new(None));

        let stopped_c = Arc::clone(&stopped);
        let token_c = Arc::clone(&token);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let s = Arc::clone(&stopped_c);
            let e = Arc::clone(&emit);
            let handler = NetworkStatusChangedEventHandler::new(move |_sender| {
                if !s.load(Ordering::Acquire) && !is_process_shutting_down() {
                    let s2 = Arc::clone(&s);
                    let e2 = Arc::clone(&e);
                    submit_mta(move || {
                        if !s2.load(Ordering::Acquire) {
                            (e2)(read_network_status());
                        }
                    });
                }
                Ok(())
            });

            if let Ok(tok) = NetworkInformation::NetworkStatusChanged(&handler) {
                let abandoned = {
                    let mut guard = token_c.lock().unwrap_or_else(|e| e.into_inner());
                    if stopped_c.load(Ordering::Acquire) {
                        Some(tok)
                    } else {
                        *guard = Some(tok);
                        None
                    }
                };
                if let Some(stale) = abandoned {
                    if !is_process_shutting_down() {
                        let _ = NetworkInformation::RemoveNetworkStatusChanged(stale);
                    }
                    return;
                }
            }

            if !stopped_c.load(Ordering::Acquire) {
                (emit)(read_network_status());
            }
        });

        Self { stopped, token }
    }
}

impl Drop for NetworkWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let token = Arc::clone(&self.token);
        submit_mta(move || {
            let taken = token.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(tok) = taken
                && !is_process_shutting_down()
            {
                let _ = NetworkInformation::RemoveNetworkStatusChanged(tok);
            }
        });
    }
}
