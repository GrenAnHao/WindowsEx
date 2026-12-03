//! Pure, deterministic Genie window-transition state machine (normalized progress
//! "u in [0.0, 1.0]") shared between the Dock click handler (UI thread) and the GPU Genie actor
//! (animation thread), plus the per-HWND registry consulted **before** any lagging IsIconic probe,
//! the exactly-once Win32 handoff commit planner with generation tokens, the hardware bounce
//! filter, and the four-fold last-valid-snapshot integrity gate.
//!
//! # Why a single authoritative FSM
//! IsIconic flips the instant SC_RESTORE is posted, long before the sheet has visually expanded,
//! so a click handler that consults Win32 mid-flight misreads a 12 %-expanded sheet as "fully
//! open" and restarts an independent minimize from u = 0 (full-size flash + re-suck). Every Dock
//! click therefore resolves its intent here first and only falls back to the PointerDown Win32
//! snapshot when the HWND is Idle.
//!
//! # Normalized progress
//! * u = 0.0 is the 100 % intact desktop window and u = 1.0 is 100 % inside the Dock slot; both
//!   directions evaluate the SAME mesh function eval_genie_mesh(win, slot, u).
//! * The first leg integrates linearly over the configured duration (identical to the legacy
//!   wall-clock Genie). An in-flight reversal preserves u exactly and the current speed
//!   |velocity|, re-aiming it at the new target so the very next frame moves the right way
//!   (zero snap, zero wrong-way excursion), then settles through an exact critically damped
//!   spring (zeta = 1, closed-form step) whose 99 % settle time scales with the remaining
//!   distance (u = 0.88 -> 1.0 lands in < 80 ms).

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use crate::genie_hook::{WindowBgraSnapshot, is_live_window};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// u = 0.0: the sheet is the 100 % intact desktop window.
pub const GENIE_U_RESTORED: f32 = 0.0;
/// u = 1.0: the sheet is 100 % absorbed inside the Dock icon slot.
pub const GENIE_U_MINIMIZED: f32 = 1.0;
/// Path A (LWA_ALPHA = 1 cloaked) commits its single SC_RESTORE only once the sheet has expanded
/// past this threshold, so an early reversal never wakes the target process at all.
pub const GENIE_RESTORE_COMMIT_U: f32 = 0.35;
/// Minimum settle duration of an in-flight reversal (u = 0.88 -> 1.0 lands in < 80 ms).
pub const GENIE_REVERSAL_MIN_SETTLE_MS: u32 = 60;
/// Critically damped (zeta = 1) visual-settle constant: the unique tau with
/// (1 + tau) e^-tau = 0.01, i.e. the time at which a from-rest spring has covered 99 % of its
/// journey. The positional epsilon (0.2 %) is reached at tau ~ 8.46 (< 1.31x this duration).
pub const GENIE_SETTLE_TAU_99: f32 = 6.47;
/// Positional settle epsilon in u units.
pub const GENIE_SETTLE_EPS_U: f32 = 0.002;
/// Velocity settle epsilon in u per second.
pub const GENIE_SETTLE_EPS_V: f32 = 0.05;
/// Upper bound on one integrated frame step so a stalled compositor tick never teleports the sheet.
pub const GENIE_MAX_FRAME_DT_S: f32 = 0.1;
/// Hardware micro-switch bounce filter applied to Dock icon clicks.
pub const DOCK_CLICK_BOUNCE_FILTER_MS: u64 = 45;
/// Sync PrintWindow may not overwrite the cache while an SC_RESTORE is younger than this and the
/// HandoffHold has not completed (the restored window has not painted yet).
pub const SC_RESTORE_PRINTWINDOW_LOCKOUT_MS: u64 = 220;
/// Minimum DWMWA_EXTENDED_FRAME_BOUNDS width/height for a valid snapshot (rejects the 160x28 stub).
pub const SNAPSHOT_MIN_FRAME_PX: i32 = 200;
/// Top-left physical-pixel rectangle excluded from the dead-pixel probe (minimized titlebar stub).
pub const SNAPSHOT_STUB_EXCLUDE_W_PX: i32 = 240;
pub const SNAPSHOT_STUB_EXCLUDE_H_PX: i32 = 50;
/// Dead-pixel probe grid resolution.
pub const SNAPSHOT_PROBE_GRID: u32 = 16;
/// Percentage (x100) of dead body samples at or above which a frame is rejected.
pub const SNAPSHOT_DEAD_RATIO_PCT: u64 = 92;

// ---------------------------------------------------------------------------
// Targets, phases, ticks
// ---------------------------------------------------------------------------

/// Terminal geometry the sheet is heading toward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenieTarget {
    /// u = 0.0: fully expanded desktop window.
    Restored,
    /// u = 1.0: fully absorbed into the Dock slot.
    Minimized,
}

impl GenieTarget {
    #[inline]
    pub const fn u(self) -> f32 {
        match self {
            Self::Restored => GENIE_U_RESTORED,
            Self::Minimized => GENIE_U_MINIMIZED,
        }
    }

    #[inline]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Restored => Self::Minimized,
            Self::Minimized => Self::Restored,
        }
    }

    /// u the sheet starts from when a brand-new session heads to this target.
    #[inline]
    pub const fn origin_u(self) -> f32 {
        self.flipped().u()
    }
}

/// Authoritative per-HWND transition state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GeniePhase {
    /// No live Genie session: Dock clicks fall through to the Win32 PointerDown decision.
    Idle,
    /// Sheet in flight. u and velocity are exact and preserved across reversals; generation is
    /// bumped on every reversal so stale finalize callbacks short-circuit.
    Animating {
        target: GenieTarget,
        u: f32,
        velocity: f32,
        generation: u64,
    },
    /// Path B cover: the sheet visually reached u = 0.0 at full opacity while SC_RESTORE runs
    /// underneath. Logically "expanded in the foreground": a click cancels into a minimize.
    HandoffHold { generation: u64, elapsed_ms: u32 },
}

impl GeniePhase {
    #[inline]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }

    #[inline]
    pub const fn generation(self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Animating { generation, .. } | Self::HandoffHold { generation, .. } => {
                Some(generation)
            }
        }
    }

    #[inline]
    pub const fn target(self) -> Option<GenieTarget> {
        match self {
            Self::Animating { target, .. } => Some(target),
            Self::Idle | Self::HandoffHold { .. } => None,
        }
    }

    #[inline]
    pub const fn u(self) -> Option<f32> {
        match self {
            Self::Animating { u, .. } => Some(u),
            Self::Idle | Self::HandoffHold { .. } => None,
        }
    }
}

/// Result of an in-place reversal (position and speed preserved, generation bumped).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenieFlip {
    pub generation: u64,
    pub u: f32,
    /// Signed velocity AFTER re-aiming (toward new_target).
    pub velocity: f32,
    /// Speed magnitude carried over from before the reversal.
    pub speed: f32,
    pub new_target: GenieTarget,
}

/// One integrated frame of an Animating phase.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenieTick {
    pub target: GenieTarget,
    pub u: f32,
    pub velocity: f32,
    pub converged: bool,
    pub generation: u64,
}

impl GenieTick {
    #[inline]
    pub fn is_stale(self, generation: u64) -> bool {
        self.generation != generation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenieMotion {
    /// Legacy-compatible linear leg over forward_duration.
    Forward,
    /// Exact critically damped spring (zeta = 1) after an in-flight reversal.
    Reversal,
}

/// Exact closed-form step of a critically damped spring (zeta = 1) toward 0:
/// y(t) = (y0 + (v0 + w y0) t) e^{-w t}, v(t) = (v0 - w (v0 + w y0) t) e^{-w t}.
#[inline]
pub fn critically_damped_step(y0: f32, v0: f32, omega: f32, dt: f32) -> (f32, f32) {
    if !(omega > 0.0 && dt > 0.0) {
        return (y0, v0);
    }
    let e = (-omega * dt).exp();
    let a = v0 + omega * y0;
    ((y0 + a * dt) * e, (v0 - a * omega * dt) * e)
}

#[inline]
fn duration_ms_clamped(duration: Duration) -> u32 {
    (duration.as_millis().min(u128::from(u32::MAX)) as u32).max(1)
}

/// 99 %-settle duration of a reversal covering distance toward the new target: proportional to
/// the remaining distance at the nominal forward speed, clamped to [min, forward].
#[inline]
pub fn genie_reversal_settle_duration(distance: f32, forward: Duration) -> Duration {
    let fwd_ms = duration_ms_clamped(forward);
    let raw = (distance.max(0.0) * fwd_ms as f32).round() as u32;
    let min_ms = GENIE_REVERSAL_MIN_SETTLE_MS.min(fwd_ms);
    Duration::from_millis(u64::from(raw.clamp(min_ms, fwd_ms)))
}

/// Spring stiffness (rad/s) whose critically damped 99 %-settle time equals settle.
#[inline]
pub fn genie_reversal_omega(distance: f32, forward: Duration) -> f32 {
    let settle = genie_reversal_settle_duration(distance, forward)
        .as_secs_f32()
        .max(1.0e-4);
    GENIE_SETTLE_TAU_99 / settle
}

/// Per-HWND normalized Genie transition state machine.
#[derive(Debug, Clone)]
pub struct GenieWindowFsm {
    phase: GeniePhase,
    /// Monotonic token source that survives settle() so a reused HWND never re-issues a token.
    last_generation: u64,
    motion: GenieMotion,
    forward_duration: Duration,
    omega: f32,
    flips: u32,
    dock_slot_override: Option<(f64, f64, f64, f64)>,
    sc_restore_at: Option<Instant>,
    settled_at: Option<Instant>,
}

impl Default for GenieWindowFsm {
    fn default() -> Self {
        Self::idle()
    }
}

impl GenieWindowFsm {
    #[inline]
    pub const fn idle() -> Self {
        Self {
            phase: GeniePhase::Idle,
            last_generation: 0,
            motion: GenieMotion::Forward,
            forward_duration: Duration::from_millis(500),
            omega: 0.0,
            flips: 0,
            dock_slot_override: None,
            sc_restore_at: None,
            settled_at: None,
        }
    }

    /// Constructs an in-flight Animating state directly (tests / driver attach reconciliation).
    pub fn animating(target: GenieTarget, u: f32, velocity: f32, duration: Duration) -> Self {
        let mut fsm = Self::idle();
        let _ = fsm.begin(target, u, duration);
        if let GeniePhase::Animating {
            u: slot,
            velocity: v,
            ..
        } = &mut fsm.phase
        {
            *slot = u.clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED);
            *v = velocity;
        }
        fsm
    }

    /// Constructs a HandoffHold state directly (tests).
    pub fn holding(generation: u64) -> Self {
        let mut fsm = Self::idle();
        fsm.last_generation = generation;
        fsm.phase = GeniePhase::HandoffHold {
            generation,
            elapsed_ms: 0,
        };
        fsm
    }

    #[inline]
    pub const fn phase(&self) -> GeniePhase {
        self.phase
    }

    #[inline]
    pub const fn generation(&self) -> u64 {
        match self.phase {
            GeniePhase::Idle => self.last_generation,
            GeniePhase::Animating { generation, .. } | GeniePhase::HandoffHold { generation, .. } => {
                generation
            }
        }
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.phase.is_active()
    }

    #[inline]
    pub const fn target(&self) -> Option<GenieTarget> {
        self.phase.target()
    }

    #[inline]
    pub const fn u(&self) -> Option<f32> {
        self.phase.u()
    }

    #[inline]
    pub const fn velocity(&self) -> Option<f32> {
        match self.phase {
            GeniePhase::Animating { velocity, .. } => Some(velocity),
            GeniePhase::Idle | GeniePhase::HandoffHold { .. } => None,
        }
    }

    #[inline]
    pub const fn flips(&self) -> u32 {
        self.flips
    }

    #[inline]
    pub fn forward_duration(&self) -> Duration {
        self.forward_duration
    }

    #[inline]
    pub fn settled_at(&self) -> Option<Instant> {
        self.settled_at
    }

    /// Latest Dock slot rect (physical px) supplied by the most recent click, if any.
    #[inline]
    pub fn take_dock_slot_override(&mut self) -> Option<(f64, f64, f64, f64)> {
        self.dock_slot_override.take()
    }

    #[inline]
    pub fn set_dock_slot_override(&mut self, slot: Option<(f64, f64, f64, f64)>) {
        self.dock_slot_override = slot;
    }

    /// Idle -> Animating at origin u heading to target. Returns false when a session is live.
    pub fn begin(&mut self, target: GenieTarget, u: f32, duration: Duration) -> bool {
        if self.phase.is_active() {
            return false;
        }
        self.last_generation = self.last_generation.saturating_add(1);
        self.phase = GeniePhase::Animating {
            target,
            u: u.clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED),
            velocity: 0.0,
            generation: self.last_generation,
        };
        self.motion = GenieMotion::Forward;
        self.forward_duration = Duration::from_millis(u64::from(duration_ms_clamped(duration)));
        self.omega = 0.0;
        self.dock_slot_override = None;
        self.sc_restore_at = None;
        self.settled_at = None;
        true
    }

    /// In-place reversal for an Animating phase: preserves u EXACTLY, re-aims the preserved speed
    /// at new_target, bumps generation (invalidating stale finalizers) and arms the spring.
    pub fn flip(&mut self, new_target: GenieTarget, duration: Duration) -> Option<GenieFlip> {
        let GeniePhase::Animating {
            target,
            u,
            velocity,
            ..
        } = self.phase
        else {
            return None;
        };
        if new_target == target {
            return None;
        }
        let distance = new_target.u() - u;
        let speed = velocity.abs();
        let aimed = if distance.abs() <= f32::EPSILON {
            0.0
        } else {
            distance.signum() * speed
        };
        self.last_generation = self.last_generation.saturating_add(1);
        let next_generation = self.last_generation;
        self.phase = GeniePhase::Animating {
            target: new_target,
            u,
            velocity: aimed,
            generation: next_generation,
        };
        self.motion = GenieMotion::Reversal;
        self.forward_duration = Duration::from_millis(u64::from(duration_ms_clamped(duration)));
        self.omega = genie_reversal_omega(distance.abs(), self.forward_duration);
        self.flips = self.flips.saturating_add(1);
        Some(GenieFlip {
            generation: next_generation,
            u,
            velocity: aimed,
            speed,
            new_target,
        })
    }

    /// HandoffHold -> Animating { Minimized, u = 0.0, velocity = 0.0 } ("expanded in the
    /// foreground" -> collapse). Returns None outside HandoffHold.
    pub fn cancel_hold_to_minimize(&mut self, duration: Duration) -> Option<GenieFlip> {
        if !matches!(self.phase, GeniePhase::HandoffHold { .. }) {
            return None;
        }
        self.last_generation = self.last_generation.saturating_add(1);
        let next_generation = self.last_generation;
        self.forward_duration = Duration::from_millis(u64::from(duration_ms_clamped(duration)));
        self.omega = genie_reversal_omega(1.0, self.forward_duration);
        self.motion = GenieMotion::Reversal;
        self.flips = self.flips.saturating_add(1);
        self.phase = GeniePhase::Animating {
            target: GenieTarget::Minimized,
            u: GENIE_U_RESTORED,
            velocity: 0.0,
            generation: next_generation,
        };
        Some(GenieFlip {
            generation: next_generation,
            u: GENIE_U_RESTORED,
            velocity: 0.0,
            speed: 0.0,
            new_target: GenieTarget::Minimized,
        })
    }

    /// Animating { Restored, u ~= 0 } -> HandoffHold. Returns false in any other state.
    pub fn enter_hold(&mut self) -> bool {
        let GeniePhase::Animating {
            target,
            u,
            generation,
            ..
        } = self.phase
        else {
            return false;
        };
        if target != GenieTarget::Restored || u > GENIE_SETTLE_EPS_U {
            return false;
        }
        self.phase = GeniePhase::HandoffHold {
            generation,
            elapsed_ms: 0,
        };
        true
    }

    /// -> Idle (keeps the monotonic generation baseline so tokens are never reused).
    pub fn settle(&mut self, now: Instant) {
        self.phase = GeniePhase::Idle;
        self.motion = GenieMotion::Forward;
        self.omega = 0.0;
        self.dock_slot_override = None;
        self.sc_restore_at = None;
        self.settled_at = Some(now);
    }

    /// Advances one frame. No-op outside Animating (HandoffHold only accumulates elapsed_ms).
    pub fn tick(&mut self, dt: f32) -> GenieTick {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, GENIE_MAX_FRAME_DT_S)
        } else {
            0.0
        };
        match self.phase {
            GeniePhase::Idle => {
                let generation = self.last_generation;
                GenieTick {
                    target: GenieTarget::Restored,
                    u: GENIE_U_RESTORED,
                    velocity: 0.0,
                    converged: true,
                    generation,
                }
            }
            GeniePhase::HandoffHold {
                generation,
                elapsed_ms,
            } => {
                self.phase = GeniePhase::HandoffHold {
                    generation,
                    elapsed_ms: elapsed_ms.saturating_add((dt * 1000.0).round() as u32),
                };
                GenieTick {
                    target: GenieTarget::Restored,
                    u: GENIE_U_RESTORED,
                    velocity: 0.0,
                    converged: true,
                    generation,
                }
            }
            GeniePhase::Animating {
                target,
                mut u,
                mut velocity,
                generation,
            } => {
                let goal = target.u();
                let mut converged = false;
                match self.motion {
                    GenieMotion::Forward => {
                        let total = self.forward_duration.as_secs_f32().max(1.0e-3);
                        let speed = 1.0 / total;
                        let distance = goal - u;
                        let step = speed * dt;
                        if distance.abs() <= step || distance.abs() <= f32::EPSILON {
                            u = goal;
                            velocity = 0.0;
                            converged = true;
                        } else {
                            u += distance.signum() * step;
                            velocity = distance.signum() * speed;
                        }
                    }
                    GenieMotion::Reversal => {
                        let (y, v) = critically_damped_step(u - goal, velocity, self.omega, dt);
                        u = goal + y;
                        velocity = v;
                        if !(0.0..=1.0).contains(&u) {
                            // Inelastic boundary: the goal is always a boundary, so an overshoot
                            // is already at rest on it.
                            u = u.clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED);
                            velocity = 0.0;
                            converged = true;
                        } else if (u - goal).abs() < GENIE_SETTLE_EPS_U
                            && velocity.abs() < GENIE_SETTLE_EPS_V
                        {
                            u = goal;
                            velocity = 0.0;
                            converged = true;
                        }
                    }
                }
                self.phase = GeniePhase::Animating {
                    target,
                    u,
                    velocity,
                    generation,
                };
                GenieTick {
                    target,
                    u,
                    velocity,
                    converged,
                    generation,
                }
            }
        }
    }

    /// Records the instant the single SC_RESTORE was posted (drives the snapshot lockout gate).
    #[inline]
    pub fn note_sc_restore_sent(&mut self, now: Instant) {
        self.sc_restore_at = Some(now);
    }

    #[inline]
    pub fn sc_restore_sent_at(&self) -> Option<Instant> {
        self.sc_restore_at
    }

    /// (sc_restore_at, hold_complete) for the snapshot gate: hold_complete is true only once the
    /// session has settled (Idle).
    #[inline]
    pub fn snapshot_lockout(&self) -> (Option<Instant>, bool) {
        (self.sc_restore_at, !self.phase.is_active())
    }
}

// ---------------------------------------------------------------------------
// Per-HWND shared registry
// ---------------------------------------------------------------------------

/// Thread-safe map of per-HWND GenieWindowFsm shared by the UI click handler and the actor.
pub struct GenieRegistry {
    inner: Mutex<HashMap<isize, GenieWindowFsm>>,
}

impl Default for GenieRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl GenieRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<isize, GenieWindowFsm>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Read-only phase lookup (never inserts an entry).
    pub fn peek(&self, hwnd: isize) -> GeniePhase {
        self.lock()
            .get(&hwnd)
            .map_or(GeniePhase::Idle, GenieWindowFsm::phase)
    }

    #[inline]
    pub fn is_active(&self, hwnd: isize) -> bool {
        hwnd != 0 && self.peek(hwnd).is_active()
    }

    /// Runs f over the (default-inserted) FSM for hwnd.
    pub fn with<R>(&self, hwnd: isize, f: impl FnOnce(&mut GenieWindowFsm) -> R) -> R {
        f(self.lock().entry(hwnd).or_default())
    }

    /// Begins a brand-new session; false when one is already live for hwnd.
    pub fn begin_session(
        &self,
        hwnd: isize,
        target: GenieTarget,
        u: f32,
        duration: Duration,
    ) -> bool {
        self.with(hwnd, |f| f.begin(target, u, duration))
    }

    /// Click reversal request: Animating flips target in place, HandoffHold collapses toward
    /// Minimized from u = 0. Idle yields None (caller falls through to the Win32 decision).
    pub fn request_flip(
        &self,
        hwnd: isize,
        flip_duration: Duration,
        dock_slot: Option<(f64, f64, f64, f64)>,
    ) -> Option<GenieFlip> {
        self.with(hwnd, |f| {
            f.set_dock_slot_override(dock_slot);
            match f.phase() {
                GeniePhase::Animating { target, .. } => f.flip(target.flipped(), flip_duration),
                GeniePhase::HandoffHold { .. } => f.cancel_hold_to_minimize(flip_duration),
                GeniePhase::Idle => None,
            }
        })
    }

    pub fn tick(&self, hwnd: isize, dt: f32) -> GenieTick {
        self.with(hwnd, |f| f.tick(dt))
    }

    pub fn enter_hold(&self, hwnd: isize) -> bool {
        self.with(hwnd, |f| f.enter_hold())
    }

    /// Settles the session iff generation is still current; returns true once the entry is Idle.
    pub fn settle_if_unchanged(&self, hwnd: isize, generation: u64, now: Instant) -> bool {
        self.with(hwnd, |f| {
            if f.is_active() && f.generation() != generation {
                return false;
            }
            f.settle(now);
            true
        })
    }

    pub fn settle(&self, hwnd: isize, now: Instant) {
        self.with(hwnd, |f| f.settle(now));
    }

    pub fn note_sc_restore_sent(&self, hwnd: isize, now: Instant) {
        self.with(hwnd, |f| f.note_sc_restore_sent(now));
    }

    pub fn take_dock_slot_override(&self, hwnd: isize) -> Option<(f64, f64, f64, f64)> {
        self.with(hwnd, GenieWindowFsm::take_dock_slot_override)
    }

    pub fn active_hwnds(&self) -> Vec<isize> {
        self.lock()
            .iter()
            .filter(|(_, f)| f.is_active())
            .map(|(&h, _)| h)
            .collect()
    }

    /// Drops Idle entries settled before now - idle_grace. Returns the number removed.
    pub fn prune(&self, now: Instant, idle_grace: Duration) -> usize {
        let mut guard = self.lock();
        let before = guard.len();
        guard.retain(|_, f| {
            if f.is_active() {
                return true;
            }
            f.settled_at()
                .is_none_or(|t| now.saturating_duration_since(t) < idle_grace)
        });
        before - guard.len()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

static GLOBAL_GENIE_REGISTRY: OnceLock<Arc<GenieRegistry>> = OnceLock::new();

/// Process-wide Genie FSM registry.
pub fn global_genie_registry() -> &'static Arc<GenieRegistry> {
    GLOBAL_GENIE_REGISTRY.get_or_init(|| Arc::new(GenieRegistry::new()))
}

// ---------------------------------------------------------------------------
// Dock click intent resolution & bounce filter
// ---------------------------------------------------------------------------

/// Outcome of consulting the FSM for a Dock icon click before any Win32 probe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GenieClickIntent {
    /// No live session for any hwnd: fall through to the PointerDown Win32 decision.
    Idle,
    /// In-flight sheet reversed in place (u and speed preserved, generation bumped).
    Reversed(GenieFlip),
    /// HandoffHold cancelled: the sheet collapses toward Minimized from u = 0.
    HoldCancelled(GenieFlip),
}

impl GenieClickIntent {
    #[inline]
    pub const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }

    #[inline]
    pub const fn flip(self) -> Option<GenieFlip> {
        match self {
            Self::Idle => None,
            Self::Reversed(f) | Self::HoldCancelled(f) => Some(f),
        }
    }
}

/// Resolves a Dock icon click against the registry for the first hwnd with a live session.
/// minimize_duration / unminimize_duration select the reversal leg for the NEW direction.
pub fn resolve_dock_click_genie_intent(
    registry: &GenieRegistry,
    hwnds: &[isize],
    minimize_duration: Duration,
    unminimize_duration: Duration,
    dock_slot: Option<(f64, f64, f64, f64)>,
) -> GenieClickIntent {
    for &hwnd in hwnds {
        if hwnd == 0 {
            continue;
        }
        let phase = registry.peek(hwnd);
        let new_target = match phase {
            GeniePhase::Idle => continue,
            GeniePhase::Animating { target, .. } => target.flipped(),
            GeniePhase::HandoffHold { .. } => GenieTarget::Minimized,
        };
        let flip_duration = if new_target == GenieTarget::Minimized {
            minimize_duration
        } else {
            unminimize_duration
        };
        let flipped = registry.request_flip(hwnd, flip_duration, dock_slot);
        return match (phase, flipped) {
            (GeniePhase::HandoffHold { .. }, Some(f)) => GenieClickIntent::HoldCancelled(f),
            (_, Some(f)) => GenieClickIntent::Reversed(f),
            (_, None) => GenieClickIntent::Idle,
        };
    }
    GenieClickIntent::Idle
}

/// Filters hardware micro-switch double-click bounce (< DOCK_CLICK_BOUNCE_FILTER_MS per key).
#[derive(Debug, Default)]
pub struct GenieClickBounceFilter {
    last_accepted: HashMap<String, Instant>,
}

impl GenieClickBounceFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns false when the same key was accepted less than the bounce window ago.
    pub fn accept(&mut self, key: &str, now: Instant) -> bool {
        if let Some(last) = self.last_accepted.get(key)
            && now.saturating_duration_since(*last)
                < Duration::from_millis(DOCK_CLICK_BOUNCE_FILTER_MS)
        {
            return false;
        }
        self.last_accepted.insert(key.to_string(), now);
        true
    }

    pub fn forget(&mut self, key: &str) {
        self.last_accepted.remove(key);
    }

    pub fn prune(&mut self, now: Instant, max_age: Duration) {
        self.last_accepted
            .retain(|_, t| now.saturating_duration_since(*t) < max_age);
    }
}

static GLOBAL_GENIE_CLICK_BOUNCE_FILTER: OnceLock<Mutex<GenieClickBounceFilter>> = OnceLock::new();

fn global_genie_click_bounce_filter() -> &'static Mutex<GenieClickBounceFilter> {
    GLOBAL_GENIE_CLICK_BOUNCE_FILTER.get_or_init(|| Mutex::new(GenieClickBounceFilter::new()))
}

/// Process-wide bounce filter: false when the same Dock key was accepted < 45 ms ago.
pub fn global_genie_click_bounce_filter_accept(key: &str, now: Instant) -> bool {
    global_genie_click_bounce_filter()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .accept(key, now)
}

// ---------------------------------------------------------------------------
// Four-fold snapshot integrity gate
// ---------------------------------------------------------------------------

/// Verdict of the snapshot integrity gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotVerdict {
    Accept,
    /// Gate 1: IsIconic(hwnd) is true.
    RejectIconic,
    /// Gate 1: DWMWA_EXTENDED_FRAME_BOUNDS width or height <= SNAPSHOT_MIN_FRAME_PX (160x28 stub).
    RejectStubSize,
    /// Gate 2: SC_RESTORE posted < SC_RESTORE_PRINTWINDOW_LOCKOUT_MS ago and hold not complete.
    RejectRestoreLockout,
    /// Gate 3 precondition: buffer length does not match width x height x 4.
    RejectMalformed,
    /// Gate 3: >= 92 % of body samples are pure black (opaque) or fully transparent.
    RejectDeadPixels,
}

impl SnapshotVerdict {
    #[inline]
    pub const fn is_valid(self) -> bool {
        matches!(self, Self::Accept)
    }
}

/// Live facts probed once per gate evaluation (pure so the gate is unit-testable).
#[derive(Debug, Clone, Copy)]
pub struct WindowSnapshotProbe {
    pub is_iconic: bool,
    pub frame_w_px: i32,
    pub frame_h_px: i32,
    pub sc_restore_sent_at: Option<Instant>,
    pub hold_complete: bool,
}

impl WindowSnapshotProbe {
    /// Probe of a healthy, fully-restored window with no recent SC_RESTORE.
    pub fn healthy(frame_w_px: i32, frame_h_px: i32) -> Self {
        Self {
            is_iconic: false,
            frame_w_px,
            frame_h_px,
            sc_restore_sent_at: None,
            hold_complete: true,
        }
    }
}

#[inline]
fn is_dead_pixel(bgra: &[u8]) -> bool {
    // Pure black (R < 3, G < 3, B < 3, A > 0) or fully transparent (A == 0).
    let [b, g, r, a] = [bgra[0], bgra[1], bgra[2], bgra[3]];
    a == 0 || (r < 3 && g < 3 && b < 3)
}

/// Counts (dead, total) samples on a SNAPSHOT_PROBE_GRID x SNAPSHOT_PROBE_GRID lattice over the
/// image, skipping samples inside the top-left stub exclusion rectangle. physical_w_px is the
/// window's physical width the image was captured from (<= 1:1 when downscaled to 1280 px).
pub fn window_snapshot_dead_sample_counts(
    width: u32,
    height: u32,
    physical_w_px: i32,
    bgra: &[u8],
) -> (u64, u64) {
    if width == 0 || height == 0 || bgra.len() != width as usize * height as usize * 4 {
        return (1, 1);
    }
    let scale = if physical_w_px > 0 {
        (width as f64 / physical_w_px as f64).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let excl_w = SNAPSHOT_STUB_EXCLUDE_W_PX as f64 * scale;
    let excl_h = SNAPSHOT_STUB_EXCLUDE_H_PX as f64 * scale;
    let grid = SNAPSHOT_PROBE_GRID;
    let mut dead = 0u64;
    let mut total = 0u64;
    for gy in 0..grid {
        let y = (((gy as f64 + 0.5) * height as f64) / grid as f64).floor() as u32;
        for gx in 0..grid {
            let x = (((gx as f64 + 0.5) * width as f64) / grid as f64).floor() as u32;
            if (x as f64) < excl_w && (y as f64) < excl_h {
                continue;
            }
            let idx = (y as usize * width as usize + x as usize) * 4;
            total += 1;
            if is_dead_pixel(&bgra[idx..idx + 4]) {
                dead += 1;
            }
        }
    }
    if total == 0 {
        (1, 1)
    } else {
        (dead, total)
    }
}

/// Gate 3: true when >= SNAPSHOT_DEAD_RATIO_PCT % of body samples are dead.
pub fn window_snapshot_body_is_dead(
    width: u32,
    height: u32,
    physical_w_px: i32,
    bgra: &[u8],
) -> bool {
    let (dead, total) = window_snapshot_dead_sample_counts(width, height, physical_w_px, bgra);
    dead * 100 >= total * SNAPSHOT_DEAD_RATIO_PCT
}

/// Pure four-fold gate over a probed window and a candidate snapshot.
pub fn evaluate_window_snapshot(
    probe: &WindowSnapshotProbe,
    snapshot: &WindowBgraSnapshot,
    now: Instant,
) -> SnapshotVerdict {
    // Gate 1: window must be non-iconic with a real-sized extended frame (not the 160x28 stub).
    if probe.is_iconic {
        return SnapshotVerdict::RejectIconic;
    }
    if probe.frame_w_px <= SNAPSHOT_MIN_FRAME_PX
        || probe.frame_h_px <= SNAPSHOT_MIN_FRAME_PX
        || snapshot.w_px <= SNAPSHOT_MIN_FRAME_PX
        || snapshot.h_px <= SNAPSHOT_MIN_FRAME_PX
    {
        return SnapshotVerdict::RejectStubSize;
    }
    // Gate 2: never let a sync capture race the post-SC_RESTORE repaint gap.
    if let Some(sent_at) = probe.sc_restore_sent_at
        && !probe.hold_complete
        && now.saturating_duration_since(sent_at)
            < Duration::from_millis(SC_RESTORE_PRINTWINDOW_LOCKOUT_MS)
    {
        return SnapshotVerdict::RejectRestoreLockout;
    }
    // Gate 3: dead (black / transparent) body = transition black frame or minimized stub.
    if snapshot.width == 0
        || snapshot.height == 0
        || snapshot.bgra.len() != snapshot.width as usize * snapshot.height as usize * 4
    {
        return SnapshotVerdict::RejectMalformed;
    }
    if window_snapshot_body_is_dead(
        snapshot.width,
        snapshot.height,
        snapshot.w_px,
        &snapshot.bgra,
    ) {
        return SnapshotVerdict::RejectDeadPixels;
    }
    SnapshotVerdict::Accept
}

/// Probes live Win32 facts (IsIconic, DWMWA_EXTENDED_FRAME_BOUNDS) and the FSM lockout state.
pub fn probe_window_for_snapshot(hwnd: isize, registry: &GenieRegistry) -> WindowSnapshotProbe {
    let (sc_restore_sent_at, mut hold_complete) =
        registry.with(hwnd, |f| f.snapshot_lockout());
    let (is_iconic, frame_w_px, frame_h_px) = if hwnd == 0 || !is_live_window(hwnd) {
        (true, 0, 0)
    } else {
        let h = HWND(hwnd as *mut c_void);
        let iconic = unsafe { IsIconic(h) }.as_bool();
        let mut rc = RECT::default();
        let ok = unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rc as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if ok {
            (iconic, rc.right - rc.left, rc.bottom - rc.top)
        } else {
            (iconic, 0, 0)
        }
    };
    if is_iconic {
        // An iconic window has by definition not completed any hold.
        hold_complete = false;
    }
    WindowSnapshotProbe {
        is_iconic,
        frame_w_px,
        frame_h_px,
        sc_restore_sent_at,
        hold_complete,
    }
}

/// Four-fold snapshot gate against an explicit registry.
pub fn is_valid_window_snapshot_with(
    registry: &GenieRegistry,
    hwnd: isize,
    snapshot: &WindowBgraSnapshot,
) -> SnapshotVerdict {
    let now = Instant::now();
    evaluate_window_snapshot(&probe_window_for_snapshot(hwnd, registry), snapshot, now)
}

/// Four-fold snapshot gate against the process-wide registry (IsIconic, extended frame size,
/// SC_RESTORE lockout, dead-body pixel probe). Only Accept may overwrite last_valid_snapshot.
pub fn is_valid_window_snapshot(hwnd: isize, snapshot: &WindowBgraSnapshot) -> bool {
    is_valid_window_snapshot_with(global_genie_registry(), hwnd, snapshot).is_valid()
}

// ---------------------------------------------------------------------------
// Exactly-once Win32 handoff commit planner (generation-tagged)
// ---------------------------------------------------------------------------

/// How the real window is kept invisible while the sheet flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieCloakPath {
    /// Path A: the real window sits at LWA_ALPHA = 1 for the whole session (zero SC calls mid-flight).
    LayeredAlpha,
    /// Path B: UpdateLayeredWindow / UIPI windows that cannot be cloaked.
    Uncloakable,
}

/// Win32 side effects the session may emit, strictly at commit / convergence points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieWin32Command {
    /// Path A session start: cloak at LWA_ALPHA = 1 (zero flash while iconic).
    CloakWindow,
    /// Path B minimize right after Frame 0: single SC_MINIMIZE to the primary only.
    MinimizePrimaryNow,
    /// Path A restore commit at u <= GENIE_RESTORE_COMMIT_U: single non-blocking SC_RESTORE.
    CommitRestore,
    /// Path B HandoffHold cancelled toward Minimized: SC_MINIMIZE before the sheet shrinks.
    MinimizePrimaryLeavingHold,
    /// Path A converged at u = 1: SC_MINIMIZE group (if non-iconic) + wait iconic + uncloak (no focus).
    PathASettleMinimized,
    /// Path A converged at u = 0: uncloak (LWA_ALPHA = 255) + foreground activation.
    PathASettleRestored,
    /// Path B converged at u = 1: SC_MINIMIZE group (if non-iconic) + wait iconic.
    PathBSettleMinimized,
    /// Path B converged at u = 0: enter HandoffHold (single SC_RESTORE under the opaque cover).
    PathBSettleRestored,
}

impl GenieWin32Command {
    /// Commands that may post SC_MINIMIZE (exactly once each).
    #[inline]
    pub const fn may_minimize(self) -> bool {
        matches!(
            self,
            Self::MinimizePrimaryNow
                | Self::MinimizePrimaryLeavingHold
                | Self::PathASettleMinimized
                | Self::PathBSettleMinimized
        )
    }

    /// Commands that may post SC_RESTORE (exactly once each).
    #[inline]
    pub const fn may_restore(self) -> bool {
        matches!(
            self,
            Self::CommitRestore | Self::PathASettleRestored | Self::PathBSettleRestored
        )
    }
}

/// Generation-tagged deferred finalize: resolves to its command only while generation is current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenieDeferredCommand {
    pub generation: u64,
    pub command: GenieWin32Command,
}

impl GenieDeferredCommand {
    #[inline]
    pub const fn new(generation: u64, command: GenieWin32Command) -> Self {
        Self { generation, command }
    }

    #[inline]
    pub const fn is_stale(self, current_generation: u64) -> bool {
        self.generation != current_generation
    }

    /// Some(command) iff current_generation matches; None short-circuits the stale callback.
    #[inline]
    pub const fn resolve(self, current_generation: u64) -> Option<GenieWin32Command> {
        if self.is_stale(current_generation) {
            None
        } else {
            Some(self.command)
        }
    }
}

/// Controller belief about the real window's Win32 state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenieHandoffFlags {
    pub is_iconic: bool,
    pub restore_committed: bool,
}

/// Pure planner deciding WHICH Win32 commands fire WHEN, with exactly-once semantics per
/// generation. Mid-flight reversals emit zero SC commands for Path A; Path B emits SC_MINIMIZE
/// only when a cancelled hold would otherwise expose the restored window.
#[derive(Debug, Clone)]
pub struct GenieHandoffPlanner {
    path: GenieCloakPath,
    flags: GenieHandoffFlags,
    generation: u64,
    deferred: Option<GenieDeferredCommand>,
}

impl GenieHandoffPlanner {
    pub fn new(
        path: GenieCloakPath,
        is_iconic: bool,
        generation: u64,
        target: GenieTarget,
    ) -> Self {
        Self {
            path,
            flags: GenieHandoffFlags {
                is_iconic,
                restore_committed: !is_iconic,
            },
            generation,
            deferred: Some(GenieDeferredCommand::new(
                generation,
                Self::finalize_command_for(path, target),
            )),
        }
    }

    /// Convergence command for (path, target).
    #[inline]
    pub const fn finalize_command_for(
        path: GenieCloakPath,
        target: GenieTarget,
    ) -> GenieWin32Command {
        match (path, target) {
            (GenieCloakPath::LayeredAlpha, GenieTarget::Minimized) => {
                GenieWin32Command::PathASettleMinimized
            }
            (GenieCloakPath::LayeredAlpha, GenieTarget::Restored) => {
                GenieWin32Command::PathASettleRestored
            }
            (GenieCloakPath::Uncloakable, GenieTarget::Minimized) => {
                GenieWin32Command::PathBSettleMinimized
            }
            (GenieCloakPath::Uncloakable, GenieTarget::Restored) => {
                GenieWin32Command::PathBSettleRestored
            }
        }
    }

    #[inline]
    pub const fn path(&self) -> GenieCloakPath {
        self.path
    }

    #[inline]
    pub const fn flags(&self) -> GenieHandoffFlags {
        self.flags
    }

    #[inline]
    pub fn set_iconic(&mut self, is_iconic: bool) {
        self.flags.is_iconic = is_iconic;
    }

    #[inline]
    pub fn set_restore_committed(&mut self, committed: bool) {
        self.flags.restore_committed = committed;
    }

    #[inline]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    pub const fn deferred(&self) -> Option<GenieDeferredCommand> {
        self.deferred
    }

    fn rearm(&mut self, generation: u64, target: GenieTarget) {
        self.generation = generation;
        self.flags.restore_committed = false;
        self.deferred = Some(GenieDeferredCommand::new(
            generation,
            Self::finalize_command_for(self.path, target),
        ));
    }

    fn apply(&mut self, command: GenieWin32Command) {
        if command.may_minimize() {
            self.flags.is_iconic = true;
            self.flags.restore_committed = false;
        } else if command.may_restore() {
            self.flags.is_iconic = false;
            self.flags.restore_committed = true;
        }
    }

    /// Session start (before Frame 0).
    pub fn on_session_start(&mut self) -> Vec<GenieWin32Command> {
        match self.path {
            GenieCloakPath::LayeredAlpha => vec![GenieWin32Command::CloakWindow],
            GenieCloakPath::Uncloakable => Vec::new(),
        }
    }

    /// Right after Frame 0 is on screen (Path B minimize hides the primary under the cover).
    pub fn on_after_frame0(&mut self, target: GenieTarget, u: f32) -> Vec<GenieWin32Command> {
        if self.path == GenieCloakPath::Uncloakable
            && target == GenieTarget::Minimized
            && u <= GENIE_SETTLE_EPS_U
            && !self.flags.is_iconic
        {
            self.apply(GenieWin32Command::MinimizePrimaryNow);
            return vec![GenieWin32Command::MinimizePrimaryNow];
        }
        Vec::new()
    }

    /// Per-frame planning over an integrated tick. prev_phase detects a cancelled HandoffHold.
    pub fn on_tick(&mut self, tick: &GenieTick, prev_phase: GeniePhase) -> Vec<GenieWin32Command> {
        let mut out = Vec::new();
        if matches!(prev_phase, GeniePhase::HandoffHold { .. })
            && self.path == GenieCloakPath::Uncloakable
            && !self.flags.is_iconic
        {
            self.apply(GenieWin32Command::MinimizePrimaryLeavingHold);
            out.push(GenieWin32Command::MinimizePrimaryLeavingHold);
        }
        if tick.generation != self.generation {
            self.rearm(tick.generation, tick.target);
        }
        if self.path == GenieCloakPath::LayeredAlpha
            && tick.target == GenieTarget::Restored
            && !self.flags.restore_committed
            && self.flags.is_iconic
            && tick.u <= GENIE_RESTORE_COMMIT_U
        {
            self.apply(GenieWin32Command::CommitRestore);
            out.push(GenieWin32Command::CommitRestore);
        }
        if tick.converged
            && let Some(deferred) = self.deferred.take()
            && let Some(command) = deferred.resolve(tick.generation)
        {
            self.apply(command);
            out.push(command);
        }
        out
    }

    /// Re-arms the deferred finalize after a finalize already executed but the generation moved on
    /// during its blocking Win32 work (the sheet keeps flying toward the new target).
    pub fn on_reopened(&mut self, generation: u64, target: GenieTarget, is_iconic_now: bool) {
        self.flags.is_iconic = is_iconic_now;
        self.rearm(generation, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN_MS: Duration = Duration::from_millis(495);
    const UNMIN_MS: Duration = Duration::from_millis(497);
    const FRAME: f32 = 1.0 / 60.0;

    // -----------------------------------------------------------------------
    // FSM core
    // -----------------------------------------------------------------------

    #[test]
    fn flip_preserves_u_and_speed_bumps_generation_and_aims_at_new_target() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
        let gen_before = fsm.generation();
        let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).expect("flip");
        assert_eq!(flip.generation, gen_before + 1);
        assert!((flip.u - 0.62).abs() < 1e-6, "u must be preserved exactly");
        assert!((flip.speed - 1.0 / 0.495).abs() < 1e-4, "speed must be preserved");
        assert!(flip.velocity < 0.0, "velocity re-aimed toward Restored(0.0)");
        assert_eq!(flip.new_target, GenieTarget::Restored);
        assert_eq!(fsm.flips(), 1);
        assert!(fsm.flip(GenieTarget::Restored, UNMIN_MS).is_none(), "same target is a no-op");
        assert_eq!(fsm.flips(), 1);
    }

    #[test]
    fn forward_leg_is_linear_over_configured_duration_and_matches_legacy_wall_clock() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut t = 0.0f32;
        let mut guard = 0;
        while !fsm.tick(FRAME).converged {
            t += FRAME;
            guard += 1;
            assert!(guard < 120);
        }
        assert!((t - 0.495).abs() < FRAME + 1e-3, "converged at {t}");
        let GeniePhase::Animating { u, velocity, .. } = fsm.phase() else {
            panic!("animating")
        };
        assert_eq!(u, 1.0);
        assert_eq!(velocity, 0.0);
    }

    #[test]
    fn reversal_from_minimize_at_062_moves_back_smoothly_without_jumping_to_either_end() {
        // Scenario 1: minimize started at u = 0.0, 150 ms in (u = 0.62) the user clicks again.
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
        let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).expect("flip");
        assert_eq!(flip.new_target, GenieTarget::Restored);
        let mut prev = flip.u;
        let mut first = true;
        let mut elapsed = 0.0f32;
        let mut converged_at = None;
        for _ in 0..240 {
            let t = fsm.tick(FRAME);
            assert_eq!(t.target, GenieTarget::Restored);
            assert_eq!(t.generation, flip.generation);
            if first {
                assert!(t.u < 0.62, "next frame must strictly decrease from 0.62, got {}", t.u);
                assert!((t.u - 0.62).abs() < 0.08, "no snap: |next_u - 0.62| = {}", (t.u - 0.62).abs());
                first = false;
            }
            assert!(t.u <= prev + 1e-6, "monotonic toward 0.0: {prev} -> {}", t.u);
            assert!(t.u > 0.0 - 1e-6 && t.u < 1.0, "never jumps to 0.0 or 1.0 mid-flight: {}", t.u);
            prev = t.u;
            elapsed += FRAME;
            if t.converged {
                converged_at = Some(elapsed);
                break;
            }
        }
        let at = converged_at.expect("must converge");
        assert!(at < 0.497, "reversal for 62 % completes within the forward unminimize duration: {at}");
        assert_eq!(fsm.u(), Some(0.0));
    }

    #[test]
    fn reversal_from_restore_at_086_grows_back_to_one_even_if_is_iconic_already_false() {
        // Scenario 2: restore started at u = 1.0, 120 ms in (u = 0.86) the user clicks again.
        // (IsIconic is already false here; the FSM never consults it.)
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
        let flip = fsm.flip(GenieTarget::Minimized, MIN_MS).expect("flip");
        assert_eq!(flip.new_target, GenieTarget::Minimized);
        let mut prev = flip.u;
        let mut first = true;
        let mut elapsed = 0.0f32;
        let mut converged_at = None;
        let mut visual_at = None;
        for _ in 0..120 {
            let t = fsm.tick(FRAME);
            if first {
                assert!(t.u > 0.86, "next frame must strictly increase from 0.86, got {}", t.u);
                assert!((t.u - 0.86).abs() < 0.08, "no snap: |next_u - 0.86| = {}", (t.u - 0.86).abs());
                first = false;
            }
            assert!(t.u >= prev - 1e-6, "monotonic toward 1.0: {prev} -> {}", t.u);
            assert!(t.u > 0.0 + 1e-6 && t.u < 1.0 + 1e-6, "never replays from u = 0.0: {}", t.u);
            prev = t.u;
            elapsed += FRAME;
            if visual_at.is_none() && t.u >= 0.86 + 0.14 * 0.99 {
                visual_at = Some(elapsed);
            }
            if t.converged {
                converged_at = Some(elapsed);
                break;
            }
        }
        // Analytic 99 %-settle for a 14 % distance is 69 ms (< 80 ms by design); at 60 Hz that
        // quantizes to <= 5 frames (83 ms) and at 120 Hz+ it lands inside 80 ms.
        assert_eq!(genie_reversal_settle_duration(0.14, MIN_MS).as_millis(), 69);
        let visual = visual_at.expect("visually settles");
        assert!(visual <= 5.0 * FRAME + 1e-6, "12 % snap-back lands within 5 frames @60Hz: {visual}");
        let at = converged_at.expect("must converge");
        assert!(at <= 0.120, "epsilon convergence trails the visual settle slightly: {at}");
        assert_eq!(fsm.u(), Some(1.0));
    }

    #[test]
    fn reversal_is_monotonic_from_first_frame_at_60_120_144_and_240_hz() {
        for dt in [1.0 / 60.0, 1.0 / 120.0, 1.0 / 144.0, 1.0 / 240.0] {
            let mut a = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
            a.flip(GenieTarget::Restored, UNMIN_MS);
            let t = a.tick(dt);
            assert!(t.u < 0.62 && (t.u - 0.62).abs() < 0.08, "dt={dt}: {}", t.u);
            let mut b = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
            b.flip(GenieTarget::Minimized, MIN_MS);
            let t = b.tick(dt);
            assert!(t.u > 0.86 && (t.u - 0.86).abs() < 0.08, "dt={dt}: {}", t.u);
        }
        // At 30 Hz one frame simply covers more ground, but the direction is still immediate.
        let mut a = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
        a.flip(GenieTarget::Restored, UNMIN_MS);
        assert!(a.tick(1.0 / 30.0).u < 0.62);
        let mut b = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
        b.flip(GenieTarget::Minimized, MIN_MS);
        assert!(b.tick(1.0 / 30.0).u > 0.86);
    }

    #[test]
    fn double_reversal_preserves_position_and_speed_again() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.40, 1.0 / 0.495, MIN_MS);
        fsm.flip(GenieTarget::Restored, UNMIN_MS);
        for _ in 0..6 {
            fsm.tick(FRAME);
        }
        let GeniePhase::Animating {
            target: _,
            u,
            velocity,
            generation,
        } = fsm.phase()
        else {
            panic!("animating")
        };
        assert!(u < 0.40);
        let flip = fsm.flip(GenieTarget::Minimized, MIN_MS).expect("second flip");
        assert_eq!(flip.generation, generation + 1);
        assert!((flip.u - u).abs() < 1e-6);
        assert!((flip.speed - velocity.abs()).abs() < 1e-5);
        assert!(flip.velocity > 0.0);
        let t = fsm.tick(FRAME);
        assert!(t.u > u, "second reversal heads back toward 1.0 from the exact u");
    }

    #[test]
    fn hold_cancel_starts_a_minimize_from_zero_with_zero_velocity_and_new_generation() {
        let mut fsm = GenieWindowFsm::holding(7);
        assert!(fsm.flip(GenieTarget::Minimized, MIN_MS).is_none(), "flip only in Animating");
        let flip = fsm.cancel_hold_to_minimize(MIN_MS).expect("cancel");
        assert_eq!(flip.generation, 8);
        assert_eq!(flip.u, 0.0);
        assert_eq!(flip.speed, 0.0);
        assert_eq!(flip.new_target, GenieTarget::Minimized);
        assert_eq!(
            fsm.phase(),
            GeniePhase::Animating {
                target: GenieTarget::Minimized,
                u: 0.0,
                velocity: 0.0,
                generation: 8
            }
        );
        let mut guard = 0;
        while !fsm.tick(FRAME).converged {
            guard += 1;
            assert!(guard < 240);
        }
        assert_eq!(fsm.u(), Some(1.0));
    }

    #[test]
    fn enter_hold_requires_restored_at_zero_and_settle_keeps_generation_monotonic() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        assert!(!fsm.enter_hold(), "Minimized target never holds");
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.30, -1.0, UNMIN_MS);
        assert!(!fsm.enter_hold(), "u > epsilon never holds");
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.001, 0.0, UNMIN_MS);
        assert!(fsm.enter_hold());
        assert_eq!(fsm.phase(), GeniePhase::HandoffHold { generation: 1, elapsed_ms: 0 });
        let t = fsm.tick(0.016);
        assert!(t.converged && t.u == 0.0 && t.target == GenieTarget::Restored);
        assert_eq!(fsm.phase(), GeniePhase::HandoffHold { generation: 1, elapsed_ms: 16 });
        let now = Instant::now();
        fsm.settle(now);
        assert_eq!(fsm.phase(), GeniePhase::Idle);
        assert_eq!(fsm.generation(), 1, "generation baseline survives settle");
        assert!(fsm.begin(GenieTarget::Minimized, 0.0, MIN_MS));
        assert_eq!(fsm.generation(), 2, "tokens are never reused");
        assert!(!fsm.begin(GenieTarget::Restored, 1.0, UNMIN_MS), "no re-begin while live");
    }

    #[test]
    fn critically_damped_step_matches_closed_form_and_never_overshoots_from_rest() {
        let (y, v) = critically_damped_step(1.0, 0.0, 20.0, 0.05);
        let tau = 1.0f32;
        assert!((y - (1.0 + tau) * (-tau).exp()).abs() < 1e-5);
        assert!(
            (v - (-(20.0f32 * tau) * (-tau).exp())).abs() < 1e-4,
            "v = -w^2 t e^-wt from rest"
        );
        assert!(y > 0.0 && v < 0.0);
        assert_eq!(critically_damped_step(0.3, 1.0, 0.0, 0.01), (0.3, 1.0));
        assert_eq!(critically_damped_step(0.3, 1.0, 20.0, 0.0), (0.3, 1.0));
    }

    #[test]
    fn reversal_settle_duration_scales_with_distance_and_clamps_to_min_and_forward() {
        assert_eq!(
            genie_reversal_settle_duration(0.10, UNMIN_MS),
            Duration::from_millis(GENIE_REVERSAL_MIN_SETTLE_MS as u64)
        );
        assert_eq!(genie_reversal_settle_duration(0.14, UNMIN_MS), Duration::from_millis(70));
        assert_eq!(
            genie_reversal_settle_duration(0.5, MIN_MS),
            Duration::from_millis(248)
        );
        assert_eq!(genie_reversal_settle_duration(1.0, MIN_MS), MIN_MS);
        assert_eq!(genie_reversal_settle_duration(2.0, MIN_MS), MIN_MS);
        assert!(genie_reversal_omega(0.14, UNMIN_MS) > genie_reversal_omega(1.0, UNMIN_MS));
    }

    // -----------------------------------------------------------------------
    // Registry & click intent
    // -----------------------------------------------------------------------

    #[test]
    fn registry_flip_inverts_target_and_returns_generation_tagged_intent() {
        let registry = GenieRegistry::new();
        assert!(!registry.is_active(100));
        assert_eq!(resolve_dock_click_genie_intent(&registry, &[100], MIN_MS, UNMIN_MS, None), GenieClickIntent::Idle);
        assert!(registry.begin_session(100, GenieTarget::Minimized, 0.0, MIN_MS));
        assert!(!registry.begin_session(100, GenieTarget::Restored, 1.0, UNMIN_MS));
        let slot = (10.0, 20.0, 30.0, 40.0);
        let intent = resolve_dock_click_genie_intent(&registry, &[0, 100], MIN_MS, UNMIN_MS, Some(slot));
        let GenieClickIntent::Reversed(flip) = intent else {
            panic!("expected reversal, got {intent:?}")
        };
        assert_eq!(flip.new_target, GenieTarget::Restored);
        assert_eq!(flip.generation, 2);
        assert_eq!(registry.take_dock_slot_override(100), Some(slot));
        assert_eq!(registry.take_dock_slot_override(100), None);
        let intent = resolve_dock_click_genie_intent(&registry, &[100], MIN_MS, UNMIN_MS, None);
        assert!(matches!(intent, GenieClickIntent::Reversed(f) if f.new_target == GenieTarget::Minimized && f.generation == 3));
    }

    #[test]
    fn registry_click_during_hold_cancels_into_minimize() {
        let registry = GenieRegistry::new();
        registry.with(55, |f| *f = GenieWindowFsm::holding(4));
        let intent = resolve_dock_click_genie_intent(&registry, &[55], MIN_MS, UNMIN_MS, None);
        assert!(matches!(intent, GenieClickIntent::HoldCancelled(f) if f.new_target == GenieTarget::Minimized && f.generation == 5));
        assert_eq!(registry.peek(55).target(), Some(GenieTarget::Minimized));
    }

    #[test]
    fn registry_settle_if_unchanged_rejects_stale_generation_and_prunes_idle() {
        let registry = GenieRegistry::new();
        let now = Instant::now();
        registry.begin_session(9, GenieTarget::Minimized, 0.0, MIN_MS);
        let tick = registry.tick(9, 0.5);
        assert_eq!(tick.generation, 1);
        registry.request_flip(9, UNMIN_MS, None);
        assert!(!registry.settle_if_unchanged(9, 1, now), "gen 1 finalizer must be ignored");
        assert!(registry.is_active(9));
        assert!(registry.settle_if_unchanged(9, 2, now));
        assert!(!registry.is_active(9));
        assert_eq!(registry.active_hwnds(), Vec::<isize>::new());
        assert_eq!(registry.prune(now + Duration::from_secs(1), Duration::from_millis(500)), 1);
        assert_eq!(registry.peek(9), GeniePhase::Idle);
    }

    #[test]
    fn bounce_filter_drops_sub_45ms_repeats_per_key() {
        let mut filter = GenieClickBounceFilter::new();
        let t0 = Instant::now();
        assert!(filter.accept("app", t0));
        assert!(!filter.accept("app", t0 + Duration::from_millis(20)));
        assert!(!filter.accept("app", t0 + Duration::from_millis(44)));
        assert!(filter.accept("app", t0 + Duration::from_millis(45)));
        assert!(filter.accept("other", t0 + Duration::from_millis(1)), "per-key");
    }

    // -----------------------------------------------------------------------
    // Snapshot gate
    // -----------------------------------------------------------------------

    fn snap(w: u32, h: u32, fill: [u8; 4]) -> WindowBgraSnapshot {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            bgra.extend_from_slice(&fill);
        }
        WindowBgraSnapshot {
            bgra,
            width: w,
            height: h,
            x_px: 0,
            y_px: 0,
            w_px: w as i32,
            h_px: h as i32,
            pid: 0,
            is_maximized: false,
            seq: 1,
        }
    }

    #[test]
    fn black_frame_with_top_left_white_stub_is_rejected_and_keeps_old_texture() {
        // 800x900 all black; only (0..160, 0..28) is pure white (minimized titlebar stub).
        let mut s = snap(800, 900, [0, 0, 0, 255]);
        for y in 0..28usize {
            for x in 0..160usize {
                let i = (y * 800 + x) * 4;
                s.bgra[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let probe = WindowSnapshotProbe::healthy(800, 900);
        assert_eq!(evaluate_window_snapshot(&probe, &s, Instant::now()), SnapshotVerdict::RejectDeadPixels);
        assert!(window_snapshot_body_is_dead(800, 900, 800, &s.bgra));
        let (dead, total) = window_snapshot_dead_sample_counts(800, 900, 800, &s.bgra);
        // 16x16 lattice on 800x900: x samples 25,75,125,175,225 fall inside the 240 px exclusion
        // for the single y sample 28 (< 50) -> 5 excluded, all 251 body samples dead.
        assert_eq!((dead, total), (251, 251), "stub samples are excluded, every body sample is dead");

        // A healthy frame passes and may overwrite the cache.
        let good = snap(800, 900, [200, 120, 40, 255]);
        assert_eq!(evaluate_window_snapshot(&probe, &good, Instant::now()), SnapshotVerdict::Accept);
    }

    #[test]
    fn gate_rejects_iconic_stub_sized_and_recently_restored_windows() {
        let good = snap(800, 600, [10, 200, 30, 255]);
        let now = Instant::now();
        let mut iconic = WindowSnapshotProbe::healthy(800, 600);
        iconic.is_iconic = true;
        assert_eq!(evaluate_window_snapshot(&iconic, &good, now), SnapshotVerdict::RejectIconic);

        let stub = WindowSnapshotProbe::healthy(160, 28);
        assert_eq!(evaluate_window_snapshot(&stub, &good, now), SnapshotVerdict::RejectStubSize);
        let tiny = snap(160, 28, [1, 2, 3, 255]);
        assert_eq!(evaluate_window_snapshot(&WindowSnapshotProbe::healthy(800, 600), &tiny, now), SnapshotVerdict::RejectStubSize);

        let mut lockout = WindowSnapshotProbe::healthy(800, 600);
        lockout.sc_restore_sent_at = Some(now - Duration::from_millis(150));
        lockout.hold_complete = false;
        assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::RejectRestoreLockout);
        lockout.hold_complete = true;
        assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::Accept);
        lockout.hold_complete = false;
        lockout.sc_restore_sent_at = Some(now - Duration::from_millis(SC_RESTORE_PRINTWINDOW_LOCKOUT_MS));
        assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::Accept);

        let mut malformed = good.clone();
        malformed.bgra.truncate(10);
        assert_eq!(evaluate_window_snapshot(&WindowSnapshotProbe::healthy(800, 600), &malformed, now), SnapshotVerdict::RejectMalformed);
    }

    #[test]
    fn dead_probe_scales_stub_exclusion_for_downscaled_snapshots_and_passes_text_content() {
        // Downscaled 1280-wide image of a 1920 window: exclusion is 160x33 image px.
        let mut s = snap(1280, 720, [0, 0, 0, 255]);
        for y in 0..33usize {
            for x in 0..160usize {
                let i = (y * 1280 + x) * 4;
                s.bgra[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        assert!(window_snapshot_body_is_dead(1280, 720, 1920, &s.bgra));
        // A dark editor with a few 14 px text rows is NOT dead (<= 91 % dead samples).
        let mut dark = snap(800, 600, [0, 0, 0, 255]);
        for top in [86usize, 161, 236, 311, 386, 461] {
            for y in top..top + 14 {
                for x in 40..760usize {
                    let i = (y * 800 + x) * 4;
                    dark.bgra[i..i + 4].copy_from_slice(&[220, 220, 220, 255]);
                }
            }
        }
        assert!(!window_snapshot_body_is_dead(800, 600, 800, &dark.bgra));
        // Common dark themes (#0C0C0C terminal, #1E1E1E editor) are not "pure black": accepted.
        assert!(!window_snapshot_body_is_dead(800, 600, 800, &snap(800, 600, [12, 12, 12, 255]).bgra));
        assert!(!window_snapshot_body_is_dead(800, 600, 800, &snap(800, 600, [30, 30, 30, 255]).bgra));
        // Fully transparent counts as dead.
        assert!(window_snapshot_body_is_dead(64, 64, 64, &snap(64, 64, [9, 9, 9, 0]).bgra));
        assert!(window_snapshot_body_is_dead(10, 10, 10, &[0u8; 3]));
    }

    // -----------------------------------------------------------------------
    // Handoff planner: exactly-once, generation-tagged Win32 commands
    // -----------------------------------------------------------------------

    fn run_to_convergence(
        fsm: &mut GenieWindowFsm,
        planner: &mut GenieHandoffPlanner,
        flips_at: &[(f32, GenieTarget, Duration)],
        dt: f32,
    ) -> Vec<GenieWin32Command> {
        let mut log = Vec::new();
        let mut pending: Vec<(f32, GenieTarget, Duration)> = flips_at.to_vec();
        let mut guard = 0;
        loop {
            let prev = fsm.phase();
            let t = fsm.tick(dt);
            log.extend(planner.on_tick(&t, prev));
            if let Some(pos) = pending.iter().position(|(u, _, _)| (t.u - u).abs() < dt / 0.5) {
                let (_, target, dur) = pending.remove(pos);
                fsm.flip(target, dur).expect("flip");
            }
            guard += 1;
            assert!(guard < 2000, "did not converge");
            if t.converged && pending.is_empty() {
                return log;
            }
        }
    }

    #[test]
    fn path_a_plain_minimize_cloaks_then_setles_minimized_once() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
        assert_eq!(planner.on_session_start(), vec![GenieWin32Command::CloakWindow]);
        assert!(planner.on_after_frame0(GenieTarget::Minimized, 0.0).is_empty());
        let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathASettleMinimized]);
        assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: true, restore_committed: false });
    }

    #[test]
    fn path_a_plain_restore_commits_once_at_035_then_settles_restored_once() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
        assert_eq!(planner.on_session_start(), vec![GenieWin32Command::CloakWindow]);
        assert!(planner.on_after_frame0(GenieTarget::Restored, 1.0).is_empty());
        let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
        assert_eq!(log, vec![GenieWin32Command::CommitRestore, GenieWin32Command::PathASettleRestored]);
        assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: false, restore_committed: true });
    }

    #[test]
    fn path_a_restore_reversed_before_commit_emits_zero_sc_commands() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
        assert_eq!(planner.on_session_start(), vec![GenieWin32Command::CloakWindow]);
        // Reverse at u = 0.86 (12 % out of the Dock) -> back to 1.0 with zero SC_RESTORE/SC_MINIMIZE.
        let log = run_to_convergence(&mut fsm, &mut planner, &[(0.86, GenieTarget::Minimized, MIN_MS)], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathASettleMinimized]);
        assert!(planner.flags().is_iconic, "window never left IsIconic");
        assert!(!planner.flags().restore_committed);
    }

    #[test]
    fn path_a_restore_reversed_after_commit_minimizes_once_at_convergence() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
        let log = run_to_convergence(&mut fsm, &mut planner, &[(0.20, GenieTarget::Minimized, MIN_MS)], FRAME);
        assert_eq!(log, vec![GenieWin32Command::CommitRestore, GenieWin32Command::PathASettleMinimized]);
        assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: true, restore_committed: false });
    }

    #[test]
    fn path_a_minimize_reversed_mid_flight_settles_restored_without_ever_minimizing() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
        let log = run_to_convergence(&mut fsm, &mut planner, &[(0.62, GenieTarget::Restored, UNMIN_MS)], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathASettleRestored]);
        assert!(!log.iter().any(|c| c.may_minimize()));
    }

    #[test]
    fn stale_generation_finalize_is_completely_ignored() {
        // Scenario 3: minimize at t = 0 creates gen = 1 with a deferred SC_MINIMIZE finalize;
        // at t = 150 ms the user reverses (gen = 2). gen = 1's task must never fire.
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
        let stale = planner.deferred().expect("armed");
        assert_eq!(stale, GenieDeferredCommand::new(1, GenieWin32Command::PathASettleMinimized));
        assert!(!stale.is_stale(1));
        assert_eq!(stale.resolve(1), Some(GenieWin32Command::PathASettleMinimized));
        assert!(stale.is_stale(2));
        assert_eq!(stale.resolve(2), None, "gen 1 SC_MINIMIZE finalize is ignored");

        let mut log = Vec::new();
        let mut prev = fsm.phase();
        for _ in 0..9 {
            let t = fsm.tick(FRAME); // 9 frames = 150 ms
            log.extend(planner.on_tick(&t, prev));
            prev = fsm.phase();
        }
        assert!(log.is_empty(), "nothing fires mid-flight: {log:?}");
        let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).unwrap();
        assert_eq!(flip.generation, 2);
        loop {
            let t = fsm.tick(FRAME);
            log.extend(planner.on_tick(&t, prev));
            prev = fsm.phase();
            if t.converged {
                break;
            }
        }
        assert_eq!(log, vec![GenieWin32Command::PathASettleRestored]);
        assert_eq!(planner.deferred(), None);
        assert_eq!(planner.generation(), 2);
    }

    #[test]
    fn path_b_minimize_minimizes_primary_after_frame0_and_settles_once() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, false, 1, GenieTarget::Minimized);
        assert!(planner.on_session_start().is_empty());
        assert_eq!(planner.on_after_frame0(GenieTarget::Minimized, 0.0), vec![GenieWin32Command::MinimizePrimaryNow]);
        assert!(planner.flags().is_iconic);
        let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathBSettleMinimized]);
    }

    #[test]
    fn path_b_minimize_reversed_mid_flight_holds_at_zero_to_restore() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, false, 1, GenieTarget::Minimized);
        planner.on_after_frame0(GenieTarget::Minimized, 0.0);
        let log = run_to_convergence(&mut fsm, &mut planner, &[(0.55, GenieTarget::Restored, UNMIN_MS)], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathBSettleRestored]);
        assert!(!planner.flags().is_iconic);
    }

    #[test]
    fn path_b_restore_reversed_before_hold_never_wakes_the_window() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, true, 1, GenieTarget::Restored);
        assert!(planner.on_after_frame0(GenieTarget::Restored, 1.0).is_empty());
        let log = run_to_convergence(&mut fsm, &mut planner, &[(0.86, GenieTarget::Minimized, MIN_MS)], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathBSettleMinimized]);
        assert!(planner.flags().is_iconic, "stayed iconic: the settle minimize is a no-op for the controller");
        assert!(!log.iter().any(|c| c.may_restore()));
    }

    #[test]
    fn path_b_cancelled_hold_minimizes_immediately_then_settles_minimized() {
        let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, true, 1, GenieTarget::Restored);
        let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
        assert_eq!(log, vec![GenieWin32Command::PathBSettleRestored]);
        assert!(!planner.flags().is_iconic, "SC_RESTORE ran under the cover");
        assert!(fsm.enter_hold());
        let flip = fsm.cancel_hold_to_minimize(MIN_MS).unwrap();
        assert_eq!(flip.generation, 2);
        let prev = GeniePhase::HandoffHold { generation: 1, elapsed_ms: 10 };
        let t = fsm.tick(FRAME);
        assert_eq!(
            planner.on_tick(&t, prev),
            vec![GenieWin32Command::MinimizePrimaryLeavingHold],
            "the real window must vanish before the sheet shrinks"
        );
        assert!(planner.flags().is_iconic);
        let rest = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
        assert_eq!(rest, vec![GenieWin32Command::PathBSettleMinimized]);
    }

    #[test]
    fn reopened_after_blocking_finalize_rearms_for_new_generation() {
        let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
        planner.on_session_start();
        let t = GenieTick { target: GenieTarget::Minimized, u: 1.0, velocity: 0.0, converged: true, generation: 1 };
        assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::PathASettleMinimized]);
        assert_eq!(planner.deferred(), None);
        // The user flipped during the blocking wait_until_minimized: window is iconic now.
        planner.on_reopened(2, GenieTarget::Restored, true);
        assert_eq!(planner.deferred(), Some(GenieDeferredCommand::new(2, GenieWin32Command::PathASettleRestored)));
        assert!(planner.flags().is_iconic && !planner.flags().restore_committed);
        let t = GenieTick { target: GenieTarget::Restored, u: 0.35, velocity: -1.0, converged: false, generation: 2 };
        assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::CommitRestore]);
        let t = GenieTick { target: GenieTarget::Restored, u: 0.0, velocity: 0.0, converged: true, generation: 2 };
        assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::PathASettleRestored]);
    }
}