//! Windows native thread pool wrappers (`windows-threading`) with strict **MTA vs STA** isolation.
//!
//! # Apartment Discipline (Non-Negotiable)
//! - **MTA Thread Pool (`submit_mta`, `for_each_mta`, `for_each_mut_mta`, `run_mta_blocking`)**:
//!   Backed by the OS Windows Thread Pool (`TrySubmitThreadpoolCallback` / `Pool::with_scope`).
//!   Intended exclusively for:
//!   1. Pure WinRT calls & `IAsyncOperation::join()` (`PackageManager`, `GetLogo`, `BitmapDecoder`,
//!      `PowerManager`, `NetworkInformation`, `Radio`, `GSMTC`),
//!   2. CoreAudio (`IMMDeviceEnumerator`, `IAudioEndpointVolume`),
//!   3. Pure CPU parallel batch processing (image normalization, hashing, filtering).
//!
//!   **NEVER** call `CoInitializeEx(None, COINIT_APARTMENTTHREADED)` or STA-only Shell COM
//!   (`IShellLinkW`, `IShellItemImageFactory`, `IExtractIconW`, `IFileOpenDialog`, OLE
//!   `IDropTarget`) inside these pool tasks — doing so causes `RPC_E_CHANGED_MODE` or contaminates
//!   reused OS pool worker threads!
//! - **Dedicated STA Worker Threads**:
//!   Must remain separate OS threads outside this pool (e.g., Rune UI thread, `apps_launcher` /
//!   `spotlight` icon hydration STA workers, `pick_icon_file`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::raii_handles::is_process_shutting_down;

/// RAII Single-Flight guard backed by an [`AtomicBool`].
///
/// Prevents rapid clicks or OS event storms from piling up duplicate background worker threads:
/// `SingleFlightGuard::try_acquire(&busy)` atomically tests-and-sets `busy` (`Ordering::Acquire`)
/// and unconditionally clears it (`Ordering::Release`) on scope exit or panic unwind.
pub struct SingleFlightGuard<'a> {
    busy: &'a AtomicBool,
}

impl<'a> SingleFlightGuard<'a> {
    /// Attempts to claim the single-flight slot. Returns `None` if another execution is already
    /// in flight.
    #[inline]
    pub fn try_acquire(busy: &'a AtomicBool) -> Option<Self> {
        if busy.swap(true, Ordering::Acquire) {
            None
        } else {
            Some(Self { busy })
        }
    }
}

impl Drop for SingleFlightGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

/// Owned `'static` variant of [`SingleFlightGuard`] for tasks dispatched onto background worker
/// threads where the busy flag is a `'static AtomicBool`.
pub struct StaticSingleFlightGuard {
    busy: &'static AtomicBool,
}

impl StaticSingleFlightGuard {
    /// Attempts to claim the `'static` single-flight slot before spawning/submitting work.
    #[inline]
    pub fn try_acquire(busy: &'static AtomicBool) -> Option<Self> {
        if busy.swap(true, Ordering::Acquire) {
            None
        } else {
            Some(Self { busy })
        }
    }
}

impl Drop for StaticSingleFlightGuard {
    #[inline]
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

/// Submits a single-flight closure onto the OS MTA thread pool.
///
/// If `busy` is already `true`, immediately returns `false` without enqueuing a duplicate task.
/// Otherwise claims `busy`, guarantees `COINIT_MULTITHREADED` initialization on entry, runs `f`,
/// and clears `busy` via RAII [`StaticSingleFlightGuard`] even if `f` unwinds.
#[inline]
pub fn submit_mta_single_flight<F>(busy: &'static AtomicBool, f: F) -> bool
where
    F: FnOnce() + Send + 'static,
{
    let Some(guard) = StaticSingleFlightGuard::try_acquire(busy) else {
        return false;
    };
    submit_mta(move || {
        let _guard = guard;
        f();
    });
    true
}

/// Explicitly ensures COM Multi-Threaded Apartment (`COINIT_MULTITHREADED`) is initialized on the
/// calling worker thread (idempotent; safe when already initialized).
#[inline]
pub fn ensure_mta_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// RAII COM Multi-Threaded Apartment (`COINIT_MULTITHREADED`) scope guard safe for Windows
/// thread-pool workers.
///
/// Calls `CoUninitialize` on drop **only** when this guard successfully initialized/incremented the
/// MTA refcount (`S_OK` or `S_FALSE`) AND the process is not currently inside `ExitProcess` /
/// `LdrShutdownProcess`.
pub struct MtaComGuard {
    should_uninit: bool,
}

impl MtaComGuard {
    /// Enters COM MTA (`COINIT_MULTITHREADED`) on the current thread.
    #[inline]
    pub fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for MtaComGuard {
    fn drop(&mut self) {
        if self.should_uninit && !is_process_shutting_down() {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Submits a fire-and-forget closure onto the OS Windows Thread Pool inside an active MTA COM
/// scope (`COINIT_MULTITHREADED`).
///
/// Safe for WinRT `.join()`, CoreAudio, and background I/O. Never call STA-only Shell COM APIs
/// from inside `f`.
#[inline]
pub fn submit_mta<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    windows_threading::submit(move || {
        let _com = MtaComGuard::enter();
        f();
    });
}

/// Executes `f` in parallel over every immutable element of `slice` on the Windows Thread Pool,
/// waiting until all items finish. Each item runs inside an MTA COM scope.
#[inline]
pub fn for_each_mta<T, F>(slice: &[T], f: F)
where
    T: Sync,
    F: Fn(&T) + Sync,
{
    if slice.is_empty() {
        return;
    }
    windows_threading::for_each(slice.iter(), |item| {
        let _com = MtaComGuard::enter();
        f(item);
    });
}

/// Executes `f` in parallel over every mutable element of `slice` on the Windows Thread Pool,
/// waiting until all items finish. Each item runs inside an MTA COM scope.
#[inline]
pub fn for_each_mut_mta<T, F>(slice: &mut [T], f: F)
where
    T: Send,
    F: Fn(&mut T) + Sync,
{
    if slice.is_empty() {
        return;
    }
    windows_threading::for_each(slice.iter_mut(), |item| {
        let _com = MtaComGuard::enter();
        f(item);
    });
}

/// Executes `f` in parallel across an arbitrary `Send` iterator on the Windows Thread Pool.
#[inline]
pub fn for_each_iter_mta<I, T, F>(iter: I, f: F)
where
    I: Iterator<Item = T>,
    T: Send,
    F: Fn(T) + Sync,
{
    windows_threading::for_each(iter, |item| {
        let _com = MtaComGuard::enter();
        f(item);
    });
}

/// Dispatches `f` onto a clean MTA Windows Thread Pool worker and waits for its result.
///
/// # Important
/// - Guarantees `f` runs on a genuine MTA thread (so WinRT `IAsyncOperation::join()` never runs on
///   a caller's STA thread and never triggers `RPC_E_CHANGED_MODE`).
/// - **NEVER** invoke this from the interactive UI/STA event loop; reserve for background workers,
///   synchronous CLI diagnostics, or unit tests.
pub(crate) fn run_mta_blocking<F, R>(f: F) -> Option<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel::<R>(1);
    submit_mta(move || {
        let res = f();
        let _ = tx.send(res);
    });
    rx.recv().ok()
}

/// Bounded-timeout variant of [`run_mta_blocking`], returning `None` if the MTA task does not
/// finish within `timeout`.
#[allow(dead_code)]
pub(crate) fn run_mta_blocking_timeout<F, R>(timeout: Duration, f: F) -> Option<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel::<R>(1);
    submit_mta(move || {
        let res = f();
        let _ = tx.send(res);
    });
    rx.recv_timeout(timeout).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn submit_mta_completes_concurrent_batch_accurately() {
        const COUNT: usize = 32;
        let counter = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel::<usize>();

        for idx in 0..COUNT {
            let counter_c = Arc::clone(&counter);
            let tx_c = tx.clone();
            submit_mta(move || {
                counter_c.fetch_add(1, Ordering::Relaxed);
                let _ = tx_c.send(idx);
            });
        }
        drop(tx);

        let mut seen = Vec::with_capacity(COUNT);
        while let Ok(v) = rx.recv_timeout(Duration::from_secs(5)) {
            seen.push(v);
        }
        assert_eq!(seen.len(), COUNT);
        assert_eq!(counter.load(Ordering::SeqCst), COUNT);
    }

    #[test]
    fn for_each_mta_and_mut_compute_parallel_batch_accurately() {
        let input: Vec<u32> = (1..=256).collect();
        let sum = AtomicUsize::new(0);
        for_each_mta(&input, |&v| {
            sum.fetch_add(v as usize, Ordering::Relaxed);
        });
        let expected_sum: usize = (1..=256).sum();
        assert_eq!(sum.load(Ordering::SeqCst), expected_sum);

        let mut buf: Vec<u32> = (0..128).collect();
        for_each_mut_mta(&mut buf, |slot| {
            *slot = slot.wrapping_mul(3).wrapping_add(7);
        });
        for (i, &val) in buf.iter().enumerate() {
            assert_eq!(val, (i as u32) * 3 + 7);
        }
    }

    #[test]
    fn run_mta_blocking_returns_result_on_mta_pool() {
        let res = run_mta_blocking(|| 21usize * 2);
        assert_eq!(res, Some(42));
        let timed = run_mta_blocking_timeout(Duration::from_secs(3), || "mta-ok");
        assert_eq!(timed, Some("mta-ok"));
    }

    #[test]
    fn single_flight_guard_blocks_reentry_and_recovers_on_drop_and_unwind() {
        let busy = AtomicBool::new(false);
        {
            let g1 = SingleFlightGuard::try_acquire(&busy);
            assert!(g1.is_some(), "first acquire must succeed");
            assert!(
                busy.load(Ordering::Acquire),
                "busy flag must be true while guard is held"
            );
            assert!(
                SingleFlightGuard::try_acquire(&busy).is_none(),
                "reentrant acquire must be blocked while busy"
            );
            drop(g1);
        }
        assert!(
            !busy.load(Ordering::Acquire),
            "busy flag must reset to false on drop"
        );
        assert!(
            SingleFlightGuard::try_acquire(&busy).is_some(),
            "subsequent acquire after drop must succeed"
        );

        // Verify panic safety: unwinding inside a guarded scope must still release the flag.
        let busy_panic = AtomicBool::new(false);
        let unwind_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = SingleFlightGuard::try_acquire(&busy_panic).expect("acquire before panic");
            assert!(SingleFlightGuard::try_acquire(&busy_panic).is_none());
            panic!("simulated worker failure");
        }));
        assert!(unwind_res.is_err());
        assert!(
            !busy_panic.load(Ordering::Acquire),
            "busy flag must be cleared on panic unwind"
        );
        assert!(SingleFlightGuard::try_acquire(&busy_panic).is_some());

        // Verify multi-threaded single-flight contention allows strictly one winner at a time.
        static CONTENDED_BUSY: AtomicBool = AtomicBool::new(false);
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let accepted_first = submit_mta_single_flight(&CONTENDED_BUSY, move || {
            let _ = entered_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(3));
        });
        assert!(accepted_first);
        entered_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("first worker should enter");

        // Concurrent attempts while worker is running must all be rejected.
        for _ in 0..8 {
            assert!(
                !submit_mta_single_flight(&CONTENDED_BUSY, || {}),
                "concurrent single-flight submission must be rejected"
            );
        }
        let _ = release_tx.send(());

        // Wait until the first worker drops its RAII guard, then a new submission succeeds.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while CONTENDED_BUSY.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!CONTENDED_BUSY.load(Ordering::Acquire));
    }
}
