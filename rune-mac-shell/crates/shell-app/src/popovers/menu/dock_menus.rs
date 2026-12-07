//! Dock application context menus, Downloads Stack popover/menu, Dock settings menu,
//! and Recycle Bin context menu openers.

use std::sync::{Arc, Mutex};

use shell_compositor::PopoverAnchor;
use shell_ui::is_virtual_apps_launcher_id;

use crate::state::ShellRuntime;

use super::super::controller::{ActivePopoverSource, PopoverController, PopoverMonitorContext};
use super::builders::{
    build_apps_launcher_menu_content, build_dock_app_menu_content, build_dock_settings_menu_content,
    build_downloads_stack_content, build_downloads_stack_menu_content,
    build_recycle_bin_menu_content,
};

/// Opens a localized right-click context menu above a Dock application icon on the active Dock.
/// `anchor_x_dip` is Dock-window-local and translated to monitor-relative DIPs via `dock_offset_x_dip`.
pub fn open_dock_app_context_menu(
    app_id: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctx = PopoverMonitorContext::active_dock(runtime);
    open_dock_app_context_menu_on_monitor(app_id, anchor_x_dip, ctx, runtime, popovers);
}

/// Monitor-aware variant of [`open_dock_app_context_menu`] supporting both the primary Dock and
/// multi-monitor secondary Docks (and routing virtual `rune:apps` to its compact 2-item menu).
pub fn open_dock_app_context_menu_on_monitor(
    app_id: &str,
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let locale = runtime.locale();
    let (source, content) = if is_virtual_apps_launcher_id(app_id) {
        (
            ActivePopoverSource::DockAppsLauncherMenu,
            build_apps_launcher_menu_content(locale),
        )
    } else {
        let Some(content) = build_dock_app_menu_content(app_id, locale, runtime) else {
            return;
        };
        (ActivePopoverSource::DockApp(app_id.to_string()), content)
    };
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };

    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            source,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the frosted-glass Downloads Stack popover above the primary Dock Downloads icon.
/// Directory enumeration executes on a short background worker thread so slow/network paths never
/// stall the UI event loop.
pub fn open_downloads_stack_popover(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_popover_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_popover`].
pub fn open_downloads_stack_popover_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_source == Some(ActivePopoverSource::DockDownloadsStack)
    {
        ctrl.close(runtime);
        return;
    }

    let locale = runtime.locale();
    let folder_override = runtime.downloads_folder_override();
    let rt_bg = Arc::clone(runtime);
    let pop_bg = Arc::clone(popovers);
    crate::os_services::thread_pool::submit_mta(move || {
        let content = build_downloads_stack_content(folder_override.as_deref(), locale);
        let rt_ui = Arc::clone(&rt_bg);
        let pop_ui = Arc::clone(&pop_bg);
        rt_bg.menubar_handle.update(move |_, _| {
            let anchor = PopoverAnchor::AboveDock {
                anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
                dock_top_y_dip: monitor_ctx.dock_top_y_dip,
            };
            if let Ok(mut ctrl) = pop_ui.lock() {
                ctrl.open_or_toggle_on_monitor(
                    ActivePopoverSource::DockDownloadsStack,
                    anchor,
                    Some(monitor_ctx),
                    content,
                    &rt_ui,
                    &pop_ui,
                );
            }
        });
        rt_bg.wake_menubar_surface();
    });
}

/// Opens the localized right-click context menu above the primary Dock Downloads Stack icon.
pub fn open_downloads_stack_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_context_menu`].
pub fn open_downloads_stack_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_downloads_stack_menu_content(runtime.locale());
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockDownloadsStackMenu,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized Dock blank-area settings context menu (`Auto-Hide`, `Show Recent Apps`,
/// `Downloads Stack`, `Show Apps Icon`, `Dock Follows Active Display`, `Squircle Icon Tiles`,
/// `Dock Size`, `Magnification`) on the active Dock.
pub fn open_dock_settings_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_dock_settings_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_dock_settings_menu`].
pub fn open_dock_settings_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_dock_settings_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockSettings,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized right-click context menu above the active Dock Recycle Bin icon.
pub fn open_recycle_bin_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_recycle_bin_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_recycle_bin_context_menu`].
pub fn open_recycle_bin_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_recycle_bin_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockRecycleBin,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}
