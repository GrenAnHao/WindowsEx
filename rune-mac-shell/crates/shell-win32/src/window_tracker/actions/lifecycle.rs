//! Polite close, minimize-all, graceful quit, and protected force-quit window actions.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_STYLE, GetForegroundWindow, GetLastActivePopup, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW, SC_CLOSE,
    SW_SHOW, ShowWindowAsync, WM_CLOSE, WM_SYSCOMMAND, WS_DISABLED, WS_SYSMENU,
};
use windows::core::BOOL;

use crate::raii::OwnedHandle;
use crate::{Result, ShellWin32Error};

use super::super::enumerate::{
    DockAppEntry, enumerate_taskbar_windows, normalize_app_id, query_process_exe_and_aumid,
    query_window_aumid, read_window_class, resolve_effective_pid,
};

fn collect_live_entry_hwnds(entry: &DockAppEntry) -> Vec<isize> {
    let mut out = Vec::with_capacity(entry.hwnds.len() + entry.windows.len());
    let mut push_if_live = |raw: isize| {
        if raw == 0 || out.contains(&raw) {
            return;
        }
        let h = HWND(raw as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            out.push(raw);
        }
    };
    for &raw in &entry.hwnds {
        push_if_live(raw);
    }
    for w in &entry.windows {
        push_if_live(w.hwnd);
    }
    for raw in crate::dock_click::hidden_app_hwnds(&entry.app_id) {
        push_if_live(raw);
    }
    out
}

pub(in super::super) fn is_uwp_frame_host_process(exe_path: Option<&Path>) -> bool {
    exe_path
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("applicationframehost.exe"))
}

fn is_window_cloaked_hwnd(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    hr.is_ok() && cloaked != 0
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
        return unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_OBJECT_0;
    }
    OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).is_ok()
}

/// Maximum handles accepted by a single Win32 `WaitForMultipleObjects` call (`MAXIMUM_WAIT_OBJECTS`).
const MAX_WAIT_OBJECTS: usize = 64;

/// Kernel-object zero-polling wait for all processes in `pids` to terminate within `timeout`.
///
/// Opens each PID with `PROCESS_SYNCHRONIZE` and blocks on `WaitForMultipleObjects` so exiting
/// processes wake immediately in `< 1 ms` without `sleep` polling. Removes exited PIDs from
/// `pids` in-place and returns `true` when all tracked processes have exited.
pub(in super::super) fn wait_for_pids_exit_kernel(
    pids: &mut HashSet<u32>,
    timeout: Duration,
) -> bool {
    if pids.is_empty() {
        return true;
    }
    let deadline = Instant::now() + timeout;

    let mut waitable: Vec<(u32, OwnedHandle)> = Vec::with_capacity(pids.len());
    let mut unwaitable: Vec<u32> = Vec::new();
    let initial_pids: Vec<u32> = pids.iter().copied().collect();
    for pid in initial_pids {
        if pid == 0 {
            pids.remove(&pid);
            continue;
        }
        match OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(handle) => {
                // Fast-path check for processes that already exited before we entered the wait.
                if unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0 {
                    pids.remove(&pid);
                } else {
                    waitable.push((pid, handle));
                }
            }
            Err(_) => {
                if !is_pid_alive(pid) {
                    pids.remove(&pid);
                } else {
                    unwaitable.push(pid);
                }
            }
        }
    }

    while !waitable.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(u128::from(u32::MAX - 1)) as u32;
        if remaining_ms == 0 {
            break;
        }

        // Handle chunks of up to 64 handles (`MAXIMUM_WAIT_OBJECTS`).
        let batch_len = waitable.len().min(MAX_WAIT_OBJECTS);
        let raw_handles: Vec<HANDLE> = waitable[..batch_len]
            .iter()
            .map(|(_, h)| h.0)
            .collect();

        let wait_res = unsafe { WaitForMultipleObjects(&raw_handles, false, remaining_ms) };
        let base = WAIT_OBJECT_0.0;
        let val = wait_res.0;
        if val >= base && (val - base) < batch_len as u32 {
            let idx = (val - base) as usize;
            let (exited_pid, _handle) = waitable.swap_remove(idx);
            pids.remove(&exited_pid);
            // Opportunistically drain any other handles that signaled simultaneously.
            let mut i = 0;
            while i < waitable.len() {
                if unsafe { WaitForSingleObject(waitable[i].1.0, 0) } == WAIT_OBJECT_0 {
                    let (done_pid, _h) = waitable.swap_remove(i);
                    pids.remove(&done_pid);
                } else {
                    i += 1;
                }
            }
        } else if wait_res == WAIT_TIMEOUT {
            break;
        } else {
            // WAIT_ABANDONED or WAIT_FAILED: stop waiting and let liveness filter clean up.
            break;
        }
    }

    // Re-check any unwaitable PIDs once without spinning.
    for pid in unwaitable {
        if !is_pid_alive(pid) {
            pids.remove(&pid);
        }
    }

    pids.is_empty()
}

/// Kernel-object zero-polling wait for a single process `pid` to exit within `timeout`.
/// Returns `true` if the process exited before the timeout elapsed.
pub(in super::super) fn wait_for_single_pid_exit_kernel(pid: u32, timeout: Duration) -> bool {
    if pid == 0 {
        return true;
    }
    let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) else {
        return !is_pid_alive(pid);
    };
    let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    let res = unsafe { WaitForSingleObject(handle.0, ms) };
    res == WAIT_OBJECT_0
}

fn pid_visible_and_hidden_top_level_windows(pid: u32) -> (bool, Vec<HWND>) {
    struct Scan {
        pid: u32,
        has_visible: bool,
        hidden: Vec<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut Scan) };
        let mut win_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if win_pid != scan.pid {
            return BOOL(1);
        }
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && !is_window_cloaked_hwnd(hwnd) {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                scan.has_visible = true;
            }
        } else {
            scan.hidden.push(hwnd);
        }
        BOOL(1)
    }

    let mut scan = Scan {
        pid,
        has_visible: false,
        hidden: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut scan as *mut Scan as isize),
        );
    }
    (scan.has_visible, scan.hidden)
}

/// Sends a polite taskbar-equivalent close request to `raw`:
/// - Unhides app-hidden windows first so unsaved-changes prompts are never invisible.
/// - Prefers `WM_SYSCOMMAND(SC_CLOSE)` for windows with `WS_SYSMENU` (required by UWP, WinUI 3,
///   and modern Chromium/Electron frames), falling back to `WM_CLOSE`.
/// - Propagates real Win32 errors (e.g. `ERROR_ACCESS_DENIED` under UIPI).
pub(crate) fn post_polite_close_to_hwnd(raw: isize) -> Result<(HWND, bool)> {
    if raw == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let hwnd = HWND(raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {raw:#x} is not a valid window"
        )));
    }
    if crate::dock_click::is_hwnd_app_hidden(raw) {
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
        crate::dock_click::clear_app_hidden_hwnds(&[raw]);
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    if (style & WS_SYSMENU.0) != 0 {
        match unsafe {
            PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_CLOSE as usize),
                LPARAM(0),
            )
        } {
            Ok(()) => Ok((hwnd, true)),
            Err(sys_err) => unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                .map(|()| (hwnd, false))
                .map_err(|_| ShellWin32Error::win32("PostMessageW(SC_CLOSE/WM_CLOSE)", sys_err)),
        }
    } else {
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map(|()| (hwnd, false))
            .map_err(|e| ShellWin32Error::win32("PostMessageW(WM_CLOSE)", e))
    }
}

/// Politely requests every open (and app-hidden) window of `entry` to close via
/// `WM_SYSCOMMAND(SC_CLOSE)` / `WM_CLOSE`, following up with `WM_CLOSE` if a `WS_SYSMENU`
/// custom frame stayed open without spawning a modal confirmation dialog.
pub fn close_all_windows(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    if live_hwnds.is_empty() {
        return Err(ShellWin32Error::NotFound(format!(
            "no live windows to close for '{}'",
            entry.title
        )));
    }

    let mut delivered_any = false;
    let mut syscommand_hwnds = Vec::new();
    let mut last_err: Option<ShellWin32Error> = None;

    for raw in live_hwnds {
        match post_polite_close_to_hwnd(raw) {
            Ok((hwnd, used_syscommand)) => {
                delivered_any = true;
                if used_syscommand {
                    syscommand_hwnds.push(hwnd);
                }
            }
            Err(err) => last_err = Some(err),
        }
    }

    if !delivered_any {
        return Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no live windows to close for '{}'", entry.title))
        }));
    }

    if !syscommand_hwnds.is_empty() {
        for _ in 0..6 {
            let any_still_open = syscommand_hwnds.iter().any(|&h| {
                unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
            });
            if !any_still_open {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        for h in syscommand_hwnds {
            if unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool() {
                let style = unsafe { GetWindowLongPtrW(h, GWL_STYLE) } as u32;
                let is_enabled = (style & WS_DISABLED.0) == 0;
                let last_popup = unsafe { GetLastActivePopup(h) };
                if is_enabled && last_popup == h {
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }

    Ok(())
}

/// Politely quits `entry`: first closes all open/app-hidden windows via [`close_all_windows`];
/// if a non-protected, non-shared process hides all visible windows to the system tray instead of
/// exiting (e.g., WeChat, Clash Verge, Steam, Discord), follows up with `WM_CLOSE` on remaining
/// hidden windows and gracefully terminates the tray-resident process only once 0 visible windows
/// remain. Never terminates `explorer.exe`, critical system processes, `ApplicationFrameHost.exe`,
/// shared multi-profile browser processes, or processes showing an unsaved-changes dialog.
pub fn quit_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let self_pid = unsafe { GetCurrentProcessId() };
    let is_profile_scoped = entry.app_id.contains("::profile=");

    let mut candidate_pids = HashSet::new();
    if !is_profile_scoped {
        for &raw in &live_hwnds {
            let hwnd = HWND(raw as *mut c_void);
            let mut host_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
            }
            let effective_pid = resolve_effective_pid(hwnd, &read_window_class(hwnd), host_pid);
            if effective_pid == 0 || effective_pid == self_pid {
                continue;
            }
            let (exe_path, _) = query_process_exe_and_aumid(effective_pid);
            if crate::controls::is_protected_system_process(exe_path.as_deref())
                || is_uwp_frame_host_process(exe_path.as_deref())
            {
                continue;
            }
            candidate_pids.insert(effective_pid);
        }

        if !candidate_pids.is_empty() {
            for win in enumerate_taskbar_windows() {
                if live_hwnds.contains(&win.hwnd) {
                    continue;
                }
                let wh = HWND(win.hwnd as *mut c_void);
                let mut host_pid: u32 = 0;
                unsafe {
                    let _ = GetWindowThreadProcessId(wh, Some(&mut host_pid));
                }
                let eff = resolve_effective_pid(wh, &read_window_class(wh), host_pid);
                if candidate_pids.contains(&eff) {
                    candidate_pids.remove(&eff);
                }
            }
        }
    }

    // Always try polite close first (and propagate UIPI / NotFound errors immediately).
    close_all_windows(entry)?;

    if candidate_pids.is_empty() {
        return Ok(());
    }

    // Give polite window closes up to 600ms to exit naturally via kernel process synchronization
    // (`PROCESS_SYNCHRONIZE` + `WaitForMultipleObjects`), returning in < 1ms once exited.
    if wait_for_pids_exit_kernel(&mut candidate_pids, Duration::from_millis(600)) {
        return Ok(());
    }

    for pid in candidate_pids {
        if !is_pid_alive(pid) {
            continue;
        }
        let (has_visible, hidden_hwnds) = pid_visible_and_hidden_top_level_windows(pid);
        if has_visible {
            // Respect visible windows or unsaved-changes confirmation dialogs.
            continue;
        }
        for h in hidden_hwnds {
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                unsafe {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if wait_for_single_pid_exit_kernel(pid, Duration::from_millis(250)) {
            continue;
        }
        if is_pid_alive(pid) && !pid_visible_and_hidden_top_level_windows(pid).0 {
            let _ = crate::controls::terminate_pid_safely(pid);
        }
    }

    Ok(())
}

/// Exits or force-terminates background resident processes in `pids` (for tray-resident Dock apps
/// with zero open windows), strictly skipping self, `explorer.exe`, protected system processes,
/// and `ApplicationFrameHost.exe`.
pub fn quit_pids_safely(pids: &[u32], force: bool) -> Result<()> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut safe_pids = Vec::new();
    for &pid in pids {
        if pid == 0 || pid == self_pid || safe_pids.contains(&pid) {
            continue;
        }
        let (exe_path, _) = query_process_exe_and_aumid(pid);
        if crate::controls::is_protected_system_process(exe_path.as_deref())
            || is_uwp_frame_host_process(exe_path.as_deref())
        {
            continue;
        }
        safe_pids.push(pid);
    }

    if safe_pids.is_empty() {
        return Err(ShellWin32Error::NotFound(
            "no eligible non-protected process found to quit".into(),
        ));
    }

    if !force {
        for &pid in &safe_pids {
            let (_has_visible, hidden_hwnds) = pid_visible_and_hidden_top_level_windows(pid);
            for h in hidden_hwnds {
                if unsafe { IsWindow(Some(h)) }.as_bool() {
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
        let mut wait_set: HashSet<u32> = safe_pids.iter().copied().collect();
        if wait_for_pids_exit_kernel(&mut wait_set, Duration::from_millis(360)) {
            return Ok(());
        }
        safe_pids.retain(|pid| wait_set.contains(pid));
    }

    let mut terminated_any = false;
    let mut last_err = None;
    for pid in safe_pids {
        if !is_pid_alive(pid) {
            terminated_any = true;
            continue;
        }
        match crate::controls::terminate_pid_safely(pid) {
            Ok(()) => terminated_any = true,
            Err(err) => last_err = Some(err),
        }
    }

    if terminated_any {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::InvalidState("failed to terminate background process".into())
        }))
    }
}

/// Force-terminates all non-protected effective processes associated with `entry`'s live or
/// app-hidden windows (resolving hosted UWP processes instead of `ApplicationFrameHost.exe`).
///
/// Strictly refuses to terminate `explorer.exe`, critical system processes, or our own PID.
pub fn force_quit_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let mut pids = HashSet::new();
    for &raw in &live_hwnds {
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            continue;
        }
        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let effective_pid = resolve_effective_pid(hwnd, &read_window_class(hwnd), host_pid);
        if effective_pid == 0 {
            continue;
        }
        let (exe_path, _) = query_process_exe_and_aumid(effective_pid);
        if is_uwp_frame_host_process(exe_path.as_deref()) {
            continue;
        }
        pids.insert(effective_pid);
    }

    if pids.is_empty() {
        return Err(ShellWin32Error::NotFound(format!(
            "no live process found for '{}'",
            entry.title
        )));
    }

    let mut last_err = None;
    let mut terminated_any = false;
    for pid in pids {
        match crate::controls::terminate_pid_safely(pid) {
            Ok(()) => terminated_any = true,
            Err(err) => last_err = Some(err),
        }
    }
    if terminated_any {
        crate::dock_click::clear_app_hidden_hwnds(&live_hwnds);
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::InvalidState(format!("could not force-quit '{}'", entry.title))
        }))
    }
}

/// Minimizes every live, non-minimized window of `entry` via `WM_SYSCOMMAND(SC_MINIMIZE)`
/// (permitted across UIPI integrity levels for elevated apps).
pub fn minimize_all_windows(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds = collect_live_entry_hwnds(entry);
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let primary_hwnd = if live_hwnds.contains(&fg_raw) {
        fg_raw
    } else {
        live_hwnds.first().copied().unwrap_or(0)
    };
    let ordered = crate::dock_click::order_minimize_hwnds_secondary_first(primary_hwnd, &live_hwnds);
    let mut minimized_any = false;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            minimized_any = true;
        }
    }
    if minimized_any {
        Ok(())
    } else {
        Err(ShellWin32Error::NotFound(format!(
            "no live windows to minimize for '{}'",
            entry.title
        )))
    }
}

fn collect_same_app_live_hwnds(target_hwnd: isize) -> Result<(u32, Vec<isize>)> {
    if target_hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let target = HWND(target_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {target_hwnd:#x} is not a valid window"
        )));
    }
    let _com = crate::ComGuard::init_sta_or_retain();
    let mut host_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(target, Some(&mut host_pid));
    }
    let class_name = read_window_class(target);
    let effective_pid = resolve_effective_pid(target, &class_name, host_pid);
    let (_, proc_aumid) = query_process_exe_and_aumid(effective_pid);
    let win_aumid = query_window_aumid(target);
    let target_aumid = win_aumid
        .or(proc_aumid)
        .map(|s| normalize_app_id(&s))
        .unwrap_or_default();

    let running = enumerate_taskbar_windows();
    let mut hwnds = Vec::new();
    for w in running {
        let mut w_host_pid: u32 = 0;
        let wh = HWND(w.hwnd as *mut c_void);
        unsafe {
            let _ = GetWindowThreadProcessId(wh, Some(&mut w_host_pid));
        }
        let w_cls = read_window_class(wh);
        let w_eff_pid = resolve_effective_pid(wh, &w_cls, w_host_pid);
        let same_pid = effective_pid != 0 && w_eff_pid == effective_pid;
        let same_aumid = !target_aumid.is_empty() && w.app_id == target_aumid;
        if (same_pid || same_aumid) && !hwnds.contains(&w.hwnd) {
            hwnds.push(w.hwnd);
        }
    }
    if !hwnds.contains(&target_hwnd) {
        hwnds.push(target_hwnd);
    }
    Ok((effective_pid, hwnds))
}

/// Closes all top-level taskbar-eligible windows belonging to the same app as `hwnd`
/// (for `Option/Alt + Close All Windows` in the MenuBar `Window` menu).
pub fn close_all_windows_for_app_hwnd(hwnd: isize) -> Result<usize> {
    let (_, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let mut count = 0usize;
    let mut last_err = None;
    for raw in hwnds {
        match post_polite_close_to_hwnd(raw) {
            Ok(_) => count += 1,
            Err(err) => last_err = Some(err),
        }
    }
    if count > 0 {
        Ok(count)
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no closable windows for HWND {hwnd:#x}"))
        }))
    }
}

/// Minimizes all top-level taskbar-eligible windows belonging to the same app as `hwnd`
/// (for `Option/Alt + Minimize All Windows` in the MenuBar `Window` menu).
pub fn minimize_all_windows_for_app_hwnd(hwnd: isize) -> Result<usize> {
    let (_, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    let primary_hwnd = if hwnds.contains(&fg_raw) { fg_raw } else { hwnd };
    let ordered = crate::dock_click::order_minimize_hwnds_secondary_first(primary_hwnd, &hwnds);
    let mut count = 0usize;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            count += 1;
        }
    }
    Ok(count)
}

/// Force-terminates all non-protected processes associated with the app owning `hwnd`
/// (strictly refusing `explorer.exe`, critical Windows processes, `ApplicationFrameHost.exe`,
/// and our own PID).
pub fn force_quit_app_by_hwnd(hwnd: isize) -> Result<usize> {
    let (eff_pid, hwnds) = collect_same_app_live_hwnds(hwnd)?;
    let mut pids = HashSet::new();
    let mut push_effective_pid = |pid: u32| {
        if pid == 0 {
            return;
        }
        let (exe_path, _) = query_process_exe_and_aumid(pid);
        if !is_uwp_frame_host_process(exe_path.as_deref()) {
            pids.insert(pid);
        }
    };
    push_effective_pid(eff_pid);
    for raw in &hwnds {
        let h = HWND(*raw as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            let mut host_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut host_pid));
            }
            let pid = resolve_effective_pid(h, &read_window_class(h), host_pid);
            push_effective_pid(pid);
        }
    }
    let mut terminated = 0usize;
    let mut last_err = None;
    for pid in pids {
        match crate::controls::terminate_pid_safely(pid) {
            Ok(()) => terminated += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if terminated > 0 {
        crate::dock_click::clear_app_hidden_hwnds(&hwnds);
        Ok(terminated)
    } else {
        Err(last_err.unwrap_or_else(|| {
            ShellWin32Error::NotFound(format!("no terminable process for HWND {hwnd:#x}"))
        }))
    }
}
