//! macOS 26-style frosted-glass floating Apps Launcher (`apps_launcher_view`) built purely with
//! declarative Rune primitives: immediate search bar, 8 category filter chips (`All` + 7
//! categories), Recently Launched row (`<= 6`), virtualized scrollable 6-column application grid,
//! keyboard arrow/`Enter`/`Escape` navigation, mouse-wheel scrolling, right-click "Pin to Dock" /
//! "Unpin from Dock" in-window menu, and mandatory `Reduce Motion` compliance (`<= 80 ms` pure
//! opacity fade or instant snap).

use rune::{Cx, El, Key, KeyEvent, Spring, Tx, col, el};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, GlassMaterialVariant, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, apply_unified_glass_surface, fg_muted,
    fg_primary, fg_secondary, popover_card_border, popover_card_fill, popover_hover_fill,
    popover_separator,
};
pub use crate::tokens::{
    APPS_LAUNCHER_CHIPS_HEIGHT_DIP, APPS_LAUNCHER_CORNER_RADIUS_DIP, APPS_LAUNCHER_GRID_COLUMNS,
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_INNER_RADIUS_DIP, APPS_LAUNCHER_MAX_RECENT,
    APPS_LAUNCHER_PADDING_DIP, APPS_LAUNCHER_RECENT_SECTION_HEIGHT_DIP,
    APPS_LAUNCHER_SCROLLBAR_GUTTER_DIP, APPS_LAUNCHER_SEARCH_HEIGHT_DIP,
    APPS_LAUNCHER_SECTION_HEADER_HEIGHT_DIP, APPS_LAUNCHER_TILE_GAP_DIP,
    APPS_LAUNCHER_TILE_HEIGHT_DIP, APPS_LAUNCHER_TILE_ICON_SIZE_DIP, APPS_LAUNCHER_TILE_WIDTH_DIP,
    APPS_LAUNCHER_WIDTH_DIP, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SOFT_CLIP_BOTTOM_DIP,
    POPOVER_SOFT_CLIP_EDGE_DIP,
};

#[path = "apps_launcher_sections/launchpad.rs"]
mod launchpad;
#[path = "apps_launcher_sections/model.rs"]
mod model;
#[path = "apps_launcher_sections/scrollbar.rs"]
mod scrollbar;
#[path = "apps_launcher_sections/sections.rs"]
mod sections;
#[path = "apps_launcher_sections/state.rs"]
mod state;
#[path = "apps_launcher_sections/transition.rs"]
mod transition;

pub use model::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherPinCallback,
    AppsLauncherQueryCallback, AppsLauncherSimpleCallback, AppsLauncherStringCallback,
    AppsLauncherSyncQueryCallback, AppsLauncherVisibleStartCallback,
};
pub use state::AppsLauncherState;
pub use transition::{LaunchpadAnimPhase, apps_launcher_poll};

#[cfg(test)]
use launchpad::compute_launchpad_grid_metrics;
#[cfg(test)]
use scrollbar::scrollbar_thumb_rect_for;
use scrollbar::build_scrollbar_track;
use sections::{
    LauncherThemeCtx, build_category_chips_row, build_grid_scroll_viewport,
    build_grid_section_header, build_recent_section, build_search_bar, build_tile_context_menu,
    reveal_selected_row,
};

const APPS_LAUNCHER_SCROLL_KEY: &str = "apps-launcher-grid-scroll";

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    #[inline]
    pub(super) fn chip_inactive_bg(dark: bool) -> Color {
        if dark {
            Color::WHITE.alpha(0.08)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        }
    }
}

#[inline]
pub(super) fn scrollbar_thumb_tint_spring(reduce_motion: bool) -> Spring {
    if reduce_motion {
        Spring::new(0.01, 0.0)
    } else {
        Spring::new(0.14, 0.0)
    }
}

fn build_launcher_card(s: &AppsLauncherState, clipped_content: El, dark: bool, scale: f32) -> El {
    let margin = s.shadow_margin_dip.max(0.0);
    let mut card_shell = apply_unified_glass_surface(
        col()
            .key(format!("apps-launcher-card-{}", s.open_generation))
            .radius(APPS_LAUNCHER_CORNER_RADIUS_DIP),
        GlassMaterialVariant::Regular,
        dark,
        s.reduce_transparency,
        s.glass_effect_style,
        s.glass_refraction_strength,
    );
    card_shell = if margin > 0.0 {
        apply_floating_elevation_shadow(
            card_shell.size(APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
            FloatingElevation::Panel,
            dark,
        )
    } else {
        card_shell.w_full().h_full()
    };

    if s.reduce_transparency || s.glass_effect_style != GlassEffectStyle::LiquidGlass {
        card_shell = apply_popover_dual_hairline_bezel_with_accessibility(
            card_shell,
            scale,
            dark,
            s.reduce_transparency,
        );
    }
    card_shell
        .origin(0.5, 0.0)
        .live_scale(&s.enter_scale)
        .live_opacity(&s.enter_opacity)
        .child(clipped_content)
}

fn wrap_launcher_root(card: El, margin: f32) -> El {
    let root = el()
        .key("apps-launcher-root")
        .w_full()
        .h_full()
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(
            |state: &mut AppsLauncherState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
                Key::Escape => {
                    if state.context_menu_app_id.is_some() {
                        state.dismiss_tile_context_menu();
                    } else if let Some(cb) = &state.callbacks.on_dismiss {
                        cb();
                    }
                    true
                }
                Key::Left if !state.query.focused => {
                    state.move_left();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Right if !state.query.focused => {
                    state.move_right();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Up if !state.query.focused => {
                    state.move_up();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Down if !state.query.focused => {
                    state.move_down();
                    reveal_selected_row(state, tx);
                    true
                }
                Key::Enter if !state.query.focused => {
                    state.activate_selected();
                    true
                }
                _ => false,
            },
        );

    if margin > 0.0 {
        let outer_pad = 1.0_f32.min(margin);
        let inner_pad = (margin - outer_pad).max(0.0);
        let shadow_clip = el()
            .key("apps-launcher-shadow-clip")
            .w_full()
            .h_full()
            .clip_fade(
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_BOTTOM_DIP,
            )
            .padding(inner_pad)
            .child(card);
        root.padding(outer_pad).child(shadow_clip)
    } else {
        root.child(card)
    }
}

/// Declarative Rune view for the Apps Launcher (classic fullscreen paged Launchpad when
/// `s.fullscreen_launchpad` is `true`, or compact floating grid card when `false`).
pub fn apps_launcher_view(s: &AppsLauncherState, cx: &mut Cx<AppsLauncherState>) -> El {
    if s.fullscreen_launchpad {
        return launchpad::build_fullscreen_launchpad_view(s, cx);
    }
    let dark = s.dark;
    let scale = cx.env().scale.max(0.5);
    let ctx = LauncherThemeCtx {
        dark,
        scale,
        reduce_transparency: s.reduce_transparency,
        strings: s.locale.strings(),
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        hover_bg: popover_hover_fill(dark),
        sep: popover_separator(dark),
        card_well: popover_card_fill(dark),
        card_border: popover_card_border(dark),
    };

    let search_bar = build_search_bar(s, &ctx);
    let chips_row = build_category_chips_row(s, &ctx);

    // Assemble card interior vertically (`min_h(0.0)` allows the scroll viewport below to bound).
    let mut inner = col()
        .key("apps-launcher-inner")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(APPS_LAUNCHER_PADDING_DIP)
        .gap(8.0)
        .child(search_bar)
        .child(chips_row);

    // 3. Optional Recently Launched row (up to 6 recent launches when query is empty & `All` selected).
    if s.should_show_recent_row() {
        inner = inner.child(build_recent_section(s, &ctx));
    }

    // 4. Main application grid section header + virtualized scrollable 6-column viewport.
    let visible = s.visible_apps();
    let section_header = build_grid_section_header(s, visible.len(), &ctx);
    let scroll_viewport = build_grid_scroll_viewport(s, &visible, &ctx);
    let scrollbar_track = build_scrollbar_track(s);

    let grid_container = el()
        .key("apps-launcher-grid-viewport")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroll_viewport)
        .child(scrollbar_track);

    inner = inner.child(section_header).child(grid_container);

    // 5. Wrap card content + optional in-card right-click "Pin to Dock" / "Unpin from Dock" menu.
    let mut clipped_content = el()
        .key("apps-launcher-card-clip")
        .w_full()
        .h_full()
        .radius(APPS_LAUNCHER_CORNER_RADIUS_DIP)
        .clip_rounded(APPS_LAUNCHER_CORNER_RADIUS_DIP)
        .child(inner);

    if let Some(ref target_id) = s.context_menu_app_id {
        clipped_content = clipped_content.child(build_tile_context_menu(s, target_id, &ctx));
    }

    let card = build_launcher_card(s, clipped_content, dark, scale);
    wrap_launcher_root(card, s.shadow_margin_dip.max(0.0))
}

#[cfg(test)]
mod tests;
