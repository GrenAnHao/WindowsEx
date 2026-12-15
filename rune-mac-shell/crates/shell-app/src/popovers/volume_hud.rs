//! Floating top-right macOS-style Volume HUD window and backdrop controller.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, HostBackdropController, compute_volume_hud_rect_px,
    configure_hud_overlay_window, expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale,
    get_primary_monitor_bounds_px, hide_volume_hud_window, show_volume_hud_window,
    show_volume_hud_window_with_margin, sync_window_click_through_ex_style,
};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, POPOVER_SHADOW_MARGIN_DIP, PopoverContent, VOLUME_HUD_CORNER_RADIUS_DIP,
    VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_MARGIN_RIGHT_DIP, VOLUME_HUD_WIDTH_DIP,
};

use crate::state::ShellRuntime;

/// Non-activating, click-through Tahoe Mini Volume HUD window controller backed by a dedicated
/// windowless `PopoverState` surface so it never steals focus or collides with open menus.
pub struct VolumeHudController {
    hud_handle: rune::AppHandle<shell_ui::PopoverState>,
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    backdrop: Option<HostBackdropController>,
    visible: bool,
    visible_atomic: Arc<AtomicBool>,
    fading: bool,
    pending_show: bool,
    release_on_close: bool,
    last_level: u8,
    last_muted: bool,
}

impl VolumeHudController {
    pub fn new(hud_handle: rune::AppHandle<shell_ui::PopoverState>, release_on_close: bool) -> Self {
        Self {
            hud_handle,
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            backdrop: None,
            visible: false,
            visible_atomic: Arc::new(AtomicBool::new(false)),
            fading: false,
            pending_show: false,
            release_on_close,
            last_level: 0,
            last_muted: false,
        }
    }

    #[allow(dead_code)]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn visible_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.visible_atomic)
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        self.visible_atomic.store(visible, Ordering::Release);
    }

    pub fn attach_hwnd(&mut self, handle: &WindowHandle, hwnd: isize, runtime: &ShellRuntime) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.set_volume_hud_hwnd(hwnd);
        if let Err(err) = configure_hud_overlay_window(hwnd) {
            eprintln!("[shell-app] VolumeHud configure_hud_overlay_window failed: {err}");
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd);
        let init_style = runtime
            .resolved_backdrop_style(BackdropStyle::popover())
            .unwrap_or_else(BackdropStyle::popover);
        match HostBackdropController::attach_with_style(hwnd, init_style) {
            Ok(mut controller) => {
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] VolumeHud HostBackdropController failed: {err}"),
        }
        if self.pending_show && !runtime.is_control_center_open() {
            self.pending_show = false;
            self.present_live(
                runtime.effective_backdrop_disabled(),
                runtime.resolved_backdrop_style(BackdropStyle::popover()),
            );
        } else {
            self.pending_show = false;
            self.set_visible(false);
            let _ = hide_volume_hud_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                self.hud_handle.hide();
            }
        }
    }

    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let old_hwnd = self.hwnd;
        self.backdrop = None;
        self.hwnd = 0;
        self.window_handle = None;
        self.set_visible(false);
        runtime.set_volume_hud_hwnd(0);
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    pub fn show(&mut self, level: u8, muted: bool, runtime: &ShellRuntime, now_ms: u64) {
        // Mutual exclusion: never reveal the mini Volume HUD while Control Center is open.
        if runtime.is_control_center_open() {
            self.hide();
            return;
        }
        let was_visible = self.visible;
        self.set_visible(true);
        self.fading = false;
        self.last_level = level.min(100);
        self.last_muted = muted;
        let locale = runtime.locale();
        let cfg = runtime.current_motion_config();
        let rm = runtime.effective_reduce_motion();
        let rt_flag = runtime.effective_reduce_transparency();
        let bd_disabled = runtime.effective_backdrop_disabled();
        let bd_style = runtime.resolved_backdrop_style(BackdropStyle::popover());
        let ui_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let is_headless = runtime.is_headless;
        let dark = runtime.effective_dark_theme();

        runtime.broadcast_to_all_menubars(move |mb| {
            mb.show_volume_hud(level, muted, now_ms);
        });
        let content = PopoverContent::VolumeHud {
            level: level.min(100),
            muted,
            locale,
        };
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        self.hud_handle.update(move |state, _| {
            state.set_locale(locale);
            if !is_headless {
                state.dark = dark;
            }
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
            state.set_glass_effect_style(ui_glass);
            if was_visible {
                state.switch_content(content);
            } else {
                state.open(content);
            }
        });

        if self.hwnd == 0 {
            if !self.release_on_close {
                return;
            }
            let est_scale = (runtime.current_layout().scale as f32).max(0.5);
            let monitor = get_primary_monitor_bounds_px();
            let rect_px = compute_volume_hud_rect_px(
                VOLUME_HUD_MARGIN_RIGHT_DIP,
                MENUBAR_HEIGHT_DIP,
                (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                monitor,
                est_scale,
            );
            let (outer_px, _) = expand_card_rect_with_shadow_margin_px(
                rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                est_scale,
            );
            self.pending_show = true;
            self.hud_handle.set_position((outer_px.left, outer_px.top));
            self.hud_handle.show();
            return;
        }
        self.hud_handle.show();
        self.present_live(bd_disabled, bd_style);
    }

    /// Immediately clears & hides the Volume HUD (no 250ms translucent empty-glass fade-out).
    #[allow(dead_code)]
    pub fn begin_fade_out(&mut self) {
        self.hide();
    }

    pub fn hide(&mut self) {
        if !self.visible && !self.pending_show {
            return;
        }
        self.set_visible(false);
        self.fading = false;
        self.pending_show = false;
        if self.hwnd != 0 {
            let _ = hide_volume_hud_window(self.hwnd, self.backdrop.as_mut());
        }
        self.hud_handle.update(|state, _| {
            state.close();
        });
        if self.release_on_close {
            self.hud_handle.hide();
        }
    }

    pub fn sync_reduce_transparency_backdrop(
        &mut self,
        backdrop_disabled: bool,
        runtime: &ShellRuntime,
    ) {
        let style = runtime.resolved_backdrop_style(BackdropStyle::popover());
        if self.visible && self.hwnd != 0 {
            self.present_live(backdrop_disabled, style);
        } else if let (Some(bd), Some(s)) = (self.backdrop.as_mut(), style) {
            let _ = bd.set_style(s);
        }
    }

    fn present_live(&mut self, backdrop_disabled: bool, backdrop_style: Option<BackdropStyle>) {
        if self.hwnd == 0 {
            return;
        }
        if !backdrop_disabled
            && let (Some(bd), Some(style)) = (self.backdrop.as_mut(), backdrop_style)
        {
            let _ = bd.set_style(style);
        }
        self.dpi_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
        let monitor = get_primary_monitor_bounds_px();
        let rect_px = compute_volume_hud_rect_px(
            VOLUME_HUD_MARGIN_RIGHT_DIP,
            MENUBAR_HEIGHT_DIP,
            (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
            monitor,
            self.dpi_scale,
        );
        let _ = sync_window_click_through_ex_style(self.hwnd, true);
        if self.release_on_close {
            let (outer_px, inner_card_client) = expand_card_rect_with_shadow_margin_px(
                rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                self.dpi_scale,
            );
            let outer_w_dip = (outer_px.width() as f32) / self.dpi_scale;
            let outer_h_dip = (outer_px.height() as f32) / self.dpi_scale;
            let card_offset_dip = (
                (inner_card_client.left as f32) / self.dpi_scale,
                (inner_card_client.top as f32) / self.dpi_scale,
            );
            if let Some(wh) = &self.window_handle {
                wh.resize_instant((outer_w_dip, outer_h_dip));
                wh.set_position((outer_px.left, outer_px.top));
            }
            let mut hidden_backdrop = None;
            let active_backdrop = if backdrop_disabled {
                if let Some(bd) = self.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                &mut hidden_backdrop
            } else {
                &mut self.backdrop
            };
            if let Err(err) = show_volume_hud_window_with_margin(
                self.hwnd,
                active_backdrop,
                outer_px,
                card_offset_dip,
                (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                VOLUME_HUD_CORNER_RADIUS_DIP,
                self.dpi_scale,
            ) {
                eprintln!("[shell-app] show_volume_hud_window_with_margin failed: {err}");
            }
        } else {
            if let Some(wh) = &self.window_handle {
                wh.resize_instant((VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP));
                wh.set_position((rect_px.left, rect_px.top));
            }
            let backdrop = if backdrop_disabled {
                if let Some(bd) = self.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                None
            } else {
                self.backdrop.as_mut()
            };
            if let Err(err) = show_volume_hud_window(
                self.hwnd,
                rect_px,
                VOLUME_HUD_CORNER_RADIUS_DIP,
                self.dpi_scale,
                backdrop,
            ) {
                eprintln!("[shell-app] show_volume_hud_window failed: {err}");
            }
        }
    }
}

