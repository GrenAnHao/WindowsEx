//! Live Native Wifi summary, on-demand `WlanScan`, available-network enumeration, and SSID
//! deduplication/hidden-SSID pinning.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::AtomicBool;

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::GetNetworkConnectivityHint;
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
    WLAN_OPCODE_VALUE_TYPE, WLAN_RADIO_STATE, WlanEnumInterfaces, WlanGetAvailableNetworkList,
    WlanQueryInterface, WlanScan, dot11_BSS_type_infrastructure, dot11_radio_state_on,
    wlan_interface_state_connected, wlan_interface_state_not_ready,
    wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state,
};
use windows::Win32::Networking::WinSock::{
    NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintConstrainedInternetAccess,
    NetworkConnectivityLevelHintInternetAccess,
};
use windows::core::GUID;

use super::super::thread_pool::{MtaComGuard, submit_mta_single_flight};
use super::client::{WlanMemGuard, utf16_slice_to_string, with_cached_wlan_client};
use super::types::{
    WifiConnectionDetails, WifiEnterpriseAuth, WifiNetworkEntry, WifiSecurity, WifiSummarySnapshot,
    best_phy_generation_from_codes, classify_network_link_state, phy_generation_name,
    phy_generation_rank,
};

/// Single-flight guard preventing Wi-Fi refresh/enumeration storms.
static WIFI_REFRESH_BUSY: AtomicBool = AtomicBool::new(false);
/// Single-flight guard preventing overlapping available-network enumerations.
static WIFI_LIST_BUSY: AtomicBool = AtomicBool::new(false);
/// Single-flight guard preventing overlapping `WlanScan` requests.
static WIFI_SCAN_BUSY: AtomicBool = AtomicBool::new(false);

/// Merges duplicate SSID records returned by Windows (one saved-profile entry + one scan entry)
/// keeping the strongest signal, preserving `profile_name` and `connected`, injects a synthetic
/// pinned entry at index `0` when the active hidden SSID is absent from scan results, and sorts
/// connected networks first followed by signal quality descending.
pub fn merge_and_sort_wifi_networks(
    raw_entries: Vec<WifiNetworkEntry>,
    current_conn: Option<(&WifiConnectionDetails, u128)>,
) -> Vec<WifiNetworkEntry> {
    let mut merged: Vec<WifiNetworkEntry> = Vec::new();
    for entry in raw_entries.into_iter().filter(|n| !n.raw_ssid.is_empty()) {
        if let Some(existing) = merged.iter_mut().find(|o| o.raw_ssid == entry.raw_ssid) {
            if entry.connected
                || (!existing.connected && entry.signal_quality > existing.signal_quality)
            {
                existing.adapter_guid_u128 = entry.adapter_guid_u128;
            }
            existing.signal_quality = existing.signal_quality.max(entry.signal_quality);
            existing.connected |= entry.connected;
            if existing.profile_name.is_none() {
                existing.profile_name = entry.profile_name;
            }
            if existing.security.is_none() {
                existing.security = entry.security;
            }
            if existing.enterprise.is_none() {
                existing.enterprise = entry.enterprise;
            }
            if phy_generation_rank(&entry.phy_generation)
                > phy_generation_rank(&existing.phy_generation)
            {
                existing.phy_generation = entry.phy_generation;
            }
            existing.secured |= entry.secured;
        } else {
            merged.push(entry);
        }
    }

    if let Some((conn, adapter_guid_u128)) = current_conn
        && !conn.raw_ssid.is_empty()
    {
        if let Some(existing) = merged.iter_mut().find(|o| o.raw_ssid == conn.raw_ssid) {
            existing.connected = true;
            existing.signal_quality = existing.signal_quality.max(conn.signal_quality);
            if existing.profile_name.is_none() && !conn.ssid.is_empty() {
                existing.profile_name = Some(conn.ssid.clone());
            }
            if phy_generation_rank(&conn.phy_generation)
                > phy_generation_rank(&existing.phy_generation)
            {
                existing.phy_generation = conn.phy_generation.clone();
            }
        } else {
            merged.insert(
                0,
                WifiNetworkEntry {
                    ssid: conn.ssid.clone(),
                    raw_ssid: conn.raw_ssid.clone(),
                    signal_quality: conn.signal_quality.min(100),
                    connected: true,
                    profile_name: (!conn.ssid.is_empty()).then(|| conn.ssid.clone()),
                    secured: !matches!(conn.security, Some(WifiSecurity::Open)),
                    security: conn.security,
                    enterprise: conn.enterprise,
                    phy_generation: conn.phy_generation.clone(),
                    adapter_guid_u128,
                },
            );
        }
    }

    merged.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.signal_quality.cmp(&a.signal_quality))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    merged
}

/// Checks system-wide internet connectivity via `GetNetworkConnectivityHint`.
///
/// If the API fails on older Windows builds, conservatively returns `true` so a healthy LAN
/// connection is never falsely marked "No Internet".
pub fn query_has_internet_hint() -> bool {
    let mut hint = NL_NETWORK_CONNECTIVITY_HINT::default();
    let err = unsafe { GetNetworkConnectivityHint(&mut hint) };
    if err != ERROR_SUCCESS {
        return true;
    }
    hint.ConnectivityLevel == NetworkConnectivityLevelHintInternetAccess
        || hint.ConnectivityLevel == NetworkConnectivityLevelHintConstrainedInternetAccess
}

fn query_current_connection_for_iface(
    handle: HANDLE,
    guid: &GUID,
) -> Option<WifiConnectionDetails> {
    let mut data_size = 0u32;
    let mut data_ptr: *mut c_void = std::ptr::null_mut();
    let mut opcode_type = WLAN_OPCODE_VALUE_TYPE::default();
    let rc = unsafe {
        WlanQueryInterface(
            handle,
            guid,
            wlan_intf_opcode_current_connection,
            None,
            &mut data_size,
            &mut data_ptr,
            Some(&mut opcode_type),
        )
    };
    if rc != ERROR_SUCCESS.0
        || data_ptr.is_null()
        || (data_size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>()
    {
        if !data_ptr.is_null() {
            let _guard = WlanMemGuard(data_ptr);
        }
        return None;
    }
    let _guard = WlanMemGuard(data_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>());
    let attr = unsafe { &*data_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>() };
    let assoc = &attr.wlanAssociationAttributes;
    let raw_len = (assoc.dot11Ssid.uSSIDLength as usize).min(assoc.dot11Ssid.ucSSID.len());
    let raw_ssid = assoc.dot11Ssid.ucSSID[..raw_len].to_vec();
    let ssid = String::from_utf8_lossy(&raw_ssid)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    let sec_attr = &attr.wlanSecurityAttributes;
    let secured = sec_attr.bSecurityEnabled.as_bool();
    let auth = sec_attr.dot11AuthAlgorithm.0;
    let cipher = sec_attr.dot11CipherAlgorithm.0;

    Some(WifiConnectionDetails {
        ssid,
        raw_ssid,
        signal_quality: assoc.wlanSignalQuality.min(100) as u8,
        rx_mbps: assoc.ulRxRate / 1000,
        tx_mbps: assoc.ulTxRate / 1000,
        phy_generation: phy_generation_name(assoc.dot11PhyType.0).to_string(),
        security: WifiSecurity::from_dot11(secured, auth, cipher),
        enterprise: WifiEnterpriseAuth::from_dot11(secured, auth),
    })
}

fn query_radio_state_for_iface(handle: HANDLE, guid: &GUID) -> Option<(bool, bool)> {
    let mut data_size = 0u32;
    let mut data_ptr: *mut c_void = std::ptr::null_mut();
    let mut opcode_type = WLAN_OPCODE_VALUE_TYPE::default();
    let rc = unsafe {
        WlanQueryInterface(
            handle,
            guid,
            wlan_intf_opcode_radio_state,
            None,
            &mut data_size,
            &mut data_ptr,
            Some(&mut opcode_type),
        )
    };
    if rc != ERROR_SUCCESS.0
        || data_ptr.is_null()
        || (data_size as usize) < size_of::<WLAN_RADIO_STATE>()
    {
        if !data_ptr.is_null() {
            let _guard = WlanMemGuard(data_ptr);
        }
        return None;
    }
    let _guard = WlanMemGuard(data_ptr.cast::<WLAN_RADIO_STATE>());
    let state = unsafe { &*data_ptr.cast::<WLAN_RADIO_STATE>() };
    let count = (state.dwNumberOfPhys as usize).min(state.PhyRadioState.len());
    if count == 0 {
        return None;
    }
    let phys = &state.PhyRadioState[..count];
    let soft = phys
        .iter()
        .any(|p| p.dot11SoftwareRadioState == dot11_radio_state_on);
    let hard = phys
        .iter()
        .all(|p| p.dot11HardwareRadioState == dot11_radio_state_on);
    Some((soft, hard))
}

/// Reads the complete 4-state Wi-Fi / Network connectivity snapshot using cached `WlanOpenHandle(2)`
/// + `GetNetworkConnectivityHint`, resilient to Windows 11 24H2+ disabled Location Services.
pub fn read_wifi_summary() -> WifiSummarySnapshot {
    let has_internet = query_has_internet_hint();
    let wlan_res = with_cached_wlan_client(|handle| {
        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
        if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
            return Err(rc);
        }
        let _list_guard = WlanMemGuard(list_ptr);
        let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
        if count == 0 {
            return Ok(WifiSummarySnapshot {
                has_adapter: false,
                software_radio_on: false,
                hardware_radio_on: false,
                link_state: classify_network_link_state(false, None, has_internet),
                current: None,
            });
        }
        let ifaces =
            unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };

        let mut soft_any = false;
        let mut hard_all = true;
        let mut saw_radio_state = false;
        let mut connected_iface_seen = false;
        let mut best_current: Option<WifiConnectionDetails> = None;

        for ifc in ifaces {
            if let Some((s, h)) = query_radio_state_for_iface(handle, &ifc.InterfaceGuid) {
                saw_radio_state = true;
                soft_any |= s;
                hard_all &= h;
            } else if ifc.isState != wlan_interface_state_not_ready {
                soft_any = true;
            }

            if ifc.isState == wlan_interface_state_connected {
                connected_iface_seen = true;
                soft_any = true;
                if let Some(conn) = query_current_connection_for_iface(handle, &ifc.InterfaceGuid) {
                    let replace = best_current
                        .as_ref()
                        .is_none_or(|prev| conn.signal_quality > prev.signal_quality);
                    if replace {
                        best_current = Some(conn);
                    }
                }
            }
        }

        let current_quality = best_current.as_ref().map(|c| c.signal_quality);
        let link_state =
            classify_network_link_state(connected_iface_seen, current_quality, has_internet);

        Ok(WifiSummarySnapshot {
            has_adapter: true,
            software_radio_on: soft_any,
            hardware_radio_on: if saw_radio_state { hard_all } else { true },
            link_state,
            current: best_current,
        })
    });

    wlan_res.unwrap_or(WifiSummarySnapshot {
        has_adapter: false,
        software_radio_on: false,
        hardware_radio_on: false,
        link_state: classify_network_link_state(false, None, has_internet),
        current: None,
    })
}

/// Triggers a single-flight asynchronous Wi-Fi summary refresh on the OS MTA thread pool.
pub fn refresh_wifi_summary_async(on_done: impl FnOnce(WifiSummarySnapshot) + Send + 'static) -> bool {
    submit_mta_single_flight(&WIFI_REFRESH_BUSY, move || {
        let summary = read_wifi_summary();
        on_done(summary);
    })
}

/// Triggers ONE on-demand `WlanScan` across all Wi-Fi adapters (strictly when the Wi-Fi secondary
/// panel opens — never during idle background ticks). Protected by a single-flight `AtomicBool`.
pub fn trigger_wifi_scan_once_async() -> bool {
    submit_mta_single_flight(&WIFI_SCAN_BUSY, || {
        let _ = with_cached_wlan_client(|handle| {
            let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
            if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
                return Err(rc);
            }
            let _list_guard = WlanMemGuard(list_ptr);
            let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
            let ifaces =
                unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };
            for ifc in ifaces {
                let _ = unsafe { WlanScan(handle, &ifc.InterfaceGuid, None, None, None) };
            }
            Ok(())
        });
    })
}

/// Lists deduplicated, merged, sorted Wi-Fi networks across all adapters, pinning any hidden
/// currently connected network at index `0`.
pub fn list_available_wifi_networks() -> Vec<WifiNetworkEntry> {
    with_cached_wlan_client(|handle| {
        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
        if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
            return Err(rc);
        }
        let _list_guard = WlanMemGuard(list_ptr);
        let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
        let ifaces =
            unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };

        let mut raw_entries = Vec::new();
        let mut active_conn: Option<(WifiConnectionDetails, u128)> = None;

        for ifc in ifaces {
            let guid_u128 = ifc.InterfaceGuid.to_u128();
            if ifc.isState == wlan_interface_state_connected
                && active_conn.is_none()
                && let Some(conn) = query_current_connection_for_iface(handle, &ifc.InterfaceGuid)
            {
                active_conn = Some((conn, guid_u128));
            }

            let mut net_list_ptr: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            let nrc = unsafe {
                WlanGetAvailableNetworkList(handle, &ifc.InterfaceGuid, 0, None, &mut net_list_ptr)
            };
            if nrc != ERROR_SUCCESS.0 || net_list_ptr.is_null() {
                if !net_list_ptr.is_null() {
                    let _g = WlanMemGuard(net_list_ptr);
                }
                continue;
            }
            let _net_guard = WlanMemGuard(net_list_ptr);
            let ncount = unsafe { (*net_list_ptr).dwNumberOfItems as usize };
            let items =
                unsafe { std::slice::from_raw_parts((*net_list_ptr).Network.as_ptr(), ncount) };

            for item in items {
                if item.dot11BssType != dot11_BSS_type_infrastructure {
                    continue;
                }
                let raw_len =
                    (item.dot11Ssid.uSSIDLength as usize).min(item.dot11Ssid.ucSSID.len());
                let raw_ssid = item.dot11Ssid.ucSSID[..raw_len].to_vec();
                if raw_ssid.is_empty() {
                    continue;
                }
                let ssid = String::from_utf8_lossy(&raw_ssid)
                    .trim_end_matches('\0')
                    .to_string();
                let connected = (item.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED) != 0;
                let profile_name = if (item.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE) != 0 {
                    let pname = utf16_slice_to_string(&item.strProfileName);
                    (!pname.is_empty()).then_some(pname)
                } else {
                    None
                };
                let secured = item.bSecurityEnabled.as_bool();
                let auth = item.dot11DefaultAuthAlgorithm.0;
                let cipher = item.dot11DefaultCipherAlgorithm.0;
                let phy_count = (item.uNumberOfPhyTypes as usize).min(item.dot11PhyTypes.len());
                let phy_codes: Vec<i32> = item.dot11PhyTypes[..phy_count]
                    .iter()
                    .map(|p| p.0)
                    .collect();
                let phy_generation = best_phy_generation_from_codes(&phy_codes);

                raw_entries.push(WifiNetworkEntry {
                    ssid,
                    raw_ssid,
                    signal_quality: item.wlanSignalQuality.min(100) as u8,
                    connected,
                    profile_name,
                    secured,
                    security: WifiSecurity::from_dot11(secured, auth, cipher),
                    enterprise: WifiEnterpriseAuth::from_dot11(secured, auth),
                    phy_generation,
                    adapter_guid_u128: guid_u128,
                });
            }
        }

        let current_ref = active_conn.as_ref().map(|(c, g)| (c, *g));
        Ok(merge_and_sort_wifi_networks(raw_entries, current_ref))
    })
    .unwrap_or_default()
}

/// Triggers a single-flight asynchronous enumeration of visible/known Wi-Fi networks on MTA.
pub fn list_available_wifi_networks_async(
    on_done: impl FnOnce(Vec<WifiNetworkEntry>) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&WIFI_LIST_BUSY, move || {
        let _com = MtaComGuard::enter();
        on_done(list_available_wifi_networks());
    })
}

/// Checks if the single-flight Wi-Fi refresh guard is currently free (helper for tests).
#[cfg(test)]
pub(crate) fn try_acquire_wifi_refresh_guard()
-> Option<super::super::thread_pool::SingleFlightGuard<'static>> {
    super::super::thread_pool::SingleFlightGuard::try_acquire(&WIFI_REFRESH_BUSY)
}
