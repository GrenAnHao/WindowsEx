use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, GetCurrentProcessId, OpenEventW, SetEvent};
use windows::core::HSTRING;

use crate::raii::OwnedHandle;

use super::super::tap_protocol::{
    TapDetachReason, TapHello, TapNotifyIcon, tray_tap_stop_event_name,
};

/// Handshake timeout (`1500 ms`) waiting for `tray_tap.dll` to connect and send `Hello`.
pub const TRAY_TAP_HANDSHAKE_TIMEOUT_MS: u64 = 1_500;
/// NamedPipe inbound buffer size (`64 KiB`).
pub const TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES: u32 = 65_536;
/// Re-attach backoff schedule (`ms`) after `explorer.exe` restarts.
pub const TRAY_TAP_REATTACH_BACKOFF_MS: [u64; 3] = [500, 1_000, 2_000];
/// Maximum consecutive re-attach attempts after an established session drops before degrading.
pub(super) const TRAY_TAP_MAX_REATTACH_ATTEMPTS: usize = 16;
/// Maximum Win32 `WaitForMultipleObjects` handle count (`MAXIMUM_WAIT_OBJECTS = 64`).
pub(super) const MAX_WAIT_HANDLES: usize = 64;

/// Monotonic sequence counter for `TrayTapActive::seq`.
pub(super) static TAP_ATTACH_SEQ: AtomicU64 = AtomicU64::new(1);
/// Global emergency-stop latch consulted by active client worker loops.
pub(super) static TAP_EMERGENCY_STOP_LATCH: AtomicBool = AtomicBool::new(false);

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

/// Events emitted by [`TrayTapClient`] to `super::super::tracker::TrayTracker` / `super::super::state::TrayState`.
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

/// Strictly resolves `tray_tap.dll` next to the running executable first, falling back to
/// materializing a registered embedded DLL into `%LOCALAPPDATA%\rune-mac-shell\bin\` when no
/// sibling DLL is present (anti-DLL-hijacking; never searches CWD, `%TEMP%`, or `PATH`).
pub fn resolve_tray_tap_dll_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cache_dir = super::embedded_dll::default_embedded_tray_tap_cache_dir();
    super::embedded_dll::resolve_tray_tap_dll_path_with_embedded(
        &exe,
        cfg!(debug_assertions),
        super::embedded_dll::registered_embedded_tray_tap_dll(),
        cache_dir.as_deref(),
    )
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
                super::run_tap_client_loop(worker_stop, worker_status, on_event);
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
