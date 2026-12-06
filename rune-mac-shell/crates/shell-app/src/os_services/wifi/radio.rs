//! Two-step Wi-Fi radio switch (WinRT `Radio` -> `WlanSetInterface` fallback).

use std::ffi::c_void;
use std::mem::size_of;

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_INTERFACE_INFO_LIST, WLAN_PHY_RADIO_STATE, WlanEnumInterfaces, WlanSetInterface,
    dot11_radio_state_off, dot11_radio_state_on, wlan_intf_opcode_radio_state,
};

use super::super::thread_pool::{MtaComGuard, submit_mta};
use super::client::{WlanMemGuard, with_cached_wlan_client};
use super::scan::read_wifi_summary;
use super::types::WifiSummarySnapshot;

fn set_wifi_radio_winrt_on_mta(enable: bool) -> Result<(), String> {
    let _com = MtaComGuard::enter();
    let access = Radio::RequestAccessAsync()
        .map_err(|e| format!("Radio::RequestAccessAsync failed: {e}"))?
        .join()
        .map_err(|e| format!("Radio::RequestAccessAsync join failed: {e}"))?;
    if access != RadioAccessStatus::Allowed {
        return Err(format!("Radio access status denied: {access:?}"));
    }

    let radios = Radio::GetRadiosAsync()
        .map_err(|e| format!("Radio::GetRadiosAsync failed: {e}"))?
        .join()
        .map_err(|e| format!("Radio::GetRadiosAsync join failed: {e}"))?;

    let target_state = if enable {
        RadioState::On
    } else {
        RadioState::Off
    };

    let count = radios.Size().unwrap_or(0);
    let mut matched = false;
    let mut all_allowed = true;

    for idx in 0..count {
        let Ok(radio) = radios.GetAt(idx) else {
            continue;
        };
        if radio.Kind().ok() != Some(RadioKind::WiFi) {
            continue;
        }
        matched = true;
        let ok = radio
            .SetStateAsync(target_state)
            .ok()
            .and_then(|op| op.join().ok())
            .is_some_and(|st| st == RadioAccessStatus::Allowed);
        if !ok {
            all_allowed = false;
        }
    }

    if !matched {
        return Err("No WinRT Wi-Fi radio found".to_string());
    }
    if !all_allowed {
        return Err("WinRT Wi-Fi Radio::SetStateAsync was not Allowed".to_string());
    }
    Ok(())
}

fn set_wifi_radio_wlan_fallback(enable: bool) -> Result<(), String> {
    let target_sw = if enable {
        dot11_radio_state_on
    } else {
        dot11_radio_state_off
    };
    let res = with_cached_wlan_client(|handle| {
        let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
        if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
            return Err(rc);
        }
        let _list_guard = WlanMemGuard(list_ptr);
        let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
        if count == 0 {
            return Err(1);
        }
        let ifaces =
            unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };

        let phy_state = WLAN_PHY_RADIO_STATE {
            dwPhyIndex: 0,
            dot11SoftwareRadioState: target_sw,
            dot11HardwareRadioState: dot11_radio_state_on,
        };
        let mut any_ok = false;
        for ifc in ifaces {
            let set_rc = unsafe {
                WlanSetInterface(
                    handle,
                    &ifc.InterfaceGuid,
                    wlan_intf_opcode_radio_state,
                    size_of::<WLAN_PHY_RADIO_STATE>() as u32,
                    (&phy_state as *const WLAN_PHY_RADIO_STATE).cast::<c_void>(),
                    None,
                )
            };
            if set_rc == ERROR_SUCCESS.0 {
                any_ok = true;
            }
        }
        if any_ok { Ok(()) } else { Err(1) }
    });

    if res.is_some() {
        Ok(())
    } else {
        Err("WlanSetInterface(radio_state) fallback failed".to_string())
    }
}

/// Two-step Wi-Fi radio unlock:
/// 1. WinRT `Radio::RequestAccessAsync` -> `Radio::GetRadiosAsync` -> `RadioKind::WiFi` `SetStateAsync`.
/// 2. Automatic fallback to `WlanSetInterface(wlan_intf_opcode_radio_state)` when WinRT returns
///    access denied or no Wi-Fi `Radio` object.
pub fn set_wifi_radio_enabled_on_mta(enable: bool) -> Result<(), String> {
    let _com = MtaComGuard::enter();
    if set_wifi_radio_winrt_on_mta(enable).is_ok() {
        return Ok(());
    }
    set_wifi_radio_wlan_fallback(enable)
}

/// Callback fired after an asynchronous Wi-Fi radio toggle reconciles live hardware state.
pub type WifiRadioReconciledCallback =
    Box<dyn FnOnce(Result<(), String>, WifiSummarySnapshot) + Send>;

/// Runs the two-step Wi-Fi radio toggle asynchronously on the MTA thread pool and then invokes
/// `on_reconciled` with a fresh real hardware [`WifiSummarySnapshot`].
pub fn set_wifi_radio_enabled_async(
    enable: bool,
    on_reconciled: Option<WifiRadioReconciledCallback>,
) {
    submit_mta(move || {
        let result = set_wifi_radio_enabled_on_mta(enable);
        let summary = read_wifi_summary();
        if let Some(cb) = on_reconciled {
            cb(result, summary);
        }
    });
}
