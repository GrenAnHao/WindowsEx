//! Unified Native Wifi (`wlanapi`) + WinRT `Radio` Wi-Fi service for `rune-mac-shell`.
//!
//! Consolidates ALL Wi-Fi functionality into a single source of truth (zero forked logic):
//! 1. Cached `WlanOpenHandle(2)` session with RAII `WlanCloseHandle` + stale-handle self-healing
//!    and generic [`WlanMemGuard<T>`] (`WlanFreeMemory`) for every Native Wifi heap buffer.
//! 2. Two-step Wi-Fi radio unlock: WinRT `Radio::RequestAccessAsync` -> `Radio::SetStateAsync`
//!    on MTA, automatically falling back to `WlanSetInterface(wlan_intf_opcode_radio_state)`.
//! 3. Win11 24H2+ Location-Permission-resilient 4-state network verdict
//!    ([`NetworkLinkState::Wifi`], [`NetworkLinkState::NoInternet`], [`NetworkLinkState::Cable`],
//!    [`NetworkLinkState::Offline`]) combining `WlanEnumInterfaces` + `WlanQueryInterface` +
//!    `GetNetworkConnectivityHint` (falling back to `q = 100` when 24H2 blocks `current_connection`).
//! 4. On-demand single-flight `WlanScan` (only when the Wi-Fi secondary panel opens), duplicate
//!    SSID merging (preserving strongest signal + saved profile + connected flag), and hidden
//!    SSID current-connection pinning at index `0`.
//! 5. Full `WLANProfile` XML v1 (Open / OWE / WEP / WPA / WPA2 / WPA3 + 802.1X PEAP-MSCHAPv2)
//!    carrying BOTH `<hex>` and XML-escaped `<name>`, camelCase `passPhrase` / `networkKey`,
//!    immediate zeroization (`.fill(0)`) of secret & XML buffers, ACM `connection_complete`
//!    notification watcher (`WlanRegisterNotification`), 25s timeout auto-cleanup, and
//!    automatic `WlanDeleteProfile` on wrong password / connection failure.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, compiler_fence};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::GetNetworkConnectivityHint;
use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_80211_SHARED_KEY, DOT11_AUTH_ALGO_OWE,
    DOT11_AUTH_ALGO_RSNA, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_TKIP, DOT11_CIPHER_ALGO_WEP,
    DOT11_CIPHER_ALGO_WEP40, DOT11_CIPHER_ALGO_WEP104, L2_NOTIFICATION_DATA,
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_NOTIFICATION_DATA,
    WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST, WLAN_NOTIFICATION_SOURCE_ACM,
    WLAN_NOTIFICATION_SOURCE_NONE, WLAN_OPCODE_VALUE_TYPE, WLAN_PHY_RADIO_STATE, WLAN_RADIO_STATE,
    WLAN_SET_EAPHOST_FLAGS, WlanCloseHandle, WlanConnect, WlanDeleteProfile, WlanDisconnect,
    WlanEnumInterfaces,
    WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle, WlanQueryInterface,
    WlanReasonCodeToString, WlanRegisterNotification, WlanScan, WlanSetInterface, WlanSetProfile,
    WlanSetProfileEapXmlUserData, dot11_BSS_type_infrastructure, dot11_radio_state_off,
    dot11_radio_state_on, wlan_connection_mode_profile, wlan_interface_state_connected,
    wlan_interface_state_not_ready, wlan_intf_opcode_current_connection,
    wlan_intf_opcode_radio_state, wlan_notification_acm_connection_complete,
    wlan_notification_acm_disconnected, wlan_notification_acm_interface_arrival,
    wlan_notification_acm_interface_removal, wlan_notification_acm_scan_complete,
    wlan_notification_acm_scan_fail,
};
use windows::Win32::Networking::WinSock::{
    NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintConstrainedInternetAccess,
    NetworkConnectivityLevelHintInternetAccess,
};
use windows::core::{GUID, PCWSTR};

use super::raii_handles::is_process_shutting_down;
use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

/// Timeout before an uncompleted newly created Wi-Fi profile is auto-deleted (`25 s`).
pub const WIFI_CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

/// Single-flight guard preventing Wi-Fi refresh/enumeration storms.
static WIFI_REFRESH_BUSY: AtomicBool = AtomicBool::new(false);
/// Single-flight guard preventing overlapping available-network enumerations.
static WIFI_LIST_BUSY: AtomicBool = AtomicBool::new(false);
/// Single-flight guard preventing overlapping `WlanScan` requests.
static WIFI_SCAN_BUSY: AtomicBool = AtomicBool::new(false);

/// Generic RAII wrapper for memory buffers allocated by Native Wifi (`WlanFreeMemory`).
pub struct WlanMemGuard<T>(pub *mut T);

impl<T> WlanMemGuard<T> {
    #[inline]
    pub fn as_ptr(&self) -> *const T {
        self.0
    }
}

impl<T> Drop for WlanMemGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WlanFreeMemory(self.0.cast::<c_void>());
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// RAII wrapper around a `WlanOpenHandle` client handle calling `WlanCloseHandle` on drop.
pub struct WlanClientHandle(HANDLE);

// SAFETY: Native Wifi client handles are process-global RPC handles safe across threads when
// synchronized via `Mutex`.
unsafe impl Send for WlanClientHandle {}

impl WlanClientHandle {
    /// Opens a Native Wifi v2.0 client session.
    pub fn open() -> Option<Self> {
        let mut negotiated_version = 0u32;
        let mut handle = HANDLE::default();
        let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated_version, &mut handle) };
        if rc == ERROR_SUCCESS.0 && !handle.is_invalid() && !handle.0.is_null() {
            Some(Self(handle))
        } else {
            None
        }
    }

    #[inline]
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WlanClientHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = WlanCloseHandle(self.0, None);
            }
            self.0 = HANDLE::default();
        }
    }
}

#[derive(Default)]
struct CachedWlanClient {
    handle: Option<WlanClientHandle>,
    retry_after: Option<Instant>,
}

static WLAN_CLIENT_CACHE: OnceLock<Mutex<CachedWlanClient>> = OnceLock::new();

fn with_cached_wlan_client<R>(mut f: impl FnMut(HANDLE) -> Result<R, u32>) -> Option<R> {
    let cache = WLAN_CLIENT_CACHE.get_or_init(|| Mutex::new(CachedWlanClient::default()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();

    if guard.handle.is_none() {
        if guard.retry_after.is_some_and(|until| now < until) {
            return None;
        }
        match WlanClientHandle::open() {
            Some(h) => {
                guard.retry_after = None;
                guard.handle = Some(h);
            }
            None => {
                guard.retry_after = Some(now + Duration::from_secs(10));
                return None;
            }
        }
    }

    let first_handle = guard.handle.as_ref()?.raw();
    match f(first_handle) {
        Ok(val) => Some(val),
        Err(_) => {
            // Handle may be stale (e.g., `wlansvc` restarted); drop and reopen once cleanly.
            guard.handle = None;
            match WlanClientHandle::open() {
                Some(h) => {
                    let raw = h.raw();
                    guard.retry_after = None;
                    guard.handle = Some(h);
                    f(raw).ok()
                }
                None => {
                    guard.retry_after = Some(now + Duration::from_secs(10));
                    None
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust DTOs (Zero `windows::*` Types in Public API)
// ---------------------------------------------------------------------------

/// Four-state MenuBar / Control Center network connectivity verdict compatible with
/// Windows 11 24H2+ (even when Location Services are disabled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkLinkState {
    /// Connected to Wi-Fi with Internet access (`0..=100` signal quality).
    Wifi(u8),
    /// Connected to Wi-Fi without Internet access (`0..=100` signal quality).
    NoInternet(u8),
    /// Online via Ethernet or non-Wi-Fi network adapter.
    Cable,
    /// No active network connectivity.
    #[default]
    Offline,
}

impl NetworkLinkState {
    /// Returns the number of lit Wi-Fi signal arcs (`1..=3`) for quality `q` (`0..=100`):
    /// `q >= 67 => 3`, `q >= 34 => 2`, else `1`.
    #[inline]
    pub const fn wifi_arcs_lit(q: u8) -> u8 {
        if q >= 67 {
            3
        } else if q >= 34 {
            2
        } else {
            1
        }
    }

    /// Returns `Some(1..=3)` when on Wi-Fi (`Wifi` or `NoInternet`), else `None`.
    #[inline]
    pub const fn arcs_lit(self) -> Option<u8> {
        match self {
            Self::Wifi(q) | Self::NoInternet(q) => Some(Self::wifi_arcs_lit(q)),
            Self::Cable | Self::Offline => None,
        }
    }

    /// Returns `true` when connected via Wi-Fi (with or without internet).
    #[inline]
    pub const fn is_wifi(self) -> bool {
        matches!(self, Self::Wifi(_) | Self::NoInternet(_))
    }

    /// Returns `true` when internet access is available (`Wifi` or `Cable`).
    #[inline]
    pub const fn has_internet(self) -> bool {
        matches!(self, Self::Wifi(_) | Self::Cable)
    }
}

/// Pure, unit-testable 4-state network classifier honoring the Win11 24H2 location-permission
/// degradation rule: if any WLAN interface reports `wlan_interface_state_connected` while
/// `WlanQueryInterface(current_connection)` fails (`current_conn_signal_quality == None`),
/// keep Wi-Fi state with fallback `q = 100` (3 bars) and NEVER misclassify as `Offline` or `Cable`.
#[inline]
pub const fn classify_network_link_state(
    wifi_connected_iface_seen: bool,
    current_conn_signal_quality: Option<u8>,
    has_internet: bool,
) -> NetworkLinkState {
    if wifi_connected_iface_seen {
        let q = match current_conn_signal_quality {
            Some(v) if v <= 100 => v,
            Some(_) => 100,
            None => 100,
        };
        if has_internet {
            NetworkLinkState::Wifi(q)
        } else {
            NetworkLinkState::NoInternet(q)
        }
    } else if has_internet {
        NetworkLinkState::Cable
    } else {
        NetworkLinkState::Offline
    }
}

/// Active Wi-Fi connection link details (when readable from `current_connection`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiConnectionDetails {
    pub ssid: String,
    pub raw_ssid: Vec<u8>,
    pub signal_quality: u8,
    pub rx_mbps: u32,
    pub tx_mbps: u32,
    pub phy_generation: String,
    pub security: Option<WifiSecurity>,
    pub enterprise: Option<WifiEnterpriseAuth>,
}

/// Live Wi-Fi adapter + 4-state connectivity summary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiSummarySnapshot {
    pub has_adapter: bool,
    pub software_radio_on: bool,
    pub hardware_radio_on: bool,
    pub link_state: NetworkLinkState,
    pub current: Option<WifiConnectionDetails>,
}

/// Security classification for personal/open Wi-Fi profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    Owe,
    Wep { shared: bool },
    Wpa { tkip: bool },
    Wpa2 { tkip: bool },
    Wpa3,
}

impl WifiSecurity {
    /// Maps Native Wifi auth/cipher codes into [`WifiSecurity`]. Returns `None` for 802.1X
    /// enterprise networks (see [`WifiEnterpriseAuth::from_dot11`]).
    pub fn from_dot11(secured: bool, auth: i32, cipher: i32) -> Option<Self> {
        let tkip = cipher == DOT11_CIPHER_ALGO_TKIP.0;
        let wep = cipher == DOT11_CIPHER_ALGO_WEP.0
            || cipher == DOT11_CIPHER_ALGO_WEP40.0
            || cipher == DOT11_CIPHER_ALGO_WEP104.0;
        if auth == DOT11_AUTH_ALGO_80211_OPEN.0 {
            if !secured {
                Some(Self::Open)
            } else if wep {
                Some(Self::Wep { shared: false })
            } else {
                None
            }
        } else if auth == DOT11_AUTH_ALGO_80211_SHARED_KEY.0 {
            Some(Self::Wep { shared: true })
        } else if auth == DOT11_AUTH_ALGO_OWE.0 {
            Some(Self::Owe)
        } else if auth == DOT11_AUTH_ALGO_WPA_PSK.0 {
            Some(Self::Wpa { tkip })
        } else if auth == DOT11_AUTH_ALGO_RSNA_PSK.0 {
            Some(Self::Wpa2 { tkip })
        } else if auth == DOT11_AUTH_ALGO_WPA3_SAE.0 {
            Some(Self::Wpa3)
        } else {
            None
        }
    }

    #[inline]
    pub const fn needs_key(self) -> bool {
        !matches!(self, Self::Open | Self::Owe)
    }

    /// `(authentication, encryption)` strings per Microsoft `WLANProfile` v1 schema.
    #[inline]
    pub const fn xml_auth_and_enc(self) -> (&'static str, &'static str) {
        match self {
            Self::Open => ("open", "none"),
            Self::Owe => ("OWE", "AES"),
            Self::Wep { shared: true } => ("shared", "WEP"),
            Self::Wep { shared: false } => ("open", "WEP"),
            Self::Wpa { tkip: true } => ("WPAPSK", "TKIP"),
            Self::Wpa { tkip: false } => ("WPAPSK", "AES"),
            Self::Wpa2 { tkip: true } => ("WPA2PSK", "TKIP"),
            Self::Wpa2 { tkip: false } => ("WPA2PSK", "AES"),
            Self::Wpa3 => ("WPA3SAE", "AES"),
        }
    }

    /// Pre-validates a Wi-Fi key locally before submitting to Windows and returns the exact
    /// `WLANProfile` `<keyType>` value (`""`, `"passPhrase"`, or `"networkKey"`).
    ///
    /// - `Open` / `Owe`: empty key (`""`)
    /// - `Wep`: 5 or 13 printable ASCII characters, or 10 / 26 hex digits -> `"networkKey"`
    /// - `Wpa` / `Wpa2` / `Wpa3`: 64 hex digits -> `"networkKey"`, OR `8..=63` printable ASCII
    ///   (`0x20..=0x7E`) -> `"passPhrase"` (strict camelCase, never `"passphrase"`)
    pub fn validate_key_type(self, key: &str) -> Result<&'static str, String> {
        let is_hex =
            |n: usize| key.len() == n && key.bytes().all(|b| b.is_ascii_hexdigit());
        let is_printable_ascii = || key.bytes().all(|b| (0x20..0x7F).contains(&b));
        match self {
            Self::Open | Self::Owe => {
                if key.is_empty() {
                    Ok("")
                } else {
                    Err("开放网络无需密码".to_string())
                }
            }
            Self::Wep { .. } => {
                if ((key.len() == 5 || key.len() == 13) && is_printable_ascii())
                    || is_hex(10)
                    || is_hex(26)
                {
                    Ok("networkKey")
                } else {
                    Err("WEP 密钥需为 5/13 位 ASCII 字符或 10/26 位十六进制数".to_string())
                }
            }
            Self::Wpa { .. } | Self::Wpa2 { .. } | Self::Wpa3 => {
                if is_hex(64) {
                    Ok("networkKey")
                } else if (8..=63).contains(&key.len()) && is_printable_ascii() {
                    Ok("passPhrase")
                } else {
                    Err("密码需为 8 至 63 位可见 ASCII 字符，或 64 位十六进制密钥".to_string())
                }
            }
        }
    }
}

/// Supported 802.1X enterprise authentication methods (`PEAP-MSCHAPv2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiEnterpriseAuth {
    Wpa,
    Wpa2,
}

impl WifiEnterpriseAuth {
    pub fn from_dot11(secured: bool, auth: i32) -> Option<Self> {
        if !secured {
            return None;
        }
        if auth == DOT11_AUTH_ALGO_RSNA.0 {
            Some(Self::Wpa2)
        } else if auth == DOT11_AUTH_ALGO_WPA.0 {
            Some(Self::Wpa)
        } else {
            None
        }
    }

    #[inline]
    pub const fn xml_auth(self) -> &'static str {
        match self {
            Self::Wpa => "WPA",
            Self::Wpa2 => "WPA2",
        }
    }

    #[inline]
    pub const fn xml_enc(self) -> &'static str {
        match self {
            Self::Wpa => "TKIP",
            Self::Wpa2 => "AES",
        }
    }
}

/// One deduplicated Wi-Fi network discovered across all adapters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetworkEntry {
    pub ssid: String,
    pub raw_ssid: Vec<u8>,
    pub signal_quality: u8,
    pub connected: bool,
    pub profile_name: Option<String>,
    pub secured: bool,
    pub security: Option<WifiSecurity>,
    pub enterprise: Option<WifiEnterpriseAuth>,
    /// Highest advertised Wi-Fi generation tag (e.g., `"Wi-Fi 7"`, `"Wi-Fi 6"`, `"Wi-Fi 5"`, `"Wi-Fi 4"`).
    pub phy_generation: String,
    /// Adapter GUID stored as raw 16-byte little-endian fields (`u128`) so no `windows::core::GUID`
    /// leaks into pure-Rust callers.
    pub adapter_guid_u128: u128,
}

/// Asynchronous Wi-Fi ACM event pushed by [`WifiAcmWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiAcmEvent {
    ScanComplete,
    ScanFailed,
    Disconnected,
    InterfaceChanged,
    ConnectionSucceeded {
        profile_name: String,
    },
    ConnectionFailed {
        profile_name: String,
        reason_code: u32,
        message: String,
        deleted_new_profile: bool,
    },
}

// ---------------------------------------------------------------------------
// Memory Zeroization & XML Generation
// ---------------------------------------------------------------------------

/// Immediately zeroes a byte slice in place with a compiler fence so the optimizer cannot elide it.
#[inline]
pub fn zeroize_bytes(buf: &mut [u8]) {
    buf.fill(0);
    compiler_fence(Ordering::SeqCst);
}

/// Immediately zeroes a UTF-16 buffer in place with a compiler fence so passwords never linger in memory.
#[inline]
pub fn zeroize_utf16(buf: &mut [u16]) {
    buf.fill(0);
    compiler_fence(Ordering::SeqCst);
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_ssid_hex_upper(raw_ssid: &[u8]) -> String {
    let mut hex = String::with_capacity(raw_ssid.len() * 2);
    for &b in raw_ssid {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02X}");
    }
    hex
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn utf16_slice_to_string(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

fn phy_generation_rank(generation: &str) -> u8 {
    match generation {
        "Wi-Fi 7" => 5,
        "Wi-Fi 6" => 4,
        "Wi-Fi 5" => 3,
        "Wi-Fi 4" => 2,
        "802.11a/b/g" => 1,
        _ => 0,
    }
}

fn phy_generation_name(phy_type: i32) -> &'static str {
    match phy_type {
        7 => "Wi-Fi 4",
        8 => "Wi-Fi 5",
        10 => "Wi-Fi 6",
        11 => "Wi-Fi 7",
        4..=6 => "802.11a/b/g",
        _ => "",
    }
}

fn best_phy_generation_from_codes(codes: &[i32]) -> String {
    let mut best = "";
    let mut best_rank = 0u8;
    for &code in codes {
        let name = phy_generation_name(code);
        let rank = phy_generation_rank(name);
        if rank > best_rank {
            best = name;
            best_rank = rank;
        }
    }
    best.to_string()
}

/// Generates a Microsoft `WLANProfile` v1 XML document containing BOTH `<hex>` (raw uppercase
/// SSID bytes) and XML-escaped `<name>`, with exact camelCase `<keyType>passPhrase</keyType>`
/// or `<keyType>networkKey</keyType>`.
pub fn build_personal_profile_xml(
    ssid: &str,
    raw_ssid: &[u8],
    sec: WifiSecurity,
    key: &str,
    hidden: bool,
) -> Result<String, String> {
    let key_type = sec.validate_key_type(key)?;
    let hex = encode_ssid_hex_upper(raw_ssid);
    let escaped_name = xml_escape(ssid);
    let (auth, enc) = sec.xml_auth_and_enc();
    let hidden_tag = if hidden {
        "<nonBroadcast>true</nonBroadcast>"
    } else {
        ""
    };
    let shared_key = if sec.needs_key() {
        let key_idx = if matches!(sec, WifiSecurity::Wep { .. }) {
            "<keyIndex>0</keyIndex>"
        } else {
            ""
        };
        format!(
            "<sharedKey><keyType>{key_type}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>{key_idx}",
            xml_escape(key)
        )
    } else {
        String::new()
    };

    Ok(format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{escaped_name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{escaped_name}</name></SSID>{hidden_tag}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption>{shared_key}</security></MSM></WLANProfile>"#
    ))
}

/// Builds a UTF-16 NUL-terminated personal `WLANProfile` XML buffer and **immediately zeroes**
/// `key_bytes` in place before returning. Callers MUST call [`zeroize_utf16`] on the returned
/// buffer immediately after passing it to `WlanSetProfile`.
pub fn build_personal_profile_xml_wide_and_wipe_key(
    ssid: &str,
    raw_ssid: &[u8],
    sec: WifiSecurity,
    key_bytes: &mut [u8],
    hidden: bool,
) -> Result<Vec<u16>, String> {
    let key_str = std::str::from_utf8(key_bytes)
        .map_err(|_| "密钥包含非法 UTF-8 字符".to_string())
        .map(str::to_string);
    let xml_res = match key_str {
        Ok(mut key_owned) => {
            let res = build_personal_profile_xml(ssid, raw_ssid, sec, &key_owned, hidden);
            unsafe {
                zeroize_bytes(key_owned.as_bytes_mut());
            }
            res
        }
        Err(e) => Err(e),
    };
    zeroize_bytes(key_bytes);

    let mut xml = xml_res?;
    let wide = to_wide_nul(&xml);
    unsafe {
        zeroize_bytes(xml.as_bytes_mut());
    }
    Ok(wide)
}

/// Builds an 802.1X Enterprise `WLANProfile` v1 XML document using PEAP (Type 25) + inner
/// MSCHAPv2 (Type 26) with `DisableUserPromptForServerValidation = true`.
pub fn build_eap_peap_profile_xml(
    ssid: &str,
    raw_ssid: &[u8],
    auth: WifiEnterpriseAuth,
    hidden: bool,
) -> String {
    let hex = encode_ssid_hex_upper(raw_ssid);
    let escaped_name = xml_escape(ssid);
    let auth_str = auth.xml_auth();
    let enc_str = auth.xml_enc();
    let hidden_tag = if hidden {
        "<nonBroadcast>true</nonBroadcast>"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{escaped_name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{escaped_name}</name></SSID>{hidden_tag}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth_str}</authentication><encryption>{enc_str}</encryption><useOneX>true</useOneX></authEncryption><OneX xmlns="http://www.microsoft.com/networking/OneX/v1"><authMode>user</authMode><EAPConfig><EapHostConfig xmlns="http://www.microsoft.com/provisioning/EapHostConfig" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Config xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1" xmlns:msPeap="http://www.microsoft.com/provisioning/MsPeapConnectionPropertiesV1" xmlns:msChapV2="http://www.microsoft.com/provisioning/MsChapV2ConnectionPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><msPeap:EapType><msPeap:ServerValidation><msPeap:DisableUserPromptForServerValidation>true</msPeap:DisableUserPromptForServerValidation><msPeap:ServerNames></msPeap:ServerNames></msPeap:ServerValidation><msPeap:FastReconnect>true</msPeap:FastReconnect><msPeap:InnerEapOptional>false</msPeap:InnerEapOptional><baseEap:Eap><baseEap:Type>26</baseEap:Type><msChapV2:EapType><msChapV2:UseWinLogonCredentials>false</msChapV2:UseWinLogonCredentials></msChapV2:EapType></baseEap:Eap><msPeap:EnableQuarantineChecks>false</msPeap:EnableQuarantineChecks><msPeap:RequireCryptoBinding>false</msPeap:RequireCryptoBinding><msPeap:PeapExtensions/></msPeap:EapType></baseEap:Eap></Config></EapHostConfig></EAPConfig></OneX></security></MSM></WLANProfile>"#
    )
}

/// Builds per-user 802.1X PEAP-MSCHAPv2 credentials XML, splitting `domain\user` automatically
/// and escaping every XML field.
pub fn build_eap_peap_user_xml(user: &str, password: &str) -> String {
    let (domain, username) = user.split_once('\\').unwrap_or(("", user));
    let d = xml_escape(domain);
    let u = xml_escape(username);
    let p = xml_escape(password);
    format!(
        r#"<?xml version="1.0"?><EapHostUserCredentials xmlns="http://www.microsoft.com/provisioning/EapHostUserCredentials" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapMethodUserCredentials"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Credentials xmlns:eapUser="http://www.microsoft.com/provisioning/EapUserPropertiesV1" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapUserPropertiesV1" xmlns:MsPeap="http://www.microsoft.com/provisioning/MsPeapUserPropertiesV1" xmlns:MsChapV2="http://www.microsoft.com/provisioning/MsChapV2UserPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><MsPeap:EapType><baseEap:Eap><baseEap:Type>26</baseEap:Type><MsChapV2:EapType><MsChapV2:Username>{u}</MsChapV2:Username><MsChapV2:Password>{p}</MsChapV2:Password><MsChapV2:LogonDomain>{d}</MsChapV2:LogonDomain></MsChapV2:EapType></baseEap:Eap></MsPeap:EapType></baseEap:Eap></Credentials></EapHostUserCredentials>"#
    )
}

/// Builds a UTF-16 NUL-terminated EAP user credentials XML buffer and immediately wipes
/// `password_bytes` in place.
pub fn build_eap_user_xml_wide_and_wipe_password(
    user: &str,
    password_bytes: &mut [u8],
) -> Result<Vec<u16>, String> {
    let pass_res = std::str::from_utf8(password_bytes)
        .map_err(|_| "密码包含非法 UTF-8 字符".to_string())
        .map(str::to_string);
    let xml_res = match pass_res {
        Ok(mut pass_owned) => {
            let xml = build_eap_peap_user_xml(user, &pass_owned);
            unsafe {
                zeroize_bytes(pass_owned.as_bytes_mut());
            }
            Ok(xml)
        }
        Err(e) => Err(e),
    };
    zeroize_bytes(password_bytes);

    let mut xml = xml_res?;
    let wide = to_wide_nul(&xml);
    unsafe {
        zeroize_bytes(xml.as_bytes_mut());
    }
    Ok(wide)
}

// ---------------------------------------------------------------------------
// Network List Deduplication & Hidden SSID Pinning (Pure, Testable)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Live Native Wifi & Internet Connectivity Queries
// ---------------------------------------------------------------------------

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
        let ifaces = unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };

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

// ---------------------------------------------------------------------------
// Two-Step Wi-Fi Radio Switch (WinRT Radio -> WLAN Software Fallback)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Connect, Disconnect, Forget, Wrong-Password Auto-Cleanup & ACM Watcher
// ---------------------------------------------------------------------------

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

fn pick_adapter_guid(handle: HANDLE, preferred_guid: Option<u128>) -> Option<GUID> {
    let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
    if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
        if !list_ptr.is_null() {
            let _g = WlanMemGuard(list_ptr);
        }
        return None;
    }
    let _list_guard = WlanMemGuard(list_ptr);
    let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
    if count == 0 {
        return None;
    }
    let ifaces = unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };
    if let Some(pref) = preferred_guid
        && let Some(found) = ifaces.iter().find(|i| i.InterfaceGuid.to_u128() == pref)
    {
        return Some(found.InterfaceGuid);
    }
    Some(ifaces[0].InterfaceGuid)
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
            if unsafe { WlanDeleteProfile(handle, &ifc.InterfaceGuid, PCWSTR(wide_profile.as_ptr()), None) }
                == ERROR_SUCCESS.0
            {
                any_ok = true;
            }
        }
        if any_ok { Ok(()) } else { Err(1) }
    })
    .is_some()
}

#[derive(Debug, Clone)]
struct PendingNewProfile {
    profile_name: String,
    generation: u64,
}

static PENDING_NEW_PROFILE: OnceLock<Mutex<Option<PendingNewProfile>>> = OnceLock::new();
static PENDING_GEN_COUNTER: AtomicU64 = AtomicU64::new(0);

fn pending_new_profile_slot() -> &'static Mutex<Option<PendingNewProfile>> {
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

// ---------------------------------------------------------------------------
// Event-Driven ACM Notification Watcher (`WlanRegisterNotification`)
// ---------------------------------------------------------------------------

struct WifiAcmCallbackCtx {
    stopped: Arc<AtomicBool>,
    emit: Arc<dyn Fn(WifiAcmEvent) + Send + Sync>,
}

unsafe extern "system" fn wlan_acm_notification_cb(
    data: *mut L2_NOTIFICATION_DATA,
    context: *mut c_void,
) {
    if data.is_null() || context.is_null() || is_process_shutting_down() {
        return;
    }
    let ctx = unsafe { &*(context as *const WifiAcmCallbackCtx) };
    if ctx.stopped.load(Ordering::Acquire) {
        return;
    }
    let notif = unsafe { &*data };
    if notif.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
        return;
    }

    let code = notif.NotificationCode as i32;
    let emit = Arc::clone(&ctx.emit);
    let stopped = Arc::clone(&ctx.stopped);

    if code == wlan_notification_acm_connection_complete.0
        && !notif.pData.is_null()
        && (notif.dwDataSize as usize) >= size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
    {
        let conn = unsafe { &*(notif.pData as *const WLAN_CONNECTION_NOTIFICATION_DATA) };
        let reason_code = conn.wlanReasonCode;
        let profile_name = utf16_slice_to_string(&conn.strProfileName);

        // Dispatch onto MTA pool so we never call `WlanDeleteProfile` inside the WLAN RPC callback.
        submit_mta(move || {
            if stopped.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let matched_pending = {
                let mut guard = pending_new_profile_slot()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if guard
                    .as_ref()
                    .is_some_and(|p| p.profile_name == profile_name)
                {
                    guard.take().is_some()
                } else {
                    false
                }
            };

            if reason_code == 0 {
                (emit)(WifiAcmEvent::ConnectionSucceeded { profile_name });
            } else {
                let deleted = if matched_pending {
                    forget_wifi_profile(&profile_name)
                } else {
                    false
                };
                let reason_text = format_wlan_reason(reason_code);
                let message = if deleted {
                    format!("连接“{profile_name}”失败（密码可能不正确）：{reason_text}")
                } else {
                    format!("连接“{profile_name}”失败：{reason_text}")
                };
                (emit)(WifiAcmEvent::ConnectionFailed {
                    profile_name,
                    reason_code,
                    message,
                    deleted_new_profile: deleted,
                });
            }
        });
        return;
    }

    let simple_evt = if code == wlan_notification_acm_scan_complete.0 {
        Some(WifiAcmEvent::ScanComplete)
    } else if code == wlan_notification_acm_scan_fail.0 {
        Some(WifiAcmEvent::ScanFailed)
    } else if code == wlan_notification_acm_disconnected.0 {
        Some(WifiAcmEvent::Disconnected)
    } else if code == wlan_notification_acm_interface_arrival.0
        || code == wlan_notification_acm_interface_removal.0
    {
        Some(WifiAcmEvent::InterfaceChanged)
    } else {
        None
    };

    if let Some(ev) = simple_evt {
        submit_mta(move || {
            if !stopped.load(Ordering::Acquire) && !is_process_shutting_down() {
                (emit)(ev);
            }
        });
    }
}

/// RAII watcher subscribed to `WlanRegisterNotification(WLAN_NOTIFICATION_SOURCE_ACM)`.
///
/// Unregisters and closes its dedicated `WlanOpenHandle` cleanly on drop without blocking UI.
pub struct WifiAcmWatcher {
    stopped: Arc<AtomicBool>,
    state: Arc<Mutex<Option<(WlanClientHandle, usize)>>>,
}

impl WifiAcmWatcher {
    pub fn start(emit: Arc<dyn Fn(WifiAcmEvent) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let state: Arc<Mutex<Option<(WlanClientHandle, usize)>>> = Arc::new(Mutex::new(None));

        let stopped_c = Arc::clone(&stopped);
        let state_c = Arc::clone(&state);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let Some(handle) = WlanClientHandle::open() else {
                return;
            };
            let ctx_box = Box::new(WifiAcmCallbackCtx {
                stopped: Arc::clone(&stopped_c),
                emit,
            });
            let ctx_ptr = Box::into_raw(ctx_box);
            let mut prev_source = 0u32;
            let rc = unsafe {
                WlanRegisterNotification(
                    handle.raw(),
                    WLAN_NOTIFICATION_SOURCE_ACM,
                    false,
                    Some(wlan_acm_notification_cb),
                    Some(ctx_ptr.cast::<c_void>()),
                    None,
                    Some(&mut prev_source),
                )
            };
            if rc != ERROR_SUCCESS.0 {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                return;
            }

            let abandoned = {
                let mut guard = state_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    Some((handle, ctx_ptr as usize))
                } else {
                    *guard = Some((handle, ctx_ptr as usize));
                    None
                }
            };
            if let Some((stale_h, stale_ctx)) = abandoned {
                unregister_acm_watcher(stale_h, stale_ctx);
            }
        });

        Self { stopped, state }
    }
}

fn unregister_acm_watcher(handle: WlanClientHandle, ctx_addr: usize) {
    if !is_process_shutting_down() {
        let mut prev_source = 0u32;
        unsafe {
            let _ = WlanRegisterNotification(
                handle.raw(),
                WLAN_NOTIFICATION_SOURCE_NONE,
                false,
                None,
                None,
                None,
                Some(&mut prev_source),
            );
        }
    }
    drop(handle);
    if ctx_addr != 0 && !is_process_shutting_down() {
        unsafe {
            drop(Box::from_raw(ctx_addr as *mut WifiAcmCallbackCtx));
        }
    }
}

impl Drop for WifiAcmWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let state = Arc::clone(&self.state);
        submit_mta(move || {
            let taken = state.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((handle, ctx_addr)) = taken {
                unregister_acm_watcher(handle, ctx_addr);
            }
        });
    }
}

/// Checks if the single-flight Wi-Fi refresh guard is currently free (helper for tests).
#[cfg(test)]
pub(crate) fn try_acquire_wifi_refresh_guard() -> Option<super::thread_pool::SingleFlightGuard<'static>> {
    super::thread_pool::SingleFlightGuard::try_acquire(&WIFI_REFRESH_BUSY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_xml_writes_hex_and_escaped_name_camel_case_passphrase_and_wipes_buffers() {
        // 1. SSID with spaces, XML special chars & Emoji UTF-8 bytes
        let ssid = "Café <My & \"WiFi\"> 🚀";
        let raw_ssid = ssid.as_bytes();
        let expected_hex: String = raw_ssid.iter().map(|b| format!("{b:02X}")).collect();

        let mut secret_buf = b"P@ss<&>Word2026".to_vec();
        let mut xml_wide = build_personal_profile_xml_wide_and_wipe_key(
            ssid,
            raw_ssid,
            WifiSecurity::Wpa2 { tkip: false },
            &mut secret_buf,
            true,
        )
        .expect("WPA2 profile XML should build");

        // Secret input buffer MUST be completely wiped to 0x00 immediately after XML generation.
        assert!(
            secret_buf.iter().all(|&b| b == 0),
            "password buffer must be completely zeroed after XML build"
        );

        let xml = utf16_slice_to_string(&xml_wide);
        assert!(
            xml.contains(&format!("<hex>{expected_hex}</hex>")),
            "XML must contain exact uppercase <hex>: {xml}"
        );
        assert!(
            xml.contains("<name>Café &lt;My &amp; &quot;WiFi&quot;&gt; 🚀</name>"),
            "XML must contain escaped <name>: {xml}"
        );
        assert!(
            xml.contains("<keyType>passPhrase</keyType>"),
            "WPA2 passphrase MUST use exact camelCase passPhrase: {xml}"
        );
        assert!(
            !xml.contains("<keyType>passphrase</keyType>"),
            "lowercase 'passphrase' is strictly forbidden"
        );
        assert!(
            xml.contains("<keyMaterial>P@ss&lt;&amp;&gt;Word2026</keyMaterial>"),
            "keyMaterial must be XML-escaped"
        );
        assert!(xml.contains("<nonBroadcast>true</nonBroadcast>"));

        // Zeroize UTF-16 XML buffer and assert every element is zeroed.
        zeroize_utf16(&mut xml_wide);
        assert!(
            xml_wide.iter().all(|&w| w == 0),
            "UTF-16 XML buffer must be completely zeroed after WlanSetProfile"
        );

        // 2. WPA3 passphrase uses camelCase passPhrase; 64-hex key uses networkKey.
        let wpa3_xml = build_personal_profile_xml(
            "Studio5G",
            b"Studio5G",
            WifiSecurity::Wpa3,
            "MyStrongPass123",
            false,
        )
        .expect("WPA3 passphrase valid");
        assert!(wpa3_xml.contains("<authentication>WPA3SAE</authentication>"));
        assert!(wpa3_xml.contains("<keyType>passPhrase</keyType>"));

        let hex64 = "a1b2c3d4".repeat(8);
        let hex_xml = build_personal_profile_xml(
            "HexNet",
            b"HexNet",
            WifiSecurity::Wpa2 { tkip: false },
            &hex64,
            false,
        )
        .expect("64-char hex networkKey valid");
        assert!(hex_xml.contains("<keyType>networkKey</keyType>"));
        let wpa3_hex_xml =
            build_personal_profile_xml("HexNet3", b"HexNet3", WifiSecurity::Wpa3, &hex64, false)
                .expect("WPA3 64-char hex networkKey valid");
        assert!(wpa3_hex_xml.contains("<keyType>networkKey</keyType>"));

        // Invalid keys rejected locally before touching Windows.
        assert!(
            WifiSecurity::Wpa2 { tkip: false }
                .validate_key_type("short7!")
                .is_err()
        );
        assert!(
            WifiSecurity::Wpa2 { tkip: false }
                .validate_key_type("非ASCII密码123")
                .is_err()
        );
        assert_eq!(WifiSecurity::Open.validate_key_type(""), Ok(""));
        assert_eq!(WifiSecurity::Owe.validate_key_type(""), Ok(""));

        // 3. 802.1X PEAP-MSCHAPv2 XML & credential buffer zeroization
        let eap_profile = build_eap_peap_profile_xml("CorpWiFi", b"CorpWiFi", WifiEnterpriseAuth::Wpa2, false);
        assert!(eap_profile.contains("<useOneX>true</useOneX>"));
        assert!(eap_profile.contains("<eapCommon:Type>25</eapCommon:Type>"));
        assert!(eap_profile.contains("<baseEap:Type>26</baseEap:Type>"));
        assert!(eap_profile.contains("<msPeap:DisableUserPromptForServerValidation>true</msPeap:DisableUserPromptForServerValidation>"));
        assert!(eap_profile.contains("<hex>436F727057694669</hex>"));

        let mut eap_pass = b"Secret&Pass<1>".to_vec();
        let mut eap_creds_wide =
            build_eap_user_xml_wide_and_wipe_password(r"ACME\alice<1>", &mut eap_pass)
                .expect("EAP creds XML");
        assert!(eap_pass.iter().all(|&b| b == 0));
        let eap_creds = utf16_slice_to_string(&eap_creds_wide);
        assert!(eap_creds.contains("<MsChapV2:LogonDomain>ACME</MsChapV2:LogonDomain>"));
        assert!(eap_creds.contains("<MsChapV2:Username>alice&lt;1&gt;</MsChapV2:Username>"));
        assert!(eap_creds.contains("<MsChapV2:Password>Secret&amp;Pass&lt;1&gt;</MsChapV2:Password>"));
        zeroize_utf16(&mut eap_creds_wide);
        assert!(eap_creds_wide.iter().all(|&w| w == 0));
    }

    #[test]
    fn win11_24h2_location_denied_keeps_wifi_100_never_offline_or_cable() {
        // Simulate Win11 24H2+ where WlanEnumInterfaces sees `wlan_interface_state_connected`,
        // WlanQueryInterface(current_connection) fails with ERROR_ACCESS_DENIED (None), and
        // GetNetworkConnectivityHint reports internet access -> MUST be Wifi(100) (3 bars)!
        let degraded = classify_network_link_state(true, None, true);
        assert_eq!(degraded, NetworkLinkState::Wifi(100));
        assert_eq!(degraded.arcs_lit(), Some(3));
        assert_ne!(degraded, NetworkLinkState::Offline);
        assert_ne!(degraded, NetworkLinkState::Cable);

        // Connected Wi-Fi without location permission AND without internet -> NoInternet(100)
        assert_eq!(
            classify_network_link_state(true, None, false),
            NetworkLinkState::NoInternet(100)
        );

        // Exact arc thresholds: >=67 => 3, >=34 => 2, <34 => 1
        assert_eq!(NetworkLinkState::wifi_arcs_lit(100), 3);
        assert_eq!(NetworkLinkState::wifi_arcs_lit(67), 3);
        assert_eq!(NetworkLinkState::wifi_arcs_lit(66), 2);
        assert_eq!(NetworkLinkState::wifi_arcs_lit(34), 2);
        assert_eq!(NetworkLinkState::wifi_arcs_lit(33), 1);
        assert_eq!(NetworkLinkState::wifi_arcs_lit(0), 1);

        // Ethernet vs Offline when no Wi-Fi interface is connected
        assert_eq!(
            classify_network_link_state(false, None, true),
            NetworkLinkState::Cable
        );
        assert_eq!(
            classify_network_link_state(false, None, false),
            NetworkLinkState::Offline
        );
    }

    #[test]
    fn scan_merge_dedups_saved_records_and_pins_hidden_connected_ssid_at_top() {
        let mk = |ssid: &str, q: u8, connected: bool, profile: Option<&str>| WifiNetworkEntry {
            ssid: ssid.to_string(),
            raw_ssid: ssid.as_bytes().to_vec(),
            signal_quality: q,
            connected,
            profile_name: profile.map(str::to_string),
            secured: true,
            security: Some(WifiSecurity::Wpa2 { tkip: false }),
            enterprise: None,
            phy_generation: "Wi-Fi 6".to_string(),
            adapter_guid_u128: 1,
        };

        let raw = vec![
            mk("Home5G", 45, false, Some("Home5G")),
            mk("Home5G", 88, false, None),
            mk("", 99, false, None),
            mk("Office", 72, false, None),
        ];
        let hidden_conn = WifiConnectionDetails {
            ssid: "HiddenLab".to_string(),
            raw_ssid: b"HiddenLab".to_vec(),
            signal_quality: 61,
            rx_mbps: 866,
            tx_mbps: 866,
            phy_generation: "Wi-Fi 6".to_string(),
            security: Some(WifiSecurity::Wpa3),
            enterprise: None,
        };

        let merged = merge_and_sort_wifi_networks(raw, Some((&hidden_conn, 42)));
        assert_eq!(merged.len(), 3);
        // Hidden connected network pinned first
        assert_eq!(merged[0].ssid, "HiddenLab");
        assert!(merged[0].connected);
        assert_eq!(merged[0].signal_quality, 61);
        // Home5G merged with max signal (88) AND retained saved profile
        assert_eq!(merged[1].ssid, "Home5G");
        assert_eq!(merged[1].signal_quality, 88);
        assert_eq!(merged[1].profile_name.as_deref(), Some("Home5G"));
        assert_eq!(merged[2].ssid, "Office");
    }

    #[test]
    fn live_wifi_summary_and_single_flight_are_safe() {
        let g = try_acquire_wifi_refresh_guard().expect("acquire wifi guard");
        assert!(try_acquire_wifi_refresh_guard().is_none());
        drop(g);
        let _summary = read_wifi_summary();
    }
}
