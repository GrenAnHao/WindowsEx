use rune::Color;

use super::accents::MacAccent;
use super::blend::{BlendFillLayer, FigmaBlendMode, blend_srgb_over, over_color, srgb_hex, srgb_rgba};
use super::palette::MacColorPalette;
use crate::theme::{ControlState, SurfaceContext};

/// All 7 `_Kit/_Control BG/*` semantic background families from macOS 27.0.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlBgRole {
    /// `_Control BG/Bordered` (default push button / bordered surface, `on` = active toggle state).
    Bordered,
    /// `_Control BG/Bordered - Prominent` (accent-filled primary/default CTA button).
    Prominent,
    /// `_Control BG/Bordered - Destructive` (subtle tinted destructive button).
    Destructive,
    /// `_Control BG/Bordered - Prominent - Destructive` (solid red destructive CTA button).
    ProminentDestructive,
    /// `_Control BG/Bordered - Tinted` (accent-tinted secondary button).
    Tinted,
    /// `_Control BG/Bordered - Toggle` (toggle button `Off / On` × `window_active`).
    Toggle,
    /// `_Control BG/Controls` (arrow button / checkbox / radio / stepper / switch fill × `window_active`).
    Controls,
}

/// Resolved visual state palette for a macOS 27 control background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBgSpec {
    pub fill: Color,
    pub hover_overlay: Color,
    pub press_overlay: Color,
    pub border: Color,
    pub fg: Color,
    pub layer_opacity: f32,
    /// Lossless dual-layer Figma blend stack (bottom -> top) for Over-Glass & Vibrant compositing
    /// (e.g., `_Control BG/Bordered Over-Glass`: `(OVERLAY, LINEAR_BURN/DODGE)`).
    pub blend_layers: [Option<BlendFillLayer>; 2],
}

struct ControlBgCtx {
    dark: bool,
    high_contrast: bool,
    over_glass: bool,
    accent: MacAccent,
    state: ControlState,
    window_active: bool,
    palette: MacColorPalette,
    accent_main: Color,
    accent_vib: Color,
    red_main: Color,
    neutral_hover: Color,
    neutral_press: Color,
    hc_neutral_border: Color,
}

impl ControlBgCtx {
    fn new(
        dark: bool,
        high_contrast: bool,
        accent: MacAccent,
        context: SurfaceContext,
        state: ControlState,
        window_active: bool,
    ) -> Self {
        let over_glass = context == SurfaceContext::OverGlass;
        let neutral_hover = if dark {
            Color::WHITE.alpha(if over_glass { 0.05 } else { 0.03 })
        } else {
            Color::BLACK.alpha(if over_glass { 0.05 } else { 0.03 })
        };
        let neutral_press = if dark {
            Color::WHITE.alpha(if over_glass { 0.10 } else { 0.09 })
        } else {
            Color::BLACK.alpha(if over_glass { 0.10 } else { 0.08 })
        };
        let hc_neutral_border = if dark {
            Color::WHITE.alpha(0.48)
        } else {
            Color::BLACK.alpha(0.48)
        };
        Self {
            dark,
            high_contrast,
            over_glass,
            accent,
            state,
            window_active,
            palette: MacColorPalette::resolve(dark, high_contrast),
            accent_main: accent.color(dark, high_contrast),
            accent_vib: accent.vibrant(dark, high_contrast),
            red_main: MacAccent::Red.color(dark, high_contrast),
            neutral_hover,
            neutral_press,
            hc_neutral_border,
        }
    }
}

/// Resolves the exact `_Control BG/Bordered` (`On = False`) neutral palette (`473:317`),
/// shared by default bordered controls and the `!window_active` fallback across all 5 filled
/// button styles (`T3-P0-01`, `T3-P1-01`).
fn resolve_bordered_neutral(ctx: &ControlBgCtx) -> ControlBgSpec {
    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let base_color = if ctx.dark { Color::WHITE } else { Color::BLACK };

    let (fill, blend_layers) = if ctx.over_glass {
        // Official `_Control BG/Bordered Over-glass` (`473:1286/1284/1282`, `4336:12461/12457/12453`):
        // Dual-layer `(OVERLAY, LINEAR_BURN/DODGE)`, zero stroke.
        let lin_mode = if ctx.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        let (ov_a, lin_a) = match (ctx.dark, disabled, pressed, hovered) {
            (_, true, _, _) => (0.06_f32, 0.03_f32),
            (_, false, true, _) => (0.12, 0.13),
            (false, false, false, true) => (0.12, 0.09),
            (true, false, false, true) => (0.12, 0.08),
            (false, false, false, false) => (0.12, 0.07),
            (true, false, false, false) => (0.12, 0.05),
        };
        // Calibrated single-pass fallback approximating `OVERLAY` (~0.5x mid-tone weight) + linear burn/dodge.
        let fallback_a = (0.5 * ov_a + lin_a).clamp(0.0, 1.0);
        (
            base_color.alpha(fallback_a),
            [
                Some(BlendFillLayer::new(
                    base_color.alpha(ov_a),
                    FigmaBlendMode::Overlay,
                )),
                Some(BlendFillLayer::new(base_color.alpha(lin_a), lin_mode)),
            ],
        )
    } else {
        // Official `_Control BG/Bordered Content Area` (`473:318/405/4336:15088`, `4336:12608/12604/12600`):
        // Light `0.08 / 0.16 / 0.04`, Dark `0.07 / 0.16 / 0.04`, zero stroke.
        let a = if disabled {
            0.04
        } else if pressed {
            0.16
        } else if hovered {
            if ctx.dark { 0.10 } else { 0.11 }
        } else if ctx.dark {
            0.07
        } else {
            0.08
        };
        let fill = base_color.alpha(a);
        (
            fill,
            [Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)), None],
        )
    };

    ControlBgSpec {
        fill,
        hover_overlay: ctx.neutral_hover,
        press_overlay: ctx.neutral_press,
        border: if ctx.high_contrast {
            ctx.hc_neutral_border
        } else {
            Color::TRANSPARENT
        },
        fg: if disabled {
            ctx.palette.label_tertiary
        } else {
            ctx.palette.label_primary
        },
        layer_opacity: 1.0,
        blend_layers,
    }
}

/// Resolves the exact `_Control BG/Bordered` (`On = True`) accented toggle palette
/// (`4342:3078..3089`, `T3-P0-03`): blue tint (`0.06 / 0.16 / 0.02`, Dark Over-Glass `0.09 / 0.16 / 0.03`)
/// + blue text (`#0088FF` Light / `#0091FF` Dark, Disabled `0.30` / `0.40`), zero stroke.
fn resolve_bordered_on(ctx: &ControlBgCtx, state: ControlState) -> ControlBgSpec {
    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;
    let accent_main = ctx.accent_main;
    let accent_vib = ctx.accent_vib;

    let (fill, blend_layers) = match (ctx.dark, ctx.over_glass) {
        (false, false) => {
            // Light Content Area (`4342:3086/3085/3084`): `Accents - Vibrant/Blue` LINEAR_BURN `0.06 / 0.16 / 0.02`.
            let a = if disabled {
                0.02
            } else if pressed {
                0.16
            } else if hovered {
                0.10
            } else {
                0.06
            };
            let f = accent_vib.alpha(a);
            (
                f,
                [Some(BlendFillLayer::new(f, FigmaBlendMode::LinearBurn)), None],
            )
        }
        (false, true) => {
            // Light Over-Glass (`4342:3089/3088/3087`): Idle `0.06 LB`, Clicked `0.15 LB`,
            // Disabled `0.03 NORMAL + 0.03 LINEAR_BURN`.
            if disabled {
                let f = accent_vib.alpha(0.06);
                (
                    f,
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::LinearBurn,
                        )),
                    ],
                )
            } else {
                let a = if pressed {
                    0.15
                } else if hovered {
                    0.10
                } else {
                    0.06
                };
                let f = accent_vib.alpha(a);
                (
                    f,
                    [Some(BlendFillLayer::new(f, FigmaBlendMode::LinearBurn)), None],
                )
            }
        }
        (true, false) => {
            // Dark Content Area (`4342:3080/3079/3078`): `0.03 PASS_THROUGH + 0.06/0.16/0.02 LINEAR_DODGE`.
            let dodge_a = if disabled {
                0.02
            } else if pressed {
                0.16
            } else if hovered {
                0.10
            } else {
                0.06
            };
            (
                accent_vib.alpha(dodge_a),
                [
                    Some(BlendFillLayer::new(
                        accent_vib.alpha(0.03),
                        FigmaBlendMode::Normal,
                    )),
                    Some(BlendFillLayer::new(
                        accent_vib.alpha(dodge_a),
                        FigmaBlendMode::LinearDodge,
                    )),
                ],
            )
        }
        (true, true) => {
            // Dark Over-Glass (`4342:3083/3082/3081`):
            // Idle `0.09 + OVERLAY #000@0.20`, Clicked `0.16`, Disabled `0.03 + OVERLAY #000@0.05`.
            if disabled {
                (
                    accent_vib.alpha(0.03),
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(0.03),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            Color::BLACK.alpha(0.05),
                            FigmaBlendMode::Overlay,
                        )),
                    ],
                )
            } else if pressed {
                let f = accent_vib.alpha(0.16);
                (
                    f,
                    [Some(BlendFillLayer::new(f, FigmaBlendMode::Normal)), None],
                )
            } else {
                let tint_a = if hovered { 0.12 } else { 0.09 };
                (
                    accent_vib.alpha(tint_a),
                    [
                        Some(BlendFillLayer::new(
                            accent_vib.alpha(tint_a),
                            FigmaBlendMode::Normal,
                        )),
                        Some(BlendFillLayer::new(
                            Color::BLACK.alpha(0.20),
                            FigmaBlendMode::Overlay,
                        )),
                    ],
                )
            }
        }
    };

    let fg = if disabled {
        let dis_fg_a = if ctx.dark && !ctx.over_glass { 0.40 } else { 0.30 };
        accent_main.alpha(dis_fg_a)
    } else {
        accent_main
    };

    ControlBgSpec {
        fill,
        hover_overlay: accent_vib.alpha(0.05),
        press_overlay: accent_vib.alpha(0.10),
        border: if ctx.high_contrast {
            accent_main
        } else {
            Color::TRANSPARENT
        },
        fg,
        layer_opacity: 1.0,
        blend_layers,
    }
}

fn prominent_fill_and_layers(ctx: &ControlBgCtx) -> (Color, [Option<BlendFillLayer>; 2]) {
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let accent_main = ctx.accent_main;
    let base_blend = if ctx.over_glass {
        if ctx.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        }
    } else {
        FigmaBlendMode::Normal
    };

    match (ctx.dark, ctx.over_glass, pressed, hovered) {
        // Light Content Area (`473:345/420/425`):
        // Idle = `#0088FF` + `LINEAR_BURN #F7F7F7`; Clicked = `#0088FF` + `LINEAR_BURN #E6E6E6`.
        (false, false, true, _) => {
            let mod_c = srgb_hex(0xE6E6E6, 1.0);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                [
                    Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                ],
            )
        }
        (false, false, false, true) => {
            let mod_c = srgb_hex(0xEFEFEF, 1.0);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                [
                    Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                ],
            )
        }
        (false, false, false, false) => {
            let mod_c = srgb_hex(0xF7F7F7, 1.0);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearBurn),
                [
                    Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                ],
            )
        }
        // Dark Content Area (`4336:12507/12502/12499`):
        // Idle = `#0091FF`; Clicked = `#0091FF` + `LINEAR_DODGE #090909`.
        (true, false, true, _) => {
            let mod_c = srgb_hex(0x090909, 1.0);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                [
                    Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                ],
            )
        }
        (true, false, false, true) => {
            let mod_c = srgb_hex(0x050505, 1.0);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                [
                    Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                ],
            )
        }
        (true, false, false, false) => (
            accent_main,
            [Some(BlendFillLayer::new(accent_main, FigmaBlendMode::Normal)), None],
        ),
        // Light Over-Glass (`473:1183/1182`): parent `LINEAR_BURN`, Clicked + `#000@0.10`.
        (false, true, true, _) => {
            let mod_c = Color::BLACK.alpha(0.10);
            (
                over_color(mod_c, accent_main),
                [
                    Some(BlendFillLayer::new(accent_main, base_blend)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::Normal)),
                ],
            )
        }
        // Dark Over-Glass (`4336:12355/12352`): parent `LINEAR_DODGE`, Clicked + `#FFF@0.10 LINEAR_DODGE`.
        (true, true, true, _) => {
            let mod_c = Color::WHITE.alpha(0.10);
            (
                blend_srgb_over(accent_main, mod_c, FigmaBlendMode::LinearDodge),
                [
                    Some(BlendFillLayer::new(accent_main, base_blend)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                ],
            )
        }
        (_, true, false, true) => {
            let tint = if ctx.dark {
                Color::WHITE.alpha(0.05)
            } else {
                Color::BLACK.alpha(0.05)
            };
            (
                over_color(tint, accent_main),
                [
                    Some(BlendFillLayer::new(accent_main, base_blend)),
                    Some(BlendFillLayer::new(tint, base_blend)),
                ],
            )
        }
        (_, true, false, false) => (
            accent_main,
            [Some(BlendFillLayer::new(accent_main, base_blend)), None],
        ),
    }
}

fn resolve_prominent(ctx: &ControlBgCtx) -> ControlBgSpec {
    // `T3-P0-01`: All 5 filled button styles collapse to neutral `_Control BG/Bordered`
    // across ALL states (including Disabled and Pressed) when `!window_active`.
    if !ctx.window_active {
        return resolve_bordered_neutral(ctx);
    }

    let (fill, blend_layers) = prominent_fill_and_layers(ctx);
    let fg = if ctx.accent == MacAccent::Yellow && !ctx.high_contrast {
        srgb_rgba(24, 24, 24, 0.92)
    } else {
        Color::WHITE
    };
    ControlBgSpec {
        fill,
        hover_overlay: if ctx.dark {
            Color::WHITE.alpha(0.05)
        } else {
            Color::BLACK.alpha(0.05)
        },
        press_overlay: if ctx.dark {
            Color::WHITE.alpha(if ctx.over_glass { 0.10 } else { 0.06 })
        } else {
            Color::BLACK.alpha(0.10)
        },
        border: if ctx.high_contrast {
            if ctx.dark {
                Color::WHITE.alpha(0.50)
            } else {
                Color::BLACK.alpha(0.35)
            }
        } else {
            Color::TRANSPARENT
        },
        fg,
        layer_opacity: if ctx.state == ControlState::Disabled {
            0.40
        } else {
            1.0
        },
        blend_layers,
    }
}

fn resolve_destructive(ctx: &ControlBgCtx) -> ControlBgSpec {
    // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` when `!window_active`.
    if !ctx.window_active {
        return resolve_bordered_neutral(ctx);
    }

    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let red_main = ctx.red_main;

    let base_a = if disabled {
        if ctx.dark { 0.12 } else { 0.10 }
    } else if pressed {
        0.28
    } else if hovered {
        if ctx.dark { 0.25 } else { 0.24 }
    } else if ctx.dark {
        0.22
    } else {
        0.20
    };
    let fill = red_main.alpha(base_a);
    let mod_layer = if ctx.dark {
        BlendFillLayer::new(srgb_hex(0x242424, base_a), FigmaBlendMode::LinearDodge)
    } else if pressed {
        BlendFillLayer::new(srgb_hex(0xD9D9D9, base_a), FigmaBlendMode::LinearBurn)
    } else {
        BlendFillLayer::new(Color::BLACK.alpha(0.10 * base_a), FigmaBlendMode::LinearBurn)
    };
    ControlBgSpec {
        fill,
        hover_overlay: red_main.alpha(0.06),
        press_overlay: red_main.alpha(0.10),
        border: if ctx.high_contrast {
            red_main
        } else {
            Color::TRANSPARENT
        },
        // `T3-P1-04`: Disabled text distinguishes ContentArea (`0.40`) vs Over-Glass (`0.25`).
        fg: if disabled {
            red_main.alpha(if ctx.over_glass { 0.25 } else { 0.40 })
        } else {
            red_main
        },
        layer_opacity: 1.0,
        blend_layers: [
            Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)),
            Some(mod_layer),
        ],
    }
}

fn resolve_prominent_destructive(ctx: &ControlBgCtx) -> ControlBgSpec {
    // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` (neutral fill & neutral ink)
    // across ALL states (including Disabled and Pressed) when `!window_active`.
    if !ctx.window_active {
        return resolve_bordered_neutral(ctx);
    }

    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let red_main = ctx.red_main;

    let base_blend = if ctx.over_glass {
        if ctx.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        }
    } else {
        FigmaBlendMode::Normal
    };

    let (fill, blend_layers) = match (ctx.dark, ctx.over_glass, pressed, hovered) {
        (false, false, true, _) => {
            let mod_c = srgb_hex(0xE6E6E6, 1.0);
            (
                blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearBurn),
                [
                    Some(BlendFillLayer::new(red_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearBurn)),
                ],
            )
        }
        (true, false, true, _) => {
            let mod_c = srgb_hex(0x090909, 1.0);
            (
                blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearDodge),
                [
                    Some(BlendFillLayer::new(red_main, FigmaBlendMode::Normal)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                ],
            )
        }
        (false, true, true, _) => {
            let mod_c = Color::BLACK.alpha(0.15);
            (
                over_color(mod_c, red_main),
                [
                    Some(BlendFillLayer::new(red_main, base_blend)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::Normal)),
                ],
            )
        }
        (true, true, true, _) => {
            let mod_c = Color::WHITE.alpha(0.15);
            (
                blend_srgb_over(red_main, mod_c, FigmaBlendMode::LinearDodge),
                [
                    Some(BlendFillLayer::new(red_main, base_blend)),
                    Some(BlendFillLayer::new(mod_c, FigmaBlendMode::LinearDodge)),
                ],
            )
        }
        (_, _, false, true) => {
            let tint = if ctx.dark {
                Color::WHITE.alpha(0.06)
            } else {
                Color::BLACK.alpha(0.06)
            };
            (
                over_color(tint, red_main),
                [
                    Some(BlendFillLayer::new(red_main, base_blend)),
                    Some(BlendFillLayer::new(tint, FigmaBlendMode::Normal)),
                ],
            )
        }
        (_, _, false, false) => (
            red_main,
            [Some(BlendFillLayer::new(red_main, base_blend)), None],
        ),
    };

    ControlBgSpec {
        fill,
        hover_overlay: if ctx.dark {
            Color::WHITE.alpha(0.06)
        } else {
            Color::BLACK.alpha(0.06)
        },
        press_overlay: if ctx.dark {
            Color::WHITE.alpha(if ctx.over_glass { 0.15 } else { 0.08 })
        } else {
            Color::BLACK.alpha(0.15)
        },
        border: if ctx.high_contrast {
            if ctx.dark {
                Color::WHITE.alpha(0.50)
            } else {
                Color::BLACK.alpha(0.35)
            }
        } else {
            Color::TRANSPARENT
        },
        fg: Color::WHITE,
        // `T3-P1-03`: Over-Glass Disabled is `0.50` (`4336:15032/15034`), ContentArea is `0.40`.
        layer_opacity: if disabled {
            if ctx.over_glass { 0.50 } else { 0.40 }
        } else {
            1.0
        },
        blend_layers,
    }
}

fn resolve_tinted(ctx: &ControlBgCtx) -> ControlBgSpec {
    // `T3-P0-01`: Collapse to neutral `_Control BG/Bordered` when `!window_active`.
    if !ctx.window_active {
        return resolve_bordered_neutral(ctx);
    }

    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let accent_main = ctx.accent_main;

    let base_a = if disabled {
        if ctx.dark { 0.10 } else { 0.12 }
    } else if pressed {
        0.28
    } else if hovered {
        if ctx.dark { 0.25 } else { 0.24 }
    } else if ctx.dark {
        0.22
    } else {
        0.20
    };
    let fill = accent_main.alpha(base_a);
    let mod_layer = if ctx.dark {
        BlendFillLayer::new(srgb_hex(0x141414, base_a), FigmaBlendMode::LinearDodge)
    } else {
        BlendFillLayer::new(srgb_hex(0xE6E6E6, base_a), FigmaBlendMode::LinearBurn)
    };
    ControlBgSpec {
        fill,
        hover_overlay: accent_main.alpha(0.06),
        press_overlay: accent_main.alpha(0.10),
        border: if ctx.high_contrast {
            accent_main
        } else {
            Color::TRANSPARENT
        },
        // `T3-P1-04`: Disabled text distinguishes ContentArea (`0.40`) vs Over-Glass (`0.25`).
        fg: if disabled {
            accent_main.alpha(if ctx.over_glass { 0.25 } else { 0.40 })
        } else {
            accent_main
        },
        layer_opacity: 1.0,
        blend_layers: [
            Some(BlendFillLayer::new(fill, FigmaBlendMode::Normal)),
            Some(mod_layer),
        ],
    }
}

fn resolve_toggle(ctx: &ControlBgCtx, on: bool) -> ControlBgSpec {
    // `T3-P0-03` (`Buttons - Toggle` `4341:8462` / `_Control BG/Bordered - Toggle` `4342:4097`):
    // - `On = True` keeps blue tint (`0.06/0.16/0.02`, Dark Over-Glass `0.09/0.16/0.03`) +
    //   blue ink (`#0088FF` Light / `#0091FF` Dark, Disabled `0.30/0.40`) across BOTH
    //   active and inactive windows, with zero border (`!high_contrast`) and `layer_opacity = 1.0`.
    // - `On = False` + `Pressed` previews the blue active fill (`0.16` / Light Over-Glass `0.15`)
    //   and blue ink (`accent_main`).
    // - `On = False` Idle/Hover/Disabled uses neutral `_Control BG/Bordered`, zero border;
    //   in `OverGlass`, Off toggle labels retain accent blue ink (`I502:7969` / `I4342:1974`).
    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    if on || (pressed && !disabled) {
        resolve_bordered_on(
            ctx,
            if on { ctx.state } else { ControlState::Pressed },
        )
    } else {
        let mut spec = resolve_bordered_neutral(ctx);
        if ctx.over_glass {
            spec.fg = if disabled {
                ctx.accent_main.alpha(0.30)
            } else {
                ctx.accent_main
            };
        }
        spec
    }
}

fn resolve_controls(ctx: &ControlBgCtx, on: bool) -> ControlBgSpec {
    // `_Control BG/Controls` (`4336:14948`, `T3-P1-05`, `T2-P2-01`):
    // - `On = False`: `Idle = 0.10`, `Clicked = 0.19`, `Disabled = 0.05`, zero stroke.
    // - `On = True, !window_active`: neutral `0.14` Idle / `0.19` Clicked / `0.05` Disabled, zero stroke.
    // - `On = True, window_active`: `Accents/Blue` (or `Accents - Vibrant/Blue` Over-Glass),
    //   Disabled `layer_opacity = 0.45`, zero stroke.
    let disabled = ctx.state == ControlState::Disabled;
    let pressed = ctx.state == ControlState::Pressed;
    let hovered = ctx.state == ControlState::Hover;
    let base_color = if ctx.dark { Color::WHITE } else { Color::BLACK };
    let vib_blend = if ctx.dark {
        FigmaBlendMode::LinearDodge
    } else {
        FigmaBlendMode::LinearBurn
    };
    if !on || !ctx.window_active {
        let a = if disabled {
            0.05
        } else if pressed {
            0.19
        } else if hovered {
            if on { 0.16 } else { 0.14 }
        } else if on {
            0.14
        } else {
            0.10
        };
        let fill = base_color.alpha(a);
        let layer_mode = if ctx.over_glass {
            vib_blend
        } else {
            FigmaBlendMode::Normal
        };
        ControlBgSpec {
            fill,
            hover_overlay: ctx.neutral_hover,
            press_overlay: ctx.neutral_press,
            border: if ctx.high_contrast {
                if ctx.dark {
                    Color::WHITE.alpha(0.55)
                } else {
                    Color::BLACK.alpha(0.55)
                }
            } else {
                Color::TRANSPARENT
            },
            fg: if disabled {
                ctx.palette.label_tertiary
            } else {
                ctx.palette.label_primary
            },
            layer_opacity: 1.0,
            blend_layers: [Some(BlendFillLayer::new(fill, layer_mode)), None],
        }
    } else {
        let base = if ctx.over_glass {
            ctx.accent_vib
        } else {
            ctx.accent_main
        };
        let mod_c = if pressed {
            if ctx.dark {
                srgb_hex(0x141414, 1.0)
            } else {
                srgb_hex(0xE6E6E6, 1.0)
            }
        } else if hovered {
            if ctx.dark {
                srgb_hex(0x0F0F0F, 1.0)
            } else {
                srgb_hex(0xECECEC, 1.0)
            }
        } else if ctx.dark {
            srgb_hex(0x0D0D0D, 1.0)
        } else {
            srgb_hex(0xF2F2F2, 1.0)
        };
        let fill = if pressed || hovered {
            blend_srgb_over(base, mod_c, vib_blend)
        } else {
            base
        };
        ControlBgSpec {
            fill,
            hover_overlay: if ctx.dark {
                Color::WHITE.alpha(0.06)
            } else {
                Color::BLACK.alpha(0.06)
            },
            press_overlay: if ctx.dark {
                Color::WHITE.alpha(0.12)
            } else {
                Color::BLACK.alpha(0.12)
            },
            border: if ctx.high_contrast {
                if ctx.dark {
                    Color::WHITE.alpha(0.55)
                } else {
                    Color::BLACK.alpha(0.35)
                }
            } else {
                Color::TRANSPARENT
            },
            fg: if ctx.accent == MacAccent::Yellow && !ctx.high_contrast {
                srgb_rgba(24, 24, 24, 0.92)
            } else {
                Color::WHITE
            },
            layer_opacity: if disabled { 0.45 } else { 1.0 },
            blend_layers: [
                Some(BlendFillLayer::new(base, FigmaBlendMode::Normal)),
                Some(BlendFillLayer::new(mod_c, vib_blend)),
            ],
        }
    }
}

/// Resolves the exact `_Control BG` state colors for any combination of:
/// `role` × `dark` × `high_contrast` × `accent` × `context` (`ContentArea / OverGlass`) ×
/// `state` (`Rest / Hover / Pressed / Focus / Disabled`) × `on` × `window_active`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_control_bg(
    role: ControlBgRole,
    dark: bool,
    high_contrast: bool,
    accent: MacAccent,
    context: SurfaceContext,
    state: ControlState,
    on: bool,
    window_active: bool,
) -> ControlBgSpec {
    let ctx = ControlBgCtx::new(dark, high_contrast, accent, context, state, window_active);
    match role {
        ControlBgRole::Bordered => {
            if on {
                resolve_bordered_on(&ctx, state)
            } else {
                resolve_bordered_neutral(&ctx)
            }
        }
        ControlBgRole::Prominent => resolve_prominent(&ctx),
        ControlBgRole::Destructive => resolve_destructive(&ctx),
        ControlBgRole::ProminentDestructive => resolve_prominent_destructive(&ctx),
        ControlBgRole::Tinted => resolve_tinted(&ctx),
        ControlBgRole::Toggle => resolve_toggle(&ctx, on),
        ControlBgRole::Controls => resolve_controls(&ctx, on),
    }
}
