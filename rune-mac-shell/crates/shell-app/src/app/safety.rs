//! Post-Frame-0 synchronization gate, GPU startup metric hook, and RAII `LiveServices`
//! shutdown/teardown guard.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_compositor::{GlobalHotkeyGuard, WinXHotkeyGuard};
use shell_win32::{
    GenieMinimizeHook, GlobalHotkeyListener, InstanceReplaceListener, TrayTracker, WindowTracker,
};

use crate::genie_actor::GenieActorGuard;
use crate::os_services::stage_manager::service::StageManagerService;
use crate::os_services::wpn::WpnServiceHandle;
use crate::startup_metrics;
use crate::state::ShellRuntime;
use crate::watchdog::ShellWatchdog;

/// Lock-free / Condvar gate coordinating post-Dock-Frame-0 asynchronous service bootstrap and
/// immediate shutdown wakeups without blocking Rune's Frame-0 critical path.
pub(crate) struct PostFrame0Gate {
    pub(crate) ready: Mutex<bool>,
    pub(crate) cv: Condvar,
}

impl PostFrame0Gate {
    pub(crate) fn new() -> Self {
        Self {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    pub(crate) fn notify_ready(&self) {
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        *guard = true;
        self.cv.notify_all();
    }

    /// Blocks until Dock Frame 0 has presented (`notify_ready`) or `stop_flag` is raised.
    /// Returns `true` when ready to proceed, `false` when shutting down.
    pub(crate) fn wait_ready_or_stop(&self, stop_flag: &AtomicBool) -> bool {
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        while !*guard && !stop_flag.load(Ordering::Acquire) {
            guard = self.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        !stop_flag.load(Ordering::Acquire)
    }

    /// Sleeps up to `duration`, waking immediately if `stop_flag` becomes `true`.
    /// Returns `true` if the full duration elapsed, `false` if interrupted by shutdown.
    pub(crate) fn sleep_or_stop(&self, stop_flag: &AtomicBool, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        while !stop_flag.load(Ordering::Acquire) {
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            let rem = deadline.saturating_duration_since(now);
            let (next_guard, _) = self
                .cv
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
        false
    }
}

/// Records Rune's shared DX12 `Gpu` ready instant (`t_wgpu_ready`) into [`startup_metrics`] once.
#[inline]
pub(crate) fn sync_wgpu_ready_metric() {
    if let Some(t) = rune::gpu_ready_instant() {
        startup_metrics::global().record_wgpu_ready_at(t);
    } else {
        startup_metrics::global().record_wgpu_ready_now();
    }
}


/// RAII background services guard so all threads, hooks, hotkeys, AppBar, and Explorer
/// restoration tear down cleanly in reverse order when the Rune event loop exits.
pub(crate) struct LiveServices {
    pub(crate) stop_flag: Arc<AtomicBool>,
    pub(crate) runtime: Option<Arc<ShellRuntime>>,
    pub(crate) _watchdog: Option<ShellWatchdog>,
    pub(crate) _os_services_hub: Option<Arc<crate::os_services::OsServicesHub>>,
    pub(crate) _wpn_service: Option<WpnServiceHandle>,
    pub(crate) status_thread: Option<JoinHandle<()>>,
    pub(crate) autohide_thread: Option<JoinHandle<()>>,
    pub(crate) _window_tracker: Option<Arc<WindowTracker>>,
    pub(crate) _tray_tracker: Option<Arc<TrayTracker>>,
    pub(crate) _hotkey: Option<GlobalHotkeyListener>,
    pub(crate) _window_cycle_hotkey: Option<GlobalHotkeyGuard>,
    pub(crate) _win_x_hotkey: Option<WinXHotkeyGuard>,
    pub(crate) _stage_manager_hotkey: Option<GlobalHotkeyGuard>,
    pub(crate) _widget_dev_hotkey: Option<GlobalHotkeyGuard>,
    pub(crate) _stage_manager_service: Option<StageManagerService>,
    pub(crate) _replace_listener: Option<InstanceReplaceListener>,
    pub(crate) _genie_hook: Option<GenieMinimizeHook>,
    pub(crate) _genie_raw_mouse_sub: Option<shell_compositor::RawMouseSubscription>,
    pub(crate) _genie_actor: Option<GenieActorGuard>,
}

impl LiveServices {
    pub(crate) fn empty() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            runtime: None,
            _watchdog: None,
            _os_services_hub: None,
            _wpn_service: None,
            status_thread: None,
            autohide_thread: None,
            _window_tracker: None,
            _tray_tracker: None,
            _hotkey: None,
            _window_cycle_hotkey: None,
            _win_x_hotkey: None,
            _stage_manager_hotkey: None,
            _widget_dev_hotkey: None,
            _stage_manager_service: None,
            _replace_listener: None,
            _genie_hook: None,
            _genie_raw_mouse_sub: None,
            _genie_actor: None,
        }
    }
}

impl Drop for LiveServices {
    fn drop(&mut self) {
        self._watchdog.take();
        // Deterministically tear down WPN takeover (WNF -> COM DataSink -> watcher -> restore
        // `NOC_GLOBAL_SETTING_TOASTS_ENABLED`) before stopping remaining background services.
        self._wpn_service.take();
        self.stop_flag.store(true, Ordering::Release);
        if let Some(rt) = self.runtime.take() {
            rt.set_os_services_hub(None);
            rt.set_stage_manager_handle(None);
            rt.notify_status_worker();
            rt.notify_autohide_poller();
        }
        self._stage_manager_hotkey.take();
        self._widget_dev_hotkey.take();
        self._stage_manager_service.take();
        self._os_services_hub.take();
        if let Some(handle) = self.status_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.autohide_thread.take() {
            let _ = handle.join();
        }
    }
}

