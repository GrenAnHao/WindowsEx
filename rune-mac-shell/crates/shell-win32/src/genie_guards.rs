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

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, ERROR_SUCCESS, GetLastError, HWND, SetLastError};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongPtrW, IsWindow,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, SPI_GETANIMATION, SPI_SETANIMATION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SystemParametersInfoW, WS_EX_LAYERED,
};

/// Default delay after the last [`MinAnimateSuppressor`] drops before restoring Windows
/// `ANIMATIONINFO.iMinAnimate`, covering DWM's asynchronous post-handoff frame settle.
pub const DEFAULT_MIN_ANIMATE_RESTORE_DELAY: Duration = Duration::from_millis(60);

/// Alpha byte written by [`try_cloak_via_layered_alpha`] (`1/255 ≈ 0.39%` — invisible to the
/// human eye while keeping the window live and capturable by Windows.Graphics.Capture).
pub const CLOAK_LAYERED_ALPHA: u8 = 1;

/// `WS_EX_LAYERED` bitmask as `isize` for platform-independent tests and style checks.
pub const WS_EX_LAYERED_BIT: isize = WS_EX_LAYERED.0 as isize;

/// `LWA_ALPHA` flag value (`0x0000_0002`).
pub const LWA_ALPHA_FLAG: u32 = LWA_ALPHA.0;

/// `LWA_COLORKEY` flag value (`0x0000_0001`).
pub const LWA_COLORKEY_FLAG: u32 = LWA_COLORKEY.0;

/// Idle grace duration before the single delayed-restore timer thread exits cleanly.
const DEFAULT_WORKER_IDLE_EXIT_GRACE: Duration = Duration::from_millis(250);

// ---------------------------------------------------------------------------
// 1. MinAnimateSuppressor (SPI_SETANIMATION refcounted RAII + delayed restore)
// ---------------------------------------------------------------------------

/// Platform abstraction over Windows `SPI_GETANIMATION` / `SPI_SETANIMATION`
/// (`ANIMATIONINFO.iMinAnimate`) for deterministic unit and integration testing.
pub trait MinAnimateOps: Send + Sync + 'static {
    /// Reads current `ANIMATIONINFO.iMinAnimate` via `SPI_GETANIMATION`.
    /// Returns `None` if the OS call fails.
    fn get_min_animate(&self) -> Option<i32>;

    /// Writes `ANIMATIONINFO.iMinAnimate = value` via `SPI_SETANIMATION` using `update_flags`.
    /// Callers MUST ALWAYS pass `update_flags == 0` (`SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`).
    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool;
}

impl<O: MinAnimateOps + ?Sized> MinAnimateOps for Arc<O> {
    fn get_min_animate(&self) -> Option<i32> {
        (**self).get_min_animate()
    }

    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
        (**self).set_min_animate(value, update_flags)
    }
}

/// Live Win32 implementation of [`MinAnimateOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32MinAnimateOps;

impl MinAnimateOps for Win32MinAnimateOps {
    fn get_min_animate(&self) -> Option<i32> {
        let mut ai = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: 0,
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETANIMATION,
                ai.cbSize,
                Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        ok.then_some(ai.iMinAnimate)
    }

    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
        debug_assert_eq!(
            update_flags, 0,
            "SPI_SETANIMATION must never pass SPIF_SENDCHANGE or SPIF_UPDATEINIFILE"
        );
        let mut ai = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: value,
        };
        // Strict rule: always pass SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0) — zero broadcast block,
        // zero registry write.
        unsafe {
            SystemParametersInfoW(
                SPI_SETANIMATION,
                ai.cbSize,
                Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok()
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingMinAnimateRestore {
    generation: u64,
    deadline: Instant,
}

#[derive(Debug, Default)]
struct MinAnimateInner {
    refcount: usize,
    generation: u64,
    emergency_seq: u64,
    /// Original non-zero `iMinAnimate` saved before we suppressed it to `0`.
    /// Remains `Some(orig)` throughout any pending delayed-restore window so a rapid re-acquire
    /// cancels the timer without re-querying `0` as the "original" value.
    suppressed_original: Option<i32>,
    /// True while a `0 -> 1` acquirer is querying/applying `SPI_SETANIMATION(0)` outside the lock.
    suppress_in_flight: bool,
    /// Holds `orig` while a background worker or immediate drop is executing `SPI_SETANIMATION(orig)`
    /// outside the lock so `emergency_restore()` can still guarantee synchronous restoration before
    /// process exit.
    restoring_original: Option<i32>,
    pending_restore: Option<PendingMinAnimateRestore>,
    worker_running: bool,
}

/// Shared refcounted state backing [`MinAnimateGuard`] / [`MinAnimateSuppressor`].
pub struct MinAnimateState<O: MinAnimateOps + Send + Sync + 'static> {
    ops: O,
    inner: Mutex<MinAnimateInner>,
    cvar: Condvar,
    worker_idle_exit_grace: Duration,
}

impl<O: MinAnimateOps + Send + Sync + 'static> fmt::Debug for MinAnimateState<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("MinAnimateState")
            .field("refcount", &guard.refcount)
            .field("generation", &guard.generation)
            .field(
                "suppressed",
                &(guard.suppressed_original.is_some() || guard.restoring_original.is_some()),
            )
            .field("has_pending_restore", &guard.pending_restore.is_some())
            .field("worker_running", &guard.worker_running)
            .finish()
    }
}

/// Drop guard that clears `suppress_in_flight` (and optionally rolls back `refcount`) if a
/// `MinAnimateOps` callback unwinds while the lock is released.
struct AcquireInFlightCleanup<'a, O: MinAnimateOps + Send + Sync + 'static> {
    state: &'a MinAnimateState<O>,
    clear_suppress_in_flight: bool,
    rollback_refcount: bool,
}

impl<O: MinAnimateOps + Send + Sync + 'static> Drop for AcquireInFlightCleanup<'_, O> {
    fn drop(&mut self) {
        if !self.clear_suppress_in_flight && !self.rollback_refcount {
            return;
        }
        let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if self.clear_suppress_in_flight {
            guard.suppress_in_flight = false;
        }
        if self.rollback_refcount {
            guard.refcount = guard.refcount.saturating_sub(1);
        }
        drop(guard);
        self.state.cvar.notify_all();
    }
}

/// Drop guard that always clears `restoring_original` and notifies waiters even if `ops` unwinds.
struct RestoreInFlightCleanup<'a, O: MinAnimateOps + Send + Sync + 'static> {
    state: &'a MinAnimateState<O>,
}

impl<O: MinAnimateOps + Send + Sync + 'static> Drop for RestoreInFlightCleanup<'_, O> {
    fn drop(&mut self) {
        let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.restoring_original = None;
        drop(guard);
        self.state.cvar.notify_all();
    }
}

impl<O: MinAnimateOps + Send + Sync + 'static> MinAnimateState<O> {
    /// Creates an isolated [`MinAnimateState`] backed by `ops`.
    pub fn new(ops: O) -> Arc<Self> {
        Self::with_idle_exit_grace(ops, DEFAULT_WORKER_IDLE_EXIT_GRACE)
    }

    /// Creates an isolated [`MinAnimateState`] with a custom worker idle exit timeout (useful in
    /// tests verifying clean worker thread shutdown).
    pub fn with_idle_exit_grace(ops: O, worker_idle_exit_grace: Duration) -> Arc<Self> {
        Arc::new(Self {
            ops,
            inner: Mutex::new(MinAnimateInner::default()),
            cvar: Condvar::new(),
            worker_idle_exit_grace,
        })
    }

    /// Returns a reference to the underlying [`MinAnimateOps`].
    #[inline]
    pub fn ops(&self) -> &O {
        &self.ops
    }

    /// Returns the number of currently active [`MinAnimateGuard`] handles.
    pub fn active_count(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).refcount
    }

    /// Returns `true` when Windows `iMinAnimate` is currently suppressed (including during an active
    /// post-drop delayed-restore window or while `SPI_SETANIMATION(orig)` is still in flight).
    pub fn is_suppressed(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.suppressed_original.is_some() || guard.restoring_original.is_some()
    }

    /// Returns `true` when a delayed restore is currently scheduled after refcount reached `0`.
    pub fn has_pending_restore(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_restore
            .is_some()
    }

    /// Returns the current monotonic generation counter.
    pub fn generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    /// Returns `true` while the single delayed-restore timer thread is alive.
    pub fn worker_running(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .worker_running
    }

    /// Acquires a [`MinAnimateGuard`] using [`DEFAULT_MIN_ANIMATE_RESTORE_DELAY`] (`60 ms`).
    pub fn acquire(self: &Arc<Self>) -> MinAnimateGuard<O> {
        self.acquire_with_delay(DEFAULT_MIN_ANIMATE_RESTORE_DELAY)
    }

    /// Acquires a [`MinAnimateGuard`] that restores `iMinAnimate` `delay` after the final guard
    /// drops (unless re-acquired within that window).
    pub fn acquire_with_delay(self: &Arc<Self>, delay: Duration) -> MinAnimateGuard<O> {
        let (need_suppress, my_emergency_seq) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            // Wait for any concurrent 0->1 suppress or in-flight OS restore (~50us syscall)
            // so `get_min_animate` never observes stale transitional OS state.
            while guard.suppress_in_flight || guard.restoring_original.is_some() {
                guard = self.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }

            let was_zero = guard.refcount == 0;
            guard.refcount += 1;

            if was_zero {
                // Cancel any pending delayed restore immediately.
                if guard.pending_restore.take().is_some() {
                    guard.generation = guard.generation.wrapping_add(1);
                    self.cvar.notify_all();
                } else {
                    guard.generation = guard.generation.wrapping_add(1);
                }
            }

            let need = guard.suppressed_original.is_none() && was_zero;
            if need {
                guard.suppress_in_flight = true;
            }
            (need, guard.emergency_seq)
        };

        if need_suppress {
            let mut cleanup = AcquireInFlightCleanup {
                state: self,
                clear_suppress_in_flight: true,
                rollback_refcount: true,
            };

            // CRITICAL: query OS outside mutex.
            let current = self.ops.get_min_animate();
            if let Some(orig) = current
                && orig != 0
            {
                let proceed = {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.emergency_seq == my_emergency_seq {
                        guard.suppressed_original = Some(orig);
                        true
                    } else {
                        false
                    }
                };

                if proceed {
                    // CRITICAL: apply SPI_SETANIMATION(0, flags = 0) outside mutex.
                    let updated = self.ops.set_min_animate(0, 0);

                    let raced_with_emergency = {
                        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        guard.suppress_in_flight = false;
                        cleanup.clear_suppress_in_flight = false;
                        if !updated {
                            if guard.emergency_seq == my_emergency_seq {
                                guard.suppressed_original = None;
                            }
                            false
                        } else if guard.emergency_seq != my_emergency_seq {
                            // Emergency restore ran while our SPI_SETANIMATION(0) was in flight;
                            // re-apply original value immediately so iMinAnimate is never stranded at 0.
                            true
                        } else {
                            false
                        }
                    };
                    self.cvar.notify_all();

                    if raced_with_emergency {
                        let _ = self.ops.set_min_animate(orig, 0);
                    }
                } else {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.suppress_in_flight = false;
                    cleanup.clear_suppress_in_flight = false;
                    drop(guard);
                    self.cvar.notify_all();
                }
            } else {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.suppress_in_flight = false;
                cleanup.clear_suppress_in_flight = false;
                drop(guard);
                self.cvar.notify_all();
            }

            cleanup.rollback_refcount = false;
        }

        MinAnimateGuard {
            state: Arc::clone(self),
            restore_delay: delay,
        }
    }

    fn release_one(self: &Arc<Self>, delay: Duration) {
        enum ReleaseAction {
            None,
            RestoreNow(i32),
            SpawnWorker,
            NotifiedWorker,
        }

        let action = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.refcount = guard.refcount.saturating_sub(1);
            if guard.refcount > 0 {
                ReleaseAction::None
            } else if guard.suppressed_original.is_none() {
                guard.pending_restore = None;
                ReleaseAction::None
            } else if delay.is_zero() || crate::is_process_shutting_down() {
                guard.pending_restore = None;
                guard.generation = guard.generation.wrapping_add(1);
                let orig = guard.suppressed_original.take();
                guard.restoring_original = orig;
                match orig {
                    Some(v) => ReleaseAction::RestoreNow(v),
                    None => ReleaseAction::None,
                }
            } else {
                guard.generation = guard.generation.wrapping_add(1);
                let gen_id = guard.generation;
                guard.pending_restore = Some(PendingMinAnimateRestore {
                    generation: gen_id,
                    deadline: Instant::now() + delay,
                });
                if guard.worker_running {
                    ReleaseAction::NotifiedWorker
                } else {
                    guard.worker_running = true;
                    ReleaseAction::SpawnWorker
                }
            }
        };

        match action {
            ReleaseAction::None => {}
            ReleaseAction::RestoreNow(orig) => {
                let _cleanup = RestoreInFlightCleanup { state: self };
                let _ = self.ops.set_min_animate(orig, 0);
            }
            ReleaseAction::NotifiedWorker => {
                self.cvar.notify_all();
            }
            ReleaseAction::SpawnWorker => {
                let state_for_thread = Arc::clone(self);
                let spawn_res = std::thread::Builder::new()
                    .name("genie-min-anim-restore".to_string())
                    .spawn(move || run_delayed_restore_worker(state_for_thread));
                if spawn_res.is_err() {
                    // Fallback when OS thread creation fails: restore synchronously outside lock.
                    let fallback_orig = {
                        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        guard.worker_running = false;
                        if guard.refcount == 0 {
                            guard.pending_restore = None;
                            guard.generation = guard.generation.wrapping_add(1);
                            let orig = guard.suppressed_original.take();
                            guard.restoring_original = orig;
                            orig
                        } else {
                            None
                        }
                    };
                    if let Some(orig) = fallback_orig {
                        let _cleanup = RestoreInFlightCleanup { state: self };
                        let _ = self.ops.set_min_animate(orig, 0);
                    }
                }
            }
        }
    }

    /// Immediately and idempotently restores the original `iMinAnimate` value (with
    /// `SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`) if currently suppressed, bumping the generation so
    /// any pending delayed restore becomes a no-op.
    ///
    /// Never waits on a `Condvar` and never holds any mutex across `SystemParametersInfoW`.
    pub fn emergency_restore(&self) {
        let to_restore = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending_restore = None;
            guard.generation = guard.generation.wrapping_add(1);
            guard.emergency_seq = guard.emergency_seq.wrapping_add(1);
            guard
                .suppressed_original
                .take()
                .or_else(|| guard.restoring_original.take())
        };
        self.cvar.notify_all();
        if let Some(orig) = to_restore {
            let _ = self.ops.set_min_animate(orig, 0);
        }
    }
}

fn run_delayed_restore_worker<O: MinAnimateOps + Send + Sync + 'static>(
    state: Arc<MinAnimateState<O>>,
) {
    let mut guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(pending) = guard.pending_restore {
            let now = Instant::now();
            if now < pending.deadline {
                let wait_dur = pending.deadline.saturating_duration_since(now);
                let (next_guard, _) = state
                    .cvar
                    .wait_timeout(guard, wait_dur)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
                continue;
            }

            if guard.refcount == 0 && guard.generation == pending.generation {
                guard.pending_restore = None;
                guard.generation = guard.generation.wrapping_add(1);
                let orig = guard.suppressed_original.take();
                guard.restoring_original = orig;
                // CRITICAL: drop mutex BEFORE calling Win32 SystemParametersInfoW!
                drop(guard);
                if let Some(orig_val) = orig {
                    let _cleanup = RestoreInFlightCleanup { state: &state };
                    let _ = state.ops.set_min_animate(orig_val, 0);
                }
                guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
                continue;
            } else {
                guard.pending_restore = None;
                continue;
            }
        }

        let (next_guard, timeout_res) = state
            .cvar
            .wait_timeout(guard, state.worker_idle_exit_grace)
            .unwrap_or_else(|e| e.into_inner());
        guard = next_guard;
        if guard.pending_restore.is_none() && timeout_res.timed_out() {
            guard.worker_running = false;
            return;
        }
    }
}

/// Generic RAII guard returned by [`MinAnimateState::acquire`] / [`MinAnimateState::acquire_with_delay`].
pub struct MinAnimateGuard<O: MinAnimateOps + Send + Sync + 'static> {
    state: Arc<MinAnimateState<O>>,
    restore_delay: Duration,
}

impl<O: MinAnimateOps + Send + Sync + 'static> fmt::Debug for MinAnimateGuard<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MinAnimateGuard")
            .field("restore_delay", &self.restore_delay)
            .finish()
    }
}

impl<O: MinAnimateOps + Send + Sync + 'static> MinAnimateGuard<O> {
    /// Returns `true` if this guard's shared state actively suppressed a non-zero OS `iMinAnimate`.
    /// Returns `false` when the OS already had `iMinAnimate == 0` (100% no-op).
    #[inline]
    pub fn is_suppressed(&self) -> bool {
        self.state.is_suppressed()
    }
}

impl<O: MinAnimateOps + Send + Sync + 'static> Drop for MinAnimateGuard<O> {
    fn drop(&mut self) {
        self.state.release_one(self.restore_delay);
    }
}

static GLOBAL_MIN_ANIMATE_STATE: OnceLock<Arc<MinAnimateState<Win32MinAnimateOps>>> =
    OnceLock::new();

fn global_min_animate_state() -> &'static Arc<MinAnimateState<Win32MinAnimateOps>> {
    GLOBAL_MIN_ANIMATE_STATE.get_or_init(|| MinAnimateState::new(Win32MinAnimateOps))
}

/// Process-global RAII guard that suppresses Windows DWM minimize/restore zoom animation
/// (`SPI_SETANIMATION` / `ANIMATIONINFO.iMinAnimate = 0`) using `SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`
/// (zero broadcast, zero registry mutation), restoring the original value after the post-handoff
/// delay once all nested guards drop.
///
/// **Zero-side-effect invariant:** When Windows already has `iMinAnimate == 0` (or `SPI_GETANIMATION`
/// fails), this guard degrades to a 100% no-op — issuing zero `SPI_SETANIMATION` calls on entry,
/// on `Drop`, and on emergency restore (never mutating `iMinAnimate` back to `1`).
pub struct MinAnimateSuppressor {
    _inner: MinAnimateGuard<Win32MinAnimateOps>,
}

impl fmt::Debug for MinAnimateSuppressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MinAnimateSuppressor")
            .field("restore_delay", &self._inner.restore_delay)
            .field("suppressed", &self._inner.is_suppressed())
            .finish()
    }
}

impl MinAnimateSuppressor {
    /// Suppresses non-zero OS `iMinAnimate` with the default `60 ms` post-handoff restore delay.
    /// Acts as a 100% no-op when OS `iMinAnimate == 0`.
    pub fn acquire() -> Self {
        Self::acquire_with_delay(DEFAULT_MIN_ANIMATE_RESTORE_DELAY)
    }

    /// Alias for [`Self::acquire`].
    #[inline]
    pub fn suppress() -> Self {
        Self::acquire()
    }

    /// Suppresses non-zero OS `iMinAnimate` with an explicit post-handoff restore `delay`.
    /// Acts as a 100% no-op when OS `iMinAnimate == 0`.
    pub fn acquire_with_delay(delay: Duration) -> Self {
        Self {
            _inner: global_min_animate_state().acquire_with_delay(delay),
        }
    }

    /// Alias for [`Self::acquire_with_delay`].
    #[inline]
    pub fn suppress_with_delay(delay: Duration) -> Self {
        Self::acquire_with_delay(delay)
    }

    /// Creates a standalone, immediately-restoring (`Duration::ZERO`) [`MinAnimateGuard`] over a
    /// custom [`MinAnimateOps`] implementation for deterministic testing without touching OS state.
    ///
    /// When `ops.get_min_animate()` returns `Some(0)` or `None`, zero `set_min_animate` calls are
    /// made on both acquisition and `Drop`.
    pub fn suppress_with<O: MinAnimateOps + Send + Sync + 'static>(ops: O) -> MinAnimateGuard<O> {
        MinAnimateState::new(ops).acquire_with_delay(Duration::ZERO)
    }

    /// Creates a standalone [`MinAnimateGuard`] over a custom [`MinAnimateOps`] with an explicit
    /// restore `delay`.
    pub fn suppress_with_ops_and_delay<O: MinAnimateOps + Send + Sync + 'static>(
        ops: O,
        delay: Duration,
    ) -> MinAnimateGuard<O> {
        MinAnimateState::new(ops).acquire_with_delay(delay)
    }

    /// Returns `true` when OS `iMinAnimate` was non-zero and is currently suppressed.
    #[inline]
    pub fn is_suppressed(&self) -> bool {
        self._inner.is_suppressed()
    }
}

/// Returns `true` when the process-global [`MinAnimateSuppressor`] is currently holding a
/// temporary suppression of a previously non-zero OS `ANIMATIONINFO.iMinAnimate` value.
#[inline]
pub fn is_min_animate_currently_suppressed() -> bool {
    global_min_animate_state().is_suppressed()
}

/// Immediately and idempotently restores Windows `ANIMATIONINFO.iMinAnimate` (with
/// `SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`) if currently suppressed by [`MinAnimateSuppressor`],
/// cancelling any pending delayed restore.
///
/// Always invoked from [`crate::explorer_guard::emergency_restore_all`].
pub fn emergency_restore_min_animate() {
    global_min_animate_state().emergency_restore();
}

// ---------------------------------------------------------------------------
// 2. Layered Alpha Cloak (`try_cloak_via_layered_alpha` / `LayeredRestoreToken`)
// ---------------------------------------------------------------------------

/// Saved `GetLayeredWindowAttributes` state for a window that already had `WS_EX_LAYERED`
/// prior to cloaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedLayeredAttributes {
    pub color_key: u32,
    pub alpha: u8,
    pub flags: u32,
}

/// Recorded pre-cloak state for a tracked HWND inside [`LayeredCloakLedger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveLayeredCloak {
    pub hwnd: isize,
    pub orig_ex_style: isize,
    /// `Some(saved)` when `WS_EX_LAYERED` was already set and `GetLayeredWindowAttributes`
    /// succeeded; `None` when `WS_EX_LAYERED` was temporarily added during cloaking.
    pub original_layered: Option<SavedLayeredAttributes>,
}

/// Platform abstraction over Win32 extended-style and layered-window attribute calls.
pub trait LayeredWindowOps: Send + Sync + 'static {
    /// Returns `true` when `hwnd` refers to a live window (`IsWindow`).
    fn is_window(&self, hwnd: isize) -> bool;

    /// Reads `GWL_EXSTYLE` using `SetLastError(ERROR_SUCCESS)` + `GetWindowLongPtrW`.
    /// Returns `None` on Win32 failure.
    fn get_ex_style(&self, hwnd: isize) -> Option<isize>;

    /// Writes `GWL_EXSTYLE` using `SetLastError(ERROR_SUCCESS)` + `SetWindowLongPtrW`.
    /// Returns `false` if the Win32 call fails (e.g., UIPI `ERROR_ACCESS_DENIED`).
    fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool;

    /// Reads `(color_key, alpha, flags)` via `GetLayeredWindowAttributes`.
    /// Returns `None` when the call fails (including all `UpdateLayeredWindow`-drawn windows).
    fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes>;

    /// Writes `(color_key, alpha, flags)` via `SetLayeredWindowAttributes`.
    /// Returns `false` if the Win32 call fails (e.g., UIPI denial).
    fn set_layered_attributes(
        &self,
        hwnd: isize,
        color_key: u32,
        alpha: u8,
        flags: u32,
    ) -> bool;
}

/// Live Win32 implementation of [`LayeredWindowOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32LayeredWindowOps;

impl LayeredWindowOps for Win32LayeredWindowOps {
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
    }

    fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
        if hwnd == 0 {
            return None;
        }
        let handle = HWND(hwnd as *mut c_void);
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let style = GetWindowLongPtrW(handle, GWL_EXSTYLE);
            if style == 0 && GetLastError() != ERROR_SUCCESS {
                return None;
            }
            Some(style)
        }
    }

    fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let handle = HWND(hwnd as *mut c_void);
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let prev = SetWindowLongPtrW(handle, GWL_EXSTYLE, ex_style);
            !(prev == 0 && GetLastError() != ERROR_SUCCESS)
        }
    }

    fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
        if hwnd == 0 {
            return None;
        }
        let handle = HWND(hwnd as *mut c_void);
        let mut cr = COLORREF(0);
        let mut alpha = 0u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        let ok = unsafe {
            GetLayeredWindowAttributes(
                handle,
                Some(&mut cr),
                Some(&mut alpha),
                Some(&mut flags),
            )
        }
        .is_ok();
        ok.then_some(SavedLayeredAttributes {
            color_key: cr.0,
            alpha,
            flags: flags.0,
        })
    }

    fn set_layered_attributes(
        &self,
        hwnd: isize,
        color_key: u32,
        alpha: u8,
        flags: u32,
    ) -> bool {
        if hwnd == 0 {
            return false;
        }
        let handle = HWND(hwnd as *mut c_void);
        unsafe {
            SetLayeredWindowAttributes(
                handle,
                COLORREF(color_key),
                alpha,
                LAYERED_WINDOW_ATTRIBUTES_FLAGS(flags),
            )
        }
        .is_ok()
    }
}

#[derive(Debug)]
struct ActiveHwndCloakEntry {
    record: ActiveLayeredCloak,
    tokens: HashSet<u64>,
}

#[derive(Debug, Default)]
struct LayeredCloakInner {
    next_token_id: u64,
    emergency_seq: u64,
    by_hwnd: HashMap<isize, ActiveHwndCloakEntry>,
    token_to_hwnd: HashMap<u64, isize>,
    /// HWNDs currently mid-probe/mid-cloak OR mid-restore outside the lock so concurrent cloak
    /// calls on the same HWND serialize cleanly and never observe transitional layered state.
    in_flight_hwnds: HashSet<isize>,
    /// Records currently being restored outside the lock by `release_token` (or Phase-3 emergency
    /// rollback) so a concurrent `emergency_restore_all()` still restores them synchronously
    /// before returning (mirroring `MinAnimateInner::restoring_original`).
    restoring_records: HashMap<isize, ActiveLayeredCloak>,
}

/// Thread-safe registry tracking active `LWA_ALPHA = 1` window cloaks for normal RAII restoration
/// and idempotent emergency recovery.
pub struct LayeredCloakLedger<O: LayeredWindowOps + Send + Sync + 'static> {
    ops: O,
    inner: Mutex<LayeredCloakInner>,
    cvar: Condvar,
}

impl<O: LayeredWindowOps + Send + Sync + 'static> fmt::Debug for LayeredCloakLedger<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("LayeredCloakLedger")
            .field("active_hwnds", &guard.by_hwnd.len())
            .field("restoring_hwnds", &guard.restoring_records.len())
            .field("active_tokens", &guard.token_to_hwnd.len())
            .field("emergency_seq", &guard.emergency_seq)
            .finish()
    }
}

/// Drop guard removing `hwnd` from `in_flight_hwnds` (and any `restoring_records` entry) even if
/// a Win32/mock op unwinds.
struct CloakInFlightCleanup<'a, O: LayeredWindowOps + Send + Sync + 'static> {
    ledger: &'a LayeredCloakLedger<O>,
    hwnd: isize,
    clear_restoring: bool,
    active: bool,
}

impl<O: LayeredWindowOps + Send + Sync + 'static> Drop for CloakInFlightCleanup<'_, O> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut guard = self.ledger.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight_hwnds.remove(&self.hwnd);
        if self.clear_restoring {
            guard.restoring_records.remove(&self.hwnd);
        }
        drop(guard);
        self.ledger.cvar.notify_all();
    }
}

fn restore_record_via_ops<O: LayeredWindowOps>(ops: &O, record: &ActiveLayeredCloak) {
    if !ops.is_window(record.hwnd) {
        return;
    }
    match record.original_layered {
        Some(saved) => {
            // Window already had WS_EX_LAYERED prior to cloaking; restore exact saved attributes
            // without stripping WS_EX_LAYERED.
            let _ = ops.set_layered_attributes(
                record.hwnd,
                saved.color_key,
                saved.alpha,
                saved.flags,
            );
        }
        None => {
            // We temporarily added WS_EX_LAYERED; restore full opacity FIRST, then restore
            // original GWL_EXSTYLE (removing WS_EX_LAYERED).
            let _ = ops.set_layered_attributes(record.hwnd, 0, 255, LWA_ALPHA_FLAG);
            let _ = ops.set_ex_style(record.hwnd, record.orig_ex_style);
        }
    }
}

impl<O: LayeredWindowOps + Send + Sync + 'static> LayeredCloakLedger<O> {
    /// Creates an isolated [`LayeredCloakLedger`] backed by `ops`.
    pub fn new(ops: O) -> Arc<Self> {
        Arc::new(Self {
            ops,
            inner: Mutex::new(LayeredCloakInner::default()),
            cvar: Condvar::new(),
        })
    }

    /// Returns a reference to the underlying [`LayeredWindowOps`].
    #[inline]
    pub fn ops(&self) -> &O {
        &self.ops
    }

    /// Returns the number of currently cloaked HWNDs tracked in this ledger.
    pub fn active_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hwnd
            .len()
    }

    /// Returns `true` if `hwnd` is currently tracked as cloaked in this ledger.
    pub fn is_cloaked(&self, hwnd: isize) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hwnd
            .contains_key(&hwnd)
    }

    /// Returns a copy of the tracked [`ActiveLayeredCloak`] record for `hwnd`, if active.
    pub fn active_record(&self, hwnd: isize) -> Option<ActiveLayeredCloak> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hwnd
            .get(&hwnd)
            .map(|entry| entry.record)
    }

    /// Attempts to cloak `hwnd` to `LWA_ALPHA = 1` while keeping it live for WGC capture.
    ///
    /// - Rejects `hwnd == 0` or `!IsWindow(hwnd)`.
    /// - **Iron rule for self-drawn layered windows (`UpdateLayeredWindow`, e.g. WeChat):**
    ///   If `WS_EX_LAYERED` is already set and `GetLayeredWindowAttributes` fails, immediately
    ///   returns `None` WITHOUT ever calling `SetLayeredWindowAttributes` or `SetWindowLongPtrW`.
    /// - **UIPI rollback:** If adding `WS_EX_LAYERED` succeeds but `SetLayeredWindowAttributes`
    ///   fails, rolls back `GWL_EXSTYLE` to `orig_ex_style` and returns `None`.
    pub fn try_cloak(self: &Arc<Self>, hwnd: isize) -> Option<LayeredRestoreGuard<O>> {
        if hwnd == 0 || !self.ops.is_window(hwnd) {
            return None;
        }

        // Phase 1: Under lock, either attach to an already-cloaked HWND (preserving its true
        // pre-cloak state) or claim exclusive cold-cloak ownership via `in_flight_hwnds`.
        let my_emergency_seq = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            while guard.in_flight_hwnds.contains(&hwnd) {
                guard = self.cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
            }

            if guard.by_hwnd.contains_key(&hwnd) {
                let token_id = alloc_token_id(&mut guard.next_token_id);
                if let Some(entry) = guard.by_hwnd.get_mut(&hwnd) {
                    entry.tokens.insert(token_id);
                }
                guard.token_to_hwnd.insert(token_id, hwnd);
                return Some(LayeredRestoreGuard {
                    ledger: Arc::clone(self),
                    token_id,
                    hwnd,
                    restored: false,
                });
            }

            guard.in_flight_hwnds.insert(hwnd);
            guard.emergency_seq
        };

        let mut in_flight_cleanup = CloakInFlightCleanup {
            ledger: self,
            hwnd,
            clear_restoring: false,
            active: true,
        };

        // Phase 2: Perform all Win32 probes and style/alpha mutations STRICTLY OUTSIDE any mutex.
        let orig_ex_style = self.ops.get_ex_style(hwnd)?;
        let already_layered = (orig_ex_style & WS_EX_LAYERED_BIT) != 0;

        let record = if already_layered {
            // Iron rule: probe GetLayeredWindowAttributes first. If it fails (UpdateLayeredWindow
            // self-drawn window such as WeChat, or UIPI denial), NEVER call
            // SetLayeredWindowAttributes or SetWindowLongPtrW.
            let saved = self.ops.get_layered_attributes(hwnd)?;
            if !self.ops.set_layered_attributes(
                hwnd,
                saved.color_key,
                CLOAK_LAYERED_ALPHA,
                LWA_ALPHA_FLAG,
            ) {
                return None;
            }
            ActiveLayeredCloak {
                hwnd,
                orig_ex_style,
                original_layered: Some(saved),
            }
        } else {
            let layered_ex_style = orig_ex_style | WS_EX_LAYERED_BIT;
            if !self.ops.set_ex_style(hwnd, layered_ex_style) {
                return None;
            }
            if !self
                .ops
                .set_layered_attributes(hwnd, 0, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG)
            {
                // UIPI / unexpected failure after adding WS_EX_LAYERED: roll back cleanly.
                let _ = self.ops.set_ex_style(hwnd, orig_ex_style);
                return None;
            }
            ActiveLayeredCloak {
                hwnd,
                orig_ex_style,
                original_layered: None,
            }
        };

        // Phase 3: Re-lock only to register the active cloak (or detect a concurrent emergency
        // recovery that occurred while our Win32 calls were in flight).
        let registration = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.emergency_seq != my_emergency_seq {
                // Keep `hwnd` in `in_flight_hwnds` and record it in `restoring_records` until the
                // out-of-lock rollback completes so neither a concurrent `try_cloak` nor a second
                // `emergency_restore_all()` can miss or race with the undo.
                guard.restoring_records.insert(hwnd, record);
                in_flight_cleanup.clear_restoring = true;
                None
            } else {
                guard.in_flight_hwnds.remove(&hwnd);
                in_flight_cleanup.active = false;
                let token_id = alloc_token_id(&mut guard.next_token_id);
                let mut tokens = HashSet::with_capacity(1);
                tokens.insert(token_id);
                guard.by_hwnd.insert(hwnd, ActiveHwndCloakEntry { record, tokens });
                guard.token_to_hwnd.insert(token_id, hwnd);
                Some(token_id)
            }
        };

        match registration {
            Some(token_id) => {
                self.cvar.notify_all();
                Some(LayeredRestoreGuard {
                    ledger: Arc::clone(self),
                    token_id,
                    hwnd,
                    restored: false,
                })
            }
            None => {
                // Emergency restore raced while cloaking was in flight: immediately undo outside
                // lock while `in_flight_cleanup` keeps `hwnd` serialized and emergency-tracked.
                restore_record_via_ops(&self.ops, &record);
                None
            }
        }
    }

    fn release_token(&self, token_id: u64) {
        let record_to_restore = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(hwnd) = guard.token_to_hwnd.remove(&token_id) else {
                return;
            };
            let remove_entry = match guard.by_hwnd.get_mut(&hwnd) {
                Some(entry) => {
                    entry.tokens.remove(&token_id);
                    entry.tokens.is_empty()
                }
                None => false,
            };
            if remove_entry {
                guard.by_hwnd.remove(&hwnd).map(|entry| {
                    // Hold `hwnd` in `in_flight_hwnds` and track in `restoring_records` across the
                    // unlocked Win32 restore so concurrent `try_cloak(hwnd)` waits for the clean
                    // restored style and concurrent `emergency_restore_all()` still restores
                    // synchronously before returning.
                    guard.in_flight_hwnds.insert(hwnd);
                    guard.restoring_records.insert(hwnd, entry.record);
                    entry.record
                })
            } else {
                None
            }
        };

        // CRITICAL: perform Win32 restoration outside any mutex.
        if let Some(record) = record_to_restore {
            let _cleanup = CloakInFlightCleanup {
                ledger: self,
                hwnd: record.hwnd,
                clear_restoring: true,
                active: true,
            };
            restore_record_via_ops(&self.ops, &record);
        }
    }

    /// Drains every active (and in-flight restoring) cloak from the registry, releases the mutex
    /// BEFORE any Win32 call, and restores original opacity/layered attributes and `GWL_EXSTYLE`
    /// for each tracked HWND.
    ///
    /// 100% idempotent and safe from panic hooks, console ctrl handlers, hotkey handlers, or `Drop`.
    pub fn emergency_restore_all(&self) {
        let records: Vec<ActiveLayeredCloak> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.emergency_seq = guard.emergency_seq.wrapping_add(1);
            guard.token_to_hwnd.clear();
            let mut drained: Vec<ActiveLayeredCloak> = guard
                .by_hwnd
                .drain()
                .map(|(_, entry)| entry.record)
                .collect();
            for (_, rec) in guard.restoring_records.drain() {
                if !drained.iter().any(|existing| existing.hwnd == rec.hwnd) {
                    drained.push(rec);
                }
            }
            drained
        };

        // CRITICAL: mutex has been dropped before any Win32 call!
        for record in &records {
            restore_record_via_ops(&self.ops, record);
        }
    }
}

#[inline]
fn alloc_token_id(counter: &mut u64) -> u64 {
    *counter = counter.wrapping_add(1).max(1);
    *counter
}

/// Generic RAII restoration token returned by [`LayeredCloakLedger::try_cloak`] and
/// [`try_cloak_via_layered_alpha_with_ops`].
pub struct LayeredRestoreGuard<O: LayeredWindowOps + Send + Sync + 'static> {
    ledger: Arc<LayeredCloakLedger<O>>,
    token_id: u64,
    hwnd: isize,
    restored: bool,
}

impl<O: LayeredWindowOps + Send + Sync + 'static> fmt::Debug for LayeredRestoreGuard<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LayeredRestoreGuard")
            .field("hwnd", &self.hwnd)
            .field("token_id", &self.token_id)
            .field("restored", &self.restored)
            .finish()
    }
}

impl<O: LayeredWindowOps + Send + Sync + 'static> LayeredRestoreGuard<O> {
    /// Returns the `HWND` cloaked by this guard.
    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Consumes this guard and immediately restores the window's original opacity/layered
    /// attributes and `GWL_EXSTYLE` (100% idempotent).
    pub fn restore(mut self) {
        self.restore_inner();
    }

    fn restore_inner(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        self.ledger.release_token(self.token_id);
    }
}

impl<O: LayeredWindowOps + Send + Sync + 'static> Drop for LayeredRestoreGuard<O> {
    fn drop(&mut self) {
        self.restore_inner();
    }
}

/// Testable helper forwarding directly to [`LayeredCloakLedger::try_cloak`].
pub fn try_cloak_via_layered_alpha_with_ops<O: LayeredWindowOps + Send + Sync + 'static>(
    ledger: &Arc<LayeredCloakLedger<O>>,
    hwnd: isize,
) -> Option<LayeredRestoreGuard<O>> {
    ledger.try_cloak(hwnd)
}

static GLOBAL_LAYERED_CLOAK_LEDGER: OnceLock<Arc<LayeredCloakLedger<Win32LayeredWindowOps>>> =
    OnceLock::new();

fn global_layered_cloak_ledger() -> &'static Arc<LayeredCloakLedger<Win32LayeredWindowOps>> {
    GLOBAL_LAYERED_CLOAK_LEDGER.get_or_init(|| LayeredCloakLedger::new(Win32LayeredWindowOps))
}

/// RAII token representing a window cloaked at `LWA_ALPHA = 1` via [`try_cloak_via_layered_alpha`].
///
/// Calling [`LayeredRestoreToken::restore`] or dropping the token idempotently restores the
/// window's original opacity/layered attributes and `GWL_EXSTYLE`. Every live token is also
/// tracked in the process-global emergency registry drained by
/// [`emergency_restore_all_layered_cloaks`] / [`crate::explorer_guard::emergency_restore_all`].
pub struct LayeredRestoreToken {
    inner: LayeredRestoreGuard<Win32LayeredWindowOps>,
}

impl fmt::Debug for LayeredRestoreToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LayeredRestoreToken")
            .field("hwnd", &self.inner.hwnd())
            .finish()
    }
}

impl LayeredRestoreToken {
    /// Returns the `HWND` protected by this restoration token.
    #[inline]
    pub fn hwnd(&self) -> isize {
        self.inner.hwnd()
    }

    /// Consumes this token and restores original opacity/layered attributes and `GWL_EXSTYLE`.
    pub fn restore(self) {
        self.inner.restore();
    }
}

/// Attempts to cloak `hwnd` to `LWA_ALPHA = 1` (invisible yet live for WGC capture), returning a
/// [`LayeredRestoreToken`] on success.
///
/// Returns `None` without modifying the window when `hwnd` is invalid, uses `UpdateLayeredWindow`
/// (`WS_EX_LAYERED` set with `GetLayeredWindowAttributes` failing), or is protected by UIPI
/// (automatically rolling back `GWL_EXSTYLE` if `SetLayeredWindowAttributes` fails).
pub fn try_cloak_via_layered_alpha(hwnd: isize) -> Option<LayeredRestoreToken> {
    global_layered_cloak_ledger()
        .try_cloak(hwnd)
        .map(|inner| LayeredRestoreToken { inner })
}

/// Immediately and idempotently restores every window currently cloaked by
/// [`try_cloak_via_layered_alpha`], releasing the global registry lock BEFORE invoking any Win32
/// API.
///
/// Always invoked from [`crate::explorer_guard::emergency_restore_all`].
pub fn emergency_restore_all_layered_cloaks() {
    global_layered_cloak_ledger().emergency_restore_all();
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    // --- Mock LayeredWindowOps ---

    #[derive(Debug, Clone)]
    struct MockWindow {
        alive: bool,
        ex_style: isize,
        /// `None` models a non-layered window OR an `UpdateLayeredWindow` window where
        /// `GetLayeredWindowAttributes` returns FALSE/Err.
        layered_attrs: Option<SavedLayeredAttributes>,
        fail_get_ex_style: bool,
        fail_set_ex_style: bool,
        fail_set_layered: bool,
    }

    impl MockWindow {
        fn normal(ex_style: isize) -> Self {
            Self {
                alive: true,
                ex_style,
                layered_attrs: None,
                fail_get_ex_style: false,
                fail_set_ex_style: false,
                fail_set_layered: false,
            }
        }

        fn update_layered(extra_ex_style: isize) -> Self {
            Self {
                alive: true,
                ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
                layered_attrs: None, // GetLayeredWindowAttributes fails!
                fail_get_ex_style: false,
                fail_set_ex_style: false,
                fail_set_layered: false,
            }
        }

        fn lwa_layered(extra_ex_style: isize, attrs: SavedLayeredAttributes) -> Self {
            Self {
                alive: true,
                ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
                layered_attrs: Some(attrs),
                fail_get_ex_style: false,
                fail_set_ex_style: false,
                fail_set_layered: false,
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum LayeredCall {
        GetExStyle(isize),
        SetExStyle(isize, isize),
        GetLayered(isize),
        SetLayered(isize, u32, u8, u32),
    }

    type BeforeSetLayeredHook = Arc<dyn Fn(isize, u8) + Send + Sync>;

    #[derive(Default)]
    struct MockLayeredOps {
        windows: Mutex<HashMap<isize, MockWindow>>,
        calls: Mutex<Vec<LayeredCall>>,
        on_win32_call: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
        on_before_set_layered: Mutex<Option<BeforeSetLayeredHook>>,
    }

    impl MockLayeredOps {
        fn with_windows(entries: impl IntoIterator<Item = (isize, MockWindow)>) -> Self {
            Self {
                windows: Mutex::new(entries.into_iter().collect()),
                calls: Mutex::new(Vec::new()),
                on_win32_call: Mutex::new(None),
                on_before_set_layered: Mutex::new(None),
            }
        }

        fn set_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
            *self.on_win32_call.lock().unwrap() = Some(hook);
        }

        fn set_before_set_layered_hook(&self, hook: Option<BeforeSetLayeredHook>) {
            *self.on_before_set_layered.lock().unwrap() = hook;
        }

        fn fire_hook(&self) {
            let hook = self.on_win32_call.lock().unwrap().clone();
            if let Some(h) = hook {
                h();
            }
        }

        fn fire_before_set_layered(&self, hwnd: isize, alpha: u8) {
            let hook = self.on_before_set_layered.lock().unwrap().clone();
            if let Some(h) = hook {
                h(hwnd, alpha);
            }
        }

        fn take_calls(&self) -> Vec<LayeredCall> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }

        fn calls(&self) -> Vec<LayeredCall> {
            self.calls.lock().unwrap().clone()
        }

        fn window(&self, hwnd: isize) -> MockWindow {
            self.windows.lock().unwrap().get(&hwnd).cloned().unwrap()
        }
    }

    impl LayeredWindowOps for MockLayeredOps {
        fn is_window(&self, hwnd: isize) -> bool {
            self.fire_hook();
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .is_some_and(|w| w.alive)
        }

        fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
            self.fire_hook();
            self.calls.lock().unwrap().push(LayeredCall::GetExStyle(hwnd));
            let map = self.windows.lock().unwrap();
            let w = map.get(&hwnd)?;
            if !w.alive || w.fail_get_ex_style {
                return None;
            }
            Some(w.ex_style)
        }

        fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
            self.fire_hook();
            self.calls
                .lock()
                .unwrap()
                .push(LayeredCall::SetExStyle(hwnd, ex_style));
            let mut map = self.windows.lock().unwrap();
            let Some(w) = map.get_mut(&hwnd) else {
                return false;
            };
            if !w.alive || w.fail_set_ex_style {
                return false;
            }
            w.ex_style = ex_style;
            true
        }

        fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
            self.fire_hook();
            self.calls
                .lock()
                .unwrap()
                .push(LayeredCall::GetLayered(hwnd));
            let map = self.windows.lock().unwrap();
            let w = map.get(&hwnd)?;
            if !w.alive {
                return None;
            }
            w.layered_attrs
        }

        fn set_layered_attributes(
            &self,
            hwnd: isize,
            color_key: u32,
            alpha: u8,
            flags: u32,
        ) -> bool {
            self.fire_hook();
            self.fire_before_set_layered(hwnd, alpha);
            self.calls.lock().unwrap().push(LayeredCall::SetLayered(
                hwnd, color_key, alpha, flags,
            ));
            let mut map = self.windows.lock().unwrap();
            let Some(w) = map.get_mut(&hwnd) else {
                return false;
            };
            if !w.alive || w.fail_set_layered {
                return false;
            }
            w.layered_attrs = Some(SavedLayeredAttributes {
                color_key,
                alpha,
                flags,
            });
            true
        }
    }

    // --- Mock MinAnimateOps ---

    struct MockMinAnimateOps {
        current: Mutex<Option<i32>>,
        set_calls: Mutex<Vec<(i32, u32)>>,
        get_calls: Mutex<usize>,
        fail_set: AtomicBool,
        on_win32_call: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    }

    impl MockMinAnimateOps {
        fn new(initial: Option<i32>) -> Self {
            Self {
                current: Mutex::new(initial),
                set_calls: Mutex::new(Vec::new()),
                get_calls: Mutex::new(0),
                fail_set: AtomicBool::new(false),
                on_win32_call: Mutex::new(None),
            }
        }

        fn set_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
            *self.on_win32_call.lock().unwrap() = Some(hook);
        }

        fn fire_hook(&self) {
            let hook = self.on_win32_call.lock().unwrap().clone();
            if let Some(h) = hook {
                h();
            }
        }

        fn current(&self) -> Option<i32> {
            *self.current.lock().unwrap()
        }

        fn set_calls(&self) -> Vec<(i32, u32)> {
            self.set_calls.lock().unwrap().clone()
        }

        fn get_calls(&self) -> usize {
            *self.get_calls.lock().unwrap()
        }
    }

    impl MinAnimateOps for MockMinAnimateOps {
        fn get_min_animate(&self) -> Option<i32> {
            self.fire_hook();
            *self.get_calls.lock().unwrap() += 1;
            *self.current.lock().unwrap()
        }

        fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
            self.fire_hook();
            self.set_calls.lock().unwrap().push((value, update_flags));
            if self.fail_set.load(Ordering::Acquire) {
                return false;
            }
            *self.current.lock().unwrap() = Some(value);
            true
        }
    }

    // --- Layered Cloak Tests ---

    #[test]
    fn update_layered_window_returns_none_and_never_mutates_style_or_attributes() {
        let hwnd = 0x1001;
        let orig_style = 0x0000_0100 | WS_EX_LAYERED_BIT;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::update_layered(0x0000_0100),
        )]));

        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd);
        assert!(token.is_none(), "UpdateLayeredWindow must refuse cloaking");
        assert_eq!(ledger.active_count(), 0);
        assert!(!ledger.is_cloaked(hwnd));

        let calls = ledger.ops().calls();
        assert_eq!(
            calls,
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::GetLayered(hwnd),
            ],
            "MUST NEVER call SetLayeredWindowAttributes or SetWindowLongPtrW on UpdateLayeredWindow"
        );
        assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
    }

    #[test]
    fn already_layered_lwa_window_cloaks_and_restores_exact_saved_attributes() {
        let hwnd = 0x1002;
        let saved = SavedLayeredAttributes {
            color_key: 0x00AA_BBCC,
            alpha: 210,
            flags: LWA_ALPHA_FLAG | LWA_COLORKEY_FLAG,
        };
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::lwa_layered(0x0000_0008, saved),
        )]));

        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd)
            .expect("LWA-managed layered window should cloak cleanly");
        assert_eq!(token.hwnd(), hwnd);
        assert_eq!(ledger.active_count(), 1);
        assert_eq!(
            ledger.ops().window(hwnd).layered_attrs,
            Some(SavedLayeredAttributes {
                color_key: saved.color_key,
                alpha: CLOAK_LAYERED_ALPHA,
                flags: LWA_ALPHA_FLAG,
            })
        );

        token.restore();
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs, Some(saved));
        assert_eq!(
            ledger.ops().calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::GetLayered(hwnd),
                LayeredCall::SetLayered(hwnd, saved.color_key, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG),
                LayeredCall::SetLayered(hwnd, saved.color_key, saved.alpha, saved.flags),
            ]
        );
    }

    #[test]
    fn uipi_denial_on_set_layered_rolls_back_ex_style_and_leaves_ledger_empty() {
        let hwnd = 0x2001;
        let orig_ex_style = 0x0004_0100;
        let mut win = MockWindow::normal(orig_ex_style);
        win.fail_set_layered = true;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd);
        assert!(token.is_none());
        assert_eq!(ledger.active_count(), 0);
        assert!(!ledger.is_cloaked(hwnd));
        assert_eq!(
            ledger.ops().window(hwnd).ex_style,
            orig_ex_style,
            "GWL_EXSTYLE must be cleanly rolled back on SetLayeredWindowAttributes failure"
        );
        assert_eq!(
            ledger.ops().calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::SetExStyle(hwnd, orig_ex_style | WS_EX_LAYERED_BIT),
                LayeredCall::SetLayered(hwnd, 0, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG),
                LayeredCall::SetExStyle(hwnd, orig_ex_style),
            ]
        );
    }

    #[test]
    fn uipi_denial_on_set_ex_style_does_not_call_set_layered_or_rollback() {
        let hwnd = 0x2002;
        let mut win = MockWindow::normal(0);
        win.fail_set_ex_style = true;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

        assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).is_none());
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(
            ledger.ops().calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
            ]
        );
    }

    #[test]
    fn uipi_denial_on_already_layered_lwa_window_returns_none_without_mutating_ex_style() {
        let hwnd = 0x2003;
        let saved = SavedLayeredAttributes {
            color_key: 0x0010_2030,
            alpha: 200,
            flags: LWA_ALPHA_FLAG,
        };
        let mut win = MockWindow::lwa_layered(0x0000_0008, saved);
        win.fail_set_layered = true;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd, win)]));

        assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).is_none());
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs, Some(saved));
        assert_eq!(
            ledger.ops().calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::GetLayered(hwnd),
                LayeredCall::SetLayered(hwnd, saved.color_key, CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG),
            ]
        );
    }

    #[test]
    fn normal_window_restore_and_drop_are_idempotent_including_zero_ex_style() {
        let hwnd = 0x3001;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::normal(0),
        )]));

        // Explicit restore() path (also runs Drop afterward -> must not double-restore).
        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        assert_eq!(token.hwnd(), hwnd);
        assert_eq!(ledger.ops().window(hwnd).ex_style, WS_EX_LAYERED_BIT);
        assert_eq!(
            ledger.ops().window(hwnd).layered_attrs,
            Some(SavedLayeredAttributes {
                color_key: 0,
                alpha: 1,
                flags: LWA_ALPHA_FLAG,
            })
        );
        token.restore();

        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).ex_style, 0);
        assert_eq!(
            ledger.ops().take_calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
                LayeredCall::SetLayered(hwnd, 0, 1, LWA_ALPHA_FLAG),
                LayeredCall::SetLayered(hwnd, 0, 255, LWA_ALPHA_FLAG),
                LayeredCall::SetExStyle(hwnd, 0),
            ]
        );

        // Implicit Drop path.
        {
            let _token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
            assert_eq!(ledger.active_count(), 1);
        }
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).ex_style, 0);
        assert_eq!(
            ledger.ops().calls(),
            vec![
                LayeredCall::GetExStyle(hwnd),
                LayeredCall::SetExStyle(hwnd, WS_EX_LAYERED_BIT),
                LayeredCall::SetLayered(hwnd, 0, 1, LWA_ALPHA_FLAG),
                LayeredCall::SetLayered(hwnd, 0, 255, LWA_ALPHA_FLAG),
                LayeredCall::SetExStyle(hwnd, 0),
            ]
        );
    }

    #[test]
    fn emergency_restore_all_layered_cloaks_is_idempotent_and_double_call_safe() {
        let hwnd_normal = 0x4001;
        let hwnd_lwa = 0x4002;
        let orig_normal_style = 0x0000_0100;
        let saved_lwa = SavedLayeredAttributes {
            color_key: 0x0012_3456,
            alpha: 180,
            flags: LWA_ALPHA_FLAG,
        };
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([
            (hwnd_normal, MockWindow::normal(orig_normal_style)),
            (hwnd_lwa, MockWindow::lwa_layered(0x0000_0020, saved_lwa)),
        ]));

        let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_normal).unwrap();
        let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_lwa).unwrap();
        assert_eq!(ledger.active_count(), 2);
        let _ = ledger.ops().take_calls();

        // First emergency restore restores both windows.
        ledger.emergency_restore_all();
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd_normal).ex_style, orig_normal_style);
        assert_eq!(
            ledger.ops().window(hwnd_normal).layered_attrs.unwrap().alpha,
            255
        );
        assert_eq!(ledger.ops().window(hwnd_lwa).layered_attrs, Some(saved_lwa));
        let first_emergency_calls = ledger.ops().take_calls();
        assert_eq!(first_emergency_calls.len(), 3); // normal: SetLayered + SetExStyle; lwa: SetLayered

        // Second emergency restore must be a strict no-op.
        ledger.emergency_restore_all();
        assert!(ledger.ops().calls().is_empty());

        // Subsequent explicit restore() and Drop of original tokens must also be strict no-ops.
        t1.restore();
        drop(t2);
        assert!(ledger.ops().calls().is_empty());
    }

    #[test]
    fn overlapping_cloaks_on_same_hwnd_preserve_true_pre_cloak_state() {
        let hwnd = 0x5001;
        let orig_style = 0x0000_0100;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::normal(orig_style),
        )]));

        let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        assert_eq!(ledger.active_count(), 1);

        // Dropping first token keeps window cloaked while second token is active.
        drop(t1);
        assert!(ledger.is_cloaked(hwnd));
        assert_eq!(
            ledger.ops().window(hwnd).ex_style,
            orig_style | WS_EX_LAYERED_BIT
        );
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

        // Dropping last token restores true original opacity (255) and non-layered ex_style.
        t2.restore();
        assert!(!ledger.is_cloaked(hwnd));
        assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
    }

    #[test]
    fn layered_cloak_rejects_null_and_dead_hwnds() {
        let hwnd_dead = 0x6001;
        let mut dead = MockWindow::normal(0);
        dead.alive = false;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(hwnd_dead, dead)]));

        assert!(try_cloak_via_layered_alpha_with_ops(&ledger, 0).is_none());
        assert!(try_cloak_via_layered_alpha_with_ops(&ledger, hwnd_dead).is_none());
        assert!(try_cloak_via_layered_alpha_with_ops(&ledger, 0x9999).is_none());
        assert!(ledger.ops().calls().is_empty());
        assert_eq!(ledger.active_count(), 0);
    }

    // --- MinAnimateSuppressor Tests ---

    #[test]
    fn min_animate_refcount_nesting_and_zero_spif_flags() {
        let state = MinAnimateState::new(MockMinAnimateOps::new(Some(1)));

        let g1 = state.acquire_with_delay(Duration::ZERO);
        assert_eq!(state.active_count(), 1);
        assert!(state.is_suppressed());
        assert_eq!(state.ops().current(), Some(0));
        assert_eq!(state.ops().get_calls(), 1);
        assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

        let g2 = state.acquire_with_delay(Duration::ZERO);
        assert_eq!(state.active_count(), 2);
        assert_eq!(state.ops().get_calls(), 1);
        assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

        drop(g1);
        assert_eq!(state.active_count(), 1);
        assert!(state.is_suppressed());
        assert_eq!(state.ops().current(), Some(0));
        assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

        drop(g2);
        assert_eq!(state.active_count(), 0);
        assert!(!state.is_suppressed());
        assert_eq!(state.ops().current(), Some(1));
        assert_eq!(state.ops().set_calls(), vec![(0, 0), (1, 0)]);
        assert!(
            state.ops().set_calls().iter().all(|&(_, flags)| flags == 0),
            "SPI_SETANIMATION must never pass SPIF_SENDCHANGE or SPIF_UPDATEINIFILE"
        );
    }

    #[test]
    fn min_animate_60ms_delayed_restore_is_cancelled_by_reacquire_and_worker_exits_cleanly() {
        let state = MinAnimateState::with_idle_exit_grace(
            MockMinAnimateOps::new(Some(1)),
            Duration::from_millis(60),
        );

        let g1 = state.acquire_with_delay(Duration::from_millis(60));
        assert_eq!(state.ops().current(), Some(0));
        drop(g1);

        // Inside the 60ms delay window: still suppressed with pending restore.
        std::thread::sleep(Duration::from_millis(20));
        assert!(state.is_suppressed());
        assert!(state.has_pending_restore());
        assert_eq!(state.ops().current(), Some(0));

        // Re-acquire cancels the pending restore without re-querying OS or setting again.
        let g2 = state.acquire_with_delay(Duration::from_millis(60));
        assert!(!state.has_pending_restore());
        assert_eq!(state.ops().get_calls(), 1);
        assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

        // Wait past g1's original 60ms deadline — MUST stay suppressed while g2 is held!
        std::thread::sleep(Duration::from_millis(75));
        assert!(state.is_suppressed());
        assert_eq!(state.ops().current(), Some(0));
        assert_eq!(state.ops().set_calls(), vec![(0, 0)]);

        // Drop g2 and wait for delayed restore to fire.
        drop(g2);
        let deadline = Instant::now() + Duration::from_millis(500);
        while state.is_suppressed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!state.is_suppressed());
        assert_eq!(state.ops().current(), Some(1));
        assert_eq!(state.ops().set_calls(), vec![(0, 0), (1, 0)]);

        // Worker thread must exit cleanly after idle grace.
        let exit_deadline = Instant::now() + Duration::from_millis(500);
        while state.worker_running() && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!state.worker_running());
    }

    #[test]
    fn min_animate_emergency_restore_is_idempotent_and_cancels_pending_timer() {
        // Case A: Emergency restore while guard is held.
        let state_a = MinAnimateState::new(MockMinAnimateOps::new(Some(1)));
        let g = state_a.acquire_with_delay(Duration::from_millis(60));
        assert_eq!(state_a.ops().current(), Some(0));

        state_a.emergency_restore();
        assert!(!state_a.is_suppressed());
        assert_eq!(state_a.ops().current(), Some(1));
        assert_eq!(state_a.ops().set_calls(), vec![(0, 0), (1, 0)]);

        // Second emergency restore & subsequent guard drop must both be no-ops.
        state_a.emergency_restore();
        drop(g);
        assert_eq!(state_a.ops().set_calls(), vec![(0, 0), (1, 0)]);

        // Case B: Emergency restore while delayed restore is pending.
        let state_b = MinAnimateState::with_idle_exit_grace(
            MockMinAnimateOps::new(Some(1)),
            Duration::from_millis(40),
        );
        let g = state_b.acquire_with_delay(Duration::from_millis(80));
        drop(g);
        assert!(state_b.has_pending_restore());

        state_b.emergency_restore();
        assert!(!state_b.has_pending_restore());
        assert!(!state_b.is_suppressed());
        assert_eq!(state_b.ops().current(), Some(1));
        assert_eq!(state_b.ops().set_calls(), vec![(0, 0), (1, 0)]);

        // Wait past the original 80ms timer deadline: cancelled timer must NOT call set_min_animate again.
        std::thread::sleep(Duration::from_millis(110));
        assert_eq!(state_b.ops().set_calls(), vec![(0, 0), (1, 0)]);
    }

    #[test]
    fn min_animate_noop_when_os_already_disabled() {
        let state = MinAnimateState::new(MockMinAnimateOps::new(Some(0)));
        let g = state.acquire_with_delay(Duration::from_millis(60));
        assert!(!state.is_suppressed());
        assert!(state.ops().set_calls().is_empty());
        drop(g);
        assert!(!state.has_pending_restore());
        assert!(!state.worker_running());
        assert!(state.ops().set_calls().is_empty());
        state.emergency_restore();
        assert!(state.ops().set_calls().is_empty());
    }

    #[test]
    fn no_mutex_is_held_during_any_win32_ops_callback() {
        // Re-acquiring internal ledger / state mutexes FROM INSIDE mock Win32 callbacks would
        // immediately deadlock if any Win32 API were ever called while holding a lock.
        let hwnd = 0x7001;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::normal(0x0000_0100),
        )]));
        let ledger_probe = Arc::clone(&ledger);
        ledger.ops().set_hook(Arc::new(move || {
            let _ = ledger_probe.active_count();
            let _ = ledger_probe.is_cloaked(hwnd);
        }));

        let t1 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        t1.restore();
        let t2 = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        ledger.emergency_restore_all();
        drop(t2);

        let min_state = MinAnimateState::with_idle_exit_grace(
            MockMinAnimateOps::new(Some(1)),
            Duration::from_millis(40),
        );
        let min_probe = Arc::clone(&min_state);
        min_state.ops().set_hook(Arc::new(move || {
            let _ = min_probe.active_count();
            let _ = min_probe.is_suppressed();
            let _ = min_probe.generation();
        }));

        let g1 = min_state.acquire_with_delay(Duration::ZERO);
        drop(g1);
        let g2 = min_state.acquire_with_delay(Duration::from_millis(20));
        drop(g2);
        let deadline = Instant::now() + Duration::from_millis(400);
        while min_state.is_suppressed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!min_state.is_suppressed());
        let g3 = min_state.acquire_with_delay(Duration::from_millis(60));
        min_state.emergency_restore();
        drop(g3);
    }

    #[test]
    fn min_animate_suppress_with_is_zero_side_effect_when_os_already_zero_and_restores_when_one() {
        // Case 1: OS orig_min_animate == 0 -> 100% No-op (0 SPI_SETANIMATION on entry or Drop).
        let ops_zero = Arc::new(MockMinAnimateOps::new(Some(0)));
        {
            let guard = MinAnimateSuppressor::suppress_with(Arc::clone(&ops_zero));
            assert!(!guard.is_suppressed());
            assert_eq!(ops_zero.get_calls(), 1);
            assert!(ops_zero.set_calls().is_empty());
            assert_eq!(ops_zero.current(), Some(0));
        }
        assert!(
            ops_zero.set_calls().is_empty(),
            "Drop must NEVER mutate iMinAnimate back to 1 when OS original value was 0"
        );
        assert_eq!(ops_zero.current(), Some(0));

        // Case 2: OS orig_min_animate == 1 (e.g. Shell animations off while OS animations on) ->
        // silently suppresses to 0 (flags = 0) and restores 1 (flags = 0) on Drop.
        let ops_one = Arc::new(MockMinAnimateOps::new(Some(1)));
        {
            let guard = MinAnimateSuppressor::suppress_with(Arc::clone(&ops_one));
            assert!(guard.is_suppressed());
            assert_eq!(ops_one.current(), Some(0));
            assert_eq!(ops_one.set_calls(), vec![(0, 0)]);
        }
        assert_eq!(ops_one.current(), Some(1));
        assert_eq!(ops_one.set_calls(), vec![(0, 0), (1, 0)]);
    }

    #[test]
    fn in_flight_restore_blocks_concurrent_recloak_until_orig_style_is_restored() {
        let hwnd = 0x8001;
        let orig_style = 0x0000_0100;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::normal(orig_style),
        )]));

        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        let _ = ledger.ops().take_calls();

        // Pause Thread 1 right BEFORE `set_layered_attributes(255)` inside `release_token`'s
        // unlocked restore window while `WS_EX_LAYERED` + `alpha = 1` are still active on `hwnd`.
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let entered_hook = Arc::clone(&entered);
        let release_hook = Arc::clone(&release);
        let pause_once = Arc::new(AtomicBool::new(true));
        ledger
            .ops()
            .set_before_set_layered_hook(Some(Arc::new(move |h, alpha| {
                if h == hwnd && alpha == 255 && pause_once.swap(false, Ordering::AcqRel) {
                    {
                        let mut flag = entered_hook.0.lock().unwrap();
                        *flag = true;
                    }
                    entered_hook.1.notify_all();
                    let mut go = release_hook.0.lock().unwrap();
                    while !*go {
                        go = release_hook.1.wait(go).unwrap();
                    }
                }
            })));

        let h1 = std::thread::spawn(move || {
            token.restore();
        });

        // Wait until Thread 1 is inside the unlocked restore window.
        {
            let mut flag = entered.0.lock().unwrap();
            while !*flag {
                flag = entered.1.wait(flag).unwrap();
            }
        }
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(
            ledger.ops().window(hwnd).ex_style,
            orig_style | WS_EX_LAYERED_BIT
        );
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

        // Concurrent `try_cloak(hwnd)` MUST block on `in_flight_hwnds` until restore completes
        // instead of observing stale `WS_EX_LAYERED / alpha = 1`.
        let ledger_recloak = Arc::clone(&ledger);
        let h2 = std::thread::spawn(move || {
            try_cloak_via_layered_alpha_with_ops(&ledger_recloak, hwnd)
        });

        std::thread::sleep(Duration::from_millis(25));
        assert!(
            ledger
                .ops()
                .calls()
                .iter()
                .all(|c| !matches!(c, LayeredCall::GetExStyle(_))),
            "concurrent try_cloak must wait on in_flight_hwnds before probing GWL_EXSTYLE"
        );

        // Unblock Thread 1's restore; Thread 2 must then observe the clean restored non-layered window.
        {
            let mut go = release.0.lock().unwrap();
            *go = true;
        }
        release.1.notify_all();

        h1.join().unwrap();
        let token2 = h2.join().unwrap().expect("re-cloak after restore must succeed");
        let rec = ledger
            .active_record(hwnd)
            .expect("re-cloaked hwnd must be registered");
        assert_eq!(rec.orig_ex_style, orig_style);
        assert_eq!(
            rec.original_layered, None,
            "re-cloak must NOT capture stale WS_EX_LAYERED / alpha=1 as original state"
        );

        ledger.ops().set_before_set_layered_hook(None);
        token2.restore();
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
    }

    #[test]
    fn emergency_restore_during_in_flight_restore_synchronously_restores_window() {
        let hwnd = 0x8002;
        let orig_style = 0x0000_0100;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockWindow::normal(orig_style),
        )]));

        let token = try_cloak_via_layered_alpha_with_ops(&ledger, hwnd).unwrap();
        let _ = ledger.ops().take_calls();

        // Pause Thread 1 inside `release_token`'s unlocked restore window BEFORE `bAlpha=255` and
        // `orig_ex_style` are written.
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let entered_hook = Arc::clone(&entered);
        let release_hook = Arc::clone(&release);
        let pause_once = Arc::new(AtomicBool::new(true));
        ledger
            .ops()
            .set_before_set_layered_hook(Some(Arc::new(move |h, alpha| {
                if h == hwnd && alpha == 255 && pause_once.swap(false, Ordering::AcqRel) {
                    {
                        let mut flag = entered_hook.0.lock().unwrap();
                        *flag = true;
                    }
                    entered_hook.1.notify_all();
                    let mut go = release_hook.0.lock().unwrap();
                    while !*go {
                        go = release_hook.1.wait(go).unwrap();
                    }
                }
            })));

        let h1 = std::thread::spawn(move || {
            token.restore();
        });

        {
            let mut flag = entered.0.lock().unwrap();
            while !*flag {
                flag = entered.1.wait(flag).unwrap();
            }
        }
        // `by_hwnd` is already empty, yet the window is still cloaked at alpha=1 / WS_EX_LAYERED!
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(
            ledger.ops().window(hwnd).ex_style,
            orig_style | WS_EX_LAYERED_BIT
        );
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 1);

        // Emergency recovery MUST drain `restoring_records` and synchronously restore BEFORE returning,
        // without deadlocking on Thread 1.
        ledger.emergency_restore_all();
        assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);

        // Second emergency_restore_all call while Thread 1 is still paused must be a strict no-op.
        let _ = ledger.ops().take_calls();
        ledger.emergency_restore_all();
        assert!(ledger.ops().calls().is_empty());

        // Release Thread 1 and verify clean final state.
        {
            let mut go = release.0.lock().unwrap();
            *go = true;
        }
        release.1.notify_all();
        h1.join().unwrap();

        ledger.ops().set_before_set_layered_hook(None);
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().window(hwnd).ex_style, orig_style);
        assert_eq!(ledger.ops().window(hwnd).layered_attrs.unwrap().alpha, 255);
    }

    #[test]
    fn min_animate_is_suppressed_remains_true_while_restore_is_in_flight() {
        let state = MinAnimateState::with_idle_exit_grace(
            MockMinAnimateOps::new(Some(1)),
            Duration::from_millis(40),
        );
        let saw_suppressed_during_restore = Arc::new(AtomicBool::new(false));
        let probe_state = Arc::clone(&state);
        let probe_flag = Arc::clone(&saw_suppressed_during_restore);
        state.ops().set_hook(Arc::new(move || {
            // Once `set_min_animate(0, 0)` has run, during the subsequent `set_min_animate(1, 0)`
            // callback `current()` is still `Some(0)` and `is_suppressed()` MUST still be `true`.
            if probe_state.ops().current() == Some(0) && probe_state.active_count() == 0 {
                assert!(
                    probe_state.is_suppressed(),
                    "is_suppressed() must stay true while SPI_SETANIMATION(orig) is in flight"
                );
                probe_flag.store(true, Ordering::Release);
            }
        }));

        let g = state.acquire_with_delay(Duration::from_millis(20));
        assert_eq!(state.ops().current(), Some(0));
        drop(g);

        let deadline = Instant::now() + Duration::from_millis(500);
        while state.is_suppressed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!state.is_suppressed());
        assert_eq!(
            state.ops().current(),
            Some(1),
            "once is_suppressed() turns false, OS iMinAnimate must already be restored"
        );
        assert!(saw_suppressed_during_restore.load(Ordering::Acquire));
    }
}
