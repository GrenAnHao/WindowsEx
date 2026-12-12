//! Own shell HWND registry, dirty wakeup flags, and external foreground target resolution.

use std::sync::atomic::Ordering;

use shell_win32::{DockSnapshot, get_foreground_info, is_manageable_foreground_window};

use super::types::ShellRuntime;

impl ShellRuntime {
    /// Registers one of our 4 own shell window HWNDs so `Window` menu actions never target it.
    pub fn register_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.core_flags
            .own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hwnd);
        if let Some(sm) = self.stage_manager_handle() {
            sm.register_own_hwnd(hwnd);
        }
    }

    /// Removes a released/destroyed shell window HWND from `own_hwnds`.
    pub fn unregister_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.core_flags
            .own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hwnd);
        if let Some(sm) = self.stage_manager_handle() {
            sm.unregister_own_hwnd(hwnd);
        }
    }

    /// Pushes all topmost shell overlay HWND anchors (primary & secondary MenuBars, Dock, Popover,
    /// VolumeHud, Spotlight, ToastBanner, AppsLauncher, HomeIndicators) and all `desktop_widgets`
    /// HWNDs to Stage Manager.
    pub fn sync_stage_manager_anchors(&self) {
        if let Some(sm) = self.stage_manager_handle() {
            let mut anchors = Vec::with_capacity(12);
            for (_, hwnd) in self.all_menubar_hwnds_with_monitors() {
                if hwnd != 0 {
                    anchors.push(hwnd);
                }
            }
            for hwnd in [
                self.dock_hwnd(),
                self.popover_hwnd(),
                self.volume_hud_hwnd(),
                self.spotlight_hwnd(),
                self.toast_banner_hwnd(),
                self.apps_launcher_hwnd(),
            ] {
                if hwnd != 0 {
                    anchors.push(hwnd);
                }
            }
            for (_, hwnd) in self.all_home_indicator_hwnds_with_monitors() {
                if hwnd != 0 {
                    anchors.push(hwnd);
                }
            }
            sm.set_shell_overlay_anchors(anchors, self.popover_hwnd());
            sm.set_desktop_widgets_hwnds(self.all_desktop_widgets_hwnds());
        }
    }

    /// Records the live desktop-widgets canvas `HWND`, registers it in `own_hwnds`, and syncs Stage Manager.
    pub fn set_desktop_widgets_hwnd(&self, hwnd: isize) {
        self.core_flags
            .desktop_widgets_hwnd
            .store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
        self.sync_stage_manager_anchors();
    }

    /// Returns all mounted `desktop_widgets` canvas HWNDs across primary and secondary displays.
    pub fn all_desktop_widgets_hwnds(&self) -> Vec<isize> {
        let mut out = Vec::with_capacity(4);
        let primary = self.desktop_widgets_hwnd();
        if primary != 0 {
            out.push(primary);
        }
        let guard = self
            .secondary_desktop_widgets_surfaces
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for (_, _, hwnd) in guard.values() {
            if *hwnd != 0 && !out.contains(hwnd) {
                out.push(*hwnd);
            }
        }
        out
    }

    /// Returns the live desktop-widgets canvas `HWND` (`0` if not yet created / headless).
    #[inline]
    pub fn desktop_widgets_hwnd(&self) -> isize {
        self.core_flags
            .desktop_widgets_hwnd
            .load(Ordering::Acquire)
    }

    /// Records the live top MenuBar window `HWND` and registers it in `own_hwnds`.
    pub fn set_menubar_hwnd(&self, hwnd: isize) {
        self.menubar_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
        self.sync_stage_manager_anchors();
    }

    /// Returns the live top MenuBar window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn menubar_hwnd(&self) -> isize {
        self.menubar_hwnd.load(Ordering::Acquire)
    }

    /// Records the live bottom Dock window `HWND` and registers it in `own_hwnds`.
    pub fn set_dock_hwnd(&self, hwnd: isize) {
        self.dock_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
        self.sync_stage_manager_anchors();
    }

    /// Returns the live bottom Dock window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn dock_hwnd(&self) -> isize {
        self.dock_hwnd.load(Ordering::Acquire)
    }

    /// Marks window state dirty so the read-only Smart Dodge poller refreshes immediately.
    #[inline]
    pub fn mark_window_event_dirty(&self) {
        self.core_flags
            .window_event_dirty
            .store(true, Ordering::Release);
    }

    /// Atomically consumes the window-event dirty flag.
    #[inline]
    pub fn take_window_event_dirty(&self) -> bool {
        self.core_flags
            .window_event_dirty
            .swap(false, Ordering::AcqRel)
    }

    /// Marks display/DPI state dirty so the poller wakes an immediate display check and burst.
    #[inline]
    pub fn mark_display_dirty(&self) {
        self.core_flags
            .display_dirty
            .store(true, Ordering::Release);
        if let Some(sm) = self.stage_manager_handle() {
            sm.notify_display_changed();
        }
    }

    /// Atomically consumes the display-dirty flag.
    #[inline]
    pub fn take_display_dirty(&self) -> bool {
        self.core_flags
            .display_dirty
            .swap(false, Ordering::AcqRel)
    }

    /// Returns a snapshot of all registered own shell window HWNDs.
    pub fn own_hwnds_vec(&self) -> Vec<isize> {
        self.core_flags
            .own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect()
    }

    /// Returns `true` if `hwnd` belongs to one of our 4 own Rune shell windows.
    pub fn is_own_hwnd(&self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        self.core_flags
            .own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hwnd)
    }

    /// Updates `active_foreground_hwnd` and `last_target_hwnd` from a [`DockSnapshot`].
    ///
    /// - When a non-shell external manageable window is focused, updates BOTH
    ///   `active_foreground_hwnd = Some(hwnd)` and `last_target_hwnd = Some(hwnd)`.
    /// - When Desktop / taskbar / `0` / ineligible background tool (e.g. `Snow_shot` 0x0 client
    ///   rect or minimized Terminal) is foreground, clears `active_foreground_hwnd = None` while
    ///   preserving `last_target_hwnd` separately.
    /// - When our own shell overlay (`Popover`, `MenuBar`, `Dock`, `Spotlight`, `VolumeHud`) is
    ///   foreground, preserves the tracked target untouched.
    pub fn update_from_snapshot(&self, snap: &DockSnapshot) {
        self.update_foreground_with(snap, is_manageable_foreground_window);
    }

    /// Testable core for [`Self::update_from_snapshot`] allowing deterministic foreground HWND
    /// injection without needing live Win32 `IsWindow` handles.
    pub fn update_foreground_with<F>(&self, snap: &DockSnapshot, is_manageable: F)
    where
        F: Fn(isize) -> bool,
    {
        let fg = snap.foreground.hwnd;
        if fg != 0 && self.is_own_hwnd(fg) {
            return;
        }
        if fg != 0 && is_manageable(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
        } else {
            self.active_foreground_hwnd.store(0, Ordering::Release);
        }
    }

    /// Resolves the MenuBar `(active_app_name, active_window_title)` pair for an incoming
    /// [`shell_win32::ForegroundInfo`]:
    /// - Returns `None` when `snap_fg.hwnd` belongs to one of our own shell overlays (preserving
    ///   the current MenuBar app label while interacting with menus/popovers).
    /// - Returns `Some(("", ""))` when foreground is Desktop (`hwnd == 0`), an ineligible window
    ///   (minimized Terminal, `Snow_shot` 0x0 helper, cloaked/toolwindow/noactivate), or has an
    ///   empty app name — causing MenuBar to cleanly render localized `"桌面"` / `"Desktop"`.
    /// - Returns `Some((app_name, window_title))` for a valid external application window.
    pub fn resolve_menubar_foreground_labels(
        snap_fg: &shell_win32::ForegroundInfo,
        is_own_hwnd: bool,
        is_manageable: bool,
    ) -> Option<(String, String)> {
        if snap_fg.hwnd != 0 && is_own_hwnd {
            return None;
        }
        if snap_fg.hwnd == 0 || !is_manageable || snap_fg.app_name.trim().is_empty() {
            return Some((String::new(), String::new()));
        }
        Some((snap_fg.app_name.clone(), snap_fg.window_title.clone()))
    }

    /// Returns the currently focused external non-shell window HWND (`None` when Desktop,
    /// native taskbar, or no user window is foreground).
    pub fn active_foreground_target_hwnd(&self) -> Option<isize> {
        let active = self.active_foreground_hwnd.load(Ordering::Acquire);
        if active == 0 || self.is_own_hwnd(active) {
            if active != 0 {
                self.active_foreground_hwnd.store(0, Ordering::Release);
            }
            return None;
        }
        if !self.is_headless && !is_manageable_foreground_window(active) {
            self.active_foreground_hwnd.store(0, Ordering::Release);
            return None;
        }
        Some(active)
    }

    /// Updates `active_foreground_hwnd` & `last_target_hwnd` if `hwnd` is a valid, manageable
    /// non-shell application window.
    #[allow(dead_code)]
    pub fn record_external_foreground(&self, hwnd: isize) {
        if hwnd != 0 && !self.is_own_hwnd(hwnd) && is_manageable_foreground_window(hwnd) {
            self.active_foreground_hwnd.store(hwnd, Ordering::Release);
            self.last_target_hwnd.store(hwnd, Ordering::Release);
        }
    }

    /// Returns the best external target HWND for MenuBar `Window` actions (re-validating liveness
    /// and rejecting `Progman` / `WorkerW` / shell surfaces).
    #[allow(dead_code)]
    pub fn target_window_hwnd(&self) -> isize {
        if let Some(active) = self.active_foreground_target_hwnd() {
            return active;
        }
        let recorded = self.last_target_hwnd.load(Ordering::Acquire);
        if recorded != 0 && !self.is_own_hwnd(recorded) && is_manageable_foreground_window(recorded)
        {
            return recorded;
        }
        if recorded != 0 {
            self.last_target_hwnd.store(0, Ordering::Release);
        }
        let fg = get_foreground_info().hwnd;
        if fg != 0 && !self.is_own_hwnd(fg) && is_manageable_foreground_window(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
            return fg;
        }
        0
    }
}
