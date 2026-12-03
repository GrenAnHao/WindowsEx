//! Event-driven physical Ethernet (`GetAdaptersAddresses` + `NotifyIpInterfaceChange`) service
//! with strict virtual / TUN proxy (Clash / Meta / Wintun / WSL / VMware / Hyper-V) filtering.
//!
//! # Guarantees
//! - Strictly 0 Hz idle polling via `NotifyIpInterfaceChange` + RAII `CancelMibChangeNotify2`.
//! - Every physical adapter entry carries exact negotiated link speed, IPv4, default gateway,
//!   DNS servers, DHCP/Static flag, and `admin_enabled` vs `connected` (cable unplugged vs disabled).
//! - Virtual / tunnel / loopback / Bluetooth PAN / Clash TUN (`198.18.*` / `Wintun` / `Meta`)
//!   interfaces are strictly excluded from physical Ethernet cards; active TUN proxies are tracked
//!   separately via [`EthernetStatusSnapshot::tun_proxy_active`] so the UI can show a subtle
//!   `"TUN 代理运行中"` badge without misclassifying `198.18.0.1` as physical Ethernet.

use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, HANDLE, NO_ERROR,
};
use windows::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX,
    GetAdaptersAddresses, GetIfEntry2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_PROP_VIRTUAL,
    IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_DHCP_ENABLED,
    MIB_IF_ROW2, MIB_IFROW, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE, NotifyIpInterfaceChange,
    SetIfEntry,
};
use windows::Win32::NetworkManagement::Ndis::{
    IfOperStatusUp, NET_IF_ADMIN_STATUS_UP, NET_LUID_LH,
};
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};

use super::raii_handles::is_process_shutting_down;
use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

/// Single-flight guard preventing overlapping `GetAdaptersAddresses` refreshes.
static ETHERNET_REFRESH_BUSY: AtomicBool = AtomicBool::new(false);

/// Pure-Rust representation of a raw Windows IP adapter record used by the unit-testable
/// virtual/TUN filter [`classify_ethernet_adapters`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEthernetAdapterCandidate {
    pub interface_index: u32,
    pub luid: u64,
    pub if_type: u32,
    pub friendly_name: String,
    pub description: String,
    pub oper_up: bool,
    pub admin_enabled: bool,
    pub link_speed_bps: u64,
    pub ipv4_addresses: Vec<String>,
    pub default_gateway: Option<String>,
    pub dns_servers: Vec<String>,
    pub dhcp_enabled: bool,
}

/// Pure-Rust physical/USB Ethernet adapter entry (zero `windows::*` types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EthernetAdapterEntry {
    pub interface_index: u32,
    pub luid: u64,
    pub friendly_name: String,
    pub description: String,
    pub display_name: String,
    pub connected: bool,
    pub admin_enabled: bool,
    pub link_speed_bps: u64,
    pub ipv4_address: Option<String>,
    pub default_gateway: Option<String>,
    pub dns_servers: Vec<String>,
    pub dhcp_enabled: bool,
}

impl EthernetAdapterEntry {
    /// Formats a concise link speed string for the main Control Center subtitle
    /// (`"2.5 Gbps"`, `"1 Gbps"`, `"10 Gbps"`, `"100 Mbps"`).
    pub fn format_compact_speed(&self) -> Option<String> {
        format_link_speed_compact(self.link_speed_bps)
    }

    /// Formats a detailed link speed string for the Wired floating sheet badge
    /// (`"2.5 Gbps"`, `"1.0 Gbps"`, `"10 Gbps"`, `"100 Mbps"`).
    pub fn format_detail_speed(&self) -> Option<String> {
        format_link_speed_detail(self.link_speed_bps)
    }
}

/// Complete pure-Rust physical Ethernet + TUN proxy status snapshot (zero `windows::*` types).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EthernetStatusSnapshot {
    pub adapters: Vec<EthernetAdapterEntry>,
    pub any_connected: bool,
    pub any_admin_enabled: bool,
    pub primary_speed_bps: Option<u64>,
    pub tun_proxy_active: bool,
    pub tun_proxy_name: Option<String>,
}

/// Outcome returned when attempting to enable or disable a physical Ethernet adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EthernetToggleResult {
    Success(EthernetStatusSnapshot),
    PermissionDenied,
    Failed(String),
}

/// Formats negotiated link speed concisely (`"2.5 Gbps"`, `"1 Gbps"`, `"100 Mbps"`).
pub fn format_link_speed_compact(bps: u64) -> Option<String> {
    if bps == 0 || bps == u64::MAX {
        return None;
    }
    if bps >= 1_000_000_000 {
        let gbps_tenths = (bps + 50_000_000) / 100_000_000;
        let whole = gbps_tenths / 10;
        let frac = gbps_tenths % 10;
        if frac == 0 {
            Some(format!("{whole} Gbps"))
        } else {
            Some(format!("{whole}.{frac} Gbps"))
        }
    } else if bps >= 1_000_000 {
        let mbps = (bps + 500_000) / 1_000_000;
        Some(format!("{mbps} Mbps"))
    } else {
        let kbps = (bps + 500) / 1_000;
        Some(format!("{kbps} Kbps"))
    }
}

/// Formats negotiated link speed with 1 decimal place for Gbps detail cards
/// (`"2.5 Gbps"`, `"1.0 Gbps"`, `"10 Gbps"`, `"100 Mbps"`).
pub fn format_link_speed_detail(bps: u64) -> Option<String> {
    if bps == 0 || bps == u64::MAX {
        return None;
    }
    if bps >= 1_000_000_000 {
        let gbps_tenths = (bps + 50_000_000) / 100_000_000;
        let whole = gbps_tenths / 10;
        let frac = gbps_tenths % 10;
        if whole >= 10 && frac == 0 {
            Some(format!("{whole} Gbps"))
        } else {
            Some(format!("{whole}.{frac} Gbps"))
        }
    } else if bps >= 1_000_000 {
        let mbps = (bps + 500_000) / 1_000_000;
        Some(format!("{mbps} Mbps"))
    } else {
        let kbps = (bps + 500) / 1_000;
        Some(format!("{kbps} Kbps"))
    }
}

fn contains_token_case_insensitive(haystack_lower: &str, token: &str) -> bool {
    haystack_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == token)
}

fn is_rfc2544_tun_ipv4(ip: &str) -> bool {
    ip.starts_with("198.18.") || ip.starts_with("198.19.")
}

/// Returns `true` when an adapter represents a Clash / Meta / Wintun / sing-box / WireGuard TUN
/// proxy tunnel interface (checked before physical Ethernet classification).
pub fn is_tun_proxy_candidate(candidate: &RawEthernetAdapterCandidate) -> bool {
    let fname = candidate.friendly_name.to_ascii_lowercase();
    let desc = candidate.description.to_ascii_lowercase();

    const TUN_SUBSTRINGS: &[&str] = &[
        "wintun",
        "clash",
        "sing-box",
        "singbox",
        "wireguard",
        "mihomo",
        "flclash",
        "nekoray",
        "v2ray",
        "xray",
        "hiddify",
    ];
    if TUN_SUBSTRINGS
        .iter()
        .any(|kw| fname.contains(kw) || desc.contains(kw))
    {
        return true;
    }
    if contains_token_case_insensitive(&fname, "meta")
        || contains_token_case_insensitive(&desc, "meta")
    {
        return true;
    }
    if candidate.ipv4_addresses.iter().any(|ip| is_rfc2544_tun_ipv4(ip)) {
        return true;
    }
    false
}

/// Returns `true` when an adapter is virtual, loopback, Bluetooth PAN, VPN/TAP, or proxy TUN
/// and therefore MUST be excluded from physical Ethernet cards.
pub fn is_excluded_virtual_or_tunnel_adapter(candidate: &RawEthernetAdapterCandidate) -> bool {
    if candidate.if_type == IF_TYPE_SOFTWARE_LOOPBACK
        || candidate.if_type == IF_TYPE_TUNNEL
        || candidate.if_type == IF_TYPE_PROP_VIRTUAL
    {
        return true;
    }
    if is_tun_proxy_candidate(candidate) {
        return true;
    }

    let fname = candidate.friendly_name.to_ascii_lowercase();
    let desc = candidate.description.to_ascii_lowercase();

    const EXCLUDED_SUBSTRINGS: &[&str] = &[
        "loopback",
        "bluetooth",
        "bthpan",
        "personal area network",
        "tap-windows",
        "tap0901",
        "openvpn",
        "vethernet",
        "hyper-v",
        "wsl",
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "npcap",
        "tailscale",
        "zerotier",
        "hamachi",
        "radmin",
        "virtual",
        "tunnel",
        "teredo",
        "isatap",
        "6to4",
        "kernel debug",
        "wi-fi direct",
        "wan miniport",
        "ras async",
        "ndiswan",
        "km-test",
    ];

    EXCLUDED_SUBSTRINGS
        .iter()
        .any(|kw| fname.contains(kw) || desc.contains(kw))
}

fn pick_preferred_ipv4(ips: &[String]) -> Option<String> {
    ips.iter()
        .find(|ip| !ip.starts_with("169.254.") && !ip.starts_with("127."))
        .or_else(|| ips.first())
        .cloned()
}

/// Pure, unit-testable physical Ethernet + TUN proxy classifier.
///
/// - Filters strictly `IfType == IF_TYPE_ETHERNET_CSMACD (6)` while excluding Loopback, Bluetooth
///   PAN, and virtual/TUN adapters (`wintun`, `meta`, `clash`, `sing-box`, `wireguard`,
///   `tap-windows`, `vethernet`, `hyper-v`, `wsl`, `vmware`, `virtualbox`, `npcap`).
/// - Tracks active TUN proxies independently via `tun_proxy_active` without polluting `adapters`.
pub fn classify_ethernet_adapters(
    candidates: &[RawEthernetAdapterCandidate],
) -> EthernetStatusSnapshot {
    let mut tun_proxy_active = false;
    let mut tun_proxy_name: Option<String> = None;
    let mut adapters: Vec<EthernetAdapterEntry> = Vec::new();

    for c in candidates {
        if is_tun_proxy_candidate(c) {
            if c.oper_up {
                tun_proxy_active = true;
                if tun_proxy_name.is_none() {
                    let label = if !c.friendly_name.trim().is_empty() {
                        c.friendly_name.trim().to_string()
                    } else {
                        c.description.trim().to_string()
                    };
                    if !label.is_empty() {
                        tun_proxy_name = Some(label);
                    }
                }
            }
            continue;
        }

        if c.if_type != IF_TYPE_ETHERNET_CSMACD {
            continue;
        }
        if is_excluded_virtual_or_tunnel_adapter(c) {
            continue;
        }

        let clean_desc = c.description.trim();
        let clean_friendly = c.friendly_name.trim();
        let display_name = if !clean_desc.is_empty() {
            clean_desc.to_string()
        } else if !clean_friendly.is_empty() {
            clean_friendly.to_string()
        } else {
            format!("Ethernet #{}", c.interface_index)
        };

        let link_speed_bps = if c.oper_up && c.link_speed_bps != u64::MAX {
            c.link_speed_bps
        } else {
            0
        };
        let ipv4_address = if c.oper_up {
            pick_preferred_ipv4(&c.ipv4_addresses)
        } else {
            None
        };
        let default_gateway = if c.oper_up {
            c.default_gateway.clone()
        } else {
            None
        };
        let dns_servers = if c.oper_up {
            c.dns_servers.iter().take(2).cloned().collect()
        } else {
            Vec::new()
        };

        adapters.push(EthernetAdapterEntry {
            interface_index: c.interface_index,
            luid: c.luid,
            friendly_name: clean_friendly.to_string(),
            description: clean_desc.to_string(),
            display_name,
            connected: c.oper_up,
            admin_enabled: c.admin_enabled || c.oper_up,
            link_speed_bps,
            ipv4_address,
            default_gateway,
            dns_servers,
            dhcp_enabled: c.dhcp_enabled,
        });
    }

    adapters.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.link_speed_bps.cmp(&a.link_speed_bps))
            .then_with(|| b.admin_enabled.cmp(&a.admin_enabled))
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
    });

    let any_connected = adapters.iter().any(|a| a.connected);
    let any_admin_enabled = adapters.iter().any(|a| a.admin_enabled);
    let primary_speed_bps = adapters
        .iter()
        .find(|a| a.connected && a.link_speed_bps > 0)
        .map(|a| a.link_speed_bps);

    EthernetStatusSnapshot {
        adapters,
        any_connected,
        any_admin_enabled,
        primary_speed_bps,
        tun_proxy_active,
        tun_proxy_name,
    }
}

unsafe fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < 1024 {
        let ch = unsafe { *ptr.add(len) };
        if ch == 0 {
            break;
        }
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

unsafe fn sockaddr_to_ip_string(sa: *const SOCKADDR) -> Option<(bool, String)> {
    if sa.is_null() {
        return None;
    }
    let family = unsafe { (*sa).sa_family };
    if family == AF_INET {
        let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
        let octets = unsafe { sin.sin_addr.S_un.S_un_b };
        let addr = Ipv4Addr::new(octets.s_b1, octets.s_b2, octets.s_b3, octets.s_b4);
        if addr.is_unspecified() {
            return None;
        }
        Some((true, addr.to_string()))
    } else if family == AF_INET6 {
        let sin6 = unsafe { &*(sa as *const SOCKADDR_IN6) };
        let bytes = unsafe { sin6.sin6_addr.u.Byte };
        let addr = Ipv6Addr::from(bytes);
        if addr.is_unspecified() {
            return None;
        }
        Some((false, addr.to_string()))
    } else {
        None
    }
}

fn query_admin_enabled_by_luid(luid_value: u64, oper_up: bool) -> bool {
    if oper_up || luid_value == 0 {
        return true;
    }
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: NET_LUID_LH { Value: luid_value },
        ..Default::default()
    };
    let err = unsafe { GetIfEntry2(&mut row) };
    if err == NO_ERROR {
        row.AdminStatus == NET_IF_ADMIN_STATUS_UP
    } else {
        true
    }
}

/// Enumerates real physical/USB Ethernet adapters via
/// `GetAdaptersAddresses(AF_UNSPEC, GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS, ...)`
/// and applies strict virtual/TUN filtering.
pub fn read_ethernet_status() -> EthernetStatusSnapshot {
    let flags = GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut buf_len: u32 = 32 * 1024;
    let mut buf: Vec<u8> = vec![0u8; buf_len as usize];

    let mut rc = ERROR_BUFFER_OVERFLOW.0;
    for _ in 0..4 {
        rc = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut buf_len,
            )
        };
        if rc == ERROR_SUCCESS.0 {
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW.0 && buf_len > 0 && buf_len <= 8 * 1024 * 1024 {
            buf.resize(buf_len as usize, 0);
        } else {
            return EthernetStatusSnapshot::default();
        }
    }
    if rc != ERROR_SUCCESS.0 {
        return EthernetStatusSnapshot::default();
    }

    let mut candidates: Vec<RawEthernetAdapterCandidate> = Vec::new();
    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() {
        let adapter = unsafe { &*cur };
        let if_type = adapter.IfType;
        let if_index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
        let luid = unsafe { adapter.Luid.Value };
        let friendly_name = unsafe { pwstr_to_string(adapter.FriendlyName.0) };
        let description = unsafe { pwstr_to_string(adapter.Description.0) };
        let oper_up = adapter.OperStatus == IfOperStatusUp;
        let adapter_flags = unsafe { adapter.Anonymous2.Flags };
        let dhcp_enabled = (adapter_flags & IP_ADAPTER_DHCP_ENABLED) != 0;

        let link_speed_bps = if adapter.TransmitLinkSpeed > 0 && adapter.TransmitLinkSpeed != u64::MAX
        {
            adapter.TransmitLinkSpeed
        } else if adapter.ReceiveLinkSpeed > 0 && adapter.ReceiveLinkSpeed != u64::MAX {
            adapter.ReceiveLinkSpeed
        } else {
            0
        };

        // Unicast IPv4 addresses.
        let mut ipv4_addresses = Vec::new();
        let mut uc = adapter.FirstUnicastAddress;
        while !uc.is_null() {
            let entry = unsafe { &*uc };
            if let Some((is_v4, ip)) = unsafe { sockaddr_to_ip_string(entry.Address.lpSockaddr) }
                && is_v4
            {
                ipv4_addresses.push(ip);
            }
            uc = entry.Next;
        }

        // Default gateway (prefer IPv4).
        let mut default_gateway: Option<String> = None;
        let mut gw = adapter.FirstGatewayAddress;
        while !gw.is_null() {
            let entry = unsafe { &*gw };
            if let Some((is_v4, ip)) = unsafe { sockaddr_to_ip_string(entry.Address.lpSockaddr) } {
                if is_v4 {
                    default_gateway = Some(ip);
                    break;
                } else if default_gateway.is_none() {
                    default_gateway = Some(ip);
                }
            }
            gw = entry.Next;
        }

        // DNS servers (prefer IPv4, filter site-local fec0:0:0:ffff::* dummy DNS entries).
        let mut dns_v4 = Vec::new();
        let mut dns_v6 = Vec::new();
        let mut dns = adapter.FirstDnsServerAddress;
        while !dns.is_null() {
            let entry = unsafe { &*dns };
            if let Some((is_v4, ip)) = unsafe { sockaddr_to_ip_string(entry.Address.lpSockaddr) } {
                if is_v4 {
                    if !dns_v4.contains(&ip) {
                        dns_v4.push(ip);
                    }
                } else if !ip.starts_with("fec0:0:0:ffff:") && !dns_v6.contains(&ip) {
                    dns_v6.push(ip);
                }
            }
            dns = entry.Next;
        }
        let mut dns_servers = dns_v4;
        if dns_servers.is_empty() {
            dns_servers = dns_v6;
        }

        let admin_enabled = if if_type == IF_TYPE_ETHERNET_CSMACD {
            query_admin_enabled_by_luid(luid, oper_up)
        } else {
            oper_up
        };

        candidates.push(RawEthernetAdapterCandidate {
            interface_index: if_index,
            luid,
            if_type,
            friendly_name,
            description,
            oper_up,
            admin_enabled,
            link_speed_bps,
            ipv4_addresses,
            default_gateway,
            dns_servers,
            dhcp_enabled,
        });

        cur = adapter.Next;
    }

    classify_ethernet_adapters(&candidates)
}

/// Triggers a single-flight asynchronous physical Ethernet refresh on the MTA thread pool.
pub fn refresh_ethernet_status_async(
    on_done: impl FnOnce(EthernetStatusSnapshot) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&ETHERNET_REFRESH_BUSY, move || {
        let _com = MtaComGuard::enter();
        on_done(read_ethernet_status());
    })
}

/// Attempts to toggle a physical Ethernet adapter's administrative status via `SetIfEntry` on MTA.
///
/// Standard non-elevated Windows users receive `ERROR_ACCESS_DENIED`, which cleanly returns
/// [`EthernetToggleResult::PermissionDenied`] so the UI can expand the Wired floating sheet with a
/// helpful hint rather than silently ignoring the click or jumping straight to Windows Settings.
pub fn set_ethernet_adapter_enabled_async(
    interface_index: u32,
    enable: bool,
    on_done: impl FnOnce(EthernetToggleResult) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        if interface_index == 0 {
            on_done(EthernetToggleResult::Failed("无效的网卡索引".to_string()));
            return;
        }
        let row = MIB_IFROW {
            dwIndex: interface_index,
            dwAdminStatus: if enable { 1 } else { 2 },
            ..Default::default()
        };
        let rc = unsafe { SetIfEntry(&row) };
        if rc == NO_ERROR.0 {
            let snap = read_ethernet_status();
            on_done(EthernetToggleResult::Success(snap));
        } else if rc == ERROR_ACCESS_DENIED.0 {
            on_done(EthernetToggleResult::PermissionDenied);
        } else {
            on_done(EthernetToggleResult::Failed(format!(
                "网卡状态切换受限（错误码 {rc}）"
            )));
        }
    });
}

// ---------------------------------------------------------------------------
// Event-Driven 0 Hz Watcher (`NotifyIpInterfaceChange` + `CancelMibChangeNotify2`)
// ---------------------------------------------------------------------------

struct EthernetNotifyCtx {
    stopped: Arc<AtomicBool>,
    emit: Arc<dyn Fn(EthernetStatusSnapshot) + Send + Sync>,
}

unsafe extern "system" fn ip_interface_change_cb(
    caller_context: *const c_void,
    _row: *const MIB_IPINTERFACE_ROW,
    _notification_type: MIB_NOTIFICATION_TYPE,
) {
    if caller_context.is_null() || is_process_shutting_down() {
        return;
    }
    let ctx = unsafe { &*(caller_context as *const EthernetNotifyCtx) };
    if ctx.stopped.load(Ordering::Acquire) {
        return;
    }
    let stopped = Arc::clone(&ctx.stopped);
    let emit = Arc::clone(&ctx.emit);
    let _ = submit_mta_single_flight(&ETHERNET_REFRESH_BUSY, move || {
        if !stopped.load(Ordering::Acquire) && !is_process_shutting_down() {
            (emit)(read_ethernet_status());
        }
    });
}

struct SendHandle(HANDLE);
// SAFETY: `NotifyIpInterfaceChange` notification handles are process-global kernel handles safe to
// pass to `CancelMibChangeNotify2` on drop.
unsafe impl Send for SendHandle {}

/// Event-driven watcher for physical Ethernet link/address/adapter changes (`0 Hz` idle polling).
pub struct EthernetWatcher {
    stopped: Arc<AtomicBool>,
    notify_handle: Mutex<Option<SendHandle>>,
    ctx_ptr: Mutex<Option<usize>>,
}

impl EthernetWatcher {
    /// Subscribes to `NotifyIpInterfaceChange(AF_UNSPEC, ...)` and emits an immediate initial
    /// [`EthernetStatusSnapshot`] on the OS MTA thread pool.
    pub fn start(emit: Arc<dyn Fn(EthernetStatusSnapshot) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let ctx = Box::new(EthernetNotifyCtx {
            stopped: Arc::clone(&stopped),
            emit: Arc::clone(&emit),
        });
        let ctx_raw = Box::into_raw(ctx);
        let mut handle = HANDLE::default();
        let rc = unsafe {
            NotifyIpInterfaceChange(
                AF_UNSPEC,
                Some(ip_interface_change_cb),
                Some(ctx_raw.cast::<c_void>()),
                false,
                &mut handle,
            )
        };

        let (notify_handle, ctx_ptr) = if rc == NO_ERROR && !handle.is_invalid() && !handle.0.is_null()
        {
            (Some(SendHandle(handle)), Some(ctx_raw as usize))
        } else {
            unsafe {
                drop(Box::from_raw(ctx_raw));
            }
            (None, None)
        };

        let stopped_init = Arc::clone(&stopped);
        submit_mta(move || {
            if !stopped_init.load(Ordering::Acquire) && !is_process_shutting_down() {
                (emit)(read_ethernet_status());
            }
        });

        Self {
            stopped,
            notify_handle: Mutex::new(notify_handle),
            ctx_ptr: Mutex::new(ctx_ptr),
        }
    }
}

impl Drop for EthernetWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let handle = self
            .notify_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let ctx_addr = self
            .ctx_ptr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();

        if let Some(SendHandle(h)) = handle
            && !is_process_shutting_down()
        {
            // `CancelMibChangeNotify2` synchronously waits for any running callback to finish.
            unsafe {
                let _ = CancelMibChangeNotify2(h);
            }
        }
        if let Some(addr) = ctx_addr
            && !is_process_shutting_down()
        {
            unsafe {
                drop(Box::from_raw(addr as *mut EthernetNotifyCtx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_candidate(
        idx: u32,
        if_type: u32,
        friendly: &str,
        desc: &str,
        up: bool,
        speed: u64,
        ips: &[&str],
    ) -> RawEthernetAdapterCandidate {
        RawEthernetAdapterCandidate {
            interface_index: idx,
            luid: u64::from(idx) * 100,
            if_type,
            friendly_name: friendly.to_string(),
            description: desc.to_string(),
            oper_up: up,
            admin_enabled: true,
            link_speed_bps: speed,
            ipv4_addresses: ips.iter().map(|s| (*s).to_string()).collect(),
            default_gateway: up.then(|| "192.168.1.1".to_string()),
            dns_servers: if up {
                vec!["223.5.5.5".to_string()]
            } else {
                Vec::new()
            },
            dhcp_enabled: true,
        }
    }

    #[test]
    fn filters_clash_wintun_wsl_vmware_and_keeps_only_physical_ethernet() {
        let raw = vec![
            mk_candidate(
                10,
                IF_TYPE_PROP_VIRTUAL,
                "Meta",
                "Wintun Userspace Tunnel",
                true,
                100_000_000_000,
                &["198.18.0.1"],
            ),
            mk_candidate(
                11,
                IF_TYPE_ETHERNET_CSMACD,
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter",
                true,
                10_000_000_000,
                &["172.24.16.1"],
            ),
            mk_candidate(
                12,
                IF_TYPE_ETHERNET_CSMACD,
                "VMware Network Adapter VMnet8",
                "VMware Virtual Ethernet Adapter for VMnet8",
                true,
                100_000_000,
                &["192.168.152.1"],
            ),
            mk_candidate(
                13,
                IF_TYPE_ETHERNET_CSMACD,
                "蓝牙网络连接",
                "Bluetooth Device (Personal Area Network)",
                false,
                3_000_000,
                &[],
            ),
            mk_candidate(
                14,
                IF_TYPE_SOFTWARE_LOOPBACK,
                "Loopback Pseudo-Interface 1",
                "Software Loopback Interface 1",
                true,
                1_073_741_824,
                &["127.0.0.1"],
            ),
            mk_candidate(
                15,
                IF_TYPE_ETHERNET_CSMACD,
                "以太网",
                "Realtek Gaming 2.5GbE Family Controller",
                true,
                2_500_000_000,
                &["192.168.1.100"],
            ),
        ];

        let snap = classify_ethernet_adapters(&raw);
        assert_eq!(snap.adapters.len(), 1, "only physical Ethernet must remain: {:?}", snap.adapters);
        let nic = &snap.adapters[0];
        assert_eq!(nic.display_name, "Realtek Gaming 2.5GbE Family Controller");
        assert_eq!(nic.ipv4_address.as_deref(), Some("192.168.1.100"));
        assert_eq!(nic.link_speed_bps, 2_500_000_000);
        assert_eq!(nic.format_compact_speed().as_deref(), Some("2.5 Gbps"));
        assert!(snap.any_connected);
        assert_eq!(snap.primary_speed_bps, Some(2_500_000_000));
        assert!(
            snap.tun_proxy_active,
            "active Meta/Wintun 198.18.0.1 TUN must be reported independently"
        );
        assert_eq!(snap.tun_proxy_name.as_deref(), Some("Meta"));
    }

    #[test]
    fn speed_formatting_handles_2_5g_1g_10g_and_100m() {
        assert_eq!(format_link_speed_compact(2_500_000_000).as_deref(), Some("2.5 Gbps"));
        assert_eq!(format_link_speed_compact(1_000_000_000).as_deref(), Some("1 Gbps"));
        assert_eq!(format_link_speed_detail(1_000_000_000).as_deref(), Some("1.0 Gbps"));
        assert_eq!(format_link_speed_compact(10_000_000_000).as_deref(), Some("10 Gbps"));
        assert_eq!(format_link_speed_compact(100_000_000).as_deref(), Some("100 Mbps"));
        assert_eq!(format_link_speed_compact(0), None);
        assert_eq!(format_link_speed_compact(u64::MAX), None);
    }
}
