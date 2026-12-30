//! `PopoverController` HWND lifecycle, subclass event hook, hide/release, and close paths.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, HostBackdropController, MenuSurfaceEvent, MenuSurfaceSubclass,
    configure_popover_window, get_hwnd_dpi_scale, hide_overlay_window,
};
use shell_win32::{
    DragTarget, MenuSessionEvent, MenuSessionState, is_debug_log_enabled, log_info,
    query_system_min_animate, query_system_reduce_motion,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, IsWindow, SetForegroundWindow, SetWindowLongW, WS_EX_NOACTIVATE,
};

use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::control_center::{
    finish_volume_slider_drag, volume_scalar_from_slider_rect_x_dip,
};
use super::source::{ActivePopoverSource, MENUBAR_NETWORK_TOOLTIP_ID, TOOLTIP_RELEASE_DEBOUNCE_MS};
use super::state::{PopoverController, SliderRectDipSlot};

fn handle_slider_mouse_down(
    hwnd: isize,
    client_x: i32,
    client_y: i32,
    rt_ev: &Arc<ShellRuntime>,
    pop_weak: &Weak<Mutex<PopoverController>>,
    sub_for_hook: &Weak<Mutex<MenuSurfaceSubclass>>,
    slider_cache: &SliderRectDipSlot,
) {
    if !rt_ev.is_control_center_open() || rt_ev.is_cc_floating_sheet_open() {
        return;
    }
    let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
    let win_x_dip = client_x as f32 / eff_scale;
    let win_y_dip = client_y as f32 / eff_scale;
    let rect_opt = *slider_cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((rx, ry, rw, rh)) = rect_opt
        && win_x_dip >= rx
        && win_x_dip <= rx + rw
        && win_y_dip >= ry
        && win_y_dip <= ry + rh
    {
        let scalar = volume_scalar_from_slider_rect_x_dip((rx, ry, rw, rh), win_x_dip);
        let _ = rt_ev.handle_menu_session(MenuSessionEvent::BeginDrag {
            target: DragTarget::VolumeSlider,
        });
        if let Some(pop_arc) = pop_weak.upgrade()
            && let Ok(pop) = pop_arc.try_lock()
        {
            pop.sync_dismiss_guard_paused(rt_ev);
        }
        if let Some(sub_up) = sub_for_hook.upgrade()
            && let Ok(sub_locked) = sub_up.lock()
            && let Err(err) = sub_locked.begin_drag_capture()
        {
            eprintln!("[shell-app] Popover begin_drag_capture failed: {err}");
        }
        rt_ev.popover_handle.update(move |st, _| {
            st.set_active_slider_drag(true);
        });
        rt_ev.apply_user_volume_input(scalar, true);
    }
}

fn handle_slider_mouse_move(
    hwnd: isize,
    client_x: i32,
    left_button_down: bool,
    rt_ev: &Arc<ShellRuntime>,
    pop_weak: &Weak<Mutex<PopoverController>>,
    sub_for_hook: &Weak<Mutex<MenuSurfaceSubclass>>,
    slider_cache: &SliderRectDipSlot,
) {
    if rt_ev.menu_session_active_drag() == Some(DragTarget::VolumeSlider) {
        if left_button_down {
            let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
            let win_x_dip = client_x as f32 / eff_scale;
            let rect_opt = *slider_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rect) = rect_opt {
                // Map X ONLY during active volume slider drag (ignore Y completely).
                let scalar = volume_scalar_from_slider_rect_x_dip(rect, win_x_dip);
                rt_ev.popover_handle.update_if(|st, _| {
                    if st.active_slider_drag {
                        false
                    } else {
                        st.set_active_slider_drag(true);
                        true
                    }
                });
                rt_ev.apply_user_volume_input(scalar, true);
            }
        } else {
            let pop_up = pop_weak.upgrade();
            let sub_up = sub_for_hook.upgrade();
            finish_volume_slider_drag(rt_ev, pop_up.as_ref(), sub_up.as_ref());
        }
    } else if rt_ev.is_control_center_open()
        && slider_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
    {
        let cache_fill = Arc::clone(slider_cache);
        rt_ev.popover_handle.update(move |st, _| {
            if let Some(r) = st.volume_slider_rect_in_window_dip() {
                *cache_fill.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            }
        });
    }
}

fn handle_slider_mouse_up_or_capture_changed(
    rt_ev: &Arc<ShellRuntime>,
    pop_weak: &Weak<Mutex<PopoverController>>,
    sub_for_hook: &Weak<Mutex<MenuSurfaceSubclass>>,
) {
    let is_active_slider = rt_ev.menu_session_active_drag() == Some(DragTarget::VolumeSlider);
    if is_active_slider || rt_ev.is_control_center_open() {
        let pop_up = pop_weak.upgrade();
        let sub_up = sub_for_hook.upgrade();
        if is_active_slider {
            finish_volume_slider_drag(rt_ev, pop_up.as_ref(), sub_up.as_ref());
        } else {
            if let Some(sub) = sub_up.as_ref()
                && let Ok(sub_locked) = sub.lock()
            {
                sub_locked.end_drag_capture();
            }
            rt_ev.popover_handle.update_if(|st, _| {
                if st.active_slider_drag {
                    st.set_active_slider_drag(false);
                    true
                } else {
                    false
                }
            });
        }
    }
}

fn handle_popover_surface_event(
    hwnd: isize,
    ev: MenuSurfaceEvent,
    rt_ev: &Arc<ShellRuntime>,
    pop_weak: &Weak<Mutex<PopoverController>>,
    sub_for_hook: &Weak<Mutex<MenuSurfaceSubclass>>,
    slider_cache: &SliderRectDipSlot,
) {
    match ev {
        MenuSurfaceEvent::AltKeyChanged { alt_down } => {
            rt_ev.set_option_alt_held(alt_down);
        }
        MenuSurfaceEvent::SettingChange(ev) => {
            if ev.affects_window_animations() {
                rt_ev.sync_os_animation_settings(
                    query_system_reduce_motion(),
                    query_system_min_animate(),
                );
            }
            if ev.affects_reduce_transparency() {
                let _ = rt_ev.refresh_personalize_from_os();
            }
        }
        MenuSurfaceEvent::MouseDown {
            msg: 0x0201 | 0x0203,
            client_x,
            client_y,
            ..
        } => {
            handle_slider_mouse_down(
                hwnd,
                client_x,
                client_y,
                rt_ev,
                pop_weak,
                sub_for_hook,
                slider_cache,
            );
        }
        MenuSurfaceEvent::MouseMove {
            client_x,
            client_y,
            left_button_down,
            ..
        } => {
            if rt_ev.is_window_fan_open() {
                let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                let win_x_dip = client_x as f32 / eff_scale;
                let win_y_dip = client_y as f32 / eff_scale;
                rt_ev.popover_handle.update_if(move |st, tx| {
                    let m = st.shadow_margin_dip.max(0.0);
                    st.update_window_fan_pointer(win_x_dip - m, win_y_dip - m, Some(tx))
                });
            } else {
                handle_slider_mouse_move(
                    hwnd,
                    client_x,
                    left_button_down,
                    rt_ev,
                    pop_weak,
                    sub_for_hook,
                    slider_cache,
                );
            }
        }
        MenuSurfaceEvent::MouseUp { msg: 0x0202, .. } | MenuSurfaceEvent::CaptureChanged => {
            handle_slider_mouse_up_or_capture_changed(rt_ev, pop_weak, sub_for_hook);
        }
        MenuSurfaceEvent::MouseLeave => {
            rt_ev.popover_handle.update_if(|st, tx| {
                let mut changed = false;
                if (st.hovered_menu_index.is_some() || st.hovered_submenu_item_index.is_some())
                    && !st.active_slider_drag
                {
                    st.hovered_menu_index = None;
                    st.hovered_submenu_item_index = None;
                    tx.instant();
                    changed = true;
                }
                changed |= st.clear_window_fan_hover(Some(tx));
                changed
            });
        }
        MenuSurfaceEvent::StateUpdated => {
            if rt_ev.is_control_center_open() {
                let cache_fill = Arc::clone(slider_cache);
                rt_ev.popover_handle.update(move |st, _| {
                    if let Some(r) = st.volume_slider_rect_in_window_dip() {
                        *cache_fill.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                    }
                });
            } else {
                rt_ev.popover_handle.wake();
            }
        }
        _ => {}
    }
}

fn install_popover_surface_subclass(
    hwnd: isize,
    runtime: &Arc<ShellRuntime>,
    self_arc: &Arc<Mutex<PopoverController>>,
    slider_rect_win_dip: &SliderRectDipSlot,
) -> Option<Arc<Mutex<MenuSurfaceSubclass>>> {
    let click_logger = is_debug_log_enabled().then(|| {
        Arc::new(|msg: u32, x: i32, y: i32| {
            log_info(format!("popover click msg=0x{msg:x} client=({x}, {y})"));
        }) as Arc<dyn Fn(u32, i32, i32) + Send + Sync>
    });
    match MenuSurfaceSubclass::install_with_events(hwnd, false, click_logger, None, None) {
        Ok(sub) => {
            let sub_arc = Arc::new(Mutex::new(sub));
            // Capture `Weak` references inside `event_hook` so `MenuSurfaceSubclass` (`on_event`)
            // never forms a strong `Arc` reference cycle with `sub_arc`, `self_arc`, or `runtime`.
            let sub_for_hook = Arc::downgrade(&sub_arc);
            let rt_weak = Arc::downgrade(runtime);
            let pop_weak = Arc::downgrade(self_arc);
            let slider_cache = Arc::clone(slider_rect_win_dip);
            let event_hook: shell_compositor::MenuSurfaceEventHook = Arc::new(move |ev| {
                let Some(rt_ev) = rt_weak.upgrade() else {
                    return;
                };
                handle_popover_surface_event(
                    hwnd,
                    ev,
                    &rt_ev,
                    &pop_weak,
                    &sub_for_hook,
                    &slider_cache,
                );
            });
            if let Ok(sub_locked) = sub_arc.lock() {
                sub_locked.set_event_hook(Some(event_hook));
            }
            Some(sub_arc)
        }
        Err(err) => {
            eprintln!("[shell-app] Popover MenuSurfaceSubclass failed: {err}");
            None
        }
    }
}

impl PopoverController {
    /// Configures a newly created (or lazily recreated) `PopoverWindow` HWND (`WS_EX_NOACTIVATE`),
    /// attaches `BackdropStyle::popover()` `HostBackdropController`, and immediately completes any
    /// queued lazy open request.
    ///
    /// Note: Intentionally does NOT install `FocusDismissSubclass` (`WM_ACTIVATE(WA_INACTIVE)` /
    /// `WM_KILLFOCUS` must NEVER auto-dismiss a non-activating popover).
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.set_popover_hwnd(hwnd);

        if let Err(err) = configure_popover_window(hwnd) {
            eprintln!("[shell-app] Popover configure_popover_window failed: {err}");
        }
        if let Some(sub_arc) =
            install_popover_surface_subclass(hwnd, runtime, self_arc, &self.slider_rect_win_dip)
        {
            self.surface_subclass = Some(sub_arc);
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd);

        let init_style = runtime
            .resolved_backdrop_style(BackdropStyle::popover())
            .unwrap_or_else(BackdropStyle::popover);
        match HostBackdropController::attach_with_style(hwnd, init_style) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Popover HostBackdrop fell back to raw HostBackdropBrush"
                    );
                }
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Popover HostBackdropController failed: {err}"),
        }

        if let Some(pending) = self.pending_show.take()
            && pending.dismiss_generation == self.dismiss_generation
        {
            self.present_on_live_hwnd(pending, runtime, self_arc);
        } else if self.active_source.is_none() {
            // Stale creation: popover was already closed before `Host::create` ran.
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.popover_handle.hide();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` destroys the
    /// hidden Win32 HWND + DX12 SwapChain, detaching Win32 subclasses & `HostBackdrop` cleanly.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        runtime.clear_window_fan_live_peek();
        let _ = runtime.invalidate_fan_requests();
        let old_hwnd = self.hwnd;
        self.dismiss_guard = None;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        self.deferred_release_at = None;
        runtime.set_popover_hwnd(0);
        runtime.set_tooltip_release_delay(None);
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    /// Periodic hook (called from the status ticker once the tooltip release deadline is due)
    /// that completes deferred GPU release after a tray tooltip stays hidden past
    /// [`TOOLTIP_RELEASE_DEBOUNCE_MS`].
    pub fn poll_deferred_release(&mut self, runtime: &ShellRuntime) {
        if self.release_on_close
            && self.active_source.is_none()
            && self.pending_show.is_none()
            && self.hwnd != 0
            && self
                .deferred_release_at
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.deferred_release_at = None;
            runtime.set_tooltip_release_delay(None);
            runtime.popover_handle.hide();
        }
    }

    fn hide_and_release_native(&mut self, runtime: &ShellRuntime, defer_gpu_release: bool) {
        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.end_drag_capture();
            sub.set_interactive_client_rect(None);
        }
        if self.hwnd != 0
            && let Err(err) = hide_overlay_window(self.hwnd, self.backdrop.as_mut())
        {
            eprintln!("[shell-app] Popover hide_overlay_window failed: {err}");
        }
        if !self.release_on_close {
            runtime.set_tooltip_release_delay(None);
            runtime.popover_handle.hide();
        } else if defer_gpu_release && self.hwnd != 0 {
            // Visually hidden immediately; defer DX12 SwapChain teardown briefly so sliding
            // horizontally across adjacent tray icons reuses the live surface without GPU thrash.
            self.deferred_release_at =
                Some(Instant::now() + Duration::from_millis(TOOLTIP_RELEASE_DEBOUNCE_MS));
            runtime.set_tooltip_release_delay(Some(TOOLTIP_RELEASE_DEBOUNCE_MS));
        } else {
            self.deferred_release_at = None;
            runtime.set_tooltip_release_delay(None);
            // Always route hide/release strictly through `AppHandle` (`on_window_released`
            // detaches `backdrop` / `surface_subclass` / `hwnd` when `Host::release()` runs).
            runtime.popover_handle.hide();
        }
    }

    pub(super) fn close_inner(
        &mut self,
        runtime: &ShellRuntime,
        defer_gpu_release: bool,
        hard_hide: bool,
    ) {
        let _stage = enter_ui_stage(UiStage::PopoverClose);
        let was_open = self.active_source.is_some()
            || self.pending_show.is_some()
            || (self.hwnd != 0 && (!defer_gpu_release || self.deferred_release_at.is_none()));
        let was_battery = self.active_source
            == Some(ActivePopoverSource::MenuBar(shell_ui::MenuBarTriggerKind::Battery));
        let was_window_fan = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan);
        let was_tooltip_only = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_tooltip)
            && !runtime.is_menubar_popover_open();
        let was_widget_drag_source = matches!(
            self.active_source,
            Some(ActivePopoverSource::WidgetGallery | ActivePopoverSource::WidgetStackEditor(_))
        );
        self.active_source = None;
        self.active_content = None;
        self.active_card_rect_px = None;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = None;
        self.active_dismiss_target = None;
        self.last_monitor_ctx = None;
        *self.slider_rect_win_dip.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.pending_show = None;
        self.last_hover_switch_at = None;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        self.tooltip_generation = self.tooltip_generation.wrapping_add(1);
        self.pause_dismiss_guard_override = false;
        self.dismiss_guard = None;
        runtime.set_popover_open(false, false);
        runtime.set_menubar_popover_open(false);
        runtime.set_control_center_open(false);
        runtime.set_network_menu_open(false);
        runtime.set_notification_center_open(false);
        runtime.set_battery_popover_open(false);
        runtime.set_window_fan_open(false);
        runtime.set_cc_floating_sheet_open(false);
        runtime.clear_cc_transient_sheet_state();
        if let Some(hub) = runtime.os_services_hub() {
            hub.stop_bluetooth_nearby_scan();
        }
        if was_battery {
            crate::os_services::flush_power_meter_async();
        }
        self.set_keyboard_focusable(false);
        if was_window_fan {
            runtime.dismiss_window_fan_visit();
        } else {
            runtime.clear_window_fan_live_peek();
        }
        if was_widget_drag_source
            && let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.set_active_external_preview(None, None);
        }
        if !was_tooltip_only && runtime.menu_session_state() != MenuSessionState::ClosingPress {
            runtime.force_close_menu_session();
        }

        if was_open {
            self.hide_and_release_native(runtime, defer_gpu_release);
            if hard_hide {
                runtime.popover_handle.update(|state, tx| {
                    state.hard_hide();
                    tx.instant();
                });
            } else {
                runtime.popover_handle.update(|state, _| {
                    state.close();
                });
            }
        }
        runtime.broadcast_to_all_menubars_if(|state| {
            if state.active_trigger.is_some() {
                state.active_trigger = None;
                true
            } else {
                false
            }
        });
    }

    /// Temporarily toggles `WS_EX_NOACTIVATE` on `PopoverWindow` so inline Wi-Fi password
    /// entry inside the Control Center floating sheet receives keyboard input cleanly, restoring
    /// non-activating overlay behavior immediately when the password field closes.
    pub fn set_keyboard_focusable(&self, focusable: bool) {
        if self.hwnd == 0 {
            return;
        }
        let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let next_ex = if focusable {
                ex & !(WS_EX_NOACTIVATE.0 as i32)
            } else {
                ex | (WS_EX_NOACTIVATE.0 as i32)
            };
            if next_ex != ex {
                let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, next_ex);
            }
            if focusable {
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
            }
        }
    }

    /// Closes the popover, releases `OutsideClickDismissGuard`, hides (and in live mode releases)
    /// the overlay SwapChain + `HostBackdrop`, updates `ShellRuntime::set_popover_open(false, false)`,
    /// and clears the MenuBar's active trigger highlight.
    pub fn close(&mut self, runtime: &ShellRuntime) {
        self.close_inner(runtime, false, false);
    }

    /// Closes and immediately hides the popover overlay + backdrop while deferring DX12 SwapChain
    /// teardown by [`TOOLTIP_RELEASE_DEBOUNCE_MS`] so Dock click launch/Genie animations and rapid
    /// Window Fan hover switches never hitch the UI thread on synchronous GPU destruction.
    pub fn close_deferred(&mut self, runtime: &ShellRuntime) {
        self.close_inner(runtime, true, false);
    }

    /// Closes the popover only when it is currently showing a lightweight tray hover tooltip
    /// (hides visually right away and debounces DX12 SwapChain release by `1.2s`).
    pub fn close_tooltip_only(&mut self, runtime: &ShellRuntime) {
        if self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_tooltip)
        {
            self.close_inner(runtime, true, false);
        }
    }

    /// Hard-hides the popover in `0 ms` strictly when it is currently displaying (or queued to
    /// display) an [`ActivePopoverSource::TrayTooltip`]: immediately invokes `hide_overlay_window`
    /// and [`shell_ui::PopoverState::hard_hide`] (`visible == false && enter_opacity == 0.0` on
    /// the same frame with zero `80/90 ms` close fade-out). Never disturbs Control Center,
    /// Spotlight, or context menus.
    pub fn close_tooltip_hard(&mut self, runtime: &ShellRuntime) {
        if let Some(ref active) = self.active_source {
            if !active.is_tooltip() {
                return;
            }
            self.close_inner(runtime, true, true);
        } else {
            self.tooltip_generation = self.tooltip_generation.wrapping_add(1);
            if self
                .pending_show
                .as_ref()
                .is_some_and(|p| p.source.is_tooltip())
            {
                self.close_inner(runtime, true, true);
            }
        }
    }

    /// Hard-hides the MenuBar external network hover focus-tooltip strictly when it is currently
    /// displaying [`MENUBAR_NETWORK_TOOLTIP_ID`], leaving third-party tray tooltips and any open
    /// `NetworkMenu` / Control Center / menu popovers completely untouched.
    pub fn close_network_tooltip_hard(&mut self, runtime: &ShellRuntime) {
        let is_net_tip = |src: &ActivePopoverSource| {
            matches!(src, ActivePopoverSource::TrayTooltip(id) if id == MENUBAR_NETWORK_TOOLTIP_ID)
        };
        if let Some(ref active) = self.active_source {
            if is_net_tip(active) {
                self.close_inner(runtime, true, true);
            }
        } else if self
            .pending_show
            .as_ref()
            .is_some_and(|p| is_net_tip(&p.source))
        {
            self.close_inner(runtime, true, true);
        }
    }

    /// Closes the popover synchronously on the Rune UI thread when `PopoverState` is already
    /// borrowed inside `popover_handle.update(...)`.
    pub fn close_with_state(&mut self, state: &mut shell_ui::PopoverState, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::PopoverClose);
        let was_battery = self.active_source
            == Some(ActivePopoverSource::MenuBar(shell_ui::MenuBarTriggerKind::Battery));
        let was_window_fan = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan);
        let was_widget_drag_source = matches!(
            self.active_source,
            Some(ActivePopoverSource::WidgetGallery | ActivePopoverSource::WidgetStackEditor(_))
        );
        self.active_source = None;
        self.active_content = None;
        self.active_card_rect_px = None;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = None;
        self.active_dismiss_target = None;
        self.last_monitor_ctx = None;
        *self
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.pending_show = None;
        self.last_hover_switch_at = None;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        self.pause_dismiss_guard_override = false;
        self.dismiss_guard = None;
        runtime.set_popover_open(false, false);
        runtime.set_menubar_popover_open(false);
        runtime.set_control_center_open(false);
        runtime.set_network_menu_open(false);
        runtime.set_notification_center_open(false);
        runtime.set_battery_popover_open(false);
        runtime.set_window_fan_open(false);
        runtime.set_cc_floating_sheet_open(false);
        runtime.clear_cc_transient_sheet_state();
        if let Some(hub) = runtime.os_services_hub() {
            hub.stop_bluetooth_nearby_scan();
        }
        if was_battery {
            crate::os_services::flush_power_meter_async();
        }
        self.set_keyboard_focusable(false);
        if was_window_fan {
            runtime.dismiss_window_fan_visit();
        } else {
            runtime.clear_window_fan_live_peek();
        }
        if was_widget_drag_source
            && let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(runtime)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.set_active_external_preview(None, None);
        }
        if runtime.menu_session_state() != MenuSessionState::ClosingPress {
            runtime.force_close_menu_session();
        }

        self.hide_and_release_native(runtime, false);
        state.close();
        runtime.broadcast_to_all_menubars_if(|mb_state| {
            if mb_state.active_trigger.is_some() {
                mb_state.active_trigger = None;
                true
            } else {
                false
            }
        });
    }
}
