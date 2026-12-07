//! Pure-Rust Wi-Fi DTOs, link-state classification, security/auth enums, and PHY ranking.

use std::time::Duration;

use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_80211_SHARED_KEY, DOT11_AUTH_ALGO_OWE,
    DOT11_AUTH_ALGO_RSNA, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_TKIP, DOT11_CIPHER_ALGO_WEP,
    DOT11_CIPHER_ALGO_WEP40, DOT11_CIPHER_ALGO_WEP104,
};

/// Timeout before an uncompleted newly created Wi-Fi profile is auto-deleted (`25 s`).
pub const WIFI_CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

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
        let is_hex = |n: usize| key.len() == n && key.bytes().all(|b| b.is_ascii_hexdigit());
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

/// Asynchronous Wi-Fi ACM event pushed by [`super::WifiAcmWatcher`].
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

pub(super) fn phy_generation_rank(generation: &str) -> u8 {
    match generation {
        "Wi-Fi 7" => 5,
        "Wi-Fi 6" => 4,
        "Wi-Fi 5" => 3,
        "Wi-Fi 4" => 2,
        "802.11a/b/g" => 1,
        _ => 0,
    }
}

pub(super) fn phy_generation_name(phy_type: i32) -> &'static str {
    match phy_type {
        7 => "Wi-Fi 4",
        8 => "Wi-Fi 5",
        10 => "Wi-Fi 6",
        11 => "Wi-Fi 7",
        4..=6 => "802.11a/b/g",
        _ => "",
    }
}

pub(super) fn best_phy_generation_from_codes(codes: &[i32]) -> String {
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
