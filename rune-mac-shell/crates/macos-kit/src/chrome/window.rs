//! macOS 27.0.2 Window Chrome, 3D Liquid-Gem Traffic Lights, Utility Panels, Utility Tab Bar,
//! and Liquid Glass Toolbars (`Search` / `Pop-Up` / `Pull-Down` / `_Separator`).
//!
//! Aligned with Figma Track 1 (`Windows 207:14504`, `Toolbars 207:14501`, `T1-P0-06`..`T1-P0-08`,
//! `T1-P1-03`..`T1-P1-05`, `T1-P1-07`, `T1-P2-03`, `T1-P2-04`) and `interactions.md` §5.1–§5.2:
//! - 3D liquid-gem `MacTrafficLights` with separate Light/Dark tones, multi-layer `INNER_SHADOW`,
//!   exact `pad = [0, 8, 0, 0]` (`Standard`) / `[0, 0, 0, 0]` (`Utility`), simultaneous group hover
//!   symbol reveal, `Option/Alt` green `+` swap, and inactive gray demotion.
//! - `MacToolbarGroup` exact `24.0pt` (Compact/Medium) / `36.0pt` (Unified/XL) heights + toolbar-native
//!   [`MacToolbarSearch`], [`MacToolbarPopUp`], [`MacToolbarPullDown`], and [`mac_toolbar_separator`].
//! - Left-aligned Window titles (`13pt Bold` without sidebar, `15pt Bold` with sidebar), `11pt Medium`
//!   subtitle / `— Edited` / document icon, `Default + Sidebar` `52pt` header, `Scroll Edge Effect - Hard`
//!   top-bar bottom blur, `ShadowElevation::WindowActive` (`r=54+1`) / `WindowInactive` (`r=21+1`),
//!   and zero Light white inner border.
//! - Opaque `Window Background` `MacUtilityPanel` (`ShadowElevation::UtilityPanel` `(0,5) r=20 @ 0.30`,
//!   `18pt` header, `13pt Bold` title, `24×24` tab icons, `r=9` `Liquid Glass - Small` selected pill).

use rune::{
    Anim, Color, Curve, Easing, El, Icon, Shadow, Spring, TextStyle, Tx, col, el, icon, row, text,
};

use crate::controls::button::BUTTON_ARMED_PRESS_SCALE;
use crate::icons::MacIcon;
use crate::interaction::{PointerEndOutcome, PointerPhase, PointerSession};
use crate::materials::{
    ShadowElevation, apply_elevation_shadow_level, apply_liquid_glass_with_spec,
    apply_scroll_edge_hard, apply_toolbar_focus_ring, shadow_wrapper,
};
use crate::motion::{GLASS_PRESS_BUTTON_SCALE, apply_glass_press_energize};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::{FigmaBlendMode, blend_srgb_over, srgb_hex};
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, TOOLBAR_BUTTON_SIZE_DIP, TOOLBAR_BUTTON_SIZE_XL_DIP, TOOLBAR_POPUP_W_DIP,
    TOOLBAR_POPUP_W_XL_DIP, TOOLBAR_PULLDOWN_W_DIP, TOOLBAR_PULLDOWN_W_XL_DIP,
    TOOLBAR_SEARCH_W_DIP, TOOLBAR_SEARCH_W_XL_DIP, TRAFFIC_LIGHTS_STANDARD_GAP_DIP,
    TRAFFIC_LIGHTS_STANDARD_H_DIP, TRAFFIC_LIGHTS_STANDARD_W_DIP, TRAFFIC_LIGHTS_UTILITY_GAP_DIP,
    TRAFFIC_LIGHTS_UTILITY_H_DIP, TRAFFIC_LIGHTS_UTILITY_W_DIP, UTILITY_PANEL_CORNER_RADIUS_DIP,
    UTILITY_TAB_BAR_H_DIP, UTILITY_TAB_BAR_W_DIP, WINDOW_CORNER_RADIUS_DIP,
    WINDOW_TITLEBAR_DEFAULT_H_DIP, WINDOW_TITLEBAR_NO_TITLE_H_DIP,
    WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP, WINDOW_TOOLBAR_EXPANDED_TITLE_H_DIP,
    WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP, WINDOW_TOOLBAR_UNIFIED_COMPACT_SIDEBAR_H_DIP,
    WINDOW_TOOLBAR_UNIFIED_H_DIP,
};
use crate::tokens::typography::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Official macOS 27 `Utility Panel` Title Bar height (`4374:54814` / `4363:18663`: `18.0pt`).
pub const UTILITY_PANEL_TITLEBAR_H_DIP: f32 = 18.0;

/// Independent WWDC25 toolbar circular glass island button diameter (`28.0 DIP`).
pub const TOOLBAR_ISLAND_SIZE_DIP: f32 = 28.0;

/// Pixel-grid-aligned fixed vector icon size (`16.0 DIP`) centered inside `28×28 DIP` toolbar
/// islands: yields exact integer physical dimensions & top-left origin at `1.0x` (`16px @ 6px`),
/// `1.5x` (`24px @ 9px`), and `2.0x` (`32px @ 12px`) DPI.
pub const TOOLBAR_ISLAND_ICON_SIZE_DIP: f32 = 16.0;

/// Transparent inter-island spacing between independent toolbar glass controls (`8.0 DIP`).
pub const TOOLBAR_ISLAND_GAP_DIP: f32 = 8.0;

/// Independent icon toggle item width (`28.0 DIP`) inside the flat Utility Panel 5-Tab header.
pub const UTILITY_TAB_CHIP_W_DIP: f32 = 28.0;

/// Independent icon toggle item height (`24.0 DIP`) inside the flat Utility Panel 5-Tab header.
pub const UTILITY_TAB_CHIP_H_DIP: f32 = 24.0;

/// Active tab highlight chip corner radius (`6.0 DIP`) inside the flat Utility Panel header.
pub const UTILITY_TAB_CHIP_RADIUS_DIP: f32 = 6.0;

/// Crisp vector glyph size (`14.0 DIP`) inside each `28×24 DIP` Utility Panel tab item.
pub const UTILITY_TAB_ICON_SIZE_DIP: f32 = 14.0;

/// Official macOS 27 green traffic light fullscreen double-arrow glyph (`⤢`, shown when `Option/Alt`
/// is NOT held; switches to `+` `MacIcon::PLUS` when `Option/Alt` IS held per `interactions.md` §5.1).
static TRAFFIC_ZOOM_FULLSCREEN: Icon = Icon {
    name: "mac-traffic-zoom-fullscreen",
    view: 16.0,
    body: r#"<path d="M4.0 4.0h5.2L4.0 9.2V4.0zM12.0 12.0H6.8l5.2-5.2v5.2z" fill="currentColor"/>"#,
};

/// Official macOS 27.0.2 Traffic Light dimensions (`Standard`, `Classic12`, and `Utility`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum TrafficLightSize {
    /// Standard macOS 27 Tahoe application window controls (`68×14`, `14pt` dots, `9pt` gap, `pad=[0,8,0,0]`).
    #[default]
    Standard,
    /// Classic macOS standard `12pt` traffic lights (`52×12`, `12pt` dots, `8pt` gap, `pad=[0,6,0,0]`).
    Classic12,
    /// Compact utility panel controls (`44×10`, `10pt` dots, `7pt` gap, `pad=[0,0,0,0]`).
    Utility,
}

impl TrafficLightSize {
    /// Bounding strip `(width_dip, height_dip)`.
    #[inline]
    pub const fn frame_dip(self) -> (f32, f32) {
        match self {
            Self::Standard => (TRAFFIC_LIGHTS_STANDARD_W_DIP, TRAFFIC_LIGHTS_STANDARD_H_DIP),
            Self::Classic12 => (58.0, 12.0),
            Self::Utility => (TRAFFIC_LIGHTS_UTILITY_W_DIP, TRAFFIC_LIGHTS_UTILITY_H_DIP),
        }
    }

    /// Circular button diameter in DIPs (`14.0`, `12.0`, or `10.0`).
    #[inline]
    pub const fn dot_diameter_dip(self) -> f32 {
        match self {
            Self::Standard => TRAFFIC_LIGHTS_STANDARD_H_DIP,
            Self::Classic12 => 12.0,
            Self::Utility => TRAFFIC_LIGHTS_UTILITY_H_DIP,
        }
    }

    /// Inter-button gap in DIPs (`9.0`, `8.0`, or `7.0`).
    #[inline]
    pub const fn gap_dip(self) -> f32 {
        match self {
            Self::Standard => TRAFFIC_LIGHTS_STANDARD_GAP_DIP,
            Self::Classic12 => 8.0,
            Self::Utility => TRAFFIC_LIGHTS_UTILITY_GAP_DIP,
        }
    }

    /// Asymmetric trailing padding (`[0, 8, 0, 0]` for Standard `488:17656`, `6.0` for Classic12, `0.0` for Utility).
    #[inline]
    pub const fn trailing_pad_dip(self) -> f32 {
        match self {
            Self::Standard => 8.0,
            Self::Classic12 => 6.0,
            Self::Utility => 0.0,
        }
    }

    /// Vector glyph size inside each button (`8.5`, `7.5`, or `6.5`).
    #[inline]
    pub const fn glyph_size_dip(self) -> f32 {
        match self {
            Self::Standard => 8.5,
            Self::Classic12 => 7.5,
            Self::Utility => 6.5,
        }
    }
}

/// Identifies one of the three macOS traffic light buttons (`interactions.md` §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrafficLightButtonKind {
    Close,
    Minimize,
    Zoom,
}

/// Interactive traffic-light group controller (`interactions.md` §5.1):
/// - Group hover anywhere in the bounding strip reveals all 3 glyphs simultaneously.
/// - Pressing one dot darkens ONLY that dot (`ArmedInside`); sliding off that dot enters
///   `ArmedOutside` (cancelling press darken) while keeping all 3 glyphs visible as long as the
///   pointer remains inside the group bounding box.
/// - Holding `Option/Alt` swaps the green zoom glyph live between fullscreen `⤢` and `+`.
#[derive(Clone, Debug, Default)]
pub struct TrafficLightsInteractionState {
    group_hovered: bool,
    option_alt_held: bool,
    pressed_button: Option<TrafficLightButtonKind>,
    pointer: PointerSession,
}

impl TrafficLightsInteractionState {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn set_group_hovered(&mut self, hovered: bool) {
        self.group_hovered = hovered;
    }

    #[inline]
    pub fn set_option_alt_held(&mut self, held: bool) {
        self.option_alt_held = held;
    }

    #[inline]
    pub const fn option_alt_held(&self) -> bool {
        self.option_alt_held
    }

    /// Returns `true` when all 3 glyphs should be shown simultaneously on the same frame.
    #[inline]
    pub const fn glyphs_visible(&self) -> bool {
        self.group_hovered || self.pressed_button.is_some()
    }

    /// Returns `true` when `kind` is currently depressed and armed inside its circular hit target.
    #[inline]
    pub const fn is_button_pressed(&self, kind: TrafficLightButtonKind) -> bool {
        matches!(self.pressed_button, Some(k) if k as u8 == kind as u8)
            && self.pointer.is_armed_inside()
    }

    /// Starts pointer capture on one traffic light dot.
    pub fn on_button_down(&mut self, kind: TrafficLightButtonKind, pos: [f32; 2]) {
        self.group_hovered = true;
        self.pressed_button = Some(kind);
        self.pointer.begin(pos);
    }

    /// Updates pointer motion: tracks single-dot `ArmedInside`/`ArmedOutside` independently from
    /// `inside_group_rect` (keeping all 3 glyphs visible whenever inside the group strip).
    pub fn on_pointer_move(
        &mut self,
        pos: [f32; 2],
        inside_pressed_dot: bool,
        inside_group_rect: bool,
    ) -> PointerPhase {
        self.group_hovered = inside_group_rect;
        if self.pressed_button.is_some() {
            self.pointer.update_button(pos, inside_pressed_dot)
        } else {
            PointerPhase::Idle
        }
    }

    /// Finishes pointer capture, emitting `Some(kind)` only when released inside the pressed dot.
    pub fn on_pointer_up(
        &mut self,
        pos: [f32; 2],
        inside_pressed_dot: bool,
        inside_group_rect: bool,
    ) -> Option<TrafficLightButtonKind> {
        self.group_hovered = inside_group_rect;
        let btn = self.pressed_button.take();
        let outcome = self.pointer.end(pos, inside_pressed_dot);
        if outcome == PointerEndOutcome::Clicked {
            btn
        } else {
            None
        }
    }

    /// Cancels any active press capture on `WindowLostFocus` or `Escape`.
    pub fn cancel(&mut self) {
        self.pressed_button = None;
        self.pointer.cancel();
    }
}

/// macOS 27.0.2 3D liquid-gem Window Close / Minimize / Zoom traffic light strip
/// (`488:17656` Standard `68×14 pad=[0,8,0,0]` / `488:17661` Utility `44×10`).
pub struct MacTrafficLights {
    key: String,
    size: TrafficLightSize,
    window_active: bool,
    state: ControlState,
    option_alt_held: bool,
    close_enabled: bool,
    minimize_enabled: bool,
    zoom_enabled: bool,
    on_close: Option<Apply>,
    on_minimize: Option<Apply>,
    on_zoom: Option<Apply>,
}

impl Default for MacTrafficLights {
    fn default() -> Self {
        Self::new()
    }
}

impl MacTrafficLights {
    pub fn new() -> Self {
        Self {
            key: "mac-traffic-lights".into(),
            size: TrafficLightSize::Standard,
            window_active: true,
            state: ControlState::Rest,
            option_alt_held: false,
            close_enabled: true,
            minimize_enabled: true,
            zoom_enabled: true,
            on_close: None,
            on_minimize: None,
            on_zoom: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn size(mut self, size: TrafficLightSize) -> Self {
        self.size = size;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    /// Toggles `Option/Alt` live zoom glyph (`+` when held, diagonal fullscreen `⤢` otherwise).
    pub fn option_alt_held(mut self, held: bool) -> Self {
        self.option_alt_held = held;
        self
    }

    pub fn close_enabled(mut self, enabled: bool) -> Self {
        self.close_enabled = enabled;
        self
    }

    pub fn minimize_enabled(mut self, enabled: bool) -> Self {
        self.minimize_enabled = enabled;
        self
    }

    pub fn zoom_enabled(mut self, enabled: bool) -> Self {
        self.zoom_enabled = enabled;
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_close = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn on_minimize<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_minimize = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn on_zoom<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_zoom = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    /// Returns the official Figma macOS 27 base RGB hex `(close, minimize, zoom)` for `(dark, active)`.
    #[inline]
    pub const fn official_gem_hexes(dark: bool, active: bool) -> (u32, u32, u32) {
        match (dark, active) {
            // Light Active (`121:11896` / `488:17666`)
            (false, true) => (0xFA9891, 0xFFDA66, 0xADE392),
            // Dark Active (`4365:36389` / `4365:36405`)
            (true, true) => (0xF06E6A, 0xFFCD30, 0x58C73B),
            // Light Inactive (`488:17657` / `488:17662`)
            (false, false) => (0x6C7680, 0x6C7680, 0x6C7680),
            // Dark Inactive (`4365:36385` / `4365:36401`)
            (true, false) => (0x3A3A3A, 0x3A3A3A, 0x3A3A3A),
        }
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let (frame_w, frame_h) = self.size.frame_dip();
        let dot = self.size.dot_diameter_dip();
        let gap = self.size.gap_dip();
        let glyph_sz = self.size.glyph_size_dip();
        // Official `488:17656` (`T1-P0-06`): `pad = [0, 8, 0, 0]` (left flush `0.0`, trailing `8.0`).
        let trailing_pad = self.size.trailing_pad_dip();
        let force_hover = matches!(self.state, ControlState::Hover | ControlState::Pressed);
        let global_disabled = self.state == ControlState::Disabled;
        let reveal_anim = if theme.reduce_motion {
            Anim::INSTANT
        } else {
            Curve::tween(0.10, Easing::EASE_OUT).into()
        };

        let (close_hex, min_hex, zoom_hex) = Self::official_gem_hexes(theme.dark, true);
        let (close_burn_hex, min_burn_hex, zoom_burn_hex) = (0xFF3B30, 0xFFAE00, 0x28C840);
        let (close_rim_hex, min_rim_hex, zoom_rim_hex) = if theme.dark {
            // Dark Active deep inner shadow tones (`4365:36389`)
            (0x991F00, 0x4D2E0F, 0x113300)
        } else {
            // Light Active ring inner shadow tones (`121:11896`)
            (0xC40000, 0x9E0A00, 0x005600)
        };

        let apply_active_gem_shadows = |el: El, dark: bool, rim_hex: u32| -> El {
            if dark {
                // Dark Active (`4365:36389`/`4365:36405`): NO drop shadow; deep inner tone +
                // top/bottom luminous specular inner rims (`(0, ±1.25) r=0.5 sp=-0.75`).
                el.box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 3.0,
                    spread: 0.0,
                    color: srgb_hex(rim_hex, 0.55),
                    inset: true,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 1.25,
                    blur: 0.5,
                    spread: -0.75,
                    color: srgb_hex(0x999999, 0.55),
                    inset: true,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: -1.25,
                    blur: 0.5,
                    spread: -0.75,
                    color: srgb_hex(0x808080, 0.50),
                    inset: true,
                })
            } else {
                // Light Active (`121:11896`/`488:17666`): colored drop shadow `(0,1.5) r=1 a=0.15`
                // + tinted inner rim `(0,0) r=1 a=0.40` + lateral rim shading + luminous sheen.
                el.box_shadow(Shadow::core_animation(
                    0.0,
                    1.5,
                    0.5,
                    srgb_hex(rim_hex, 0.15),
                ))
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 1.0,
                    spread: 0.0,
                    color: srgb_hex(rim_hex, 0.40),
                    inset: true,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: -1.5,
                    blur: 1.5,
                    spread: -0.5,
                    color: Color::WHITE.alpha(0.32),
                    inset: true,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 1.5,
                    blur: 1.0,
                    spread: -0.5,
                    color: srgb_hex(rim_hex, 0.30),
                    inset: true,
                })
            }
        };

        let make_dot = |suffix: &str,
                        a11y_name: &'static str,
                        glyph: &'static Icon,
                        active_hex: u32,
                        burn_hex: u32,
                        rim_hex: u32,
                        glyph_hex: u32,
                        enabled: bool,
                        action: Option<Apply>| {
            let dot_enabled = enabled && !global_disabled;
            let active_gem = self.window_active && dot_enabled;

            // Light Active (`121:11896`) composites Figma's `LINEAR_BURN` inner depth over the
            // official pastel base (`#FA9891/#FFDA66/#ADE392`) so normal-blended inset shadows
            // match real macOS crimson/amber/emerald saturation.
            let active_fill = if theme.dark {
                srgb_hex(active_hex, 1.0)
            } else {
                blend_srgb_over(
                    srgb_hex(active_hex, 1.0),
                    srgb_hex(burn_hex, 0.48),
                    FigmaBlendMode::LinearBurn,
                )
            };

            let fill = if active_gem {
                active_fill
            } else if theme.dark {
                // Dark Inactive (`4365:36385`): `#3A3A3A@1.0`
                srgb_hex(0x3A3A3A, 1.0)
            } else {
                // Light Inactive (`488:17657`): recessed concave `#6C7680@0.05`
                srgb_hex(0x6C7680, 0.05)
            };

            let glyph_color = if dot_enabled {
                srgb_hex(glyph_hex, 0.88)
            } else {
                Color::TRANSPARENT
            };
            let mut g = icon(glyph, glyph_sz)
                .key(format!("{}-{suffix}-glyph", self.key))
                .color(glyph_color)
                .a11y_hidden();
            if dot_enabled {
                g = g
                    .group_opacity(if force_hover { 1.0 } else { 0.0 }, 1.0)
                    .group_motion(reveal_anim, reveal_anim);
            } else {
                g = g.opacity(0.0);
            }

            let mut btn = if !active_gem && dot_enabled {
                // Inactive window group hover (`interactions.md` §5.1): hovering ANYWHERE in
                // the 3-dot hit box illuminates all 3 active gems and glyphs simultaneously.
                let hover_gem = apply_active_gem_shadows(
                    row()
                        .size(dot, dot)
                        .radius(dot * 0.5)
                        .fill(active_fill)
                        .a11y_hidden(),
                    theme.dark,
                    rim_hex,
                )
                .group_opacity(if force_hover { 1.0 } else { 0.0 }, 1.0)
                .group_motion(reveal_anim, reveal_anim);
                el()
                    .key(format!("{}-{suffix}", self.key))
                    .role("button")
                    .label(a11y_name)
                    .size(dot, dot)
                    .radius(dot * 0.5)
                    .fill(fill)
                    .no_window_drag()
                    .child(hover_gem.absolute(0.0, 0.0))
                    .child(row().size(dot, dot).center().child(g))
            } else {
                row()
                    .key(format!("{}-{suffix}", self.key))
                    .role("button")
                    .label(a11y_name)
                    .size(dot, dot)
                    .center()
                    .radius(dot * 0.5)
                    .fill(fill)
                    .no_window_drag()
                    .child(g)
            };

            // Multi-layer 3D liquid-gem `INNER_SHADOW` + `DROP_SHADOW` stack (`T1-P0-06`).
            if active_gem {
                btn = apply_active_gem_shadows(btn, theme.dark, rim_hex);
            } else if theme.dark {
                // Dark Inactive (`4365:36385`): subtle top/bottom `#8C8C8C`/`#999999` inner bevels.
                btn = btn
                    .box_shadow(Shadow {
                        x: 0.0,
                        y: -1.25,
                        blur: 0.5,
                        spread: -1.0,
                        color: srgb_hex(0x8C8C8C, 0.45),
                        inset: true,
                    })
                    .box_shadow(Shadow {
                        x: 0.0,
                        y: 1.25,
                        blur: 0.5,
                        spread: -1.0,
                        color: srgb_hex(0x999999, 0.45),
                        inset: true,
                    });
            } else {
                // Light Inactive (`488:17657`): recessed concave ring (`#000@0.20` inner edge).
                btn = btn
                    .box_shadow(Shadow::core_animation(
                        0.0,
                        1.5,
                        0.5,
                        srgb_hex(0x6C7680, 0.04),
                    ))
                    .box_shadow(Shadow {
                        x: 0.0,
                        y: 0.0,
                        blur: 0.8,
                        spread: 0.0,
                        color: Color::BLACK.alpha(0.20),
                        inset: true,
                    })
                    .box_shadow(Shadow {
                        x: 0.0,
                        y: 1.0,
                        blur: 1.0,
                        spread: -0.5,
                        color: Color::BLACK.alpha(0.08),
                        inset: true,
                    });
            }

            if dot_enabled {
                btn = btn.press(Color::BLACK.alpha(0.22)).hit();
                if let Some(act) = action {
                    btn = act(btn);
                }
            } else {
                btn = btn.dim(0.65);
            }
            btn
        };

        let zoom_glyph: &'static Icon = if self.option_alt_held {
            &MacIcon::PLUS
        } else {
            &TRAFFIC_ZOOM_FULLSCREEN
        };

        let close_btn = make_dot(
            "close",
            theme.tr("Close", "关闭"),
            &MacIcon::XMARK,
            close_hex,
            close_burn_hex,
            close_rim_hex,
            0x4D0000,
            self.close_enabled,
            self.on_close,
        );
        let min_btn = make_dot(
            "minimize",
            theme.tr("Minimize", "最小化"),
            &MacIcon::MINUS,
            min_hex,
            min_burn_hex,
            min_rim_hex,
            0x995700,
            self.minimize_enabled,
            self.on_minimize,
        );
        let zoom_btn = make_dot(
            "zoom",
            theme.tr("Zoom", "缩放"),
            zoom_glyph,
            zoom_hex,
            zoom_burn_hex,
            zoom_rim_hex,
            0x006500,
            self.zoom_enabled,
            self.on_zoom,
        );

        row()
            .key(self.key)
            .role("group")
            .size(frame_w, frame_h)
            .pl(0.0)
            .pr(trailing_pad)
            .gap(gap)
            .center_y()
            .hover_group()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .no_window_drag()
            .child(close_btn)
            .child(min_btn)
            .child(zoom_btn)
    }
}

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

enum ToolbarGroupEntry {
    Item(El),
    Separator,
}

/// Floating Liquid Glass pill group (`GlassTier::Small`, `r = 1000`) inside [`MacToolbar`]
/// strictly for tightly logically coupled pairs/groups (such as `< | >` Back/Forward or compact
/// View Mode switchers).
///
/// Heights: `24.0pt` (`compact(true)`), `28.0pt` (`island_height()`, matching standalone `28×28`
/// circular islands), or `36.0pt` (`compact(false)` XL).
pub struct MacToolbarGroup {
    key: Option<String>,
    items: Vec<ToolbarGroupEntry>,
    compact: bool,
    height_override: Option<f32>,
    glass: bool,
    window_active: bool,
}

impl Default for MacToolbarGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl MacToolbarGroup {
    pub fn new() -> Self {
        Self {
            key: None,
            items: Vec::new(),
            compact: false,
            height_override: None,
            glass: true,
            window_active: true,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn item(mut self, el: El) -> Self {
        self.items.push(ToolbarGroupEntry::Item(el));
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = El>) -> Self {
        self.items
            .extend(items.into_iter().map(ToolbarGroupEntry::Item));
        self
    }

    /// Inserts a subtle vertical separator hairline between coupled buttons inside the capsule.
    pub fn separator(mut self) -> Self {
        self.items.push(ToolbarGroupEntry::Separator);
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Sets an explicit capsule height in DIPs (e.g. `28.0 DIP` to match circular toolbar islands).
    pub fn height(mut self, height_dip: f32) -> Self {
        if height_dip.is_finite() && height_dip >= 20.0 {
            self.height_override = Some(height_dip);
        }
        self
    }

    /// Matches the `28.0 DIP` WWDC25 circular toolbar island height (`TOOLBAR_ISLAND_SIZE_DIP`).
    pub fn island_height(mut self) -> Self {
        self.height_override = Some(TOOLBAR_ISLAND_SIZE_DIP);
        self
    }

    /// Enables or disables the floating Liquid Glass capsule backdrop around the group.
    pub fn glass(mut self, glass: bool) -> Self {
        self.glass = glass;
        self
    }

    /// Reflects parent window active state (`SmallInactive` zero-refraction matte when inactive).
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        // Official `647:1886` (`T1-P1-04`): Medium/Compact = `24.0pt` (`pad = 2.0`),
        // Island = `28.0pt` (`pad = 2.0`), Unified/XL = `36.0pt` (`pad = 4.0`).
        let h = self.height_override.unwrap_or(if self.compact {
            TOOLBAR_BUTTON_SIZE_DIP
        } else {
            TOOLBAR_BUTTON_SIZE_XL_DIP
        });
        let px = if h <= TOOLBAR_ISLAND_SIZE_DIP + 0.5 {
            2.0
        } else {
            4.0
        };
        let sep_h = if h <= 30.0 { 14.0 } else { 18.0 };
        let sep_color = if theme.dark {
            Color::WHITE.alpha(0.16)
        } else {
            Color::BLACK.alpha(0.12)
        };
        let hairline = theme.hairline_dip();
        let built_items = self.items.into_iter().map(|entry| match entry {
            ToolbarGroupEntry::Item(el_item) => el_item,
            ToolbarGroupEntry::Separator => row()
                .size(3.0, sep_h)
                .px(1.0)
                .center()
                .a11y_hidden()
                .child(el().size(hairline, sep_h).fill(sep_color)),
        });
        let gap = 2.0;
        let mut r = row()
            .h(h)
            .px(px)
            .gap(gap)
            .center_y()
            .no_window_drag()
            .children(built_items);
        if let Some(k) = self.key {
            r = r.key(k);
        }
        if !self.glass {
            return r;
        }
        if !self.window_active {
            // Official `Liquid Glass - Small Active=False` (`4363:8237..8250`).
            return apply_liquid_glass_with_spec(
                r,
                theme,
                GlassTier::SmallInactive,
                100.0,
                None,
                1.0,
            );
        }
        let glass = apply_liquid_glass_with_spec(
            r,
            theme,
            GlassTier::Small,
            CAPSULE_RADIUS_DIP,
            None,
            1.0,
        );
        if theme.reduce_transparency {
            glass
        } else {
            glass.box_shadow(Shadow::core_animation(
                0.0,
                8.0,
                7.5,
                Color::BLACK.alpha(if theme.dark { 0.08 } else { 0.04 }),
            ))
        }
    }
}

/// Composable macOS 27.0.2 Toolbar band supporting left-aligned `Window Titles/Window`
/// (`13pt Bold` without sidebar, `15pt Bold` with sidebar, `11pt Medium` subtitle & `— Edited`,
/// leading document icon) and Liquid Glass pill groups.
pub struct MacToolbar {
    key: String,
    leading: Vec<El>,
    center: Option<El>,
    title: Option<String>,
    subtitle: Option<String>,
    document_icon: Option<&'static Icon>,
    edited: bool,
    with_sidebar: bool,
    window_active: bool,
    trailing: Vec<El>,
    height: f32,
    leading_inset: f32,
    trailing_inset: f32,
    drag_window: bool,
    compact: bool,
}

impl Default for MacToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl MacToolbar {
    pub fn new() -> Self {
        Self {
            key: "mac-toolbar".into(),
            leading: Vec::new(),
            center: None,
            title: None,
            subtitle: None,
            document_icon: None,
            edited: false,
            with_sidebar: false,
            window_active: true,
            trailing: Vec::new(),
            height: WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP,
            leading_inset: 0.0,
            trailing_inset: 0.0,
            drag_window: true,
            compact: false,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading.push(el);
        self
    }

    pub fn leading_group(mut self, group: MacToolbarGroup, theme: &MacTheme) -> Self {
        self.leading.push(group.compact(self.compact).build(theme));
        self
    }

    pub fn center(mut self, el: El) -> Self {
        self.center = Some(el);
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

    /// Optional leading `15pt` document symbol before the window title (`4358:16748`, `T1-P1-03`).
    pub fn document_icon(mut self, glyph: &'static Icon) -> Self {
        self.document_icon = Some(glyph);
        self
    }

    /// Displays macOS `— Edited` (`11pt Medium`, `#999999`) inline after the window title (`T1-P1-03`).
    pub fn edited(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    /// Enables `With Sidebar = True` title sizing (`15pt Bold` vs `13pt Bold`, `4358:16749`).
    pub fn with_sidebar(mut self, with_sidebar: bool) -> Self {
        self.with_sidebar = with_sidebar;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing.push(el);
        self
    }

    pub fn trailing_group(mut self, group: MacToolbarGroup, theme: &MacTheme) -> Self {
        self.trailing.push(group.compact(self.compact).build(theme));
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height.max(24.0);
        self
    }

    pub fn leading_inset(mut self, inset: f32) -> Self {
        self.leading_inset = inset.max(0.0);
        self
    }

    pub fn trailing_inset(mut self, inset: f32) -> Self {
        self.trailing_inset = inset.max(0.0);
        self
    }

    pub fn drag_window(mut self, drag: bool) -> Self {
        self.drag_window = drag;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let base_pad = if self.height >= WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP {
            18.0
        } else {
            8.0
        };
        let pl = base_pad + self.leading_inset;
        let pr = 8.0 + self.trailing_inset;
        let mut band = row()
            .key(self.key.clone())
            .role("toolbar")
            .w_full()
            .h(self.height)
            .pl(pl)
            .pr(pr)
            .gap(10.0)
            .center_y();
        if self.drag_window {
            band = band.window_drag();
        }

        // Official `Window Titles/Window` (`4358:16748`, `T1-P1-03`):
        // - Left-aligned (`items_start()`), NOT centered!
        // - `With Sidebar=True`: `15pt Bold (700) lh=15`; `With Sidebar=False`: `13pt Bold (700) lh=15`.
        // - `Subtitle` & `— Edited`: `11pt Medium (510) lh=13`, `#999999` (or `label_secondary` IC).
        let title_ink = if self.window_active {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let sub_ink = if theme.high_contrast {
            palette.label_secondary
        } else {
            srgb_hex(0x999999, if self.window_active { 1.0 } else { 0.70 })
        };

        if let Some(custom_center) = self.center {
            return band
                .child(
                    row()
                        .key(format!("{}-leading", self.key))
                        .grow(1.0)
                        .justify_start()
                        .gap(TOOLBAR_ISLAND_GAP_DIP)
                        .center_y()
                        .children(self.leading),
                )
                .child(
                    row()
                        .key(format!("{}-center", self.key))
                        .shrink()
                        .min_w(0.0)
                        .px(8.0)
                        .center()
                        .child(custom_center),
                )
                .child(
                    row()
                        .key(format!("{}-trailing", self.key))
                        .grow(1.0)
                        .justify_end()
                        .gap(TOOLBAR_ISLAND_GAP_DIP)
                        .center_y()
                        .children(self.trailing),
                );
        }

        let title_block = self.title.map(|title| {
            let title_pt = if self.with_sidebar { 15.0 } else { 13.0 };
            let title_style = TextStyle::new(title_pt, FONT_WEIGHT_BOLD).lh(15.0);
            let sub_style = TextStyle::new(11.0, FONT_WEIGHT_MEDIUM).lh(13.0);

            let mut title_line = row().center_y().gap(3.0).shrink().min_w(0.0).child(
                text(title)
                    .font(title_style)
                    .color(title_ink)
                    .truncate()
                    .shrink(),
            );
            if self.edited {
                title_line = title_line.child(
                    text(theme.tr("— Edited", "— 已编辑"))
                        .font(sub_style)
                        .color(sub_ink),
                );
            }

            let mut stack = col().items_start().shrink().min_w(0.0).gap(2.0).child(title_line);
            if let Some(sub) = self.subtitle {
                stack = stack.child(
                    text(sub)
                        .font(sub_style)
                        .color(sub_ink)
                        .truncate()
                        .shrink(),
                );
            }

            let mut cluster = row()
                .key(format!("{}-center", self.key))
                .items_center()
                .gap(3.0)
                .shrink()
                .min_w(0.0);
            if let Some(doc_ic) = self.document_icon {
                cluster = cluster.child(icon(doc_ic, 15.0).color(title_ink).a11y_hidden());
            }
            cluster.child(stack)
        });

        let mut leading_cluster = row()
            .key(format!("{}-leading", self.key))
            .gap(TOOLBAR_ISLAND_GAP_DIP)
            .center_y()
            .shrink()
            .min_w(0.0)
            .children(self.leading);
        if let Some(tb) = title_block {
            leading_cluster = leading_cluster.child(tb);
        }

        band.child(leading_cluster)
            .child(el().grow(1.0).a11y_hidden())
            .child(
                row()
                    .key(format!("{}-trailing", self.key))
                    .gap(TOOLBAR_ISLAND_GAP_DIP)
                    .center_y()
                    .children(self.trailing),
            )
    }
}

/// Official macOS 27.0.2 Window Chrome header/toolbar geometry configurations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowChromeConfig {
    /// Standard title bar (`31.0 DIP` with title, `30.0 DIP` untitled, or `52.0 DIP` when paired
    /// with a sidebar per `4363:18448`).
    Default { show_title: bool },
    /// Unified compact toolbar (`40.0 DIP`, or `46.0 DIP` when paired with a sidebar).
    UnifiedCompactToolbar,
    /// Unified spacious Liquid Glass toolbar (`52.0 DIP`).
    UnifiedToolbar,
    /// Two-tier expanded header: `31.0 DIP` title bar above a `44.0 DIP` toolbar (`75.0 DIP` total).
    ExpandedToolbar,
}

impl Default for WindowChromeConfig {
    fn default() -> Self {
        Self::Default { show_title: true }
    }
}

impl WindowChromeConfig {
    /// Returns `(top_bar_height_dip, optional_secondary_toolbar_height_dip)`.
    #[inline]
    pub const fn bar_heights_dip(self, has_sidebar: bool) -> (f32, Option<f32>) {
        match self {
            Self::Default { show_title } => (
                if show_title && has_sidebar {
                    // Official `Default + Title + Sidebar` (`4363:18448`, `T1-P1-03`): `52pt` right bar
                    // aligned cleanly with the `52pt` sidebar traffic-light header.
                    WINDOW_TOOLBAR_UNIFIED_H_DIP
                } else if show_title {
                    WINDOW_TITLEBAR_DEFAULT_H_DIP
                } else {
                    WINDOW_TITLEBAR_NO_TITLE_H_DIP
                },
                None,
            ),
            Self::UnifiedCompactToolbar => (
                if has_sidebar {
                    WINDOW_TOOLBAR_UNIFIED_COMPACT_SIDEBAR_H_DIP
                } else {
                    WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP
                },
                None,
            ),
            Self::UnifiedToolbar => (WINDOW_TOOLBAR_UNIFIED_H_DIP, None),
            Self::ExpandedToolbar => (
                WINDOW_TOOLBAR_EXPANDED_TITLE_H_DIP,
                Some(WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP),
            ),
        }
    }

    /// Total vertical header height in DIPs (`30`, `31`, `40`, `46`, `52`, or `75`).
    #[inline]
    pub const fn total_header_height_dip(self, has_sidebar: bool) -> f32 {
        let (top, sub) = self.bar_heights_dip(has_sidebar);
        match sub {
            Some(extra) => top + extra,
            None => top,
        }
    }
}

/// macOS 27.0.2 Window Chrome (`r = 16pt` continuous squircle, official `WindowActive` /
/// `WindowInactive` `r=54+1` / `r=21+1` shadow, Dark `1pt #FFF@0.20` / Light zero white inner
/// stroke, `Scroll Edge Effect - Hard` header blur, left-aligned `13/15pt Bold` title + subtitle /
/// `— Edited` / document icon, and optional sidebar + collapse toggle slot).
pub struct MacWindowChrome {
    key: String,
    config: WindowChromeConfig,
    title: Option<String>,
    subtitle: Option<String>,
    document_icon: Option<&'static Icon>,
    edited: bool,
    show_title_override: Option<bool>,
    scroll_edge_hard: Option<bool>,
    window_active: bool,
    traffic_lights: Option<MacTrafficLights>,
    hide_traffic_lights: bool,
    sidebar: Option<El>,
    sidebar_toggle: Option<El>,
    toolbar: Option<MacToolbar>,
    toolbar_leading: Vec<El>,
    toolbar_center: Option<El>,
    toolbar_trailing: Vec<El>,
    content: Option<El>,
    width: Option<f32>,
    height: Option<f32>,
    shadow_margin: Option<f32>,
}

impl MacWindowChrome {
    pub fn new(config: WindowChromeConfig) -> Self {
        Self {
            key: "mac-window".into(),
            config,
            title: None,
            subtitle: None,
            document_icon: None,
            edited: false,
            show_title_override: None,
            scroll_edge_hard: None,
            window_active: true,
            traffic_lights: None,
            hide_traffic_lights: false,
            sidebar: None,
            sidebar_toggle: None,
            toolbar: None,
            toolbar_leading: Vec::new(),
            toolbar_center: None,
            toolbar_trailing: Vec::new(),
            content: None,
            width: None,
            height: None,
            shadow_margin: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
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

    /// Optional leading `15pt` document symbol before the window title (`4358:16748`).
    pub fn document_icon(mut self, glyph: &'static Icon) -> Self {
        self.document_icon = Some(glyph);
        self
    }

    /// Shows `— Edited` (`11pt Medium`, `#999999`) inline beside the window title.
    pub fn edited(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    /// Controls whether the title is shown (also allows `ExpandedToolbar` without title `30+44=74pt`).
    pub fn show_title(mut self, show: bool) -> Self {
        self.show_title_override = Some(show);
        self
    }

    /// Explicitly enables or disables `Scroll Edge Effect - Hard` on the top window header band.
    pub fn scroll_edge_hard(mut self, enabled: bool) -> Self {
        self.scroll_edge_hard = Some(enabled);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn traffic_lights(mut self, lights: MacTrafficLights) -> Self {
        self.traffic_lights = Some(lights);
        self
    }

    pub fn hide_traffic_lights(mut self, hide: bool) -> Self {
        self.hide_traffic_lights = hide;
        self
    }

    /// Attaches a leading sidebar slot (e.g. built from `MacSidebar`).
    pub fn sidebar(mut self, sidebar: El) -> Self {
        self.sidebar = Some(sidebar);
        self
    }

    /// Optional sidebar collapse toggle button placed in the trailing slot of the sidebar's
    /// `Sidebars/Window Controls` bar (`4358:9901`, `T1-P1-07`).
    pub fn sidebar_toggle(mut self, toggle_el: El) -> Self {
        self.sidebar_toggle = Some(toggle_el);
        self
    }

    pub fn toolbar(mut self, toolbar: MacToolbar) -> Self {
        self.toolbar = Some(toolbar);
        self
    }

    pub fn toolbar_leading(mut self, el: El) -> Self {
        self.toolbar_leading.push(el);
        self
    }

    pub fn toolbar_center(mut self, el: El) -> Self {
        self.toolbar_center = Some(el);
        self
    }

    pub fn toolbar_trailing(mut self, el: El) -> Self {
        self.toolbar_trailing.push(el);
        self
    }

    pub fn content(mut self, content: El) -> Self {
        self.content = Some(content);
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(width.max(120.0));
        self.height = Some(height.max(80.0));
        self
    }

    /// Wraps the window frame inside `shadow_wrapper(margin, ...)` so isolated floating captures
    /// retain clean `Alpha == 0` outer edges.
    pub fn shadow_headroom(mut self, margin_dip: Option<f32>) -> Self {
        self.shadow_margin = margin_dip;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let has_sidebar = self.sidebar.is_some();
        let show_title = self.show_title_override.unwrap_or(
            !matches!(self.config, WindowChromeConfig::Default { show_title: false }),
        );
        let (mut top_h, secondary_h) = self.config.bar_heights_dip(has_sidebar);
        if matches!(self.config, WindowChromeConfig::ExpandedToolbar) && !show_title {
            top_h = WINDOW_TITLEBAR_NO_TITLE_H_DIP;
        }
        let compact = matches!(self.config, WindowChromeConfig::UnifiedCompactToolbar);

        let lights_el = if self.hide_traffic_lights {
            None
        } else {
            Some(
                self.traffic_lights
                    .unwrap_or_else(|| MacTrafficLights::new().window_active(self.window_active))
                    .build(theme),
            )
        };

        let mut main_col = col()
            .key(format!("{}-main", self.key))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h_full()
            .min_h(0.0);

        let lights_inset = if has_sidebar || self.hide_traffic_lights {
            0.0
        } else {
            TRAFFIC_LIGHTS_STANDARD_W_DIP + 16.0
        };

        let mut top_toolbar = self.toolbar;
        let mut toolbar_leading = self.toolbar_leading;
        let mut toolbar_center = self.toolbar_center;
        let mut toolbar_trailing = self.toolbar_trailing;

        let apply_title_meta = |mut bar: MacToolbar| {
            bar = bar
                .with_sidebar(has_sidebar)
                .window_active(self.window_active)
                .edited(self.edited);
            if let Some(doc_ic) = self.document_icon {
                bar = bar.document_icon(doc_ic);
            }
            bar
        };

        let top_bar = match self.config {
            WindowChromeConfig::Default { show_title: def_title } => {
                let mut bar = apply_title_meta(
                    top_toolbar
                        .take()
                        .unwrap_or_default()
                        .key(format!("{}-titlebar", self.key))
                        .height(top_h)
                        .leading_inset(lights_inset)
                        .compact(!has_sidebar),
                );
                if def_title && show_title && bar.title.is_none() && bar.center.is_none() {
                    if let Some(ref t) = self.title {
                        bar = bar.title(t.clone());
                    }
                    if let Some(ref sub) = self.subtitle {
                        bar = bar.subtitle(sub.clone());
                    }
                }
                for item in std::mem::take(&mut toolbar_leading) {
                    bar = bar.leading(item);
                }
                if let Some(c) = toolbar_center.take() {
                    bar = bar.center(c);
                }
                for item in std::mem::take(&mut toolbar_trailing) {
                    bar = bar.trailing(item);
                }
                bar.build(theme)
            }
            WindowChromeConfig::UnifiedCompactToolbar | WindowChromeConfig::UnifiedToolbar => {
                let mut bar = apply_title_meta(
                    top_toolbar
                        .take()
                        .unwrap_or_default()
                        .key(format!("{}-unified-toolbar", self.key))
                        .height(top_h)
                        .leading_inset(lights_inset)
                        .compact(compact),
                );
                if show_title && bar.title.is_none() && bar.center.is_none() {
                    if let Some(ref t) = self.title {
                        bar = bar.title(t.clone());
                    }
                    if let Some(ref sub) = self.subtitle {
                        bar = bar.subtitle(sub.clone());
                    }
                }
                for item in std::mem::take(&mut toolbar_leading) {
                    bar = bar.leading(item);
                }
                if let Some(c) = toolbar_center.take() {
                    bar = bar.center(c);
                }
                for item in std::mem::take(&mut toolbar_trailing) {
                    bar = bar.trailing(item);
                }
                bar.build(theme)
            }
            WindowChromeConfig::ExpandedToolbar => {
                let mut bar = apply_title_meta(
                    MacToolbar::new()
                        .key(format!("{}-expanded-titlebar", self.key))
                        .height(top_h)
                        .leading_inset(lights_inset)
                        .compact(true),
                );
                if show_title {
                    if let Some(ref t) = self.title {
                        bar = bar.title(t.clone());
                    }
                    if let Some(ref sub) = self.subtitle {
                        bar = bar.subtitle(sub.clone());
                    }
                }
                bar.build(theme)
            }
        };

        // Official `Windows - Composed` (`T1-P2-04`): top-bar bottom `Scroll Edge Effect - Hard`
        // spanning `32pt` (Default), `40/46/52pt` (Unified), or the combined `75pt` Expanded bar.
        let mut header_band = col()
            .key(format!("{}-header-band", self.key))
            .w_full()
            .child(top_bar);

        if let Some(sub_h) = secondary_h {
            let mut second_bar = top_toolbar
                .unwrap_or_default()
                .key(format!("{}-expanded-toolbar", self.key))
                .height(sub_h)
                .window_active(self.window_active)
                .compact(false);
            for item in toolbar_leading {
                second_bar = second_bar.leading(item);
            }
            if let Some(c) = toolbar_center {
                second_bar = second_bar.center(c);
            }
            for item in toolbar_trailing {
                second_bar = second_bar.trailing(item);
            }
            header_band = header_band.child(second_bar.build(theme));
        }

        let use_hard_edge = self.scroll_edge_hard.unwrap_or(show_title);
        if use_hard_edge {
            header_band = apply_scroll_edge_hard(header_band, true, theme);
        } else {
            let hairline = theme.hairline_dip();
            let header_divider = if theme.dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::BLACK.alpha(0.05)
            };
            header_band = header_band.border_sides([0.0, 0.0, hairline, 0.0], header_divider);
        }

        main_col = main_col.child(header_band);
        if let Some(content) = self.content {
            main_col = main_col.child(
                col()
                    .key(format!("{}-content", self.key))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(content),
            );
        } else {
            main_col = main_col.child(el().w_full().grow(1.0));
        }

        let inner_body = if let Some(sidebar) = self.sidebar {
            row()
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(sidebar)
                .child(main_col)
        } else {
            main_col
        };

        let mut shell = el()
            .key(format!("{}-clip", self.key))
            .w_full()
            .h_full()
            .radius(WINDOW_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(WINDOW_CORNER_RADIUS_DIP)
            .child(inner_body);

        if let Some(lights) = lights_el {
            // Official `Sidebars/Window Controls` (`4358:9901`, `T1-P1-07`):
            // Compact sidebar = `12pt` left inset; Default/Unified sidebar = `19pt` left inset;
            // no-sidebar = `16pt` left inset.
            let lights_x = if has_sidebar {
                if compact { 12.0 } else { 19.0 }
            } else {
                16.0
            };
            let lights_y = ((top_h - TRAFFIC_LIGHTS_STANDARD_H_DIP) * 0.5).max(6.0);
            let mut lights_bar = row()
                .key(format!("{}-lights-anchor", self.key))
                .absolute(lights_x, lights_y)
                .gap(8.0)
                .center_y()
                .child(lights);
            if let Some(toggle) = self.sidebar_toggle {
                lights_bar = lights_bar.child(toggle);
            }
            shell = shell.child(lights_bar);
        }

        // Official `Window BG` (`683:16442`, `T1-P0-07`):
        // - Dark (`683:16443` / `4376:59033`): uniform `1.0pt` INSIDE `#FFFFFF@0.20`.
        // - Light (`585:3372` / `4376:59034`): ZERO white inner border! (Accessible border only
        //   under `high_contrast || reduce_transparency`).
        let mut frame = el()
            .key(self.key)
            .radius(WINDOW_CORNER_RADIUS_DIP)
            .continuous_corners()
            .fill(theme.window_bg())
            .child(shell);

        if theme.dark {
            let stroke_a = if theme.high_contrast { 0.36 } else { 0.20 };
            frame = frame.border(1.0, Color::WHITE.alpha(stroke_a));
        } else if theme.high_contrast || theme.reduce_transparency {
            frame = frame.border(
                theme.hairline_dip(),
                Color::BLACK.alpha(if theme.high_contrast { 0.30 } else { 0.16 }),
            );
        }

        if let Some(w) = self.width {
            frame = frame.w(w);
        } else {
            frame = frame.w_full();
        }
        if let Some(h) = self.height {
            frame = frame.h(h);
        } else {
            frame = frame.h_full();
        }

        // Official `Window BG` elevation (`T1-P0-07`):
        // Active = `WindowActive` (`(0,18) r=54 #000@0.57/0.30` + `(0,0) r=1 #000@0.80`),
        // Inactive = `WindowInactive` (`(0,7) r=21 #000@0.35/0.20` + `(0,0) r=1 #000@0.80`).
        let elevation = if self.window_active {
            ShadowElevation::WindowActive
        } else {
            ShadowElevation::WindowInactive
        };
        let shadowed = apply_elevation_shadow_level(frame, theme, elevation);
        match self.shadow_margin {
            Some(margin) => shadow_wrapper(margin, shadowed),
            None => shadowed,
        }
    }
}

/// One icon tab inside [`MacUtilityPanelTabBar`].
pub struct MacUtilityPanelTab {
    pub key: String,
    pub glyph: &'static Icon,
    pub label: String,
    pub selected: bool,
    pub disabled: bool,
    actions: Vec<Apply>,
}

impl MacUtilityPanelTab {
    pub fn new(
        key: impl Into<String>,
        glyph: &'static Icon,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            glyph,
            label: label.into(),
            selected: false,
            disabled: false,
            actions: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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
}

/// macOS 27.0.2 Utility Panel Tab Bar (`204:9979`: `220×30`, 5 × `44×30` icon tabs with `24×24`
/// icons and `r = 9.0pt` `Liquid Glass - Small` selected pill `4358:16980`).
pub struct MacUtilityPanelTabBar {
    key: String,
    width: f32,
    window_active: bool,
    tabs: Vec<MacUtilityPanelTab>,
}

impl Default for MacUtilityPanelTabBar {
    fn default() -> Self {
        Self::new()
    }
}

impl MacUtilityPanelTabBar {
    pub fn new() -> Self {
        Self {
            key: "utility-tab-bar".into(),
            width: UTILITY_TAB_BAR_W_DIP,
            window_active: true,
            tabs: Vec::new(),
        }
    }

    /// Creates the official 5-tab `Utility Panel Tab Bar` (`204:9979`, `5 × 44 = 220pt`) with
    /// `selected_index` active.
    pub fn five_default_tabs(selected_index: usize) -> Self {
        let presets: [(&str, &'static Icon, &str); 5] = [
            ("util-tab-0", &MacIcon::DOC, "File"),
            ("util-tab-1", &MacIcon::INFO_CIRCLE, "Quick Help"),
            ("util-tab-2", &MacIcon::SLIDERS_HORIZONTAL, "Attributes"),
            ("util-tab-3", &MacIcon::SIDEBAR_LEFT, "Size"),
            ("util-tab-4", &MacIcon::GEAR, "Connections"),
        ];
        let mut bar = Self::new();
        for (i, (k, ic, lbl)) in presets.into_iter().enumerate() {
            bar = bar.tab(MacUtilityPanelTab::new(k, ic, lbl).selected(i == selected_index));
        }
        bar
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(UTILITY_TAB_CHIP_W_DIP);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn tab(mut self, tab: MacUtilityPanelTab) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn tabs(mut self, tabs: impl IntoIterator<Item = MacUtilityPanelTab>) -> Self {
        self.tabs.extend(tabs);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let accent = theme.accent_color();
        // Native macOS flat inspector tab bar (Module 1.2):
        // Zero outer glass container wrapping all 5 tabs — 5 independent `28×24 DIP` icon toggle
        // items where ONLY the active tab renders a `6 DIP` rounded light-gray / accent chip.
        let chip_radius = UTILITY_TAB_CHIP_RADIUS_DIP;
        let active_chip_fill = if !self.window_active {
            if theme.dark {
                Color::WHITE.alpha(0.08)
            } else {
                Color::BLACK.alpha(0.05)
            }
        } else if theme.high_contrast {
            accent.alpha(if theme.dark { 0.28 } else { 0.20 })
        } else if theme.dark {
            Color::WHITE.alpha(0.14)
        } else {
            Color::BLACK.alpha(0.08)
        };

        let mut bar = row()
            .key(self.key)
            .role("tablist")
            .w(self.width)
            .h(UTILITY_TAB_BAR_H_DIP)
            .gap(10.0)
            .center_y()
            .justify_center()
            .no_window_drag();

        for tab in self.tabs {
            let fg = if tab.disabled {
                palette.label_tertiary
            } else if tab.selected && self.window_active {
                accent
            } else {
                palette.label_secondary
            };
            let mut item = row()
                .key(tab.key)
                .role("tab")
                .label(tab.label)
                .size(UTILITY_TAB_CHIP_W_DIP, UTILITY_TAB_CHIP_H_DIP)
                .center()
                .radius(chip_radius)
                .continuous_corners()
                .focus_selected(tab.selected)
                .child(icon(tab.glyph, UTILITY_TAB_ICON_SIZE_DIP).color(fg).a11y_hidden());

            if tab.selected {
                item = item.fill(active_chip_fill);
            }
            if !tab.disabled && !tab.actions.is_empty() {
                if !tab.selected {
                    item = item.hover(palette.fill_quaternary);
                }
                item = item.hit();
                for act in tab.actions {
                    item = act(item);
                }
            } else if tab.disabled {
                item = item.dim(0.6);
            }
            bar = bar.child(item);
        }

        bar
    }
}

/// macOS 27.0.2 Utility Panel (`4374:54811`, `T1-P0-08`, `T1-P2-03`):
/// - Opaque `Window Background` (`#1E1E1E` Dark / `#FFFFFF` Light — NOT translucent `Thick`!),
/// - `r = 15.0pt`, `ShadowElevation::UtilityPanel` (`(0, 5) r=20 #000@0.30`),
/// - `18.0pt` title bar with `13pt Bold` centered title + Dark-aware `44×10` Utility traffic lights,
/// - Optional [`MacUtilityPanelTabBar`] (`220×30`, 5 × `24×24` tabs, `r=9` `Liquid Glass - Small`).
pub struct MacUtilityPanel {
    key: String,
    title: String,
    title_icon: Option<&'static Icon>,
    window_active: bool,
    traffic_lights: Option<MacTrafficLights>,
    tab_bar: Option<El>,
    content: Option<El>,
    width: f32,
    height: Option<f32>,
    shadow_margin: Option<f32>,
}

impl MacUtilityPanel {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: "mac-utility-panel".into(),
            title: title.into(),
            title_icon: None,
            window_active: true,
            traffic_lights: None,
            tab_bar: None,
            content: None,
            width: 300.0,
            height: None,
            shadow_margin: None,
        }
    }

    /// Optional leading vector icon next to the centered Utility Panel title (`13pt`, `label_primary`).
    pub fn title_icon(mut self, icon: &'static Icon) -> Self {
        self.title_icon = Some(icon);
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn traffic_lights(mut self, lights: MacTrafficLights) -> Self {
        self.traffic_lights = Some(lights);
        self
    }

    pub fn tab_bar(mut self, bar: MacUtilityPanelTabBar, theme: &MacTheme) -> Self {
        self.tab_bar = Some(bar.window_active(self.window_active).build(theme));
        self
    }

    pub fn tab_bar_el(mut self, el: El) -> Self {
        self.tab_bar = Some(el);
        self
    }

    pub fn content(mut self, el: El) -> Self {
        self.content = Some(el);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(160.0);
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width.max(160.0);
        self.height = Some(height.max(80.0));
        self
    }

    pub fn shadow_headroom(mut self, margin_dip: Option<f32>) -> Self {
        self.shadow_margin = margin_dip;
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let hairline = theme.hairline_dip();
        // Anchors Dark mode to Dark Active `Window Controls/Utility` (`4365:36405`, fixing `T1-P2-03`).
        let lights = self
            .traffic_lights
            .unwrap_or_else(|| {
                MacTrafficLights::new()
                    .size(TrafficLightSize::Utility)
                    .window_active(self.window_active)
            })
            .build(theme);

        // Official `Window Titles/Utility Panel` (`650:5930`, `T1-P0-08`):
        // `gap = 3.0`, `13pt Bold` icon (`label_primary`) + `13pt Bold` title (`label_primary`).
        let title_ink = if self.window_active {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let mut title_cluster = row().center_y().gap(3.0);
        if let Some(ti) = self.title_icon {
            title_cluster = title_cluster.child(icon(ti, 13.0).color(title_ink).a11y_hidden());
        }
        title_cluster = title_cluster.child(
            text(self.title)
                .font(MacTypography::single_line(MacTextRole::Headline, false))
                .color(title_ink)
                .truncate(),
        );

        // Official `Title Bar` (`4374:54814` / `4363:18663`, `T1-P0-08`): exact `18.0pt` height,
        // `pad = [0, 5, 0, 5]`, left `44×10` utility lights, centered `13pt Bold` title.
        let title_bar = row()
            .key(format!("{}-titlebar", self.key))
            .w_full()
            .h(UTILITY_PANEL_TITLEBAR_H_DIP)
            .px(5.0)
            .center_y()
            .window_drag()
            .child(
                row()
                    .key(format!("{}-title-center", self.key))
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .center()
                    .px(52.0)
                    .child(title_cluster),
            )
            .child(lights);

        // Native flat inspector header (`Module 1.2`): zero outer glass pill around the 5 tabs,
        // terminated by a crisp `1px, alpha 0.08` bottom divider hairline.
        let divider = if theme.high_contrast {
            if theme.dark {
                Color::WHITE.alpha(0.24)
            } else {
                Color::BLACK.alpha(0.20)
            }
        } else if theme.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.08)
        };
        let mut header_frame = col()
            .key(format!("{}-header", self.key))
            .w_full()
            .pt(7.0)
            .px(7.0)
            .pb(4.0)
            .gap(4.0)
            .border_sides([0.0, 0.0, hairline, 0.0], divider)
            .child(title_bar);

        if let Some(tab_bar) = self.tab_bar {
            header_frame = header_frame.child(row().w_full().center().child(tab_bar));
        }

        let mut inner = col()
            .w_full()
            .h_full()
            .radius(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .child(header_frame);

        if let Some(content) = self.content {
            inner = inner.child(
                col()
                    .key(format!("{}-content", self.key))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(12.0)
                    .child(content),
            );
        }

        // Official `Utility Panel` (`4374:54812` / `585:3375`, `T1-P0-08`):
        // OPAQUE `Window Background` (NOT translucent `MaterialThickness::Thick`), zero blur,
        // zero stroke in normal mode, `ShadowElevation::UtilityPanel` (`(0, 5) r=20 #000@0.30`).
        // Keep `.clip_rounded` strictly on `inner` so outer elevation shadow stays unclipped.
        let mut panel = el()
            .key(self.key)
            .w(self.width)
            .radius(UTILITY_PANEL_CORNER_RADIUS_DIP)
            .continuous_corners()
            .fill(theme.window_bg())
            .child(inner);
        if let Some(h) = self.height {
            panel = panel.h(h);
        }
        if theme.high_contrast {
            let hc_border = if theme.dark {
                Color::WHITE.alpha(0.32)
            } else {
                Color::BLACK.alpha(0.28)
            };
            panel = panel.border(hairline, hc_border);
        }

        let shadowed = apply_elevation_shadow_level(panel, theme, ShadowElevation::UtilityPanel);
        match self.shadow_margin {
            Some(margin) => shadow_wrapper(margin, shadowed),
            None => shadowed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::sidebar::{MacSidebar, MacSidebarItem};
    use rune::{Cx, Env, Runtime};

    #[test]
    fn window_configs_traffic_lights_and_utility_panel_match_macos27_metrics() {
        assert_eq!(TrafficLightSize::Standard.frame_dip(), (68.0, 14.0));
        assert_eq!(TrafficLightSize::Standard.gap_dip(), 9.0);
        assert_eq!(TrafficLightSize::Standard.trailing_pad_dip(), 8.0);
        assert_eq!(TrafficLightSize::Utility.frame_dip(), (44.0, 10.0));
        assert_eq!(TrafficLightSize::Utility.gap_dip(), 7.0);
        assert_eq!(TrafficLightSize::Utility.trailing_pad_dip(), 0.0);

        // Separate Light/Dark gem tones (`T1-P0-06`).
        assert_eq!(
            MacTrafficLights::official_gem_hexes(false, true),
            (0xFA9891, 0xFFDA66, 0xADE392)
        );
        assert_eq!(
            MacTrafficLights::official_gem_hexes(true, true),
            (0xF06E6A, 0xFFCD30, 0x58C73B)
        );
        assert_eq!(
            MacTrafficLights::official_gem_hexes(true, false),
            (0x3A3A3A, 0x3A3A3A, 0x3A3A3A)
        );

        // Bar heights including `Default + Title + Sidebar = 52pt` (`T1-P1-03`).
        assert_eq!(
            WindowChromeConfig::Default { show_title: true }.total_header_height_dip(false),
            31.0
        );
        assert_eq!(
            WindowChromeConfig::Default { show_title: true }.total_header_height_dip(true),
            52.0
        );
        assert_eq!(
            WindowChromeConfig::Default { show_title: false }.total_header_height_dip(false),
            30.0
        );
        assert_eq!(
            WindowChromeConfig::UnifiedCompactToolbar.total_header_height_dip(false),
            40.0
        );
        assert_eq!(
            WindowChromeConfig::UnifiedCompactToolbar.total_header_height_dip(true),
            46.0
        );
        assert_eq!(
            WindowChromeConfig::UnifiedToolbar.total_header_height_dip(false),
            52.0
        );
        assert_eq!(
            WindowChromeConfig::ExpandedToolbar.total_header_height_dip(false),
            75.0
        );

        struct State {
            closed: usize,
            active_tab: usize,
        }

        fn view(s: &State, _: &mut Cx<State>) -> El {
            let theme = MacTheme::dark();
            let sidebar = MacSidebar::new()
                .top_inset(46.0)
                .item(MacSidebarItem::new("home", "Home").icon(&MacIcon::STAR).selected(true))
                .build(&theme);

            let win = MacWindowChrome::new(WindowChromeConfig::UnifiedCompactToolbar)
                .key("demo-win")
                .title("Inspector")
                .document_icon(&MacIcon::DOC)
                .edited(true)
                .traffic_lights(
                    MacTrafficLights::new()
                        .key("win-lights")
                        .on_close(|st: &mut State, _| st.closed += 1),
                )
                .sidebar(sidebar)
                .toolbar_trailing(
                    MacToolbarGroup::new()
                        .key("tb-group-compact")
                        .compact(true)
                        .item(mac_toolbar_glass_button(
                            "tb-share",
                            &MacIcon::SHARE,
                            "Share",
                            false,
                            |_: &mut State, _| {},
                            &theme,
                        ))
                        .build(&theme),
                )
                .toolbar_trailing(
                    MacToolbarGroup::new()
                        .key("tb-group-xl")
                        .compact(false)
                        .item(mac_toolbar_glass_button(
                            "tb-gear",
                            &MacIcon::GEAR,
                            "Settings",
                            false,
                            |_: &mut State, _| {},
                            &theme,
                        ))
                        .build(&theme),
                )
                .content(text("Body"))
                .size(560.0, 280.0)
                .build(&theme);

            let tab_bar = MacUtilityPanelTabBar::new()
                .key("util-tabs")
                .tab(
                    MacUtilityPanelTab::new("tab-0", &MacIcon::SLIDERS_HORIZONTAL, "Controls")
                        .selected(s.active_tab == 0)
                        .on_press(|st: &mut State| st.active_tab = 0),
                )
                .tab(
                    MacUtilityPanelTab::new("tab-1", &MacIcon::GEAR, "Settings")
                        .selected(s.active_tab == 1)
                        .on_press(|st: &mut State| st.active_tab = 1),
                );

            let util = MacUtilityPanel::new("Inspector")
                .key("util-panel")
                .tab_bar(tab_bar, &theme)
                .content(text("Details"))
                .size(300.0, 160.0)
                .build(&theme);

            col().w(600.0).gap(12.0).child(win).child(util)
        }

        let mut rt = Runtime::new(
            State {
                closed: 0,
                active_tab: 0,
            },
            view,
            (600.0, 500.0),
            Env::new(true, 1.5),
        );
        rt.frame(0.0);

        // Traffic lights strip is `68×14` with Close flush at left edge (`pad = [0, 8, 0, 0]`).
        let (lights_rect, _) = rt.presented("win-lights").expect("traffic lights");
        let (close_rect, _) = rt.presented("win-lights-close").expect("close dot");
        assert!((lights_rect[2] - 68.0).abs() < 1e-3);
        assert!((lights_rect[3] - 14.0).abs() < 1e-3);
        assert!(
            (close_rect[0] - lights_rect[0]).abs() < 0.2,
            "close dot must sit flush at x=0 inside 68pt strip: close={close_rect:?}, strip={lights_rect:?}"
        );

        // ToolbarGroup heights: Compact = 24.0pt, XL = 36.0pt (`T1-P1-04`).
        let (tb_c, _) = rt.presented("tb-group-compact").expect("compact group");
        let (tb_xl, _) = rt.presented("tb-group-xl").expect("xl group");
        assert!((tb_c[3] - 24.0).abs() < 0.2, "got {tb_c:?}");
        assert!((tb_xl[3] - 36.0).abs() < 0.2, "got {tb_xl:?}");

        // Utility panel titlebar exact 18.0pt height (`T1-P0-08`).
        let (util_tb, _) = rt.presented("util-panel-titlebar").expect("utility titlebar");
        assert!((util_tb[3] - 18.0).abs() < 0.2, "got {util_tb:?}");

        // Hover traffic lights strip -> close glyph fades in to visible opacity.
        rt.pointer_move(lights_rect[0] + 6.0, lights_rect[1] + 6.0);
        rt.frame(0.5);
        let (_, glyph_opacity) = rt
            .presented("win-lights-close-glyph")
            .expect("close glyph");
        assert!(glyph_opacity >= 0.95);

        // Clicking close button dispatches `on_close`.
        let (cx, cy) = rt.find("win-lights-close").expect("close dot");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.6);
        assert_eq!(rt.state.closed, 1);

        // Utility tab bar metrics (`220x30`, item `44x30`) & switching.
        let (bar_rect, _) = rt.presented("util-tabs").expect("utility tab bar");
        assert!((bar_rect[2] - 220.0).abs() < 1e-3);
        assert!((bar_rect[3] - 30.0).abs() < 1e-3);
        let (t1x, t1y) = rt.find("tab-1").expect("tab 1");
        rt.pointer_down(t1x, t1y);
        rt.pointer_up(t1x, t1y);
        rt.frame(0.7);
        assert_eq!(rt.state.active_tab, 1);
    }

    #[test]
    fn traffic_lights_interaction_and_toolbar_native_helpers_build_cleanly() {
        // TrafficLightsInteractionState: group hover + ArmedOutside keeps glyphs visible.
        let mut st = TrafficLightsInteractionState::new();
        assert!(!st.glyphs_visible());
        st.on_button_down(TrafficLightButtonKind::Close, [7.0, 7.0]);
        assert!(st.glyphs_visible());
        assert!(st.is_button_pressed(TrafficLightButtonKind::Close));
        // Drag off close dot but stay inside 3-light group -> press un-arms, glyphs stay visible.
        assert_eq!(
            st.on_pointer_move([30.0, 7.0], false, true),
            PointerPhase::ArmedOutside
        );
        assert!(!st.is_button_pressed(TrafficLightButtonKind::Close));
        assert!(st.glyphs_visible());
        assert_eq!(st.on_pointer_up([30.0, 7.0], false, true), None);

        fn view(_: &(), _: &mut Cx<()>) -> El {
            let th = MacTheme::light();
            row()
                .gap(8.0)
                .child(MacToolbarSearch::new("tb-s-c", "").compact(true).focused(true).build(&th))
                .child(MacToolbarSearch::new("tb-s-xl", "Tahoe").compact(false).build(&th))
                .child(MacToolbarPopUp::new("tb-pop", "Sort").compact(true).build(&th))
                .child(
                    MacToolbarPullDown::new("tb-pull", &MacIcon::SHARE, "Share")
                        .compact(false)
                        .build(&th),
                )
                .child(mac_toolbar_separator(false, false, &th))
                .child(MacUtilityPanelTabBar::five_default_tabs(2).key("five-tabs").build(&th))
        }
        let mut rt = Runtime::new((), view, (800.0, 100.0), Env::new(false, 1.5));
        rt.frame(0.0);
        assert!((rt.presented("tb-s-c").expect("compact search").0[3] - 24.0).abs() < 0.2);
        assert!((rt.presented("tb-s-xl").expect("xl search").0[3] - 36.0).abs() < 0.2);
        assert!((rt.presented("tb-pop").expect("popup").0[3] - 24.0).abs() < 0.2);
        assert!((rt.presented("tb-pull").expect("pulldown").0[3] - 36.0).abs() < 0.2);
        assert!((rt.presented("five-tabs").expect("5 tabs").0[2] - 220.0).abs() < 0.2);
    }

    #[test]
    fn all_4_window_chrome_configs_and_inactive_utility_lights_render_cleanly() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let light = MacTheme::light();
            let dark_rt = MacTheme::dark()
                .with_reduce_transparency(true)
                .with_reduce_motion(true);
            let w0 = MacWindowChrome::new(WindowChromeConfig::Default { show_title: false })
                .key("win-default-notitle")
                .window_active(false)
                .size(280.0, 110.0)
                .build(&light);
            let w1 = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
                .key("win-default")
                .title("Document")
                .size(280.0, 110.0)
                .build(&light);
            let w2 = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
                .key("win-unified")
                .title("Unified")
                .subtitle("52pt bar")
                .size(280.0, 120.0)
                .build(&dark_rt);
            let w3 = MacWindowChrome::new(WindowChromeConfig::ExpandedToolbar)
                .key("win-expanded")
                .title("Expanded")
                .toolbar(
                    MacToolbar::new().leading_group(
                        MacToolbarGroup::new()
                            .item(text("Filter"))
                            .separator()
                            .item(text("Sort")),
                        &dark_rt,
                    ),
                )
                .size(280.0, 140.0)
                .build(&dark_rt);
            col().gap(8.0).child(w0).child(w1).child(w2).child(w3)
        }

        let mut rt = Runtime::new((), view, (320.0, 560.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!((rt.presented("win-default-notitle-titlebar").expect("30pt").0[3] - 30.0).abs() < 1e-3);
        assert!((rt.presented("win-default-titlebar").expect("31pt").0[3] - 31.0).abs() < 1e-3);
        assert!((rt.presented("win-unified-unified-toolbar").expect("52pt").0[3] - 52.0).abs() < 1e-3);
        assert!((rt.presented("win-expanded-expanded-titlebar").expect("31pt").0[3] - 31.0).abs() < 1e-3);
        assert!((rt.presented("win-expanded-expanded-toolbar").expect("44pt").0[3] - 44.0).abs() < 1e-3);
    }

    #[test]
    fn toolbar_title_never_overlaps_traffic_lights_or_trailing_controls() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let light = MacTheme::light();
            let dark = MacTheme::dark();
            let narrow = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
                .key("win-narrow-default")
                .title("Default 31pt")
                .size(240.0, 110.0)
                .build(&light);
            let unified = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
                .key("win-unified-sb")
                .title("Unified 52pt")
                .sidebar(el().key("sb").w(152.0).h_full())
                .toolbar_trailing(el().key("seg-pill").w(116.0).h(26.0))
                .size(380.0, 120.0)
                .build(&dark);
            col().gap(8.0).child(narrow).child(unified)
        }

        let mut rt = Runtime::new((), view, (400.0, 280.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let (lights, _) = rt
            .presented("win-narrow-default-lights-anchor")
            .expect("narrow lights");
        let (narrow_center, _) = rt
            .presented("win-narrow-default-titlebar-center")
            .expect("narrow title center");
        assert!(
            narrow_center[0] >= lights[0] + lights[2] - 0.5,
            "narrow title {:?} collided with traffic lights {:?}",
            narrow_center,
            lights
        );

        let (unified_center, _) = rt
            .presented("win-unified-sb-unified-toolbar-center")
            .expect("unified center");
        let (seg_pill, _) = rt.presented("seg-pill").expect("trailing pill");
        assert!(
            unified_center[0] >= 152.0,
            "unified title {:?} crossed into sidebar",
            unified_center
        );
        assert!(
            unified_center[0] + unified_center[2] <= seg_pill[0] + 0.5,
            "unified title {:?} collided with trailing control {:?}",
            unified_center,
            seg_pill
        );
    }

    #[test]
    fn semantic_toolbar_islands_and_flat_utility_tabs_match_module1_metrics() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let dark = MacTheme::dark();
            let win = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
                .key("island-win")
                .title("Tahoe Preview")
                .toolbar_leading(
                    MacToolbarGroup::new()
                        .key("nav-pair")
                        .island_height()
                        .item(mac_toolbar_group_button(
                            "nav-back",
                            &MacIcon::CHEVRON_LEFT,
                            "Back",
                            false,
                            |_: &mut (), _| {},
                            &dark,
                        ))
                        .separator()
                        .item(mac_toolbar_group_button(
                            "nav-fwd",
                            &MacIcon::CHEVRON_RIGHT,
                            "Forward",
                            false,
                            |_: &mut (), _| {},
                            &dark,
                        ))
                        .build(&dark),
                )
                .toolbar_trailing(mac_toolbar_island_button(
                    "isl-search",
                    &MacIcon::SEARCH,
                    "Search",
                    false,
                    true,
                    |_: &mut (), _| {},
                    &dark,
                ))
                .toolbar_trailing(mac_toolbar_island_button(
                    "isl-share",
                    &MacIcon::SHARE,
                    "Share",
                    false,
                    true,
                    |_: &mut (), _| {},
                    &dark,
                ))
                .size(520.0, 140.0)
                .build(&dark);

            let panel = MacUtilityPanel::new("Inspector")
                .key("flat-util")
                .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2).key("flat-tabs"), &dark)
                .size(260.0, 140.0)
                .build(&dark);

            col().gap(10.0).child(win).child(panel)
        }

        let mut rt = Runtime::new((), view, (560.0, 320.0), Env::new(true, 1.5));
        rt.frame(0.0);

        let (pair, _) = rt.presented("nav-pair").expect("coupled nav pair");
        assert!((pair[3] - 28.0).abs() < 0.2, "nav pair height={pair:?}");

        let (s_isl, _) = rt.presented("isl-search").expect("search island");
        let (sh_isl, _) = rt.presented("isl-share").expect("share island");
        assert!((s_isl[2] - 28.0).abs() < 0.2 && (s_isl[3] - 28.0).abs() < 0.2, "s_isl={s_isl:?}");
        assert!((sh_isl[2] - 28.0).abs() < 0.2 && (sh_isl[3] - 28.0).abs() < 0.2, "sh_isl={sh_isl:?}");
        let gap = sh_isl[0] - (s_isl[0] + s_isl[2]);
        assert!(
            (gap - 8.0).abs() < 0.5,
            "expected 8 DIP inter-island spacing, got {gap} (search={s_isl:?}, share={sh_isl:?})"
        );

        for i in 0..5 {
            let (t_rect, _) = rt
                .presented(&format!("util-tab-{i}"))
                .expect("utility tab item");
            assert!(
                (t_rect[2] - 28.0).abs() < 0.2 && (t_rect[3] - 24.0).abs() < 0.2,
                "utility tab {i} must be 28x24 DIP, got {t_rect:?}"
            );
        }
    }

    #[test]
    fn toolbar_island_button_isolated_icon_click_through_monotonic_release_under_200ms() {
        #[derive(Default)]
        struct IslandApp {
            clicks: u32,
        }

        fn view(_: &IslandApp, _: &mut Cx<IslandApp>) -> El {
            let dark = MacTheme::dark();
            el().size(120.0, 80.0).center().child(mac_toolbar_island_button(
                "tb-isl-test",
                &MacIcon::SUN,
                "Toggle Appearance",
                false,
                true,
                |s: &mut IslandApp, _| s.clicks += 1,
                &dark,
            ))
        }

        let mut rt = Runtime::new(IslandApp::default(), view, (120.0, 80.0), Env::new(true, 1.5));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let info = |rt: &Runtime<IslandApp>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element '{key}'"))
        };

        let rest = info(&rt, "tb-isl-test");
        let rest_ic = info(&rt, "tb-isl-test-icon");
        assert!(
            (rest.rect[2] - 28.0).abs() < 0.1 && (rest.rect[3] - 28.0).abs() < 0.1,
            "island must stay locked at 28x28: {:?}",
            rest.rect
        );
        assert!(
            (rest_ic.rect[2] - 16.0).abs() < 0.1 && (rest_ic.rect[3] - 16.0).abs() < 0.1,
            "island icon must stay fixed 16x16 DIP: {:?}",
            rest_ic.rect
        );
        assert!(
            ((rest_ic.rect[0] - rest.rect[0]) - 6.0).abs() < 0.2
                && ((rest_ic.rect[1] - rest.rect[1]) - 6.0).abs() < 0.2,
            "16x16 icon must sit at exact (+6, +6) DIP inside 28x28 island: btn={:?} icon={:?}",
            rest.rect,
            rest_ic.rect
        );

        let (cx, cy) = (rest.rect[0] + rest.rect[2] * 0.5, rest.rect[1] + rest.rect[3] * 0.5);
        let dt = 0.0166_f64;
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..6 {
            rt.frame(dt);
            let ic = info(&rt, "tb-isl-test-icon");
            assert!(
                (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
                "isolated icon sibling must remain resting during press hold: scale={} moving={}",
                ic.scale,
                ic.moving
            );
        }
        let held = info(&rt, "tb-isl-test");
        assert!(held.press > 0.3, "expected engaged press > 0.3, got {}", held.press);

        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert_eq!(
            rt.state.clicks, 1,
            "Sibling 1 icon overlay must pass clicks cleanly through to Sibling 0 glass disc"
        );

        let mut prev_press = info(&rt, "tb-isl-test").press;
        let mut prev_scale = info(&rt, "tb-isl-test").scale;
        let mut settled_ms: Option<f64> = None;

        for step in 1..=31 {
            rt.frame(dt);
            let e = info(&rt, "tb-isl-test");
            let ic = info(&rt, "tb-isl-test-icon");
            assert!(
                (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
                "step={step}: icon must stay resting throughout release: scale={} moving={}",
                ic.scale,
                ic.moving
            );
            assert!(
                e.press >= 0.0 && e.press <= prev_press + 1e-6,
                "step={step}: island e.press bounced ({prev_press} -> {})",
                e.press
            );
            assert!(
                e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
                "step={step}: island e.scale overshot or regressed ({prev_scale} -> {})",
                e.scale
            );
            if e.press == 0.0
                && (e.scale - 1.0).abs() < 1e-6
                && !e.moving
                && rt.wake_deadline().is_none()
                && settled_ms.is_none()
            {
                settled_ms = Some(step as f64 * dt * 1000.0);
            }
            prev_press = e.press;
            prev_scale = e.scale;
        }

        let ms = settled_ms.expect("mac_toolbar_island_button must settle within 500ms");
        assert!(
            ms <= 200.0,
            "mac_toolbar_island_button must settle within <= 200ms, got {ms:.1}ms"
        );
    }
}
