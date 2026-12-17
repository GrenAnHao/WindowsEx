//! Discrete window ecology tracking, per-monitor fullscreen/maximized mode caching,
//! coalesced topmost reassertion, and immersive-hide probing.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_ui::{MenuBarBackdropMode, MotionConfig};
use shell_win32::{
    ImmersiveHideInput, MonitorWindowMode, evaluate_immersive_hide,
    is_foreground_location_dirty, log_event, probe_foreground_window_mode,
    query_active_focus_monitor, query_immersive_hide_snapshot, query_window_ecology,
    take_foreground_location_dirty,
};

use crate::multi_monitor::{
    ForegroundLocationTracker, ForegroundLocationUpdate, resolve_menubar_backdrop_mode_with_frosted,
};
use crate::state::{ShellRuntime, TopmostReassertCoalescer};

use super::super::dock_compositor::{
    keep_open_popover_above_dock, keep_visible_fullscreen_launchpad_topmost,
    reassert_non_fullscreen_menubars_topmost, reassert_visible_home_indicators_topmost,
};
use super::super::menubar_compositor::MenuBarCompositorState;

const FOREGROUND_LOCATION_COOLDOWN_MS: u64 = 120;

#[derive(Clone, Copy)]
pub(super) struct TopmostImmersiveTickInput {
    pub(super) now_ms: u64,
    pub(super) external_fg_dirty: bool,
    pub(super) dirty: bool,
    pub(super) discrete_due: bool,
    pub(super) cursor_moved: bool,
    pub(super) window_movesize_active: bool,
}

pub(super) struct WindowEcologyState {
    pub(super) initial_modes_seeded: bool,
    pub(super) last_fg_location_probe_ms: Option<u64>,
    pub(super) fg_location_tracker: ForegroundLocationTracker,
    pub(super) topmost_coalescer: TopmostReassertCoalescer,
    pub(super) cached_monitor_modes: BTreeMap<isize, MonitorWindowMode>,
    pub(super) cached_primary_mode: MonitorWindowMode,
    pub(super) cached_dock_mode: MonitorWindowMode,
    pub(super) cached_primary_fs: bool,
    pub(super) cached_dock_fs: bool,
    pub(super) cached_fs_vec: Vec<isize>,
    pub(super) cached_fs_monitors: HashSet<isize>,
    pub(super) cached_focused_fs_monitor: Option<isize>,
    pub(super) cached_menubar_mode: MenuBarBackdropMode,
    pub(super) cached_menubar_frosted: bool,
    pub(super) cached_menubar_rt: bool,
    pub(super) cached_immersive_snap: Option<ImmersiveHideInput>,
    pub(super) last_immersive_probe_ms: Option<u64>,
    pub(super) last_d3d_fullscreen: bool,
    pub(super) cached_should_dodge: bool,
}

impl WindowEcologyState {
    pub(super) fn new() -> Self {
        Self {
            initial_modes_seeded: false,
            last_fg_location_probe_ms: None,
            fg_location_tracker: ForegroundLocationTracker::new(),
            topmost_coalescer: TopmostReassertCoalescer::new(),
            cached_monitor_modes: BTreeMap::new(),
            cached_primary_mode: MonitorWindowMode::NormalFloating,
            cached_dock_mode: MonitorWindowMode::NormalFloating,
            cached_primary_fs: false,
            cached_dock_fs: false,
            cached_fs_vec: Vec::new(),
            cached_fs_monitors: HashSet::new(),
            cached_focused_fs_monitor: None,
            cached_menubar_mode: MenuBarBackdropMode::TahoeTransparent,
            cached_menubar_frosted: false,
            cached_menubar_rt: false,
            cached_immersive_snap: None,
            last_immersive_probe_ms: None,
            last_d3d_fullscreen: false,
            cached_should_dodge: false,
        }
    }

    pub(super) fn refresh_modes_tick(
        &mut self,
        runtime: &ShellRuntime,
        now_ms: u64,
        cursor_opt: Option<(i32, i32)>,
        discrete_due: bool,
        window_movesize_active: bool,
        menubar_compositor: &Arc<Mutex<MenuBarCompositorState>>,
    ) -> bool {
        let had_fs = !self.cached_fs_monitors.is_empty();
        let prev_fs = had_fs.then(|| self.cached_fs_monitors.clone());
        let mut modes_refreshed = false;
        if discrete_due {
            self.initial_modes_seeded = true;
            self.last_fg_location_probe_ms = Some(now_ms);
            let _ = take_foreground_location_dirty();
            let own_hwnds = runtime.own_hwnds_vec();
            self.query_and_cache_all_modes(runtime, &own_hwnds);
            let focus_hmon = query_active_focus_monitor(&own_hwnds, cursor_opt);
            if focus_hmon != 0 {
                runtime.set_active_focus_monitor(focus_hmon);
            }
            if let Some(sm) = runtime.stage_manager_handle() {
                sm.notify_active_window_geometry_changed(0);
            }
            self.fg_location_tracker.seed_focus_monitor(focus_hmon);
            modes_refreshed = true;
        } else if !window_movesize_active
            && is_foreground_location_dirty()
            && self
                .last_fg_location_probe_ms
                .is_none_or(|prev| now_ms.saturating_sub(prev) >= FOREGROUND_LOCATION_COOLDOWN_MS)
            && take_foreground_location_dirty()
        {
            modes_refreshed = self.probe_foreground_location_mode(runtime, now_ms);
        }

        if modes_refreshed {
            self.sync_primary_modes_and_menubar_backdrop(runtime, menubar_compositor);
            if let Some(prev) = prev_fs
                && prev.iter().any(|m| !self.cached_fs_monitors.contains(m))
            {
                shell_win32::schedule_debounced_workarea_drift_check();
            }
        }
        if modes_refreshed || discrete_due {
            crate::widgets::sync_widgets_visibility_from_ecology(runtime);
        }
        modes_refreshed
    }

    fn query_and_cache_all_modes(&mut self, runtime: &ShellRuntime, own_hwnds: &[isize]) {
        let ecology = query_window_ecology(own_hwnds);
        if self.cached_monitor_modes != ecology.modes
            || self.cached_focused_fs_monitor != ecology.focused_fullscreen_monitor
        {
            log_event(
                "ecology",
                format!(
                    "scan modes={:?} focused_fs={:?}",
                    ecology.modes, ecology.focused_fullscreen_monitor
                ),
            );
        }
        let fs_vec: Vec<isize> = ecology
            .modes
            .iter()
            .filter_map(|(&hmon, &mode)| mode.is_fullscreen().then_some(hmon))
            .collect();
        self.cached_fs_monitors = fs_vec.iter().copied().collect();
        self.cached_focused_fs_monitor = ecology.focused_fullscreen_monitor;
        runtime.set_fullscreen_monitors(fs_vec.clone());
        runtime.set_focused_fullscreen_monitor(ecology.focused_fullscreen_monitor);
        runtime.set_monitor_window_modes(&ecology.modes);
        let _ = runtime.set_occluded_monitors(&ecology.occluded_monitors);
        self.cached_fs_vec = fs_vec;
        self.cached_monitor_modes = ecology.modes;
    }

    fn probe_foreground_location_mode(&mut self, runtime: &ShellRuntime, now_ms: u64) -> bool {
        self.last_fg_location_probe_ms = Some(now_ms);
        let own_hwnds = runtime.own_hwnds_vec();
        let Some((fg_hwnd, fg_hmon, next_mode)) = probe_foreground_window_mode(&own_hwnds) else {
            if self.cached_focused_fs_monitor.is_some() {
                self.query_and_cache_all_modes(runtime, &own_hwnds);
                return true;
            }
            return false;
        };
        runtime.set_active_focus_monitor(fg_hmon);
        if fg_hwnd != 0
            && let Some(sm) = runtime.stage_manager_handle()
        {
            sm.notify_active_window_geometry_changed(fg_hwnd);
        }
        match self
            .fg_location_tracker
            .on_probe(fg_hwnd, fg_hmon, next_mode)
        {
            ForegroundLocationUpdate::SingleMonitor { hmonitor, mode } => {
                let next_focused_fs = mode.is_fullscreen().then_some(hmonitor);
                let focus_fs_changed = self.cached_focused_fs_monitor != next_focused_fs;
                if focus_fs_changed {
                    self.cached_focused_fs_monitor = next_focused_fs;
                    runtime.set_focused_fullscreen_monitor(next_focused_fs);
                }
                let mode_unchanged =
                    self.cached_monitor_modes.get(&hmonitor).copied() == Some(mode);
                if mode_unchanged {
                    return focus_fs_changed;
                }
                let was_fs = self.cached_fs_monitors.contains(&hmonitor);
                if !mode.is_fullscreen() && was_fs {
                    self.query_and_cache_all_modes(runtime, &own_hwnds);
                    return true;
                }
                self.cached_monitor_modes.insert(hmonitor, mode);
                if mode.is_fullscreen() {
                    self.cached_fs_monitors.insert(hmonitor);
                    if !self.cached_fs_vec.contains(&hmonitor) {
                        self.cached_fs_vec.push(hmonitor);
                    }
                    let _ = runtime.update_single_monitor_occlusion(hmonitor, true);
                } else {
                    self.cached_fs_monitors.remove(&hmonitor);
                    self.cached_fs_vec.retain(|&m| m != hmonitor);
                }
                runtime.update_single_monitor_window_mode(hmonitor, mode);
                log_event(
                    "ecology",
                    format!("fg hmon=0x{hmonitor:x} mode={mode:?} fg_hwnd=0x{fg_hwnd:x}"),
                );
                true
            }
            ForegroundLocationUpdate::RelocatedAcrossMonitors { .. } => {
                self.query_and_cache_all_modes(runtime, &own_hwnds);
                true
            }
        }
    }

    fn sync_primary_modes_and_menubar_backdrop(
        &mut self,
        runtime: &ShellRuntime,
        menubar_compositor: &Arc<Mutex<MenuBarCompositorState>>,
    ) {
        let primary_hmon = runtime.primary_monitor_id();
        let dock_hmon = runtime.active_dock_monitor();
        let primary_mode = self
            .cached_monitor_modes
            .get(&primary_hmon)
            .copied()
            .unwrap_or_else(|| {
                if primary_hmon == 0 {
                    self.cached_monitor_modes
                        .values()
                        .copied()
                        .find(|m| m.is_fullscreen())
                        .unwrap_or(MonitorWindowMode::NormalFloating)
                } else {
                    MonitorWindowMode::NormalFloating
                }
            });
        self.cached_primary_mode = primary_mode;
        self.cached_dock_mode = self
            .cached_monitor_modes
            .get(&dock_hmon)
            .copied()
            .unwrap_or(primary_mode);
        self.cached_primary_fs = primary_mode.is_fullscreen();
        self.cached_dock_fs = self.cached_dock_mode.is_fullscreen();

        let rt = runtime.effective_reduce_transparency();
        let frosted = runtime.menubar_frosted_bar();
        let desired_menubar_mode = resolve_menubar_backdrop_mode_with_frosted(
            primary_mode,
            primary_mode,
            rt,
            frosted,
        );
        if desired_menubar_mode != self.cached_menubar_mode
            || frosted != self.cached_menubar_frosted
            || rt != self.cached_menubar_rt
        {
            self.cached_menubar_mode = desired_menubar_mode;
            self.cached_menubar_frosted = frosted;
            self.cached_menubar_rt = rt;
            log_event(
                "menubar",
                format!(
                    "backdrop={desired_menubar_mode:?} primary_mode={primary_mode:?} frosted={frosted} rt={rt}"
                ),
            );
            runtime.menubar_handle.update_if(move |state, _| {
                if state.backdrop_mode != desired_menubar_mode {
                    state.backdrop_mode = desired_menubar_mode;
                    true
                } else {
                    false
                }
            });
            if let Ok(comp) = menubar_compositor.lock() {
                let _ = comp.post_state_updated();
            }
        }
    }

    pub(super) fn update_topmost_and_immersive(
        &mut self,
        runtime: &ShellRuntime,
        input: TopmostImmersiveTickInput,
    ) -> bool {
        let TopmostImmersiveTickInput {
            now_ms,
            external_fg_dirty,
            dirty,
            discrete_due,
            cursor_moved,
            window_movesize_active,
        } = input;
        if window_movesize_active || runtime.is_screenshot_yield_active() {
            return self
                .cached_immersive_snap
                .is_some_and(evaluate_immersive_hide);
        }
        // Coalesce bursts of `EVENT_SYSTEM_FOREGROUND` / `EVENT_SYSTEM_MINIMIZESTART` /
        // `EVENT_SYSTEM_MINIMIZEEND` arriving within `< 16 ms` into a single topmost check.
        // Each call passes through `shell_compositor::needs_topmost_raise` (`0` SetWindowPos
        // when already above all non-Topmost external windows).
        if external_fg_dirty || dirty {
            self.topmost_coalescer.note_event(now_ms);
        }
        if self.topmost_coalescer.take_due(now_ms) {
            reassert_non_fullscreen_menubars_topmost(runtime);
            reassert_visible_home_indicators_topmost(runtime);
            keep_open_popover_above_dock(runtime);
            keep_visible_fullscreen_launchpad_topmost(runtime);
        }

        let immersive_probe_due = self.cached_immersive_snap.is_none()
            || discrete_due
            || ((cursor_moved || dirty)
                && self
                    .last_immersive_probe_ms
                    .is_none_or(|prev| now_ms.saturating_sub(prev) >= 180))
            || (cursor_moved
                && self
                    .cached_immersive_snap
                    .is_some_and(evaluate_immersive_hide));
        if immersive_probe_due {
            let own_hwnds = runtime.own_hwnds_vec();
            let snap = query_immersive_hide_snapshot(&own_hwnds);
            if snap.is_d3d_fullscreen != self.last_d3d_fullscreen {
                self.last_d3d_fullscreen = snap.is_d3d_fullscreen;
                runtime.mark_window_event_dirty();
            }
            self.cached_immersive_snap = Some(snap);
            self.last_immersive_probe_ms = Some(now_ms);
        }
        self.cached_immersive_snap
            .is_some_and(evaluate_immersive_hide)
    }

    pub(super) fn update_dock_dodge(&mut self, runtime: &ShellRuntime, motion_cfg: &MotionConfig) {
        let effective_smart_dodge =
            runtime.effective_dock_smart_dodge(motion_cfg.tunables.dock_maximized_policy);
        let next_dodge = self.cached_dock_fs
            || (effective_smart_dodge
                && self.cached_dock_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
        if next_dodge != self.cached_should_dodge {
            log_event(
                "dock_dodge",
                format!(
                    "active={next_dodge} dock_fs={} dock_mode={:?} dodge_max={} reserve_dock={} policy={:?}",
                    self.cached_dock_fs,
                    self.cached_dock_mode,
                    runtime.dodge_maximized_enabled(),
                    runtime.reserve_dock_workarea(),
                    motion_cfg.tunables.dock_maximized_policy
                ),
            );
        }
        self.cached_should_dodge = next_dodge;
        runtime
            .dock_dodge_active
            .store(self.cached_should_dodge, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_dock_dodge_respects_workarea_reserve_and_preserves_fullscreen_hide() {
        let (rt, _w1, _w2, _w3, cleanup) =
            crate::state::tests::make_test_headless_runtime("window_ecology_dodge");
        let motion_cfg = MotionConfig::default();
        let mut ecology = WindowEcologyState::new();

        ecology.cached_dock_mode = MonitorWindowMode::Win11MaximizedOrBottomSnap;
        ecology.cached_dock_fs = false;
        ecology.update_dock_dodge(&rt, &motion_cfg);
        assert!(ecology.cached_should_dodge);
        assert!(rt.dock_dodge_active.load(Ordering::Acquire));

        rt.set_reserve_dock_workarea(true);
        ecology.update_dock_dodge(&rt, &motion_cfg);
        assert!(!ecology.cached_should_dodge);
        assert!(!rt.dock_dodge_active.load(Ordering::Acquire));

        rt.set_reserve_dock_workarea(false);
        rt.set_dodge_maximized(false);
        ecology.update_dock_dodge(&rt, &motion_cfg);
        assert!(!ecology.cached_should_dodge);
        assert!(!rt.dock_dodge_active.load(Ordering::Acquire));

        ecology.cached_dock_mode = MonitorWindowMode::BorderlessFullscreen;
        ecology.cached_dock_fs = true;
        ecology.update_dock_dodge(&rt, &motion_cfg);
        assert!(ecology.cached_should_dodge);
        assert!(rt.dock_dodge_active.load(Ordering::Acquire));

        for p in cleanup {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn sync_primary_menubar_tracks_frosted_bar_and_rt_toggles() {
        let (rt, _w1, _w2, _w3, cleanup) =
            crate::state::tests::make_test_headless_runtime("window_ecology_frosted");
        let mc = Arc::new(Mutex::new(MenuBarCompositorState::new()));
        let primary_hmon = rt.primary_monitor_id();
        let mut ecology = WindowEcologyState::new();

        rt.set_menubar_frosted_bar(false);
        ecology
            .cached_monitor_modes
            .insert(primary_hmon, MonitorWindowMode::NormalFloating);
        ecology.sync_primary_modes_and_menubar_backdrop(&rt, &mc);
        assert_eq!(ecology.cached_menubar_mode, MenuBarBackdropMode::TahoeTransparent);
        assert!(!ecology.cached_menubar_frosted);

        rt.set_menubar_frosted_bar(true);
        ecology.sync_primary_modes_and_menubar_backdrop(&rt, &mc);
        assert_eq!(ecology.cached_menubar_mode, MenuBarBackdropMode::FrostedBar);
        assert!(ecology.cached_menubar_frosted);

        rt.set_menubar_frosted_bar(false);
        ecology.sync_primary_modes_and_menubar_backdrop(&rt, &mc);
        assert_eq!(ecology.cached_menubar_mode, MenuBarBackdropMode::TahoeTransparent);
        assert!(!ecology.cached_menubar_frosted);

        ecology
            .cached_monitor_modes
            .insert(primary_hmon, MonitorWindowMode::Win11MaximizedOrBottomSnap);
        ecology.sync_primary_modes_and_menubar_backdrop(&rt, &mc);
        assert_eq!(ecology.cached_menubar_mode, MenuBarBackdropMode::FrostedBar);

        for p in cleanup {
            let _ = std::fs::remove_file(p);
        }
    }
}
