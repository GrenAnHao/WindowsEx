//! Per-monitor WorkArea policy state, usable desktop rect calculation, and
//! asynchronous one-shot pure-kernel `SPI_SETWORKAREA` setup runner.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, Ordering};

use shell_win32::{
    DisplayDescriptor, ScreenRectPx, SetupMonitorWorkAreasReport, ShellSettingsStore,
    WorkAreaReservationPolicy, usable_desktop_rect as win32_usable_desktop_rect,
    usable_desktop_rect_for_monitor as win32_usable_desktop_rect_for_monitor,
};
use windows::Win32::Foundation::RECT;

use crate::layout::{dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale};
use crate::state::runtime::ShellRuntime;

type MonitorWorkAreaSnapshot = (isize, (i32, i32, i32, i32), u32, isize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkAreaTopologySig {
    monitors: Vec<MonitorWorkAreaSnapshot>,
    policy: WorkAreaReservationPolicy,
}

#[inline]
fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn run_workarea_setup_pass<R>(
    rt: &ShellRuntime,
    stop_flag: &Option<Arc<AtomicBool>>,
    runner: &R,
) -> ControlFlow<bool>
where
    R: Fn(u64, &[(isize, isize)], WorkAreaReservationPolicy, Option<&AtomicBool>) -> SetupMonitorWorkAreasReport,
{
    let eff_stop = stop_flag
        .clone()
        .or_else(|| rt.workarea_stop_flag())
        .unwrap_or_else(|| Arc::clone(&rt.shell_quitting));
    if rt.shell_quitting.load(Ordering::Acquire) || eff_stop.load(Ordering::Acquire) {
        return ControlFlow::Break(true);
    }
    let Some((cur_sig, mb_hwnds)) = rt.complete_workarea_topology_snapshot() else {
        return ControlFlow::Break(false);
    };
    let prev_sig_opt = {
        let mut guard = lock_or_recover(&rt.workarea_state.last_applied_workarea_sig);
        if guard.as_ref() == Some(&cur_sig) {
            return ControlFlow::Continue(());
        }
        guard.replace(cur_sig.clone())
    };
    let epoch = rt.workarea_state.workarea_topology_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    let rep = runner(epoch, &mb_hwnds, cur_sig.policy, Some(eff_stop.as_ref()));
    if rep.aborted {
        let mut guard = lock_or_recover(&rt.workarea_state.last_applied_workarea_sig);
        if guard.as_ref() == Some(&cur_sig) {
            *guard = prev_sig_opt;
        }
    } else {
        rt.mark_window_event_dirty();
    }
    shell_win32::log_event(
        "workarea",
        format!(
            "epoch={} aborted={} applied_spi={} reserve_top={} reserve_bottom={} dock_hmon=0x{:x} dock_px={} zoomed_aligned={} floating_aligned={}",
            rep.topology_epoch,
            rep.aborted,
            rep.applied_spi_monitors,
            cur_sig.policy.reserve_top_menubar,
            cur_sig.policy.reserve_bottom_dock,
            cur_sig.policy.dock_monitor_hmon,
            cur_sig.policy.dock_reserve_px,
            rep.realigned_zoomed_windows,
            rep.realigned_floating_windows
        ),
    );
    ControlFlow::Continue(())
}

fn run_workarea_worker_loop<R>(rt: &Arc<ShellRuntime>, stop_flag: &Option<Arc<AtomicBool>>, runner: &R)
where
    R: Fn(u64, &[(isize, isize)], WorkAreaReservationPolicy, Option<&AtomicBool>) -> SetupMonitorWorkAreasReport,
{
    struct InFlightReset<'a>(&'a ShellRuntime);
    impl Drop for InFlightReset<'_> {
        fn drop(&mut self) {
            self.0.workarea_setup_in_flight.store(false, Ordering::SeqCst);
        }
    }
    let in_flight_guard = InFlightReset(rt);

    loop {
        while rt.workarea_setup_dirty.swap(false, Ordering::SeqCst) {
            if let ControlFlow::Break(abort_thread) = run_workarea_setup_pass(rt, stop_flag, runner) {
                if abort_thread { return; }
                break;
            }
        }
        rt.workarea_setup_in_flight.store(false, Ordering::SeqCst);
        if !rt.workarea_setup_dirty.load(Ordering::SeqCst) || rt.shell_quitting.load(Ordering::SeqCst) {
            std::mem::forget(in_flight_guard);
            break;
        }
        if rt.workarea_setup_in_flight.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            std::mem::forget(in_flight_guard);
            break;
        }
    }
}

impl ShellRuntime {
    fn update_reserve_setting(
        &self,
        field: &AtomicBool,
        label: &'static str,
        enabled: bool,
        mutate: impl FnOnce(&mut ShellSettingsStore) -> shell_win32::Result<()>,
    ) {
        let prev = field.swap(enabled, Ordering::AcqRel);
        let _ = self.persist_settings_mutation(label, mutate);
        if prev != enabled {
            shell_win32::log_event("settings", format!("{label}={enabled}"));
            self.request_workarea_setup_if_active();
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn set_enforce_menubar_workarea(&self, enabled: bool) {
        self.workarea_state.enforce_menubar_workarea.store(enabled, Ordering::Release);
    }

    #[inline]
    pub fn reserve_menubar_workarea(&self) -> bool {
        self.workarea_state.reserve_menubar_workarea.load(Ordering::Acquire)
    }

    pub fn set_reserve_menubar_workarea(&self, enabled: bool) {
        self.update_reserve_setting(&self.workarea_state.reserve_menubar_workarea, "reserve_menubar_workarea", enabled, |s| {
            s.set_reserve_menubar_workarea(enabled)
        });
    }

    #[inline]
    pub fn reserve_dock_workarea(&self) -> bool {
        self.workarea_state.reserve_dock_workarea.load(Ordering::Acquire)
    }

    pub fn set_reserve_dock_workarea(&self, enabled: bool) {
        let prev = self.reserve_dock_workarea();
        self.update_reserve_setting(&self.workarea_state.reserve_dock_workarea, "reserve_dock_workarea", enabled, |s| {
            s.set_reserve_dock_workarea(enabled)
        });
        if prev != enabled {
            self.notify_autohide_poller();
        }
    }

    pub fn current_workarea_policy(&self) -> WorkAreaReservationPolicy {
        let dock_hidden = self.dock_auto_hide_enabled.load(Ordering::Acquire);
        let reserve_bottom_dock = self.reserve_dock_workarea() && !dock_hidden;
        let (dock_monitor_hmon, dock_reserve_px) = if reserve_bottom_dock {
            let dock_layout = self.current_dock_layout();
            (
                self.active_dock_monitor.load(Ordering::Acquire),
                dock_layout.dock_resting_bar_height_px(),
            )
        } else {
            (0, 0)
        };
        WorkAreaReservationPolicy {
            reserve_top_menubar: self.reserve_menubar_workarea(),
            menubar_height_dip: shell_win32::DEFAULT_MENUBAR_HEIGHT_DIP,
            reserve_bottom_dock,
            dock_monitor_hmon,
            dock_reserve_px,
            hide_native_taskbars: self.workarea_state.hide_native_taskbars.load(Ordering::Acquire),
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn should_enforce_menubar_workarea(&self) -> bool {
        !self.is_headless
            && self.workarea_state.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn set_hide_native_taskbars(&self, enabled: bool) {
        self.workarea_state.hide_native_taskbars.store(enabled, Ordering::Release);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn mark_post_frame0_handoff_done(&self) {
        self.workarea_state.post_frame0_handoff_done.store(true, Ordering::Release);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_post_frame0_handoff_done(&self) -> bool {
        self.workarea_state.post_frame0_handoff_done.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn complete_workarea_topology_snapshot(&self) -> Option<(WorkAreaTopologySig, Vec<(isize, isize)>)> {
        let topo = self.current_monitor_topology();
        let monitors_list = topo.monitors();
        if monitors_list.is_empty() {
            return None;
        }
        let mb_list = self.all_menubar_hwnds_with_monitors();
        let primary_mb = self.menubar_hwnd.load(Ordering::Acquire);
        let (mut monitors, mut hwnds) = (Vec::with_capacity(monitors_list.len()), Vec::with_capacity(monitors_list.len()));

        for mon in monitors_list {
            let found_hwnd = mb_list
                .iter()
                .find_map(|&(hm, h)| (hm == mon.hmonitor && h != 0).then_some(h))
                .or_else(|| ((mon.hmonitor == 0 || mon.is_primary) && primary_mb != 0).then_some(primary_mb))?;
            monitors.push((mon.hmonitor, mon.metrics.monitor_rect_px(), mon.metrics.dpi, found_hwnd));
            hwnds.push((mon.hmonitor, found_hwnd));
        }
        monitors.sort_by_key(|entry| entry.0);
        Some((WorkAreaTopologySig { monitors, policy: self.current_workarea_policy() }, hwnds))
    }

    #[allow(dead_code)]
    pub fn set_workarea_stop_flag(&self, flag: Arc<AtomicBool>) {
        *lock_or_recover(&self.workarea_state.workarea_stop_flag) = Some(flag);
    }

    #[allow(dead_code)]
    pub fn workarea_stop_flag(&self) -> Option<Arc<AtomicBool>> {
        lock_or_recover(&self.workarea_state.workarea_stop_flag).clone()
    }

    #[allow(dead_code)]
    pub fn stop_and_join_workarea_setup(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.workarea_state.enforce_menubar_workarea.store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() { flag.store(true, Ordering::SeqCst); }
        let handle_opt = lock_or_recover(&self.workarea_state.workarea_setup_thread).take();
        if let Some(handle) = handle_opt && handle.thread().id() != std::thread::current().id() {
            let _ = handle.join();
        }
    }

    pub fn register_workarea_runtime_weak(self: &Arc<Self>) {
        if let Ok(mut guard) = self.workarea_state.runtime_weak.lock() {
            *guard = Some(Arc::downgrade(self));
        }
    }

    pub fn request_workarea_setup_if_active(&self) {
        if let Some(rt) = self.workarea_state.runtime_weak.lock().ok().and_then(|g| g.clone()).and_then(|w| w.upgrade()) {
            rt.request_workarea_setup_for_topology_if_changed(None);
        }
    }

    #[allow(dead_code)]
    pub fn request_workarea_setup_for_topology_if_changed(self: &Arc<Self>, stop_flag: Option<Arc<AtomicBool>>) {
        self.request_workarea_setup_with_policy_runner(stop_flag, false, shell_win32::setup_monitor_workareas_once_with_policy);
    }

    #[allow(dead_code)]
    pub(crate) fn request_workarea_setup_with_policy_runner<R>(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
        allow_headless_for_test: bool,
        runner: R,
    ) where
        R: Fn(u64, &[(isize, isize)], WorkAreaReservationPolicy, Option<&AtomicBool>) -> SetupMonitorWorkAreasReport
            + Send
            + Sync
            + 'static,
    {
        self.register_workarea_runtime_weak();
        let enforce_ok = (allow_headless_for_test || !self.is_headless)
            && self.workarea_state.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire);
        if !enforce_ok || !self.is_post_frame0_handoff_done() {
            return;
        }
        if let Some(ref caller_flag) = stop_flag {
            if caller_flag.load(Ordering::Acquire) {
                return;
            }
            lock_or_recover(&self.workarea_state.workarea_stop_flag).get_or_insert_with(|| Arc::clone(caller_flag));
        }
        let Some((sig, _)) = self.complete_workarea_topology_snapshot() else {
            return;
        };
        if lock_or_recover(&self.workarea_state.last_applied_workarea_sig).as_ref() == Some(&sig) {
            return;
        }
        self.workarea_setup_dirty.store(true, Ordering::SeqCst);
        if self.workarea_setup_in_flight.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return;
        }
        let mut thread_slot = lock_or_recover(&self.workarea_state.workarea_setup_thread);
        if self.shell_quitting.load(Ordering::SeqCst) || !self.workarea_state.enforce_menubar_workarea.load(Ordering::SeqCst) {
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
        match std::thread::Builder::new()
            .name("shell-app-workarea-setup-once".into())
            .spawn(move || run_workarea_worker_loop(&rt, &stop_flag, &runner))
        {
            Ok(handle) => *thread_slot = Some(handle),
            Err(_) => self.workarea_setup_in_flight.store(false, Ordering::SeqCst),
        }
    }

    fn menubar_and_dock_reserve_px(&self, scale: f64, menubar_h: i32) -> (i32, i32) {
        let effective_mb = if self.reserve_menubar_workarea() { menubar_h } else { 0 };
        let dock_px = dock_resting_reserve_px_for_pill_height(self.current_dock_pill_height_dip(), scale);
        (effective_mb, dock_px)
    }

    #[allow(dead_code)]
    pub fn usable_desktop_rect(&self) -> RECT {
        let layout = self.current_layout();
        let mon = layout.monitor_bounds_px();
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        let dock_on_primary = active_dock == 0 || active_dock == primary_id;
        let (menubar_h, dock_reserve_px) = self.menubar_and_dock_reserve_px(layout.scale, layout.menubar_height_px());
        win32_usable_desktop_rect(
            RECT { left: mon.left, top: mon.top, right: mon.right, bottom: mon.bottom },
            menubar_h,
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire) || !dock_on_primary,
        )
    }

    #[allow(dead_code)]
    pub fn usable_desktop_rect_for_monitor(&self, desc: &DisplayDescriptor) -> ScreenRectPx {
        let scale = f64::from(desc.metrics.scale).max(0.5);
        let (menubar_h, dock_reserve_px) = self.menubar_and_dock_reserve_px(scale, menubar_height_px_for_scale(scale));
        let raw_active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let effective_active_dock = if raw_active_dock == 0 && desc.is_primary { desc.hmonitor } else { raw_active_dock };
        let (x, y) = desc.metrics.origin_phys;
        let (w, h) = desc.metrics.size_phys;
        let usable = win32_usable_desktop_rect_for_monitor(
            desc.hmonitor,
            RECT { left: x, top: y, right: x + w, bottom: y + h },
            effective_active_dock,
            menubar_h,
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire),
        );
        ScreenRectPx::new(usable.left, usable.top, usable.right, usable.bottom)
    }
}
