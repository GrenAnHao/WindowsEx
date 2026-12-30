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

mod focus_clock;
mod handoff_planner;
mod registry;
mod snapshot_gate;
mod state_machine;

#[cfg(test)]
mod tests;

pub use focus_clock::{
    FocusIntentClock, current_focus_intent_gen, global_focus_intent_clock, is_focus_intent_current,
    next_focus_intent_gen,
};
pub use handoff_planner::{
    GenieCloakPath, GenieDeferredCommand, GenieHandoffFlags, GenieHandoffPlanner,
    GenieWin32Command,
};
pub use registry::{
    GenieClickBounceFilter, GenieClickIntent, GenieRegistry, global_genie_click_bounce_filter_accept,
    global_genie_registry, resolve_dock_click_genie_intent,
    resolve_dock_click_genie_intent_with_clock,
};
pub use snapshot_gate::{
    SnapshotVerdict, WindowSnapshotProbe, evaluate_pre_minimize_snapshot, evaluate_window_snapshot,
    is_valid_window_snapshot, is_valid_window_snapshot_with, probe_window_for_snapshot,
    window_snapshot_body_is_dead, window_snapshot_dead_sample_counts,
};
pub use state_machine::{
    DOCK_CLICK_BOUNCE_FILTER_MS, GENIE_MAX_FRAME_DT_S, GENIE_MINIMIZE_BEZIER,
    GENIE_RESTORE_BEZIER, GENIE_RESTORE_COMMIT_U, GENIE_REVERSAL_MIN_SETTLE_MS, GENIE_SETTLE_EPS_U,
    GENIE_SETTLE_EPS_V, GENIE_SETTLE_TAU_99, GENIE_U_MINIMIZED, GENIE_U_RESTORED, GenieFlip,
    GeniePhase, GenieTarget, GenieTick, GenieWindowFsm, SC_RESTORE_PRINTWINDOW_LOCKOUT_MS,
    SNAPSHOT_DEAD_RATIO_PCT, SNAPSHOT_MIN_FRAME_PX, SNAPSHOT_PROBE_GRID,
    SNAPSHOT_STUB_EXCLUDE_H_PX, SNAPSHOT_STUB_EXCLUDE_W_PX, critically_damped_step,
    genie_cubic_bezier_eval, genie_forward_curve, genie_reversal_omega,
    genie_reversal_settle_duration,
};

#[cfg(test)]
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::genie_hook::WindowBgraSnapshot;
