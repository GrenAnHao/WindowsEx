use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_win32::{
    ComGuard, GenieSnapshotCache, MinAnimateSuppressor, capture_window_bgra,
    global_genie_registry, is_live_window, restore_or_reopen_hwnd,
};

use super::client::{GenieActorClient, GenieActorCmd, PreCaptureGate, pre_capture_gate};
use super::routing::{minimize_hwnd_group, run_unhide_handoff};
use super::session_controller::GenieSessionCommand;
use super::session_runner::{
    GenieActorLoopState, GenieOverlayLifecycle, UnhideFocusParams, compute_next_actor_deadline,
    handle_unhide_and_focus, run_genie_session,
};
use super::store_gated_pre_capture;

const SELF_MINIMIZE_SUPPRESS_WINDOW: Duration = Duration::from_millis(1200);
const PRE_CAPTURE_PRUNE_LIMIT: usize = 128;
const PERIODIC_DEAD_HWND_PRUNE_INTERVAL: Duration = Duration::from_secs(15);
/// Idle FSM entries linger this long (snapshot lockout bookkeeping) before the periodic prune.
const GENIE_FSM_IDLE_GRACE: Duration = Duration::from_secs(2);

enum ActorRecvStep {
    Command(GenieActorCmd),
    TickTimeout,
    Disconnected,
}

fn recv_next_actor_cmd(
    rx: &mpsc::Receiver<GenieActorCmd>,
    state: &GenieActorLoopState,
) -> ActorRecvStep {
    let now_before_wait = Instant::now();
    let next_due = compute_next_actor_deadline(
        &state.delayed_pre_captures,
        state
            .overlay
            .as_ref()
            .and_then(|_| state.overlay_lifecycle.idle_deadline()),
    );
    match next_due {
        Some(deadline) => {
            let wait = deadline.saturating_duration_since(now_before_wait);
            match rx.recv_timeout(wait) {
                Ok(cmd) => ActorRecvStep::Command(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => ActorRecvStep::TickTimeout,
                Err(mpsc::RecvTimeoutError::Disconnected) => ActorRecvStep::Disconnected,
            }
        }
        None => match rx.recv() {
            Ok(cmd) => ActorRecvStep::Command(cmd),
            Err(_) => ActorRecvStep::Disconnected,
        },
    }
}

fn prune_dead_entries(state: &mut GenieActorLoopState, now_tick: Instant, include_fsm: bool) {
    state.last_dead_prune = now_tick;
    {
        let mut guard = state.cache.lock().unwrap_or_else(|e| e.into_inner());
        if state.disk_cache_dirty {
            let _ = guard.prune_dead_windows();
            if guard.is_empty() {
                state.disk_cache_dirty = false;
            }
        } else {
            let _ = guard.prune_dead_ram_only();
        }
    }
    state
        .delayed_pre_captures
        .retain(|&h, _| is_live_window(h));
    state
        .pre_capture_at
        .retain(|_, ts| now_tick.saturating_duration_since(*ts) < Duration::from_secs(60));
    if include_fsm {
        global_genie_registry().prune(now_tick, GENIE_FSM_IDLE_GRACE);
    }
}

fn run_actor_tick_housekeeping(
    state: &mut GenieActorLoopState,
    now_tick: Instant,
    anim_disabled: bool,
) {
    if state.overlay.is_some()
        && (anim_disabled || state.overlay_lifecycle.take_expired(now_tick))
    {
        state.overlay = None;
    }
    state
        .recent_explicit_min
        .retain(|_, ts| now_tick.saturating_duration_since(*ts) < SELF_MINIMIZE_SUPPRESS_WINDOW);

    if anim_disabled {
        state.delayed_pre_captures.clear();
    } else if !state.delayed_pre_captures.is_empty() {
        let due_hwnds: Vec<isize> = state
            .delayed_pre_captures
            .iter()
            .filter(|(_, due)| now_tick >= **due)
            .map(|(&h, _)| h)
            .collect();
        let registry = global_genie_registry();
        for due_hwnd in due_hwnds {
            state.delayed_pre_captures.remove(&due_hwnd);
            state.pre_capture_at.insert(due_hwnd, now_tick);
            if let Some(snap) = capture_window_bgra(due_hwnd) {
                store_gated_pre_capture(&state.cache, registry, due_hwnd, snap);
            }
        }
    }

    if now_tick.saturating_duration_since(state.last_dead_prune)
        >= PERIODIC_DEAD_HWND_PRUNE_INTERVAL
    {
        prune_dead_entries(state, now_tick, true);
    }
}

fn handle_pre_capture_cmd(
    state: &mut GenieActorLoopState,
    hwnd: isize,
    force: bool,
    now_tick: Instant,
    anim_disabled: bool,
) {
    if hwnd == 0 || anim_disabled || global_genie_registry().is_active(hwnd) {
        return;
    }
    let last_at = state
        .pre_capture_at
        .get_key_value(&hwnd)
        .map(|(_, at)| *at);
    match pre_capture_gate(force, last_at, now_tick) {
        PreCaptureGate::CaptureNow => {}
        PreCaptureGate::Skip => return,
        PreCaptureGate::DeferUntil(due) => {
            state.delayed_pre_captures.entry(hwnd).or_insert(due);
            return;
        }
    }
    if state.pre_capture_at.len() >= PRE_CAPTURE_PRUNE_LIMIT {
        state
            .pre_capture_at
            .retain(|_, ts| now_tick.saturating_duration_since(*ts) < Duration::from_secs(60));
    }
    state.pre_capture_at.insert(hwnd, now_tick);
    if let Some(snap) = capture_window_bgra(hwnd) {
        store_gated_pre_capture(&state.cache, global_genie_registry(), hwnd, snap);
    }
}

fn dispatch_actor_cmd(
    cmd: GenieActorCmd,
    state: &mut GenieActorLoopState,
    now_tick: Instant,
    anim_disabled: bool,
) -> bool {
    match cmd {
        GenieActorCmd::PreCapture { hwnd, force } => {
            handle_pre_capture_cmd(state, hwnd, force, now_tick, anim_disabled);
        }
        GenieActorCmd::CachePreCapture { hwnd, snapshot } => {
            if hwnd != 0 && !anim_disabled {
                state.pre_capture_at.insert(hwnd, now_tick);
                store_gated_pre_capture(&state.cache, global_genie_registry(), hwnd, snapshot);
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
                return true;
            }
            run_genie_session(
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
                state,
            );
        }
        GenieActorCmd::Restore {
            hwnd,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
            reduce_motion,
        } => {
            if anim_disabled || reduce_motion {
                {
                    let _min_anim = MinAnimateSuppressor::acquire();
                    let _ = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref());
                }
                state
                    .cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(hwnd);
                return true;
            }
            run_genie_session(
                GenieSessionCommand::Restore {
                    hwnd,
                    relaunch_path,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                },
                now_tick,
                state,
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
        } => {
            if anim_disabled || reduce_motion {
                {
                    let _min_anim = MinAnimateSuppressor::acquire();
                    run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
                }
                {
                    let mut guard = state.cache.lock().unwrap_or_else(|e| e.into_inner());
                    guard.remove(focus_hwnd);
                    for &h in &unhide_hwnds {
                        guard.remove(h);
                    }
                }
                return true;
            }
            handle_unhide_and_focus(
                UnhideFocusParams {
                    focus_hwnd,
                    unhide_hwnds,
                    z_order_back_to_front,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    reduce_motion: false,
                },
                now_tick,
                state,
            );
        }
        GenieActorCmd::PruneDeadWindows => prune_dead_entries(state, now_tick, false),
        GenieActorCmd::Shutdown => return false,
    }
    true
}

// ---------------------------------------------------------------------------
// Actor Thread Lifecycle Guard
// ---------------------------------------------------------------------------

/// RAII thread ownership guard for the background Genie GPU animator actor.
pub struct GenieActorGuard {
    tx: SyncSender<GenieActorCmd>,
    thread: Option<JoinHandle<()>>,
}

impl GenieActorGuard {
    /// Spawns `"rune-genie-actor"` (MTA for WIC PNG disk spill, WGC live capture, and lazy D3D11
    /// overlay) with animations enabled by default and returns `(guard, client)`.
    #[allow(dead_code)]
    pub fn start() -> Result<(Self, GenieActorClient), std::io::Error> {
        Self::start_with_animations_disabled(Arc::new(AtomicBool::new(false)))
    }

    /// Spawns `"rune-genie-actor"` bound to a shared lock-free `animations_disabled` flag so
    /// disabling animations dynamically bypasses all overlays, captures, and `WS_EX_LAYERED`
    /// cloaks instantaneously without polling.
    pub fn start_with_animations_disabled(
        animations_disabled: Arc<AtomicBool>,
    ) -> Result<(Self, GenieActorClient), std::io::Error> {
        let (tx, rx) = mpsc::sync_channel::<GenieActorCmd>(32);
        let shared_cache = Arc::new(Mutex::new(GenieSnapshotCache::default()));
        let client = GenieActorClient {
            tx: tx.clone(),
            preview_cache: Arc::clone(&shared_cache),
            animations_disabled: Arc::clone(&animations_disabled),
        };
        let thread = std::thread::Builder::new()
            .name("rune-genie-actor".into())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                let mut state = GenieActorLoopState {
                    cache: shared_cache,
                    pre_capture_at: HashMap::new(),
                    delayed_pre_captures: HashMap::new(),
                    recent_explicit_min: HashMap::new(),
                    last_dead_prune: Instant::now(),
                    disk_cache_dirty: false,
                    overlay_lifecycle: GenieOverlayLifecycle::default(),
                    overlay: None,
                };

                loop {
                    let next_cmd = match recv_next_actor_cmd(&rx, &state) {
                        ActorRecvStep::Command(cmd) => Some(cmd),
                        ActorRecvStep::TickTimeout => None,
                        ActorRecvStep::Disconnected => break,
                    };

                    let now_tick = Instant::now();
                    let anim_disabled = animations_disabled.load(Ordering::Acquire);
                    run_actor_tick_housekeeping(&mut state, now_tick, anim_disabled);

                    let Some(cmd) = next_cmd else {
                        continue;
                    };

                    if !dispatch_actor_cmd(cmd, &mut state, now_tick, anim_disabled) {
                        break;
                    }
                }
                drop(state.overlay.take());
            })?;

        Ok((
            Self {
                tx,
                thread: Some(thread),
            },
            client,
        ))
    }
}

impl Drop for GenieActorGuard {
    fn drop(&mut self) {
        let _ = self.tx.try_send(GenieActorCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
