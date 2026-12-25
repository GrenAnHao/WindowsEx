use super::super::dock::{DockFrameTickResult, DockState};

impl DockState {
    /// Returns whether `(window_x, window_y)` in Dock-window DIPs lies inside the current Edge
    /// Hysteresis hit region (`resting_pill_rect` when unhovered; `expanded_pill_rect.inflate(16,
    /// top >= 28, 12)` while actively hovering).
    pub fn is_within_hover_envelope(&self, window_x: f32, window_y: f32) -> bool {
        self.current_pill_hit_rect().contains(window_x, window_y)
    }

    /// Immediately clears Dock hover & tooltip when the cursor exits the Dock surface, retargeting
    /// `envelope_spring` to `0.0` (critically damped `0.15s, zeta = 1.00`) while freezing `last_u_c`
    /// until `E` settles to `0.0` so the horizontal anchor never whips during retraction.
    /// Does not cancel an active captured drag.
    pub fn on_pointer_leave(&mut self) {
        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.pointer_x_in_pill = None;
        self.hovered_index = None;
        self.u_c_spring.snap_to(self.u_c_spring.pos);
        self.last_hover_sample = None;
        self.hover_coarse_streak = 0;
        self.hover_coarse_until_secs = 0.0;
        self.tooltip_visible = false;
        if self.reduce_motion {
            self.tooltip_opacity.snap(0.0);
        } else {
            self.tooltip_opacity.set(0.0);
        }
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        } else if self.last_u_c.is_some()
            || !self.envelope_spring.settled
            || self.envelope_spring.pos > 0.0
        {
            self.envelope_spring.retarget(0.0);
            if self.envelope_spring.settled {
                self.last_u_c = None;
                self.last_pointer_x_in_pill = None;
            }
        } else {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Evaluates the 2D Edge Hysteresis state machine against a client-space DIP cursor sample:
    /// - When `!is_hovering`: activates hover strictly when `(x, y)` enters `resting_pill_rect`.
    /// - When `is_hovering`: remains active across `expanded_pill_rect.inflate(16, top >= 28, 12)`.
    ///
    /// Updates `u_c = (cursor_x - rest_left).clamp(0.0, L)` with zero spring lag, computes the
    /// exact continuous integral fisheye frame and `0ms` hard-snapped tooltip, and publishes all
    /// `Live` handles with zero view rebuilds. Returns `self.is_hovering`.
    pub fn update_hover_pointer_dip(&mut self, cursor_client_dip: Option<(f32, f32)>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        match cursor_client_dip {
            Some((wx, wy)) if wx.is_finite() && wy.is_finite() => {
                let hit_rect = self.current_pill_hit_rect();
                if hit_rect.contains(wx, wy) {
                    self.apply_active_hover_x(wx);
                    true
                } else {
                    if self.is_hovering || self.tooltip_visible {
                        self.on_pointer_leave();
                    }
                    false
                }
            }
            _ => {
                if self.is_hovering || self.tooltip_visible {
                    self.on_pointer_leave();
                }
                false
            }
        }
    }

    fn apply_active_hover_x(&mut self, wx: f32) {
        let layout = self.compute_slot_layout();
        let (segments, total_l) = self.build_axis_segments(&layout);
        let _ = segments;
        let rest_left = self.window_size.0 * 0.5 - total_l * 0.5;
        let rolloff = 0.5 * (layout.metrics.effective_icon_dip + layout.metrics.icon_gap_dip);
        let u_c = crate::dock::soft_clamp_fisheye_u_c(
            wx - rest_left,
            total_l.max(0.0),
            rolloff,
        );
        let bounds = self.current_resting_bounds();
        let local_x = (wx - bounds.x).clamp(0.0, bounds.width.max(0.0));

        if self.external_cursor_sampling && self.clock_now > 0.0 {
            if let Some((prev_wx, prev_t)) = self.last_hover_sample {
                let dx = (wx - prev_wx).abs();
                let dt_move = self.clock_now - prev_t;
                if dx > 0.5 {
                    self.last_hover_sample = Some((wx, self.clock_now));
                    if (0.024..=0.140).contains(&dt_move) && dx >= 12.0 {
                        self.hover_coarse_streak = self.hover_coarse_streak.saturating_add(1);
                        if self.hover_coarse_streak >= 2 {
                            self.hover_coarse_until_secs = self.clock_now + 0.60;
                        }
                    } else if (dt_move > 0.0 && dt_move <= 0.020) || dt_move > 0.140 {
                        self.hover_coarse_streak = 0;
                    }
                }
            } else {
                self.last_hover_sample = Some((wx, self.clock_now));
            }
        }

        let was_hovering = self.is_hovering && self.active_u_c.is_some();
        let use_smoothing = self.effective_hover_x_smoothing();

        self.is_hovering = true;
        self.active_cursor_x = Some(wx);
        if !use_smoothing || !was_hovering {
            self.u_c_spring.snap_to(u_c);
            self.active_u_c = Some(u_c);
            self.last_u_c = Some(u_c);
        } else {
            self.u_c_spring.retarget(u_c);
            self.active_u_c = Some(self.u_c_spring.pos);
            self.last_u_c = Some(self.u_c_spring.pos);
        }
        self.pointer_x_in_pill = Some(local_x);
        self.last_pointer_x_in_pill = Some(local_x);

        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
        } else {
            self.envelope_spring.retarget(1.0);
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Single-pass VSync frame intake for live Win32 mode:
    /// 1. Evaluates 2D Edge Hysteresis against `cursor_client_dip` (fresh `GetCursorPos + ScreenToClient`).
    /// 2. Steps critically damped fisheye envelope (`enter 0.13s / exit 0.15s, zeta = 1.00`), hide
    ///    slide, presence, drag-slide, and bounce springs by `dt_secs`.
    /// 3. Refreshes all pure `f32` `Live` handles + same-frame `0ms` hard-snapped `LiveText` tooltip
    ///    and returns updated `pill_bounds` (for post-Present `HostBackdrop`) & `hit_rect` (for `WM_NCHITTEST`).
    pub fn sample_cursor_for_frame(
        &mut self,
        cursor_client_dip: Option<(f32, f32)>,
        dt_secs: f32,
        now_secs: f64,
    ) -> DockFrameTickResult {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        self.clock_now = now_secs;
        let _ = self.update_hover_pointer_dip(cursor_client_dip);
        let (still_animating, needs_rebuild) = self.step_animations_detailed(dt, now_secs);
        DockFrameTickResult {
            still_animating,
            needs_rebuild,
            is_hovering: self.is_hovering,
            pill_bounds: self.current_animated_bounds(),
            hit_rect: self.current_pill_hit_rect(),
        }
    }

    /// Advances Dock springs, presence transitions, sibling drag slides, and launch bounces by
    /// `dt_secs`, updates `pill_rect` and `hide_offset_y`, invokes `on_bounds_changed` (including
    /// on the final settled frame), and fires `on_animation_active` on `true <-> false` edges.
    pub fn step_animations(&mut self, dt_secs: f32) -> bool {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let next_now = self.clock_now + f64::from(dt);
        self.step_animations_at(dt, next_now)
    }

    pub(crate) fn step_animations_at(&mut self, dt: f32, now: f64) -> bool {
        self.step_animations_detailed(dt, now).0
    }

    pub(crate) fn sync_animation_active(&mut self) {
        let active = self.is_animating();
        if active != self.last_animation_active {
            self.last_animation_active = active;
            if let Some(cb) = &self.callbacks.on_animation_active {
                cb(active);
            }
        }
    }

    /// Updates pointer hover X (in Dock-window DIPs) and drives the continuous integral fisheye
    /// envelope, per-icon subpixel bounds, divider tracking, pill rect, and `0ms` hard-snapped
    /// `LiveText` tooltip (never requires a view rebuild). Suppressed while dragging.
    pub fn set_hover_window_x(&mut self, window_x_dip: Option<f32>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && window_x_dip.is_some() {
            return false;
        }
        match window_x_dip {
            Some(wx) if wx.is_finite() => {
                self.apply_active_hover_x(wx);
                false
            }
            _ => {
                self.on_pointer_leave();
                false
            }
        }
    }
}

/// Frame poll hook for `DockState` — steps critically damped `SPRING_DOCK_ENVELOPE_ENTER`
/// (`T = 0.13s, zeta = 1.00`) / `SPRING_DOCK_ENVELOPE_EXIT` (`T = 0.15s, zeta = 1.00`),
/// asymmetric hide springs (`SPRING_DOCK_ENTER` / critically damped `SPRING_DOCK_EXIT`),
/// slot `presence` entrance/exit transitions, sibling drag slides, and launch/attention bounces.
/// Stops requesting wakeups cleanly once settled so idle renders emit 0 Present calls.
pub fn dock_poll(s: &mut DockState, now: f64, tx: &mut rune::Tx) -> bool {
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);
    let step_dt = dt;

    let (still_animating, needs_rebuild) = s.step_animations_detailed(step_dt, now);
    if needs_rebuild {
        // Presence & tombstone layout changes are already smoothly interpolated per-frame;
        // apply layout directly without stacking Rune's secondary layout spring so settling
        // immediately reaches 0 idle wakeups with zero double-easing.
        tx.instant();
    }
    if still_animating {
        if !needs_rebuild {
            tx.live_only();
        }
        tx.wake_after(std::time::Duration::ZERO);
    } else {
        s.last_poll_now = None;
    }
    needs_rebuild
}

/// Single-entry VSync frame poll hook for Win32/DComp hosts (`shell-app`).
///
/// Enables external cursor sampling (disabling high-frequency `WM_MOUSEMOVE` hover writes inside
/// `dock_view`), samples the latest Dock-client cursor coordinates once for the frame, evaluates
/// edge hysteresis + continuous analytical integral fisheye + `0ms` hard-snapped Tooltip in pure
/// `f32`, and returns `true` ONLY when structural view rebuild is required (`false` on all hover,
/// fisheye, and Tooltip updates).
pub fn dock_poll_with_cursor(
    s: &mut DockState,
    cursor_client_dip: Option<(f32, f32)>,
    now: f64,
    tx: &mut rune::Tx,
) -> bool {
    s.set_external_cursor_sampling(true);
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);

    let res = s.sample_cursor_for_frame(cursor_client_dip, dt, now);
    if res.needs_rebuild {
        tx.instant();
    }
    if res.still_animating {
        if !res.needs_rebuild {
            tx.live_only();
        }
        tx.wake_after(std::time::Duration::ZERO);
    } else {
        s.last_poll_now = None;
    }
    res.needs_rebuild
}
