use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOP, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, SW_HIDE, SW_SHOW,
    SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, ShowWindowAsync,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::controls::reveal_in_explorer as win32_reveal_in_explorer;
use crate::window_tracker::{activate_non_minimized_hwnd, focus_window_hwnd};
use crate::{ComGuard, Result, ShellWin32Error};

use super::decision::{DockWindowInfo, order_minimize_hwnds_secondary_first};
use super::hidden_registry::{clear_app_hidden_hwnds, hidden_app_hwnds, record_app_hidden_hwnds};
use super::restore_ops::{
    AtomicRestoreOps, AtomicRestoreOutcome, Win32AtomicRestoreOps, WindowActionOps,
    restore_minimized_window_atomic,
};

/// Minimizes a foreground app's visible windows in secondary-first, primary-last order via
/// [`crate::controls::minimize_window`] (`PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE)`), returning
/// how many windows accepted a minimize command.
pub fn minimize_foreground_app_windows(primary_hwnd: isize, all_hwnds: &[isize]) -> Result<usize> {
    let ordered = order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds);
    let mut minimized = 0usize;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            minimized += 1;
        }
    }
    Ok(minimized)
}

/// Live Win32 implementation of [`WindowActionOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowActionOps;

impl WindowActionOps for Win32WindowActionOps {
    fn launch_app(&mut self, path: &Path) -> Result<()> {
        crate::window_tracker::launch_path_deelevated(path)
            .or_else(|_| launch_path_shell_execute(path, None))
    }

    fn reveal_in_explorer(&mut self, path: &Path) -> Result<()> {
        win32_reveal_in_explorer(path)
    }

    fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        let mut pending_visible = Vec::with_capacity(hwnds.len());
        for &raw in hwnds {
            if raw == 0 {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                if unsafe { IsIconic(hwnd) }.as_bool() {
                    let _ = restore_minimized_window_atomic(raw);
                } else {
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_SHOW);
                    }
                    if !unsafe { IsHungAppWindow(hwnd) }.as_bool() {
                        pending_visible.push(hwnd);
                    }
                }
            }
        }
        for _ in 0..4 {
            pending_visible.retain(|&h| {
                unsafe { IsWindow(Some(h)) }.as_bool()
                    && !unsafe { IsHungAppWindow(h) }.as_bool()
                    && !unsafe { IsWindowVisible(h) }.as_bool()
            });
            if pending_visible.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        clear_app_hidden_hwnds(hwnds);
        Ok(())
    }

    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()> {
        let mut live_hwnds = Vec::with_capacity(hwnds.len());
        for &raw in hwnds {
            if raw == 0 || live_hwnds.contains(&raw) {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                live_hwnds.push(raw);
            }
        }
        if live_hwnds.is_empty() {
            return Err(ShellWin32Error::NotFound(format!(
                "no live windows to hide for '{app_id}'"
            )));
        }

        // Register BEFORE hiding so all 4 fail-safe restoration paths cover these HWNDs atomically.
        record_app_hidden_hwnds(app_id, &live_hwnds);

        let mut already_hidden = Vec::new();
        let mut attempted = Vec::new();
        let mut last_err: Option<ShellWin32Error> = None;

        for &raw in &live_hwnds {
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                already_hidden.push(raw);
                continue;
            }
            let async_ok = unsafe { ShowWindowAsync(hwnd, SW_HIDE) }.as_bool();
            if !async_ok
                && let Err(err) = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_HIDEWINDOW
                            | SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOZORDER
                            | SWP_NOACTIVATE
                            | SWP_ASYNCWINDOWPOS,
                    )
                }
            {
                last_err = Some(ShellWin32Error::win32("SetWindowPos(SWP_HIDEWINDOW)", err));
            }
            attempted.push(raw);
        }

        // Wait briefly (<= 90ms) for target UI threads to process SW_HIDE.
        if !attempted.is_empty() {
            for _ in 0..6 {
                let any_still_visible = attempted.iter().any(|&raw| {
                    let h = HWND(raw as *mut c_void);
                    unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
                });
                if !any_still_visible {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
        }

        let mut hidden_or_minimized = already_hidden.len();
        let mut minimize_fallback = Vec::new();

        for &raw in &attempted {
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                clear_app_hidden_hwnds(&[raw]);
                hidden_or_minimized += 1;
            } else if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                hidden_or_minimized += 1;
            } else {
                // Window refused SW_HIDE (e.g. UWP ApplicationFrameWindow, custom chrome, or UIPI).
                // Never leave a still-visible window registered as hidden; fall back to minimizing
                // via `WM_SYSCOMMAND(SC_MINIMIZE)` (permitted across integrity levels).
                clear_app_hidden_hwnds(&[raw]);
                if let Err(err) = crate::controls::minimize_window(raw) {
                    last_err = Some(err);
                }
                minimize_fallback.push(raw);
            }
        }

        if !minimize_fallback.is_empty() {
            for _ in 0..6 {
                let all_settled = minimize_fallback.iter().all(|&raw| {
                    let h = HWND(raw as *mut c_void);
                    !unsafe { IsWindow(Some(h)) }.as_bool()
                        || !unsafe { IsWindowVisible(h) }.as_bool()
                        || unsafe { IsIconic(h) }.as_bool()
                });
                if all_settled {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            for &raw in &minimize_fallback {
                let h = HWND(raw as *mut c_void);
                if !unsafe { IsWindow(Some(h)) }.as_bool()
                    || !unsafe { IsWindowVisible(h) }.as_bool()
                    || unsafe { IsIconic(h) }.as_bool()
                {
                    hidden_or_minimized += 1;
                }
            }
        }

        if hidden_or_minimized > 0 {
            Ok(())
        } else {
            Err(last_err.unwrap_or_else(|| {
                ShellWin32Error::InvalidState(format!(
                    "windows refused SW_HIDE/SW_MINIMIZE for '{app_id}' (possibly elevated UIPI process)"
                ))
            }))
        }
    }

    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        for &raw in hwnds {
            if raw == 0 {
                continue;
            }
            let _ = crate::controls::minimize_window(raw);
        }
        Ok(())
    }

    fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()> {
        for &raw in hwnds_back_to_front {
            if raw == 0 {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                continue;
            }
            // Never restore or touch minimized (IsIconic) windows when raising unminimized siblings.
            if unsafe { IsIconic(hwnd) }.as_bool() {
                continue;
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        Ok(())
    }

    fn focus_window(&mut self, hwnd: isize) -> Result<()> {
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

    fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()> {
        restore_minimized_window_atomic(hwnd).map(|_| ())
    }

    fn is_window_iconic(&self, hwnd: isize) -> bool {
        Win32AtomicRestoreOps.is_iconic(hwnd)
    }

    fn window_owner_pid(&self, hwnd: isize) -> u32 {
        Win32AtomicRestoreOps.window_owner_pid(hwnd)
    }

    fn is_hung_app_window(&self, hwnd: isize) -> bool {
        Win32AtomicRestoreOps.is_hung_app_window(hwnd)
    }

    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
        Win32AtomicRestoreOps.allow_set_foreground_window(owner_pid)
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
        Win32AtomicRestoreOps.post_syscommand_restore(hwnd)
    }

    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
        Win32AtomicRestoreOps.show_window_async_restore(hwnd)
    }

    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> Result<()> {
        if !unhide_hwnds.is_empty() {
            self.unhide_windows(unhide_hwnds)?;
        }
        if !z_order_back_to_front.is_empty() {
            self.bring_to_front_preserving_z_order(z_order_back_to_front)?;
        }
        if let Some(focus) = focus_hwnd {
            self.focus_window(focus)?;
        }
        Ok(())
    }
}

/// Queries live top-level windows belonging to an app in front-to-back Z-order as
/// [`DockWindowInfo`] entries, annotating any app-hidden windows stored in the hidden tracker.
pub fn collect_dock_windows_for_app(
    app_id: &str,
    live_hwnds_front_to_back: &[isize],
    active_seq_map: &HashMap<isize, u64>,
    minimized_seq_map: &HashMap<isize, u64>,
) -> Vec<DockWindowInfo> {
    let hidden_set = hidden_app_hwnds(app_id);
    let mut out = Vec::with_capacity(live_hwnds_front_to_back.len() + hidden_set.len());
    for &raw in live_hwnds_front_to_back {
        if raw == 0 {
            continue;
        }
        let h = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            continue;
        }
        let is_minimized = unsafe { IsIconic(h) }.as_bool();
        let is_hidden = hidden_set.contains(&raw);
        out.push(DockWindowInfo {
            hwnd: raw,
            is_minimized,
            is_hidden,
            last_active_seq: active_seq_map.get(&raw).copied().unwrap_or(0),
            last_minimized_seq: minimized_seq_map.get(&raw).copied().unwrap_or(0),
        });
    }
    for raw in hidden_set {
        if raw != 0 && !out.iter().any(|w| w.hwnd == raw) {
            let h = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                out.push(DockWindowInfo {
                    hwnd: raw,
                    is_minimized: unsafe { IsIconic(h) }.as_bool(),
                    is_hidden: true,
                    last_active_seq: active_seq_map.get(&raw).copied().unwrap_or(0),
                    last_minimized_seq: minimized_seq_map.get(&raw).copied().unwrap_or(0),
                });
            }
        }
    }
    out
}

/// Formats dropped file paths into safely quoted Windows `CommandLineToArgvW` arguments.
pub fn format_launch_file_arguments(files: &[PathBuf]) -> String {
    let mut parts = Vec::with_capacity(files.len());
    for f in files {
        let s = f.to_string_lossy();
        let mut out = String::with_capacity(s.len() + 4);
        out.push('"');
        let mut backslashes = 0usize;
        for ch in s.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        parts.push(out);
    }
    parts.join(" ")
}

fn should_override_working_dir(path: &Path) -> bool {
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

fn launch_path_shell_execute(path: &Path, params: Option<&str>) -> Result<()> {
    let _com = ComGuard::init_sta();
    let wide_file = HSTRING::from(path.as_os_str());
    let wide_params = params.map(HSTRING::from);
    let wide_dir = (path.is_absolute() && should_override_working_dir(path) && path.is_file())
        .then(|| path.parent())
        .flatten()
        .filter(|dir| dir.is_dir())
        .map(|dir| HSTRING::from(dir.as_os_str()));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR::null(),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: wide_params
            .as_ref()
            .map(|p| PCWSTR(p.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        lpDirectory: wide_dir
            .as_ref()
            .map(|d| PCWSTR(d.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut sei) }.is_ok() {
        return Ok(());
    }

    sei.lpVerb = w!("open");
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW", e))
}

/// Non-blocking activation helper for a window that has already left `IsIconic`: returns
/// `true` if `hwnd` is live and non-minimized (after activating it), or `false` if it is still
/// minimized or invalid (never calls `thread::sleep`).
pub fn try_activate_restored_hwnd(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() || unsafe { IsIconic(h) }.as_bool() {
        return false;
    }
    activate_non_minimized_hwnd(h);
    true
}

/// Launches `path` via `ShellExecuteExW` as a UIPI / dead-HWND reopen fallback. Callers on
/// time-critical render loops must invoke this from an STA background worker thread.
pub fn launch_reopen_fallback(path: &Path) -> Result<()> {
    launch_path_shell_execute(path, None)
}

/// Restores `hwnd` if minimized and focuses it; if `hwnd` remains `IsIconic` due to Windows UIPI
/// (e.g., an elevated `High`-integrity app such as `Argus-admin` clicked from a `Medium`-integrity
/// shell), falls back to launching `fallback_launch_path` so the elevated single-instance process
/// activates its own window. Returns `Ok(true)` when the launch fallback was invoked.
pub fn restore_or_reopen_hwnd(
    hwnd: isize,
    fallback_launch_path: Option<&Path>,
) -> Result<bool> {
    if hwnd == 0 {
        if let Some(target) = fallback_launch_path {
            launch_reopen_fallback(target)?;
            return Ok(true);
        }
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        if let Some(target) = fallback_launch_path {
            launch_reopen_fallback(target)?;
            return Ok(true);
        }
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }

    let outcome = restore_minimized_window_atomic(hwnd)?;

    if outcome != AtomicRestoreOutcome::AlreadyRestoredFocused {
        if try_activate_restored_hwnd(hwnd) {
            return Ok(false);
        }
        // Elevated apps (e.g. `argus-admin.exe`) process `WM_SYSCOMMAND(SC_RESTORE)` asynchronously.
        // Wait up to 240ms (early-exiting immediately once `!IsIconic`) before assuming UIPI blocked
        // restore and falling back to relaunching the target executable. Never re-send `SW_RESTORE`
        // or `SC_RESTORE` once the single atomic restore command has been posted.
        for _ in 0..16 {
            thread::sleep(Duration::from_millis(15));
            if try_activate_restored_hwnd(hwnd) {
                return Ok(false);
            }
        }
        if unsafe { IsIconic(h) }.as_bool()
            && let Some(target) = fallback_launch_path
        {
            launch_reopen_fallback(target)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Opens dropped `files` with `exe_or_shortcut` cleanly via `ShellExecuteExW` (never `SendMessageW`).
///
/// If `files` is empty, launches `exe_or_shortcut` directly.
pub fn open_files_with_app(exe_or_shortcut: &Path, files: &[PathBuf]) -> Result<()> {
    if exe_or_shortcut.as_os_str().is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "exe_or_shortcut path cannot be empty".into(),
        ));
    }
    if files.is_empty() {
        return launch_path_shell_execute(exe_or_shortcut, None);
    }
    let args = format_launch_file_arguments(files);
    launch_path_shell_execute(exe_or_shortcut, Some(&args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_launch_file_arguments_roundtrips_trailing_backslashes_and_quotes_via_argv() {
        use windows::Win32::UI::Shell::CommandLineToArgvW;

        let inputs = vec![
            PathBuf::from(r"D:\"),
            PathBuf::from(r"C:\Folder With Spaces\"),
            PathBuf::from(r#"E:\work\report "final".txt"#),
        ];
        let formatted = format_launch_file_arguments(&inputs);
        assert!(formatted.starts_with(r#""D:\\" ""#), "got {formatted}");

        let cmd = HSTRING::from(format!(r#""C:\app.exe" {formatted}"#));
        let mut argc = 0i32;
        let argv = unsafe { CommandLineToArgvW(PCWSTR(cmd.as_ptr()), &mut argc) };
        assert!(!argv.is_null());
        assert_eq!(argc, 4);
        let parsed: Vec<String> = (1..argc as usize)
            .map(|idx| unsafe { (*argv.add(idx)).to_string().expect("utf16 arg") })
            .collect();
        unsafe {
            let _ = windows::Win32::Foundation::LocalFree(Some(
                windows::Win32::Foundation::HLOCAL(argv.cast()),
            ));
        }
        assert_eq!(
            parsed,
            vec![
                r"D:\".to_string(),
                r"C:\Folder With Spaces\".to_string(),
                r#"E:\work\report "final".txt"#.to_string(),
            ]
        );
    }
}
