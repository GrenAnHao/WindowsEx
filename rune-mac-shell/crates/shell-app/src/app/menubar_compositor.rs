//! Primary and per-monitor secondary `MenuBar` compositor attachments, title-capture hit
//! regions, and dynamic `SecondaryMenuBarHost` lifecycle management.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use rune::{App, AppSpec, WindowHandle, WindowSpec};
use shell_compositor::{
    BackdropRegion, BackdropStyle, DisplayChangeKind, HostBackdropController,
    InteractiveHitRegions, MenuDragTarget, MenuSurfaceEvent, MenuSurfaceSubclass, PendingDpiSlot,
    RectPx, ensure_menubar_overlay_topmost_interactive, get_hwnd_dpi_scale,
    hit_test_menubar_and_popover_with_cards_px, is_alt_key_down, set_menubar_fullscreen_hidden,
};
use shell_ui::{
    DockLayoutConfig, MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarCallbacks,
    MenuBarPopoverTrigger, MenuBarState, MenuBarTriggerKind, hit_test_menubar_trigger_dip,
    menubar::{
        clear_menubar_trigger_rects_for_monitor, hit_test_menubar_trigger_dip_for_monitor,
        menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor,
    },
    menubar_poll, menubar_view,
};
use shell_win32::{
    DisplayDescriptor, MenuSessionAction, MenuSessionEvent, MenuSessionState, MenuSessionTrigger,
    MonitorMetrics, PopoverReleaseHit, enumerate_all_monitor_metrics,
    install_menubar_appbar_subclass, is_debug_log_enabled, log_info, query_system_min_animate,
    query_system_reduce_motion, unregister_menubar_appbar_hwnd,
};
use windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER;

use crate::layout::{
    MAX_GPU_SURFACE_DIM_PX, ShellWindowLayout, compute_shell_layout,
    menubar_interactive_client_rect_px,
};
use crate::multi_monitor::{
    SecondaryMenuBarRuntime, compute_monitor_shell_layout, format_secondary_menubar_window_key,
    plan_secondary_menubar_reconciliation, resolve_menubar_backdrop_mode,
};
use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController,
    handle_menubar_trigger_on_monitor, hard_hide_tray_tooltip_bubble, hide_tray_tooltip_bubble,
    switch_menubar_menu_in_place_on_monitor,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

use super::bootstrap::{
    apply_system_status, build_fast_initial_menubar_state, extract_win32_hwnd,
    shell_overlay_window_options,
};
use super::dock_compositor::{
    flush_pending_menubar_reconfigure_unlocked, prepare_menubar_hwnd_unlocked,
};
use super::tray_hover::{
    TrayHoverSessionState, build_live_menubar_callbacks, lock_tray_hover_on_mouse_down,
};

/// Global slot cleared on exit so `App::on_window_geometry` (plain `fn` pointer) can forward
/// MenuBar resize/DPI events to `MenuBarCompositorState`.
pub(crate) static MENUBAR_COMPOSITOR_SLOT: OnceLock<Mutex<Option<Arc<Mutex<MenuBarCompositorState>>>>> =
    OnceLock::new();


pub(crate) fn menubar_trigger_to_session(
    trigger: MenuBarPopoverTrigger,
) -> Option<(MenuBarPopoverTrigger, MenuSessionTrigger)> {
    let fsm_trig = match trigger.kind() {
        MenuBarTriggerKind::AppleMenu => MenuSessionTrigger::Apple,
        MenuBarTriggerKind::WindowMenu => MenuSessionTrigger::Window,
        MenuBarTriggerKind::WorkspaceMenu => MenuSessionTrigger::Workspace,
        MenuBarTriggerKind::Network => MenuSessionTrigger::Network,
        MenuBarTriggerKind::ControlCenter => MenuSessionTrigger::ControlCenter,
        MenuBarTriggerKind::Clock => MenuSessionTrigger::NotificationCenter,
    };
    Some((trigger, fsm_trig))
}

pub(crate) fn trigger_rects_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    kind: MenuBarTriggerKind,
) -> Vec<[f32; 4]> {
    let rects = menubar_trigger_rects_dip_for_monitor(monitor_id, kind, f32::NAN);
    if rects.is_empty() && is_primary {
        menubar_trigger_rects_dip(kind, f32::NAN)
    } else {
        rects
    }
}

pub(crate) fn hit_test_trigger_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> Option<MenuBarPopoverTrigger> {
    hit_test_menubar_trigger_dip_for_monitor(monitor_id, x_dip, y_dip).or_else(|| {
        if is_primary {
            hit_test_menubar_trigger_dip(x_dip, y_dip)
        } else {
            None
        }
    })
}

pub(crate) fn sync_menubar_title_capture_regions_for_monitor(
    regions: &InteractiveHitRegions,
    monitor_id: isize,
    is_primary: bool,
    scale: f32,
) {
    let mut rects = Vec::with_capacity(7);
    for kind in [
        MenuBarTriggerKind::AppleMenu,
        MenuBarTriggerKind::WindowMenu,
        MenuBarTriggerKind::WorkspaceMenu,
        MenuBarTriggerKind::Network,
        MenuBarTriggerKind::ControlCenter,
    ] {
        for r in trigger_rects_for_monitor(monitor_id, is_primary, kind) {
            rects.push(RectPx::from_dip(r[0], r[1], r[2], r[3], scale));
        }
    }
    regions.set_regions(&rects);
}

pub(crate) fn is_cursor_inside_menubar_volume_dip_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> bool {
    if !(0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip) {
        return false;
    }
    let cc_rects =
        trigger_rects_for_monitor(monitor_id, is_primary, MenuBarTriggerKind::ControlCenter);
    if let Some(vol_r) = cc_rects.first() {
        return x_dip >= vol_r[0]
            && x_dip <= vol_r[0] + vol_r[2]
            && y_dip >= vol_r[1]
            && y_dip <= vol_r[1] + vol_r[3];
    }
    false
}

/// Live Win32 compositor attachment for one `MenuBar` window (primary or secondary monitor,
/// fixed `28 DIP` height).
pub(crate) struct MenuBarCompositorState {
    pub(crate) monitor_id: isize,
    pub(crate) is_primary: bool,
    pub(crate) layout_slot: Arc<RwLock<ShellWindowLayout>>,
    pub(crate) pending_reconfigure: Arc<Mutex<Option<ShellWindowLayout>>>,
    pub(crate) window_handle: Option<WindowHandle>,
    pub(crate) hwnd: isize,
    pub(crate) dpi_scale: f32,
    pub(crate) size_dip: (f32, f32),
    pub(crate) backdrop_mode: MenuBarBackdropMode,
    pub(crate) reduce_transparency: bool,
    pub(crate) fullscreen_hidden: bool,
    pub(crate) backdrop_visible_applied: bool,
    pub(crate) capture_regions: InteractiveHitRegions,
    pub(crate) surface_subclass: Option<MenuSurfaceSubclass>,
    pub(crate) pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    pub(crate) backdrop: Option<HostBackdropController>,
}

impl MenuBarCompositorState {
    pub(crate) fn new() -> Self {
        Self::new_for_monitor(0, true, compute_shell_layout((0, 0), (1920, 1080), 1.0))
    }

    pub(crate) fn new_for_monitor(monitor_id: isize, is_primary: bool, layout: ShellWindowLayout) -> Self {
        Self {
            monitor_id,
            is_primary,
            layout_slot: Arc::new(RwLock::new(layout)),
            pending_reconfigure: Arc::new(Mutex::new(None)),
            window_handle: None,
            hwnd: 0,
            dpi_scale: layout.scale.max(0.5) as f32,
            size_dip: layout.menubar_size_dip,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            reduce_transparency: false,
            fullscreen_hidden: false,
            backdrop_visible_applied: false,
            capture_regions: InteractiveHitRegions::new(),
            surface_subclass: None,
            pending_dpi_slot: None,
            backdrop: None,
        }
    }

    pub(crate) fn with_initial_appearance(
        mut self,
        backdrop_mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) -> Self {
        self.backdrop_mode = backdrop_mode;
        self.reduce_transparency = reduce_transparency;
        self
    }

    pub(crate) fn desired_backdrop_region(&self) -> Option<(BackdropRegion, f32)> {
        if self.fullscreen_hidden
            || self.reduce_transparency
            || self.backdrop_mode == MenuBarBackdropMode::TahoeTransparent
        {
            return None;
        }
        if self.size_dip.0 > 0.0 && self.size_dip.1 > 0.0 {
            Some((
                BackdropRegion::new(0.0, 0.0, self.size_dip.0, self.size_dip.1, 0.0),
                self.dpi_scale.max(0.5),
            ))
        } else {
            None
        }
    }

    pub(crate) fn reconcile_backdrop_visibility(&mut self, force_update: bool) {
        let desired = self.desired_backdrop_region();
        if let Some(backdrop) = self.backdrop.as_mut() {
            match desired {
                Some((region, scale)) => {
                    if force_update || !self.backdrop_visible_applied {
                        match backdrop.update_region(region, scale) {
                            Ok(()) => self.backdrop_visible_applied = true,
                            Err(err) => eprintln!(
                                "[shell-app] MenuBar HostBackdrop update_region failed: {err}"
                            ),
                        }
                    }
                }
                None => {
                    if force_update || self.backdrop_visible_applied {
                        let _ = backdrop.hide();
                        self.backdrop_visible_applied = false;
                    }
                }
            }
        } else {
            self.backdrop_visible_applied = false;
        }
    }

    pub(crate) fn current_monitor_context(&self, runtime: &ShellRuntime) -> PopoverMonitorContext {
        let lay = *self.layout_slot.read().unwrap_or_else(|e| e.into_inner());
        let metrics = MonitorMetrics::from_raw(
            lay.monitor_origin.0,
            lay.monitor_origin.1,
            lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
            lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            (lay.scale * 96.0).round().max(48.0) as u32,
        );
        let eff_id = if self.is_primary {
            let pid = runtime.primary_monitor_id();
            if pid != 0 { pid } else { self.monitor_id }
        } else {
            self.monitor_id
        };
        PopoverMonitorContext::for_menubar(eff_id, metrics, lay, self.hwnd)
    }

    /// Synchronizes the DirectComposition `HostBackdrop` visual strictly after Rune presents a
    /// frame with `(mode, reduce_transparency)`, preventing dual-slot DWM desynchronization and
    /// ensuring secondary MenuBars never get stuck with a hidden `HostBackdrop` in `FrostedBar`.
    pub(crate) fn sync_presented_backdrop_mode(
        &mut self,
        mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) {
        let mode_changed =
            self.backdrop_mode != mode || self.reduce_transparency != reduce_transparency;
        self.backdrop_mode = mode;
        self.reduce_transparency = reduce_transparency;
        if self.fullscreen_hidden {
            return;
        }
        let want_backdrop =
            !reduce_transparency && mode != MenuBarBackdropMode::TahoeTransparent;
        if !mode_changed && self.backdrop_visible_applied == want_backdrop {
            return;
        }
        self.reconcile_backdrop_visibility(mode_changed);
    }

    pub(crate) fn begin_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if self.hwnd == 0 {
            return;
        }
        if let Some(backdrop) = self.backdrop.as_mut() {
            let _ = backdrop.hide();
        }
    }

    pub(crate) fn finish_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(true);
        }
        if self.hwnd == 0 {
            return;
        }
        if let Err(err) =
            set_menubar_fullscreen_hidden(self.hwnd, true, self.backdrop.as_mut(), None)
        {
            eprintln!("[shell-app] MenuBar finish_fullscreen_hide failed: {err}");
        }
    }

    pub(crate) fn begin_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(false);
        }
        if self.hwnd == 0 {
            return;
        }
        let restore_region = self.desired_backdrop_region();
        match set_menubar_fullscreen_hidden(
            self.hwnd,
            false,
            self.backdrop.as_mut(),
            restore_region,
        ) {
            Ok(()) => {
                self.backdrop_visible_applied = restore_region.is_some() && self.backdrop.is_some();
            }
            Err(err) => {
                eprintln!("[shell-app] MenuBar begin_fullscreen_show failed: {err}");
            }
        }
    }

    pub(crate) fn finish_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        self.apply_geometry(self.size_dip.0, self.size_dip.1, self.dpi_scale);
        if self.hwnd != 0 {
            let _ = ensure_menubar_overlay_topmost_interactive(self.hwnd);
        }
    }

    pub(crate) fn apply_geometry(&mut self, width_dip: f32, height_dip: f32, scale: f32) {
        self.size_dip = (width_dip, height_dip);
        self.dpi_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else if self.hwnd != 0 {
            get_hwnd_dpi_scale(self.hwnd)
        } else {
            1.0
        };
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            self.monitor_id,
            self.is_primary,
            self.dpi_scale,
        );
        // Always lock `MenuSurfaceSubclass` interactive hit rect to pure local client coordinates
        // `(0, 0, client_w, client_h)` — NEVER carrying negative X or positive Y monitor origin!
        if width_dip > 0.0 && height_dip > 0.0 {
            let client_w_px = (width_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            let client_h_px = (height_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            if let Some(ref sub) = self.surface_subclass {
                sub.set_interactive_client_rect(Some(menubar_interactive_client_rect_px((
                    client_w_px,
                    client_h_px,
                ))));
            }
        }
        if self.fullscreen_hidden {
            return;
        }
        self.reconcile_backdrop_visibility(true);
    }

    /// Enqueues an unlocked atomic MenuBar reposition/DPI resync to execute on the next top-level
    /// `WM_APP_STATE_UPDATED` pump tick (NEVER invokes `SetWindowPos` while locked!).
    pub(crate) fn enqueue_reconfigure_layout(&mut self, layout: ShellWindowLayout) {
        *self.layout_slot.write().unwrap_or_else(|e| e.into_inner()) = layout;
        if self.hwnd == 0 {
            return;
        }
        *self
            .pending_reconfigure
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(layout);
        let _ = self.post_state_updated();
    }

    pub(crate) fn post_state_updated(&self) -> bool {
        self.surface_subclass
            .as_ref()
            .is_some_and(MenuSurfaceSubclass::post_state_updated)
    }

    pub(crate) fn begin_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            let _ = sub.begin_drag_capture();
        }
    }

    pub(crate) fn end_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.end_drag_capture();
        }
    }

    pub(crate) fn detach_hwnd(&mut self, runtime: &ShellRuntime) {
        let old_hwnd = self.hwnd;
        self.pending_dpi_slot = None;
        self.surface_subclass = None;
        self.backdrop = None;
        self.window_handle = None;
        self.hwnd = 0;
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)]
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

        let rt_weak = Arc::downgrade(runtime);
        let pop_weak = Arc::downgrade(popovers);
        let sp_weak = Arc::downgrade(spotlight);
        let hud_weak = Arc::downgrade(volume_hud);
        let hover_weak = Arc::downgrade(hover_session);
        let cap_regions = self.capture_regions.clone();
        let layout_slot_ev = Arc::clone(&self.layout_slot);
        let pending_reconf_ev = Arc::clone(&self.pending_reconfigure);
        let fixed_mon_id = self.monitor_id;
        let is_primary = self.is_primary;
        let mb_handle_ev = menubar_app_handle;
        let event_hook: shell_compositor::MenuSurfaceEventHook = Arc::new(move |ev| {
            let (Some(rt_ev), Some(pop_ev), Some(sp_ev), Some(hud_ev)) = (
                rt_weak.upgrade(),
                pop_weak.upgrade(),
                sp_weak.upgrade(),
                hud_weak.upgrade(),
            ) else {
                return;
            };
            let eff_mon_id = if is_primary {
                let pid = rt_ev.primary_monitor_id();
                if pid != 0 { pid } else { fixed_mon_id }
            } else {
                fixed_mon_id
            };
            let current_menubar_ctx = || {
                let lay = *layout_slot_ev.read().unwrap_or_else(|e| e.into_inner());
                let metrics = MonitorMetrics::from_raw(
                    lay.monitor_origin.0,
                    lay.monitor_origin.1,
                    lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
                    lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
                    (lay.scale * 96.0).round().max(48.0) as u32,
                );
                PopoverMonitorContext::for_menubar(eff_mon_id, metrics, lay, hwnd)
            };
            let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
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
                    let affects_wallpaper = ev.action == SPI_SETDESKWALLPAPER.0
                        || ev.area.as_deref().is_some_and(|a| {
                            a.eq_ignore_ascii_case("wallpaper")
                                || a.eq_ignore_ascii_case("desktop")
                        });
                    if affects_wallpaper {
                        let rt_wp = Arc::clone(&rt_ev);
                        crate::os_services::thread_pool::submit_mta(move || {
                            let _ = rt_wp.sample_wallpaper_dot_contrast();
                        });
                    }
                }
                MenuSurfaceEvent::MouseDown {
                    msg: msg @ (0x0201 | 0x0203 | 0x0204 | 0x0207),
                    client_x,
                    client_y,
                    modifiers,
                    ..
                } => {
                    if let Some(hover_ev) = hover_weak.upgrade() {
                        lock_tray_hover_on_mouse_down(&hover_ev, &rt_ev, &pop_ev);
                    } else {
                        hard_hide_tray_tooltip_bubble(&rt_ev, &pop_ev);
                        rt_ev.broadcast_to_all_menubars_if(|state| {
                            let _ = state.on_tray_mouse_button_down();
                            false
                        });
                    }
                    let is_right_down = msg == 0x0204;
                    if !is_right_down && !matches!(msg, 0x0201 | 0x0203) {
                        return;
                    }
                    rt_ev.set_active_focus_monitor(eff_mon_id);
                    let alt_down = modifiers.alt || is_alt_key_down();
                    rt_ev.set_option_alt_held(alt_down);
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    let x_dip = client_x as f32 / eff_scale;
                    let y_dip = client_y as f32 / eff_scale;
                    let mb_ctx = current_menubar_ctx();
                    let hit_trig = hit_test_trigger_for_monitor(eff_mon_id, is_primary, x_dip, y_dip);
                    if is_right_down {
                        if let Some(trig @ MenuBarPopoverTrigger::AppleMenu { .. }) = hit_trig {
                            let sp_open = sp_ev.lock().is_ok_and(|sp| sp.is_open());
                            if sp_open {
                                SpotlightController::close_arc(&sp_ev, &rt_ev);
                            }
                            shell_win32::cancel_previous_tray_menu_owner();
                            let already_apple = pop_ev.lock().is_ok_and(|p| {
                                p.active_menubar_trigger() == Some(MenuBarTriggerKind::AppleMenu)
                            });
                            if already_apple {
                                if let Ok(mut p) = pop_ev.lock() {
                                    p.close(&rt_ev);
                                }
                                return;
                            }
                            if let Some((_, fsm_trig)) = menubar_trigger_to_session(trig) {
                                let action = rt_ev.handle_menu_session(
                                    MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig },
                                );
                                match action {
                                    MenuSessionAction::OpenPopover { .. } => {
                                        handle_menubar_trigger_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                            &sp_ev,
                                        );
                                        let _ = rt_ev.handle_menu_session(
                                            MenuSessionEvent::ReleasePointer {
                                                on_menubar_trigger: Some(fsm_trig),
                                                in_menubar: true,
                                                popover_hit: None,
                                            },
                                        );
                                        if let Ok(p) = pop_ev.lock() {
                                            p.sync_dismiss_guard_paused(&rt_ev);
                                        }
                                    }
                                    MenuSessionAction::SwitchPopover { .. } => {
                                        switch_menubar_menu_in_place_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                        );
                                        let _ = rt_ev.handle_menu_session(
                                            MenuSessionEvent::ReleasePointer {
                                                on_menubar_trigger: Some(fsm_trig),
                                                in_menubar: true,
                                                popover_hit: None,
                                            },
                                        );
                                        if let Ok(p) = pop_ev.lock() {
                                            p.sync_dismiss_guard_paused(&rt_ev);
                                        }
                                    }
                                    MenuSessionAction::ClosePopover => {
                                        if let Ok(mut p) = pop_ev.lock() {
                                            p.close(&rt_ev);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        return;
                    }
                    match hit_trig {
                        Some(MenuBarPopoverTrigger::Clock { .. }) if alt_down => {
                            let _ = rt_ev.toggle_do_not_disturb();
                            if rt_ev.is_notification_center_open()
                                && let Ok(mut p) = pop_ev.lock()
                            {
                                p.refresh_open_notification_center_in_place(&rt_ev, &pop_ev);
                            }
                        }
                        Some(trig) => {
                            shell_win32::cancel_previous_tray_menu_owner();
                            if let Some((_, fsm_trig)) = menubar_trigger_to_session(trig) {
                                let action = rt_ev.handle_menu_session(
                                    MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig },
                                );
                                match action {
                                    MenuSessionAction::OpenPopover { .. } => {
                                        handle_menubar_trigger_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                            &sp_ev,
                                        );
                                    }
                                    MenuSessionAction::SwitchPopover { .. } => {
                                        switch_menubar_menu_in_place_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                        );
                                    }
                                    MenuSessionAction::ClosePopover => {
                                        if let Ok(mut p) = pop_ev.lock() {
                                            p.close(&rt_ev);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None => {
                            let click_screen_x = mb_ctx.dock_layout.menubar_pos_px.0 + client_x;
                            let click_screen_y = mb_ctx.dock_layout.menubar_pos_px.1 + client_y;
                            let on_tray_icon = rt_ev
                                .tray_screen_rects
                                .read()
                                .ok()
                                .is_some_and(|rects| {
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
                                rt_ev.handle_menu_session(MenuSessionEvent::PressMenuBarNonTrigger),
                                MenuSessionAction::ClosePopover
                            ) && let Ok(mut p) = pop_ev.lock()
                            {
                                p.close(&rt_ev);
                            }
                        }
                    }
                }
                MenuSurfaceEvent::MouseMove {
                    client_x,
                    client_y,
                    screen_x,
                    screen_y,
                    left_button_down,
                    ..
                } => {
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    let mb_ctx = current_menubar_ctx();
                    if left_button_down {
                        if rt_ev.menu_session_active_drag().is_some() {
                            return;
                        }
                        let pop_hwnd = rt_ev.popover_hwnd();
                        let pop_card_rects = pop_ev
                            .lock()
                            .map(|p| p.active_card_rects_px())
                            .unwrap_or_default();
                        match hit_test_menubar_and_popover_with_cards_px(
                            screen_x,
                            screen_y,
                            hwnd,
                            pop_hwnd,
                            &pop_card_rects,
                        ) {
                            MenuDragTarget::MenuBar { client_dip, .. } => {
                                let fsm_opt = hit_test_trigger_for_monitor(
                                    eff_mon_id,
                                    is_primary,
                                    client_dip.0,
                                    client_dip.1,
                                )
                                .and_then(menubar_trigger_to_session);
                                if let Some((ui_trig, fsm_t)) = fsm_opt
                                    && matches!(
                                        rt_ev.handle_menu_session(
                                            MenuSessionEvent::MoveOverMenuBarTrigger {
                                                trigger: Some(fsm_t),
                                            },
                                        ),
                                        MenuSessionAction::SwitchPopover { .. }
                                    )
                                {
                                    switch_menubar_menu_in_place_on_monitor(
                                        ui_trig,
                                        Some(mb_ctx),
                                        &rt_ev,
                                        &pop_ev,
                                    );
                                }
                                rt_ev.popover_handle.update(|st, _| {
                                    let _ = st.set_drag_hover_point(None);
                                });
                            }
                            MenuDragTarget::Popover { client_dip, .. } => {
                                let in_card = pop_ev.lock().ok().is_some_and(|p| {
                                    p.is_window_point_in_card_dip(client_dip.0, client_dip.1)
                                });
                                if in_card {
                                    let _ = rt_ev
                                        .handle_menu_session(MenuSessionEvent::EnterPopoverContent);
                                    rt_ev.popover_handle.update(move |st, _| {
                                        let _ = st.set_drag_hover_point(Some(client_dip));
                                    });
                                } else {
                                    rt_ev.popover_handle.update(|st, _| {
                                        let _ = st.set_drag_hover_point(None);
                                    });
                                }
                            }
                            MenuDragTarget::Outside => {
                                rt_ev.popover_handle.update(|st, _| {
                                    let _ = st.set_drag_hover_point(None);
                                });
                            }
                        }
                    } else if rt_ev.active_menu_session_trigger().is_some()
                        && rt_ev.menu_session_active_drag().is_none()
                    {
                        let x_dip = client_x as f32 / eff_scale;
                        let y_dip = client_y as f32 / eff_scale;
                        if let Some((ui_trig, fsm_t)) =
                            hit_test_trigger_for_monitor(eff_mon_id, is_primary, x_dip, y_dip)
                                .and_then(menubar_trigger_to_session)
                            && matches!(
                                rt_ev.handle_menu_session(
                                    MenuSessionEvent::MoveOverMenuBarTrigger {
                                        trigger: Some(fsm_t),
                                    },
                                ),
                                MenuSessionAction::SwitchPopover { .. }
                            )
                        {
                            switch_menubar_menu_in_place_on_monitor(
                                ui_trig,
                                Some(mb_ctx),
                                &rt_ev,
                                &pop_ev,
                            );
                        }
                    }
                }
                MenuSurfaceEvent::MouseUp {
                    msg: 0x0202,
                    screen_x,
                    screen_y,
                    ..
                } => {
                    if rt_ev.menu_session_active_drag().is_some()
                        || rt_ev.menu_session_state() == MenuSessionState::Idle
                    {
                        return;
                    }
                    let pop_hwnd = rt_ev.popover_hwnd();
                    let pop_card_rects = pop_ev
                        .lock()
                        .map(|p| p.active_card_rects_px())
                        .unwrap_or_default();
                    let alt_held = rt_ev.is_option_alt_held();
                    let (on_menubar_trigger, in_menubar, popover_hit, pop_dip) =
                        match hit_test_menubar_and_popover_with_cards_px(
                            screen_x,
                            screen_y,
                            hwnd,
                            pop_hwnd,
                            &pop_card_rects,
                        ) {
                            MenuDragTarget::MenuBar { client_dip, .. } => {
                                let on_trig = hit_test_trigger_for_monitor(
                                    eff_mon_id,
                                    is_primary,
                                    client_dip.0,
                                    client_dip.1,
                                )
                                .and_then(menubar_trigger_to_session)
                                .map(|(_, t)| t);
                                (on_trig, true, None, None)
                            }
                            MenuDragTarget::Popover { client_dip, .. } => {
                                let pop_hit = pop_ev.lock().ok().map(|p| {
                                    if let Some(hit) =
                                        p.hit_test_active_menu(client_dip.0, client_dip.1, alt_held)
                                    {
                                        if hit.enabled {
                                            PopoverReleaseHit::EnabledMenuItem { item_id: hit.id }
                                        } else {
                                            PopoverReleaseHit::DisabledOrStaticArea
                                        }
                                    } else if p.is_window_point_in_card_dip(
                                        client_dip.0,
                                        client_dip.1,
                                    ) {
                                        PopoverReleaseHit::DisabledOrStaticArea
                                    } else {
                                        PopoverReleaseHit::OutsideCard
                                    }
                                });
                                (None, false, pop_hit, Some(client_dip))
                            }
                            MenuDragTarget::Outside => {
                                (None, false, Some(PopoverReleaseHit::OutsideCard), None)
                            }
                        };
                    let action = rt_ev.handle_menu_session(MenuSessionEvent::ReleasePointer {
                        on_menubar_trigger,
                        in_menubar,
                        popover_hit,
                    });
                    match action {
                        MenuSessionAction::SettleSticky { .. } => {
                            if let Ok(p) = pop_ev.lock() {
                                p.sync_dismiss_guard_paused(&rt_ev);
                            }
                        }
                        MenuSessionAction::ExecuteMenuItem { .. } => {
                            if let Some(pt) = pop_dip
                                && let Ok(p) = pop_ev.lock()
                                && let Some(hit) = p.hit_test_active_menu(pt.0, pt.1, alt_held)
                            {
                                rt_ev.popover_handle.update(move |st, tx| {
                                    if st.execute_menu_hit_with_flash(&hit) {
                                        tx.wake_after(Duration::from_millis(8));
                                    }
                                });
                            }
                        }
                        MenuSessionAction::ClosePopover => {
                            if let Ok(mut p) = pop_ev.lock() {
                                p.close(&rt_ev);
                            }
                        }
                        _ => {}
                    }
                }
                MenuSurfaceEvent::CaptureChanged => {
                    if matches!(
                        rt_ev.menu_session_state(),
                        MenuSessionState::OpeningPress { .. } | MenuSessionState::ClosingPress
                    ) && let Ok(mut p) = pop_ev.lock()
                    {
                        p.close(&rt_ev);
                    }
                    mb_handle_ev.update_if(|state, tx| {
                        if state.is_tray_press_or_drag_active() {
                            state.cancel_tray_drag(tx.clock())
                        } else {
                            false
                        }
                    });
                }
                MenuSurfaceEvent::MouseLeave => {
                    hide_tray_tooltip_bubble(&rt_ev, &pop_ev);
                    mb_handle_ev.update_if(|state, _| {
                        let mut cleared = false;
                        if state.tray_tooltip.hovered().is_some()
                            || state.tray_tooltip.tooltip_visible()
                        {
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
                MenuSurfaceEvent::StateUpdated => {
                    flush_pending_menubar_reconfigure_unlocked(
                        is_primary,
                        eff_mon_id,
                        &pending_reconf_ev,
                    );
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    mb_handle_ev.wake();
                }
                MenuSurfaceEvent::MouseWheel {
                    delta,
                    client_x,
                    client_y,
                    ..
                } => {
                    let x_dip = client_x as f32 / eff_scale;
                    let y_dip = client_y as f32 / eff_scale;
                    let menubar_w = layout_slot_ev
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .menubar_size_dip
                        .0;
                    if x_dip >= menubar_w * 0.5
                        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip)
                        && !is_cursor_inside_menubar_volume_dip_for_monitor(
                            eff_mon_id,
                            is_primary,
                            x_dip,
                            y_dip,
                        )
                    {
                        let notches = (f32::from(delta) / 120.0).round() as i32;
                        let step_pct = (notches * 4).clamp(-20, 20) as i8;
                        if step_pct != 0 {
                            let (applied, desired_muted) = rt_ev.apply_user_volume_delta(step_pct);
                            if !rt_ev.is_control_center_open()
                                && let Ok(mut hud) = hud_ev.lock()
                            {
                                hud.show(applied, desired_muted, &rt_ev, monotonic_now_ms());
                            }
                        }
                    }
                }
                _ => {}
            }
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


pub(crate) static SECONDARY_MENUBAR_COMPOSITORS: OnceLock<
    Mutex<HashMap<isize, Arc<Mutex<MenuBarCompositorState>>>>,
> = OnceLock::new();

pub(crate) fn secondary_menubar_compositor_for_monitor(
    monitor_id: isize,
) -> Option<Arc<Mutex<MenuBarCompositorState>>> {
    if monitor_id == 0 {
        return None;
    }
    SECONDARY_MENUBAR_COMPOSITORS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&monitor_id)
        .cloned()
}

pub(crate) struct SecondaryMenuBarInstance {
    pub(crate) runtime: Arc<SecondaryMenuBarRuntime>,
    pub(crate) compositor: Arc<Mutex<MenuBarCompositorState>>,
}

/// STA UI-thread manager owning `N - 1` independent non-primary monitor `MenuBar` windows.
#[derive(Default)]
pub(crate) struct SecondaryMenuBarHost {
    pub(crate) generation: u64,
    pub(crate) instances: HashMap<isize, Arc<SecondaryMenuBarInstance>>,
}

impl SecondaryMenuBarHost {
    pub(crate) fn snapshot_instances(
        &self,
    ) -> Vec<(
        Arc<SecondaryMenuBarRuntime>,
        Arc<Mutex<MenuBarCompositorState>>,
    )> {
        self.instances
            .values()
            .map(|inst| (Arc::clone(&inst.runtime), Arc::clone(&inst.compositor)))
            .collect()
    }

    /// Reconciles independent non-primary `MenuBar` windows strictly on Rune's STA UI thread
    /// against `enumerate_all_monitor_metrics()`. Always refreshes `ShellRuntime`'s `MonitorTopology`.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)]
    pub(crate) fn reconcile_on_ui_thread(
        &mut self,
        shell_rt: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        spotlight: &Arc<Mutex<SpotlightController>>,
        volume_hud: &Arc<Mutex<VolumeHudController>>,
        hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    ) {
        let displays: Vec<DisplayDescriptor> = enumerate_all_monitor_metrics();
        shell_rt.refresh_monitor_topology(displays.clone());

        let existing: HashMap<isize, MonitorMetrics> = self
            .instances
            .iter()
            .map(|(&hmon, inst)| (hmon, inst.runtime.current_descriptor().metrics))
            .collect();
        let plan = plan_secondary_menubar_reconciliation(&displays, &existing);

        let topology_mutated =
            !plan.remove.is_empty() || !plan.update.is_empty() || !plan.add.is_empty();

        // 1. Tear down removed monitors cleanly.
        for hmon in plan.remove {
            SECONDARY_MENUBAR_COMPOSITORS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&hmon);
            clear_menubar_trigger_rects_for_monitor(hmon);
            shell_rt.unregister_secondary_menubar_handle(hmon);
            if let Some(inst) = self.instances.remove(&hmon) {
                let sec_hwnd = inst.runtime.menubar_hwnd.load(Ordering::Acquire);
                unregister_menubar_appbar_hwnd(sec_hwnd);
                if let Ok(mut comp) = inst.compositor.lock() {
                    comp.detach_hwnd(shell_rt);
                }
                inst.runtime.window_handle.close();
            }
        }

        // 2. Reconfigure existing secondary MenuBars whose resolution or DPI changed.
        for desc in plan.update {
            if let Some(inst) = self.instances.get(&desc.hmonitor) {
                let next_layout =
                    compute_monitor_shell_layout(desc.metrics, 0, DockLayoutConfig::default());
                *inst
                    .runtime
                    .descriptor
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = desc;
                inst.runtime.update_layout(next_layout);
                if let Ok(mut comp) = inst.compositor.lock() {
                    comp.enqueue_reconfigure_layout(next_layout);
                }
                let width_dip = next_layout.menubar_size_dip.0;
                inst.runtime.app_handle.update(move |ms, _| {
                    ms.window_width_dip = width_dip;
                    ms.monitor_id = desc.hmonitor;
                });
            }
        }

        // 3. Spawn newly attached secondary MenuBars (never sharing primary MENUBAR_COMPOSITOR_SLOT).
        if plan.add.is_empty() {
            if topology_mutated {
                shell_rt.request_workarea_setup_for_topology_if_changed(None);
            }
            return;
        }
        let locale = shell_rt.locale();
        let seeded_tray = shell_rt
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let last_sys = shell_rt
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let active_focus = shell_rt.active_focus_monitor();
        let motion_cfg = shell_rt.current_motion_config();
        let reduce_motion = shell_rt.effective_reduce_motion();
        let reduce_transparency = shell_rt.effective_reduce_transparency();
        let dnd = shell_rt.is_do_not_disturb();
        let alt_held = shell_rt.is_option_alt_held();
        let light_wp = shell_rt.is_menubar_light_wallpaper();
        let primary_hmon = shell_rt.primary_monitor_id();
        let primary_mode = shell_rt.monitor_window_mode(primary_hmon);

        for desc in plan.add {
            self.generation = self.generation.saturating_add(1);
            let key = format_secondary_menubar_window_key(desc.hmonitor, self.generation);
            let sec_layout =
                compute_monitor_shell_layout(desc.metrics, 0, DockLayoutConfig::default());
            let sec_mode = shell_rt.monitor_window_mode(desc.hmonitor);
            let initial_backdrop_mode =
                resolve_menubar_backdrop_mode(primary_mode, sec_mode, reduce_transparency);
            let sec_comp = Arc::new(Mutex::new(
                MenuBarCompositorState::new_for_monitor(desc.hmonitor, false, sec_layout)
                    .with_initial_appearance(initial_backdrop_mode, reduce_transparency),
            ));
            let mut init_mb_state = build_fast_initial_menubar_state(
                MenuBarCallbacks::default(),
                locale,
                &shell_rt.icon_store,
                &seeded_tray,
            );
            apply_system_status(&mut init_mb_state, &last_sys, locale);
            init_mb_state.window_width_dip = sec_layout.menubar_size_dip.0;
            init_mb_state.monitor_id = desc.hmonitor;
            let is_active_mon = active_focus == desc.hmonitor;
            init_mb_state.set_active_monitor(is_active_mon);
            init_mb_state.motion_config = motion_cfg.clone();
            init_mb_state.reduce_motion = reduce_motion;
            init_mb_state.set_reduce_transparency(reduce_transparency);
            init_mb_state.backdrop_mode = initial_backdrop_mode;
            init_mb_state.do_not_disturb = dnd;
            init_mb_state.option_alt_held = alt_held;
            init_mb_state.light_wallpaper_top = light_wp;
            init_mb_state.tray_zones_explicit = true;
            init_mb_state.tray_expanded = shell_rt.tray_is_expanded();
            let seeded_known_flyout_ids: HashSet<String> = {
                let sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
                let known_keys = sess.detector.known_custom_flyout_icons();
                seeded_tray
                    .iter()
                    .filter(|entry| known_keys.contains(&entry.stable_key()))
                    .map(|entry| entry.id.clone())
                    .collect()
            };
            if !seeded_known_flyout_ids.is_empty() {
                init_mb_state.set_known_custom_flyout_ids(seeded_known_flyout_ids);
            }

            SECONDARY_MENUBAR_COMPOSITORS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(desc.hmonitor, Arc::clone(&sec_comp));
            let sec_app = App::new(AppSpec {
                poll: Some(menubar_poll),
                ..AppSpec::new(
                    "Rune MenuBar Secondary",
                    sec_layout.menubar_size_dip,
                    MenuBarState::default,
                    menubar_view,
                )
            })
            .compositor(macos_optical::OpticalCompositor::new())
            .frame_latency(1)
            .init(move || init_mb_state)
            .on_window_geometry(|state, geom, _| {
                let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                    geom.scale_factor as f32
                } else {
                    1.0
                };
                let width_dip = (geom.physical_size.0 as f32) / scale;
                let height_dip = (geom.physical_size.1 as f32) / scale;
                let width_changed = (state.window_width_dip - width_dip).abs() > 0.5;
                state.window_width_dip = width_dip;
                if let Some(comp) = secondary_menubar_compositor_for_monitor(state.monitor_id)
                    && let Ok(mut guard) = comp.lock()
                {
                    guard.apply_geometry(width_dip, height_dip, scale);
                }
                width_changed
            })
            .on_frame_drawn(|rt| {
                if let Some(comp) = secondary_menubar_compositor_for_monitor(rt.state.monitor_id)
                    && let Ok(mut guard) = comp.lock()
                {
                    guard.sync_presented_backdrop_mode(
                        rt.state.backdrop_mode,
                        rt.state.reduce_transparency,
                    );
                }
            });

            let sec_app_handle = sec_app.handle();
            let comp_wake = Arc::downgrade(&sec_comp);
            let handle_wake = sec_app_handle.clone();
            let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if let Some(c_arc) = comp_wake.upgrade()
                    && let Ok(c) = c_arc.lock()
                {
                    let _ = c.post_state_updated();
                }
                handle_wake.wake();
            });

            let sec_rt_slot: Arc<Mutex<Option<Arc<SecondaryMenuBarRuntime>>>> =
                Arc::new(Mutex::new(None));
            let created_hwnd = Arc::new(AtomicIsize::new(0));
            let created_hwnd_cb = Arc::clone(&created_hwnd);
            let sec_comp_created = Arc::clone(&sec_comp);
            let rt_created = Arc::clone(shell_rt);
            let pop_created = Arc::clone(popovers);
            let sp_created = Arc::clone(spotlight);
            let hud_created = Arc::clone(volume_hud);
            let hover_created = Arc::clone(hover_session);
            let slot_created = Arc::clone(&sec_rt_slot);
            let handle_created = sec_app_handle.clone();
            let hmon = desc.hmonitor;

            let win_spec = WindowSpec::from_app(key.clone(), sec_app)
                .configured_options(shell_overlay_window_options(
                    sec_layout.menubar_pos_px,
                    Some(sec_layout.menubar_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if let Some(hwnd) = extract_win32_hwnd(&handle) {
                        created_hwnd_cb.store(hwnd, Ordering::Release);
                        rt_created.register_own_hwnd(hwnd);
                        rt_created.set_secondary_menubar_hwnd(hmon, hwnd);
                        let _ = install_menubar_appbar_subclass(hwnd, hmon);
                        if let Some(sec_rt) = slot_created
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone()
                        {
                            sec_rt.menubar_hwnd.store(hwnd, Ordering::Release);
                        }
                        let rt_disp = Arc::downgrade(&rt_created);
                        let on_display_change: Arc<dyn Fn(DisplayChangeKind) + Send + Sync> =
                            Arc::new(move |kind: DisplayChangeKind| {
                                if kind == DisplayChangeKind::SettingChangeWorkArea {
                                    return;
                                }
                                let Some(rt_ui) = rt_disp.upgrade() else {
                                    return;
                                };
                                rt_ui.mark_display_dirty();
                                rt_ui.schedule_multi_monitor_reconcile();
                            });
                        // Execute Win32 style + initial `SetWindowPos` BEFORE acquiring compositor lock.
                        prepare_menubar_hwnd_unlocked(hwnd, sec_layout);
                        if let Ok(mut comp) = sec_comp_created.lock() {
                            comp.attach_hwnd(
                                &handle,
                                hwnd,
                                hmon,
                                sec_layout,
                                handle_created.clone(),
                                on_display_change,
                                &hover_created,
                                &rt_created,
                                &pop_created,
                                &sp_created,
                                &hud_created,
                            );
                        }
                        rt_created.request_workarea_setup_for_topology_if_changed(None);
                    }
                });

            let window_handle = rune::open_window(win_spec);
            let sec_rt = Arc::new(SecondaryMenuBarRuntime::new(
                desc,
                key,
                sec_layout,
                window_handle,
                sec_app_handle.clone(),
            ));
            sec_rt.set_backdrop_mode(initial_backdrop_mode);
            let initial_hwnd = created_hwnd.load(Ordering::Acquire);
            if initial_hwnd != 0 {
                sec_rt.menubar_hwnd.store(initial_hwnd, Ordering::Release);
            }
            *sec_rt_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&sec_rt));

            let comp_ctx = Arc::clone(&sec_comp);
            let rt_ctx = Arc::clone(shell_rt);
            let ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> =
                Arc::new(move || {
                    comp_ctx
                        .lock()
                        .map(|c| c.current_monitor_context(&rt_ctx))
                        .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
                });
            let comp_drag_cap = Arc::downgrade(&sec_comp);
            let sec_drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |active| {
                if let Some(c_arc) = comp_drag_cap.upgrade()
                    && let Ok(c) = c_arc.lock()
                {
                    if active {
                        c.begin_drag_capture();
                    } else {
                        c.end_drag_capture();
                    }
                }
            });
            let cbs = build_live_menubar_callbacks(
                false,
                ctx_provider,
                sec_drag_capture_cb,
                Arc::clone(hover_session),
                Arc::clone(shell_rt),
                Arc::clone(popovers),
                Arc::clone(spotlight),
                Arc::clone(volume_hud),
            );
            sec_app_handle.update(move |state, _| {
                state.callbacks = cbs;
            });

            let live_hwnd = created_hwnd.load(Ordering::Acquire);
            if live_hwnd != 0 {
                sec_rt.menubar_hwnd.store(live_hwnd, Ordering::Release);
            }
            shell_rt.register_secondary_menubar_handle(
                desc.hmonitor,
                sec_app_handle,
                wake_fn,
                live_hwnd,
            );
            // Re-sync in case `on_created` completed between `open_window` and registration.
            let final_hwnd = created_hwnd.load(Ordering::Acquire);
            if final_hwnd != 0 {
                sec_rt.menubar_hwnd.store(final_hwnd, Ordering::Release);
                shell_rt.set_secondary_menubar_hwnd(desc.hmonitor, final_hwnd);
                if sec_rt
                    .window_handle
                    .scale()
                    .is_some_and(|s| (s - sec_layout.scale).abs() > 1e-3)
                    && let Ok(mut comp) = sec_comp.lock()
                {
                    comp.enqueue_reconfigure_layout(sec_layout);
                }
            }
            self.instances.insert(
                desc.hmonitor,
                Arc::new(SecondaryMenuBarInstance {
                    runtime: sec_rt,
                    compositor: sec_comp,
                }),
            );
        }
        if topology_mutated {
            shell_rt.request_workarea_setup_for_topology_if_changed(None);
        }
    }

    pub(crate) fn detach_all(&mut self, shell_rt: &ShellRuntime) {
        SECONDARY_MENUBAR_COMPOSITORS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for (hmon, inst) in self.instances.drain() {
            clear_menubar_trigger_rects_for_monitor(hmon);
            shell_rt.unregister_secondary_menubar_handle(hmon);
            let sec_hwnd = inst.runtime.menubar_hwnd.load(Ordering::Acquire);
            unregister_menubar_appbar_hwnd(sec_hwnd);
            if let Ok(mut comp) = inst.compositor.lock() {
                comp.detach_hwnd(shell_rt);
            }
            inst.runtime.window_handle.close();
        }
    }
}

