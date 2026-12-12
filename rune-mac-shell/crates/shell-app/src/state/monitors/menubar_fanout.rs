//! Secondary MenuBar handle registry, active-monitor focus dimming, and fan-out broadcast.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rune::{AppHandle, Tx};
use shell_ui::{MENUBAR_INACTIVE_FOREGROUND_ALPHA, MenuBarState};

use crate::multi_monitor::MultiMonitorSurfaceCounts;
use crate::state::runtime::{ShellRuntime, SurfaceWakeFn};

impl ShellRuntime {
    /// Registers a non-primary `MenuBar`'s `AppHandle<MenuBarState>`, wakeup hook, and HWND.
    #[allow(dead_code)]
    pub fn register_secondary_menubar_handle(
        &self,
        hmonitor: isize,
        handle: AppHandle<MenuBarState>,
        wake: SurfaceWakeFn,
        hwnd: isize,
    ) {
        if !self.is_headless {
            let dark = self.effective_dark_theme();
            let rm = self.effective_reduce_motion();
            let rt = self.effective_reduce_transparency();
            let cfg = self.current_motion_config();
            handle.update(move |st, _| {
                st.dark = dark;
                st.reduce_motion = rm;
                st.set_reduce_transparency(rt);
                st.motion_config = cfg;
            });
        }
        let prev = self
            .secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hmonitor, (handle, wake, hwnd))
            .map(|(_, _, old_hwnd)| old_hwnd)
            .unwrap_or(0);
        if prev != 0 && prev != hwnd {
            self.unregister_own_hwnd(prev);
        }
        if hwnd != 0 {
            self.register_own_hwnd(hwnd);
        }
        self.sync_stage_manager_anchors();
    }

    /// Updates the live HWND associated with an already-registered secondary `MenuBar`.
    #[allow(dead_code)]
    pub fn set_secondary_menubar_hwnd(&self, hmonitor: isize, hwnd: isize) {
        let mut prev = 0;
        if let Some(entry) = self
            .secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&hmonitor)
        {
            prev = entry.2;
            entry.2 = hwnd;
        }
        if prev != 0 && prev != hwnd {
            self.unregister_own_hwnd(prev);
        }
        if hwnd != 0 {
            self.register_own_hwnd(hwnd);
        }
        self.sync_stage_manager_anchors();
    }

    /// Unregisters a torn-down non-primary `MenuBar` handle.
    #[allow(dead_code)]
    pub fn unregister_secondary_menubar_handle(&self, hmonitor: isize) {
        let removed_hwnd = self
            .secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hmonitor)
            .map(|(_, _, hwnd)| hwnd)
            .unwrap_or(0);
        if removed_hwnd != 0 {
            self.unregister_own_hwnd(removed_hwnd);
        }
        self.sync_stage_manager_anchors();
    }

    /// Returns the number of registered non-primary `MenuBar` instances.
    #[inline]
    pub fn secondary_menubar_count(&self) -> usize {
        self.secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Resolves the live `MenuBar` HWND owning `monitor_id`, defaulting to primary [`Self::menubar_hwnd`].
    pub fn menubar_hwnd_for_monitor(&self, monitor_id: isize) -> isize {
        if monitor_id != 0 && monitor_id != self.primary_monitor_id.load(Ordering::Acquire) {
            let guard = self
                .secondary_menubar_handles
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((_, _, hwnd)) = guard.get(&monitor_id)
                && *hwnd != 0
            {
                return *hwnd;
            }
        }
        self.menubar_hwnd()
    }

    /// Returns `(hmonitor, menubar_hwnd)` for the primary `MenuBar` and every registered
    /// non-primary `MenuBar` whose HWND is live (`!= 0`), used by multi-monitor `HWND_TOPMOST`
    /// keep-alive sweeps so all `N` displays stay above maximized windows.
    pub fn all_menubar_hwnds_with_monitors(&self) -> Vec<(isize, isize)> {
        let mut out = Vec::new();
        let primary_hwnd = self.menubar_hwnd();
        if primary_hwnd != 0 {
            out.push((self.primary_monitor_id(), primary_hwnd));
        }
        let guard = self
            .secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for (&hmon, (_, _, hwnd)) in guard.iter() {
            if *hwnd != 0 {
                out.push((hmon, *hwnd));
            }
        }
        out
    }

    /// Returns current runtime surface cardinality (`dock_surfaces == 1`, `menubar_surfaces == N`).
    #[allow(dead_code)]
    pub fn surface_counts(&self) -> MultiMonitorSurfaceCounts {
        MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 1 + self.secondary_menubar_count(),
        }
    }

    pub(crate) fn snapshot_secondary_menubar_handles(
        &self,
    ) -> Vec<(isize, AppHandle<MenuBarState>, SurfaceWakeFn, isize)> {
        self.secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&hmon, (handle, wake, hwnd))| (hmon, handle.clone(), Arc::clone(wake), *hwnd))
            .collect()
    }

    /// Wakes the primary and all non-primary `MenuBar` surfaces.
    pub fn wake_all_menubar_surfaces(&self) {
        self.wake_menubar_surface();
        for (_, _, wake, _) in self.snapshot_secondary_menubar_handles() {
            wake();
        }
    }

    /// Updates `active_focus_monitor` and smoothly sets active (`1.0`) vs inactive (`0.55`)
    /// foreground legibility across all primary and non-primary `MenuBar`s.
    pub fn set_active_focus_monitor(&self, hmonitor: isize) {
        if hmonitor == 0 {
            return;
        }
        let prev = self.active_focus_monitor.swap(hmonitor, Ordering::AcqRel);
        if prev == hmonitor {
            return;
        }
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        let primary_active = primary_id == 0 || hmonitor == primary_id;
        self.menubar_handle.update_if(move |state, tx| {
            let mut dirty = false;
            if state.monitor_id != primary_id {
                state.monitor_id = primary_id;
                dirty = true;
            }
            if state.is_active_monitor != primary_active {
                state.set_active_monitor(primary_active);
                if state.focus_alpha_animating() {
                    tx.wake_after(Duration::ZERO);
                }
                dirty = true;
            }
            dirty
        });
        self.wake_menubar_surface();
        for (sec_hmon, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let sec_active = sec_hmon == hmonitor;
            handle.update_if(move |state, tx| {
                let mut dirty = false;
                if state.monitor_id != sec_hmon {
                    state.monitor_id = sec_hmon;
                    dirty = true;
                }
                if state.is_active_monitor != sec_active {
                    state.set_active_monitor(sec_active);
                    if state.focus_alpha_animating() {
                        tx.wake_after(Duration::ZERO);
                    }
                    dirty = true;
                }
                dirty
            });
            wake();
        }
    }

    /// Applies `f` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState) + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle.update(move |state, _| {
            f_primary(state);
        });
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update(move |state, _| {
                f_sec(state);
            });
            wake();
        }
        self.wake_menubar_surface();
    }

    /// Conditionally applies `f` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars_if<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState) -> bool + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle
            .update_if(move |state, _| f_primary(state));
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update_if(move |state, _| f_sec(state));
            wake();
        }
    }

    /// Conditionally applies `f(state, tx)` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars_if_tx<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState, &mut Tx) -> bool + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle
            .update_if(move |state, tx| f_primary(state, tx));
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update_if(move |state, tx| f_sec(state, tx));
            wake();
        }
    }

    /// Ensures the inactive dimming constant stays aligned with `shell-ui`.
    #[allow(dead_code)]
    #[inline]
    pub const fn menubar_inactive_alpha() -> f32 {
        MENUBAR_INACTIVE_FOREGROUND_ALPHA
    }
}
