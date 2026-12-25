//! `PopoverController` show/toggle transitions, tooltip scheduling, and live HWND presentation.

use std::sync::{Arc, Mutex, Weak};

use shell_compositor::{
    MonitorBoundsPx, PopoverAnchor, RectPx, compute_popover_rect_px,
    expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale, get_primary_monitor_bounds_px,
    is_alt_key_down, show_popover_window_with_margin, sync_window_click_through_ex_style,
    sync_window_dpi_scale,
};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, MenuBarTriggerKind, MenuSubmenuSide, POPOVER_SHADOW_MARGIN_DIP,
    POPOVER_SUBMENU_GAP_DIP, PopoverContent, compute_max_submenu_width_dip,
    compute_popover_size_dip, popover_corner_radius_dip,
};
use shell_win32::{PopoverToggleDecision, decide_toggle_transition, log_info};

use crate::layout::ShellWindowLayout;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::control_center::build_about_pc_state;
use super::dismiss_guard::build_popover_dismiss_target;
use super::monitor_context::PopoverMonitorContext;
use super::source::ActivePopoverSource;
use super::state::{PendingPopoverShow, PopoverController};

fn compute_submenu_side_for_content(
    content: &PopoverContent,
    pre_monitor: MonitorBoundsPx,
    parent_card_rect_px: RectPx,
    pre_scale: f32,
) -> MenuSubmenuSide {
    let max_sub_w = compute_max_submenu_width_dip(content);
    if max_sub_w > 0.0 {
        let right_avail_dip = (pre_monitor.right - parent_card_rect_px.right) as f32 / pre_scale;
        let left_avail_dip = (parent_card_rect_px.left - pre_monitor.left) as f32 / pre_scale;
        if right_avail_dip < max_sub_w + POPOVER_SUBMENU_GAP_DIP + 4.0
            && left_avail_dip > right_avail_dip
        {
            MenuSubmenuSide::Left
        } else {
            MenuSubmenuSide::Right
        }
    } else {
        MenuSubmenuSide::Right
    }
}

#[allow(clippy::too_many_arguments)]
fn push_popover_state_content(
    state: Option<&mut shell_ui::PopoverState>,
    runtime: &ShellRuntime,
    content: PopoverContent,
    animate_entrance: bool,
    shadow_margin: f32,
    submenu_side: MenuSubmenuSide,
    active_alt: bool,
) {
    let active_locale = runtime.locale();
    let active_rm = runtime.effective_reduce_motion();
    let active_rt = runtime.effective_reduce_transparency();
    let active_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
    let active_cfg = runtime.current_motion_config();
    let is_headless = runtime.is_headless;
    let active_dark = runtime.effective_dark_theme();
    if let Some(state) = state {
        state.set_locale(active_locale);
        if !is_headless {
            state.dark = active_dark;
        }
        state.set_motion_config(active_cfg);
        state.set_reduce_motion(active_rm);
        state.set_reduce_transparency(active_rt);
        state.set_glass_effect_style(active_glass);
        state.set_option_alt_held(active_alt);
        state.set_shadow_margin_dip(shadow_margin);
        state.set_submenu_side(submenu_side);
        if animate_entrance {
            state.open(content);
        } else {
            state.switch_content(content);
        }
    } else {
        runtime.popover_handle.update(move |state, _| {
            state.set_locale(active_locale);
            if !is_headless {
                state.dark = active_dark;
            }
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.set_glass_effect_style(active_glass);
            state.set_option_alt_held(active_alt);
            state.set_shadow_margin_dip(shadow_margin);
            state.set_submenu_side(submenu_side);
            if animate_entrance {
                state.open(content);
            } else {
                state.switch_content(content);
            }
        });
    }
}

fn sync_menubar_active_trigger(
    runtime: &ShellRuntime,
    monitor_ctx: Option<PopoverMonitorContext>,
    menubar_trigger: Option<MenuBarTriggerKind>,
) {
    let primary_id = runtime.primary_monitor_id();
    let active_mon_id = monitor_ctx
        .map(|c| c.monitor_id)
        .unwrap_or(primary_id);
    runtime.broadcast_to_all_menubars_if(move |state| {
        let is_target_monitor = state.monitor_id == active_mon_id
            || (active_mon_id == 0 && state.monitor_id == 0)
            || (state.monitor_id == 0 && primary_id != 0 && active_mon_id == primary_id);
        let desired = if is_target_monitor {
            menubar_trigger
        } else {
            None
        };
        if state.active_trigger != desired {
            state.active_trigger = desired;
            true
        } else {
            false
        }
    });
}

fn resolve_present_monitor_context(
    hwnd: isize,
    dpi_scale: &mut f32,
    pending: &PendingPopoverShow,
    runtime: &ShellRuntime,
) -> (MonitorBoundsPx, f32, ShellWindowLayout, isize, isize, isize) {
    if let Some(ctx) = pending.monitor_ctx {
        let target_scale = ctx.dpi_scale();
        let current_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        if (current_scale - target_scale).abs() > 1e-3 {
            let _ = sync_window_dpi_scale(hwnd, ctx.monitor.dpi);
        }
        *dpi_scale = target_scale;
        let mb_hwnd = if ctx.trigger_owner_hwnd != 0 && !pending.source.is_dock_popover() {
            ctx.trigger_owner_hwnd
        } else {
            runtime.menubar_hwnd_for_monitor(ctx.monitor_id)
        };
        (
            ctx.monitor_bounds_px(),
            target_scale,
            ctx.dock_layout,
            ctx.trigger_dock_hwnd,
            mb_hwnd,
            ctx.monitor_id,
        )
    } else {
        let cur_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        *dpi_scale = cur_scale;
        let default_layout = if pending.source.is_dock_popover() {
            runtime.current_dock_layout()
        } else {
            runtime.current_layout()
        };
        (
            get_primary_monitor_bounds_px(),
            cur_scale,
            default_layout,
            runtime.dock_hwnd(),
            runtime.menubar_hwnd(),
            runtime.primary_monitor_id(),
        )
    }
}

fn sync_control_center_slider_cache(
    ctrl: &PopoverController,
    source: &ActivePopoverSource,
    runtime: &ShellRuntime,
) {
    if matches!(
        source,
        ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter)
    ) {
        *ctrl
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let slider_cache = Arc::clone(&ctrl.slider_rect_win_dip);
        runtime.popover_handle.update(move |st, _| {
            if let Some(r) = st.volume_slider_rect_in_window_dip() {
                *slider_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            }
        });
        if let Some(ref sub_arc) = ctrl.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            let _ = sub.post_state_updated();
        }
    } else {
        *ctrl
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }
}

impl PopoverController {
    /// Opens or toggles a popover anchored at `anchor` with `content` strictly on pointer-down
    /// (`WM_LBUTTONDOWN` for MenuBar triggers) or context menu trigger.
    ///
    /// If `source` matches the currently open `active_source` (and was not just switched via
    /// Hover-to-Switch within the click grace window), closes the popover (Toggle Off) and marks
    /// `consumed_toggle = true` for that press cycle (never reopening on `WM_LBUTTONUP`).
    #[allow(dead_code)]
    pub fn open_or_toggle(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        content: PopoverContent,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.open_or_toggle_on_monitor(source, anchor, None, content, runtime, self_arc);
    }

    /// Monitor-aware variant of [`Self::open_or_toggle`] anchoring Dock popovers onto a specific
    /// monitor's bounds and DPI scale (supporting mixed-DPI multi-monitor secondary Docks).
    pub fn open_or_toggle_on_monitor(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let hover_elapsed_ms = self
            .last_hover_switch_at
            .map(|t| t.elapsed().as_millis() as u64);
        match decide_toggle_transition(self.active_source.as_ref(), &source, hover_elapsed_ms) {
            PopoverToggleDecision::KeepOpenAfterHoverSwitch => {
                self.last_hover_switch_at = None;
                self.consumed_toggle = false;
            }
            PopoverToggleDecision::ToggleOff => {
                self.close(runtime);
                self.consumed_toggle = true;
            }
            PopoverToggleDecision::Open => {
                self.last_hover_switch_at = None;
                self.consumed_toggle = false;
                let animate = self
                    .active_source
                    .as_ref()
                    .is_none_or(ActivePopoverSource::is_tooltip);
                self.show_content_on_monitor(
                    source,
                    anchor,
                    monitor_ctx,
                    content,
                    animate,
                    true,
                    runtime,
                    self_arc,
                );
            }
        }
    }

    /// Shows a lightweight tray tooltip bubble below a MenuBar system tray icon without overriding
    /// any open MenuBar menu, Control Center, or Dock context menu.
    #[allow(dead_code)]
    pub fn show_tray_tooltip(
        &mut self,
        tray_id: String,
        tooltip: String,
        anchor_x_dip: f32,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_tray_tooltip_on_monitor(tray_id, tooltip, anchor_x_dip, None, runtime, self_arc);
    }

    /// Monitor-aware variant of [`Self::show_tray_tooltip`].
    pub fn show_tray_tooltip_on_monitor(
        &mut self,
        tray_id: String,
        tooltip: String,
        anchor_x_dip: f32,
        monitor_ctx: Option<PopoverMonitorContext>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let trimmed = tooltip.trim();
        if trimmed.is_empty() {
            self.close_tooltip_only(runtime);
            return;
        }
        if let Some(ref active) = self.active_source {
            if !active.is_tooltip() {
                return;
            }
            if *active == ActivePopoverSource::TrayTooltip(tray_id.clone())
                && self.last_monitor_ctx.map(|c| c.monitor_id)
                    == monitor_ctx.map(|c| c.monitor_id)
                && self
                    .active_content
                    .as_ref()
                    .is_some_and(|c| matches!(c, PopoverContent::Tooltip(prev) if prev == trimmed))
            {
                return;
            }
        }
        let content = PopoverContent::Tooltip(trimmed.to_string());
        let (tip_w, _) = compute_popover_size_dip(&content);
        let anchor = PopoverAnchor::BelowMenuBar {
            anchor_x_dip: (anchor_x_dip - tip_w * 0.5).max(6.0),
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        };
        if self.hwnd != 0 {
            let expected_tip_gen = self.tooltip_generation;
            let self_weak: Weak<Mutex<Self>> = Arc::downgrade(self_arc);
            let rt_ui = Arc::clone(runtime);
            let arc_ui = Arc::clone(self_arc);
            let source = ActivePopoverSource::TrayTooltip(tray_id);
            let was_visible = self.active_source.is_some();
            runtime.popover_handle.update(move |state, _| {
                let Some(ctrl_arc) = self_weak.upgrade() else {
                    return;
                };
                let Ok(mut ctrl) = ctrl_arc.lock() else {
                    return;
                };
                if ctrl.tooltip_generation != expected_tip_gen {
                    return;
                }
                if let Some(ref active) = ctrl.active_source
                    && !active.is_tooltip()
                {
                    return;
                }
                if was_visible && ctrl.active_source.is_none() {
                    return;
                }
                let animate = ctrl.active_source.is_none();
                ctrl.show_content_with_state(
                    Some(state),
                    source,
                    anchor,
                    monitor_ctx,
                    content,
                    animate,
                    false,
                    &rt_ui,
                    &arc_ui,
                );
            });
            return;
        }

        let animate = self.active_source.is_none();
        self.show_content_on_monitor(
            ActivePopoverSource::TrayTooltip(tray_id),
            anchor,
            monitor_ctx,
            content,
            animate,
            false,
            runtime,
            self_arc,
        );
    }

    /// Transitions the currently open popover in-place to the About This PC card.
    pub fn switch_to_about_pc(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let anchor = self.last_anchor.unwrap_or(PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 8.0,
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        });
        let content = PopoverContent::AboutPc(build_about_pc_state(runtime.locale(), runtime));
        self.show_content(
            ActivePopoverSource::AboutPc,
            anchor,
            content,
            true,
            true,
            runtime,
            self_arc,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn show_content(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_content_on_monitor(
            source,
            anchor,
            None,
            content,
            animate_entrance,
            needs_dismiss_guard,
            runtime,
            self_arc,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show_content_on_monitor(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_content_with_state(
            None,
            source,
            anchor,
            monitor_ctx,
            content,
            animate_entrance,
            needs_dismiss_guard,
            runtime,
            self_arc,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_content_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let _stage = enter_ui_stage(UiStage::PopoverShow);
        self.deferred_release_at = None;
        runtime.set_tooltip_release_delay(None);
        self.consumed_toggle = false;

        // When Hover-to-Switch or in-place resize updates an already-open popover with an active
        // dismiss guard, reuse that guard in-place via `update_target` without tearing down and
        // respawning the low-level mouse/keyboard hook thread.
        let reuse_guard = needs_dismiss_guard
            && self.hwnd != 0
            && self
                .dismiss_guard
                .as_ref()
                .is_some_and(|g| !g.is_dismissed());
        if !reuse_guard {
            self.dismiss_guard = None;
            self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        }
        let expected_gen = self.dismiss_generation;

        let size_dip = compute_popover_size_dip(&content);
        let corner_radius_dip = popover_corner_radius_dip(&content);
        let menubar_trigger = source.menubar_trigger_kind();
        let is_dock_popover = source.is_dock_popover();

        let active_alt = is_alt_key_down();
        runtime.set_option_alt_held(active_alt);
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let (pre_monitor, pre_scale) = monitor_ctx
            .map(|c| (c.monitor_bounds_px(), c.dpi_scale()))
            .unwrap_or_else(|| {
                if self.hwnd == 0 && !self.release_on_close {
                    let ctx = PopoverMonitorContext::primary(runtime);
                    (ctx.monitor_bounds_px(), ctx.dpi_scale())
                } else {
                    (
                        get_primary_monitor_bounds_px(),
                        (runtime.current_layout().scale as f32).max(0.5),
                    )
                }
            });
        let parent_card_rect_px = compute_popover_rect_px(anchor, size_dip, pre_monitor, pre_scale);
        let submenu_side =
            compute_submenu_side_for_content(&content, pre_monitor, parent_card_rect_px, pre_scale);
        let cached_content = content.clone();
        push_popover_state_content(
            state,
            runtime,
            content,
            animate_entrance,
            shadow_margin,
            submenu_side,
            active_alt,
        );
        sync_menubar_active_trigger(runtime, monitor_ctx, menubar_trigger);

        let pending = PendingPopoverShow {
            source: source.clone(),
            anchor,
            monitor_ctx,
            size_dip,
            corner_radius_dip,
            needs_dismiss_guard,
            dismiss_generation: expected_gen,
        };

        let is_cc = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter)
        );
        let is_net_menu = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network)
        );
        let is_nc = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock)
        );
        let is_battery = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Battery)
        );
        let is_window_fan = source.is_window_fan();
        if !is_window_fan {
            if self
                .active_source
                .as_ref()
                .is_some_and(ActivePopoverSource::is_window_fan)
            {
                runtime.dismiss_window_fan_visit();
            } else {
                runtime.clear_window_fan_live_peek();
            }
        }
        if is_cc || is_nc || is_net_menu || is_battery {
            self.hide_volume_hud_now();
        }
        self.active_source = Some(source);
        self.active_content = Some(cached_content);
        self.active_submenu_side = submenu_side;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = Some(parent_card_rect_px);
        self.last_anchor = Some(anchor);
        self.last_monitor_ctx = monitor_ctx;
        runtime.set_popover_open(true, is_dock_popover);
        runtime.set_menubar_popover_open(menubar_trigger.is_some());
        runtime.set_control_center_open(is_cc);
        runtime.set_network_menu_open(is_net_menu);
        runtime.set_notification_center_open(is_nc);
        runtime.set_battery_popover_open(is_battery);
        runtime.set_window_fan_open(is_window_fan);

        if self.hwnd == 0 {
            let card_rect_px = compute_popover_rect_px(anchor, size_dip, pre_monitor, pre_scale);
            self.active_card_rect_px = Some(card_rect_px);
            if !self.release_on_close {
                let frame_dip = [
                    card_rect_px.left as f32 / pre_scale,
                    card_rect_px.top as f32 / pre_scale,
                    size_dip.0.max(1.0),
                    size_dip.1.max(1.0),
                ];
                runtime.popover_handle.update(move |_, tx| {
                    tx.instant();
                    tx.set_window_frame(frame_dip);
                });
                runtime.popover_handle.show();
                return;
            }
            let (outer_rect_px, _) = expand_card_rect_with_shadow_margin_px(
                card_rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                pre_scale,
            );
            let outer_frame_dip = [
                outer_rect_px.left as f32 / pre_scale,
                outer_rect_px.top as f32 / pre_scale,
                (size_dip.0 + 2.0 * POPOVER_SHADOW_MARGIN_DIP).max(1.0),
                (size_dip.1 + 2.0 * POPOVER_SHADOW_MARGIN_DIP).max(1.0),
            ];
            self.pending_show = Some(pending);
            runtime.popover_handle.update(move |_, tx| {
                tx.instant();
                tx.set_window_frame(outer_frame_dip);
            });
            runtime
                .popover_handle
                .set_position((outer_rect_px.left, outer_rect_px.top));
            runtime.popover_handle.show();
            runtime.popover_handle.wake();
            return;
        }

        // Route show through `AppHandle` to cancel any pending queued `Hide` before revealing.
        runtime.popover_handle.show();
        self.present_on_live_hwnd(pending, runtime, self_arc);
    }

    pub(super) fn present_on_live_hwnd(
        &mut self,
        pending: PendingPopoverShow,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.hwnd == 0 {
            return;
        }

        let expected_gen = pending.dismiss_generation;
        let (
            monitor,
            scale,
            dismiss_layout,
            trigger_dock_hwnd,
            trigger_menubar_hwnd,
            trigger_monitor_id,
        ) = resolve_present_monitor_context(self.hwnd, &mut self.dpi_scale, &pending, runtime);
        let card_rect_px =
            compute_popover_rect_px(pending.anchor, pending.size_dip, monitor, scale);
        let (outer_rect_px, inner_card_client_rect_px) =
            expand_card_rect_with_shadow_margin_px(card_rect_px, POPOVER_SHADOW_MARGIN_DIP, scale);
        self.active_card_rect_px = Some(card_rect_px);
        self.active_parent_card_rect_px = Some(card_rect_px);
        self.active_submenu_card_rect_px = None;
        self.active_open_submenu = None;

        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.set_interactive_client_rect(Some(inner_card_client_rect_px));
        }

        let trigger_owner_hwnd = if pending.source.is_dock_popover() {
            trigger_dock_hwnd
        } else {
            trigger_menubar_hwnd
        };
        // Pass `popover_hwnd = 0` so `PopoverDismissTarget` resolves against `card_rect_px`
        // rather than the expanded 20 DIP shadow-margin window rect.
        let dismiss_target = build_popover_dismiss_target(
            0,
            card_rect_px,
            &pending.source,
            pending.anchor,
            trigger_owner_hwnd,
            trigger_monitor_id,
            dismiss_layout,
            scale,
        );
        self.active_dismiss_target = Some(dismiss_target.clone());

        let outer_w_dip = (outer_rect_px.width() as f32) / scale;
        let outer_h_dip = (outer_rect_px.height() as f32) / scale;
        let card_offset_dip = (
            (inner_card_client_rect_px.left as f32) / scale,
            (inner_card_client_rect_px.top as f32) / scale,
        );

        let _ = sync_window_click_through_ex_style(self.hwnd, pending.source.is_tooltip());
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect_px.left, outer_rect_px.top));
        }
        log_info(format!(
            "popover show gen={expected_gen} source={:?} card_rect=({}, {}, {}, {}) outer_rect=({}, {}, {}, {}) card_dip=({:.1}, {:.1}) scale={}",
            pending.source,
            card_rect_px.left,
            card_rect_px.top,
            card_rect_px.right,
            card_rect_px.bottom,
            outer_rect_px.left,
            outer_rect_px.top,
            outer_rect_px.right,
            outer_rect_px.bottom,
            pending.size_dip.0,
            pending.size_dip.1,
            self.dpi_scale
        ));
        let wants_keyboard_focus = matches!(
            pending.source,
            ActivePopoverSource::WidgetGallery | ActivePopoverSource::WidgetSettings(_)
        );
        if !wants_keyboard_focus {
            self.set_keyboard_focusable(false);
        }
        let mut hidden_backdrop = None;
        let hide_dcomp_backdrop =
            runtime.effective_backdrop_disabled() || pending.source.is_window_fan();
        let active_backdrop = if hide_dcomp_backdrop {
            if let Some(bd) = self.backdrop.as_mut() {
                let _ = bd.hide();
            }
            &mut hidden_backdrop
        } else {
            if let (Some(bd), Some(style)) = (
                self.backdrop.as_mut(),
                runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover()),
            ) {
                let _ = bd.set_style(style);
            }
            &mut self.backdrop
        };
        if let Err(err) = show_popover_window_with_margin(
            self.hwnd,
            active_backdrop,
            outer_rect_px,
            card_offset_dip,
            pending.size_dip,
            pending.corner_radius_dip,
            self.dpi_scale,
        ) {
            eprintln!("[shell-app] show_popover_window_with_margin failed: {err}");
            self.close_inner(runtime, false, true);
            return;
        }
        runtime.popover_handle.wake();
        let open_seq = runtime.record_popover_open();
        let src_tag = match &pending.source {
            ActivePopoverSource::MenuBar(k) => format!("MenuBar({k:?})"),
            ActivePopoverSource::DockApp(_) => "DockApp".to_string(),
            ActivePopoverSource::DockWindowFan(_) => "DockWindowFan".to_string(),
            ActivePopoverSource::DockAppsLauncherMenu => "DockAppsLauncherMenu".to_string(),
            ActivePopoverSource::DockDownloadsStack => "DockDownloadsStack".to_string(),
            ActivePopoverSource::DockDownloadsStackMenu => "DockDownloadsStackMenu".to_string(),
            ActivePopoverSource::DockRecycleBin => "DockRecycleBin".to_string(),
            ActivePopoverSource::DockSettings => "DockSettings".to_string(),
            ActivePopoverSource::AboutPc => "AboutPc".to_string(),
            ActivePopoverSource::TrayTooltip(_) => "TrayTooltip".to_string(),
            ActivePopoverSource::WidgetGallery => "WidgetGallery".to_string(),
            ActivePopoverSource::WidgetStackEditor(_) => "WidgetStackEditor".to_string(),
            ActivePopoverSource::WidgetInspector(_) => "WidgetInspector".to_string(),
            ActivePopoverSource::WidgetSettings(_) => "WidgetSettings".to_string(),
            ActivePopoverSource::WidgetCardMenu(_) => "WidgetCardMenu".to_string(),
        };
        shell_win32::log_event(
            "popover_open",
            format!(
                "seq={open_seq} hwnd=0x{:x} src={src_tag} size=({:.0},{:.0}) dpi_scale={:.2} margin={}",
                self.hwnd,
                pending.size_dip.0,
                pending.size_dip.1,
                self.dpi_scale,
                POPOVER_SHADOW_MARGIN_DIP
            ),
        );

        if wants_keyboard_focus {
            self.set_keyboard_focusable(true);
        }

        sync_control_center_slider_cache(self, &pending.source, runtime);
        self.install_or_update_dismiss_guard(
            pending.needs_dismiss_guard,
            dismiss_target,
            expected_gen,
            runtime,
            self_arc,
        );
    }

    /// Synchronizes an open Popover window's `HostBackdropController` immediately when OS
    /// `Reduce Transparency` toggles on or off.
    pub fn sync_reduce_transparency_backdrop(
        &mut self,
        reduce_transparency: bool,
        runtime: &ShellRuntime,
    ) {
        if self.hwnd == 0 || self.active_source.is_none() {
            return;
        }
        if self.active_open_submenu.is_some() {
            self.sync_submenu_geometry(self.active_open_submenu, runtime);
            return;
        }
        let is_fan = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan);
        if reduce_transparency || is_fan {
            if let Some(bd) = self.backdrop.as_mut() {
                let _ = bd.hide();
            }
            return;
        }
        if let (Some(bd), Some(style)) = (
            self.backdrop.as_mut(),
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover()),
        ) {
            let _ = bd.set_style(style);
        }
        let (Some(card_rect_px), Some(content)) =
            (self.active_card_rect_px, self.active_content.as_ref())
        else {
            return;
        };
        let scale = self.dpi_scale.max(0.5);
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let (outer_rect_px, inner_card_client) =
            expand_card_rect_with_shadow_margin_px(card_rect_px, shadow_margin, scale);
        let card_offset_dip = (
            inner_card_client.left as f32 / scale,
            inner_card_client.top as f32 / scale,
        );
        let size_dip = compute_popover_size_dip(content);
        let radius_dip = popover_corner_radius_dip(content);
        let _ = show_popover_window_with_margin(
            self.hwnd,
            &mut self.backdrop,
            outer_rect_px,
            card_offset_dip,
            size_dip,
            radius_dip,
            scale,
        );
    }
}
