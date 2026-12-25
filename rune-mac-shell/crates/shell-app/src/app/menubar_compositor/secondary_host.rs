use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rune::{App, AppSpec, WindowSpec};
use shell_compositor::DisplayChangeKind;
use shell_ui::{
    DockLayoutConfig, MenuBarBackdropMode, MenuBarCallbacks, MenuBarState, MotionConfig, UiLocale,
    menubar::clear_menubar_trigger_rects_for_monitor, menubar_poll, menubar_view,
};
use shell_win32::{
    DisplayDescriptor, MonitorMetrics, MonitorWindowMode, SystemStatus, TrayIconEntry,
};

use crate::layout::ShellWindowLayout;
use crate::multi_monitor::{
    SecondaryMenuBarRuntime, compute_monitor_shell_layout, format_secondary_menubar_window_key,
    plan_secondary_menubar_reconciliation, resolve_menubar_backdrop_mode_with_frosted,
};
use crate::popovers::{PopoverController, PopoverMonitorContext, VolumeHudController};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::super::bootstrap::{
    apply_system_status, build_fast_initial_menubar_state, extract_win32_hwnd,
    shell_overlay_window_options,
};
use super::super::dock_compositor::prepare_menubar_hwnd_unlocked;
use super::super::tray_hover::{TrayHoverSessionState, build_live_menubar_callbacks};
use super::state::MenuBarCompositorState;

pub(super) static SECONDARY_MENUBAR_COMPOSITORS: OnceLock<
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

struct SecondarySpawnSnapshot<'a> {
    shell_rt: &'a Arc<ShellRuntime>,
    popovers: &'a Arc<Mutex<PopoverController>>,
    spotlight: &'a Arc<Mutex<SpotlightController>>,
    volume_hud: &'a Arc<Mutex<VolumeHudController>>,
    hover_session: &'a Arc<Mutex<TrayHoverSessionState>>,
    locale: UiLocale,
    seeded_tray: Vec<TrayIconEntry>,
    last_sys: SystemStatus,
    active_focus: isize,
    motion_cfg: MotionConfig,
    reduce_motion: bool,
    reduce_transparency: bool,
    glass_effect_style: shell_ui::GlassEffectStyle,
    glass_refraction_strength: u32,
    tray_spacing_dip: f32,
    tray_hover_bg: bool,
    frosted_bar: bool,
    dnd: bool,
    alt_held: bool,
    light_wp: bool,
    primary_mode: MonitorWindowMode,
}

impl<'a> SecondarySpawnSnapshot<'a> {
    fn capture(
        shell_rt: &'a Arc<ShellRuntime>,
        popovers: &'a Arc<Mutex<PopoverController>>,
        spotlight: &'a Arc<Mutex<SpotlightController>>,
        volume_hud: &'a Arc<Mutex<VolumeHudController>>,
        hover_session: &'a Arc<Mutex<TrayHoverSessionState>>,
    ) -> Self {
        let primary_hmon = shell_rt.primary_monitor_id();
        Self {
            shell_rt,
            popovers,
            spotlight,
            volume_hud,
            hover_session,
            locale: shell_rt.locale(),
            seeded_tray: shell_rt
                .tray_entries
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            last_sys: shell_rt
                .last_system_status
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            active_focus: shell_rt.active_focus_monitor(),
            motion_cfg: shell_rt.current_motion_config(),
            reduce_motion: shell_rt.effective_reduce_motion(),
            reduce_transparency: shell_rt.effective_reduce_transparency(),
            glass_effect_style: crate::state::win32_to_ui_glass_style(
                shell_rt.effective_glass_effect_style(),
            ),
            glass_refraction_strength: shell_rt.glass_refraction_strength(),
            tray_spacing_dip: shell_rt.menubar_tray_spacing_dip() as f32,
            tray_hover_bg: shell_rt.menubar_tray_hover_bg(),
            frosted_bar: shell_rt.menubar_frosted_bar(),
            dnd: shell_rt.is_do_not_disturb(),
            alt_held: shell_rt.is_option_alt_held(),
            light_wp: shell_rt.is_menubar_light_wallpaper(),
            primary_mode: shell_rt.monitor_window_mode(primary_hmon),
        }
    }
}

fn build_secondary_initial_state(
    desc: DisplayDescriptor,
    sec_layout: ShellWindowLayout,
    initial_backdrop_mode: MenuBarBackdropMode,
    shared: &SecondarySpawnSnapshot<'_>,
) -> MenuBarState {
    let mut init_mb_state = build_fast_initial_menubar_state(
        MenuBarCallbacks::default(),
        shared.locale,
        &shared.shell_rt.icon_store,
        &shared.seeded_tray,
    );
    apply_system_status(&mut init_mb_state, &shared.last_sys, shared.locale);
    init_mb_state.window_width_dip = sec_layout.menubar_size_dip.0;
    init_mb_state.monitor_id = desc.hmonitor;
    init_mb_state.set_active_monitor(shared.active_focus == desc.hmonitor);
    init_mb_state.motion_config = shared.motion_cfg.clone();
    init_mb_state.reduce_motion = shared.reduce_motion;
    init_mb_state.set_reduce_transparency(shared.reduce_transparency);
    init_mb_state.set_glass_effect_style(shared.glass_effect_style);
    init_mb_state.set_glass_refraction_strength(shared.glass_refraction_strength);
    init_mb_state.set_tray_item_gap_dip(shared.tray_spacing_dip);
    init_mb_state.set_tray_hover_bg(shared.tray_hover_bg);
    init_mb_state.backdrop_mode = initial_backdrop_mode;
    init_mb_state.do_not_disturb = shared.dnd;
    init_mb_state.option_alt_held = shared.alt_held;
    init_mb_state.light_wallpaper_top = shared.light_wp;
    init_mb_state.tray_zones_explicit = true;
    init_mb_state.tray_expanded = shared.shell_rt.tray_is_expanded();
    let seeded_known_flyout_ids: HashSet<String> = {
        let sess = shared
            .hover_session
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let known_keys = sess.detector.known_custom_flyout_icons();
        shared
            .seeded_tray
            .iter()
            .filter(|entry| known_keys.contains(&entry.stable_key()))
            .map(|entry| entry.id.clone())
            .collect()
    };
    if !seeded_known_flyout_ids.is_empty() {
        init_mb_state.set_known_custom_flyout_ids(seeded_known_flyout_ids);
    }
    init_mb_state
}

fn build_secondary_app(
    sec_layout: ShellWindowLayout,
    init_mb_state: MenuBarState,
) -> App<MenuBarState> {
    App::new(AppSpec {
        poll: Some(menubar_poll),
        ..AppSpec::new(
            "Rune MenuBar Secondary",
            sec_layout.menubar_size_dip,
            MenuBarState::default,
            menubar_view,
        )
    })
    .compositor(macos_optical::OpticalCompositor::new())
    .frame_latency(2)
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
    })
}

struct SecondaryWindowWiring<'a> {
    hmon: isize,
    key: String,
    sec_layout: ShellWindowLayout,
    sec_comp: &'a Arc<Mutex<MenuBarCompositorState>>,
    sec_rt_slot: &'a Arc<Mutex<Option<Arc<SecondaryMenuBarRuntime>>>>,
    created_hwnd: &'a Arc<AtomicIsize>,
}

fn build_secondary_window_spec(
    sec_app: App<MenuBarState>,
    wiring: SecondaryWindowWiring<'_>,
    shared: &SecondarySpawnSnapshot<'_>,
) -> WindowSpec<MenuBarState> {
    let SecondaryWindowWiring {
        hmon,
        key,
        sec_layout,
        sec_comp,
        sec_rt_slot,
        created_hwnd,
    } = wiring;
    let handle_created = sec_app.handle();
    let created_hwnd_cb = Arc::clone(created_hwnd);
    let sec_comp_created = Arc::clone(sec_comp);
    let rt_created = Arc::clone(shared.shell_rt);
    let pop_created = Arc::clone(shared.popovers);
    let sp_created = Arc::clone(shared.spotlight);
    let hud_created = Arc::clone(shared.volume_hud);
    let hover_created = Arc::clone(shared.hover_session);
    let slot_created = Arc::clone(sec_rt_slot);

    WindowSpec::from_app(key, sec_app)
        .options(shell_overlay_window_options(
            sec_layout.menubar_pos_px,
            Some(sec_layout.menubar_size_px),
            true,
            true,
        ))
        .on_created(move |handle| {
            let Some(hwnd) = extract_win32_hwnd(&handle) else {
                return;
            };
            created_hwnd_cb.store(hwnd, Ordering::Release);
            rt_created.register_own_hwnd(hwnd);
            rt_created.set_secondary_menubar_hwnd(hmon, hwnd);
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
                        if let Some(rt_ui) = rt_disp.upgrade()
                            && rt_ui.is_post_frame0_handoff_done()
                            && rt_ui.should_enforce_menubar_workarea()
                            && !shell_win32::is_workarea_update_in_progress()
                            && !shell_win32::is_screenshot_overlay_active_hint()
                            && !shell_win32::is_effective_drag_active()
                        {
                            shell_win32::schedule_debounced_workarea_drift_check();
                        }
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
            let scale_mismatch = handle
                .scale()
                .is_some_and(|s| (s - sec_layout.scale).abs() > 1e-3);
            let rect_drifted =
                crate::app::event_loop::hwnd_rect_drifted(hwnd, sec_layout.menubar_rect_px());
            if (scale_mismatch || rect_drifted)
                && let Ok(mut comp) = sec_comp_created.lock()
            {
                comp.enqueue_reconfigure_layout(sec_layout);
            } else if let Ok(comp) = sec_comp_created.lock() {
                let _ = comp.post_state_updated();
            }
            handle_created.wake();
            shell_win32::log_event(
                "secondary_menubar",
                format!(
                    "created hmon=0x{hmon:x} hwnd=0x{hwnd:x} pos={:?} size_px={:?} scale={:.2} resync={}",
                    sec_layout.menubar_pos_px,
                    sec_layout.menubar_size_px,
                    sec_layout.scale,
                    scale_mismatch || rect_drifted
                ),
            );
            rt_created.request_workarea_setup_for_topology_if_changed(None);
        })
}

fn wire_secondary_callbacks_and_register(
    desc: DisplayDescriptor,
    sec_layout: ShellWindowLayout,
    sec_app_handle: rune::AppHandle<MenuBarState>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    created_hwnd: &Arc<AtomicIsize>,
    shared: &SecondarySpawnSnapshot<'_>,
) {
    let comp_wake = Arc::downgrade(sec_comp);
    let handle_wake = sec_app_handle.clone();
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(c_arc) = comp_wake.upgrade()
            && let Ok(c) = c_arc.lock()
        {
            let _ = c.post_state_updated();
        }
        handle_wake.wake();
    });

    let comp_ctx = Arc::clone(sec_comp);
    let rt_ctx = Arc::clone(shared.shell_rt);
    let ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> = Arc::new(move || {
        comp_ctx
            .lock()
            .map(|c| c.current_monitor_context(&rt_ctx))
            .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
    });
    let comp_drag_cap = Arc::downgrade(sec_comp);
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
        Arc::clone(shared.hover_session),
        Arc::clone(shared.shell_rt),
        Arc::clone(shared.popovers),
        Arc::clone(shared.spotlight),
        Arc::clone(shared.volume_hud),
    );
    sec_app_handle.update(move |state, _| {
        state.callbacks = cbs;
    });

    let live_hwnd = created_hwnd.load(Ordering::Acquire);
    if live_hwnd != 0 {
        sec_rt.menubar_hwnd.store(live_hwnd, Ordering::Release);
    }
    shared.shell_rt.register_secondary_menubar_handle(
        desc.hmonitor,
        sec_app_handle,
        wake_fn,
        live_hwnd,
    );
    // Re-sync in case `on_created` completed between `open_window` and registration.
    let final_hwnd = created_hwnd.load(Ordering::Acquire);
    if final_hwnd != 0 {
        sec_rt.menubar_hwnd.store(final_hwnd, Ordering::Release);
        shared
            .shell_rt
            .set_secondary_menubar_hwnd(desc.hmonitor, final_hwnd);
        if sec_rt
            .window_handle
            .scale()
            .is_some_and(|s| (s - sec_layout.scale).abs() > 1e-3)
            && let Ok(mut comp) = sec_comp.lock()
        {
            comp.enqueue_reconfigure_layout(sec_layout);
        }
    }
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

    fn remove_stale_menubars(&mut self, remove_ids: &[isize], shell_rt: &ShellRuntime) {
        for &hmon in remove_ids {
            SECONDARY_MENUBAR_COMPOSITORS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&hmon);
            clear_menubar_trigger_rects_for_monitor(hmon);
            shell_rt.unregister_secondary_menubar_handle(hmon);
            if let Some(inst) = self.instances.remove(&hmon) {
                if let Ok(mut comp) = inst.compositor.lock() {
                    comp.detach_hwnd(shell_rt);
                }
                inst.runtime.window_handle.close();
            }
        }
    }

    fn update_existing_menubars(&self, updates: &[DisplayDescriptor]) {
        for &desc in updates {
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
    }

    fn spawn_secondary_menubar(
        &mut self,
        desc: DisplayDescriptor,
        shared: &SecondarySpawnSnapshot<'_>,
    ) {
        self.generation = self.generation.saturating_add(1);
        let key = format_secondary_menubar_window_key(desc.hmonitor, self.generation);
        let sec_layout = compute_monitor_shell_layout(desc.metrics, 0, DockLayoutConfig::default());
        let sec_mode = shared.shell_rt.monitor_window_mode(desc.hmonitor);
        let initial_backdrop_mode = resolve_menubar_backdrop_mode_with_frosted(
            shared.primary_mode,
            sec_mode,
            shared.reduce_transparency,
            shared.frosted_bar,
        );
        let sec_comp = Arc::new(Mutex::new(
            MenuBarCompositorState::new_for_monitor(desc.hmonitor, false, sec_layout)
                .with_initial_appearance(initial_backdrop_mode, shared.reduce_transparency),
        ));
        let init_mb_state =
            build_secondary_initial_state(desc, sec_layout, initial_backdrop_mode, shared);

        SECONDARY_MENUBAR_COMPOSITORS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(desc.hmonitor, Arc::clone(&sec_comp));

        let sec_app = build_secondary_app(sec_layout, init_mb_state);
        let sec_app_handle = sec_app.handle();
        let sec_rt_slot: Arc<Mutex<Option<Arc<SecondaryMenuBarRuntime>>>> =
            Arc::new(Mutex::new(None));
        let created_hwnd = Arc::new(AtomicIsize::new(0));
        let win_spec = build_secondary_window_spec(
            sec_app,
            SecondaryWindowWiring {
                hmon: desc.hmonitor,
                key: key.clone(),
                sec_layout,
                sec_comp: &sec_comp,
                sec_rt_slot: &sec_rt_slot,
                created_hwnd: &created_hwnd,
            },
            shared,
        );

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

        wire_secondary_callbacks_and_register(
            desc,
            sec_layout,
            sec_app_handle,
            &sec_comp,
            &sec_rt,
            &created_hwnd,
            shared,
        );

        self.instances.insert(
            desc.hmonitor,
            Arc::new(SecondaryMenuBarInstance {
                runtime: sec_rt,
                compositor: sec_comp,
            }),
        );
    }

    /// Reconciles independent non-primary `MenuBar` windows strictly on Rune's STA UI thread
    /// using an already-enumerated `displays` slice (no redundant `EnumDisplayMonitors`).
    pub(crate) fn reconcile_with_displays_on_ui_thread(
        &mut self,
        displays: &[DisplayDescriptor],
        shell_rt: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        spotlight: &Arc<Mutex<SpotlightController>>,
        volume_hud: &Arc<Mutex<VolumeHudController>>,
        hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    ) {
        let existing: HashMap<isize, MonitorMetrics> = self
            .instances
            .iter()
            .map(|(&hmon, inst)| (hmon, inst.runtime.current_descriptor().metrics))
            .collect();
        let plan = plan_secondary_menubar_reconciliation(displays, &existing);

        let add_count = plan.add.len();
        let update_count = plan.update.len();
        let remove_count = plan.remove.len();
        let topology_mutated =
            !plan.remove.is_empty() || !plan.update.is_empty() || !plan.add.is_empty();

        // 1. Tear down removed monitors cleanly.
        self.remove_stale_menubars(&plan.remove, shell_rt);

        // 2. Reconfigure existing secondary MenuBars whose resolution or DPI changed.
        self.update_existing_menubars(&plan.update);

        // 3. Spawn newly attached secondary MenuBars (never sharing primary MENUBAR_COMPOSITOR_SLOT).
        if !plan.add.is_empty() {
            let shared = SecondarySpawnSnapshot::capture(
                shell_rt,
                popovers,
                spotlight,
                volume_hud,
                hover_session,
            );
            for desc in plan.add {
                self.spawn_secondary_menubar(desc, &shared);
            }
        }
        if topology_mutated {
            shell_win32::log_event(
                "secondary_menubar",
                format!(
                    "reconcile add={add_count} update={update_count} remove={remove_count} live={}",
                    self.instances.len()
                ),
            );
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
            if let Ok(mut comp) = inst.compositor.lock() {
                comp.detach_hwnd(shell_rt);
            }
            inst.runtime.window_handle.close();
        }
    }
}
