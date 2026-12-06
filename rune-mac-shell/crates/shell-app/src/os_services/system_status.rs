//! Stage 5 real event-driven Windows system status services (0 Hz idle polling).
//!
//! Subsystems covered (all WinRT async `.join()` calls execute strictly inside the OS MTA thread
//! pool via [`super::thread_pool::submit_mta`] / [`super::thread_pool::run_mta_blocking`], never on
//! the UI/STA thread):
//! 1. **Power (`Windows::System::Power::PowerManager`)**: battery charge, charging state, AC/DC,
//!    and Energy Saver status with event subscriptions (`RemainingChargePercentChanged`,
//!    `BatteryStatusChanged`, `PowerSupplyStatusChanged`, `EnergySaverStatusChanged`).
//! 2. **Network (`Windows::Networking::Connectivity::NetworkInformation`)**: connectivity level,
//!    Wi-Fi vs Ethernet (`IanaInterfaceType` 71 / 6), signal bars, SSID, profile name, and
//!    `NetworkStatusChanged` events.
//! 3. **Radios (`Windows::Devices::Radios::Radio`)**: Wi-Fi and Bluetooth radio availability,
//!    on/off state, `StateChanged` subscriptions, and asynchronous `set_radio_enabled`.
//! 4. **Media (`Windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager`)**:
//!    `CurrentSessionChanged`, `PlaybackInfoChanged`, `MediaPropertiesChanged`, album-art
//!    thumbnail decoding, and asynchronous transport controls (`toggle_play_pause`, `skip_next`,
//!    `skip_previous`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::{EventHandler, TypedEventHandler};
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs,
};
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};
use windows::System::Power::{BatteryStatus, EnergySaverStatus, PowerManager, PowerSupplyStatus};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::IInspectable;

use super::app_discovery::decode_winrt_stream_to_rgba;
use super::raii_handles::is_process_shutting_down;
use super::thread_pool::{MtaComGuard, run_mta_blocking, submit_mta};
use super::wifi::{self, NetworkLinkState};
use super::{
    BluetoothStatusSnapshot, MediaPlaybackSnapshot, NetworkStatusSnapshot, PowerStatusSnapshot,
};

/// Delay (ms) before re-reading GSMTC `GetCurrentSession` after a transport button click so
/// asynchronous music apps finish reporting their new track title and playback status.
pub const SMTC_POST_ACTION_RECALIBRATE_MS: u64 = 300;

/// IANA interface type for IEEE 802.11 Wireless LAN (`IF_TYPE_IEEE80211`).
const IANA_TYPE_WIFI: u32 = 71;
/// IANA interface type for Ethernet (`IF_TYPE_ETHERNET_CSMACD`).
const IANA_TYPE_ETHERNET: u32 = 6;
/// Maximum edge dimension (in pixels) for decoded GSMTC album-art thumbnails.
const GSMTC_THUMBNAIL_MAX_DIM_PX: u32 = 128;

/// Pure-Rust radio selector hiding `windows::Devices::Radios::RadioKind` from upper layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemRadioKind {
    WiFi,
    Bluetooth,
}

impl SystemRadioKind {
    #[inline]
    fn to_winrt(self) -> RadioKind {
        match self {
            Self::WiFi => RadioKind::WiFi,
            Self::Bluetooth => RadioKind::Bluetooth,
        }
    }
}

/// Playback transport command dispatched asynchronously to the active GSMTC session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTransportAction {
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
}

// ---------------------------------------------------------------------------
// 1. Power (`Windows::System::Power::PowerManager`)
// ---------------------------------------------------------------------------

/// Reads the live power/battery snapshot from `Windows::System::Power::PowerManager`.
///
/// Desktop PCs without a battery (`BatteryStatus::NotPresent`) gracefully return
/// `has_battery: false, battery_percent: None, is_charging: false`.
/// `SYSTEM_POWER_STATUS.ACLineStatus`: `1` = on AC power, `0` = on battery, `255` = unknown.
const AC_LINE_ONLINE: u8 = 1;
/// `SYSTEM_POWER_STATUS.BatteryFlag` bit set while the battery is charging.
const BATTERY_FLAG_CHARGING: u8 = 8;

/// Pure derivation of the macOS-style battery power state.
///
/// WinRT `PowerManager::BatteryStatus()` reports `Idle` (not `Charging`) for a battery that is
/// parked at full charge (or at a charge limit) while the laptop is plugged in, and
/// `GetSystemPowerStatus().BatteryFlag` drops its charging bit at the same moment. Both sources
/// are therefore combined with the AC-line / power-supply facts: a battery that is plugged in is
/// "on power" even when no current flows, which is what the MenuBar glyph keys its green fill and
/// lightning bolt on.
#[inline]
pub const fn derive_power_state(
    battery_present: bool,
    winrt_charging: bool,
    ac_line_status: u8,
    battery_flag: u8,
    power_supply_present: bool,
) -> (bool, bool, bool) {
    let actively_charging =
        battery_present && (winrt_charging || (battery_flag & BATTERY_FLAG_CHARGING) != 0);
    let on_ac = ac_line_status == AC_LINE_ONLINE || power_supply_present;
    (actively_charging, on_ac, actively_charging || on_ac)
}

pub fn read_power_status() -> PowerStatusSnapshot {
    let _com = MtaComGuard::enter();
    let battery_status = PowerManager::BatteryStatus().unwrap_or(BatteryStatus::NotPresent);
    let has_battery = battery_status != BatteryStatus::NotPresent;
    let battery_percent = if has_battery {
        PowerManager::RemainingChargePercent()
            .ok()
            .map(|pct| pct.clamp(0, 100) as u8)
    } else {
        None
    };
    let mut sps = SYSTEM_POWER_STATUS::default();
    let sps_ok = unsafe { GetSystemPowerStatus(&mut sps) }.is_ok();
    let power_supply_present = PowerManager::PowerSupplyStatus()
        .map(|s| matches!(s, PowerSupplyStatus::Adequate | PowerSupplyStatus::Inadequate))
        .unwrap_or(false);
    let (is_charging, on_ac, plugged_or_charging) = derive_power_state(
        has_battery,
        battery_status == BatteryStatus::Charging,
        if sps_ok { sps.ACLineStatus } else { 255 },
        if sps_ok { sps.BatteryFlag } else { 0 },
        power_supply_present,
    );
    let on_ac_power = on_ac || !has_battery;
    let energy_saver = PowerManager::EnergySaverStatus()
        .map(|s| s == EnergySaverStatus::On)
        .unwrap_or(false);

    PowerStatusSnapshot {
        has_battery,
        battery_percent,
        is_charging,
        on_ac_power,
        power_plugged_or_charging: plugged_or_charging,
        energy_saver,
    }
}

#[derive(Default)]
struct PowerTokens {
    charge_pct: Option<i64>,
    battery_status: Option<i64>,
    supply_status: Option<i64>,
    energy_saver: Option<i64>,
}

/// Event-driven watcher for `Windows::System::Power::PowerManager` (0 Hz idle polling).
pub struct PowerWatcher {
    stopped: Arc<AtomicBool>,
    tokens: Arc<Mutex<PowerTokens>>,
}

impl PowerWatcher {
    /// Subscribes to all four `PowerManager` change events on the MTA thread pool and emits an
    /// immediate initial [`PowerStatusSnapshot`].
    pub fn start(emit: Arc<dyn Fn(PowerStatusSnapshot) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let tokens = Arc::new(Mutex::new(PowerTokens::default()));

        let stopped_c = Arc::clone(&stopped);
        let tokens_c = Arc::clone(&tokens);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }

            let make_handler = || {
                let s = Arc::clone(&stopped_c);
                let e = Arc::clone(&emit);
                EventHandler::<IInspectable>::new(move |_sender, _args| {
                    if !s.load(Ordering::Acquire) && !is_process_shutting_down() {
                        let emit_inner = Arc::clone(&e);
                        let stop_inner = Arc::clone(&s);
                        submit_mta(move || {
                            if !stop_inner.load(Ordering::Acquire) {
                                (emit_inner)(read_power_status());
                            }
                        });
                    }
                    Ok(())
                })
            };

            let t_pct = PowerManager::RemainingChargePercentChanged(&make_handler()).ok();
            let t_bat = PowerManager::BatteryStatusChanged(&make_handler()).ok();
            let t_sup = PowerManager::PowerSupplyStatusChanged(&make_handler()).ok();
            let t_sav = PowerManager::EnergySaverStatusChanged(&make_handler()).ok();

            let registered = PowerTokens {
                charge_pct: t_pct,
                battery_status: t_bat,
                supply_status: t_sup,
                energy_saver: t_sav,
            };

            let abandoned = {
                let mut guard = tokens_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    Some(registered)
                } else {
                    *guard = registered;
                    None
                }
            };
            if let Some(stale) = abandoned {
                unregister_power_tokens(stale);
                return;
            }

            if !stopped_c.load(Ordering::Acquire) {
                (emit)(read_power_status());
            }
        });

        Self { stopped, tokens }
    }
}

fn unregister_power_tokens(tokens: PowerTokens) {
    if is_process_shutting_down() {
        return;
    }
    if let Some(tok) = tokens.charge_pct {
        let _ = PowerManager::RemoveRemainingChargePercentChanged(tok);
    }
    if let Some(tok) = tokens.battery_status {
        let _ = PowerManager::RemoveBatteryStatusChanged(tok);
    }
    if let Some(tok) = tokens.supply_status {
        let _ = PowerManager::RemovePowerSupplyStatusChanged(tok);
    }
    if let Some(tok) = tokens.energy_saver {
        let _ = PowerManager::RemoveEnergySaverStatusChanged(tok);
    }
}

impl Drop for PowerWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let tokens = Arc::clone(&self.tokens);
        submit_mta(move || {
            let taken = {
                let mut guard = tokens.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            unregister_power_tokens(taken);
        });
    }
}

// ---------------------------------------------------------------------------
// 2. Network (`Windows::Networking::Connectivity::NetworkInformation`)
// ---------------------------------------------------------------------------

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
        || (!is_wifi && winrt_iana == IANA_TYPE_ETHERNET && winrt_level != NetworkConnectivityLevel::None);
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

// ---------------------------------------------------------------------------
// 3. Wi-Fi & Bluetooth Radios (`Windows::Devices::Radios::Radio`)
// ---------------------------------------------------------------------------

fn summarize_bluetooth_from_radios(radios: &[Radio]) -> BluetoothStatusSnapshot {
    let mut available = false;
    let mut enabled = false;
    let mut radio_name: Option<String> = None;

    for radio in radios {
        if radio.Kind().ok() != Some(RadioKind::Bluetooth) {
            continue;
        }
        available = true;
        if radio.State().ok() == Some(RadioState::On) {
            enabled = true;
        }
        if radio_name.is_none() {
            radio_name = radio
                .Name()
                .ok()
                .map(|s| s.to_string().trim().to_string())
                .filter(|s| !s.is_empty());
        }
    }

    BluetoothStatusSnapshot {
        available,
        enabled,
        radio_name,
    }
}

fn fetch_radios_on_mta() -> Vec<Radio> {
    let _com = MtaComGuard::enter();
    let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
    let Ok(op) = Radio::GetRadiosAsync() else {
        return Vec::new();
    };
    let Ok(view) = op.join() else {
        return Vec::new();
    };
    let count = view.Size().unwrap_or(0);
    let mut radios = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(radio) = view.GetAt(idx) {
            radios.push(radio);
        }
    }
    radios
}

/// Reads the live Bluetooth radio snapshot on a clean MTA thread-pool worker.
///
/// Returns `BluetoothStatusSnapshot { available: false, enabled: false, radio_name: None }` on
/// systems without Bluetooth hardware.
pub fn read_bluetooth_status_blocking() -> BluetoothStatusSnapshot {
    run_mta_blocking(|| {
        let radios = fetch_radios_on_mta();
        summarize_bluetooth_from_radios(&radios)
    })
    .unwrap_or_default()
}

/// Reads whether any Wi-Fi radio adapter is present (`Some(enabled)`) or absent (`None`) on MTA.
///
/// Intended strictly for MTA worker callbacks (e.g., `NetworkChanged` / `RadioWatcher`).
pub fn read_wifi_radio_enabled_on_mta() -> Option<bool> {
    let _com = MtaComGuard::enter();
    let radios = fetch_radios_on_mta();
    let mut found = false;
    let mut enabled = false;
    for radio in radios {
        if radio.Kind().ok() != Some(RadioKind::WiFi) {
            continue;
        }
        found = true;
        if radio.State().ok() == Some(RadioState::On) {
            enabled = true;
        }
    }
    found.then_some(enabled)
}

/// Toggles all radios matching `kind` (`WiFi` or `Bluetooth`) asynchronously on the OS MTA thread
/// pool via `Radio::RequestAccessAsync()?.join()?` + `Radio::SetStateAsync(...)?.join()?`.
pub fn set_radio_enabled(kind: SystemRadioKind, enabled: bool) {
    set_radio_enabled_with_callback(kind, enabled, None);
}

/// Optional completion callback for [`set_radio_enabled_with_callback`].
pub type RadioToggleCallback = Box<dyn FnOnce(Result<(), String>) + Send>;

/// Same as [`set_radio_enabled`], invoking an optional completion callback with the result.
pub fn set_radio_enabled_with_callback(
    kind: SystemRadioKind,
    enabled: bool,
    on_done: Option<RadioToggleCallback>,
) {
    submit_mta(move || {
        let result = set_radio_enabled_on_mta(kind, enabled);
        if let Some(cb) = on_done {
            cb(result);
        }
    });
}

fn set_radio_enabled_on_mta(kind: SystemRadioKind, enabled: bool) -> Result<(), String> {
    let _com = MtaComGuard::enter();
    // Unify Wi-Fi toggling onto the two-step unlock (WinRT Radio -> WlanSetInterface fallback).
    if kind == SystemRadioKind::WiFi {
        return wifi::set_wifi_radio_enabled_on_mta(enabled);
    }

    let access = Radio::RequestAccessAsync()
        .map_err(|e| format!("Radio::RequestAccessAsync failed: {e}"))?
        .join()
        .map_err(|e| format!("Radio::RequestAccessAsync join failed: {e}"))?;
    if access != RadioAccessStatus::Allowed {
        return Err(format!("Radio access denied: {access:?}"));
    }

    let target_kind = kind.to_winrt();
    let target_state = if enabled {
        RadioState::On
    } else {
        RadioState::Off
    };
    let radios = fetch_radios_on_mta();
    let mut matched = false;
    let mut last_err: Option<String> = None;

    for radio in radios {
        if radio.Kind().ok() != Some(target_kind) {
            continue;
        }
        matched = true;
        match radio.SetStateAsync(target_state) {
            Ok(op) => match op.join() {
                Ok(RadioAccessStatus::Allowed) => {}
                Ok(other) => {
                    last_err = Some(format!("Radio::SetStateAsync returned {other:?}"));
                }
                Err(e) => {
                    last_err = Some(format!("Radio::SetStateAsync join failed: {e}"));
                }
            },
            Err(e) => {
                last_err = Some(format!("Radio::SetStateAsync failed: {e}"));
            }
        }
    }

    if !matched {
        return Err(format!("No {kind:?} radio hardware found"));
    }
    if let Some(err) = last_err {
        Err(err)
    } else {
        Ok(())
    }
}

/// Returns whether [`RadioWatcher`] should maintain a permanent WinRT `Radio::StateChanged`
/// event subscription for `kind`.
///
/// Subscribing to `RadioKind::Bluetooth` `StateChanged` triggers continuous `BthRadioMedia.dll`
/// kernel `DeviceIoControl` polling (~3–5 KB/s `IO Other`) on the OS threadpool while idle,
/// whereas `RadioKind::WiFi` `StateChanged` produces `0 B/s` idle I/O. Bluetooth state is
/// refreshed on demand (when Control Center opens, toggles occur, or Wi-Fi/Airplane Mode changes).
#[inline]
pub(crate) const fn should_subscribe_radio_state_changed(kind: SystemRadioKind) -> bool {
    match kind {
        SystemRadioKind::WiFi => true,
        SystemRadioKind::Bluetooth => false,
    }
}

/// Event-driven watcher for WinRT `Radio::StateChanged` on zero-idle-I/O adapters (`WiFi`), plus
/// initial `BluetoothStatusSnapshot` discovery on startup.
pub struct RadioWatcher {
    stopped: Arc<AtomicBool>,
    subscriptions: Arc<Mutex<Vec<(Radio, i64)>>>,
}

impl RadioWatcher {
    /// Discovers Wi-Fi and Bluetooth radios on the MTA pool, emits the initial
    /// [`BluetoothStatusSnapshot`], and subscribes to `StateChanged` strictly for radios allowed by
    /// [`should_subscribe_radio_state_changed`] (`WiFi` only). When a Wi-Fi radio toggles, invokes
    /// `on_wifi_radio_changed` so network & on-demand Bluetooth/Airplane Mode status update.
    pub fn start(
        emit_bluetooth: Arc<dyn Fn(BluetoothStatusSnapshot) + Send + Sync>,
        on_wifi_radio_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let subscriptions: Arc<Mutex<Vec<(Radio, i64)>>> = Arc::new(Mutex::new(Vec::new()));

        let stopped_c = Arc::clone(&stopped);
        let subs_c = Arc::clone(&subscriptions);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let radios = fetch_radios_on_mta();
            let initial_bt = summarize_bluetooth_from_radios(&radios);

            let mut local_subs: Vec<(Radio, i64)> = Vec::new();
            for radio in radios {
                let Ok(kind) = radio.Kind() else {
                    continue;
                };
                let sys_kind = if kind == RadioKind::WiFi {
                    SystemRadioKind::WiFi
                } else if kind == RadioKind::Bluetooth {
                    SystemRadioKind::Bluetooth
                } else {
                    continue;
                };
                if !should_subscribe_radio_state_changed(sys_kind) {
                    continue;
                }
                let s = Arc::clone(&stopped_c);
                let wifi_cb = Arc::clone(&on_wifi_radio_changed);

                let handler = TypedEventHandler::<Radio, IInspectable>::new(move |_sender, _args| {
                    if s.load(Ordering::Acquire) || is_process_shutting_down() {
                        return Ok(());
                    }
                    let s2 = Arc::clone(&s);
                    let wifi2 = Arc::clone(&wifi_cb);
                    submit_mta(move || {
                        if !s2.load(Ordering::Acquire) {
                            (wifi2)();
                        }
                    });
                    Ok(())
                });

                if let Ok(tok) = radio.StateChanged(&handler) {
                    local_subs.push((radio, tok));
                }
            }

            let abandoned = {
                let mut guard = subs_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    Some(local_subs)
                } else {
                    *guard = local_subs;
                    None
                }
            };
            if let Some(stale) = abandoned {
                unregister_radio_subs(stale);
                return;
            }

            if !stopped_c.load(Ordering::Acquire) {
                (emit_bluetooth)(initial_bt);
            }
        });

        Self {
            stopped,
            subscriptions,
        }
    }
}

fn unregister_radio_subs(subs: Vec<(Radio, i64)>) {
    if is_process_shutting_down() {
        return;
    }
    for (radio, tok) in subs {
        let _ = radio.RemoveStateChanged(tok);
    }
}

impl Drop for RadioWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let subs = Arc::clone(&self.subscriptions);
        submit_mta(move || {
            let taken = {
                let mut guard = subs.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            unregister_radio_subs(taken);
        });
    }
}

// ---------------------------------------------------------------------------
// 4. Media Session (`GlobalSystemMediaTransportControlsSessionManager`)
// ---------------------------------------------------------------------------

fn read_session_snapshot_on_mta(
    session: &GlobalSystemMediaTransportControlsSession,
) -> MediaPlaybackSnapshot {
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let (is_playing, can_prev, can_next, can_toggle) = match session.GetPlaybackInfo() {
        Ok(info) => {
            let playing = info
                .PlaybackStatus()
                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);
            let (prev, next, toggle) = info
                .Controls()
                .map(|c| {
                    let can_prev = c.IsPreviousEnabled().unwrap_or(false);
                    let can_next = c.IsNextEnabled().unwrap_or(false);
                    let can_toggle = c.IsPlayPauseToggleEnabled().unwrap_or(false)
                        || c.IsPlayEnabled().unwrap_or(false)
                        || c.IsPauseEnabled().unwrap_or(false);
                    (can_prev, can_next, can_toggle)
                })
                .unwrap_or((false, false, false));
            (playing, prev, next, toggle)
        }
        Err(_) => (false, false, false, false),
    };

    let (title, artist, album, thumbnail_rgba) = match session.TryGetMediaPropertiesAsync() {
        Ok(op) => match op.join() {
            Ok(props) => {
                let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
                let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
                let album = props
                    .AlbumTitle()
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let thumb = props
                    .Thumbnail()
                    .ok()
                    .and_then(|tref| tref.OpenReadAsync().ok())
                    .and_then(|open_op| open_op.join().ok())
                    .and_then(|stream| {
                        let decoded =
                            decode_winrt_stream_to_rgba(&stream, Some(GSMTC_THUMBNAIL_MAX_DIM_PX));
                        let _ = stream.Close();
                        decoded.map(|ic| (ic.width, ic.height, ic.pixels))
                    });
                (title, artist, album, thumb)
            }
            Err(_) => (String::new(), String::new(), String::new(), None),
        },
        Err(_) => (String::new(), String::new(), String::new(), None),
    };

    MediaPlaybackSnapshot {
        active: true,
        is_playing,
        title,
        artist,
        album,
        app_id,
        can_prev,
        can_next,
        can_toggle,
        thumbnail_rgba,
    }
}

struct ActiveMediaSessionBinding {
    session: GlobalSystemMediaTransportControlsSession,
    playback_token: Option<i64>,
    properties_token: Option<i64>,
}

impl ActiveMediaSessionBinding {
    fn unregister(self) {
        if is_process_shutting_down() {
            return;
        }
        if let Some(tok) = self.playback_token {
            let _ = self.session.RemovePlaybackInfoChanged(tok);
        }
        if let Some(tok) = self.properties_token {
            let _ = self.session.RemoveMediaPropertiesChanged(tok);
        }
    }
}

#[derive(Default)]
struct MediaWatcherState {
    manager: Option<GlobalSystemMediaTransportControlsSessionManager>,
    manager_token: Option<i64>,
    current: Option<ActiveMediaSessionBinding>,
}

struct MediaWatcherInner {
    stopped: Arc<AtomicBool>,
    rebind_gen: AtomicU64,
    emit: Arc<dyn Fn(MediaPlaybackSnapshot) + Send + Sync>,
    state: Mutex<MediaWatcherState>,
}

impl MediaWatcherInner {
    fn init_on_mta(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let Some(manager) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()
            .and_then(|op| op.join().ok())
        else {
            if !self.stopped.load(Ordering::Acquire) {
                (self.emit)(MediaPlaybackSnapshot::default());
            }
            return;
        };

        let weak = Arc::downgrade(self);
        let handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSessionManager,
            CurrentSessionChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak.upgrade() {
                inner.schedule_rebind_current_session();
            }
            Ok(())
        });
        let manager_token = manager.CurrentSessionChanged(&handler).ok();

        let abandoned = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                Some((manager, manager_token))
            } else {
                guard.manager = Some(manager);
                guard.manager_token = manager_token;
                None
            }
        };
        if let Some((stale_mgr, stale_tok)) = abandoned {
            if let Some(tok) = stale_tok
                && !is_process_shutting_down()
            {
                let _ = stale_mgr.RemoveCurrentSessionChanged(tok);
            }
            return;
        }

        let generation = self.rebind_gen.load(Ordering::Acquire);
        self.rebind_current_session_on_mta(generation);
    }

    fn schedule_rebind_current_session(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let generation = self.rebind_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let inner = Arc::clone(self);
        submit_mta(move || {
            inner.rebind_current_session_on_mta(generation);
        });
    }

    fn schedule_snapshot_refresh(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let expected_gen = self.rebind_gen.load(Ordering::Acquire);
        let inner = Arc::clone(self);
        submit_mta(move || {
            if inner.stopped.load(Ordering::Acquire)
                || is_process_shutting_down()
                || inner.rebind_gen.load(Ordering::Acquire) != expected_gen
            {
                return;
            }
            let session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.current.as_ref().map(|c| c.session.clone())
            };
            let snap = match session {
                Some(s) => read_session_snapshot_on_mta(&s),
                None => MediaPlaybackSnapshot::default(),
            };
            if !inner.stopped.load(Ordering::Acquire) {
                (inner.emit)(snap);
            }
        });
    }

    fn rebind_current_session_on_mta(self: &Arc<Self>, expected_gen: u64) {
        if self.stopped.load(Ordering::Acquire)
            || is_process_shutting_down()
            || self.rebind_gen.load(Ordering::Acquire) != expected_gen
        {
            return;
        }

        let (manager, prev_session) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (guard.manager.clone(), guard.current.take())
        };
        if let Some(prev) = prev_session {
            prev.unregister();
        }
        let Some(manager) = manager else {
            return;
        };

        let Ok(session) = manager.GetCurrentSession() else {
            if !self.stopped.load(Ordering::Acquire) {
                (self.emit)(MediaPlaybackSnapshot::default());
            }
            return;
        };

        let weak_play = Arc::downgrade(self);
        let playback_handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            PlaybackInfoChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak_play.upgrade() {
                inner.schedule_snapshot_refresh();
            }
            Ok(())
        });

        let weak_props = Arc::downgrade(self);
        let props_handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            MediaPropertiesChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak_props.upgrade() {
                inner.schedule_snapshot_refresh();
            }
            Ok(())
        });

        let playback_token = session.PlaybackInfoChanged(&playback_handler).ok();
        let properties_token = session.MediaPropertiesChanged(&props_handler).ok();
        let snap = read_session_snapshot_on_mta(&session);

        let binding = ActiveMediaSessionBinding {
            session,
            playback_token,
            properties_token,
        };
        let abandoned = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire)
                || self.rebind_gen.load(Ordering::Acquire) != expected_gen
            {
                Some(binding)
            } else {
                guard.current = Some(binding);
                None
            }
        };
        if let Some(stale) = abandoned {
            stale.unregister();
            return;
        }

        if !self.stopped.load(Ordering::Acquire) {
            (self.emit)(snap);
        }
    }

    fn dispatch_transport(self: &Arc<Self>, action: MediaTransportAction) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let inner = Arc::clone(self);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .current
                    .as_ref()
                    .map(|c| c.session.clone())
                    .or_else(|| {
                        guard
                            .manager
                            .as_ref()
                            .and_then(|m| m.GetCurrentSession().ok())
                    })
            };
            let session = match session {
                Some(s) => Some(s),
                None => GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .ok()
                    .and_then(|op| op.join().ok())
                    .and_then(|mgr| mgr.GetCurrentSession().ok()),
            };
            if let Some(s) = session {
                let _ = execute_media_transport_on_session(&s, action);
            }

            // Delayed 300ms secondary readback: media apps report updated track title and
            // PlaybackStatus asynchronously after TryTogglePlayPause/TrySkip*, so re-reading
            // GetCurrentSession eliminates UI state desynchronization.
            std::thread::sleep(Duration::from_millis(SMTC_POST_ACTION_RECALIBRATE_MS));
            if inner.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let refreshed_session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .manager
                    .as_ref()
                    .and_then(|m| m.GetCurrentSession().ok())
                    .or_else(|| guard.current.as_ref().map(|c| c.session.clone()))
            }
            .or_else(|| {
                GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .ok()
                    .and_then(|op| op.join().ok())
                    .and_then(|mgr| mgr.GetCurrentSession().ok())
            });

            let snap = match refreshed_session {
                Some(s) => read_session_snapshot_on_mta(&s),
                None => MediaPlaybackSnapshot::default(),
            };
            if !inner.stopped.load(Ordering::Acquire) {
                (inner.emit)(snap);
            }
        });
    }

    fn teardown_on_mta(&self) {
        let (prev_session, manager, manager_token) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.current.take(),
                guard.manager.take(),
                guard.manager_token.take(),
            )
        };
        if let Some(prev) = prev_session {
            prev.unregister();
        }
        if let (Some(mgr), Some(tok)) = (manager, manager_token)
            && !is_process_shutting_down()
        {
            let _ = mgr.RemoveCurrentSessionChanged(tok);
        }
    }
}

fn execute_media_transport_on_session(
    session: &GlobalSystemMediaTransportControlsSession,
    action: MediaTransportAction,
) -> Result<bool, String> {
    let op = match action {
        MediaTransportAction::TogglePlayPause => session.TryTogglePlayPauseAsync(),
        MediaTransportAction::SkipNext => session.TrySkipNextAsync(),
        MediaTransportAction::SkipPrevious => session.TrySkipPreviousAsync(),
    }
    .map_err(|e| format!("GSMTC {action:?} failed: {e}"))?;
    op.join()
        .map_err(|e| format!("GSMTC {action:?} join failed: {e}"))
}

/// Event-driven WinRT GSMTC watcher + non-blocking playback transport controller.
pub struct MediaWatcher {
    inner: Arc<MediaWatcherInner>,
}

impl MediaWatcher {
    /// Connects to `GlobalSystemMediaTransportControlsSessionManager` on the MTA pool, subscribes
    /// to `CurrentSessionChanged` / `PlaybackInfoChanged` / `MediaPropertiesChanged`, and emits
    /// the initial [`MediaPlaybackSnapshot`].
    pub fn start(emit: Arc<dyn Fn(MediaPlaybackSnapshot) + Send + Sync>) -> Self {
        let inner = Arc::new(MediaWatcherInner {
            stopped: Arc::new(AtomicBool::new(false)),
            rebind_gen: AtomicU64::new(0),
            emit,
            state: Mutex::new(MediaWatcherState::default()),
        });
        let init_inner = Arc::clone(&inner);
        submit_mta(move || {
            init_inner.init_on_mta();
        });
        Self { inner }
    }

    /// Asynchronously toggles play/pause on the active GSMTC session.
    pub fn toggle_play_pause(&self) {
        self.inner
            .dispatch_transport(MediaTransportAction::TogglePlayPause);
    }

    /// Asynchronously skips to the next track on the active GSMTC session.
    pub fn skip_next(&self) {
        self.inner.dispatch_transport(MediaTransportAction::SkipNext);
    }

    /// Asynchronously skips to the previous track on the active GSMTC session.
    pub fn skip_previous(&self) {
        self.inner
            .dispatch_transport(MediaTransportAction::SkipPrevious);
    }
}

impl Drop for MediaWatcher {
    fn drop(&mut self) {
        self.inner.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        submit_mta(move || {
            inner.teardown_on_mta();
        });
    }
}

/// Standalone asynchronous helper toggling play/pause on the active GSMTC session.
pub fn toggle_play_pause() {
    dispatch_standalone_media_action(MediaTransportAction::TogglePlayPause);
}

/// Standalone asynchronous helper skipping to the next track on the active GSMTC session.
pub fn skip_next() {
    dispatch_standalone_media_action(MediaTransportAction::SkipNext);
}

/// Standalone asynchronous helper skipping to the previous track on the active GSMTC session.
pub fn skip_previous() {
    dispatch_standalone_media_action(MediaTransportAction::SkipPrevious);
}

fn dispatch_standalone_media_action(action: MediaTransportAction) {
    submit_mta(move || {
        if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            && let Ok(mgr) = op.join()
            && let Ok(session) = mgr.GetCurrentSession()
        {
            let _ = execute_media_transport_on_session(&session, action);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn power_and_network_snapshots_read_gracefully_without_panicking() {
        let power = read_power_status();
        if let Some(pct) = power.battery_percent {
            assert!(pct <= 100);
            assert!(power.has_battery);
        } else {
            assert!(!power.has_battery);
        }

        let net = read_network_status();
        if let Some(bars) = net.signal_bars {
            assert!(bars <= 5);
        }
        assert!(!(net.is_wifi && net.is_ethernet));
    }

    #[test]
    fn watchers_start_emit_initial_snapshots_and_drop_cleanly() {
        let (p_tx, p_rx) = mpsc::channel();
        let power_watcher = PowerWatcher::start(Arc::new(move |snap| {
            let _ = p_tx.send(snap);
        }));
        assert!(p_rx.recv_timeout(Duration::from_secs(3)).is_ok());

        let (n_tx, n_rx) = mpsc::channel();
        let net_watcher = NetworkWatcher::start(Arc::new(move |snap| {
            let _ = n_tx.send(snap);
        }));
        assert!(n_rx.recv_timeout(Duration::from_secs(3)).is_ok());

        let (b_tx, b_rx) = mpsc::channel();
        let radio_watcher = RadioWatcher::start(
            Arc::new(move |snap| {
                let _ = b_tx.send(snap);
            }),
            Arc::new(|| {}),
        );
        assert!(b_rx.recv_timeout(Duration::from_secs(5)).is_ok());

        let (m_tx, m_rx) = mpsc::channel();
        let media_watcher = MediaWatcher::start(Arc::new(move |snap| {
            let _ = m_tx.send(snap);
        }));
        assert!(m_rx.recv_timeout(Duration::from_secs(5)).is_ok());

        drop(media_watcher);
        drop(radio_watcher);
        drop(net_watcher);
        drop(power_watcher);
    }

    #[test]
    fn bluetooth_radio_skips_permanent_state_changed_subscription() {
        assert!(should_subscribe_radio_state_changed(SystemRadioKind::WiFi));
        assert!(!should_subscribe_radio_state_changed(
            SystemRadioKind::Bluetooth
        ));
    }
}

#[cfg(test)]
mod power_state_tests {
    use super::derive_power_state;

    /// Laptop plugged in and FULL: WinRT says `Idle`, `BatteryFlag == 0` — still "on power".
    #[test]
    fn full_battery_on_ac_idle_reports_plugged_or_charging() {
        let (actively, on_ac, plugged_or_charging) =
            derive_power_state(true, false, 1, 0, true);
        assert!(!actively, "no current flows into a full battery");
        assert!(on_ac);
        assert!(
            plugged_or_charging,
            "100% plugged in must keep the charging glyph (green fill + bolt)"
        );
    }

    /// Charge limit (e.g. 80 %) reached on AC: identical signals to the full case.
    #[test]
    fn charge_limit_reached_on_ac_reports_plugged_or_charging() {
        assert!(derive_power_state(true, false, 1, 0, true).2);
    }

    /// Actively charging: either source alone is enough.
    #[test]
    fn actively_charging_is_detected_from_either_source() {
        assert_eq!(derive_power_state(true, true, 1, 0, true), (true, true, true));
        assert_eq!(derive_power_state(true, false, 1, 8, true), (true, true, true));
        // `GetSystemPowerStatus` unknown (255) but WinRT says charging.
        assert_eq!(derive_power_state(true, true, 255, 0, false), (true, false, true));
    }

    /// On battery: nothing may claim charging.
    #[test]
    fn on_battery_never_reports_charging() {
        assert_eq!(derive_power_state(true, false, 0, 0, false), (false, false, false));
        // Stale AC bit from one source only is still resolved by the other.
        assert_eq!(derive_power_state(true, false, 1, 0, false), (false, true, true));
        assert_eq!(derive_power_state(true, false, 0, 0, true), (false, true, true));
    }

    /// No battery (desktop): never "charging", always on AC.
    #[test]
    fn desktop_without_battery_is_never_charging() {
        assert_eq!(derive_power_state(false, true, 1, 8, true), (false, true, true));
        assert_eq!(derive_power_state(false, false, 255, 0, false), (false, false, false));
    }
}
