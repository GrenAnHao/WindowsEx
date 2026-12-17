//! Cross-monitor singleton Dock summon, hot-unplug migration, and Home Indicator wake.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_ui::MotionConfig;
use shell_win32::{
    DockMigrationAction, DockMigrationConfig, DockMigrationController, DockMigrationInput,
    FullscreenOverlayPeekInput, FullscreenTransitionMachine, GameModeLockState, MonitorTopology,
    MonitorWindowMode,
};

use crate::apps_launcher::AppsLauncherController;
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::dock_compositor::DockCompositorState;
use super::dock_autohide::DockAutohideState;
use super::dock_reposition::{
    dispatch_dock_reposition_to_target, dispatch_dock_wake_from_home_indicator_to_target,
};
use super::window_ecology::WindowEcologyState;

pub(super) struct DockMigrationTickCtx<'a> {
    pub(super) now_ms: u64,
    pub(super) cursor_opt: Option<(i32, i32)>,
    pub(super) raw_mouse_dy_px: i32,
    pub(super) raw_mouse_is_absolute: bool,
    pub(super) mouse_button_down: bool,
    pub(super) window_movesize_active: bool,
    pub(super) user_auto_hide: bool,
    pub(super) reduce_motion: bool,
    pub(super) game_mode_lock: GameModeLockState,
    pub(super) motion_cfg: &'a MotionConfig,
    pub(super) topology: &'a MonitorTopology,
    pub(super) runtime: &'a Arc<ShellRuntime>,
    pub(super) dock_compositor: &'a Arc<Mutex<DockCompositorState>>,
    pub(super) popovers: &'a Arc<Mutex<PopoverController>>,
    pub(super) apps_launcher: &'a Arc<Mutex<AppsLauncherController>>,
    pub(super) migration_ctrl: &'a mut DockMigrationController,
    pub(super) ecology: &'a mut WindowEcologyState,
    pub(super) dock_state: &'a mut DockAutohideState,
}

pub(super) fn tick_dock_migration_and_wake(mut ctx: DockMigrationTickCtx<'_>) {
    let rt_active_dock = ctx.runtime.active_dock_monitor();
    if !ctx.migration_ctrl.is_migrating()
        && rt_active_dock != 0
        && rt_active_dock != ctx.migration_ctrl.active_dock_monitor()
    {
        *ctx.migration_ctrl = DockMigrationController::new(rt_active_dock);
    }

    let mig_cfg = build_dock_migration_config(
        ctx.runtime,
        ctx.motion_cfg,
        ctx.reduce_motion,
        ctx.game_mode_lock,
    );
    let mig_input = DockMigrationInput {
        now_ms: ctx.now_ms,
        cursor_px: ctx.cursor_opt,
        raw_mouse_dy_px: ctx.raw_mouse_dy_px,
        raw_mouse_is_absolute: ctx.raw_mouse_is_absolute,
        mouse_button_down: ctx.mouse_button_down,
        window_movesize_active: ctx.window_movesize_active,
        dock_currently_visible: !ctx.runtime.dock_currently_hidden.load(Ordering::Acquire),
        fullscreen_monitors: &ctx.ecology.cached_fs_vec,
    };
    for action in ctx.migration_ctrl.tick(ctx.topology, &mig_cfg, mig_input) {
        handle_dock_migration_action(action, &mut ctx);
    }

    // Consume instant pure-WM_MOUSEMOVE Home Indicator wake or cross-monitor recall.
    if let Some(wake_req) = ctx.runtime.take_pending_home_indicator_dock_wake() {
        handle_home_indicator_dock_wake(wake_req.monitor_id, &mut ctx);
    }
}

fn build_dock_migration_config(
    runtime: &ShellRuntime,
    motion_cfg: &MotionConfig,
    reduce_motion: bool,
    game_mode_lock: GameModeLockState,
) -> DockMigrationConfig {
    DockMigrationConfig {
        edge: runtime.dock_position(),
        separate_spaces: runtime.separate_spaces_enabled(),
        summon_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_summon_dwell_ms),
        fullscreen_summon_dwell_ms: u64::from(
            motion_cfg.measured.dock_fullscreen_peek_delay_ms,
        ),
        push_threshold_px: motion_cfg.tunables.dock_monitor_push_threshold_px as i32,
        push_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_push_dwell_ms),
        overpush_threshold_dip: motion_cfg.tunables.dock_monitor_overpush_dip,
        overpush_window_ms: 80,
        fullscreen_overpush_threshold_dip: motion_cfg.tunables.dock_fullscreen_overpush_dip,
        max_horizontal_sweep_dip_per_sec: 500.0,
        retract_ms: u64::from(motion_cfg.tunables.dock_monitor_retract_ms),
        present_ms: u64::from(motion_cfg.tunables.dock_monitor_present_ms),
        reduce_motion,
        reduce_motion_fade_ms: 75,
        blocked_fullscreen_monitor: game_mode_lock.blocked_monitor(),
    }
}

fn handle_dock_migration_action(
    action: DockMigrationAction,
    ctx: &mut DockMigrationTickCtx<'_>,
) {
    match action {
        DockMigrationAction::CloseTransientOverlays => {
            ctx.runtime.cancel_active_dock_drag();
            let rt_close = Arc::clone(ctx.runtime);
            let pop_close = Arc::clone(ctx.popovers);
            let apps_close = Arc::clone(ctx.apps_launcher);
            ctx.runtime.dock_handle.update(move |_, _| {
                if let Ok(mut ctrl) = pop_close.try_lock()
                    && rt_close.is_dock_popover_open()
                {
                    ctrl.close(&rt_close);
                }
                if let Ok(mut apps) = apps_close.try_lock()
                    && apps.is_open()
                {
                    apps.close(&rt_close);
                }
            });
        }
        DockMigrationAction::BeginRetractOld { duration_ms, .. } => {
            ctx.runtime
                .dock_currently_hidden
                .store(true, Ordering::Release);
            ctx.runtime.dock_peek_active.store(false, Ordering::Release);
            let dc_ui = Arc::clone(ctx.dock_compositor);
            ctx.runtime.dock_handle.update(move |state, _| {
                state.start_migration_retract(duration_ms as u32);
                if let Ok(mut dc) = dc_ui.lock() {
                    dc.set_auto_hidden(true);
                }
            });
            ctx.runtime.wake_dock_surface();
        }
        DockMigrationAction::RepositionToMonitor {
            target,
            animate_present,
            present_duration_ms,
            reduce_motion: act_rm,
        } => {
            ctx.dock_state.fs_machine = FullscreenTransitionMachine::new();
            ctx.dock_state.fs_peek.reset();
            ctx.dock_state.fs_peeking = false;
            ctx.dock_state.machine.reset_peek();
            let target_mode = ctx
                .ecology
                .cached_monitor_modes
                .get(&target.hmonitor)
                .copied()
                .unwrap_or(MonitorWindowMode::NormalFloating);
            let target_is_fs = ctx.ecology.cached_fs_monitors.contains(&target.hmonitor)
                || target_mode.is_fullscreen();
            let effective_smart_dodge = ctx
                .runtime
                .effective_dock_smart_dodge(ctx.motion_cfg.tunables.dock_maximized_policy);
            let target_should_dodge = target_is_fs
                || (effective_smart_dodge
                    && target_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
            ctx.ecology.cached_dock_mode = target_mode;
            ctx.ecology.cached_dock_fs = target_is_fs;
            ctx.ecology.cached_should_dodge = target_should_dodge;
            ctx.runtime
                .dock_dodge_active
                .store(target_should_dodge, Ordering::Release);
            ctx.runtime
                .fullscreen_active
                .store(target_is_fs, Ordering::Release);
            let remain_hidden = ctx.user_auto_hide || target_should_dodge;
            shell_win32::log_event(
                "dock_migrate",
                format!(
                    "reposition target_hmon=0x{:x} mode={target_mode:?} fs={target_is_fs} dodge={target_should_dodge} animate={animate_present}",
                    target.hmonitor
                ),
            );
            if animate_present && !target_is_fs && remain_hidden {
                // Prime `DockAutoHideMachine` peek immediately on summoned presentation.
                ctx.dock_state.machine.force_peek_open();
            } else if animate_present && target_is_fs {
                ctx.dock_state.fs_peeking = true;
                let _ = ctx.dock_state.fs_peek.update(FullscreenOverlayPeekInput {
                    now_ms: ctx.now_ms,
                    is_fullscreen: true,
                    cursor_at_top_2dip: false,
                    cursor_in_menubar: false,
                    menubar_popover_open: false,
                    cursor_at_bottom_4dip: true,
                    cursor_in_dock: true,
                    dock_popover_open: false,
                    dock_autohide_delay_ms: 0,
                });
            }
            dispatch_dock_reposition_to_target(
                target,
                animate_present,
                present_duration_ms,
                act_rm,
                remain_hidden,
                ctx.runtime,
                ctx.dock_compositor,
                ctx.popovers,
            );
        }
        DockMigrationAction::FinishPresent { .. } => {}
    }
}

fn handle_home_indicator_dock_wake(monitor_id: isize, ctx: &mut DockMigrationTickCtx<'_>) {
    if ctx.game_mode_lock.locks_monitor(monitor_id) {
        return;
    }
    let current_dock_hmon = ctx.runtime.active_dock_monitor();
    ctx.dock_state.same_mon_edge_gate.reset();
    if monitor_id == current_dock_hmon {
        wake_dock_on_current_monitor(ctx);
    } else if let Some(target) = ctx.topology.find_by_hmonitor(monitor_id) {
        recall_dock_to_target_monitor(*target, ctx);
    }
}

fn wake_dock_on_current_monitor(ctx: &mut DockMigrationTickCtx<'_>) {
    let fs_now = ctx.ecology.cached_dock_fs;
    shell_win32::log_event(
        "dock_migrate",
        format!(
            "wake_home_indicator hmon=0x{:x} fs={fs_now}",
            ctx.runtime.active_dock_monitor()
        ),
    );
    if fs_now {
        ctx.dock_state.fs_peek.force_dock_peek_open();
        ctx.dock_state.fs_peeking = true;
    } else {
        ctx.dock_state.machine.force_peek_open();
    }
    ctx.runtime
        .dock_currently_hidden
        .store(false, Ordering::Release);
    ctx.runtime.dock_peek_active.store(true, Ordering::Release);
    ctx.runtime.set_dock_hide_progress(0.0);
    let dc_ui = Arc::clone(ctx.dock_compositor);
    let suppress_topmost = ctx.ecology.cached_dock_mode.is_exclusive_d3d();
    let fs_now = ctx.ecology.cached_dock_fs;
    ctx.runtime.dock_handle.update(move |state, _| {
        let _stage = enter_ui_stage(UiStage::DockSync);
        let resting = state.current_resting_bounds();
        if let Ok(mut comp) = dc_ui.lock() {
            if fs_now {
                comp.set_fullscreen_hidden(false, false, resting);
                comp.set_auto_hidden(false);
            } else {
                comp.set_auto_hidden_with_topmost(false, !suppress_topmost);
            }
        }
        state.wake_from_home_indicator();
    });
    ctx.runtime.wake_dock_surface();
}

fn recall_dock_to_target_monitor(
    target: shell_win32::DisplayDescriptor,
    ctx: &mut DockMigrationTickCtx<'_>,
) {
    ctx.runtime.cancel_active_dock_drag();
    if ctx.runtime.is_dock_popover_open() {
        let rt_close = Arc::clone(ctx.runtime);
        let pop_close = Arc::clone(ctx.popovers);
        ctx.runtime.dock_handle.update(move |_, _| {
            if rt_close.is_dock_popover_open()
                && let Ok(mut ctrl) = pop_close.try_lock()
            {
                ctrl.close(&rt_close);
            }
        });
    }
    if ctx.apps_launcher.try_lock().is_ok_and(|a| a.is_open()) {
        let rt_close = Arc::clone(ctx.runtime);
        let apps_close = Arc::clone(ctx.apps_launcher);
        ctx.runtime.dock_handle.update(move |_, _| {
            if let Ok(mut apps) = apps_close.try_lock()
                && apps.is_open()
            {
                apps.close(&rt_close);
            }
        });
    }

    ctx.migration_ctrl.set_active_dock_monitor(target.hmonitor);
    ctx.dock_state.fs_machine = FullscreenTransitionMachine::new();
    ctx.dock_state.fs_peek.reset();
    ctx.dock_state.fs_peeking = false;
    ctx.dock_state.machine.reset_peek();

    ctx.ecology.cached_dock_mode = ctx
        .ecology
        .cached_monitor_modes
        .get(&target.hmonitor)
        .copied()
        .unwrap_or(MonitorWindowMode::NormalFloating);
    let target_is_fs = ctx.ecology.cached_fs_monitors.contains(&target.hmonitor)
        || ctx.ecology.cached_dock_mode.is_fullscreen();
    shell_win32::log_event(
        "dock_migrate",
        format!(
            "recall target_hmon=0x{:x} mode={:?} fs={target_is_fs}",
            target.hmonitor, ctx.ecology.cached_dock_mode
        ),
    );
    ctx.ecology.cached_dock_fs = target_is_fs;
    let effective_smart_dodge = ctx
        .runtime
        .effective_dock_smart_dodge(ctx.motion_cfg.tunables.dock_maximized_policy);
    ctx.ecology.cached_should_dodge = target_is_fs
        || (effective_smart_dodge
            && ctx.ecology.cached_dock_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
    ctx.runtime
        .dock_dodge_active
        .store(ctx.ecology.cached_should_dodge, Ordering::Release);
    ctx.runtime
        .fullscreen_active
        .store(target_is_fs, Ordering::Release);
    ctx.runtime
        .dock_currently_hidden
        .store(false, Ordering::Release);
    ctx.runtime.dock_peek_active.store(true, Ordering::Release);
    ctx.runtime.set_dock_hide_progress(0.0);

    if target_is_fs {
        let _ = ctx.dock_state.fs_machine.update(ctx.now_ms, true);
        let _ = ctx
            .dock_state
            .fs_machine
            .update(ctx.now_ms.saturating_add(1_000), true);
        ctx.dock_state.fs_peeking = true;
        ctx.dock_state.fs_peek.force_dock_peek_open();
    } else if ctx.user_auto_hide || ctx.ecology.cached_should_dodge {
        ctx.dock_state.machine.force_peek_open();
    }

    dispatch_dock_wake_from_home_indicator_to_target(
        target,
        ctx.runtime,
        ctx.dock_compositor,
        ctx.popovers,
    );
}
