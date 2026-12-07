use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, RegisterWindowMessageW,
    SendNotifyMessageW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::explorer_guard::shell_owner_pid;

use super::super::enumerate::snapshot_pid_to_exe_name_lower;
use super::super::types::mark_taskbar_created_broadcast_now;
use super::window::{ACTIVE_PROXY_TRAY_HWND, reassert_tray_proxy_topmost};

pub(in crate::tray) fn rehide_taskbars_after_proxy_broadcast_with<F>(
    taskbars_hidden: bool,
    rehide: F,
) -> bool
where
    F: FnOnce(),
{
    if taskbars_hidden {
        rehide();
        true
    } else {
        false
    }
}

pub(in crate::tray) fn broadcast_taskbar_created_and_rehide_shell() {
    broadcast_taskbar_created();
    let _ = rehide_taskbars_after_proxy_broadcast_with(
        crate::explorer_guard::are_shell_taskbars_hidden(),
        crate::explorer_guard::rehide_visible_taskbars,
    );
}

/// Pure target filter for `broadcast_taskbar_created`: skips our own process, `explorer.exe`
/// (so Explorer's native `Shell_TrayWnd` is never woken/restacked on startup), and Lively
/// Wallpaper (`lively*.exe`, which restarts its desktop worker on synthetic `TaskbarCreated`).
#[inline]
pub(in crate::tray) fn should_skip_taskbar_created_target(
    pid: u32,
    self_pid: u32,
    explorer_pid: u32,
    exe_file_name_lower: &str,
) -> bool {
    if pid == 0 || pid == self_pid || (explorer_pid != 0 && pid == explorer_pid) {
        return true;
    }
    exe_file_name_lower == "explorer.exe"
        || crate::tray::is_self_shell_exe(exe_file_name_lower)
        || exe_file_name_lower.starts_with("lively")
}

pub(crate) fn broadcast_taskbar_created() {
    let msg_id = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if msg_id == 0 {
        return;
    }
    // The burst of re-registrations this broadcast triggers must resolve to our proxy: pin it to the
    // top of the Z-order right before broadcasting and stamp the grace window.
    let proxy_raw = ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire);
    if proxy_raw != 0 {
        reassert_tray_proxy_topmost(HWND(proxy_raw as usize as *mut c_void));
    }
    mark_taskbar_created_broadcast_now();
    let self_pid = unsafe { GetCurrentProcessId() };
    let explorer_pid = shell_owner_pid().unwrap_or(0);
    let pid_to_exe = snapshot_pid_to_exe_name_lower();

    struct BroadcastCtx<'a> {
        msg_id: u32,
        self_pid: u32,
        explorer_pid: u32,
        pid_to_exe: &'a HashMap<u32, String>,
    }

    unsafe extern "system" fn enum_top_broadcast_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &*(lparam.0 as *const BroadcastCtx<'_>) };
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let exe_lower = ctx.pid_to_exe.get(&pid).map(String::as_str).unwrap_or("");
        if !should_skip_taskbar_created_target(pid, ctx.self_pid, ctx.explorer_pid, exe_lower) {
            unsafe {
                let _ = SendNotifyMessageW(hwnd, ctx.msg_id, WPARAM(0), LPARAM(0));
            }
        }
        BOOL(1)
    }

    // Use `EnumWindows` instead of `HWND_BROADCAST` so Explorer's `Shell_TrayWnd` is never
    // woken/restacked and `lively*.exe` wallpaper workers are never disrupted.
    let ctx = BroadcastCtx {
        msg_id,
        self_pid,
        explorer_pid,
        pid_to_exe: &pid_to_exe,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_top_broadcast_proc),
            LPARAM(&ctx as *const BroadcastCtx<'_> as isize),
        );
    }

    // `EnumWindows` never visits `HWND_MESSAGE` message-only windows (`tray-icon` / Tauri,
    // `Gemini.AppLauncher.MessageWindow`, `Electron_NotifyIconHostWindow`, `.NET` message sinks).
    // Explicitly notify every eligible `HWND_MESSAGE` child too!
    let mut prev: Option<HWND> = None;
    for _ in 0..4096 {
        let Ok(child) =
            (unsafe { FindWindowExW(Some(HWND_MESSAGE), prev, PCWSTR::null(), PCWSTR::null()) })
        else {
            break;
        };
        if child.0.is_null() {
            break;
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(child, Some(&mut pid));
        }
        let exe_lower = pid_to_exe.get(&pid).map(String::as_str).unwrap_or("");
        if !should_skip_taskbar_created_target(pid, self_pid, explorer_pid, exe_lower) {
            unsafe {
                let _ = SendNotifyMessageW(child, msg_id, WPARAM(0), LPARAM(0));
            }
        }
        prev = Some(child);
    }
    crate::logger::log_info(format!(
        "broadcasted TaskbarCreated (msg=0x{msg_id:x}) via targeted EnumWindows + HWND_MESSAGE (skipping explorer/self/lively)"
    ));
}
