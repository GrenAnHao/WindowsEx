//! Assembly of live [`MenuBarCallbacks`] across MenuBar triggers, status icons, and tray items.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use shell_ui::{
    MENUBAR_HEIGHT_DIP, MenuActionCallback, MenuBarCallbacks, NetworkHoverCallback,
    PopoverTriggerCallback, TrayDragCaptureCallback, TrayExpandCallback, TrayReorderCallback,
    TrayReorderCommit, TrayTooltipHardHideCallback, VolumeScrollCallback,
};
use shell_win32::{ScreenRectPx, cancel_previous_tray_menu_owner, get_cursor_pos_px};

use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController,
    handle_menubar_hover_switch_on_monitor, handle_menubar_trigger_on_monitor,
    hard_hide_tray_tooltip_bubble, hide_menubar_network_hover_tooltip,
    show_menubar_network_hover_tooltip_on_monitor,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

use super::pointer_move::build_tray_pointer_move_callback;
use super::popup_geometry::build_tray_rect_callback;
use super::session::TrayHoverSessionState;
use super::tooltip_hover::build_tray_hover_callback;
use super::tray_click::build_tray_click_callback;

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_live_menubar_callbacks(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    drag_capture_cb: TrayDragCaptureCallback,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
) -> MenuBarCallbacks {
    let local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>> =
        Arc::new(RwLock::new(HashMap::new()));

    let on_popover_trigger = build_popover_trigger_callback(
        Arc::clone(&monitor_ctx_provider),
        Arc::clone(&runtime),
        Arc::clone(&popovers),
        spotlight,
    );
    let on_popover_hover = build_popover_hover_callback(
        Arc::clone(&monitor_ctx_provider),
        Arc::clone(&runtime),
        Arc::clone(&popovers),
    );
    let on_tray_tooltip_hard_hide =
        build_tray_tooltip_hard_hide_callback(Arc::clone(&runtime), Arc::clone(&popovers));
    let on_tray_pointer_move = build_tray_pointer_move_callback(
        is_primary,
        Arc::clone(&monitor_ctx_provider),
        Arc::clone(&hover_session),
        Arc::clone(&local_tray_rects),
        Arc::clone(&runtime),
        Arc::clone(&popovers),
    );
    let on_tray_hover = build_tray_hover_callback(
        is_primary,
        Arc::clone(&monitor_ctx_provider),
        Arc::clone(&hover_session),
        Arc::clone(&local_tray_rects),
        Arc::clone(&runtime),
        Arc::clone(&popovers),
    );
    let on_tray_rect = build_tray_rect_callback(
        is_primary,
        Arc::clone(&monitor_ctx_provider),
        Arc::clone(&local_tray_rects),
        Arc::clone(&runtime),
    );
    let on_tray_click = build_tray_click_callback(
        is_primary,
        Arc::clone(&monitor_ctx_provider),
        hover_session,
        local_tray_rects,
        Arc::clone(&runtime),
        Arc::clone(&popovers),
    );
    let on_tray_reorder =
        build_tray_reorder_callback(Arc::clone(&monitor_ctx_provider), Arc::clone(&runtime));
    let on_tray_expand_changed =
        build_tray_expand_callback(Arc::clone(&monitor_ctx_provider), Arc::clone(&runtime));
    let on_volume_scroll = build_volume_scroll_callback(Arc::clone(&runtime), volume_hud);
    let on_clock_alt_click = build_clock_alt_click_callback(Arc::clone(&runtime));
    let on_network_hover = build_network_hover_callback(
        monitor_ctx_provider,
        runtime,
        popovers,
    );

    MenuBarCallbacks {
        on_popover_trigger: Some(on_popover_trigger),
        on_popover_hover: Some(on_popover_hover),
        on_network_hover: Some(on_network_hover),
        on_tray_hover: Some(on_tray_hover),
        on_tray_tooltip_hard_hide: Some(on_tray_tooltip_hard_hide),
        on_tray_pointer_move: Some(on_tray_pointer_move),
        on_tray_click: Some(on_tray_click),
        on_tray_rect: Some(on_tray_rect),
        on_tray_reorder: Some(on_tray_reorder),
        on_tray_expand_changed: Some(on_tray_expand_changed),
        on_tray_drag_capture_changed: Some(drag_capture_cb),
        on_volume_scroll: Some(on_volume_scroll),
        on_clock_alt_click: Some(on_clock_alt_click),
        ..MenuBarCallbacks::default()
    }
}

fn build_popover_trigger_callback(
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> PopoverTriggerCallback {
    Arc::new(move |trigger| {
        let ctx = monitor_ctx_provider();
        runtime.set_active_focus_monitor(ctx.monitor_id);
        // Any MenuBar interaction closes the menu the previous tray owner may still be showing.
        cancel_previous_tray_menu_owner();
        handle_menubar_trigger_on_monitor(trigger, Some(ctx), &runtime, &popovers, &spotlight);
    })
}

fn build_popover_hover_callback(
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> PopoverTriggerCallback {
    Arc::new(move |trigger| {
        let ctx = monitor_ctx_provider();
        handle_menubar_hover_switch_on_monitor(trigger, Some(ctx), &runtime, &popovers);
    })
}

fn build_tray_tooltip_hard_hide_callback(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> TrayTooltipHardHideCallback {
    Arc::new(move || {
        hard_hide_tray_tooltip_bubble(&runtime, &popovers);
    })
}

fn build_tray_reorder_callback(
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    runtime: Arc<ShellRuntime>,
) -> TrayReorderCallback {
    Arc::new(move |commit: &TrayReorderCommit| {
        let mon_id = monitor_ctx_provider().monitor_id;
        runtime.commit_tray_reorder(commit, mon_id);
    })
}

fn build_tray_expand_callback(
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    runtime: Arc<ShellRuntime>,
) -> TrayExpandCallback {
    Arc::new(move |expanded: bool| {
        let mon_id = monitor_ctx_provider().monitor_id;
        runtime.set_tray_expanded_from_ui(expanded, mon_id);
    })
}

fn build_volume_scroll_callback(
    runtime: Arc<ShellRuntime>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
) -> VolumeScrollCallback {
    Arc::new(move |delta_percent: i8| {
        let (applied, desired_muted) = runtime.apply_user_volume_delta(delta_percent);
        if !runtime.is_control_center_open()
            && let Ok(mut hud) = volume_hud.lock()
        {
            hud.show(applied, desired_muted, &runtime, monotonic_now_ms());
        }
    })
}

fn build_clock_alt_click_callback(runtime: Arc<ShellRuntime>) -> MenuActionCallback {
    Arc::new(move || {
        let _ = runtime.toggle_do_not_disturb();
    })
}

fn build_network_hover_callback(
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> NetworkHoverCallback {
    Arc::new(move |hover_ev: Option<(&str, f32)>| match hover_ev {
        Some((tooltip, anchor_x_dip)) => {
            let ctx = monitor_ctx_provider();
            if !runtime.is_headless
                && let Some(pt) = get_cursor_pos_px()
            {
                let layout = ctx.dock_layout;
                let scale = (layout.scale as f32).max(0.5);
                let local_x = (pt.0 - layout.menubar_pos_px.0) as f32 / scale;
                let local_y = (pt.1 - layout.menubar_pos_px.1) as f32 / scale;
                if (local_x - anchor_x_dip).abs() > 16.0
                    || !(0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
                {
                    hide_menubar_network_hover_tooltip(&runtime, &popovers);
                    return;
                }
            }
            show_menubar_network_hover_tooltip_on_monitor(
                tooltip,
                anchor_x_dip,
                Some(ctx),
                &runtime,
                &popovers,
            );
        }
        None => {
            hide_menubar_network_hover_tooltip(&runtime, &popovers);
        }
    })
}
