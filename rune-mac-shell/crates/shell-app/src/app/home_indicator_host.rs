//! Multi-monitor `HomeIndicator` overlay host controller (`Module 3`).
//!
//! Mounts one lightweight `180 x 20 DIP` (`WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE |
//! WS_EX_TOPMOST`) window centered at the bottom of every active display:
//! - Shows strictly inside `mon.rc_monitor` (`0 px` intrusion into adjacent lower monitors) whenever
//!   Dock is either shrunk/hidden on `active_dock_monitor` OR parked on another display, and not
//!   suppressed by immersive fullscreen game/video conditions;
//! - Uses localized `168 x 16 DIP` `HTCLIENT` (`WM_NCHITTEST`) + pure `WM_MOUSEMOVE` zero-polling
//!   wake (`0 ms` exposed edge, `0 ms` normal-speed seam approach, `28 ms` fast-fling filter);
//! - Keeps all `SetWindowPos` / `ShowWindow` / `WindowHandle::close` / `AppHandle::update` calls
//!   strictly outside every mutex.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use rune::{App, AppHandle, AppSpec, WindowHandle, WindowSpec};
use shell_compositor::{
    DockSurfaceEvent, DockSurfaceEventHook, HomeIndicatorSurfaceAction,
    HomeIndicatorSurfaceController, RectPx, ensure_shell_overlay_topmost,
    is_left_mouse_button_down, sync_cursor_screen_point,
};
use shell_ui::{
    HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS, HOME_INDICATOR_WINDOW_HEIGHT_DIP,
    HOME_INDICATOR_WINDOW_WIDTH_DIP, HomeIndicatorState, home_indicator_poll, home_indicator_view,
};
use shell_win32::interaction::compute_cursor_velocity_dip_per_sec;
use shell_win32::{
    DisplayDescriptor, GameModeLockState, HomeIndicatorMonitorGeometry, HomeIndicatorMoveInput,
    HomeIndicatorWakeDecision, HomeIndicatorWakeMachine, compute_home_indicator_geometry,
    enumerate_all_monitor_metrics, log_info,
};

use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

use super::bootstrap::{extract_win32_hwnd, shell_overlay_window_options};

/// Duration after triggering `begin_wake_morph()` (`90 ms` stretch + fade) before issuing `SW_HIDE`.
const HOME_INDICATOR_WAKE_MORPH_HIDE_DELAY_MS: u64 = 115;

/// Duration after triggering `set_immersive_suppressed(true)` (`140 ms` fade) before `SW_HIDE`.
const HOME_INDICATOR_IMMERSIVE_HIDE_DELAY_MS: u64 = 165;

/// Post-wake suppression window preventing Home Indicator re-emergence while Dock opens/migrates.
const HOME_INDICATOR_POST_WAKE_SUPPRESS_MS: u64 = 380;

/// Maximum cursor sample age (ms) considered for downward seam pass-through velocity checks.
const HOME_INDICATOR_VELOCITY_WINDOW_MS: u64 = 250;

#[inline]
fn screen_rect_to_rect_px(r: shell_win32::ScreenRectPx) -> RectPx {
    RectPx::new(r.left, r.top, r.right, r.bottom)
}

struct HomeIndicatorInstance {
    descriptor: DisplayDescriptor,
    geometry: HomeIndicatorMonitorGeometry,
    ui_handle: AppHandle<HomeIndicatorState>,
    window_handle: Option<WindowHandle>,
    surface: Option<HomeIndicatorSurfaceController>,
    wake_machine: HomeIndicatorWakeMachine,
    pending_recheck_deadline_ms: Option<u64>,
    hide_window_after_ms: Option<u64>,
    waking_dock_until_ms: Option<u64>,
    want_visible: bool,
    was_dock_expanded_here: bool,
    immersive_hidden: bool,
    has_presented_flags: bool,
    last_light_bg: bool,
    last_fullscreen_mode: bool,
    last_reduce_transparency: bool,
    last_reduce_motion: bool,
}

impl HomeIndicatorInstance {
    fn new(
        descriptor: DisplayDescriptor,
        geometry: HomeIndicatorMonitorGeometry,
        ui_handle: AppHandle<HomeIndicatorState>,
    ) -> Self {
        Self {
            descriptor,
            geometry,
            ui_handle,
            window_handle: None,
            surface: None,
            wake_machine: HomeIndicatorWakeMachine::new(),
            pending_recheck_deadline_ms: None,
            hide_window_after_ms: None,
            waking_dock_until_ms: None,
            want_visible: false,
            was_dock_expanded_here: false,
            immersive_hidden: false,
            has_presented_flags: false,
            last_light_bg: false,
            last_fullscreen_mode: false,
            last_reduce_transparency: false,
            last_reduce_motion: false,
        }
    }
}

enum PendingUiOp {
    /// Marks the Rune host as shown so it actually renders frames. A window created with
    /// `visible: false` stays frame-stopped (`life.shown() == false`) even after an external
    /// Win32 `SWP_SHOWWINDOW`, which would leave a visible but fully transparent HWND.
    Show {
        ui: AppHandle<HomeIndicatorState>,
        position: (i32, i32),
    },
    BeginWakeMorph(AppHandle<HomeIndicatorState>),
    BeginEmerge(AppHandle<HomeIndicatorState>),
    SetImmersiveSuppressed(AppHandle<HomeIndicatorState>, bool),
    SnapHidden(AppHandle<HomeIndicatorState>),
    SyncFlags {
        ui: AppHandle<HomeIndicatorState>,
        light_bg: bool,
        fullscreen_mode: bool,
        reduce_transparency: bool,
        reduce_motion: bool,
    },
    SyncSize {
        ui: AppHandle<HomeIndicatorState>,
        size_dip: (f32, f32),
    },
}

impl PendingUiOp {
    fn apply(self) {
        match self {
            Self::Show { ui, position } => {
                ui.set_position(position);
                ui.show();
                ui.wake();
            }
            Self::BeginWakeMorph(ui) => {
                ui.update(|state, _| state.begin_wake_morph());
                ui.wake();
            }
            Self::BeginEmerge(ui) => {
                ui.update(|state, _| state.begin_emerge());
                ui.wake();
            }
            Self::SetImmersiveSuppressed(ui, suppressed) => {
                ui.update(move |state, _| {
                    let _ = state.set_immersive_suppressed(suppressed);
                });
                ui.wake();
            }
            Self::SnapHidden(ui) => {
                ui.update(|state, _| state.snap_hidden());
                // Stop Rune frames entirely while hidden (`0 fps`); re-shown via `Show`.
                ui.hide();
            }
            Self::SyncFlags {
                ui,
                light_bg,
                fullscreen_mode,
                reduce_transparency,
                reduce_motion,
            } => {
                ui.update(move |state, _| {
                    let _ = state.sync_flags(
                        light_bg,
                        fullscreen_mode,
                        reduce_transparency,
                        reduce_motion,
                    );
                });
                ui.wake();
            }
            Self::SyncSize { ui, size_dip } => {
                ui.update(move |state, _| state.set_window_size(size_dip));
                ui.wake();
            }
        }
    }
}

struct IndicatorSyncEnv {
    mono_ms: u64,
    cursor_opt: Option<(i32, i32)>,
    immersive_hidden: bool,
    left_button_down: bool,
    light_bg: bool,
    reduce_tp: bool,
    reduce_motion: bool,
}

struct IndicatorVisibilityInput {
    dock_expanded_here: bool,
    immersive_hidden: bool,
    force_immediate_hide: bool,
    waking_suppressed: bool,
}

/// Manages lightweight per-display `HomeIndicator` overlay windows across all connected monitors.
#[derive(Default)]
pub(crate) struct HomeIndicatorHost {
    instances: HashMap<isize, Arc<Mutex<HomeIndicatorInstance>>>,
}

impl HomeIndicatorHost {
    fn remove_stale_instances(&mut self, live_monitors: &HashSet<isize>, runtime: &ShellRuntime) {
        let removed_keys: Vec<isize> = self
            .instances
            .keys()
            .copied()
            .filter(|hmon| !live_monitors.contains(hmon))
            .collect();

        let mut removed_cleanup: Vec<(
            isize,
            isize,
            HomeIndicatorSurfaceAction,
            Option<WindowHandle>,
        )> = Vec::new();
        for hmon in removed_keys {
            if let Some(inst_arc) = self.instances.remove(&hmon) {
                let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
                let hwnd = inst.surface.as_ref().map_or(0, |s| s.hwnd());
                let action = inst
                    .surface
                    .as_mut()
                    .map_or(HomeIndicatorSurfaceAction::None, |s| {
                        s.prepare_hide_action()
                    });
                let wh = inst.window_handle.take();
                inst.surface.take();
                removed_cleanup.push((hmon, hwnd, action, wh));
            }
        }
        for (hmon, hwnd, action, wh) in removed_cleanup {
            let _ = action.apply_unlocked();
            runtime.unregister_home_indicator_hwnd(hmon, hwnd);
            if let Some(handle) = wh {
                handle.close();
            }
        }
    }

    fn sync_existing_instance_geometry(
        existing_arc: &Arc<Mutex<HomeIndicatorInstance>>,
        desc: DisplayDescriptor,
        next_geom: HomeIndicatorMonitorGeometry,
        ui_updates: &mut Vec<PendingUiOp>,
    ) {
        let mut inst = existing_arc.lock().unwrap_or_else(|e| e.into_inner());
        if inst.descriptor.metrics != desc.metrics || inst.geometry != next_geom {
            inst.descriptor = desc;
            inst.geometry = next_geom;
            let size_dip = (
                (next_geom.window_rect_px.width() as f32) / next_geom.dpi_scale.max(0.5),
                (next_geom.window_rect_px.height() as f32) / next_geom.dpi_scale.max(0.5),
            );
            ui_updates.push(PendingUiOp::SyncSize {
                ui: inst.ui_handle.clone(),
                size_dip,
            });
        }
    }

    fn build_indicator_window_spec(
        desc: DisplayDescriptor,
        next_geom: HomeIndicatorMonitorGeometry,
        init_flags: (bool, bool, bool),
        runtime: &Arc<ShellRuntime>,
    ) -> (Arc<Mutex<HomeIndicatorInstance>>, WindowSpec<HomeIndicatorState>) {
        let (init_light, init_rt, init_rm) = init_flags;
        let hmon = desc.hmonitor;
        let init_size_dip = (
            (next_geom.window_rect_px.width() as f32) / next_geom.dpi_scale.max(0.5),
            (next_geom.window_rect_px.height() as f32) / next_geom.dpi_scale.max(0.5),
        );
        let spec = AppSpec {
            poll: Some(home_indicator_poll),
            ..AppSpec::new(
                "Rune Home Indicator",
                (
                    HOME_INDICATOR_WINDOW_WIDTH_DIP,
                    HOME_INDICATOR_WINDOW_HEIGHT_DIP,
                ),
                HomeIndicatorState::default,
                home_indicator_view,
            )
        };
        let app = App::new(spec)
            .compositor(macos_optical::OpticalCompositor::new())
            .frame_latency(1)
            .init(move || {
                let mut st = HomeIndicatorState::new(init_size_dip);
                st.sync_flags(init_light, false, init_rt, init_rm);
                st
            })
            .on_window_geometry(|state, geom, _| {
                let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                    geom.scale_factor as f32
                } else {
                    1.0
                };
                let prev_size = state.window_size;
                let w_dip = (geom.physical_size.0 as f32) / scale;
                let h_dip = (geom.physical_size.1 as f32) / scale;
                state.set_window_size((w_dip, h_dip));
                (prev_size.0 - w_dip).abs() > 0.25 || (prev_size.1 - h_dip).abs() > 0.25
            });

        let ui_handle = app.handle();
        let inst_arc = Arc::new(Mutex::new(HomeIndicatorInstance::new(
            desc,
            next_geom,
            ui_handle,
        )));

        let inst_weak = Arc::downgrade(&inst_arc);
        let rt_weak = Arc::downgrade(runtime);
        let win_rect = next_geom.window_rect_px;
        let win_spec = WindowSpec::from_app(format!("home_indicator_{hmon:x}"), app)
            .options(shell_overlay_window_options(
                (win_rect.left, win_rect.top),
                Some((
                    win_rect.width().max(1) as u32,
                    win_rect.height().max(1) as u32,
                )),
                true,
                false,
            ))
            .on_created(move |handle| {
                let Some(hwnd) = extract_win32_hwnd(&handle) else {
                    return;
                };
                let hook = build_pointer_event_hook(
                    hmon,
                    Weak::clone(&inst_weak),
                    Weak::clone(&rt_weak),
                );
                let Ok(surface) = HomeIndicatorSurfaceController::attach(hwnd, Some(hook)) else {
                    return;
                };
                if let Some(inst_arc) = inst_weak.upgrade() {
                    let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
                    inst.surface = Some(surface);
                }
                if let Some(rt) = rt_weak.upgrade() {
                    rt.register_home_indicator_hwnd(hmon, hwnd);
                    rt.notify_autohide_poller();
                }
                log_info(format!(
                    "home_indicator created hmon=0x{hmon:x} hwnd=0x{hwnd:x} win={win_rect:?}"
                ));
            });

        (inst_arc, win_spec)
    }

    /// Reconciles mounted Home Indicator windows against live [`MonitorTopology`] on Rune's UI thread.
    pub(crate) fn reconcile_on_ui_thread(&mut self, runtime: &Arc<ShellRuntime>) {
        let displays: Vec<DisplayDescriptor> = enumerate_all_monitor_metrics();
        if displays.is_empty() {
            return;
        }
        runtime.refresh_monitor_topology(displays.clone());
        let topology = runtime.current_monitor_topology();

        let live_monitors: HashSet<isize> = displays.iter().map(|d| d.hmonitor).collect();
        self.remove_stale_instances(&live_monitors, runtime);

        let mut ui_updates: Vec<PendingUiOp> = Vec::new();
        let mut to_open: Vec<(
            isize,
            Arc<Mutex<HomeIndicatorInstance>>,
            WindowSpec<HomeIndicatorState>,
        )> = Vec::new();

        let init_flags = (
            runtime.is_menubar_light_wallpaper(),
            runtime.effective_reduce_transparency(),
            runtime.effective_reduce_motion(),
        );

        for desc in displays.iter().copied() {
            let next_geom = compute_home_indicator_geometry(&desc, &topology);
            if let Some(existing_arc) = self.instances.get(&desc.hmonitor) {
                Self::sync_existing_instance_geometry(
                    existing_arc,
                    desc,
                    next_geom,
                    &mut ui_updates,
                );
                continue;
            }

            let hmon = desc.hmonitor;
            let (inst_arc, win_spec) =
                Self::build_indicator_window_spec(desc, next_geom, init_flags, runtime);
            self.instances.insert(hmon, Arc::clone(&inst_arc));
            to_open.push((hmon, inst_arc, win_spec));
        }

        for op in ui_updates {
            op.apply();
        }
        for (_hmon, inst_arc, win_spec) in to_open {
            let handle = rune::open_window(win_spec);
            let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
            inst.window_handle = Some(handle);
        }
    }

    fn sync_instance_visual_flags(
        inst: &mut HomeIndicatorInstance,
        env: &IndicatorSyncEnv,
        is_fs_here: bool,
        ui_ops: &mut Vec<PendingUiOp>,
    ) {
        if !inst.has_presented_flags
            || inst.last_light_bg != env.light_bg
            || inst.last_fullscreen_mode != is_fs_here
            || inst.last_reduce_transparency != env.reduce_tp
            || inst.last_reduce_motion != env.reduce_motion
        {
            inst.has_presented_flags = true;
            inst.last_light_bg = env.light_bg;
            inst.last_fullscreen_mode = is_fs_here;
            inst.last_reduce_transparency = env.reduce_tp;
            inst.last_reduce_motion = env.reduce_motion;
            ui_ops.push(PendingUiOp::SyncFlags {
                ui: inst.ui_handle.clone(),
                light_bg: env.light_bg,
                fullscreen_mode: is_fs_here,
                reduce_transparency: env.reduce_tp,
                reduce_motion: env.reduce_motion,
            });
        }
    }

    fn evaluate_instance_recheck(
        hmon: isize,
        inst: &mut HomeIndicatorInstance,
        env: &IndicatorSyncEnv,
        force_immediate_hide: bool,
        ui_ops: &mut Vec<PendingUiOp>,
        wake_requests: &mut Vec<isize>,
    ) -> bool {
        if inst.pending_recheck_deadline_ms.is_none() {
            return false;
        }
        let bottom = inst.geometry.monitor_rect_px.bottom;
        let decision = inst.wake_machine.evaluate_recheck(
            env.mono_ms,
            env.cursor_opt,
            bottom,
            env.left_button_down,
            env.immersive_hidden || force_immediate_hide,
        );
        match decision {
            HomeIndicatorWakeDecision::WakeNow => {
                inst.pending_recheck_deadline_ms = None;
                inst.want_visible = false;
                inst.hide_window_after_ms = Some(
                    env.mono_ms
                        .saturating_add(HOME_INDICATOR_WAKE_MORPH_HIDE_DELAY_MS),
                );
                inst.waking_dock_until_ms =
                    Some(env.mono_ms.saturating_add(HOME_INDICATOR_POST_WAKE_SUPPRESS_MS));
                if let Some(ref surface) = inst.surface {
                    surface.prepare_release_hit_keep_visible();
                }
                ui_ops.push(PendingUiOp::BeginWakeMorph(inst.ui_handle.clone()));
                wake_requests.push(hmon);
                true
            }
            HomeIndicatorWakeDecision::PendingRecheck { deadline_ms } => {
                inst.pending_recheck_deadline_ms = Some(deadline_ms);
                true
            }
            HomeIndicatorWakeDecision::CancelledPassThrough
            | HomeIndicatorWakeDecision::SuppressedLeftDrag
            | HomeIndicatorWakeDecision::SuppressedImmersive
            | HomeIndicatorWakeDecision::Idle => {
                inst.pending_recheck_deadline_ms = None;
                false
            }
        }
    }

    fn update_instance_visibility(
        inst: &mut HomeIndicatorInstance,
        mono_ms: u64,
        vis: IndicatorVisibilityInput,
        ui_ops: &mut Vec<PendingUiOp>,
        win32_actions: &mut Vec<(HomeIndicatorSurfaceAction, Option<isize>)>,
    ) -> bool {
        let effective_immersive = vis.immersive_hidden || vis.force_immediate_hide;
        let want_visible =
            !vis.dock_expanded_here && !effective_immersive && !vis.waking_suppressed;
        let prev_want_visible = inst.want_visible;
        let prev_immersive = inst.immersive_hidden;
        inst.want_visible = want_visible;
        inst.immersive_hidden = effective_immersive;

        let mut needs_fast_tick = false;
        if want_visible {
            inst.hide_window_after_ms = None;
            let geom = inst.geometry;
            let was_surface_visible = inst.surface.as_ref().is_some_and(|s| s.is_visible());
            let hit_client = RectPx::new(
                geom.pill_hit_client_rect_px.0,
                geom.pill_hit_client_rect_px.1,
                geom.pill_hit_client_rect_px.2,
                geom.pill_hit_client_rect_px.3,
            );
            let win_rect = screen_rect_to_rect_px(geom.window_rect_px);
            if let Some(ref mut surface) = inst.surface {
                let action =
                    surface.prepare_show_action(win_rect, Some(hit_client), geom.dpi_scale);
                let raise_hwnd = (!was_surface_visible).then(|| surface.hwnd());
                if !matches!(action, HomeIndicatorSurfaceAction::None) || raise_hwnd.is_some() {
                    win32_actions.push((action, raise_hwnd));
                }
            }
            let has_surface = inst.surface.is_some();
            if has_surface && !was_surface_visible {
                ui_ops.push(PendingUiOp::Show {
                    ui: inst.ui_handle.clone(),
                    position: (win_rect.left, win_rect.top),
                });
            }
            if has_surface && (!was_surface_visible || (!prev_want_visible && prev_immersive)) {
                if prev_immersive && !effective_immersive {
                    ui_ops.push(PendingUiOp::SetImmersiveSuppressed(
                        inst.ui_handle.clone(),
                        false,
                    ));
                } else {
                    ui_ops.push(PendingUiOp::BeginEmerge(inst.ui_handle.clone()));
                }
            }
        } else {
            inst.pending_recheck_deadline_ms = None;
            if vis.force_immediate_hide {
                inst.waking_dock_until_ms = None;
                inst.hide_window_after_ms = None;
                inst.wake_machine.reset();
                if let Some(ref surface) = inst.surface {
                    surface.prepare_release_hit_keep_visible();
                }
            } else if !prev_immersive && vis.immersive_hidden && prev_want_visible {
                if let Some(ref surface) = inst.surface {
                    surface.prepare_release_hit_keep_visible();
                }
                inst.hide_window_after_ms =
                    Some(mono_ms.saturating_add(HOME_INDICATOR_IMMERSIVE_HIDE_DELAY_MS));
                ui_ops.push(PendingUiOp::SetImmersiveSuppressed(
                    inst.ui_handle.clone(),
                    true,
                ));
            } else if !inst.was_dock_expanded_here && vis.dock_expanded_here && prev_want_visible {
                if let Some(ref surface) = inst.surface {
                    surface.prepare_release_hit_keep_visible();
                }
                inst.hide_window_after_ms =
                    Some(mono_ms.saturating_add(HOME_INDICATOR_WAKE_MORPH_HIDE_DELAY_MS));
                ui_ops.push(PendingUiOp::BeginWakeMorph(inst.ui_handle.clone()));
            }

            let morph_elapsed = inst
                .hide_window_after_ms
                .is_none_or(|deadline| mono_ms >= deadline);
            if morph_elapsed {
                inst.hide_window_after_ms = None;
                inst.wake_machine.reset();
                if let Some(ref mut surface) = inst.surface {
                    let action = surface.prepare_hide_action();
                    if !matches!(action, HomeIndicatorSurfaceAction::None) {
                        win32_actions.push((action, None));
                        ui_ops.push(PendingUiOp::SnapHidden(inst.ui_handle.clone()));
                    }
                }
            } else {
                needs_fast_tick = true;
            }
        }

        inst.was_dock_expanded_here = vis.dock_expanded_here;
        needs_fast_tick
    }

    fn dispatch_pending_ops_unlocked(
        runtime: &Arc<ShellRuntime>,
        mono_ms: u64,
        wake_requests: Vec<isize>,
        ui_ops: Vec<PendingUiOp>,
        win32_actions: Vec<(HomeIndicatorSurfaceAction, Option<isize>)>,
    ) {
        for hmon in wake_requests {
            runtime.request_home_indicator_dock_wake(hmon, mono_ms);
        }
        for op in ui_ops {
            op.apply();
        }
        for (action, raise_hwnd) in win32_actions {
            let _ = action.apply_unlocked();
            if let Some(hwnd) = raise_hwnd
                && hwnd != 0
            {
                let _ = ensure_shell_overlay_topmost(hwnd);
            }
        }
    }

    /// Synchronizes per-monitor visibility, immersive suppression, flags, and `28 ms` fast-fling
    /// seam rechecks; returns `true` when any indicator is mid-morph or mid-recheck (`10 ms` tick).
    pub(crate) fn sync_visibility_and_rechecks_unlocked(
        host: &Arc<Mutex<Self>>,
        runtime: &Arc<ShellRuntime>,
        mono_ms: u64,
        cursor_opt: Option<(i32, i32)>,
        immersive_hidden: bool,
        game_mode_lock: GameModeLockState,
        fs_monitors: &HashSet<isize>,
    ) -> bool {
        let entries: Vec<(isize, Arc<Mutex<HomeIndicatorInstance>>)> = {
            let Ok(guard) = host.try_lock() else {
                return false;
            };
            guard
                .instances
                .iter()
                .map(|(&hmon, inst)| (hmon, Arc::clone(inst)))
                .collect()
        };
        if entries.is_empty() {
            return false;
        }

        let active_dock_hmon = runtime.active_dock_monitor();
        let dock_hidden = runtime
            .dock_currently_hidden
            .load(std::sync::atomic::Ordering::Acquire);
        let dock_hide_progress = runtime.dock_hide_progress();
        let dock_fs_hidden = fs_monitors.contains(&active_dock_hmon) && dock_hidden;
        let env = IndicatorSyncEnv {
            mono_ms,
            cursor_opt,
            immersive_hidden,
            left_button_down: is_left_mouse_button_down(),
            light_bg: runtime.is_menubar_light_wallpaper(),
            reduce_tp: runtime.effective_reduce_transparency(),
            reduce_motion: runtime.effective_reduce_motion(),
        };

        let mut win32_actions: Vec<(HomeIndicatorSurfaceAction, Option<isize>)> =
            Vec::with_capacity(entries.len());
        let mut ui_ops: Vec<PendingUiOp> = Vec::with_capacity(entries.len() * 2);
        let mut wake_requests: Vec<isize> = Vec::new();
        let mut needs_fast_tick = false;

        for (hmon, inst_arc) in entries {
            let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
            let is_fs_here = fs_monitors.contains(&hmon);
            let force_immediate_hide = game_mode_lock.locks_monitor(hmon);

            Self::sync_instance_visual_flags(&mut inst, &env, is_fs_here, &mut ui_ops);

            if Self::evaluate_instance_recheck(
                hmon,
                &mut inst,
                &env,
                force_immediate_hide,
                &mut ui_ops,
                &mut wake_requests,
            ) {
                needs_fast_tick = true;
            }

            // Clear expired post-wake suppression once timeout elapses (or once Dock genuinely opened).
            if inst
                .waking_dock_until_ms
                .is_some_and(|until| mono_ms >= until)
            {
                inst.waking_dock_until_ms = None;
            }
            let waking_suppressed = inst.waking_dock_until_ms.is_some();

            let dock_expanded_here = (hmon == active_dock_hmon)
                && !(dock_hidden
                    && (dock_hide_progress >= HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS
                        || dock_fs_hidden));
            if Self::update_instance_visibility(
                &mut inst,
                mono_ms,
                IndicatorVisibilityInput {
                    dock_expanded_here,
                    immersive_hidden,
                    force_immediate_hide,
                    waking_suppressed,
                },
                &mut ui_ops,
                &mut win32_actions,
            ) {
                needs_fast_tick = true;
            }
        }

        // Apply ALL Win32 actions, UI state updates, and wake dispatches strictly outside locks.
        Self::dispatch_pending_ops_unlocked(runtime, mono_ms, wake_requests, ui_ops, win32_actions);

        needs_fast_tick
    }

    /// Cleanly hides, unregisters, and closes all Home Indicator windows during shutdown.
    pub(crate) fn detach_all(&mut self, runtime: &ShellRuntime) {
        let drained: Vec<(isize, Arc<Mutex<HomeIndicatorInstance>>)> =
            self.instances.drain().collect();
        let mut cleanup = Vec::with_capacity(drained.len());
        for (hmon, inst_arc) in drained {
            let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
            let hwnd = inst.surface.as_ref().map_or(0, |s| s.hwnd());
            let action = inst
                .surface
                .as_mut()
                .map_or(HomeIndicatorSurfaceAction::None, |s| {
                    s.prepare_hide_action()
                });
            let wh = inst.window_handle.take();
            inst.surface.take();
            cleanup.push((hmon, hwnd, action, wh));
        }
        for (hmon, hwnd, action, wh) in cleanup {
            let _ = action.apply_unlocked();
            runtime.unregister_home_indicator_hwnd(hmon, hwnd);
            if let Some(handle) = wh {
                handle.close();
            }
        }
    }
}

fn build_pointer_event_hook(
    hmon: isize,
    inst_weak: Weak<Mutex<HomeIndicatorInstance>>,
    rt_weak: Weak<ShellRuntime>,
) -> DockSurfaceEventHook {
    Arc::new(move |ev: DockSurfaceEvent| match ev {
        DockSurfaceEvent::PointerMove {
            screen_x, screen_y, ..
        } => {
            let Some(inst_arc) = inst_weak.upgrade() else {
                return;
            };
            let Some(rt) = rt_weak.upgrade() else {
                return;
            };
            if rt.is_game_mode_locked_on_monitor(hmon) {
                return;
            }
            let mono_ms = monotonic_now_ms();
            let left_button_down = is_left_mouse_button_down();
            let prev_sample = rt.last_cursor_sample();

            enum PostHookOp {
                None,
                WakeNow(AppHandle<HomeIndicatorState>),
                NotifyRecheck,
            }

            let op = {
                let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
                if !inst.want_visible || inst.immersive_hidden || inst.surface.is_none() {
                    return;
                }
                let dpi_scale = inst.geometry.dpi_scale.max(0.5);
                let mon_bottom = inst.geometry.monitor_rect_px.bottom;
                let covered_seam = inst.geometry.has_covered_bottom_seam;
                let vy_override = prev_sample.and_then(|(px, py, pms)| {
                    if mono_ms > pms
                        && mono_ms.saturating_sub(pms) <= HOME_INDICATOR_VELOCITY_WINDOW_MS
                    {
                        Some(
                            compute_cursor_velocity_dip_per_sec(
                                (px, py),
                                pms,
                                (screen_x, screen_y),
                                mono_ms,
                                dpi_scale,
                            )
                            .1,
                        )
                    } else {
                        None
                    }
                });
                let immersive_hidden = inst.immersive_hidden;
                let dec = inst.wake_machine.on_mouse_move(HomeIndicatorMoveInput {
                    now_ms: mono_ms,
                    cursor_px: (screen_x, screen_y),
                    monitor_bottom_px: mon_bottom,
                    dpi_scale,
                    covered_bottom_seam: covered_seam,
                    left_button_down,
                    immersive_hidden,
                    vertical_speed_override_dip_per_sec: vy_override,
                });

                match dec {
                    HomeIndicatorWakeDecision::WakeNow => {
                        if let Some(ref surface) = inst.surface {
                            surface.prepare_release_hit_keep_visible();
                        }
                        inst.pending_recheck_deadline_ms = None;
                        inst.want_visible = false;
                        inst.hide_window_after_ms = Some(
                            mono_ms.saturating_add(HOME_INDICATOR_WAKE_MORPH_HIDE_DELAY_MS),
                        );
                        inst.waking_dock_until_ms =
                            Some(mono_ms.saturating_add(HOME_INDICATOR_POST_WAKE_SUPPRESS_MS));
                        PostHookOp::WakeNow(inst.ui_handle.clone())
                    }
                    HomeIndicatorWakeDecision::PendingRecheck { deadline_ms } => {
                        inst.pending_recheck_deadline_ms = Some(deadline_ms);
                        PostHookOp::NotifyRecheck
                    }
                    HomeIndicatorWakeDecision::CancelledPassThrough
                    | HomeIndicatorWakeDecision::SuppressedLeftDrag
                    | HomeIndicatorWakeDecision::SuppressedImmersive
                    | HomeIndicatorWakeDecision::Idle => {
                        inst.pending_recheck_deadline_ms = None;
                        PostHookOp::None
                    }
                }
            };

            rt.publish_cursor_sample(screen_x, screen_y, mono_ms);

            match op {
                PostHookOp::WakeNow(ui) => {
                    ui.update(|state, _| state.begin_wake_morph());
                    ui.wake();
                    rt.request_home_indicator_dock_wake(hmon, mono_ms);
                }
                PostHookOp::NotifyRecheck => {
                    rt.notify_autohide_poller();
                }
                PostHookOp::None => {}
            }
        }
        DockSurfaceEvent::PointerLeave => {
            let Some(inst_arc) = inst_weak.upgrade() else {
                return;
            };
            let mut inst = inst_arc.lock().unwrap_or_else(|e| e.into_inner());
            if inst.pending_recheck_deadline_ms.is_some()
                && let Some((_, cy)) = sync_cursor_screen_point()
                && cy >= inst.geometry.monitor_rect_px.bottom
            {
                inst.pending_recheck_deadline_ms = None;
                inst.wake_machine.reset();
            }
        }
        _ => {}
    })
}
