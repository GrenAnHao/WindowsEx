//! Per-monitor work-area enforcement, dynamic usable desktop rect calculation, and
//! asynchronous one-shot topology work-area setup runner.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_win32::{
    DisplayDescriptor, ScreenRectPx, WorkAreaReservationPolicy,
    usable_desktop_rect as win32_usable_desktop_rect,
    usable_desktop_rect_for_monitor as win32_usable_desktop_rect_for_monitor,
};
use windows::Win32::Foundation::RECT;

use crate::layout::{dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale};
use crate::state::runtime::ShellRuntime;

type MonitorWorkAreaSnapshot = (isize, (i32, i32, i32, i32), u32, isize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkAreaTopologySig {
    monitors: Vec<MonitorWorkAreaSnapshot>,
    reserve_top_menubar: bool,
    reserve_bottom_dock: bool,
    dock_monitor_hmon: isize,
    dock_reserve_px: i32,
}

enum WorkareaPassControl {
    Continue,
    Break,
    AbortThread,
}

fn run_workarea_setup_pass<R>(
    rt: &ShellRuntime,
    stop_flag: &Option<Arc<AtomicBool>>,
    runner: &R,
) -> WorkareaPassControl
where
    R: Fn(
        u64,
        &[(isize, isize)],
        WorkAreaReservationPolicy,
        Option<&AtomicBool>,
    ) -> shell_win32::SetupMonitorWorkAreasReport,
{
    let eff_stop = stop_flag
        .clone()
        .or_else(|| rt.workarea_stop_flag())
        .unwrap_or_else(|| Arc::clone(&rt.shell_quitting));
    if rt.shell_quitting.load(Ordering::Acquire) || eff_stop.load(Ordering::Acquire) {
        return WorkareaPassControl::AbortThread;
    }
    let Some((cur_sig, mb_hwnds)) = rt.complete_workarea_topology_snapshot() else {
        return WorkareaPassControl::Break;
    };
    let prev_sig_opt = {
        let mut guard = rt
            .workarea_state
            .last_applied_workarea_sig
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() == Some(&cur_sig) {
            return WorkareaPassControl::Continue;
        }
        guard.replace(cur_sig.clone())
    };
    let epoch = rt
        .workarea_state
        .workarea_topology_epoch
        .fetch_add(1, Ordering::AcqRel)
        + 1;
    let policy = rt.current_workarea_policy();
    let rep = runner(epoch, &mb_hwnds, policy, Some(eff_stop.as_ref()));
    if rep.aborted {
        let mut guard = rt
            .workarea_state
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
    WorkareaPassControl::Continue
}

impl ShellRuntime {
    /// Configures whether multi-monitor top MenuBar WorkArea enforcement & Explorer reset guarding
    /// are enabled in this session (`false` in headless or `--keep-workarea` safe soak modes).
    #[allow(dead_code)]
    #[inline]
    pub fn set_enforce_menubar_workarea(&self, enabled: bool) {
        self.workarea_state
            .enforce_menubar_workarea
            .store(enabled, Ordering::Release);
    }

    /// Returns whether the top MenuBar reserves OS WorkArea across displays (`true` default).
    #[inline]
    pub fn reserve_menubar_workarea(&self) -> bool {
        self.workarea_state
            .reserve_menubar_workarea
            .load(Ordering::Acquire)
    }

    /// Updates top MenuBar WorkArea reservation, persists to settings, and reapplies WorkArea live.
    pub fn set_reserve_menubar_workarea(&self, enabled: bool) {
        let prev = self
            .workarea_state
            .reserve_menubar_workarea
            .swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("reserve_menubar_workarea", |store| {
            store.set_reserve_menubar_workarea(enabled)
        });
        if prev != enabled {
            self.request_workarea_setup_if_active();
        }
    }

    /// Returns whether a permanently visible bottom Dock reserves OS WorkArea (`false` default;
    /// always yields `false` in effective policy when `dock_auto_hide_enabled == true`).
    #[inline]
    pub fn reserve_dock_workarea(&self) -> bool {
        self.workarea_state
            .reserve_dock_workarea
            .load(Ordering::Acquire)
    }

    /// Updates bottom Dock WorkArea reservation, persists to settings, and reapplies WorkArea live.
    pub fn set_reserve_dock_workarea(&self, enabled: bool) {
        let prev = self
            .workarea_state
            .reserve_dock_workarea
            .swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation("reserve_dock_workarea", |store| {
            store.set_reserve_dock_workarea(enabled)
        });
        if prev != enabled {
            self.request_workarea_setup_if_active();
        }
    }

    /// Computes the live [`WorkAreaReservationPolicy`], guaranteeing `reserve_bottom_dock == false`
    /// and `dock_reserve_px == 0` whenever the Dock is hidden (`dock_auto_hide_enabled == true`).
    pub fn current_workarea_policy(&self) -> WorkAreaReservationPolicy {
        let reserve_top = self.reserve_menubar_workarea();
        let dock_hidden = self.dock_auto_hide_enabled.load(Ordering::Acquire);
        let reserve_bottom = self.reserve_dock_workarea() && !dock_hidden;
        let dock_layout = self.current_dock_layout();
        let dock_reserve_px = if reserve_bottom {
            dock_resting_reserve_px_for_pill_height(
                self.current_dock_pill_height_dip(),
                dock_layout.scale,
            )
        } else {
            0
        };
        WorkAreaReservationPolicy {
            reserve_top_menubar: reserve_top,
            menubar_height_dip: shell_win32::DEFAULT_MENUBAR_HEIGHT_DIP,
            reserve_bottom_dock: reserve_bottom,
            dock_monitor_hmon: self.active_dock_monitor.load(Ordering::Acquire),
            dock_reserve_px,
            hide_native_taskbars: self
                .workarea_state
                .hide_native_taskbars
                .load(Ordering::Acquire),
        }
    }

    /// Returns `true` when multi-monitor top MenuBar WorkArea enforcement is active.
    #[allow(dead_code)]
    #[inline]
    pub fn should_enforce_menubar_workarea(&self) -> bool {
        !self.is_headless
            && self
                .workarea_state
                .enforce_menubar_workarea
                .load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire)
    }

    /// Configures whether native Windows taskbars (`Shell_TrayWnd` + `Shell_SecondaryTrayWnd`)
    /// should be hidden during one-shot static WorkArea setup.
    #[allow(dead_code)]
    #[inline]
    pub fn set_hide_native_taskbars(&self, enabled: bool) {
        self.workarea_state
            .hide_native_taskbars
            .store(enabled, Ordering::Release);
    }

    /// Records that Dock Frame 0 has presented and native Windows taskbars have been hidden.
    #[allow(dead_code)]
    #[inline]
    pub fn mark_post_frame0_handoff_done(&self) {
        self.workarea_state
            .post_frame0_handoff_done
            .store(true, Ordering::Release);
    }

    /// Returns `true` after Dock Frame 0 handoff has hidden native taskbars.
    #[allow(dead_code)]
    #[inline]
    pub fn is_post_frame0_handoff_done(&self) -> bool {
        self.workarea_state
            .post_frame0_handoff_done
            .load(Ordering::Acquire)
    }

    /// Builds `(topology_signature, menubar_hwnds_by_monitor)` once every monitor in the active
    /// [`MonitorTopology`] has a live non-zero `MenuBar` `HWND`, or `None` while secondary
    /// `MenuBar` windows are still finishing `on_created`.
    #[allow(dead_code)]
    pub fn complete_workarea_topology_snapshot(
        &self,
    ) -> Option<(WorkAreaTopologySig, Vec<(isize, isize)>)> {
        let topo = self.current_monitor_topology();
        let monitors_list = topo.monitors();
        if monitors_list.is_empty() {
            return None;
        }
        let mb_list = self.all_menubar_hwnds_with_monitors();
        let primary_mb = self.menubar_hwnd.load(Ordering::Acquire);
        let mut monitors = Vec::with_capacity(monitors_list.len());
        let mut hwnds = Vec::with_capacity(monitors_list.len());

        for mon in monitors_list {
            if mon.hmonitor == 0 {
                if primary_mb == 0 {
                    return None;
                }
                monitors.push((0, mon.metrics.monitor_rect_px(), mon.metrics.dpi, primary_mb));
                hwnds.push((0, primary_mb));
                continue;
            }
            let found_hwnd = mb_list
                .iter()
                .find_map(|&(hm, h)| (hm == mon.hmonitor && h != 0).then_some(h))
                .or_else(|| (mon.is_primary && primary_mb != 0).then_some(primary_mb))?;
            monitors.push((
                mon.hmonitor,
                mon.metrics.monitor_rect_px(),
                mon.metrics.dpi,
                found_hwnd,
            ));
            hwnds.push((mon.hmonitor, found_hwnd));
        }
        monitors.sort_by_key(|entry| entry.0);
        let policy = self.current_workarea_policy();
        let sig = WorkAreaTopologySig {
            monitors,
            reserve_top_menubar: policy.reserve_top_menubar,
            reserve_bottom_dock: policy.reserve_bottom_dock,
            dock_monitor_hmon: policy.dock_monitor_hmon,
            dock_reserve_px: policy.dock_reserve_px,
        };
        Some((sig, hwnds))
    }

    /// Registers the session-wide shutdown `stop_flag` observed by all background one-shot
    /// WorkArea initialization runs (including secondary `MenuBar` `on_created` and `WM_DISPLAYCHANGE`).
    #[allow(dead_code)]
    pub fn set_workarea_stop_flag(&self, flag: Arc<AtomicBool>) {
        *self
            .workarea_state
            .workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(flag);
    }

    /// Returns the registered session-wide WorkArea `stop_flag`, if any.
    #[allow(dead_code)]
    pub fn workarea_stop_flag(&self) -> Option<Arc<AtomicBool>> {
        self.workarea_state
            .workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Signals shutdown to any active `shell-app-workarea-setup-once` thread, disables further
    /// WorkArea setup scheduling, and joins the worker before Explorer restoration runs.
    #[allow(dead_code)]
    pub fn stop_and_join_workarea_setup(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.workarea_state
            .enforce_menubar_workarea
            .store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        let handle_opt = self
            .workarea_state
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

    /// Stores a `Weak<ShellRuntime>` so `&self` preference mutators can asynchronously
    /// re-apply OS WorkArea whenever toggles change at runtime.
    pub fn register_workarea_runtime_weak(self: &Arc<Self>) {
        if let Ok(mut guard) = self.workarea_state.runtime_weak.lock() {
            *guard = Some(Arc::downgrade(self));
        }
    }

    /// Re-runs WorkArea setup when a live `Arc<ShellRuntime>` is registered and enforcement is active.
    pub fn request_workarea_setup_if_active(&self) {
        let weak_opt = self
            .workarea_state
            .runtime_weak
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if let Some(weak) = weak_opt
            && let Some(rt) = weak.upgrade()
        {
            rt.request_workarea_setup_for_topology_if_changed(None);
        }
    }

    /// Runs [`shell_win32::setup_monitor_workareas_once_with_policy`] asynchronously **at most once**
    /// per distinct display topology & WorkArea reservation signature. No-ops with 0 syscalls when unchanged.
    #[allow(dead_code)]
    pub fn request_workarea_setup_for_topology_if_changed(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
    ) {
        self.request_workarea_setup_with_policy_runner(
            stop_flag,
            false,
            shell_win32::setup_monitor_workareas_once_with_policy,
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
        self.request_workarea_setup_with_policy_runner(
            stop_flag,
            allow_headless_for_test,
            move |epoch, mb_hwnds, policy, stop_opt| {
                runner(
                    epoch,
                    mb_hwnds,
                    policy.menubar_height_dip,
                    policy.hide_native_taskbars,
                    stop_opt,
                )
            },
        );
    }

    #[allow(dead_code)]
    pub(crate) fn request_workarea_setup_with_policy_runner<R>(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
        allow_headless_for_test: bool,
        runner: R,
    ) where
        R: Fn(
                u64,
                &[(isize, isize)],
                WorkAreaReservationPolicy,
                Option<&AtomicBool>,
            ) -> shell_win32::SetupMonitorWorkAreasReport
            + Send
            + Sync
            + 'static,
    {
        self.register_workarea_runtime_weak();
        let enforce_ok = (allow_headless_for_test || !self.is_headless)
            && self
                .workarea_state
                .enforce_menubar_workarea
                .load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire);
        if !enforce_ok || !self.is_post_frame0_handoff_done() {
            return;
        }
        if let Some(ref caller_flag) = stop_flag {
            if caller_flag.load(Ordering::Acquire) {
                return;
            }
            let mut slot = self
                .workarea_state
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
                .workarea_state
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
            .workarea_state
            .workarea_setup_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shell_quitting.load(Ordering::SeqCst)
            || !self
                .workarea_state
                .enforce_menubar_workarea
                .load(Ordering::SeqCst)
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
                        match run_workarea_setup_pass(&rt, &stop_flag, &runner) {
                            WorkareaPassControl::Continue => continue,
                            WorkareaPassControl::Break => break,
                            WorkareaPassControl::AbortThread => return,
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
        let menubar_h = if self.reserve_menubar_workarea() {
            layout.menubar_height_px()
        } else {
            0
        };
        win32_usable_desktop_rect(
            RECT {
                left: mon.left,
                top: mon.top,
                right: mon.right,
                bottom: mon.bottom,
            },
            menubar_h,
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire) || !dock_on_primary,
        )
    }

    /// Computes dynamic usable desktop rect for `desc`, deducting MenuBar on every monitor and
    /// resting Dock reserve ONLY when `desc.hmonitor == active_dock_monitor`.
    #[allow(dead_code)]
    pub fn usable_desktop_rect_for_monitor(&self, desc: &DisplayDescriptor) -> ScreenRectPx {
        let scale = f64::from(desc.metrics.scale).max(0.5);
        let menubar_h = if self.reserve_menubar_workarea() {
            menubar_height_px_for_scale(scale)
        } else {
            0
        };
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
}
