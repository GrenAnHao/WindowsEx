//! Event-driven WinRT Power (`Windows::System::Power::PowerManager`) + `GetSystemPowerStatus`
//! battery & AC-line service (0 Hz idle polling).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Foundation::EventHandler;
use windows::System::Power::{BatteryStatus, EnergySaverStatus, PowerManager, PowerSupplyStatus};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::IInspectable;

use super::super::PowerStatusSnapshot;
use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::{MtaComGuard, submit_mta};

/// `SYSTEM_POWER_STATUS.ACLineStatus`: `1` = on AC power, `0` = on battery, `255` = unknown.
const AC_LINE_ONLINE: u8 = 1;
/// `SYSTEM_POWER_STATUS.BatteryFlag` bit set while the battery is charging.
const BATTERY_FLAG_CHARGING: u8 = 8;

/// Pure derivation of the macOS-style battery power state.
///
/// WinRT `PowerManager::BatteryStatus()` reports `Idle` (not `Charging`) for a battery that is
/// parked at full charge (or at a charge limit) while the laptop is plugged in, and
/// `GetSystemPowerStatus().BatteryFlag` drops its charging bit at the same moment. Both sources
/// are therefore combined with the AC-line / power-supply facts: a battery that is plugged in is
/// "on power" even when no current flows, which is what the MenuBar glyph keys its green fill and
/// lightning bolt on.
#[inline]
pub const fn derive_power_state(
    battery_present: bool,
    winrt_charging: bool,
    ac_line_status: u8,
    battery_flag: u8,
    power_supply_present: bool,
) -> (bool, bool, bool) {
    let actively_charging =
        battery_present && (winrt_charging || (battery_flag & BATTERY_FLAG_CHARGING) != 0);
    let on_ac = ac_line_status == AC_LINE_ONLINE || power_supply_present;
    (actively_charging, on_ac, actively_charging || on_ac)
}

/// Reads the live power/battery snapshot from `Windows::System::Power::PowerManager`.
///
/// Desktop PCs without a battery (`BatteryStatus::NotPresent`) gracefully return
/// `has_battery: false, battery_percent: None, is_charging: false`.
pub fn read_power_status() -> PowerStatusSnapshot {
    let _com = MtaComGuard::enter();
    let battery_status = PowerManager::BatteryStatus().unwrap_or(BatteryStatus::NotPresent);
    let has_battery = battery_status != BatteryStatus::NotPresent;
    let battery_percent = if has_battery {
        PowerManager::RemainingChargePercent()
            .ok()
            .map(|pct| pct.clamp(0, 100) as u8)
    } else {
        None
    };
    let mut sps = SYSTEM_POWER_STATUS::default();
    let sps_ok = unsafe { GetSystemPowerStatus(&mut sps) }.is_ok();
    let power_supply_present = PowerManager::PowerSupplyStatus()
        .map(|s| matches!(s, PowerSupplyStatus::Adequate | PowerSupplyStatus::Inadequate))
        .unwrap_or(false);
    let (is_charging, on_ac, plugged_or_charging) = derive_power_state(
        has_battery,
        battery_status == BatteryStatus::Charging,
        if sps_ok { sps.ACLineStatus } else { 255 },
        if sps_ok { sps.BatteryFlag } else { 0 },
        power_supply_present,
    );
    let on_ac_power = on_ac || !has_battery;
    let energy_saver = PowerManager::EnergySaverStatus()
        .map(|s| s == EnergySaverStatus::On)
        .unwrap_or(false);

    PowerStatusSnapshot {
        has_battery,
        battery_percent,
        is_charging,
        on_ac_power,
        power_plugged_or_charging: plugged_or_charging,
        energy_saver,
    }
}

#[derive(Default)]
struct PowerTokens {
    charge_pct: Option<i64>,
    battery_status: Option<i64>,
    supply_status: Option<i64>,
    energy_saver: Option<i64>,
}

/// Event-driven watcher for `Windows::System::Power::PowerManager` (0 Hz idle polling).
pub struct PowerWatcher {
    stopped: Arc<AtomicBool>,
    tokens: Arc<Mutex<PowerTokens>>,
}

impl PowerWatcher {
    /// Subscribes to all four `PowerManager` change events on the MTA thread pool and emits an
    /// immediate initial [`PowerStatusSnapshot`].
    pub fn start(emit: Arc<dyn Fn(PowerStatusSnapshot) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let tokens = Arc::new(Mutex::new(PowerTokens::default()));

        let stopped_c = Arc::clone(&stopped);
        let tokens_c = Arc::clone(&tokens);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }

            let make_handler = || {
                let s = Arc::clone(&stopped_c);
                let e = Arc::clone(&emit);
                EventHandler::<IInspectable>::new(move |_sender, _args| {
                    if !s.load(Ordering::Acquire) && !is_process_shutting_down() {
                        let emit_inner = Arc::clone(&e);
                        let stop_inner = Arc::clone(&s);
                        submit_mta(move || {
                            if !stop_inner.load(Ordering::Acquire) {
                                (emit_inner)(read_power_status());
                            }
                        });
                    }
                    Ok(())
                })
            };

            let t_pct = PowerManager::RemainingChargePercentChanged(&make_handler()).ok();
            let t_bat = PowerManager::BatteryStatusChanged(&make_handler()).ok();
            let t_sup = PowerManager::PowerSupplyStatusChanged(&make_handler()).ok();
            let t_sav = PowerManager::EnergySaverStatusChanged(&make_handler()).ok();

            let registered = PowerTokens {
                charge_pct: t_pct,
                battery_status: t_bat,
                supply_status: t_sup,
                energy_saver: t_sav,
            };

            let abandoned = {
                let mut guard = tokens_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    Some(registered)
                } else {
                    *guard = registered;
                    None
                }
            };
            if let Some(stale) = abandoned {
                unregister_power_tokens(stale);
                return;
            }

            if !stopped_c.load(Ordering::Acquire) {
                (emit)(read_power_status());
            }
        });

        Self { stopped, tokens }
    }
}

fn unregister_power_tokens(tokens: PowerTokens) {
    if is_process_shutting_down() {
        return;
    }
    if let Some(tok) = tokens.charge_pct {
        let _ = PowerManager::RemoveRemainingChargePercentChanged(tok);
    }
    if let Some(tok) = tokens.battery_status {
        let _ = PowerManager::RemoveBatteryStatusChanged(tok);
    }
    if let Some(tok) = tokens.supply_status {
        let _ = PowerManager::RemovePowerSupplyStatusChanged(tok);
    }
    if let Some(tok) = tokens.energy_saver {
        let _ = PowerManager::RemoveEnergySaverStatusChanged(tok);
    }
}

impl Drop for PowerWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let tokens = Arc::clone(&self.tokens);
        submit_mta(move || {
            let taken = {
                let mut guard = tokens.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            unregister_power_tokens(taken);
        });
    }
}
