//! Multi-session concurrent frame-driven Genie actor loop.
//!
//! - When `active_sessions.is_empty()`: blocks on `rx.recv()` / `recv_timeout(next_deadline)` for
//!   0% idle CPU / 0 Hz wakeups and drops `GpuGenieCompositor` after 10 s idle.
//! - When `!active_sessions.is_empty()`: non-blockingly drains `rx.try_recv()` every frame, opens
//!   new concurrent slots immediately, reverses existing slots in place, defers `PreCapture` while
//!   animating, enforces the zero-flicker Frame-0 flush gate per slot without stalling siblings,
//!   and performs a SINGLE shared `pace_frame` per tick across all active windows.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_compositor::{GenieSessionFrame, GenieSessionStep, GpuGenieCompositor};
use shell_win32::{
    ComGuard, GenieSnapshotCache, MinAnimateSuppressor, capture_window_bgra, global_genie_registry,
    is_live_window,
};

use super::client::{GenieActorCmd, PreCaptureGate, pre_capture_gate, store_gated_pre_capture};
use super::routing::{
    DELAYED_PRE_CAPTURE_DELAY, GENIE_FSM_IDLE_GRACE, GenieOverlayLifecycle, GenieSessionCommand,
    PERIODIC_DEAD_HWND_PRUNE_INTERVAL, PRE_CAPTURE_PRUNE_LIMIT, SELF_MINIMIZE_SUPPRESS_WINDOW,
    compute_next_actor_deadline, minimize_hwnd_group, restore_sync_with_focus_gate,
    run_unhide_handoff_gated,
};
use super::session::ActiveGenieSession;

pub(super) struct ActorRuntimeState {
    pub(super) cache: Arc<Mutex<GenieSnapshotCache>>,
    pub(super) animations_disabled: Arc<AtomicBool>,
    pub(super) animation_style: Arc<AtomicU8>,
    pub(super) queued_pre_captures: Arc<AtomicUsize>,
    pub(super) pre_capture_at: HashMap<isize, Instant>,
    pub(super) delayed_pre_captures: HashMap<isize, Instant>,
    pub(super) recent_explicit_min: HashMap<isize, Instant>,
    pub(super) last_dead_prune: Instant,
    pub(super) disk_cache_dirty: bool,
    pub(super) overlay_lifecycle: GenieOverlayLifecycle,
    pub(super) compositor: Option<GpuGenieCompositor>,
    pub(super) active_sessions: HashMap<isize, ActiveGenieSession>,
    pub(super) last_frame_dwm_flushed: bool,
}

impl ActorRuntimeState {
    pub(super) fn new(
        cache: Arc<Mutex<GenieSnapshotCache>>,
        animations_disabled: Arc<AtomicBool>,
        animation_style: Arc<AtomicU8>,
        queued_pre_captures: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            cache,
            animations_disabled,
            animation_style,
            queued_pre_captures,
            pre_capture_at: HashMap::new(),
            delayed_pre_captures: HashMap::new(),
            recent_explicit_min: HashMap::new(),
            last_dead_prune: Instant::now(),
            disk_cache_dirty: false,
            overlay_lifecycle: GenieOverlayLifecycle::default(),
            compositor: None,
            active_sessions: HashMap::new(),
            last_frame_dwm_flushed: false,
        }
    }

    fn prune_dead_windows(&mut self, now_tick: Instant, ram_only: bool) {
        self.last_dead_prune = now_tick;
        {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if !ram_only && self.disk_cache_dirty {
                let _ = guard.prune_dead_windows();
                if guard.is_empty() {
                    self.disk_cache_dirty = false;
                }
            } else {
                let _ = guard.prune_dead_ram_only();
            }
        }
        self.delayed_pre_captures.retain(|&h, _| is_live_window(h));
        self.pre_capture_at.retain(|_, ts| {
            now_tick.saturating_duration_since(*ts) < Duration::from_secs(60)
        });
        global_genie_registry().prune(now_tick, GENIE_FSM_IDLE_GRACE);
    }

    fn prune_recent_explicit_min(&mut self, now_tick: Instant) {
        self.recent_explicit_min.retain(|_, ts| {
            now_tick.saturating_duration_since(*ts) < SELF_MINIMIZE_SUPPRESS_WINDOW
        });
    }

    fn run_idle_housekeeping(&mut self, now_tick: Instant, anim_disabled: bool) {
        if self.compositor.is_some()
            && (anim_disabled || self.overlay_lifecycle.take_expired(now_tick))
        {
            self.compositor = None;
        }
        self.prune_recent_explicit_min(now_tick);

        if anim_disabled {
            self.delayed_pre_captures.clear();
        } else if !self.delayed_pre_captures.is_empty() {
            let due_hwnds: Vec<isize> = self
                .delayed_pre_captures
                .iter()
                .filter(|(_, due)| now_tick >= **due)
                .map(|(&h, _)| h)
                .collect();
            let registry = global_genie_registry();
            for due_hwnd in due_hwnds {
                self.delayed_pre_captures.remove(&due_hwnd);
                self.pre_capture_at.insert(due_hwnd, now_tick);
                if let Some(snap) = capture_window_bgra(due_hwnd) {
                    store_gated_pre_capture(&self.cache, registry, due_hwnd, snap);
                }
            }
        }

        if now_tick.saturating_duration_since(self.last_dead_prune)
            >= PERIODIC_DEAD_HWND_PRUNE_INTERVAL
        {
            self.prune_dead_windows(now_tick, false);
        }
    }

    fn handle_pre_capture_cmd(
        &mut self,
        hwnd: isize,
        force: bool,
        now_tick: Instant,
        anim_disabled: bool,
    ) {
        self.queued_pre_captures.fetch_sub(1, Ordering::AcqRel);
        if hwnd == 0 || anim_disabled || global_genie_registry().is_active(hwnd) {
            return;
        }
        // While any Genie slot is animating, defer PrintWindow pre-captures so we NEVER
        // stall the active multi-window frame loop.
        if !self.active_sessions.is_empty() {
            self.delayed_pre_captures
                .entry(hwnd)
                .or_insert(now_tick + DELAYED_PRE_CAPTURE_DELAY);
            return;
        }
        let last_at = self.pre_capture_at.get_key_value(&hwnd).map(|(_, at)| *at);
        match pre_capture_gate(force, last_at, now_tick) {
            PreCaptureGate::CaptureNow => {}
            PreCaptureGate::Skip => return,
            PreCaptureGate::DeferUntil(due) => {
                self.delayed_pre_captures.entry(hwnd).or_insert(due);
                return;
            }
        }
        if self.pre_capture_at.len() >= PRE_CAPTURE_PRUNE_LIMIT {
            self.pre_capture_at.retain(|_, ts| {
                now_tick.saturating_duration_since(*ts) < Duration::from_secs(60)
            });
        }
        self.pre_capture_at.insert(hwnd, now_tick);
        if let Some(snap) = capture_window_bgra(hwnd) {
            store_gated_pre_capture(&self.cache, global_genie_registry(), hwnd, snap);
        }
    }

    fn dispatch_cmd(&mut self, cmd: GenieActorCmd, now_tick: Instant, anim_disabled: bool) -> bool {
        match cmd {
            GenieActorCmd::PreCapture { hwnd, force } => {
                self.handle_pre_capture_cmd(hwnd, force, now_tick, anim_disabled);
            }
            GenieActorCmd::CachePreCapture { hwnd, snapshot } => {
                if hwnd != 0 && !anim_disabled {
                    self.pre_capture_at.insert(hwnd, now_tick);
                    store_gated_pre_capture(&self.cache, global_genie_registry(), hwnd, snapshot);
                }
            }
            GenieActorCmd::Minimize {
                primary_hwnd,
                all_hwnds,
                snapshot,
                icon_rect,
                dock_hwnd,
                duration_ms,
                reduce_motion,
                is_explicit,
            } => {
                if anim_disabled || reduce_motion {
                    if is_explicit {
                        let _min_anim = MinAnimateSuppressor::acquire();
                        minimize_hwnd_group(primary_hwnd, &all_hwnds);
                    }
                    if primary_hwnd != 0 {
                        global_genie_registry().settle(primary_hwnd, now_tick);
                    }
                    return true;
                }
                self.open_reversible_session(
                    GenieSessionCommand::Minimize {
                        primary_hwnd,
                        all_hwnds,
                        snapshot,
                        icon_rect,
                        dock_hwnd,
                        duration_ms,
                        is_explicit,
                    },
                    now_tick,
                );
            }
            GenieActorCmd::Restore {
                hwnd,
                relaunch_path,
                icon_rect,
                dock_hwnd,
                duration_ms,
                reduce_motion,
                focus_gen,
            } => {
                if anim_disabled || reduce_motion {
                    {
                        let _min_anim = MinAnimateSuppressor::acquire();
                        restore_sync_with_focus_gate(hwnd, relaunch_path.as_deref(), focus_gen);
                    }
                    self.cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(hwnd);
                    return true;
                }
                self.open_reversible_session(
                    GenieSessionCommand::Restore {
                        hwnd,
                        relaunch_path,
                        icon_rect,
                        dock_hwnd,
                        duration_ms,
                        focus_gen,
                    },
                    now_tick,
                );
            }
            GenieActorCmd::UnhideAndFocus {
                focus_hwnd,
                unhide_hwnds,
                z_order_back_to_front,
                icon_rect,
                dock_hwnd,
                duration_ms,
                reduce_motion,
                focus_gen,
            } => {
                if anim_disabled || reduce_motion {
                    {
                        let _min_anim = MinAnimateSuppressor::acquire();
                        run_unhide_handoff_gated(
                            focus_hwnd,
                            &unhide_hwnds,
                            &z_order_back_to_front,
                            focus_gen,
                        );
                    }
                    {
                        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
                        guard.remove(focus_hwnd);
                        for &h in &unhide_hwnds {
                            guard.remove(h);
                        }
                    }
                    return true;
                }
                self.open_unhide_session(
                    focus_hwnd,
                    unhide_hwnds,
                    z_order_back_to_front,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    focus_gen,
                    now_tick,
                );
            }
            GenieActorCmd::PruneDeadWindows => {
                self.prune_dead_windows(now_tick, !self.active_sessions.is_empty());
            }
            GenieActorCmd::Shutdown => return false,
        }
        true
    }

    fn abort_all_active_sessions(&mut self) {
        let hwnds: Vec<isize> = self.active_sessions.keys().copied().collect();
        for hwnd in hwnds {
            if let Some(mut session) = self.active_sessions.remove(&hwnd) {
                if let Some(comp) = self.compositor.as_mut() {
                    comp.close_slot(hwnd);
                }
                session.emergency_cleanup();
            }
        }
        self.last_frame_dwm_flushed = false;
    }

    fn step_active_sessions(&mut self, frame_now: Instant) {
        if let Some(comp) = self.compositor.as_mut() {
            comp.pump_all_messages();
        } else {
            self.abort_all_active_sessions();
            return;
        }

        let mut finished_hwnds: Vec<isize> = Vec::new();
        let mut failed_hwnds: Vec<isize> = Vec::new();
        let mut any_needs_dwm_flush = false;

        if let Some(comp) = self.compositor.as_mut() {
            let dev = comp.d3d11_device().clone();
            let ctx = comp.d3d11_context().clone();

            for (&hwnd, session) in self.active_sessions.iter_mut() {
                if session.frame0_gate.take_ready_after_frame0() {
                    session.run_after_frame0(&dev);
                }
                if session.frame0_gate.needs_dwm_flush() {
                    any_needs_dwm_flush = true;
                    continue;
                }

                if let Some(live) = session.poll_live_frame(&dev, &ctx) {
                    let _ = comp.update_slot_live_texture(hwnd, live);
                }

                let frame_info = GenieSessionFrame {
                    now: frame_now,
                    dwm_flushed: self.last_frame_dwm_flushed,
                };
                match session.tick(&dev, &ctx, frame_info) {
                    GenieSessionStep::Render { u, opacity } => {
                        if session.in_hold {
                            session.in_hold = false;
                            comp.set_slot_live_underlay(hwnd, false);
                        }
                        let icon = Some(session.current_icon_rect());
                        if let Err(err) = comp.draw_slot_frame_deferred(
                            hwnd,
                            u,
                            opacity,
                            false,
                            icon,
                            Some(session.dock_hwnd),
                        ) {
                            eprintln!(
                                "[shell-app] Genie draw_slot_frame failed for 0x{hwnd:X}: {err}"
                            );
                            failed_hwnds.push(hwnd);
                        }
                    }
                    GenieSessionStep::Hold { opacity } => {
                        if !session.in_hold {
                            session.in_hold = true;
                            comp.set_slot_live_underlay(hwnd, true);
                        }
                        any_needs_dwm_flush = true;
                        let icon = Some(session.current_icon_rect());
                        if let Err(err) = comp.draw_slot_frame_deferred(
                            hwnd,
                            0.0,
                            opacity,
                            true,
                            icon,
                            Some(0),
                        ) {
                            eprintln!(
                                "[shell-app] Genie hold draw_slot_frame failed for 0x{hwnd:X}: {err}"
                            );
                            failed_hwnds.push(hwnd);
                        }
                    }
                    GenieSessionStep::Finish => {
                        finished_hwnds.push(hwnd);
                    }
                }
            }

            comp.commit();
        }

        for hwnd in failed_hwnds {
            if let Some(mut session) = self.active_sessions.remove(&hwnd) {
                if let Some(comp) = self.compositor.as_mut() {
                    comp.close_slot(hwnd);
                }
                session.emergency_cleanup();
            }
        }
        for hwnd in finished_hwnds {
            if let Some(session) = self.active_sessions.remove(&hwnd) {
                if let Some(comp) = self.compositor.as_mut() {
                    comp.close_slot(hwnd);
                }
                session.finalize_bookkeeping(
                    &self.cache,
                    &mut self.delayed_pre_captures,
                    &mut self.disk_cache_dirty,
                );
            }
        }

        self.overlay_lifecycle.note_used(Instant::now());

        if !self.active_sessions.is_empty() {
            self.last_frame_dwm_flushed = if let Some(comp) = self.compositor.as_mut() {
                comp.pace_frame(any_needs_dwm_flush)
            } else {
                false
            };
            for session in self.active_sessions.values_mut() {
                session.frame0_gate.on_shared_frame_paced();
            }
        } else {
            self.last_frame_dwm_flushed = false;
        }
    }

    pub(super) fn run(mut self, rx: Receiver<GenieActorCmd>) {
        let _com = ComGuard::init_mta();

        'actor: loop {
            if self.active_sessions.is_empty() {
                let now_before_wait = Instant::now();
                let next_due = compute_next_actor_deadline(
                    &self.delayed_pre_captures,
                    self.compositor
                        .as_ref()
                        .and_then(|_| self.overlay_lifecycle.idle_deadline()),
                );
                let next_cmd = match next_due {
                    Some(deadline) => {
                        let wait = deadline.saturating_duration_since(now_before_wait);
                        match rx.recv_timeout(wait) {
                            Ok(cmd) => Some(cmd),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break 'actor,
                        }
                    }
                    None => match rx.recv() {
                        Ok(cmd) => Some(cmd),
                        Err(_) => break 'actor,
                    },
                };

                let now_tick = Instant::now();
                let anim_disabled = self.animations_disabled.load(Ordering::Acquire);
                let is_interactive_anim = !anim_disabled
                    && matches!(
                        next_cmd,
                        Some(
                            GenieActorCmd::Minimize { .. }
                                | GenieActorCmd::Restore { .. }
                                | GenieActorCmd::UnhideAndFocus { .. }
                        )
                    );
                self.prune_recent_explicit_min(now_tick);
                if !is_interactive_anim {
                    self.run_idle_housekeeping(now_tick, anim_disabled);
                }

                if let Some(cmd) = next_cmd
                    && !self.dispatch_cmd(cmd, now_tick, anim_disabled)
                {
                    break 'actor;
                }
                if self.active_sessions.is_empty() {
                    if is_interactive_anim {
                        self.run_idle_housekeeping(now_tick, anim_disabled);
                    }
                    continue 'actor;
                }
            }

            let frame_now = Instant::now();
            let anim_disabled = self.animations_disabled.load(Ordering::Acquire);
            if anim_disabled {
                self.abort_all_active_sessions();
                self.delayed_pre_captures.clear();
                self.compositor = None;
                continue 'actor;
            }

            // Drain all newly arrived commands non-blockingly at the start of every active frame
            // so a second window opens its concurrent slot on the very same tick.
            self.prune_recent_explicit_min(frame_now);
            loop {
                match rx.try_recv() {
                    Ok(cmd) => {
                        if !self.dispatch_cmd(cmd, frame_now, anim_disabled) {
                            break 'actor;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break 'actor,
                }
            }

            if self.active_sessions.is_empty() {
                continue 'actor;
            }

            self.step_active_sessions(frame_now);
        }

        self.abort_all_active_sessions();
        drop(self.compositor);
    }
}
