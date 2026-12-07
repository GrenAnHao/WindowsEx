//! Background GPU Genie animator actor orchestrating lazy `GpuGenieOverlay` lifetime,
//! `GenieSnapshotCache` lookups/pre-captures, dual-path WGC live-texture streaming (`Path A`
//! cloaked live capture vs `Path B` zero-flash overlap hold), and reversible `MinAnimateSuppressor`
//! / `LayeredRestoreToken` safety guards.

mod actor_loop;
mod capture_slot;
mod client;
mod routing;
mod session_controller;
mod session_runner;

#[allow(unused_imports)]
pub use self::actor_loop::GenieActorGuard;
#[allow(unused_imports)]
pub use self::client::{GenieActorClient, store_gated_pre_capture};
#[allow(unused_imports)]
pub use self::routing::{
    WindowTransitionOps, execute_minimize_transition_with, execute_pre_capture_with,
    execute_restore_transition_with, execute_unhide_transition_with, minimize_hwnd_group_direct,
};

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
    GenieMinimizePath, GenieRestoreDriver, GenieRestorePlan, minimize_route_allows_live_wgc,
    plan_minimize_with_ledger, plan_restore_with_ledger,
};
#[cfg(test)]
#[allow(unused_imports)]
use self::session_runner::{
    GENIE_OVERLAY_IDLE_TIMEOUT, GENIE_OVERLAY_RETRY_BACKOFF, GenieOverlayLifecycle,
    compute_next_actor_deadline,
};

#[cfg(test)]
mod tests;
