//! macOS 27.0.2 auxiliary display & separator controls:
//! `MacBadge`, `MacTag`, `MacKeycap`, and `MacDivider`.
//!
//! Aligned with Track 4 audit (`T4-P2-06`):
//! - Mini font sizes converged to `10.0 pt` minimum (`Global/Font Size`), omitting fixed `.lh(...)`
//!   on single-line pills for mathematical cap-box centering.
//! - Eliminates non-standard `560.0` / `600.0` weights in favor of official SF Pro variable weight
//!   stops (`FONT_WEIGHT_MEDIUM = 510.0` / `FONT_WEIGHT_SEMIBOLD = 590.0`).
//! - Adds blur-free `OverGlass` vibrant blend compositing (`OVERLAY` + `LINEAR_BURN`/`LINEAR_DODGE`
//!   for pill fills, `LINEAR_BURN`/`LINEAR_DODGE` for separators) with `>= 0.95` opaque matte
//!   fallback under `theme.reduce_transparency`.

use rune::{Color, El, Icon, Shadow, Tx, el, hairline, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, FigmaBlendMode, MacAccent, blend_srgb_over, srgb_rgba};
use crate::tokens::sizes::{CAPSULE_RADIUS_DIP, ControlSize, GLOBAL_RADIUS};
use crate::tokens::typography::{
    FONT_WEIGHT_MEDIUM, FONT_WEIGHT_SEMIBOLD, MacTextStyleExt, MacTypography,
};

use super::{ControlActs, effective_state, hover_overlay_color, press_overlay_color, resolved_theme};

/// Applies blur-free `_Control BG/Bordered Over-Glass` dual vibrant blend (`OVERLAY` +
/// `LINEAR_BURN`/`LINEAR_DODGE`) onto a pill container, returning an optional full-bleed second
/// blend child (or collapsing to a single `>= 0.95` opaque matte under `reduce_transparency`).
fn apply_over_glass_pill_blend(
    node: El,
    radius: f32,
    state: ControlState,
    theme: &MacTheme,
) -> (El, Option<El>) {
    let over_theme = theme.over_glass();
    let spec = over_theme.control_bg(ControlBgRole::Bordered, state, false, true);
    if theme.reduce_transparency {
        let mut matte = theme.window_bg();
        for layer in spec.blend_layers.into_iter().flatten() {
            matte = blend_srgb_over(matte, layer.color, layer.blend);
        }
        let border = if theme.dark {
            Color::WHITE.alpha(if theme.high_contrast { 0.45 } else { 0.22 })
        } else {
            Color::BLACK.alpha(if theme.high_contrast { 0.45 } else { 0.16 })
        };
        return (
            node.fill(matte.alpha(0.96))
                .border(theme.hairline_dip(), border),
            None,
        );
    }

    let mut out = node;
    if let Some(layer0) = spec.blend_layers[0] {
        out = apply_vibrant_blend(out, theme, layer0.color, layer0.blend);
    }
    let layer1_child = spec.blend_layers[1].map(|layer1| {
        apply_vibrant_blend(
            el().key("bg-vibrant-l2")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(radius)
                .continuous_corners()
                .a11y_hidden(),
            theme,
            layer1.color,
            layer1.blend,
        )
    });
    if theme.high_contrast && spec.border.a > 0.0 {
        out = out.border(theme.hairline_dip(), spec.border);
    }
    (out, layer1_child)
}

/// Visual tone for [`MacBadge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum BadgeStyle {
    #[default]
    Neutral,
    Accent,
    Subtle,
    Success,
    Warning,
    Destructive,
    OverGlass,
}

/// Compact pill status or numeric count badge (`MacBadge`).
pub struct MacBadge {
    label: String,
    style: BadgeStyle,
    icon: Option<&'static Icon>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
}

impl MacBadge {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: BadgeStyle::Neutral,
            icon: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
        }
    }

    pub fn badge_style(mut self, style: BadgeStyle) -> Self {
        self.style = style;
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        // Converged Mini font size to official `10.0 pt` minimum (`T4-P2-06`).
        let (h, px, pt) = match sz {
            ControlSize::Mini => (14.0, 5.0, 10.0),
            ControlSize::Small => (16.0, 6.0, 10.0),
            ControlSize::Medium => (18.0, 7.0, 11.0),
            ControlSize::Large => (22.0, 8.0, 12.0),
            ControlSize::ExtraLarge => (26.0, 10.0, 13.0),
        };

        let use_over_glass_blend = self.style == BadgeStyle::OverGlass
            || (eff_theme.context == SurfaceContext::OverGlass
                && matches!(self.style, BadgeStyle::Neutral | BadgeStyle::Subtle));

        let (fill, fg, border) = match self.style {
            BadgeStyle::Neutral => (
                palette.fill_secondary,
                palette.label_primary,
                Some(if eff_theme.dark {
                    Color::WHITE.alpha(0.12)
                } else {
                    Color::BLACK.alpha(0.10)
                }),
            ),
            BadgeStyle::Accent => (
                eff_theme.accent_color(),
                if eff_theme.accent == MacAccent::Yellow && !eff_theme.high_contrast {
                    srgb_rgba(24, 24, 24, 0.92)
                } else {
                    Color::WHITE
                },
                None,
            ),
            BadgeStyle::Subtle => (palette.fill_tertiary, palette.label_secondary, None),
            BadgeStyle::Success => {
                let c = MacAccent::Green.color(eff_theme.dark, eff_theme.high_contrast);
                (c.alpha(0.18), c, Some(c.alpha(0.32)))
            }
            BadgeStyle::Warning => {
                let c = MacAccent::Orange.color(eff_theme.dark, eff_theme.high_contrast);
                (c.alpha(0.18), c, Some(c.alpha(0.32)))
            }
            BadgeStyle::Destructive => {
                let c = MacAccent::Red.color(eff_theme.dark, eff_theme.high_contrast);
                (c.alpha(0.18), c, Some(c.alpha(0.32)))
            }
            BadgeStyle::OverGlass => (Color::TRANSPARENT, palette.label_primary, None),
        };

        // Official SF Pro Semibold (`590.0`), omitting fixed `.lh(...)` for exact cap-box centering.
        let font = rune::TextStyle::new(pt, FONT_WEIGHT_SEMIBOLD).tabular_nums();
        let mut badge = row()
            .role("status")
            .label(self.label.clone())
            .h(h)
            .px(px)
            .gap(4.0)
            .center()
            .radius(CAPSULE_RADIUS_DIP)
            .continuous_corners();

        if let Some(k) = self.key {
            badge = badge.key(k);
        }

        let vibrant_l2 = if use_over_glass_blend {
            let (styled, l2) =
                apply_over_glass_pill_blend(badge, CAPSULE_RADIUS_DIP, eff_state, &eff_theme);
            badge = styled;
            l2
        } else {
            badge = badge.fill(fill);
            if let Some(b) = border {
                badge = badge.border(eff_theme.hairline_dip(), b);
            }
            None
        };

        if let Some(l2) = vibrant_l2 {
            badge = badge.child(l2);
        }
        if let Some(ic) = self.icon {
            badge = badge.child(icon(ic, pt + 1.0).color(fg).a11y_hidden());
        }
        badge = badge.child(text(self.label).font(font).color(fg).a11y_hidden());
        if !enabled {
            badge.layer_opacity(0.50)
        } else {
            badge
        }
    }
}

/// Visual tone for [`MacTag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum TagStyle {
    #[default]
    Neutral,
    Tinted(MacAccent),
    Outline,
}

/// Interactive or removable token tag pill (`MacTag`).
pub struct MacTag {
    label: String,
    style: TagStyle,
    selected: bool,
    icon: Option<&'static Icon>,
    dot_color: Option<Color>,
    removable: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
    acts: ControlActs,
    remove_acts: ControlActs,
}

impl MacTag {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: TagStyle::Neutral,
            selected: false,
            icon: None,
            dot_color: None,
            removable: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
            acts: ControlActs::default(),
            remove_acts: ControlActs::default(),
        }
    }

    pub fn tag_style(mut self, style: TagStyle) -> Self {
        self.style = style;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn dot(mut self, color: Color) -> Self {
        self.dot_color = Some(color);
        self
    }

    pub fn removable(mut self, removable: bool) -> Self {
        self.removable = removable;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_remove<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.removable = true;
        self.remove_acts.press(f);
        self
    }

    pub fn on_remove_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.removable = true;
        self.remove_acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let (h, px) = match sz {
            ControlSize::Mini => (16.0, 6.0),
            ControlSize::Small => (18.0, 7.0),
            ControlSize::Medium => (22.0, 9.0),
            ControlSize::Large => (26.0, 11.0),
            ControlSize::ExtraLarge => (30.0, 13.0),
        };
        let radius = GLOBAL_RADIUS.for_size(sz);

        let use_over_glass_neutral = !self.selected
            && self.style == TagStyle::Neutral
            && eff_theme.context == SurfaceContext::OverGlass;

        let (fill, fg, border) = if self.selected {
            let ac = eff_theme.accent_color();
            (ac, Color::WHITE, ac)
        } else {
            match self.style {
                TagStyle::Neutral => (
                    palette.fill_secondary,
                    palette.label_primary,
                    if eff_theme.dark {
                        Color::WHITE.alpha(0.12)
                    } else {
                        Color::BLACK.alpha(0.10)
                    },
                ),
                TagStyle::Tinted(acc) => {
                    let c = acc.color(eff_theme.dark, eff_theme.high_contrast);
                    (c.alpha(0.16), c, c.alpha(0.32))
                }
                TagStyle::Outline => (
                    Color::TRANSPARENT,
                    palette.label_primary,
                    if eff_theme.dark {
                        Color::WHITE.alpha(0.22)
                    } else {
                        Color::BLACK.alpha(0.20)
                    },
                ),
            }
        };

        let interactive = !self.acts.is_empty();
        let mut tag = row()
            .role(if interactive { "button" } else { "group" })
            .label(self.label.clone())
            .h(h)
            .px(px)
            .gap(5.0)
            .center_y()
            .radius(radius)
            .continuous_corners()
            .focusable(interactive && enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        if let Some(k) = self.key {
            tag = tag.key(k);
        }

        let vibrant_l2 = if use_over_glass_neutral {
            let (styled, l2) = apply_over_glass_pill_blend(tag, radius, eff_state, &eff_theme);
            tag = styled;
            l2
        } else {
            tag = tag.fill(fill).border(eff_theme.hairline_dip(), border);
            None
        };

        if interactive && enabled && eff_state == ControlState::Rest {
            tag = tag
                .hover(hover_overlay_color(&eff_theme))
                .press(press_overlay_color(&eff_theme));
        }
        tag = apply_focus_ring_state(
            tag,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        if let Some(l2) = vibrant_l2 {
            tag = tag.child(l2);
        }
        if let Some(dc) = self.dot_color {
            tag = tag.child(el().size(6.0, 6.0).radius(3.0).fill(dc).a11y_hidden());
        }
        if let Some(ic) = self.icon {
            tag = tag.child(icon(ic, 12.0).color(fg).a11y_hidden());
        }
        tag = tag.child(
            text(self.label)
                .font(MacTypography::control_label(sz, false))
                .color(if enabled { fg } else { palette.label_tertiary })
                .a11y_hidden(),
        );

        if self.removable {
            let mut rem = el()
                .key("tag-remove")
                .role("button")
                .label(eff_theme.tr("Remove", "移除"))
                .size(14.0, 14.0)
                .center()
                .radius(7.0)
                .hover(hover_overlay_color(&eff_theme))
                .focusable(false)
                .disabled(!enabled)
                .child(icon(&MacIcon::XMARK, 9.0).color(fg).a11y_hidden());
            if enabled {
                rem = self.remove_acts.apply(rem, true);
            }
            tag = tag.child(rem);
        }

        if !enabled {
            tag = tag.layer_opacity(0.50);
        }
        self.acts.apply(tag, enabled)
    }
}

/// Visual tone for [`MacKeycap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum KeycapStyle {
    #[default]
    Surface,
    Translucent,
    Ghost,
}

/// macOS 27 keyboard shortcut keycap row (`MacKeycap::new(&["⌘", "⇧", "K"])`).
pub struct MacKeycap {
    keys: Vec<String>,
    style: KeycapStyle,
    keep_case: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
}

impl MacKeycap {
    pub fn new<S: AsRef<str>>(keys: &[S]) -> Self {
        Self {
            keys: keys.iter().map(|s| s.as_ref().to_owned()).collect(),
            style: KeycapStyle::Surface,
            keep_case: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
        }
    }

    pub fn keycap_style(mut self, style: KeycapStyle) -> Self {
        self.style = style;
        self
    }

    pub fn keep_case(mut self, keep: bool) -> Self {
        self.keep_case = keep;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    fn format_cap(raw: &str, keep_case: bool) -> String {
        if keep_case {
            return raw.to_owned();
        }
        let upper = raw.to_uppercase();
        if raw.chars().count() == 1 && upper.to_lowercase() == raw {
            upper
        } else {
            raw.to_owned()
        }
    }

    #[inline]
    fn is_modifier_symbol(s: &str) -> bool {
        let mut chars = s.chars();
        matches!(
            (chars.next(), chars.next()),
            (
                Some('⌘' | '⌥' | '⇧' | '⌃' | '⏎' | '⌫' | '⌦' | '⎋' | '⇥' | '⇪'),
                None
            )
        )
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        // Converged Mini font size to `10.0 pt` (`Global/Font Size`, `T4-P2-06`).
        let (min_w, h, px, pt) = match sz {
            ControlSize::Mini => (16.0, 16.0, 4.0, 10.0),
            ControlSize::Small => (18.0, 18.0, 5.0, 11.0),
            ControlSize::Medium => (22.0, 21.0, 6.0, 12.0),
            ControlSize::Large => (25.0, 24.0, 7.0, 13.0),
            ControlSize::ExtraLarge => (28.0, 28.0, 8.0, 14.0),
        };
        let radius = (GLOBAL_RADIUS.for_size(sz) - 1.0).max(4.0);
        // Official SF Pro Medium (`510.0`), eliminating non-standard `560.0` weight (`T4-P2-06`).
        let style = rune::TextStyle::new(pt, FONT_WEIGHT_MEDIUM).tabular_nums();

        let use_vibrant_cap = self.style == KeycapStyle::Translucent
            || (eff_theme.context == SurfaceContext::OverGlass && self.style != KeycapStyle::Ghost);

        let (fill, fg, border) = match self.style {
            KeycapStyle::Surface => (
                if eff_theme.dark {
                    srgb_rgba(56, 58, 68, 0.94)
                } else {
                    srgb_rgba(255, 255, 255, 0.98)
                },
                palette.label_primary,
                if eff_theme.dark {
                    Color::WHITE.alpha(0.24)
                } else {
                    Color::BLACK.alpha(0.22)
                },
            ),
            KeycapStyle::Translucent => (
                Color::TRANSPARENT,
                palette.label_primary,
                if eff_theme.dark {
                    Color::WHITE.alpha(0.18)
                } else {
                    Color::BLACK.alpha(0.14)
                },
            ),
            KeycapStyle::Ghost => (Color::TRANSPARENT, palette.label_secondary, Color::TRANSPARENT),
        };

        let hl = eff_theme.hairline_dip();
        let mut root = row().role("group").label(self.keys.join(" ")).gap(3.0).center_y();
        if let Some(k) = self.key {
            root = root.key(k);
        }

        for (i, cap) in self.keys.into_iter().enumerate() {
            let label = Self::format_cap(&cap, self.keep_case);
            let mut key_box = row()
                .key(format!("keycap-{i}"))
                .min_w(min_w)
                .h(h)
                .px(px)
                .center()
                .radius(radius)
                .continuous_corners()
                .a11y_hidden();

            if use_vibrant_cap {
                let (styled, l2) =
                    apply_over_glass_pill_blend(key_box, radius, eff_state, &eff_theme);
                key_box = styled;
                if let Some(l2) = l2 {
                    key_box = key_box.child(l2);
                }
                if border.a > 0.0 && !eff_theme.reduce_transparency {
                    key_box = key_box.border(hl, border);
                }
            } else {
                key_box = key_box.fill(fill);
                if border.a > 0.0 {
                    // Clean uniform `1px` hairline border (no skeuomorphic `hl * 2.0` bottom lip).
                    key_box = key_box.border(hl, border);
                }
                if self.style == KeycapStyle::Surface {
                    key_box = key_box.box_shadow(Shadow::core_animation(
                        0.0,
                        0.5,
                        1.0,
                        Color::BLACK.alpha(if eff_theme.dark { 0.25 } else { 0.08 }),
                    ));
                }
            }

            let glyph_el = if Self::is_modifier_symbol(&label) {
                let sym_style = rune::TextStyle::new(pt + 1.0, FONT_WEIGHT_MEDIUM).tabular_nums();
                el().pt(0.5).child(text(label).font(sym_style).color(fg))
            } else {
                text(label).font(style).color(fg)
            };
            key_box = key_box.child(glyph_el);
            root = root.child(key_box);
        }

        if !enabled {
            root.layer_opacity(0.50)
        } else {
            root
        }
    }
}

/// Visual tone for [`MacDivider`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum DividerStyle {
    #[default]
    Hairline,
    Inset,
    Strong,
}

/// Official macOS 27 horizontal or vertical hairline separator (`MacDivider`).
pub struct MacDivider {
    vertical: bool,
    style: DividerStyle,
    inset: f32,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
}

impl MacDivider {
    pub fn horizontal() -> Self {
        Self {
            vertical: false,
            style: DividerStyle::Hairline,
            inset: 0.0,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
        }
    }

    pub fn vertical() -> Self {
        Self {
            vertical: true,
            ..Self::horizontal()
        }
    }

    pub fn divider_style(mut self, style: DividerStyle) -> Self {
        self.style = style;
        if style == DividerStyle::Inset && self.inset == 0.0 {
            self.inset = 12.0;
        }
        self
    }

    pub fn inset(mut self, inset: f32) -> Self {
        self.inset = if inset.is_finite() {
            inset.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let _ = effective_state(self.state, self.disabled);
        let alpha = match (self.style, eff_theme.high_contrast, eff_theme.context) {
            (DividerStyle::Strong, true, _) => 0.36,
            (DividerStyle::Strong, false, _) => 0.18,
            (_, true, _) => 0.28,
            (_, false, SurfaceContext::OverGlass) => 0.14,
            (_, false, SurfaceContext::ContentArea) => 0.09,
        };
        let color = if eff_theme.dark {
            Color::WHITE.alpha(alpha)
        } else {
            Color::BLACK.alpha(alpha)
        };

        let mut sep = if eff_theme.context == SurfaceContext::OverGlass {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            let base = if self.vertical {
                el().role("separator")
                    .w(eff_theme.hairline_dip())
                    .h_full()
                    .my(self.inset)
            } else if self.inset > 0.0 {
                el().role("separator")
                    .h(eff_theme.hairline_dip())
                    .w_full()
                    .mx(self.inset)
            } else {
                el().role("separator")
                    .h(eff_theme.hairline_dip())
                    .w_full()
            };
            apply_vibrant_blend(base, &eff_theme, color, blend)
        } else if self.vertical {
            el().role("separator")
                .w(eff_theme.hairline_dip())
                .h_full()
                .my(self.inset)
                .fill(color)
        } else if self.inset > 0.0 {
            el().role("separator")
                .h(eff_theme.hairline_dip())
                .w_full()
                .mx(self.inset)
                .fill(color)
        } else {
            hairline(color).role("separator").w_full()
        };

        if let Some(k) = self.key {
            sep = sep.key(k);
        }
        sep
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime, col};

    #[derive(Default)]
    struct App {
        removed: bool,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn badge_tag_keycap_and_divider_render_and_remove() {
        fn view(_: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            col()
                .padding(8.0)
                .gap(6.0)
                .child(
                    MacBadge::new("42")
                        .key("bdg")
                        .badge_style(BadgeStyle::Accent)
                        .build(&th),
                )
                .child(
                    MacBadge::new("Mini")
                        .key("bdg-mini")
                        .size(ControlSize::Mini)
                        .badge_style(BadgeStyle::OverGlass)
                        .build(&th),
                )
                .child(
                    MacTag::new("SwiftUI")
                        .key("tag")
                        .tag_style(TagStyle::Tinted(MacAccent::Blue))
                        .on_remove(|s: &mut App| s.removed = true)
                        .build(&th),
                )
                .child(
                    MacTag::new("Glass")
                        .key("tag-glass")
                        .context(SurfaceContext::OverGlass)
                        .build(&th),
                )
                .child(MacKeycap::new(&["⌘", "k"]).key("kc").build(&th))
                .child(
                    MacKeycap::new(&["Esc"])
                        .key("kc-mini")
                        .size(ControlSize::Mini)
                        .keycap_style(KeycapStyle::Translucent)
                        .build(&th),
                )
                .child(
                    MacDivider::horizontal()
                        .key("div")
                        .context(SurfaceContext::OverGlass)
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(App::default(), view, (260.0, 220.0), Env::new(true, 1.5));
        rt.frame(0.0);

        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("bdg")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("bdg-mini")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("tag-glass")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("kc")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("kc-mini")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("div")));

        let rr = rect_of(&rt, "tag-remove");
        rt.pointer_down(rr[0] + rr[2] * 0.5, rr[1] + rr[3] * 0.5);
        rt.pointer_up(rr[0] + rr[2] * 0.5, rr[1] + rr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.removed);
    }
}
