//! Hardened WinRT Bluetooth enumeration, Airplane Mode boundary control, and custom pairing.
//!
//! # Guarantees
//! - Every worker starts with explicit idempotent `MtaComGuard::enter()` (`COINIT_MULTITHREADED`).
//! - Single-flight `BT_REFRESH_BUSY: AtomicBool` prevents enumeration storms.
//! - Short-circuits immediately (`paired = []`) whenever `bt_enabled != true`.
//! - Zero N+1 stalls: uses `DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties`
//!   requesting `"System.Devices.Aep.IsConnected"` and `"System.Devices.Aep.ContainerId"` in a
//!   single batch call and merges dual-mode (Classic + BLE) devices by `ContainerId` without
//!   ever calling `BluetoothDevice::FromIdAsync` inside the listing loop.
//! - Airplane Mode boundary: turning Airplane Mode ON disables all radios; turning it OFF
//!   restores **only** `RadioKind::WiFi` and `RadioKind::Bluetooth`, leaving WWAN/GPS untouched.
//! - Custom pairing handles `ConfirmOnly | DisplayPin | ConfirmPinMatch` inline and gracefully
//!   falls back to `ms-settings:bluetooth` when PIN keyboard input is required.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DevicePairingKinds,
    DevicePairingRequestedEventArgs, DevicePairingResultStatus, DeviceUnpairingResultStatus,
    DeviceWatcher, DeviceWatcherStatus,
};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Ref};
use windows_collections::IIterable;

use super::raii_handles::{OwnedKernelHandle, is_process_shutting_down};
use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

/// Single-flight guard preventing overlapping Bluetooth device enumerations.
static BT_REFRESH_BUSY: AtomicBool = AtomicBool::new(false);

const PROP_AEP_IS_CONNECTED: &str = "System.Devices.Aep.IsConnected";
const PROP_AEP_CONTAINER_ID: &str = "System.Devices.Aep.ContainerId";
const PROP_AEP_CATEGORY: &str = "System.Devices.Aep.Category";
const PROP_DEVICE_CONTAINER_ID: &str = "System.Devices.ContainerId";
/// `DEVPKEY_Bluetooth_Battery` (`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`, `0..=100`%).
const PROP_BT_BATTERY_PERCENT: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

/// `KSPROPSETID_BtAudio` (`{7FA06C40-B8F6-4C7E-8556-E8C33A12E54D}`) for one-shot Bluetooth audio
/// headset reconnect/disconnect via `IOCTL_KS_PROPERTY`.
const KSPROPSETID_BT_AUDIO: GUID = GUID::from_u128(0x7fa0_6c40_b8f6_4c7e_8556_e8c3_3a12_e54d);
/// `KSPROPERTY_ONESHOT_RECONNECT = 0`.
const KSPROPERTY_ONESHOT_RECONNECT: u32 = 0;
/// `KSPROPERTY_ONESHOT_DISCONNECT = 1`.
const KSPROPERTY_ONESHOT_DISCONNECT: u32 = 1;
/// `KSPROPERTY_TYPE_GET = 0x0000_0001`.
const KSPROPERTY_TYPE_GET: u32 = 1;
/// `IOCTL_KS_PROPERTY = CTL_CODE(FILE_DEVICE_KS(0x2F), 0x0, METHOD_NEITHER(3), FILE_ANY_ACCESS(0))`.
const IOCTL_KS_PROPERTY: u32 = 0x002F_0003;
/// `KSCATEGORY_AUDIO` device interface class GUID.
const KSCATEGORY_AUDIO_AQS_GUID: &str = "{6994AD04-93EF-11D0-A3CC-00A0C9223196}";

#[repr(C)]
#[derive(Clone, Copy)]
struct KsProperty {
    set: GUID,
    id: u32,
    flags: u32,
}

/// Pure-Rust Bluetooth device entry merged across Classic + BLE dual-mode endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDeviceEntry {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub container_id: Option<String>,
    pub category: Option<String>,
    pub battery_percent: Option<u8>,
}

/// Complete pure-Rust Bluetooth & Airplane Mode snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothDevicesSnapshot {
    pub available: bool,
    pub enabled: bool,
    pub radio_name: Option<String>,
    pub airplane_mode: Option<bool>,
    pub paired: Vec<BluetoothDeviceEntry>,
}

/// Result returned from a Bluetooth pairing attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothPairOutcome {
    pub paired: bool,
    pub needs_settings_pin: bool,
    pub message: String,
}

/// Pure-Rust radio kind classification for unit-testable Airplane Mode boundary logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirplaneRadioClass {
    WiFi,
    Bluetooth,
    Other,
}

/// Pure Airplane Mode policy:
/// - `turning_airplane_on == true`: turn EVERY radio `Off` (`Some(false)`).
/// - `turning_airplane_on == false`: restore ONLY `WiFi` and `Bluetooth` to `On` (`Some(true)`),
///   leaving WWAN / GPS / MobileBroadband / FM radios untouched (`None`).
#[inline]
pub const fn airplane_mode_target_for_radio(
    class: AirplaneRadioClass,
    turning_airplane_on: bool,
) -> Option<bool> {
    if turning_airplane_on {
        Some(false)
    } else {
        match class {
            AirplaneRadioClass::WiFi | AirplaneRadioClass::Bluetooth => Some(true),
            AirplaneRadioClass::Other => None,
        }
    }
}

fn classify_winrt_radio(kind: RadioKind) -> AirplaneRadioClass {
    if kind == RadioKind::WiFi {
        AirplaneRadioClass::WiFi
    } else if kind == RadioKind::Bluetooth {
        AirplaneRadioClass::Bluetooth
    } else {
        AirplaneRadioClass::Other
    }
}

fn is_concrete_bt_category(cat: &str) -> bool {
    let t = cat.trim();
    !t.is_empty() && !t.eq_ignore_ascii_case("unknown")
}

fn merge_bt_category(existing: Option<String>, incoming: Option<String>) -> Option<String> {
    let ex = existing.filter(|s| !s.trim().is_empty());
    let inc = incoming.filter(|s| !s.trim().is_empty());
    match (ex, inc) {
        (Some(e), Some(i)) => Some(if !is_concrete_bt_category(&e) && is_concrete_bt_category(&i) {
            i
        } else {
            e
        }),
        (Some(e), None) => Some(e),
        (None, Some(i)) => Some(i),
        (None, None) => None,
    }
}

fn normalize_container_id_key(raw: &str) -> String {
    raw.trim()
        .trim_matches('{')
        .trim_matches('}')
        .to_ascii_lowercase()
}

/// Pure merging & deduplication helper combining Classic + BLE dual-mode entries that share a
/// non-empty `container_id` (OR-ing `connected` state, preferring the primary connected entry),
/// discarding blank names, and sorting connected devices first then alphabetically.
pub fn merge_and_sort_bluetooth_devices(
    raw: Vec<BluetoothDeviceEntry>,
) -> Vec<BluetoothDeviceEntry> {
    let mut by_container: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<BluetoothDeviceEntry> = Vec::new();

    for entry in raw {
        let trimmed_name = entry.name.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let normalized_container = entry
            .container_id
            .as_deref()
            .map(normalize_container_id_key)
            .filter(|c| !c.is_empty() && c != "00000000-0000-0000-0000-000000000000");

        if let Some(ref cid) = normalized_container
            && let Some(&existing_idx) = by_container.get(cid)
        {
            let existing = &mut out[existing_idx];
            if entry.connected && !existing.connected {
                existing.id = entry.id;
                existing.name = trimmed_name.to_string();
            }
            existing.connected |= entry.connected;
            existing.category = merge_bt_category(existing.category.take(), entry.category);
            existing.battery_percent = existing.battery_percent.or(entry.battery_percent);
            continue;
        }

        if let Some(existing) = out.iter_mut().find(|d| d.id == entry.id) {
            existing.connected |= entry.connected;
            existing.category = merge_bt_category(existing.category.take(), entry.category);
            existing.battery_percent = existing.battery_percent.or(entry.battery_percent);
            continue;
        }

        let idx = out.len();
        if let Some(cid) = normalized_container.clone() {
            by_container.insert(cid, idx);
        }
        out.push(BluetoothDeviceEntry {
            id: entry.id,
            name: trimmed_name.to_string(),
            connected: entry.connected,
            container_id: normalized_container,
            category: entry.category,
            battery_percent: entry.battery_percent.map(|p| p.min(100)),
        });
    }

    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

fn fetch_all_radios_on_mta() -> Vec<Radio> {
    let _com = MtaComGuard::enter();
    let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
    let Ok(view) = Radio::GetRadiosAsync().and_then(|op| op.join()) else {
        return Vec::new();
    };
    let count = view.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(radio) = view.GetAt(idx) {
            out.push(radio);
        }
    }
    out
}

fn extract_aep_is_connected(info: &DeviceInformation) -> bool {
    let Ok(props) = info.Properties() else {
        return false;
    };
    let Ok(val) = props.Lookup(&HSTRING::from(PROP_AEP_IS_CONNECTED)) else {
        return false;
    };
    val.cast::<IPropertyValue>()
        .ok()
        .and_then(|pv| pv.GetBoolean().ok())
        .unwrap_or(false)
}

fn extract_container_id_prop(info: &DeviceInformation, prop_name: &str) -> Option<String> {
    let props = info.Properties().ok()?;
    let val = props.Lookup(&HSTRING::from(prop_name)).ok()?;
    let pv = val.cast::<IPropertyValue>().ok()?;
    if let Ok(guid) = pv.GetGuid() {
        return Some(format!("{guid:?}"));
    }
    pv.GetString()
        .ok()
        .map(|s| s.to_string().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_aep_container_id(info: &DeviceInformation) -> Option<String> {
    extract_container_id_prop(info, PROP_AEP_CONTAINER_ID)
}

fn extract_aep_category(info: &DeviceInformation) -> Option<String> {
    let props = info.Properties().ok()?;
    let val = props.Lookup(&HSTRING::from(PROP_AEP_CATEGORY)).ok()?;
    let pv = val.cast::<IPropertyValue>().ok()?;
    let mut arr = windows::core::Array::<HSTRING>::new();
    if pv.GetStringArray(&mut arr).is_ok() {
        let joined: Vec<String> = arr
            .as_slice()
            .iter()
            .map(|s| s.to_string().trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            return Some(joined.join(","));
        }
    }
    pv.GetString()
        .ok()
        .map(|s| s.to_string().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_bt_battery_percent(info: &DeviceInformation) -> Option<u8> {
    let props = info.Properties().ok()?;
    let val = props.Lookup(&HSTRING::from(PROP_BT_BATTERY_PERCENT)).ok()?;
    let pv = val.cast::<IPropertyValue>().ok()?;
    if let Ok(b) = pv.GetUInt8() {
        return (b <= 100).then_some(b);
    }
    if let Ok(u) = pv.GetUInt32() {
        return (u <= 100).then_some(u as u8);
    }
    if let Ok(i) = pv.GetInt32() {
        return (0..=100).contains(&i).then_some(i as u8);
    }
    None
}

fn query_devices_batch_by_aqs(aqs: &HSTRING, additional: &IIterable<HSTRING>) -> Vec<BluetoothDeviceEntry> {
    let Ok(collection) =
        DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(aqs, additional)
            .and_then(|op| op.join())
    else {
        return Vec::new();
    };
    let count = collection.Size().unwrap_or(0);
    let mut entries = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let Ok(info) = collection.GetAt(idx) else {
            continue;
        };
        let Ok(id) = info.Id().map(|s| s.to_string()) else {
            continue;
        };
        let name = info.Name().map(|s| s.to_string()).unwrap_or_default();
        if name.trim().is_empty() {
            continue;
        }
        let connected = extract_aep_is_connected(&info);
        let container_id = extract_aep_container_id(&info);
        let category = extract_aep_category(&info);
        let battery_percent = extract_bt_battery_percent(&info);
        entries.push(BluetoothDeviceEntry {
            id,
            name,
            connected,
            container_id,
            category,
            battery_percent,
        });
    }
    entries
}

fn enrich_bluetooth_battery_from_pnp_on_mta(entries: &mut [BluetoothDeviceEntry]) {
    let mut seen = HashSet::new();
    let mut clauses = Vec::new();
    for entry in entries.iter() {
        if !entry.connected || entry.battery_percent.is_some() {
            continue;
        }
        let Some(ref cid) = entry.container_id else {
            continue;
        };
        let key = normalize_container_id_key(cid);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        clauses.push(format!("System.Devices.ContainerId:=\"{}\"", format_guid_braced(cid)));
    }
    if clauses.is_empty() {
        return;
    }

    let aqs = HSTRING::from(clauses.join(" OR "));
    let additional = IIterable::<HSTRING>::from(vec![
        HSTRING::from(PROP_DEVICE_CONTAINER_ID),
        HSTRING::from(PROP_BT_BATTERY_PERCENT),
    ]);
    let Ok(collection) =
        DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            &aqs,
            &additional,
            DeviceInformationKind::Device,
        )
        .and_then(|op| op.join())
    else {
        return;
    };

    let mut by_cid: HashMap<String, u8> = HashMap::new();
    let count = collection.Size().unwrap_or(0);
    for idx in 0..count {
        let Ok(info) = collection.GetAt(idx) else {
            continue;
        };
        let Some(pct) = extract_bt_battery_percent(&info) else {
            continue;
        };
        let Some(cid) = extract_container_id_prop(&info, PROP_DEVICE_CONTAINER_ID) else {
            continue;
        };
        by_cid.entry(normalize_container_id_key(&cid)).or_insert(pct);
    }

    for entry in entries.iter_mut() {
        if entry.connected
            && entry.battery_percent.is_none()
            && let Some(ref cid) = entry.container_id
            && let Some(&pct) = by_cid.get(&normalize_container_id_key(cid))
        {
            entry.battery_percent = Some(pct);
        }
    }
}

/// Batch-enumerates paired (or nearby) Bluetooth Classic + BLE devices on MTA with ZERO N+1
/// `BluetoothDevice::FromIdAsync` calls by requesting `System.Devices.Aep.IsConnected`,
/// `System.Devices.Aep.ContainerId`, and `System.Devices.Aep.Category` in one query and merging
/// dual-mode devices by `ContainerId`. Paired devices also enrich `DEVPKEY_Bluetooth_Battery`
/// via a single batch `DeviceInformationKind::Device` PnP query.
pub fn enumerate_bluetooth_devices_batch_on_mta(paired: bool) -> Vec<BluetoothDeviceEntry> {
    let _com = MtaComGuard::enter();
    let additional = IIterable::<HSTRING>::from(vec![
        HSTRING::from(PROP_AEP_IS_CONNECTED),
        HSTRING::from(PROP_AEP_CONTAINER_ID),
        HSTRING::from(PROP_AEP_CATEGORY),
        HSTRING::from(PROP_BT_BATTERY_PERCENT),
    ]);

    let mut raw = Vec::new();
    if let Ok(classic_aqs) = BluetoothDevice::GetDeviceSelectorFromPairingState(paired) {
        raw.extend(query_devices_batch_by_aqs(&classic_aqs, &additional));
    }
    if let Ok(ble_aqs) = BluetoothLEDevice::GetDeviceSelectorFromPairingState(paired) {
        raw.extend(query_devices_batch_by_aqs(&ble_aqs, &additional));
    }
    let mut merged = merge_and_sort_bluetooth_devices(raw);
    if paired {
        enrich_bluetooth_battery_from_pnp_on_mta(&mut merged);
    }
    merged
}

/// Reads Bluetooth radio state, Airplane Mode state, and (ONLY when Bluetooth is enabled) paired
/// Bluetooth devices in a single batch query on MTA.
///
/// Short-circuits immediately (`paired = []`) when Bluetooth hardware is absent or switched off.
pub fn read_bluetooth_snapshot_on_mta() -> BluetoothDevicesSnapshot {
    let _com = MtaComGuard::enter();
    let radios = fetch_all_radios_on_mta();

    let mut available = false;
    let mut enabled = false;
    let mut radio_name: Option<String> = None;

    for radio in &radios {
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

    let airplane_mode = (!radios.is_empty()).then(|| {
        radios
            .iter()
            .all(|r| r.State().ok() != Some(RadioState::On))
    });

    // Short-circuit: skip all Bluetooth device enumeration when Bluetooth is Off or absent.
    let paired = if available && enabled {
        enumerate_bluetooth_devices_batch_on_mta(true)
    } else {
        Vec::new()
    };

    BluetoothDevicesSnapshot {
        available,
        enabled,
        radio_name,
        airplane_mode,
        paired,
    }
}

/// Triggers a single-flight asynchronous Bluetooth + paired device refresh on the MTA thread pool.
pub fn refresh_bluetooth_snapshot_async(
    on_done: impl FnOnce(BluetoothDevicesSnapshot) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&BT_REFRESH_BUSY, move || {
        let snap = read_bluetooth_snapshot_on_mta();
        on_done(snap);
    })
}

/// Toggles Airplane Mode asynchronously on MTA obeying the strict radio boundary:
/// - `on == true`: turns ALL radios `Off`.
/// - `on == false`: restores ONLY `RadioKind::WiFi` and `RadioKind::Bluetooth` to `On`.
///
/// Re-reads the real [`BluetoothDevicesSnapshot`] afterwards and invokes `on_done`.
pub fn set_airplane_mode_async(
    on: bool,
    on_done: impl FnOnce(BluetoothDevicesSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        for radio in fetch_all_radios_on_mta() {
            let Ok(kind) = radio.Kind() else {
                continue;
            };
            let class = classify_winrt_radio(kind);
            if let Some(target_on) = airplane_mode_target_for_radio(class, on) {
                let state = if target_on {
                    RadioState::On
                } else {
                    RadioState::Off
                };
                let _ = radio.SetStateAsync(state).and_then(|op| op.join());
            }
        }
        let snap = read_bluetooth_snapshot_on_mta();
        on_done(snap);
    });
}

/// Toggles the Bluetooth radio asynchronously on MTA and reconciles the real snapshot afterwards.
pub fn set_bluetooth_enabled_async(
    on: bool,
    on_done: impl FnOnce(Result<(), String>, BluetoothDevicesSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        let target = if on { RadioState::On } else { RadioState::Off };
        let radios = fetch_all_radios_on_mta();
        let mut matched = false;
        let mut last_err: Option<String> = None;

        for radio in radios {
            if radio.Kind().ok() != Some(RadioKind::Bluetooth) {
                continue;
            }
            matched = true;
            match radio.SetStateAsync(target).and_then(|op| op.join()) {
                Ok(RadioAccessStatus::Allowed) => {}
                Ok(other) => last_err = Some(format!("Bluetooth radio returned {other:?}")),
                Err(e) => last_err = Some(format!("Bluetooth SetStateAsync failed: {e}")),
            }
        }

        let res = if !matched {
            Err("未找到蓝牙硬件适配器".to_string())
        } else if let Some(err) = last_err {
            Err(err)
        } else {
            Ok(())
        };
        let snap = read_bluetooth_snapshot_on_mta();
        on_done(res, snap);
    });
}

/// Maps `DevicePairingResultStatus` into a user-friendly Chinese outcome, signaling
/// `needs_settings_pin = true` when the device requires keyboard PIN entry.
pub fn classify_pairing_result_status(status: DevicePairingResultStatus) -> BluetoothPairOutcome {
    match status {
        DevicePairingResultStatus::Paired => BluetoothPairOutcome {
            paired: true,
            needs_settings_pin: false,
            message: "蓝牙设备已配对".to_string(),
        },
        DevicePairingResultStatus::AlreadyPaired => BluetoothPairOutcome {
            paired: true,
            needs_settings_pin: false,
            message: "该设备已完成配对".to_string(),
        },
        DevicePairingResultStatus::AuthenticationFailure
        | DevicePairingResultStatus::AuthenticationNotAllowed => BluetoothPairOutcome {
            paired: false,
            needs_settings_pin: false,
            message: "设备拒绝了配对请求".to_string(),
        },
        DevicePairingResultStatus::RequiredHandlerNotRegistered
        | DevicePairingResultStatus::RejectedByHandler => BluetoothPairOutcome {
            paired: false,
            needs_settings_pin: true,
            message: "此设备需要输入 PIN 码，正在打开系统蓝牙设置…".to_string(),
        },
        other => BluetoothPairOutcome {
            paired: false,
            needs_settings_pin: false,
            message: format!("配对未成功（状态码 {}）", other.0),
        },
    }
}

/// Pairs a discovered Bluetooth device asynchronously on MTA supporting
/// `ConfirmOnly | DisplayPin | ConfirmPinMatch`.
///
/// - When the device displays or requests PIN confirmation, `on_pin_prompt` is invoked with the
///   PIN string so the UI displays it for comparison before accepting.
/// - When `RequiredHandlerNotRegistered` or `RejectedByHandler` occurs, returns
///   `"此设备需要输入 PIN 码，正在打开系统蓝牙设置…"` AND opens `ms-settings:bluetooth`.
pub fn pair_bluetooth_device_async(
    device_id: String,
    on_pin_prompt: Option<Arc<dyn Fn(String) + Send + Sync>>,
    on_done: impl FnOnce(BluetoothPairOutcome, BluetoothDevicesSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        let outcome = (|| -> windows::core::Result<BluetoothPairOutcome> {
            let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(&device_id))?.join()?;
            let custom = info.Pairing()?.Custom()?;
            let pin_cb = on_pin_prompt.clone();
            let handler = TypedEventHandler::new(
                move |_sender, args: Ref<'_, DevicePairingRequestedEventArgs>| {
                    if let Some(req) = args.as_ref() {
                        if let Ok(kind) = req.PairingKind()
                            && (kind == DevicePairingKinds::ConfirmPinMatch
                                || kind == DevicePairingKinds::DisplayPin)
                            && let Ok(pin) = req.Pin()
                            && let Some(ref cb) = pin_cb
                        {
                            cb(format!("配对 PIN 码：{}（请与设备核对）", pin));
                        }
                        req.Accept()?;
                    }
                    Ok(())
                },
            );
            let token = custom.PairingRequested(&handler)?;
            let kinds = DevicePairingKinds::ConfirmOnly
                | DevicePairingKinds::DisplayPin
                | DevicePairingKinds::ConfirmPinMatch;
            let result = custom.PairAsync(kinds)?.join();
            let _ = custom.RemovePairingRequested(token);
            let status = result?.Status()?;
            Ok(classify_pairing_result_status(status))
        })()
        .unwrap_or_else(|e| BluetoothPairOutcome {
            paired: false,
            needs_settings_pin: false,
            message: format!("无法发起配对：{}", e.message()),
        });

        if outcome.needs_settings_pin {
            // Open native Windows Bluetooth settings on a short dedicated STA handoff.
            std::thread::spawn(|| {
                let _ = shell_win32::open_settings_uri("ms-settings:bluetooth");
            });
        }

        let snap = read_bluetooth_snapshot_on_mta();
        on_done(outcome, snap);
    });
}

/// Removes (unpairs) a paired Bluetooth device asynchronously on MTA and reconciles the list.
pub fn unpair_bluetooth_device_async(
    device_id: String,
    on_done: impl FnOnce(Result<(), String>, BluetoothDevicesSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        let res = (|| -> Result<(), String> {
            let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(&device_id))
                .and_then(|op| op.join())
                .map_err(|e| format!("查找设备失败：{}", e.message()))?;
            let status = info
                .Pairing()
                .and_then(|p| p.UnpairAsync())
                .and_then(|op| op.join())
                .and_then(|r| r.Status())
                .map_err(|e| format!("移除配对失败：{}", e.message()))?;
            if status == DeviceUnpairingResultStatus::Unpaired {
                Ok(())
            } else {
                Err(format!("未能移除设备（状态码 {}）", status.0))
            }
        })();
        let snap = read_bluetooth_snapshot_on_mta();
        on_done(res, snap);
    });
}

fn format_guid_braced(cid: &str) -> String {
    let trimmed = cid.trim().trim_matches('{').trim_matches('}');
    format!("{{{trimmed}}}")
}

fn send_bt_audio_oneshot_ioctl(device_path: &str, connect: bool) -> bool {
    let wide: Vec<u16> = device_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let raw_handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let Ok(handle) = raw_handle else {
        return false;
    };
    let Some(owned) = OwnedKernelHandle::from_valid(handle) else {
        return false;
    };
    let prop = KsProperty {
        set: KSPROPSETID_BT_AUDIO,
        id: if connect {
            KSPROPERTY_ONESHOT_RECONNECT
        } else {
            KSPROPERTY_ONESHOT_DISCONNECT
        },
        flags: KSPROPERTY_TYPE_GET,
    };
    let mut bytes_returned = 0u32;
    let res = unsafe {
        DeviceIoControl(
            owned.raw(),
            IOCTL_KS_PROPERTY,
            Some((&prop as *const KsProperty).cast::<c_void>()),
            size_of::<KsProperty>() as u32,
            None,
            0,
            Some(&mut bytes_returned),
            None,
        )
    };
    res.is_ok()
}

/// Connects or disconnects a paired Bluetooth audio device (headset / speaker) via
/// `KSPROPSETID_BtAudio` (`KSPROPERTY_ONESHOT_RECONNECT` / `KSPROPERTY_ONESHOT_DISCONNECT`) on
/// MTA (`CoInitializeEx(COINIT_MULTITHREADED)`), then reconciles the live paired-device snapshot.
pub fn toggle_bluetooth_audio_connection_async(
    device_id: String,
    container_id: Option<String>,
    connect: bool,
    on_done: impl FnOnce(Result<(), String>, BluetoothDevicesSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();

        // Resolve ContainerId from the DeviceInformation record if not already cached.
        let resolved_cid = container_id.or_else(|| {
            let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(&device_id))
                .ok()?
                .join()
                .ok()?;
            extract_aep_container_id(&info)
        });

        let mut sent_any = false;
        if let Some(ref cid) = resolved_cid {
            let braced = format_guid_braced(cid);
            let aqs = HSTRING::from(format!(
                "System.Devices.InterfaceClassGuid:=\"{KSCATEGORY_AUDIO_AQS_GUID}\" AND System.Devices.ContainerId:=\"{braced}\""
            ));
            let empty_props = IIterable::<HSTRING>::from(Vec::<HSTRING>::new());
            if let Ok(collection) =
                DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&aqs, &empty_props)
                    .and_then(|op| op.join())
            {
                let count = collection.Size().unwrap_or(0);
                for idx in 0..count {
                    if let Ok(info) = collection.GetAt(idx)
                        && let Ok(path) = info.Id().map(|s| s.to_string())
                        && send_bt_audio_oneshot_ioctl(&path, connect)
                    {
                        sent_any = true;
                    }
                }
            }
        }

        let res = if sent_any {
            // Brief settle grace so Bluetooth audio profile state propagates to AEP properties.
            std::thread::sleep(Duration::from_millis(450));
            Ok(())
        } else if connect {
            Err("该设备未暴露蓝牙音频连接接口，请直接在设备上发起连接或前往蓝牙设置".to_string())
        } else {
            Err("该设备不支持快速断开音频接口，请在系统蓝牙设置中断开".to_string())
        };

        let snap = read_bluetooth_snapshot_on_mta();
        on_done(res, snap);
    });
}

// ---------------------------------------------------------------------------
// On-Demand Nearby Unpaired Bluetooth Scanner (Active Strictly While Sheet Open)
// ---------------------------------------------------------------------------

struct NearbyWatcherState {
    watchers: Vec<DeviceWatcher>,
    entries: HashMap<String, BluetoothDeviceEntry>,
}

/// On-demand nearby unpaired Bluetooth device scanner (`Classic + BLE`), started ONLY while the
/// Bluetooth floating sheet is open and stopped immediately on sheet/panel dismissal (`0 Hz` idle).
pub struct BluetoothNearbyScanner {
    stopped: Arc<AtomicBool>,
    state: Arc<Mutex<NearbyWatcherState>>,
}

impl BluetoothNearbyScanner {
    /// Starts an on-demand Classic + BLE unpaired discovery scan on the MTA thread pool and
    /// streams deduplicated [`Vec<BluetoothDeviceEntry>`] snapshots to `emit`.
    pub fn start(emit: Arc<dyn Fn(Vec<BluetoothDeviceEntry>) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(NearbyWatcherState {
            watchers: Vec::new(),
            entries: HashMap::new(),
        }));

        let stopped_c = Arc::clone(&stopped);
        let state_c = Arc::clone(&state);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }

            let additional = IIterable::<HSTRING>::from(vec![
                HSTRING::from(PROP_AEP_IS_CONNECTED),
                HSTRING::from(PROP_AEP_CONTAINER_ID),
            ]);

            let selectors: Vec<HSTRING> = [
                BluetoothDevice::GetDeviceSelectorFromPairingState(false).ok(),
                BluetoothLEDevice::GetDeviceSelectorFromPairingState(false).ok(),
            ]
            .into_iter()
            .flatten()
            .collect();

            let mut started_watchers = Vec::new();
            for aqs in selectors {
                if stopped_c.load(Ordering::Acquire) {
                    break;
                }
                let Ok(watcher) = DeviceInformation::CreateWatcherAqsFilterAndAdditionalProperties(
                    &aqs,
                    &additional,
                ) else {
                    continue;
                };

                let s_add = Arc::clone(&stopped_c);
                let st_add = Arc::clone(&state_c);
                let em_add = Arc::clone(&emit);
                let _ = watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
                    move |_w, args: Ref<'_, DeviceInformation>| {
                        if s_add.load(Ordering::Acquire) || is_process_shutting_down() {
                            return Ok(());
                        }
                        if let Some(info) = args.as_ref()
                            && let Ok(id) = info.Id().map(|v| v.to_string())
                            && let Ok(name) = info.Name().map(|v| v.to_string())
                            && !name.trim().is_empty()
                        {
                            let entry = BluetoothDeviceEntry {
                                id: id.clone(),
                                name: name.trim().to_string(),
                                connected: extract_aep_is_connected(info),
                                container_id: extract_aep_container_id(info),
                                category: extract_aep_category(info),
                                battery_percent: extract_bt_battery_percent(info),
                            };
                            let merged = {
                                let mut guard = st_add.lock().unwrap_or_else(|e| e.into_inner());
                                guard.entries.insert(id, entry);
                                merge_and_sort_bluetooth_devices(
                                    guard.entries.values().cloned().collect(),
                                )
                            };
                            (em_add)(merged);
                        }
                        Ok(())
                    },
                ));

                let s_rem = Arc::clone(&stopped_c);
                let st_rem = Arc::clone(&state_c);
                let em_rem = Arc::clone(&emit);
                let _ = watcher.Removed(
                    &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                        move |_w, args: Ref<'_, DeviceInformationUpdate>| {
                            if s_rem.load(Ordering::Acquire) || is_process_shutting_down() {
                                return Ok(());
                            }
                            if let Some(upd) = args.as_ref()
                                && let Ok(id) = upd.Id().map(|v| v.to_string())
                            {
                                let merged = {
                                    let mut guard =
                                        st_rem.lock().unwrap_or_else(|e| e.into_inner());
                                    if guard.entries.remove(&id).is_none() {
                                        return Ok(());
                                    }
                                    merge_and_sort_bluetooth_devices(
                                        guard.entries.values().cloned().collect(),
                                    )
                                };
                                (em_rem)(merged);
                            }
                            Ok(())
                        },
                    ),
                );

                if watcher.Start().is_ok() {
                    started_watchers.push(watcher);
                }
            }

            let abandoned = {
                let mut guard = state_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    started_watchers
                } else {
                    guard.watchers = started_watchers;
                    Vec::new()
                }
            };
            stop_watchers(abandoned);
        });

        Self { stopped, state }
    }
}

fn stop_watchers(watchers: Vec<DeviceWatcher>) {
    if is_process_shutting_down() {
        return;
    }
    for w in watchers {
        if let Ok(status) = w.Status()
            && matches!(
                status,
                DeviceWatcherStatus::Started
                    | DeviceWatcherStatus::EnumerationCompleted
                    | DeviceWatcherStatus::Created
            )
        {
            let _ = w.Stop();
        }
    }
}

impl Drop for BluetoothNearbyScanner {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let state = Arc::clone(&self.state);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let watchers = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.entries.clear();
                std::mem::take(&mut guard.watchers)
            };
            stop_watchers(watchers);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airplane_mode_disables_all_but_restores_only_wifi_and_bluetooth() {
        // Turning Airplane Mode ON turns every radio Off.
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::WiFi, true),
            Some(false)
        );
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::Bluetooth, true),
            Some(false)
        );
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::Other, true),
            Some(false)
        );

        // Turning Airplane Mode OFF restores ONLY WiFi and Bluetooth; WWAN/GPS stay untouched (None).
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::WiFi, false),
            Some(true)
        );
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::Bluetooth, false),
            Some(true)
        );
        assert_eq!(
            airplane_mode_target_for_radio(AirplaneRadioClass::Other, false),
            None
        );
    }

    #[test]
    fn dual_mode_bluetooth_devices_merge_by_container_id_and_sort_connected_first() {
        let raw = vec![
            BluetoothDeviceEntry {
                id: "classic-1".into(),
                name: "AirPods Pro".into(),
                connected: false,
                container_id: Some("{11111111-2222-3333-4444-555555555555}".into()),
                category: Some("Unknown".into()),
                battery_percent: Some(78),
            },
            BluetoothDeviceEntry {
                id: "ble-1".into(),
                name: "AirPods Pro".into(),
                connected: true,
                container_id: Some("{11111111-2222-3333-4444-555555555555}".into()),
                category: Some("Audio.Headphones".into()),
                battery_percent: None,
            },
            BluetoothDeviceEntry {
                id: "blank".into(),
                name: "   ".into(),
                connected: true,
                container_id: None,
                category: None,
                battery_percent: None,
            },
            BluetoothDeviceEntry {
                id: "mouse".into(),
                name: "MX Master 3S".into(),
                connected: false,
                container_id: Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".into()),
                category: Some("Input.Mouse".into()),
                battery_percent: Some(65),
            },
        ];

        let merged = merge_and_sort_bluetooth_devices(raw);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "AirPods Pro");
        assert!(merged[0].connected);
        assert_eq!(merged[0].id, "ble-1");
        assert_eq!(merged[0].category.as_deref(), Some("Audio.Headphones"));
        assert_eq!(merged[0].battery_percent, Some(78));
        assert_eq!(merged[1].name, "MX Master 3S");
        assert!(!merged[1].connected);
        assert_eq!(merged[1].category.as_deref(), Some("Input.Mouse"));
        assert_eq!(merged[1].battery_percent, Some(65));
    }

    #[test]
    fn pairing_status_flags_pin_input_fallback_correctly() {
        let pin_req =
            classify_pairing_result_status(DevicePairingResultStatus::RequiredHandlerNotRegistered);
        assert!(!pin_req.paired);
        assert!(pin_req.needs_settings_pin);
        assert!(pin_req.message.contains("PIN"));

        let rejected = classify_pairing_result_status(DevicePairingResultStatus::RejectedByHandler);
        assert!(rejected.needs_settings_pin);

        let ok = classify_pairing_result_status(DevicePairingResultStatus::Paired);
        assert!(ok.paired);
        assert!(!ok.needs_settings_pin);
    }
}
