use rune::{Color, El, Icon, Shadow, Spring, TextStyle, Tx, el, icon, row, text};

use crate::controls::button::BUTTON_ARMED_PRESS_SCALE;
use crate::icons::MacIcon;
use crate::materials::{apply_liquid_glass_with_spec, apply_toolbar_focus_ring};
use crate::motion::{GLASS_PRESS_BUTTON_SCALE, apply_glass_press_energize};
use crate::theme::MacTheme;
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_XL_DIP, TOOLBAR_POPUP_W_DIP,
    TOOLBAR_POPUP_W_XL_DIP, TOOLBAR_PULLDOWN_W_DIP, TOOLBAR_PULLDOWN_W_XL_DIP,
    TOOLBAR_SEARCH_W_DIP, TOOLBAR_SEARCH_W_XL_DIP,
};
use crate::tokens::typography::FONT_WEIGHT_MEDIUM;

type Apply = Box<dyn FnOnce(El) -> El>;

/// Independent WWDC25 toolbar circular glass island button diameter (`28.0 DIP`).
pub const TOOLBAR_ISLAND_SIZE_DIP: f32 = 28.0;

/// Pixel-grid-aligned fixed vector icon size (`16.0 DIP`) centered inside `28×28 DIP` toolbar
/// islands: yields exact integer physical dimensions & top-left origin at `1.0x` (`16px @ 6px`),
/// `1.5x` (`24px @ 9px`), and `2.0x` (`32px @ 12px`) DPI.
pub const TOOLBAR_ISLAND_ICON_SIZE_DIP: f32 = 16.0;

/// Transparent inter-island spacing between independent toolbar glass controls (`8.0 DIP`).
pub const TOOLBAR_ISLAND_GAP_DIP: f32 = 8.0;


/// Borderless inner toolbar icon button designed to live INSIDE a coupled [`MacToolbarGroup`]
/// capsule (e.g. `< | >` Back/Forward or compact View Mode switcher) without creating glass-in-glass
/// Matryoshka pills: transparent at rest with subtle hover highlight and crisp active tint.
///
/// Uses a locked `24×24 DIP` outer container isolating the scaled interactive surface (Sibling 0)
/// from the topmost crisp vector icon overlay (Sibling 1, zero `.hit()`, zero `.press_scale()`).
pub fn mac_toolbar_group_button<S: 'static>(
    key: impl Into<String>,
    glyph: &'static Icon,
    label: impl Into<String>,
    active: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    theme: &MacTheme,
) -> El {
    let key_str: String = key.into();
    let palette = theme.palette();
    let accent = theme.accent_color();
    let fg = if active {
        accent
    } else {
        palette.label_primary
    };
    let hover_bg = if theme.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::BLACK.alpha(0.06)
    };
    let rest_bg = if active {
        if theme.dark {
            Color::WHITE.alpha(0.13)
        } else {
            Color::BLACK.alpha(0.07)
        }
    } else {
        Color::TRANSPARENT
    };
    let btn = el()
        .key(key_str.clone())
        .role("button")
        .label(label)
        .absolute(0.0, 0.0)
        .size(TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_DIP)
        .radius(CAPSULE_RADIUS_DIP)
        .fill(rest_bg)
        .hover(hover_bg)
        .no_window_drag()
        .token_motion(Spring::NONE);
    let surface =
        apply_glass_press_energize(btn.hit(), BUTTON_ARMED_PRESS_SCALE, theme).on_press_tx(on_press);
    let glyph_dip = if glyph.view >= 24.0 { 16.0 } else { 12.0 };
    let icon_overlay = el()
        .key(format!("{key_str}-icon-layer"))
        .absolute(0.0, 0.0)
        .size(TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_DIP)
        .center()
        .token_motion(Spring::NONE)
        .a11y_hidden()
        .child(
            icon(glyph, glyph_dip)
                .key(format!("{key_str}-icon"))
                .color(fg)
                .token_motion(Spring::NONE)
                .a11y_hidden(),
        );
    el().key(format!("{key_str}-frame"))
        .size(TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_DIP)
        .no_window_drag()
        .child(surface)
        .child(icon_overlay)
}

/// Inner toolbar icon button helper for coupled [`MacToolbarGroup`] capsules.
///
/// Renders cleanly borderless inside the parent glass capsule (zero glass-in-glass Matryoshka).
/// For standalone independent toolbar actions (Sidebar toggle, Search, Share, `+` New, `•••` More),
/// prefer [`mac_toolbar_island_button`].
pub fn mac_toolbar_glass_button<S: 'static>(
    key: impl Into<String>,
    glyph: &'static Icon,
    label: impl Into<String>,
    active: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    theme: &MacTheme,
) -> El {
    mac_toolbar_group_button(key, glyph, label, active, on_press, theme)
}

/// Topmost isolated vector icon overlay parameters for [`mac_toolbar_island_button_overlay`].
#[derive(Clone, Copy, Debug)]
pub struct ToolbarIslandIconOverlay {
    pub glyph: &'static Icon,
    pub color: Color,
    pub opacity: f32,
    pub scale: f32,
}

/// Standalone WWDC25 (Session 219/310) circular Liquid Glass toolbar island button
/// (`28×28 DIP` circular capsule, `GlassTier::Small` / `SmallInactive` when `!window_active`)
/// with an explicitly controlled topmost icon overlay (e.g. two-phase `80ms + 80ms` Sun/Moon
/// polarity swap without cross-fading color through grey).
///
/// Physically isolates two siblings inside a locked `28×28 DIP` box:
/// - **Sibling 0 (Glass disc)**: holds `.key(key)`, `.role("button")`, `El::liquid_glass`
///   (`presence = 1.0`), `.hover`, critically damped `.press_scale(0.97)` + `.press_motion`, `.hit()`.
/// - **Sibling 1 (Topmost crisp icon overlay)**: painted strictly AFTER Sibling 0 (never in Pass 1
///   backdrop/refraction), with zero `.hit()` and zero `.press_scale()`, keeping `resting == true`
///   (`1:1 textureLoad` at exact integer physical coordinates `16px@6px` / `24px@9px` / `32px@12px`).
pub fn mac_toolbar_island_button_overlay<S: 'static>(
    key: impl Into<String>,
    icon_overlay: ToolbarIslandIconOverlay,
    label: impl Into<String>,
    active: bool,
    window_active: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    theme: &MacTheme,
) -> El {
    let key_str: String = key.into();
    let accent = theme.accent_color();
    let tier = if window_active {
        GlassTier::Small
    } else {
        GlassTier::SmallInactive
    };
    let hover_bg = if theme.dark {
        Color::WHITE.alpha(0.08)
    } else {
        Color::BLACK.alpha(0.05)
    };
    let mut btn = el()
        .key(key_str.clone())
        .role("button")
        .label(label)
        .absolute(0.0, 0.0)
        .size(TOOLBAR_ISLAND_SIZE_DIP, TOOLBAR_ISLAND_SIZE_DIP)
        .radius(CAPSULE_RADIUS_DIP)
        .no_window_drag()
        .token_motion(Spring::NONE);
    if active && window_active {
        btn = btn.fill(accent.alpha(if theme.dark { 0.18 } else { 0.12 }));
    }
    let mut glass = apply_liquid_glass_with_spec(btn, theme, tier, CAPSULE_RADIUS_DIP, None, 1.0);
    if window_active && !theme.reduce_transparency {
        glass = glass.box_shadow(Shadow::core_animation(
            0.0,
            4.0,
            6.0,
            Color::BLACK.alpha(if theme.dark { 0.12 } else { 0.05 }),
        ));
    }
    let disc = apply_glass_press_energize(
        glass.hover(hover_bg).hit(),
        BUTTON_ARMED_PRESS_SCALE,
        theme,
    )
    .on_press_tx(on_press);

    let op = if icon_overlay.opacity.is_finite() {
        icon_overlay.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let sc = if theme.reduce_motion || !icon_overlay.scale.is_finite() {
        1.0
    } else {
        icon_overlay.scale.clamp(0.5, 1.25)
    };
    let mut glyph_layer = el()
        .key(format!("{key_str}-icon-layer"))
        .absolute(0.0, 0.0)
        .size(TOOLBAR_ISLAND_SIZE_DIP, TOOLBAR_ISLAND_SIZE_DIP)
        .center()
        .token_motion(Spring::NONE)
        .a11y_hidden()
        .child(
            icon(icon_overlay.glyph, TOOLBAR_ISLAND_ICON_SIZE_DIP)
                .key(format!("{key_str}-icon"))
                .color(icon_overlay.color)
                .token_motion(Spring::NONE)
                .a11y_hidden(),
        );
    if op < 0.9999 {
        glyph_layer = glyph_layer.opacity(op);
    }
    if (sc - 1.0).abs() > 1e-4 {
        glyph_layer = glyph_layer.scale(sc);
    }

    el().key(format!("{key_str}-frame"))
        .size(TOOLBAR_ISLAND_SIZE_DIP, TOOLBAR_ISLAND_SIZE_DIP)
        .no_window_drag()
        .child(disc)
        .child(glyph_layer)
}

/// Standalone WWDC25 (Session 219/310) circular Liquid Glass toolbar island button
/// (`28×28 DIP` circular capsule, `GlassTier::Small` / `SmallInactive` when `!window_active`).
///
/// Use for independent toolbar actions (Sidebar toggle, Search, Share, `+` New, `•••` More),
/// separated by [`TOOLBAR_ISLAND_GAP_DIP`] (`8.0 DIP`) transparent gaps rather than wrapping
/// unrelated actions into one elongated glass capsule.
pub fn mac_toolbar_island_button<S: 'static>(
    key: impl Into<String>,
    glyph: &'static Icon,
    label: impl Into<String>,
    active: bool,
    window_active: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let fg = if !window_active {
        palette.label_tertiary
    } else if active {
        theme.accent_color()
    } else {
        palette.label_primary
    };
    mac_toolbar_island_button_overlay(
        key,
        ToolbarIslandIconOverlay {
            glyph,
            color: fg,
            opacity: 1.0,
            scale: 1.0,
        },
        label,
        active,
        window_active,
        on_press,
        theme,
    )
}

/// Official macOS 27 `Toolbars/_Separator` (`4358:14691`, `T1-P1-05`):
/// `3×16` (`1×16` centered) for Compact/Medium, `3×20` (`1×20` centered) for XL, hiding smoothly
/// whenever `next_to_selected == true`.
pub fn mac_toolbar_separator(compact: bool, next_to_selected: bool, theme: &MacTheme) -> El {
    let h = if compact { 16.0 } else { 20.0 };
    let color = if theme.high_contrast {
        theme.palette().label_tertiary
    } else if theme.dark {
        Color::WHITE.alpha(0.18)
    } else {
        Color::BLACK.alpha(0.16)
    };
    row()
        .size(3.0, h)
        .px(1.0)
        .center()
        .opacity(if next_to_selected { 0.0 } else { 1.0 })
        .a11y_hidden()
        .child(el().size(1.0, h).fill(color))
}

/// Official macOS 27 Toolbar-native Search capsule (`Toolbars/Search 177:10807`, `T1-P1-05`):
/// `130×24` (Compact `px=6, gap=4`) / `130×36` (XL `px=10, gap=6`), `r=100`, `Liquid Glass - Small`
/// (or `SmallInactive`), dual stepped focus ring (`sp=3.5@0.25 + sp=1.0@0.15`), and `2×18`
/// `Accents/Blue` caret when focused.
pub struct MacToolbarSearch {
    key: String,
    value: String,
    placeholder: String,
    compact: bool,
    focused: bool,
    window_active: bool,
    width: Option<f32>,
}

impl MacToolbarSearch {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            placeholder: "Search".into(),
            compact: false,
            focused: false,
            window_active: true,
            width: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 40.0 {
            self.width = Some(width);
        }
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = if self.compact {
            TOOLBAR_BUTTON_SIZE_DIP
        } else {
            TOOLBAR_BUTTON_SIZE_XL_DIP
        };
        let w = self.width.unwrap_or(if self.compact {
            TOOLBAR_SEARCH_W_DIP
        } else {
            TOOLBAR_SEARCH_W_XL_DIP
        });
        let px = if self.compact { 6.0 } else { 10.0 };
        let gap = if self.compact { 4.0 } else { 6.0 };
        let tier = if self.window_active {
            GlassTier::Small
        } else {
            GlassTier::SmallInactive
        };
        let is_empty = self.value.is_empty();
        let label_txt = if is_empty {
            self.placeholder.clone()
        } else {
            self.value.clone()
        };
        let fg = if !self.window_active {
            palette.label_tertiary
        } else if is_empty {
            palette.label_secondary
        } else {
            palette.label_primary
        };

        let mut capsule = row()
            .key(self.key)
            .role("searchbox")
            .label(label_txt.clone())
            .size(w, h)
            .px(px)
            .gap(gap)
            .center_y()
            .no_window_drag()
            .child(icon(&MacIcon::SEARCH, 13.0).color(palette.label_secondary).a11y_hidden())
            .child(
                text(label_txt)
                    .font(TextStyle::new(13.0, FONT_WEIGHT_MEDIUM))
                    .color(fg)
                    .truncate()
                    .shrink(),
            );

        if self.focused && self.window_active {
            capsule = capsule.child(
                el().size(2.0, 18.0)
                    .radius(100.0)
                    .fill(theme.accent_color())
                    .a11y_hidden(),
            );
        }

        let glass = apply_liquid_glass_with_spec(capsule, theme, tier, 100.0, None, 1.0);
        apply_toolbar_focus_ring(glass, self.focused && self.window_active, Some(100.0), theme)
    }
}

/// Official macOS 27 Toolbar-native Pop-Up button (`Toolbars/Pop-Up Button 641:1685`, `T1-P1-05`):
/// `57×24` (Compact `px=6, gap=2`) / `63×36` (XL `px=8, gap=2`) on `Liquid Glass - Small`.
pub struct MacToolbarPopUp {
    key: String,
    label: String,
    compact: bool,
    window_active: bool,
    width: Option<f32>,
    action: Option<Apply>,
}

impl MacToolbarPopUp {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            compact: false,
            window_active: true,
            width: None,
            action: None,
        }
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 24.0 {
            self.width = Some(width);
        }
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.action = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = if self.compact {
            TOOLBAR_BUTTON_SIZE_DIP
        } else {
            TOOLBAR_BUTTON_SIZE_XL_DIP
        };
        let min_w = self.width.unwrap_or(if self.compact {
            TOOLBAR_POPUP_W_DIP
        } else {
            TOOLBAR_POPUP_W_XL_DIP
        });
        let px = if self.compact { 6.0 } else { 8.0 };
        let chev_sz = if self.compact { 10.0 } else { 13.0 };
        let fg = if self.window_active {
            palette.label_primary
        } else {
            palette.label_tertiary
        };
        let tier = if self.window_active {
            GlassTier::Small
        } else {
            GlassTier::SmallInactive
        };

        let mut btn = row()
            .key(self.key)
            .role("combobox")
            .label(self.label.clone())
            .min_w(min_w)
            .h(h)
            .px(px)
            .gap(2.0)
            .center()
            .no_window_drag()
            .child(
                text(self.label)
                    .font(TextStyle::new(13.0, FONT_WEIGHT_MEDIUM))
                    .color(fg)
                    .truncate(),
            )
            .child(icon(&MacIcon::CHEVRON_UP_DOWN, chev_sz).color(fg).a11y_hidden());
        btn = apply_liquid_glass_with_spec(btn, theme, tier, CAPSULE_RADIUS_DIP, None, 1.0);
        if let Some(act) = self.action {
            btn = act(apply_glass_press_energize(btn.hit(), GLASS_PRESS_BUTTON_SCALE, theme));
        }
        btn
    }
}

/// Official macOS 27 Toolbar-native Pull-Down button (`Toolbars/Pull Down Button 641:1584`, `T1-P1-05`):
/// `39×24` (Compact `px=6, gap=2`) / `50×36` (XL `px=8, gap=2`) on `Liquid Glass - Small`.
pub struct MacToolbarPullDown {
    key: String,
    glyph: &'static Icon,
    label: String,
    compact: bool,
    window_active: bool,
    width: Option<f32>,
    action: Option<Apply>,
}

impl MacToolbarPullDown {
    pub fn new(
        key: impl Into<String>,
        glyph: &'static Icon,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            glyph,
            label: label.into(),
            compact: false,
            window_active: true,
            width: None,
            action: None,
        }
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 24.0 {
            self.width = Some(width);
        }
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.action = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = if self.compact {
            TOOLBAR_BUTTON_SIZE_DIP
        } else {
            TOOLBAR_BUTTON_SIZE_XL_DIP
        };
        let w = self.width.unwrap_or(if self.compact {
            TOOLBAR_PULLDOWN_W_DIP
        } else {
            TOOLBAR_PULLDOWN_W_XL_DIP
        });
        let px = if self.compact { 6.0 } else { 8.0 };
        let sym_sz = if self.compact { 10.0 } else { 13.0 };
        let fg = if self.window_active {
            palette.label_primary
        } else {
            palette.label_tertiary
        };
        let tier = if self.window_active {
            GlassTier::Small
        } else {
            GlassTier::SmallInactive
        };

        let mut btn = row()
            .key(self.key)
            .role("button")
            .label(self.label)
            .size(w, h)
            .px(px)
            .gap(2.0)
            .center()
            .no_window_drag()
            .child(icon(self.glyph, sym_sz).color(fg).a11y_hidden())
            .child(icon(&MacIcon::CHEVRON_DOWN, sym_sz).color(fg).a11y_hidden());
        btn = apply_liquid_glass_with_spec(btn, theme, tier, CAPSULE_RADIUS_DIP, None, 1.0);
        if let Some(act) = self.action {
            btn = act(apply_glass_press_energize(btn.hit(), GLASS_PRESS_BUTTON_SCALE, theme));
        }
        btn
    }
}
