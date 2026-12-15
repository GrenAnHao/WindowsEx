use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, ClickThroughSubclass, HostBackdropController, InteractiveHitRegions,
    PendingDpiSlot, RectPx, ensure_shell_overlay_topmost, set_shell_overlay_fullscreen_hidden,
    sync_window_click_through_ex_style,
};
use shell_ui::{DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip};
use shell_win32::OleDropTargetGuard;

use crate::layout::ShellWindowLayout;
use crate::state::{DOCK_FISHEYE_HEADROOM_DIP, ShellRuntime};

use super::vsync_bridge::{
    DOCK_VSYNC_HANDLES, DOCK_VSYNC_HIDDEN, DOCK_VSYNC_POPOVER_OPEN,
    compute_effective_dock_hit_rect_px, dock_backdrop_region, keep_open_popover_above_dock,
    reset_dock_vsync_hit_cache,
};

/// Extra vertical hit-test headroom (in DIPs) above the resting Dock squircle pill so
/// hovering the upper portion of 1.48x magnified icons never drops into `HTTRANSPARENT`.
pub(super) const DOCK_HIT_HEADROOM_DIP: f32 = DOCK_FISHEYE_HEADROOM_DIP;

/// Live Win32 compositor attachment for the Dock window (retained for the lifetime of the app).
pub(crate) struct DockCompositorState {
    // Declare OLE drop guard before `window_handle` so `RevokeDragDrop` runs while the HWND is live.
    pub(crate) ole_drop_guard: Option<OleDropTargetGuard>,
    pub(crate) window_handle: Option<WindowHandle>,
    pub(crate) hwnd: isize,
    pub(crate) dpi_scale: f32,
    pub(crate) window_pos_px: (i32, i32),
    pub(crate) window_size_px: (i32, i32),
    pub(crate) auto_hidden: bool,
    pub(crate) fullscreen_hidden: bool,
    pub(crate) reduce_transparency: bool,
    pub(crate) hit_regions: InteractiveHitRegions,
    pub(crate) runtime: Option<Weak<ShellRuntime>>,
    pub(crate) subclass: Option<ClickThroughSubclass>,
    pub(crate) pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    pub(crate) backdrop: Option<HostBackdropController>,
    pub(crate) applied_backdrop_style: Option<BackdropStyle>,
    pub(crate) latest_bounds: Option<DockBoundsDip>,
    pub(crate) latest_hit_rect: Option<DockBoundsDip>,
    pub(crate) last_hit_rect_px: Option<RectPx>,
}

impl DockCompositorState {
    pub(crate) fn new() -> Self {
        Self {
            ole_drop_guard: None,
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            window_pos_px: (0, 0),
            window_size_px: (1920, DOCK_WINDOW_HEIGHT_DIP as i32),
            auto_hidden: false,
            fullscreen_hidden: false,
            reduce_transparency: false,
            hit_regions: InteractiveHitRegions::new(),
            runtime: None,
            subclass: None,
            pending_dpi_slot: None,
            backdrop: None,
            applied_backdrop_style: None,
            latest_bounds: None,
            latest_hit_rect: None,
            last_hit_rect_px: None,
        }
    }

    pub(crate) fn bind_runtime(&mut self, runtime: &Arc<ShellRuntime>) {
        self.hit_regions = runtime.dock_hit_regions.clone();
        self.runtime = Some(Arc::downgrade(runtime));
    }

    pub(crate) fn sync_vsync_hidden_flag(&self) {
        DOCK_VSYNC_HIDDEN.store(
            self.auto_hidden || self.fullscreen_hidden,
            Ordering::Release,
        );
    }

    pub(crate) fn sync_presented_hide_progress(&self, hide_progress: f32) {
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            let prev = rt.dock_hide_progress();
            rt.set_dock_hide_progress(hide_progress);
            if prev < shell_ui::HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS
                && hide_progress >= shell_ui::HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS
            {
                rt.notify_autohide_poller();
            }
        }
    }

    pub(crate) fn set_auto_hidden(&mut self, hidden: bool) {
        self.set_auto_hidden_with_topmost(hidden, true);
    }

    pub(crate) fn set_auto_hidden_with_topmost(&mut self, hidden: bool, allow_topmost: bool) {
        self.auto_hidden = hidden;
        self.sync_vsync_hidden_flag();
        self.last_hit_rect_px = None;
        reset_dock_vsync_hit_cache();
        self.hit_regions.set_click_through_all(hidden);
        if hidden {
            if let Some(sub) = self.subclass.as_ref()
                && sub.is_pointer_drag_capturing()
            {
                let _ = sub.end_pointer_drag_capture();
            }
            // Hidden Dock MUST return HTTRANSPARENT unconditionally across the ENTIRE Dock HWND
            // (including the bottom edge) so bottom scrollbars/status bars remain 100% clickable.
            self.hit_regions.clear();
            if self.hwnd != 0 {
                let _ = sync_window_click_through_ex_style(self.hwnd, true);
            }
        } else if self.hwnd != 0
            && !self.fullscreen_hidden
            && allow_topmost
            && !self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|rt| rt.is_screenshot_yield_active())
        {
            // Re-assert HWND_TOPMOST without moving, resizing, or activating (`SWP_NOMOVE |
            // SWP_NOSIZE`) so Bottom-Edge Peek rises above maximized windows with 0 surface resize.
            let _ = ensure_shell_overlay_topmost(self.hwnd);
            if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
                keep_open_popover_above_dock(&rt);
            }
        }
        if let Some(bounds) = self.latest_bounds {
            self.apply_bounds(bounds);
        }
    }

    #[inline]
    pub(crate) fn is_fullscreen_hidden(&self) -> bool {
        self.fullscreen_hidden
    }

    pub(crate) fn set_fullscreen_hidden(
        &mut self,
        hidden: bool,
        currently_auto_hidden: bool,
        resting_bounds: DockBoundsDip,
    ) {
        self.fullscreen_hidden = hidden;
        self.last_hit_rect_px = None;
        reset_dock_vsync_hit_cache();
        if self.hwnd == 0 {
            self.sync_vsync_hidden_flag();
            return;
        }
        if hidden {
            self.sync_vsync_hidden_flag();
            if let Some(sub) = self.subclass.as_ref() {
                sub.set_paint_suppressed(true);
                if sub.is_pointer_drag_capturing() {
                    let _ = sub.end_pointer_drag_capture();
                }
            }
            self.hit_regions.set_click_through_all(true);
            self.hit_regions.clear();
            if let Err(err) =
                set_shell_overlay_fullscreen_hidden(self.hwnd, true, self.backdrop.as_mut(), None)
            {
                eprintln!("[shell-app] Dock set_shell_overlay_fullscreen_hidden(true) failed: {err}");
            }
        } else {
            self.auto_hidden = currently_auto_hidden;
            self.sync_vsync_hidden_flag();
            if let Some(sub) = self.subclass.as_ref() {
                sub.set_paint_suppressed(false);
            }
            if let Err(err) =
                set_shell_overlay_fullscreen_hidden(self.hwnd, false, self.backdrop.as_mut(), None)
            {
                eprintln!(
                    "[shell-app] Dock set_shell_overlay_fullscreen_hidden(false) failed: {err}"
                );
            }
            if currently_auto_hidden {
                let settled = DockBoundsDip {
                    y: resting_bounds.y + DOCK_AUTO_HIDE_OFFSET_Y_DIP,
                    ..resting_bounds
                };
                self.latest_bounds = Some(settled);
                self.hit_regions.set_click_through_all(true);
                self.hit_regions.clear();
                let _ = sync_window_click_through_ex_style(self.hwnd, true);
                if let Some(backdrop) = self.backdrop.as_mut() {
                    let _ = backdrop.hide();
                }
            } else {
                self.hit_regions.set_click_through_all(false);
                let bounds = self.latest_bounds.unwrap_or(resting_bounds);
                self.apply_bounds(bounds);
            }
        }
    }

    /// Synchronizes DirectComposition `HostBackdrop` and `InteractiveHitRegions` strictly AFTER
    /// Rune presents the matching DX12 frame (`App::on_frame_drawn`), guaranteeing 1:1 lockstep
    /// dual-slot commits with zero mid-frame tearing and zero per-mousemove Win32 churn.
    pub(crate) fn sync_presented_frame(
        &mut self,
        bounds: DockBoundsDip,
        hit_rect_dip: DockBoundsDip,
        reduce_transparency: bool,
    ) {
        self.reduce_transparency = reduce_transparency;
        self.latest_bounds = Some(bounds);
        self.latest_hit_rect = Some(hit_rect_dip);
        let popover_open = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|rt| {
                rt.publish_dock_anim_x_span(bounds.x, bounds.x + bounds.width);
                rt.publish_dock_pill_height_dip(bounds.height);
                rt.is_dock_popover_open()
            })
            .unwrap_or(false);
        DOCK_VSYNC_POPOVER_OPEN.store(popover_open, Ordering::Release);
        if self.fullscreen_hidden {
            return;
        }
        let scale = self.dpi_scale.max(0.5);

        let (backdrop_disabled, desired_backdrop_style) = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or_else(
                || {
                    (
                        reduce_transparency,
                        (!reduce_transparency).then(BackdropStyle::dock_and_menubar),
                    )
                },
                |rt| {
                    (
                        rt.effective_backdrop_disabled(),
                        rt.resolved_backdrop_style(BackdropStyle::dock_and_menubar()),
                    )
                },
            );

        if self.auto_hidden {
            self.hit_regions.set_click_through_all(true);
            self.hit_regions.clear();
            self.last_hit_rect_px = None;
            let window_h_dip = (self.window_size_px.1 as f32) / scale;
            let rt_reduce_motion = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|rt| rt.effective_reduce_motion());
            if backdrop_disabled || rt_reduce_motion || bounds.y >= window_h_dip - 1.0 {
                if let Some(backdrop) = self.backdrop.as_mut() {
                    let _ = backdrop.hide();
                }
            } else if let Some(backdrop) = self.backdrop.as_mut() {
                if let Some(style) = desired_backdrop_style
                    && self.applied_backdrop_style != Some(style)
                    && backdrop.set_style(style).is_ok()
                {
                    self.applied_backdrop_style = Some(style);
                }
                if backdrop.bounds_clip_size_px() != Some(self.window_size_px) {
                    let _ = backdrop.set_bounds_clip_px(
                        self.window_size_px.0 as f32,
                        self.window_size_px.1 as f32,
                    );
                }
                if let Some(region) = dock_backdrop_region(bounds, window_h_dip, scale) {
                    let _ = backdrop.update_circular_rounded_region(region, scale);
                } else {
                    let _ = backdrop.hide();
                }
            }
            return;
        }

        self.hit_regions.set_click_through_all(false);
        let hit_rect =
            compute_effective_dock_hit_rect_px(bounds, hit_rect_dip, popover_open, scale);
        if self.last_hit_rect_px != Some(hit_rect) {
            self.last_hit_rect_px = Some(hit_rect);
            if hit_rect.is_empty() {
                self.hit_regions.clear();
            } else {
                self.hit_regions.set_single_region(hit_rect);
            }
            DOCK_VSYNC_HANDLES.with(|cell| {
                if let Some(h) = cell.borrow_mut().as_mut() {
                    h.last_hit_rect_px = Some(hit_rect);
                }
            });
        }

        if let Some(backdrop) = self.backdrop.as_mut() {
            if backdrop.bounds_clip_size_px() != Some(self.window_size_px) {
                let _ = backdrop.set_bounds_clip_px(
                    self.window_size_px.0 as f32,
                    self.window_size_px.1 as f32,
                );
            }
            let window_h_dip = (self.window_size_px.1 as f32) / scale;
            if backdrop_disabled {
                let _ = backdrop.hide();
            } else if let Some(region) = dock_backdrop_region(bounds, window_h_dip, scale) {
                if let Some(style) = desired_backdrop_style
                    && self.applied_backdrop_style != Some(style)
                    && backdrop.set_style(style).is_ok()
                {
                    self.applied_backdrop_style = Some(style);
                }
                if let Err(err) = backdrop.update_circular_rounded_region(region, scale) {
                    eprintln!(
                        "[shell-app] Dock HostBackdrop update_circular_rounded_region failed: {err}"
                    );
                }
            } else {
                let _ = backdrop.hide();
            }
        }
    }

    /// Lightweight `on_bounds_changed` metadata mirror: publishes live animated X span and pill
    /// height into `ShellRuntime` without forcing a pre-`Present` DirectComposition commit while
    /// active VSync frames synchronize `HostBackdrop` post-`Present` in `sync_presented_frame`.
    pub(crate) fn record_bounds_from_callback(&mut self, bounds: DockBoundsDip) {
        self.latest_bounds = Some(bounds);
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            rt.publish_dock_anim_x_span(bounds.x, bounds.x + bounds.width);
            rt.publish_dock_pill_height_dip(bounds.height);
            self.reduce_transparency = rt.effective_reduce_transparency();
            DOCK_VSYNC_POPOVER_OPEN.store(rt.is_dock_popover_open(), Ordering::Release);
        }
        // Only apply immediately during auto-hide retraction teardown or headless mode; visible
        // hover/slide frames commit `HostBackdrop` strictly post-Present inside `on_frame_drawn`.
        if self.auto_hidden || self.hwnd == 0 {
            self.apply_bounds(bounds);
        }
    }

    pub(crate) fn apply_bounds(&mut self, bounds: DockBoundsDip) {
        let fallback_hit = self.latest_hit_rect.unwrap_or_else(|| {
            let headroom_dip = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .map(|rt| {
                    if rt.is_dock_popover_open() {
                        return 0.0;
                    }
                    let lay = rt.current_dock_layout();
                    let m = lay.dock_scale_metrics();
                    let lift =
                        (m.effective_icon_dip * (lay.dock_layout_config.max_scale - 1.0)).max(0.0);
                    (lift + 6.0).max(DOCK_HIT_HEADROOM_DIP)
                })
                .unwrap_or(DOCK_HIT_HEADROOM_DIP);
            let hit_y = (bounds.y - headroom_dip).max(0.0);
            DockBoundsDip {
                x: bounds.x,
                y: hit_y,
                width: bounds.width,
                height: bounds.height + (bounds.y - hit_y),
                radius: bounds.radius,
            }
        });
        let reduce_transparency = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or(self.reduce_transparency, |rt| {
                rt.effective_reduce_transparency()
            });
        self.sync_presented_frame(bounds, fallback_hit, reduce_transparency);
    }

    #[allow(dead_code)]
    pub(crate) fn latest_horizontal_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        self.latest_bounds
            .map_or((fallback.x, fallback.x + fallback.width), |b| {
                (b.x, b.x + b.width)
            })
    }

    #[allow(dead_code)]
    pub(crate) fn hit_contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        let client_x = screen_x - self.window_pos_px.0;
        let client_y = screen_y - self.window_pos_px.1;
        self.hit_regions.contains_point(client_x, client_y)
    }

    /// Updates cached Dock compositor geometry metadata prior to a lock-free atomic `SetWindowPos`.
    /// NEVER invokes `SetWindowPos` while `&mut self` (`Mutex<DockCompositorState>`) is locked.
    pub(crate) fn apply_layout_metadata_only(
        &mut self,
        _layout: ShellWindowLayout,
        pos_px: (i32, i32),
        size_px: (i32, i32),
        dpi_scale: f32,
    ) {
        let clamped_scale = dpi_scale.max(0.5);
        let geometry_or_dpi_changed =
            self.window_size_px != size_px || (self.dpi_scale - clamped_scale).abs() > 1e-3;
        self.window_pos_px = pos_px;
        self.window_size_px = size_px;
        self.dpi_scale = clamped_scale;
        self.last_hit_rect_px = None;
        self.latest_hit_rect = None;
        if geometry_or_dpi_changed {
            self.latest_bounds = None;
        }
        if let Some(ref sub) = self.subclass {
            sub.set_cached_dpi_scale(self.dpi_scale);
        }
        if let Some(ref mut backdrop) = self.backdrop {
            let _ = backdrop.set_bounds_clip_px(size_px.0 as f32, size_px.1 as f32);
        }
    }

    pub(crate) fn post_state_updated(&self) -> bool {
        self.subclass
            .as_ref()
            .is_some_and(ClickThroughSubclass::post_state_updated)
    }

    pub(crate) fn set_anim_timer_active(&self, active: bool) {
        if let Some(ref sub) = self.subclass {
            sub.set_anim_timer_active(active);
        }
    }
}
