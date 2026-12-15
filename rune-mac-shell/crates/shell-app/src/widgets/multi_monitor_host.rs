//! Multi-monitor host controller spawning, resizing, and detaching independent per-display
//! `desktop_widgets` GPU overlay windows for every connected non-primary display.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rune::{AppHandle, WindowHandle, WindowSpec};
use shell_compositor::{
    DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle,
    RectPx,
};
use shell_ui::widget_renderer::DesktopWidgetsState;
use shell_win32::{DisplayDescriptor, MonitorMetrics, enumerate_all_monitor_metrics};

use crate::multi_monitor::plan_secondary_menubar_reconciliation;
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::frame_sync::{DesktopWidgetsFrameDrawnCache, handle_desktop_widgets_frame_drawn_cached};
use super::layout_store::monitor_key_for_descriptor;
use super::monitor_surfaces::SecondaryWidgetSurfaceEntry;
use super::popover_routing::build_desktop_widgets_callbacks_for_monitor;
use super::window_wire::{build_desktop_widgets_app, shell_desktop_widgets_window_options};

static SECONDARY_WIDGETS_WINDOW_GEN: AtomicU64 = AtomicU64::new(1);

struct SecondaryWidgetsWindowInstance {
    descriptor: DisplayDescriptor,
    surface_wake: DesktopWidgetsSurfaceWakeHandle,
    window_handle: Option<WindowHandle>,
}

fn compute_secondary_work_area(desc: &DisplayDescriptor) -> ([f32; 4], (i32, i32), (u32, u32), f32) {
    let scale = desc.metrics.scale.max(0.5);
    let origin_px = desc.metrics.origin_phys;
    let size_px = (
        desc.metrics.size_phys.0.max(1) as u32,
        desc.metrics.size_phys.1.max(1) as u32,
    );
    let work_area_dip = [
        0.0,
        0.0,
        (size_px.0 as f32 / scale).max(640.0),
        (size_px.1 as f32 / scale).max(480.0),
    ];
    (work_area_dip, origin_px, size_px, scale)
}

/// Manages dynamic non-primary `desktop_widgets` GPU overlay surfaces on Rune's STA UI thread.
#[derive(Default)]
pub struct SecondaryDesktopWidgetsHost {
    instances: HashMap<isize, SecondaryWidgetsWindowInstance>,
}

impl SecondaryDesktopWidgetsHost {
    /// Reconciles secondary `desktop_widgets` windows against live [`DisplayDescriptor`]s on the UI thread.
    pub fn reconcile_on_ui_thread(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        controller: &Arc<Mutex<DesktopWidgetsController>>,
        popovers: &Arc<Mutex<PopoverController>>,
        extract_hwnd: fn(&WindowHandle) -> Option<isize>,
    ) {
        let displays = enumerate_all_monitor_metrics();
        if displays.is_empty() {
            return;
        }
        runtime.refresh_monitor_topology(displays.clone());
        let primary_hmon = displays
            .iter()
            .find(|d| d.is_primary)
            .map_or_else(|| runtime.primary_monitor_id(), |d| d.hmonitor);
        if let Ok(mut ctrl) = controller.lock() {
            ctrl.set_primary_monitor_id(primary_hmon);
        }

        let existing_metrics: HashMap<isize, MonitorMetrics> = self
            .instances
            .iter()
            .map(|(&hmon, inst)| (hmon, inst.descriptor.metrics))
            .collect();
        let plan = plan_secondary_menubar_reconciliation(&displays, &existing_metrics);

        self.remove_instances(&plan.remove, runtime, controller);

        for desc in plan.update {
            let (work_area_dip, origin_px, _, scale) = compute_secondary_work_area(&desc);
            if let Some(inst) = self.instances.get_mut(&desc.hmonitor) {
                inst.descriptor = desc;
            }
            if let Ok(mut ctrl) = controller.lock() {
                ctrl.update_secondary_surface_geometry(
                    desc.hmonitor,
                    desc,
                    work_area_dip,
                    origin_px,
                    scale,
                );
            }
        }

        if plan.add.is_empty() {
            return;
        }

        let (dev_mode, dark, rt_trans) = controller
            .lock()
            .map(|c| (c.dev_mode, c.dark, c.reduce_transparency))
            .unwrap_or((false, true, false));

        for desc in plan.add {
            self.spawn_secondary_instance(
                desc,
                (dev_mode, dark, rt_trans),
                runtime,
                controller,
                popovers,
                extract_hwnd,
            );
        }
    }

    fn remove_instances(
        &mut self,
        removed_ids: &[isize],
        runtime: &ShellRuntime,
        controller: &Arc<Mutex<DesktopWidgetsController>>,
    ) {
        let mut to_close: Vec<WindowHandle> = Vec::new();
        for &hmon in removed_ids {
            if let Some(mut inst) = self.instances.remove(&hmon) {
                let rect = RectPx::new(
                    inst.descriptor.metrics.origin_phys.0,
                    inst.descriptor.metrics.origin_phys.1,
                    inst.descriptor.metrics.origin_phys.0 + inst.descriptor.metrics.size_phys.0.max(1),
                    inst.descriptor.metrics.origin_phys.1 + inst.descriptor.metrics.size_phys.1.max(1),
                );
                inst.surface_wake.publish_target(DesktopWidgetsSurfaceTarget {
                    visible: false,
                    rect_px: rect,
                    hit_rects_dip: Vec::new(),
                    reduce_transparency: false,
                    force_zorder_check: false,
                });
                if let Some(wh) = inst.window_handle.take() {
                    to_close.push(wh);
                }
            }
            if let Ok(mut ctrl) = controller.lock() {
                ctrl.unregister_secondary_surface(hmon);
            }
            runtime.unregister_secondary_desktop_widgets_surface(hmon);
        }
        for wh in to_close {
            wh.close();
        }
    }

    fn spawn_secondary_instance(
        &mut self,
        desc: DisplayDescriptor,
        init_flags: (bool, bool, bool),
        runtime: &Arc<ShellRuntime>,
        controller: &Arc<Mutex<DesktopWidgetsController>>,
        popovers: &Arc<Mutex<PopoverController>>,
        extract_hwnd: fn(&WindowHandle) -> Option<isize>,
    ) {
        let (dev_mode, dark, rt_trans) = init_flags;
        let hmon = desc.hmonitor;
        let (work_area_dip, origin_px, size_px, scale) = compute_secondary_work_area(&desc);
        let monitor_key = monitor_key_for_descriptor(&desc).unwrap_or_else(|| {
            format!(
                "sec:{}:{}:{}:{}",
                origin_px.0, origin_px.1, size_px.0, size_px.1
            )
        });

        let (mut sec_app, sec_handle) =
            build_desktop_widgets_app(dev_mode, work_area_dip, dark, rt_trans);
        let cbs = build_desktop_widgets_callbacks_for_monitor(
            Some(hmon),
            Arc::clone(runtime),
            Arc::clone(controller),
            Arc::clone(popovers),
        );
        sec_handle.update(move |st, _| {
            st.callbacks = cbs;
        });

        let surface_slot: Arc<Mutex<Option<DesktopWidgetsSurfaceController>>> =
            Arc::new(Mutex::new(None));
        let surface_wake = DesktopWidgetsSurfaceWakeHandle::new(scale);

        let ctrl_drawn = Arc::clone(controller);
        let slot_drawn = Arc::clone(&surface_slot);
        let wake_drawn = surface_wake.clone();
        let cache_drawn = Arc::new(Mutex::new(DesktopWidgetsFrameDrawnCache::default()));
        sec_app = sec_app.on_frame_drawn(move |rt| {
            handle_desktop_widgets_frame_drawn_cached(
                rt,
                &ctrl_drawn,
                &slot_drawn,
                &wake_drawn,
                &cache_drawn,
            );
        });

        if let Ok(mut ctrl) = controller.lock() {
            ctrl.register_secondary_surface(SecondaryWidgetSurfaceEntry {
                monitor_id: hmon,
                descriptor: desc,
                monitor_key,
                work_area_dip,
                work_area_origin_px: origin_px,
                dpi_scale: scale,
                app_handle: sec_handle.clone(),
                surface_wake: surface_wake.clone(),
            });
        }

        let gen_id = SECONDARY_WIDGETS_WINDOW_GEN.fetch_add(1, Ordering::Relaxed);
        let win_key = format!("desktop_widgets_sec_{:x}_{}", hmon as usize, gen_id);
        let rt_created = Arc::clone(runtime);
        let ctrl_created = Arc::clone(controller);
        let slot_created = Arc::clone(&surface_slot);
        let wake_created = surface_wake.clone();
        let handle_created = sec_handle;
        let win_spec = WindowSpec::from_app(win_key, sec_app)
            .options(shell_desktop_widgets_window_options(
                origin_px,
                Some(size_px),
            ))
            .on_created(move |wh| {
                if let Some(hwnd) = extract_hwnd(&wh) {
                    DesktopWidgetsController::attach_secondary_widgets_surface_on_ui_thread(
                        hmon,
                        hwnd,
                        &rt_created,
                        &ctrl_created,
                        &slot_created,
                        &wake_created,
                        &handle_created,
                    );
                }
            });

        let wh = rune::open_window(win_spec);
        self.instances.insert(
            hmon,
            SecondaryWidgetsWindowInstance {
                descriptor: desc,
                surface_wake,
                window_handle: Some(wh),
            },
        );
    }

    /// Detaches and closes all secondary `desktop_widgets` windows during deterministic shutdown.
    pub fn detach_all(
        &mut self,
        runtime: &ShellRuntime,
        controller: Option<&Arc<Mutex<DesktopWidgetsController>>>,
    ) {
        let all_ids: Vec<isize> = self.instances.keys().copied().collect();
        if let Some(ctrl) = controller {
            self.remove_instances(&all_ids, runtime, ctrl);
        } else {
            let mut to_close = Vec::new();
            for hmon in all_ids {
                if let Some(mut inst) = self.instances.remove(&hmon)
                    && let Some(wh) = inst.window_handle.take()
                {
                    to_close.push(wh);
                }
                runtime.unregister_secondary_desktop_widgets_surface(hmon);
            }
            for wh in to_close {
                wh.close();
            }
        }
    }
}

impl DesktopWidgetsController {
    /// Attaches a secondary monitor's Win32 `DesktopWidgetsSurfaceController` on the STA UI thread.
    pub fn attach_secondary_widgets_surface_on_ui_thread(
        monitor_id: isize,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        controller: &Arc<Mutex<Self>>,
        surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>,
        wake: &DesktopWidgetsSurfaceWakeHandle,
        app_handle: &AppHandle<DesktopWidgetsState>,
    ) {
        runtime.register_secondary_desktop_widgets_surface(
            monitor_id,
            wake.clone(),
            app_handle.clone(),
            hwnd,
        );

        let slot_sync = Arc::clone(surface_slot);
        let wake_sync = wake.clone();
        let on_sync: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _stage =
                crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            let (target, zorder_dirty) = wake_sync.take_pending();
            if target.is_none() && !zorder_dirty {
                return;
            }
            match slot_sync.try_lock() {
                Ok(mut guard) => {
                    if let Some(surf) = guard.as_mut() {
                        let _ = surf.apply_pending_on_ui_thread(target, zorder_dirty);
                    }
                }
                Err(_) => {
                    wake_sync.requeue_pending(target, zorder_dirty);
                }
            }
        });

        let rt_dpi = Arc::clone(runtime);
        let wake_dpi = wake.clone();
        let on_display_change: Arc<dyn Fn(f32) + Send + Sync> = Arc::new(move |_scale| {
            rt_dpi.mark_display_dirty();
            wake_dpi.request_zorder_reanchor();
        });

        match DesktopWidgetsSurfaceController::attach(
            hwnd,
            wake.clone(),
            on_sync,
            Some(on_display_change),
        ) {
            Ok(surf) => {
                if let Ok(mut guard) = surface_slot.lock() {
                    *guard = Some(surf);
                }
                if let Ok(mut ctrl) = controller.lock() {
                    if let Some(sec) = ctrl.secondary_surfaces.get_mut(&monitor_id) {
                        sec.dpi_scale = wake.cached_dpi_scale();
                    }
                    ctrl.sync_ui_and_surface_with_zorder();
                }
            }
            Err(err) => {
                eprintln!(
                    "[shell-app] secondary DesktopWidgetsSurfaceController::attach(0x{monitor_id:x}) failed: {err}"
                );
            }
        }
    }
}
