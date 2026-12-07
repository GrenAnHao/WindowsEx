use std::time::{Duration, Instant};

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
    focus_gen_override: Option<u64>,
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
            focus_gen_override: None,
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

    /// Latest focus-intent generation supplied by an in-place click reversal, if any.
    #[inline]
    pub fn take_focus_gen_override(&mut self) -> Option<u64> {
        self.focus_gen_override.take()
    }

    #[inline]
    pub fn set_focus_gen_override(&mut self, focus_gen: Option<u64>) {
        self.focus_gen_override = focus_gen;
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
        self.focus_gen_override = None;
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
        self.focus_gen_override = None;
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
