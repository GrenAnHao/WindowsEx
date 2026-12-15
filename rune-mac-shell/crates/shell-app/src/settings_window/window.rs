//! Win32 window placement, HWND attach/release, titlebar dragging, and HostBackdrop sync
//! for the dedicated focusable `"settings"` Rune window.

use shell_compositor::{
    BackdropRegion, BackdropStyle, HostBackdropController, MenuSurfaceSubclass, MonitorBoundsPx,
    POPOVER_EDGE_MARGIN_DIP, RectPx, configure_spotlight_window,
    expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale, hide_overlay_window,
    show_spotlight_window, sync_window_dpi_scale,
};
use shell_ui::{
    POPOVER_SHADOW_MARGIN_DIP, SETTINGS_WINDOW_CORNER_RADIUS_DIP, SETTINGS_WINDOW_HEIGHT_DIP,
    SETTINGS_WINDOW_WIDTH_DIP,
};
use shell_win32::MonitorMetrics;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, SendNotifyMessageW, WM_NCLBUTTONDOWN};

use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::controller::SettingsWindowController;

/// Computes the centered physical screen rect for the Settings window on `monitor`.
pub fn compute_settings_window_card_rect_px(monitor: MonitorMetrics) -> RectPx {
    let scale = monitor.scale.max(0.5);
    let bounds = MonitorBoundsPx::new(
        monitor.origin_phys.0,
        monitor.origin_phys.1,
        monitor.origin_phys.0 + monitor.size_phys.0,
        monitor.origin_phys.1 + monitor.size_phys.1,
    );
    let w_px = (SETTINGS_WINDOW_WIDTH_DIP * scale).round().max(1.0) as i32;
    let h_px = (SETTINGS_WINDOW_HEIGHT_DIP * scale).round().max(1.0) as i32;
    let margin_px = (POPOVER_EDGE_MARGIN_DIP * scale).round() as i32;

    let raw_x = bounds.left + (bounds.width() - w_px) / 2;
    let raw_y = bounds.top + (bounds.height() - h_px) / 2;

    let min_x = bounds.left + margin_px;
    let max_x = (bounds.right - margin_px - w_px).max(min_x);
    let min_y = bounds.top + margin_px;
    let max_y = (bounds.bottom - margin_px - h_px).max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);
    RectPx::new(x, y, x + w_px, y + h_px)
}

impl SettingsWindowController {
    /// Attaches native Win32 styling, `MenuSurfaceSubclass`, and `HostBackdropController`
    /// without `FocusDismissSubclass` so Settings remains open until explicitly dismissed.
    pub fn attach_hwnd(
        &mut self,
        handle: &rune::WindowHandle,
        hwnd: isize,
        runtime: &ShellRuntime,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.set_settings_hwnd(hwnd);

        if let Err(err) = configure_spotlight_window(hwnd) {
            eprintln!("[shell-app] Settings configure_spotlight_window failed: {err}");
        }
        match MenuSurfaceSubclass::install(hwnd, true, None, None) {
            Ok(sub) => self.surface_subclass = Some(sub),
            Err(err) => eprintln!("[shell-app] Settings MenuSurfaceSubclass failed: {err}"),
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
            Err(err) => eprintln!("[shell-app] Settings HostBackdropController failed: {err}"),
        }

        if self.pending_open {
            self.pending_open = false;
            let mon = self.resolved_monitor(runtime);
            self.show_on_monitor(mon);
        } else if !self.is_open {
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.hide_settings_window_raw();
            }
        }
    }

    /// Cleans up Win32 compositor state before `Host::release()` tears down the hidden HWND.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        let old_hwnd = self.hwnd;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        if old_hwnd != 0 {
            runtime.set_settings_hwnd(0);
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    pub(super) fn show_or_request_open(&mut self, runtime: &ShellRuntime) {
        let mon = self.resolved_monitor(runtime);
        if self.hwnd == 0 {
            let scale = mon.scale.max(0.5);
            let card_rect = compute_settings_window_card_rect_px(mon);
            let margin = if self.release_on_close {
                POPOVER_SHADOW_MARGIN_DIP
            } else {
                0.0
            };
            let (outer_rect, _) = expand_card_rect_with_shadow_margin_px(card_rect, margin, scale);
            self.pending_open = true;
            self.set_open_state(true);
            runtime.open_settings_window_at((outer_rect.left, outer_rect.top));
            return;
        }
        runtime.open_settings_window_raw();
        self.show_on_monitor(mon);
    }

    pub(super) fn show_on_monitor(&mut self, monitor: MonitorMetrics) {
        if self.hwnd == 0 {
            return;
        }
        let target_scale = monitor.scale.max(0.5);
        let current_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
        if (current_scale - target_scale).abs() > 1e-3 {
            let _ = sync_window_dpi_scale(self.hwnd, monitor.dpi);
        }
        self.dpi_scale = target_scale;

        let card_rect = compute_settings_window_card_rect_px(monitor);
        let margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let (outer_rect, inner_card_client) =
            expand_card_rect_with_shadow_margin_px(card_rect, margin, target_scale);
        let outer_w_dip = (outer_rect.width() as f32) / target_scale;
        let outer_h_dip = (outer_rect.height() as f32) / target_scale;
        let card_offset_dip = (
            (inner_card_client.left as f32) / target_scale,
            (inner_card_client.top as f32) / target_scale,
        );

        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_interactive_client_rect(Some(inner_card_client));
        }
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect.left, outer_rect.top));
        }
        if let Some(bd) = self.backdrop.as_mut() {
            if self.reduce_transparency {
                let _ = bd.hide();
            } else {
                let inset_px = 0.5 / target_scale;
                let region = BackdropRegion::new(
                    card_offset_dip.0 + inset_px,
                    card_offset_dip.1 + inset_px,
                    (SETTINGS_WINDOW_WIDTH_DIP - 2.0 * inset_px).max(0.0),
                    (SETTINGS_WINDOW_HEIGHT_DIP - 2.0 * inset_px).max(0.0),
                    (SETTINGS_WINDOW_CORNER_RADIUS_DIP - inset_px).max(0.0),
                );
                if let Err(err) = bd.update_circular_rounded_region(region, target_scale) {
                    eprintln!("[shell-app] Settings backdrop update failed: {err}");
                }
            }
        }
        if let Err(err) = show_spotlight_window(
            self.hwnd,
            outer_rect,
            SETTINGS_WINDOW_CORNER_RADIUS_DIP,
            target_scale,
            None,
        ) {
            eprintln!("[shell-app] show_spotlight_window(Settings) failed: {err}");
            return;
        }
        self.set_open_state(true);
    }

    /// Initiates native Win32 caption dragging while the pointer is held in the Settings titlebar.
    pub fn begin_titlebar_drag(&self) {
        if self.hwnd == 0 {
            return;
        }
        // SAFETY: Releases active mouse capture and notifies Win32 to begin HTCAPTION drag
        // on our valid owned HWND using asynchronous `SendNotifyMessageW` (never `SendMessageW`).
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendNotifyMessageW(
                HWND(self.hwnd as *mut _),
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(0),
            );
        }
    }

    pub(super) fn hide_and_release_native(&mut self, runtime: &ShellRuntime) {
        if self.hwnd != 0
            && let Err(err) = hide_overlay_window(self.hwnd, self.backdrop.as_mut())
        {
            eprintln!("[shell-app] Settings hide_overlay_window failed: {err}");
        }
        runtime.hide_settings_window_raw();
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
        if let Some(bd) = self.backdrop.as_mut() {
            if backdrop_disabled {
                let _ = bd.hide();
            } else {
                let scale = if self.dpi_scale.is_finite() && self.dpi_scale > 0.0 {
                    self.dpi_scale
                } else {
                    get_hwnd_dpi_scale(self.hwnd).max(0.5)
                };
                let margin = if self.release_on_close {
                    POPOVER_SHADOW_MARGIN_DIP
                } else {
                    0.0
                };
                let inset_px = 0.5 / scale;
                let region = BackdropRegion::new(
                    margin + inset_px,
                    margin + inset_px,
                    (SETTINGS_WINDOW_WIDTH_DIP - 2.0 * inset_px).max(0.0),
                    (SETTINGS_WINDOW_HEIGHT_DIP - 2.0 * inset_px).max(0.0),
                    (SETTINGS_WINDOW_CORNER_RADIUS_DIP - inset_px).max(0.0),
                );
                if let Err(err) = bd.update_circular_rounded_region(region, scale) {
                    eprintln!("[shell-app] Settings in-place backdrop update failed: {err}");
                }
            }
        }
    }
}
