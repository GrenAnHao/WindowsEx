use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
    GetWindowPlacement, HWND_BROADCAST, IsWindow, IsZoomed, SMTO_ABORTIFHUNG, SMTO_NORMAL,
    SMTO_NOTIMEOUTIFNOTHUNG, SPI_SETWORKAREA, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageTimeoutW, SendNotifyMessageW, SetWindowPlacement,
    SetWindowPos, WINDOWPLACEMENT, WM_SETTINGCHANGE, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use super::super::guard::find_all_tray_hwnds;
use super::geometry::{
    is_valid_rect, query_monitor_info, read_window_raw_and_ext_rects, rect_tuple,
};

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
    let notify = |hwnd: HWND| unsafe {
        if !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() {
            let _ = SendNotifyMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
        }
    };
    for raw in find_all_tray_hwnds() {
        notify(HWND(raw as *mut c_void));
    }
    notify(unsafe { GetShellWindow() });
}

/// Computes the `(left, top, right, bottom)` invisible maximized sizing border insets from a
/// window's raw rect and DWM extended frame bounds, inferring symmetric Win11 top borders when
/// `DWMWA_EXTENDED_FRAME_BOUNDS` reports `top == raw.top` alongside matching L/R/B sizing borders.
pub(crate) fn compute_zoomed_frame_insets(
    window_rect: RECT,
    extended_frame_rect: Option<RECT>,
) -> (i32, i32, i32, i32) {
    const MAX_BORDER_INSET_PX: i32 = 24;
    let Some(ext) = extended_frame_rect.filter(|e| e.right > e.left && e.bottom > e.top) else {
        return (0, 0, 0, 0);
    };
    let inset_l = (ext.left - window_rect.left).clamp(0, MAX_BORDER_INSET_PX);
    let reported_t = (ext.top - window_rect.top).clamp(0, MAX_BORDER_INSET_PX);
    let inset_r = (window_rect.right - ext.right).clamp(0, MAX_BORDER_INSET_PX);
    let inset_b = (window_rect.bottom - ext.bottom).clamp(0, MAX_BORDER_INSET_PX);
    let min_side = inset_l.min(inset_r).min(inset_b);
    let max_side = inset_l.max(inset_r).max(inset_b);
    let inset_t = if reported_t == 0 && min_side >= 4 && max_side.saturating_sub(min_side) <= 2 {
        min_side
    } else {
        reported_t
    };
    (inset_l, inset_t, inset_r, inset_b)
}

/// Returns the effective visible frame rectangle of a maximized (`IsZoomed`) window by compensating
/// for Win11 DWM reporting `DWMWA_EXTENDED_FRAME_BOUNDS.top == raw.top` on DPI-scaled displays.
#[inline]
pub fn effective_zoomed_visible_rect(raw_rect: RECT, ext_rect: RECT) -> RECT {
    let (_, inset_t, _, _) = compute_zoomed_frame_insets(raw_rect, Some(ext_rect));
    RECT {
        left: ext_rect.left,
        top: raw_rect.top.saturating_add(inset_t).max(ext_rect.top),
        right: ext_rect.right,
        bottom: ext_rect.bottom,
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
    let (inset_l, inset_t, inset_r, inset_b) =
        compute_zoomed_frame_insets(window_rect, extended_frame_rect);

    let left = target_work.left - inset_l;
    let top = target_work.top - inset_t;
    let right = target_work.right + inset_r;
    let bottom = target_work.bottom + inset_b;
    (left, top, (right - left).max(1), (bottom - top).max(1))
}

/// Exit/restore-only helper refreshing visible maximized (`IsZoomed != 0`) windows on the primary
/// monitor so they snap back to `target_work`. Never invoked in runtime background drift repair.
pub fn refresh_maximized_windows(target_work: RECT) -> usize {
    if !is_valid_rect(target_work) {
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

pub(crate) fn send_workarea_setting_change_and_placement_with(
    hwnd: HWND,
    send_setting_change: bool,
) -> (bool, Option<WINDOWPLACEMENT>) {
    if send_setting_change {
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
    }
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let have_wp = unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok();
    let placed = have_wp && unsafe { SetWindowPlacement(hwnd, &wp) }.is_ok();
    (placed, have_wp.then_some(wp))
}

#[allow(dead_code)]
pub(crate) fn send_workarea_setting_change_and_placement(
    hwnd: HWND,
) -> (bool, Option<WINDOWPLACEMENT>) {
    send_workarea_setting_change_and_placement_with(hwnd, true)
}

#[inline]
pub(super) fn should_skip_exit_restore_fullscreen(
    d3d_fs: bool,
    class_name: &str,
    win_rc: RECT,
    vis: RECT,
    mon_rc: RECT,
    work_rc: RECT,
) -> bool {
    let mon = rect_tuple(mon_rc);
    crate::window_tracker::is_true_fullscreen_window_on_monitor_for_class(
        d3d_fs,
        class_name,
        rect_tuple(vis),
        Some(rect_tuple(win_rc)),
        mon,
        rect_tuple(work_rc),
        28,
        true,
        WS_CAPTION.0,
        false,
    )
}

fn is_exit_restore_fullscreen_skip(
    win_hmon: HMONITOR,
    class_name: &str,
    win_rc: RECT,
    vis: RECT,
) -> bool {
    let Some(mi) = query_monitor_info(win_hmon.0 as isize) else {
        return false;
    };
    let d3d_fs = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        && {
            let fg = unsafe { GetForegroundWindow() };
            !fg.0.is_null() && unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } == win_hmon
        };
    should_skip_exit_restore_fullscreen(
        d3d_fs,
        class_name,
        win_rc,
        vis,
        mi.rcMonitor,
        mi.rcWork,
    )
}

fn apply_zoomed_window_realign(
    hwnd: HWND,
    target_work: RECT,
    (x, y, w, h): (i32, i32, i32, i32),
    fallback_rc: RECT,
    allow_set_window_pos_fallback: bool,
    send_setting_change: bool,
) -> bool {
    let (mut did_refresh, _) =
        send_workarea_setting_change_and_placement_with(hwnd, send_setting_change);
    if !allow_set_window_pos_fallback {
        return did_refresh;
    }
    let after_vis = read_window_raw_and_ext_rects(hwnd)
        .map_or(fallback_rc, |(after_raw, after_ext)| {
            effective_zoomed_visible_rect(after_raw, after_ext)
        });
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

/// Returns `true` when a maximized (`IsZoomed`) window's visible DWM extended frame `vis_rect`
/// physically intrudes into the reserved top MenuBar strip (`vis_rect.top < target_work.top - 2`)
/// or reserved bottom Dock strip (`vis_rect.bottom > target_work.bottom + 2`).
#[inline]
pub fn is_zoomed_window_intruding_reserved_workarea(vis_rect: RECT, target_work: RECT) -> bool {
    is_valid_rect(vis_rect)
        && is_valid_rect(target_work)
        && (vis_rect.top < target_work.top.saturating_sub(2)
            || vis_rect.bottom > target_work.bottom.saturating_add(2))
}

/// Returns `true` when a maximized (`IsZoomed`) window's effective visible frame (compensating for
/// symmetric top borders not cropped in `DWMWA_EXTENDED_FRAME_BOUNDS`) intrudes into
/// `target_work`.
#[inline]
pub fn is_zoomed_window_intruding_reserved_workarea_with_raw(
    raw_rect: RECT,
    vis_rect: RECT,
    target_work: RECT,
) -> bool {
    is_zoomed_window_intruding_reserved_workarea(
        effective_zoomed_visible_rect(raw_rect, vis_rect),
        target_work,
    )
}

fn realign_maximized_windows_on_monitor_impl(
    target_hmonitor: isize,
    target_work: RECT,
    only_intruding: bool,
) -> usize {
    if target_hmonitor == 0 || !is_valid_rect(target_work) {
        return 0;
    }
    struct RefreshCtx {
        current_pid: u32,
        target_hmon: isize,
        target_work: RECT,
        only_intruding: bool,
        refreshed: usize,
    }
    unsafe extern "system" fn enum_zoomed_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut RefreshCtx) };
        let Some(pid) = (unsafe { IsZoomed(hwnd) }.as_bool())
            .then(|| crate::window_tracker::query_visible_external_pid(hwnd, ctx.current_pid))
            .flatten()
        else {
            return BOOL(1);
        };
        let class_name = crate::window_tracker::read_window_class(hwnd);
        if crate::window_tracker::is_shell_desktop_or_taskbar_class(&class_name) {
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
        let Some((win_rc, vis)) = read_window_raw_and_ext_rects(hwnd) else {
            return BOOL(1);
        };
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if (style & WS_CAPTION.0) == 0
            || is_exit_restore_fullscreen_skip(win_hmon, &class_name, win_rc, vis)
        {
            return BOOL(1);
        }
        let eff_vis = effective_zoomed_visible_rect(win_rc, vis);
        if ctx.only_intruding
            && !is_zoomed_window_intruding_reserved_workarea(eff_vis, ctx.target_work)
        {
            return BOOL(1);
        }
        let target_rect @ (x, y, w, h) =
            compute_zoomed_window_pos_rect(ctx.target_work, win_rc, Some(vis));
        let inside_work = eff_vis.top >= ctx.target_work.top.saturating_sub(1)
            && eff_vis.bottom <= ctx.target_work.bottom.saturating_add(1);
        if win_rc.left == x
            && win_rc.top == y
            && (win_rc.right - win_rc.left) == w
            && (win_rc.bottom - win_rc.top) == h
            && inside_work
        {
            return BOOL(1);
        }
        let allow_swp_fallback = !class_name.eq_ignore_ascii_case("ApplicationFrameWindow");
        let is_explorer_win = super::super::tray_guard::shell_owner_pid()
            .is_some_and(|sp| sp == pid)
            || super::super::tray_guard::is_explorer_exe_hwnd(hwnd);
        if apply_zoomed_window_realign(
            hwnd,
            ctx.target_work,
            target_rect,
            eff_vis,
            allow_swp_fallback,
            !is_explorer_win,
        ) {
            ctx.refreshed += 1;
        }
        BOOL(1)
    }

    let mut ctx = RefreshCtx {
        current_pid: unsafe { GetCurrentProcessId() },
        target_hmon: target_hmonitor,
        target_work,
        only_intruding,
        refreshed: 0,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_zoomed_proc), LPARAM(&mut ctx as *mut RefreshCtx as isize));
    }
    ctx.refreshed
}

/// Exit/restore-only helper refreshing visible maximized (`IsZoomed != 0`) top-level windows on
/// `target_hmonitor` back to `target_work`. Never invoked in runtime background drift repair.
pub fn refresh_maximized_windows_on_monitor(target_hmonitor: isize, target_work: RECT) -> usize {
    realign_maximized_windows_on_monitor_impl(target_hmonitor, target_work, false)
}

/// Surgically realigns ONLY visible maximized (`IsZoomed != 0`) external windows on
/// `target_hmonitor` whose visible DWM extended frame physically intrudes into `target_work`
/// (`vis.top < target_work.top - 2` or `vis.bottom > target_work.bottom + 2`), sending zero
/// Win32 messages to already-aligned maximized windows, Win11 Left-Right Snap Groups, floating
/// windows, or `TrueFullscreen` windows.
pub fn realign_intruding_maximized_windows_on_monitor(
    target_hmonitor: isize,
    target_work: RECT,
) -> usize {
    realign_maximized_windows_on_monitor_impl(target_hmonitor, target_work, true)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_restore_skips_uwp_fullscreen_overhang_when_native_taskbar_occupies_bottom_workarea() {
        let mon = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let restored_work = RECT { left: 0, top: 0, right: 2560, bottom: 1368 };
        let uwp_fs_raw = RECT { left: -8, top: -8, right: 2568, bottom: 1448 };
        assert!(should_skip_exit_restore_fullscreen(
            false,
            "ApplicationFrameWindow",
            uwp_fs_raw,
            mon,
            mon,
            restored_work,
        ));
        assert!(!should_skip_exit_restore_fullscreen(
            false,
            "Chrome_WidgetWin_1",
            uwp_fs_raw,
            mon,
            mon,
            restored_work,
        ));
        assert!(should_skip_exit_restore_fullscreen(
            false,
            "Chrome_WidgetWin_1",
            mon,
            mon,
            mon,
            restored_work,
        ));
    }

    #[test]
    fn zoomed_frame_insets_and_effective_top_handle_win11_144dpi_and_borderless_cases() {
        let target_work = RECT { left: 2560, top: 42, right: 5002, bottom: 1290 };

        // 1. Aligned 144 DPI Win11 Explorer (`CabinetWClass`): 11px L/R/B invisible borders while
        //    `DWMWA_EXTENDED_FRAME_BOUNDS.top == raw.top == 31`. Effective visible top is 42 (`Skip`).
        let aligned_raw = RECT { left: 2549, top: 31, right: 5013, bottom: 1301 };
        let aligned_ext = RECT { left: 2560, top: 31, right: 5002, bottom: 1290 };
        assert_eq!(
            effective_zoomed_visible_rect(aligned_raw, aligned_ext),
            RECT { left: 2560, top: 42, right: 5002, bottom: 1290 }
        );
        assert!(!is_zoomed_window_intruding_reserved_workarea_with_raw(
            aligned_raw,
            aligned_ext,
            target_work,
        ));
        assert_eq!(
            compute_zoomed_window_pos_rect(target_work, aligned_raw, Some(aligned_ext)),
            (2549, 31, 2464, 1270)
        );

        // 2. Truly intruding 144 DPI maximized window (`ext.top == raw.top == -11`, visible top 0).
        let intruding_raw = RECT { left: 2549, top: -11, right: 5013, bottom: 1301 };
        let intruding_ext = RECT { left: 2560, top: -11, right: 5002, bottom: 1290 };
        assert_eq!(
            effective_zoomed_visible_rect(intruding_raw, intruding_ext),
            RECT { left: 2560, top: 0, right: 5002, bottom: 1290 }
        );
        assert!(is_zoomed_window_intruding_reserved_workarea_with_raw(
            intruding_raw,
            intruding_ext,
            target_work,
        ));
        assert_eq!(
            compute_zoomed_window_pos_rect(target_work, intruding_raw, Some(intruding_ext)),
            (2549, 31, 2464, 1270)
        );

        // 3. Borderless maximized window (`ext == raw`) and standard cropped top (`ext.top > raw.top`).
        assert_eq!(
            effective_zoomed_visible_rect(target_work, target_work),
            target_work
        );
        let cropped_raw = RECT { left: -8, top: 48, right: 3848, bottom: 2072 };
        let cropped_ext = RECT { left: 0, top: 56, right: 3840, bottom: 2064 };
        assert_eq!(effective_zoomed_visible_rect(cropped_raw, cropped_ext), cropped_ext);
    }
}
