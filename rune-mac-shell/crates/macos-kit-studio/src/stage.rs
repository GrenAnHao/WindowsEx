//! Central Studio stage: 4 switchable procedural backdrops, 3-band showcase helpers,
//! `El::time_scale` wrapping, and native `MacScrollArea` hosting.

use macos_kit::containers::MacScrollArea;
use macos_kit::materials::{apply_bento_card, apply_elevation_shadow, apply_liquid_glass};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::{FloatingElevation, GlassTier, ScrollEdgeStyle};
use macos_kit::tokens::sizes::ControlSize;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlState, GlassBackdropMode, MacLanguage, MacTheme, SurfaceContext};
use rune::{Color, El, Spring, Transition, col, el, row, spacer, text};

use crate::state::{STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop, StudioPageId, StudioState};

/// Returns whether the backdrop itself is visually dark behind stage headings.
#[inline]
pub fn stage_backdrop_is_dark(backdrop: StudioBackdrop, theme_dark: bool) -> bool {
    match backdrop {
        StudioBackdrop::VividTahoeWallpaper => theme_dark,
        StudioBackdrop::PureWhite => false,
        StudioBackdrop::DarkMatte => true,
        StudioBackdrop::SplitLightDark => false,
    }
}

/// Returns `(primary, secondary, tertiary)` label colors readable directly over `backdrop`.
#[inline]
pub fn stage_heading_colors(backdrop: StudioBackdrop, theme: &MacTheme) -> (Color, Color, Color) {
    let dark_bg = stage_backdrop_is_dark(backdrop, theme.dark);
    let pal = MacTheme::light()
        .with_dark(dark_bg)
        .with_high_contrast(theme.high_contrast)
        .palette();
    (pal.label_primary, pal.label_secondary, pal.label_tertiary)
}

/// Renders one of the 4 switchable procedural stage backdrops (zero raw PNG files).
#[allow(clippy::too_many_lines)]
pub fn build_backdrop(backdrop: StudioBackdrop, theme_dark: bool) -> El {
    match backdrop {
        StudioBackdrop::VividTahoeWallpaper => {
            if theme_dark {
                // Lush full-viewport nocturnal Lake Tahoe aurora mesh (top + mid + lower fields)
                // providing rich color refraction for InWindowBlur Liquid Glass surfaces.
                el().key("stage-backdrop-vivid")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .linear_gradient(
                        2.35,
                        [
                            (0.0, srgb_rgba(14, 29, 64, 1.0)),
                            (0.48, srgb_rgba(34, 24, 72, 1.0)),
                            (1.0, srgb_rgba(16, 32, 58, 1.0)),
                        ],
                    )
                    .child(
                        el().pin(Some(-80.0), Some(-90.0), None, None)
                            .size(660.0, 620.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(24, 152, 255, 0.78)),
                                    (0.55, srgb_rgba(0, 122, 255, 0.34)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(None, Some(-60.0), Some(-60.0), None)
                            .size(620.0, 560.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(52, 216, 224, 0.56)),
                                    (0.55, srgb_rgba(40, 180, 210, 0.22)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(Some(240.0), Some(180.0), None, None)
                            .size(680.0, 600.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(191, 90, 242, 0.56)),
                                    (0.52, srgb_rgba(255, 55, 118, 0.28)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(Some(-40.0), None, None, Some(-100.0))
                            .size(640.0, 540.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(48, 209, 152, 0.50)),
                                    (0.55, srgb_rgba(10, 132, 255, 0.24)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(None, None, Some(-50.0), Some(-90.0))
                            .size(660.0, 540.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(255, 92, 132, 0.54)),
                                    (0.55, srgb_rgba(110, 86, 245, 0.28)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
            } else {
                // Luminous sunlit Tahoe sky & alpine lake pastel-vivid watercolor mesh.
                el().key("stage-backdrop-vivid")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .linear_gradient(
                        2.25,
                        [
                            (0.0, srgb_rgba(182, 222, 255, 1.0)),
                            (0.52, srgb_rgba(246, 214, 238, 1.0)),
                            (1.0, srgb_rgba(196, 238, 240, 1.0)),
                        ],
                    )
                    .child(
                        el().pin(Some(-60.0), Some(-60.0), None, None)
                            .size(640.0, 580.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(0, 146, 255, 0.52)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(None, Some(80.0), Some(-40.0), None)
                            .size(620.0, 580.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(255, 136, 92, 0.46)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(Some(220.0), None, None, Some(-80.0))
                            .size(660.0, 540.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(52, 211, 153, 0.40)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
                    .child(
                        el().pin(None, None, Some(140.0), Some(-60.0))
                            .size(560.0, 520.0)
                            .radial_gradient(
                                [0.5, 0.5],
                                0.5,
                                [
                                    (0.0, srgb_rgba(168, 85, 247, 0.34)),
                                    (1.0, Color::TRANSPARENT),
                                ],
                            ),
                    )
            }
        }
        StudioBackdrop::PureWhite => el()
            .key("stage-backdrop-white")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(srgb_rgba(248, 247, 244, 1.0)),
        StudioBackdrop::DarkMatte => el()
            .key("stage-backdrop-dark")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(srgb_rgba(18, 20, 27, 1.0)),
        StudioBackdrop::SplitLightDark => col()
            .key("stage-backdrop-split")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .child(
                el().w_full()
                    .h_frac(0.5)
                    .fill(srgb_rgba(248, 247, 244, 1.0)),
            )
            .child(
                el().w_full()
                    .grow(1.0)
                    .fill(srgb_rgba(18, 21, 30, 1.0)),
            ),
    }
}

/// Theme polarity matched to the top region of `backdrop` so page-header badges always maintain
/// WCAG AA contrast even when Dark mode views `PureWhite` or `SplitLightDark`.
#[inline]
pub fn header_badge_theme(backdrop: StudioBackdrop, theme: &MacTheme) -> MacTheme {
    theme.with_dark(stage_backdrop_is_dark(backdrop, theme.dark))
}

/// Top hero header for every workbench page inside the stage.
pub fn page_header(
    page: StudioPageId,
    theme: &MacTheme,
    backdrop: StudioBackdrop,
    right_badge: Option<El>,
) -> El {
    let (title_c, sub_c, _) = stage_heading_colors(backdrop, theme);
    let mut header = row()
        .key(format!("page-header-{}", page.slug()))
        .w_full()
        .items_center()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(page.title(theme.language))
                        .font(MacTypography::style(MacTextRole::LargeTitle, true))
                        .color(title_c),
                )
                .child(
                    text(page.subtitle(theme.language))
                        .font(MacTypography::style(MacTextRole::Callout, false))
                        .color(sub_c)
                        .wrap(),
                ),
        );

    if let Some(badge) = right_badge {
        header = header.child(badge);
    }
    header
}

/// Context-aware surface card hosting a gallery band (`ContentArea` refined translucent glass-tinted
/// Bento surface or `OverGlass` clear Liquid Glass card, falling back to matte opaque under
/// `reduce_transparency`). Always uses `Spring::NONE` on structural card layout so size/height changes
/// under `0.00x Freeze` never desynchronize sibling card positions.
pub fn stage_card(
    title: impl Into<String>,
    subtitle: Option<&str>,
    theme: &MacTheme,
    content: El,
) -> El {
    stage_card_with_header_actions(title, subtitle, None, theme, content)
}

/// Variant of [`stage_card`] placing local specimen controls cleanly on the trailing side of the
/// card header so top-level trigger strips stay uncluttered.
pub fn stage_card_with_header_actions(
    title: impl Into<String>,
    subtitle: Option<&str>,
    header_actions: Option<El>,
    theme: &MacTheme,
    content: El,
) -> El {
    let palette = theme.palette();
    let title_s = title.into();
    let card_key = format!("stage-card-{title_s}");
    let mut title_col = col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(
        text(title_s)
            .font(MacTypography::style(MacTextRole::Headline, false))
            .color(palette.label_primary),
    );
    if let Some(sub) = subtitle {
        title_col = title_col.child(
            text(sub)
                .font(MacTypography::style(MacTextRole::Footnote, false))
                .color(palette.label_secondary)
                .wrap(),
        );
    }

    let hdr = if let Some(actions) = header_actions {
        row()
            .w_full()
            .gaps(12.0, 8.0)
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(title_col)
            .child(actions)
    } else {
        title_col
    };

    let inner = col()
        .key(card_key)
        .motion(Spring::NONE)
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .child(hdr)
        .child(content);

    if theme.context == SurfaceContext::OverGlass {
        apply_elevation_shadow(
            apply_liquid_glass(inner.radius(18.0), GlassTier::MediumLarge, theme).radius(18.0),
            FloatingElevation::Popover,
            theme.dark,
        )
    } else if theme.reduce_transparency {
        let border = if theme.high_contrast {
            palette.label_tertiary
        } else if theme.dark {
            Color::WHITE.alpha(0.18)
        } else {
            Color::BLACK.alpha(0.14)
        };
        inner
            .radius(18.0)
            .continuous_corners()
            .fill(theme.surface_fill())
            .border(theme.hairline_dip(), border)
    } else {
        // Refined Tahoe translucent glass card so aurora light gently breathes through content bands
        // while keeping WCAG AA contrast rock-solid across dark, white, and split backdrops.
        let (top_fill, bot_fill) = if theme.dark {
            (srgb_rgba(28, 32, 44, 0.70), srgb_rgba(18, 20, 30, 0.76))
        } else {
            (srgb_rgba(255, 255, 255, 0.84), srgb_rgba(246, 248, 253, 0.78))
        };
        let (rim_top, rim_bot) = if theme.dark {
            (
                Color::WHITE.alpha(if theme.high_contrast { 0.34 } else { 0.22 }),
                Color::WHITE.alpha(if theme.high_contrast { 0.16 } else { 0.06 }),
            )
        } else {
            (
                Color::WHITE.alpha(0.92),
                Color::BLACK.alpha(if theme.high_contrast { 0.22 } else { 0.10 }),
            )
        };
        let outer_ring = if theme.dark {
            Color::BLACK.alpha(0.30)
        } else {
            Color::BLACK.alpha(0.10)
        };
        let mut card = inner
            .radius(18.0)
            .continuous_corners()
            .gradient(top_fill, bot_fill)
            .border_gradient(theme.hairline_dip(), rim_top, rim_bot)
            .outline(theme.hairline_dip(), 0.0, outer_ring);
        if theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
            card = card.backdrop_blur(18.0);
        }
        apply_elevation_shadow(card, FloatingElevation::Popover, theme.dark)
    }
}

/// Compact inner Bento sub-card used inside `stage_card` for grouping variants without double blur.
pub fn inner_bento_panel(title: impl Into<String>, active: bool, theme: &MacTheme, body: El) -> El {
    inner_bento_panel_with_header(title, active, None, theme, body)
}

/// Variant of [`inner_bento_panel`] placing local toggles/selectors right inside the specimen header.
pub fn inner_bento_panel_with_header(
    title: impl Into<String>,
    active: bool,
    header_actions: Option<El>,
    theme: &MacTheme,
    body: El,
) -> El {
    let palette = theme.palette();
    let title_el = text(title.into())
        .font(MacTypography::style(MacTextRole::Subheadline, true))
        .color(palette.label_secondary);
    let hdr = if let Some(actions) = header_actions {
        row()
            .w_full()
            .gaps(10.0, 6.0)
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(title_el)
            .child(actions)
    } else {
        title_el
    };
    let card = col()
        .padding(14.0)
        .gap(10.0)
        .radius(12.0)
        .child(hdr)
        .child(body);
    apply_bento_card(card, active, theme)
}

/// Canonical 5-entry forced state sequence (`Rest / Hover / Pressed / Focus / Disabled`).
pub const MATRIX_STATES: [ControlState; 5] = [
    ControlState::Rest,
    ControlState::Hover,
    ControlState::Pressed,
    ControlState::Focus,
    ControlState::Disabled,
];

/// Localized label for a [`ControlState`] column.
#[inline]
pub const fn state_label(state: ControlState, lang: MacLanguage) -> &'static str {
    match (state, lang) {
        (ControlState::Rest, MacLanguage::En) => "Rest",
        (ControlState::Rest, MacLanguage::Zh) => "静息",
        (ControlState::Hover, MacLanguage::En) => "Hover",
        (ControlState::Hover, MacLanguage::Zh) => "悬停",
        (ControlState::Pressed, MacLanguage::En) => "Pressed",
        (ControlState::Pressed, MacLanguage::Zh) => "按下",
        (ControlState::Focus, MacLanguage::En) => "Focus",
        (ControlState::Focus, MacLanguage::Zh) => "聚焦",
        (ControlState::Disabled, MacLanguage::En) => "Disabled",
        (ControlState::Disabled, MacLanguage::Zh) => "禁用",
    }
}

/// Builds a 5-size horizontal scale strip (`Mini .. ExtraLarge`) using `render_for_size`.
pub fn build_five_size_strip(
    theme: &MacTheme,
    mut render_for_size: impl FnMut(ControlSize) -> El,
) -> El {
    let palette = theme.palette();
    let mut strip = row().w_full().gaps(14.0, 12.0).flex_wrap().items_end();
    for sz in ControlSize::ALL {
        let lbl = match theme.language {
            MacLanguage::En => sz.mode_name(),
            MacLanguage::Zh => sz.label_zh(),
        };
        strip = strip.child(
            col()
                .gap(6.0)
                .items_start()
                .child(render_for_size(sz))
                .child(
                    text(lbl)
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                ),
        );
    }
    strip
}

/// Builds a forced 5-state row (`Rest / Hover / Pressed / Focus / Disabled`) using `render_for_state`.
pub fn build_forced_state_row(
    row_title: &str,
    theme: &MacTheme,
    mut render_for_state: impl FnMut(ControlState) -> El,
) -> El {
    let palette = theme.palette();
    let mut cells = row().w_full().gaps(12.0, 10.0).flex_wrap().items_center();
    for st in MATRIX_STATES {
        cells = cells.child(
            col()
                .gap(5.0)
                .items_start()
                .child(render_for_state(st))
                .child(
                    text(state_label(st, theme.language))
                        .font(MacTypography::style(MacTextRole::Caption2, false))
                        .color(palette.label_tertiary),
                ),
        );
    }
    col()
        .w_full()
        .gap(6.0)
        .child(
            text(row_title.to_owned())
                .font(MacTypography::style(MacTextRole::Subheadline, true))
                .color(palette.label_secondary),
        )
        .child(cells)
}

/// Hosts `page_content` inside a native `MacScrollArea` extending beneath the floating `46pt`
/// frosted glass top toolbar (`pt = 46 + 16 = 62pt`) for live scroll-under blur penetration and a
/// native right-edge `Overlay Scrollbar` inset below the toolbar.
///
/// Deliberately keeps structural layout containers un-frozen (`Spring::NONE`) so switching
/// `ControlSize` or `MenuBarHeightMode` while `El::time_scale == 0.0` (Freeze) never desynchronizes
/// sibling card layout positions. Floating overlays mount in Window-Level Plane B (`main.rs`).
pub fn build_stage(state: &StudioState, page_content: El) -> El {
    let mut stage = el()
        .key("studio-stage")
        .motion(Spring::NONE)
        .transition(Transition::none())
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0);

    // Module 4 (0 ms Atomic Route Switch): during a sidebar route-switch commit, snap all
    // mounting/unmounting subtrees inside `studio-stage` immediately (`scene.unmount` on old page,
    // `Mount::Initial` on new page) so zero exiting nodes ever cross-fade or ghost into glass
    // widgets, while keeping the left sidebar active selection pill outside `studio-stage` free
    // to animate smoothly and preserving in-page control springs on subsequent frames.
    if state.route_cut_frames > 0 {
        stage = stage.instant_changes();
    }

    // For PureWhite / DarkMatte / SplitLightDark test backdrops, paint the crisp stage test surface
    // cleanly inside the stage viewport while VividTahoeWallpaper flows seamlessly window-wide.
    if state.backdrop != StudioBackdrop::VividTahoeWallpaper {
        stage = stage.child(build_backdrop(state.backdrop, state.theme.dark));
    }

    // The Optical & Physics Lab owns its full-viewport precision-instrument split layout
    // (fixed 320 DIP independently scrollable right tuning rack + non-scrolling 726 DIP center lab).
    if state.active_page == StudioPageId::MotionLab {
        let lab_body = el()
            .key("stage-body-motion-lab")
            .motion(Spring::NONE)
            .transition(Transition::none())
            .w_full()
            .h_full()
            .min_h(0.0)
            .pt(STUDIO_TOPBAR_HEIGHT_DIP)
            .child(page_content);
        return stage.child(lab_body);
    }

    let scroll_body = col()
        .key(format!("stage-body-{}", state.active_page.slug()))
        .motion(Spring::NONE)
        .transition(Transition::none())
        .w_full()
        .pt(STUDIO_TOPBAR_HEIGHT_DIP + 16.0)
        .pr(22.0)
        .pb(22.0)
        .pl(22.0)
        .gap(16.0)
        .child(page_content)
        .child(spacer().h(28.0));

    let scroller = MacScrollArea::new("studio-stage-scroll", scroll_body)
        .state(&state.stage_scroll)
        .edge_style(ScrollEdgeStyle::Soft)
        .scrollbar_top_inset(STUDIO_TOPBAR_HEIGHT_DIP)
        .grow(1.0)
        .build(&state.theme);

    stage.child(scroller)
}
