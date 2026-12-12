//! Minimal, single-thread, strictly read-only `Shell_TrayWnd` tap DLL (`tray_tap.dll`).
//!
//! Loaded exclusively into `explorer.exe`'s `Shell_TrayWnd` UI thread via one-shot
//! `SetWindowsHookExW(WH_GETMESSAGE, tray_tap_getmsg_proc, hmod, tray_tid)`. On the first message
//! it self-references the DLL via `GetModuleHandleExW(FROM_ADDRESS)`, attaches a read-only
//! `comctl32::SetWindowSubclass` observer, and starts a Watchdog thread that guarantees
//! deterministic zero-residue `FreeLibraryAndExitThread` teardown on host exit, crash, or kill.
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod icon;
pub mod protocol;
pub mod raii;
pub mod rect_answer;
pub mod subclass;
pub mod watchdog;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Shell::{RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetWindowThreadProcessId, IsWindow, RegisterWindowMessageW,
};
use windows::core::{BOOL, PCWSTR};

use crate::protocol::{
    ACTIVE_MAGIC, ACTIVE_SHM_NAME, CONFIG_MAGIC, DETACH_WINDOW_MSG_NAME, DetachReason,
    TRAY_TAP_ACTIVE_SIZE, TRAY_TAP_CONFIG_SIZE, TrayTapActive, TrayTapSharedConfig,
    encode_wide_nul, format_config_shm_name_wide_nul,
};
use crate::raii::{
    OwnedMapView, OwnedModuleRef, create_manual_reset_event, open_file_mapping_read,
    open_host_process_sync, open_sync_event,
};
use crate::subclass::{
    EventQueue, InFlightGuard, SUBCLASS_ID, SenderConfig, clear_runtime_state,
    install_runtime_state, spawn_sender_thread, tray_tap_subclass_proc,
};
use crate::watchdog::{WatchdogContext, spawn_watchdog_thread};

const STATE_IDLE: u8 = 0;
const STATE_INSTALLING: u8 = 1;
const STATE_ACTIVE: u8 = 2;
const STATE_SHUTTING_DOWN: u8 = 3;

static TAP_STATE: AtomicU8 = AtomicU8::new(STATE_IDLE);

pub(crate) fn mark_shutting_down() {
    TAP_STATE.store(STATE_SHUTTING_DOWN, Ordering::Release);
}

pub(crate) fn reset_state_idle() {
    TAP_STATE.store(STATE_IDLE, Ordering::Release);
}

/// Minimal loader-lock-safe DLL entry point: disables per-thread notifications and performs zero
/// locks, waits, or I/O.
///
/// # Safety
/// Must only be invoked by the Windows PE loader under standard `DllMain` ABI guarantees.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: HINSTANCE,
    fdw_reason: u32,
    _lpv_reserved: *mut c_void,
) -> BOOL {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if fdw_reason == DLL_PROCESS_ATTACH {
        let _ = unsafe { DisableThreadLibraryCalls(HMODULE(hinst_dll.0)) };
    }
    BOOL(1)
}

/// Exported `WH_GETMESSAGE` hook callback invoked once on `explorer.exe`'s `Shell_TrayWnd` thread.
///
/// Bootstraps the read-only subclass, sender thread, and Watchdog thread on first invocation and
/// always chains immediately to `CallNextHookEx`.
///
/// # Safety
/// Must only be invoked by Windows `SetWindowsHookExW(WH_GETMESSAGE, ...)` dispatch with valid
/// Win32 hook parameters (`code`, `wparam`, `lparam`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn tray_tap_getmsg_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _guard = InFlightGuard::enter();
    if code >= 0 && TAP_STATE.load(Ordering::Acquire) == STATE_IDLE {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _ = try_bootstrap_from_hook();
        }));
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

struct InstallStateRollback {
    armed: bool,
}

impl InstallStateRollback {
    fn new() -> Self {
        Self { armed: true }
    }

    fn commit_active(&mut self) {
        self.armed = false;
        // Only promote INSTALLING -> ACTIVE; never clobber an immediate SHUTTING_DOWN transition.
        let _ = TAP_STATE.compare_exchange(
            STATE_INSTALLING,
            STATE_ACTIVE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

impl Drop for InstallStateRollback {
    fn drop(&mut self) {
        if self.armed {
            TAP_STATE.store(STATE_IDLE, Ordering::Release);
        }
    }
}

fn try_bootstrap_from_hook() -> Option<()> {
    // Step 1: Read active pointer block via atomic seqlock snapshot (zero `&[u8]` SHM UB) and
    // verify we are running on the exact target HWND thread.
    let active_name = encode_wide_nul(ACTIVE_SHM_NAME);
    let active_mapping = open_file_mapping_read(&active_name)?;
    let active_view = OwnedMapView::map_read(&active_mapping, TRAY_TAP_ACTIVE_SIZE)?;
    let mut active_buf = [0u8; TRAY_TAP_ACTIVE_SIZE];
    if !active_view.read_seqlock_snapshot(ACTIVE_MAGIC, 12, &mut active_buf) {
        return None;
    }
    active_buf[12..16].fill(0);
    let active = TrayTapActive::from_bytes(&active_buf)?;
    drop(active_view);
    drop(active_mapping);

    let target_hwnd = HWND(active.target_hwnd as usize as *mut c_void);
    if target_hwnd.0.is_null() || !unsafe { IsWindow(Some(target_hwnd)).as_bool() } {
        return None;
    }

    let mut target_pid: u32 = 0;
    let target_tid = unsafe { GetWindowThreadProcessId(target_hwnd, Some(&mut target_pid)) };
    let current_tid = unsafe { GetCurrentThreadId() };
    let current_pid = unsafe { GetCurrentProcessId() };
    if target_tid == 0 || target_tid != current_tid || target_pid != current_pid {
        return None;
    }

    // Step 2: Claim single-instance bootstrap transition (`IDLE -> INSTALLING`).
    if TAP_STATE
        .compare_exchange(
            STATE_IDLE,
            STATE_INSTALLING,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_err()
    {
        return None;
    }
    let mut rollback = InstallStateRollback::new();

    // Step 3: Read per-host configuration block (`Local\RuneMacShellTrayTapCfg_<host_pid>`).
    let cfg_name = format_config_shm_name_wide_nul(active.host_pid);
    let cfg_mapping = open_file_mapping_read(&cfg_name)?;
    let cfg_view = OwnedMapView::map_read(&cfg_mapping, TRAY_TAP_CONFIG_SIZE)?;
    let mut cfg_buf = [0u8; TRAY_TAP_CONFIG_SIZE];
    if !cfg_view.read_seqlock_snapshot(CONFIG_MAGIC, 12, &mut cfg_buf) {
        return None;
    }
    cfg_buf[12..16].fill(0);
    let cfg = TrayTapSharedConfig::from_bytes(&cfg_buf)?;
    drop(cfg_view);
    drop(cfg_mapping);

    if cfg.host_pid != active.host_pid || cfg.target_hwnd != active.target_hwnd {
        return None;
    }
    let pipe_name_wide_nul = cfg.pipe_name_wide_nul();
    let stop_event_name_wide_nul = cfg.stop_event_name_wide_nul();

    // Step 4: Increment our own DLL refcount (`FROM_ADDRESS`, never `PIN`) so `tray_tap.dll` stays
    // resident after the host unhooks `WH_GETMESSAGE` and can be cleanly freed by Watchdog.
    let module_ref = OwnedModuleRef::acquire_from_address(tray_tap_getmsg_proc as *const c_void)?;

    // Step 5: Open host synchronization handles & allocate internal events.
    let host_process = open_host_process_sync(cfg.host_pid)?;
    let stop_event = open_sync_event(&stop_event_name_wide_nul)?;
    let destroy_event = create_manual_reset_event()?;
    let pipe_error_event = create_manual_reset_event()?;
    let subclass_removed_event = create_manual_reset_event()?;

    let detach_msg_wide = encode_wide_nul(DETACH_WINDOW_MSG_NAME);
    let detach_msg = unsafe { RegisterWindowMessageW(PCWSTR(detach_msg_wide.as_ptr())) };
    if detach_msg == 0 {
        return None;
    }

    let queue = Arc::new(EventQueue::new());
    install_runtime_state(
        cfg.host_pid,
        detach_msg,
        destroy_event.raw(),
        subclass_removed_event.raw(),
        Arc::clone(&queue),
    );

    // Step 6: Attach read-only subclass on `Shell_TrayWnd` (we are already on `tray_tid`).
    let installed = unsafe {
        SetWindowSubclass(target_hwnd, Some(tray_tap_subclass_proc), SUBCLASS_ID, 0).as_bool()
    };
    if !installed {
        clear_runtime_state();
        return None;
    }

    // Step 7: Spawn non-blocking background pipe sender thread.
    let sender_cfg = SenderConfig {
        pipe_name_wide_nul,
        explorer_pid: current_pid,
        tray_tid: current_tid,
        target_hwnd: active.target_hwnd as i64,
        queue: Arc::clone(&queue),
        pipe_error_event_raw: pipe_error_event.raw().0 as usize,
    };
    let Some(sender_handle) = spawn_sender_thread(sender_cfg) else {
        unsafe {
            let _ = RemoveWindowSubclass(target_hwnd, Some(tray_tap_subclass_proc), SUBCLASS_ID);
        }
        clear_runtime_state();
        return None;
    };

    // Step 8: Spawn deterministic Watchdog thread handing over `module_ref` and all handles.
    let wd_ctx = WatchdogContext {
        module_ref,
        host_process,
        stop_event,
        destroy_event,
        pipe_error_event,
        subclass_removed_event,
        target_hwnd_raw: target_hwnd.0 as usize,
        tray_tid: current_tid,
        detach_msg,
        queue: Arc::clone(&queue),
        sender_handle,
    };
    if let Err(reclaimed) = spawn_watchdog_thread(wd_ctx) {
        // Watchdog failed to start; tear down synchronously on `tray_tid` right now.
        unsafe {
            let _ = RemoveWindowSubclass(target_hwnd, Some(tray_tap_subclass_proc), SUBCLASS_ID);
        }
        reclaimed.queue.stop(DetachReason::SubclassFailed);
        let handle = reclaimed.sender_handle;
        let _ = handle.join();
        clear_runtime_state();
        // `reclaimed.module_ref` drops here and releases the +1 module refcount cleanly.
        return None;
    }

    rollback.commit_active();
    Some(())
}
