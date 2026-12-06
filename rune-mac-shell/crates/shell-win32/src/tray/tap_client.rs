//! Host-side client for the read-only `tray_tap.dll` NamedPipe bypass channel.
//!
//! Responsibilities (Task 2.2 / `design.md` D3–D5):
//! 1. Strictly resolves `<exe_dir>/tray_tap.dll` (plus debug-only `deps/../tray_tap.dll` for
//!    `cargo test`); never searches CWD or `PATH`.
//! 2. Creates the current-user-only NamedPipe `\\.\pipe\rune-mac-shell-tray-tap-<host_pid>`,
//!    writes `TrayTapSharedConfig` + `TrayTapActive` shared memory, installs a one-shot
//!    thread-targeted `SetWindowsHookExW(WH_GETMESSAGE, proc, hmod, tray_tid)` +
//!    `PostThreadMessageW(tray_tid, WM_NULL, 0, 0)`, and unhooks + `FreeLibrary` immediately on
//!    `Hello` or after the `1500 ms` handshake timeout.
//! 3. Verifies `GetNamedPipeClientProcessId == explorer_pid` BEFORE reading byte 0 of the pipe.
//! 4. Broadcasts `TaskbarCreated` once after a successful handshake so running tray apps
//!    re-register through `Shell_TrayWnd`.
//! 5. Degrades silently (single `log_warn`, zero retry spam) to the injection-free `tray/`
//!    pipeline whenever `tray_tap.dll` is missing, blocked, or fails initial handshake.
//! 6. Automatically re-attaches with bounded exponential backoff (`500 ms -> 1000 ms -> 2000 ms`)
//!    when `explorer.exe` restarts after an established session.
//! 7. Monitors active tap owner processes via `OwnedHandle::open_process(PROCESS_SYNCHRONIZE)`
//!    multiplexed directly into `WaitForMultipleObjects` alongside the overlapped pipe event
//!    (zero periodic polling) so crashed apps are evicted promptly.
//! 8. Exposes lock-free, idempotent [`emergency_stop_tray_tap()`] wired into
//!    `explorer_guard::emergency_restore_all()` and RAII `Drop`.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, c_void};
use std::mem::{size_of, transmute};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
    FreeLibrary, GetLastError, HANDLE, HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_FAILED,
    WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND, ReadFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcessId, INFINITE, OpenEventW,
    PROCESS_SYNCHRONIZE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, HHOOK, HOOKPROC, IsWindow, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_GETMESSAGE, WM_NULL,
};
use windows::core::{HSTRING, PCSTR, s};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::raii::OwnedHandle;

use super::proxy::broadcast_taskbar_created_and_rehide_shell;
use super::tap_protocol::{
    TAP_FRAME_HEADER_LEN, TRAY_TAP_ACTIVE_SHM_NAME, TapDetachReason, TapFrame, TapFrameHeader,
    TapHello, TapNotifyIcon, TrayTapActive, TrayTapSharedConfig, decode_tap_frame_header,
    decode_tap_frame_payload, tray_tap_config_shm_name, tray_tap_pipe_name,
    tray_tap_stop_event_name,
};

/// Handshake timeout (`1500 ms`) waiting for `tray_tap.dll` to connect and send `Hello`.
pub const TRAY_TAP_HANDSHAKE_TIMEOUT_MS: u64 = 1_500;
/// NamedPipe inbound buffer size (`64 KiB`).
pub const TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES: u32 = 65_536;
/// Re-attach backoff schedule (`ms`) after `explorer.exe` restarts.
pub const TRAY_TAP_REATTACH_BACKOFF_MS: [u64; 3] = [500, 1_000, 2_000];
/// Maximum consecutive re-attach attempts after an established session drops before degrading.
const TRAY_TAP_MAX_REATTACH_ATTEMPTS: usize = 16;
/// Maximum Win32 `WaitForMultipleObjects` handle count (`MAXIMUM_WAIT_OBJECTS = 64`).
const MAX_WAIT_HANDLES: usize = 64;

/// Monotonic sequence counter for `TrayTapActive::seq`.
static TAP_ATTACH_SEQ: AtomicU64 = AtomicU64::new(1);
/// Global emergency-stop latch consulted by active client worker loops.
static TAP_EMERGENCY_STOP_LATCH: AtomicBool = AtomicBool::new(false);

/// Runtime lifecycle state of the host-side [`TrayTapClient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TapClientStatus {
    /// Disabled by CLI flag (`--no-tray-tap`) or headless mode.
    Disabled = 0,
    /// Attempting to attach to `Shell_TrayWnd` or waiting for `explorer.exe` restart.
    Connecting = 1,
    /// Connected to `tray_tap.dll` inside `explorer.exe` and receiving live events.
    Active = 2,
    /// Degraded silently to the existing injection-free `tray/` pipeline.
    Degraded = 3,
}

impl TapClientStatus {
    fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Connecting,
            2 => Self::Active,
            3 => Self::Degraded,
            _ => Self::Disabled,
        }
    }
}

/// Events emitted by [`TrayTapClient`] to `TrayTracker` / `TrayState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TapClientEvent {
    /// Handshake succeeded (`Hello` validated against `explorer_pid`).
    Connected(TapHello),
    /// Authoritative `Shell_NotifyIconW` event observed on `Shell_TrayWnd`.
    NotifyIcon(TapNotifyIcon),
    /// Pipe detached or DLL reported teardown (may re-attach if Explorer restarted).
    Detached(TapDetachReason),
    /// A previously observed tray owner process exited without sending `NIM_DELETE`.
    OwnerProcessExited { owner_hwnd: isize, pid: u32 },
    /// Client status changed (e.g. `Active` / `Degraded`).
    StatusChanged(TapClientStatus),
}

/// Callback invoked by [`TrayTapClient`] whenever a tap event arrives.
pub type TapEventCallback = Arc<dyn Fn(TapClientEvent) + Send + Sync>;

/// Lock-free, idempotent emergency stop entry point for `tray-readonly-tap`.
///
/// Signals the per-PID named stop event (`Local\RuneMacShellTrayTapStop_<pid>`) so both
/// `tray_tap.dll`'s Watchdog thread inside `explorer.exe` and the host `TrayTapClient` worker
/// wake up immediately and tear down cleanly. Safe to call from panic hooks, Ctrl+C handlers,
/// global escape hotkeys, `explorer_guard::emergency_restore_all()`, or RAII `Drop`.
pub fn emergency_stop_tray_tap() {
    TAP_EMERGENCY_STOP_LATCH.store(true, Ordering::Release);
    let host_pid = unsafe { GetCurrentProcessId() };
    let event_name = HSTRING::from(tray_tap_stop_event_name(host_pid));
    if let Ok(raw) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &event_name) }
        && let Some(guard) = OwnedHandle::from_raw(raw)
    {
        unsafe {
            let _ = SetEvent(guard.0);
        }
    }
}

/// Strictly resolves `tray_tap.dll` next to the running executable (anti-DLL-hijacking).
///
/// Never searches the current working directory or `PATH`.
pub fn resolve_tray_tap_dll_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    resolve_tray_tap_dll_path_from_exe(&exe, cfg!(debug_assertions))
}

/// Pure testable implementation of [`resolve_tray_tap_dll_path`].
pub fn resolve_tray_tap_dll_path_from_exe(
    exe_path: &Path,
    allow_debug_deps_parent: bool,
) -> Option<PathBuf> {
    let exe_dir = exe_path.parent()?;
    let sibling = exe_dir.join("tray_tap.dll");
    if sibling.is_file() {
        return Some(sibling);
    }
    if allow_debug_deps_parent && exe_dir.file_name() == Some(OsStr::new("deps")) {
        let parent_candidate = exe_dir.parent()?.join("tray_tap.dll");
        if parent_candidate.is_file() {
            return Some(parent_candidate);
        }
    }
    None
}

/// Validates that the NamedPipe client PID matches the expected `explorer.exe` tray PID.
#[inline]
pub const fn verify_pipe_client_pid(client_pid: u32, expected_explorer_pid: u32) -> bool {
    client_pid != 0 && expected_explorer_pid != 0 && client_pid == expected_explorer_pid
}

/// Returns the re-attach backoff delay in milliseconds for 0-based retry `attempt`.
#[inline]
pub const fn reattach_backoff_ms(attempt: usize) -> u64 {
    if attempt < TRAY_TAP_REATTACH_BACKOFF_MS.len() {
        TRAY_TAP_REATTACH_BACKOFF_MS[attempt]
    } else {
        TRAY_TAP_REATTACH_BACKOFF_MS[TRAY_TAP_REATTACH_BACKOFF_MS.len() - 1]
    }
}

/// Host-side RAII controller for the `tray_tap.dll` IPC client.
pub struct TrayTapClient {
    stop_flag: Arc<AtomicBool>,
    status: Arc<AtomicU8>,
    join_handle: Option<JoinHandle<()>>,
}

impl TrayTapClient {
    /// Starts the `TrayTapClient` if `enabled` is `true`.
    ///
    /// When `enabled == false` (headless modes or `--no-tray-tap`), performs zero DLL loading,
    /// zero shared-memory/pipe creation, zero hooks, and zero `TaskbarCreated` broadcasts.
    pub fn start(enabled: bool, on_event: TapEventCallback) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let status = Arc::new(AtomicU8::new(if enabled {
            TapClientStatus::Connecting as u8
        } else {
            TapClientStatus::Disabled as u8
        }));

        if !enabled {
            return Self {
                stop_flag,
                status,
                join_handle: None,
            };
        }

        // Clear any stale emergency-stop latch from an earlier test/session in this process.
        TAP_EMERGENCY_STOP_LATCH.store(false, Ordering::Release);

        let worker_stop = Arc::clone(&stop_flag);
        let worker_status = Arc::clone(&status);
        let join_handle = thread::Builder::new()
            .name("tray-tap-client".into())
            .spawn(move || {
                run_tap_client_loop(worker_stop, worker_status, on_event);
            })
            .ok();

        if join_handle.is_none() {
            status.store(TapClientStatus::Degraded as u8, Ordering::Release);
            crate::logger::log_warn(
                "tray-tap: failed to spawn tray-tap-client thread; degrading to native tray pipeline",
            );
        }

        Self {
            stop_flag,
            status,
            join_handle,
        }
    }

    /// Returns the current lifecycle status.
    pub fn status(&self) -> TapClientStatus {
        TapClientStatus::from_u8(self.status.load(Ordering::Acquire))
    }

    /// Returns `true` while the tap channel is actively connected to `explorer.exe`.
    pub fn is_active(&self) -> bool {
        self.status() == TapClientStatus::Active
    }

    /// Signals shutdown immediately without waiting for `Drop`.
    pub fn request_stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        emergency_stop_tray_tap();
    }
}

impl Drop for TrayTapClient {
    fn drop(&mut self) {
        if self.join_handle.is_none() {
            return;
        }
        self.request_stop();
        if let Some(join_handle) = self.join_handle.take() {
            let _ = join_handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// RAII Win32 helpers local to tap_client
// ---------------------------------------------------------------------------

struct OwnedHModule(HMODULE);

impl Drop for OwnedHModule {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
            self.0 = HMODULE::default();
        }
    }
}

struct OwnedHook(HHOOK);

impl Drop for OwnedHook {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
            self.0 = HHOOK::default();
        }
    }
}

struct OwnedMapView(MEMORY_MAPPED_VIEW_ADDRESS);

impl Drop for OwnedMapView {
    fn drop(&mut self) {
        if !self.0.Value.is_null() {
            unsafe {
                let _ = UnmapViewOfFile(self.0);
            }
            self.0 = MEMORY_MAPPED_VIEW_ADDRESS::default();
        }
    }
}

struct OwnedSharedStruct {
    _mapping: OwnedHandle,
    view: OwnedMapView,
}

impl OwnedSharedStruct {
    fn create_and_write<T: Copy>(name: &str, value: &T) -> Option<Self> {
        let size = size_of::<T>() as u32;
        let wide = HSTRING::from(name);
        let raw_map = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size,
                &wide,
            )
        }
        .ok()?;
        let mapping = OwnedHandle::from_raw(raw_map)?;
        let view_addr = unsafe { MapViewOfFile(mapping.0, FILE_MAP_WRITE, 0, 0, size as usize) };
        if view_addr.Value.is_null() {
            return None;
        }
        let view = OwnedMapView(view_addr);
        unsafe {
            std::ptr::write_volatile(view.0.Value as *mut T, *value);
        }
        Some(Self {
            _mapping: mapping,
            view,
        })
    }

    fn write<T: Copy>(&self, value: &T) {
        unsafe {
            std::ptr::write_volatile(self.view.0.Value as *mut T, *value);
        }
    }
}

// ---------------------------------------------------------------------------
// Active owner process watcher (zero periodic polling)
// ---------------------------------------------------------------------------

struct OwnerProcessTracker {
    /// Active owner `HWND` -> `(owner_pid, active uid set)`.
    hwnd_to_pid: HashMap<isize, (u32, HashSet<u32>)>,
    /// Active `pid` -> `(refcount of HWNDs, OwnedHandle(PROCESS_SYNCHRONIZE))`.
    pid_handles: HashMap<u32, (usize, OwnedHandle)>,
}

impl OwnerProcessTracker {
    fn new() -> Self {
        Self {
            hwnd_to_pid: HashMap::new(),
            pid_handles: HashMap::new(),
        }
    }

    fn clear(&mut self) {
        self.hwnd_to_pid.clear();
        self.pid_handles.clear();
    }

    fn track_icon(&mut self, owner_hwnd: isize, uid: u32) {
        if owner_hwnd == 0 {
            return;
        }
        if let Some((_, uids)) = self.hwnd_to_pid.get_mut(&owner_hwnd) {
            uids.insert(uid);
            return;
        }
        let hwnd = HWND(owner_hwnd as *mut c_void);
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            return;
        }
        let mut uids = HashSet::new();
        uids.insert(uid);
        self.hwnd_to_pid.insert(owner_hwnd, (pid, uids));
        if let Some((count, _)) = self.pid_handles.get_mut(&pid) {
            *count += 1;
            return;
        }
        if let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
            self.pid_handles.insert(pid, (1, handle));
        }
    }

    fn untrack_icon(&mut self, owner_hwnd: isize, uid: u32) {
        let should_remove_hwnd = if let Some((_, uids)) = self.hwnd_to_pid.get_mut(&owner_hwnd) {
            uids.remove(&uid);
            uids.is_empty()
        } else {
            false
        };
        if should_remove_hwnd {
            self.untrack_hwnd_all(owner_hwnd);
        }
    }

    fn untrack_hwnd_all(&mut self, owner_hwnd: isize) {
        if let Some((pid, _)) = self.hwnd_to_pid.remove(&owner_hwnd) {
            let remove_pid = if let Some((count, _)) = self.pid_handles.get_mut(&pid) {
                *count = count.saturating_sub(1);
                *count == 0
            } else {
                false
            };
            if remove_pid {
                self.pid_handles.remove(&pid);
            }
        }
    }

    /// Appends up to `max_extra` tracked process handles to `handles` for `WaitForMultipleObjects`.
    fn fill_wait_handles(&self, out: &mut Vec<HANDLE>, max_extra: usize) {
        for (_, (_, handle)) in self.pid_handles.iter().take(max_extra) {
            out.push(handle.0);
        }
    }

    /// Reaps any tracked owner whose process exited or whose `HWND` is no longer valid.
    fn reap_dead_owners(&mut self) -> Vec<(isize, u32)> {
        let mut dead_pids = Vec::new();
        for (&pid, (_, handle)) in &self.pid_handles {
            let signaled = unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0;
            if signaled {
                dead_pids.push(pid);
            }
        }

        let mut dead_hwnds = Vec::new();
        for (&hwnd_raw, &(pid, _)) in &self.hwnd_to_pid {
            let hwnd_alive = unsafe { IsWindow(Some(HWND(hwnd_raw as *mut c_void))) }.as_bool();
            if !hwnd_alive || dead_pids.contains(&pid) {
                dead_hwnds.push((hwnd_raw, pid));
            }
        }

        for &(hwnd_raw, _) in &dead_hwnds {
            self.untrack_hwnd_all(hwnd_raw);
        }
        dead_hwnds
    }
}

// ---------------------------------------------------------------------------
// Overlapped NamedPipe I/O helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipeWaitOutcome {
    Ready,
    Stopped,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipeReadError {
    Stopped,
    TimedOut,
    Eof,
    IoFailed,
}

fn create_manual_reset_event(name: Option<&str>) -> Option<OwnedHandle> {
    let raw = match name {
        Some(n) => {
            let wide = HSTRING::from(n);
            unsafe { CreateEventW(None, true, false, &wide) }.ok()?
        }
        None => unsafe { CreateEventW(None, true, false, None) }.ok()?,
    };
    OwnedHandle::from_raw(raw)
}

fn create_tap_named_pipe(pipe_name: &str) -> Option<OwnedHandle> {
    let wide = HSTRING::from(pipe_name);
    let raw = unsafe {
        CreateNamedPipeW(
            &wide,
            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            0,
            TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES,
            0,
            None,
        )
    };
    OwnedHandle::from_raw(raw)
}

fn start_overlapped_connect(
    pipe: HANDLE,
    io_event: HANDLE,
    ov: &mut OVERLAPPED,
) -> Result<bool, u32> {
    *ov = OVERLAPPED::default();
    ov.hEvent = io_event;
    unsafe {
        let _ = ResetEvent(io_event);
    }
    match unsafe { ConnectNamedPipe(pipe, Some(ov)) } {
        Ok(()) => Ok(true),
        Err(_) => {
            let code = unsafe { GetLastError() };
            if code == ERROR_PIPE_CONNECTED {
                Ok(true)
            } else if code == ERROR_IO_PENDING {
                Ok(false)
            } else {
                Err(code.0)
            }
        }
    }
}

fn cancel_and_drain_overlapped(pipe: HANDLE, ov: &OVERLAPPED) {
    unsafe {
        let _ = CancelIoEx(pipe, Some(ov));
        let mut transferred: u32 = 0;
        let _ = GetOverlappedResult(pipe, ov, &mut transferred, true);
    }
}

fn wait_for_overlapped_connect(
    pipe: HANDLE,
    io_event: HANDLE,
    stop_event: HANDLE,
    ov: &OVERLAPPED,
    deadline: Instant,
) -> PipeWaitOutcome {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let timeout_ms = remaining.as_millis().min(u32::MAX as u128) as u32;
    let handles = [stop_event, io_event];
    let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
    if wait == WAIT_OBJECT_0 {
        cancel_and_drain_overlapped(pipe, ov);
        PipeWaitOutcome::Stopped
    } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
        let mut transferred: u32 = 0;
        if unsafe { GetOverlappedResult(pipe, ov, &mut transferred, false) }.is_ok() {
            PipeWaitOutcome::Ready
        } else {
            PipeWaitOutcome::Failed
        }
    } else if wait == WAIT_TIMEOUT {
        cancel_and_drain_overlapped(pipe, ov);
        PipeWaitOutcome::TimedOut
    } else {
        cancel_and_drain_overlapped(pipe, ov);
        PipeWaitOutcome::Failed
    }
}

const PIPE_READ_CHUNK_BYTES: usize = 8_192;
const PIPE_READ_MAX_RETAINED_CAP: usize = 32_768;

#[derive(Clone, Copy)]
struct PipeIoHandles {
    pipe: HANDLE,
    io_event: HANDLE,
    stop_event: HANDLE,
}

fn read_some_interruptible<'cb>(
    handles: PipeIoHandles,
    dst: &mut [u8],
    deadline: Option<Instant>,
    mut owner_tracker: Option<&mut OwnerProcessTracker>,
    mut on_owner_exited: Option<&mut (dyn FnMut(isize, u32) + 'cb)>,
    wait_handles: &mut Vec<HANDLE>,
) -> Result<usize, PipeReadError> {
    if dst.is_empty() {
        return Ok(0);
    }

    let mut ov = OVERLAPPED {
        hEvent: handles.io_event,
        ..Default::default()
    };
    unsafe {
        let _ = ResetEvent(handles.io_event);
    }

    let mut immediate_read: u32 = 0;
    let read_res = unsafe {
        ReadFile(
            handles.pipe,
            Some(dst),
            Some(&mut immediate_read),
            Some(&mut ov),
        )
    };

    match read_res {
        Ok(()) => {
            if immediate_read > 0 {
                Ok(immediate_read as usize)
            } else {
                let mut transferred: u32 = 0;
                if unsafe { GetOverlappedResult(handles.pipe, &ov, &mut transferred, false) }.is_ok()
                {
                    Ok(transferred as usize)
                } else {
                    Err(PipeReadError::Eof)
                }
            }
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED {
                return Err(PipeReadError::Eof);
            }
            if err != ERROR_IO_PENDING {
                return Err(PipeReadError::IoFailed);
            }

            // Wait for pipe completion, stop_event, or (when idle at frame boundary with empty
            // unread buffer) any monitored owner process exiting.
            loop {
                let timeout_ms = match deadline {
                    Some(dl) => {
                        let rem = dl.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            cancel_and_drain_overlapped(handles.pipe, &ov);
                            return Err(PipeReadError::TimedOut);
                        }
                        rem.as_millis().min(u32::MAX as u128) as u32
                    }
                    None => INFINITE,
                };

                wait_handles.clear();
                wait_handles.push(handles.stop_event);
                wait_handles.push(handles.io_event);
                if let Some(tracker) = owner_tracker.as_deref() {
                    tracker.fill_wait_handles(wait_handles, MAX_WAIT_HANDLES - 2);
                }

                let wait = unsafe { WaitForMultipleObjects(wait_handles, false, timeout_ms) };
                if wait == WAIT_OBJECT_0 {
                    cancel_and_drain_overlapped(handles.pipe, &ov);
                    return Err(PipeReadError::Stopped);
                } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
                    let mut transferred: u32 = 0;
                    match unsafe { GetOverlappedResult(handles.pipe, &ov, &mut transferred, false) } {
                        Ok(()) => return Ok(transferred as usize),
                        Err(_) => {
                            let ov_err = unsafe { GetLastError() };
                            if ov_err == ERROR_BROKEN_PIPE || ov_err == ERROR_PIPE_NOT_CONNECTED {
                                return Err(PipeReadError::Eof);
                            }
                            return Err(PipeReadError::IoFailed);
                        }
                    }
                } else if wait == WAIT_TIMEOUT {
                    cancel_and_drain_overlapped(handles.pipe, &ov);
                    return Err(PipeReadError::TimedOut);
                } else if wait == WAIT_FAILED {
                    cancel_and_drain_overlapped(handles.pipe, &ov);
                    return Err(PipeReadError::IoFailed);
                } else if let Some(tracker) = owner_tracker.as_deref_mut() {
                    // One of the tracked owner process handles became signaled while the
                    // pipe read remains pending — reap exited owners and keep waiting.
                    let dead = tracker.reap_dead_owners();
                    if let Some(cb) = on_owner_exited.as_deref_mut() {
                        for (hwnd, pid) in dead {
                            cb(hwnd, pid);
                        }
                    }
                }
            }
        }
    }
}

/// Buffered reader reducing normal NamedPipe IPC frame reads from 2 `ReadFile` syscalls to 1.
struct PipeFrameReader {
    buf: Vec<u8>,
    read_pos: usize,
}

impl PipeFrameReader {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(PIPE_READ_CHUNK_BYTES),
            read_pos: 0,
        }
    }

    #[inline]
    fn unread_slice(&self) -> &[u8] {
        &self.buf[self.read_pos..]
    }

    fn compact(&mut self) {
        if self.read_pos == 0 {
            return;
        }
        let rem = self.unread_slice().len();
        if rem > 0 {
            self.buf.copy_within(self.read_pos.., 0);
        }
        self.buf.truncate(rem);
        self.read_pos = 0;
    }

    fn consume(&mut self, len: usize) {
        self.read_pos = self.read_pos.saturating_add(len).min(self.buf.len());
        if self.read_pos >= self.buf.len() {
            self.buf.clear();
            self.read_pos = 0;
            if self.buf.capacity() > PIPE_READ_MAX_RETAINED_CAP {
                self.buf.shrink_to(PIPE_READ_CHUNK_BYTES);
            }
        }
    }

    fn ensure_buffered<F>(&mut self, min_bytes: usize, mut read_chunk: F) -> Result<(), PipeReadError>
    where
        F: FnMut(&mut [u8], bool) -> Result<usize, PipeReadError>,
    {
        while self.unread_slice().len() < min_bytes {
            if self.read_pos > 0 {
                self.compact();
            }
            let prev_len = self.buf.len();
            let needed = min_bytes.saturating_sub(prev_len);
            let grow = needed.max(PIPE_READ_CHUNK_BYTES);
            self.buf.resize(prev_len + grow, 0);
            let allow_owner_watch = prev_len == 0;
            let got = match read_chunk(&mut self.buf[prev_len..], allow_owner_watch) {
                Ok(n) => n,
                Err(e) => {
                    self.buf.truncate(prev_len);
                    return Err(e);
                }
            };
            if got == 0 {
                self.buf.truncate(prev_len);
                return Err(PipeReadError::Eof);
            }
            self.buf.truncate(prev_len + got);
        }
        Ok(())
    }

    fn read_frame_with<F>(
        &mut self,
        mut read_chunk: F,
    ) -> Result<(TapFrameHeader, TapFrame), PipeReadError>
    where
        F: FnMut(&mut [u8], bool) -> Result<usize, PipeReadError>,
    {
        self.ensure_buffered(TAP_FRAME_HEADER_LEN, &mut read_chunk)?;
        let header = match decode_tap_frame_header(&self.unread_slice()[..TAP_FRAME_HEADER_LEN]) {
            Ok(h) => h,
            Err(err) => {
                crate::logger::log_warn(format!("tray-tap: rejected malformed IPC header: {err}"));
                return Err(PipeReadError::IoFailed);
            }
        };

        let total_len = TAP_FRAME_HEADER_LEN + (header.payload_len as usize);
        self.ensure_buffered(total_len, &mut read_chunk)?;

        let frame_res = decode_tap_frame_payload(
            &header,
            &self.unread_slice()[TAP_FRAME_HEADER_LEN..total_len],
        );
        self.consume(total_len);
        match frame_res {
            Ok(frame) => Ok((header, frame)),
            Err(err) => {
                crate::logger::log_warn(format!("tray-tap: rejected malformed IPC payload: {err}"));
                Err(PipeReadError::IoFailed)
            }
        }
    }

    fn read_frame<'cb>(
        &mut self,
        handles: PipeIoHandles,
        deadline: Option<Instant>,
        mut owner_tracker: Option<&mut OwnerProcessTracker>,
        mut on_owner_exited: Option<&mut (dyn FnMut(isize, u32) + 'cb)>,
    ) -> Result<(TapFrameHeader, TapFrame), PipeReadError> {
        let mut wait_handles = Vec::with_capacity(MAX_WAIT_HANDLES);
        self.read_frame_with(|dst, allow_owner_watch| {
            let tracker_ref = if allow_owner_watch {
                owner_tracker.as_deref_mut()
            } else {
                None
            };
            let exited_cb = if allow_owner_watch {
                on_owner_exited.as_deref_mut()
            } else {
                None
            };
            read_some_interruptible(
                handles,
                dst,
                deadline,
                tracker_ref,
                exited_cb,
                &mut wait_handles,
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Main worker loop: attach -> handshake -> stream -> re-attach on Explorer restart
// ---------------------------------------------------------------------------

enum AttachAttemptResult {
    /// Connected, received `Hello`, and subsequently disconnected (Explorer restart / pipe drop).
    SessionEnded { reason: Option<TapDetachReason> },
    /// Stop requested by host (`Drop` or `emergency_stop_tray_tap`).
    Stopped,
    /// Recoverable transient absence of `Shell_TrayWnd` (e.g. while Explorer is restarting).
    TrayWindowNotFound,
    /// Unrecoverable initial failure (missing DLL, hook blocked, handshake timeout) -> degrade.
    HardDegrade(&'static str),
}

fn should_stop(stop_flag: &AtomicBool) -> bool {
    stop_flag.load(Ordering::Acquire) || TAP_EMERGENCY_STOP_LATCH.load(Ordering::Acquire)
}

fn set_status(status: &AtomicU8, on_event: &TapEventCallback, next: TapClientStatus) {
    let prev = status.swap(next as u8, Ordering::AcqRel);
    if prev != next as u8 {
        on_event(TapClientEvent::StatusChanged(next));
    }
}

fn wait_interruptible_ms(stop_event: HANDLE, ms: u64) -> bool {
    let wait = unsafe { WaitForSingleObject(stop_event, ms.min(u32::MAX as u64) as u32) };
    wait == WAIT_OBJECT_0
}

fn run_tap_client_loop(
    stop_flag: Arc<AtomicBool>,
    status: Arc<AtomicU8>,
    on_event: TapEventCallback,
) {
    let Some(dll_path) = resolve_tray_tap_dll_path() else {
        crate::logger::log_warn(
            "tray-tap: tray_tap.dll not found next to executable; silently degrading to injection-free tray pipeline",
        );
        set_status(&status, &on_event, TapClientStatus::Degraded);
        return;
    };

    let host_pid = unsafe { GetCurrentProcessId() };
    let stop_event_name = tray_tap_stop_event_name(host_pid);
    let Some(stop_event) = create_manual_reset_event(Some(&stop_event_name)) else {
        crate::logger::log_warn(
            "tray-tap: failed to create named stop event; silently degrading to injection-free tray pipeline",
        );
        set_status(&status, &on_event, TapClientStatus::Degraded);
        return;
    };
    let Some(io_event) = create_manual_reset_event(None) else {
        crate::logger::log_warn(
            "tray-tap: failed to create overlapped I/O event; silently degrading to injection-free tray pipeline",
        );
        set_status(&status, &on_event, TapClientStatus::Degraded);
        return;
    };

    let mut had_established_session = false;
    let mut consecutive_reattach_failures = 0usize;
    let mut active_shm: Option<OwnedSharedStruct> = None;
    let mut config_shm: Option<OwnedSharedStruct> = None;

    while !should_stop(&stop_flag) {
        // Ensure the named stop event is unsignaled before starting a fresh attach cycle.
        unsafe {
            let _ = ResetEvent(stop_event.0);
        }
        if should_stop(&stop_flag) {
            break;
        }

        set_status(&status, &on_event, TapClientStatus::Connecting);
        let outcome = run_single_tap_session(
            host_pid,
            &dll_path,
            stop_event.0,
            io_event.0,
            &stop_flag,
            &status,
            &on_event,
            &mut active_shm,
            &mut config_shm,
        );

        match outcome {
            AttachAttemptResult::Stopped => break,
            AttachAttemptResult::HardDegrade(reason) => {
                if !had_established_session {
                    crate::logger::log_warn(format!(
                        "tray-tap: {reason}; silently degrading to injection-free tray pipeline"
                    ));
                    set_status(&status, &on_event, TapClientStatus::Degraded);
                    break;
                }
                consecutive_reattach_failures += 1;
                if consecutive_reattach_failures >= TRAY_TAP_MAX_REATTACH_ATTEMPTS {
                    crate::logger::log_warn(format!(
                        "tray-tap: re-attach failed {consecutive_reattach_failures} times ({reason}); degrading to injection-free tray pipeline"
                    ));
                    set_status(&status, &on_event, TapClientStatus::Degraded);
                    break;
                }
                let backoff = reattach_backoff_ms(consecutive_reattach_failures - 1);
                if wait_interruptible_ms(stop_event.0, backoff) {
                    break;
                }
            }
            AttachAttemptResult::TrayWindowNotFound => {
                consecutive_reattach_failures += 1;
                if !had_established_session && consecutive_reattach_failures >= 3 {
                    crate::logger::log_warn(
                        "tray-tap: Explorer Shell_TrayWnd not found; silently degrading to injection-free tray pipeline",
                    );
                    set_status(&status, &on_event, TapClientStatus::Degraded);
                    break;
                }
                if consecutive_reattach_failures >= TRAY_TAP_MAX_REATTACH_ATTEMPTS {
                    crate::logger::log_warn(
                        "tray-tap: Explorer Shell_TrayWnd did not recover after restart; degrading to injection-free tray pipeline",
                    );
                    set_status(&status, &on_event, TapClientStatus::Degraded);
                    break;
                }
                let backoff = reattach_backoff_ms(consecutive_reattach_failures - 1);
                if wait_interruptible_ms(stop_event.0, backoff) {
                    break;
                }
            }
            AttachAttemptResult::SessionEnded { reason } => {
                had_established_session = true;
                consecutive_reattach_failures = 0;
                if should_stop(&stop_flag) {
                    break;
                }
                let detach_reason = reason.unwrap_or(TapDetachReason::PipeError);
                on_event(TapClientEvent::Detached(detach_reason));
                crate::logger::log_info(format!(
                    "tray-tap: session detached ({detach_reason:?}); scheduling re-attach for Explorer recovery"
                ));
                let backoff = reattach_backoff_ms(0);
                if wait_interruptible_ms(stop_event.0, backoff) {
                    break;
                }
            }
        }
    }

    // Signal stop_event one last time on worker exit so any lingering DLL Watchdog unloads.
    unsafe {
        let _ = SetEvent(stop_event.0);
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn run_single_tap_session(
    host_pid: u32,
    dll_path: &Path,
    stop_event: HANDLE,
    io_event: HANDLE,
    stop_flag: &AtomicBool,
    status: &AtomicU8,
    on_event: &TapEventCallback,
    active_shm: &mut Option<OwnedSharedStruct>,
    config_shm: &mut Option<OwnedSharedStruct>,
) -> AttachAttemptResult {
    let Some(tray_hwnd) = find_explorer_primary_tray_hwnd() else {
        return AttachAttemptResult::TrayWindowNotFound;
    };
    let mut explorer_pid: u32 = 0;
    let tray_tid = unsafe { GetWindowThreadProcessId(tray_hwnd, Some(&mut explorer_pid)) };
    if tray_tid == 0 || explorer_pid == 0 {
        return AttachAttemptResult::TrayWindowNotFound;
    }

    let pipe_name = tray_tap_pipe_name(host_pid);
    let stop_event_name = tray_tap_stop_event_name(host_pid);
    let target_hwnd_u64 = tray_hwnd.0 as usize as u64;

    let Ok(cfg) = TrayTapSharedConfig::new(host_pid, target_hwnd_u64, &pipe_name, &stop_event_name)
    else {
        return AttachAttemptResult::HardDegrade("pipe/event name exceeded shared config buffer");
    };

    // 1. Create and arm the NamedPipe BEFORE installing the hook (zero connection race).
    let Some(pipe) = create_tap_named_pipe(&pipe_name) else {
        return AttachAttemptResult::HardDegrade("CreateNamedPipeW failed");
    };

    let mut connect_ov = OVERLAPPED::default();
    let already_connected = match start_overlapped_connect(pipe.0, io_event, &mut connect_ov) {
        Ok(connected) => connected,
        Err(_) => return AttachAttemptResult::HardDegrade("ConnectNamedPipe failed"),
    };

    // 2. Publish TrayTapSharedConfig first, then update TrayTapActive pointer.
    let cfg_name = tray_tap_config_shm_name(host_pid);
    if let Some(existing) = config_shm.as_ref() {
        existing.write(&cfg);
    } else {
        match OwnedSharedStruct::create_and_write(&cfg_name, &cfg) {
            Some(shm) => *config_shm = Some(shm),
            None => {
                cancel_and_drain_overlapped(pipe.0, &connect_ov);
                return AttachAttemptResult::HardDegrade("failed to map TrayTapSharedConfig");
            }
        }
    }

    let seq = TAP_ATTACH_SEQ.fetch_add(1, Ordering::AcqRel);
    let active = TrayTapActive::new(host_pid, target_hwnd_u64, seq);
    if let Some(existing) = active_shm.as_ref() {
        existing.write(&active);
    } else {
        match OwnedSharedStruct::create_and_write(TRAY_TAP_ACTIVE_SHM_NAME, &active) {
            Some(shm) => *active_shm = Some(shm),
            None => {
                cancel_and_drain_overlapped(pipe.0, &connect_ov);
                return AttachAttemptResult::HardDegrade("failed to map TrayTapActive");
            }
        }
    }

    // 3. Load tray_tap.dll by full path, install one-shot WH_GETMESSAGE on tray_tid, wake thread.
    let dll_wide = HSTRING::from(dll_path.as_os_str());
    let Ok(raw_mod) =
        (unsafe { LoadLibraryExW(&dll_wide, None, LOAD_WITH_ALTERED_SEARCH_PATH) })
    else {
        cancel_and_drain_overlapped(pipe.0, &connect_ov);
        return AttachAttemptResult::HardDegrade("LoadLibraryExW(tray_tap.dll) failed");
    };
    let host_hmod = OwnedHModule(raw_mod);

    let Some(raw_proc) = (unsafe {
        GetProcAddress(
            host_hmod.0,
            PCSTR(s!("tray_tap_getmsg_proc").as_ptr()),
        )
    }) else {
        cancel_and_drain_overlapped(pipe.0, &connect_ov);
        return AttachAttemptResult::HardDegrade("missing tray_tap_getmsg_proc export");
    };

    // SAFETY: `tray_tap_getmsg_proc` is exported with exact `HOOKPROC` signature
    // `unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT`.
    let hook_proc: HOOKPROC = Some(unsafe {
        transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(i32, WPARAM, LPARAM) -> windows::Win32::Foundation::LRESULT,
        >(raw_proc)
    });

    let Ok(raw_hook) =
        (unsafe { SetWindowsHookExW(WH_GETMESSAGE, hook_proc, Some(host_hmod.0.into()), tray_tid) })
    else {
        cancel_and_drain_overlapped(pipe.0, &connect_ov);
        return AttachAttemptResult::HardDegrade("SetWindowsHookExW(WH_GETMESSAGE) failed");
    };
    let one_shot_hook = OwnedHook(raw_hook);

    let _ = unsafe { PostThreadMessageW(tray_tid, WM_NULL, WPARAM(0), LPARAM(0)) };

    // 4. Wait for pipe connection + validate client PID + read Hello within 1500 ms.
    let handshake_deadline = Instant::now() + Duration::from_millis(TRAY_TAP_HANDSHAKE_TIMEOUT_MS);
    if !already_connected {
        match wait_for_overlapped_connect(pipe.0, io_event, stop_event, &connect_ov, handshake_deadline)
        {
            PipeWaitOutcome::Ready => {}
            PipeWaitOutcome::Stopped => {
                drop(one_shot_hook);
                drop(host_hmod);
                return AttachAttemptResult::Stopped;
            }
            PipeWaitOutcome::TimedOut => {
                drop(one_shot_hook);
                drop(host_hmod);
                return AttachAttemptResult::HardDegrade("1500 ms handshake timed out waiting for pipe connect");
            }
            PipeWaitOutcome::Failed => {
                drop(one_shot_hook);
                drop(host_hmod);
                return AttachAttemptResult::HardDegrade("overlapped ConnectNamedPipe failed");
            }
        }
    }

    // Mandatory peer PID authentication BEFORE reading byte 0!
    let mut client_pid: u32 = 0;
    let pid_ok = unsafe { GetNamedPipeClientProcessId(pipe.0, &mut client_pid) }.is_ok()
        && verify_pipe_client_pid(client_pid, explorer_pid);
    if !pid_ok {
        unsafe {
            let _ = DisconnectNamedPipe(pipe.0);
        }
        drop(one_shot_hook);
        drop(host_hmod);
        crate::logger::log_warn(format!(
            "tray-tap: rejected unauthorized pipe client pid={client_pid} (expected explorer_pid={explorer_pid})"
        ));
        return AttachAttemptResult::HardDegrade("unauthorized pipe client PID rejected");
    }

    let io_handles = PipeIoHandles {
        pipe: pipe.0,
        io_event,
        stop_event,
    };
    let mut pipe_reader = PipeFrameReader::new();
    let hello = match pipe_reader.read_frame(
        io_handles,
        Some(handshake_deadline),
        None,
        None,
    ) {
        Ok((_, TapFrame::Hello(h))) => h,
        Ok((_, other)) => {
            unsafe {
                let _ = DisconnectNamedPipe(pipe.0);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            crate::logger::log_warn(format!(
                "tray-tap: expected Hello frame first, got {:?}",
                other.kind()
            ));
            return AttachAttemptResult::HardDegrade("unexpected first IPC frame");
        }
        Err(PipeReadError::Stopped) => {
            unsafe {
                let _ = DisconnectNamedPipe(pipe.0);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return AttachAttemptResult::Stopped;
        }
        Err(PipeReadError::TimedOut) => {
            unsafe {
                let _ = DisconnectNamedPipe(pipe.0);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return AttachAttemptResult::HardDegrade("1500 ms handshake timed out waiting for Hello frame");
        }
        Err(_) => {
            unsafe {
                let _ = DisconnectNamedPipe(pipe.0);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return AttachAttemptResult::HardDegrade("pipe read failed during Hello handshake");
        }
    };

    // Unhook & release host-side DLL mapping immediately after handshake!
    drop(one_shot_hook);
    drop(host_hmod);

    if hello.explorer_pid != explorer_pid || hello.tray_hwnd != tray_hwnd.0 as isize as i64 {
        unsafe {
            let _ = DisconnectNamedPipe(pipe.0);
        }
        crate::logger::log_warn(format!(
            "tray-tap: Hello identity mismatch (got pid={} hwnd=0x{:x}, expected pid={} hwnd=0x{:x})",
            hello.explorer_pid,
            hello.tray_hwnd,
            explorer_pid,
            tray_hwnd.0 as isize
        ));
        return AttachAttemptResult::HardDegrade("Hello payload identity mismatch");
    }

    crate::logger::log_info(format!(
        "tray-tap: attached to Shell_TrayWnd=0x{:x} (explorer_pid={}, tray_tid={}, abi_flags=0x{:x})",
        hello.tray_hwnd, hello.explorer_pid, hello.tray_tid, hello.dll_abi_flags
    ));

    // 5. Mark Active, emit Connected, and broadcast TaskbarCreated once.
    set_status(status, on_event, TapClientStatus::Active);
    on_event(TapClientEvent::Connected(hello));
    broadcast_taskbar_created_and_rehide_shell();

    // 6. Stream NotifyIcon / Detached frames while multiplexing owner-process exit watches.
    let mut owner_tracker = OwnerProcessTracker::new();
    let mut detach_reason: Option<TapDetachReason> = None;

    while !should_stop(stop_flag) {
        let mut emit_owner_exit = |owner_hwnd: isize, pid: u32| {
            on_event(TapClientEvent::OwnerProcessExited { owner_hwnd, pid });
        };

        match pipe_reader.read_frame(
            io_handles,
            None,
            Some(&mut owner_tracker),
            Some(&mut emit_owner_exit),
        ) {
            Ok((_, TapFrame::NotifyIcon(ev))) => {
                let hwnd = ev.owner_hwnd as isize;
                if ev.dw_message == super::tap_protocol::TAP_NIM_DELETE {
                    owner_tracker.untrack_icon(hwnd, ev.uid);
                } else {
                    owner_tracker.track_icon(hwnd, ev.uid);
                }
                on_event(TapClientEvent::NotifyIcon(ev));
            }
            Ok((_, TapFrame::Detached(reason))) => {
                detach_reason = Some(reason);
                break;
            }
            Ok((_, TapFrame::Hello(_))) => {
                // Ignore duplicate Hello frames on an established stream.
            }
            Err(PipeReadError::Stopped) => {
                unsafe {
                    let _ = DisconnectNamedPipe(pipe.0);
                }
                return AttachAttemptResult::Stopped;
            }
            Err(PipeReadError::Eof | PipeReadError::IoFailed | PipeReadError::TimedOut) => {
                break;
            }
        }
    }

    owner_tracker.clear();
    unsafe {
        let _ = DisconnectNamedPipe(pipe.0);
    }

    if should_stop(stop_flag) {
        AttachAttemptResult::Stopped
    } else {
        AttachAttemptResult::SessionEnded {
            reason: detach_reason,
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests (Task 2.2)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicUsize;

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_temp_dir(label: &str) -> TempDirGuard {
        let path = std::env::temp_dir().join(format!(
            "rune_tap_client_{label}_{}_{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        TempDirGuard(path)
    }

    #[test]
    fn resolve_dll_path_checks_exe_sibling_and_debug_deps_only() {
        let tmp = make_temp_dir("dll_path");
        let bin_dir = tmp.0.join("target").join("debug");
        let deps_dir = bin_dir.join("deps");
        fs::create_dir_all(&deps_dir).unwrap();

        let exe_in_bin = bin_dir.join("shell-app.exe");
        let exe_in_deps = deps_dir.join("shell_win32-test.exe");
        let dll_in_bin = bin_dir.join("tray_tap.dll");

        // Missing DLL -> None (never falls back to CWD/PATH).
        assert_eq!(resolve_tray_tap_dll_path_from_exe(&exe_in_bin, true), None);
        assert_eq!(resolve_tray_tap_dll_path_from_exe(&exe_in_deps, true), None);

        // Place tray_tap.dll in target/debug/
        fs::write(&dll_in_bin, b"stub").unwrap();
        assert_eq!(
            resolve_tray_tap_dll_path_from_exe(&exe_in_bin, false),
            Some(dll_in_bin.clone())
        );
        // Debug deps fallback allowed when allow_debug_deps_parent == true
        assert_eq!(
            resolve_tray_tap_dll_path_from_exe(&exe_in_deps, true),
            Some(dll_in_bin)
        );
        // Release mode MUST NOT walk up from deps/
        assert_eq!(
            resolve_tray_tap_dll_path_from_exe(&exe_in_deps, false),
            None
        );
    }

    #[test]
    fn verify_pipe_client_pid_rejects_zero_and_mismatch() {
        assert!(!verify_pipe_client_pid(0, 1234));
        assert!(!verify_pipe_client_pid(1234, 0));
        assert!(!verify_pipe_client_pid(9999, 1234));
        assert!(verify_pipe_client_pid(1234, 1234));
    }

    #[test]
    fn reattach_backoff_clamps_to_schedule() {
        assert_eq!(reattach_backoff_ms(0), 500);
        assert_eq!(reattach_backoff_ms(1), 1_000);
        assert_eq!(reattach_backoff_ms(2), 2_000);
        assert_eq!(reattach_backoff_ms(10), 2_000);
    }

    #[test]
    fn disabled_client_has_zero_side_effects_and_emergency_stop_is_idempotent() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_cb = Arc::clone(&calls);
        let client = TrayTapClient::start(
            false,
            Arc::new(move |_| {
                calls_cb.fetch_add(1, Ordering::Relaxed);
            }),
        );
        assert_eq!(client.status(), TapClientStatus::Disabled);
        assert!(!client.is_active());
        assert_eq!(calls.load(Ordering::Relaxed), 0);

        // Emergency stop must be safe and idempotent even when disabled or called repeatedly.
        emergency_stop_tray_tap();
        emergency_stop_tray_tap();
        drop(client);
    }

    #[test]
    fn pipe_frame_reader_handles_coalesced_and_fragmented_frames_with_owner_watch_gating() {
        use super::super::tap_protocol::{TAP_NIM_MODIFY, encode_tap_frame};

        let mut stream = Vec::new();
        stream.extend(
            encode_tap_frame(
                1,
                &TapFrame::Hello(TapHello {
                    explorer_pid: 4242,
                    tray_tid: 8484,
                    tray_hwnd: 0x1234,
                    dll_abi_flags: 0x3,
                }),
            )
            .unwrap(),
        );
        stream.extend(
            encode_tap_frame(
                2,
                &TapFrame::NotifyIcon(TapNotifyIcon {
                    dw_message: TAP_NIM_MODIFY,
                    uid: 9,
                    owner_hwnd: 0x5678,
                    u_flags: super::super::tap_protocol::TAP_NIF_TIP,
                    u_callback_message: 0,
                    dw_state: 0,
                    dw_state_mask: 0,
                    u_timeout_or_version: 0,
                    dw_info_flags: 0,
                    guid_bytes: None,
                    tip: "Coalesced Tip".to_string(),
                    info: String::new(),
                    info_title: String::new(),
                    icon_rgba: None,
                }),
            )
            .unwrap(),
        );

        // Coalesced delivery in 1 chunk: 2 frames read with only 1 underlying read call.
        let mut reader = PipeFrameReader::new();
        let mut cursor = 0usize;
        let mut reads = 0usize;
        let mut watch_flags = Vec::new();
        let mut pump = |dst: &mut [u8], allow_watch: bool| -> Result<usize, PipeReadError> {
            reads += 1;
            watch_flags.push(allow_watch);
            let n = dst.len().min(stream.len() - cursor);
            if n == 0 {
                return Err(PipeReadError::Eof);
            }
            dst[..n].copy_from_slice(&stream[cursor..cursor + n]);
            cursor += n;
            Ok(n)
        };

        let (_, f1) = reader.read_frame_with(&mut pump).expect("Hello frame");
        let (_, f2) = reader.read_frame_with(&mut pump).expect("coalesced NotifyIcon");
        assert!(matches!(f1, TapFrame::Hello(_)));
        assert!(matches!(f2, TapFrame::NotifyIcon(ref ev) if ev.tip == "Coalesced Tip"));
        assert_eq!(reads, 1);
        assert_eq!(watch_flags, vec![true]);
        assert!(reader.unread_slice().is_empty());

        // Fragmented 5-byte chunks: owner watch allowed ONLY on first chunk of frame (`prev_len == 0`).
        let mut reader = PipeFrameReader::new();
        let mut cursor = 0usize;
        let mut frag_watch_flags = Vec::new();
        let mut frag_pump = |dst: &mut [u8], allow_watch: bool| -> Result<usize, PipeReadError> {
            frag_watch_flags.push(allow_watch);
            let n = dst.len().min(5).min(stream.len() - cursor);
            if n == 0 {
                return Err(PipeReadError::Eof);
            }
            dst[..n].copy_from_slice(&stream[cursor..cursor + n]);
            cursor += n;
            Ok(n)
        };
        let (_, hf) = reader.read_frame_with(&mut frag_pump).expect("fragmented Hello");
        let (_, nf) = reader.read_frame_with(&mut frag_pump).expect("fragmented NotifyIcon");
        assert!(matches!(hf, TapFrame::Hello(_)));
        assert!(matches!(nf, TapFrame::NotifyIcon(ref ev) if ev.tip == "Coalesced Tip"));
        assert_eq!(frag_watch_flags.first().copied(), Some(true));
        assert!(frag_watch_flags[1..].iter().any(|&w| !w));
    }
}
