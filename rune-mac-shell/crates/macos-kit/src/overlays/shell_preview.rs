//! Pure-Rune (ZERO Win32) macOS 27.0.2 `MacMenuBarPreview` and `MacDockPreview`.
//!
//! Aligned with Figma Track 1 `Product Bezels` (`T1-P0-05`, `T1-P2-05`) and Track 3 `Menu Bar` /
//! `Dock` (`T3-P0-13`, `T3-P2-03`):
//! - `MacMenuBarPreview`: official `45pt` (`Notch45`) template featuring the floating PROLED XDR
//!   camera pill (`59.0×32.0pt, y = 8.0, r = 16.0`), zero inter-item gap (`gap = 0.0`), `App Name`
//!   `FONT_WEIGHT_HEAVY (860)`, `h = 25pt r = 100pt` full-capsule selection pills, plus an
//!   explicit non-notch `Desktop28` (`28pt`) external-display extension.
//! - `MacDockPreview`: `55pt` Liquid Glass Dock (`apply_liquid_glass_dock`, `r = 15.0pt`,
//!   `gap = 9.0pt`, `pad_x = 8.0pt`, `pad_bottom = 4.0pt`), `36×47` slots, full cosine-bell
//!   fisheye magnification strictly on icons while keeping `4×4` running dots pinned on a flat
//!   bottom baseline.

use std::f32::consts::PI;

use rune::{Color, El, Icon, PointerEvent, TextStyle, Tx, col, el, icon, row, spacer, text};

use crate::icons::MacIcon;
use crate::materials::{
    apply_density_glass, apply_elevation_shadow, apply_liquid_glass, apply_liquid_glass_dock,
};
use crate::motion::{
    AnalyticSpring1D, GLASS_PRESS_DOCK_ICON_SCALE, GLASS_PRESS_PILL_SCALE, SPRING_DOCK_ENVELOPE,
    SPRING_MENUBAR_POLARITY, apply_glass_press_energize,
};
use crate::theme::MacTheme;
use crate::tokens::typography::{FONT_WEIGHT_HEAVY, FONT_WEIGHT_SEMIBOLD};
use crate::tokens::{
    DOCK_BOTTOM_MARGIN_DIP, DOCK_CORNER_RADIUS_DIP, DOCK_DOT_SIZE_DIP, DOCK_GAP_DIP,
    DOCK_HEIGHT_DIP, DOCK_PAD_X_DIP, DOCK_SLOT_H_DIP, DOCK_SLOT_W_DIP, FloatingElevation,
    GlassTier, MENUBAR_ITEM_H_DIP, MENUBAR_REF_HEIGHT_DIP, MENUBAR_SELECTION_CAPSULE_H_DIP,
    MENUBAR_SELECTION_CAPSULE_RADIUS_DIP, MENUBAR_SHELL_HEIGHT_DIP, MacAccent, MacTextRole,
    MacTextStyleExt, MacTypography, OpticalDensityTier, srgb_rgba,
};

// ---------------------------------------------------------------------------
// MacMenuBarPreview
// ---------------------------------------------------------------------------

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

    #[allow(clippy::too_many_lines)]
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
        let light_blend = if transparent_mode {
            self.blend_override
                .unwrap_or_else(|| self.polarity.target_blend())
        } else if let Some(override_b) = self.blend_override {
            override_b
        } else if theme.dark {
            0.0
        } else {
            1.0
        };

        let dark_ink = Color::WHITE.alpha(0.95);
        let light_ink = srgb_rgba(18, 18, 22, 0.92);
        let primary = crate::tokens::lerp_color(dark_ink, light_ink, light_blend);
        let secondary = crate::tokens::lerp_color(
            Color::WHITE.alpha(0.84),
            srgb_rgba(18, 18, 22, 0.78),
            light_blend,
        );
        let hover_bg = crate::tokens::lerp_color(
            Color::WHITE.alpha(0.14),
            srgb_rgba(0, 0, 0, 0.09),
            light_blend,
        );
        let active_bg = crate::tokens::lerp_color(
            Color::WHITE.alpha(0.20),
            srgb_rgba(0, 0, 0, 0.14),
            light_blend,
        );
        let shadow_ink = crate::tokens::lerp_color(
            Color::BLACK.alpha(0.32),
            Color::WHITE.alpha(0.32),
            light_blend,
        );

        // Official macOS 27 `_Menu Bar/Menu Item` (`T3-P0-13`):
        // Menu items = `13pt Semibold (590)`, App Name = `13pt Heavy (860)`, full capsule `r=100`.
        let item_style = TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD).lh(16.0);
        let app_style = TextStyle::new(13.0, FONT_WEIGHT_HEAVY).lh(16.0);
        let clock_style = TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD)
            .lh(16.0)
            .tabular_nums();

        let make_label = |val: &str, st: TextStyle, col_fg: Color| -> El {
            let mut wrap = el();
            if transparent_mode {
                wrap = wrap.child(text(val).absolute(0.0, 1.0).font(st).color(shadow_ink));
            }
            wrap.child(text(val).font(st).color(col_fg))
        };

        let camera_pill_active = self.show_notch && is_notch45;
        let max_left_w = if camera_pill_active {
            let bar_w = self.width.unwrap_or(960.0);
            Some(((bar_w - MENUBAR_PROLED_PILL_W_DIP) * 0.5 - 12.0).max(80.0))
        } else {
            None
        };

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
                .hover(hover_bg)
                .hit()
                .child(icon(&MacIcon::APPLE, 13.5).color(primary)),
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
            .hover(hover_bg)
            .hit()
            .child(make_label(&self.app_name, app_style, primary));
        left = left.child(app_pill);

        // Stop menu items cleanly ahead of the centered PROLED XDR camera pill on narrow bars.
        let approx_pill_w = |s: &str| -> f32 {
            let text_w: f32 = s
                .chars()
                .map(|c| if c.is_ascii() { 7.6 } else { 13.5 })
                .sum();
            text_w + 18.0
        };
        let mut used_left_w = 10.0 + 32.0 + approx_pill_w(&self.app_name) + 2.0;

        for (idx, item) in self.menu_items.iter().enumerate() {
            let est_w = approx_pill_w(item);
            if let Some(limit) = max_left_w
                && used_left_w + est_w > limit
            {
                break;
            }
            used_left_w += est_w;
            let is_active = self.active_item == Some(idx);
            let pill = apply_glass_press_energize(
                row()
                    .key(format!("mac-menubar-item-{idx}"))
                    .role("menuitem")
                    .label(item.clone())
                    .h(pill_h)
                    .px(9.0)
                    .center()
                    .radius(pill_r)
                    .fill(if is_active { active_bg } else { Color::TRANSPARENT })
                    .hover(if is_active { active_bg } else { hover_bg })
                    .hit()
                    .child(make_label(
                        item,
                        item_style,
                        if is_active { primary } else { secondary },
                    )),
                GLASS_PRESS_PILL_SCALE,
                theme,
            );
            left = left.child(pill);
        }

        let right_pr = if is_notch45 { 20.0 } else { 12.0 };
        let right = row()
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
                    .hover(hover_bg)
                    .hit()
                    .child(icon(&MacIcon::WIFI, 13.5).color(primary)),
            )
            .child(
                row()
                    .h(pill_h)
                    .px(8.0)
                    .center()
                    .radius(pill_r)
                    .hover(hover_bg)
                    .hit()
                    .child(icon(&MacIcon::SEARCH, 13.0).color(primary)),
            )
            .child(
                row()
                    .h(pill_h)
                    .px(8.0)
                    .center()
                    .radius(pill_r)
                    .hover(hover_bg)
                    .hit()
                    .child(icon(&MacIcon::SLIDERS_HORIZONTAL, 13.0).color(primary)),
            )
            .child(
                row()
                    .key("mac-menubar-clock")
                    .h(pill_h)
                    .px(9.0)
                    .center()
                    .radius(pill_r)
                    .hover(hover_bg)
                    .hit()
                    .child(make_label(&self.clock_text, clock_style, primary)),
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
            bar = bar.child(
                row()
                    .key("mac-menubar-notch-wrap")
                    .absolute(0.0, MENUBAR_PROLED_PILL_Y_DIP)
                    .w_full()
                    .justify_center()
                    .child(camera_pill),
            );
        }

        bar
    }
}

// ---------------------------------------------------------------------------
// MacDockPreview (55pt Pill r = 15pt, gap = 9pt, pad_x = 8pt, pad_bottom = 4pt)
// ---------------------------------------------------------------------------

/// Resting square icon size inside [`MacDockPreview`] (`36.0 × 47.0` slot).
pub const DOCK_PREVIEW_ICON_SIZE_DIP: f32 = DOCK_SLOT_W_DIP;
/// Official resting horizontal gap between adjacent slots (`9.0 DIP`, `T3-P2-03`).
pub const DOCK_PREVIEW_ICON_GAP_DIP: f32 = DOCK_GAP_DIP;
/// Official outer symmetric horizontal end-cap padding inside the `55pt` Dock capsule (`8.0 DIP`).
pub const DOCK_PREVIEW_PAD_X_DIP: f32 = DOCK_PAD_X_DIP;
/// Vertical gap between icon bottom and `4×4` running dot inside each `36×47` slot.
pub const DOCK_PREVIEW_DOT_GAP_DIP: f32 = 3.0;
/// Official bottom margin below the `4×4` running dot inside the `55pt` capsule (`4.0 DIP`).
pub const DOCK_PREVIEW_PAD_BOTTOM_DIP: f32 = DOCK_BOTTOM_MARGIN_DIP;
/// Cosine-bell fisheye influence radius in DIPs.
pub const DOCK_PREVIEW_FISHEYE_RADIUS_DIP: f32 = 130.0;
/// Peak cosine-bell fisheye magnification factor.
pub const DOCK_PREVIEW_MAX_SCALE: f32 = 1.48;

/// Single icon slot inside [`MacDockPreview`].
#[derive(Clone, Debug)]
pub struct DockPreviewItem {
    pub id: String,
    pub label: String,
    pub icon: &'static Icon,
    pub accent: MacAccent,
    pub is_running: bool,
    pub is_active: bool,
}

impl DockPreviewItem {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        icon: &'static Icon,
        accent: MacAccent,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon,
            accent,
            is_running: false,
            is_active: false,
        }
    }

    pub fn running(mut self, running: bool) -> Self {
        self.is_running = running;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.is_active = active;
        if active {
            self.is_running = true;
        }
        self
    }
}

/// Evaluates the Dock cosine-bell magnification weight `w_i in [0.0, 1.0]` at horizontal distance
/// `dx_dip` with influence radius `radius_dip`:
/// `w_i = 0.5 * (1.0 + cos(pi * min(1.0, |dx_dip| / radius_dip)))`.
#[inline]
pub fn cosine_bell_weight(dx_dip: f32, radius_dip: f32) -> f32 {
    if !dx_dip.is_finite() || !radius_dip.is_finite() || radius_dip <= 0.0 {
        return 0.0;
    }
    let u = (dx_dip.abs() / radius_dip).min(1.0);
    0.5 * (1.0 + (PI * u).cos())
}

/// Computed per-slot transform under cosine-bell fisheye magnification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockPreviewSlotTransform {
    pub scale: f32,
    pub offset_x: f32,
    /// Strictly `0.0` so magnified icons grow upward from their bottom edge and running dots stay
    /// pinned on the flat bottom baseline.
    pub icon_offset_y: f32,
    pub dot_offset_y: f32,
}

/// Computes `(scale, offset_x, icon_offset_y = 0.0, dot_offset_y = 0.0)` for every slot center.
/// When `reduce_motion` is `true` or `pointer_x_in_pill` is `None`, every slot resolves to
/// `(scale = 1.0, offset_x = 0.0, icon_offset_y = 0.0, dot_offset_y = 0.0)`.
pub fn compute_dock_preview_fisheye(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    icon_size_dip: f32,
    max_scale: f32,
    radius_dip: f32,
    reduce_motion: bool,
) -> Vec<DockPreviewSlotTransform> {
    let count = centers.len();
    if count == 0 {
        return Vec::new();
    }
    let rest = vec![
        DockPreviewSlotTransform {
            scale: 1.0,
            offset_x: 0.0,
            icon_offset_y: 0.0,
            dot_offset_y: 0.0,
        };
        count
    ];
    if reduce_motion {
        return rest;
    }
    let Some(px) = pointer_x_in_pill else {
        return rest;
    };
    let alpha = envelope_alpha.clamp(0.0, 1.0);
    let clamped_max = if max_scale.is_finite() {
        max_scale.clamp(1.0, 2.0)
    } else {
        DOCK_PREVIEW_MAX_SCALE
    };
    let gain = (clamped_max - 1.0) * alpha;
    if alpha <= 1e-4 || gain <= 1e-4 {
        return rest;
    }

    let icon_dip = if icon_size_dip.is_finite() && icon_size_dip > 0.0 {
        icon_size_dip
    } else {
        DOCK_PREVIEW_ICON_SIZE_DIP
    };

    let mut scales = Vec::with_capacity(count);
    let mut extras = Vec::with_capacity(count);
    let mut total_extra = 0.0_f32;
    for &cx in centers {
        let scale = 1.0 + gain * cosine_bell_weight(cx - px, radius_dip);
        let extra = icon_dip * (scale - 1.0);
        total_extra += extra;
        scales.push(scale);
        extras.push(extra);
    }

    let mut out = Vec::with_capacity(count);
    let mut prefix = 0.0_f32;
    for i in 0..count {
        let extra = extras[i];
        let offset_x = prefix + 0.5 * extra - 0.5 * total_extra;
        out.push(DockPreviewSlotTransform {
            scale: scales[i],
            offset_x,
            icon_offset_y: 0.0,
            dot_offset_y: 0.0,
        });
        prefix += extra;
    }
    out
}

/// Interactive state backing [`MacDockPreview`] (`SPRING_DOCK_ENVELOPE` + hover tracking).
#[derive(Clone, Debug)]
pub struct DockPreviewState {
    pub items: Vec<DockPreviewItem>,
    pub pointer_x_in_pill: Option<f32>,
    last_pointer_x: Option<f32>,
    pub hovered_index: Option<usize>,
    pub max_scale: f32,
    pub fisheye_radius_dip: f32,
    envelope: AnalyticSpring1D,
}

impl Default for DockPreviewState {
    fn default() -> Self {
        Self::new(Self::default_items())
    }
}

impl DockPreviewState {
    /// Sample macOS Dock items rendered purely via layered vector art.
    pub fn default_items() -> Vec<DockPreviewItem> {
        vec![
            DockPreviewItem::new("finder", "Finder", &MacIcon::FOLDER, MacAccent::Blue).active(true),
            DockPreviewItem::new("sparkles", "Launchpad", &MacIcon::SPARKLES, MacAccent::Purple),
            DockPreviewItem::new("docs", "Documents", &MacIcon::DOC, MacAccent::Cyan).running(true),
            DockPreviewItem::new("music", "Music", &MacIcon::PLAY, MacAccent::Pink).running(true),
            DockPreviewItem::new("settings", "Settings", &MacIcon::GEAR, MacAccent::Indigo),
            DockPreviewItem::new("trash", "Trash", &MacIcon::TRASH, MacAccent::Teal),
        ]
    }

    pub fn new(items: Vec<DockPreviewItem>) -> Self {
        Self {
            items,
            pointer_x_in_pill: None,
            last_pointer_x: None,
            hovered_index: None,
            max_scale: DOCK_PREVIEW_MAX_SCALE,
            fisheye_radius_dip: DOCK_PREVIEW_FISHEYE_RADIUS_DIP,
            envelope: AnalyticSpring1D::normalized(0.0),
        }
    }

    /// Computes resting center X of slot `idx` relative to the resting Dock pill left edge.
    #[inline]
    pub fn slot_center_x(idx: usize) -> f32 {
        DOCK_PREVIEW_PAD_X_DIP
            + idx as f32 * (DOCK_PREVIEW_ICON_SIZE_DIP + DOCK_PREVIEW_ICON_GAP_DIP)
            + DOCK_PREVIEW_ICON_SIZE_DIP * 0.5
    }

    /// Computes the resting pill width for `self.items.len()` slots.
    #[inline]
    pub fn resting_pill_width(&self) -> f32 {
        let n = self.items.len().max(1);
        DOCK_PREVIEW_PAD_X_DIP * 2.0
            + (n as f32) * DOCK_PREVIEW_ICON_SIZE_DIP
            + (n.saturating_sub(1) as f32) * DOCK_PREVIEW_ICON_GAP_DIP
    }

    /// Updates hover X relative to the resting pill's left edge and retargets `SPRING_DOCK_ENVELOPE`.
    /// Preserves `last_pointer_x` while decaying to `0.0` so shrink-out animates smoothly instead
    /// of snapping on pointer leave.
    pub fn set_hover_x(&mut self, x_in_pill: Option<f32>, reduce_motion: bool) {
        self.pointer_x_in_pill = x_in_pill.filter(|x| x.is_finite());
        if let Some(px) = self.pointer_x_in_pill {
            self.last_pointer_x = Some(px);
        } else if reduce_motion {
            self.last_pointer_x = None;
        }
        self.hovered_index = self.pointer_x_in_pill.and_then(|px| {
            self.items
                .iter()
                .enumerate()
                .min_by(|(a, _), (b, _)| {
                    (Self::slot_center_x(*a) - px)
                        .abs()
                        .total_cmp(&(Self::slot_center_x(*b) - px).abs())
                })
                .map(|(i, _)| i)
        });
        let target = if self.pointer_x_in_pill.is_some() && !reduce_motion {
            1.0
        } else {
            0.0
        };
        self.envelope.set_target_with_motion(target, reduce_motion);
    }

    /// Advances the fisheye envelope spring (`SPRING_DOCK_ENVELOPE`) by `dt` seconds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let active = self
            .envelope
            .step_with_motion(SPRING_DOCK_ENVELOPE, dt, reduce_motion);
        if self.pointer_x_in_pill.is_none() && self.envelope.pos <= 0.002 && self.envelope.settled {
            self.last_pointer_x = None;
        }
        active
    }

    /// Snaps the fisheye envelope directly to `alpha` (useful for static snapshot previews).
    pub fn snap_envelope(&mut self, alpha: f32) {
        let clamped = alpha.clamp(0.0, 1.0);
        self.envelope.snap(clamped);
        if clamped <= 0.001 && self.pointer_x_in_pill.is_none() {
            self.last_pointer_x = None;
        }
    }

    #[inline]
    pub const fn envelope_alpha(&self) -> f32 {
        self.envelope.pos
    }

    #[inline]
    pub const fn is_settled(&self) -> bool {
        self.envelope.settled
    }

    /// Evaluates current per-slot fisheye transforms.
    pub fn transforms(&self, reduce_motion: bool) -> Vec<DockPreviewSlotTransform> {
        let centers: Vec<f32> = (0..self.items.len()).map(Self::slot_center_x).collect();
        let active_x = self.pointer_x_in_pill.or(self.last_pointer_x);
        compute_dock_preview_fisheye(
            &centers,
            active_x,
            self.envelope.pos,
            DOCK_PREVIEW_ICON_SIZE_DIP,
            self.max_scale,
            self.fisheye_radius_dip,
            reduce_motion,
        )
    }
}

static DOCK_ART_FINDER: Icon = Icon {
    name: "dock-art-finder",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#1D88FF"/><path d="M19.2 0H36v36H16.2c1.1-5.8 2.2-12.5 2.0-17.6h-3.6c.4-6.4 2.1-13.2 4.6-18.4z" fill="#77D0FF"/><path d="M12.2 12.2v3.6M23.8 12.2v3.6" fill="none" stroke="#103668" stroke-width="2.1" stroke-linecap="round"/><path d="M10.4 23.2c2.2 2.4 5.0 3.6 7.6 3.6 2.7 0 5.5-1.2 7.6-3.6" fill="none" stroke="#103668" stroke-width="2.1" stroke-linecap="round"/><path d="M19.0 18.2h-3.2c.2-4.6 1.5-9.8 3.2-14.2" fill="none" stroke="#0E4A8F" stroke-width="1.2" opacity="0.45" stroke-linecap="round"/>"##,
};

static DOCK_ART_LAUNCHPAD: Icon = Icon {
    name: "dock-art-launchpad",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#2A2F42"/><rect x="6" y="6" width="6.5" height="6.5" rx="2" fill="#FF5E7E"/><rect x="14.75" y="6" width="6.5" height="6.5" rx="2" fill="#FF9F38"/><rect x="23.5" y="6" width="6.5" height="6.5" rx="2" fill="#FFD43B"/><rect x="6" y="14.75" width="6.5" height="6.5" rx="2" fill="#34D399"/><rect x="14.75" y="14.75" width="6.5" height="6.5" rx="2" fill="#38BDF8"/><rect x="23.5" y="14.75" width="6.5" height="6.5" rx="2" fill="#6366F1"/><rect x="6" y="23.5" width="6.5" height="6.5" rx="2" fill="#C084FC"/><rect x="14.75" y="23.5" width="6.5" height="6.5" rx="2" fill="#F472B6"/><rect x="23.5" y="23.5" width="6.5" height="6.5" rx="2" fill="#2DD4BF"/>"##,
};

static DOCK_ART_DOCS: Icon = Icon {
    name: "dock-art-docs",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#E9F2FF"/><path d="M10.5 6.5h10.2l5.8 5.8v16.7a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2v-20.5a2 2 0 0 1 2-2z" fill="#FFFFFF" stroke="#BFD6F6" stroke-width="1.1"/><path d="M20.7 6.5v5.8h5.8" fill="#D4E5FF"/><path d="M12.2 15.8h11.6M12.2 20.0h11.6M12.2 24.2h7.6" fill="none" stroke="#3B82F6" stroke-width="1.8" stroke-linecap="round" opacity="0.82"/>"##,
};

static DOCK_ART_MUSIC: Icon = Icon {
    name: "dock-art-music",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#FA2C57"/><circle cx="13.0" cy="24.2" r="3.4" fill="#FFFFFF"/><circle cx="22.8" cy="22.0" r="3.4" fill="#FFFFFF"/><path d="M15.4 23.8V12.2l9.8-2.4v11.8" fill="none" stroke="#FFFFFF" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M15.4 15.2l9.8-2.4" fill="none" stroke="#FFFFFF" stroke-width="2.1" stroke-linecap="round"/>"##,
};

static DOCK_ART_SETTINGS: Icon = Icon {
    name: "dock-art-settings",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#5D6475"/><circle cx="18" cy="18" r="11.4" fill="#A8B0C0" stroke="#E4E8F0" stroke-width="1.3"/><circle cx="18" cy="18" r="7.4" fill="#3D4352" stroke="#D5DCE8" stroke-width="1.2"/><path d="M18 8.0v3.2M18 24.8v3.2M8.0 18h3.2M24.8 18h3.2M10.9 10.9l2.3 2.3M22.8 22.8l2.3 2.3M25.1 10.9l-2.3 2.3M13.2 22.8l-2.3 2.3" fill="none" stroke="#F4F6FA" stroke-width="2.0" stroke-linecap="round"/><circle cx="18" cy="18" r="3.4" fill="#E8ECF4"/>"##,
};

static DOCK_ART_TRASH: Icon = Icon {
    name: "dock-art-trash",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#364152"/><path d="M9.6 10.4h16.8l-1.8 17.8a2.2 2.2 0 0 1-2.2 2.0h-8.8a2.2 2.2 0 0 1-2.2-2.0L9.6 10.4z" fill="#D9E2EE" stroke="#FFFFFF" stroke-width="1.1"/><ellipse cx="18" cy="10.4" rx="8.4" ry="2.2" fill="#EEF3FA" stroke="#9AA8BC" stroke-width="1.0"/><path d="M13.6 14.4l.8 12.2M18.0 14.4v12.4M22.4 14.4l-.8 12.2" fill="none" stroke="#6E7C91" stroke-width="1.4" stroke-linecap="round"/>"##,
};

fn dock_app_artwork(id: &str) -> Option<&'static Icon> {
    match id {
        "finder" => Some(&DOCK_ART_FINDER),
        "sparkles" | "launchpad" => Some(&DOCK_ART_LAUNCHPAD),
        "docs" | "documents" => Some(&DOCK_ART_DOCS),
        "music" => Some(&DOCK_ART_MUSIC),
        "settings" => Some(&DOCK_ART_SETTINGS),
        "trash" => Some(&DOCK_ART_TRASH),
        _ => None,
    }
}

/// Pure-Rune macOS 27.0.2 Dock preview (`55pt` Liquid Glass pill via [`apply_liquid_glass_dock`],
/// `r = 15pt`, `gap = 9pt`, `pad_x = 8pt`, `pad_bottom = 4pt`, `36×47` slots, cosine-bell fisheye
/// magnification strictly on icons while keeping `4×4` running dots pinned on a flat baseline).
pub struct MacDockPreview {
    key: Option<String>,
    state: DockPreviewState,
    interactive_tooltip: bool,
    headroom_dip: f32,
}

impl Default for MacDockPreview {
    fn default() -> Self {
        Self::new(DockPreviewState::default())
    }
}

impl MacDockPreview {
    pub fn new(state: DockPreviewState) -> Self {
        let headroom = (DOCK_PREVIEW_ICON_SIZE_DIP * state.max_scale + 36.0).max(88.0);
        Self {
            key: None,
            state,
            interactive_tooltip: true,
            headroom_dip: headroom,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn show_tooltip(mut self, show: bool) -> Self {
        self.interactive_tooltip = show;
        self
    }

    /// Snaps a static hover position at `slot_index` for deterministic visual snapshots.
    pub fn hovered_slot(mut self, slot_index: Option<usize>) -> Self {
        if let Some(idx) = slot_index {
            if idx < self.state.items.len() {
                self.state
                    .set_hover_x(Some(DockPreviewState::slot_center_x(idx)), false);
                self.state.snap_envelope(1.0);
            }
        } else {
            self.state.set_hover_x(None, true);
        }
        self
    }

    /// Builds a declarative static/snapshot Dock preview tree (or bind handlers via [`Self::build_interactive`]).
    pub fn build(self, theme: &MacTheme) -> El {
        self.build_internal(theme)
    }

    /// Builds an interactive Dock preview tree wired to a Rune state `S` via `lens` so pointer
    /// sweeps drive real-time cosine-bell fisheye magnification.
    pub fn build_interactive<S: 'static>(
        self,
        theme: &MacTheme,
        lens: impl Fn(&mut S) -> &mut DockPreviewState + Clone + 'static,
    ) -> El {
        let tree = self.build_internal(theme);
        let reduce_motion = theme.reduce_motion;
        let resting_w = self.state.resting_pill_width();
        let canvas_w = resting_w
            + DOCK_PREVIEW_ICON_SIZE_DIP * (self.state.max_scale - 1.0) * 4.0
            + 32.0;
        let pill_left_base = (canvas_w - resting_w) * 0.5;
        let lens_move = lens.clone();
        let lens_leave = lens;
        tree.hit()
            .on_pointer_move_local(move |s: &mut S, ev: PointerEvent, tx: &mut Tx| {
                let st = lens_move(s);
                let px_in_pill = ev.x - pill_left_base;
                st.set_hover_x(Some(px_in_pill), reduce_motion);
                tx.instant();
            })
            .on_hover_change(move |s: &mut S, inside: bool, tx: &mut Tx| {
                if !inside {
                    let st = lens_leave(s);
                    st.set_hover_x(None, reduce_motion);
                    tx.instant();
                }
            })
    }

    #[allow(clippy::too_many_lines)]
    fn build_internal(&self, theme: &MacTheme) -> El {
        let transforms = self.state.transforms(theme.reduce_motion);
        let resting_w = self.state.resting_pill_width();
        let total_extra: f32 = transforms
            .iter()
            .map(|t| DOCK_PREVIEW_ICON_SIZE_DIP * (t.scale - 1.0))
            .sum();
        let pill_w = resting_w + total_extra;
        let canvas_w = resting_w
            + DOCK_PREVIEW_ICON_SIZE_DIP * (self.state.max_scale - 1.0) * 4.0
            + 32.0;
        let pill_x = (canvas_w - pill_w) * 0.5;
        let pill_y = (self.headroom_dip - DOCK_HEIGHT_DIP).max(0.0);

        // Official macOS 27 `Dock` Liquid Glass optical preset (`apply_liquid_glass_dock`,
        // `DOCK_CORNER_RADIUS_DIP = 15.0`, `T3-P2-03`).
        let mut pill_bg = el()
            .key("mac-dock-preview-pill")
            .motion(rune::Spring::NONE)
            .absolute(pill_x, pill_y)
            .size(pill_w, DOCK_HEIGHT_DIP);
        pill_bg = apply_liquid_glass_dock(pill_bg, theme, DOCK_CORNER_RADIUS_DIP);
        pill_bg = apply_elevation_shadow(pill_bg, FloatingElevation::Popover, theme.dark);

        let resting_x = (canvas_w - resting_w) * 0.5;
        let mut slots_row = row()
            .key("mac-dock-preview-slots")
            .motion(rune::Spring::NONE)
            .absolute(resting_x, pill_y)
            .size(resting_w, DOCK_HEIGHT_DIP)
            .pl(DOCK_PREVIEW_PAD_X_DIP)
            .pr(DOCK_PREVIEW_PAD_X_DIP)
            .pt((DOCK_HEIGHT_DIP - DOCK_SLOT_H_DIP - DOCK_PREVIEW_PAD_BOTTOM_DIP).max(0.0))
            .pb(DOCK_PREVIEW_PAD_BOTTOM_DIP)
            .gap(DOCK_PREVIEW_ICON_GAP_DIP)
            .items_end();

        let dot_color = if theme.dark || theme.reduce_transparency {
            Color::WHITE.alpha(0.85)
        } else {
            srgb_rgba(24, 24, 28, 0.78)
        };

        for (idx, item) in self.state.items.iter().enumerate() {
            let t = if idx < transforms.len() {
                transforms[idx]
            } else {
                DockPreviewSlotTransform {
                    scale: 1.0,
                    offset_x: 0.0,
                    icon_offset_y: 0.0,
                    dot_offset_y: 0.0,
                }
            };
            let c0 = item.accent.color(theme.dark, theme.high_contrast);
            let c1 = item.accent.vibrant(theme.dark, theme.high_contrast);
            let gloss = el()
                .pin(Some(1.0), Some(1.0), Some(1.0), None)
                .h(14.0)
                .radius(8.0)
                .gradient(Color::WHITE.alpha(0.28), Color::TRANSPARENT)
                .a11y_hidden();
            let mut tile_base = el()
                .key(format!("mac-dock-preview-icon-{}", item.id))
                .motion(rune::Spring::NONE)
                .role("button")
                .label(item.label.clone())
                .size(DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_ICON_SIZE_DIP)
                .radius(9.0)
                .continuous_corners()
                .center()
                .border_gradient(
                    theme.hairline_dip(),
                    Color::WHITE.alpha(0.42),
                    Color::WHITE.alpha(0.10),
                )
                .box_shadow(rune::Shadow::core_animation(
                    0.0,
                    2.5,
                    5.0,
                    Color::BLACK.alpha(0.28),
                ))
                // Magnify strictly upward from bottom-center without shifting the dot below.
                .origin(0.5, 1.0)
                .scale(t.scale)
                .offset(t.offset_x, t.icon_offset_y);
            if let Some(art) = dock_app_artwork(&item.id) {
                tile_base = tile_base.child(
                    el().size(DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_ICON_SIZE_DIP)
                        .radius(9.0)
                        .continuous_corners()
                        .clip_rounded(9.0)
                        .center()
                        .child(icon(art, DOCK_PREVIEW_ICON_SIZE_DIP))
                        .child(gloss),
                );
            } else {
                tile_base = tile_base
                    .gradient(c0, c1)
                    .child(gloss)
                    .child(icon(item.icon, 20.0).color(Color::WHITE));
            }
            let tile = apply_glass_press_energize(
                tile_base,
                GLASS_PRESS_DOCK_ICON_SCALE,
                theme,
            );

            let dot = el()
                .key(format!("mac-dock-preview-dot-{}", item.id))
                .motion(rune::Spring::NONE)
                .size(DOCK_DOT_SIZE_DIP, DOCK_DOT_SIZE_DIP)
                .radius(DOCK_DOT_SIZE_DIP * 0.5)
                .fill(dot_color)
                .opacity(if item.is_running { 1.0 } else { 0.0 })
                .offset(t.offset_x, t.dot_offset_y);

            let slot = col()
                .key(format!("mac-dock-preview-slot-{}", item.id))
                .size(DOCK_SLOT_W_DIP, DOCK_SLOT_H_DIP)
                .justify_end()
                .items_center()
                .gap(DOCK_PREVIEW_DOT_GAP_DIP)
                .child(tile)
                .child(dot);

            slots_row = slots_row.child(slot);
        }

        let mut root = el()
            .role("toolbar")
            .label(theme.tr("Dock Preview", "程序坞预览"))
            .size(canvas_w, self.headroom_dip)
            .child(pill_bg)
            .child(slots_row);

        if let Some(key) = &self.key {
            root = root.key(key.clone());
        }

        if self.interactive_tooltip
            && let Some(hovered_idx) = self.state.hovered_index
            && hovered_idx < self.state.items.len()
        {
            let hovered = &self.state.items[hovered_idx];
            let t = if hovered_idx < transforms.len() {
                transforms[hovered_idx]
            } else {
                DockPreviewSlotTransform {
                    scale: 1.0,
                    offset_x: 0.0,
                    icon_offset_y: 0.0,
                    dot_offset_y: 0.0,
                }
            };
            let cx = resting_x + DockPreviewState::slot_center_x(hovered_idx) + t.offset_x;
            let icon_top = pill_y
                + (DOCK_HEIGHT_DIP - DOCK_SLOT_H_DIP)
                + (DOCK_SLOT_H_DIP - DOCK_PREVIEW_DOT_GAP_DIP - DOCK_DOT_SIZE_DIP)
                - DOCK_PREVIEW_ICON_SIZE_DIP * t.scale;
            let tip_y = (icon_top - 30.0).max(2.0);
            let tip_palette = theme.palette();
            let tip = row()
                .key("mac-dock-preview-tooltip")
                .absolute((cx - 60.0).max(0.0), tip_y)
                .w(120.0)
                .h(22.0)
                .center()
                .transition(rune::Transition::none())
                .instant_changes()
                .child(
                    apply_density_glass(
                        row()
                            .h(20.0)
                            .px(9.0)
                            .center()
                            .radius(8.0)
                            .child(
                                text(hovered.label.as_str())
                                    .font(MacTypography::single_line(MacTextRole::Caption1, true))
                                    .color(tip_palette.label_primary),
                            ),
                        OpticalDensityTier::FloatingMenuAndPopover,
                        8.0,
                        None,
                        theme,
                    ),
                );
            root = root.child(tip);
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn menubar_polarity_hysteresis_and_proled_pill_geometry_work() {
        assert_eq!(MenuBarHeightMode::Desktop28.height_dip(), 28.0);
        assert_eq!(MenuBarHeightMode::Notch45.height_dip(), 45.0);
        assert_eq!(DOCK_PREVIEW_ICON_GAP_DIP, 9.0);
        assert_eq!(DOCK_PREVIEW_PAD_X_DIP, 8.0);
        assert_eq!(DOCK_PREVIEW_PAD_BOTTOM_DIP, 4.0);
        assert_eq!(DOCK_CORNER_RADIUS_DIP, 15.0);

        let mut pol = MenuBarPolarityState::new(MenuBarPolarity::OverDark);
        assert_eq!(pol.light_blend(), 0.0);
        // Inside hysteresis deadband (0.50 <= 0.56) -> stays OverDark.
        assert_eq!(pol.update_from_luma(0.52, false), MenuBarPolarity::OverDark);
        // Above 0.56 -> transitions to OverLight smoothly across SPRING_MENUBAR_POLARITY.
        assert_eq!(pol.update_from_luma(0.64, false), MenuBarPolarity::OverLight);
        assert!(!pol.is_settled());
        for _ in 0..8 {
            pol.step(1.0 / 60.0, false);
        }
        assert!(pol.light_blend() > 0.15 && pol.light_blend() < 0.95);
        for _ in 0..80 {
            if !pol.step(1.0 / 60.0, false) {
                break;
            }
        }
        assert!(pol.is_settled());
        assert_eq!(pol.light_blend(), 1.0);

        fn bar_view(notch: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            col().w_full().h_full().child(
                MacMenuBarPreview::new()
                    .key("mb-preview")
                    .height_mode(if *notch {
                        MenuBarHeightMode::Notch45
                    } else {
                        MenuBarHeightMode::Desktop28
                    })
                    .polarity(MenuBarPolarity::OverLight)
                    .build(&theme),
            )
        }

        let mut rt = Runtime::new(false, bar_view, (800.0, 80.0), Env::new(true, 1.0));
        rt.frame(0.0);
        assert!((rt.presented("mb-preview").expect("28pt").0[3] - 28.0).abs() < 0.5);
        rt.update(|n, tx| {
            *n = true;
            tx.instant();
        });
        rt.frame(0.0);
        let (bar_rect, _) = rt.presented("mb-preview").expect("45pt");
        assert!((bar_rect[3] - 45.0).abs() < 0.5);
        let (pill_rect, _) = rt.presented("mac-menubar-notch").expect("PROLED camera pill");
        let bar_cx = bar_rect[0] + bar_rect[2] * 0.5;
        let pill_cx = pill_rect[0] + pill_rect[2] * 0.5;
        assert!(
            (bar_cx - pill_cx).abs() < 1.0,
            "PROLED XDR camera pill must be horizontally centered: bar_cx={bar_cx}, pill_cx={pill_cx}"
        );
        assert!(
            (pill_rect[2] - MENUBAR_PROLED_PILL_W_DIP).abs() < 0.5
                && (pill_rect[3] - MENUBAR_PROLED_PILL_H_DIP).abs() < 0.5
                && (pill_rect[1] - (bar_rect[1] + MENUBAR_PROLED_PILL_Y_DIP)).abs() < 0.5,
            "PROLED XDR pill must be 59x32 at y=8: got {:?}",
            pill_rect
        );
    }

    #[test]
    fn dock_fisheye_decays_smoothly_on_pointer_leave() {
        let mut st = DockPreviewState::default();
        let center2 = DockPreviewState::slot_center_x(2);
        st.set_hover_x(Some(center2), false);
        st.snap_envelope(1.0);
        // Leave pointer: envelope must decay smoothly while preserving fisheye peak > 1.0 mid-decay.
        st.set_hover_x(None, false);
        assert!(st.step(1.0 / 60.0, false));
        let mid = st.transforms(false);
        assert!(
            mid[2].scale > 1.05 && mid[2].scale < DOCK_PREVIEW_MAX_SCALE,
            "leaving Dock must decay smoothly instead of snapping: scale={}",
            mid[2].scale
        );
        for _ in 0..80 {
            if !st.step(1.0 / 60.0, false) {
                break;
            }
        }
        let settled = st.transforms(false);
        assert!((settled[2].scale - 1.0).abs() < 1e-3);
    }

    #[test]
    fn dock_cosine_bell_fisheye_keeps_4x4_running_dots_on_flat_baseline() {
        let mut st = DockPreviewState::default();
        let center2 = DockPreviewState::slot_center_x(2);
        st.set_hover_x(Some(center2), false);
        st.snap_envelope(1.0);

        let transforms = st.transforms(false);
        assert_eq!(transforms.len(), st.items.len());
        // Peak magnification occurs strictly at hovered center slot 2.
        assert!((transforms[2].scale - DOCK_PREVIEW_MAX_SCALE).abs() < 1e-4);
        assert!(transforms[1].scale > 1.0 && transforms[1].scale < transforms[2].scale);
        assert!(transforms[3].scale > 1.0 && transforms[3].scale < transforms[2].scale);
        for t in &transforms {
            assert_eq!(t.icon_offset_y, 0.0);
            assert_eq!(t.dot_offset_y, 0.0);
        }

        // Reduce motion disables magnification cleanly.
        let rm_transforms = st.transforms(true);
        for t in rm_transforms {
            assert_eq!(t.scale, 1.0);
            assert_eq!(t.offset_x, 0.0);
        }

        // Verify in Rune Runtime that 4x4 running dots share exact baseline Y with and without fisheye.
        fn dock_view(hovered: &Option<usize>, _: &mut Cx<Option<usize>>) -> El {
            let theme = MacTheme::dark();
            col().w_full().h_full().center().child(
                MacDockPreview::new(DockPreviewState::default())
                    .key("dock-preview")
                    .hovered_slot(*hovered)
                    .build(&theme),
            )
        }

        let mut rt = Runtime::new(None, dock_view, (500.0, 120.0), Env::new(true, 1.5));
        rt.frame(0.0);
        let (pill_rest, _) = rt.presented("mac-dock-preview-pill").expect("pill");
        assert!((pill_rest[3] - 55.0).abs() < 0.5);
        let (slot0, _) = rt.presented("mac-dock-preview-slot-finder").expect("slot0");
        assert_eq!((slot0[2].round(), slot0[3].round()), (36.0, 47.0));
        let dot0_rest_y = rt.presented("mac-dock-preview-dot-finder").expect("dot0").0[1];
        let dot2_rest_y = rt.presented("mac-dock-preview-dot-docs").expect("dot2").0[1];
        let dot3_rest_y = rt.presented("mac-dock-preview-dot-music").expect("dot3").0[1];
        assert!((dot0_rest_y - dot2_rest_y).abs() < 1e-3);
        assert!((dot0_rest_y - dot3_rest_y).abs() < 1e-3);

        rt.update(|h, _| *h = Some(2));
        rt.frame(0.0);
        let (pill_hover, _) = rt.presented("mac-dock-preview-pill").expect("pill hover");
        assert!(pill_hover[2] > pill_rest[2] + 10.0, "pill must expand horizontally on fisheye");
        let dot0_hover_y = rt.presented("mac-dock-preview-dot-finder").expect("dot0h").0[1];
        let dot2_hover_y = rt.presented("mac-dock-preview-dot-docs").expect("dot2h").0[1];
        let dot3_hover_y = rt.presented("mac-dock-preview-dot-music").expect("dot3h").0[1];
        assert!((dot0_hover_y - dot0_rest_y).abs() < 1e-3);
        assert!((dot2_hover_y - dot0_rest_y).abs() < 1e-3);
        assert!((dot3_hover_y - dot0_rest_y).abs() < 1e-3);

        // Verify interactive pointer sweep triggers fisheye magnification in Runtime.
        struct InteractiveDock {
            dock: DockPreviewState,
        }
        fn interactive_view(s: &InteractiveDock, _: &mut Cx<InteractiveDock>) -> El {
            let theme = MacTheme::dark();
            MacDockPreview::new(s.dock.clone())
                .key("interactive-dock")
                .build_interactive(&theme, |st: &mut InteractiveDock| &mut st.dock)
        }
        let mut rt_int = Runtime::new(
            InteractiveDock {
                dock: DockPreviewState::default(),
            },
            interactive_view,
            (500.0, 120.0),
            Env::new(true, 1.0),
        );
        rt_int.frame(0.0);
        let (x, y) = rt_int.find("mac-dock-preview-slot-docs").expect("docs slot");
        rt_int.pointer_move(x, y);
        rt_int.frame(0.0);
        assert!(rt_int.state.dock.hovered_index.is_some());
        for _ in 0..10 {
            rt_int.state.dock.step(1.0 / 60.0, false);
        }
        assert!(rt_int.state.dock.envelope_alpha() > 0.5);
    }
}
