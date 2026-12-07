use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, DisplayChangeKind, HostBackdropController, InteractiveHitRegions,
    MenuDragTarget, MenuSurfaceEvent, MenuSurfaceEventHook, MenuSurfaceSubclass,
    SettingChangeEvent, get_hwnd_dpi_scale, hit_test_menubar_and_popover_with_cards_px,
    is_alt_key_down,
};
use shell_ui::{MENUBAR_HEIGHT_DIP, MenuBarPopoverTrigger, MenuBarState, MenuBarTriggerKind};
use shell_win32::{
    MenuSessionAction, MenuSessionEvent, MenuSessionState, MonitorMetrics, PopoverReleaseHit,
    is_debug_log_enabled, log_info, query_system_min_animate, query_system_reduce_motion,
};
use windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER;

use crate::layout::ShellWindowLayout;
use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController,
    handle_menubar_trigger_on_monitor, hard_hide_tray_tooltip_bubble, hide_tray_tooltip_bubble,
    switch_menubar_menu_in_place_on_monitor,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

use super::super::dock_compositor::flush_pending_menubar_reconfigure_unlocked;
use super::super::tray_hover::{TrayHoverSessionState, lock_tray_hover_on_mouse_down};
use super::hit_test::{
    hit_test_trigger_for_monitor, is_cursor_inside_menubar_volume_dip_for_monitor,
    menubar_trigger_to_session, sync_menubar_title_capture_regions_for_monitor,
};
use super::state::MenuBarCompositorState;

struct MenuBarEventCtx<'a> {
    hwnd: isize,
    eff_mon_id: isize,
    is_primary: bool,
    eff_scale: f32,
    rt: &'a Arc<ShellRuntime>,
    pop: &'a Arc<Mutex<PopoverController>>,
    sp: &'a Arc<Mutex<SpotlightController>>,
    hud: &'a Arc<Mutex<VolumeHudController>>,
    hover_weak: &'a Weak<Mutex<TrayHoverSessionState>>,
    cap_regions: &'a InteractiveHitRegions,
    layout_slot: &'a Arc<RwLock<ShellWindowLayout>>,
    pending_reconf: &'a Arc<Mutex<Option<ShellWindowLayout>>>,
    mb_handle: &'a rune::AppHandle<MenuBarState>,
}

impl MenuBarEventCtx<'_> {
    fn current_menubar_ctx(&self) -> PopoverMonitorContext {
        let lay = *self.layout_slot.read().unwrap_or_else(|e| e.into_inner());
        let metrics = MonitorMetrics::from_raw(
            lay.monitor_origin.0,
            lay.monitor_origin.1,
            lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
            lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            (lay.scale * 96.0).round().max(48.0) as u32,
        );
        PopoverMonitorContext::for_menubar(self.eff_mon_id, metrics, lay, self.hwnd)
    }
}

fn handle_menubar_setting_change(ev: SettingChangeEvent, rt_ev: &Arc<ShellRuntime>) {
    if ev.affects_window_animations() {
        rt_ev.sync_os_animation_settings(query_system_reduce_motion(), query_system_min_animate());
    }
    if ev.affects_reduce_transparency() {
        let _ = rt_ev.refresh_personalize_from_os();
    }
    let affects_wallpaper = ev.action == SPI_SETDESKWALLPAPER.0
        || ev.area.as_deref().is_some_and(|a| {
            a.eq_ignore_ascii_case("wallpaper") || a.eq_ignore_ascii_case("desktop")
        });
    if affects_wallpaper {
        let rt_wp = Arc::clone(rt_ev);
        crate::os_services::thread_pool::submit_mta(move || {
            let _ = rt_wp.sample_wallpaper_dot_contrast();
        });
    }
}

fn handle_apple_right_click(
    ctx: &MenuBarEventCtx<'_>,
    trig: MenuBarPopoverTrigger,
    mb_ctx: PopoverMonitorContext,
) {
    let sp_open = ctx.sp.lock().is_ok_and(|sp| sp.is_open());
    if sp_open {
        SpotlightController::close_arc(ctx.sp, ctx.rt);
    }
    shell_win32::cancel_previous_tray_menu_owner();
    let already_apple = ctx
        .pop
        .lock()
        .is_ok_and(|p| p.active_menubar_trigger() == Some(MenuBarTriggerKind::AppleMenu));
    if already_apple {
        if let Ok(mut p) = ctx.pop.lock() {
            p.close(ctx.rt);
        }
        return;
    }
    if let Some((_, fsm_trig)) = menubar_trigger_to_session(trig) {
        let action = ctx
            .rt
            .handle_menu_session(MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig });
        match action {
            MenuSessionAction::OpenPopover { .. } => {
                handle_menubar_trigger_on_monitor(trig, Some(mb_ctx), ctx.rt, ctx.pop, ctx.sp);
                let _ = ctx.rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
                    on_menubar_trigger: Some(fsm_trig),
                    in_menubar: true,
                    popover_hit: None,
                });
                if let Ok(p) = ctx.pop.lock() {
                    p.sync_dismiss_guard_paused(ctx.rt);
                }
            }
            MenuSessionAction::SwitchPopover { .. } => {
                switch_menubar_menu_in_place_on_monitor(trig, Some(mb_ctx), ctx.rt, ctx.pop);
                let _ = ctx.rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
                    on_menubar_trigger: Some(fsm_trig),
                    in_menubar: true,
                    popover_hit: None,
                });
                if let Ok(p) = ctx.pop.lock() {
                    p.sync_dismiss_guard_paused(ctx.rt);
                }
            }
            MenuSessionAction::ClosePopover => {
                if let Ok(mut p) = ctx.pop.lock() {
                    p.close(ctx.rt);
                }
            }
            _ => {}
        }
    }
}

fn handle_menubar_non_trigger_click(
    ctx: &MenuBarEventCtx<'_>,
    mb_ctx: &PopoverMonitorContext,
    client_x: i32,
    client_y: i32,
) {
    let click_screen_x = mb_ctx.dock_layout.menubar_pos_px.0 + client_x;
    let click_screen_y = mb_ctx.dock_layout.menubar_pos_px.1 + client_y;
    let on_tray_icon = ctx.rt.tray_screen_rects.read().ok().is_some_and(|rects| {
        rects
            .items
            .values()
            .any(|r| r.contains_point(click_screen_x, click_screen_y))
    });
    if !on_tray_icon {
        // Dismiss any lingering third-party tray menu (Huorong/WeChat/Electron)
        // when clicking empty MenuBar space, without activating the MenuBar.
        shell_win32::cancel_previous_tray_menu_owner();
    }
    if matches!(
        ctx.rt.handle_menu_session(MenuSessionEvent::PressMenuBarNonTrigger),
        MenuSessionAction::ClosePopover
    ) && let Ok(mut p) = ctx.pop.lock()
    {
        p.close(ctx.rt);
    }
}

fn handle_menubar_mouse_down(
    ctx: &MenuBarEventCtx<'_>,
    msg: u32,
    client_x: i32,
    client_y: i32,
    alt_modifier: bool,
) {
    if let Some(hover_ev) = ctx.hover_weak.upgrade() {
        lock_tray_hover_on_mouse_down(&hover_ev, ctx.rt, ctx.pop);
    } else {
        hard_hide_tray_tooltip_bubble(ctx.rt, ctx.pop);
        ctx.rt.broadcast_to_all_menubars_if(|state| {
            let _ = state.on_tray_mouse_button_down();
            false
        });
    }
    let is_right_down = msg == 0x0204;
    if !is_right_down && !matches!(msg, 0x0201 | 0x0203) {
        return;
    }
    ctx.rt.set_active_focus_monitor(ctx.eff_mon_id);
    let alt_down = alt_modifier || is_alt_key_down();
    ctx.rt.set_option_alt_held(alt_down);
    sync_menubar_title_capture_regions_for_monitor(
        ctx.cap_regions,
        ctx.eff_mon_id,
        ctx.is_primary,
        ctx.eff_scale,
    );
    let x_dip = client_x as f32 / ctx.eff_scale;
    let y_dip = client_y as f32 / ctx.eff_scale;
    let mb_ctx = ctx.current_menubar_ctx();
    let hit_trig = hit_test_trigger_for_monitor(ctx.eff_mon_id, ctx.is_primary, x_dip, y_dip);
    if is_right_down {
        if let Some(trig @ MenuBarPopoverTrigger::AppleMenu { .. }) = hit_trig {
            handle_apple_right_click(ctx, trig, mb_ctx);
        }
        return;
    }
    match hit_trig {
        Some(MenuBarPopoverTrigger::Clock { .. }) if alt_down => {
            let _ = ctx.rt.toggle_do_not_disturb();
            if ctx.rt.is_notification_center_open()
                && let Ok(mut p) = ctx.pop.lock()
            {
                p.refresh_open_notification_center_in_place(ctx.rt, ctx.pop);
            }
        }
        Some(trig) => {
            shell_win32::cancel_previous_tray_menu_owner();
            if let Some((_, fsm_trig)) = menubar_trigger_to_session(trig) {
                let action = ctx
                    .rt
                    .handle_menu_session(MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig });
                match action {
                    MenuSessionAction::OpenPopover { .. } => {
                        handle_menubar_trigger_on_monitor(
                            trig,
                            Some(mb_ctx),
                            ctx.rt,
                            ctx.pop,
                            ctx.sp,
                        );
                    }
                    MenuSessionAction::SwitchPopover { .. } => {
                        switch_menubar_menu_in_place_on_monitor(
                            trig,
                            Some(mb_ctx),
                            ctx.rt,
                            ctx.pop,
                        );
                    }
                    MenuSessionAction::ClosePopover => {
                        if let Ok(mut p) = ctx.pop.lock() {
                            p.close(ctx.rt);
                        }
                    }
                    _ => {}
                }
            }
        }
        None => handle_menubar_non_trigger_click(ctx, &mb_ctx, client_x, client_y),
    }
}

fn handle_menubar_drag_move(
    ctx: &MenuBarEventCtx<'_>,
    mb_ctx: PopoverMonitorContext,
    screen_x: i32,
    screen_y: i32,
) {
    if ctx.rt.menu_session_active_drag().is_some() {
        return;
    }
    let pop_hwnd = ctx.rt.popover_hwnd();
    let pop_card_rects = ctx
        .pop
        .lock()
        .map(|p| p.active_card_rects_px())
        .unwrap_or_default();
    match hit_test_menubar_and_popover_with_cards_px(
        screen_x,
        screen_y,
        ctx.hwnd,
        pop_hwnd,
        &pop_card_rects,
    ) {
        MenuDragTarget::MenuBar { client_dip, .. } => {
            let fsm_opt = hit_test_trigger_for_monitor(
                ctx.eff_mon_id,
                ctx.is_primary,
                client_dip.0,
                client_dip.1,
            )
            .and_then(menubar_trigger_to_session);
            if let Some((ui_trig, fsm_t)) = fsm_opt
                && matches!(
                    ctx.rt.handle_menu_session(MenuSessionEvent::MoveOverMenuBarTrigger {
                        trigger: Some(fsm_t),
                    }),
                    MenuSessionAction::SwitchPopover { .. }
                )
            {
                switch_menubar_menu_in_place_on_monitor(ui_trig, Some(mb_ctx), ctx.rt, ctx.pop);
            }
            ctx.rt.popover_handle.update(|st, _| {
                let _ = st.set_drag_hover_point(None);
            });
        }
        MenuDragTarget::Popover { client_dip, .. } => {
            let in_card = ctx
                .pop
                .lock()
                .ok()
                .is_some_and(|p| p.is_window_point_in_card_dip(client_dip.0, client_dip.1));
            if in_card {
                let _ = ctx.rt.handle_menu_session(MenuSessionEvent::EnterPopoverContent);
                ctx.rt.popover_handle.update(move |st, _| {
                    let _ = st.set_drag_hover_point(Some(client_dip));
                });
            } else {
                ctx.rt.popover_handle.update(|st, _| {
                    let _ = st.set_drag_hover_point(None);
                });
            }
        }
        MenuDragTarget::Outside => {
            ctx.rt.popover_handle.update(|st, _| {
                let _ = st.set_drag_hover_point(None);
            });
        }
    }
}

fn handle_menubar_mouse_move(
    ctx: &MenuBarEventCtx<'_>,
    client_x: i32,
    client_y: i32,
    screen_x: i32,
    screen_y: i32,
    left_button_down: bool,
) {
    sync_menubar_title_capture_regions_for_monitor(
        ctx.cap_regions,
        ctx.eff_mon_id,
        ctx.is_primary,
        ctx.eff_scale,
    );
    let mb_ctx = ctx.current_menubar_ctx();
    if left_button_down {
        handle_menubar_drag_move(ctx, mb_ctx, screen_x, screen_y);
    } else if ctx.rt.active_menu_session_trigger().is_some()
        && ctx.rt.menu_session_active_drag().is_none()
    {
        let x_dip = client_x as f32 / ctx.eff_scale;
        let y_dip = client_y as f32 / ctx.eff_scale;
        if let Some((ui_trig, fsm_t)) =
            hit_test_trigger_for_monitor(ctx.eff_mon_id, ctx.is_primary, x_dip, y_dip)
                .and_then(menubar_trigger_to_session)
            && matches!(
                ctx.rt.handle_menu_session(MenuSessionEvent::MoveOverMenuBarTrigger {
                    trigger: Some(fsm_t),
                }),
                MenuSessionAction::SwitchPopover { .. }
            )
        {
            switch_menubar_menu_in_place_on_monitor(ui_trig, Some(mb_ctx), ctx.rt, ctx.pop);
        }
    }
}

fn handle_menubar_mouse_up(ctx: &MenuBarEventCtx<'_>, screen_x: i32, screen_y: i32) {
    if ctx.rt.menu_session_active_drag().is_some()
        || ctx.rt.menu_session_state() == MenuSessionState::Idle
    {
        return;
    }
    let pop_hwnd = ctx.rt.popover_hwnd();
    let pop_card_rects = ctx
        .pop
        .lock()
        .map(|p| p.active_card_rects_px())
        .unwrap_or_default();
    let alt_held = ctx.rt.is_option_alt_held();
    let (on_menubar_trigger, in_menubar, popover_hit, pop_dip) =
        match hit_test_menubar_and_popover_with_cards_px(
            screen_x,
            screen_y,
            ctx.hwnd,
            pop_hwnd,
            &pop_card_rects,
        ) {
            MenuDragTarget::MenuBar { client_dip, .. } => {
                let on_trig = hit_test_trigger_for_monitor(
                    ctx.eff_mon_id,
                    ctx.is_primary,
                    client_dip.0,
                    client_dip.1,
                )
                .and_then(menubar_trigger_to_session)
                .map(|(_, t)| t);
                (on_trig, true, None, None)
            }
            MenuDragTarget::Popover { client_dip, .. } => {
                let pop_hit = ctx.pop.lock().ok().map(|p| {
                    if let Some(hit) =
                        p.hit_test_active_menu(client_dip.0, client_dip.1, alt_held)
                    {
                        if hit.enabled {
                            PopoverReleaseHit::EnabledMenuItem { item_id: hit.id }
                        } else {
                            PopoverReleaseHit::DisabledOrStaticArea
                        }
                    } else if p.is_window_point_in_card_dip(client_dip.0, client_dip.1) {
                        PopoverReleaseHit::DisabledOrStaticArea
                    } else {
                        PopoverReleaseHit::OutsideCard
                    }
                });
                (None, false, pop_hit, Some(client_dip))
            }
            MenuDragTarget::Outside => (None, false, Some(PopoverReleaseHit::OutsideCard), None),
        };
    let action = ctx.rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger,
        in_menubar,
        popover_hit,
    });
    match action {
        MenuSessionAction::SettleSticky { .. } => {
            if let Ok(p) = ctx.pop.lock() {
                p.sync_dismiss_guard_paused(ctx.rt);
            }
        }
        MenuSessionAction::ExecuteMenuItem { .. } => {
            if let Some(pt) = pop_dip
                && let Ok(p) = ctx.pop.lock()
                && let Some(hit) = p.hit_test_active_menu(pt.0, pt.1, alt_held)
            {
                ctx.rt.popover_handle.update(move |st, tx| {
                    if st.execute_menu_hit_with_flash(&hit) {
                        tx.wake_after(Duration::from_millis(8));
                    }
                });
            }
        }
        MenuSessionAction::ClosePopover => {
            if let Ok(mut p) = ctx.pop.lock() {
                p.close(ctx.rt);
            }
        }
        _ => {}
    }
}

fn handle_menubar_capture_changed(ctx: &MenuBarEventCtx<'_>) {
    if matches!(
        ctx.rt.menu_session_state(),
        MenuSessionState::OpeningPress { .. } | MenuSessionState::ClosingPress
    ) && let Ok(mut p) = ctx.pop.lock()
    {
        p.close(ctx.rt);
    }
    ctx.mb_handle.update_if(|state, tx| {
        if state.is_tray_press_or_drag_active() {
            state.cancel_tray_drag(tx.clock())
        } else {
            false
        }
    });
}

fn handle_menubar_mouse_leave(ctx: &MenuBarEventCtx<'_>) {
    hide_tray_tooltip_bubble(ctx.rt, ctx.pop);
    ctx.mb_handle.update_if(|state, _| {
        let mut cleared = false;
        if state.tray_tooltip.hovered().is_some() || state.tray_tooltip.tooltip_visible() {
            let _ = state.tray_tooltip.leave_zone();
            if let Some(ref move_cb) = state.callbacks.on_tray_pointer_move {
                move_cb(None);
            }
            if let Some(ref hover_cb) = state.callbacks.on_tray_hover {
                hover_cb(None);
            }
            cleared = true;
        }
        cleared
    });
}

fn handle_menubar_mouse_wheel(
    ctx: &MenuBarEventCtx<'_>,
    delta: i16,
    client_x: i32,
    client_y: i32,
) {
    let x_dip = client_x as f32 / ctx.eff_scale;
    let y_dip = client_y as f32 / ctx.eff_scale;
    let menubar_w = ctx
        .layout_slot
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .menubar_size_dip
        .0;
    if x_dip >= menubar_w * 0.5
        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip)
        && !is_cursor_inside_menubar_volume_dip_for_monitor(
            ctx.eff_mon_id,
            ctx.is_primary,
            x_dip,
            y_dip,
        )
    {
        let notches = (f32::from(delta) / 120.0).round() as i32;
        let step_pct = (notches * 4).clamp(-20, 20) as i8;
        if step_pct != 0 {
            let (applied, desired_muted) = ctx.rt.apply_user_volume_delta(step_pct);
            if !ctx.rt.is_control_center_open()
                && let Ok(mut hud) = ctx.hud.lock()
            {
                hud.show(applied, desired_muted, ctx.rt, monotonic_now_ms());
            }
        }
    }
}

struct EventHookDeps {
    hwnd: isize,
    fixed_mon_id: isize,
    is_primary: bool,
    mb_handle: rune::AppHandle<MenuBarState>,
    cap_regions: InteractiveHitRegions,
    layout_slot: Arc<RwLock<ShellWindowLayout>>,
    pending_reconf: Arc<Mutex<Option<ShellWindowLayout>>>,
    rt_weak: Weak<ShellRuntime>,
    pop_weak: Weak<Mutex<PopoverController>>,
    sp_weak: Weak<Mutex<SpotlightController>>,
    hud_weak: Weak<Mutex<VolumeHudController>>,
    hover_weak: Weak<Mutex<TrayHoverSessionState>>,
}

fn build_menubar_surface_event_hook(deps: EventHookDeps) -> MenuSurfaceEventHook {
    Arc::new(move |ev| {
        let (Some(rt_ev), Some(pop_ev), Some(sp_ev), Some(hud_ev)) = (
            deps.rt_weak.upgrade(),
            deps.pop_weak.upgrade(),
            deps.sp_weak.upgrade(),
            deps.hud_weak.upgrade(),
        ) else {
            return;
        };
        let eff_mon_id = if deps.is_primary {
            let pid = rt_ev.primary_monitor_id();
            if pid != 0 { pid } else { deps.fixed_mon_id }
        } else {
            deps.fixed_mon_id
        };
        let ctx = MenuBarEventCtx {
            hwnd: deps.hwnd,
            eff_mon_id,
            is_primary: deps.is_primary,
            eff_scale: get_hwnd_dpi_scale(deps.hwnd).max(0.5),
            rt: &rt_ev,
            pop: &pop_ev,
            sp: &sp_ev,
            hud: &hud_ev,
            hover_weak: &deps.hover_weak,
            cap_regions: &deps.cap_regions,
            layout_slot: &deps.layout_slot,
            pending_reconf: &deps.pending_reconf,
            mb_handle: &deps.mb_handle,
        };
        match ev {
            MenuSurfaceEvent::AltKeyChanged { alt_down } => {
                ctx.rt.set_option_alt_held(alt_down);
            }
            MenuSurfaceEvent::SettingChange(ev) => handle_menubar_setting_change(ev, ctx.rt),
            MenuSurfaceEvent::MouseDown {
                msg: msg @ (0x0201 | 0x0203 | 0x0204 | 0x0207),
                client_x,
                client_y,
                modifiers,
                ..
            } => handle_menubar_mouse_down(&ctx, msg, client_x, client_y, modifiers.alt),
            MenuSurfaceEvent::MouseMove {
                client_x,
                client_y,
                screen_x,
                screen_y,
                left_button_down,
                ..
            } => handle_menubar_mouse_move(
                &ctx,
                client_x,
                client_y,
                screen_x,
                screen_y,
                left_button_down,
            ),
            MenuSurfaceEvent::MouseUp {
                msg: 0x0202,
                screen_x,
                screen_y,
                ..
            } => handle_menubar_mouse_up(&ctx, screen_x, screen_y),
            MenuSurfaceEvent::CaptureChanged => handle_menubar_capture_changed(&ctx),
            MenuSurfaceEvent::MouseLeave => handle_menubar_mouse_leave(&ctx),
            MenuSurfaceEvent::StateUpdated => {
                flush_pending_menubar_reconfigure_unlocked(
                    ctx.is_primary,
                    ctx.eff_mon_id,
                    ctx.pending_reconf,
                );
                sync_menubar_title_capture_regions_for_monitor(
                    ctx.cap_regions,
                    ctx.eff_mon_id,
                    ctx.is_primary,
                    ctx.eff_scale,
                );
                ctx.mb_handle.wake();
            }
            MenuSurfaceEvent::MouseWheel {
                delta,
                client_x,
                client_y,
                ..
            } => handle_menubar_mouse_wheel(&ctx, delta, client_x, client_y),
            _ => {}
        }
    })
}

impl MenuBarCompositorState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        monitor_id: isize,
        layout: ShellWindowLayout,
        menubar_app_handle: rune::AppHandle<MenuBarState>,
        on_display_change: Arc<dyn Fn(DisplayChangeKind) + Send + Sync>,
        hover_session: &Arc<Mutex<TrayHoverSessionState>>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        spotlight: &Arc<Mutex<SpotlightController>>,
        volume_hud: &Arc<Mutex<VolumeHudController>>,
    ) {
        if monitor_id != 0 {
            self.monitor_id = monitor_id;
        }
        *self.layout_slot.write().unwrap_or_else(|e| e.into_inner()) = layout;
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        // NOTE: `configure_menubar_overlay_window` and initial `position_window_px` were already
        // executed OUTSIDE `Mutex<MenuBarCompositorState>` by `prepare_menubar_hwnd_unlocked`.
        let click_logger = is_debug_log_enabled().then(|| {
            Arc::new(|msg: u32, x: i32, y: i32| {
                log_info(format!("menubar click msg=0x{msg:x} client=({x}, {y})"));
            }) as Arc<dyn Fn(u32, i32, i32) + Send + Sync>
        });
        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        let eff_mon_init = if self.is_primary {
            let pid = runtime.primary_monitor_id();
            if pid != 0 { pid } else { self.monitor_id }
        } else {
            self.monitor_id
        };
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            eff_mon_init,
            self.is_primary,
            scale,
        );

        let event_hook = build_menubar_surface_event_hook(EventHookDeps {
            hwnd,
            fixed_mon_id: self.monitor_id,
            is_primary: self.is_primary,
            mb_handle: menubar_app_handle,
            cap_regions: self.capture_regions.clone(),
            layout_slot: Arc::clone(&self.layout_slot),
            pending_reconf: Arc::clone(&self.pending_reconfigure),
            rt_weak: Arc::downgrade(runtime),
            pop_weak: Arc::downgrade(popovers),
            sp_weak: Arc::downgrade(spotlight),
            hud_weak: Arc::downgrade(volume_hud),
            hover_weak: Arc::downgrade(hover_session),
        });

        match MenuSurfaceSubclass::install_with_events(
            hwnd,
            false,
            click_logger,
            Some(on_display_change),
            Some(event_hook),
        ) {
            Ok(sub) => {
                sub.set_capture_on_left_down(true);
                sub.set_capture_hit_regions(Some(self.capture_regions.clone()));
                sub.set_menubar_full_client_hit_test(true);
                sub.set_interactive_client_rect(Some(layout.menubar_interactive_client_rect_px()));
                if self.is_primary && !runtime.is_headless {
                    if !sub.enable_raw_mouse_input() {
                        eprintln!("[shell-app] MenuBar enable_raw_mouse_input failed");
                    } else {
                        runtime.set_raw_mouse_dy_handle(Some(sub.raw_mouse_dy_handle()));
                        runtime.set_raw_mouse_abs_handle(Some(sub.raw_mouse_is_absolute_handle()));
                    }
                }
                self.pending_dpi_slot = Some(sub.pending_dpi_slot());
                self.surface_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] MenuBar MenuSurfaceSubclass failed: {err}"),
        }
        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        self.dpi_scale = scale;
        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::dock_and_menubar()) {
            Ok(controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: MenuBar HostBackdrop fell back to raw HostBackdropBrush (no D2D1 effect)"
                    );
                }
                self.backdrop = Some(controller);
                let (w, h) = if self.size_dip.0 > 0.0 {
                    self.size_dip
                } else {
                    layout.menubar_size_dip
                };
                self.apply_geometry(w, h, scale);
            }
            Err(err) => eprintln!("[shell-app] MenuBar HostBackdropController failed: {err}"),
        }
    }
}
