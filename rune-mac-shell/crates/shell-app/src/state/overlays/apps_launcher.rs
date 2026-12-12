//! Apps Launcher window handle coordination, toggling, and recent-launch history.

use rune::AppHandle;
use shell_ui::AppsLauncherState;
use shell_win32::{AppsRecentRecord, MonitorMetrics};

use crate::state::runtime::{AppsLauncherToggleFn, ShellRuntime, SurfaceWakeFn};

impl ShellRuntime {
    /// Binds the dedicated `"apps_launcher"` Rune `AppHandle<AppsLauncherState>` once constructed.
    #[allow(dead_code)]
    pub fn set_apps_launcher_handle(&self, handle: AppHandle<AppsLauncherState>) {
        *self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// Installs the UI-thread callback invoked when the `rune:apps` Dock icon is clicked or
    /// right-click `"apps:open"` is dispatched.
    #[allow(dead_code)]
    pub fn set_apps_launcher_toggle(&self, cb: AppsLauncherToggleFn) {
        *self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs a lock-free close hook dismissing an open Apps Launcher when another modal/menu
    /// surface (`MenuBar`, `Win+X`, `Spotlight`) opens.
    pub fn set_apps_launcher_close(&self, cb: SurfaceWakeFn) {
        *self
            .core_callbacks
            .apps_launcher_close_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Dismisses the Apps Launcher if currently open (no-op when closed).
    pub fn close_apps_launcher(&self) {
        let cb = self
            .core_callbacks
            .apps_launcher_close_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(cb) = cb {
            cb();
        }
    }

    /// Toggles the floating frosted-glass Apps Launcher centered above the triggering display.
    pub fn toggle_apps_launcher(&self, monitor: Option<MonitorMetrics>) {
        let cb = self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(cb) = cb {
            cb(monitor);
        }
    }

    /// Queues a state update onto the `"apps_launcher"` Rune window handle if bound.
    #[allow(dead_code)]
    pub fn update_apps_launcher<F>(&self, f: F)
    where
        F: FnOnce(&mut AppsLauncherState) + Send + 'static,
    {
        let handle = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window_at(&self, pos_px: (i32, i32)) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.set_position(pos_px);
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn hide_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.hide();
        }
    }

    /// Returns a cloned snapshot of recently launched Apps Launcher records (MRU, max 6).
    #[allow(dead_code)]
    pub fn apps_recent_records(&self) -> Vec<AppsRecentRecord> {
        self.apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items()
            .to_vec()
    }

    /// Records a newly launched application in `apps_recent.json` (atomic write strictly on launch).
    #[allow(dead_code)]
    pub fn record_apps_launcher_launch(&self, record: AppsRecentRecord) {
        let mut store = self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.record_launch(record) {
            eprintln!("[shell-app] AppsRecentStore::record_launch failed: {err}");
        }
    }
}
