//! Kernel process-termination watcher (`RegisterWaitForSingleObject` + `OwnedHandle::open_process`),
//! nanosecond HWND ABA liveness validation, and Stage Manager / Dock authoritative routing.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_win32::OwnedHandle;
use windows::Win32::Foundation::{HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    INFINITE, PROCESS_SYNCHRONIZE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetPropW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
};
use windows::core::w;

use super::bus::{BusEvent, LockFreeShellBus};

/// Snapshot attributes evaluated by [`is_managed_window_alive_snapshot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowLivenessSnapshot {
    pub is_window: bool,
    pub cur_pid: u32,
    pub is_visible: bool,
    pub has_tasklist_deleted: bool,
    pub is_native_dwm_cloaked: bool,
}

/// Pure nanosecond HWND + PID ABA guard testable without live OS processes.
#[inline]
pub fn is_managed_window_alive_snapshot(
    snap: WindowLivenessSnapshot,
    expected_pid: u32,
) -> bool {
    if !snap.is_window || !snap.is_visible || snap.has_tasklist_deleted || snap.is_native_dwm_cloaked
    {
        return false;
    }
    if expected_pid != 0 {
        return snap.cur_pid == expected_pid;
    }
    snap.cur_pid != 0
}

/// Live Win32 liveness + ABA PID check (`IsWindow` + `GetWindowThreadProcessId` bypass UIPI).
pub fn is_managed_window_alive(
    hwnd: HWND,
    expected_pid: u32,
    is_our_dwm_cloak: bool,
) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let is_window = unsafe { IsWindow(Some(hwnd)).as_bool() };
    if !is_window {
        return false;
    }
    let mut cur_pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut cur_pid)) };
    if tid == 0 {
        return false;
    }
    let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let has_tasklist_deleted = unsafe { !GetPropW(hwnd, w!("ITaskList_Deleted")).is_invalid() };
    let mut cloaked_val: u32 = 0;
    let dwm_cloaked = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked_val as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked_val != 0;
    let is_native_dwm_cloaked = dwm_cloaked && !is_our_dwm_cloak;

    is_managed_window_alive_snapshot(
        WindowLivenessSnapshot {
            is_window,
            cur_pid,
            is_visible,
            has_tasklist_deleted,
            is_native_dwm_cloaked,
        },
        expected_pid,
    )
}

/// Dock click routing outcome when Stage Manager is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageDockRoute {
    /// Foreground active-stage app clicked on Dock -> fold into sidebar via Stage Manager (0 Genie).
    StageStashActiveApp,
    /// Sidebar background app (or `Alt+Click` pull) -> restore/merge via Stage Manager.
    StageActivateOrPull { alt_held: bool },
    /// Untracked / launcher / modifier pass-through.
    PassThroughToDock,
}

/// Single authoritative routing policy for Dock clicks while Stage Manager is enabled.
#[inline]
pub fn decide_stage_dock_click_route(
    stage_enabled: bool,
    alt_held: bool,
    is_in_active_stage: bool,
    is_in_background_sidebar: bool,
    is_foreground_minimize_intent: bool,
) -> StageDockRoute {
    if !stage_enabled {
        return StageDockRoute::PassThroughToDock;
    }
    if alt_held && (is_in_background_sidebar || is_in_active_stage) {
        return StageDockRoute::StageActivateOrPull { alt_held: true };
    }
    if is_in_active_stage && is_foreground_minimize_intent {
        return StageDockRoute::StageStashActiveApp;
    }
    if is_in_background_sidebar {
        return StageDockRoute::StageActivateOrPull { alt_held: false };
    }
    StageDockRoute::PassThroughToDock
}

struct WaitContext {
    pid: u32,
    bus: Arc<LockFreeShellBus>,
    fired: AtomicBool,
}

struct WatchedProcessEntry {
    refcount: usize,
    _proc_handle: OwnedHandle,
    wait_handle: HANDLE,
    ctx_ptr: *mut WaitContext,
}

/// Zero-CPU kernel wait watcher (`RegisterWaitForSingleObject`) emitting [`BusEvent::ProcessTerminated`].
#[derive(Default)]
pub(super) struct ProcessExitWatcher {
    entries: HashMap<u32, WatchedProcessEntry>,
}

impl ProcessExitWatcher {
    pub(super) fn watch_pid(&mut self, pid: u32, bus: &Arc<LockFreeShellBus>) {
        if pid == 0 || pid == std::process::id() {
            return;
        }
        if let Some(existing) = self.entries.get_mut(&pid) {
            existing.refcount += 1;
            return;
        }
        let Ok(proc_handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) else {
            return;
        };
        let ctx_ptr = Box::into_raw(Box::new(WaitContext {
            pid,
            bus: Arc::clone(bus),
            fired: AtomicBool::new(false),
        }));
        let mut wait_handle = HANDLE::default();
        let ok = unsafe {
            RegisterWaitForSingleObject(
                &mut wait_handle,
                proc_handle.0,
                Some(process_exit_wait_cb),
                Some(ctx_ptr.cast()),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        }
        .is_ok();
        if !ok {
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            return;
        }
        self.entries.insert(
            pid,
            WatchedProcessEntry {
                refcount: 1,
                _proc_handle: proc_handle,
                wait_handle,
                ctx_ptr,
            },
        );
    }

    pub(super) fn release_pid(&mut self, pid: u32) {
        let should_remove = if let Some(entry) = self.entries.get_mut(&pid) {
            entry.refcount = entry.refcount.saturating_sub(1);
            entry.refcount == 0
        } else {
            false
        };
        if should_remove && let Some(entry) = self.entries.remove(&pid) {
            unregister_wait_and_free(entry);
        }
    }

    pub(super) fn remove_pid(&mut self, pid: u32) {
        if let Some(entry) = self.entries.remove(&pid) {
            unregister_wait_and_free(entry);
        }
    }

    pub(super) fn clear_all(&mut self) {
        let drained: Vec<(u32, WatchedProcessEntry)> = self.entries.drain().collect();
        for (_, entry) in drained {
            unregister_wait_and_free(entry);
        }
    }
}

impl Drop for ProcessExitWatcher {
    fn drop(&mut self) {
        self.clear_all();
    }
}

fn unregister_wait_and_free(entry: WatchedProcessEntry) {
    if !entry.wait_handle.0.is_null() {
        unsafe {
            let _ = UnregisterWaitEx(entry.wait_handle, Some(INVALID_HANDLE_VALUE));
        }
    }
    if !entry.ctx_ptr.is_null() {
        unsafe {
            drop(Box::from_raw(entry.ctx_ptr));
        }
    }
}

unsafe extern "system" fn process_exit_wait_cb(ctx: *mut c_void, _timer_or_wait_fired: bool) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &*(ctx.cast::<WaitContext>()) };
    if !c.fired.swap(true, Ordering::AcqRel) {
        c.bus.post(BusEvent::ProcessTerminated(c.pid));
    }
}
