//! [`OsServicesHub`] — unified lifecycle & non-blocking control facade.
//!
//! Central coordinator owning all event-driven OS service watchers (Audio + Output Devices,
//! Power, Network + Physical Ethernet + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media) plus
//! cached [`SystemStatusSnapshot`] state and non-blocking control APIs with post-write
//! reconciliation.

use std::sync::{Arc, Mutex, RwLock, mpsc};

use super::thread_pool::{MtaComGuard, submit_mta};
use super::types::{
    BluetoothStatusSnapshot, OsServiceEvent, PersonalizeSnapshot, SystemStatusSnapshot,
};
use super::{
    app_discovery, audio_endpoint, bluetooth, ethernet, hotspot, night_light, notifications,
    power_mode, registry, system_status, wifi,
};
use super::audio_endpoint::AudioEndpointWatcher;
use super::bluetooth::{BluetoothDevicesSnapshot, BluetoothNearbyScanner, BluetoothPairOutcome};
use super::ethernet::{EthernetToggleResult, EthernetWatcher};
use super::system_status::{MediaWatcher, NetworkWatcher, PowerWatcher, RadioWatcher};
use super::wifi::{WifiAcmEvent, WifiAcmWatcher, WifiSecurity};

/// Central coordinator owning all event-driven OS service watchers (Audio + Output Devices,
/// Power, Network + Physical Ethernet + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media) plus
/// cached [`SystemStatusSnapshot`] state and non-blocking control APIs with post-write reconciliation.
pub struct OsServicesHub {
    snapshot: Arc<RwLock<SystemStatusSnapshot>>,
    on_event: Arc<dyn Fn(OsServiceEvent) + Send + Sync>,
    _audio: AudioEndpointWatcher,
    _power: PowerWatcher,
    _network: NetworkWatcher,
    _ethernet: EthernetWatcher,
    _wifi_acm: WifiAcmWatcher,
    _radio: RadioWatcher,
    media: MediaWatcher,
    bt_nearby_scanner: Mutex<Option<BluetoothNearbyScanner>>,
}

type SnapshotArc = Arc<RwLock<SystemStatusSnapshot>>;
type EmitArc = Arc<dyn Fn(OsServiceEvent) + Send + Sync>;

/// CoreAudio endpoint volume + default render device + active output list watcher.
fn start_audio_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> AudioEndpointWatcher {
    let snap_vol = Arc::clone(snapshot);
    let emit_vol = Arc::clone(on_event);
    let snap_dev = Arc::clone(snapshot);
    let emit_dev = Arc::clone(on_event);
    AudioEndpointWatcher::start_with_devices(
        Arc::new(move |evt| {
            if let Ok(mut guard) = snap_vol.write() {
                guard.audio = evt;
            }
            (emit_vol)(OsServiceEvent::AudioChanged(evt));
        }),
        Some(Arc::new(move |devices| {
            if let Ok(mut guard) = snap_dev.write() {
                guard.audio_outputs = devices.clone();
            }
            (emit_dev)(OsServiceEvent::AudioOutputsChanged(devices));
        })),
    )
}

/// WinRT PowerManager watcher (also reconciles Energy Saver overlay scheme).
fn start_power_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> PowerWatcher {
    let snap = Arc::clone(snapshot);
    let emit = Arc::clone(on_event);
    PowerWatcher::start(Arc::new(move |pwr| {
        let saver = power_mode::read_energy_saver_enabled().or(Some(pwr.energy_saver));
        if let Ok(mut guard) = snap.write() {
            guard.power = pwr;
            guard.energy_saver = saver;
        }
        (emit)(OsServiceEvent::PowerChanged(pwr));
        (emit)(OsServiceEvent::EnergySaverChanged(saver));
    }))
}

/// WinRT NetworkInformation watcher (unified with Win11 24H2-safe `wifi::read_wifi_summary`).
fn start_network_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> NetworkWatcher {
    let snap = Arc::clone(snapshot);
    let emit = Arc::clone(on_event);
    NetworkWatcher::start(Arc::new(move |net| {
        if let Ok(mut guard) = snap.write() {
            guard.network = net.clone();
        }
        (emit)(OsServiceEvent::NetworkChanged(net));
    }))
}

/// Event-driven physical Ethernet watcher (`NotifyIpInterfaceChange`, 0 Hz idle).
fn start_ethernet_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> EthernetWatcher {
    let snap = Arc::clone(snapshot);
    let emit = Arc::clone(on_event);
    EthernetWatcher::start(Arc::new(move |eth| {
        if let Ok(mut guard) = snap.write() {
            guard.ethernet = eth.clone();
        }
        (emit)(OsServiceEvent::EthernetChanged(eth));
    }))
}

/// Native Wifi ACM notification watcher (connection complete / scan complete / wrong password
/// cleanup).
fn start_wifi_acm_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> WifiAcmWatcher {
    let snap = Arc::clone(snapshot);
    let emit = Arc::clone(on_event);
    WifiAcmWatcher::start(Arc::new(move |acm_evt| {
        let should_refresh_net = matches!(
            acm_evt,
            WifiAcmEvent::ConnectionSucceeded { .. }
                | WifiAcmEvent::ConnectionFailed { .. }
                | WifiAcmEvent::Disconnected
                | WifiAcmEvent::InterfaceChanged
        );
        let should_refresh_list = matches!(
            acm_evt,
            WifiAcmEvent::ScanComplete
                | WifiAcmEvent::ConnectionSucceeded { .. }
                | WifiAcmEvent::Disconnected
                | WifiAcmEvent::InterfaceChanged
        );
        (emit)(OsServiceEvent::WifiAcmNotification(acm_evt));
        if should_refresh_net {
            let net = system_status::read_network_status();
            if let Ok(mut guard) = snap.write() {
                guard.network = net.clone();
            }
            (emit)(OsServiceEvent::NetworkChanged(net));
        }
        if should_refresh_list {
            let list = wifi::list_available_wifi_networks();
            if let Ok(mut guard) = snap.write() {
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
        }
    }))
}

/// WinRT Wi-Fi Radio watcher + initial Bluetooth snapshot (Bluetooth avoids idle StateChanged
/// polling).
fn start_radio_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> RadioWatcher {
    let snap_bt = Arc::clone(snapshot);
    let emit_bt = Arc::clone(on_event);
    let snap_wifi = Arc::clone(snapshot);
    let emit_wifi = Arc::clone(on_event);
    RadioWatcher::start(
        Arc::new(move |bt| {
            if let Ok(mut guard) = snap_bt.write() {
                guard.bluetooth = bt.clone();
            }
            (emit_bt)(OsServiceEvent::BluetoothChanged(bt.clone()));
            if bt.available {
                let snap_dev = Arc::clone(&snap_bt);
                let emit_dev = Arc::clone(&emit_bt);
                let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
                    commit_bluetooth_devices_snapshot(&snap_dev, &*emit_dev, bt_full, false);
                });
            }
        }),
        Arc::new(move || {
            let net = system_status::read_network_status();
            if let Ok(mut guard) = snap_wifi.write() {
                guard.network = net.clone();
            }
            (emit_wifi)(OsServiceEvent::NetworkChanged(net));

            let snap_bt_refresh = Arc::clone(&snap_wifi);
            let emit_bt_refresh = Arc::clone(&emit_wifi);
            let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
                commit_bluetooth_devices_snapshot(
                    &snap_bt_refresh,
                    &*emit_bt_refresh,
                    bt_full,
                    true,
                );
            });
        }),
    )
}

/// WinRT GSMTC Media session watcher (with 300ms post-action recalibration).
fn start_media_watcher(snapshot: &SnapshotArc, on_event: &EmitArc) -> MediaWatcher {
    let snap = Arc::clone(snapshot);
    let emit = Arc::clone(on_event);
    MediaWatcher::start(Arc::new(move |media| {
        if let Ok(mut guard) = snap.write() {
            guard.media = media.clone();
        }
        (emit)(OsServiceEvent::MediaChanged(media));
    }))
}

impl OsServicesHub {
    /// Starts all event-driven OS watchers and pushes every [`OsServiceEvent`] to `on_event`.
    ///
    /// Returns immediately without blocking the UI thread: all COM/WinRT registrations execute on
    /// the OS MTA thread pool.
    pub fn start_with_callback(on_event: Arc<dyn Fn(OsServiceEvent) + Send + Sync>) -> Self {
        let initial_personalize = registry::read_personalize_snapshot();
        let initial_night_light = night_light::read_night_light_enabled();
        let initial_energy_saver = power_mode::read_energy_saver_enabled();
        let snapshot = Arc::new(RwLock::new(SystemStatusSnapshot {
            personalize: initial_personalize,
            night_light: initial_night_light,
            energy_saver: initial_energy_saver,
            ..SystemStatusSnapshot::default()
        }));

        // Emit immediate local-registry snapshots (zero WinRT blocking).
        (on_event)(OsServiceEvent::PersonalizeChanged(initial_personalize));
        (on_event)(OsServiceEvent::NightLightChanged(initial_night_light));
        (on_event)(OsServiceEvent::EnergySaverChanged(initial_energy_saver));

        let audio_watcher = start_audio_watcher(&snapshot, &on_event);
        let power_watcher = start_power_watcher(&snapshot, &on_event);
        let network_watcher = start_network_watcher(&snapshot, &on_event);
        let ethernet_watcher = start_ethernet_watcher(&snapshot, &on_event);
        let wifi_acm_watcher = start_wifi_acm_watcher(&snapshot, &on_event);
        let radio_watcher = start_radio_watcher(&snapshot, &on_event);
        let media_watcher = start_media_watcher(&snapshot, &on_event);

        Self {
            snapshot,
            on_event,
            _audio: audio_watcher,
            _power: power_watcher,
            _network: network_watcher,
            _ethernet: ethernet_watcher,
            _wifi_acm: wifi_acm_watcher,
            _radio: radio_watcher,
            media: media_watcher,
            bt_nearby_scanner: Mutex::new(None),
        }
    }

    /// Closure convenience wrapper around [`Self::start_with_callback`].
    pub fn start(on_event: impl Fn(OsServiceEvent) + Send + Sync + 'static) -> Self {
        Self::start_with_callback(Arc::new(on_event))
    }

    /// Starts all event-driven OS watchers backed by an unbounded lock-free `mpsc` event channel.
    pub fn start_channel() -> (Self, mpsc::Receiver<OsServiceEvent>) {
        let (tx, rx) = mpsc::channel::<OsServiceEvent>();
        let hub = Self::start_with_callback(Arc::new(move |evt| {
            let _ = tx.send(evt);
        }));
        (hub, rx)
    }

    /// Returns a cloned snapshot of the latest cached OS state without touching COM/WinRT.
    pub fn snapshot(&self) -> SystemStatusSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Asynchronously sets the master audio volume percentage (`0..=100`) on the MTA thread pool.
    pub fn set_volume_percent(&self, percent: u8) {
        self.set_volume_scalar(audio_endpoint::percent_to_scalar(percent));
    }

    /// Asynchronously sets the master audio volume scalar (`0.0..=1.0`) on the MTA thread pool
    /// (latest-value-wins coalesced, self-healing endpoint rebind, automatic unmute when positive).
    pub fn set_volume_scalar(&self, scalar: f32) {
        let clamped = if scalar.is_finite() {
            scalar.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let muted = (clamped > 0.0).then_some(false);
        audio_endpoint::request_master_volume_with_mute_async(clamped, muted);
    }

    /// Asynchronously sets the master audio volume scalar (`0.0..=1.0`) and optional mute state
    /// via the coalesced MTA audio writer.
    pub fn set_volume_with_mute(&self, scalar: f32, muted: Option<bool>) {
        audio_endpoint::request_master_volume_with_mute_async(scalar, muted);
    }

    /// Asynchronously sets the master audio mute state on the MTA thread pool.
    pub fn set_muted(&self, muted: bool) {
        audio_endpoint::request_mute_async(muted);
    }

    /// Triggers a single-flight asynchronous refresh of active CoreAudio playback endpoints.
    pub fn refresh_audio_outputs_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = audio_endpoint::enumerate_output_devices_async(move |devices| {
            if let Ok(mut guard) = snap.write() {
                guard.audio_outputs = devices.clone();
            }
            (emit)(OsServiceEvent::AudioOutputsChanged(devices));
        });
    }

    /// Switches the Windows default audio playback endpoint across all 3 roles (`eConsole`,
    /// `eMultimedia`, `eCommunications`) via `IPolicyConfig` on MTA and reconciles both device
    /// list and volume state.
    pub fn set_default_audio_output(&self, device_id: String) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        audio_endpoint::set_default_output_device_async(device_id, move |_ok, devices, vol| {
            if let Ok(mut guard) = snap.write() {
                guard.audio_outputs = devices.clone();
                if let Some(v) = vol {
                    guard.audio = v;
                }
            }
            (emit)(OsServiceEvent::AudioOutputsChanged(devices));
            if let Some(v) = vol {
                (emit)(OsServiceEvent::AudioChanged(v));
            }
        });
    }

    /// Asynchronously toggles the Wi-Fi radio using the two-step unlock (WinRT `Radio` ->
    /// `WlanSetInterface` fallback) on MTA, then reconciles the real network snapshot and list.
    pub fn set_wifi_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        wifi::set_wifi_radio_enabled_async(
            enabled,
            Some(Box::new(move |_res, _summary| {
                let net = system_status::read_network_status();
                let list = if net.wifi_radio_on {
                    wifi::list_available_wifi_networks()
                } else {
                    Vec::new()
                };
                if let Ok(mut guard) = snap.write() {
                    guard.network = net.clone();
                    guard.wifi_networks = list.clone();
                }
                (emit)(OsServiceEvent::NetworkChanged(net));
                (emit)(OsServiceEvent::WifiNetworksChanged(list));
            })),
        );
    }

    /// Triggers a single-flight asynchronous physical Ethernet snapshot refresh on MTA.
    pub fn refresh_ethernet_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = ethernet::refresh_ethernet_status_async(move |eth| {
            if let Ok(mut guard) = snap.write() {
                guard.ethernet = eth.clone();
            }
            (emit)(OsServiceEvent::EthernetChanged(eth));
        });
    }

    /// Attempts to toggle a physical Ethernet adapter via `SetIfEntry` on MTA, pushing the
    /// reconciled [`EthernetStatusSnapshot`] on success and forwarding [`EthernetToggleResult`]
    /// to `on_done` (so non-elevated permission errors smoothly expand the Wired floating sheet).
    pub fn set_ethernet_adapter_enabled_async(
        &self,
        interface_index: u32,
        enable: bool,
        on_done: impl FnOnce(EthernetToggleResult) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        ethernet::set_ethernet_adapter_enabled_async(interface_index, enable, move |res| {
            if let EthernetToggleResult::Success(ref eth) = res {
                if let Ok(mut guard) = snap.write() {
                    guard.ethernet = eth.clone();
                }
                (emit)(OsServiceEvent::EthernetChanged(eth.clone()));
            }
            on_done(res);
        });
    }

    /// Triggers ONE on-demand `WlanScan` + immediate cached network-list hydration when the Wi-Fi
    /// floating sheet opens (`WifiAcmEvent::ScanComplete` automatically emits the refreshed list).
    pub fn open_wifi_sheet_scan_async(&self) {
        let _ = wifi::trigger_wifi_scan_once_async();
        self.refresh_wifi_networks_async();
    }

    /// Triggers a single-flight asynchronous Wi-Fi available/known network list refresh on MTA.
    pub fn refresh_wifi_networks_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = wifi::list_available_wifi_networks_async(move |list| {
            if let Ok(mut guard) = snap.write() {
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
        });
    }

    /// Connects to a saved Wi-Fi profile asynchronously on MTA and reconciles status afterwards.
    pub fn connect_wifi_saved_async(
        &self,
        profile_name: String,
        adapter_guid: Option<u128>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let ok = wifi::connect_saved_wifi_profile(&profile_name, adapter_guid);
            let net = system_status::read_network_status();
            let list = wifi::list_available_wifi_networks();
            if let Ok(mut guard) = snap.write() {
                guard.network = net.clone();
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::NetworkChanged(net));
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
            if ok {
                on_done(Ok(()));
            } else {
                on_done(Err(format!("无法连接到“{profile_name}”")));
            }
        });
    }

    /// Adds a personal/open `WLANProfile` (immediately wiping `key_bytes` with `.fill(0)`),
    /// starts `WlanConnect` on MTA, and arms ACM wrong-password auto-deletion.
    pub fn connect_wifi_personal_async(
        &self,
        ssid: String,
        raw_ssid: Vec<u8>,
        security: WifiSecurity,
        mut key_bytes: Vec<u8>,
        adapter_guid: Option<u128>,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let timeout_emit = Arc::clone(&emit);
            let res = wifi::add_and_connect_personal_wifi(
                &ssid,
                &raw_ssid,
                security,
                &mut key_bytes,
                false,
                adapter_guid,
                Some(Arc::new(move |ev| {
                    (timeout_emit)(OsServiceEvent::WifiAcmNotification(ev));
                })),
            );
            wifi::zeroize_bytes(&mut key_bytes);
            on_done(res.map(|_| ()));
        });
    }

    /// Disconnects active Wi-Fi adapters asynchronously on MTA and reconciles status.
    pub fn disconnect_wifi_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let _ = wifi::disconnect_wifi();
            let net = system_status::read_network_status();
            let list = wifi::list_available_wifi_networks();
            if let Ok(mut guard) = snap.write() {
                guard.network = net.clone();
                guard.wifi_networks = list.clone();
            }
            (emit)(OsServiceEvent::NetworkChanged(net));
            (emit)(OsServiceEvent::WifiNetworksChanged(list));
        });
    }

    /// Asynchronously toggles the Bluetooth radio on MTA, then reconciles Bluetooth status +
    /// batch-enumerated paired devices (short-circuiting when turned off).
    pub fn set_bluetooth_enabled(&self, enabled: bool) {
        if !enabled {
            self.stop_bluetooth_nearby_scan();
        }
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::set_bluetooth_enabled_async(enabled, move |_res, bt_full| {
            commit_bluetooth_devices_snapshot(&snap, &*emit, bt_full, true);
        });
    }

    /// Triggers a single-flight asynchronous Bluetooth paired-device batch refresh on MTA.
    pub fn refresh_bluetooth_devices_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = bluetooth::refresh_bluetooth_snapshot_async(move |bt_full| {
            commit_bluetooth_devices_snapshot(&snap, &*emit, bt_full, true);
        });
    }

    /// Starts on-demand nearby unpaired Bluetooth device scanning (strictly while the Bluetooth
    /// floating sheet is open).
    pub fn start_bluetooth_nearby_scan(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let scanner = BluetoothNearbyScanner::start(Arc::new(move |nearby| {
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth_nearby = nearby.clone();
            }
            (emit)(OsServiceEvent::BluetoothNearbyChanged(nearby));
        }));
        let mut guard = self
            .bt_nearby_scanner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(scanner);
    }

    /// Stops any active nearby unpaired Bluetooth device scanner immediately (`0 Hz` idle).
    pub fn stop_bluetooth_nearby_scan(&self) {
        let prev = self
            .bt_nearby_scanner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(prev);
        if let Ok(mut guard) = self.snapshot.write() {
            guard.bluetooth_nearby.clear();
        }
    }

    /// Connects or disconnects a paired Bluetooth audio device via `KSPROPSETID_BtAudio` on MTA.
    pub fn toggle_bluetooth_audio_async(
        &self,
        device_id: String,
        container_id: Option<String>,
        connect: bool,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::toggle_bluetooth_audio_connection_async(
            device_id,
            container_id,
            connect,
            move |res, bt_full| {
                let bt_basic = BluetoothStatusSnapshot {
                    available: bt_full.available,
                    enabled: bt_full.enabled,
                    radio_name: bt_full.radio_name.clone(),
                };
                if let Ok(mut guard) = snap.write() {
                    guard.bluetooth = bt_basic.clone();
                    guard.bluetooth_devices = bt_full.clone();
                }
                (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
                (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
                on_done(res);
            },
        );
    }

    /// Initiates inline WinRT `PairAsync` pairing for a nearby unpaired Bluetooth device on MTA.
    pub fn pair_bluetooth_device_async(
        &self,
        device_id: String,
        on_pin_prompt: Option<Arc<dyn Fn(String) + Send + Sync>>,
        on_done: impl FnOnce(BluetoothPairOutcome) + Send + 'static,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::pair_bluetooth_device_async(device_id, on_pin_prompt, move |outcome, bt_full| {
            let bt_basic = BluetoothStatusSnapshot {
                available: bt_full.available,
                enabled: bt_full.enabled,
                radio_name: bt_full.radio_name.clone(),
            };
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth = bt_basic.clone();
                guard.bluetooth_devices = bt_full.clone();
            }
            (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
            (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
            on_done(outcome);
        });
    }

    /// Asynchronously toggles Airplane Mode (Off = all radios off; On->Off = restore only Wi-Fi
    /// & Bluetooth) on MTA and reconciles Bluetooth + Network snapshots.
    pub fn set_airplane_mode(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        bluetooth::set_airplane_mode_async(enabled, move |bt_full| {
            let bt_basic = BluetoothStatusSnapshot {
                available: bt_full.available,
                enabled: bt_full.enabled,
                radio_name: bt_full.radio_name.clone(),
            };
            let net = system_status::read_network_status();
            if let Ok(mut guard) = snap.write() {
                guard.bluetooth = bt_basic.clone();
                guard.bluetooth_devices = bt_full.clone();
                guard.network = net.clone();
            }
            (emit)(OsServiceEvent::BluetoothChanged(bt_basic));
            (emit)(OsServiceEvent::BluetoothDevicesChanged(bt_full));
            (emit)(OsServiceEvent::NetworkChanged(net));
        });
    }

    /// Asynchronously toggles Windows Night Light via CloudStore binary patch (falling back to
    /// `ms-settings:nightlight` if unrecognized) and reconciles the real registry state.
    pub fn set_night_light_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        night_light::set_night_light_enabled_async(enabled, move |reconciled| {
            if let Ok(mut guard) = snap.write() {
                guard.night_light = reconciled;
            }
            (emit)(OsServiceEvent::NightLightChanged(reconciled));
        });
    }

    /// Re-reads Windows Night Light & Energy Saver states on demand (e.g., when Control Center opens).
    pub fn refresh_night_light_and_power_mode_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        submit_mta(move || {
            let nl = night_light::read_night_light_enabled();
            let es = power_mode::read_energy_saver_enabled();
            if let Ok(mut guard) = snap.write() {
                guard.night_light = nl;
                guard.energy_saver = es;
            }
            (emit)(OsServiceEvent::NightLightChanged(nl));
            (emit)(OsServiceEvent::EnergySaverChanged(es));
        });
    }

    /// Asynchronously toggles Windows Energy Saver (`PowerSetActiveOverlayScheme`) on MTA and
    /// reconciles the live power mode afterwards.
    pub fn set_energy_saver_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        power_mode::set_energy_saver_enabled_async(enabled, move |reconciled| {
            if let Ok(mut guard) = snap.write() {
                guard.energy_saver = reconciled;
            }
            (emit)(OsServiceEvent::EnergySaverChanged(reconciled));
        });
    }

    /// Asynchronously toggles Mobile Hotspot on MTA and reconciles status afterwards.
    pub fn set_hotspot_enabled(&self, enabled: bool) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        hotspot::set_hotspot_enabled_async(enabled, move |_res, hs| {
            if let Ok(mut guard) = snap.write() {
                guard.hotspot = hs.clone();
            }
            (emit)(OsServiceEvent::HotspotChanged(hs));
        });
    }

    /// Triggers a single-flight asynchronous Notification Center refresh on MTA (`UserNotificationListener`
    /// with automatic unpackaged Action Center DB fallback).
    pub fn refresh_notifications_async(&self) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        let _ = notifications::refresh_system_notifications_async(move |notifs| {
            if let Ok(mut guard) = snap.write() {
                guard.notifications = notifs.clone();
            }
            (emit)(OsServiceEvent::NotificationsChanged(notifs));
        });
    }

    /// Dismisses a single notification by `id` asynchronously on MTA and reconciles the list.
    pub fn dismiss_notification_async(&self, id: u32) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::dismiss_system_notification_async(id, move |notifs| {
            if let Ok(mut guard) = snap.write() {
                guard.notifications = notifs.clone();
            }
            (emit)(OsServiceEvent::NotificationsChanged(notifs));
        });
    }

    /// Dismisses all notifications belonging to `group_key` asynchronously on MTA and reconciles.
    pub fn dismiss_notification_group_async(
        &self,
        group_key: String,
        ids: Vec<u32>,
        max_filetime: i64,
    ) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::dismiss_system_notification_group_async(
            group_key,
            ids,
            max_filetime,
            move |notifs| {
                if let Ok(mut guard) = snap.write() {
                    guard.notifications = notifs.clone();
                }
                (emit)(OsServiceEvent::NotificationsChanged(notifs));
            },
        );
    }

    /// Clears all currently visible notifications asynchronously on MTA (recording all known IDs
    /// and max FILETIME watermark in `NotificationDismissStore` to prevent any bounce-back).
    pub fn clear_all_notifications_async(&self, current_ids: Vec<u32>, max_filetime: i64) {
        let snap = Arc::clone(&self.snapshot);
        let emit = Arc::clone(&self.on_event);
        notifications::clear_all_system_notifications_async(
            current_ids,
            max_filetime,
            move |notifs| {
                if let Ok(mut guard) = snap.write() {
                    guard.notifications = notifs.clone();
                }
                (emit)(OsServiceEvent::NotificationsChanged(notifs));
            },
        );
    }

    /// Asynchronously toggles play/pause on the active GSMTC session (with 300ms recalibration).
    pub fn media_toggle_play_pause(&self) {
        self.media.toggle_play_pause();
    }

    /// Asynchronously skips to the next track on the active GSMTC session (with 300ms recalibration).
    pub fn media_skip_next(&self) {
        self.media.skip_next();
    }

    /// Asynchronously skips to the previous track on the active GSMTC session (with 300ms recalibration).
    pub fn media_skip_previous(&self) {
        self.media.skip_previous();
    }

    /// Re-reads `HKCU\...\Themes\Personalize` (e.g., on `WM_SETTINGCHANGE("ImmersiveColorSet")`),
    /// updates the cached snapshot, emits [`OsServiceEvent::PersonalizeChanged`], and returns the
    /// fresh [`PersonalizeSnapshot`].
    pub fn refresh_personalize(&self) -> PersonalizeSnapshot {
        let fresh = registry::read_personalize_snapshot();
        if let Ok(mut guard) = self.snapshot.write() {
            guard.personalize = fresh;
        }
        (self.on_event)(OsServiceEvent::PersonalizeChanged(fresh));
        fresh
    }

    /// Triggers an asynchronous UWP/MSIX catalog scan on the MTA thread pool, pushing
    /// [`OsServiceEvent::UwpAppsDiscovered`] when complete.
    pub fn refresh_uwp_apps_async(&self) {
        let emit = Arc::clone(&self.on_event);
        app_discovery::discover_uwp_apps_async(move |apps| {
            (emit)(OsServiceEvent::UwpAppsDiscovered(apps));
        });
    }

    /// Launches a packaged application asynchronously by AUMID via `IApplicationActivationManager`.
    pub fn activate_app_async(&self, aumid: String) {
        app_discovery::activate_application_async(aumid, None);
    }
}

/// Updates cached Bluetooth radio + device state in `snapshot` and emits `BluetoothChanged` and
/// `BluetoothDevicesChanged` consistently across initial hydration and on-demand refreshes.
fn commit_bluetooth_devices_snapshot(
    snapshot: &RwLock<SystemStatusSnapshot>,
    on_event: &dyn Fn(OsServiceEvent),
    bt_full: BluetoothDevicesSnapshot,
    clear_nearby_when_off: bool,
) {
    let bt_basic = BluetoothStatusSnapshot {
        available: bt_full.available,
        enabled: bt_full.enabled,
        radio_name: bt_full.radio_name.clone(),
    };
    if let Ok(mut guard) = snapshot.write() {
        guard.bluetooth = bt_basic.clone();
        guard.bluetooth_devices = bt_full.clone();
        if clear_nearby_when_off && !bt_full.enabled {
            guard.bluetooth_nearby.clear();
        }
    }
    on_event(OsServiceEvent::BluetoothChanged(bt_basic));
    on_event(OsServiceEvent::BluetoothDevicesChanged(bt_full));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn os_services_hub_channel_starts_emits_initial_events_and_drops_cleanly() {
        let (hub, rx) = OsServicesHub::start_channel();
        let initial_snap = hub.snapshot();
        let refreshed = hub.refresh_personalize();
        assert_eq!(refreshed, initial_snap.personalize);

        // Drain initial events emitted by Personalize + Power + Network + Radio + Media (+ Audio).
        let mut saw_personalize = false;
        let mut saw_power = false;
        let mut saw_network = false;
        let mut saw_bluetooth = false;
        let mut saw_media = false;

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline
            && !(saw_personalize && saw_power && saw_network && saw_bluetooth && saw_media)
        {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(OsServiceEvent::PersonalizeChanged(_)) => saw_personalize = true,
                Ok(OsServiceEvent::PowerChanged(_)) => saw_power = true,
                Ok(OsServiceEvent::NetworkChanged(_)) => saw_network = true,
                Ok(OsServiceEvent::BluetoothChanged(_)) => saw_bluetooth = true,
                Ok(OsServiceEvent::MediaChanged(_)) => saw_media = true,
                Ok(
                    OsServiceEvent::AudioChanged(_)
                    | OsServiceEvent::AudioOutputsChanged(_)
                    | OsServiceEvent::EthernetChanged(_)
                    | OsServiceEvent::WifiNetworksChanged(_)
                    | OsServiceEvent::WifiAcmNotification(_)
                    | OsServiceEvent::BluetoothDevicesChanged(_)
                    | OsServiceEvent::BluetoothNearbyChanged(_)
                    | OsServiceEvent::NightLightChanged(_)
                    | OsServiceEvent::EnergySaverChanged(_)
                    | OsServiceEvent::HotspotChanged(_)
                    | OsServiceEvent::NotificationsChanged(_)
                    | OsServiceEvent::UwpAppsDiscovered(_),
                ) => {}
                Err(_) => break,
            }
        }

        assert!(saw_personalize, "hub must emit initial PersonalizeChanged");
        assert!(saw_power, "hub must emit initial PowerChanged");
        assert!(saw_network, "hub must emit initial NetworkChanged");
        assert!(saw_bluetooth, "hub must emit initial BluetoothChanged");
        assert!(saw_media, "hub must emit initial MediaChanged");

        drop(hub);
    }
}
