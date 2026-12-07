//! Pure, deterministic multi-session concurrency & focus-generation scheduling primitives
//! shared by the live GPU Genie actor loop and unit/integration tests.

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::time::{Duration, Instant};

use shell_win32::FocusIntentClock;
#[cfg(test)]
use shell_win32::{
    GENIE_SETTLE_EPS_U, GenieCloakPath, GenieHandoffPlanner, GeniePhase, GenieRegistry,
    GenieTarget, GenieWin32Command, resolve_dock_click_genie_intent_with_clock,
};

/// Shared DWM flushes waited after presenting Frame 0 before cloaking/minimizing the live
/// target window (`WS_EX_NOREDIRECTIONBITMAP` DComp composition margin).
pub(crate) const FRAME0_REQUIRED_DWM_FLUSHES: u8 = 2;

/// Shared DWM flushes held over a freshly uncloaked Path A window before hiding the Genie sheet
/// (matches the legacy `DwmFlush()` tail guarantee cleanly without blocking other concurrent slots).
pub(crate) const POST_UNCLOAK_REQUIRED_DWM_FLUSHES: u8 = 2;

/// Non-blocking Frame-0 VBlank / DWM-flush synchronization gate per active Genie slot.
///
/// Preserves the zero-flicker minimize invariant without stalling any other concurrent slot:
/// - A newly opened slot whose real window is still visible (`waits_vblank_after_frame0 == true`)
///   starts in [`Self::WaitingFlush`] (`remaining = FRAME0_REQUIRED_DWM_FLUSHES`). Its Frame 0
///   overlay is already presented and shown by `open_slot`; the real window stays visible until
///   DWM flushes finish composing Frame 0.
/// - At the end of each tick, the shared frame pacer performs a single `DwmFlush` for all active
///   slots and decrements `remaining`; once it reaches `0`, it promotes to
///   [`Self::ReadyToRunAfterFlush`].
/// - At the start of the next tick, `ReadyToRunAfterFlush` runs `on_after_frame0` (cloaking or
///   minimizing the real window underneath the already-composited Frame 0) and transitions to
///   [`Self::Done`], allowing normal frame advancement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frame0Gate {
    /// Slot is ready for normal frame-by-frame ticking (already flushed or started iconic).
    Done,
    /// Frame 0 was presented; wait `remaining` shared end-of-frame DWM flushes before hiding the
    /// real window.
    WaitingFlush { remaining: u8 },
    /// The shared DWM flushes after Frame 0 completed; run `on_after_frame0` before ticking Frame 1.
    ReadyToRunAfterFlush,
}

impl Frame0Gate {
    #[inline]
    pub(crate) const fn for_new_session(waits_vblank_after_frame0: bool) -> Self {
        if waits_vblank_after_frame0 {
            Self::WaitingFlush {
                remaining: FRAME0_REQUIRED_DWM_FLUSHES,
            }
        } else {
            Self::Done
        }
    }

    /// Returns `true` when the shared end-of-frame pacer must request a `DwmFlush`.
    #[inline]
    pub(crate) const fn needs_dwm_flush(self) -> bool {
        matches!(self, Self::WaitingFlush { .. })
    }

    /// Consumes the ready-to-cloak latch at the start of the frame following Frame 0's flush.
    #[inline]
    pub(crate) fn take_ready_after_frame0(&mut self) -> bool {
        if *self == Self::ReadyToRunAfterFlush {
            *self = Self::Done;
            true
        } else {
            false
        }
    }

    /// Advances `WaitingFlush { remaining }` across shared end-of-frame `DwmFlush` paces until
    /// promoting to `ReadyToRunAfterFlush`.
    #[inline]
    pub(crate) fn on_shared_frame_paced(&mut self) {
        if let Self::WaitingFlush { remaining } = self {
            if *remaining > 1 {
                *remaining -= 1;
            } else {
                *self = Self::ReadyToRunAfterFlush;
            }
        }
    }
}

/// Non-blocking post-uncloak DWM composition gate holding the opaque `u = 0.0` Genie sheet for
/// [`POST_UNCLOAK_REQUIRED_DWM_FLUSHES`] DWM flushes after `release_cloak()` so the overlay never
/// disappears before DWM recomposes the real uncloaked window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FinishFlushGate {
    flushes_remaining: u8,
    safety_ticks_left: u8,
}

impl FinishFlushGate {
    #[inline]
    pub(crate) fn arm(&mut self, required_flushes: u8) {
        self.flushes_remaining = required_flushes;
        self.safety_ticks_left = required_flushes.saturating_mul(2).max(2);
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        self.flushes_remaining = 0;
        self.safety_ticks_left = 0;
    }

    #[inline]
    pub(crate) const fn is_active(&self) -> bool {
        self.flushes_remaining > 0 && self.safety_ticks_left > 0
    }

    /// Advances one frame tick; returns `true` once required DWM flushes (or safety cap) complete
    /// and clears the gate.
    #[inline]
    pub(crate) fn advance_on_tick(&mut self, dwm_flushed: bool) -> bool {
        if !self.is_active() {
            self.clear();
            return true;
        }
        if dwm_flushed && self.flushes_remaining > 0 {
            self.flushes_remaining -= 1;
        }
        self.safety_ticks_left = self.safety_ticks_left.saturating_sub(1);
        if self.flushes_remaining == 0 || self.safety_ticks_left == 0 {
            self.clear();
            true
        } else {
            false
        }
    }
}

/// Focus-ownership decision evaluated at Restore handoff / settle time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestoreFocusDisposition {
    /// The session's `focus_gen` still matches `current_focus_intent_gen()`: restore/uncloak AND
    /// transfer foreground focus to this window.
    RestoreUncloakAndFocus,
    /// A newer user click superseded `focus_gen`: still safely restore (without activating) and
    /// uncloak so no invisible/transparent zombie window ever lingers, yet NEVER steal focus.
    RestoreUncloakWithoutFocus,
}

impl RestoreFocusDisposition {
    #[inline]
    pub(crate) const fn should_focus(self) -> bool {
        matches!(self, Self::RestoreUncloakAndFocus)
    }
}

/// Evaluates whether a restoring window may claim foreground focus against `clock`.
#[inline]
pub(crate) fn evaluate_restore_focus(
    clock: &FocusIntentClock,
    session_focus_gen: u64,
) -> RestoreFocusDisposition {
    if clock.is_current(session_focus_gen) {
        RestoreFocusDisposition::RestoreUncloakAndFocus
    } else {
        RestoreFocusDisposition::RestoreUncloakWithoutFocus
    }
}

/// Focus-ownership decision evaluated at `UnhideAndFocus` handoff time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnhideFocusDisposition {
    /// Unhide windows, raise Z-order, and focus `focus_hwnd`.
    UnhideRaiseAndFocus,
    /// Unhide windows so none remain hidden zombies, but do NOT raise Z-order or steal focus.
    UnhideOnlyWithoutFocus,
}

impl UnhideFocusDisposition {
    #[inline]
    pub(crate) const fn should_focus(self) -> bool {
        matches!(self, Self::UnhideRaiseAndFocus)
    }
}

/// Evaluates whether an `UnhideAndFocus` handoff may raise and focus its windows against `clock`.
#[inline]
pub(crate) fn evaluate_unhide_focus(
    clock: &FocusIntentClock,
    session_focus_gen: u64,
) -> UnhideFocusDisposition {
    if clock.is_current(session_focus_gen) {
        UnhideFocusDisposition::UnhideRaiseAndFocus
    } else {
        UnhideFocusDisposition::UnhideOnlyWithoutFocus
    }
}

// ---------------------------------------------------------------------------
// Deterministic Multi-Session Scheduler Model (unit & integration testable)
// ---------------------------------------------------------------------------

/// Side effects recorded by [`MockMultiSessionScheduler`] for deterministic verification of
/// concurrent minimize/restore/unhide scheduling, zero-flicker Frame-0 gating, and focus tokens.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SchedulerEvent {
    OpenSlot { hwnd: isize, initial_u: f32 },
    AfterFrame0 { hwnd: isize, commands: Vec<GenieWin32Command> },
    DrawFrame { hwnd: isize, u: f32, opacity: f32, holding: bool },
    Win32Command { hwnd: isize, command: GenieWin32Command },
    RestoreHandoff { hwnd: isize, disposition: RestoreFocusDisposition },
    UnhideHandoff { hwnd: isize, disposition: UnhideFocusDisposition },
    CloseSlot { hwnd: isize },
    SharedPaceFrame { frame_index: usize, require_dwm_flush: bool, active_count: usize },
    DeferredPreCapture { hwnd: isize },
}

#[cfg(test)]
#[derive(Debug)]
enum MockSessionKind {
    Reversible {
        planner: GenieHandoffPlanner,
        start_u: f32,
        prev_phase: GeniePhase,
        focus_gen: u64,
    },
    Unhide {
        elapsed_s: f32,
        duration_s: f32,
        focus_gen: u64,
        handoff_done: bool,
        hold_frames_left: u8,
    },
}

#[cfg(test)]
#[derive(Debug)]
struct MockActiveSession {
    frame0_gate: Frame0Gate,
    kind: MockSessionKind,
}

/// Pure, GPU-free mirror of the production multi-session actor loop for deterministic testing
/// of concurrent slot scheduling, reversal isolation, shared single-pace VBlank stepping, and
/// focus-generation anti-stealing invariants.
#[cfg(test)]
pub(crate) struct MockMultiSessionScheduler {
    pub(crate) registry: GenieRegistry,
    pub(crate) clock: FocusIntentClock,
    sessions: HashMap<isize, MockActiveSession>,
    pub(crate) deferred_pre_captures: Vec<isize>,
    pub(crate) events: Vec<SchedulerEvent>,
    frame_index: usize,
}

#[cfg(test)]
impl MockMultiSessionScheduler {
    pub(crate) fn new() -> Self {
        Self {
            registry: GenieRegistry::new(),
            clock: FocusIntentClock::new(),
            sessions: HashMap::new(),
            deferred_pre_captures: Vec::new(),
            events: Vec::new(),
            frame_index: 0,
        }
    }

    pub(crate) fn active_count(&self) -> usize {
        self.sessions.len()
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.sessions.is_empty()
    }

    pub(crate) fn queue_pre_capture(&mut self, hwnd: isize) {
        if !self.sessions.is_empty() {
            self.deferred_pre_captures.push(hwnd);
            self.events.push(SchedulerEvent::DeferredPreCapture { hwnd });
        }
    }

    /// Starts (or reverses in place) a reversible Minimize/Restore session for `hwnd`.
    pub(crate) fn enqueue_reversible(
        &mut self,
        hwnd: isize,
        target: GenieTarget,
        path: GenieCloakPath,
        is_iconic: bool,
        duration: Duration,
    ) -> u64 {
        let focus_gen = self.clock.next();
        if let Some(existing) = self.sessions.get_mut(&hwnd)
            && let MockSessionKind::Reversible {
                focus_gen: ref mut slot_fg,
                ..
            } = existing.kind
        {
            *slot_fg = focus_gen;
            self.registry.with(hwnd, |f| {
                if let GeniePhase::Animating { target: cur, .. } = f.phase()
                    && cur != target
                {
                    let _ = f.flip(target, duration);
                }
            });
            return focus_gen;
        }

        let origin_u = target.origin_u();
        self.registry.begin_session(hwnd, target, origin_u, duration);
        let generation = self
            .registry
            .peek(hwnd)
            .generation()
            .expect("session active");
        let mut planner = GenieHandoffPlanner::new(path, is_iconic, generation, target);
        for cmd in planner.on_session_start() {
            self.events.push(SchedulerEvent::Win32Command {
                hwnd,
                command: cmd,
            });
        }
        let waits_vblank = !is_iconic && origin_u <= GENIE_SETTLE_EPS_U;
        self.events.push(SchedulerEvent::OpenSlot {
            hwnd,
            initial_u: origin_u,
        });
        self.sessions.insert(
            hwnd,
            MockActiveSession {
                frame0_gate: Frame0Gate::for_new_session(waits_vblank),
                kind: MockSessionKind::Reversible {
                    planner,
                    start_u: origin_u,
                    prev_phase: self.registry.peek(hwnd),
                    focus_gen,
                },
            },
        );
        focus_gen
    }

    /// Starts a concurrent `UnhideAndFocus` session for `hwnd` (never blocks other slots).
    pub(crate) fn enqueue_unhide(&mut self, hwnd: isize, duration: Duration) -> u64 {
        let focus_gen = self.clock.next();
        if let Some(existing) = self.sessions.get_mut(&hwnd)
            && let MockSessionKind::Unhide {
                focus_gen: ref mut slot_fg,
                ..
            } = existing.kind
        {
            *slot_fg = focus_gen;
            return focus_gen;
        }
        self.events.push(SchedulerEvent::OpenSlot {
            hwnd,
            initial_u: 1.0,
        });
        self.sessions.insert(
            hwnd,
            MockActiveSession {
                frame0_gate: Frame0Gate::Done,
                kind: MockSessionKind::Unhide {
                    elapsed_s: 0.0,
                    duration_s: duration.as_secs_f32().max(0.05),
                    focus_gen,
                    handoff_done: false,
                    hold_frames_left: 2,
                },
            },
        );
        focus_gen
    }

    /// Simulates a Dock click reversing an already-running `hwnd` in place on the UI thread.
    pub(crate) fn click_reverse_in_place(
        &mut self,
        hwnd: isize,
        min_dur: Duration,
        unmin_dur: Duration,
    ) -> shell_win32::GenieClickIntent {
        resolve_dock_click_genie_intent_with_clock(
            &self.registry,
            &[hwnd],
            min_dur,
            unmin_dur,
            None,
            &self.clock,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn step_reversible_session(
        registry: &GenieRegistry,
        clock: &FocusIntentClock,
        events: &mut Vec<SchedulerEvent>,
        hwnd: isize,
        dt: f32,
        planner: &mut GenieHandoffPlanner,
        prev_phase: &mut GeniePhase,
        focus_gen: &mut u64,
        any_needs_dwm_flush: &mut bool,
    ) -> bool {
        if let Some(updated_fg) = registry.take_focus_gen_override(hwnd) {
            *focus_gen = updated_fg;
        }
        let phase = registry.peek(hwnd);
        let prev = std::mem::replace(prev_phase, phase);
        let tick = registry.tick(hwnd, dt);
        let cmds = planner.on_tick(&tick, prev);
        let mut settled = false;
        for cmd in cmds {
            events.push(SchedulerEvent::Win32Command { hwnd, command: cmd });
            match cmd {
                GenieWin32Command::PathASettleRestored => {
                    let disposition = evaluate_restore_focus(clock, *focus_gen);
                    events.push(SchedulerEvent::RestoreHandoff { hwnd, disposition });
                    if registry.settle_if_unchanged(hwnd, planner.generation(), Instant::now()) {
                        settled = true;
                    }
                }
                GenieWin32Command::PathASettleMinimized
                | GenieWin32Command::PathBSettleMinimized => {
                    if registry.settle_if_unchanged(hwnd, planner.generation(), Instant::now()) {
                        settled = true;
                    }
                }
                GenieWin32Command::PathBSettleRestored => {
                    let disposition = evaluate_restore_focus(clock, *focus_gen);
                    events.push(SchedulerEvent::RestoreHandoff { hwnd, disposition });
                    *any_needs_dwm_flush = true;
                    if registry.settle_if_unchanged(hwnd, planner.generation(), Instant::now()) {
                        settled = true;
                    }
                }
                _ => {}
            }
        }
        if !settled {
            events.push(SchedulerEvent::DrawFrame {
                hwnd,
                u: tick.u,
                opacity: 1.0,
                holding: false,
            });
        }
        settled
    }

    #[allow(clippy::too_many_arguments)]
    fn step_unhide_session(
        clock: &FocusIntentClock,
        events: &mut Vec<SchedulerEvent>,
        hwnd: isize,
        dt: f32,
        elapsed_s: &mut f32,
        duration_s: f32,
        focus_gen: u64,
        handoff_done: &mut bool,
        hold_frames_left: &mut u8,
        any_needs_dwm_flush: &mut bool,
    ) -> bool {
        if !*handoff_done {
            *elapsed_s = (*elapsed_s + dt).min(duration_s);
            let frac = (*elapsed_s / duration_s).clamp(0.0, 1.0);
            let (eased, _) = shell_win32::genie_forward_curve(GenieTarget::Restored, frac);
            let u = (1.0 - eased).clamp(0.0, 1.0);
            if frac >= 1.0 - 1.0e-5 {
                *handoff_done = true;
                let disposition = evaluate_unhide_focus(clock, focus_gen);
                events.push(SchedulerEvent::UnhideHandoff { hwnd, disposition });
                *any_needs_dwm_flush = true;
                events.push(SchedulerEvent::DrawFrame {
                    hwnd,
                    u: 0.0,
                    opacity: 1.0,
                    holding: true,
                });
            } else {
                events.push(SchedulerEvent::DrawFrame {
                    hwnd,
                    u,
                    opacity: 1.0,
                    holding: false,
                });
            }
            return false;
        }
        if *hold_frames_left > 0 {
            *hold_frames_left -= 1;
            *any_needs_dwm_flush = true;
            let opacity = f32::from(*hold_frames_left) / 2.0;
            events.push(SchedulerEvent::DrawFrame {
                hwnd,
                u: 0.0,
                opacity,
                holding: true,
            });
            return *hold_frames_left == 0;
        }
        true
    }

    /// Advances ALL active sessions by one shared frame (`dt`) and performs exactly ONE shared
    /// `pace_frame` call at the end of the tick.
    pub(crate) fn step_frame(&mut self, dt: f32) {
        if self.sessions.is_empty() {
            return;
        }
        let mut hwnds: Vec<isize> = self.sessions.keys().copied().collect();
        hwnds.sort_unstable();

        let mut finished = Vec::new();
        let mut any_needs_dwm_flush = false;

        for hwnd in hwnds {
            let Some(session) = self.sessions.get_mut(&hwnd) else {
                continue;
            };
            if session.frame0_gate.take_ready_after_frame0()
                && let MockSessionKind::Reversible {
                    planner, start_u, ..
                } = &mut session.kind
            {
                let target = self
                    .registry
                    .peek(hwnd)
                    .target()
                    .unwrap_or(GenieTarget::Minimized);
                let cmds = planner.on_after_frame0(target, *start_u);
                self.events.push(SchedulerEvent::AfterFrame0 {
                    hwnd,
                    commands: cmds,
                });
            }
            if session.frame0_gate.needs_dwm_flush() {
                any_needs_dwm_flush = true;
                continue;
            }

            let done = match &mut session.kind {
                MockSessionKind::Reversible {
                    planner,
                    prev_phase,
                    focus_gen,
                    ..
                } => Self::step_reversible_session(
                    &self.registry,
                    &self.clock,
                    &mut self.events,
                    hwnd,
                    dt,
                    planner,
                    prev_phase,
                    focus_gen,
                    &mut any_needs_dwm_flush,
                ),
                MockSessionKind::Unhide {
                    elapsed_s,
                    duration_s,
                    focus_gen,
                    handoff_done,
                    hold_frames_left,
                } => Self::step_unhide_session(
                    &self.clock,
                    &mut self.events,
                    hwnd,
                    dt,
                    elapsed_s,
                    *duration_s,
                    *focus_gen,
                    handoff_done,
                    hold_frames_left,
                    &mut any_needs_dwm_flush,
                ),
            };
            if done {
                finished.push(hwnd);
            }
        }

        for hwnd in finished {
            self.sessions.remove(&hwnd);
            self.events.push(SchedulerEvent::CloseSlot { hwnd });
        }

        if !self.sessions.is_empty() {
            self.events.push(SchedulerEvent::SharedPaceFrame {
                frame_index: self.frame_index,
                require_dwm_flush: any_needs_dwm_flush,
                active_count: self.sessions.len(),
            });
            for session in self.sessions.values_mut() {
                session.frame0_gate.on_shared_frame_paced();
            }
        }
        self.frame_index += 1;
    }
}
