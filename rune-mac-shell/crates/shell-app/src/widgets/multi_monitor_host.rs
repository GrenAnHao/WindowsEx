//! Multi-monitor host controller spawning, resizing, and detaching secondary `desktop_widgets` windows.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rune::{AppHandle, WindowHandle, WindowSpec};
use shell_compositor::{DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, RectPx};
use shell_ui::widget_renderer::DesktopWidgetsState;
use shell_win32::{DisplayDescriptor, MonitorMetrics};

use crate::multi_monitor::plan_secondary_menubar_reconciliation;
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::frame_sync::{DesktopWidgetsFrameDrawnCache, handle_desktop_widgets_frame_drawn_cached};
use super::layout_store::monitor_key_for_descriptor;
use super::monitor_surfaces::{SecondaryWidgetSurfaceEntry, secondary_monitor_work_area};
use super::popover_routing::build_desktop_widgets_callbacks_for_monitor;
use super::window_wire::{build_desktop_widgets_app, shell_desktop_widgets_window_options};

static SECONDARY_WIDGETS_WINDOW_GEN: AtomicU64 = AtomicU64::new(1);

struct SecondaryWidgetsWindowInstance {
    descriptor: DisplayDescriptor,
    surface_wake: DesktopWidgetsSurfaceWakeHandle,
    window_handle: Option<WindowHandle>,
}

fn compute_secondary_work_area(desc: &DisplayDescriptor) -> ([f32; 4], (i32, i32), (u32, u32), f32) {
    secondary_monitor_work_area(desc)
}

#[derive(Default)]
pub struct SecondaryDesktopWidgetsHost { instances: HashMap<isize, SecondaryWidgetsWindowInstance> }

impl SecondaryDesktopWidgetsHost {
    /// Reconciles secondary `desktop_widgets` windows strictly for non-primary displays that
    /// currently own cards or host an external drag preview, avoiding idle SwapChain/DComp creation
    /// on empty secondary monitors.
    pub fn reconcile_with_displays_on_ui_thread(
        &mut self, displays: &[DisplayDescriptor], runtime: &Arc<ShellRuntime>, controller: &Arc<Mutex<DesktopWidgetsController>>,
        popovers: &Arc<Mutex<PopoverController>>, extract_hwnd: fn(&WindowHandle) -> Option<isize>,
    ) {
        if displays.is_empty() { return; }
        let primary_hmon = displays.iter().find(|d| d.is_primary).map_or_else(|| runtime.primary_monitor_id(), |d| d.hmonitor);
        let needed_secondary = if let Ok(mut ctrl) = controller.lock() {
            ctrl.set_primary_monitor_id(primary_hmon);
            ctrl.secondary_monitors_needing_surfaces(displays)
        } else {
            std::collections::HashSet::new()
        };
        let needed_displays: Vec<DisplayDescriptor> = displays
            .iter()
            .copied()
            .filter(|d| !d.is_primary && needed_secondary.contains(&d.hmonitor))
            .collect();

        let existing_metrics: HashMap<isize, MonitorMetrics> = self.instances.iter().map(|(&h, i)| (h, i.descriptor.metrics)).collect();
        let plan = plan_secondary_menubar_reconciliation(&needed_displays, &existing_metrics);
        self.remove_instances(&plan.remove, runtime, controller);

        for desc in plan.update {
            let (work_area_dip, origin_px, _, scale) = compute_secondary_work_area(&desc);
            if let Some(inst) = self.instances.get_mut(&desc.hmonitor) { inst.descriptor = desc; }
            if let Ok(mut ctrl) = controller.lock() { ctrl.update_secondary_surface_geometry(desc.hmonitor, desc, work_area_dip, origin_px, scale); }
        }
        if plan.add.is_empty() { return; }
        let flags = controller.lock().map(|c| (c.dev_mode, c.dark, c.reduce_transparency)).unwrap_or((false, true, false));
        for desc in plan.add { self.spawn_secondary_instance(desc, flags, runtime, controller, popovers, extract_hwnd); }
    }

    fn remove_instances(&mut self, removed_ids: &[isize], runtime: &ShellRuntime, controller: &Arc<Mutex<DesktopWidgetsController>>) {
        let mut to_close = Vec::new();
        for &hmon in removed_ids {
            if let Some(mut inst) = self.instances.remove(&hmon) {
                let m = inst.descriptor.metrics;
                inst.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                    visible: false,
                    rect_px: RectPx::new(m.origin_phys.0, m.origin_phys.1, m.origin_phys.0 + m.size_phys.0.max(1), m.origin_phys.1 + m.size_phys.1.max(1)),
                    hit_rects_dip: Vec::new(), reduce_transparency: false, force_zorder_check: false,
                });
                if let Some(wh) = inst.window_handle.take() { to_close.push(wh); }
            }
            if let Ok(mut ctrl) = controller.lock() { ctrl.unregister_secondary_surface(hmon); }
            runtime.unregister_secondary_desktop_widgets_surface(hmon);
        }
        for wh in to_close { wh.close(); }
    }

    fn spawn_secondary_instance(
        &mut self, desc: DisplayDescriptor, (dev_mode, dark, rt_trans): (bool, bool, bool), runtime: &Arc<ShellRuntime>,
        controller: &Arc<Mutex<DesktopWidgetsController>>, popovers: &Arc<Mutex<PopoverController>>, extract_hwnd: fn(&WindowHandle) -> Option<isize>,
    ) {
        let (hmon, (work_area_dip, origin_px, size_px, scale)) = (desc.hmonitor, compute_secondary_work_area(&desc));
        let monitor_key = monitor_key_for_descriptor(&desc).unwrap_or_else(|| format!("sec:{}:{}:{}:{}", origin_px.0, origin_px.1, size_px.0, size_px.1));
        let (mut sec_app, sec_handle) = build_desktop_widgets_app(dev_mode, work_area_dip, dark, rt_trans);
        let cbs = build_desktop_widgets_callbacks_for_monitor(Some(hmon), Arc::clone(runtime), Arc::clone(controller), Arc::clone(popovers));
        sec_handle.update(move |st, _| { st.callbacks = cbs; });

        let (surface_slot, surface_wake) = (Arc::new(Mutex::new(None)), DesktopWidgetsSurfaceWakeHandle::new(scale));
        let (ctrl_d, slot_d, wake_d, cache_d) = (Arc::clone(controller), Arc::clone(&surface_slot), surface_wake.clone(), Arc::new(Mutex::new(DesktopWidgetsFrameDrawnCache::default())));
        sec_app = sec_app.on_frame_drawn(move |rt| { handle_desktop_widgets_frame_drawn_cached(rt, &ctrl_d, &slot_d, &wake_d, &cache_d); });

        if let Ok(mut ctrl) = controller.lock() {
            ctrl.register_secondary_surface(SecondaryWidgetSurfaceEntry {
                monitor_id: hmon, descriptor: desc, monitor_key, work_area_dip, work_area_origin_px: origin_px,
                dpi_scale: scale, app_handle: sec_handle.clone(), surface_wake: surface_wake.clone(),
            });
        }
        let (gen_id, rt_c, ctrl_c, slot_c, wake_c, handle_c) = (SECONDARY_WIDGETS_WINDOW_GEN.fetch_add(1, Ordering::Relaxed), Arc::clone(runtime), Arc::clone(controller), surface_slot, surface_wake.clone(), sec_handle);
        let wh = rune::open_window(WindowSpec::from_app(format!("desktop_widgets_sec_{:x}_{}", hmon as usize, gen_id), sec_app)
            .options(shell_desktop_widgets_window_options(origin_px, Some(size_px)))
            .on_created(move |wh| {
                if let Some(hwnd) = extract_hwnd(&wh) {
                    DesktopWidgetsController::attach_secondary_widgets_surface_on_ui_thread(hmon, hwnd, &rt_c, &ctrl_c, &slot_c, &wake_c, &handle_c);
                }
            }));
        self.instances.insert(hmon, SecondaryWidgetsWindowInstance { descriptor: desc, surface_wake, window_handle: Some(wh) });
    }

    /// Detaches and closes all secondary `desktop_widgets` windows during shutdown.
    pub fn detach_all(&mut self, runtime: &ShellRuntime, controller: Option<&Arc<Mutex<DesktopWidgetsController>>>) {
        let all_ids: Vec<isize> = self.instances.keys().copied().collect();
        if let Some(ctrl) = controller { self.remove_instances(&all_ids, runtime, ctrl); return; }
        let mut to_close = Vec::new();
        for hmon in all_ids {
            if let Some(mut inst) = self.instances.remove(&hmon) && let Some(wh) = inst.window_handle.take() { to_close.push(wh); }
            runtime.unregister_secondary_desktop_widgets_surface(hmon);
        }
        for wh in to_close { wh.close(); }
    }
}

impl DesktopWidgetsController {
    pub fn attach_secondary_widgets_surface_on_ui_thread(
        monitor_id: isize, hwnd: isize, runtime: &Arc<ShellRuntime>, controller: &Arc<Mutex<Self>>,
        surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>, wake: &DesktopWidgetsSurfaceWakeHandle, app_handle: &AppHandle<DesktopWidgetsState>,
    ) {
        runtime.register_secondary_desktop_widgets_surface(monitor_id, wake.clone(), app_handle.clone(), hwnd);
        match Self::attach_surface_controller_common(hwnd, runtime, surface_slot, wake) {
            Ok(_) => if let Ok(mut ctrl) = controller.lock() {
                if let Some(sec) = ctrl.secondary_surfaces.get_mut(&monitor_id) { sec.dpi_scale = wake.cached_dpi_scale(); }
                ctrl.sync_ui_and_surface_with_zorder();
            },
            Err(err) => eprintln!("[shell-app] secondary DesktopWidgetsSurfaceController::attach(0x{monitor_id:x}) failed: {err}"),
        }
    }
}
