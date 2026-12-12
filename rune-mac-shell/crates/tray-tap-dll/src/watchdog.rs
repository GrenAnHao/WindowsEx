//! Deterministic Watchdog thread ensuring zero-residue unload of `tray_tap.dll`.
//!
//! Monitors four kernel signals simultaneously via `WaitForMultipleObjects`:
//! 1. `OpenProcess(PROCESS_SYNCHRONIZE, host_pid)` — immediate wake on host crash/kill/exit
//! 2. `Local\RuneMacShellTrayTapStop_<host_pid>` — explicit host graceful/emergency shutdown
//! 3. Internal `destroy_event` — `Shell_TrayWnd` received `WM_DESTROY` / `WM_NCDESTROY`
//! 4. Internal `pipe_error_event` — pipe connection timeout or broken pipe
//!
//! Teardown order (strictly non-negotiable for zero UAF):
//! 1. Mark `SHUTTING_DOWN = true`.
//! 2. Request `RemoveWindowSubclass` on `Shell_TrayWnd`'s own UI thread via `WM_TRAY_TAP_DETACH`
//!    and wait until `SUBCLASS_REMOVED == true` or `!IsWindow(target_hwnd)`.
//! 3. Execute a synchronous `WM_NULL` round-trip barrier on `target_hwnd` + wait for
//!    `in_flight_callbacks() == 0` so no thread in `explorer.exe` has a return address inside
//!    `tray_tap.dll`.
//! 4. Stop and `handle.join()` the background pipe sender thread.
//! 5. Drop every Rust allocation and Win32 handle before invoking `FreeLibraryAndExitThread`.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::LibraryLoader::FreeLibraryAndExitThread;
use windows::Win32::System::Threading::{
    CreateThread, INFINITE, THREAD_CREATION_FLAGS, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, PostMessageW, PostThreadMessageW, SMTO_ABORTIFHUNG, SMTO_NORMAL,
    SendMessageTimeoutW, WM_NULL,
};

use crate::protocol::DetachReason;
use crate::raii::{OwnedHandle, OwnedModuleRef};
use crate::subclass::{
    self, EventQueue, begin_shutdown, clear_runtime_state, in_flight_callbacks, is_subclass_removed,
};

/// Maximum `WM_TRAY_TAP_DETACH` retry rounds (120 * 250 ms = 30 s) before refusing unsafe unload.
const MAX_DETACH_RETRY_ROUNDS: u32 = 120;
const DETACH_WAIT_SLICE_MS: u32 = 250;
/// Maximum wait for in-flight callback quiescence (50 * 10 ms = 500 ms).
const MAX_IN_FLIGHT_WAIT_ROUNDS: u32 = 50;

/// Owned resources handed off to the Watchdog thread at bootstrap.
pub struct WatchdogContext {
    pub module_ref: OwnedModuleRef,
    pub host_process: OwnedHandle,
    pub stop_event: OwnedHandle,
    pub destroy_event: OwnedHandle,
    pub pipe_error_event: OwnedHandle,
    pub subclass_removed_event: OwnedHandle,
    pub target_hwnd_raw: usize,
    pub tray_tid: u32,
    pub detach_msg: u32,
    pub queue: Arc<EventQueue>,
    pub sender_handle: std::thread::JoinHandle<()>,
}

/// Spawns the Watchdog OS thread via `CreateThread` so calling `FreeLibraryAndExitThread` on exit
/// leaves zero leaked Rust `std::thread` wrapper state.
///
/// On failure, returns ownership of `ctx` back to the caller for immediate rollback.
pub fn spawn_watchdog_thread(ctx: WatchdogContext) -> Result<(), Box<WatchdogContext>> {
    let boxed = Box::new(ctx);
    let raw_ptr = Box::into_raw(boxed);
    let thread_res = unsafe {
        CreateThread(
            None,
            0,
            Some(watchdog_thread_entry),
            Some(raw_ptr as *const c_void),
            THREAD_CREATION_FLAGS(0),
            None,
        )
    };
    match thread_res {
        Ok(thread_handle) => {
            // Immediately close our handle to the thread; it terminates itself via
            // `FreeLibraryAndExitThread`.
            let _owned = OwnedHandle::from_raw(thread_handle);
            Ok(())
        }
        Err(_) => {
            // SAFETY: Thread was never created; reclaim ownership for caller rollback.
            let reclaimed = unsafe { Box::from_raw(raw_ptr) };
            Err(reclaimed)
        }
    }
}

unsafe extern "system" fn watchdog_thread_entry(param: *mut c_void) -> u32 {
    if param.is_null() {
        return 0;
    }

    // Run full teardown inside an inner scope so EVERY heap allocation and kernel handle is
    // dropped BEFORE `FreeLibraryAndExitThread` unmaps the DLL image.
    let unload_plan = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `spawn_watchdog_thread` transferred sole ownership of `Box<WatchdogContext>`.
        let ctx = unsafe { Box::from_raw(param as *mut WatchdogContext) };
        run_watchdog(*ctx)
    }));

    if let Ok((hmod, true)) = unload_plan
        && !hmod.0.is_null()
    {
        // SAFETY: Subclass has been removed on `tray_tid`, `WM_NULL` barrier & in-flight
        // callback count have reached 0, sender thread has exited via `handle.join()`, and all
        // Rust locals/handles have been dropped.
        unsafe { FreeLibraryAndExitThread(hmod, 0) };
    }
    0
}

fn run_watchdog(ctx: WatchdogContext) -> (HMODULE, bool) {
    let WatchdogContext {
        module_ref,
        host_process,
        stop_event,
        destroy_event,
        pipe_error_event,
        subclass_removed_event,
        target_hwnd_raw,
        tray_tid,
        detach_msg,
        queue,
        sender_handle,
    } = ctx;

    let wait_handles: [HANDLE; 4] = [
        host_process.raw(),
        stop_event.raw(),
        destroy_event.raw(),
        pipe_error_event.raw(),
    ];

    let wait_res = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };
    let reason = match wait_res.0.wrapping_sub(WAIT_OBJECT_0.0) {
        0 => DetachReason::HostProcessExited,
        1 => DetachReason::HostStopEvent,
        2 => DetachReason::TrayWindowDestroyed,
        3 => DetachReason::PipeError,
        _ => DetachReason::PipeError,
    };

    // Step 1: Signal shutdown so `tray_tap_subclass_proc` detaches on its next message.
    crate::mark_shutting_down();
    begin_shutdown();

    // Step 2: Confirm `RemoveWindowSubclass` executes on `Shell_TrayWnd`'s UI thread.
    let hwnd = HWND(target_hwnd_raw as *mut c_void);
    let mut safe_to_unload = wait_for_subclass_removal(hwnd, detach_msg, &subclass_removed_event);

    // Step 3: Wait for `in_flight_callbacks() == 0` FIRST, then execute a verified synchronous
    // `WM_NULL` round-trip barrier on `Shell_TrayWnd` PLUS a `PostThreadMessageW(WM_NULL)` queue
    // drain on `tray_tid` so zero epilogue instructions or queued `WH_GETMESSAGE` frames remain in
    // `tray_tap.dll` code pages when `FreeLibraryAndExitThread` unmaps the module.
    if safe_to_unload {
        safe_to_unload = wait_for_callback_quiescence_and_barriers(hwnd, tray_tid);
    }

    // Step 4: Stop and join the background named-pipe sender thread (`handle.join()` per lint).
    queue.stop(reason);
    let handle = sender_handle;
    let _ = handle.join();

    // Step 5: Clear global runtime pointers and release all owned kernel handles.
    clear_runtime_state();
    if safe_to_unload {
        crate::reset_state_idle();
    }

    drop(queue);
    drop(subclass_removed_event);
    drop(pipe_error_event);
    drop(destroy_event);
    drop(stop_event);
    drop(host_process);

    // Transfer module refcount ONLY when unloading is guaranteed UAF-free; otherwise keep the
    // reference leaked intentionally to prevent jumping into unmapped code pages.
    let hmod = module_ref.into_raw();
    let _ = subclass::is_subclass_removed();
    (hmod, safe_to_unload)
}

fn wait_for_subclass_removal(
    hwnd: HWND,
    detach_msg: u32,
    subclass_removed_event: &OwnedHandle,
) -> bool {
    for _ in 0..MAX_DETACH_RETRY_ROUNDS {
        if is_subclass_removed() {
            return true;
        }
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return true;
        }
        if detach_msg != 0 {
            let _ = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    detach_msg,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_NORMAL,
                    DETACH_WAIT_SLICE_MS,
                    None,
                )
            };
            if is_subclass_removed() {
                return true;
            }
            let _ = unsafe { PostMessageW(Some(hwnd), detach_msg, WPARAM(0), LPARAM(0)) };
        }
        let waited = unsafe { WaitForSingleObject(subclass_removed_event.raw(), DETACH_WAIT_SLICE_MS) };
        if waited == WAIT_OBJECT_0 || is_subclass_removed() {
            return true;
        }
    }
    is_subclass_removed() || !unsafe { IsWindow(Some(hwnd)).as_bool() }
}

#[inline]
fn evaluate_post_quiescence_barrier(
    window_alive: bool,
    wm_null_succeeded: bool,
    final_in_flight: u32,
) -> bool {
    final_in_flight == 0 && (!window_alive || wm_null_succeeded)
}

fn send_wm_null_barrier(hwnd: HWND) -> (bool, bool) {
    let alive = unsafe { IsWindow(Some(hwnd)).as_bool() };
    if !alive {
        return (false, true);
    }
    let mut barrier_res: usize = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            500,
            Some(&mut barrier_res),
        )
    };
    let still_alive = unsafe { IsWindow(Some(hwnd)).as_bool() };
    (still_alive, sent.0 != 0 || !still_alive)
}

fn wait_for_callback_quiescence_and_barriers(hwnd: HWND, tray_tid: u32) -> bool {
    let mut quiescent = false;
    for _ in 0..MAX_IN_FLIGHT_WAIT_ROUNDS {
        if in_flight_callbacks() == 0 {
            quiescent = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !quiescent {
        return false;
    }

    // First post-quiescence synchronous `WM_NULL` round-trip proving `tray_tid` returned to top-level
    // `user32` dispatch (never an inner modal loop while an outer callback epilogue is still on stack).
    let (alive1, ok1) = send_wm_null_barrier(hwnd);
    if !evaluate_post_quiescence_barrier(alive1, ok1, in_flight_callbacks()) {
        return false;
    }

    // Nudge `tray_tid`'s posted message queue + brief grace window so any concurrent `WH_GETMESSAGE`
    // hook frame retires completely after host `UnhookWindowsHookEx`.
    if tray_tid != 0 {
        let _ = unsafe { PostThreadMessageW(tray_tid, WM_NULL, WPARAM(0), LPARAM(0)) };
        std::thread::sleep(Duration::from_millis(35));
    }

    let (alive2, ok2) = send_wm_null_barrier(hwnd);
    evaluate_post_quiescence_barrier(alive2, ok2, in_flight_callbacks())
}

#[cfg(test)]
mod tests {
    use super::evaluate_post_quiescence_barrier;

    #[test]
    fn post_quiescence_barrier_rejects_wm_null_timeout_or_nonzero_in_flight() {
        assert!(!evaluate_post_quiescence_barrier(true, false, 0));
        assert!(!evaluate_post_quiescence_barrier(true, true, 1));
        assert!(!evaluate_post_quiescence_barrier(false, true, 2));
        assert!(evaluate_post_quiescence_barrier(true, true, 0));
        assert!(evaluate_post_quiescence_barrier(false, false, 0));
    }
}
