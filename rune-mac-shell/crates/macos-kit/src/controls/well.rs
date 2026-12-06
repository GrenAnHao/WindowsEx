//! macOS 27.0.2 `MacColorWell` (`32×16..72×36`), `MacColorWheel` (`28×28` angular rainbow
//! wheel `121:12520`), and `MacImageWell` (`30×30 r=3` three-border photo frame `121:12529`).

use std::rc::Rc;

use macos_optical::{ConicWheelSpec, MacosOpticalElExt};
use rune::{
    Align, Color, El, Icon, Pixels, Shadow, Side, SurfaceFit, Tx, col, el, icon, row,
};

use crate::icons::MacIcon;
use crate::materials::{
    apply_control_bg, apply_elevation_shadow, apply_focus_ring_state, apply_liquid_glass,
    apply_vibrant_blend,
};
use crate::motion::{MacMotion, SPRING_CONTROL, SPRING_MENU_OPEN};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, MacAccent, blend_srgb_over, srgb_rgba};
use crate::tokens::glass::{FloatingElevation, GlassTier};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, COLOR_WELL_HEIGHT, COLOR_WELL_WIDTH, ControlSize, IMAGE_WELL_RADIUS_DIP,
    IMAGE_WELL_SIZE_DIP, POPOVER_CORNER_RADIUS_DIP,
};

use super::{ControlActs, effective_state, resolved_theme};

/// Fixed inner inset (`3.0 pt`) around the capsule swatch inside [`MacColorWell`] (`4335:11825`).
pub const COLOR_WELL_INSET_DIP: f32 = 3.0;

/// Official diameter (`28.0 pt`) of `Color Picker - Wheel` (`121:12520`).
pub const COLOR_WHEEL_SIZE_DIP: f32 = 28.0;

/// Official uniform inset (`3.0 pt`) around the centered `24×24 pt` image inside [`MacImageWell`]
/// (`121:12529` / `121:12533`).
pub const IMAGE_WELL_INSET_DIP: f32 = 3.0;

/// Visual layout style of [`MacColorWell`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ColorWellStyle {
    #[default]
    Minimal,
    Expanded,
}

/// Applies blur-free `_Control BG/Bordered` dual vibrant blend (`OVERLAY` + `LINEAR_BURN/DODGE`)
/// for `OverGlass` surfaces, collapsing cleanly to a `>= 0.95` opaque matte under
/// `reduce_transparency`.
fn apply_bordered_well_bg(
    frame: El,
    radius: f32,
    state: ControlState,
    window_active: bool,
    theme: &MacTheme,
) -> (El, Option<El>) {
    let spec = theme.control_bg(ControlBgRole::Bordered, state, false, window_active);
    if theme.context == SurfaceContext::OverGlass {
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
            let mut node = frame
                .continuous_corners()
                .fill(matte.alpha(0.96))
                .border(theme.hairline_dip(), border);
            if state == ControlState::Rest {
                if spec.hover_overlay.a > 0.0 {
                    node = node.hover(spec.hover_overlay);
                }
                if spec.press_overlay.a > 0.0 {
                    node = node.press(spec.press_overlay);
                }
            }
            return (node, None);
        }

        let mut node = frame.continuous_corners();
        if let Some(layer0) = spec.blend_layers[0] {
            node = apply_vibrant_blend(node, theme, layer0.color, layer0.blend);
        }
        let overlay_child = spec.blend_layers[1].map(|layer1| {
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
        if spec.border.a > 0.0 {
            node = node.border(theme.hairline_dip(), spec.border);
        }
        if state == ControlState::Rest {
            if spec.hover_overlay.a > 0.0 {
                node = node.hover(spec.hover_overlay);
            }
            if spec.press_overlay.a > 0.0 {
                node = node.press(spec.press_overlay);
            }
        }
        return (node, overlay_child);
    }

    let node = apply_control_bg(
        frame,
        ControlBgRole::Bordered,
        state,
        false,
        window_active,
        theme,
    );
    (node, None)
}

/// Official macOS 27 color swatch well (`32×16 .. 72×36`, `4335:11825`) with fixed `3.0 pt` inset,
/// whole-well `Accents/Blue` active selection / depressed lock state, `1.0 pt INSIDE #000@0.10`
/// swatch border, and optional popover swatch picker.
pub struct MacColorWell {
    key: String,
    color: Color,
    style: ColorWellStyle,
    selected: bool,
    open: bool,
    swatches: Vec<Color>,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    acts: ControlActs,
    pick_cb: Option<Rc<dyn Fn(Color) -> ControlActs>>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacColorWell {
    pub fn new(key: impl Into<String>, color: Color) -> Self {
        Self {
            key: key.into(),
            color,
            style: ColorWellStyle::Minimal,
            selected: false,
            open: false,
            swatches: Vec::new(),
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            acts: ControlActs::default(),
            pick_cb: None,
            close_cb: None,
        }
    }

    pub fn well_style(mut self, style: ColorWellStyle) -> Self {
        self.style = style;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn swatches(mut self, swatches: impl IntoIterator<Item = Color>) -> Self {
        self.swatches = swatches.into_iter().collect();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn on_pick_color<S: 'static>(mut self, f: impl Fn(&mut S, Color) + Clone + 'static) -> Self {
        self.pick_cb = Some(Rc::new(move |c| {
            let f = f.clone();
            let mut acts = ControlActs::default();
            acts.press(move |s: &mut S| f(s, c));
            acts
        }));
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.close_cb = Some(Box::new(move |e: El| e.modal(true, f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let mut dummy = Vec::new();
        self.build_with_layer(theme, &mut dummy)
    }

    #[allow(clippy::too_many_lines)]
    pub fn build_with_layer(self, theme: &MacTheme, layer: &mut Vec<El>) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let w = COLOR_WELL_WIDTH.for_size(sz);
        let h = COLOR_WELL_HEIGHT.for_size(sz);
        // Official macOS 27 `Color Picker` (`4335:11825`): full capsule pill (`r = 1000`) with
        // fixed `3.0 pt` uniform inset across all 5 sizes (Medium `48×24` -> `42×18` swatch).
        let radius = CAPSULE_RADIUS_DIP;
        let inset = COLOR_WELL_INSET_DIP;
        let inner_r = CAPSULE_RADIUS_DIP;
        let expand_w = if self.style == ColorWellStyle::Expanded {
            (h * 0.72).max(14.0)
        } else {
            0.0
        };
        let total_w = w + expand_w;

        // Official `Swatch` (`4335:11992/11994/11996`): `1.0 pt INSIDE #000000@0.10` in both Light
        // and Dark mode (never inverted to white in Dark mode); Disabled drops swatch opacity to `0.50`.
        let swatch_border = if eff_theme.high_contrast {
            if eff_theme.dark {
                Color::WHITE.alpha(0.32)
            } else {
                Color::BLACK.alpha(0.32)
            }
        } else {
            Color::BLACK.alpha(0.10)
        };

        let mut swatch = el()
            .key("swatch")
            .grow(1.0)
            .h((h - inset * 2.0).max(8.0))
            .radius(inner_r)
            .continuous_corners()
            .fill(self.color)
            .border(1.0, swatch_border)
            .a11y_hidden();

        if self.color.a < 0.999 {
            // Subtle alpha backing gradient on translucent colors.
            swatch = swatch.gradient(
                self.color,
                self.color.alpha((self.color.a + 0.25).min(1.0)),
            );
        }
        if !enabled {
            swatch = swatch.opacity(0.50);
        }

        // Active / depressed lock state (`4335:11842`, `interactions.md` §3.3):
        // Whole outer capsule fills with solid `Accents/Blue` (or active system accent) forming a
        // `3.0 pt` solid accent bezel while selected or while the color panel is open.
        let active_selected = (self.selected || self.open) && enabled;
        let active_fill_blue = active_selected && self.window_active;

        let base = row()
            .key(self.key.clone())
            .role("button")
            .label(
                self.label
                    .unwrap_or_else(|| eff_theme.tr("Color Well", "颜色井").to_owned()),
            )
            .size(total_w, h)
            .padding(inset)
            .gap(inset)
            .center_y()
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        let (mut frame, vibrant_l2) = if active_fill_blue {
            let mut node = base.fill(eff_theme.accent_color());
            if self.open {
                // Depressed lock indicator while the color picker panel remains open (`interactions.md` §3.3).
                node = node.box_shadow(Shadow {
                    x: 0.0,
                    y: 0.5,
                    blur: 1.0,
                    spread: 0.0,
                    color: Color::BLACK.alpha(0.18),
                    inset: true,
                });
            }
            if eff_theme.high_contrast {
                node = node.border(
                    eff_theme.hairline_dip(),
                    if eff_theme.dark {
                        Color::WHITE.alpha(0.50)
                    } else {
                        Color::BLACK.alpha(0.35)
                    },
                );
            }
            (node, None)
        } else {
            let bg_state = if active_selected && !self.window_active {
                ControlState::Pressed
            } else {
                eff_state
            };
            apply_bordered_well_bg(base, radius, bg_state, self.window_active, &eff_theme)
        };

        if let Some(l2) = vibrant_l2 {
            frame = frame.child(l2);
        }
        frame = frame.child(swatch);

        frame = apply_focus_ring_state(
            frame,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        if self.style == ColorWellStyle::Expanded {
            let chev_color = if active_fill_blue {
                if eff_theme.accent == MacAccent::Yellow && !eff_theme.high_contrast {
                    srgb_rgba(24, 24, 24, 0.92)
                } else {
                    Color::WHITE
                }
            } else if enabled {
                palette.label_secondary
            } else {
                palette.label_tertiary
            };
            let chev_box = el()
                .key("chevron")
                .size((expand_w - inset).max(10.0), (h - inset * 2.0).max(8.0))
                .center()
                .child(
                    icon(&MacIcon::CHEVRON_DOWN, (h * 0.44).clamp(8.0, 12.0))
                        .color(chev_color)
                        .a11y_hidden(),
                )
                .a11y_hidden();
            frame = frame.child(chev_box);
        }

        let trigger = self.acts.apply(frame, enabled);

        if self.open && enabled && !self.swatches.is_empty() {
            let mut pop = col()
                .key(format!("{}-popover", self.key))
                .role("dialog")
                .focus_group()
                .focus_return(self.key.clone())
                .padding(10.0)
                .gap(6.0)
                .radius(POPOVER_CORNER_RADIUS_DIP * 0.7)
                .anchored_fit(self.key.clone(), Side::Bottom, Align::Start, 6.0)
                .transition(rune::Transition::opacity())
                .transition_motion(
                    MacMotion::resolve_anim(SPRING_MENU_OPEN, eff_theme.reduce_motion),
                    MacMotion::resolve_anim(SPRING_MENU_OPEN, eff_theme.reduce_motion),
                );
            pop = apply_liquid_glass(pop, GlassTier::Popover, &eff_theme);
            pop = apply_elevation_shadow(pop, FloatingElevation::Popover, eff_theme.dark);
            if let Some(close) = self.close_cb {
                pop = close(pop);
            }

            let mut grid_row = row().gap(6.0).flex_wrap().max_w(164.0);
            for (i, sw) in self.swatches.into_iter().enumerate() {
                let is_cur = (sw.r - self.color.r).abs() < 0.01
                    && (sw.g - self.color.g).abs() < 0.01
                    && (sw.b - self.color.b).abs() < 0.01;
                let mut cell = el()
                    .key(format!("well-sw-{i}"))
                    .role("button")
                    .label(format!("Swatch {i}"))
                    .size(22.0, 22.0)
                    .radius(5.0)
                    .fill(sw)
                    .border(
                        if is_cur { 2.0 } else { eff_theme.hairline_dip() },
                        if is_cur {
                            Color::WHITE
                        } else {
                            Color::BLACK.alpha(0.22)
                        },
                    )
                    .focusable(true);
                if let Some(cb) = &self.pick_cb {
                    cell = cb(sw).apply(cell, true);
                }
                grid_row = grid_row.child(cell);
            }
            layer.push(pop.child(grid_row));
        }

        trigger
    }
}

/// Official macOS 27 `Color Picker - Wheel` (`121:12520`, `28×28` angular rainbow wheel trigger).
///
/// Powered by Rune's native WGSL `conic_wheel.wgsl` shader (`El::conic_wheel`):
/// - When [`Self::color`] is `None` (default, matching `121:12524` `Color Selected=True`), renders
///   the full `28×28` 6-stop 360° angular rainbow disc with 4-stop center white radial highlight
///   and `1 px` `#000@0.10` inner contour.
/// - When [`Self::color`] is `Some(c)` (matching `121:12521` `Color Selected=False`), renders the
///   `3.0 pt` angular rainbow outer ring + `2.0 pt` isolation ring + centered `18×18` swatch `c`.
/// - Supports active (depressed lock when picker panel is open), focus, disabled (`0.50`), and
///   `Reduce Motion` / `High Contrast` accessibility states.
pub struct MacColorWheel {
    key: String,
    selected_color: Option<Color>,
    active: bool,
    diameter: f32,
    angle_offset_rad: f32,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    acts: ControlActs,
}

impl MacColorWheel {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            selected_color: None,
            active: false,
            diameter: COLOR_WHEEL_SIZE_DIP,
            angle_offset_rad: 0.0,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            acts: ControlActs::default(),
        }
    }

    /// Sets an optional selected swatch color (`None` = full rainbow disc `121:12524`;
    /// `Some(c)` = `3 pt` rainbow ring + `2 pt` gap + `18×18` center swatch `121:12521`).
    pub fn color(mut self, color: Option<Color>) -> Self {
        self.selected_color = color;
        self
    }

    /// Marks the color wheel active/depressed (e.g. while the system color panel is open).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Overrides the wheel diameter in DIPs (official default: `28.0 pt`).
    pub fn diameter(mut self, diameter: f32) -> Self {
        if diameter.is_finite() {
            self.diameter = diameter.clamp(16.0, 64.0);
        }
        self
    }

    /// Optional angular phase rotation in radians (official default: `0.0`).
    pub fn angle_offset(mut self, angle_offset_rad: f32) -> Self {
        if angle_offset_rad.is_finite() {
            self.angle_offset_rad = angle_offset_rad;
        }
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let d = self.diameter;
        let radius = CAPSULE_RADIUS_DIP;
        let inner_border_alpha = if eff_theme.high_contrast { 0.35 } else { 0.10 };

        let mut wheel = el()
            .key(self.key)
            .role("button")
            .label(
                self.label
                    .unwrap_or_else(|| eff_theme.tr("Color Picker Wheel", "彩虹色轮").to_owned()),
            )
            .size(d, d)
            .center()
            .radius(radius)
            .conic_wheel(ConicWheelSpec {
                inner_border_alpha,
                angle_offset_rad: self.angle_offset_rad,
            })
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        // Variant `121:12521` (`Color Selected=False`): `3.0 pt` outer rainbow stroke + `2.0 pt`
        // isolation ring + centered `18×18 pt` selected color swatch (`(5, 5)` inside `28×28`).
        if let Some(swatch_color) = self.selected_color {
            let scale = d / COLOR_WHEEL_SIZE_DIP;
            let ring_w = 3.0 * scale;
            let gap_w = 2.0 * scale;
            let cutout_d = (d - 2.0 * ring_w).max(8.0);
            let swatch_d = (cutout_d - 2.0 * gap_w).max(6.0);
            let swatch_border = if eff_theme.high_contrast {
                if eff_theme.dark {
                    Color::WHITE.alpha(0.32)
                } else {
                    Color::BLACK.alpha(0.32)
                }
            } else {
                Color::BLACK.alpha(0.10)
            };
            let cutout = el()
                .key("wheel-cutout")
                .size(cutout_d, cutout_d)
                .center()
                .radius(radius)
                .fill(eff_theme.window_bg())
                .a11y_hidden()
                .child(
                    el().key("wheel-swatch")
                        .size(swatch_d, swatch_d)
                        .radius(radius)
                        .fill(swatch_color)
                        .border(1.0, swatch_border)
                        .a11y_hidden(),
                );
            wheel = wheel.child(cutout);
        }

        // Active depressed lock state (`interactions.md` §3.3) or forced pressed state.
        let is_active_locked = self.active && enabled;
        if is_active_locked {
            let halo_color = if self.window_active {
                eff_theme.accent_color()
            } else if eff_theme.dark {
                Color::WHITE.alpha(0.28)
            } else {
                Color::BLACK.alpha(0.24)
            };
            wheel = wheel
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 0.0,
                    spread: 2.0,
                    color: halo_color,
                    inset: false,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.5,
                    blur: 1.5,
                    spread: 0.0,
                    color: Color::BLACK.alpha(0.24),
                    inset: true,
                });
        } else if eff_state == ControlState::Pressed {
            wheel = wheel.box_shadow(Shadow {
                x: 0.0,
                y: 0.5,
                blur: 1.5,
                spread: 0.0,
                color: Color::BLACK.alpha(0.24),
                inset: true,
            });
        }

        if enabled && eff_state == ControlState::Rest {
            wheel = wheel.press(Color::BLACK.alpha(0.12));
            if !eff_theme.reduce_motion {
                wheel = wheel.press_scale(0.94);
            }
        }

        wheel = apply_focus_ring_state(
            wheel,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        if !enabled {
            wheel = wheel.layer_opacity(0.50);
        }
        self.acts.apply(wheel, enabled)
    }
}

/// Official macOS 27 recessed image well (`30×30 DIP`, `r = 3.0 DIP` default, `121:12529`):
/// - `Fills/Quinary` (`0.02` alpha) background (or `>= 0.95` opaque matte under `reduce_transparency`)
/// - 3 crisp zero-blur frame borders (`DROP 0.5 #000@0.05` + `INNER 1.5 #000@0.05` + `INNER 1.0 #FFF@1.0`)
/// - Centered `24×24 DIP` inner image frame (`3.0 pt` uniform inset)
/// - `0.50` disabled state (`121:12534`).
pub struct MacImageWell {
    pixels: Option<Pixels>,
    icon: Option<&'static Icon>,
    dimensions: Option<(f32, f32)>,
    drop_targeted: bool,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacImageWell {
    pub fn new() -> Self {
        Self {
            pixels: None,
            icon: None,
            dimensions: None,
            drop_targeted: false,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
            acts: ControlActs::default(),
        }
    }

    pub fn pixels(mut self, pixels: &Pixels) -> Self {
        self.pixels = Some(pixels.clone());
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn dimensions(mut self, w: f32, h: f32) -> Self {
        if w.is_finite() && h.is_finite() {
            self.dimensions = Some((w.max(16.0), h.max(16.0)));
        }
        self
    }

    pub fn drop_targeted(mut self, targeted: bool) -> Self {
        self.drop_targeted = targeted;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();

        let (w, h) = self.dimensions.unwrap_or(match self.size {
            Some(ControlSize::Mini) => (20.0, 20.0),
            Some(ControlSize::Small) => (24.0, 24.0),
            Some(ControlSize::Medium) | None => (IMAGE_WELL_SIZE_DIP, IMAGE_WELL_SIZE_DIP),
            Some(ControlSize::Large) => (40.0, 40.0),
            Some(ControlSize::ExtraLarge) => (52.0, 52.0),
        });
        let radius = IMAGE_WELL_RADIUS_DIP;
        let interactive = !self.acts.is_empty();

        // Official `121:12529`: `Fills - Opaque/Quinary` (`Light #000@0.02`, `Dark #FFF@0.02`);
        // under `reduce_transparency`, switch to `>= 0.95` opaque matte.
        let fill = if eff_theme.reduce_transparency {
            if eff_theme.dark {
                srgb_rgba(32, 33, 38, 0.96)
            } else {
                srgb_rgba(248, 248, 250, 0.96)
            }
        } else {
            palette.fill_quinary
        };

        let groove_alpha = if eff_theme.high_contrast { 0.30 } else { 0.05 };
        let outer_ring_alpha = if eff_theme.high_contrast { 0.35 } else { 0.05 };

        // Three crisp zero-blur frame borders (`121:12529`, shadow + clip rule: NO `.clip_rounded`
        // on outer `well` because it carries outer `DROP_SHADOW`):
        // 1. `DROP_SHADOW(0, 0, r=0, sp=0.5, #000@0.05)`
        // 2. `INNER_SHADOW(0, 0, r=0, sp=1.5, #000@0.05)` (drawn first -> leaves 0.5pt inner groove)
        // 3. `INNER_SHADOW(0, 0, r=0, sp=1.0, #FFF@1.00)` (drawn second -> crisp 1.0pt white photo frame)
        let mut well = el()
            .role(if interactive { "button" } else { "img" })
            .label(
                self.label
                    .unwrap_or_else(|| eff_theme.tr("Image Well", "图像槽").to_owned()),
            )
            .size(w, h)
            .center()
            .radius(radius)
            .continuous_corners()
            .fill(fill)
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 0.5,
                color: Color::BLACK.alpha(outer_ring_alpha),
                inset: false,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 1.5,
                color: Color::BLACK.alpha(groove_alpha),
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 1.0,
                color: Color::WHITE,
                inset: true,
            })
            .focusable(interactive && enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius);

        if self.drop_targeted && enabled {
            well = well.box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 1.5,
                color: eff_theme.accent_color(),
                inset: false,
            });
        }

        if let Some(k) = self.key {
            well = well.key(k);
        }
        well = apply_focus_ring_state(
            well,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        // Centered inner image frame (`3.0 pt` uniform inset -> exact `24×24 pt` inside `30×30 pt`).
        let inner_w = (w - 2.0 * IMAGE_WELL_INSET_DIP).max(8.0);
        let inner_h = (h - 2.0 * IMAGE_WELL_INSET_DIP).max(8.0);
        if let Some(px) = &self.pixels {
            well = well.child(
                el().key("image")
                    .size(inner_w, inner_h)
                    .clip_rounded(0.0)
                    .pixels_fit(px, SurfaceFit::Fit)
                    .a11y_hidden(),
            );
        } else {
            let ic = self.icon.unwrap_or(&MacIcon::DOC);
            let ic_sz = (inner_w.min(inner_h) * 0.62).clamp(11.0, 26.0);
            well = well.child(
                el().key("image")
                    .size(inner_w, inner_h)
                    .center()
                    .a11y_hidden()
                    .child(
                        icon(ic, ic_sz)
                            .key("placeholder-icon")
                            .color(if enabled {
                                palette.label_tertiary
                            } else {
                                palette.label_quaternary
                            })
                            .a11y_hidden(),
                    ),
            );
        }

        // Official `121:12534` `Enabled=False`: exact `0.50` opacity.
        if !enabled {
            well = well.layer_opacity(0.50);
        }
        self.acts.apply(well, enabled)
    }
}

impl Default for MacImageWell {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[derive(Default)]
    struct App {
        picked: Option<Color>,
        well_clicks: u32,
        wheel_clicks: u32,
        open: bool,
        wheel_active: bool,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn color_well_sizes_and_image_well_30x30_render_accurately() {
        let red = MacAccent::Red.color(false, false);
        let green = MacAccent::Green.color(false, false);
        let blue = MacAccent::Blue.color(false, false);

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            let red = MacAccent::Red.color(false, false);
            let green = MacAccent::Green.color(false, false);
            let blue = MacAccent::Blue.color(false, false);
            let mut layer = Vec::new();
            let cw = MacColorWell::new("cw", blue)
                .well_style(ColorWellStyle::Expanded)
                .swatches([red, green, blue])
                .open(s.open)
                .on_press(|s: &mut App| s.open = !s.open)
                .on_pick_color(|s: &mut App, c| {
                    s.picked = Some(c);
                    s.open = false;
                })
                .build_with_layer(&th, &mut layer);
            col()
                .padding(12.0)
                .gap(8.0)
                .child(cw)
                .child(
                    MacColorWell::new("cw-min", green)
                        .well_style(ColorWellStyle::Minimal)
                        .selected(true)
                        .build(&th),
                )
                .child(
                    MacColorWheel::new("wheel")
                        .active(s.wheel_active)
                        .on_press(|s: &mut App| {
                            s.wheel_clicks += 1;
                            s.wheel_active = !s.wheel_active;
                        })
                        .build(&th),
                )
                .child(
                    MacColorWheel::new("wheel-ring")
                        .color(Some(red))
                        .build(&th),
                )
                .child(
                    MacImageWell::new()
                        .key("iw")
                        .on_press(|s: &mut App| s.well_clicks += 1)
                        .build(&th),
                )
                .children(layer)
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 320.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Image Well: 30×30 outer, 24×24 inner image frame (`3.0 pt` uniform inset).
        let iwr = rect_of(&rt, "iw");
        assert_eq!((iwr[2], iwr[3]), (30.0, 30.0));
        let img_r = rect_of(&rt, "image");
        assert_eq!((img_r[2], img_r[3]), (24.0, 24.0));
        assert_eq!((img_r[0] - iwr[0], img_r[1] - iwr[1]), (3.0, 3.0));

        // Color Picker Wheel: exact 28×28 diameter, clickable active state.
        let wr = rect_of(&rt, "wheel");
        assert_eq!((wr[2], wr[3]), (28.0, 28.0));
        rt.pointer_down(wr[0] + wr[2] * 0.5, wr[1] + wr[3] * 0.5);
        rt.pointer_up(wr[0] + wr[2] * 0.5, wr[1] + wr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.wheel_clicks, 1);
        assert!(rt.state.wheel_active);

        // Ring variant (`121:12521`): 28×28 outer, 18×18 centered inner swatch.
        let wsr = rect_of(&rt, "wheel-swatch");
        assert_eq!((wsr[2], wsr[3]), (18.0, 18.0));

        // Minimal ColorWell at Medium: 48×24 outer with fixed 3pt inset -> 42×18 swatch.
        let cwm = rect_of(&rt, "cw-min");
        assert_eq!((cwm[2], cwm[3]), (48.0, 24.0));

        // Expanded ColorWell opens popover & picks swatch.
        let cwr = rect_of(&rt, "cw");
        assert_eq!(cwr[3], 24.0);
        rt.pointer_down(cwr[0] + cwr[2] * 0.5, cwr[1] + cwr[3] * 0.5);
        rt.pointer_up(cwr[0] + cwr[2] * 0.5, cwr[1] + cwr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open);

        let sw0 = rect_of(&rt, "well-sw-0");
        rt.pointer_down(sw0[0] + sw0[2] * 0.5, sw0[1] + sw0[3] * 0.5);
        rt.pointer_up(sw0[0] + sw0[2] * 0.5, sw0[1] + sw0[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.picked, Some(red));
        let _ = (green, blue);
    }

    fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
        if let Ok(dir) = std::env::var("MACOS_KIT_B3B_QA_DIR") {
            let path = std::path::PathBuf::from(dir).join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(file) = std::fs::File::create(&path) {
                let writer = std::io::BufWriter::new(file);
                let mut enc = png::Encoder::new(writer, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut pw) = enc.write_header() {
                    let _ = pw.write_image_data(rgba);
                }
            }
        }
    }

    #[test]
    fn offscreen_gpu_wells_disclosure_and_badges_visual_qa() {
        use crate::controls::badge::{
            BadgeStyle, DividerStyle, KeycapStyle, MacBadge, MacDivider, MacKeycap, MacTag,
            TagStyle,
        };
        use crate::controls::disclosure::MacDisclosureButton;
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};

        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

        fn build_sheet(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            let green = MacAccent::Green.color(theme.dark, theme.high_contrast);
            let red = MacAccent::Red.color(theme.dark, theme.high_contrast);
            let bg = if theme.dark {
                srgb_rgba(30, 30, 30, 1.0)
            } else {
                srgb_rgba(248, 247, 244, 1.0)
            };

            // Row 1: ColorWell 5 sizes (Idle) + Selected + Disabled + Expanded
            let mut cw_row = row().gap(10.0).center_y();
            for sz in ControlSize::ALL {
                cw_row = cw_row.child(
                    MacColorWell::new(format!("cw-{}", sz.mode_name()), green)
                        .size(sz)
                        .build(theme),
                );
            }
            cw_row = cw_row
                .child(MacColorWell::new("cw-sel", green).selected(true).build(theme))
                .child(MacColorWell::new("cw-dis", green).disabled(true).build(theme))
                .child(
                    MacColorWell::new("cw-exp", green)
                        .well_style(ColorWellStyle::Expanded)
                        .open(true)
                        .build(theme),
                );

            // Row 2: MacColorWheel (Full, Ring, Active, Disabled) + MacImageWell (Enabled, Disabled, Drop)
            let wheel_img_row = row()
                .gap(14.0)
                .center_y()
                .child(MacColorWheel::new("w-full").build(theme))
                .child(MacColorWheel::new("w-ring").color(Some(red)).build(theme))
                .child(MacColorWheel::new("w-act").active(true).build(theme))
                .child(MacColorWheel::new("w-dis").disabled(true).build(theme))
                .child(MacImageWell::new().key("iw-en").icon(&MacIcon::SPARKLES).build(theme))
                .child(MacImageWell::new().key("iw-dis").icon(&MacIcon::SPARKLES).disabled(true).build(theme))
                .child(MacImageWell::new().key("iw-drop").icon(&MacIcon::FOLDER).drop_targeted(true).build(theme));

            // Row 3: DisclosureButton 5 sizes (Closed / Expanded / Disabled) in ContentArea
            let mut disc_row = row().gap(10.0).center_y();
            for sz in ControlSize::ALL {
                disc_row = disc_row.child(MacDisclosureButton::new(false).size(sz).build(theme));
            }
            disc_row = disc_row
                .child(MacDisclosureButton::new(true).build(theme))
                .child(MacDisclosureButton::new(false).state(ControlState::Pressed).build(theme))
                .child(MacDisclosureButton::new(false).disabled(true).build(theme));

            // Row 4: OverGlass strip with DisclosureButton + Badge + Tag + Keycap + Divider
            let over = theme.over_glass();
            let over_strip = row()
                .w_full()
                .h(52.0)
                .radius(12.0)
                .px(12.0)
                .gap(10.0)
                .center_y()
                .child(
                    row()
                        .absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .clip_rounded(12.0)
                        .child(el().w(140.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                        .child(el().w(140.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
                        .child(el().w(140.0).h_full().fill(srgb_rgba(52, 199, 89, 1.0)))
                        .child(el().grow(1.0).h_full().fill(srgb_rgba(24, 26, 32, 1.0))),
                )
                .child(MacDisclosureButton::new(false).build(&over))
                .child(MacDisclosureButton::new(true).state(ControlState::Pressed).build(&over))
                .child(MacDisclosureButton::new(false).disabled(true).build(&over))
                .child(MacBadge::new("OverGlass").badge_style(BadgeStyle::OverGlass).build(&over))
                .child(MacBadge::new("10pt").size(ControlSize::Mini).badge_style(BadgeStyle::Accent).build(&over))
                .child(MacTag::new("Glass Tag").removable(true).build(&over))
                .child(MacKeycap::new(&["⌘", "⇧", "K"]).keycap_style(KeycapStyle::Translucent).build(&over))
                .child(el().w(1.0).h(24.0).child(MacDivider::vertical().divider_style(DividerStyle::Hairline).build(&over)));

            // Row 5: ContentArea Badges, Tags, Keycaps, Divider
            let misc_row = row()
                .gap(8.0)
                .center_y()
                .child(MacBadge::new("Neutral").build(theme))
                .child(MacBadge::new("Mini").size(ControlSize::Mini).badge_style(BadgeStyle::Success).build(theme))
                .child(MacTag::new("SwiftUI").tag_style(TagStyle::Tinted(MacAccent::Blue)).removable(true).build(theme))
                .child(MacKeycap::new(&["⌘", "K"]).build(theme))
                .child(MacKeycap::new(&["Esc"]).size(ControlSize::Mini).build(theme));

            col()
                .w_full()
                .h_full()
                .fill(bg)
                .padding(16.0)
                .gap(14.0)
                .child(cw_row)
                .child(wheel_img_row)
                .child(disc_row)
                .child(over_strip)
                .child(misc_row)
        }

        let (w_pt, h_pt, scale) = (640.0, 290.0, 2.0_f32);
        let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
        let off = Offscreen::new(&gpu.device, pw, ph);

        for (name, theme) in [
            ("b3b_wells_disc_light.png", MacTheme::light()),
            ("b3b_wells_disc_dark.png", MacTheme::dark()),
            (
                "b3b_wells_disc_dark_rt.png",
                MacTheme::dark().with_reduce_transparency(true),
            ),
        ] {
            let mut rt = Runtime::new(theme, build_sheet, (w_pt, h_pt), Env::new(theme.dark, scale));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            macos_optical::render_runtime_to_offscreen(
                &mut renderer,
                &gpu.device,
                &gpu.queue,
                &off,
                &mut rt,
            );
            let rgba = off.read(&gpu.device);
            assert_eq!(rgba.len(), (pw * ph * 4) as usize);
            maybe_save_qa_png(name, pw, ph, &rgba);
        }
        if let Some(misses) = precompiled_misses(&gpu.device) {
            assert_eq!(misses, 0);
        }
        if let Some(misses) = macos_optical::precompiled_misses(&gpu.device) {
            assert_eq!(misses, 0);
        }
    }
}
