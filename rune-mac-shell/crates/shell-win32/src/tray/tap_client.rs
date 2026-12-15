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

use std::mem::transmute;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::IO::OVERLAPPED;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows::Win32::System::Pipes::{DisconnectNamedPipe, GetNamedPipeClientProcessId};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, HOOKPROC, PostThreadMessageW, SetWindowsHookExW, WH_GETMESSAGE,
    WM_NULL,
};
use windows::core::{HSTRING, PCSTR, s};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::raii::OwnedHandle;

use super::proxy::broadcast_taskbar_created_and_rehide_shell;
use super::tap_protocol::{
    TAP_ABI_FLAG_RECT_ANSWER, TRAY_TAP_ACTIVE_SHM_NAME, TapDetachReason, TapFrame, TapHello,
    TrayTapActive, TrayTapSharedConfig, tray_tap_config_shm_name, tray_tap_pipe_name,
    tray_tap_stop_event_name,
};

#[path = "tap_client_support/client_types.rs"]
mod client_types;
#[path = "tap_client_support/embedded_dll.rs"]
mod embedded_dll;
#[path = "tap_client_support/pipe_io.rs"]
mod pipe_io;
#[path = "tap_client_support/shm_and_owners.rs"]
mod shm_and_owners;

pub use client_types::{
    TRAY_TAP_HANDSHAKE_TIMEOUT_MS, TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES,
    TRAY_TAP_REATTACH_BACKOFF_MS, TapClientEvent, TapClientStatus, TapEventCallback, TrayTapClient,
    emergency_stop_tray_tap, reattach_backoff_ms, resolve_tray_tap_dll_path,
    resolve_tray_tap_dll_path_from_exe, verify_pipe_client_pid,
};
pub use embedded_dll::{
    default_embedded_tray_tap_cache_dir, materialize_embedded_tray_tap_dll_in,
    register_embedded_tray_tap_dll, resolve_tray_tap_dll_path_with_embedded,
};
use client_types::{
    TAP_ATTACH_SEQ, TAP_EMERGENCY_STOP_LATCH, TRAY_TAP_MAX_REATTACH_ATTEMPTS,
};
use pipe_io::{
    PipeFrameReader, PipeIoHandles, PipeReadError, PipeWaitOutcome, cancel_and_drain_overlapped,
    create_manual_reset_event, create_tap_named_pipe, start_overlapped_connect,
    wait_for_overlapped_connect,
};
#[cfg(test)]
pub(in crate::tray) use pipe_io::{
    OverlappedIoGuard as TestOverlappedIoGuard, PipeWaitOutcome as TestPipeWaitOutcome,
    create_manual_reset_event as test_create_manual_reset_event,
    create_tap_named_pipe as test_create_tap_named_pipe,
    start_overlapped_connect as test_start_overlapped_connect,
    wait_for_overlapped_connect as test_wait_for_overlapped_connect,
};
use shm_and_owners::{OwnedHModule, OwnedHook, OwnedSharedStruct, OwnerProcessTracker};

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
            "tray-tap: tray_tap.dll not found next to executable and no embedded DLL could be materialized; silently degrading to injection-free tray pipeline",
        );
        set_status(&status, &on_event, TapClientStatus::Degraded);
        return;
    };
    crate::logger::log_info(format!("tray-tap: resolved DLL at {}", dll_path.display()));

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

/// Creates a single-instance overlapped NamedPipe and initiates an asynchronous
/// `ConnectNamedPipe` bound strictly to the caller-owned `connect_ov` (never moved while pending).
pub(in crate::tray) fn arm_tap_pipe(
    pipe_name: &str,
    io_event: HANDLE,
    connect_ov: &mut OVERLAPPED,
) -> Result<(OwnedHandle, bool), &'static str> {
    let Some(pipe) = create_tap_named_pipe(pipe_name) else {
        return Err("CreateNamedPipeW failed");
    };
    let already_connected = start_overlapped_connect(pipe.0, io_event, connect_ov)
        .map_err(|_| "ConnectNamedPipe failed")?;
    Ok((pipe, already_connected))
}

fn prepare_tap_pipe_and_shm(
    host_pid: u32,
    tray_hwnd: HWND,
    io_event: HANDLE,
    connect_ov: &mut OVERLAPPED,
    active_shm: &mut Option<OwnedSharedStruct>,
    config_shm: &mut Option<OwnedSharedStruct>,
) -> Result<(OwnedHandle, bool), AttachAttemptResult> {
    let pipe_name = tray_tap_pipe_name(host_pid);
    let stop_event_name = tray_tap_stop_event_name(host_pid);
    let target_hwnd_u64 = tray_hwnd.0 as usize as u64;

    let Ok(cfg) = TrayTapSharedConfig::new(host_pid, target_hwnd_u64, &pipe_name, &stop_event_name)
    else {
        return Err(AttachAttemptResult::HardDegrade(
            "pipe/event name exceeded shared config buffer",
        ));
    };

    // 1. Create and arm the NamedPipe BEFORE installing the hook (zero connection race).
    let (pipe, already_connected) =
        arm_tap_pipe(&pipe_name, io_event, connect_ov).map_err(AttachAttemptResult::HardDegrade)?;

    // 2. Publish TrayTapSharedConfig first, then update TrayTapActive pointer.
    let cfg_name = tray_tap_config_shm_name(host_pid);
    if let Some(existing) = config_shm.as_ref() {
        existing.write(&cfg);
    } else {
        match OwnedSharedStruct::create_and_write(&cfg_name, &cfg) {
            Some(shm) => *config_shm = Some(shm),
            None => {
                cancel_and_drain_overlapped(pipe.0, connect_ov);
                return Err(AttachAttemptResult::HardDegrade(
                    "failed to map TrayTapSharedConfig",
                ));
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
                cancel_and_drain_overlapped(pipe.0, connect_ov);
                return Err(AttachAttemptResult::HardDegrade("failed to map TrayTapActive"));
            }
        }
    }

    Ok((pipe, already_connected))
}

fn install_tap_getmessage_hook(
    dll_path: &Path,
    tray_tid: u32,
    pipe: HANDLE,
    connect_ov: &OVERLAPPED,
) -> Result<(OwnedHModule, OwnedHook), AttachAttemptResult> {
    let dll_wide = HSTRING::from(dll_path.as_os_str());
    const RETRY_DELAYS_MS: [u64; 3] = [50, 100, 150];
    const HRESULT_ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
    const HRESULT_SHARING_VIOLATION: i32 = 0x8007_0020_u32 as i32;
    let mut attempt = 0usize;
    let raw_mod = loop {
        match unsafe { LoadLibraryExW(&dll_wide, None, LOAD_WITH_ALTERED_SEARCH_PATH) } {
            Ok(hmod) => break hmod,
            Err(err) => {
                let code = err.code().0;
                let transient =
                    code == HRESULT_SHARING_VIOLATION || code == HRESULT_ACCESS_DENIED;
                if transient && attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                crate::logger::log_warn(format!(
                    "install_tap_getmessage_hook LoadLibraryExW({}) failed after {} attempts: {err}",
                    dll_path.display(),
                    attempt + 1
                ));
                cancel_and_drain_overlapped(pipe, connect_ov);
                return Err(AttachAttemptResult::HardDegrade(
                    "LoadLibraryExW(tray_tap.dll) failed",
                ));
            }
        }
    };
    let host_hmod = OwnedHModule(raw_mod);

    let Some(raw_proc) = (unsafe {
        GetProcAddress(
            host_hmod.0,
            PCSTR(s!("tray_tap_getmsg_proc").as_ptr()),
        )
    }) else {
        cancel_and_drain_overlapped(pipe, connect_ov);
        return Err(AttachAttemptResult::HardDegrade(
            "missing tray_tap_getmsg_proc export",
        ));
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
        cancel_and_drain_overlapped(pipe, connect_ov);
        return Err(AttachAttemptResult::HardDegrade(
            "SetWindowsHookExW(WH_GETMESSAGE) failed",
        ));
    };
    let one_shot_hook = OwnedHook(raw_hook);

    let _ = unsafe { PostThreadMessageW(tray_tid, WM_NULL, WPARAM(0), LPARAM(0)) };
    Ok((host_hmod, one_shot_hook))
}

#[allow(clippy::too_many_arguments)]
fn await_tap_hello_handshake(
    io_handles: PipeIoHandles,
    connect_ov: &mut OVERLAPPED,
    already_connected: bool,
    explorer_pid: u32,
    handshake_deadline: Instant,
    one_shot_hook: OwnedHook,
    host_hmod: OwnedHModule,
) -> Result<(PipeFrameReader, TapHello), AttachAttemptResult> {
    let mut connected = already_connected;
    let mut pid_ok = false;
    for _ in 0..4 {
        if !connected {
            match wait_for_overlapped_connect(
                io_handles.pipe,
                io_handles.io_event,
                io_handles.stop_event,
                connect_ov,
                handshake_deadline,
            ) {
                PipeWaitOutcome::Ready => {}
                PipeWaitOutcome::Stopped => {
                    drop(one_shot_hook);
                    drop(host_hmod);
                    return Err(AttachAttemptResult::Stopped);
                }
                PipeWaitOutcome::TimedOut => {
                    drop(one_shot_hook);
                    drop(host_hmod);
                    return Err(AttachAttemptResult::HardDegrade(
                        "1500 ms handshake timed out waiting for pipe connect",
                    ));
                }
                PipeWaitOutcome::Failed => {
                    drop(one_shot_hook);
                    drop(host_hmod);
                    return Err(AttachAttemptResult::HardDegrade(
                        "overlapped ConnectNamedPipe failed",
                    ));
                }
            }
        }

        // Mandatory peer PID authentication BEFORE reading byte 0! If an unrelated process
        // opportunistically connected to our single-instance pipe, disconnect it and re-arm
        // `ConnectNamedPipe` within the handshake budget instead of permanently hard-degrading.
        let mut client_pid: u32 = 0;
        if unsafe { GetNamedPipeClientProcessId(io_handles.pipe, &mut client_pid) }.is_ok()
            && verify_pipe_client_pid(client_pid, explorer_pid)
        {
            pid_ok = true;
            break;
        }
        unsafe {
            let _ = DisconnectNamedPipe(io_handles.pipe);
        }
        crate::logger::log_warn(format!(
            "tray-tap: disconnected unauthorized pipe client pid={client_pid} (expected explorer_pid={explorer_pid}); re-arming"
        ));
        match start_overlapped_connect(io_handles.pipe, io_handles.io_event, connect_ov) {
            Ok(imm) => connected = imm,
            Err(_) => break,
        }
    }
    if !pid_ok {
        drop(one_shot_hook);
        drop(host_hmod);
        return Err(AttachAttemptResult::HardDegrade(
            "unauthorized pipe client PID rejected",
        ));
    }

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
                let _ = DisconnectNamedPipe(io_handles.pipe);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            crate::logger::log_warn(format!(
                "tray-tap: expected Hello frame first, got {:?}",
                other.kind()
            ));
            return Err(AttachAttemptResult::HardDegrade("unexpected first IPC frame"));
        }
        Err(PipeReadError::Stopped) => {
            unsafe {
                let _ = DisconnectNamedPipe(io_handles.pipe);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return Err(AttachAttemptResult::Stopped);
        }
        Err(PipeReadError::TimedOut) => {
            unsafe {
                let _ = DisconnectNamedPipe(io_handles.pipe);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return Err(AttachAttemptResult::HardDegrade(
                "1500 ms handshake timed out waiting for Hello frame",
            ));
        }
        Err(_) => {
            unsafe {
                let _ = DisconnectNamedPipe(io_handles.pipe);
            }
            drop(one_shot_hook);
            drop(host_hmod);
            return Err(AttachAttemptResult::HardDegrade(
                "pipe read failed during Hello handshake",
            ));
        }
    };

    // Unhook & release host-side DLL mapping immediately after handshake!
    drop(one_shot_hook);
    drop(host_hmod);
    Ok((pipe_reader, hello))
}

fn stream_tap_session_events(
    io_handles: PipeIoHandles,
    pipe_reader: &mut PipeFrameReader,
    stop_flag: &AtomicBool,
    on_event: &TapEventCallback,
) -> AttachAttemptResult {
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
            Ok((_, TapFrame::NotifyIcon(mut ev))) => {
                let hwnd = super::core::normalize_tray_owner_hwnd(ev.owner_hwnd as u64);
                ev.owner_hwnd = hwnd as i64;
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
                    let _ = DisconnectNamedPipe(io_handles.pipe);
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
        let _ = DisconnectNamedPipe(io_handles.pipe);
    }

    if should_stop(stop_flag) {
        AttachAttemptResult::Stopped
    } else {
        AttachAttemptResult::SessionEnded {
            reason: detach_reason,
        }
    }
}

fn warn_if_tap_dll_lacks_rect_answer(abi_flags: u32) {
    if (abi_flags & TAP_ABI_FLAG_RECT_ANSWER) == 0 {
        crate::logger::log_warn(format!(
            "tray-tap: tray_tap.dll is stale (abi_flags=0x{abi_flags:x}): Shell_NotifyIconGetRect answering disabled; rebuild with `-p tray-tap-dll`"
        ));
    }
}

#[allow(clippy::too_many_arguments)]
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

    // Declare `connect_ov` before `pipe` so `pipe` drops first and `connect_ov` stays pinned
    // at a single stack address while overlapped `ConnectNamedPipe` is pending in the kernel.
    let mut connect_ov = OVERLAPPED::default();
    let (pipe, already_connected) = match prepare_tap_pipe_and_shm(
        host_pid,
        tray_hwnd,
        io_event,
        &mut connect_ov,
        active_shm,
        config_shm,
    ) {
        Ok(ok) => ok,
        Err(err) => return err,
    };

    // 3. Load tray_tap.dll by full path, install one-shot WH_GETMESSAGE on tray_tid, wake thread.
    let (host_hmod, one_shot_hook) =
        match install_tap_getmessage_hook(dll_path, tray_tid, pipe.0, &connect_ov) {
            Ok(ok) => ok,
            Err(err) => return err,
        };

    // 4. Wait for pipe connection + validate client PID + read Hello within 1500 ms.
    let handshake_deadline = Instant::now() + Duration::from_millis(TRAY_TAP_HANDSHAKE_TIMEOUT_MS);
    let io_handles = PipeIoHandles {
        pipe: pipe.0,
        io_event,
        stop_event,
    };
    let (mut pipe_reader, hello) = match await_tap_hello_handshake(
        io_handles,
        &mut connect_ov,
        already_connected,
        explorer_pid,
        handshake_deadline,
        one_shot_hook,
        host_hmod,
    ) {
        Ok(ok) => ok,
        Err(err) => return err,
    };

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
    warn_if_tap_dll_lacks_rect_answer(hello.dll_abi_flags);

    // 5. Stamp grace window BEFORE activating tap status so `tap_active && !within_grace`
    //    never has a split-millisecond gap before `TaskbarCreated` finishes broadcasting.
    super::types::mark_taskbar_created_broadcast_now();
    set_status(status, on_event, TapClientStatus::Active);
    on_event(TapClientEvent::Connected(hello));
    broadcast_taskbar_created_and_rehide_shell();

    // 6. Stream NotifyIcon / Detached frames while multiplexing owner-process exit watches.
    stream_tap_session_events(io_handles, &mut pipe_reader, stop_flag, on_event)
}

// ---------------------------------------------------------------------------
// Unit tests (Task 2.2)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::super::tap_protocol::TapNotifyIcon;
    use super::*;
    use std::fs;
    use std::path::PathBuf;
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
