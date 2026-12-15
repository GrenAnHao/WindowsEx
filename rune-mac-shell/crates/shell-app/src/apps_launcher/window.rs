// Apps Launcher Win32 window placement, HWND attach/release, backdrop, and latency tracing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    BackdropRegion, BackdropStyle, FocusDismissSubclass, HostBackdropController,
    MenuSurfaceSubclass, MonitorBoundsPx, POPOVER_ANCHOR_GAP_DIP, POPOVER_EDGE_MARGIN_DIP, RectPx,
    configure_spotlight_window, expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale,
    hide_overlay_window, show_spotlight_window, sync_window_dpi_scale,
};
use shell_ui::{
    APPS_LAUNCHER_CORNER_RADIUS_DIP, APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP,
    DOCK_BOTTOM_MARGIN_DIP, POPOVER_SHADOW_MARGIN_DIP,
};
use shell_win32::MonitorMetrics;

use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::controller::AppsLauncherController;

/// Pending open-latency sample `(open() entered, UI-thread prepare time)`, consumed by the first
/// presented frame so every open logs one click-to-first-frame line in `rune-mac-shell.log`.
static OPEN_LATENCY_TRACE: Mutex<Option<(Instant, Duration)>> = Mutex::new(None);
static OPEN_LATENCY_PENDING: AtomicBool = AtomicBool::new(false);

pub(super) fn begin_open_latency_trace(open_started: Instant) {
    let prepare = open_started.elapsed();
    *OPEN_LATENCY_TRACE.lock().unwrap_or_else(|e| e.into_inner()) = Some((open_started, prepare));
    OPEN_LATENCY_PENDING.store(true, Ordering::Release);
}

/// Invoked from the `"apps_launcher"` window's `on_frame_drawn` hook (cheap atomic check per frame).
pub(crate) fn note_apps_launcher_frame_drawn() {
    if !OPEN_LATENCY_PENDING.swap(false, Ordering::AcqRel) {
        return;
    }
    let Some((started, prepare)) = OPEN_LATENCY_TRACE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    shell_win32::log_info(format!(
        "apps launcher open: first frame {} ms (UI prepare {} ms)",
        started.elapsed().as_millis(),
        prepare.as_millis()
    ));
}

/// Computes the physical screen rect of the Apps Launcher card centered horizontally above the
/// Dock on `monitor`, clamped safely within `monitor` bounds with `6 DIP` edge clearance.
pub fn compute_apps_launcher_card_rect_px(
    monitor: MonitorMetrics,
    dock_pill_height_dip: f32,
) -> RectPx {
    let scale = monitor.scale.max(0.5);
    let bounds = MonitorBoundsPx::new(
        monitor.origin_phys.0,
        monitor.origin_phys.1,
        monitor.origin_phys.0 + monitor.size_phys.0,
        monitor.origin_phys.1 + monitor.size_phys.1,
    );
    let w_px = (APPS_LAUNCHER_WIDTH_DIP * scale).round().max(1.0) as i32;
    let h_px = (APPS_LAUNCHER_HEIGHT_DIP * scale).round().max(1.0) as i32;
    let margin_px = (POPOVER_EDGE_MARGIN_DIP * scale).round() as i32;
    let gap_px = ((POPOVER_ANCHOR_GAP_DIP + 6.0) * scale).round() as i32;
    let dock_reserve_px = ((dock_pill_height_dip + DOCK_BOTTOM_MARGIN_DIP) * scale).round() as i32;

    let raw_x = bounds.left + (bounds.width() - w_px) / 2;
    let raw_y = bounds.bottom - dock_reserve_px - gap_px - h_px;

    let min_x = bounds.left + margin_px;
    let max_x = (bounds.right - margin_px - w_px).max(min_x);
    let min_y = bounds.top + margin_px;
    let max_y = (bounds.bottom - margin_px - h_px).max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);
    RectPx::new(x, y, x + w_px, y + h_px)
}

impl AppsLauncherController {
    /// Attaches native Win32 styling (`WS_EX_TOOLWINDOW`, focusable), `BackdropStyle::popover()`
    /// `HostBackdropController`, and `FocusDismissSubclass` (`WA_INACTIVE`) to the lazily created
    /// `"apps_launcher"` HWND on the STA UI thread.
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        self.self_weak = Some(Arc::downgrade(self_arc));
        runtime.register_own_hwnd(hwnd);
        runtime.set_apps_launcher_hwnd(hwnd);

        if let Err(err) = configure_spotlight_window(hwnd) {
            eprintln!("[shell-app] AppsLauncher configure_spotlight_window failed: {err}");
        }
        match MenuSurfaceSubclass::install(hwnd, true, None, None) {
            Ok(sub) => self.surface_subclass = Some(sub),
            Err(err) => eprintln!("[shell-app] AppsLauncher MenuSurfaceSubclass failed: {err}"),
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);

        let init_style = runtime
            .resolved_backdrop_style(BackdropStyle::popover())
            .unwrap_or_else(BackdropStyle::popover);
        match HostBackdropController::attach_with_style(hwnd, init_style) {
            Ok(mut controller) => {
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] AppsLauncher HostBackdropController failed: {err}"),
        }

        let self_weak = Arc::downgrade(self_arc);
        let rt_weak = Arc::downgrade(runtime);
        let on_focus_lost = Arc::new(move || {
            let Some(rt_ui) = rt_weak.upgrade() else {
                return;
            };
            let weak_ui = self_weak.clone();
            let rt_for_cb = Arc::clone(&rt_ui);
            rt_ui.update_apps_launcher(move |state| {
                if let Some(ctrl_arc) = weak_ui.upgrade()
                    && let Ok(mut ctrl) = ctrl_arc.lock()
                    && ctrl.is_open
                    && !ctrl.closing
                {
                    ctrl.close_with_state(state, &rt_for_cb);
                }
            });
        });

        match FocusDismissSubclass::install(hwnd, on_focus_lost) {
            Ok(sub) => {
                sub.set_enabled(false);
                self.focus_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] AppsLauncher FocusDismissSubclass failed: {err}"),
        }

        if self.pending_open {
            self.pending_open = false;
            let mon = self.resolved_monitor(runtime);
            self.show_on_monitor(mon, runtime.current_dock_pill_height_dip());
        } else if !self.is_open {
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.hide_apps_launcher_window();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` tears down the
    /// hidden Win32 HWND + DX12 SwapChain (0 VRAM & 0 FPS while closed).
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        let old_hwnd = self.hwnd;
        self.closing = false;
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        self.focus_subclass = None;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        if old_hwnd != 0 {
            runtime.set_apps_launcher_hwnd(0);
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    fn compute_outer_and_client_px(
        &self,
        monitor: MonitorMetrics,
        dock_pill_height_dip: f32,
        scale: f32,
    ) -> (RectPx, RectPx) {
        if self.fullscreen {
            let w = monitor.size_phys.0.max(1);
            let h = monitor.size_phys.1.max(1);
            let outer = RectPx::new(
                monitor.origin_phys.0,
                monitor.origin_phys.1,
                monitor.origin_phys.0 + w,
                monitor.origin_phys.1 + h,
            );
            let client = RectPx::new(0, 0, w, h);
            (outer, client)
        } else {
            let card_rect = compute_apps_launcher_card_rect_px(monitor, dock_pill_height_dip);
            expand_card_rect_with_shadow_margin_px(card_rect, POPOVER_SHADOW_MARGIN_DIP, scale)
        }
    }

    pub(super) fn show_or_request_open(
        &mut self,
        runtime: &ShellRuntime,
        resuming_from_close: bool,
    ) {
        let mon = self.resolved_monitor(runtime);
        let pill_h = runtime.current_dock_pill_height_dip();
        if self.hwnd == 0 {
            let scale = mon.scale.max(0.5);
            let (outer_rect, _) = self.compute_outer_and_client_px(mon, pill_h, scale);
            self.pending_open = true;
            self.set_open_state(true);
            runtime.open_apps_launcher_window_at((outer_rect.left, outer_rect.top));
            return;
        }
        if resuming_from_close {
            self.set_open_state(true);
            if let Some(sub) = self.focus_subclass.as_ref() {
                sub.set_enabled(true);
            }
            return;
        }
        runtime.open_apps_launcher_window();
        self.show_on_monitor(mon, pill_h);
    }

    pub fn sync_backdrop_opacity(&mut self, opacity: f32) {
        if self.hwnd == 0 || self.reduce_transparency {
            return;
        }
        if let Some(bd) = self.backdrop.as_mut() {
            let _ = bd.set_opacity(opacity);
        }
    }

    pub(super) fn show_on_monitor(&mut self, monitor: MonitorMetrics, dock_pill_height_dip: f32) {
        if self.hwnd == 0 {
            return;
        }
        let target_scale = monitor.scale.max(0.5);
        let current_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
        if (current_scale - target_scale).abs() > 1e-3 {
            let _ = sync_window_dpi_scale(self.hwnd, monitor.dpi);
        }
        self.dpi_scale = target_scale;
        let (outer_rect, inner_card_client) =
            self.compute_outer_and_client_px(monitor, dock_pill_height_dip, target_scale);
        let outer_w_dip = (outer_rect.width() as f32) / target_scale;
        let outer_h_dip = (outer_rect.height() as f32) / target_scale;
        let card_offset_dip = (
            (inner_card_client.left as f32) / target_scale,
            (inner_card_client.top as f32) / target_scale,
        );

        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_interactive_client_rect(Some(inner_card_client));
        }
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if !self.fullscreen
            && let Some(wh) = &self.window_handle
        {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect.left, outer_rect.top));
        }
        let window_corner_radius = if self.fullscreen {
            0.0
        } else {
            APPS_LAUNCHER_CORNER_RADIUS_DIP
        };
        if let Some(bd) = self.backdrop.as_mut() {
            if self.reduce_transparency {
                let _ = bd.hide();
            } else if self.fullscreen {
                let _ = bd.set_opacity(0.0);
                let _ = bd.set_bounds_clip_px(
                    outer_rect.width() as f32,
                    outer_rect.height() as f32,
                );
                let region = BackdropRegion::new(0.0, 0.0, outer_w_dip, outer_h_dip, 0.0);
                if let Err(err) = bd.update_circular_rounded_region(region, target_scale) {
                    eprintln!("[shell-app] AppsLauncher fullscreen backdrop update failed: {err}");
                }
            } else {
                let _ = bd.set_opacity(0.0);
                let _ = bd.set_bounds_clip_px(
                    outer_rect.width() as f32,
                    outer_rect.height() as f32,
                );
                let inset_px = 0.5 / target_scale;
                let region = BackdropRegion::new(
                    card_offset_dip.0 + inset_px,
                    card_offset_dip.1 + inset_px,
                    (APPS_LAUNCHER_WIDTH_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_HEIGHT_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_CORNER_RADIUS_DIP - inset_px).max(0.0),
                );
                if let Err(err) = bd.update_circular_rounded_region(region, target_scale) {
                    eprintln!("[shell-app] AppsLauncher backdrop update failed: {err}");
                }
            }
        }
        if let Err(err) = show_spotlight_window(
            self.hwnd,
            outer_rect,
            window_corner_radius,
            target_scale,
            None,
        ) {
            eprintln!("[shell-app] show_spotlight_window(AppsLauncher) failed: {err}");
            return;
        }
        self.set_open_state(true);
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(true);
        }
    }

    pub(super) fn hide_and_release_native(&mut self, runtime: &ShellRuntime) {
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if self.hwnd != 0
            && let Err(err) = hide_overlay_window(self.hwnd, self.backdrop.as_mut())
        {
            eprintln!("[shell-app] AppsLauncher hide_overlay_window failed: {err}");
        }
        runtime.hide_apps_launcher_window();
    }

    pub fn sync_reduce_transparency_backdrop(
        &mut self,
        backdrop_disabled: bool,
        runtime: &ShellRuntime,
    ) {
        self.reduce_transparency = backdrop_disabled;
        if !backdrop_disabled
            && let (Some(bd), Some(style)) = (
                self.backdrop.as_mut(),
                runtime.resolved_backdrop_style(BackdropStyle::popover()),
            )
        {
            let _ = bd.set_style(style);
        }
        if !self.is_open || self.hwnd == 0 {
            return;
        }
        let fullscreen = self.fullscreen;
        let mon = fullscreen.then(|| self.resolved_monitor(runtime));
        let Some(bd) = self.backdrop.as_mut() else {
            return;
        };
        if backdrop_disabled {
            let _ = bd.hide();
        } else {
            let scale = if self.dpi_scale.is_finite() && self.dpi_scale > 0.0 {
                self.dpi_scale
            } else {
                get_hwnd_dpi_scale(self.hwnd).max(0.5)
            };
            let region = if let Some(mon) = mon {
                let phys_w = mon.size_phys.0.max(1) as f32;
                let phys_h = mon.size_phys.1.max(1) as f32;
                let _ = bd.set_bounds_clip_px(phys_w, phys_h);
                let w_dip = phys_w / scale;
                let h_dip = phys_h / scale;
                BackdropRegion::new(0.0, 0.0, w_dip, h_dip, 0.0)
            } else {
                let inset_px = 0.5 / scale;
                BackdropRegion::new(
                    POPOVER_SHADOW_MARGIN_DIP + inset_px,
                    POPOVER_SHADOW_MARGIN_DIP + inset_px,
                    (APPS_LAUNCHER_WIDTH_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_HEIGHT_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_CORNER_RADIUS_DIP - inset_px).max(0.0),
                )
            };
            if let Err(err) = bd.update_circular_rounded_region(region, scale) {
                eprintln!("[shell-app] AppsLauncher in-place backdrop update failed: {err}");
            }
        }
    }
}
