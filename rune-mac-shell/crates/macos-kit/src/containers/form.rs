//! macOS 27.0.2 Grouped Inset Forms (`MacGroupedForm`, `MacFormRow`, `MacFormBadge`,
//! `FormLeadingAccessory`, `FormTrailingAccessory`) and `MacGroupBox` containers.
//!
//! Aligned with Figma Track 5 `Forms` & `Group Boxes` (`4356:9283`, `4356:4829`, `4356:5272`,
//! `121:11265`, `121:12864`, `121:12827`, `121:12901`, `121:12986`, `T5-P1-07`, `T5-P1-08`,
//! `T5-P1-09`, `T5-P2-02`):
//! - `MacGroupedForm`: `r = 12.0pt` continuous squircle consuming `palette.fill_quaternary` with
//!   **zero border** in normal contrast (`high_contrast` adds hairline), unified `px = 10pt` row
//!   padding, `gap = 16pt`, `min_h = 42pt`, `13pt Medium (510)` row labels, and `10pt`-inset
//!   `palette.label_quinary` (`0.05` alpha) dividers on both sides.
//! - `MacGroupBox`: effective `0.015` subtle fill (`#000@0.015` Light / `#FFF@0.015` Dark) with
//!   zero border in normal contrast (`reduce_transparency` uses opaque `theme.surface_fill()`).
//! - `MacFormBadge`: exact `20×20` (`11pt` icon) / `26×26` (`14pt` icon) `r = 5.0pt` badges with
//!   official 5-layer optical bevel (`DROP_SHADOW` + 4 `INNER_SHADOW` rims + `0.20` gloss).
//! - Built-in leading & trailing accessory presets (`Disclosure`, `Disclosure + Icon`,
//!   `Checkbox + Icon`, `InfoButton`, `MoreMenuButton`, `DetailWithInfo`, `DetailWithMore`).

use std::f32::consts::FRAC_PI_2;

use rune::{Color, El, Icon, Shadow, Spring, TextStyle, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::apply_bento_card;
use crate::motion::{GLASS_PRESS_ROW_SCALE, MacMotion, SPRING_DISCLOSURE, apply_glass_press_energize};
use crate::theme::{MacTheme, SurfaceContext};
use crate::tokens::colors::srgb_rgba;
use crate::tokens::sizes::{
    FORM_BADGE_LG_DIP, FORM_BADGE_RADIUS_DIP, FORM_BADGE_SM_DIP, FORM_CORNER_RADIUS_DIP,
    GROUP_BOX_CORNER_RADIUS_DIP,
};
use crate::tokens::typography::{
    FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography, TextEmphasis,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Official macOS 27 `Form Group` horizontal padding & default divider inset (`10.0pt`, `4356:4829`).
pub const FORM_HORIZONTAL_INSET_DIP: f32 = 10.0;

/// Official macOS 27 `Form Row` internal column gap (`16.0pt`, `4356:5272`, `T5-P1-07`).
pub const FORM_ROW_GAP_DIP: f32 = 16.0;

/// Official macOS 27 `Form Row` minimum vertical rhythm (`42.0pt`, `4356:9291`).
pub const FORM_ROW_MIN_H_DIP: f32 = 42.0;

/// Official `Group Box` subtle fill opacity (`0.015`, `121:11265`, `T5-P1-08`).
pub const GROUP_BOX_FILL_ALPHA: f32 = 0.015;

/// Official macOS 27.0.2 form leading accessory icon badge size (`20×20` or `26×26`, `r = 5pt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacFormBadgeSize {
    Small,
    #[default]
    Large,
}

impl MacFormBadgeSize {
    /// Side length in DIPs (`20.0` or `26.0`).
    #[inline]
    pub const fn side_dip(self) -> f32 {
        match self {
            Self::Small => FORM_BADGE_SM_DIP,
            Self::Large => FORM_BADGE_LG_DIP,
        }
    }

    /// Official vector icon size inside the squircle badge (`11.0` Small / `14.0` Large, `T5-P1-09`).
    #[inline]
    pub const fn icon_dip(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Large => 14.0,
        }
    }
}

/// Colored rounded-square (`r = 5.0pt`) leading icon badge for [`MacFormRow`] featuring the
/// official 5-layer macOS 27 bevel (`121:12864` / `121:12827`, `T5-P1-09`).
#[derive(Clone, Copy, Debug)]
pub struct MacFormBadge {
    pub glyph: &'static Icon,
    pub color: Color,
    pub size: MacFormBadgeSize,
}

impl MacFormBadge {
    /// Creates a new leading form icon badge (`Large` `26×26` by default).
    pub const fn new(glyph: &'static Icon, color: Color) -> Self {
        Self {
            glyph,
            color,
            size: MacFormBadgeSize::Large,
        }
    }

    /// Selects `Small` (`20×20`, `11pt` glyph) or `Large` (`26×26`, `14pt` glyph) dimensions.
    pub const fn size(mut self, size: MacFormBadgeSize) -> Self {
        self.size = size;
        self
    }

    /// Builds the 5-layer optical-bevel continuous-squircle badge [`El`].
    ///
    /// Never attaches `.clip_rounded(...)` to the shadowed element (Shadow + Clip rule).
    pub fn build(self, theme: &MacTheme) -> El {
        let side = self.size.side_dip();
        // Official `0.20` white-to-transparent linear gloss over the vibrant badge color.
        let top = self.color.mix(Color::WHITE, 0.20);
        let bottom = if theme.dark {
            self.color.mix(Color::BLACK, 0.08)
        } else {
            self.color
        };

        let mut node = el()
            .size(side, side)
            .center()
            .radius(FORM_BADGE_RADIUS_DIP)
            .continuous_corners()
            .gradient(top, bottom)
            // Layer 1: subtle ambient drop shadow `(0, 0.5) r = 1.5 #000@0.20`.
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.5,
                blur: 1.5,
                spread: 0.0,
                color: Color::BLACK.alpha(0.20),
                inset: false,
            })
            // Layers 2–3: top/bottom dark inner contour bevels `(0, ±0.5) #1A1A1A`.
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.5,
                blur: 0.0,
                spread: 0.0,
                color: srgb_rgba(0x1A, 0x1A, 0x1A, 0.34),
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: -0.5,
                blur: 0.0,
                spread: 0.0,
                color: srgb_rgba(0x1A, 0x1A, 0x1A, 0.34),
                inset: true,
            })
            // Layers 4–5: opposing white clear-coat specular rims `(0, -1 / +1) r = 0.5 sp = -1`.
            .box_shadow(Shadow {
                x: 0.0,
                y: -1.0,
                blur: 0.5,
                spread: -1.0,
                color: Color::WHITE.alpha(0.95),
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 0.5,
                spread: -1.0,
                color: Color::WHITE.alpha(0.80),
                inset: true,
            })
            .a11y_hidden()
            .child(icon(self.glyph, self.size.icon_dip()).color(Color::WHITE));

        if theme.high_contrast {
            node = node.border(theme.hairline_dip(), Color::WHITE.alpha(0.50));
        }
        node
    }
}

/// Official macOS 27 Form Row leading accessory presets (`121:12901`, `T5-P2-02`).
#[derive(Clone, Copy, Debug)]
pub enum FormLeadingAccessory {
    None,
    SmallIcon(MacFormBadge),
    LargeIcon(MacFormBadge),
    Disclosure {
        expanded: bool,
    },
    DisclosureWithSmallIcon {
        expanded: bool,
        badge: MacFormBadge,
    },
    DisclosureWithLargeIcon {
        expanded: bool,
        badge: MacFormBadge,
    },
    CheckboxWithSmallIcon {
        checked: bool,
        badge: MacFormBadge,
    },
    CheckboxWithLargeIcon {
        checked: bool,
        badge: MacFormBadge,
    },
}

impl FormLeadingAccessory {
    fn build(self, theme: &MacTheme) -> Option<El> {
        let palette = theme.palette();
        let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);

        let build_disclosure = |expanded: bool| {
            let glyph = if theme.reduce_motion && expanded {
                &MacIcon::LIST_DISCLOSURE_DOWN
            } else {
                &MacIcon::LIST_DISCLOSURE_RIGHT
            };
            let rot = if !theme.reduce_motion && expanded {
                FRAC_PI_2
            } else {
                0.0
            };
            row()
                .size(8.0, 16.0)
                .center()
                .a11y_hidden()
                .child(
                    icon(glyph, 10.0)
                        .color(palette.label_secondary)
                        .icon_rotation(rot)
                        .motion(if theme.reduce_motion {
                            Spring::NONE
                        } else {
                            disc_spring
                        }),
                )
        };

        let build_checkbox = |checked: bool| {
            let fill = if checked {
                theme.accent_color()
            } else if theme.reduce_transparency {
                theme.surface_fill()
            } else {
                palette.fill_tertiary
            };
            let border = if checked {
                Color::TRANSPARENT
            } else {
                palette.label_quaternary
            };
            let mut box_el = el()
                .size(14.0, 14.0)
                .radius(4.0)
                .continuous_corners()
                .center()
                .fill(fill)
                .a11y_hidden();
            if border.a > 0.0 {
                box_el = box_el.border(theme.hairline_dip(), border);
            }
            if checked {
                box_el = box_el.child(icon(&MacIcon::CHECKMARK, 9.0).color(Color::WHITE));
            }
            box_el
        };

        match self {
            Self::None => None,
            Self::SmallIcon(b) => Some(b.size(MacFormBadgeSize::Small).build(theme)),
            Self::LargeIcon(b) => Some(b.size(MacFormBadgeSize::Large).build(theme)),
            Self::Disclosure { expanded } => Some(build_disclosure(expanded)),
            Self::DisclosureWithSmallIcon { expanded, badge } => Some(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(build_disclosure(expanded))
                    .child(badge.size(MacFormBadgeSize::Small).build(theme)),
            ),
            Self::DisclosureWithLargeIcon { expanded, badge } => Some(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(build_disclosure(expanded))
                    .child(badge.size(MacFormBadgeSize::Large).build(theme)),
            ),
            Self::CheckboxWithSmallIcon { checked, badge } => Some(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(build_checkbox(checked))
                    .child(badge.size(MacFormBadgeSize::Small).build(theme)),
            ),
            Self::CheckboxWithLargeIcon { checked, badge } => Some(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(build_checkbox(checked))
                    .child(badge.size(MacFormBadgeSize::Large).build(theme)),
            ),
        }
    }
}

/// Official macOS 27 Form Row trailing accessory presets (`121:12986`, `T5-P2-02`).
#[derive(Clone, Debug)]
pub enum FormTrailingAccessory {
    /// Circular info button (`i` icon `14pt`, `Labels/Secondary`).
    InfoButton,
    /// Circular ellipsis menu trigger (`•••`, `14pt`, `Labels/Secondary`).
    MoreMenuButton,
    /// Secondary detail value followed by an info button.
    DetailWithInfo(String),
    /// Secondary detail value followed by a `•••` menu trigger.
    DetailWithMore(String),
    /// Secondary detail value followed by a disclosure chevron (`>`).
    DetailWithChevron(String),
    /// Compact colored status pill badge.
    StatusBadge { label: String, tint: Color },
}

impl FormTrailingAccessory {
    fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let detail_style = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            ..MacTypography::style(MacTextRole::Body, false)
        };
        let info_glyph = || {
            row()
                .size(20.0, 20.0)
                .radius(10.0)
                .center()
                .hover(palette.fill_quaternary)
                .child(icon(&MacIcon::INFO_CIRCLE, 14.0).color(palette.label_secondary))
        };
        let more_glyph = || {
            let dot = || {
                el().size(2.5, 2.5)
                    .radius(1.25)
                    .fill(palette.label_secondary)
                    .a11y_hidden()
            };
            row()
                .size(20.0, 20.0)
                .radius(10.0)
                .gap(2.0)
                .center()
                .hover(palette.fill_quaternary)
                .child(dot())
                .child(dot())
                .child(dot())
        };

        match self {
            Self::InfoButton => info_glyph(),
            Self::MoreMenuButton => more_glyph(),
            Self::DetailWithInfo(detail) => row()
                .gap(6.0)
                .center_y()
                .child(text(detail).font(detail_style).color(palette.label_secondary))
                .child(info_glyph()),
            Self::DetailWithMore(detail) => row()
                .gap(6.0)
                .center_y()
                .child(text(detail).font(detail_style).color(palette.label_secondary))
                .child(more_glyph()),
            Self::DetailWithChevron(detail) => row()
                .gap(6.0)
                .center_y()
                .child(text(detail).font(detail_style).color(palette.label_secondary))
                .child(
                    icon(&MacIcon::CHEVRON_RIGHT, 11.0)
                        .color(palette.label_tertiary)
                        .a11y_hidden(),
                ),
            Self::StatusBadge { label, tint } => {
                let badge_bg = if theme.reduce_transparency {
                    tint.alpha(0.95)
                } else {
                    tint.alpha(if theme.dark { 0.24 } else { 0.14 })
                };
                let fg = if theme.reduce_transparency {
                    Color::WHITE
                } else {
                    tint
                };
                row()
                    .h(20.0)
                    .px(8.0)
                    .radius(10.0)
                    .continuous_corners()
                    .center()
                    .fill(badge_bg)
                    .child(
                        text(label)
                            .font(TextStyle {
                                weight: FONT_WEIGHT_MEDIUM,
                                ..MacTypography::style(MacTextRole::Subheadline, false)
                            })
                            .color(fg),
                    )
            }
        }
    }
}

/// Single row inside a [`MacGroupedForm`].
///
/// Accepts a leading badge/accessory/slot, title (`13pt Medium 510`), optional subtitle
/// (`11pt Medium 510`), optional trailing detail text, an arbitrary trailing `El` slot (or
/// [`FormTrailingAccessory`]), and an optional disclosure chevron.
pub struct MacFormRow {
    key: Option<String>,
    title: String,
    subtitle: Option<String>,
    detail: Option<String>,
    badge: Option<MacFormBadge>,
    leading_accessory: Option<FormLeadingAccessory>,
    leading: Option<El>,
    trailing_accessory: Option<FormTrailingAccessory>,
    trailing: Option<El>,
    chevron: bool,
    disabled: bool,
    min_height: Option<f32>,
    actions: Vec<Apply>,
}

impl MacFormRow {
    /// Creates a form row with a primary title.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: None,
            title: title.into(),
            subtitle: None,
            detail: None,
            badge: None,
            leading_accessory: None,
            leading: None,
            trailing_accessory: None,
            trailing: None,
            chevron: false,
            disabled: false,
            min_height: None,
            actions: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Sets a colored `20×20` / `26×26` (`r = 5.0`) rounded leading icon badge.
    pub fn icon_badge(mut self, glyph: &'static Icon, color: Color) -> Self {
        self.badge = Some(MacFormBadge::new(glyph, color));
        self
    }

    /// Sets a custom [`MacFormBadge`] configuration.
    pub fn badge(mut self, badge: MacFormBadge) -> Self {
        self.badge = Some(badge);
        self
    }

    /// Applies one of the official macOS 27 leading accessory presets (`121:12901`).
    pub fn leading_accessory(mut self, accessory: FormLeadingAccessory) -> Self {
        self.leading_accessory = Some(accessory);
        self
    }

    /// Sets a custom leading accessory element (overrides `badge` and `leading_accessory`).
    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    /// Applies one of the official macOS 27 trailing accessory presets (`121:12986`).
    pub fn trailing_accessory(mut self, accessory: FormTrailingAccessory) -> Self {
        self.trailing_accessory = Some(accessory);
        self
    }

    /// Sets the trailing accessory [`El`] slot (control, status pill, input, etc.).
    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    /// Appends a trailing disclosure chevron (`>`).
    pub fn chevron(mut self, show: bool) -> Self {
        self.chevron = show;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn min_height(mut self, min_height: f32) -> Self {
        self.min_height = Some(min_height.max(16.0));
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    /// Builds the form row element (`px = 10pt`, `py = 2pt`, `gap = 16pt`, `min_h = 42pt`,
    /// `13pt Medium 510` label weight per `4356:5272` & `T5-P1-07`).
    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let interactive = !self.actions.is_empty() && !self.disabled;
        let min_h = self.min_height.unwrap_or(FORM_ROW_MIN_H_DIP);

        let title_color = if self.disabled {
            palette.label_tertiary
        } else {
            palette.label_primary
        };
        let sub_color = if self.disabled {
            palette.label_quaternary
        } else {
            palette.label_secondary
        };

        let title_style = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            ..MacTypography::style(MacTextRole::Body, false)
        };
        let sub_style = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            ..MacTypography::style(MacTextRole::Subheadline, false)
        };

        let mut text_col = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
            text(self.title.clone())
                .font(title_style)
                .color(title_color)
                .truncate(),
        );
        if let Some(sub) = &self.subtitle {
            text_col = text_col.child(
                text(sub.clone())
                    .font(sub_style)
                    .color(sub_color)
                    .truncate(),
            );
        }

        let mut r = row()
            .w_full()
            .min_h(min_h)
            .px(FORM_HORIZONTAL_INSET_DIP)
            .py(2.0)
            .gap(FORM_ROW_GAP_DIP)
            .center_y()
            .label(self.title);
        if let Some(k) = self.key {
            r = r.key(k);
        }

        if let Some(lead) = self.leading {
            r = r.child(lead);
        } else if let Some(acc) = self.leading_accessory {
            if let Some(acc_el) = acc.build(theme) {
                r = r.child(acc_el);
            }
        } else if let Some(badge) = self.badge {
            r = r.child(badge.build(theme));
        }

        r = r.child(text_col);

        if let Some(detail) = self.detail {
            r = r.child(
                text(detail)
                    .font(title_style)
                    .color(palette.label_secondary)
                    .truncate(),
            );
        }
        if let Some(acc) = self.trailing_accessory {
            r = r.child(acc.build(theme));
        }
        if let Some(trailing) = self.trailing {
            r = r.child(trailing);
        }
        if self.chevron {
            r = r.child(
                icon(&MacIcon::CHEVRON_RIGHT, 11.0)
                    .color(if self.disabled {
                        palette.label_quaternary
                    } else {
                        palette.label_tertiary
                    })
                    .a11y_hidden(),
            );
        }

        if interactive {
            let hover_tint = if theme.dark {
                Color::WHITE.alpha(0.06)
            } else {
                Color::BLACK.alpha(0.04)
            };
            r = apply_glass_press_energize(r.hover(hover_tint).hit(), GLASS_PRESS_ROW_SCALE, theme);
            for act in self.actions {
                r = act(r);
            }
        } else if self.disabled {
            r = r.dim(0.75);
        }

        r
    }
}

enum FormEntry {
    Row(Box<MacFormRow>),
    Custom(El),
}

/// macOS 27.0.2 Grouped Inset Form container (`r = 12.0pt`, `palette.fill_quaternary` zero-border
/// card in normal contrast, uniform `10pt`-inset `palette.label_quinary` row dividers).
pub struct MacGroupedForm {
    key: Option<String>,
    header: Option<String>,
    footer: Option<String>,
    entries: Vec<FormEntry>,
    divider_inset: Option<f32>,
}

impl Default for MacGroupedForm {
    fn default() -> Self {
        Self::new()
    }
}

impl MacGroupedForm {
    pub fn new() -> Self {
        Self {
            key: None,
            header: None,
            footer: None,
            entries: Vec::new(),
            divider_inset: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Optional section header caption displayed above the grouped card.
    pub fn header(mut self, header: impl Into<String>) -> Self {
        self.header = Some(header.into());
        self
    }

    /// Optional explanatory footer caption displayed below the grouped card.
    pub fn footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    pub fn row(mut self, row: MacFormRow) -> Self {
        self.entries.push(FormEntry::Row(Box::new(row)));
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = MacFormRow>) -> Self {
        for r in rows {
            self.entries.push(FormEntry::Row(Box::new(r)));
        }
        self
    }

    pub fn custom_row(mut self, el: El) -> Self {
        self.entries.push(FormEntry::Custom(el));
        self
    }

    /// Overrides the horizontal divider left inset in DIPs (defaults to uniform `10.0pt` on both
    /// sides matching Figma `Form Group 4356:4829`).
    pub fn divider_inset(mut self, inset: f32) -> Self {
        self.divider_inset = Some(inset.max(0.0));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let hairline = theme.hairline_dip();
        // Official `Form Group` (`4356:4829`, `T5-P1-07`): inset divider bound to
        // `palette.label_quinary` (`0.05` alpha) with uniform `10pt` left & right inset.
        let divider_color = if theme.high_contrast {
            palette.label_tertiary
        } else {
            palette.label_quinary
        };
        let left_inset = self.divider_inset.unwrap_or(FORM_HORIZONTAL_INSET_DIP);

        let mut card_col = col().w_full().clip_rounded(FORM_CORNER_RADIUS_DIP);
        let total = self.entries.len();
        for (idx, entry) in self.entries.into_iter().enumerate() {
            let built = match entry {
                FormEntry::Row(r) => r.build(theme),
                FormEntry::Custom(e) => e,
            };
            card_col = card_col.child(built);
            if idx + 1 < total {
                card_col = card_col.child(
                    row()
                        .w_full()
                        .pl(left_inset)
                        .pr(FORM_HORIZONTAL_INSET_DIP)
                        .child(el().w_full().h(hairline).fill(divider_color))
                        .a11y_hidden(),
                );
            }
        }

        let card_base = card_col.radius(FORM_CORNER_RADIUS_DIP).continuous_corners();
        let card = if theme.context == SurfaceContext::OverGlass {
            apply_bento_card(card_base, false, theme)
        } else {
            // Official `Form Group` (`4356:4829`): `palette.fill_quaternary` with ZERO border in
            // normal contrast (`high_contrast` adds a hairline outline).
            let fill = if theme.reduce_transparency {
                theme.surface_fill()
            } else {
                palette.fill_quaternary
            };
            if theme.high_contrast {
                card_base.fill(fill).border(hairline, palette.label_tertiary)
            } else {
                card_base.fill(fill)
            }
        };

        let mut root = col().w_full().gap(6.0).role("group");
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(ref h) = self.header {
            root = root.label(h.clone()).child(
                row().w_full().px(FORM_HORIZONTAL_INSET_DIP).child(
                    text(h.clone())
                        .font(MacTypography::style_for(
                            MacTextRole::Subheadline,
                            TextEmphasis::Emphasized,
                        ))
                        .color(palette.label_secondary),
                ),
            );
        }
        root = root.child(card);
        if let Some(f) = self.footer {
            root = root.child(
                row().w_full().px(FORM_HORIZONTAL_INSET_DIP).child(
                    text(f)
                        .font(MacTypography::style(MacTextRole::Footnote, false))
                        .color(palette.label_secondary),
                ),
            );
        }
        root
    }
}

/// macOS 27.0.2 `Group Box` (`121:11265`: `r = 12.0pt`, effective `0.015` ultra-subtle fill with
/// zero harsh border in normal contrast, external header label above container).
pub struct MacGroupBox {
    key: Option<String>,
    title: Option<String>,
    header_accessory: Option<El>,
    padding: f32,
    gap: f32,
    children: Vec<El>,
}

impl Default for MacGroupBox {
    fn default() -> Self {
        Self::new()
    }
}

impl MacGroupBox {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            header_accessory: None,
            padding: 12.0,
            gap: 8.0,
            children: Vec::new(),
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

    pub fn header_accessory(mut self, el: El) -> Self {
        self.header_accessory = Some(el);
        self
    }

    pub fn padding(mut self, padding: f32) -> Self {
        self.padding = padding.max(0.0);
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap.max(0.0);
        self
    }

    pub fn child(mut self, el: El) -> Self {
        self.children.push(el);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let hairline = theme.hairline_dip();

        let box_base = col()
            .w_full()
            .padding(self.padding)
            .gap(self.gap)
            .radius(GROUP_BOX_CORNER_RADIUS_DIP)
            .continuous_corners()
            .children(self.children);

        let box_el = if theme.context == SurfaceContext::OverGlass {
            apply_bento_card(box_base, false, theme)
        } else {
            // Official `Group Box` (`121:11265`, `T5-P1-08`): ultra-subtle `0.015` effective fill
            // with ZERO harsh border in normal contrast (`high_contrast` adds hairline border).
            let fill = if theme.reduce_transparency {
                theme.surface_fill()
            } else if theme.dark {
                Color::WHITE.alpha(GROUP_BOX_FILL_ALPHA)
            } else {
                Color::BLACK.alpha(GROUP_BOX_FILL_ALPHA)
            };
            if theme.high_contrast {
                box_base.fill(fill).border(hairline, palette.label_tertiary)
            } else {
                box_base.fill(fill)
            }
        };

        let mut root = col().w_full().gap(6.0).role("group");
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if self.title.is_some() || self.header_accessory.is_some() {
            let mut hdr = row().w_full().px(4.0).center_y().justify_between();
            if let Some(ref title) = self.title {
                root = root.label(title.clone());
                hdr = hdr.child(
                    text(title.clone())
                        .font(MacTypography::style_for(
                            MacTextRole::Headline,
                            TextEmphasis::Regular,
                        ))
                        .color(palette.label_primary),
                );
            }
            if let Some(acc) = self.header_accessory {
                hdr = hdr.child(acc);
            }
            root = root.child(hdr);
        }
        root.child(box_el)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::colors::MacAccent;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn grouped_form_and_group_box_build_and_trigger_row_press() {
        struct State {
            tapped: usize,
        }

        fn view(_: &State, _: &mut Cx<State>) -> El {
            let theme = MacTheme::dark().with_accent(MacAccent::Blue);
            let form = MacGroupedForm::new()
                .key("settings-form")
                .header("General")
                .footer("Configure workspace appearance.")
                .row(
                    MacFormRow::new("Appearance")
                        .key("appearance-row")
                        .subtitle("Dark Mode & Liquid Glass")
                        .icon_badge(&MacIcon::SUN, MacAccent::Orange.color(true, false))
                        .detail("Auto")
                        .chevron(true)
                        .on_press(|s: &mut State| s.tapped += 1),
                )
                .row(
                    MacFormRow::new("Notifications")
                        .leading_accessory(FormLeadingAccessory::DisclosureWithSmallIcon {
                            expanded: true,
                            badge: MacFormBadge::new(
                                &MacIcon::BELL,
                                MacAccent::Red.color(true, false),
                            ),
                        })
                        .trailing_accessory(FormTrailingAccessory::DetailWithInfo("On".into())),
                )
                .row(
                    MacFormRow::new("Sync")
                        .leading_accessory(FormLeadingAccessory::CheckboxWithSmallIcon {
                            checked: true,
                            badge: MacFormBadge::new(
                                &MacIcon::STAR,
                                MacAccent::Blue.color(true, false),
                            ),
                        })
                        .trailing_accessory(FormTrailingAccessory::MoreMenuButton),
                )
                .build(&theme);

            let group_box = MacGroupBox::new()
                .key("advanced-box")
                .title("Storage")
                .child(text("128 GB available"))
                .build(&theme);

            col().w(360.0).gap(12.0).child(form).child(group_box)
        }

        assert_eq!(MacFormBadgeSize::Small.side_dip(), 20.0);
        assert_eq!(MacFormBadgeSize::Large.side_dip(), 26.0);
        assert_eq!(MacFormBadgeSize::Small.icon_dip(), 11.0);
        assert_eq!(MacFormBadgeSize::Large.icon_dip(), 14.0);
        assert!((GROUP_BOX_FILL_ALPHA - 0.015).abs() < 1e-6);

        let mut rt = Runtime::new(State { tapped: 0 }, view, (380.0, 360.0), Env::new(true, 1.5));
        rt.frame(0.0);
        let (rx, ry) = rt.find("appearance-row").expect("appearance-row");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.tapped, 1);
    }
}
