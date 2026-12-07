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
//!   directions evaluate the SAME single-valued mesh manifold `compute_genie_mesh_rows(win, slot, u)`
//!   so an in-flight reversal at any `u` is mathematically guaranteed to have zero positional snap.
//! * The first leg uses Apple-native asymmetric cubic-Bezier velocity profiles over the configured
//!   duration: minimize eases smoothly into the funnel and accelerates cleanly into the Dock slot
//!   (`GENIE_MINIMIZE_BEZIER`), while restore launches briskly out of the Dock and settles softly
//!   at the window rect (`GENIE_RESTORE_BEZIER`). An in-flight reversal preserves `u` exactly and
//!   the true instantaneous analytic speed `|velocity|`, re-aiming it at the new target so the very
//!   next frame moves the right way (zero snap, zero wrong-way excursion), then settles through an
//!   exact critically damped spring (`zeta = 1`, closed-form step) whose 99 % settle time scales
//!   with the remaining distance (`u = 0.88 -> 1.0` lands in `< 80 ms`).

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
/// Apple-native Genie minimize timing curve `(x1, y1, x2, y2)`: gentle start while the funnel
/// rails form (`slope(0) = 0`), accelerating smoothly into the Dock throat (`slope(1) = 1.50`)
/// so the tail snaps cleanly into the slot without sticky end-deceleration.
pub const GENIE_MINIMIZE_BEZIER: (f32, f32, f32, f32) = (0.42, 0.0, 0.84, 0.76);
/// Apple-native Genie unminimize/restore timing curve `(x1, y1, x2, y2)`: brisk ease-out launch
/// out of the Dock slot (`slope(0) ≈ 1.91`, crossing `u = 0.35` in ~160 ms so Path A live WGC
/// wakes early) followed by a silky zero-velocity landing at the desktop rect (`slope(1) = 0`).
pub const GENIE_RESTORE_BEZIER: (f32, f32, f32, f32) = (0.22, 0.42, 0.30, 1.0);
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
    /// Apple-native asymmetric cubic-Bezier forward leg over `forward_duration`.
    Forward,
    /// Exact critically damped spring (`zeta = 1`) after an in-flight reversal.
    Reversal,
}

/// Evaluates a unit cubic Bezier timing curve `P0=(0,0), P1=(x1,y1), P2=(x2,y2), P3=(1,1)` at
/// normalized wall time `t in [0.0, 1.0]`, returning `(y(t), dy/dt)`.
///
/// Uses damped Newton-Raphson refinement with a guaranteed monotonic bisection bracket so
/// `x(s) = t` converges to `< 1e-6` for any valid `x1, x2 in [0, 1]`.
pub fn genie_cubic_bezier_eval(t: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> (f32, f32) {
    if !t.is_finite() || t <= 0.0 {
        let slope0 = if x1 > 1e-4 { (y1 / x1).clamp(0.0, 8.0) } else { 0.0 };
        return (0.0, slope0);
    }
    if t >= 1.0 {
        let dx1 = 1.0 - x2;
        let slope1 = if dx1 > 1e-4 {
            ((1.0 - y2) / dx1).clamp(0.0, 8.0)
        } else {
            0.0
        };
        return (1.0, slope1);
    }
    let ax = 3.0 * x1 - 3.0 * x2 + 1.0;
    let bx = 3.0 * x2 - 6.0 * x1;
    let cx = 3.0 * x1;
    let ay = 3.0 * y1 - 3.0 * y2 + 1.0;
    let by = 3.0 * y2 - 6.0 * y1;
    let cy = 3.0 * y1;

    let sample_x = |s: f32| ((ax * s + bx) * s + cx) * s;
    let sample_dx = |s: f32| (3.0 * ax * s + 2.0 * bx) * s + cx;
    let sample_y = |s: f32| ((ay * s + by) * s + cy) * s;
    let sample_dy = |s: f32| (3.0 * ay * s + 2.0 * by) * s + cy;

    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    let mut s = t;
    for _ in 0..8 {
        let err = sample_x(s) - t;
        if err.abs() < 1e-6 {
            break;
        }
        if err < 0.0 {
            lo = s;
        } else {
            hi = s;
        }
        let dx = sample_dx(s);
        let next = if dx > 1e-5 {
            s - err / dx
        } else {
            0.5 * (lo + hi)
        };
        s = if next > lo && next < hi {
            next
        } else {
            0.5 * (lo + hi)
        };
    }
    let y = sample_y(s).clamp(0.0, 1.0);
    let dx = sample_dx(s).max(1e-4);
    let dy = sample_dy(s).max(0.0);
    (y, (dy / dx).clamp(0.0, 8.0))
}

/// Evaluates the Apple-native asymmetric Genie forward timing curve for `target` at normalized
/// elapsed wall time `t in [0.0, 1.0]`, returning `(progress_frac, d_progress_dt)`.
#[inline]
pub fn genie_forward_curve(target: GenieTarget, t: f32) -> (f32, f32) {
    let (x1, y1, x2, y2) = match target {
        GenieTarget::Minimized => GENIE_MINIMIZE_BEZIER,
        GenieTarget::Restored => GENIE_RESTORE_BEZIER,
    };
    genie_cubic_bezier_eval(t, x1, y1, x2, y2)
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
    forward_origin_u: f32,
    forward_elapsed: f32,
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
            forward_origin_u: GENIE_U_RESTORED,
            forward_elapsed: 0.0,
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
        let clamped_u = u.clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED);
        let _ = fsm.begin(target, clamped_u, duration);
        if let GeniePhase::Animating {
            u: slot,
            velocity: v,
            ..
        } = &mut fsm.phase
        {
            *slot = clamped_u;
            *v = velocity;
        }
        fsm.forward_origin_u = clamped_u;
        fsm.forward_elapsed = 0.0;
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
        let clamped_u = u.clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED);
        self.last_generation = self.last_generation.saturating_add(1);
        self.phase = GeniePhase::Animating {
            target,
            u: clamped_u,
            velocity: 0.0,
            generation: self.last_generation,
        };
        self.motion = GenieMotion::Forward;
        self.forward_duration = Duration::from_millis(u64::from(duration_ms_clamped(duration)));
        self.forward_origin_u = clamped_u;
        self.forward_elapsed = 0.0;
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
        self.forward_origin_u = GENIE_U_RESTORED;
        self.forward_elapsed = 0.0;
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
                        let span = goal - self.forward_origin_u;
                        self.forward_elapsed = (self.forward_elapsed + dt).min(total);
                        let frac = (self.forward_elapsed / total).clamp(0.0, 1.0);
                        if frac >= 1.0 - 1.0e-6 || span.abs() <= f32::EPSILON {
                            u = goal;
                            velocity = 0.0;
                            converged = true;
                        } else {
                            let (eased, slope) = genie_forward_curve(target, frac);
                            u = (self.forward_origin_u + span * eased)
                                .clamp(GENIE_U_RESTORED, GENIE_U_MINIMIZED);
                            velocity = (span * slope) / total;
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
mod tests;
