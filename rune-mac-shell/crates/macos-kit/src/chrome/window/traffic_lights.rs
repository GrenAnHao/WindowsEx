use rune::{Anim, Color, Curve, Easing, El, Icon, Shadow, Tx, el, icon, row};

use crate::icons::MacIcon;
use crate::interaction::{PointerEndOutcome, PointerPhase, PointerSession};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::{FigmaBlendMode, blend_srgb_over, srgb_hex};
use crate::tokens::sizes::{
    TRAFFIC_LIGHTS_STANDARD_GAP_DIP, TRAFFIC_LIGHTS_STANDARD_H_DIP,
    TRAFFIC_LIGHTS_STANDARD_W_DIP, TRAFFIC_LIGHTS_UTILITY_GAP_DIP, TRAFFIC_LIGHTS_UTILITY_H_DIP,
    TRAFFIC_LIGHTS_UTILITY_W_DIP,
};

type Apply = Box<dyn FnOnce(El) -> El>;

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

        let ctx = TrafficDotCtx {
            dot,
            glyph_sz,
            window_active: self.window_active,
            global_disabled: self.state == ControlState::Disabled,
            force_hover: matches!(self.state, ControlState::Hover | ControlState::Pressed),
            reveal_anim,
        };
        let zoom_glyph: &'static Icon = if self.option_alt_held {
            &MacIcon::PLUS
        } else {
            &TRAFFIC_ZOOM_FULLSCREEN
        };

        let close_btn = build_traffic_light_dot(
            TrafficDotSpec {
                key_prefix: &self.key,
                suffix: "close",
                a11y_name: theme.tr("Close", "关闭"),
                glyph: &MacIcon::XMARK,
                active_hex: close_hex,
                burn_hex: close_burn_hex,
                rim_hex: close_rim_hex,
                glyph_hex: 0x4D0000,
                enabled: self.close_enabled,
                action: self.on_close,
            },
            &ctx,
            theme,
        );
        let min_btn = build_traffic_light_dot(
            TrafficDotSpec {
                key_prefix: &self.key,
                suffix: "minimize",
                a11y_name: theme.tr("Minimize", "最小化"),
                glyph: &MacIcon::MINUS,
                active_hex: min_hex,
                burn_hex: min_burn_hex,
                rim_hex: min_rim_hex,
                glyph_hex: 0x995700,
                enabled: self.minimize_enabled,
                action: self.on_minimize,
            },
            &ctx,
            theme,
        );
        let zoom_btn = build_traffic_light_dot(
            TrafficDotSpec {
                key_prefix: &self.key,
                suffix: "zoom",
                a11y_name: theme.tr("Zoom", "缩放"),
                glyph: zoom_glyph,
                active_hex: zoom_hex,
                burn_hex: zoom_burn_hex,
                rim_hex: zoom_rim_hex,
                glyph_hex: 0x006500,
                enabled: self.zoom_enabled,
                action: self.on_zoom,
            },
            &ctx,
            theme,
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

struct TrafficDotCtx {
    dot: f32,
    glyph_sz: f32,
    window_active: bool,
    global_disabled: bool,
    force_hover: bool,
    reveal_anim: Anim,
}

struct TrafficDotSpec<'a> {
    key_prefix: &'a str,
    suffix: &'a str,
    a11y_name: &'a str,
    glyph: &'static Icon,
    active_hex: u32,
    burn_hex: u32,
    rim_hex: u32,
    glyph_hex: u32,
    enabled: bool,
    action: Option<Apply>,
}

fn apply_active_gem_shadows(el: El, dark: bool, rim_hex: u32) -> El {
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
        el.box_shadow(Shadow::core_animation(0.0, 1.5, 0.5, srgb_hex(rim_hex, 0.15)))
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
}

fn apply_inactive_gem_shadows(btn: El, dark: bool) -> El {
    if dark {
        // Dark Inactive (`4365:36385`): subtle top/bottom `#8C8C8C`/`#999999` inner bevels.
        btn.box_shadow(Shadow {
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
        })
    } else {
        // Light Inactive (`488:17657`): recessed concave ring (`#000@0.20` inner edge).
        btn.box_shadow(Shadow::core_animation(0.0, 1.5, 0.5, srgb_hex(0x6C7680, 0.04)))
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
            })
    }
}

fn build_traffic_light_dot(spec: TrafficDotSpec<'_>, ctx: &TrafficDotCtx, theme: &MacTheme) -> El {
    let dot_enabled = spec.enabled && !ctx.global_disabled;
    let active_gem = ctx.window_active && dot_enabled;

    // Light Active (`121:11896`) composites Figma's `LINEAR_BURN` inner depth over the
    // official pastel base (`#FA9891/#FFDA66/#ADE392`) so normal-blended inset shadows
    // match real macOS crimson/amber/emerald saturation.
    let active_fill = if theme.dark {
        srgb_hex(spec.active_hex, 1.0)
    } else {
        blend_srgb_over(
            srgb_hex(spec.active_hex, 1.0),
            srgb_hex(spec.burn_hex, 0.48),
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
        srgb_hex(spec.glyph_hex, 0.88)
    } else {
        Color::TRANSPARENT
    };
    let mut g = icon(spec.glyph, ctx.glyph_sz)
        .key(format!("{}-{}-glyph", spec.key_prefix, spec.suffix))
        .color(glyph_color)
        .a11y_hidden();
    if dot_enabled {
        g = g
            .group_opacity(if ctx.force_hover { 1.0 } else { 0.0 }, 1.0)
            .group_motion(ctx.reveal_anim, ctx.reveal_anim);
    } else {
        g = g.opacity(0.0);
    }

    let mut btn = if !active_gem && dot_enabled {
        // Inactive window group hover (`interactions.md` §5.1): hovering ANYWHERE in
        // the 3-dot hit box illuminates all 3 active gems and glyphs simultaneously.
        let hover_gem = apply_active_gem_shadows(
            row()
                .size(ctx.dot, ctx.dot)
                .radius(ctx.dot * 0.5)
                .fill(active_fill)
                .a11y_hidden(),
            theme.dark,
            spec.rim_hex,
        )
        .group_opacity(if ctx.force_hover { 1.0 } else { 0.0 }, 1.0)
        .group_motion(ctx.reveal_anim, ctx.reveal_anim);
        el().key(format!("{}-{}", spec.key_prefix, spec.suffix))
            .role("button")
            .label(spec.a11y_name)
            .size(ctx.dot, ctx.dot)
            .radius(ctx.dot * 0.5)
            .fill(fill)
            .no_window_drag()
            .child(hover_gem.absolute(0.0, 0.0))
            .child(row().size(ctx.dot, ctx.dot).center().child(g))
    } else {
        row()
            .key(format!("{}-{}", spec.key_prefix, spec.suffix))
            .role("button")
            .label(spec.a11y_name)
            .size(ctx.dot, ctx.dot)
            .center()
            .radius(ctx.dot * 0.5)
            .fill(fill)
            .no_window_drag()
            .child(g)
    };

    // Multi-layer 3D liquid-gem `INNER_SHADOW` + `DROP_SHADOW` stack (`T1-P0-06`).
    btn = if active_gem {
        apply_active_gem_shadows(btn, theme.dark, spec.rim_hex)
    } else {
        apply_inactive_gem_shadows(btn, theme.dark)
    };

    if dot_enabled {
        btn = btn.press(Color::BLACK.alpha(0.22)).hit();
        if let Some(act) = spec.action {
            btn = act(btn);
        }
    } else {
        btn = btn.dim(0.65);
    }
    btn
}
