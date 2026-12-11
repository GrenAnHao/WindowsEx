//! In-place popover content refresh handlers (locale changes, Control Center, Network Menu,
//! Notification Center, and Recycle Bin).

use std::sync::{Arc, Mutex};

use shell_ui::{
    MenuBarTriggerKind, NetworkMenuState, PopoverContent, UiLocale, compute_popover_size_dip,
};

use crate::state::ShellRuntime;

use super::super::battery::build_battery_popover_state;
use super::super::control_center::{
    build_about_pc_state, build_control_center_state, build_network_menu_state,
};
use super::super::menu::{
    build_apple_popover_content, build_apps_launcher_menu_content, build_dock_app_menu_content,
    build_dock_settings_menu_content, build_downloads_stack_content,
    build_downloads_stack_menu_content, build_recycle_bin_menu_content,
    build_widgets_popover_content, build_window_popover_content, build_workspace_popover_content,
};
use super::super::notification_center::build_notification_center_state;
use super::super::window_fan::{build_window_fan_content, spawn_window_fan_thumbnail_worker};
use super::source::ActivePopoverSource;
use super::state::PopoverController;

impl PopoverController {
    /// Rebuilds and resizes any currently open popover (`ControlCenter`, `AboutPc`, `Menu`) in-place
    /// when `locale` changes without restarting the entrance spring animation.
    pub fn refresh_open_for_locale(
        &mut self,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let (Some(source), Some(anchor)) = (self.active_source.clone(), self.last_anchor) else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;

        let next_content = match &source {
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::AppleMenu) => {
                build_apple_popover_content(locale, &self.launcher_hotkey_label, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu) => {
                build_window_popover_content(locale, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::WorkspaceMenu) => {
                build_workspace_popover_content(locale, &self.launcher_hotkey_label, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Widgets) => {
                build_widgets_popover_content(locale, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter) => {
                PopoverContent::ControlCenter(build_control_center_state(runtime))
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network) => {
                let preserved_tab = match &self.active_content {
                    Some(PopoverContent::NetworkMenu(prev)) => prev.active_tab,
                    _ => build_network_menu_state(runtime).active_tab,
                };
                PopoverContent::NetworkMenu(NetworkMenuState {
                    active_tab: preserved_tab,
                    cc: build_control_center_state(runtime),
                })
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock) => {
                PopoverContent::NotificationCenter(build_notification_center_state(runtime))
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Battery) => {
                PopoverContent::Battery(build_battery_popover_state(runtime))
            }
            ActivePopoverSource::AboutPc => {
                PopoverContent::AboutPc(build_about_pc_state(locale, runtime))
            }
            ActivePopoverSource::DockApp(app_id) => {
                let Some(content) = build_dock_app_menu_content(app_id, locale, runtime) else {
                    return;
                };
                content
            }
            ActivePopoverSource::DockWindowFan(app_id) => {
                let Some((content, targets)) = build_window_fan_content(app_id, locale, runtime)
                else {
                    self.close(runtime);
                    return;
                };
                let req_id = runtime.next_fan_request_id();
                self.show_content_on_monitor(
                    source,
                    anchor,
                    saved_monitor_ctx,
                    content,
                    false,
                    true,
                    runtime,
                    self_arc,
                );
                spawn_window_fan_thumbnail_worker(req_id, targets, Arc::clone(runtime));
                return;
            }
            ActivePopoverSource::DockAppsLauncherMenu => build_apps_launcher_menu_content(locale),
            ActivePopoverSource::DockDownloadsStack => {
                let folder_override = runtime.downloads_folder_override();
                let rt_bg = Arc::clone(runtime);
                let pop_bg = Arc::clone(self_arc);
                crate::os_services::thread_pool::submit_mta(move || {
                    let content =
                        build_downloads_stack_content(folder_override.as_deref(), locale);
                    let rt_ui = Arc::clone(&rt_bg);
                    let pop_ui = Arc::clone(&pop_bg);
                    rt_bg.menubar_handle.update(move |_, _| {
                        if let Ok(mut ctrl) = pop_ui.lock()
                            && ctrl.active_source
                                == Some(ActivePopoverSource::DockDownloadsStack)
                            && let Some(cur_anchor) = ctrl.last_anchor
                        {
                            let cur_mon = ctrl.last_monitor_ctx;
                            ctrl.show_content_on_monitor(
                                ActivePopoverSource::DockDownloadsStack,
                                cur_anchor,
                                cur_mon,
                                content,
                                false,
                                true,
                                &rt_ui,
                                &pop_ui,
                            );
                        }
                    });
                    rt_bg.wake_menubar_surface();
                });
                return;
            }
            ActivePopoverSource::DockDownloadsStackMenu => {
                build_downloads_stack_menu_content(locale)
            }
            ActivePopoverSource::DockRecycleBin => build_recycle_bin_menu_content(locale, runtime),
            ActivePopoverSource::DockSettings => build_dock_settings_menu_content(locale, runtime),
            ActivePopoverSource::WidgetGallery => {
                let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime) else {
                    return;
                };
                let Ok(ctrl) = ctrl_arc.lock() else {
                    return;
                };
                PopoverContent::WidgetGallery(ctrl.build_gallery_state(locale))
            }
            ActivePopoverSource::WidgetStackEditor(card_id) => {
                let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime) else {
                    return;
                };
                let Ok(ctrl) = ctrl_arc.lock() else {
                    return;
                };
                let Some(ed) = ctrl.build_stack_editor_state(*card_id, locale) else {
                    return;
                };
                PopoverContent::StackEditor(ed)
            }
            ActivePopoverSource::WidgetInspector(inst_id) => {
                let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime) else {
                    return;
                };
                let Ok(ctrl) = ctrl_arc.lock() else {
                    return;
                };
                let Some(snap) = ctrl.dev_snapshot_for(*inst_id) else {
                    return;
                };
                crate::widgets::build_widget_inspector_content(snap, ctrl.wireframe_on, locale)
            }
            ActivePopoverSource::WidgetCardMenu(card_id) => {
                let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime) else {
                    return;
                };
                let Ok(ctrl) = ctrl_arc.lock() else {
                    return;
                };
                let Some(menu) = ctrl.build_context_menu_for_card(*card_id, locale) else {
                    return;
                };
                menu
            }
            ActivePopoverSource::WidgetSettings(instance_id) => {
                let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime) else {
                    return;
                };
                let Ok(ctrl) = ctrl_arc.lock() else {
                    return;
                };
                let Some(settings_state) =
                    ctrl.build_settings_state_for_instance(*instance_id, locale)
                else {
                    return;
                };
                PopoverContent::WidgetSettings(settings_state)
            }
            ActivePopoverSource::TrayTooltip(_) => {
                return;
            }
        };

        self.show_content_on_monitor(
            source,
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }

    /// Rebuilds the Recycle Bin context menu in place if it is currently open so item counts and
    /// `"Empty Trash…"` enabled state update live when files are dropped into or emptied from Trash.
    pub fn refresh_recycle_bin_if_open(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source == Some(ActivePopoverSource::DockRecycleBin) {
            self.refresh_open_for_locale(runtime.locale(), runtime, self_arc);
        }
    }

    /// Rebuilds and resizes an already-open Control Center popover in place without replaying the
    /// entrance animation (called outside `popover_handle.update`).
    #[allow(dead_code)]
    pub fn refresh_open_control_center_in_place(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.refresh_open_control_center_in_place_with_state(None, runtime, self_arc);
    }

    /// Rebuilds and resizes an already-open Control Center popover in place, optionally reusing a
    /// mutable [`shell_ui::PopoverState`] reference when invoked inside `popover_handle.update`.
    ///
    /// When the computed size is unchanged, updates `ControlCenterState` in place without moving
    /// the HWND; when expanded/collapsed (e.g. Sound outputs switcher or async brightness card
    /// arrival), resizes the HWND, `HostBackdrop`, and hit regions smoothly with `animate = false`.
    pub fn refresh_open_control_center_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter))
        {
            return;
        }
        let Some(anchor) = self.last_anchor else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;
        let next_cc = build_control_center_state(runtime);
        let next_content = PopoverContent::ControlCenter(next_cc.clone());
        let next_size = compute_popover_size_dip(&next_content);
        let prev_size = self.active_content.as_ref().map(compute_popover_size_dip);
        if prev_size == Some(next_size) {
            if let Some(st) = state {
                st.update_control_center(next_cc);
            } else {
                runtime.popover_handle.update(move |st, _| {
                    st.update_control_center(next_cc);
                });
            }
            self.active_content = Some(next_content);
            return;
        }
        *self
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.show_content_with_state(
            state,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter),
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }

    /// Updates an already-open standalone MenuBar Network Switcher popover in-place without
    /// replaying the entrance animation or resetting the active `[ Wireless | Wired ]` tab.
    pub fn refresh_open_network_menu_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network)) {
            return;
        }
        let next_cc = build_control_center_state(runtime);
        if let Some(st) = state {
            st.update_network_menu(next_cc.clone());
        } else {
            let push_cc = next_cc.clone();
            runtime.popover_handle.update(move |st, _| {
                st.update_network_menu(push_cc);
            });
        }
        if let Some(PopoverContent::NetworkMenu(ref mut prev)) = self.active_content {
            prev.cc = next_cc;
        }
    }

    /// Rebuilds and resizes an already-open Notification Center popover in place without
    /// replaying the entrance animation (called outside `popover_handle.update`).
    pub fn refresh_open_notification_center_in_place(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.refresh_open_notification_center_in_place_with_state(None, runtime, self_arc);
    }

    /// Rebuilds and resizes an already-open Notification Center popover in place, optionally
    /// reusing a mutable [`shell_ui::PopoverState`] reference when invoked inside
    /// `popover_handle.update`.
    pub fn refresh_open_notification_center_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock)) {
            return;
        }
        let Some(anchor) = self.last_anchor else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;
        let next_nc = build_notification_center_state(runtime);
        let next_content = PopoverContent::NotificationCenter(next_nc.clone());
        let next_size = compute_popover_size_dip(&next_content);
        let prev_size = self.active_content.as_ref().map(compute_popover_size_dip);
        if prev_size == Some(next_size) {
            if let Some(st) = state {
                st.update_notification_center(next_nc);
            } else {
                runtime.popover_handle.update(move |st, _| {
                    st.update_notification_center(next_nc);
                });
            }
            self.active_content = Some(next_content);
            return;
        }
        self.show_content_with_state(
            state,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock),
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }

    /// Updates an already-open MenuBar Battery popover in-place (resizing smoothly without entrance
    /// replay if the card transitions between loading/no-battery/health states).
    pub fn refresh_open_battery_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Battery)) {
            return;
        }
        let Some(anchor) = self.last_anchor else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;
        let next_bat = build_battery_popover_state(runtime);
        let next_content = PopoverContent::Battery(next_bat.clone());
        let next_size = compute_popover_size_dip(&next_content);
        let prev_size = self.active_content.as_ref().map(compute_popover_size_dip);
        if prev_size == Some(next_size) {
            if let Some(st) = state {
                st.update_battery_popover(next_bat);
            } else {
                runtime.popover_handle.update(move |st, _| {
                    st.update_battery_popover(next_bat);
                });
            }
            self.active_content = Some(next_content);
            return;
        }
        self.show_content_with_state(
            state,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Battery),
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }
}
