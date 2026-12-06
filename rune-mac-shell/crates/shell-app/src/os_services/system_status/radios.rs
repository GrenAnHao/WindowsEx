//! Event-driven WinRT `Windows::Devices::Radios::Radio` watcher and asynchronous radio toggle
//! helpers (Wi-Fi `StateChanged` only — Bluetooth refreshes on demand with zero idle I/O).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::core::IInspectable;

use super::super::BluetoothStatusSnapshot;
use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::{MtaComGuard, run_mta_blocking, submit_mta};
use super::super::wifi;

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
