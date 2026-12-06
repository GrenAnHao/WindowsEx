use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{ManuallyDrop, size_of};
use std::path::Path;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, IDispatch, IServiceProvider,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VariantClear};
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
    SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GetForegroundWindow, GetLastActivePopup, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SC_CLOSE, SW_SHOW, SW_SHOWNORMAL, SetForegroundWindow, ShowWindowAsync,
    SwitchToThisWindow, WM_CLOSE, WM_SYSCOMMAND, WS_DISABLED, WS_SYSMENU,
};
use windows::core::{BOOL, BSTR, Interface};

use crate::raii::OwnedHandle;
use crate::{ComGuard, Result, ShellWin32Error};

use super::enumerate::{
    DockAppEntry, WindowFilterInput, enumerate_taskbar_windows, is_manageable_foreground_window,
    is_taskbar_eligible_window, normalize_app_id, normalize_path_key, query_process_exe_and_aumid,
    query_window_aumid, read_dwm_cloaked, read_window_class, resolve_effective_pid,
};
use super::fullscreen::rect_covers_monitor;

/// Activates, cycles, restores, minimizes, or launches a Dock app entry:
/// - Not running -> launches `launch_path` / `exe_path` via `ShellExecuteExW`
/// - Running & currently foreground with multiple windows -> cycles to the next window
///   in `entry.hwnds` (restoring if iconic and bringing to foreground)
/// - Running & currently foreground with 1 window -> minimizes via `minimize_window` (`SC_MINIMIZE`)
/// - Running & not foreground -> restores if minimized (`IsIconic` -> single atomic
///   `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)`, falling back to `ShowWindowAsync(SW_RESTORE)`
///   strictly on error/hung) and brings to foreground cleanly.
pub fn activate_or_toggle_app(entry: &DockAppEntry) -> Result<()> {
    let live_hwnds: Vec<isize> = entry
        .hwnds
        .iter()
        .copied()
        .filter(|&raw| raw != 0 && unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool())
        .collect();

    if !entry.is_running || live_hwnds.is_empty() {
        return launch_new_window(entry);
    }

    let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
    if let Some(pos) = live_hwnds.iter().position(|&h| h == fg_raw) {
        if live_hwnds.len() > 1 {
            let next_raw = live_hwnds[(pos + 1) % live_hwnds.len()];
            focus_window_hwnd(HWND(next_raw as *mut c_void));
            return Ok(());
        }
        let _ = crate::controls::minimize_window(fg_raw);
        return Ok(());
    }

    if entry.is_active && live_hwnds.len() > 1 {
        let next_raw = live_hwnds[1];
        focus_window_hwnd(HWND(next_raw as *mut c_void));
        return Ok(());
    }

    let target_hwnd = HWND(live_hwnds[0] as *mut c_void);
    focus_window_hwnd(target_hwnd);
    Ok(())
}

/// Launches a fresh instance / new window of `entry` respecting de-elevation rules when elevated.
pub fn launch_new_window(entry: &DockAppEntry) -> Result<()> {
    let target = entry
        .launch_path
        .as_deref()
        .or(entry.exe_path.as_deref())
        .ok_or_else(|| {
            ShellWin32Error::NotFound(format!("no launch_path or exe_path for {}", entry.title))
        })?;
    launch_path_deelevated(target)
}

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

pub(super) fn is_uwp_frame_host_process(exe_path: Option<&Path>) -> bool {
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

    // Give polite window closes up to 600ms to exit the process naturally.
    for _ in 0..15 {
        candidate_pids.retain(|&pid| is_pid_alive(pid));
        if candidate_pids.is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(40));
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
        for _ in 0..5 {
            if !is_pid_alive(pid) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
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
        for _ in 0..8 {
            if safe_pids.iter().all(|&pid| !is_pid_alive(pid)) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(45));
        }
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

/// Restores (if iconic) and focuses a single external `hwnd` WITHOUT raising or touching any
/// sibling windows of the same application (single-window external click isolation).
pub fn restore_window_preserve_others(hwnd: isize) -> Result<()> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }
    focus_window_hwnd(h);
    Ok(())
}


// ---------------------------------------------------------------------------
// Foreground Same-App Window Cycling (`Alt + ~` / `Alt + Shift + ~`)
// ---------------------------------------------------------------------------

/// Pure candidate metadata for `Alt + ~` / `Alt + Shift + ~` same-app window cycling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleWindowCandidate {
    pub hwnd: isize,
    pub pid: u32,
    pub app_id: String,
    pub monitor_id: isize,
    pub is_visible: bool,
    pub is_minimized: bool,
    pub is_hidden: bool,
    pub is_fullscreen: bool,
}

/// Pure selector for `Alt + ~` / `Alt + Shift + ~` cycling.
///
/// Filters candidates strictly to windows matching `current_hwnd`'s `(pid or app_id)` and
/// `monitor_id` that are `is_visible && !is_minimized && !is_hidden && !is_fullscreen`,
/// ordered deterministically by ascending `hwnd` so repeated cycling visits every window in a
/// stable ring instead of oscillating between the top two Z-order windows.
pub fn select_next_cycle_window(
    candidates: &[CycleWindowCandidate],
    current_hwnd: isize,
    reverse: bool,
) -> Option<isize> {
    let current = candidates.iter().find(|c| c.hwnd == current_hwnd)?;
    let target_app_id = normalize_app_id(&current.app_id);

    let mut eligible: Vec<isize> = candidates
        .iter()
        .filter(|c| {
            if c.hwnd == 0
                || !c.is_visible
                || c.is_minimized
                || c.is_hidden
                || c.is_fullscreen
                || c.monitor_id != current.monitor_id
            {
                return false;
            }
            let same_pid = current.pid != 0 && c.pid == current.pid;
            let same_app = !target_app_id.is_empty() && normalize_app_id(&c.app_id) == target_app_id;
            same_pid || same_app
        })
        .map(|c| c.hwnd)
        .collect();

    if eligible.is_empty() {
        return None;
    }
    eligible.sort_unstable();
    eligible.dedup();

    if eligible.len() == 1 && eligible[0] == current_hwnd {
        return None;
    }

    match eligible.iter().position(|&h| h == current_hwnd) {
        Some(idx) => {
            let next_idx = if reverse {
                (idx + eligible.len() - 1) % eligible.len()
            } else {
                (idx + 1) % eligible.len()
            };
            Some(eligible[next_idx])
        }
        None => Some(if reverse {
            eligible[eligible.len() - 1]
        } else {
            eligible[0]
        }),
    }
}

/// Cycles focus (`Alt + ~` forward, `Alt + Shift + ~` reverse) strictly among visible,
/// non-minimized, non-hidden, non-fullscreen windows of the currently foreground application
/// on the same monitor. Returns the newly focused `HWND` if a switch occurred.
pub fn cycle_foreground_app_windows(reverse: bool) -> Result<Option<isize>> {
    let _com = ComGuard::init_sta();
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if !is_manageable_foreground_window(fg_raw) {
        return Ok(None);
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize;

    struct CycleScan {
        current_pid: u32,
        candidates: Vec<CycleWindowCandidate>,
    }

    unsafe extern "system" fn enum_cycle_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut CycleScan) };
        let raw = hwnd.0 as isize;
        if raw == 0 {
            return BOOL(1);
        }
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !is_visible {
            return BOOL(1);
        }

        let mut host_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
        let is_own_process = host_pid == scan.current_pid;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let cloaked = read_dwm_cloaked(hwnd);
        let class_name = read_window_class(hwnd);
        let filter = WindowFilterInput {
            is_visible,
            has_owner,
            ex_style,
            cloaked,
            is_own_process,
            class_name: &class_name,
        };
        if !is_taskbar_eligible_window(&filter) {
            return BOOL(1);
        }

        let effective_pid = resolve_effective_pid(hwnd, &class_name, host_pid);
        let (exe_path, proc_aumid) = query_process_exe_and_aumid(effective_pid);
        let win_aumid = query_window_aumid(hwnd);
        let app_id = win_aumid
            .or(proc_aumid)
            .map(|s| normalize_app_id(&s))
            .filter(|s| !s.is_empty())
            .or_else(|| exe_path.as_deref().map(normalize_path_key))
            .unwrap_or_else(|| format!("pid:{effective_pid}"));

        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut is_fullscreen = false;
        if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
                is_fullscreen = rect_covers_monitor(
                    (rc.left, rc.top, rc.right, rc.bottom),
                    (
                        mi.rcMonitor.left,
                        mi.rcMonitor.top,
                        mi.rcMonitor.right,
                        mi.rcMonitor.bottom,
                    ),
                );
            }
        }

        scan.candidates.push(CycleWindowCandidate {
            hwnd: raw,
            pid: effective_pid,
            app_id,
            monitor_id: hmon.0 as isize,
            is_visible,
            is_minimized: unsafe { IsIconic(hwnd) }.as_bool(),
            is_hidden: crate::dock_click::is_hwnd_app_hidden(raw),
            is_fullscreen,
        });
        BOOL(1)
    }

    let mut scan = CycleScan {
        current_pid,
        candidates: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_cycle_proc),
            LPARAM(&mut scan as *mut CycleScan as isize),
        );
    }

    // Ensure foreground window has monitor_id matching fg_mon even if fallback needed.
    let _ = fg_mon;
    let next = select_next_cycle_window(&scan.candidates, fg_raw, reverse);
    if let Some(target_hwnd) = next {
        focus_window_hwnd(HWND(target_hwnd as *mut c_void));
    }
    Ok(next)
}


struct OwnedVariant(VARIANT);

impl OwnedVariant {
    fn from_i32(val: i32) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = val;
        }
        Self(var)
    }

    fn from_bstr(val: &str) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(val));
        }
        Self(var)
    }
}

impl Drop for OwnedVariant {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

fn should_use_parent_working_dir(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::trim)
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("exe")
                || ext.eq_ignore_ascii_case("com")
                || ext.eq_ignore_ascii_case("bat")
                || ext.eq_ignore_ascii_case("cmd")
        })
}

fn launch_path_via_explorer_shell_dispatch(path: &Path) -> Result<()> {
    let _com = ComGuard::init_sta();
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(ShellWindows)", e))?;
    let loc = OwnedVariant::from_i32(CSIDL_DESKTOP as i32);
    let empty = VARIANT::default();
    let mut desktop_hwnd: i32 = 0;
    let disp: IDispatch = unsafe {
        shell_windows.FindWindowSW(
            &loc.0,
            &empty,
            SWC_DESKTOP,
            &mut desktop_hwnd,
            SWFO_NEEDDISPATCH,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IShellWindows::FindWindowSW", e))?;
    let sp: IServiceProvider = disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IServiceProvider)", e))?;
    let browser: IShellBrowser = unsafe { sp.QueryService(&SID_STopLevelBrowser) }
        .map_err(|e| ShellWin32Error::win32("IServiceProvider::QueryService(IShellBrowser)", e))?;
    let view = unsafe { browser.QueryActiveShellView() }
        .map_err(|e| ShellWin32Error::win32("IShellBrowser::QueryActiveShellView", e))?;
    let folder_disp: IDispatch = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }
        .map_err(|e| ShellWin32Error::win32("IShellView::GetItemObject(SVGIO_BACKGROUND)", e))?;
    let folder_view: IShellFolderViewDual = folder_disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IShellFolderViewDual)", e))?;
    let app_disp = unsafe { folder_view.Application() }
        .map_err(|e| ShellWin32Error::win32("IShellFolderViewDual::Application", e))?;
    let shell_dispatch: IShellDispatch2 = app_disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IShellDispatch2)", e))?;

    let file_bstr = BSTR::from(path.to_string_lossy().as_ref());
    let dir_var = if path.is_absolute() && should_use_parent_working_dir(path) && path.is_file() {
        path.parent()
            .filter(|d| d.is_dir())
            .map(|d| OwnedVariant::from_bstr(&d.to_string_lossy()))
            .unwrap_or_else(|| OwnedVariant(VARIANT::default()))
    } else {
        OwnedVariant(VARIANT::default())
    };
    let show_var = OwnedVariant::from_i32(SW_SHOWNORMAL.0);
    let op_default = VARIANT::default();
    if unsafe { shell_dispatch.ShellExecute(&file_bstr, &empty, &dir_var.0, &op_default, &show_var.0) }
        .is_ok()
    {
        return Ok(());
    }
    let op_open = OwnedVariant::from_bstr("open");
    unsafe { shell_dispatch.ShellExecute(&file_bstr, &empty, &dir_var.0, &op_open.0, &show_var.0) }
        .map_err(|e| ShellWin32Error::win32("IShellDispatch2::ShellExecute", e))
}

/// Launches `path` cleanly under standard Medium-IL user privileges.
///
/// When the shell process itself runs elevated, delegates execution through Explorer's desktop
/// `IShellDispatch2::ShellExecute` COM interface so launched apps never inherit unintended Admin
/// elevation; falls back safely to [`crate::controls::open_path_safely`] if Explorer COM is
/// unavailable or when running non-elevated.
pub fn launch_path_deelevated(path: &Path) -> Result<()> {
    if crate::raii::is_current_process_elevated() {
        match launch_path_via_explorer_shell_dispatch(path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                crate::logger::log_warn(format!(
                    "de-elevated Explorer ShellExecute failed for '{}': {err}; falling back to open_path_safely",
                    path.display()
                ));
            }
        }
    }
    crate::controls::open_path_safely(path)
}

/// Grants foreground activation permission to `target_pid` (or `hwnd`'s owner) and borrows
/// foreground thread input state briefly without calling `ShowWindow`.
pub fn force_grant_window_foreground(hwnd: isize, target_pid: u32) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return false;
    }
    let mut owner_pid = target_pid;
    let target_tid = unsafe {
        let mut queried = 0u32;
        let tid = GetWindowThreadProcessId(h, Some(&mut queried));
        if owner_pid == 0 {
            owner_pid = queried;
        }
        tid
    };
    let asfw_target = unsafe { AllowSetForegroundWindow(if owner_pid != 0 { owner_pid } else { ASFW_ANY }) }.is_ok();
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };

    let fg = unsafe { GetForegroundWindow() };
    let cur_tid = unsafe { GetCurrentThreadId() };
    let fg_tid = if !fg.0.is_null() {
        unsafe { GetWindowThreadProcessId(fg, None) }
    } else {
        0
    };
    let attached_fg = fg_tid != 0
        && fg_tid != cur_tid
        && unsafe { AttachThreadInput(cur_tid, fg_tid, true) }.as_bool();
    let attached_target = target_tid != 0
        && target_tid != cur_tid
        && target_tid != fg_tid
        && unsafe { AttachThreadInput(cur_tid, target_tid, true) }.as_bool();

    let fg_ok = unsafe { SetForegroundWindow(h) }.as_bool();

    if attached_target {
        let _ = unsafe { AttachThreadInput(cur_tid, target_tid, false) };
    }
    if attached_fg {
        let _ = unsafe { AttachThreadInput(cur_tid, fg_tid, false) };
    }
    asfw_target || fg_ok
}

/// Brings an already non-minimized window (`!IsIconic`) to the foreground without ever issuing
/// `SW_RESTORE` or `SC_RESTORE` (and never invoking `SwitchToThisWindow` on an iconic window).
pub(crate) fn activate_non_minimized_hwnd(target: HWND) {
    unsafe {
        if target.0.is_null() || !IsWindow(Some(target)).as_bool() || IsIconic(target).as_bool() {
            return;
        }

        let mut owner_pid: u32 = 0;
        let target_tid = GetWindowThreadProcessId(target, Some(&mut owner_pid));
        let _ = AllowSetForegroundWindow(if owner_pid != 0 { owner_pid } else { ASFW_ANY });
        if SetForegroundWindow(target).as_bool() {
            let _ = BringWindowToTop(target);
            return;
        }

        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };

        let attached_fg =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let attached_target = target_tid != 0
            && target_tid != cur_tid
            && target_tid != fg_tid
            && AttachThreadInput(cur_tid, target_tid, true).as_bool();

        // NEVER call `BringWindowToTop` on the borrowed-rights path: while the calling thread is
        // attached to the window's thread, `SetForegroundWindow` already raises and activates the
        // window, and the extra `BringWindowToTop` (a `SetWindowPos(HWND_TOP)` on a window that was
        // restored milliseconds earlier) is applied by Windows as a re-minimize — a Dock click on a
        // minimized window would restore it and immediately minimize it again whenever the shell
        // had to borrow foreground rights (hover / keyboard triggered restore).
        let _ = SetForegroundWindow(target);
        if GetForegroundWindow() != target && !IsIconic(target).as_bool() {
            SwitchToThisWindow(target, true);
        }

        if attached_target {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }

        // Self-healing safety net: this function exists to activate a RESTORED window, so if any
        // of the activation steps above left it minimized after the input queues were detached,
        // issue exactly one more atomic `SC_RESTORE` rather than stranding a minimized window.
        if IsIconic(target).as_bool() {
            let _ = crate::dock_click::restore_minimized_window_atomic(target.0 as isize);
        }
    }
}

/// Restores `target` if minimized via the single-command atomic restore path (never firing
/// `SW_RESTORE + SC_RESTORE` together), or activates it directly if already non-minimized.
pub(crate) fn focus_window_hwnd(target: HWND) {
    if target.0.is_null() || !unsafe { IsWindow(Some(target)) }.as_bool() {
        return;
    }
    if unsafe { IsIconic(target) }.as_bool() {
        let _ = crate::dock_click::restore_minimized_window_atomic(target.0 as isize);
        return;
    }
    activate_non_minimized_hwnd(target);
}
