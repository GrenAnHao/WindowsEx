use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::*;

#[test]
fn power_and_network_snapshots_read_gracefully_without_panicking() {
    let power = read_power_status();
    if let Some(pct) = power.battery_percent {
        assert!(pct <= 100);
        assert!(power.has_battery);
    } else {
        assert!(!power.has_battery);
    }

    let net = read_network_status();
    if let Some(bars) = net.signal_bars {
        assert!(bars <= 5);
    }
    assert!(!(net.is_wifi && net.is_ethernet));
}

#[test]
fn watchers_start_emit_initial_snapshots_and_drop_cleanly() {
    let (p_tx, p_rx) = mpsc::channel();
    let power_watcher = PowerWatcher::start(Arc::new(move |snap| {
        let _ = p_tx.send(snap);
    }));
    assert!(p_rx.recv_timeout(Duration::from_secs(3)).is_ok());

    let (n_tx, n_rx) = mpsc::channel();
    let net_watcher = NetworkWatcher::start(Arc::new(move |snap| {
        let _ = n_tx.send(snap);
    }));
    assert!(n_rx.recv_timeout(Duration::from_secs(3)).is_ok());

    let (b_tx, b_rx) = mpsc::channel();
    let radio_watcher = RadioWatcher::start(
        Arc::new(move |snap| {
            let _ = b_tx.send(snap);
        }),
        Arc::new(|| {}),
    );
    assert!(b_rx.recv_timeout(Duration::from_secs(5)).is_ok());

    let (m_tx, m_rx) = mpsc::channel();
    let media_watcher = MediaWatcher::start(Arc::new(move |snap| {
        let _ = m_tx.send(snap);
    }));
    assert!(m_rx.recv_timeout(Duration::from_secs(5)).is_ok());

    drop(media_watcher);
    drop(radio_watcher);
    drop(net_watcher);
    drop(power_watcher);
}

#[test]
fn bluetooth_radio_skips_permanent_state_changed_subscription() {
    assert!(should_subscribe_radio_state_changed(SystemRadioKind::WiFi));
    assert!(!should_subscribe_radio_state_changed(
        SystemRadioKind::Bluetooth
    ));
}

mod power_state_tests {
    use super::derive_power_state;

    /// Laptop plugged in and FULL: WinRT says `Idle`, `BatteryFlag == 0` — still "on power".
    #[test]
    fn full_battery_on_ac_idle_reports_plugged_or_charging() {
        let (actively, on_ac, plugged_or_charging) =
            derive_power_state(true, false, 1, 0, true);
        assert!(!actively, "no current flows into a full battery");
        assert!(on_ac);
        assert!(
            plugged_or_charging,
            "100% plugged in must keep the charging glyph (green fill + bolt)"
        );
    }

    /// Charge limit (e.g. 80 %) reached on AC: identical signals to the full case.
    #[test]
    fn charge_limit_reached_on_ac_reports_plugged_or_charging() {
        assert!(derive_power_state(true, false, 1, 0, true).2);
    }

    /// Actively charging: either source alone is enough.
    #[test]
    fn actively_charging_is_detected_from_either_source() {
        assert_eq!(derive_power_state(true, true, 1, 0, true), (true, true, true));
        assert_eq!(derive_power_state(true, false, 1, 8, true), (true, true, true));
        // `GetSystemPowerStatus` unknown (255) but WinRT says charging.
        assert_eq!(derive_power_state(true, true, 255, 0, false), (true, false, true));
    }

    /// On battery: nothing may claim charging.
    #[test]
    fn on_battery_never_reports_charging() {
        assert_eq!(derive_power_state(true, false, 0, 0, false), (false, false, false));
        // Stale AC bit from one source only is still resolved by the other.
        assert_eq!(derive_power_state(true, false, 1, 0, false), (false, true, true));
        assert_eq!(derive_power_state(true, false, 0, 0, true), (false, true, true));
    }

    /// No battery (desktop): never "charging", always on AC.
    #[test]
    fn desktop_without_battery_is_never_charging() {
        assert_eq!(derive_power_state(false, true, 1, 8, true), (false, true, true));
        assert_eq!(derive_power_state(false, false, 255, 0, false), (false, false, false));
    }
}
