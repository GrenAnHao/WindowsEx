use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, SPI_GETANIMATION, SPI_SETANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

/// Default delay after the last [`MinAnimateSuppressor`] drops before restoring Windows
/// `ANIMATIONINFO.iMinAnimate`, covering DWM's asynchronous post-handoff frame settle.
pub const DEFAULT_MIN_ANIMATE_RESTORE_DELAY: Duration = Duration::from_millis(60);

/// Idle grace duration before the single delayed-restore timer thread exits cleanly.
const DEFAULT_WORKER_IDLE_EXIT_GRACE: Duration = Duration::from_millis(250);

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
