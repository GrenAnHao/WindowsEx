//! Transient overlay identity, anchor modes, lane constants, and lifecycle phase.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use rune::Spring;

use super::focus_anchor::AnchorRect;

/// Right margin (`16.0 DIP`) locking [`super::NotificationLane`] banners to the top-right edge.
pub const NOTIFICATION_LANE_MARGIN_RIGHT_DIP: f32 = 16.0;
/// Top gap (`12.0 DIP`) below `titlebar_h` locking [`super::NotificationLane`] below the titlebar.
pub const NOTIFICATION_LANE_TOP_GAP_DIP: f32 = 12.0;
/// Vertical gap (`10.0 DIP`) separating concurrently stacked banners inside [`super::NotificationLane`].
pub const NOTIFICATION_LANE_STACK_GAP_DIP: f32 = 10.0;
/// Horizontal slide-in / slide-out travel (`24.0 DIP`) strictly along the top-right X axis.
pub const NOTIFICATION_LANE_SLIDE_X_DIP: f32 = 24.0;
/// Default active lifetime (`5.0 s`) for an auto-dismissing notification banner.
pub const NOTIFICATION_DEFAULT_LIFETIME_SECS: f32 = 5.0;

/// Bottom margin (`56.0 DIP`) locking [`super::SystemHudSlot`] horizontally centered above the bottom edge.
pub const SYSTEM_HUD_BOTTOM_MARGIN_DIP: f32 = 56.0;
/// Default active lifetime (`2.4 s`) for an auto-dismissing system HUD.
pub const SYSTEM_HUD_DEFAULT_LIFETIME_SECS: f32 = 2.4;

/// Enter spring (`T = 0.22 s`, `zeta = 0.92`) shared by [`super::NotificationLane`] and [`super::SystemHudSlot`].
pub const SPRING_OVERLAY_LANE_ENTER: Spring = Spring::new(0.22, 0.08);
/// Critically damped exit spring (`T = 0.14 s`, `zeta = 1.00`) for zero-overshoot fade/slide-out.
pub const SPRING_OVERLAY_LANE_EXIT: Spring = Spring::new(0.14, 0.0);

static NEXT_OVERLAY_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// Monotonically increasing unique identifier assigned to every transient floating overlay
/// instance upon creation, preventing key reuse and cross-instance coordinate aliasing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OverlayInstanceId(pub u64);

impl OverlayInstanceId {
    /// Allocates the next globally unique strictly increasing identifier (`1, 2, 3, ...`).
    #[inline]
    pub fn next() -> Self {
        Self(NEXT_OVERLAY_INSTANCE_ID.fetch_add(1, Ordering::Relaxed))
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Formats a stable Rune element key uniquely scoped to this overlay instance.
    #[inline]
    pub fn scoped_key(self, prefix: &str) -> String {
        format!("{prefix}-{}", self.0)
    }
}

impl fmt::Display for OverlayInstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "overlay#{}", self.0)
    }
}

/// Physical screen-anchor contract encapsulated inside each transient overlay instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayAnchorMode {
    /// Channel A (`NotificationLane`): permanently locked to window top-right
    /// (`x = window_w - banner_w - 16.0`, `y = titlebar_h + 12.0 + stack_offset_y`).
    /// Never reads `window_h` or any bottom / bottom-left coordinate.
    TopRightNotification,
    /// Channel B (`SystemHudSlot`): permanently locked to window bottom-center
    /// (`x = (window_w - hud_w) * 0.5`, `y = window_h - hud_h - 56.0`).
    BottomCenterHud,
}

impl OverlayAnchorMode {
    /// Computes the canonical window-space rect for this anchor mode.
    #[inline]
    pub fn compute_rect(
        self,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        item_w: f32,
        item_h: f32,
        stack_offset_y: f32,
    ) -> AnchorRect {
        let safe_w = if item_w.is_finite() { item_w.max(0.0) } else { 0.0 };
        let safe_h = if item_h.is_finite() { item_h.max(0.0) } else { 0.0 };
        let win_w = if window_w.is_finite() { window_w.max(0.0) } else { 0.0 };
        let win_h = if window_h.is_finite() { window_h.max(0.0) } else { 0.0 };
        let tb_h = if titlebar_h.is_finite() { titlebar_h.max(0.0) } else { 0.0 };
        let stack_y = if stack_offset_y.is_finite() {
            stack_offset_y.max(0.0)
        } else {
            0.0
        };
        match self {
            Self::TopRightNotification => AnchorRect::new(
                (win_w - safe_w - NOTIFICATION_LANE_MARGIN_RIGHT_DIP).max(0.0),
                tb_h + NOTIFICATION_LANE_TOP_GAP_DIP + stack_y,
                safe_w,
                safe_h,
            ),
            Self::BottomCenterHud => AnchorRect::new(
                ((win_w - safe_w) * 0.5).max(0.0),
                (win_h - safe_h - SYSTEM_HUD_BOTTOM_MARGIN_DIP).max(tb_h),
                safe_w,
                safe_h,
            ),
        }
    }
}

/// Lifecycle phase of an individual transient floating overlay instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayLifecyclePhase {
    Entering,
    Active,
    /// Completing exit strictly at its own immutable `frozen_rect` before destruction.
    Dismissing,
}
