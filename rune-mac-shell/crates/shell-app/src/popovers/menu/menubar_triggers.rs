//! MenuBar dropdown trigger dispatch, `Win+X` hotkey toggle, and Hover-to-Switch coordination.

use std::sync::{Arc, Mutex};

use shell_compositor::{PopoverAnchor, is_alt_key_down};
use shell_ui::{
    BATTERY_POPOVER_WIDTH_DIP, MENUBAR_HEIGHT_DIP, MenuBarPopoverTrigger, MenuBarTriggerKind,
    NETWORK_POPOVER_WIDTH_DIP, PopoverContent,
    menubar::{menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor},
};
use shell_win32::{
    MenuSessionEvent, MenuSessionState, MenuSessionTrigger, MonitorTopology,
    cancel_previous_tray_menu_owner, enumerate_all_monitor_metrics, get_cursor_pos_px, log_info,
};

use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::battery::{build_battery_popover_state, kickoff_battery_popover_refresh};
use super::super::control_center::{
    build_control_center_state, build_network_menu_state, kickoff_control_center_async_probes,
    kickoff_network_menu_async_refresh,
};
use super::super::controller::{ActivePopoverSource, PopoverController, PopoverMonitorContext};
use super::super::notification_center::{
    build_notification_center_state, kickoff_notification_center_async_refresh,
};
use super::builders::{
    build_apple_popover_content, build_settings_popover_content, build_widgets_popover_content,
    build_window_popover_content, build_workspace_popover_content,
};

fn build_menubar_trigger_payload(
    trigger: MenuBarPopoverTrigger,
    runtime: &ShellRuntime,
    hotkey_label: &str,
) -> (PopoverAnchor, PopoverContent) {
    let locale = runtime.locale();
    match trigger {
        MenuBarPopoverTrigger::AppleMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 12.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_apple_popover_content(locale, hotkey_label, runtime),
        ),
        MenuBarPopoverTrigger::WindowMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 20.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_window_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::WorkspaceMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 24.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_workspace_popover_content(locale, hotkey_label, runtime),
        ),
        MenuBarPopoverTrigger::Widgets { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 24.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_widgets_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::Settings { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 24.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_settings_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::ControlCenter { .. } => {
            // NEVER block the STA UI thread on WinRT `IAsyncOperation`; build immediately from the
            // cached snapshot and wake the background MTA status worker to refresh asynchronously.
            runtime.request_media_refresh();
            let cc = build_control_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::ControlCenter(cc),
            )
        }
        MenuBarPopoverTrigger::Network { anchor_x_dip } => {
            let net_menu = build_network_menu_state(runtime);
            (
                PopoverAnchor::BelowMenuBar {
                    anchor_x_dip: (anchor_x_dip - NETWORK_POPOVER_WIDTH_DIP * 0.5).max(8.0),
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NetworkMenu(net_menu),
            )
        }
        MenuBarPopoverTrigger::Battery { anchor_x_dip } => {
            let bat = build_battery_popover_state(runtime);
            (
                PopoverAnchor::BelowMenuBar {
                    anchor_x_dip: (anchor_x_dip - BATTERY_POPOVER_WIDTH_DIP * 0.5).max(8.0),
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::Battery(bat),
            )
        }
        MenuBarPopoverTrigger::Clock { .. } => {
            // Plain Clock click opens Notification Center (Alt+Click toggles DND before reaching here).
            crate::popovers::sync_popover_media_artwork_from_runtime(runtime);
            let nc = build_notification_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NotificationCenter(nc),
            )
        }
    }
}

/// Opens or toggles the MenuBar popover corresponding to `trigger` on the primary display.
#[allow(dead_code)]
pub fn handle_menubar_trigger(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    handle_menubar_trigger_on_monitor(trigger, None, runtime, popovers, spotlight);
}

/// Global `Win+X` quick-link hotkey handler: toggles the top-left MenuBar menu cleanly on the
/// active cursor/focus monitor and settles the session in `StickyOpen` without activating a HWND.
pub fn toggle_apple_menu_from_hotkey(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_menubar_trigger() == Some(MenuBarTriggerKind::AppleMenu)
    {
        ctrl.close(runtime);
        return;
    }

    let mut topology = runtime.current_monitor_topology();
    if !runtime.is_headless {
        let live_displays = enumerate_all_monitor_metrics();
        if !live_displays.is_empty() {
            let live_topo = MonitorTopology::from_descriptors(live_displays.clone());
            if live_topo.monitors() != topology.monitors() {
                topology = runtime.refresh_monitor_topology(live_displays);
                runtime.mark_display_dirty();
                runtime.schedule_multi_monitor_reconcile_immediate();
            }
        }
    }
    let cursor_desc =
        get_cursor_pos_px().and_then(|(cx, cy)| topology.monitor_at_point(cx, cy).copied());
    let focus_hmon = runtime.active_focus_monitor();
    let target_desc = cursor_desc
        .or_else(|| topology.find_by_hmonitor(focus_hmon).copied())
        .or_else(|| topology.primary().copied());
    let monitor_ctx = target_desc
        .map(|desc| {
            let layout = crate::layout::compute_shell_layout_from_metrics(desc.metrics);
            let mb_hwnd = runtime.menubar_hwnd_for_monitor(desc.hmonitor);
            PopoverMonitorContext::for_menubar(desc.hmonitor, desc.metrics, layout, mb_hwnd)
        })
        .unwrap_or_else(|| PopoverMonitorContext::primary(runtime));

    let per_mon = menubar_trigger_rects_dip_for_monitor(
        monitor_ctx.monitor_id,
        MenuBarTriggerKind::AppleMenu,
        f32::NAN,
    );
    let rects = if per_mon.is_empty() {
        menubar_trigger_rects_dip(MenuBarTriggerKind::AppleMenu, f32::NAN)
    } else {
        per_mon
    };
    let anchor_x_dip = rects
        .first()
        .map(|r| r[0] + r[2] * 0.5)
        .filter(|x| x.is_finite() && *x > 0.0)
        .unwrap_or(20.0);

    cancel_previous_tray_menu_owner();
    runtime.close_apps_launcher();
    runtime.set_active_focus_monitor(monitor_ctx.monitor_id);
    if runtime.menu_session_state() != MenuSessionState::Idle {
        runtime.force_close_menu_session();
    }
    let _ = runtime.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Apple,
    });
    handle_menubar_trigger_on_monitor(
        MenuBarPopoverTrigger::AppleMenu { anchor_x_dip },
        Some(monitor_ctx),
        runtime,
        popovers,
        spotlight,
    );
    let _ = runtime.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::Apple),
        in_menubar: true,
        popover_hit: None,
    });
    if let Ok(ctrl) = popovers.lock() {
        ctrl.sync_dismiss_guard_paused(runtime);
    }
}

/// Monitor-aware variant of [`handle_menubar_trigger`] anchoring MenuBar popovers on a specific display.
pub fn handle_menubar_trigger_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarTrigger);
    let kind = trigger.kind();
    if matches!(trigger, MenuBarPopoverTrigger::Clock { .. })
        && (runtime.is_option_alt_held() || is_alt_key_down())
    {
        let _ = runtime.toggle_do_not_disturb();
        if runtime.is_notification_center_open()
            && let Ok(mut ctrl) = popovers.lock()
        {
            ctrl.refresh_open_notification_center_in_place(runtime, popovers);
        }
        return;
    }
    // Ensure Spotlight and Apps Launcher close (lock-free) if a MenuBar menu is opened.
    runtime.close_apps_launcher();
    let spotlight_open = spotlight.lock().is_ok_and(|sp| sp.is_open());
    if spotlight_open {
        SpotlightController::close_arc(spotlight, runtime);
    }

    let cc_target_hmon = if kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    if kind == MenuBarTriggerKind::Clock && !runtime.is_notification_center_open() {
        runtime.clear_notification_expanded_groups();
    }

    log_info(format!("menubar trigger kind={kind:?} trigger={trigger:?}"));
    let hotkey_label = popovers
        .lock()
        .map(|p| p.launcher_hotkey_label().to_string())
        .unwrap_or_else(|_| "Alt+Space".to_string());
    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);

    let active_after = if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::MenuBar(kind),
            anchor,
            monitor_ctx,
            content,
            runtime,
            popovers,
        );
        ctrl.active_menubar_trigger()
    } else {
        None
    };
    if active_after == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if active_after == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if active_after == Some(MenuBarTriggerKind::Battery) {
        kickoff_battery_popover_refresh(runtime, popovers);
    } else if active_after == Some(MenuBarTriggerKind::Clock) {
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}

/// Switches an already-open MenuBar popover to `trigger` (`SwitchMenu` from press-drag-release or
/// Hover-to-Switch) without closing on matching triggers.
#[allow(dead_code)]
pub fn switch_menubar_menu_in_place(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`switch_menubar_menu_in_place`].
pub fn switch_menubar_menu_in_place_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, monitor_ctx, runtime, popovers);
}

/// macOS MenuBar Hover-to-Switch: while ANY MenuBar menu or Control Center is already open,
/// horizontally hovering another MenuBar trigger seamlessly switches & repositions `PopoverWindow`
/// in-place without requiring a click.
#[allow(dead_code)]
pub fn handle_menubar_hover_switch(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`handle_menubar_hover_switch`].
pub fn handle_menubar_hover_switch_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarHoverSwitch);
    let target_kind = trigger.kind();
    let hotkey_label = {
        let Ok(ctrl) = popovers.lock() else {
            return;
        };
        let Some(active_kind) = ctrl.active_menubar_trigger() else {
            return;
        };
        if active_kind == target_kind {
            return;
        }
        ctrl.launcher_hotkey_label().to_string()
    };

    let cc_target_hmon = if target_kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);
    let switched_kind = if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_menubar_trigger().is_some()
        && ctrl.active_menubar_trigger() != Some(target_kind)
    {
        ctrl.last_hover_switch_at = None;
        ctrl.show_content_on_monitor(
            ActivePopoverSource::MenuBar(target_kind),
            anchor,
            monitor_ctx,
            content,
            false,
            true,
            runtime,
            popovers,
        );
        Some(target_kind)
    } else {
        None
    };
    if switched_kind == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if switched_kind == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if switched_kind == Some(MenuBarTriggerKind::Battery) {
        kickoff_battery_popover_refresh(runtime, popovers);
    } else if switched_kind == Some(MenuBarTriggerKind::Clock) {
        runtime.clear_notification_expanded_groups();
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}
