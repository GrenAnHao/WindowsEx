//! VSync-paced Genie transition loops, Path A/B handoffs, and reversible session playback.

use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};

use crate::timer::{HighResTimerPeriodGuard, HighResWaitTimer, query_monitor_refresh_period_s};
use crate::{CompositorError, Result};

use super::geometry::{
    GENIE_MESH_ROWS, GenieLook, GenieRect, compute_genie_mesh_rows, compute_genie_mesh_rows_into,
    eval_genie_asymmetric_bezier, smoothstep,
};
use super::handoff::{
    GenieAnimationCallbacks, GenieHandoffStrategy, GenieSessionController, GenieSessionFrame,
    GenieSessionStep, HandoffHoldConfig, HandoffHoldFsm, HandoffPhase,
};
use super::overlay::GpuGenieOverlay;
use super::pacing::{compute_genie_wall_progress, pace_genie_frame, wait_dwm_flush_or_vblank};

fn query_genie_monitor_period_s(win: GenieRect) -> Option<f64> {
    query_monitor_refresh_period_s(Some((
        win.x.round() as i32,
        win.y.round() as i32,
        win.right().round() as i32,
        win.bottom().round() as i32,
    )))
}

impl GpuGenieOverlay {
    /// Plays a VSync-paced minimize (`reverse == false`) or restore (`reverse == true`) transition.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation<F>(
        &mut self,
        bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reverse: bool,
        reduce_motion: bool,
        on_handoff: F,
    ) -> Result<()>
    where
        F: FnOnce(),
    {
        self.play_animation_under_hwnd(
            bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reverse,
            reduce_motion,
            0,
            on_handoff,
        )
    }

    /// Plays a VSync-paced Genie transition positioned immediately behind `insert_after_hwnd`
    /// (typically the topmost Dock `HWND`) so the funnel tucks cleanly underneath the Dock capsule
    /// while remaining above all normal desktop windows.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation_under_hwnd<F>(
        &mut self,
        bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reverse: bool,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        on_handoff: F,
    ) -> Result<()>
    where
        F: FnOnce(),
    {
        let (strategy, callbacks) = if reverse {
            (
                GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()),
                GenieAnimationCallbacks {
                    on_end_handoff: Some(Box::new(move |_| on_handoff())),
                    ..Default::default()
                },
            )
        } else {
            (
                GenieHandoffStrategy::PathBMinimizeImmediate,
                GenieAnimationCallbacks {
                    on_after_frame0: Some(Box::new(move |_| on_handoff())),
                    ..Default::default()
                },
            )
        };
        self.play_animation_with_handoff(
            bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reduce_motion,
            insert_after_hwnd,
            strategy,
            callbacks,
        )
    }

    /// Plays a VSync-paced Genie transition using the specified dual-path live-handoff strategy
    /// (Path A cloaked live-WGC minimize/restore or Path B immediate minimize / zero-flash
    /// overlap-hold restore).
    ///
    /// Pass `initial_bgra = &[]` with `tex_w = 0, tex_h = 0` only when a GPU texture was already
    /// uploaded via [`Self::update_texture_from_d3d11`] or is supplied by
    /// `callbacks.on_poll_live_frame` before Frame 0.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation_with_handoff<'a>(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        strategy: GenieHandoffStrategy,
        callbacks: GenieAnimationCallbacks<'a>,
    ) -> Result<()> {
        let res = self.play_animation_with_handoff_inner(
            initial_bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reduce_motion,
            insert_after_hwnd,
            strategy,
            callbacks,
        );
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = ValidateRect(Some(self.hwnd), None);
        }
        self.release_buffers();
        res
    }

    /// Plays a reversible, interruptible Genie session driven by `controller`.
    ///
    /// Both directions evaluate the single mesh function
    /// [`compute_genie_mesh_rows`]`(win, slot, u)` over the normalized scalar
    /// `u in [0.0, 1.0]` (`0.0` = intact window, `1.0` = inside the Dock slot), so an in-flight
    /// reversal never restarts from either end. The compositor owns VSync pacing, Frame-0
    /// pre-presentation, the Path B opaque hold/underlay and the overlay lifetime; the controller
    /// decides `u`, live texture hot-swaps and every Win32 side effect each tick.
    #[allow(clippy::too_many_arguments)]
    pub fn play_reversible_session(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        controller: &mut dyn GenieSessionController,
    ) -> Result<()> {
        let res = self.play_reversible_session_inner(
            initial_bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            reduce_motion,
            insert_after_hwnd,
            controller,
        );
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = ValidateRect(Some(self.hwnd), None);
        }
        self.release_buffers();
        res
    }

    fn poll_controller_live_frame(&mut self, controller: &mut dyn GenieSessionController) {
        if let Some(update) = controller.poll_live_frame(&self.dev, &self.ctx) {
            let _ = self.update_texture_from_d3d11(&update.texture, update.crop);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn play_reversible_session_inner(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        controller: &mut dyn GenieSessionController,
    ) -> Result<()> {
        let area = win.union(&icon).grow(8.0);
        let ox = area.x.floor() as i32;
        let oy = area.y.floor() as i32;
        let ow = (area.w.ceil().max(0.0) as u32).max(8);
        let oh = (area.h.ceil().max(0.0) as u32).max(8);
        self.set_area(ox, oy, ow, oh, insert_after_hwnd)?;

        if !initial_bgra.is_empty() || tex_w > 0 || tex_h > 0 {
            self.update_texture_bgra(initial_bgra, tex_w, tex_h)?;
        }
        // Pull an already-arrived live WGC texture before Frame 0 when available.
        self.poll_controller_live_frame(controller);
        if self.active_texture.is_none() {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "missing initial BGRA buffer and no active GPU texture",
            ));
        }

        let _timer_period = HighResTimerPeriodGuard::acquire();
        let wait_timer = HighResWaitTimer::new();
        let monitor_period_s = query_genie_monitor_period_s(win);

        let origin = (f64::from(ox), f64::from(oy));
        let static_rows = reduce_motion.then(|| compute_genie_mesh_rows(win, icon, 0.0));
        let hold_rows = compute_genie_mesh_rows(win, icon, 0.0);
        let mut rows_scratch = Vec::with_capacity(GENIE_MESH_ROWS + 1);

        // Pre-present Frame 0 BEFORE showing the overlay HWND so DWM never flashes an empty surface.
        let u0 = if controller.initial_u().is_finite() {
            controller.initial_u().clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha0 = if reduce_motion {
            1.0 - u0
        } else {
            smoothstep((1.0 - f64::from(u0)) / 0.22) as f32
        };
        if let Some(rows) = static_rows.as_ref() {
            self.draw_active_frame(rows, look, origin, alpha0)?;
        } else {
            compute_genie_mesh_rows_into(win, icon, f64::from(u0), &mut rows_scratch);
            self.draw_active_frame(&rows_scratch, look, origin, alpha0)?;
        }
        unsafe {
            let _ = self._dcomp.Commit();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.pump_messages();
        let mut last_present = std::time::Instant::now();

        // Path B minimize: keep the pixel-exact Frame 0 on screen one DWM cycle before the real
        // window vanishes underneath it (zero empty-wallpaper flash).
        if controller.waits_vblank_after_frame0() {
            let _ = wait_dwm_flush_or_vblank(&wait_timer, monitor_period_s, &mut last_present);
        }
        controller.on_after_frame0(&self.dev);

        let mut holding = false;
        let mut dwm_flushed = false;
        let mut last_render_u: Option<f32> = None;
        loop {
            self.pump_messages();
            if holding {
                self.ensure_overlay_z_order(0);
            }
            self.poll_controller_live_frame(controller);
            let now = std::time::Instant::now();
            let step = controller.tick(&self.dev, &self.ctx, GenieSessionFrame { now, dwm_flushed });
            match step {
                GenieSessionStep::Render { u, opacity } => {
                    if holding {
                        self.end_live_underlay();
                        holding = false;
                    }
                    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
                    last_render_u = Some(u);
                    let opacity = if opacity.is_finite() {
                        opacity.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    if let Some(rows) = static_rows.as_ref() {
                        // Reduce Motion: static full-size sheet, pure opacity fade (<= 80 ms).
                        self.draw_active_frame(rows, look, origin, (1.0 - u) * opacity)?;
                    } else {
                        let slot = controller.dock_slot().unwrap_or(icon);
                        compute_genie_mesh_rows_into(win, slot, f64::from(u), &mut rows_scratch);
                        let tail_alpha = smoothstep((1.0 - f64::from(u)) / 0.22) as f32 * opacity;
                        let mut frame_look = look;
                        frame_look.radius =
                            look.radius + (look.radius.max(12.0) - look.radius) * u;
                        self.draw_active_frame(&rows_scratch, frame_look, origin, tail_alpha)?;
                    }
                    let _ = unsafe { self._dcomp.Commit() };
                    pace_genie_frame(&wait_timer, monitor_period_s, &mut last_present);
                    dwm_flushed = false;
                }
                GenieSessionStep::Hold { opacity } => {
                    last_render_u = Some(0.0);
                    if !holding {
                        // The snapshot becomes the opaque underlay; live frames composite over it.
                        self.begin_live_underlay();
                        self.ensure_overlay_z_order(0);
                        holding = true;
                    }
                    let opacity = if opacity.is_finite() {
                        opacity.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    if let Some(rows) = static_rows.as_ref() {
                        self.draw_active_frame(rows, look, origin, opacity)?;
                    } else {
                        self.draw_hold_frame(&hold_rows, look, origin, opacity)?;
                    }
                    let _ = unsafe { self._dcomp.Commit() };
                    // Flush AFTER the frame is committed so the next tick sees it composed.
                    dwm_flushed =
                        wait_dwm_flush_or_vblank(&wait_timer, monitor_period_s, &mut last_present);
                }
                GenieSessionStep::Finish => {
                    if holding {
                        self.end_live_underlay();
                    }
                    break;
                }
            }
        }
        // Path A restores (uncloak at u = 0) hand off underneath a full-size opaque sheet: wait
        // for DWM to composite the uncloaked real window BEFORE the overlay is hidden.
        if last_render_u.is_some_and(|u| u <= 0.5) {
            let _ = unsafe { DwmFlush() };
        }
        Ok(())
    }

    fn poll_and_apply_live_frame(&mut self, callbacks: &mut GenieAnimationCallbacks<'_>) {
        if let Some(poll) = callbacks.on_poll_live_frame.as_deref_mut()
            && let Some(update) = poll(&self.dev, &self.ctx)
        {
            let _ = self.update_texture_from_d3d11(&update.texture, update.crop);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_end_handoff(
        &mut self,
        strategy: GenieHandoffStrategy,
        final_rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        callbacks: &mut GenieAnimationCallbacks<'_>,
        wait_timer: &HighResWaitTimer,
        monitor_period_s: Option<f64>,
        last_present: &mut std::time::Instant,
    ) -> Result<()> {
        let _ = unsafe { self._dcomp.Commit() };
        match strategy {
            GenieHandoffStrategy::PathAMinimizeAtEnd
            | GenieHandoffStrategy::PathBMinimizeImmediate => {
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                Ok(())
            }
            GenieHandoffStrategy::PathARestoreCloaked => {
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                // Wait for DWM to composite the uncloaked real window at opacity 255 BEFORE hiding
                // the Genie overlay so the transition is pixel-exact with zero flash.
                let _ = unsafe { DwmFlush() };
                Ok(())
            }
            GenieHandoffStrategy::PathBRestoreOverlapHold(hold_config) => {
                let mut fsm = HandoffHoldFsm::new(hold_config);
                fsm.begin_hold();
                // The pre-minimize snapshot currently in the sheet becomes the OPAQUE underlay:
                // live WGC frames sampled during the hold are composited over it, so a Win11
                // HostBackdrop / Acrylic window still at `~0.70` alpha never shows bare wallpaper.
                self.begin_live_underlay();
                // Promote strictly to `HWND_TOPMOST` right before `SW_RESTORE` so even an
                // Always-on-Top (`WS_EX_TOPMOST`) target window (e.g., Task Manager or pinned
                // WeChat) cannot flash above our `opacity == 1.0` cover.
                self.ensure_overlay_z_order(0);
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                // Re-assert `HWND_TOPMOST` immediately after `SW_RESTORE`/`SetForegroundWindow`
                // in case activation promoted a `WS_EX_TOPMOST` target above the overlay.
                self.ensure_overlay_z_order(0);
                let res = self.run_overlap_hold_and_dissolve(
                    &mut fsm,
                    final_rows,
                    look,
                    origin,
                    callbacks,
                    wait_timer,
                    monitor_period_s,
                    last_present,
                );
                self.end_live_underlay();
                res
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_overlap_hold_and_dissolve(
        &mut self,
        fsm: &mut HandoffHoldFsm,
        final_rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        callbacks: &mut GenieAnimationCallbacks<'_>,
        wait_timer: &HighResWaitTimer,
        monitor_period_s: Option<f64>,
        last_present: &mut std::time::Instant,
    ) -> Result<()> {
        let hold_started = std::time::Instant::now();
        while fsm.phase() == HandoffPhase::Holding {
            self.pump_messages();
            self.ensure_overlay_z_order(0);
            // Drain the newest live WGC frame into the sheet FIRST (also feeds the readiness
            // latch), then draw it over the opaque underlay at full opacity.
            self.poll_and_apply_live_frame(callbacks);
            self.draw_hold_frame(final_rows, look, origin, fsm.opacity())?;
            let _ = unsafe { self._dcomp.Commit() };

            // Probe WGC FIRST, then flush: a brand-new frame observed before this `DwmFlush()` is
            // guaranteed to be composited by DWM before the overlay starts dissolving, so the
            // "real window ready" signal is always (fresh frame) + (DWM composition commit).
            let wgc_new_frame = callbacks
                .poll_handoff_ready
                .as_deref_mut()
                .is_some_and(|poll| poll(&self.dev, &self.ctx));
            let dwm_flushed =
                wait_dwm_flush_or_vblank(wait_timer, monitor_period_s, last_present);
            let elapsed_ms = hold_started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            fsm.on_hold_tick(wgc_new_frame, dwm_flushed, elapsed_ms);
        }

        while fsm.phase() == HandoffPhase::Dissolving {
            self.pump_messages();
            self.ensure_overlay_z_order(0);
            self.poll_and_apply_live_frame(callbacks);
            let (alpha, next_phase) = fsm.advance_dissolve_frame();
            self.draw_hold_frame(final_rows, look, origin, alpha)?;
            let _ = unsafe { self._dcomp.Commit() };
            let _ = wait_dwm_flush_or_vblank(wait_timer, monitor_period_s, last_present);
            if next_phase == HandoffPhase::Complete {
                break;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn play_reduce_motion_handoff(
        &mut self,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        origin: (f64, f64),
        duration_ms: u32,
        strategy: GenieHandoffStrategy,
        callbacks: &mut GenieAnimationCallbacks<'_>,
        wait_timer: &HighResWaitTimer,
        monitor_period_s: Option<f64>,
    ) -> Result<()> {
        let reverse = strategy.is_reverse();
        let fade_secs = (f64::from(duration_ms.clamp(16, 80))) / 1000.0;
        let static_rows = compute_genie_mesh_rows(win, icon, 0.0);
        let init_alpha = if reverse { 0.0 } else { 1.0 };
        self.draw_active_frame(&static_rows, look, origin, init_alpha)?;
        unsafe {
            let _ = self._dcomp.Commit();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.pump_messages();
        let mut last_present = std::time::Instant::now();

        if matches!(strategy, GenieHandoffStrategy::PathBMinimizeImmediate) {
            let _ = wait_dwm_flush_or_vblank(wait_timer, monitor_period_s, &mut last_present);
        }
        if let Some(cb) = callbacks.on_after_frame0.take() {
            cb(&self.dev);
        }

        let started = std::time::Instant::now();
        loop {
            self.pump_messages();
            self.poll_and_apply_live_frame(callbacks);
            let u = compute_genie_wall_progress(started.elapsed().as_secs_f64(), fade_secs);
            let alpha = if reverse { u as f32 } else { (1.0 - u) as f32 };
            self.draw_active_frame(&static_rows, look, origin, alpha)?;
            if u >= 1.0 {
                self.finish_end_handoff(
                    strategy,
                    &static_rows,
                    look,
                    origin,
                    callbacks,
                    wait_timer,
                    monitor_period_s,
                    &mut last_present,
                )?;
                break;
            }
            pace_genie_frame(wait_timer, monitor_period_s, &mut last_present);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn play_animation_with_handoff_inner<'a>(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        strategy: GenieHandoffStrategy,
        mut callbacks: GenieAnimationCallbacks<'a>,
    ) -> Result<()> {
        let area = win.union(&icon).grow(8.0);
        let ox = area.x.floor() as i32;
        let oy = area.y.floor() as i32;
        let ow = (area.w.ceil().max(0.0) as u32).max(8);
        let oh = (area.h.ceil().max(0.0) as u32).max(8);
        self.set_area(ox, oy, ow, oh, insert_after_hwnd)?;

        if !initial_bgra.is_empty() || tex_w > 0 || tex_h > 0 {
            self.update_texture_bgra(initial_bgra, tex_w, tex_h)?;
        }
        // Pull an already-arrived live WGC texture before Frame 0 when available.
        self.poll_and_apply_live_frame(&mut callbacks);
        if self.active_texture.is_none() {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "missing initial BGRA buffer and no active GPU texture",
            ));
        }

        let _timer_period = HighResTimerPeriodGuard::acquire();
        let wait_timer = HighResWaitTimer::new();
        let monitor_period_s = query_genie_monitor_period_s(win);

        let origin = (f64::from(ox), f64::from(oy));
        let reverse = strategy.is_reverse();

        if reduce_motion {
            return self.play_reduce_motion_handoff(
                win,
                icon,
                look,
                origin,
                duration_ms,
                strategy,
                &mut callbacks,
                &wait_timer,
                monitor_period_s,
            );
        }

        // Pre-present Frame 0 BEFORE showing the overlay HWND so DWM never flashes an empty surface.
        let p0 = if reverse { 1.0 } else { 0.0 };
        let mut rows_scratch = Vec::with_capacity(GENIE_MESH_ROWS + 1);
        compute_genie_mesh_rows_into(win, icon, p0, &mut rows_scratch);
        let alpha0 = smoothstep((1.0 - p0) / 0.22) as f32;
        self.draw_active_frame(&rows_scratch, look, origin, alpha0)?;
        unsafe {
            let _ = self._dcomp.Commit();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.pump_messages();
        let mut last_present = std::time::Instant::now();

        // In Path B Minimize, wait 1 DWM composition cycle so the pixel-exact Genie Frame 0 is
        // visible on screen BEFORE minimizing the underlying OS window (zero empty-wallpaper flash).
        if matches!(strategy, GenieHandoffStrategy::PathBMinimizeImmediate) {
            let _ = wait_dwm_flush_or_vblank(&wait_timer, monitor_period_s, &mut last_present);
        }
        if let Some(cb) = callbacks.on_after_frame0.take() {
            cb(&self.dev);
        }

        let total_secs = (f64::from(duration_ms.max(80))) / 1000.0;
        let started_wall = std::time::Instant::now();
        let mut first_frame = true;

        loop {
            self.pump_messages();
            self.poll_and_apply_live_frame(&mut callbacks);
            let u = if first_frame {
                first_frame = false;
                0.0
            } else {
                compute_genie_wall_progress(started_wall.elapsed().as_secs_f64(), total_secs)
            };

            let eased = eval_genie_asymmetric_bezier(u, reverse);
            let progress = if reverse { 1.0 - eased } else { eased };
            compute_genie_mesh_rows_into(win, icon, progress, &mut rows_scratch);
            let tail_alpha = smoothstep((1.0 - progress) / 0.22) as f32;
            let mut frame_look = look;
            frame_look.radius =
                look.radius + (look.radius.max(12.0) - look.radius) * (progress as f32);
            self.draw_active_frame(&rows_scratch, frame_look, origin, tail_alpha)?;

            if u >= 1.0 {
                self.finish_end_handoff(
                    strategy,
                    &rows_scratch,
                    look,
                    origin,
                    &mut callbacks,
                    &wait_timer,
                    monitor_period_s,
                    &mut last_present,
                )?;
                break;
            }

            pace_genie_frame(&wait_timer, monitor_period_s, &mut last_present);
        }
        Ok(())
    }
}
