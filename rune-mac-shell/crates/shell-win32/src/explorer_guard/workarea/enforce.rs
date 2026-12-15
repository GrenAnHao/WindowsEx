use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetShellWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    HWND_BROADCAST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SMTO_ABORTIFHUNG, SMTO_NORMAL,
    SMTO_NOTIMEOUTIFNOTHUNG, SPI_SETWORKAREA, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageTimeoutW, SendNotifyMessageW, SetWindowPlacement,
    SetWindowPos, WINDOWPLACEMENT, WM_SETTINGCHANGE, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use crate::utf16_slice_to_string;

use super::super::guard::find_all_tray_hwnds;

/// Maximum per-window timeout (ms) for asynchronous `HWND_BROADCAST` `WM_SETTINGCHANGE`
/// notifications dispatched off the UI thread (replaces synchronous 5,000 ms `SPIF_SENDCHANGE`).
pub(in crate::explorer_guard) const SETTING_CHANGE_BROADCAST_TIMEOUT_MS: u32 = 80;

struct SettingChangeBroadcastQueue {
    pending: Vec<u32>,
    in_flight: bool,
}

static SETTING_CHANGE_BROADCASTER: OnceLock<Mutex<SettingChangeBroadcastQueue>> = OnceLock::new();

fn setting_change_queue() -> &'static Mutex<SettingChangeBroadcastQueue> {
    SETTING_CHANGE_BROADCASTER.get_or_init(|| {
        Mutex::new(SettingChangeBroadcastQueue {
            pending: Vec::with_capacity(4),
            in_flight: false,
        })
    })
}

/// Dispatches `WM_SETTINGCHANGE` for non-WorkArea `spi_action` asynchronously via `windows_threading::submit`.
/// Explicitly blocks `SPI_SETWORKAREA.0` from ever reaching `HWND_BROADCAST`.
pub fn broadcast_setting_change_async(spi_action: u32) {
    if spi_action == SPI_SETWORKAREA.0 {
        return;
    }
    let queue_lock = setting_change_queue();
    let should_submit = {
        let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.pending.contains(&spi_action) {
            state.pending.push(spi_action);
        }
        if state.in_flight {
            false
        } else {
            state.in_flight = true;
            true
        }
    };
    if should_submit {
        windows_threading::submit(move || {
            loop {
                let pending = {
                    let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if state.pending.is_empty() {
                        state.in_flight = false;
                        break;
                    }
                    std::mem::take(&mut state.pending)
                };
                for action in pending {
                    if action == SPI_SETWORKAREA.0 {
                        continue;
                    }
                    unsafe {
                        let _ = SendMessageTimeoutW(
                            HWND_BROADCAST,
                            WM_SETTINGCHANGE,
                            WPARAM(action as usize),
                            LPARAM(0),
                            SMTO_ABORTIFHUNG | SMTO_NOTIMEOUTIFNOTHUNG,
                            SETTING_CHANGE_BROADCAST_TIMEOUT_MS,
                            None,
                        );
                    }
                }
            }
        });
    }
}

/// Returns `true` when `spi_action` is permitted for asynchronous `HWND_BROADCAST` (`SPI_SETWORKAREA`
/// is strictly forbidden from `HWND_BROADCAST`).
#[inline]
pub const fn is_spi_action_allowed_for_hwnd_broadcast(spi_action: u32) -> bool {
    spi_action != SPI_SETWORKAREA.0
}

/// Notifies Explorer's tray & shell windows directly via `SendNotifyMessageW` (0 ms wait, NEVER
/// `HWND_BROADCAST`) strictly during shell shutdown/restoration.
pub(super) fn notify_explorer_workarea_nonblocking() {
    unsafe {
        for raw in find_all_tray_hwnds() {
            let tray = HWND(raw as *mut c_void);
            if !tray.0.is_null() && IsWindow(Some(tray)).as_bool() {
                let _ = SendNotifyMessageW(
                    tray,
                    WM_SETTINGCHANGE,
                    WPARAM(SPI_SETWORKAREA.0 as usize),
                    LPARAM(0),
                );
            }
        }
        let shell = GetShellWindow();
        if !shell.0.is_null() && IsWindow(Some(shell)).as_bool() {
            let _ = SendNotifyMessageW(
                shell,
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
        }
    }
}

/// Pure helper computing the exact `SetWindowPos` rectangle `(x, y, width, height)` for a
/// currently maximized (`IsZoomed`) window so its visible DWM extended frame aligns flush with
/// `target_work` without clipping or leaving invisible-border margins around the edges.
pub fn compute_zoomed_window_pos_rect(
    target_work: RECT,
    window_rect: RECT,
    extended_frame_rect: Option<RECT>,
) -> (i32, i32, i32, i32) {
    const MAX_BORDER_INSET_PX: i32 = 24;
    let (inset_l, inset_t, inset_r, inset_b) = match extended_frame_rect {
        Some(ext) if ext.right > ext.left && ext.bottom > ext.top => (
            (ext.left - window_rect.left).clamp(0, MAX_BORDER_INSET_PX),
            (ext.top - window_rect.top).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.right - ext.right).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.bottom - ext.bottom).clamp(0, MAX_BORDER_INSET_PX),
        ),
        _ => (0, 0, 0, 0),
    };

    let left = target_work.left - inset_l;
    let top = target_work.top - inset_t;
    let right = target_work.right + inset_r;
    let bottom = target_work.bottom + inset_b;
    (left, top, (right - left).max(1), (bottom - top).max(1))
}

/// Exit/restore-only helper refreshing visible maximized (`IsZoomed != 0`) windows on the primary
/// monitor so they snap back to `target_work`. Never invoked in runtime background drift repair.
pub fn refresh_maximized_windows(target_work: RECT) -> usize {
    if target_work.right <= target_work.left || target_work.bottom <= target_work.top {
        return 0;
    }

    let primary_hmon = unsafe {
        MonitorFromPoint(
            POINT {
                x: target_work.left.saturating_add(1),
                y: target_work.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    refresh_maximized_windows_on_monitor(primary_hmon.0 as isize, target_work)
}

fn read_extended_frame_rect(hwnd: HWND) -> Option<RECT> {
    let mut ext_rc = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
    .then_some(ext_rc)
}

fn is_exit_restore_fullscreen_skip(win_hmon: HMONITOR, win_rc: RECT, vis: RECT) -> bool {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(win_hmon, &mut mi).as_bool() } {
        return false;
    }
    let d3d_fs = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        && {
            let fg = unsafe { GetForegroundWindow() };
            !fg.0.is_null() && unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } == win_hmon
        };
    if d3d_fs {
        return true;
    }
    if !crate::window_tracker::rect_covers_monitor_with_tolerance(
        (vis.left, vis.top, vis.right, vis.bottom),
        (
            mi.rcMonitor.left,
            mi.rcMonitor.top,
            mi.rcMonitor.right,
            mi.rcMonitor.bottom,
        ),
        1,
    ) {
        return false;
    }
    let has_dwm_overhang = win_rc.top <= mi.rcMonitor.top.saturating_sub(4)
        && win_rc.left <= mi.rcMonitor.left.saturating_sub(4)
        && win_rc.right >= mi.rcMonitor.right.saturating_add(4);
    !has_dwm_overhang
}

fn apply_zoomed_window_realign(
    hwnd: HWND,
    target_work: RECT,
    target_rect: (i32, i32, i32, i32),
    fallback_rc: RECT,
) -> bool {
    let _ = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            30,
            None,
        )
    };

    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let mut did_refresh = unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok()
        && unsafe { SetWindowPlacement(hwnd, &wp) }.is_ok();

    let after_vis = read_extended_frame_rect(hwnd).unwrap_or_else(|| {
        let mut raw_after = fallback_rc;
        let _ = unsafe { GetWindowRect(hwnd, &mut raw_after) };
        raw_after
    });

    let (x, y, w, h) = target_rect;
    if (after_vis.top < target_work.top.saturating_sub(2)
        || after_vis.bottom > target_work.bottom.saturating_add(2))
        && unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            )
        }
        .is_ok()
    {
        did_refresh = true;
    }

    did_refresh
}

/// Exit/restore-only helper refreshing visible maximized (`IsZoomed != 0`) top-level windows on
/// `target_hmonitor` back to `target_work`. Never invoked in runtime background drift repair.
pub fn refresh_maximized_windows_on_monitor(target_hmonitor: isize, target_work: RECT) -> usize {
    if target_hmonitor == 0
        || target_work.right <= target_work.left
        || target_work.bottom <= target_work.top
    {
        return 0;
    }

    struct RefreshCtx {
        current_pid: u32,
        target_hmon: isize,
        target_work: RECT,
        refreshed: usize,
    }

    unsafe extern "system" fn enum_zoomed_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut RefreshCtx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || !unsafe { IsZoomed(hwnd) }.as_bool()
        {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.current_pid {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let _ = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
        };
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 96];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
        let class_name = utf16_slice_to_string(&class_buf[..cls_len]);
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "XamlExplorerHostIslandWindow"
        ) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }

        let win_hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if win_hmon.is_invalid() || (win_hmon.0 as isize) != ctx.target_hmon {
            return BOOL(1);
        }

        let mut win_rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
            return BOOL(1);
        }
        let ext_opt = read_extended_frame_rect(hwnd);
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if (style & WS_CAPTION.0) == 0 {
            return BOOL(1);
        }
        let vis = ext_opt.unwrap_or(win_rc);
        if is_exit_restore_fullscreen_skip(win_hmon, win_rc, vis) {
            return BOOL(1);
        }

        let target_rect @ (x, y, w, h) =
            compute_zoomed_window_pos_rect(ctx.target_work, win_rc, ext_opt);
        let already_inside_work = vis.top >= ctx.target_work.top.saturating_sub(1)
            && vis.bottom <= ctx.target_work.bottom.saturating_add(1);
        if win_rc.left == x
            && win_rc.top == y
            && (win_rc.right - win_rc.left) == w
            && (win_rc.bottom - win_rc.top) == h
            && already_inside_work
        {
            return BOOL(1);
        }

        if apply_zoomed_window_realign(hwnd, ctx.target_work, target_rect, win_rc) {
            ctx.refreshed += 1;
        }
        BOOL(1)
    }

    let mut ctx = RefreshCtx {
        current_pid: unsafe { GetCurrentProcessId() },
        target_hmon: target_hmonitor,
        target_work,
        refreshed: 0,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_zoomed_proc),
            LPARAM(&mut ctx as *mut RefreshCtx as isize),
        );
    }
    ctx.refreshed
}

/// Hints the Windows Memory Manager to trim cold startup/teardown pages from the current process's
/// working set (`SetProcessWorkingSetSizeEx(GetCurrentProcess(), -1, -1, 0)`).
pub fn trim_process_working_set() -> bool {
    unsafe {
        SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        )
        .is_ok()
    }
}
