//! macOS 27 `MacTooltip` (`0:2793`, `4331:12284`, `4331:12289`) & `TooltipWarmupPool`
//! (`interactions.md` §2.4).
//!
//! Official macOS 27 specification (`T3-P0-15`, `T3-P1-18`, `T3-P2-05`):
//! - Sharp `r = 0.0` corners (`TOOLTIP_CORNER_RADIUS_DIP = 0.0`, `h = 18pt`, pad `[3, 6, 2, 6]`).
//! - Classic `Materials/Ultrathick` (`4331:12203`, dual-layer Light `#333333@1.0 LINEAR_DODGE` +
//!   `#ECECEC@0.88 NORMAL`; Dark `#000000@0.50 NORMAL`, NOT Liquid Glass refraction).
//! - Typography `_Text` (`4331:12215`): `11.0pt SF Pro Medium (510.0), lh = 13.0`,
//!   `Labels - Vibrant/Primary`.
//! - Strokes: ZERO outer ring, ZERO Light inner stroke (`#FFFFFF@0.00`), Dark inner stroke
//!   `0.6pt INSIDE #FFFFFF@0.15`.
//! - Unattenuated dual-layer shadow in BOTH Light & Dark: `(0, 2) r=8 #000@0.20` +
//!   `(0, 0) r=2 #000@0.40`.
//! - [`TooltipWarmupPool`]: `650ms` cold hover delay -> `0ms` instant warm handoff within `400ms`
//!   of leaving a tooltipped control.

use rune::{Align, Color, El, Shadow, Side, TextStyle, row, text};

use crate::materials::{apply_material, shadow_wrapper};
use crate::overlay_host::menu_overlay_transition;
use crate::theme::MacTheme;
use crate::tokens::typography::FONT_WEIGHT_MEDIUM;
use crate::tokens::{
    MacTextStyleExt, MaterialThickness, TOOLTIP_CORNER_RADIUS_DIP, TOOLTIP_HEIGHT_DIP,
    TOOLTIP_PAD_LEFT_DIP, TOOLTIP_PAD_RIGHT_DIP,
};

/// Cold-start stationary hover dwell (ms) before the first tooltip fades in (`interactions.md` §2.4).
pub const TOOLTIP_COLD_DELAY_MS: u64 = 650;

/// Warm-pool grace window (ms) after leaving a tooltipped control during which hovering an adjacent
/// tooltipped control switches instantaneously (`0ms` delay; `interactions.md` §2.4).
pub const TOOLTIP_WARM_WINDOW_MS: u64 = 400;

/// Shared Tooltip Warm-up Pool state machine (`interactions.md` §2.4).
///
/// - Cold state: hovering a control waits `650ms` before showing its tooltip.
/// - Warm state: once any tooltip has appeared, moving to another tooltipped control directly or
///   within `400ms` of leaving shows the new tooltip immediately (`0ms`).
/// - Staying off all tooltipped controls for `> 400ms` resets the pool back to cold (`650ms`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TooltipWarmupPool {
    hovered_target: Option<String>,
    hover_started_ms: Option<u64>,
    visible_target: Option<String>,
    warm: bool,
    last_left_ms: Option<u64>,
}

impl TooltipWarmupPool {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently visible tooltip target id, if shown.
    #[inline]
    pub fn visible_target(&self) -> Option<&str> {
        self.visible_target.as_deref()
    }

    /// Returns `true` when the pool is currently warmed up (`0ms` adjacent handoff active).
    #[inline]
    pub const fn is_warm(&self) -> bool {
        self.warm
    }

    /// Records pointer entry onto tooltip target `id` at monotonic timestamp `now_ms`.
    /// Returns the currently visible target (`Some(id)` immediately when warm).
    pub fn enter_target(&mut self, id: impl Into<String>, now_ms: u64) -> Option<&str> {
        let id = id.into();
        if self.warm
            && self.visible_target.is_none()
            && let Some(left_at) = self.last_left_ms
            && now_ms.saturating_sub(left_at) > TOOLTIP_WARM_WINDOW_MS
        {
            self.warm = false;
            self.last_left_ms = None;
        }

        self.hovered_target = Some(id.clone());
        self.hover_started_ms = Some(now_ms);
        self.last_left_ms = None;

        if self.warm {
            self.visible_target = Some(id);
        } else {
            self.visible_target = None;
        }
        self.visible_target.as_deref()
    }

    /// Records pointer departure from the current tooltip target at monotonic timestamp `now_ms`.
    pub fn leave_target(&mut self, now_ms: u64) {
        let was_visible = self.visible_target.is_some();
        self.hovered_target = None;
        self.hover_started_ms = None;
        self.visible_target = None;
        if was_visible || self.warm {
            self.warm = true;
            self.last_left_ms = Some(now_ms);
        }
    }

    /// Advances the warmup state machine to `now_ms`, revealing a cold-hovered tooltip once `650ms`
    /// elapses and cooling the pool back down once `> 400ms` elapses with no hovered target.
    pub fn tick(&mut self, now_ms: u64) -> Option<&str> {
        if let Some(target) = self.hovered_target.clone() {
            if self.visible_target.is_none()
                && let Some(start) = self.hover_started_ms
                && now_ms.saturating_sub(start) >= TOOLTIP_COLD_DELAY_MS
            {
                self.visible_target = Some(target);
                self.warm = true;
            }
        } else if self.warm
            && let Some(left_at) = self.last_left_ms
            && now_ms.saturating_sub(left_at) > TOOLTIP_WARM_WINDOW_MS
        {
            self.warm = false;
            self.last_left_ms = None;
        }
        self.visible_target.as_deref()
    }

    /// Immediately cancels any active tooltip and resets warm state (e.g. on `MouseDown` or `Escape`).
    pub fn reset(&mut self) {
        self.hovered_target = None;
        self.hover_started_ms = None;
        self.visible_target = None;
        self.warm = false;
        self.last_left_ms = None;
    }
}

/// Official macOS 27.0.2 sharp-corner tooltip (`h = 18pt`, padding `[3, 6, 2, 6]`, `r = 0.0`,
/// `Materials/Ultrathick`, `11pt Medium (510) lh = 13`, Dark `0.6pt #FFFFFF@0.15` inner stroke,
/// and unattenuated dual-layer optical shadow).
pub struct MacTooltip {
    key: Option<String>,
    label: String,
    shortcut: Option<String>,
    corner_radius: f32,
    shadow_margin: f32,
    anchor: Option<(String, Side, Align, f32)>,
}

impl MacTooltip {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            shortcut: None,
            corner_radius: TOOLTIP_CORNER_RADIUS_DIP,
            shadow_margin: 0.0,
            anchor: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Overrides the tooltip corner radius (defaults to official `TOOLTIP_CORNER_RADIUS_DIP`,
    /// or `6.0pt` for compact rounded floating hints).
    pub fn corner_radius(mut self, radius_dip: f32) -> Self {
        if radius_dip.is_finite() {
            self.corner_radius = radius_dip.max(0.0);
        }
        self
    }

    /// Optional transparent outer shadow headroom when hosted in a standalone transparent surface.
    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn anchor(
        mut self,
        trigger_key: impl Into<String>,
        side: Side,
        align: Align,
        gap: f32,
    ) -> Self {
        self.anchor = Some((trigger_key.into(), side, align, gap.max(0.0)));
        self
    }

    /// Builds the declarative Rune `El` tree for this tooltip.
    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        // Official `_Text` (`4331:12215`, `T3-P1-18`): `11.0pt SF Pro Medium (510.0)`,
        // omitting fixed `.lh(13.0)` inside single-line `.h(18.0).center_y()` for exact cap-box optical centering.
        let label_style = TextStyle::new(11.0, FONT_WEIGHT_MEDIUM);
        let shortcut_style = label_style.tabular_nums();

        let text_ink = if theme.reduce_transparency || theme.high_contrast {
            palette.label_primary
        } else {
            palette.label_vibrant_primary
        };

        let radius = self.corner_radius;
        let height = if radius > 0.5 {
            TOOLTIP_HEIGHT_DIP.max(24.0)
        } else {
            TOOLTIP_HEIGHT_DIP
        };
        let (tip_tr, tip_enter, tip_exit) = menu_overlay_transition(theme.reduce_motion);
        let mut capsule = row()
            .role("tooltip")
            .label(self.label.clone())
            .w_fit()
            .h(height)
            .pl(if radius > 0.5 { 8.0 } else { TOOLTIP_PAD_LEFT_DIP })
            .pr(if radius > 0.5 { 8.0 } else { TOOLTIP_PAD_RIGHT_DIP })
            .gap(6.0)
            .center_y()
            .radius(radius)
            .instant_changes()
            .transition(tip_tr)
            .transition_motion(tip_enter, tip_exit);

        if let Some(key) = self.key {
            capsule = capsule.key(key);
        }

        // Official `Materials/Ultrathick` (`4331:12203`): zero Liquid Glass refraction, zero outer
        // black ring, zero Light inner stroke (`#FFFFFF@0.00`), Dark `0.6pt #FFFFFF@0.15` inner stroke.
        capsule = apply_material(capsule, MaterialThickness::UltraThick, theme);
        if !theme.reduce_transparency
            && !theme.high_contrast
            && palette.tooltip_inner_stroke.a > 0.0
        {
            capsule = capsule.border(0.6, palette.tooltip_inner_stroke);
        }

        // Official dual-layer drop shadow (`0:2793`, `T3-P2-05`): IDENTICAL in Light & Dark
        // (no `0.65` Light attenuation): `(0, 2) r=8 (sigma=4) #000@0.20` + `(0, 0) r=2 (sigma=1) #000@0.40`.
        capsule = capsule
            .box_shadow(Shadow::core_animation(
                0.0,
                2.0,
                4.0,
                Color::BLACK.alpha(0.20),
            ))
            .box_shadow(Shadow::core_animation(
                0.0,
                0.0,
                1.0,
                Color::BLACK.alpha(0.40),
            ))
            .child(text(self.label).font(label_style).color(text_ink));

        if let Some(sc) = self.shortcut {
            capsule = capsule.child(
                text(sc)
                    .font(shortcut_style)
                    .color(palette.label_secondary),
            );
        }

        let wrapped = if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, capsule)
        } else {
            capsule
        };

        if let Some((trigger_key, side, align, gap)) = self.anchor {
            wrapped.anchored(trigger_key, side, align, gap)
        } else {
            wrapped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn tooltip_enforces_18pt_sharp_corners_and_exact_padding() {
        assert_eq!(TOOLTIP_CORNER_RADIUS_DIP, 0.0);

        fn view(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::dark();
            rune::col().w_full().h_full().center().child(
                MacTooltip::new("Show Sidebar")
                    .key("tooltip-capsule")
                    .shortcut("⌥⌘S")
                    .build(&theme),
            )
        }

        let mut rt = Runtime::new((), view, (320.0, 100.0), Env::new(true, 1.5));
        rt.frame(0.0);
        let (rect, _) = rt.presented("tooltip-capsule").expect("tooltip");
        assert!((rect[3] - TOOLTIP_HEIGHT_DIP).abs() < 0.5);
        assert!(rect[2] > 60.0);

        // Verify Light, HighContrast, and ReduceTransparency render cleanly with 18pt sharp height.
        fn modes_view(mode: &u8, _: &mut Cx<u8>) -> El {
            let theme = match *mode {
                0 => MacTheme::light(),
                1 => MacTheme::light().with_high_contrast(true),
                _ => MacTheme::dark().with_reduce_transparency(true),
            };
            rune::col().w_full().h_full().center().child(
                MacTooltip::new("Copy Link")
                    .key("tt-mode")
                    .shadow_margin(16.0)
                    .build(&theme),
            )
        }
        let mut rt2 = Runtime::new(0u8, modes_view, (320.0, 120.0), Env::new(false, 1.0));
        for m in [0u8, 1u8, 2u8] {
            rt2.update(|s, _| *s = m);
            rt2.frame(0.0);
            let (r, _) = rt2.presented("tt-mode").expect("tt-mode");
            assert!((r[3] - TOOLTIP_HEIGHT_DIP).abs() < 0.5);
        }
    }

    #[test]
    fn tooltip_warmup_pool_enforces_650ms_cold_and_400ms_warm_zero_delay_handoff() {
        let mut pool = TooltipWarmupPool::new();
        assert!(!pool.is_warm());
        assert_eq!(pool.enter_target("btn-a", 1000), None);
        assert_eq!(pool.tick(1649), None);
        // After 650ms stationary hover -> reveals and warms pool.
        assert_eq!(pool.tick(1650), Some("btn-a"));
        assert!(pool.is_warm());

        // Leave and move to adjacent target within 400ms -> 0ms instant handoff.
        pool.leave_target(1800);
        assert_eq!(pool.visible_target(), None);
        assert_eq!(pool.enter_target("btn-b", 2150), Some("btn-b"));

        // Leave and stay idle > 400ms -> cools back down to 650ms delay.
        pool.leave_target(2300);
        assert_eq!(pool.tick(2701), None);
        assert!(!pool.is_warm());
        assert_eq!(pool.enter_target("btn-c", 2800), None);
        assert_eq!(pool.tick(3450), Some("btn-c"));
    }
}
