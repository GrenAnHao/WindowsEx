/// Bottom screen edge trigger thickness in DIPs (`(4.0 * scale).round()` physical pixels).
pub const PEEK_WAKE_STRIP_DIP: f32 = 4.0;
/// Top screen edge trigger thickness in DIPs for fullscreen MenuBar overlay peek (`2.0 DIP`).
pub const MENU_PEEK_STRIP_DIP: f32 = 2.0;
/// Bottom screen edge trigger thickness in DIPs for fullscreen/auto-hide Dock peek (`4.0 DIP`).
pub const DOCK_PEEK_STRIP_DIP: f32 = 4.0;
/// Default configurable Dock auto-hide wake dwell delay (`200ms`, configurable down to `0ms`).
pub const DEFAULT_DOCK_AUTOHIDE_DELAY_MS: u64 = 200;
/// Continuous cursor dwell duration at the bottom screen edge required to wake a hidden Dock.
pub const PEEK_WAKE_DWELL_MS: u64 = 60;
/// Delay after leaving the expanded Dock capsule bounding box before hiding the peeked Dock.
pub const PEEK_HIDE_DELAY_MS: u64 = 180;
/// Extra buffer margin (in DIPs) added around the interactive Dock capsule + fisheye icon zone
/// while Peek Shown is active to prevent jitter when hovering outer icons.
pub const PEEK_KEEP_OPEN_BUFFER_DIP: f32 = 12.0;
/// Upward vertical headroom above the resting Dock pill covering 1.48x fisheye-magnified icons.
pub const DOCK_FISHEYE_HEADROOM_DIP: f32 = 26.0;
/// Safety buffer margin (DIPs) around the expanded Dock bounds when woken via Home Indicator (`14.0 DIP`).
pub const HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP: f32 = 14.0;
/// Continuous cursor-leave delay (`320 ms`) before hiding a Home-Indicator-woken Dock.
pub const HOME_INDICATOR_DOCK_HIDE_DELAY_MS: u64 = 320;
/// Fast downward fling velocity threshold (`1100.0 DIP/s`) triggering `28 ms` covered-seam pass-through recheck.
pub const HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC: f32 = 1100.0;
/// Micro delayed pass-through verification window (`28 ms`) for covered bottom seams.
pub const HOME_INDICATOR_SEAM_RECHECK_MS: u64 = 28;
/// Thickness of the covered vertical seam band (`[mon.bottom - 5 DIP, mon.bottom)`) above a
/// lower stacked display where deliberate slow hover dwell may wake or recall the Dock.
pub const COVERED_SEAM_STRIP_DIP: f32 = 5.0;
/// Downward vertical speed threshold (`vy > 100 DIP/s`) treated as intentional pass-through into
/// a lower stacked display: strictly silent (never wakes hidden Dock or triggers migration).
pub const SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC: f32 = 100.0;
/// Maximum vertical speed (`|vy| <= 75 DIP/s`) allowed for deliberate slow hover recall inside a
/// covered vertical seam band.
pub const SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC: f32 = 75.0;
/// Maximum horizontal speed (`|vx| <= 320 DIP/s`) allowed for deliberate slow hover recall inside
/// a covered vertical seam band.
pub const SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC: f32 = 320.0;
/// Continuous slow hover dwell duration (`220 ms`) inside `[mon.bottom - 5 DIP, mon.bottom)`
/// required to wake a hidden Dock or recall a cross-monitor Dock back onto the upper display.
pub const SEAM_RECALL_DWELL_MS: u64 = 220;
/// Maximum inter-sample interval (ms) used to compute instantaneous cursor velocity in DIP/s.
pub const CURSOR_VELOCITY_MAX_DT_MS: u64 = 250;

/// Returns `true` if global physical cursor `cursor_px` rests on the top `2 DIP` screen edge
/// of the monitor (`cursor.y < monitor_top + (2.0 * scale).round()`) horizontally within
/// `[monitor_left, monitor_right)`.
#[inline]
pub fn is_cursor_at_top_wake_edge(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_top: i32,
    scale: f32,
) -> bool {
    if monitor_right <= monitor_left {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (MENU_PEEK_STRIP_DIP * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_top
        && cursor_px.1 < monitor_top.saturating_add(strip_px)
}

/// Returns `true` if global physical cursor `cursor_px` rests on the bottom `4 DIP` screen edge
/// of the monitor (`cursor.y >= monitor_bottom - (4.0 * scale).round()`) horizontally
/// within `[monitor_left, monitor_right)`.
#[inline]
pub fn is_cursor_at_bottom_wake_edge(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
) -> bool {
    if monitor_right <= monitor_left {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (PEEK_WAKE_STRIP_DIP * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_bottom.saturating_sub(strip_px)
        && cursor_px.1 <= monitor_bottom
}

/// Returns `true` when physical cursor `cursor_px` lies inside the half-open covered vertical
/// seam band `[monitor_bottom - (COVERED_SEAM_STRIP_DIP * scale).round(), monitor_bottom)`
/// horizontally within `[monitor_left, monitor_right)`.
///
/// Strictly half-open at `monitor_bottom` (`y < monitor_bottom`) so points at `y == monitor_bottom`
/// (which already belong to the lower stacked display) never match the upper monitor's seam band.
#[inline]
pub fn is_cursor_in_covered_seam_band(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
) -> bool {
    is_cursor_in_covered_seam_band_with_dip(
        cursor_px,
        monitor_left,
        monitor_right,
        monitor_bottom,
        scale,
        COVERED_SEAM_STRIP_DIP,
    )
}

/// Configurable version of [`is_cursor_in_covered_seam_band`] accepting a custom `strip_dip`.
#[inline]
pub fn is_cursor_in_covered_seam_band_with_dip(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
    strip_dip: f32,
) -> bool {
    if monitor_right <= monitor_left || !strip_dip.is_finite() || strip_dip <= 0.0 {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (strip_dip * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_bottom.saturating_sub(strip_px)
        && cursor_px.1 < monitor_bottom
}

/// Computes signed instantaneous cursor velocity `(vx_dip_per_sec, vy_dip_per_sec)` between two
/// physical virtual-desktop cursor samples using overflow-safe `i64` coordinate deltas (safe for
/// negative left/upper display coordinates). Positive `vy` indicates downward movement.
///
/// Returns `(0.0, 0.0)` when `curr_ms <= prev_ms` or `curr_ms - prev_ms > CURSOR_VELOCITY_MAX_DT_MS`.
#[inline]
pub fn compute_cursor_velocity_dip_per_sec(
    prev_cursor_px: (i32, i32),
    prev_ms: u64,
    curr_cursor_px: (i32, i32),
    curr_ms: u64,
    dpi_scale: f32,
) -> (f32, f32) {
    let dt_ms = curr_ms.saturating_sub(prev_ms);
    if dt_ms == 0 || dt_ms > CURSOR_VELOCITY_MAX_DT_MS {
        return (0.0, 0.0);
    }
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let dt_sec = (dt_ms as f32) / 1000.0;
    let dx_dip = (i64::from(curr_cursor_px.0) - i64::from(prev_cursor_px.0)) as f32 / scale;
    let dy_dip = (i64::from(curr_cursor_px.1) - i64::from(prev_cursor_px.1)) as f32 / scale;
    (dx_dip / dt_sec, dy_dip / dt_sec)
}

/// Tunable thresholds controlling covered vertical seam recall (`[mon.bottom - 5 DIP, mon.bottom)`)
/// and fast downward pass-through silencing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoveredSeamRecallConfig {
    pub seam_strip_dip: f32,
    pub passthrough_min_vy_dip_per_sec: f32,
    pub max_abs_vy_dip_per_sec: f32,
    pub max_abs_vx_dip_per_sec: f32,
    pub dwell_ms: u64,
}

impl Default for CoveredSeamRecallConfig {
    fn default() -> Self {
        Self {
            seam_strip_dip: COVERED_SEAM_STRIP_DIP,
            passthrough_min_vy_dip_per_sec: SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC,
            max_abs_vy_dip_per_sec: SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC,
            max_abs_vx_dip_per_sec: SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC,
            dwell_ms: SEAM_RECALL_DWELL_MS,
        }
    }
}

/// Velocity classification of a cursor sample inside a covered vertical monitor seam band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoveredSeamMotion {
    /// Normal/fast downward pass-through (`vy > 100 DIP/s`) into the lower stacked monitor:
    /// must remain strictly silent (never wake a hidden Dock or migrate across monitors).
    FastDownwardPassthrough,
    /// Deliberate slow hover (`|vy| <= 75 DIP/s && |vx| <= 320 DIP/s`): eligible to advance the
    /// `220 ms` covered-seam recall dwell timer.
    DeliberateSlowHover,
    /// Non-hover motion (`75 < |vy| <= 100`, upward `vy < -75`, `|vx| > 320`, or non-finite):
    /// resets the dwell timer and stays silent.
    RejectedSpeed,
}

/// Pure velocity classifier for cursor samples inside a covered vertical seam band using default
/// thresholds (`vy > 100 DIP/s` pass-through; `|vy| <= 75 DIP/s && |vx| <= 320 DIP/s` slow hover).
#[inline]
pub fn classify_covered_seam_motion(
    vx_dip_per_sec: f32,
    vy_dip_per_sec: f32,
) -> CoveredSeamMotion {
    classify_covered_seam_motion_with_config(
        vx_dip_per_sec,
        vy_dip_per_sec,
        &CoveredSeamRecallConfig::default(),
    )
}

/// Pure velocity classifier for cursor samples inside a covered vertical seam band using `cfg`.
/// `vy_dip_per_sec` must be signed (positive downward).
#[inline]
pub fn classify_covered_seam_motion_with_config(
    vx_dip_per_sec: f32,
    vy_dip_per_sec: f32,
    cfg: &CoveredSeamRecallConfig,
) -> CoveredSeamMotion {
    if !vx_dip_per_sec.is_finite() || !vy_dip_per_sec.is_finite() {
        return CoveredSeamMotion::RejectedSpeed;
    }
    if vy_dip_per_sec > cfg.passthrough_min_vy_dip_per_sec {
        return CoveredSeamMotion::FastDownwardPassthrough;
    }
    if vy_dip_per_sec.abs() <= cfg.max_abs_vy_dip_per_sec
        && vx_dip_per_sec.abs() <= cfg.max_abs_vx_dip_per_sec
    {
        CoveredSeamMotion::DeliberateSlowHover
    } else {
        CoveredSeamMotion::RejectedSpeed
    }
}
