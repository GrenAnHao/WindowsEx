//! [`MacSheet`], [`SheetMotionState`], and [`sheet_transition`].

use rune::{Color, El, Spring, Transition, col, el, text};

use crate::materials::shadow_wrapper;
use crate::motion::{AnalyticSpring1D, MacMotion, SPRING_SHEET};
use crate::overlay_host::{OVERLAY_PANEL_ENTER_ALPHA, sheet_overlay_transition};
use crate::theme::MacTheme;
use crate::tokens::WINDOW_SHADOW_MARGIN_DIP;
use crate::tokens::sizes::{SHEET_CORNER_RADIUS_DIP, SHEET_PADDING_DIP};
use crate::tokens::typography::{MacTextRole, MacTypography};

use super::shared::apply_sheet_surface_and_shadow;

/// Official macOS 27 Sheet reveal scale (`0.94 -> 1.0`) and nested depth step (`0.96`,
/// `interactions.md` §5.3).
pub const SHEET_REVEAL_INITIAL_SCALE: f32 = 0.94;
pub const SHEET_NESTED_DEPTH_SCALE: f32 = 0.96;

/// Official macOS 27 Sheet & Save Dialog modal content scrim opacity (`rgba(0,0,0,0.28)`),
/// clipped strictly to `y >= titlebar_height` inside Plane A `ContentModalLayer`.
pub const SHEET_MODAL_OVERLAY_ALPHA: f32 = 0.28;

/// Returns the official Rune [`Transition`] for a macOS modal sheet sliding down flush from
/// `titlebar_height` at locked Frame-0 material opacity (`1.0`, collapsing spatial slide under
/// `Reduce Motion`).
pub fn sheet_transition(reduce_motion: bool) -> Transition {
    sheet_overlay_transition(reduce_motion).0
}

/// Deterministic spring driver for modal [`MacSheet`] drop/rise animations (`SPRING_SHEET`,
/// `scale = 0.94 -> 1.0`, `translate_y = -12 -> 0`, `opacity = 0 -> 1`, parent dim, and nested
/// secondary sheet `scale = 0.96^depth` depth step per `interactions.md` §5.3).
#[derive(Clone, Copy, Debug)]
pub struct SheetMotionState {
    pub open: bool,
    pub drop_distance_dip: f32,
    pub nested_depth: u8,
    progress: AnalyticSpring1D,
}

impl Default for SheetMotionState {
    fn default() -> Self {
        Self::new(false, 12.0)
    }
}

impl SheetMotionState {
    /// Creates a new sheet motion state settled at `open` with vertical travel `drop_distance_dip`.
    pub fn new(open: bool, drop_distance_dip: f32) -> Self {
        let initial = if open { 1.0 } else { 0.0 };
        Self {
            open,
            drop_distance_dip: if drop_distance_dip.is_finite() && drop_distance_dip >= 0.0 {
                drop_distance_dip
            } else {
                12.0
            },
            nested_depth: 0,
            progress: AnalyticSpring1D::normalized(initial),
        }
    }

    /// Configures nested sheet depth (`0` = frontmost sheet, `1+` = parent sheet recessed behind a
    /// secondary modal sheet at `0.96^depth` scale per `interactions.md` §5.3).
    pub const fn with_nested_depth(mut self, depth: u8) -> Self {
        self.nested_depth = depth;
        self
    }

    /// Updates nested depth for a parent sheet when a child modal sheet opens/closes above it.
    pub fn set_nested_depth(&mut self, depth: u8) {
        self.nested_depth = depth;
    }

    /// Targets `open` (dropping from `-drop_distance_dip` to `0.0`), snapping under `reduce_motion`.
    pub fn set_open(&mut self, open: bool, reduce_motion: bool) {
        self.open = open;
        self.progress
            .set_target_with_motion(if open { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances the sheet spring by `dt` seconds. Returns `true` if values changed.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        self.progress
            .step_with_motion(SPRING_SHEET, dt, reduce_motion)
    }

    /// Normalized openness `[0.0..=1.0]`.
    #[inline]
    pub const fn progress(&self) -> f32 {
        self.progress.pos
    }

    /// Current vertical offset in DIPs (`-drop_distance_dip` closed -> `0.0` settled open).
    #[inline]
    pub fn offset_y_dip(&self) -> f32 {
        -(1.0 - self.progress.pos.clamp(0.0, 1.0)) * self.drop_distance_dip
    }

    /// Current sheet scale combining entrance (`0.94 -> 1.0`) and nested depth (`0.96^depth`).
    /// Returns `1.0` under `reduce_motion`.
    #[inline]
    pub fn scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        let p = self.progress.pos.clamp(0.0, 1.0);
        let reveal = SHEET_REVEAL_INITIAL_SCALE + (1.0 - SHEET_REVEAL_INITIAL_SCALE) * p;
        let depth_step = SHEET_NESTED_DEPTH_SCALE.powi(i32::from(self.nested_depth));
        reveal * depth_step
    }

    /// Current sheet opacity `[0.0..=1.0]`.
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.progress.pos.clamp(0.0, 1.0)
    }

    /// Current backdrop scrim opacity `[0.0..=1.0]`.
    #[inline]
    pub fn scrim_opacity(&self) -> f32 {
        self.progress.pos.clamp(0.0, 1.0)
    }

    /// Parent dimming overlay alpha (`#000@0.20 * scrim_opacity()`, boosted when nested).
    #[inline]
    pub fn parent_dim_alpha(&self) -> f32 {
        let base = SHEET_MODAL_OVERLAY_ALPHA * self.scrim_opacity();
        let nested_extra = f32::from(self.nested_depth) * 0.10;
        (base + nested_extra).min(0.60)
    }

    #[inline]
    pub const fn is_settled(&self) -> bool {
        self.progress.settled
    }

    #[inline]
    pub fn spring(&self, reduce_motion: bool) -> Spring {
        MacMotion::resolve(SPRING_SHEET, reduce_motion)
    }
}

/// macOS 27.0.2 modal sheet (`r = 16pt`, full-bleed `0pt` default padding [`SHEET_PADDING_DIP`],
/// Light zero inner border / Dark `1pt #FFF@0.20`, `ShadowElevation::WindowActive`, parent dim &
/// nested `scale = 0.96` depth step).
pub struct MacSheet {
    key: Option<String>,
    title: Option<String>,
    subtitle: Option<String>,
    width: f32,
    height: Option<f32>,
    content_padding: f32,
    nested_depth: u8,
    show_overlay: bool,
    shadow_margin: f32,
    motion_state: Option<SheetMotionState>,
    body: Vec<El>,
    footer: Option<El>,
}

impl Default for MacSheet {
    fn default() -> Self {
        Self::new()
    }
}

impl MacSheet {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            subtitle: None,
            width: 440.0,
            height: None,
            content_padding: SHEET_PADDING_DIP,
            nested_depth: 0,
            show_overlay: false,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            motion_state: None,
            body: Vec::new(),
            footer: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 0.0 {
            self.width = width;
        }
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 {
            self.height = Some(height);
        }
        self
    }

    /// Overrides inner content padding (default `SHEET_PADDING_DIP = 0.0pt` full-bleed per `T5-P1-03`).
    pub fn content_padding(mut self, padding_dip: f32) -> Self {
        self.content_padding = padding_dip.max(0.0);
        self
    }

    /// Sets nested modal sheet depth (`0` = frontmost, `1+` = recessed behind secondary sheet at
    /// `0.96^depth` scale + parent dim per `interactions.md` §5.3).
    pub fn nested_depth(mut self, depth: u8) -> Self {
        self.nested_depth = depth;
        self
    }

    pub fn overlay(mut self, show: bool) -> Self {
        self.show_overlay = show;
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    pub fn motion_state(mut self, state: SheetMotionState) -> Self {
        self.motion_state = Some(state);
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.body.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.body.extend(children);
        self
    }

    pub fn footer(mut self, footer: El) -> Self {
        self.footer = Some(footer);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let pad = self.content_padding;
        let mut inner = col()
            .key("mac-sheet-inner")
            .w_full()
            .padding(pad)
            .gap(if pad > 0.0 { 14.0 } else { 0.0 })
            .radius(SHEET_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(SHEET_CORNER_RADIUS_DIP);
        if self.height.is_some() {
            inner = inner.h_full();
        }

        if self.title.is_some() || self.subtitle.is_some() {
            let mut header = col().key("mac-sheet-header").w_full().gap(4.0);
            if pad <= 0.01 {
                header = header.pt(18.0).px(20.0).pb(12.0);
            }
            if let Some(t) = &self.title {
                header = header.child(
                    text(t.as_str())
                        .font(MacTypography::style(MacTextRole::Title3, true))
                        .color(palette.label_primary),
                );
            }
            if let Some(sub) = &self.subtitle {
                header = header.child(
                    text(sub.as_str())
                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                        .color(palette.label_secondary)
                        .wrap()
                        .w_full(),
                );
            }
            inner = inner.child(header);
        }

        inner = inner.children(self.body);
        if let Some(footer) = self.footer {
            let footer_node = if pad <= 0.01 {
                el().w_full().pt(12.0).px(20.0).pb(20.0).child(footer)
            } else {
                footer
            };
            inner = inner.child(footer_node);
        }

        let effective_depth = self
            .motion_state
            .map_or(self.nested_depth, |ms| ms.nested_depth.max(self.nested_depth));

        // Subtle parent dim curtain over a recessed parent sheet when a secondary sheet sits above.
        if effective_depth > 0 {
            let dim_alpha = (f32::from(effective_depth) * 0.14).min(0.40);
            inner = inner.child(
                el().key("mac-sheet-nested-dim")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(Color::BLACK.alpha(dim_alpha))
                    .a11y_hidden(),
            );
        }

        // Keep `.clip_rounded` on inner `inner` so outer `box_shadow` stays unclipped.
        // `.instant_changes()` guarantees internal header/body/footer mount at 100% on Frame 0.
        let (sheet_tr, sheet_enter, sheet_exit) = sheet_overlay_transition(theme.reduce_motion);
        let mut card = col()
            .role("dialog")
            .w(self.width)
            .radius(SHEET_CORNER_RADIUS_DIP)
            .origin(0.5, 0.0)
            .instant_changes()
            .hit()
            .transition(sheet_tr)
            .transition_motion(sheet_enter, sheet_exit);

        if let Some(key) = self.key {
            card = card.key(key);
        }
        if let Some(title) = self.title {
            card = card.label(title);
        }
        if let Some(h) = self.height {
            card = card.h(h);
        }

        if let Some(ms) = self.motion_state {
            let eff_ms = ms.with_nested_depth(effective_depth);
            let sc = eff_ms.scale(theme.reduce_motion);
            // Never attenuate a newly opening sheet below `1.0` on Frame 0 so Rune keeps
            // `in_layer == false` and renders full Tier-3 frosted backdrop density immediately.
            let layer_alpha = if eff_ms.open {
                OVERLAY_PANEL_ENTER_ALPHA
                    + (1.0 - OVERLAY_PANEL_ENTER_ALPHA) * eff_ms.opacity()
            } else {
                eff_ms.opacity()
            };
            card = card.offset(0.0, eff_ms.offset_y_dip()).opacity(layer_alpha);
            if (sc - 1.0).abs() > 0.001 {
                card = card.scale(sc);
            }
        } else if effective_depth > 0 && !theme.reduce_motion {
            let sc = SHEET_NESTED_DEPTH_SCALE.powi(i32::from(effective_depth));
            card = card.scale(sc);
        }

        let effective_shadow_margin = if self.show_overlay {
            0.0
        } else {
            self.shadow_margin
        };
        card = apply_sheet_surface_and_shadow(card, effective_shadow_margin, theme);
        card = card.child(inner);

        if self.show_overlay {
            // Modal sheet mounts inside Plane A (`y >= titlebar_height`): slide down FLUSH from
            // the top of Plane A (`justify_start` + `items_center`) with `rgba(0,0,0,0.28)` scrim
            // clipped strictly below the titlebar — NEVER dimming titlebar or traffic lights!
            let base_alpha = match self.motion_state {
                Some(ms) if ms.open => {
                    let eff = ms.with_nested_depth(effective_depth);
                    let nested_extra = f32::from(eff.nested_depth) * 0.10;
                    (SHEET_MODAL_OVERLAY_ALPHA + nested_extra).min(0.60)
                }
                Some(ms) => ms.with_nested_depth(effective_depth).parent_dim_alpha(),
                None => SHEET_MODAL_OVERLAY_ALPHA,
            };
            let scrim_alpha = if theme.high_contrast {
                (base_alpha + 0.12).min(0.65)
            } else {
                base_alpha
            };
            col()
                .key("mac-sheet-overlay")
                .w_full()
                .h_full()
                .items_center()
                .justify_start()
                .fill(Color::BLACK.alpha(scrim_alpha))
                .transition(Transition::none())
                .motion(Spring::NONE)
                .child(card)
        } else if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        }
    }
}
