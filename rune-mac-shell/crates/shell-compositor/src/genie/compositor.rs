//! Tick-driven multi-slot concurrent GPU Genie compositor sharing one D3D11 + DirectComposition
//! device and shader pipeline across all simultaneously animating windows.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};
use windows::Win32::Graphics::Dwm::DwmFlush;

use super::d3d11_pipeline::GenieGpuPipeline;
use super::geometry::{
    GENIE_MESH_ROWS, GenieAnimationStyle, GenieLook, GenieRect, compute_animation_alpha,
    compute_animation_mesh_rows_into, compute_genie_mesh_rows,
};
use super::handoff::LiveTextureUpdate;
use super::pacing::{pace_genie_frame, wait_dwm_flush_or_vblank};
use super::pool::{
    MAX_CONCURRENT_GENIE_SLOTS, SlotAcquireError, SlotAcquireKind, SlotPool, compute_slot_area,
    select_fastest_refresh_period_s, slot_area_covers_rect,
};
use super::slot_surface::GenieSlotSurface;
use crate::timer::{HighResTimerPeriodGuard, HighResWaitTimer, query_monitor_refresh_period_s};
use crate::{CompositorError, Result};

/// Parameters supplied to [`GpuGenieCompositor::open_slot`] to initialize and display Frame 0 for
/// a single concurrent window animation slot.
pub struct GenieSlotOpenParams<'a> {
    /// Initial CPU BGRA snapshot bytes (may be empty if `initial_live_texture` is supplied).
    pub initial_bgra: &'a [u8],
    pub tex_w: u32,
    pub tex_h: u32,
    /// Optional initial live GPU texture (e.g. already-arrived WGC frame) applied before Frame 0.
    pub initial_live_texture: Option<LiveTextureUpdate>,
    pub win: GenieRect,
    pub icon: GenieRect,
    pub look: GenieLook,
    /// Normalized initial progress `u` (`0.0` = intact window, `1.0` = Dock slot).
    pub initial_u: f32,
    pub style: GenieAnimationStyle,
    pub reduce_motion: bool,
    /// `HWND` to insert behind (typically the topmost Dock `HWND`; `0` = `HWND_TOPMOST`).
    pub insert_after_hwnd: isize,
}

struct ActiveGenieSlot {
    surface: GenieSlotSurface,
    win: GenieRect,
    icon: GenieRect,
    look: GenieLook,
    style: GenieAnimationStyle,
    reduce_motion: bool,
    insert_after_hwnd: isize,
    win_rect_px: (i32, i32, i32, i32),
    monitor_period_s: Option<f64>,
    static_rows: Option<Vec<(f64, f64, f64)>>,
    hold_rows: Vec<(f64, f64, f64)>,
}

impl ActiveGenieSlot {
    fn new(surface: GenieSlotSurface) -> Self {
        Self {
            surface,
            win: GenieRect::default(),
            icon: GenieRect::default(),
            look: GenieLook::flat(1.0, 1.0),
            style: GenieAnimationStyle::Genie,
            reduce_motion: false,
            insert_after_hwnd: 0,
            win_rect_px: (0, 0, 0, 0),
            monitor_period_s: None,
            static_rows: None,
            hold_rows: Vec::new(),
        }
    }

    fn reset_for_idle(&mut self, pipeline: &GenieGpuPipeline) {
        self.surface.hide_and_release(pipeline);
        self.static_rows = None;
        self.hold_rows.clear();
        self.monitor_period_s = None;
        self.win_rect_px = (0, 0, 0, 0);
        self.insert_after_hwnd = 0;
        self.style = GenieAnimationStyle::Genie;
    }
}

/// Multi-channel concurrent GPU Genie compositor sharing one `ID3D11Device`,
/// `ID3D11DeviceContext`, `IDCompositionDevice`, and shader pipeline across up to
/// [`MAX_CONCURRENT_GENIE_SLOTS`] simultaneously animating windows.
///
/// Each active `hwnd` owns an independent lightweight overlay `HWND` + `IDXGISwapChain1` +
/// DirectComposition target/visual + 4x MSAA RT + sheet/underlay textures so entering, resizing,
/// or closing window B never resizes or jitters window A's swapchain.
pub struct GpuGenieCompositor {
    pipeline: GenieGpuPipeline,
    slots: SlotPool<ActiveGenieSlot>,
    rows_scratch: Vec<(f64, f64, f64)>,
    wait_timer: HighResWaitTimer,
    timer_period_guard: Option<HighResTimerPeriodGuard>,
    last_present: Instant,
}

impl GpuGenieCompositor {
    /// Creates a shared D3D11 + DirectComposition multi-slot Genie compositor with default
    /// concurrent capacity ([`MAX_CONCURRENT_GENIE_SLOTS`]).
    pub fn new() -> Result<Self> {
        Self::with_max_slots(MAX_CONCURRENT_GENIE_SLOTS)
    }

    /// Creates a shared multi-slot Genie compositor with custom concurrent capacity (clamped to
    /// `1..=MAX_CONCURRENT_GENIE_SLOTS`).
    pub fn with_max_slots(max_slots: usize) -> Result<Self> {
        let pipeline = GenieGpuPipeline::new()?;
        Ok(Self {
            pipeline,
            slots: SlotPool::new(max_slots),
            rows_scratch: Vec::with_capacity(GENIE_MESH_ROWS + 1),
            wait_timer: HighResWaitTimer::new(),
            timer_period_guard: None,
            last_present: Instant::now(),
        })
    }

    /// Shared D3D11 hardware device (`ID3D10Multithread` enabled) for zero-copy WGC capture.
    #[inline]
    pub fn d3d11_device(&self) -> &ID3D11Device {
        &self.pipeline.dev
    }

    /// Shared immediate D3D11 device context.
    #[inline]
    pub fn d3d11_context(&self) -> &ID3D11DeviceContext {
        &self.pipeline.ctx
    }

    /// Opens (or reuses) a lightweight slot surface for `hwnd`, uploads the initial snapshot or
    /// live WGC texture, draws & presents Frame 0 at `params.initial_u`, commits DirectComposition,
    /// and reveals the slot window with `SWP_SHOWWINDOW | SWP_NOACTIVATE`.
    ///
    /// Preserves the zero-flash invariant: Frame 0 is already presented and visible on screen
    /// before the caller waits one shared VBlank/DWM Flush and cloaks/minimizes the real window.
    pub fn open_slot(&mut self, hwnd: isize, params: GenieSlotOpenParams<'_>) -> Result<()> {
        let pipeline = &self.pipeline;
        let kind = match self
            .slots
            .acquire(hwnd, || GenieSlotSurface::new(pipeline).map(ActiveGenieSlot::new))
        {
            Ok((_, kind)) => kind,
            Err(Ok(SlotAcquireError::InvalidHwnd)) => return Err(CompositorError::InvalidHwnd(hwnd)),
            Err(Ok(SlotAcquireError::CapacityReached { max_slots })) => {
                return Err(CompositorError::win32(
                    "GenieSlotLimit",
                    format!("concurrent Genie slot capacity ({max_slots}) reached"),
                ));
            }
            Err(Err(err)) => return Err(err),
        };

        let init_res = self.init_and_reveal_slot(hwnd, params);
        if let Err(err) = init_res {
            if kind != SlotAcquireKind::ReusedActive {
                self.close_slot(hwnd);
            }
            return Err(err);
        }

        if self.timer_period_guard.is_none() && self.slots.active_len() > 0 {
            self.timer_period_guard = Some(HighResTimerPeriodGuard::acquire());
            self.last_present = Instant::now();
        }
        Ok(())
    }

    fn init_and_reveal_slot(&mut self, hwnd: isize, params: GenieSlotOpenParams<'_>) -> Result<()> {
        let (ox, oy, ow, oh) = compute_slot_area(params.win, params.icon);
        let win_rect_px = (
            params.win.x.round() as i32,
            params.win.y.round() as i32,
            params.win.right().round() as i32,
            params.win.bottom().round() as i32,
        );
        let monitor_period_s = query_monitor_refresh_period_s(Some(win_rect_px));

        let slot = self
            .slots
            .get_active_mut(hwnd)
            .ok_or(CompositorError::InvalidHwnd(hwnd))?;

        slot.surface
            .set_area(&self.pipeline, ox, oy, ow, oh, params.insert_after_hwnd)?;
        slot.surface.underlay_texture = None;
        slot.surface.live_underlay_enabled = false;

        if !params.initial_bgra.is_empty() || params.tex_w > 0 || params.tex_h > 0 {
            slot.surface.update_texture_bgra(
                &self.pipeline,
                params.initial_bgra,
                params.tex_w,
                params.tex_h,
            )?;
        }
        if let Some(live) = params.initial_live_texture {
            slot.surface
                .update_texture_from_d3d11(&self.pipeline, &live.texture, live.crop)?;
        }
        if !slot.surface.has_live_texture() {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "missing initial BGRA buffer and no active GPU texture",
            ));
        }

        slot.win = params.win;
        slot.icon = params.icon;
        slot.look = params.look;
        slot.style = params.style;
        slot.reduce_motion = params.reduce_motion;
        slot.insert_after_hwnd = params.insert_after_hwnd;
        slot.win_rect_px = win_rect_px;
        slot.monitor_period_s = monitor_period_s;
        slot.hold_rows = compute_genie_mesh_rows(params.win, params.icon, 0.0);
        slot.static_rows = params
            .reduce_motion
            .then(|| compute_genie_mesh_rows(params.win, params.icon, 0.0));

        let origin = (
            f64::from(slot.surface.origin.0),
            f64::from(slot.surface.origin.1),
        );
        let u0 = if params.initial_u.is_finite() {
            params.initial_u.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha0 = compute_animation_alpha(slot.style, u0, params.reduce_motion, 1.0);
        if let Some(rows) = slot.static_rows.as_ref() {
            slot.surface
                .draw_active_frame(&self.pipeline, rows, slot.look, origin, alpha0)?;
        } else {
            compute_animation_mesh_rows_into(
                slot.style,
                slot.win,
                slot.icon,
                f64::from(u0),
                &mut self.rows_scratch,
            );
            let mut frame_look = slot.look;
            frame_look.radius =
                slot.look.radius + (slot.look.radius.max(12.0) - slot.look.radius) * u0;
            slot.surface.draw_active_frame(
                &self.pipeline,
                &self.rows_scratch,
                frame_look,
                origin,
                alpha0,
            )?;
        }
        slot.surface
            .reveal_frame0(&self.pipeline, params.insert_after_hwnd);
        Ok(())
    }

    /// Zero-flicker GPU-to-GPU live texture hot-swap for `hwnd`'s slot.
    pub fn update_slot_live_texture(
        &mut self,
        hwnd: isize,
        update: LiveTextureUpdate,
    ) -> Result<()> {
        let slot = self
            .slots
            .get_active_mut(hwnd)
            .ok_or(CompositorError::InvalidHwnd(hwnd))?;
        slot.surface
            .update_texture_from_d3d11(&self.pipeline, &update.texture, update.crop)
    }

    /// Uploads a CPU-side BGRA buffer into `hwnd`'s slot texture.
    pub fn update_slot_bgra(&mut self, hwnd: isize, bgra: &[u8], w: u32, h: u32) -> Result<()> {
        let slot = self
            .slots
            .get_active_mut(hwnd)
            .ok_or(CompositorError::InvalidHwnd(hwnd))?;
        slot.surface
            .update_texture_bgra(&self.pipeline, bgra, w, h)
    }

    /// Enables or disables the opaque underlay for `hwnd`'s slot (used during Path B
    /// `HandoffHold`). Returns `true` when the live underlay is active.
    pub fn set_slot_live_underlay(&mut self, hwnd: isize, enabled: bool) -> bool {
        let Some(slot) = self.slots.get_active_mut(hwnd) else {
            return false;
        };
        if enabled {
            slot.surface.begin_live_underlay()
        } else {
            slot.surface.end_live_underlay();
            slot.surface.live_underlay_active()
        }
    }

    /// Returns `true` if `hwnd`'s slot currently has an active/live texture uploaded.
    #[inline]
    pub fn slot_has_live_texture(&self, hwnd: isize) -> bool {
        self.slots
            .get_active(hwnd)
            .is_some_and(|slot| slot.surface.has_live_texture())
    }

    /// Returns `true` if `hwnd` currently has an open active slot.
    #[inline]
    pub fn has_slot(&self, hwnd: isize) -> bool {
        self.slots.contains_active(hwnd)
    }

    /// Draws and presents one frame for `hwnd`'s slot (normal genie morph or `HandoffHold` frame)
    /// and immediately commits DirectComposition.
    pub fn draw_slot_frame(
        &mut self,
        hwnd: isize,
        u: f32,
        opacity: f32,
        holding: bool,
        icon_override: Option<GenieRect>,
        ensure_z_after: Option<isize>,
    ) -> Result<()> {
        self.draw_slot_frame_deferred(hwnd, u, opacity, holding, icon_override, ensure_z_after)?;
        self.pipeline.commit();
        Ok(())
    }

    /// Draws and presents one frame for `hwnd`'s slot without committing DirectComposition yet so
    /// multi-slot frame loops can batch all slots into a single `commit()` per VBlank.
    pub fn draw_slot_frame_deferred(
        &mut self,
        hwnd: isize,
        u: f32,
        opacity: f32,
        holding: bool,
        icon_override: Option<GenieRect>,
        ensure_z_after: Option<isize>,
    ) -> Result<()> {
        let slot = self
            .slots
            .get_active_mut(hwnd)
            .ok_or(CompositorError::InvalidHwnd(hwnd))?;

        if let Some(new_icon) = icon_override {
            slot.icon = new_icon;
            if !slot_area_covers_rect(slot.surface.origin, slot.surface.size, new_icon) {
                let (ox, oy, ow, oh) = compute_slot_area(slot.win, slot.icon);
                let z_after = ensure_z_after.unwrap_or(slot.insert_after_hwnd);
                slot.surface
                    .set_area(&self.pipeline, ox, oy, ow, oh, z_after)?;
            }
        }

        if let Some(z_after) = ensure_z_after {
            slot.surface.ensure_z_order(z_after);
        }

        let origin = (
            f64::from(slot.surface.origin.0),
            f64::from(slot.surface.origin.1),
        );
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };

        if holding {
            if !slot.surface.live_underlay_active() && slot.surface.underlay_texture.is_none() {
                slot.surface.begin_live_underlay();
            }
            if let Some(rows) = slot.static_rows.as_ref() {
                slot.surface
                    .draw_hold_frame(&self.pipeline, rows, slot.look, origin, opacity)?;
            } else {
                slot.surface.draw_hold_frame(
                    &self.pipeline,
                    &slot.hold_rows,
                    slot.look,
                    origin,
                    opacity,
                )?;
            }
        } else {
            if slot.surface.live_underlay_enabled {
                slot.surface.end_live_underlay();
            }
            let u = if u.is_finite() {
                u.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(rows) = slot.static_rows.as_ref() {
                slot.surface.draw_active_frame(
                    &self.pipeline,
                    rows,
                    slot.look,
                    origin,
                    (1.0 - u) * opacity,
                )?;
            } else {
                compute_animation_mesh_rows_into(
                    slot.style,
                    slot.win,
                    slot.icon,
                    f64::from(u),
                    &mut self.rows_scratch,
                );
                let tail_alpha =
                    compute_animation_alpha(slot.style, u, slot.reduce_motion, opacity);
                let mut frame_look = slot.look;
                frame_look.radius =
                    slot.look.radius + (slot.look.radius.max(12.0) - slot.look.radius) * u;
                slot.surface.draw_active_frame(
                    &self.pipeline,
                    &self.rows_scratch,
                    frame_look,
                    origin,
                    tail_alpha,
                )?;
            }
        }

        Ok(())
    }

    /// Commits pending DirectComposition updates on the shared device.
    #[inline]
    pub fn commit(&self) {
        self.pipeline.commit();
    }

    /// Hides and releases `hwnd`'s slot buffers (shrinking its SwapChain to `1x1` and returning
    /// the lightweight surface to the idle pool) without disturbing any other active slot.
    pub fn close_slot(&mut self, hwnd: isize) {
        let pipeline = &self.pipeline;
        self.slots.release(hwnd, |slot| slot.reset_for_idle(pipeline));
        if self.slots.active_len() == 0 {
            self.timer_period_guard = None;
        }
    }

    /// Destroys all pooled idle slot surfaces (freeing their HWNDs and SwapChains).
    pub fn release_idle_slots(&mut self) {
        let pipeline = &self.pipeline;
        self.slots.drain_idle(|slot| slot.reset_for_idle(pipeline));
    }

    /// Closes all active slots and destroys all idle slot surfaces.
    pub fn release_all_slots(&mut self) {
        let pipeline = &self.pipeline;
        self.slots.drain_all(|slot| slot.reset_for_idle(pipeline));
        self.timer_period_guard = None;
    }

    /// Pumps Win32 messages strictly for Genie overlay HWNDs owned by this compositor (never
    /// draining unrelated Dock/MenuBar windows or thread-level `WM_QUIT` on the same thread).
    #[inline]
    pub fn pump_all_messages(&self) {
        for slot in self.slots.active_values() {
            self.pipeline.pump_hwnd_messages(slot.surface.hwnd);
        }
        for slot in self.slots.idle_values() {
            self.pipeline.pump_hwnd_messages(slot.surface.hwnd);
        }
    }

    /// Number of currently active (animating/holding) slots.
    #[inline]
    pub fn active_slot_count(&self) -> usize {
        self.slots.active_len()
    }

    /// Number of pooled idle slots ready for zero-allocation reuse.
    #[inline]
    pub fn idle_slot_count(&self) -> usize {
        self.slots.idle_len()
    }

    /// Configured concurrent slot capacity.
    #[inline]
    pub fn max_slots(&self) -> usize {
        self.slots.max_slots()
    }

    /// Screen-pixel `(left, top, right, bottom)` rectangles of all currently active target windows.
    pub fn active_window_rects(&self) -> Vec<(i32, i32, i32, i32)> {
        self.slots
            .active_values()
            .map(|slot| slot.win_rect_px)
            .collect()
    }

    fn fastest_active_monitor_period_s(&self) -> Option<f64> {
        select_fastest_refresh_period_s(
            self.slots
                .active_values()
                .filter_map(|slot| slot.monitor_period_s),
        )
        .or_else(|| query_monitor_refresh_period_s(None))
    }

    /// Performs ONE shared frame pacing step across all concurrently animating slots:
    /// - When `require_dwm_flush` is `true` (e.g. any slot is in `HandoffHold` or waiting for
    ///   Frame 0 composition before cloaking/minimizing), executes `DwmFlush()` (falling back to
    ///   high-res VBlank pacing on failure) and returns whether `DwmFlush()` succeeded.
    /// - Otherwise paces once on the DWM VBlank / fastest active monitor refresh grid and returns
    ///   `false`.
    pub fn pace_frame(&mut self, require_dwm_flush: bool) -> bool {
        let monitor_period_s = self.fastest_active_monitor_period_s();
        if require_dwm_flush {
            wait_dwm_flush_or_vblank(&self.wait_timer, monitor_period_s, &mut self.last_present)
        } else {
            pace_genie_frame(&self.wait_timer, monitor_period_s, &mut self.last_present);
            false
        }
    }

    /// Convenience wrapper equivalent to `self.pace_frame(true)`.
    #[inline]
    pub fn wait_vblank_step(&mut self) -> bool {
        self.pace_frame(true)
    }

    /// Executes a single `DwmFlush()`, returning `true` on success.
    #[inline]
    pub fn flush_dwm(&self) -> bool {
        unsafe { DwmFlush() }.is_ok()
    }

    #[cfg(test)]
    pub(crate) fn slot_overlay_hwnd(&self, hwnd: isize) -> Option<isize> {
        self.slots
            .get_active(hwnd)
            .map(|slot| slot.surface.hwnd.0 as isize)
    }

    #[cfg(test)]
    pub(crate) fn slot_surface_size(&self, hwnd: isize) -> Option<(u32, u32)> {
        self.slots.get_active(hwnd).map(|slot| slot.surface.size)
    }
}

impl Drop for GpuGenieCompositor {
    fn drop(&mut self) {
        self.release_all_slots();
    }
}
