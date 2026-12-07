//! MenuBar Battery popover state builder and non-blocking async telemetry refresh.

use std::sync::{Arc, Mutex};

use shell_ui::{BatteryPopoverState, UiLocale};

use crate::os_services::{
    PowerMeterSample, read_power_meter_async, recent_power_meter_sample,
};
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::controller::PopoverController;

#[inline]
fn watts_to_mw(w: f64) -> u32 {
    if w.is_finite() && w > 0.0 {
        (w * 1000.0).round() as u32
    } else {
        0
    }
}

/// Converts a hardware [`PowerMeterSample`] into a pure [`BatteryPopoverState`].
pub fn power_sample_to_battery_popover_state(
    sample: &PowerMeterSample,
    locale: UiLocale,
) -> BatteryPopoverState {
    BatteryPopoverState {
        locale,
        sample_ready: true,
        present: sample.present,
        on_ac: sample.on_ac,
        charging: sample.charging,
        discharging: sample.discharging,
        percent: sample.present.then_some(sample.percent.min(100)),
        seconds_left: sample.seconds_left,
        capacity_mwh: sample.capacity_mwh,
        full_mwh: sample.full_mwh,
        design_mwh: sample.design_mwh,
        cycles: sample.cycles,
        cpu_mw: sample.cpu_w.map(watts_to_mw),
        gpu_mw: sample.gpu_w.map(watts_to_mw),
        gpu_asleep: sample.gpu_asleep,
        rest_mw: watts_to_mw(sample.rest_w),
        rest_learned: sample.rest_learned,
        total_mw: Some(watts_to_mw(sample.total_w)),
        total_measured: sample.total_measured,
        dc_in_mw: (sample.on_ac || !sample.present).then_some(watts_to_mw(sample.dc_in_w)),
        flow_mw: if sample.flow_w.is_finite() {
            (sample.flow_w * 1000.0).round() as i32
        } else {
            0
        },
    }
}

/// Builds an instant Frame-0 [`BatteryPopoverState`] from a `< 5s` cached [`PowerMeterSample`],
/// the last sampled [`ShellRuntime::last_battery_sample`], or lightweight cached `SystemStatus`.
pub fn build_battery_popover_state(runtime: &ShellRuntime) -> BatteryPopoverState {
    let locale = runtime.locale();
    if let Some(sample) = recent_power_meter_sample() {
        runtime.set_last_battery_sample(sample);
        return power_sample_to_battery_popover_state(&sample, locale);
    }
    if let Some(sample) = runtime.last_battery_sample() {
        return power_sample_to_battery_popover_state(&sample, locale);
    }
    let sys = runtime
        .last_system_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    BatteryPopoverState {
        locale,
        sample_ready: false,
        present: sys.has_battery,
        on_ac: sys.is_charging,
        charging: sys.has_battery && sys.is_charging && sys.battery_percent.is_some_and(|p| p < 100),
        discharging: sys.has_battery && !sys.is_charging,
        percent: sys.battery_percent.map(|p| p.min(100)),
        ..Default::default()
    }
}

/// Triggers an asynchronous single-flight MTA read of the Windows power telemetry sensors and
/// updates both the open Battery popover and MenuBar battery glyph in-place.
pub fn kickoff_battery_popover_refresh(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt = Arc::clone(runtime);
    let pop = Arc::clone(popovers);
    read_power_meter_async(move |sample| {
        rt.set_last_battery_sample(sample);
        let pct = sample.present.then_some(sample.percent.min(100));
        let chg = sample.present && (sample.charging || sample.on_ac);
        let bar_changed = {
            let mut guard = rt
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let dirty = guard.has_battery != sample.present
                || guard.battery_percent != pct
                || guard.is_charging != chg;
            guard.has_battery = sample.present;
            guard.battery_percent = pct;
            guard.is_charging = chg;
            dirty
        };
        if bar_changed {
            rt.broadcast_to_all_menubars_if(move |state| {
                let _stage = enter_ui_stage(UiStage::StatusApply);
                if state.battery_percent != pct || state.is_charging != chg {
                    state.battery_percent = pct;
                    state.is_charging = chg;
                    true
                } else {
                    false
                }
            });
            rt.wake_all_menubar_surfaces();
        }
        if rt.is_battery_popover_open() {
            let rt_ui = Arc::clone(&rt);
            let pop_ui = Arc::clone(&pop);
            rt.popover_handle.update(move |state, _| {
                let _stage = enter_ui_stage(UiStage::StatusApply);
                if let Ok(mut ctrl) = pop_ui.try_lock() {
                    ctrl.refresh_open_battery_in_place_with_state(Some(state), &rt_ui, &pop_ui);
                } else {
                    let next = build_battery_popover_state(&rt_ui);
                    state.update_battery_popover(next);
                }
            });
        }
    });
}
