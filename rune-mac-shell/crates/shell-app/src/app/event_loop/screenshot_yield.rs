//! Screenshot overlay Z-order yield orchestration across all shell overlays and Stage Manager.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use shell_compositor::{
    ensure_shell_overlay_topmost, set_shell_overlay_screenshot_yielded,
    sync_window_click_through_ex_style, yield_shell_overlay_below_screenshot,
};
use shell_win32::{
    ScreenshotOverlayState, is_screenshot_overlay_hwnd_still_active, query_active_screenshot_overlay,
    set_active_screenshot_overlay_hwnd_hint, set_screenshot_overlay_active_hint,
    take_screenshot_overlay_dirty,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::super::dock_compositor::{
    keep_open_popover_above_dock, reassert_non_fullscreen_menubars_topmost,
    reassert_visible_home_indicators_topmost,
};

pub(super) struct ScreenshotYieldController {
    active: bool,
    active_hwnd: isize,
    non_topmost_target: Option<isize>,
    last_pushed_fs_rects: Vec<(i32, i32, i32, i32)>,
}

/// Pure event-driven gate for inactive screenshot-overlay probing (`0 Hz` on idle cursor motion
/// and during active window drags).
#[inline]
pub(super) fn should_probe_inactive_screenshot_overlay(
    effective_drag_active: bool,
    overlay_dirty: bool,
) -> bool {
    !effective_drag_active && overlay_dirty
}

impl ScreenshotYieldController {
    pub(super) fn new() -> Self {
        Self {
            active: false,
            active_hwnd: 0,
            non_topmost_target: None,
            last_pushed_fs_rects: Vec::new(),
        }
    }

    /// Synchronizes screenshot overlay yield state and Stage Manager fullscreen monitor rects.
    /// Returns `true` while an active fullscreen screenshot overlay holds shell yield.
    pub(super) fn tick(
        &mut self,
        runtime: &ShellRuntime,
        popovers: &Arc<Mutex<PopoverController>>,
        effective_drag_active: bool,
        cached_fs_monitors: &HashSet<isize>,
    ) -> bool {
        let fs_rects = resolve_fullscreen_monitor_rects(runtime, cached_fs_monitors);

        if self.active {
            let event_dirty = take_screenshot_overlay_dirty();
            let still_active =
                self.active_hwnd != 0 && is_screenshot_overlay_hwnd_still_active(self.active_hwnd);
            if !still_active || event_dirty {
                let own_hwnds = runtime.own_hwnds_vec();
                let next_state = query_active_screenshot_overlay(&own_hwnds);
                if next_state.active {
                    let next_target = non_topmost_target_for_state(&next_state);
                    let target_changed = self.active_hwnd != next_state.primary_hwnd
                        || self.non_topmost_target != next_target;
                    self.active_hwnd = next_state.primary_hwnd;
                    self.non_topmost_target = next_target;
                    set_active_screenshot_overlay_hwnd_hint(self.active_hwnd);
                    if target_changed || fs_rects != self.last_pushed_fs_rects || !still_active {
                        if target_changed {
                            shell_win32::log_event(
                                "capture_yield",
                                format!(
                                    "retarget hwnd=0x{:x} is_topmost={} non_topmost_target={:?}",
                                    self.active_hwnd, next_state.is_topmost, self.non_topmost_target
                                ),
                            );
                        }
                        demote_visible_shell_overlays(runtime, self.non_topmost_target);
                        push_stage_overlay_yield(runtime, true, self.non_topmost_target, &fs_rects);
                        self.last_pushed_fs_rects = fs_rects;
                    }
                } else {
                    self.exit_yield(runtime, popovers, fs_rects);
                }
            } else if fs_rects != self.last_pushed_fs_rects {
                push_stage_overlay_yield(runtime, true, self.non_topmost_target, &fs_rects);
                self.last_pushed_fs_rects = fs_rects;
            }
            return self.active;
        }

        // Pure event-driven gate: idle cursor moves and drag frames never run `EnumWindows`.
        let probe_due = if effective_drag_active {
            let _ = take_screenshot_overlay_dirty();
            false
        } else {
            should_probe_inactive_screenshot_overlay(false, take_screenshot_overlay_dirty())
        };
        if probe_due {
            let own_hwnds = runtime.own_hwnds_vec();
            let next_state = query_active_screenshot_overlay(&own_hwnds);
            if next_state.active {
                self.enter_yield(runtime, popovers, &next_state, fs_rects);
                return self.active;
            }
        }

        if fs_rects != self.last_pushed_fs_rects {
            push_stage_overlay_yield(runtime, false, None, &fs_rects);
            self.last_pushed_fs_rects = fs_rects;
        }
        false
    }

    fn enter_yield(
        &mut self,
        runtime: &ShellRuntime,
        popovers: &Arc<Mutex<PopoverController>>,
        state: &ScreenshotOverlayState,
        fs_rects: Vec<(i32, i32, i32, i32)>,
    ) {
        self.active = true;
        self.active_hwnd = state.primary_hwnd;
        self.non_topmost_target = non_topmost_target_for_state(state);

        set_shell_overlay_screenshot_yielded(true);
        set_active_screenshot_overlay_hwnd_hint(self.active_hwnd);
        set_screenshot_overlay_active_hint(true);
        runtime.set_screenshot_yield_active(true);
        shell_win32::log_event(
            "capture_yield",
            format!(
                "enter hwnd=0x{:x} is_topmost={} non_topmost_target={:?} covered={:?}",
                self.active_hwnd, state.is_topmost, self.non_topmost_target, state.covered_monitors
            ),
        );

        if let Ok(pop) = popovers.try_lock() {
            pop.sync_dismiss_guard_paused(runtime);
        }

        demote_visible_shell_overlays(runtime, self.non_topmost_target);
        push_stage_overlay_yield(runtime, true, self.non_topmost_target, &fs_rects);
        self.last_pushed_fs_rects = fs_rects;
    }

    fn exit_yield(
        &mut self,
        runtime: &ShellRuntime,
        popovers: &Arc<Mutex<PopoverController>>,
        fs_rects: Vec<(i32, i32, i32, i32)>,
    ) {
        self.active = false;
        self.active_hwnd = 0;
        self.non_topmost_target = None;

        set_shell_overlay_screenshot_yielded(false);
        set_active_screenshot_overlay_hwnd_hint(0);
        set_screenshot_overlay_active_hint(false);
        runtime.set_screenshot_yield_active(false);
        shell_win32::log_event("capture_yield", "exit");

        if let Ok(pop) = popovers.try_lock() {
            pop.sync_dismiss_guard_paused(runtime);
        }

        restore_visible_shell_overlays_topmost(runtime);
        push_stage_overlay_yield(runtime, false, None, &fs_rects);
        self.last_pushed_fs_rects = fs_rects;
    }
}

#[inline]
fn non_topmost_target_for_state(state: &ScreenshotOverlayState) -> Option<isize> {
    if !state.is_topmost && state.primary_hwnd != 0 {
        Some(state.primary_hwnd)
    } else {
        None
    }
}

#[inline]
fn is_hwnd_visible(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut _)).as_bool() }
}

fn resolve_fullscreen_monitor_rects(
    runtime: &ShellRuntime,
    cached_fs_monitors: &HashSet<isize>,
) -> Vec<(i32, i32, i32, i32)> {
    if cached_fs_monitors.is_empty() {
        return Vec::new();
    }
    let topo = runtime.current_monitor_topology();
    let mut rects: Vec<(i32, i32, i32, i32)> = cached_fs_monitors
        .iter()
        .filter_map(|&hmon| topo.find_by_hmonitor(hmon))
        .map(|desc| desc.metrics.monitor_rect_px())
        .collect();
    rects.sort_unstable();
    rects.dedup();
    rects
}

fn demote_visible_shell_overlays(runtime: &ShellRuntime, non_topmost_target: Option<isize>) {
    for (_, mb_hwnd) in runtime.all_menubar_hwnds_with_monitors() {
        if is_hwnd_visible(mb_hwnd) {
            let _ = yield_shell_overlay_below_screenshot(mb_hwnd, non_topmost_target);
        }
    }
    let dock_hwnd = runtime.dock_hwnd();
    if is_hwnd_visible(dock_hwnd) {
        let _ = runtime.should_apply_dock_click_through(true);
        let _ = sync_window_click_through_ex_style(dock_hwnd, true);
        let _ = yield_shell_overlay_below_screenshot(dock_hwnd, non_topmost_target);
    }
    for (_, hi_hwnd) in runtime.all_home_indicator_hwnds_with_monitors() {
        if is_hwnd_visible(hi_hwnd) {
            let _ = yield_shell_overlay_below_screenshot(hi_hwnd, non_topmost_target);
        }
    }
    for hwnd in [
        runtime.popover_hwnd(),
        runtime.volume_hud_hwnd(),
        runtime.spotlight_hwnd(),
        runtime.settings_hwnd(),
        runtime.toast_banner_hwnd(),
        runtime.apps_launcher_hwnd(),
    ] {
        if is_hwnd_visible(hwnd) {
            let _ = yield_shell_overlay_below_screenshot(hwnd, non_topmost_target);
        }
    }
}

fn restore_visible_shell_overlays_topmost(runtime: &ShellRuntime) {
    reassert_non_fullscreen_menubars_topmost(runtime);
    let dock_hwnd = runtime.dock_hwnd();
    if is_hwnd_visible(dock_hwnd) {
        let _ = ensure_shell_overlay_topmost(dock_hwnd);
    }
    reassert_visible_home_indicators_topmost(runtime);
    for hwnd in [
        runtime.volume_hud_hwnd(),
        runtime.spotlight_hwnd(),
        runtime.settings_hwnd(),
        runtime.toast_banner_hwnd(),
        runtime.apps_launcher_hwnd(),
    ] {
        if is_hwnd_visible(hwnd) {
            let _ = ensure_shell_overlay_topmost(hwnd);
        }
    }
    keep_open_popover_above_dock(runtime);
}

#[inline]
fn push_stage_overlay_yield(
    runtime: &ShellRuntime,
    screenshot_yielded: bool,
    non_topmost_target_hwnd: Option<isize>,
    fullscreen_monitor_rects: &[(i32, i32, i32, i32)],
) {
    if let Some(sm) = runtime.stage_manager_handle() {
        sm.set_overlay_yield_state(
            screenshot_yielded,
            non_topmost_target_hwnd,
            fullscreen_monitor_rects.to_vec(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::should_probe_inactive_screenshot_overlay;

    #[test]
    fn inactive_screenshot_probe_is_purely_event_driven_and_drag_suppressed() {
        assert!(!should_probe_inactive_screenshot_overlay(false, false));
        assert!(!should_probe_inactive_screenshot_overlay(true, false));
        assert!(!should_probe_inactive_screenshot_overlay(true, true));
        assert!(should_probe_inactive_screenshot_overlay(false, true));

        shell_win32::set_screenshot_overlay_wake_callback(None);
        assert!(!shell_win32::is_screenshot_overlay_dirty());
        let ctrl = super::ScreenshotYieldController::new();
        assert!(!ctrl.active);
    }
}
