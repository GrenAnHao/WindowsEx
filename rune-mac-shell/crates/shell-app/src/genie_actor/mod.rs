//! Background GPU Genie animator actor orchestrating lazy `GpuGenieCompositor` lifetime,
//! concurrent multi-window Genie slot scheduling (`HashMap<isize, ActiveGenieSession>`),
//! focus-generation anti-stealing tokens, `GenieSnapshotCache` lookups/pre-captures, dual-path
//! WGC live-texture streaming (`Path A` cloaked live capture vs `Path B` zero-flash overlap hold),
//! and reversible `MinAnimateSuppressor` / `LayeredRestoreToken` safety guards.

mod capture_slot;
mod client;
mod routing;
mod runtime_loop;
mod scheduler;
mod session;
mod session_opener;

#[allow(unused_imports)]
pub use self::client::{GenieActorClient, GenieActorGuard, store_gated_pre_capture};
#[allow(unused_imports)]
pub use self::routing::{
    WindowTransitionOps, execute_minimize_transition_with, execute_pre_capture_with,
    execute_restore_transition_with, execute_unhide_transition_with, minimize_hwnd_group_direct,
};
#[allow(unused_imports)]
pub(crate) use self::routing::restore_window_no_activate;

#[cfg(test)]
#[allow(unused_imports)]
use std::collections::HashMap;
#[cfg(test)]
#[allow(unused_imports)]
use std::sync::{Arc, Mutex};
#[cfg(test)]
#[allow(unused_imports)]
use std::time::{Duration, Instant};

#[cfg(test)]
#[allow(unused_imports)]
use shell_compositor::{
    GenieHandoffStrategy, GenieRect, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS, HandoffHoldConfig,
    HandoffHoldFsm,
};

#[cfg(test)]
#[allow(unused_imports)]
use shell_win32::GenieTarget;

#[cfg(test)]
#[allow(unused_imports)]
use self::capture_slot::{
    HandoffFrameVerdict, LiveCaptureSlot, poll_fresh_visible_frame_lease,
    poll_fresh_visible_frame_verdict, poll_live_frame_with_iconic_guard,
};
#[cfg(test)]
#[allow(unused_imports)]
use self::client::{
    PRE_CAPTURE_MOVE_THROTTLE, PRE_CAPTURE_THROTTLE, PreCaptureGate, pre_capture_gate,
    reanchor_to_placement,
};
#[cfg(test)]
#[allow(unused_imports)]
use self::routing::{
    GENIE_OVERLAY_IDLE_TIMEOUT, GENIE_OVERLAY_RETRY_BACKOFF, GenieMinimizePath,
    GenieOverlayLifecycle, GenieRestoreDriver, GenieRestorePlan, SELF_MINIMIZE_SUPPRESS_WINDOW,
    compute_next_actor_deadline, is_suppressed_by_recent_explicit_min,
    minimize_route_allows_live_wgc, plan_minimize_with_ledger, plan_restore_with_ledger,
    should_skip_already_in_target_state,
};

#[cfg(test)]
mod tests;
