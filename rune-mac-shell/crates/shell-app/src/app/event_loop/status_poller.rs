//! Lightweight background 1 Hz clock, deferred tooltip release, and on-demand Control
//! Center telemetry poller.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use shell_ui::UiLocale;
use shell_win32::{
    ComGuard, format_macos_datetime_for_locale, get_system_status_for_locale,
    trim_process_working_set,
};

use crate::popovers::PopoverController;
use crate::state::{ShellRuntime, ui_to_system_locale};
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::bootstrap::{apply_system_status, push_control_center_update_if_open};

pub(crate) fn spawn_status_and_media_poller(
    stop_flag: Arc<AtomicBool>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> std::io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("shell-app-status-ticker".into())
        .spawn(move || {
            let _com = ComGuard::init_mta();
            // Sync desktop icon visibility off the Frame-0 critical path immediately on startup.
            runtime.sync_desktop_icons_visible_from_os();

            let mut last_clock_sig: Option<(UiLocale, String)> = None;
            let mut tick_count: u64 = 0;
            while !stop_flag.load(Ordering::Acquire) {
                if tick_count == 1 {
                    runtime.refresh_brightness_only();
                } else if tick_count == 2 {
                    runtime.warm_about_pc_cache();
                }
                let locale = runtime.locale();
                let cc_open = runtime.is_control_center_open();
                let _media_woken = runtime.take_media_refresh_requested();

                poll_deferred_tooltip_release(&runtime, &popovers);
                sync_status_clock_tick(&runtime, locale, &mut last_clock_sig);

                // On-demand lightweight CPU / Memory telemetry strictly while Control Center is
                // open (brightness is probed asynchronously per triggering `HMONITOR` on open so
                // external DDC/CI I2C buses are never hammered at 1 Hz).
                if cc_open {
                    poll_control_center_telemetry(&runtime, &popovers, locale);
                }
                if runtime.is_battery_popover_open() {
                    crate::popovers::kickoff_battery_popover_refresh(&runtime, &popovers);
                }

                if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&runtime) {
                    crate::widgets::DesktopWidgetsController::push_telemetry_from_background(
                        &ctrl_arc,
                        &runtime,
                    );
                }
                let widget_summary = runtime.widget_summary_snapshot();
                if widget_summary.show_desktop_widgets && widget_summary.has_visible_desktop_widgets {
                    for (_key, wake, _) in runtime.desktop_widgets_surfaces_snapshot() {
                        let dw_hwnd = wake.hwnd();
                        if dw_hwnd != 0
                            && wake.is_expected_visible()
                            && shell_compositor::is_desktop_widgets_buried_or_hidden(dw_hwnd)
                        {
                            let _ = shell_compositor::post_desktop_widgets_zorder_sync(dw_hwnd);
                        }
                    }
                }

                // Action Center toasts & Dock unread badges are event-driven via `WpnEvent`
                // (0 Hz idle polling; no periodic `wpndatabase.db` polling loop).

                // Periodic lightweight topology drift safety net (0 allocations on steady state)
                // in case a virtual/external display driver omits or delays `WM_DISPLAYCHANGE`.
                if !runtime.is_headless
                    && tick_count >= 2
                    && tick_count.is_multiple_of(2)
                {
                    runtime.sync_remote_rdp_session(shell_win32::query_is_remote_rdp_session());
                    if runtime.is_post_frame0_handoff_done()
                        && !runtime.has_pending_multi_monitor_reconcile()
                    {
                        let live_displays = shell_win32::enumerate_all_monitor_metrics();
                        if !live_displays.is_empty() {
                            let live_topo = shell_win32::MonitorTopology::from_descriptors(live_displays);
                            let cached_topo = runtime.current_monitor_topology();
                            let mounted_sec = runtime.secondary_menubar_count();
                            if crate::multi_monitor::topology_needs_reconcile(
                                &cached_topo,
                                &live_topo,
                                mounted_sec,
                            ) {
                                shell_win32::log_event(
                                    "display_drift",
                                    format!(
                                        "live_displays={} cached_displays={} sec_mb={mounted_sec}",
                                        live_topo.monitors().len(),
                                        cached_topo.monitors().len()
                                    ),
                                );
                                runtime.mark_display_dirty();
                                runtime.schedule_multi_monitor_reconcile_immediate();
                            }
                        }
                    }
                }

                // One-shot post-startup working-set trim (~4s after launch once initial GPU
                // shaders, DirectWrite tables, and background Start Menu indexing settle).
                if tick_count == 4 {
                    let _ = trim_process_working_set();
                } else if tick_count > 4
                    && tick_count.is_multiple_of(5)
                    && runtime.is_post_frame0_handoff_done()
                    && runtime.should_enforce_menubar_workarea()
                    && shell_win32::is_active_workarea_drifted_fast()
                {
                    shell_win32::schedule_debounced_workarea_drift_check();
                }

                tick_count = tick_count.wrapping_add(1);
                runtime.wait_status_tick(Duration::from_millis(1000));
            }
        })
}

fn poll_deferred_tooltip_release(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.take_due_tooltip_release()
        && runtime
            .tooltip_release_ui_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        let rt_tip = Arc::clone(runtime);
        let pop_tip = Arc::clone(popovers);
        runtime.popover_handle.update(move |_, _| {
            let _stage = enter_ui_stage(UiStage::WindowLifecycle);
            rt_tip
                .tooltip_release_ui_pending
                .store(false, Ordering::Release);
            if let Ok(mut p) = pop_tip.try_lock() {
                p.poll_deferred_release(&rt_tip);
            }
        });
    }
}

fn sync_status_clock_tick(
    runtime: &Arc<ShellRuntime>,
    locale: UiLocale,
    last_clock_sig: &mut Option<(UiLocale, String)>,
) {
    // Lightweight local clock tick (`GetLocalTime`, < 0.05 ms; zero hardware audio,
    // battery, Wi-Fi, Bluetooth, or GSMTC polling — all driven by `OsServicesHub`).
    let formatted_datetime = format_macos_datetime_for_locale(ui_to_system_locale(locale));
    let next_clock_sig = (locale, formatted_datetime.clone());
    let clock_dirty = last_clock_sig.as_ref() != Some(&next_clock_sig);
    if !clock_dirty {
        return;
    }
    {
        let mut guard = runtime
            .last_system_status
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.formatted_datetime = formatted_datetime;
    }
    if runtime
        .status_ui_pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        *last_clock_sig = Some(next_clock_sig);
        let active_locale = runtime.locale();
        let latest = runtime
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let rt_primary = Arc::clone(runtime);
        let latest_primary = latest.clone();
        runtime.menubar_handle.update_if(move |state, _| {
            let _stage = enter_ui_stage(UiStage::StatusApply);
            rt_primary
                .status_ui_pending
                .store(false, Ordering::Release);
            apply_system_status(state, &latest_primary, active_locale)
        });
        for (_, handle, wake, _) in runtime.snapshot_secondary_menubar_handles() {
            let latest_sec = latest.clone();
            handle.update_if(move |state, _| {
                let _stage = enter_ui_stage(UiStage::StatusApply);
                apply_system_status(state, &latest_sec, active_locale)
            });
            wake();
        }
        runtime.wake_all_menubar_surfaces();
    }
}

fn poll_control_center_telemetry(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    locale: UiLocale,
) {
    let telemetry = get_system_status_for_locale(ui_to_system_locale(locale));
    {
        let mut guard = runtime
            .last_system_status
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.memory_load_percent = telemetry.memory_load_percent;
        guard.memory_used_mb = telemetry.memory_used_mb;
        guard.memory_total_mb = telemetry.memory_total_mb;
        guard.cpu_usage_percent = telemetry.cpu_usage_percent;
    }
    push_control_center_update_if_open(runtime, popovers);
}
