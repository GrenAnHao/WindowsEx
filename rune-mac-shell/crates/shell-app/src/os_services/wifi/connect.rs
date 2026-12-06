//! Wi-Fi connection, disconnection, profile deletion, and 25-second wrong-password auto-cleanup.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST, WLAN_SET_EAPHOST_FLAGS, WlanConnect,
    WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces, WlanReasonCodeToString, WlanSetProfile,
    WlanSetProfileEapXmlUserData, dot11_BSS_type_infrastructure, wlan_connection_mode_profile,
};
use windows::core::PCWSTR;

use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::submit_mta;
use super::client::{
    WlanMemGuard, pick_adapter_guid, to_wide_nul, utf16_slice_to_string, with_cached_wlan_client,
};
use super::profile_xml::{
    build_eap_peap_profile_xml, build_eap_user_xml_wide_and_wipe_password,
    build_personal_profile_xml_wide_and_wipe_key, zeroize_utf16,
};
use super::scan::read_wifi_summary;
use super::types::{WIFI_CONNECT_TIMEOUT, WifiAcmEvent, WifiEnterpriseAuth, WifiSecurity};

/// Translates a Windows WLAN reason code into a localized OS description via `WlanReasonCodeToString`.
pub fn format_wlan_reason(reason_code: u32) -> String {
    let buf = [0u16; 512];
    let rc = unsafe { WlanReasonCodeToString(reason_code, &buf, None) };
    if rc == ERROR_SUCCESS.0 {
        let text = utf16_slice_to_string(&buf).trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    format!("WLAN 错误代码 0x{reason_code:X}")
}

/// Connects to an already-saved Wi-Fi profile by name.
pub fn connect_saved_wifi_profile(profile_name: &str, adapter_guid: Option<u128>) -> bool {
    let wide_profile = to_wide_nul(profile_name);
    with_cached_wlan_client(|handle| {
        let Some(guid) = pick_adapter_guid(handle, adapter_guid) else {
            return Err(1);
        };
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(wide_profile.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        let rc = unsafe { WlanConnect(handle, &guid, &params, None) };
        if rc == ERROR_SUCCESS.0 { Ok(()) } else { Err(rc) }
    })
    .is_some()
}

/// Disconnects all active Wi-Fi adapters (`WlanDisconnect`).
pub fn disconnect_wifi() -> bool {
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
        let mut any_ok = false;
        for ifc in ifaces {
            if unsafe { WlanDisconnect(handle, &ifc.InterfaceGuid, None) } == ERROR_SUCCESS.0 {
                any_ok = true;
            }
        }
        if any_ok { Ok(()) } else { Err(1) }
    })
    .is_some()
}

/// Deletes a saved Wi-Fi profile across all adapters (`WlanDeleteProfile`).
pub fn forget_wifi_profile(profile_name: &str) -> bool {
    let wide_profile = to_wide_nul(profile_name);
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
        let mut any_ok = false;
        for ifc in ifaces {
            if unsafe {
                WlanDeleteProfile(
                    handle,
                    &ifc.InterfaceGuid,
                    PCWSTR(wide_profile.as_ptr()),
                    None,
                )
            } == ERROR_SUCCESS.0
            {
                any_ok = true;
            }
        }
        if any_ok { Ok(()) } else { Err(1) }
    })
    .is_some()
}

#[derive(Debug, Clone)]
pub(super) struct PendingNewProfile {
    pub(super) profile_name: String,
    pub(super) generation: u64,
}

static PENDING_NEW_PROFILE: OnceLock<Mutex<Option<PendingNewProfile>>> = OnceLock::new();
static PENDING_GEN_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) fn pending_new_profile_slot() -> &'static Mutex<Option<PendingNewProfile>> {
    PENDING_NEW_PROFILE.get_or_init(|| Mutex::new(None))
}

fn arm_pending_new_profile(
    profile_name: String,
    on_timeout_deleted: Option<Arc<dyn Fn(WifiAcmEvent) + Send + Sync>>,
) {
    let generation = PENDING_GEN_COUNTER.fetch_add(1, Ordering::AcqRel) + 1;
    {
        let mut guard = pending_new_profile_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(PendingNewProfile {
            profile_name: profile_name.clone(),
            generation,
        });
    }

    // 25s timeout auto-cleanup: if connection never completes for this newly created profile,
    // delete it so a wrong password never blocks subsequent password prompts.
    submit_mta(move || {
        std::thread::sleep(WIFI_CONNECT_TIMEOUT);
        if is_process_shutting_down() {
            return;
        }
        let timed_out_profile = {
            let mut guard = pending_new_profile_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard
                .as_ref()
                .is_some_and(|p| p.generation == generation && p.profile_name == profile_name)
            {
                guard.take()
            } else {
                None
            }
        };
        if let Some(pending) = timed_out_profile {
            let summary = read_wifi_summary();
            let already_connected = summary
                .current
                .as_ref()
                .is_some_and(|c| c.ssid == pending.profile_name);
            if !already_connected {
                let deleted = forget_wifi_profile(&pending.profile_name);
                if let Some(cb) = on_timeout_deleted {
                    cb(WifiAcmEvent::ConnectionFailed {
                        profile_name: pending.profile_name.clone(),
                        reason_code: 0,
                        message: format!("连接“{}”超时，请检查密码后重试", pending.profile_name),
                        deleted_new_profile: deleted,
                    });
                }
            }
        }
    });
}

/// Saves a personal/open `WLANProfile` XML (immediately wiping both password and XML buffers),
/// starts `WlanConnect`, and arms wrong-password auto-deletion on immediate failure, ACM failure,
/// or 25-second timeout.
pub fn add_and_connect_personal_wifi(
    ssid: &str,
    raw_ssid: &[u8],
    sec: WifiSecurity,
    key_bytes: &mut [u8],
    hidden: bool,
    adapter_guid: Option<u128>,
    on_timeout_event: Option<Arc<dyn Fn(WifiAcmEvent) + Send + Sync>>,
) -> Result<String, String> {
    let mut xml_wide =
        build_personal_profile_xml_wide_and_wipe_key(ssid, raw_ssid, sec, key_bytes, hidden)?;

    let mut set_rc = 0u32;
    let mut reason_code = 0u32;
    let mut chosen_guid: Option<u128> = None;

    let set_ok = with_cached_wlan_client(|handle| {
        let Some(guid) = pick_adapter_guid(handle, adapter_guid) else {
            return Err(u32::MAX);
        };
        chosen_guid = Some(guid.to_u128());
        let rc = unsafe {
            WlanSetProfile(
                handle,
                &guid,
                0,
                PCWSTR(xml_wide.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason_code,
            )
        };
        set_rc = rc;
        if rc == ERROR_SUCCESS.0 { Ok(()) } else { Err(rc) }
    })
    .is_some();

    // Immediately erase the XML UTF-16 buffer containing the plaintext passphrase.
    zeroize_utf16(&mut xml_wide);

    if !set_ok {
        if set_rc == ERROR_ACCESS_DENIED.0 {
            return Err("Windows 组策略拒绝保存此网络配置".to_string());
        }
        if chosen_guid.is_none() {
            return Err("未找到可用的 Wi-Fi 无线网卡".to_string());
        }
        return Err(format!("无法保存网络配置：{}", format_wlan_reason(reason_code)));
    }

    if !connect_saved_wifi_profile(ssid, chosen_guid) {
        let _ = forget_wifi_profile(ssid);
        return Err("无法启动 Wi-Fi 连接，已清理临时配置".to_string());
    }

    arm_pending_new_profile(ssid.to_string(), on_timeout_event);
    Ok(ssid.to_string())
}

/// Saves an 802.1X Enterprise (`PEAP-MSCHAPv2`) `WLANProfile` + per-user credentials (wiping
/// both password and credentials XML buffers immediately), starts `WlanConnect`, and cleans up
/// automatically on failure or 25s timeout.
#[allow(clippy::too_many_arguments)]
pub fn add_and_connect_enterprise_wifi(
    ssid: &str,
    raw_ssid: &[u8],
    auth: WifiEnterpriseAuth,
    user: &str,
    password_bytes: &mut [u8],
    hidden: bool,
    adapter_guid: Option<u128>,
    on_timeout_event: Option<Arc<dyn Fn(WifiAcmEvent) + Send + Sync>>,
) -> Result<String, String> {
    let profile_xml_wide = to_wide_nul(&build_eap_peap_profile_xml(ssid, raw_ssid, auth, hidden));
    let mut creds_xml_wide = build_eap_user_xml_wide_and_wipe_password(user, password_bytes)?;
    let ssid_wide = to_wide_nul(ssid);

    let mut set_rc = 0u32;
    let mut creds_rc = 0u32;
    let mut reason_code = 0u32;
    let mut chosen_guid: Option<u128> = None;

    let saved = with_cached_wlan_client(|handle| {
        let Some(guid) = pick_adapter_guid(handle, adapter_guid) else {
            return Err(u32::MAX);
        };
        chosen_guid = Some(guid.to_u128());
        let rc = unsafe {
            WlanSetProfile(
                handle,
                &guid,
                0,
                PCWSTR(profile_xml_wide.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason_code,
            )
        };
        set_rc = rc;
        if rc != ERROR_SUCCESS.0 {
            return Err(rc);
        }
        let crc = unsafe {
            WlanSetProfileEapXmlUserData(
                handle,
                &guid,
                PCWSTR(ssid_wide.as_ptr()),
                WLAN_SET_EAPHOST_FLAGS(0),
                PCWSTR(creds_xml_wide.as_ptr()),
                None,
            )
        };
        creds_rc = crc;
        if crc == ERROR_SUCCESS.0 {
            Ok(())
        } else {
            Err(crc)
        }
    })
    .is_some();

    // Immediately erase credentials XML containing the user's password.
    zeroize_utf16(&mut creds_xml_wide);

    if !saved {
        if set_rc != ERROR_SUCCESS.0 {
            if set_rc == ERROR_ACCESS_DENIED.0 {
                return Err("Windows 组策略拒绝保存企业网络配置".to_string());
            }
            if chosen_guid.is_none() {
                return Err("未找到可用的 Wi-Fi 无线网卡".to_string());
            }
            return Err(format!("企业网络配置被拒绝：{}", format_wlan_reason(reason_code)));
        }
        let _ = forget_wifi_profile(ssid);
        return Err(format!("保存企业账号凭据失败：{}", format_wlan_reason(creds_rc)));
    }

    if !connect_saved_wifi_profile(ssid, chosen_guid) {
        let _ = forget_wifi_profile(ssid);
        return Err("无法启动企业 Wi-Fi 连接，已清理临时配置".to_string());
    }

    arm_pending_new_profile(ssid.to_string(), on_timeout_event);
    Ok(ssid.to_string())
}
