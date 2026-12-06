//! Reversible Win32 safety guards for live-WGC Genie minimize/restore animations:
//!
//! 1. [`MinAnimateSuppressor`] — Refcounted RAII suppressor for `SPI_SETANIMATION`
//!    (`ANIMATIONINFO.iMinAnimate`) with zero `SPIF_SENDCHANGE`/`SPIF_UPDATEINIFILE` flags,
//!    a generation-guarded `60 ms` post-handoff delayed restore, and immediate idempotent
//!    [`emergency_restore_min_animate`] recovery wired into
//!    [`crate::explorer_guard::emergency_restore_all`].
//! 2. [`try_cloak_via_layered_alpha`] / [`LayeredRestoreToken`] — UIPI-safe, self-drawn
//!    `UpdateLayeredWindow`-safe `LWA_ALPHA = 1` window cloaking with rollback on partial failure,
//!    global emergency tracking, and idempotent [`emergency_restore_all_layered_cloaks`] recovery.
//!
//! **Cross-thread lock discipline:** No mutex in this module is ever held while invoking any Win32
//! API (`SystemParametersInfoW`, `GetWindowLongPtrW`, `SetWindowLongPtrW`,
//! `GetLayeredWindowAttributes`, `SetLayeredWindowAttributes`, or `IsWindow`).

mod layered_cloak;
mod min_animate;

#[cfg(test)]
mod tests;

pub use layered_cloak::{
    ActiveLayeredCloak, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG, LWA_COLORKEY_FLAG, LayeredCloakLedger,
    LayeredRestoreGuard, LayeredRestoreToken, LayeredWindowOps, SavedLayeredAttributes,
    WS_EX_LAYERED_BIT, Win32LayeredWindowOps, emergency_restore_all_layered_cloaks,
    try_cloak_via_layered_alpha, try_cloak_via_layered_alpha_with_ops,
};
pub use min_animate::{
    DEFAULT_MIN_ANIMATE_RESTORE_DELAY, MinAnimateGuard, MinAnimateOps, MinAnimateState,
    MinAnimateSuppressor, Win32MinAnimateOps, emergency_restore_min_animate,
    is_min_animate_currently_suppressed,
};

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::{Duration, Instant};
