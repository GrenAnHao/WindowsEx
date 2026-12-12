//! Field surface styling, GPU caret composition, and editor-layer wiring.

use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::{Color, El, Shadow, Spring, TextEdit, TextStyle, Tx, el, row};

use crate::materials::apply_input_focus_ring;
use crate::motion::MacMotion;
use crate::theme::{ControlState, GlassBackdropMode, MacTheme};
use crate::tokens::colors::{MacAccent, over_color, srgb_rgba};
use crate::tokens::glass::{InputSurfaceSpec, InputSurfaceState, input_surface_spec};
use crate::tokens::sizes::ControlSize;
use crate::tokens::typography::MacTypography;

use super::{
    BlinkLens, CARET_BREATHE_CYCLE, CARET_CORNER_RADIUS_DIP, CARET_TYPING_SOLID_MS, CARET_WIDTH_DIP,
    CaretBlinkState, EditHook, FocusActionChain, INPUT_FOCUS_SPRING, INPUT_HOVER_SPRING,
    KeyActionChain, TxActionChain, caret_height_dip, caret_y_dip, measure_edit_caret_x,
};
/// Official macOS 27 search field context/shape styles:
/// 1. [`SearchFieldStyle::ToolbarPill`] — `Toolbars/Search` (`r = 1000` capsule, 3-state smoked glass)
/// 2. [`SearchFieldStyle::ContentAreaPill`] — Content Area `Search Field` (`r = 100` pill, 3-state smoked glass)
/// 3. [`SearchFieldStyle::DialogRoundedRect`] — Save Dialog `Search Field` (`r = 8.0` squircle)
/// 4. [`SearchFieldStyle::Sidebar`] — Full-Height Sidebar `Search Field` (`h = 28.0`, `r = 8.0` squircle,
///    `8.0 DIP` left inset, `13.0 DIP` vector magnifying glass)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SearchFieldStyle {
    /// Full pill capsule (`r = 1000`) inside window toolbars (`Active=False` degrades to
    /// `GlassTier::SmallInactive` Vibrant flat surface).
    #[default]
    ToolbarPill,
    /// Full pill capsule (`r = 100`) inside Content Area views (`480:760`), with leading
    /// magnifying glass and focus-preserving circular `(×)` clear button.
    ContentAreaPill,
    /// Rounded-rectangle search field (`r = 8.0 DIP`, `4361:10588`) inside Save Dialogs & sheets.
    DialogRoundedRect,
    /// Full-height Sidebar search field (`h = 28.0 DIP`, `r = 8.0 DIP` superellipse, `8.0 DIP`
    /// left inset, `13.0 DIP` vector magnifying glass, smoked 3-state Liquid Glass backing).
    Sidebar,
}

/// Official macOS 27 field typography (`Global/Font Size` `10/11/13/13/13`, `SF Pro Medium 510`,
/// `lineHeight = 16.0pt`).
#[inline]
pub(super) fn field_text_style(size: ControlSize) -> TextStyle {
    MacTypography::control_label(size, false).lh(16.0)
}

/// High-contrast enabled text color ensuring `>= 4.5:1` legibility even directly over bright
/// 45° rainbow stripes beneath the `0.58` smoked glass resting fill.
#[inline]
pub(super) fn field_text_ink(theme: &MacTheme, enabled: bool) -> Color {
    if !enabled {
        return theme.palette().label_tertiary;
    }
    if theme.dark {
        if theme.high_contrast {
            Color::WHITE
        } else {
            srgb_rgba(250, 251, 255, 0.96)
        }
    } else if theme.high_contrast {
        Color::BLACK
    } else {
        srgb_rgba(20, 22, 28, 0.92)
    }
}

/// Calibrated Module 6 placeholder color: Dark `rgba(235, 235, 245, 0.45)` / Light accessible muted gray.
#[inline]
pub(super) fn field_placeholder_color(theme: &MacTheme, enabled: bool) -> Color {
    if !enabled {
        return theme.palette().label_quaternary;
    }
    if theme.dark {
        let a = if theme.high_contrast || theme.reduce_transparency {
            0.64
        } else {
            0.45
        };
        srgb_rgba(235, 235, 245, a)
    } else {
        let a = if theme.high_contrast || theme.reduce_transparency {
            0.68
        } else {
            0.54
        };
        srgb_rgba(60, 60, 67, a)
    }
}

/// Resolves `(static_alpha, attach_breathe_cycle)` for the independent GPU caret.
fn resolve_caret_paint(
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
    theme: &MacTheme,
) -> (f32, bool) {
    if let Some(dt) = elapsed_override {
        let enabled = blink.is_none_or(|b| b.blink_enabled());
        return (
            CaretBlinkState::alpha_for_dt(dt, enabled, theme.reduce_motion),
            false,
        );
    }
    if let Some(b) = blink {
        if b.deterministic_dt_secs().is_some() {
            return (b.alpha_at(Instant::now(), theme.reduce_motion), false);
        }
        if !b.blink_enabled() || theme.reduce_motion {
            return (1.0, false);
        }
        if b.is_solid_at(Instant::now()) {
            return (1.0, false);
        }
        return (1.0, true);
    }
    (1.0, !theme.reduce_motion)
}

/// Builds the independent `2.0 DIP × round(font_size * 1.22)` rounded-cap (`r = 1.0 DIP`)
/// `#007AFF` GPU caret primitive positioned at exact measured prefix width `caret_x` and centered
/// strictly on `y_mid = field_h * 0.5`.
fn build_gpu_caret(
    edit: &TextEdit,
    style: TextStyle,
    field_h: f32,
    avail_text_w: Option<f32>,
    theme: &MacTheme,
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
) -> El {
    let caret_h = caret_height_dip(style.size, field_h);
    let top = caret_y_dip(0.0, field_h, caret_h);
    let raw_x = measure_edit_caret_x(edit, style);
    let spaced_x = if raw_x > 0.0 { raw_x + 0.5 } else { 0.0 };
    let caret_x = match avail_text_w {
        Some(w) => spaced_x.clamp(0.0, (w - CARET_WIDTH_DIP).max(0.0)),
        None => spaced_x.max(0.0),
    };
    let (alpha, attach_cycle) = resolve_caret_paint(blink, elapsed_override, theme);
    let mut caret = el()
        .key("caret")
        .absolute(caret_x, top)
        .size(CARET_WIDTH_DIP, caret_h)
        .radius(CARET_CORNER_RADIUS_DIP)
        .fill(theme.accent_color().alpha(alpha.clamp(0.0, 1.0)))
        .transition(rune::Transition::none())
        .motion(Spring::NONE)
        .inert()
        .a11y_hidden();
    if attach_cycle {
        caret = caret.cycle(CARET_BREATHE_CYCLE);
    }
    caret
}

/// Composes the base fill + highlight sheen from an [`InputSurfaceSpec`].
#[inline]
fn compose_input_backing(spec: &InputSurfaceSpec, include_sheen: bool) -> Color {
    if include_sheen && spec.sheen.a > 0.0 {
        over_color(spec.sheen, spec.fill)
    } else {
        spec.fill
    }
}

/// Applies the Module 6 3-State High-Contrast Liquid Glass Input Surface Contract with the native
/// macOS 27 single-layer seamless Focus Ring (`apply_input_focus_ring`):
/// - **Rest** (`blur_sigma = 12.0 px`): smoked Dark/Light fill + sheen, `1.0 DIP` recessed top
///   inner shadow, subtle neutral border.
/// - **Hovered** (`120 ms` smooth transition): lifted smoked fill + brighter neutral border.
/// - **Focused** (`150 ms` spring transition): high-contrast Dark `rgba(34, 36, 46, 0.88)` / Light
///   `rgba(255, 255, 255, 0.96)`, directly replacing the resting neutral border with `1.0 DIP`
///   `#007AFF @ 0.88` plus a single continuous `0.0..+3.0 DIP` concentric outer halo (zero inner
///   grey stroke, zero black moat, zero floating cyan hairline).
///
/// Never puts `.clip_rounded(...)` on `el_in` (preserves unclipped outer `3.0 DIP` focus halo).
pub(super) fn field_surface(
    el_in: El,
    radius: f32,
    state: ControlState,
    invalid: bool,
    focused_override: bool,
    theme: &MacTheme,
) -> El {
    let disabled = state == ControlState::Disabled;
    let focused = !disabled && (state == ControlState::Focus || focused_override);
    let hovered = !disabled && !focused && state == ControlState::Hover;

    let rest_spec = input_surface_spec(
        InputSurfaceState::Rest,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );
    let hover_spec = input_surface_spec(
        InputSurfaceState::Hovered,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );
    let focus_spec = input_surface_spec(
        InputSurfaceState::Focused,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );

    let active_spec = if focused {
        focus_spec
    } else if hovered {
        hover_spec
    } else {
        rest_spec
    };

    let fill = if disabled {
        if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(32, 34, 42, 0.96)
            } else {
                srgb_rgba(244, 244, 247, 0.96)
            }
        } else {
            rest_spec.fill.alpha((rest_spec.fill.a * 0.65).clamp(0.28, 0.60))
        }
    } else if focused {
        // Unmistakable solid-brightened calm editing surface (`0.88` Dark / `0.96` Light).
        compose_input_backing(&focus_spec, false)
    } else {
        compose_input_backing(&active_spec, true)
    };

    let invalid_stroke = MacAccent::Red.color(theme.dark, theme.high_contrast);

    let stroke_color = if invalid && !disabled {
        invalid_stroke
    } else if disabled {
        active_spec.border_color.alpha(active_spec.border_color.a * 0.6)
    } else {
        active_spec.border_color
    };

    let motion = if focused {
        MacMotion::resolve_opacity(INPUT_FOCUS_SPRING, theme.reduce_motion)
    } else {
        MacMotion::resolve_opacity(INPUT_HOVER_SPRING, theme.reduce_motion)
    };

    let mut box_el = el_in
        .radius(radius)
        .continuous_corners()
        .fill(fill)
        .border(active_spec.border_width_dip, stroke_color)
        .token_motion(motion);

    if !theme.reduce_transparency
        && theme.backdrop_mode == GlassBackdropMode::InWindowBlur
        && active_spec.blur_sigma_px > 0.0
    {
        box_el = box_el.backdrop_blur(active_spec.blur_sigma_px);
    }

    if !disabled && !focused && !hovered {
        let hover_fill = compose_input_backing(&hover_spec, true);
        let hover_bdr = if invalid {
            invalid_stroke
        } else {
            hover_spec.border_color
        };
        box_el = box_el.hover_fill(hover_fill).hover_border(hover_bdr);
    }

    // Recessed `1.0 DIP` top inner shadow only when unfocused so the `#007AFF @ 0.88` focused top
    // stroke stays crisp and uniform with zero darkening.
    if !focused {
        box_el = box_el.box_shadow(Shadow {
            x: 0.0,
            y: active_spec.top_inner_shadow_dip,
            blur: 1.5,
            spread: 0.0,
            color: active_spec.top_inner_shadow,
            inset: true,
        });
    }

    if disabled {
        return box_el;
    }

    // Unified single-layer seamless Focus Ring: replaces border with `1.0 DIP #007AFF @ 0.88` and
    // emits one flush `0.0..+3.0 DIP` concentric outer halo (`r_ring = r_box + 3.0 DIP`).
    apply_input_focus_ring(box_el, focused, invalid, radius, theme)
}

pub(super) fn attach_edit_hooks(mut editor: El, hooks: Vec<EditHook>, disabled: bool) -> El {
    if !disabled {
        for hook in hooks {
            editor = hook(editor);
        }
    }
    editor
}

/// Wires automatic `CaretBlinkState::notify_activity()` + `500 ms` wake onto all input activity
/// channels (`change`, `selection`, `key`, `focus`, and `clear`).
pub(super) fn wire_caret_blink_lens<S: 'static>(
    lens: BlinkLens<S>,
    change: &mut TxActionChain,
    selection: &mut TxActionChain,
    keys: &mut KeyActionChain,
    focus: &mut FocusActionChain,
    clear: Option<&mut TxActionChain>,
) {
    let solid_dur = Duration::from_millis(CARET_TYPING_SOLID_MS);
    let l1 = Rc::clone(&lens);
    change.push_input_change(move |s: &mut S, tx: &mut Tx| {
        l1(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l2 = Rc::clone(&lens);
    selection.push_input_selection(move |s: &mut S, tx: &mut Tx| {
        l2(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l3 = Rc::clone(&lens);
    keys.push_observer(move |s: &mut S, tx: &mut Tx| {
        l3(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l4 = Rc::clone(&lens);
    focus.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
        if focused {
            l4(s).notify_activity();
            tx.wake_after(solid_dur);
        }
    });
    if let Some(clr) = clear {
        let l5 = lens;
        clr.push_press(false, move |s: &mut S, tx: &mut Tx| {
            l5(s).notify_activity();
            tx.wake_after(solid_dur);
        });
    }
}

/// Wraps `editor` and an optional independent GPU caret inside a shared origin container so
/// `caret_x = 0.0` ALWAYS matches the exact left edge of the text regardless of leading icons.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_editor_layer(
    editor: El,
    edit: &TextEdit,
    style: TextStyle,
    field_h: f32,
    avail_text_w: Option<f32>,
    show_caret: bool,
    theme: &MacTheme,
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
) -> El {
    let mut layer = row()
        .key("editor-layer")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(field_h)
        .center_y()
        .clip_rounded(0.0)
        .child(editor);
    if show_caret {
        layer = layer.child(build_gpu_caret(
            edit,
            style,
            field_h,
            avail_text_w,
            theme,
            blink,
            elapsed_override,
        ));
    }
    layer
}
