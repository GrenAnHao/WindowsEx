//! Startup native taskbar hiding and pre-existing window discovery / one-shot alignment helpers.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, SMTO_ABORTIFHUNG, SMTO_NORMAL, SPI_SETWORKAREA, SW_HIDE,
    SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageTimeoutW, SetWindowPlacement, SetWindowPos, ShowWindow, ShowWindowAsync,
    WINDOWPLACEMENT, WM_SETTINGCHANGE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, cloak_tray_hwnd_transparent, find_all_tray_hwnds,
    notify_tray_guard_display_change, record_tracked_tray_hwnd, register_hidden_hwnd,
};

use super::geometry::is_preexisting_floating_overlap_candidate;
use super::subclass::menubar_appbar_registry;
/// Epoch-fenced claim-and-execute helper used by Step 4 of [`setup_monitor_workareas_once`] for
/// BOTH pre-existing `IsZoomed` and pre-existing top-overlapping floating/snapped windows:
/// atomically verifies `reg.active_setup_epoch == topology_epoch`, claims `(hwnd, topology_epoch)`
/// in `reg.zoomed_once` (`<= 1` per `(hwnd, topology_epoch)`), immediately drops the registry
/// mutex, and only then executes `align_fn(hwnd)` outside all locks.
pub(super) fn claim_and_align_preexisting_for_active_epoch_with<F>(
    raw_hwnd: isize,
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize) -> bool,
{
    if raw_hwnd == 0
        || topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return false;
    }
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if reg.active_setup_epoch != topology_epoch {
            false
        } else {
            reg.zoomed_once.try_claim(raw_hwnd, topology_epoch)
        }
    };
    if should_align {
        align_fn(raw_hwnd)
    } else {
        false
    }
}

pub(super) fn hide_all_native_taskbars_exhaustively() -> usize {
    let mut hidden_count = 0usize;
    let mut trays = find_all_tray_hwnds();

    // Explicit `FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), ...)` loop
    // guaranteeing every secondary taskbar across 2, 3, or more monitors is discovered & registered.
    unsafe {
        let mut prev_sec: Option<HWND> = None;
        for _ in 0..64 {
            let Ok(sec) = FindWindowExW(
                Some(HWND::default()),
                prev_sec,
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            ) else {
                break;
            };
            if sec.0.is_null() {
                break;
            }
            let raw = sec.0 as isize;
            if crate::explorer_guard::is_discoverable_explorer_tray_hwnd(sec)
                && !trays.contains(&raw)
            {
                trays.push(raw);
            }
            prev_sec = Some(sec);
        }
    }

    for raw in trays {
        if raw == 0 {
            continue;
        }
        record_tracked_tray_hwnd(raw);
        register_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        let _ = cloak_tray_hwnd_transparent(hwnd);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
                let _ = SetWindowPos(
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
                );
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                hidden_count += 1;
            }
        }
    }
    notify_tray_guard_display_change();
    hidden_count
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PreExistingStartupWindow {
    pub(super) hwnd: isize,
    pub(super) initial_hmon: isize,
    pub(super) was_zoomed_before_setup: bool,
}

#[derive(Debug, Default)]
pub(super) struct PreExistingStartupSnapshot {
    pub(super) candidates: Vec<PreExistingStartupWindow>,
    pub(super) monitors_with_candidates: HashSet<isize>,
    pub(super) pre_setup_true_fullscreen_monitors: HashSet<isize>,
}

pub(super) fn read_window_extended_bounds_px(hwnd: HWND) -> Option<(RECT, RECT)> {
    let mut raw_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut raw_rc) }.is_err() {
        return None;
    }
    let mut ext_rc = raw_rc;
    let _ = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    Some((raw_rc, ext_rc))
}

fn is_excluded_overlay_process(pid: u32) -> bool {
    let (exe_path, _) = crate::window_tracker::query_process_exe_and_aumid(pid);
    exe_path
        .as_deref()
        .and_then(|p| p.to_str())
        .is_some_and(|exe| {
            crate::window_tracker::is_screenshot_or_overlay_exe(exe)
                || crate::window_tracker::is_wallpaper_engine_or_lively_exe(exe)
        })
}

pub(super) fn snapshot_preexisting_startup_windows(
    menubar_px_by_hmon: &HashMap<isize, i32>,
) -> PreExistingStartupSnapshot {
    struct ScanCtx<'a> {
        current_pid: u32,
        fg_raw: isize,
        d3d_fs_active: bool,
        menubar_px_by_hmon: &'a HashMap<isize, i32>,
        out: PreExistingStartupSnapshot,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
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
        let mut cls_buf = [0u16; 96];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) } as usize;
        let cls = crate::utf16_slice_to_string(&cls_buf[..cls_len]);
        if crate::window_tracker::is_shell_desktop_or_taskbar_class(&cls) {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0
            || (ex_style & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0))
                == (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
        {
            return BOOL(1);
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if hmon.is_invalid() {
            return BOOL(1);
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            return BOOL(1);
        }
        let Some((raw_rc, ext_rc)) = read_window_extended_bounds_px(hwnd) else {
            return BOOL(1);
        };
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let hmon_id = hmon.0 as isize;
        let mb_px = ctx.menubar_px_by_hmon.get(&hmon_id).copied().unwrap_or(28);
        let d3d_hit = ctx.d3d_fs_active && raw == ctx.fg_raw;

        // Cheap geometry pre-filter before querying process exe names so non-overlapping windows
        // incur zero `OpenProcess` / `QueryFullProcessImageNameW` calls.
        let required_top = mi.rcMonitor.top.saturating_add(mb_px.max(1));
        let potentially_overlapping = is_zoomed
            || d3d_hit
            || (ext_rc.top < required_top.saturating_sub(1)
                && ext_rc.top >= mi.rcMonitor.top.saturating_sub(16));
        if !potentially_overlapping {
            return BOOL(1);
        }
        if is_excluded_overlay_process(pid) {
            return BOOL(1);
        }

        let is_fs = crate::window_tracker::is_true_fullscreen_window_on_monitor(
            d3d_hit,
            (ext_rc.left, ext_rc.top, ext_rc.right, ext_rc.bottom),
            Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
            (
                mi.rcMonitor.left,
                mi.rcMonitor.top,
                mi.rcMonitor.right,
                mi.rcMonitor.bottom,
            ),
            mi.rcWork.top,
            mb_px,
            is_zoomed,
            style,
        );
        if is_fs {
            ctx.out.pre_setup_true_fullscreen_monitors.insert(hmon_id);
            return BOOL(1);
        }

        if is_zoomed
            || is_preexisting_floating_overlap_candidate(
                false,
                false,
                style,
                ex_style,
                ext_rc,
                mi.rcMonitor,
                mb_px,
            )
        {
            ctx.out.candidates.push(PreExistingStartupWindow {
                hwnd: raw,
                initial_hmon: hmon_id,
                was_zoomed_before_setup: is_zoomed,
            });
            ctx.out.monitors_with_candidates.insert(hmon_id);
        }
        BOOL(1)
    }

    let d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        .unwrap_or(false);
    let mut ctx = ScanCtx {
        current_pid: unsafe { GetCurrentProcessId() },
        fg_raw: unsafe { GetForegroundWindow() }.0 as isize,
        d3d_fs_active,
        menubar_px_by_hmon,
        out: PreExistingStartupSnapshot::default(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx<'_> as isize));
    }
    ctx.out
}

/// One-shot Win32 executor for a pre-existing `IsZoomed` non-`TrueFullscreen` window inside Step 4
/// of [`setup_monitor_workareas_once`]:
/// 1. Targeted single-HWND `WM_SETTINGCHANGE(SPI_SETWORKAREA)` (NEVER `HWND_BROADCAST`);
/// 2. Flicker-free `GetWindowPlacement` + `SetWindowPlacement`;
/// 3. If `DWMWA_EXTENDED_FRAME_BOUNDS.top < required_ext_top - 2` still persists (e.g. silent
///    `SPI_SETWORKAREA(flags = 0)` on stacked secondary or Electron/WinUI3 no-op), applies
///    DWM-frame-compensated `SetWindowPos(..., SWP_FRAMECHANGED)`;
/// 4. Final fallback strictly if STILL overlapping and `IsZoomed`: single restore+remaximize
///    `SetWindowPlacement` (`SW_SHOWNOACTIVATE` -> `SW_SHOWMAXIMIZED`, preserving normal rect).
///
/// Always invoked strictly ONCE per `(hwnd, topology_epoch)` outside ALL mutexes.
pub(super) fn realign_preexisting_maximized_hwnd_once(
    h: HWND,
    target_raw_rect: RECT,
    required_ext_top: i32,
) -> bool {
    let mut out: usize = 0;
    // Targeted single-HWND workarea refresh (never `HWND_BROADCAST`).
    unsafe {
        let _ = SendMessageTimeoutW(
            h,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            30,
            Some(&mut out),
        );
    }

    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let have_wp = unsafe { GetWindowPlacement(h, &mut wp) }.is_ok();
    let mut any_ok = false;
    if have_wp && unsafe { SetWindowPlacement(h, &wp) }.is_ok() {
        any_ok = true;
    }

    let still_overlapping = |hwnd: HWND| -> bool {
        read_window_extended_bounds_px(hwnd)
            .is_some_and(|(_, ext)| ext.top < required_ext_top.saturating_sub(2))
    };
    if !still_overlapping(h) {
        return any_ok;
    }

    let w = target_raw_rect
        .right
        .saturating_sub(target_raw_rect.left)
        .max(1);
    let height = target_raw_rect
        .bottom
        .saturating_sub(target_raw_rect.top)
        .max(1);
    if unsafe {
        SetWindowPos(
            h,
            None,
            target_raw_rect.left,
            target_raw_rect.top,
            w,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        )
    }
    .is_ok()
    {
        any_ok = true;
    }

    if !still_overlapping(h) {
        return any_ok;
    }

    if have_wp && unsafe { IsZoomed(h) }.as_bool() {
        let mut wp_restore = wp;
        wp_restore.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        let _ = unsafe { SetWindowPlacement(h, &wp_restore) };
        let mut wp_max = wp;
        wp_max.showCmd = SW_SHOWMAXIMIZED.0 as u32;
        if unsafe { SetWindowPlacement(h, &wp_max) }.is_ok() {
            any_ok = true;
        }
    }

    any_ok
}

/// One-shot Win32 executor for a pre-existing non-`IsZoomed` (floating / half-snapped) window
/// whose top edge overlaps the MenuBar at startup. Always invoked strictly ONCE per
/// `(hwnd, topology_epoch)` outside ALL mutexes.
pub(super) fn shift_preexisting_floating_hwnd_once(
    h: HWND,
    target_raw_rect: RECT,
    resize_height: bool,
) -> bool {
    let w = target_raw_rect
        .right
        .saturating_sub(target_raw_rect.left)
        .max(1);
    let height = target_raw_rect
        .bottom
        .saturating_sub(target_raw_rect.top)
        .max(1);
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if !resize_height {
        flags |= SWP_NOSIZE;
    }
    unsafe {
        SetWindowPos(
            h,
            None,
            target_raw_rect.left,
            target_raw_rect.top,
            w,
            height,
            flags,
        )
    }
    .is_ok()
}