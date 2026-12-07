//! Lock-free latest-frame mailbox and `SeqCst` Dekker frame-wait handshake separating the WinRT
//! `FrameArrived` producer from the Genie render consumer.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

#[inline]
pub(super) fn pack_size(width: u32, height: u32) -> u64 {
    (u64::from(width) << 32) | u64::from(height)
}

#[inline]
fn unpack_size(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// RAII guard registering an active waiter in [`FrameWaitSignal`] with `SeqCst` ordering so the
/// waiter count is always decremented on normal return or panic unwind.
struct WaiterGuard<'a> {
    waiters: &'a AtomicUsize,
}

impl<'a> WaiterGuard<'a> {
    #[inline]
    fn arm(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self { waiters }
    }
}

impl Drop for WaiterGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Optional waiter signal used only by [`super::capture_single_bgra_frame_with_device`] so live
/// Genie streaming avoids touching any condvar mutex on `FrameArrived`.
///
/// Uses a `SeqCst` Dekker handshake between producer (`frame_seq`/`closed` store -> `waiters` load)
/// and consumer (`waiters` increment -> `signal.lock` -> `frame_seq`/`closed` load) so no wakeup
/// can ever be lost between checking the mailbox and arming the waiter.
pub(super) struct FrameWaitSignal {
    pub(super) waiters: AtomicUsize,
    pub(super) lock: Mutex<u64>,
    cvar: Condvar,
}

impl FrameWaitSignal {
    fn new() -> Self {
        Self {
            waiters: AtomicUsize::new(0),
            lock: Mutex::new(0),
            cvar: Condvar::new(),
        }
    }

    #[inline]
    fn notify_if_waiting(&self, seq: u64) {
        if self.waiters.load(Ordering::SeqCst) == 0 {
            return;
        }
        if let Ok(mut guard) = self.lock.lock() {
            if seq > *guard {
                *guard = seq;
            }
            self.cvar.notify_all();
        }
    }

    fn wait_while_armed<F>(&self, seen_seq: u64, deadline: Instant, is_ready: F) -> bool
    where
        F: Fn() -> bool,
    {
        let _waiter = WaiterGuard::arm(&self.waiters);
        // Fast check immediately after arming `waiters` (`SeqCst` pairs with producer's `SeqCst`
        // publish/close followed by `waiters.load(SeqCst)`).
        if is_ready() {
            return true;
        }
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if is_ready() || *guard > seen_seq {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let rem = deadline.saturating_duration_since(now);
            let (next_guard, wait_res) = self
                .cvar
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
            if is_ready() || *guard > seen_seq {
                return true;
            }
            if wait_res.timed_out() {
                return false;
            }
        }
    }
}

/// Single-slot latest-frame mailbox separating the WinRT `FrameArrived` producer from the Genie
/// VBlank render consumer.
///
/// The mutex protects ONLY an `Option::replace` / `Option::take` pointer swap; displaced frames
/// are returned to the caller so `Direct3D11CaptureFrame::Close()` + `Drop` ALWAYS execute
/// outside the lock.
pub(crate) struct LatestFrameMailbox<T> {
    slot: Mutex<Option<(u64, T)>>,
    frame_seq: AtomicU64,
    last_size: AtomicU64,
    closed: AtomicBool,
    pub(super) signal: FrameWaitSignal,
}

impl<T> LatestFrameMailbox<T> {
    pub(crate) fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            frame_seq: AtomicU64::new(0),
            last_size: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            signal: FrameWaitSignal::new(),
        }
    }

    #[inline]
    pub(crate) fn frame_seq(&self) -> u64 {
        self.frame_seq.load(Ordering::SeqCst)
    }

    #[inline]
    pub(crate) fn last_size(&self) -> (u32, u32) {
        unpack_size(self.last_size.load(Ordering::Acquire))
    }

    #[inline]
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Publishes `frame` as the latest frame, atomically updating `last_size` and incrementing
    /// `frame_seq`. Returns `(assigned_seq, displaced_frame)` where `displaced_frame` MUST be
    /// dropped outside the lock (or contains `frame` back if the mailbox was already closed).
    pub(crate) fn publish(&self, frame: T, width: u32, height: u32) -> (Option<u64>, Option<T>) {
        if self.closed.load(Ordering::SeqCst) {
            return (None, Some(frame));
        }

        let (assigned_seq, displaced) = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if self.closed.load(Ordering::SeqCst) {
                (None, Some(frame))
            } else {
                let new_seq = self.frame_seq.load(Ordering::Relaxed) + 1;
                let prev = guard.replace((new_seq, frame)).map(|(_, old)| old);
                self.last_size
                    .store(pack_size(width, height), Ordering::Release);
                // `SeqCst` store establishes the Dekker ordering before `notify_if_waiting` loads
                // `signal.waiters` (`SeqCst`).
                self.frame_seq.store(new_seq, Ordering::SeqCst);
                (Some(new_seq), prev)
            }
        };

        if let Some(seq) = assigned_seq {
            self.signal.notify_if_waiting(seq);
        }
        (assigned_seq, displaced)
    }

    /// Pops the latest unconsumed `(seq, frame)` from the mailbox without blocking on drops.
    pub(crate) fn take_latest_with_seq(&self) -> Option<(u64, T)> {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    }

    /// Pops the latest unconsumed frame from the mailbox without blocking on drops.
    #[cfg(test)]
    pub(crate) fn take_latest(&self) -> Option<T> {
        self.take_latest_with_seq().map(|(_, frame)| frame)
    }

    /// Marks the mailbox closed and returns any buffered frame so the caller can close/drop it
    /// outside the lock.
    pub(crate) fn close_and_drain(&self) -> Option<T> {
        let drained = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            self.closed.store(true, Ordering::SeqCst);
            guard.take().map(|(_, old)| old)
        };
        self.signal.notify_if_waiting(u64::MAX);
        drained
    }

    pub(super) fn wait_for_frame_until(&self, seen_seq: u64, deadline: Instant) -> bool {
        if self.frame_seq() > seen_seq || self.is_closed() {
            return true;
        }
        self.wait_for_frame_until_armed(seen_seq, deadline)
    }

    pub(super) fn wait_for_frame_until_armed(&self, seen_seq: u64, deadline: Instant) -> bool {
        self.signal.wait_while_armed(seen_seq, deadline, || {
            self.frame_seq.load(Ordering::SeqCst) > seen_seq
                || self.closed.load(Ordering::SeqCst)
        })
    }
}
