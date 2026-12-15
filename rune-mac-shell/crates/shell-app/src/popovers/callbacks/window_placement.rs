//! Smooth Win32 window placement animation (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use shell_win32::{
    DesktopWindowPlacement, MinAnimateSuppressor, WindowResizeAnimator,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms_from_rects,
    query_monitor_metrics_for_hwnd, query_usable_desktop_rect_for_hwnd_on_active_dock,
    restore_or_reopen_hwnd,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindow, IsZoomed, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SetWindowPos, ShowWindow,
};

use crate::layout::{dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale};
use crate::state::ShellRuntime;

fn query_dwm_frame_insets(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win = RECT::default();
    let mut ext = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut win).is_err() {
            return (0, 0, 0, 0);
        }
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        );
        if hr.is_err() {
            return (0, 0, 0, 0);
        }
    }
    (
        (ext.left - win.left).max(0),
        (ext.top - win.top).max(0),
        (win.right - ext.right).max(0),
        (win.bottom - ext.bottom).max(0),
    )
}

fn set_window_rect_px(hwnd: HWND, rect: RECT) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Animates `target_hwnd` cleanly into one of the macOS 3-state usable-desktop window placements
/// (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`) using `MotionConfig` timing (`0ms` snap
/// under `Reduce Motion`).
pub fn animate_window_placement(
    target_hwnd: isize,
    placement: DesktopWindowPlacement,
    runtime: &Arc<ShellRuntime>,
) {
    if target_hwnd == 0 || runtime.is_own_hwnd(target_hwnd) {
        return;
    }
    let cfg = runtime.current_motion_config();
    let reduce_motion =
        runtime.effective_reduce_motion() || runtime.are_window_animations_disabled();
    let dock_auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let dock_pill_height_dip = runtime.current_dock_pill_height_dip();
    let active_dock_hmon = runtime.active_dock_monitor();
    let rt_stage = Arc::clone(runtime);
    crate::os_services::thread_pool::submit_mta(move || {
        let hwnd = HWND(target_hwnd as *mut std::ffi::c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
        if unsafe { IsIconic(hwnd) }.as_bool() {
            let _suppress = reduce_motion.then(MinAnimateSuppressor::suppress);
            let _ = restore_or_reopen_hwnd(target_hwnd, None);
        } else if unsafe { IsZoomed(hwnd) }.as_bool() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
        }
        let mut from_rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut from_rect) }.is_err() {
            return;
        }
        let insets = query_dwm_frame_insets(hwnd);
        let metrics = query_monitor_metrics_for_hwnd(target_hwnd);
        let scale = f64::from(metrics.scale);
        let menubar_h = menubar_height_px_for_scale(scale);
        let dock_reserve = dock_resting_reserve_px_for_pill_height(dock_pill_height_dip, scale);
        let usable = query_usable_desktop_rect_for_hwnd_on_active_dock(
            target_hwnd,
            active_dock_hmon,
            menubar_h,
            dock_reserve,
            dock_auto_hide,
        );
        let to_rect = compute_usable_desktop_window_rect(usable, placement, insets);
        let duration_ms = compute_window_resize_duration_ms_from_rects(
            from_rect,
            to_rect,
            metrics.dpi,
            cfg.official.window_resize_sec_per_150px,
            cfg.official.window_resize_min_ms,
            cfg.official.window_resize_max_ms,
            reduce_motion,
        );
        if duration_ms == 0 {
            set_window_rect_px(hwnd, to_rect);
            if let Some(sm) = rt_stage.stage_manager_handle() {
                sm.notify_active_window_geometry_changed(target_hwnd);
            }
            return;
        }
        let start = Instant::now();
        let animator = WindowResizeAnimator::new(from_rect, to_rect, duration_ms, 0);
        loop {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            let (step_rect, done) = animator.sample(elapsed_ms);
            set_window_rect_px(hwnd, step_rect);
            if done {
                break;
            }
            thread::sleep(Duration::from_millis(8));
        }
        if let Some(sm) = rt_stage.stage_manager_handle() {
            sm.notify_active_window_geometry_changed(target_hwnd);
        }
    });
}
