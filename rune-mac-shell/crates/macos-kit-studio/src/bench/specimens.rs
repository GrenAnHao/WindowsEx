use macos_kit::controls::{MacDial, MacSegmentedControl, MacSlider, MacSwitch, SegmentedStyle};
use macos_kit::{ControlSize, ControlState, GlassBackdropMode, MacTheme, SurfaceContext};
use rune::{El, el};

use super::types::BenchKind;

/// Exact 30-instance coordinate table extracted from `docs/macos27-audit/trees/switches_exact_coords.json`
/// (`Light Examples 478:932` & `Dark Examples 4347:10671`, board origin `(0, 0)`, `380×380`).
#[derive(Clone, Copy)]
struct FigmaSwitchInstanceSpec {
    rel_x: f32,
    rel_y: f32,
    size: ControlSize,
    on: bool,
    state: ControlState,
    disabled: bool,
    slug: &'static str,
}

const FIGMA_SWITCH_SPECS: [FigmaSwitchInstanceSpec; 30] = [
    // Row 1: Off Idle (y = 20.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 20.0, size: ControlSize::Mini, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 20.0, size: ControlSize::Small, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 20.0, size: ControlSize::Medium, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 20.0, size: ControlSize::Large, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 20.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-4" },
    // Row 2: Off Clicked (y = 80.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 80.0, size: ControlSize::Mini, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 80.0, size: ControlSize::Small, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 80.0, size: ControlSize::Medium, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 80.0, size: ControlSize::Large, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 80.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-4" },
    // Row 3: Off Disabled (y = 140.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 140.0, size: ControlSize::Mini, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 140.0, size: ControlSize::Small, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 140.0, size: ControlSize::Medium, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 140.0, size: ControlSize::Large, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 140.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-4" },
    // Row 4: On Idle (y = 200.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 200.0, size: ControlSize::Mini, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 200.0, size: ControlSize::Small, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 200.0, size: ControlSize::Medium, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 200.0, size: ControlSize::Large, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 200.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-4" },
    // Row 5: On Clicked (y = 260.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 260.0, size: ControlSize::Mini, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 260.0, size: ControlSize::Small, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 260.0, size: ControlSize::Medium, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 260.0, size: ControlSize::Large, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 260.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-4" },
    // Row 6: On Disabled (y = 320.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 320.0, size: ControlSize::Mini, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 320.0, size: ControlSize::Small, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 320.0, size: ControlSize::Medium, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 320.0, size: ControlSize::Large, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 320.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-4" },
];

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `478:932` / `4347:10671` (`380×380`).
pub fn build_switches_specimen(theme: &MacTheme) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Switches.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-switches-rune")
        .size(380.0, 380.0)
        .fill(bg);

    for item in FIGMA_SWITCH_SPECS {
        let sw = MacSwitch::new(item.on)
            .key(format!("bench-sw-{}", item.slug))
            .label(format!("Switch {}", item.slug))
            .hide_label()
            .size(item.size)
            .state(item.state)
            .disabled(item.disabled)
            .build(&base_theme)
            .absolute(item.rel_x, item.rel_y);
        canvas = canvas.child(sw);
    }
    canvas
}

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `293:1110` / `4348:4625` (`1140×650`).
pub fn build_sliders_specimen(theme: &MacTheme) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Sliders.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-sliders-rune")
        .size(1140.0, 650.0)
        .fill(bg);

    let active_rows: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 30.0),
        (ControlSize::Small, 70.0),
        (ControlSize::Medium, 110.0),
        (ControlSize::Large, 150.0),
        (ControlSize::ExtraLarge, 190.0),
    ];
    let inactive_rows: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 251.0),
        (ControlSize::Small, 291.0),
        (ControlSize::Medium, 331.0),
        (ControlSize::Large, 371.0),
        (ControlSize::ExtraLarge, 411.0),
    ];
    let cols: [(f32, bool, Option<usize>, ControlState, &str); 8] = [
        (30.0, false, None, ControlState::Rest, "cont-idle"),
        (150.0, false, None, ControlState::Pressed, "cont-click"),
        (310.0, true, None, ControlState::Rest, "cb-idle"),
        (430.0, true, None, ControlState::Pressed, "cb-click"),
        (600.0, false, Some(5), ControlState::Rest, "tick-idle"),
        (720.0, false, Some(5), ControlState::Pressed, "tick-click"),
        (880.0, true, Some(5), ControlState::Rest, "cbt-idle"),
        (1000.0, true, Some(5), ControlState::Pressed, "cbt-click"),
    ];

    for (win_active, row_set, group_slug) in [
        (true, &active_rows, "act"),
        (false, &inactive_rows, "inact"),
    ] {
        for &(sz, y) in row_set {
            for &(x, center_biased, ticks, st, col_slug) in &cols {
                let sl = MacSlider::new(
                    format!("bench-sl-{group_slug}-{col_slug}-{}", sz.index()),
                    0.75,
                )
                .label(format!("Slider {group_slug} {col_slug} {}", sz.short_label()))
                .hide_label()
                .size(sz)
                .width(100.0)
                .center_biased(center_biased)
                .ticks(ticks)
                .edge_to_edge_scale(true)
                .state(st)
                .dragging(st == ControlState::Pressed)
                .window_active(win_active)
                .build(&base_theme)
                .absolute(x, y);
                canvas = canvas.child(sl);
            }
        }
    }

    // Bottom-left 3 × 5 `Dial (Circular Slider)` matrix (`y = 500, 542, 584`, 12 o'clock = `180.0`).
    let dial_cols: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 30.0),
        (ControlSize::Small, 68.0),
        (ControlSize::Medium, 106.0),
        (ControlSize::Large, 144.0),
        (ControlSize::ExtraLarge, 190.0),
    ];
    let dial_rows: [(f32, ControlState, bool, &str); 3] = [
        (500.0, ControlState::Rest, false, "idle"),
        (542.0, ControlState::Pressed, false, "click"),
        (584.0, ControlState::Disabled, true, "dis"),
    ];
    for (y, st, dis, rslug) in dial_rows {
        for (sz, x) in dial_cols {
            let d = MacDial::new(format!("bench-dial-{rslug}-{}", sz.index()), 180.0)
                .label(format!("Dial {rslug} {}", sz.short_label()))
                .hide_label()
                .size(sz)
                .state(st)
                .disabled(dis)
                .build(&base_theme)
                .absolute(x, y);
            canvas = canvas.child(d);
        }
    }
    canvas
}

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `4346:8879` / `4346:8895` (`340×220`).
pub fn build_segmented_specimen(theme: &MacTheme, style: SegmentedStyle) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Segmented.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-segmented-rune")
        .size(340.0, 220.0)
        .fill(bg);

    let rows: [(ControlSize, f32, f32, f32); 5] = [
        (ControlSize::Mini, 20.0, 20.0, 190.0),
        (ControlSize::Small, 20.0, 50.0, 222.0),
        (ControlSize::Medium, 20.0, 80.0, 270.0),
        (ControlSize::Large, 20.0, 120.0, 288.0),
        (ControlSize::ExtraLarge, 20.0, 160.0, 308.0),
    ];
    let labels = ["Label", "Label", "Label", "Label", "Label"];
    for (sz, x, y, w) in rows {
        let seg = MacSegmentedControl::new(&labels, Some(2))
            .key(format!("bench-seg-{}", sz.index()))
            .size(sz)
            .style(style)
            .width(w)
            .build(&base_theme)
            .absolute(x, y);
        canvas = canvas.child(seg);
    }
    canvas
}

/// Builds the live Rune specimen for `kind`.
pub fn build_specimen(kind: BenchKind, theme: &MacTheme, seg_style: SegmentedStyle) -> El {
    match kind {
        BenchKind::Switches => build_switches_specimen(theme),
        BenchKind::Sliders => build_sliders_specimen(theme),
        BenchKind::Segmented => build_segmented_specimen(theme, seg_style),
    }
}
