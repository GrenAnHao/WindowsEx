//! Deterministic post-loop thread join, slot cleanup, and host teardown.

use std::sync::Mutex;
use std::sync::atomic::Ordering;

use shell_win32::{
    set_screenshot_overlay_active_hint, set_screenshot_overlay_wake_callback,
    set_tray_hover_winevent_watch,
};

use crate::app::dock_compositor::{
    DOCK_BLANK_RCLICK_SLOT, DOCK_COMPOSITOR_SLOT, DOCK_ICON_DRAIN_SLOT,
    MULTI_MONITOR_RECONCILE_SLOT, PENDING_DOCK_DPI_SYNC, PENDING_DOCK_REPOSITION,
};
use crate::app::menubar_compositor::MENUBAR_COMPOSITOR_SLOT;

use super::host_bundle::ShellHostBundle;

/// Stops and joins the post-Frame-0 bootstrapper, clears all global Win32 compositor/hook
/// slots, detaches multi-monitor hosts, and drops shared hosts in dependency order before
/// the caller drops `ExplorerGuard`.
pub(super) fn stop_bootstrap_and_teardown_hosts(hosts: ShellHostBundle) {
    // Stop and join the post-Frame-0 bootstrapper BEFORE tearing down LiveServices & ExplorerGuard.
    hosts.bootstrap_stop.store(true, Ordering::Release);
    hosts.frame0_gate.notify_ready();
    if let Ok(mut slot) = hosts.bootstrap_thread.lock()
        && let Some(handle) = slot.take()
    {
        let _ = handle.join();
    }

    // Tear down live threads, hooks, and Win32 compositor bindings BEFORE releasing ExplorerGuard & AppBar.
    set_tray_hover_winevent_watch(0, 0, None);
    set_screenshot_overlay_wake_callback(None);
    set_screenshot_overlay_active_hint(false);
    shell_compositor::set_shell_overlay_screenshot_yielded(false);
    if let Some(slot) = MENUBAR_COMPOSITOR_SLOT.get() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    *DOCK_COMPOSITOR_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_REPOSITION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_DPI_SYNC
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_BLANK_RCLICK_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *MULTI_MONITOR_RECONCILE_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_ICON_DRAIN_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    let teardown_rt = hosts
        .live_services
        .lock()
        .ok()
        .and_then(|svc| svc.runtime.clone());
    if let Some(ref rt) = teardown_rt {
        rt.stop_and_join_workarea_setup();
        let widgets_ctrl = crate::widgets::resolve_widgets_controller(rt);
        if let Ok(mut host) = hosts.secondary_desktop_widgets_host.lock() {
            host.detach_all(rt, widgets_ctrl.as_ref());
        }
        if let Some(ref ctrl_arc) = widgets_ctrl
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.shutdown();
        }
        if let Ok(mut host) = hosts.secondary_menubar_host.lock() {
            host.detach_all(rt);
        }
        if let Ok(mut host) = hosts.home_indicator_host.lock() {
            host.detach_all(rt);
        }
    }
    drop(teardown_rt);
    drop(hosts);
}
