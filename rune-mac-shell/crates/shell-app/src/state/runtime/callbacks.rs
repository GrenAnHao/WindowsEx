//! Surface wakeup hooks, tracker callbacks, Recycle Bin sync, and Desktop icon visibility.

use std::sync::atomic::Ordering;
use std::time::Duration;

use shell_win32::{RecycleBinStatus, are_desktop_icons_visible, query_recycle_bin};

use super::types::{
    DockAutoHideSyncFn, DockLayoutReconfigureFn, RefreshTrackerFn, ShellRuntime, SurfaceWakeFn,
};
use crate::state::tray::{TrayClickNotifyFn, TrayLocalLayoutSyncFn};

impl ShellRuntime {
    /// Installs the `DockCompositorState::set_auto_hidden` synchronization hook.
    pub fn set_dock_autohide_sync(&self, cb: DockAutoHideSyncFn) {
        *self
            .core_callbacks
            .dock_autohide_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `DockCompositorState::reconfigure_layout` synchronization hook so live Dock
    /// sizing / magnification / utility slot changes resize the HWND & `HostBackdrop` immediately.
    pub fn set_dock_layout_reconfigure(&self, cb: DockLayoutReconfigureFn) {
        *self
            .dock_layout_reconfigure_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `WindowTracker::refresh_now` callback once the live tracker starts.
    pub fn set_tracker_refresh(&self, cb: RefreshTrackerFn) {
        *self
            .core_callbacks
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `WindowTracker` to refresh immediately (optionally reloading `PinStore`).
    pub fn request_tracker_refresh(&self, reload_pinned: bool) {
        if let Some(cb) = self
            .core_callbacks
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb(reload_pinned);
        }
    }

    /// Installs the `TrayTracker::refresh_now` callback once the live tray tracker starts.
    pub fn set_tray_refresh(&self, cb: SurfaceWakeFn) {
        *self
            .core_callbacks
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `TrayTracker::apply_local_layout_sync` callback once the live tray tracker starts.
    pub fn set_tray_local_layout_sync(&self, cb: TrayLocalLayoutSyncFn) {
        *self
            .tray_local_layout_sync_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the lock-free `TrayTracker` click-clear hook once the live tray tracker starts.
    pub fn set_tray_click_notify(&self, cb: TrayClickNotifyFn) {
        *self
            .tray_click_notify_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `TrayTracker` to rescan process liveness and tray icons immediately.
    pub fn request_tray_refresh(&self) {
        if let Some(cb) = self
            .core_callbacks
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `DockCompositorState::post_state_updated` wakeup hook.
    pub fn set_dock_wake(&self, cb: SurfaceWakeFn) {
        *self
            .core_callbacks
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` Dock window so queued `dock_handle.update(...)` mutations present immediately.
    pub fn wake_dock_surface(&self) {
        if let Some(cb) = self
            .core_callbacks
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `MenuBarCompositorState::post_state_updated` wakeup hook.
    pub fn set_menubar_wake(&self, cb: SurfaceWakeFn) {
        *self
            .core_callbacks
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` MenuBar window so queued `menubar_handle.update(...)` mutations present immediately.
    pub fn wake_menubar_surface(&self) {
        if let Some(cb) = self
            .core_callbacks
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs a hook notified whenever [`Self::refresh_recycle_bin`] commits a status change
    /// (e.g. refreshing an open `DockRecycleBin` context menu in place).
    pub fn set_recycle_bin_change(&self, cb: SurfaceWakeFn) {
        *self
            .core_callbacks
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Applies an already-queried [`RecycleBinStatus`] (from async background `SHQueryRecycleBinW`)
    /// to `last_recycle_status` and updates the Dock Recycle Bin view only when changed, waking
    /// the `0 FPS` Dock window immediately on change.
    pub fn apply_recycle_bin_status(&self, status: RecycleBinStatus) {
        let changed = {
            let mut guard = self
                .last_recycle_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == status {
                false
            } else {
                *guard = status;
                true
            }
        };
        if !changed {
            return;
        }
        let view = self
            .icon_store
            .build_recycle_bin_view(status, self.locale());
        self.dock_handle.update(move |state, _| {
            state.set_recycle_bin(view);
        });
        self.wake_dock_surface();
        if let Some(cb) = self
            .core_callbacks
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Refreshes `desktop_icons_visible` off the UI startup critical path.
    pub fn sync_desktop_icons_visible_from_os(&self) {
        self.desktop_icons_visible
            .store(are_desktop_icons_visible(), Ordering::Release);
    }

    /// Queries the live Recycle Bin status & updates the Dock Recycle Bin view only when changed,
    /// waking the `0 FPS` Dock window immediately on change.
    pub fn refresh_recycle_bin(&self) {
        self.apply_recycle_bin_status(query_recycle_bin());
    }

    /// Refreshes the Recycle Bin immediately and schedules multi-step follow-up checks (`60ms`,
    /// `180ms`, `450ms`, `900ms`) to catch asynchronous `$Recycle.Bin\$I*` metadata flushes after
    /// `SHFileOperationW` or `SHEmptyRecycleBinW`.
    pub fn refresh_recycle_bin_with_followup(&self) {
        self.refresh_recycle_bin();
        for delay_ms in [60u64, 120, 270, 450] {
            std::thread::sleep(Duration::from_millis(delay_ms));
            self.refresh_recycle_bin();
        }
    }

    /// Returns a cloned snapshot of live desktop widget settings and Notification Center Accessory items.
    pub fn widget_summary_snapshot(&self) -> super::types::WidgetRuntimeSummary {
        self.widget_summary
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Publishes an updated desktop widget summary from [`DesktopWidgetsController`].
    pub fn set_widget_summary(&self, summary: super::types::WidgetRuntimeSummary) {
        *self
            .widget_summary
            .write()
            .unwrap_or_else(|e| e.into_inner()) = summary;
    }

    /// Registers a weak handle to the active desktop widget controller (`Arc<Mutex<DesktopWidgetsController>>`).
    pub fn set_desktop_widgets_controller_any(
        &self,
        ctrl: std::sync::Weak<dyn std::any::Any + Send + Sync>,
    ) {
        *self
            .desktop_widgets_ctrl
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(ctrl);
    }

    /// Upgrades the active desktop widget controller when mounted.
    pub fn desktop_widgets_controller_any(
        &self,
    ) -> Option<std::sync::Arc<dyn std::any::Any + Send + Sync>> {
        self.desktop_widgets_ctrl
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
    }

    /// Registers the lock-free `DesktopWidgetsSurfaceWakeHandle` for cursor click-through sync.
    pub fn set_desktop_widgets_surface_wake(
        &self,
        wake: shell_compositor::DesktopWidgetsSurfaceWakeHandle,
    ) {
        let _ = self.desktop_widgets_surface_wake.set(wake);
    }

    /// Returns the lock-free `DesktopWidgetsSurfaceWakeHandle` when mounted.
    pub fn desktop_widgets_surface_wake(
        &self,
    ) -> Option<&shell_compositor::DesktopWidgetsSurfaceWakeHandle> {
        std::sync::OnceLock::get(&self.desktop_widgets_surface_wake)
    }

    /// Registers the desktop widgets Rune `AppHandle` for lock-free hover clearing.
    pub fn set_desktop_widgets_handle(
        &self,
        handle: rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>,
    ) {
        let _ = self.desktop_widgets_handle.set(handle);
    }

    /// Returns the desktop widgets Rune `AppHandle` when mounted.
    pub fn desktop_widgets_handle(
        &self,
    ) -> Option<&rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>> {
        std::sync::OnceLock::get(&self.desktop_widgets_handle)
    }

    /// Registers a secondary display's `desktop_widgets` surface handle, wake handle, and `HWND`.
    pub fn register_secondary_desktop_widgets_surface(
        &self,
        monitor_id: isize,
        wake: shell_compositor::DesktopWidgetsSurfaceWakeHandle,
        handle: rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>,
        hwnd: isize,
    ) {
        if monitor_id == 0 {
            return;
        }
        self.register_own_hwnd(hwnd);
        self.secondary_desktop_widgets_surfaces
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(monitor_id, (wake, handle, hwnd));
        self.sync_stage_manager_anchors();
    }

    /// Unregisters a detached secondary display's `desktop_widgets` surface and `HWND`.
    pub fn unregister_secondary_desktop_widgets_surface(&self, monitor_id: isize) {
        let removed = self
            .secondary_desktop_widgets_surfaces
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&monitor_id);
        if let Some((_, _, hwnd)) = removed {
            self.unregister_own_hwnd(hwnd);
            self.sync_stage_manager_anchors();
        }
    }

    /// Snapshots all mounted `(surface_key, wake, app_handle)` desktop widget surfaces
    /// (`surface_key == 0` for primary, `hmonitor` for secondaries).
    pub fn desktop_widgets_surfaces_snapshot(
        &self,
    ) -> Vec<(
        isize,
        shell_compositor::DesktopWidgetsSurfaceWakeHandle,
        Option<rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>>,
    )> {
        let mut out = Vec::with_capacity(4);
        if let Some(wake) = self.desktop_widgets_surface_wake() {
            out.push((0, wake.clone(), self.desktop_widgets_handle().cloned()));
        }
        let guard = self
            .secondary_desktop_widgets_surfaces
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for (&hmon, (wake, handle, _)) in guard.iter() {
            out.push((hmon, wake.clone(), Some(handle.clone())));
        }
        out
    }
}
