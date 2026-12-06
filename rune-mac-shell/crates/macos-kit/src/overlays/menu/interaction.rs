//! macOS 27 menu click-confirmation blink (`35ms Off -> 45ms On -> 120ms FadeOut`) and
//! `180ms` cascading submenu diagonal Safe Triangle hover-protection helpers.

use crate::motion::{
    POPOVER_DISMISS_CONTENT_LEAD_RATIO, REDUCE_MOTION_DEFAULT_FADE_MS, REDUCE_MOTION_MAX_FADE_MS,
};

/// Selection confirmation blink off phase (`interactions.md` §2.2: `35ms`).
pub const MENU_BLINK_OFF_MS: u64 = 35;
/// Selection confirmation blink on phase (`interactions.md` §2.2: `45ms`).
pub const MENU_BLINK_ON_MS: u64 = 45;
/// Selection confirmation blink fadeout phase (`interactions.md` §2.2: `120ms`).
pub const MENU_BLINK_FADEOUT_MS: u64 = 120;
/// Total selection confirmation blink duration (`35 + 45 + 120 = 200ms`).
pub const MENU_BLINK_TOTAL_MS: u64 = MENU_BLINK_OFF_MS + MENU_BLINK_ON_MS + MENU_BLINK_FADEOUT_MS;

/// Cascading submenu Safe Triangle protection lock duration (`interactions.md` §2.2: `180ms`).
pub const SUBMENU_SAFE_TRIANGLE_MS: u64 = 180;

/// Active visual phase of a clicked menu item's macOS confirmation blink
/// (`35ms Off -> 45ms On -> 120ms FadeOut`, totaling `200ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuConfirmFlashPhase {
    Off,
    On,
    FadeOut,
}

/// Deterministic state machine tracking the macOS menu click-confirmation blink
/// (`35ms Off -> 45ms On -> 120ms FadeOut` per `interactions.md` §2.2, or `<= 80ms` pure opacity
/// fade under `Reduce Motion`).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuConfirmFlashState {
    action_id: String,
    started_at: Option<f64>,
    phase: MenuConfirmFlashPhase,
    reduce_motion: bool,
    reduce_motion_fade_ms: u32,
    shell_opacity: f32,
    content_opacity: f32,
}

impl MenuConfirmFlashState {
    /// Starts a new confirmation blink for `action_id`.
    pub fn start(action_id: impl Into<String>, reduce_motion: bool) -> Self {
        let initial_phase = if reduce_motion {
            MenuConfirmFlashPhase::FadeOut
        } else {
            MenuConfirmFlashPhase::Off
        };
        Self {
            action_id: action_id.into(),
            started_at: None,
            phase: initial_phase,
            reduce_motion,
            reduce_motion_fade_ms: REDUCE_MOTION_DEFAULT_FADE_MS,
            shell_opacity: 1.0,
            content_opacity: 1.0,
        }
    }

    /// Overrides the `Reduce Motion` fade duration (clamped to `<= 80ms`).
    pub fn with_reduce_motion_fade_ms(mut self, fade_ms: u32) -> Self {
        self.reduce_motion_fade_ms = fade_ms.min(REDUCE_MOTION_MAX_FADE_MS);
        self
    }

    #[inline]
    pub fn action_id(&self) -> &str {
        &self.action_id
    }

    #[inline]
    pub const fn phase(&self) -> MenuConfirmFlashPhase {
        self.phase
    }

    #[inline]
    pub const fn shell_opacity(&self) -> f32 {
        self.shell_opacity
    }

    #[inline]
    pub const fn content_opacity(&self) -> f32 {
        self.content_opacity
    }

    /// Returns `true` when `item_id` should paint the confirmation highlight fill (`On` / `FadeOut`).
    #[inline]
    pub fn is_item_highlighted(&self, item_id: &str) -> bool {
        self.action_id == item_id
            && matches!(
                self.phase,
                MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut
            )
    }

    /// Advances the confirmation blink to monotonic timestamp `now_secs`.
    /// Returns `Some(action_id)` once the blink completes, or `None` while still in flight.
    pub fn advance(&mut self, now_secs: f64) -> Option<String> {
        let started = *self.started_at.get_or_insert(now_secs);
        let elapsed_ms = ((now_secs - started).max(0.0) * 1000.0) as u64;

        if self.reduce_motion {
            let fade_ms = u64::from(self.reduce_motion_fade_ms);
            if elapsed_ms < fade_ms && fade_ms > 0 {
                self.phase = MenuConfirmFlashPhase::FadeOut;
                let progress = (elapsed_ms as f32 / fade_ms as f32).clamp(0.0, 1.0);
                self.shell_opacity = 1.0 - progress;
                self.content_opacity = 1.0;
                return None;
            }
            self.shell_opacity = 0.0;
            self.content_opacity = 0.0;
            return Some(self.action_id.clone());
        }

        let on_start = MENU_BLINK_OFF_MS;
        let fade_start = MENU_BLINK_OFF_MS + MENU_BLINK_ON_MS;
        let total = MENU_BLINK_TOTAL_MS;

        if elapsed_ms < on_start {
            self.phase = MenuConfirmFlashPhase::Off;
            self.shell_opacity = 1.0;
            self.content_opacity = 1.0;
            None
        } else if elapsed_ms < fade_start {
            self.phase = MenuConfirmFlashPhase::On;
            self.shell_opacity = 1.0;
            self.content_opacity = 1.0;
            None
        } else if elapsed_ms < total && MENU_BLINK_FADEOUT_MS > 0 {
            self.phase = MenuConfirmFlashPhase::FadeOut;
            let fade_elapsed = (elapsed_ms - fade_start) as f32;
            let progress = (fade_elapsed / MENU_BLINK_FADEOUT_MS as f32).clamp(0.0, 1.0);
            self.shell_opacity = (1.0 - progress).clamp(0.0, 1.0);
            self.content_opacity =
                (1.0 - progress / POPOVER_DISMISS_CONTENT_LEAD_RATIO).clamp(0.0, 1.0);
            None
        } else {
            self.shell_opacity = 0.0;
            self.content_opacity = 0.0;
            Some(self.action_id.clone())
        }
    }
}

/// Diagonal Safe Triangle hover-protection lock (`180ms`) for cascading submenus
/// (`interactions.md` §2.2).
///
/// While a submenu is open, moving diagonally from the parent trigger row toward the submenu's
/// top/bottom edge vertices holds the submenu open for up to `180ms` so crossing neighboring
/// parent rows never prematurely tears down the submenu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubmenuSafeTriangle {
    origin: [f32; 2],
    submenu_rect: [f32; 4],
    locked_at_secs: f64,
    hold_window_secs: f64,
}

impl SubmenuSafeTriangle {
    /// Creates a Safe Triangle lock anchored at pointer `origin` pointing toward `submenu_rect`
    /// (`[x, y, w, h]`) starting at monotonic timestamp `now_secs` (`180ms` default window).
    #[inline]
    pub fn new(origin: [f32; 2], submenu_rect: [f32; 4], now_secs: f64) -> Self {
        Self {
            origin,
            submenu_rect,
            locked_at_secs: now_secs,
            hold_window_secs: SUBMENU_SAFE_TRIANGLE_MS as f64 / 1000.0,
        }
    }

    /// Returns the `[origin, near_top, near_bottom]` triangle vertices facing `origin`.
    pub fn vertices(&self) -> ([f32; 2], [f32; 2], [f32; 2]) {
        let [sx, sy, sw, sh] = self.submenu_rect;
        // Choose the near vertical edge of the submenu rectangle relative to `origin.x`.
        let edge_x = if self.origin[0] <= sx + sw * 0.5 {
            sx
        } else {
            sx + sw
        };
        (self.origin, [edge_x, sy], [edge_x, sy + sh])
    }

    /// Exact 2D point-in-triangle inclusion test (inclusive of edges).
    pub fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
        let cross = |p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]| {
            (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])
        };
        let d1 = cross(p, a, b);
        let d2 = cross(p, b, c);
        let d3 = cross(p, c, a);
        let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
        let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
        !(has_neg && has_pos)
    }

    /// Returns `true` if `pointer` lies inside `submenu_rect`.
    #[inline]
    pub fn contains_submenu(&self, pointer: [f32; 2]) -> bool {
        let [sx, sy, sw, sh] = self.submenu_rect;
        pointer[0] >= sx && pointer[0] <= sx + sw && pointer[1] >= sy && pointer[1] <= sy + sh
    }

    /// Evaluates whether the active submenu should remain locked open when `pointer` hovers another
    /// parent row at `now_secs`. Refreshes the triangle apex as the pointer progresses closer to
    /// the submenu inside the `180ms` protection window.
    pub fn should_hold_submenu(&mut self, pointer: [f32; 2], now_secs: f64) -> bool {
        if self.contains_submenu(pointer) {
            return true;
        }
        let elapsed = (now_secs - self.locked_at_secs).max(0.0);
        if elapsed > self.hold_window_secs {
            return false;
        }
        let (a, b, c) = self.vertices();
        if Self::point_in_triangle(pointer, a, b, c) {
            self.origin = pointer;
            true
        } else {
            false
        }
    }
}
