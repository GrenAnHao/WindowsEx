use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_compositor::{
    GenieAnimationCallbacks, GenieHandoffStrategy, GenieLook, GenieRect, GpuGenieOverlay,
    HandoffHoldConfig,
};
use shell_win32::{
    GeniePhase, GenieRegistry, GenieSnapshotCache, GenieTarget, MinAnimateSuppressor,
    WindowBgraSnapshot, global_genie_registry, is_window_minimized, query_window_normal_rect_px,
    try_cloak_via_layered_alpha, window_snapshot_body_is_dead,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};

use crate::os_services::live_window_capture::LiveWindowCapture;

use super::capture_slot::{LiveCaptureSlot, ensure_path_b_wgc_probe};
use super::client::reanchor_to_placement;
use super::routing::{focus_uncloaked_window, minimize_hwnd_group, run_unhide_handoff};
use super::session_controller::{
    GenieSessionCommand, GenieSessionControllerImpl, GenieSessionInit, arm_delayed_pre_capture,
    resolve_collapse_snapshot, run_genie_session_bypass, snapshot_rect_for_session,
};

/// Idle timeout after the last Genie animation before releasing the dedicated D3D11
/// `GpuGenieOverlay` device (reclaims ~915 NT handles, 32 driver worker threads on 32-core AMD
/// GPUs, and ~35–55 MB private RAM while idle with zero background wakeups once dropped).
pub(super) const GENIE_OVERLAY_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Backoff after a failed `GpuGenieOverlay::new()` attempt so repeated animations never tight-loop
/// device creation while still allowing recovery after transient GPU/driver resets.
pub(super) const GENIE_OVERLAY_RETRY_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub(super) struct GenieOverlayLifecycle {
    idle_deadline: Option<Instant>,
    retry_after: Option<Instant>,
}

impl GenieOverlayLifecycle {
    #[inline]
    pub(super) fn can_attempt_create(&self, now: Instant) -> bool {
        self.retry_after.is_none_or(|until| now >= until)
    }

    #[inline]
    pub(super) fn note_create_failed(&mut self, now: Instant) {
        self.retry_after = Some(now + GENIE_OVERLAY_RETRY_BACKOFF);
        self.idle_deadline = None;
    }

    #[inline]
    pub(super) fn note_used(&mut self, now: Instant) {
        self.retry_after = None;
        self.idle_deadline = Some(now + GENIE_OVERLAY_IDLE_TIMEOUT);
    }

    #[inline]
    pub(super) fn take_expired(&mut self, now: Instant) -> bool {
        if self.idle_deadline.is_some_and(|deadline| now >= deadline) {
            self.idle_deadline = None;
            true
        } else {
            false
        }
    }

    #[inline]
    pub(super) fn idle_deadline(&self) -> Option<Instant> {
        self.idle_deadline
    }
}

#[inline]
pub(super) fn compute_next_actor_deadline(
    delayed_pre_captures: &HashMap<isize, Instant>,
    overlay_idle_deadline: Option<Instant>,
) -> Option<Instant> {
    delayed_pre_captures
        .values()
        .copied()
        .chain(overlay_idle_deadline)
        .min()
}

pub(super) fn ensure_genie_overlay<'a>(
    lifecycle: &mut GenieOverlayLifecycle,
    overlay: &'a mut Option<GpuGenieOverlay>,
    now: Instant,
) -> Option<&'a mut GpuGenieOverlay> {
    if overlay.is_none() {
        if !lifecycle.can_attempt_create(now) {
            return None;
        }
        match GpuGenieOverlay::new() {
            Ok(g) => {
                *overlay = Some(g);
                lifecycle.note_used(now);
            }
            Err(err) => {
                lifecycle.note_create_failed(now);
                eprintln!("[shell-app] GpuGenieOverlay::new failed: {err}");
                return None;
            }
        }
    } else {
        lifecycle.note_used(now);
    }
    overlay.as_mut()
}

pub(super) struct GenieActorLoopState {
    pub(super) cache: Arc<Mutex<GenieSnapshotCache>>,
    pub(super) pre_capture_at: HashMap<isize, Instant>,
    pub(super) delayed_pre_captures: HashMap<isize, Instant>,
    pub(super) recent_explicit_min: HashMap<isize, Instant>,
    pub(super) last_dead_prune: Instant,
    pub(super) disk_cache_dirty: bool,
    pub(super) overlay_lifecycle: GenieOverlayLifecycle,
    pub(super) overlay: Option<GpuGenieOverlay>,
}

struct ParsedSessionParams {
    hwnd: isize,
    all_hwnds: Vec<isize>,
    caller_snapshot: Option<WindowBgraSnapshot>,
    relaunch_path: Option<PathBuf>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
    is_explicit: bool,
    cmd_target: GenieTarget,
}

impl ParsedSessionParams {
    fn from_command(cmd: GenieSessionCommand) -> Self {
        match cmd {
            GenieSessionCommand::Minimize {
                primary_hwnd,
                all_hwnds,
                snapshot,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit,
            } => Self {
                hwnd: primary_hwnd,
                all_hwnds,
                caller_snapshot: snapshot,
                relaunch_path: None,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit,
                cmd_target: GenieTarget::Minimized,
            },
            GenieSessionCommand::Restore {
                hwnd,
                relaunch_path,
                icon_rect,
                dock_hwnd,
                duration_ms,
            } => Self {
                hwnd,
                all_hwnds: Vec::new(),
                caller_snapshot: None,
                relaunch_path,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit: true,
                cmd_target: GenieTarget::Restored,
            },
        }
    }
}

fn resolve_session_snapshot(
    hwnd: isize,
    expanding: bool,
    allow_live_wgc: bool,
    caller_snapshot: Option<WindowBgraSnapshot>,
    registry: &GenieRegistry,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    dev: &ID3D11Device,
) -> Option<WindowBgraSnapshot> {
    if expanding {
        let cached = cache.lock().unwrap_or_else(|e| e.into_inner()).lookup(hwnd);
        return match cached {
            Some(snap)
                if window_snapshot_body_is_dead(snap.width, snap.height, snap.w_px, &snap.bgra) =>
            {
                eprintln!(
                    "[shell-app] Genie cached snapshot for 0x{hwnd:X} is a dead frame; purging"
                );
                cache.lock().unwrap_or_else(|e| e.into_inner()).remove(hwnd);
                None
            }
            other => other,
        };
    }
    resolve_collapse_snapshot(hwnd, allow_live_wgc, caller_snapshot, registry, cache, dev)
}

fn commit_post_session_cache(
    state: &mut GenieActorLoopState,
    registry: &GenieRegistry,
    hwnd: isize,
    final_target: Option<GenieTarget>,
    snapshot: WindowBgraSnapshot,
) {
    if registry.is_active(hwnd) {
        return;
    }
    match final_target {
        Some(GenieTarget::Minimized) => {
            let mut guard = state.cache.lock().unwrap_or_else(|e| e.into_inner());
            if guard.promote_to_minimized(hwnd).is_none() {
                guard.insert(hwnd, snapshot);
            }
            state.disk_cache_dirty = true;
        }
        Some(GenieTarget::Restored) => {
            state
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(hwnd);
            arm_delayed_pre_capture(&mut state.delayed_pre_captures, hwnd);
        }
        None => {}
    }
}

/// Runs one reversible Genie session for `cmd`: the single authoritative FSM drives the sheet
/// over `u in [0.0, 1.0]`, re-uses the bound texture across any number of mid-flight reversals,
/// and emits Win32 `SC_MINIMIZE` / `SC_RESTORE` only at generation-tagged commit points.
pub(super) fn run_genie_session(
    cmd: GenieSessionCommand,
    now_tick: Instant,
    state: &mut GenieActorLoopState,
) {
    let params = ParsedSessionParams::from_command(cmd);
    let hwnd = params.hwnd;
    if hwnd == 0 {
        if params.cmd_target == GenieTarget::Minimized && params.is_explicit {
            let _min_anim = MinAnimateSuppressor::acquire();
            minimize_hwnd_group(hwnd, &params.all_hwnds);
        }
        return;
    }
    state.pre_capture_at.remove(&hwnd);
    state.delayed_pre_captures.remove(&hwnd);
    if params.cmd_target == GenieTarget::Minimized {
        if !params.is_explicit && state.recent_explicit_min.contains_key(&hwnd) {
            return;
        }
        if params.is_explicit {
            state.recent_explicit_min.insert(hwnd, now_tick);
            for &h in &params.all_hwnds {
                state.recent_explicit_min.insert(h, now_tick);
            }
        }
    }
    let duration = Duration::from_millis(u64::from(params.duration_ms.max(80)));
    let registry: &GenieRegistry = global_genie_registry();

    // Attach the driver: open the session unless a Dock click already did (then honour its live
    // target, which may already have been flipped before this command was dequeued).
    let was_idle = registry.peek(hwnd) == GeniePhase::Idle;
    if was_idle {
        registry.begin_session(
            hwnd,
            params.cmd_target,
            params.cmd_target.origin_u(),
            duration,
        );
    }
    let Some((target, start_u, generation)) = registry.with(hwnd, |f| match f.phase() {
        GeniePhase::Animating {
            target,
            u,
            generation,
            ..
        } => Some((target, u, generation)),
        _ => None,
    }) else {
        registry.settle(hwnd, now_tick);
        return;
    };

    // Stale-command reconciliation for sessions this command opened: another path may already
    // have moved the window to the target (Win32 is only consulted while Idle).
    let is_iconic_now = is_window_minimized(hwnd);
    if was_idle {
        let already_there = matches!(
            (params.cmd_target, is_iconic_now),
            (GenieTarget::Minimized, true) | (GenieTarget::Restored, false)
        );
        if already_there {
            registry.settle(hwnd, now_tick);
            if params.cmd_target == GenieTarget::Restored {
                focus_uncloaked_window(hwnd);
                arm_delayed_pre_capture(&mut state.delayed_pre_captures, hwnd);
            }
            return;
        }
    }
    if (start_u - target.u()).abs() <= f32::EPSILON {
        // Flipped before the driver attached: a net no-op with zero overlay and zero Win32 calls.
        registry.settle_if_unchanged(hwnd, generation, now_tick);
        return;
    }

    let expanding = target == GenieTarget::Restored && start_u >= 0.5;
    let Some(gpu) = ensure_genie_overlay(
        &mut state.overlay_lifecycle,
        &mut state.overlay,
        now_tick,
    ) else {
        run_genie_session_bypass(
            hwnd,
            &params.all_hwnds,
            target,
            params.relaunch_path.as_deref(),
            registry,
            now_tick,
            &mut state.delayed_pre_captures,
        );
        return;
    };

    // Texture source. Expanding out of the Dock re-uses the cached minimized snapshot (purging a
    // dead body left by an older build); collapsing resolves a gated fresh capture.
    let allow_live_wgc =
        super::routing::minimize_route_allows_live_wgc(params.is_explicit, is_iconic_now);
    let Some(snapshot) = resolve_session_snapshot(
        hwnd,
        expanding,
        allow_live_wgc,
        params.caller_snapshot,
        registry,
        &state.cache,
        gpu.d3d11_device(),
    ) else {
        run_genie_session_bypass(
            hwnd,
            &params.all_hwnds,
            target,
            params.relaunch_path.as_deref(),
            registry,
            now_tick,
            &mut state.delayed_pre_captures,
        );
        return;
    };

    let win_rect = reanchor_to_placement(
        snapshot_rect_for_session(&snapshot),
        snapshot.normal_rect_px,
        query_window_normal_rect_px(hwnd),
    );
    let look = GenieLook::for_window(win_rect, snapshot.is_maximized);
    // Path A (cloakable): the real window sits at LWA_ALPHA = 1 for the whole session, so
    // mid-flight reversals issue zero SC commands. Path B (UpdateLayeredWindow / UIPI / OS hook):
    // uncloakable, minimized right after Frame 0 and restored only under the opaque hold.
    let cloak_token = if params.is_explicit {
        try_cloak_via_layered_alpha(hwnd)
    } else {
        None
    };
    let mut controller = GenieSessionControllerImpl::new(GenieSessionInit {
        hwnd,
        all_hwnds: params.all_hwnds,
        relaunch_path: params.relaunch_path,
        registry,
        cloak_token,
        start_u,
        is_iconic: is_window_minimized(hwnd),
        generation,
        target,
        icon_rect: params.icon_rect,
        now: Instant::now(),
    });
    let start_commands = controller.planner.on_session_start();
    controller.execute(start_commands, gpu.d3d11_device());

    let play_res = gpu.play_reversible_session(
        &snapshot.bgra,
        snapshot.width,
        snapshot.height,
        win_rect,
        params.icon_rect,
        look,
        false,
        params.dock_hwnd,
        &mut controller,
    );

    controller.capture_slot.borrow_mut().close();
    controller.hold_min_anim.borrow_mut().take();
    if let Err(err) = &play_res {
        eprintln!("[shell-app] Genie session for 0x{hwnd:X} failed: {err}");
        controller.emergency_cleanup();
    }
    let final_target = controller.settled_target();
    drop(controller);
    state.overlay_lifecycle.note_used(Instant::now());

    // Post-session cache bookkeeping, strictly once the FSM has settled.
    commit_post_session_cache(state, registry, hwnd, final_target, snapshot);
}

pub(super) struct UnhideFocusParams {
    pub(super) focus_hwnd: isize,
    pub(super) unhide_hwnds: Vec<isize>,
    pub(super) z_order_back_to_front: Vec<isize>,
    pub(super) icon_rect: GenieRect,
    pub(super) dock_hwnd: isize,
    pub(super) duration_ms: u32,
    pub(super) reduce_motion: bool,
}

pub(super) fn handle_unhide_and_focus(
    params: UnhideFocusParams,
    now_tick: Instant,
    state: &mut GenieActorLoopState,
) {
    let UnhideFocusParams {
        focus_hwnd,
        unhide_hwnds,
        z_order_back_to_front,
        icon_rect,
        dock_hwnd,
        duration_ms,
        reduce_motion,
    } = params;

    state.pre_capture_at.remove(&focus_hwnd);
    for &h in &unhide_hwnds {
        state.pre_capture_at.remove(&h);
    }
    let cached_snapshot = {
        let mut guard = state.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.lookup(focus_hwnd)
    };
    let Some(snapshot) = cached_snapshot else {
        {
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
        }
        arm_delayed_pre_capture(&mut state.delayed_pre_captures, focus_hwnd);
        return;
    };

    let win_rect = snapshot_rect_for_session(&snapshot);
    let look = GenieLook::for_window(win_rect, snapshot.is_maximized);

    if let Some(gpu) = ensure_genie_overlay(
        &mut state.overlay_lifecycle,
        &mut state.overlay,
        now_tick,
    ) {
        let min_anim_slot: RefCell<Option<MinAnimateSuppressor>> = RefCell::new(None);
        let handoff_ran = AtomicBool::new(false);
        let handoff_unhide = unhide_hwnds.clone();
        let handoff_z = z_order_back_to_front.clone();
        // Same WGC frame-delta gate as Path B restore: historical pool frames never end the hold.
        let capture_slot: RefCell<LiveCaptureSlot> = RefCell::new(LiveCaptureSlot::default());
        let pre_restore_frame_seq = AtomicU64::new(0);

        let play_res = {
            let min_anim_ref = &min_anim_slot;
            let handoff_ran_ref = &handoff_ran;
            let capture_ref = &capture_slot;
            let pre_seq_ref = &pre_restore_frame_seq;
            let end_handoff = move |dev: &ID3D11Device| {
                handoff_ran_ref.store(true, Ordering::Release);
                let guard = MinAnimateSuppressor::acquire();
                *min_anim_ref.borrow_mut() = Some(guard);
                pre_seq_ref.store(
                    capture_ref
                        .borrow()
                        .capture
                        .as_ref()
                        .map_or(0, LiveWindowCapture::frame_seq),
                    Ordering::Release,
                );
                run_unhide_handoff(focus_hwnd, &handoff_unhide, &handoff_z);
                ensure_path_b_wgc_probe(capture_ref, focus_hwnd, dev);
            };
            let mut poll_ready = move |dev: &ID3D11Device, ctx: &ID3D11DeviceContext| {
                ensure_path_b_wgc_probe(capture_ref, focus_hwnd, dev);
                capture_ref.borrow_mut().poll_visible_ready(
                    focus_hwnd,
                    pre_seq_ref.load(Ordering::Acquire),
                    dev,
                    ctx,
                )
            };
            let callbacks = GenieAnimationCallbacks {
                on_after_frame0: None,
                on_poll_live_frame: None,
                on_end_handoff: Some(Box::new(end_handoff)),
                poll_handoff_ready: Some(&mut poll_ready),
            };
            gpu.play_animation_with_handoff(
                &snapshot.bgra,
                snapshot.width,
                snapshot.height,
                win_rect,
                icon_rect,
                look,
                duration_ms,
                reduce_motion,
                dock_hwnd,
                GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()),
                callbacks,
            )
        };

        let mut unhide_cap_to_close = std::mem::take(&mut *capture_slot.borrow_mut());
        unhide_cap_to_close.close();

        if let Err(err) = play_res {
            eprintln!("[shell-app] Genie unhide play failed: {err}");
            if !handoff_ran.load(Ordering::Acquire) {
                if min_anim_slot.borrow().is_none() {
                    let guard = MinAnimateSuppressor::acquire();
                    *min_anim_slot.borrow_mut() = Some(guard);
                }
                run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
            }
        }
        drop(min_anim_slot);
        state.overlay_lifecycle.note_used(Instant::now());
    } else {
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
    arm_delayed_pre_capture(&mut state.delayed_pre_captures, focus_hwnd);
}
