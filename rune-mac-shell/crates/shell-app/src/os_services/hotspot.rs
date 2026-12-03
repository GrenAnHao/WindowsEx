//! WinRT Mobile Hotspot (`NetworkOperatorTetheringManager`) service on MTA.
//!
//! - Initializes COM MTA (`MtaComGuard::enter()`) on entry.
//! - Protected by a Single-Flight `HOTSPOT_BUSY: AtomicBool` guard.
//! - Gracefully degrades (`available = false`, opening `ms-settings:network-mobilehotspot` on
//!   unsupported systems or when no shareable internet connection exists).

use std::sync::atomic::AtomicBool;

use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringOperationStatus, TetheringOperationalState,
};

use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

static HOTSPOT_BUSY: AtomicBool = AtomicBool::new(false);

/// Pure-Rust Mobile Hotspot status snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotspotStatusSnapshot {
    /// `true` when Windows reports a shareable internet profile and a tethering manager.
    pub available: bool,
    pub enabled: bool,
    pub ssid: Option<String>,
}

fn acquire_tethering_manager_on_mta() -> Option<NetworkOperatorTetheringManager> {
    let _com = MtaComGuard::enter();
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

/// Reads the live Mobile Hotspot operational state and configured SSID on MTA.
pub fn read_hotspot_status_on_mta() -> HotspotStatusSnapshot {
    let _com = MtaComGuard::enter();
    let Some(mgr) = acquire_tethering_manager_on_mta() else {
        return HotspotStatusSnapshot::default();
    };

    let state = mgr.TetheringOperationalState().ok();
    let (available, enabled) = match state {
        Some(TetheringOperationalState::On | TetheringOperationalState::InTransition) => {
            (true, true)
        }
        Some(TetheringOperationalState::Off) => (true, false),
        _ => (false, false),
    };

    let ssid = mgr
        .GetCurrentAccessPointConfiguration()
        .ok()
        .and_then(|cfg| cfg.Ssid().ok())
        .map(|s| s.to_string().trim().to_string())
        .filter(|s| !s.is_empty());

    HotspotStatusSnapshot {
        available,
        enabled,
        ssid,
    }
}

/// Triggers a single-flight asynchronous Mobile Hotspot refresh on the MTA thread pool.
pub fn refresh_hotspot_status_async(
    on_done: impl FnOnce(HotspotStatusSnapshot) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&HOTSPOT_BUSY, move || {
        let snap = read_hotspot_status_on_mta();
        on_done(snap);
    })
}

/// Toggles Windows Mobile Hotspot asynchronously on MTA and reconciles the real status afterwards.
///
/// When no shareable internet connection exists, opens `ms-settings:network-mobilehotspot`
/// cleanly instead of panicking or stalling.
pub fn set_hotspot_enabled_async(
    enable: bool,
    on_done: impl FnOnce(Result<(), String>, HotspotStatusSnapshot) + Send + 'static,
) {
    submit_mta(move || {
        let _com = MtaComGuard::enter();
        let res = match acquire_tethering_manager_on_mta() {
            Some(mgr) => {
                let op_res = if enable {
                    mgr.StartTetheringAsync()
                } else {
                    mgr.StopTetheringAsync()
                }
                .and_then(|op| op.join());
                match op_res {
                    Ok(r) if r.Status().ok() == Some(TetheringOperationStatus::Success) => Ok(()),
                    Ok(r) => {
                        let extra = r
                            .AdditionalErrorMessage()
                            .ok()
                            .map(|s| s.to_string())
                            .filter(|s| !s.trim().is_empty());
                        Err(extra.unwrap_or_else(|| {
                            format!("移动热点切换失败（状态 {:?}）", r.Status().ok())
                        }))
                    }
                    Err(e) => Err(format!("移动热点调用失败：{}", e.message())),
                }
            }
            None => {
                std::thread::spawn(|| {
                    let _ = shell_win32::open_settings_uri("ms-settings:network-mobilehotspot");
                });
                Err("当前没有可共享的互联网连接".to_string())
            }
        };
        let snap = read_hotspot_status_on_mta();
        on_done(res, snap);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotspot_read_degrades_gracefully_without_panicking() {
        let snap = read_hotspot_status_on_mta();
        if !snap.available {
            assert!(!snap.enabled);
        }
    }
}
