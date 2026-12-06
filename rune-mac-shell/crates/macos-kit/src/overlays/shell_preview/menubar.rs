//! Pure-Rune `MacMenuBarPreview` (`Notch45` / `Desktop28`) and wallpaper polarity hysteresis.

use rune::{Color, El, TextStyle, el, icon, row, spacer, text};

use crate::icons::MacIcon;
use crate::materials::apply_liquid_glass;
use crate::motion::{
    AnalyticSpring1D, GLASS_PRESS_PILL_SCALE, SPRING_MENUBAR_POLARITY, apply_glass_press_energize,
};
use crate::theme::MacTheme;
use crate::tokens::typography::{FONT_WEIGHT_HEAVY, FONT_WEIGHT_SEMIBOLD};
use crate::tokens::{
    GlassTier, MENUBAR_ITEM_H_DIP, MENUBAR_REF_HEIGHT_DIP, MENUBAR_SELECTION_CAPSULE_H_DIP,
    MENUBAR_SELECTION_CAPSULE_RADIUS_DIP, MENUBAR_SHELL_HEIGHT_DIP, MacTextStyleExt, srgb_rgba,
};

/// Official macOS 27 PROLED XDR floating camera pill dimensions inside the `45pt` Menu Bar
/// (`T1-P0-05`: `59.0 × 32.0pt`, `y = 8.0pt`, `r = 16.0pt`).
pub const MENUBAR_PROLED_PILL_W_DIP: f32 = 59.0;
pub const MENUBAR_PROLED_PILL_H_DIP: f32 = 32.0;
pub const MENUBAR_PROLED_PILL_Y_DIP: f32 = 8.0;
pub const MENUBAR_PROLED_PILL_RADIUS_DIP: f32 = 16.0;

/// Official macOS 27.0.2 MenuBar height presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MenuBarHeightMode {
    /// **External-Display Extension** (`28.0 DIP` compact non-notch bar for secondary displays &
    /// Windows desktop shells; outside the official `45pt` Figma MacBook Pro UI Kit template).
    #[default]
    Desktop28,
    /// Official macOS 27.0.2 Figma `1512×993` reference template `45.0 DIP` Menu Bar with
    /// centered floating PROLED XDR camera pill (`59×32, y = 8, r = 16`).
    Notch45,
}

impl MenuBarHeightMode {
    #[inline]
    pub const fn height_dip(self) -> f32 {
        match self {
            Self::Desktop28 => MENUBAR_SHELL_HEIGHT_DIP,
            Self::Notch45 => MENUBAR_REF_HEIGHT_DIP,
        }
    }
}

/// Wallpaper strip polarity beneath a transparent macOS MenuBar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MenuBarPolarity {
    /// Dark wallpaper top strip -> crisp white MenuBar ink (`light_blend = 0.0`).
    #[default]
    OverDark,
    /// Bright wallpaper top strip -> high-contrast dark MenuBar ink (`light_blend = 1.0`).
    OverLight,
}

impl MenuBarPolarity {
    #[inline]
    pub const fn target_blend(self) -> f32 {
        match self {
            Self::OverDark => 0.0,
            Self::OverLight => 1.0,
        }
    }
}

/// Hysteresis luminance thresholds matching `docs/APPLE_LIQUID_GLASS_SPEC.md`.
pub const MENUBAR_POLARITY_LUMA_HIGH: f32 = 0.56;
pub const MENUBAR_POLARITY_LUMA_LOW: f32 = 0.48;

/// Evaluates wallpaper top-strip luminance hysteresis without boundary flicker.
#[inline]
pub fn next_menubar_polarity_for_luma(
    current: MenuBarPolarity,
    mean_luma: f32,
) -> MenuBarPolarity {
    if !mean_luma.is_finite() {
        return current;
    }
    match current {
        MenuBarPolarity::OverLight => {
            if mean_luma > MENUBAR_POLARITY_LUMA_LOW {
                MenuBarPolarity::OverLight
            } else {
                MenuBarPolarity::OverDark
            }
        }
        MenuBarPolarity::OverDark => {
            if mean_luma > MENUBAR_POLARITY_LUMA_HIGH {
                MenuBarPolarity::OverLight
            } else {
                MenuBarPolarity::OverDark
            }
        }
    }
}

/// Smoothly animated MenuBar polarity crossfade state driven by `SPRING_MENUBAR_POLARITY` (`0.28s`).
#[derive(Clone, Copy, Debug)]
pub struct MenuBarPolarityState {
    pub polarity: MenuBarPolarity,
    blend: AnalyticSpring1D,
}

impl Default for MenuBarPolarityState {
    fn default() -> Self {
        Self::new(MenuBarPolarity::OverDark)
    }
}

impl MenuBarPolarityState {
    pub fn new(polarity: MenuBarPolarity) -> Self {
        Self {
            polarity,
            blend: AnalyticSpring1D::normalized(polarity.target_blend()),
        }
    }

    pub fn set_polarity(&mut self, polarity: MenuBarPolarity, reduce_motion: bool) {
        self.polarity = polarity;
        self.blend
            .set_target_with_motion(polarity.target_blend(), reduce_motion);
    }

    pub fn update_from_luma(&mut self, mean_luma: f32, reduce_motion: bool) -> MenuBarPolarity {
        let next = next_menubar_polarity_for_luma(self.polarity, mean_luma);
        self.set_polarity(next, reduce_motion);
        next
    }

    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        self.blend
            .step_with_motion(SPRING_MENUBAR_POLARITY, dt, reduce_motion)
    }

    #[inline]
    pub const fn light_blend(&self) -> f32 {
        self.blend.pos
    }

    #[inline]
    pub const fn is_settled(&self) -> bool {
        self.blend.settled
    }
}

/// Pure-Rune macOS 27.0.2 MenuBar preview (`Notch45` official `45pt` PROLED XDR pill template /
/// `Desktop28` external-display extension, `OverDark / OverLight` polarity crossfade, zero
/// inter-item gap, `Heavy 860` App Name, full-capsule `r = 100pt` selection pills).
pub struct MacMenuBarPreview {
    key: Option<String>,
    height_mode: MenuBarHeightMode,
    polarity: MenuBarPolarity,
    blend_override: Option<f32>,
    frosted: bool,
    show_notch: bool,
    app_name: String,
    menu_items: Vec<String>,
    active_item: Option<usize>,
    clock_text: String,
    width: Option<f32>,
}

impl Default for MacMenuBarPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl MacMenuBarPreview {
    pub fn new() -> Self {
        Self {
            key: None,
            height_mode: MenuBarHeightMode::Desktop28,
            polarity: MenuBarPolarity::OverDark,
            blend_override: None,
            frosted: false,
            show_notch: false,
            app_name: "Finder".to_string(),
            menu_items: vec![
                "File".to_string(),
                "Edit".to_string(),
                "View".to_string(),
                "Go".to_string(),
                "Window".to_string(),
                "Help".to_string(),
            ],
            active_item: None,
            clock_text: "Tue 9:41 AM".to_string(),
            width: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn height_mode(mut self, mode: MenuBarHeightMode) -> Self {
        self.height_mode = mode;
        if mode == MenuBarHeightMode::Notch45 {
            self.show_notch = true;
        }
        self
    }

    pub fn polarity(mut self, polarity: MenuBarPolarity) -> Self {
        self.polarity = polarity;
        self.blend_override = None;
        self
    }

    pub fn polarity_state(mut self, state: &MenuBarPolarityState) -> Self {
        self.polarity = state.polarity;
        self.blend_override = Some(state.light_blend());
        self
    }

    pub fn light_blend(mut self, blend: f32) -> Self {
        if blend.is_finite() {
            self.blend_override = Some(blend.clamp(0.0, 1.0));
        }
        self
    }

    pub fn frosted(mut self, frosted: bool) -> Self {
        self.frosted = frosted;
        self
    }

    /// Shows or hides the centered PROLED XDR floating camera pill on [`MenuBarHeightMode::Notch45`].
    pub fn show_notch(mut self, show: bool) -> Self {
        self.show_notch = show;
        self
    }

    pub fn app_name(mut self, name: impl Into<String>) -> Self {
        self.app_name = name.into();
        self
    }

    pub fn menu_items(mut self, items: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.menu_items = items.into_iter().map(Into::into).collect();
        self
    }

    pub fn active_item(mut self, idx: Option<usize>) -> Self {
        self.active_item = idx;
        self
    }

    pub fn clock_text(mut self, clock: impl Into<String>) -> Self {
        self.clock_text = clock.into();
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 120.0 {
            self.width = Some(width);
        }
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let bar_h = self.height_mode.height_dip();
        let is_notch45 = self.height_mode == MenuBarHeightMode::Notch45;
        let pill_h = if is_notch45 {
            MENUBAR_SELECTION_CAPSULE_H_DIP
        } else {
            MENUBAR_ITEM_H_DIP
        };
        let pill_r = MENUBAR_SELECTION_CAPSULE_RADIUS_DIP;

        let transparent_mode = !self.frosted && !theme.reduce_transparency;
        let light_blend = resolve_menubar_light_blend(&self, theme, transparent_mode);
        let colors = MenuBarColors::from_light_blend(light_blend);

        let camera_pill_active = self.show_notch && is_notch45;
        let max_left_w = if camera_pill_active {
            let bar_w = self.width.unwrap_or(960.0);
            Some(((bar_w - MENUBAR_PROLED_PILL_W_DIP) * 0.5 - 12.0).max(80.0))
        } else {
            None
        };

        let left = build_menubar_left(
            &self.app_name,
            &self.menu_items,
            self.active_item,
            pill_h,
            pill_r,
            max_left_w,
            transparent_mode,
            &colors,
            theme,
        );
        let right = build_menubar_right(
            &self.clock_text,
            is_notch45,
            pill_h,
            pill_r,
            transparent_mode,
            &colors,
        );

        let content = row()
            .w_full()
            .h_full()
            .center_y()
            .child(left)
            .child(spacer())
            .child(right);

        let mut bar = el().role("menubar").h(bar_h);
        if let Some(key) = self.key {
            bar = bar.key(key);
        }
        if let Some(w) = self.width {
            bar = bar.w(w);
        } else {
            bar = bar.w_full();
        }

        if transparent_mode {
            let scrim_top = crate::tokens::lerp_color(
                Color::BLACK.alpha(0.18),
                Color::WHITE.alpha(0.22),
                light_blend,
            );
            bar = bar.gradient(scrim_top, Color::TRANSPARENT);
        } else {
            let bar_theme = theme.with_dark(light_blend < 0.5);
            bar = apply_liquid_glass(bar, GlassTier::Small, &bar_theme).radius(0.0);
        }

        bar = bar.child(content);
        if camera_pill_active {
            bar = bar.child(build_menubar_camera_pill(theme));
        }

        bar
    }
}

struct MenuBarColors {
    primary: Color,
    secondary: Color,
    hover_bg: Color,
    active_bg: Color,
    shadow_ink: Color,
}

impl MenuBarColors {
    fn from_light_blend(light_blend: f32) -> Self {
        let dark_ink = Color::WHITE.alpha(0.95);
        let light_ink = srgb_rgba(18, 18, 22, 0.92);
        Self {
            primary: crate::tokens::lerp_color(dark_ink, light_ink, light_blend),
            secondary: crate::tokens::lerp_color(
                Color::WHITE.alpha(0.84),
                srgb_rgba(18, 18, 22, 0.78),
                light_blend,
            ),
            hover_bg: crate::tokens::lerp_color(
                Color::WHITE.alpha(0.14),
                srgb_rgba(0, 0, 0, 0.09),
                light_blend,
            ),
            active_bg: crate::tokens::lerp_color(
                Color::WHITE.alpha(0.20),
                srgb_rgba(0, 0, 0, 0.14),
                light_blend,
            ),
            shadow_ink: crate::tokens::lerp_color(
                Color::BLACK.alpha(0.32),
                Color::WHITE.alpha(0.32),
                light_blend,
            ),
        }
    }
}

fn resolve_menubar_light_blend(
    preview: &MacMenuBarPreview,
    theme: &MacTheme,
    transparent_mode: bool,
) -> f32 {
    if transparent_mode {
        preview
            .blend_override
            .unwrap_or_else(|| preview.polarity.target_blend())
    } else if let Some(override_b) = preview.blend_override {
        override_b
    } else if theme.dark {
        0.0
    } else {
        1.0
    }
}

fn make_menubar_label(
    val: &str,
    style: TextStyle,
    fg: Color,
    shadow_ink: Color,
    transparent_mode: bool,
) -> El {
    let mut wrap = el();
    if transparent_mode {
        wrap = wrap.child(text(val).absolute(0.0, 1.0).font(style).color(shadow_ink));
    }
    wrap.child(text(val).font(style).color(fg))
}

#[allow(clippy::too_many_arguments)]
fn build_menubar_left(
    app_name: &str,
    menu_items: &[String],
    active_item: Option<usize>,
    pill_h: f32,
    pill_r: f32,
    max_left_w: Option<f32>,
    transparent_mode: bool,
    colors: &MenuBarColors,
    theme: &MacTheme,
) -> El {
    // Official macOS 27 `_Menu Bar/Menu Item` (`T3-P0-13`):
    // Menu items = `13pt Semibold (590)`, App Name = `13pt Heavy (860)`, full capsule `r=100`.
    let item_style = TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD).lh(16.0);
    let app_style = TextStyle::new(13.0, FONT_WEIGHT_HEAVY).lh(16.0);

    // Official MenuBar uses `gap = 0.0` (seamless adjacent capsule hit targets, `T3-P0-13`).
    let mut left = row()
        .key("mac-menubar-left")
        .h_full()
        .pl(10.0)
        .gap(0.0)
        .center_y();

    let apple_pill = apply_glass_press_energize(
        row()
            .key("mac-menubar-apple")
            .role("button")
            .label(theme.tr("Apple Menu", "苹果菜单"))
            .h(pill_h)
            .px(9.0)
            .center()
            .radius(pill_r)
            .fill(Color::TRANSPARENT)
            .hover(colors.hover_bg)
            .hit()
            .child(icon(&MacIcon::APPLE, 13.5).color(colors.primary)),
        GLASS_PRESS_PILL_SCALE,
        theme,
    );
    left = left.child(apple_pill);

    let app_pill = row()
        .key("mac-menubar-app")
        .h(pill_h)
        .pl(11.0)
        .pr(9.0)
        .center()
        .radius(pill_r)
        .hover(colors.hover_bg)
        .hit()
        .child(make_menubar_label(
            app_name,
            app_style,
            colors.primary,
            colors.shadow_ink,
            transparent_mode,
        ));
    left = left.child(app_pill);

    // Stop menu items cleanly ahead of the centered PROLED XDR camera pill on narrow bars.
    let approx_pill_w = |s: &str| -> f32 {
        let text_w: f32 = s
            .chars()
            .map(|c| if c.is_ascii() { 7.6 } else { 13.5 })
            .sum();
        text_w + 18.0
    };
    let mut used_left_w = 10.0 + 32.0 + approx_pill_w(app_name) + 2.0;

    for (idx, item) in menu_items.iter().enumerate() {
        let est_w = approx_pill_w(item);
        if let Some(limit) = max_left_w
            && used_left_w + est_w > limit
        {
            break;
        }
        used_left_w += est_w;
        let is_active = active_item == Some(idx);
        let pill = apply_glass_press_energize(
            row()
                .key(format!("mac-menubar-item-{idx}"))
                .role("menuitem")
                .label(item.clone())
                .h(pill_h)
                .px(9.0)
                .center()
                .radius(pill_r)
                .fill(if is_active {
                    colors.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(if is_active {
                    colors.active_bg
                } else {
                    colors.hover_bg
                })
                .hit()
                .child(make_menubar_label(
                    item,
                    item_style,
                    if is_active {
                        colors.primary
                    } else {
                        colors.secondary
                    },
                    colors.shadow_ink,
                    transparent_mode,
                )),
            GLASS_PRESS_PILL_SCALE,
            theme,
        );
        left = left.child(pill);
    }

    left
}

fn build_menubar_right(
    clock_text: &str,
    is_notch45: bool,
    pill_h: f32,
    pill_r: f32,
    transparent_mode: bool,
    colors: &MenuBarColors,
) -> El {
    let clock_style = TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD)
        .lh(16.0)
        .tabular_nums();
    let right_pr = if is_notch45 { 20.0 } else { 12.0 };
    row()
        .key("mac-menubar-right")
        .h_full()
        .pr(right_pr)
        .gap(0.0)
        .center_y()
        .child(
            row()
                .h(pill_h)
                .px(8.0)
                .center()
                .radius(pill_r)
                .hover(colors.hover_bg)
                .hit()
                .child(icon(&MacIcon::WIFI, 13.5).color(colors.primary)),
        )
        .child(
            row()
                .h(pill_h)
                .px(8.0)
                .center()
                .radius(pill_r)
                .hover(colors.hover_bg)
                .hit()
                .child(icon(&MacIcon::SEARCH, 13.0).color(colors.primary)),
        )
        .child(
            row()
                .h(pill_h)
                .px(8.0)
                .center()
                .radius(pill_r)
                .hover(colors.hover_bg)
                .hit()
                .child(icon(&MacIcon::SLIDERS_HORIZONTAL, 13.0).color(colors.primary)),
        )
        .child(
            row()
                .key("mac-menubar-clock")
                .h(pill_h)
                .px(9.0)
                .center()
                .radius(pill_r)
                .hover(colors.hover_bg)
                .hit()
                .child(make_menubar_label(
                    clock_text,
                    clock_style,
                    colors.primary,
                    colors.shadow_ink,
                    transparent_mode,
                )),
        )
}

fn build_menubar_camera_pill(theme: &MacTheme) -> El {
    // Official macOS 27 PROLED XDR floating camera pill (`59.0×32.0pt, y = 8.0, r = 16.0`,
    // `T1-P0-05`), anchored dead-center horizontally.
    let camera_lens = el()
        .size(10.0, 10.0)
        .radius(5.0)
        .fill(srgb_rgba(22, 26, 40, 1.0))
        .border(1.0, Color::WHITE.alpha(0.12))
        .a11y_hidden();
    let camera_pill = row()
        .key("mac-menubar-notch")
        .size(MENUBAR_PROLED_PILL_W_DIP, MENUBAR_PROLED_PILL_H_DIP)
        .radius(MENUBAR_PROLED_PILL_RADIUS_DIP)
        .continuous_corners()
        .center()
        .fill(srgb_rgba(4, 5, 8, 1.0))
        .border(theme.hairline_dip(), Color::WHITE.alpha(0.10))
        .child(camera_lens);
    row()
        .key("mac-menubar-notch-wrap")
        .absolute(0.0, MENUBAR_PROLED_PILL_Y_DIP)
        .w_full()
        .justify_center()
        .child(camera_pill)
}
