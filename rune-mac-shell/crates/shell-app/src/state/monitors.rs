//! Multi-monitor topology, per-monitor work-area setup, fullscreen/window-mode tracking,
//! secondary MenuBar fan-out, and topmost Z-order coalescing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use rune::{AppHandle, Tx};
use shell_ui::{
    DOCK_BOTTOM_MARGIN_DIP, DOCK_PILL_HEIGHT_DIP, MENUBAR_INACTIVE_FOREGROUND_ALPHA, MenuBarState,
};
use shell_win32::{
    DisplayDescriptor, DockEdge, MonitorMetrics, MonitorTopology, MonitorWindowMode, ScreenRectPx,
    usable_desktop_rect as win32_usable_desktop_rect,
    usable_desktop_rect_for_monitor as win32_usable_desktop_rect_for_monitor,
};
use windows::Win32::Foundation::RECT;

use crate::layout::{
    ShellWindowLayout, dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale,
};
use crate::multi_monitor::MultiMonitorSurfaceCounts;
use crate::watchdog::monotonic_now_ms;

use super::runtime::{ShellRuntime, SurfaceWakeFn};

pub(super) type WorkAreaTopologySig = Vec<(isize, (i32, i32, i32, i32), u32, isize)>;


/// Same-frame coalescing window (`16 ms`) for `EVENT_SYSTEM_FOREGROUND` /
/// `EVENT_SYSTEM_MINIMIZESTART` / `EVENT_SYSTEM_MINIMIZEEND` topmost re-assertion bursts.
pub const TOPMOST_REASSERT_COALESCE_MS: u64 = 16;

/// Coalesces rapid bursts of WinEvent Z-order notifications arriving within `< 16 ms` into a
/// single topmost evaluation without dropping the final trailing event.
#[derive(Debug, Clone, Default)]
pub struct TopmostReassertCoalescer {
    pending: bool,
    last_evaluated_ms: Option<u64>,
}

impl TopmostReassertCoalescer {
    /// Creates an idle coalescer with no pending events.
    pub const fn new() -> Self {
        Self {
            pending: false,
            last_evaluated_ms: None,
        }
    }

    /// Records an incoming WinEvent (`FOREGROUND` / `MINIMIZESTART` / `MINIMIZEEND`) at `now_ms`.
    #[inline]
    pub fn note_event(&mut self, _now_ms: u64) {
        self.pending = true;
    }

    /// Consumes pending WinEvents when at least [`TOPMOST_REASSERT_COALESCE_MS`] (`16 ms`) has
    /// elapsed since the previous evaluation (leading edge runs immediately; bursts arriving
    /// within `< 16 ms` coalesce into a single trailing evaluation once the frame window ends).
    #[inline]
    pub fn take_due(&mut self, now_ms: u64) -> bool {
        if !self.pending {
            return false;
        }
        if let Some(last_ms) = self.last_evaluated_ms
            && now_ms.saturating_sub(last_ms) < TOPMOST_REASSERT_COALESCE_MS
        {
            return false;
        }
        self.pending = false;
        self.last_evaluated_ms = Some(now_ms);
        true
    }

    /// Returns `true` when one or more coalesced WinEvents are waiting for the next frame slot.
    #[inline]
    pub const fn has_pending(&self) -> bool {
        self.pending
    }
}

/// Evaluates a coalesced WinEvent Z-order burst against `shell_hwnds`, routing each handle through
/// [`shell_compositor::ensure_shell_overlay_topmost_with`] (`needs_topmost_raise` guard).
///
/// Returns the number of handles that actually required a `SetWindowPos(HWND_TOPMOST)` raise
/// (`0` when coalesced away or when every shell overlay is already above all non-Topmost external
/// windows).
#[allow(dead_code)]
pub fn evaluate_coalesced_topmost_with<O: shell_compositor::TopmostZOrderOps + ?Sized>(
    coalescer: &mut TopmostReassertCoalescer,
    now_ms: u64,
    shell_hwnds: &[isize],
    ops: &O,
) -> usize {
    if !coalescer.take_due(now_ms) {
        return 0;
    }
    let mut raised = 0usize;
    for &hwnd in shell_hwnds {
        if hwnd != 0
            && matches!(
                shell_compositor::ensure_shell_overlay_topmost_with(hwnd, ops),
                Ok(true)
            )
        {
            raised += 1;
        }
    }
    raised
}


impl ShellRuntime {
    /// Returns the primary display's live display/compositor layout snapshot.
    pub fn current_layout(&self) -> ShellWindowLayout {
        *self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the live layout snapshot for the monitor currently hosting the singleton Dock.
    pub fn current_dock_layout(&self) -> ShellWindowLayout {
        *self
            .active_dock_layout
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Returns monitor metrics for the display currently hosting the singleton Dock.
    pub fn current_dock_monitor_metrics(&self) -> MonitorMetrics {
        let lay = self.current_dock_layout();
        MonitorMetrics {
            origin_phys: lay.monitor_origin,
            size_phys: (lay.monitor_size_px.0 as i32, lay.monitor_size_px.1 as i32),
            work_rect_px: (
                lay.monitor_origin.0,
                lay.monitor_origin.1,
                lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
                lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            ),
            dpi: (lay.scale * 96.0).round() as u32,
            scale: lay.scale as f32,
            size_dip: (lay.monitor_width_dip(), lay.monitor_height_dip()),
        }
    }

    /// Returns the primary monitor's Win32 `HMONITOR` handle (`0` when running headless/uninitialized).
    #[inline]
    pub fn primary_monitor_id(&self) -> isize {
        self.primary_monitor_id.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently hosting the singleton Dock (`0` before topology sync).
    #[inline]
    pub fn active_dock_monitor(&self) -> isize {
        self.active_dock_monitor.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently owning active foreground focus (`0` if unknown).
    #[allow(dead_code)]
    #[inline]
    pub fn active_focus_monitor(&self) -> isize {
        self.active_focus_monitor.load(Ordering::Acquire)
    }

    /// Refreshes cached multi-monitor topology and promotes `0` sentinel handles to `primary_hmon`.
    pub fn refresh_monitor_topology(&self, displays: Vec<DisplayDescriptor>) -> MonitorTopology {
        let topo = MonitorTopology::from_descriptors(displays);
        let primary_hmon = topo.primary().map(|m| m.hmonitor).unwrap_or(0);
        self.primary_monitor_id
            .store(primary_hmon, Ordering::Release);
        if primary_hmon != 0 {
            let _ = self.active_dock_monitor.compare_exchange(
                0,
                primary_hmon,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            let _ = self.active_focus_monitor.compare_exchange(
                0,
                primary_hmon,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        *self
            .monitor_topology
            .write()
            .unwrap_or_else(|e| e.into_inner()) = topo.clone();
        topo
    }

    /// Returns a cloned snapshot of the current [`MonitorTopology`].
    pub fn current_monitor_topology(&self) -> MonitorTopology {
        self.monitor_topology
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Configures whether multi-monitor top MenuBar WorkArea enforcement & Explorer reset guarding
    /// are enabled in this session (`false` in headless or `--keep-workarea` safe soak modes).
    #[allow(dead_code)]
    #[inline]
    pub fn set_enforce_menubar_workarea(&self, enabled: bool) {
        self.enforce_menubar_workarea
            .store(enabled, Ordering::Release);
    }

    /// Returns `true` when multi-monitor top MenuBar WorkArea enforcement is active.
    #[allow(dead_code)]
    #[inline]
    pub fn should_enforce_menubar_workarea(&self) -> bool {
        !self.is_headless
            && self.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire)
    }

    /// Mirrors the latest set of `HMONITOR` handles currently hosting TrueFullscreen windows so
    /// asynchronous WorkArea reset guards skip fullscreen displays cleanly.
    #[allow(dead_code)]
    pub fn set_fullscreen_monitors(&self, monitors: Vec<isize>) {
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&monitors);
        }
        *self
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner()) = monitors;
    }

    /// Returns the latest known fullscreen `HMONITOR` list.
    #[allow(dead_code)]
    pub fn current_fullscreen_monitors(&self) -> Vec<isize> {
        self.fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns `true` if `hmonitor` is currently recorded as hosting a TrueFullscreen window.
    #[allow(dead_code)]
    pub fn is_monitor_fullscreen(&self, hmonitor: isize) -> bool {
        if hmonitor == 0 {
            return false;
        }
        self.fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hmonitor)
    }

    /// Publishes the latest per-`HMONITOR` Gate 6 window ecology snapshot so newly created
    /// secondary MenuBars and background keep-alive paths observe consistent modes with zero
    /// synchronous Win32 window scans on the UI thread.
    #[allow(dead_code)]
    pub fn set_monitor_window_modes(&self, modes: &BTreeMap<isize, MonitorWindowMode>) {
        let mut guard = self
            .monitor_window_modes
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.clear();
        for (&hmon, &mode) in modes {
            guard.insert(hmon, mode);
        }
    }

    /// Returns the latest known [`MonitorWindowMode`] for `hmonitor` (defaults to `NormalFloating`).
    #[allow(dead_code)]
    pub fn monitor_window_mode(&self, hmonitor: isize) -> MonitorWindowMode {
        self.monitor_window_modes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hmonitor)
            .copied()
            .unwrap_or(MonitorWindowMode::NormalFloating)
    }

    /// Updates a single monitor's [`MonitorWindowMode`] and syncs `fullscreen_monitors` (used by
    /// the `>= 120 ms` coalesced single-window foreground `F11` probe without `EnumWindows`).
    #[allow(dead_code)]
    pub fn update_single_monitor_window_mode(&self, hmonitor: isize, mode: MonitorWindowMode) {
        if hmonitor == 0 {
            return;
        }
        {
            let mut guard = self
                .monitor_window_modes
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.insert(hmonitor, mode);
        }
        let mut fs = self
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if mode.is_fullscreen() {
            if !fs.contains(&hmonitor) {
                fs.push(hmonitor);
            }
        } else {
            fs.retain(|&m| m != hmonitor);
        }
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&fs);
        }
    }

    /// Configures whether native Windows taskbars (`Shell_TrayWnd` + `Shell_SecondaryTrayWnd`)
    /// should be hidden during one-shot static WorkArea setup.
    #[allow(dead_code)]
    #[inline]
    pub fn set_hide_native_taskbars(&self, enabled: bool) {
        self.hide_native_taskbars.store(enabled, Ordering::Release);
    }

    /// Records that Dock Frame 0 has presented and native Windows taskbars have been hidden.
    #[allow(dead_code)]
    #[inline]
    pub fn mark_post_frame0_handoff_done(&self) {
        self.post_frame0_handoff_done.store(true, Ordering::Release);
    }

    /// Returns `true` after Dock Frame 0 handoff has hidden native taskbars.
    #[allow(dead_code)]
    #[inline]
    pub fn is_post_frame0_handoff_done(&self) -> bool {
        self.post_frame0_handoff_done.load(Ordering::Acquire)
    }

    /// Builds `(topology_signature, menubar_hwnds_by_monitor)` once every monitor in the active
    /// [`MonitorTopology`] has a live non-zero `MenuBar` `HWND`, or `None` while secondary
    /// `MenuBar` windows are still finishing `on_created`.
    #[allow(dead_code)]
    pub fn complete_workarea_topology_snapshot(
        &self,
    ) -> Option<(WorkAreaTopologySig, Vec<(isize, isize)>)> {
        let topo = self.current_monitor_topology();
        let monitors = topo.monitors();
        if monitors.is_empty() {
            return None;
        }
        let mb_list = self.all_menubar_hwnds_with_monitors();
        let primary_mb = self.menubar_hwnd.load(Ordering::Acquire);
        let mut sig = Vec::with_capacity(monitors.len());
        let mut hwnds = Vec::with_capacity(monitors.len());

        for mon in monitors {
            if mon.hmonitor == 0 {
                if primary_mb == 0 {
                    return None;
                }
                sig.push((0, mon.metrics.monitor_rect_px(), mon.metrics.dpi, primary_mb));
                hwnds.push((0, primary_mb));
                continue;
            }
            let found_hwnd = mb_list
                .iter()
                .find_map(|&(hm, h)| (hm == mon.hmonitor && h != 0).then_some(h))
                .or_else(|| (mon.is_primary && primary_mb != 0).then_some(primary_mb))?;
            sig.push((
                mon.hmonitor,
                mon.metrics.monitor_rect_px(),
                mon.metrics.dpi,
                found_hwnd,
            ));
            hwnds.push((mon.hmonitor, found_hwnd));
        }
        sig.sort_by_key(|entry| entry.0);
        Some((sig, hwnds))
    }

    /// Registers the session-wide shutdown `stop_flag` observed by all background one-shot
    /// WorkArea initialization runs (including secondary `MenuBar` `on_created` and `WM_DISPLAYCHANGE`).
    #[allow(dead_code)]
    pub fn set_workarea_stop_flag(&self, flag: Arc<AtomicBool>) {
        *self
            .workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(flag);
    }

    /// Returns the registered session-wide WorkArea `stop_flag`, if any.
    #[allow(dead_code)]
    pub fn workarea_stop_flag(&self) -> Option<Arc<AtomicBool>> {
        self.workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Signals shutdown to any active `shell-app-workarea-setup-once` thread, disables further
    /// WorkArea setup scheduling, and joins the worker before Explorer restoration runs.
    #[allow(dead_code)]
    pub fn stop_and_join_workarea_setup(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.enforce_menubar_workarea.store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        let handle_opt = self
            .workarea_setup_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle_opt
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }

    /// Runs [`shell_win32::setup_monitor_workareas_once`] asynchronously **at most once** per
    /// distinct display topology `(hmonitor, rc_monitor, dpi, menubar_hwnd)` signature (startup
    /// init, `WM_DISPLAYCHANGE`, `WM_DPICHANGED`). No-ops with 0 syscalls when topology is unchanged.
    #[allow(dead_code)]
    pub fn request_workarea_setup_for_topology_if_changed(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
    ) {
        self.request_workarea_setup_with_runner(
            stop_flag,
            false,
            shell_win32::setup_monitor_workareas_once,
        );
    }

    #[allow(dead_code)]
    pub(crate) fn request_workarea_setup_with_runner<R>(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
        allow_headless_for_test: bool,
        runner: R,
    ) where
        R: Fn(
                u64,
                &[(isize, isize)],
                u32,
                bool,
                Option<&AtomicBool>,
            ) -> shell_win32::SetupMonitorWorkAreasReport
            + Send
            + Sync
            + 'static,
    {
        let enforce_ok = (allow_headless_for_test || !self.is_headless)
            && self.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire);
        if !enforce_ok || !self.is_post_frame0_handoff_done() {
            return;
        }
        if let Some(ref caller_flag) = stop_flag {
            if caller_flag.load(Ordering::Acquire) {
                return;
            }
            let mut slot = self
                .workarea_stop_flag
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(Arc::clone(caller_flag));
            }
        }
        let Some((sig, _)) = self.complete_workarea_topology_snapshot() else {
            return;
        };
        {
            let prev = self
                .last_applied_workarea_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if prev.as_ref() == Some(&sig) {
                return;
            }
        }

        self.workarea_setup_dirty.store(true, Ordering::SeqCst);
        if self
            .workarea_setup_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let mut thread_slot = self
            .workarea_setup_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shell_quitting.load(Ordering::SeqCst)
            || !self.enforce_menubar_workarea.load(Ordering::SeqCst)
        {
            self.workarea_setup_in_flight.store(false, Ordering::SeqCst);
            return;
        }
        if let Some(prev_handle) = thread_slot.take()
            && prev_handle.is_finished()
            && prev_handle.thread().id() != std::thread::current().id()
        {
            let _ = prev_handle.join();
        }

        let rt = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("shell-app-workarea-setup-once".into())
            .spawn(move || {
                struct InFlightReset<'a>(&'a ShellRuntime);
                impl Drop for InFlightReset<'_> {
                    fn drop(&mut self) {
                        self.0
                            .workarea_setup_in_flight
                            .store(false, Ordering::SeqCst);
                    }
                }
                let in_flight_guard = InFlightReset(&rt);

                loop {
                    while rt.workarea_setup_dirty.swap(false, Ordering::SeqCst) {
                        let eff_stop = stop_flag
                            .clone()
                            .or_else(|| rt.workarea_stop_flag())
                            .unwrap_or_else(|| Arc::clone(&rt.shell_quitting));
                        if rt.shell_quitting.load(Ordering::Acquire)
                            || eff_stop.load(Ordering::Acquire)
                        {
                            return;
                        }
                        let Some((cur_sig, mb_hwnds)) = rt.complete_workarea_topology_snapshot()
                        else {
                            break;
                        };
                        let prev_sig_opt = {
                            let mut guard = rt
                                .last_applied_workarea_sig
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref() == Some(&cur_sig) {
                                continue;
                            }
                            guard.replace(cur_sig.clone())
                        };
                        let epoch = rt.workarea_topology_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                        let hide_trays = rt.hide_native_taskbars.load(Ordering::Acquire);
                        let rep = runner(
                            epoch,
                            &mb_hwnds,
                            shell_win32::DEFAULT_MENUBAR_HEIGHT_DIP,
                            hide_trays,
                            Some(eff_stop.as_ref()),
                        );
                        if rep.aborted {
                            let mut guard = rt
                                .last_applied_workarea_sig
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref() == Some(&cur_sig) {
                                *guard = prev_sig_opt;
                            }
                        }
                        shell_win32::log_info(format!(
                            "setup_monitor_workareas_once epoch={} aborted={} appbars={} fallback_spi={} zoomed_aligned={} floating_aligned={}",
                            rep.topology_epoch,
                            rep.aborted,
                            rep.registered_appbars,
                            rep.fallback_spi_monitors,
                            rep.realigned_zoomed_windows,
                            rep.realigned_floating_windows
                        ));
                        if !rep.aborted {
                            // Trigger a single clean read-only window-mode refresh so any monitor
                            // temporarily misclassified during Frame-0 boot before Step 4 realigned
                            // pre-existing maximized windows immediately returns to normal mode.
                            rt.mark_window_event_dirty();
                        }
                    }

                    // Release `workarea_setup_in_flight`, then re-check `workarea_setup_dirty`
                    // under `SeqCst` so a concurrent `WM_DISPLAYCHANGE` arriving between `swap(false)`
                    // and `store(false)` can NEVER lose its wakeup!
                    rt.workarea_setup_in_flight.store(false, Ordering::SeqCst);
                    if !rt.workarea_setup_dirty.load(Ordering::SeqCst)
                        || rt.shell_quitting.load(Ordering::SeqCst)
                    {
                        std::mem::forget(in_flight_guard);
                        break;
                    }
                    if rt
                        .workarea_setup_in_flight
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        std::mem::forget(in_flight_guard);
                        break;
                    }
                }
            });

        match spawned {
            Ok(handle) => {
                *thread_slot = Some(handle);
            }
            Err(_) => {
                self.workarea_setup_in_flight.store(false, Ordering::SeqCst);
            }
        }
    }

    /// Records the primary MenuBar's raw mouse `ΣΔy` atomic accumulator handle.
    #[allow(dead_code)]
    pub fn set_raw_mouse_dy_handle(&self, handle: Option<Arc<AtomicI32>>) {
        *self
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Atomically drains accumulated downward/upward raw mouse delta (pixels) since the previous tick.
    pub fn take_raw_mouse_dy_px(&self) -> i32 {
        let guard = self
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map_or(0, |counter| counter.swap(0, Ordering::AcqRel))
    }

    /// Records the primary MenuBar's `MOUSE_MOVE_ABSOLUTE` flag handle from `WM_INPUT`.
    #[allow(dead_code)]
    pub fn set_raw_mouse_abs_handle(&self, handle: Option<Arc<AtomicBool>>) {
        *self
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns `true` when the latest `WM_INPUT` pointer packet reported `MOUSE_MOVE_ABSOLUTE`.
    pub fn raw_mouse_is_absolute(&self) -> bool {
        let guard = self
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    /// Atomically replaces the primary display's live layout on `WM_DPICHANGED` / `WM_DISPLAYCHANGE`.
    /// When the singleton Dock is currently hosted on the primary monitor, also updates `active_dock_layout`.
    pub fn update_layout(&self, layout: ShellWindowLayout) {
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if active_dock == 0 || active_dock == primary_id {
            self.publish_dock_pill_height_dip(layout.current_dock_pill_height_dip());
            *self
                .active_dock_layout
                .write()
                .unwrap_or_else(|e| e.into_inner()) = layout;
        }
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
    }

    /// Updates `active_dock_monitor` and its layout after cross-monitor migration or DPI resize.
    /// Keeps primary `layout` synchronized when `target_hmonitor` is the primary display so
    /// single-monitor callers stay consistent.
    pub fn update_active_dock_layout(
        &self,
        target_hmonitor: isize,
        next_layout: ShellWindowLayout,
    ) {
        self.active_dock_monitor
            .store(target_hmonitor, Ordering::Release);
        self.publish_dock_pill_height_dip(next_layout.current_dock_pill_height_dip());
        self.publish_dock_window_pos(next_layout.dock_pos_px);
        *self
            .active_dock_layout
            .write()
            .unwrap_or_else(|e| e.into_inner()) = next_layout;
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if target_hmonitor == 0 || target_hmonitor == primary_id {
            *self.layout.write().unwrap_or_else(|e| e.into_inner()) = next_layout;
        }
    }

    /// Publishes the active resting Dock pill height in DIPs (`64.0` when `effective_icon_dip == 44.0`).
    #[inline]
    pub fn publish_dock_pill_height_dip(&self, pill_height_dip: f32) {
        if pill_height_dip.is_finite() && pill_height_dip > 0.0 {
            self.dock_pill_height_dip_bits
                .store(pill_height_dip.to_bits(), Ordering::Release);
        }
    }

    /// Returns the active resting Dock pill height in DIPs (`64.0` when unshrunk at `44.0 DIP`,
    /// shrinking dynamically under auto-shrink).
    #[inline]
    pub fn current_dock_pill_height_dip(&self) -> f32 {
        let published = f32::from_bits(self.dock_pill_height_dip_bits.load(Ordering::Acquire));
        if published.is_finite() && published > 0.0 {
            published
        } else {
            let layout_h = self.current_dock_layout().current_dock_pill_height_dip();
            if layout_h.is_finite() && layout_h > 0.0 {
                layout_h
            } else {
                DOCK_PILL_HEIGHT_DIP
            }
        }
    }

    /// Returns the top Y coordinate (monitor-relative DIPs) of the active resting Dock pill,
    /// used as `dock_top_y_dip` for `PopoverAnchor::AboveDock`.
    #[inline]
    pub fn current_dock_top_y_dip(&self) -> f32 {
        let layout = self.current_dock_layout();
        (layout.monitor_height_dip() - self.current_dock_pill_height_dip() - DOCK_BOTTOM_MARGIN_DIP)
            .max(0.0)
    }

    /// Computes dynamic usable desktop rect for the primary monitor layout using the live
    /// (possibly auto-shrunk) [`Self::current_dock_pill_height_dip`] and `dock_auto_hide_enabled`.
    /// Deducts Dock reserve ONLY when the singleton Dock currently resides on the primary monitor.
    #[allow(dead_code)]
    pub fn usable_desktop_rect(&self) -> RECT {
        let layout = self.current_layout();
        let mon = layout.monitor_bounds_px();
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        let dock_on_primary = active_dock == 0 || active_dock == primary_id;
        let dock_reserve_px =
            dock_resting_reserve_px_for_pill_height(self.current_dock_pill_height_dip(), layout.scale);
        win32_usable_desktop_rect(
            RECT {
                left: mon.left,
                top: mon.top,
                right: mon.right,
                bottom: mon.bottom,
            },
            layout.menubar_height_px(),
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire) || !dock_on_primary,
        )
    }

    /// Computes dynamic usable desktop rect for `desc`, deducting MenuBar on every monitor and
    /// resting Dock reserve ONLY when `desc.hmonitor == active_dock_monitor`.
    #[allow(dead_code)]
    pub fn usable_desktop_rect_for_monitor(&self, desc: &DisplayDescriptor) -> ScreenRectPx {
        let scale = f64::from(desc.metrics.scale).max(0.5);
        let menubar_h = menubar_height_px_for_scale(scale);
        let dock_reserve_px =
            dock_resting_reserve_px_for_pill_height(self.current_dock_pill_height_dip(), scale);
        let raw_active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let effective_active_dock = if raw_active_dock == 0 && desc.is_primary {
            desc.hmonitor
        } else {
            raw_active_dock
        };
        let mon_rc = RECT {
            left: desc.metrics.origin_phys.0,
            top: desc.metrics.origin_phys.1,
            right: desc.metrics.origin_phys.0 + desc.metrics.size_phys.0,
            bottom: desc.metrics.origin_phys.1 + desc.metrics.size_phys.1,
        };
        let usable = win32_usable_desktop_rect_for_monitor(
            desc.hmonitor,
            mon_rc,
            effective_active_dock,
            menubar_h,
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire),
        );
        ScreenRectPx::new(usable.left, usable.top, usable.right, usable.bottom)
    }


    #[inline]
    pub fn separate_spaces_enabled(&self) -> bool {
        self.separate_spaces.load(Ordering::Acquire)
    }

    /// Toggles macOS "Displays have separate Spaces" cross-monitor bottom-edge Dock migration,
    /// persists to `settings.json`, and schedules multi-monitor reconciliation.
    pub fn set_separate_spaces_enabled(&self, enabled: bool) {
        self.separate_spaces.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_separate_spaces(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_separate_spaces failed: {err}");
        }
        self.record_self_settings_write();
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Returns the configured [`DockEdge`] screen anchor (`Bottom`, `Left`, or `Right`).
    pub fn dock_position(&self) -> DockEdge {
        *self
            .dock_position
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Updates [`DockEdge`], persists to `settings.json`, and triggers display reconciliation.
    #[allow(dead_code)]
    pub fn set_dock_position(&self, edge: DockEdge) {
        *self
            .dock_position
            .write()
            .unwrap_or_else(|e| e.into_inner()) = edge;
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_position(edge)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_position failed: {err}");
        }
        self.record_self_settings_write();
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Schedules a `400 ms` debounced multi-monitor MenuBar / topology reconciliation on the STA UI thread.
    #[allow(dead_code)]
    pub fn schedule_multi_monitor_reconcile(&self) {
        self.schedule_multi_monitor_reconcile_at(monotonic_now_ms());
    }

    /// Deterministic timestamped variant of [`Self::schedule_multi_monitor_reconcile`].
    pub fn schedule_multi_monitor_reconcile_at(&self, now_ms: u64) {
        let due = now_ms
            .saturating_add(crate::multi_monitor::MULTI_MONITOR_RECONCILE_DEBOUNCE_MS)
            .max(1);
        self.multi_monitor_reconcile_due_ms
            .store(due, Ordering::Release);
        self.dock_handle.wake();
        self.wake_dock_surface();
    }

    /// Schedules an immediate multi-monitor reconciliation on the STA UI thread.
    pub fn schedule_multi_monitor_reconcile_immediate(&self) {
        self.multi_monitor_reconcile_due_ms
            .store(1, Ordering::Release);
        self.dock_handle.wake();
        self.wake_dock_surface();
    }

    /// Returns `true` when multi-monitor reconciliation is pending or due.
    #[allow(dead_code)]
    #[inline]
    pub fn has_pending_multi_monitor_reconcile(&self) -> bool {
        self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire) != 0
    }

    /// Non-consuming check returning `true` once a scheduled multi-monitor reconciliation deadline
    /// has elapsed at `now_ms`.
    #[allow(dead_code)]
    #[inline]
    pub fn has_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire);
        due != 0 && now_ms >= due
    }

    /// Atomically consumes a due multi-monitor reconciliation deadline at `now_ms`.
    #[allow(dead_code)]
    pub fn take_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire);
        if due == 0 || now_ms < due {
            return false;
        }
        self.multi_monitor_reconcile_due_ms
            .compare_exchange(due, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Registers a non-primary `MenuBar`'s `AppHandle<MenuBarState>`, wakeup hook, and HWND.
    #[allow(dead_code)]
    pub fn register_secondary_menubar_handle(
        &self,
        hmonitor: isize,
        handle: AppHandle<MenuBarState>,
        wake: SurfaceWakeFn,
        hwnd: isize,
    ) {
        self.secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hmonitor, (handle, wake, hwnd));
    }

    /// Updates the live HWND associated with an already-registered secondary `MenuBar`.
    #[allow(dead_code)]
    pub fn set_secondary_menubar_hwnd(&self, hmonitor: isize, hwnd: isize) {
        if let Some(entry) = self
            .secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&hmonitor)
        {
            entry.2 = hwnd;
        }
    }

    /// Unregisters a torn-down non-primary `MenuBar` handle.
    #[allow(dead_code)]
    pub fn unregister_secondary_menubar_handle(&self, hmonitor: isize) {
        self.secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hmonitor);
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

    pub(super) fn snapshot_secondary_menubar_handles(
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
