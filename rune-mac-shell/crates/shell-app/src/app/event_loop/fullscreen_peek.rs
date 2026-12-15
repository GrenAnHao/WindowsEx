//! Primary and secondary MenuBar fullscreen suspension and top 2 DIP edge-peek transitions.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use shell_compositor::ensure_menubar_overlay_topmost_interactive;
use shell_win32::{
    FullscreenOverlayPeek, FullscreenOverlayPeekInput, FullscreenTransitionEvent,
    FullscreenTransitionMachine, GameModeLockState, MonitorWindowMode, is_cursor_at_top_wake_edge,
};

use crate::layout::ShellWindowLayout;
use crate::multi_monitor::{SecondaryMenuBarRuntime, resolve_menubar_backdrop_mode_with_frosted};
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::super::menubar_compositor::{MenuBarCompositorState, SecondaryMenuBarHost};

#[inline]
fn is_hwnd_visible(hwnd: isize) -> bool {
    hwnd != 0
        && unsafe {
            windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(
                windows::Win32::Foundation::HWND(hwnd as *mut _),
            )
            .as_bool()
        }
}

#[inline]
fn wake_secondary_menubar(
    sec_rt: &SecondaryMenuBarRuntime,
    sec_comp: &Mutex<MenuBarCompositorState>,
) {
    if let Ok(c) = sec_comp.lock() {
        let _ = c.post_state_updated();
    }
    sec_rt.app_handle.wake();
}

const SELF_HEAL_COOLDOWN_MS: u64 = 250;

type NonFsHealTimers = (Option<u64>, Option<u64>);
type SecondaryHealMap = BTreeMap<isize, NonFsHealTimers>;

static SECONDARY_NON_FS_SHOW_HEAL: OnceLock<Mutex<SecondaryHealMap>> = OnceLock::new();

#[allow(clippy::too_many_arguments)]
fn should_trigger_non_fs_show_self_heal(
    now_ms: u64,
    is_fullscreen: bool,
    is_transitioning: bool,
    has_delayed_show: bool,
    mb_hwnd: isize,
    hwnd_visible: bool,
    invisible_since_ms: &mut Option<u64>,
    last_heal_ms: &mut Option<u64>,
) -> bool {
    if is_fullscreen || is_transitioning || has_delayed_show || mb_hwnd == 0 || hwnd_visible {
        *invisible_since_ms = None;
        if !is_fullscreen && hwnd_visible {
            *last_heal_ms = None;
        }
        return false;
    }
    let since = *invisible_since_ms.get_or_insert(now_ms);
    if now_ms.saturating_sub(since) >= SELF_HEAL_COOLDOWN_MS
        && last_heal_ms.is_none_or(|t| now_ms.saturating_sub(t) >= SELF_HEAL_COOLDOWN_MS)
    {
        *last_heal_ms = Some(now_ms);
        true
    } else {
        false
    }
}

pub(super) struct PrimaryMenubarFsState {
    pub(super) machine: FullscreenTransitionMachine,
    pub(super) peek: FullscreenOverlayPeek,
    pub(super) peeking: bool,
    pub(super) last_hide_self_heal_ms: Option<u64>,
    pub(super) non_fs_invisible_since_ms: Option<u64>,
    pub(super) last_show_self_heal_ms: Option<u64>,
}

impl PrimaryMenubarFsState {
    pub(super) fn new() -> Self {
        Self {
            machine: FullscreenTransitionMachine::new(),
            peek: FullscreenOverlayPeek::new(),
            peeking: false,
            last_hide_self_heal_ms: None,
            non_fs_invisible_since_ms: None,
            last_show_self_heal_ms: None,
        }
    }
}

pub(super) struct PrimaryMenubarFsCtx<'a> {
    pub(super) now_ms: u64,
    pub(super) cached_primary_fs: bool,
    pub(super) game_mode_lock: GameModeLockState,
    pub(super) mb_fs_exit_delay_ms: u64,
    pub(super) wake_dwell_ms: u64,
    pub(super) cursor_opt: Option<(i32, i32)>,
    pub(super) layout: &'a ShellWindowLayout,
    pub(super) runtime: &'a Arc<ShellRuntime>,
    pub(super) menubar_compositor: &'a Arc<Mutex<MenuBarCompositorState>>,
    pub(super) popovers: &'a Arc<Mutex<PopoverController>>,
}

fn heal_primary_non_fs_visibility(
    state: &mut PrimaryMenubarFsState,
    ctx: &PrimaryMenubarFsCtx<'_>,
) {
    let mb_hwnd = ctx.runtime.menubar_hwnd();
    if !should_trigger_non_fs_show_self_heal(
        ctx.now_ms,
        ctx.cached_primary_fs,
        state.machine.is_transitioning(),
        state.machine.has_delayed_show(),
        mb_hwnd,
        is_hwnd_visible(mb_hwnd),
        &mut state.non_fs_invisible_since_ms,
        &mut state.last_show_self_heal_ms,
    ) {
        return;
    }
    state.peeking = false;
    state.peek.reset();
    state.machine.set_os_hidden(false);
    let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
    ctx.runtime.menubar_handle.update(move |mb_state, _| {
        mb_state.set_fullscreen_hidden(false);
        if let Ok(mut comp) = menu_comp_ui.lock() {
            comp.begin_fullscreen_show();
            comp.finish_fullscreen_show();
        }
    });
    ctx.runtime.wake_menubar_surface();
}

pub(super) fn tick_primary_menubar_fullscreen(
    state: &mut PrimaryMenubarFsState,
    ctx: PrimaryMenubarFsCtx<'_>,
) {
    let events = state.machine.update_with_show_delay(
        ctx.now_ms,
        ctx.cached_primary_fs,
        ctx.mb_fs_exit_delay_ms,
    );
    for event in events {
        handle_primary_menubar_fs_event(state, event, &ctx);
    }
    if ctx.cached_primary_fs && !state.machine.is_transitioning() {
        if ctx.game_mode_lock.locks_monitor(ctx.runtime.primary_monitor_id()) {
            dismiss_primary_menubar_fs_peek_if_open(state, &ctx);
        } else {
            tick_primary_menubar_fs_peek(state, &ctx);
        }
        if !state.peeking {
            let mb_hwnd = ctx.runtime.menubar_hwnd();
            if is_hwnd_visible(mb_hwnd)
                && state
                    .last_hide_self_heal_ms
                    .is_none_or(|t| ctx.now_ms.saturating_sub(t) >= SELF_HEAL_COOLDOWN_MS)
            {
                state.last_hide_self_heal_ms = Some(ctx.now_ms);
                state.machine.set_os_hidden(true);
                let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
                ctx.runtime.menubar_handle.update(move |mb_state, _| {
                    mb_state.set_fullscreen_hidden(true);
                    if let Ok(mut comp) = menu_comp_ui.lock() {
                        comp.finish_fullscreen_hide();
                    }
                });
                ctx.runtime.wake_menubar_surface();
            }
        }
        state.non_fs_invisible_since_ms = None;
        state.last_show_self_heal_ms = None;
    } else {
        heal_primary_non_fs_visibility(state, &ctx);
    }
}

fn handle_primary_menubar_fs_event(
    state: &mut PrimaryMenubarFsState,
    event: FullscreenTransitionEvent,
    ctx: &PrimaryMenubarFsCtx<'_>,
) {
    match event {
        FullscreenTransitionEvent::BeginHide => {
            state.peeking = false;
            state.peek.reset();
            state.non_fs_invisible_since_ms = None;
            state.last_show_self_heal_ms = None;
            let pop_fs = Arc::clone(ctx.popovers);
            let rt_fs = Arc::clone(ctx.runtime);
            ctx.runtime.popover_handle.update(move |pop_state, _| {
                if !rt_fs.is_dock_popover_open()
                    && let Ok(mut pop) = pop_fs.lock()
                {
                    pop.close_with_state(pop_state, &rt_fs);
                }
            });
            let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
            ctx.runtime.menubar_handle.update(move |mb_state, _| {
                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                mb_state.set_fullscreen_hidden(true);
                if let Ok(mut comp) = menu_comp_ui.lock() {
                    comp.begin_fullscreen_hide();
                }
            });
            ctx.runtime.wake_menubar_surface();
        }
        FullscreenTransitionEvent::FinishHide => {
            let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
            ctx.runtime.menubar_handle.update(move |_state, _| {
                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                if let Ok(mut comp) = menu_comp_ui.lock() {
                    comp.finish_fullscreen_hide();
                }
            });
            ctx.runtime.wake_menubar_surface();
        }
        FullscreenTransitionEvent::BeginShow => {
            state.peek.reset();
            state.peeking = false;
            state.last_hide_self_heal_ms = None;
            state.non_fs_invisible_since_ms = None;
            state.last_show_self_heal_ms = None;
            let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
            ctx.runtime.menubar_handle.update(move |mb_state, _| {
                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                if let Ok(mut comp) = menu_comp_ui.lock() {
                    comp.begin_fullscreen_show();
                }
                mb_state.set_fullscreen_hidden(false);
            });
            ctx.runtime.wake_menubar_surface();
        }
        FullscreenTransitionEvent::FinishShow => {
            state.last_hide_self_heal_ms = None;
            state.non_fs_invisible_since_ms = None;
            state.last_show_self_heal_ms = None;
            let menu_comp_ui = Arc::clone(ctx.menubar_compositor);
            ctx.runtime.menubar_handle.update(move |_state, _| {
                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                if let Ok(mut comp) = menu_comp_ui.lock() {
                    comp.finish_fullscreen_show();
                }
            });
            ctx.runtime.wake_menubar_surface();
        }
    }
}

fn dismiss_primary_menubar_fs_peek_if_open(
    state: &mut PrimaryMenubarFsState,
    ctx: &PrimaryMenubarFsCtx<'_>,
) {
    state.peek.reset();
    if !state.peeking {
        return;
    }
    state.peeking = false;
    state.machine.set_os_hidden(true);
    state.last_hide_self_heal_ms = None;
    let pop_fs = Arc::clone(ctx.popovers);
    let rt_fs = Arc::clone(ctx.runtime);
    ctx.runtime.popover_handle.update(move |pop_state, _| {
        if !rt_fs.is_dock_popover_open()
            && let Ok(mut pop) = pop_fs.lock()
        {
            pop.close_with_state(pop_state, &rt_fs);
        }
    });
    let mc_ui = Arc::clone(ctx.menubar_compositor);
    ctx.runtime.menubar_handle.update(move |mb_state, _| {
        mb_state.set_fullscreen_hidden(true);
        if let Ok(mut comp) = mc_ui.lock() {
            comp.finish_fullscreen_hide();
        }
    });
    ctx.runtime.wake_menubar_surface();
}

fn tick_primary_menubar_fs_peek(state: &mut PrimaryMenubarFsState, ctx: &PrimaryMenubarFsCtx<'_>) {
    let monitor = ctx.layout.monitor_bounds_px();
    let primary_scale = (ctx.layout.scale as f32).max(0.5);
    let cursor_at_top_2dip = ctx.cursor_opt.is_some_and(|pt| {
        is_cursor_at_top_wake_edge(
            pt,
            monitor.left,
            monitor.right,
            monitor.top,
            primary_scale,
        )
    });
    let cursor_in_menubar = state.peeking
        && ctx.cursor_opt.is_some_and(|(cx, cy)| {
            cx >= monitor.left
                && cx < monitor.right
                && cy >= monitor.top
                && cy <= monitor.top + ctx.layout.menubar_height_px() + 4
        });
    let primary_hmon = ctx.runtime.primary_monitor_id();
    let primary_popover_open = ctx.runtime.is_menubar_popover_open()
        && (primary_hmon == 0 || ctx.runtime.active_focus_monitor() == primary_hmon);
    let peek_dec = state.peek.update(FullscreenOverlayPeekInput {
        now_ms: ctx.now_ms,
        is_fullscreen: true,
        cursor_at_top_2dip,
        cursor_in_menubar,
        menubar_popover_open: primary_popover_open,
        cursor_at_bottom_4dip: false,
        cursor_in_dock: false,
        dock_popover_open: false,
        dock_autohide_delay_ms: ctx.wake_dwell_ms,
    });
    if peek_dec.show_menubar_overlay == state.peeking {
        return;
    }
    state.peeking = peek_dec.show_menubar_overlay;
    let show = state.peeking;
    state.machine.set_os_hidden(!show);
    if show {
        state.last_hide_self_heal_ms = None;
    }
    let mb_hwnd = ctx.runtime.menubar_hwnd();
    let mc_ui = Arc::clone(ctx.menubar_compositor);
    ctx.runtime.menubar_handle.update(move |mb_state, _| {
        mb_state.set_fullscreen_hidden(!show);
        if let Ok(mut comp) = mc_ui.lock() {
            if show {
                comp.begin_fullscreen_show();
                comp.finish_fullscreen_show();
            } else {
                comp.finish_fullscreen_hide();
            }
        }
        if show && mb_hwnd != 0 {
            let _ = ensure_menubar_overlay_topmost_interactive(mb_hwnd);
        }
    });
    ctx.runtime.wake_menubar_surface();
}

pub(super) struct SecondaryMenubarsFsCtx<'a> {
    pub(super) now_ms: u64,
    pub(super) modes_refreshed: bool,
    pub(super) cached_primary_mode: MonitorWindowMode,
    pub(super) cached_monitor_modes: &'a BTreeMap<isize, MonitorWindowMode>,
    pub(super) game_mode_lock: GameModeLockState,
    pub(super) mb_fs_exit_delay_ms: u64,
    pub(super) wake_dwell_ms: u64,
    pub(super) cursor_opt: Option<(i32, i32)>,
    pub(super) runtime: &'a Arc<ShellRuntime>,
    pub(super) secondary_menubar_host: &'a Arc<Mutex<SecondaryMenuBarHost>>,
}

fn heal_secondary_non_fs_visibility(
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
    ctx: &SecondaryMenubarsFsCtx<'_>,
    sec_fs: bool,
    sec_has_delayed_show: bool,
) {
    let transitioning = sec_rt
        .fs_machine
        .lock()
        .map(|m| m.is_transitioning())
        .unwrap_or(false);
    let sec_hwnd = sec_rt.menubar_hwnd.load(Ordering::Acquire);
    let visible = is_hwnd_visible(sec_hwnd);
    let should_heal = SECONDARY_NON_FS_SHOW_HEAL
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map(|mut map| {
            let entry = map.entry(sec_rt.hmonitor).or_insert((None, None));
            should_trigger_non_fs_show_self_heal(
                ctx.now_ms,
                sec_fs,
                transitioning,
                sec_has_delayed_show,
                sec_hwnd,
                visible,
                &mut entry.0,
                &mut entry.1,
            )
        })
        .unwrap_or(false);
    if !should_heal {
        return;
    }
    sec_rt.fullscreen_active.store(false, Ordering::Release);
    sec_rt.fullscreen_peeking.store(false, Ordering::Release);
    if let Ok(mut fsm) = sec_rt.fs_machine.lock() {
        fsm.set_os_hidden(false);
    }
    let comp_ui = Arc::clone(sec_comp);
    sec_rt.app_handle.update(move |state, _| {
        state.set_fullscreen_hidden(false);
        if let Ok(mut c) = comp_ui.lock() {
            c.begin_fullscreen_show();
            c.finish_fullscreen_show();
        }
    });
    wake_secondary_menubar(sec_rt, sec_comp);
}

pub(super) fn tick_secondary_menubars_fullscreen(ctx: SecondaryMenubarsFsCtx<'_>) -> bool {
    let mut any_active_motion = false;
    let sec_menubars = ctx
        .secondary_menubar_host
        .try_lock()
        .map(|h| h.snapshot_instances())
        .unwrap_or_default();

    for (sec_rt, sec_comp) in &sec_menubars {
        let sec_mode = ctx
            .cached_monitor_modes
            .get(&sec_rt.hmonitor)
            .copied()
            .unwrap_or(MonitorWindowMode::NormalFloating);
        let sec_fs = sec_mode.is_fullscreen();

        if ctx.modes_refreshed {
            sync_secondary_menubar_backdrop(
                sec_rt,
                sec_comp,
                ctx.cached_primary_mode,
                sec_mode,
                ctx.runtime.effective_reduce_transparency(),
                ctx.runtime.menubar_frosted_bar(),
            );
        }

        let (fs_events, sec_has_delayed_show) = {
            let mut fsm = sec_rt.fs_machine.lock().unwrap_or_else(|e| e.into_inner());
            let evs = fsm.update_with_show_delay(ctx.now_ms, sec_fs, ctx.mb_fs_exit_delay_ms);
            (evs, fsm.has_delayed_show() || fsm.is_transitioning())
        };
        if sec_has_delayed_show {
            any_active_motion = true;
        }
        for ev in fs_events {
            handle_secondary_menubar_fs_event(sec_rt, sec_comp, ev);
        }

        let sec_target_fs = sec_rt
            .fs_machine
            .lock()
            .map(|m| m.target_fullscreen())
            .unwrap_or(false);
        if sec_fs || sec_target_fs {
            let transitioning = sec_rt
                .fs_machine
                .lock()
                .map(|m| m.is_transitioning())
                .unwrap_or(false);
            if sec_fs && !transitioning {
                if ctx.game_mode_lock.locks_monitor(sec_rt.hmonitor) {
                    dismiss_secondary_menubar_fs_peek_if_open(sec_rt, sec_comp);
                } else if tick_secondary_menubar_fs_peek(sec_rt, sec_comp, &ctx) {
                    any_active_motion = true;
                }
                if !sec_rt.fullscreen_peeking.load(Ordering::Acquire) {
                    let sec_hwnd = sec_rt.menubar_hwnd.load(Ordering::Acquire);
                    let prev = sec_rt.last_hide_self_heal_ms.load(Ordering::Acquire);
                    if is_hwnd_visible(sec_hwnd)
                        && (prev == 0 || ctx.now_ms.saturating_sub(prev) >= SELF_HEAL_COOLDOWN_MS)
                    {
                        sec_rt
                            .last_hide_self_heal_ms
                            .store(ctx.now_ms.max(1), Ordering::Release);
                        if let Ok(mut fsm) = sec_rt.fs_machine.lock() {
                            fsm.set_os_hidden(true);
                        }
                        let comp_ui = Arc::clone(sec_comp);
                        sec_rt.app_handle.update(move |state, _| {
                            state.set_fullscreen_hidden(true);
                            if let Ok(mut c) = comp_ui.lock() {
                                c.finish_fullscreen_hide();
                            }
                        });
                        wake_secondary_menubar(sec_rt, sec_comp);
                    }
                }
            }
            if let Ok(mut tracker) = SECONDARY_NON_FS_SHOW_HEAL
                .get_or_init(|| Mutex::new(BTreeMap::new()))
                .lock()
            {
                tracker.remove(&sec_rt.hmonitor);
            }
        } else {
            heal_secondary_non_fs_visibility(sec_rt, sec_comp, &ctx, sec_fs, sec_has_delayed_show);
        }
    }
    any_active_motion
}

fn sync_secondary_menubar_backdrop(
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
    primary_mode: MonitorWindowMode,
    sec_mode: MonitorWindowMode,
    reduce_transparency: bool,
    force_frosted_bar: bool,
) {
    let desired_mode = resolve_menubar_backdrop_mode_with_frosted(
        primary_mode,
        sec_mode,
        reduce_transparency,
        force_frosted_bar,
    );
    if desired_mode == sec_rt.current_backdrop_mode() {
        return;
    }
    sec_rt.set_backdrop_mode(desired_mode);
    sec_rt.app_handle.update_if(move |state, _| {
        if state.backdrop_mode != desired_mode {
            state.backdrop_mode = desired_mode;
            true
        } else {
            false
        }
    });
    if let Ok(c) = sec_comp.lock() {
        let _ = c.post_state_updated();
    }
    sec_rt.app_handle.wake();
}

fn handle_secondary_menubar_fs_event(
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
    ev: FullscreenTransitionEvent,
) {
    match ev {
        FullscreenTransitionEvent::BeginHide => {
            sec_rt.fullscreen_active.store(true, Ordering::Release);
            sec_rt.fullscreen_peeking.store(false, Ordering::Release);
            if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                pk.reset();
            }
            let comp_ui = Arc::clone(sec_comp);
            sec_rt.app_handle.update(move |state, _| {
                state.set_fullscreen_hidden(true);
                if let Ok(mut c) = comp_ui.lock() {
                    c.begin_fullscreen_hide();
                }
            });
            wake_secondary_menubar(sec_rt, sec_comp);
        }
        FullscreenTransitionEvent::FinishHide => {
            let comp_ui = Arc::clone(sec_comp);
            sec_rt.app_handle.update(move |_, _| {
                if let Ok(mut c) = comp_ui.lock() {
                    c.finish_fullscreen_hide();
                }
            });
            wake_secondary_menubar(sec_rt, sec_comp);
        }
        FullscreenTransitionEvent::BeginShow => {
            sec_rt.fullscreen_active.store(false, Ordering::Release);
            sec_rt.fullscreen_peeking.store(false, Ordering::Release);
            sec_rt.last_hide_self_heal_ms.store(0, Ordering::Release);
            if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                pk.reset();
            }
            let comp_ui = Arc::clone(sec_comp);
            sec_rt.app_handle.update(move |state, _| {
                if let Ok(mut c) = comp_ui.lock() {
                    c.begin_fullscreen_show();
                }
                state.set_fullscreen_hidden(false);
            });
            wake_secondary_menubar(sec_rt, sec_comp);
        }
        FullscreenTransitionEvent::FinishShow => {
            sec_rt.last_hide_self_heal_ms.store(0, Ordering::Release);
            let comp_ui = Arc::clone(sec_comp);
            sec_rt.app_handle.update(move |_, _| {
                if let Ok(mut c) = comp_ui.lock() {
                    c.finish_fullscreen_show();
                }
            });
            wake_secondary_menubar(sec_rt, sec_comp);
        }
    }
}

fn dismiss_secondary_menubar_fs_peek_if_open(
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
) {
    if let Ok(mut pk) = sec_rt.fs_peek.lock() {
        pk.reset();
    }
    if !sec_rt.fullscreen_peeking.swap(false, Ordering::AcqRel) {
        return;
    }
    if let Ok(mut fsm) = sec_rt.fs_machine.lock() {
        fsm.set_os_hidden(true);
    }
    sec_rt.last_hide_self_heal_ms.store(0, Ordering::Release);
    let comp_ui = Arc::clone(sec_comp);
    sec_rt.app_handle.update(move |state, _| {
        state.set_fullscreen_hidden(true);
        if let Ok(mut c) = comp_ui.lock() {
            c.finish_fullscreen_hide();
        }
    });
    wake_secondary_menubar(sec_rt, sec_comp);
}

fn tick_secondary_menubar_fs_peek(
    sec_rt: &Arc<SecondaryMenuBarRuntime>,
    sec_comp: &Arc<Mutex<MenuBarCompositorState>>,
    ctx: &SecondaryMenubarsFsCtx<'_>,
) -> bool {
    let sec_layout = sec_rt.current_layout();
    let sec_mon = sec_layout.monitor_bounds_px();
    let sec_scale = (sec_layout.scale as f32).max(0.5);
    let at_top_2dip = ctx.cursor_opt.is_some_and(|pt| {
        is_cursor_at_top_wake_edge(pt, sec_mon.left, sec_mon.right, sec_mon.top, sec_scale)
    });
    let prev_peek = sec_rt.fullscreen_peeking.load(Ordering::Acquire);
    let in_mb = prev_peek
        && ctx.cursor_opt.is_some_and(|(cx, cy)| {
            cx >= sec_mon.left
                && cx < sec_mon.right
                && cy >= sec_mon.top
                && cy <= sec_mon.top + sec_layout.menubar_height_px() + 4
        });
    let sec_popover_open = ctx.runtime.is_menubar_popover_open()
        && ctx.runtime.active_focus_monitor() == sec_rt.hmonitor;
    let peek_dec = sec_rt
        .fs_peek
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update(FullscreenOverlayPeekInput {
            now_ms: ctx.now_ms,
            is_fullscreen: true,
            cursor_at_top_2dip: at_top_2dip,
            cursor_in_menubar: in_mb,
            menubar_popover_open: sec_popover_open,
            cursor_at_bottom_4dip: false,
            cursor_in_dock: false,
            dock_popover_open: false,
            dock_autohide_delay_ms: ctx.wake_dwell_ms,
        });
    if peek_dec.show_menubar_overlay != prev_peek {
        let show = peek_dec.show_menubar_overlay;
        sec_rt.fullscreen_peeking.store(show, Ordering::Release);
        if let Ok(mut fsm) = sec_rt.fs_machine.lock() {
            fsm.set_os_hidden(!show);
        }
        if show {
            sec_rt.last_hide_self_heal_ms.store(0, Ordering::Release);
        }
        let comp_ui = Arc::clone(sec_comp);
        let sec_hwnd = sec_rt.menubar_hwnd.load(Ordering::Acquire);
        sec_rt.app_handle.update(move |state, _| {
            state.set_fullscreen_hidden(!show);
            if let Ok(mut c) = comp_ui.lock() {
                if show {
                    c.begin_fullscreen_show();
                    c.finish_fullscreen_show();
                } else {
                    c.finish_fullscreen_hide();
                }
            }
            if show && sec_hwnd != 0 {
                let _ = ensure_menubar_overlay_topmost_interactive(sec_hwnd);
            }
        });
        wake_secondary_menubar(sec_rt, sec_comp);
    }
    sec_rt.fullscreen_peeking.load(Ordering::Acquire) || at_top_2dip
}

#[cfg(test)]
mod tests {
    use super::should_trigger_non_fs_show_self_heal;

    #[test]
    fn non_fs_steady_state_show_self_heal_triggers_after_250ms_and_resets_when_visible() {
        let mut since = None;
        let mut last = None;

        // While fullscreen or transitioning, never triggers and clears tracking.
        assert!(!should_trigger_non_fs_show_self_heal(
            100, true, false, false, 0x1234, false, &mut since, &mut last
        ));
        assert!(!should_trigger_non_fs_show_self_heal(
            200, false, true, false, 0x1234, false, &mut since, &mut last
        ));
        assert_eq!(since, None);

        // Non-fullscreen steady state with invisible HWND: starts timer at t=1000.
        assert!(!should_trigger_non_fs_show_self_heal(
            1000, false, false, false, 0x1234, false, &mut since, &mut last
        ));
        assert_eq!(since, Some(1000));
        assert!(!should_trigger_non_fs_show_self_heal(
            1249, false, false, false, 0x1234, false, &mut since, &mut last
        ));
        // Triggers at >= 250ms sustained invisibility.
        assert!(should_trigger_non_fs_show_self_heal(
            1250, false, false, false, 0x1234, false, &mut since, &mut last
        ));
        // Cooldown suppresses duplicate heals within 250ms.
        assert!(!should_trigger_non_fs_show_self_heal(
            1400, false, false, false, 0x1234, false, &mut since, &mut last
        ));
        // Retries if still stuck invisible after another 250ms.
        assert!(should_trigger_non_fs_show_self_heal(
            1500, false, false, false, 0x1234, false, &mut since, &mut last
        ));
        // Becoming visible resets both timers.
        assert!(!should_trigger_non_fs_show_self_heal(
            1600, false, false, false, 0x1234, true, &mut since, &mut last
        ));
        assert_eq!(since, None);
        assert_eq!(last, None);
    }
}
