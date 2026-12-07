//! Kernel-backed, zero-polling Win32 process exit monitor (`PROCESS_SYNCHRONIZE` +
//! `WaitForMultipleObjects`).
//!
//! Replaces `CreateToolhelp32Snapshot` / `sleep`-loop polling with direct Win32 kernel waits:
//! each watched PID is opened once with `PROCESS_SYNCHRONIZE` via [`OwnedHandle::open_process`]
//! and multiplexed across wait shards (up to 63 processes + 1 wake `Event` per shard thread,
//! matching `MAXIMUM_WAIT_OBJECTS == 64`). When any watched process terminates, the Windows kernel
//! wakes its shard immediately and invokes the registered callback with the exited PID.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, PROCESS_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};

use crate::raii::OwnedHandle;
use crate::{Result, ShellWin32Error};

/// Maximum number of process handles multiplexed onto a single `WaitForMultipleObjects` shard
/// thread (`MAXIMUM_WAIT_OBJECTS (64) - 1` slot reserved for the wake event).
pub const MAX_PIDS_PER_SHARD: usize = 63;

/// Callback invoked asynchronously on a monitor shard thread as soon as a watched process exits.
pub type ProcessExitCallback = Arc<dyn Fn(u32) + Send + Sync>;

/// Wrapper asserting that a Win32 process synchronization handle may be moved across threads
/// (`WaitForMultipleObjects` / `CloseHandle` are thread-safe kernel operations).
struct SendHandle(OwnedHandle);

// SAFETY: Win32 kernel process handles (`HANDLE`) are process-global kernel object table indices;
// waiting on and closing an `OwnedHandle` from a dedicated worker thread is sound.
unsafe impl Send for SendHandle {}

/// Auto-reset Win32 kernel `Event` wrapper safe to signal from any thread while the shard waits.
struct SyncEvent(OwnedHandle);

impl SyncEvent {
    fn create() -> Result<Self> {
        let raw = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| ShellWin32Error::win32("CreateEventW(process_monitor)", e))?;
        let owned = OwnedHandle::from_raw(raw).ok_or_else(|| {
            ShellWin32Error::InvalidState("CreateEventW returned invalid handle".into())
        })?;
        Ok(Self(owned))
    }

    #[inline]
    fn raw(&self) -> HANDLE {
        self.0.0
    }

    #[inline]
    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0.0);
        }
    }
}

// SAFETY: `SetEvent` and `WaitForMultipleObjects` on an event `HANDLE` are thread-safe in Win32,
// and the underlying `OwnedHandle` is closed only when the last `Arc<SyncEvent>` drops (after the
// shard thread has exited and joined).
unsafe impl Send for SyncEvent {}
unsafe impl Sync for SyncEvent {}

enum ShardOp {
    Add(u32, SendHandle),
    Remove(u32),
}

struct ShardInbox {
    stop: bool,
    ops: Vec<ShardOp>,
}

struct ShardSlot {
    tracked_pids: HashSet<u32>,
    inbox: Arc<Mutex<ShardInbox>>,
    wake_event: Arc<SyncEvent>,
    join: Option<JoinHandle<()>>,
}

struct MonitorInner {
    stopped: bool,
    shard_capacity: usize,
    next_shard_id: usize,
    pid_to_shard: HashMap<u32, usize>,
    shards: HashMap<usize, ShardSlot>,
}

/// Checks whether process `pid` is currently alive via a non-blocking kernel wait (`0 ms`) on
/// `PROCESS_SYNCHRONIZE`.
///
/// - Returns `Some(true)` if the process is alive.
/// - Returns `Some(false)` if the process has exited or `pid` does not exist.
/// - Returns `None` if access is denied (e.g., PPL / elevated process) so callers can fall back
///   conservatively without false eviction.
pub fn is_process_alive(pid: u32) -> Option<bool> {
    if pid == 0 {
        return Some(false);
    }
    if pid == unsafe { GetCurrentProcessId() } {
        return Some(true);
    }
    match OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
        Ok(handle) => {
            let wait = unsafe { WaitForSingleObject(handle.0, 0) };
            if wait == WAIT_TIMEOUT {
                Some(true)
            } else if wait == WAIT_OBJECT_0 {
                Some(false)
            } else {
                None
            }
        }
        Err(ShellWin32Error::Win32 { ref message, .. })
            if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER
                || message.contains("0x80070057") =>
        {
            Some(false)
        }
        Err(_) => None,
    }
}

/// Kernel-backed zero-polling process exit monitor supporting arbitrarily many PIDs (>64 via
/// dynamic sharding) with instant `WaitForMultipleObjects` notification and RAII cleanup on drop.
pub struct ProcessExitMonitor {
    inner: Arc<Mutex<MonitorInner>>,
    on_exit: ProcessExitCallback,
}

impl ProcessExitMonitor {
    /// Starts a new [`ProcessExitMonitor`] that invokes `on_exit(pid)` whenever a watched process
    /// terminates.
    ///
    /// Lightweight: spawns wait shard threads lazily when the first PID is watched.
    pub fn start<F>(on_exit: F) -> Result<Self>
    where
        F: Fn(u32) + Send + Sync + 'static,
    {
        Self::start_with_shard_capacity(on_exit, MAX_PIDS_PER_SHARD)
    }

    pub(crate) fn start_with_shard_capacity<F>(on_exit: F, shard_capacity: usize) -> Result<Self>
    where
        F: Fn(u32) + Send + Sync + 'static,
    {
        let cap = shard_capacity.clamp(1, MAX_PIDS_PER_SHARD);
        Ok(Self {
            inner: Arc::new(Mutex::new(MonitorInner {
                stopped: false,
                shard_capacity: cap,
                next_shard_id: 1,
                pid_to_shard: HashMap::new(),
                shards: HashMap::new(),
            })),
            on_exit: Arc::new(on_exit),
        })
    }

    /// Registers `pid` for kernel exit monitoring.
    ///
    /// Returns `true` if `pid` is now monitored (or was already monitored), or `false` if `pid`
    /// is `0`, equals the current process ID, the monitor is shut down, or the process handle
    /// cannot be opened with `PROCESS_SYNCHRONIZE`.
    ///
    /// Never invokes `on_exit` synchronously on the caller's stack: if the process has already
    /// exited right after the handle is opened, the shard thread wakes immediately and delivers
    /// `on_exit(pid)` asynchronously.
    pub fn watch_pid(&self, pid: u32) -> bool {
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return false;
        }
        {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.stopped {
                return false;
            }
            if guard.pid_to_shard.contains_key(&pid) {
                return true;
            }
        }

        let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.stopped {
            return false;
        }
        if guard.pid_to_shard.contains_key(&pid) {
            return true;
        }

        let cap = guard.shard_capacity;
        let target_shard_id = guard
            .shards
            .iter()
            .find(|(_, slot)| slot.tracked_pids.len() < cap)
            .map(|(&id, _)| id);

        let shard_id = match target_shard_id {
            Some(id) => id,
            None => match self.spawn_shard_locked(&mut guard) {
                Ok(id) => id,
                Err(err) => {
                    crate::logger::log_warn(format!(
                        "process_monitor failed to spawn wait shard for pid={pid}: {err}"
                    ));
                    return false;
                }
            },
        };

        if let Some(slot) = guard.shards.get_mut(&shard_id) {
            slot.tracked_pids.insert(pid);
            {
                let mut inbox = slot.inbox.lock().unwrap_or_else(|e| e.into_inner());
                inbox.ops.push(ShardOp::Add(pid, SendHandle(handle)));
            }
            slot.wake_event.signal();
            guard.pid_to_shard.insert(pid, shard_id);
            return true;
        }
        false
    }

    /// Stops monitoring `pid` and releases its kernel process handle asynchronously on its shard.
    /// Returns `true` if `pid` was previously monitored.
    pub fn unwatch_pid(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(shard_id) = guard.pid_to_shard.remove(&pid) else {
            return false;
        };
        if let Some(slot) = guard.shards.get_mut(&shard_id) {
            slot.tracked_pids.remove(&pid);
            {
                let mut inbox = slot.inbox.lock().unwrap_or_else(|e| e.into_inner());
                inbox.ops.push(ShardOp::Remove(pid));
            }
            slot.wake_event.signal();
        }
        true
    }

    /// Synchronizes the watched PID set against `desired_pids`: watches any new PIDs and
    /// unwatches any PIDs no longer in `desired_pids`.
    pub fn sync_pids(&self, desired_pids: &HashSet<u32>) {
        let (to_add, to_remove): (Vec<u32>, Vec<u32>) = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.stopped {
                return;
            }
            let add = desired_pids
                .iter()
                .copied()
                .filter(|p| *p != 0 && !guard.pid_to_shard.contains_key(p))
                .collect();
            let remove = guard
                .pid_to_shard
                .keys()
                .copied()
                .filter(|p| !desired_pids.contains(p))
                .collect();
            (add, remove)
        };
        for pid in to_remove {
            let _ = self.unwatch_pid(pid);
        }
        for pid in to_add {
            let _ = self.watch_pid(pid);
        }
    }

    /// Returns `true` if `pid` is currently registered in this monitor.
    pub fn is_watching(&self, pid: u32) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pid_to_shard.contains_key(&pid)
    }

    /// Returns the number of currently watched PIDs across all shards.
    pub fn watched_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pid_to_shard.len()
    }

    /// Returns the number of currently active shard threads.
    pub fn shard_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.shards.len()
    }

    /// Gracefully stops all wait shard threads and closes every watched process handle.
    /// Idempotent and automatically invoked on [`Drop`].
    pub fn shutdown(&mut self) {
        let drained_shards: Vec<ShardSlot> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.stopped = true;
            guard.pid_to_shard.clear();
            let shards = std::mem::take(&mut guard.shards);
            for slot in shards.values() {
                {
                    let mut inbox = slot.inbox.lock().unwrap_or_else(|e| e.into_inner());
                    inbox.stop = true;
                    inbox.ops.clear();
                }
                slot.wake_event.signal();
            }
            shards.into_values().collect()
        };

        for mut slot in drained_shards {
            if let Some(handle) = slot.join.take() {
                let _ = handle.join();
            }
        }
    }

    fn spawn_shard_locked(&self, guard: &mut MonitorInner) -> Result<usize> {
        let shard_id = guard.next_shard_id;
        guard.next_shard_id = guard.next_shard_id.saturating_add(1);
        let wake_event = Arc::new(SyncEvent::create()?);
        let inbox = Arc::new(Mutex::new(ShardInbox {
            stop: false,
            ops: Vec::new(),
        }));

        let inbox_thread = Arc::clone(&inbox);
        let wake_thread = Arc::clone(&wake_event);
        let inner_weak = Arc::downgrade(&self.inner);
        let on_exit = Arc::clone(&self.on_exit);

        let join = thread::Builder::new()
            .name(format!("shell-win32-proc-mon-{shard_id}"))
            .spawn(move || {
                run_shard_loop(shard_id, wake_thread, inbox_thread, inner_weak, on_exit);
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn process monitor shard: {e}")))?;

        guard.shards.insert(
            shard_id,
            ShardSlot {
                tracked_pids: HashSet::new(),
                inbox,
                wake_event,
                join: Some(join),
            },
        );
        Ok(shard_id)
    }
}

impl Drop for ProcessExitMonitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_shard_loop(
    shard_id: usize,
    wake_event: Arc<SyncEvent>,
    inbox: Arc<Mutex<ShardInbox>>,
    inner_weak: Weak<Mutex<MonitorInner>>,
    on_exit: ProcessExitCallback,
) {
    let mut active: Vec<(u32, SendHandle)> = Vec::new();
    let mut wait_handles: Vec<HANDLE> = Vec::with_capacity(MAX_PIDS_PER_SHARD + 1);

    loop {
        let (should_stop, ops) = {
            let mut guard = inbox.lock().unwrap_or_else(|e| e.into_inner());
            (guard.stop, std::mem::take(&mut guard.ops))
        };
        if should_stop {
            break;
        }

        for op in ops {
            match op {
                ShardOp::Add(pid, handle) => {
                    if let Some(pos) = active.iter().position(|(p, _)| *p == pid) {
                        active[pos].1 = handle;
                    } else {
                        active.push((pid, handle));
                    }
                }
                ShardOp::Remove(pid) => {
                    if let Some(pos) = active.iter().position(|(p, _)| *p == pid) {
                        active.swap_remove(pos);
                    }
                }
            }
        }

        wait_handles.clear();
        wait_handles.push(wake_event.raw());
        for (_, h) in &active {
            wait_handles.push(h.0.0);
        }

        let wait_res = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };
        if wait_res == WAIT_FAILED {
            // Defensively probe each active handle so an unexpectedly invalid handle can never
            // spin the shard thread in a tight loop.
            let mut failed_pids = Vec::new();
            let mut idx = 0;
            while idx < active.len() {
                let probe = unsafe { WaitForSingleObject(active[idx].1.0.0, 0) };
                if probe == WAIT_OBJECT_0 || probe == WAIT_FAILED {
                    let (pid, _) = active.swap_remove(idx);
                    failed_pids.push(pid);
                } else {
                    idx += 1;
                }
            }
            if !failed_pids.is_empty() {
                reclaim_exited_pids(&inner_weak, shard_id, &failed_pids, &on_exit);
            }
            continue;
        }

        let raw = wait_res.0;
        if raw == WAIT_OBJECT_0.0 {
            continue;
        }

        let rel = raw.saturating_sub(WAIT_OBJECT_0.0) as usize;
        if rel >= 1 && rel <= active.len() {
            let first_active_idx = rel - 1;
            let (first_pid, _) = active.swap_remove(first_active_idx);
            let mut exited_pids = vec![first_pid];
            // Harvest any sibling handles that signaled concurrently so low-index handles never
            // starve higher-index exits.
            let mut idx = 0;
            while idx < active.len() {
                if unsafe { WaitForSingleObject(active[idx].1.0.0, 0) } == WAIT_OBJECT_0 {
                    let (pid, _) = active.swap_remove(idx);
                    exited_pids.push(pid);
                } else {
                    idx += 1;
                }
            }
            reclaim_exited_pids(&inner_weak, shard_id, &exited_pids, &on_exit);
        }
    }

    drop(active);
}

fn reclaim_exited_pids(
    inner_weak: &Weak<Mutex<MonitorInner>>,
    shard_id: usize,
    exited_pids: &[u32],
    on_exit: &ProcessExitCallback,
) {
    let mut notify_pids = Vec::with_capacity(exited_pids.len());
    if let Some(inner_arc) = inner_weak.upgrade() {
        let mut guard = inner_arc.lock().unwrap_or_else(|e| e.into_inner());
        if guard.stopped {
            return;
        }
        for &pid in exited_pids {
            let still_ours = guard.pid_to_shard.get(&pid).copied() == Some(shard_id);
            if still_ours {
                guard.pid_to_shard.remove(&pid);
                if let Some(slot) = guard.shards.get_mut(&shard_id) {
                    slot.tracked_pids.remove(&pid);
                }
                notify_pids.push(pid);
            }
        }
    } else {
        return;
    }

    for pid in notify_pids {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            on_exit(pid);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn spawn_waitable_child() -> std::process::Child {
        // `cmd.exe /C findstr .*` blocks cleanly on stdin EOF without busy-looping or spawning
        // UI windows, and terminates immediately on `kill()` or stdin drop.
        Command::new("cmd.exe")
            .args(["/C", "findstr", ".*"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn helper child process")
    }

    #[test]
    fn process_exit_monitor_notifies_immediately_on_child_exit() {
        let (tx, rx) = mpsc::channel::<u32>();
        let monitor = ProcessExitMonitor::start(move |pid| {
            let _ = tx.send(pid);
        })
        .expect("start ProcessExitMonitor");

        let mut child = spawn_waitable_child();
        let pid = child.id();

        assert_eq!(is_process_alive(pid), Some(true));
        assert!(monitor.watch_pid(pid));
        assert!(monitor.is_watching(pid));
        assert_eq!(monitor.watched_count(), 1);
        assert!(
            rx.recv_timeout(Duration::from_millis(40)).is_err(),
            "callback must not fire while child process is alive"
        );

        let started = Instant::now();
        let _ = child.kill();
        let _ = child.wait();

        let exited_pid = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("kernel wait must notify exit immediately");
        assert_eq!(exited_pid, pid);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "exit notification must be kernel-driven, not polled"
        );
        assert!(!monitor.is_watching(pid));
        assert_eq!(monitor.watched_count(), 0);
        assert_eq!(is_process_alive(pid), Some(false));
    }

    #[test]
    fn process_exit_monitor_unwatch_suppresses_callback() {
        let (tx, rx) = mpsc::channel::<u32>();
        let monitor = ProcessExitMonitor::start(move |pid| {
            let _ = tx.send(pid);
        })
        .expect("start ProcessExitMonitor");

        let mut child = spawn_waitable_child();
        let pid = child.id();
        assert!(monitor.watch_pid(pid));
        assert!(monitor.unwatch_pid(pid));
        assert!(!monitor.is_watching(pid));
        assert_eq!(monitor.watched_count(), 0);

        let _ = child.kill();
        let _ = child.wait();
        assert!(
            rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "unwatched pid must not invoke callback after exit"
        );
    }

    #[test]
    fn process_exit_monitor_shards_beyond_capacity_and_harvests_all_exits() {
        let (tx, rx) = mpsc::channel::<u32>();
        // Shard capacity = 2 forces 3 shards for 5 processes, exercising >MAXIMUM_WAIT_OBJECTS
        // sharding without spawning 70 real OS processes in unit tests.
        let mut monitor = ProcessExitMonitor::start_with_shard_capacity(
            move |pid| {
                let _ = tx.send(pid);
            },
            2,
        )
        .expect("start sharded ProcessExitMonitor");

        let mut children: Vec<_> = (0..5).map(|_| spawn_waitable_child()).collect();
        let expected: HashSet<u32> = children.iter().map(|c| c.id()).collect();
        monitor.sync_pids(&expected);

        assert_eq!(monitor.watched_count(), 5);
        assert_eq!(monitor.shard_count(), 3);

        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }

        let mut got = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while got.len() < expected.len() && Instant::now() < deadline {
            if let Ok(pid) = rx.recv_timeout(Duration::from_millis(100)) {
                got.insert(pid);
            }
        }
        assert_eq!(got, expected, "every sharded child exit must be delivered");
        assert_eq!(monitor.watched_count(), 0);

        // Idempotent shutdown + Drop safety.
        monitor.shutdown();
        assert_eq!(monitor.shard_count(), 0);
        monitor.shutdown();
    }

    #[test]
    fn process_exit_monitor_rejects_zero_and_self_pid() {
        let monitor = ProcessExitMonitor::start(|_| {}).expect("start monitor");
        assert!(!monitor.watch_pid(0));
        assert!(!monitor.watch_pid(unsafe { GetCurrentProcessId() }));
        assert_eq!(monitor.watched_count(), 0);
        assert_eq!(monitor.shard_count(), 0);
    }
}
