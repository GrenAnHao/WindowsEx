use macos_optical::{AnalyticDotSpec, MacosOpticalElExt, SquircleIconSpec};
use rune::{
    Align, Anim, Color, El, Icon, Shadow, SurfaceFit, TextStyle, Transition, Tx, col, el, icon,
    row, text,
};

use crate::colors::{
    accent_blue, adaptive_running_dot_color, fallback_monogram, fallback_tile_gradient,
};
use crate::i18n::UiLocale;
use crate::motion::{
    GLASS_PRESS_DOCK_ICON_SCALE, SPRING_GLASS_PRESS_DOWN, SPRING_GLASS_PRESS_RELEASE,
};
use crate::state::{
    DOCK_BACKGROUND_RESIDENT_DOT_ALPHA, DockItemState, DockMotionSlot, DockState,
    DownloadsStackViewState, RecycleBinViewState,
};
use crate::tokens::{
    DOCK_BADGE_FONT_SIZE_DIP, DOCK_BADGE_HEIGHT_DIP, DOCK_BADGE_MIN_WIDTH_DIP,
    DOCK_ICON_BASE_SIZE_DIP,
};

use super::layout_metrics::DockScaleMetrics;
use super::palette;

static TRASH_EMPTY_ICON: Icon = Icon {
    name: "dock-trash-empty",
    view: 24.0,
    body: r#"<path d="M5 7h14M9.2 7V5.3a1.3 1.3 0 0 1 1.3-1.3h3a1.3 1.3 0 0 1 1.3 1.3V7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M6.8 7l1 11.4a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6L17.2 7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10.2 10.5v5.8M13.8 10.5v5.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

static TRASH_FULL_ICON: Icon = Icon {
    name: "dock-trash-full",
    view: 24.0,
    body: r#"<path d="M5 7.2h14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M8.5 7.2c.6-1.8 2.1-2.8 3.5-2.8s2.9 1 3.5 2.8" fill="currentColor" opacity="0.65"/><path d="M6.8 7.2l1 11.2a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6l1-11.2H6.8z" fill="currentColor" opacity="0.28"/><path d="M6.8 7.2l1 11.2a1.8 1.8 0 0 0 1.8 1.6h4.8a1.8 1.8 0 0 0 1.8-1.6l1-11.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10.2 10.5v5.8M13.8 10.5v5.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

static DOWNLOADS_STACK_ICON: Icon = Icon {
    name: "dock-downloads-stack",
    view: 24.0,
    body: r#"<path d="M3.5 6.8A2 2 0 0 1 5.5 4.8h4.2l1.8 2h7A2 2 0 0 1 20.5 8.8v8.4a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V6.8z" fill="currentColor" opacity="0.24"/><path d="M3.5 6.8A2 2 0 0 1 5.5 4.8h4.2l1.8 2h7A2 2 0 0 1 20.5 8.8v8.4a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V6.8z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M12 10.2v5.4m0 0l-2.3-2.3M12 15.6l2.3-2.3" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Render options for a Dock application item slot.
pub(super) struct DockItemAppearance {
    pub(super) presence: f32,
    pub(super) leaving: bool,
    pub(super) is_dragged: bool,
    pub(super) dark: bool,
    pub(super) use_dark_running_dots: bool,
    pub(super) reduce_motion: bool,
    pub(super) is_drop_target: bool,
}

/// Formats an unread count into macOS badge pill text (`1..=99` exact digits, `>= 100` -> `"99+"`).
#[inline]
pub fn format_dock_badge_label(count: u32) -> Option<String> {
    if count == 0 {
        None
    } else if count >= 100 {
        Some("99+".to_string())
    } else {
        Some(count.to_string())
    }
}

fn dock_unread_badge(app_id: &str, label: &str, icon_size_dip: f32, key_prefix: &str) -> El {
    let badge_w = match label.len() {
        0 | 1 => DOCK_BADGE_MIN_WIDTH_DIP,
        2 => 22.0,
        _ => 27.0,
    };
    let badge_x = icon_size_dip - badge_w + 3.0;
    row()
        .key(format!("{key_prefix}-badge-{app_id}"))
        .absolute(badge_x, -2.0)
        .size(badge_w, DOCK_BADGE_HEIGHT_DIP)
        .center()
        .radius(DOCK_BADGE_HEIGHT_DIP * 0.5)
        .fill(palette::unread_badge_fill())
        .border(1.0, Color::WHITE.alpha(0.28))
        .box_shadow(Shadow::core_animation(
            0.0,
            2.0,
            5.0,
            Color::BLACK.alpha(0.40),
        ))
        .inert()
        .child(
            text(label)
                .font(TextStyle::new(DOCK_BADGE_FONT_SIZE_DIP, 700.0).features("'tnum' 1"))
                .color(Color::WHITE),
        )
}

pub(super) fn build_dock_icon_visual(
    item: &DockItemState,
    size_dip: f32,
    radius_dip: f32,
    show_badge: bool,
    key_prefix: &str,
) -> El {
    let mut base = if item.has_icon {
        let icon_el = el()
            .key(format!("{key_prefix}-img-{}", item.app_id))
            .size(size_dip, size_dip);
        if item.gpu_icon.generation() > 0 {
            // macOS Dock tiles sit on a soft contact shadow that hides the 1x edge staircase.
            // The GPU mask cuts the tile at `224/256` of the quad, so the shadow body is inset to
            // that plate and sits underneath the icon (badges stay on top as later children).
            let plate = size_dip * (224.0 / 256.0);
            let inset = (size_dip - plate) * 0.5;
            let shadow = el()
                .key(format!("{key_prefix}-shadow-{}", item.app_id))
                .absolute(inset, inset)
                .size(plate, plate)
                .radius(radius_dip * (224.0 / 256.0))
                .continuous_corners()
                .box_shadow(Shadow::core_animation(0.0, 1.0, 2.0, Color::BLACK.alpha(0.30)))
                .box_shadow(Shadow::core_animation(0.0, 2.5, 5.0, Color::BLACK.alpha(0.12)))
                .transition(Transition::none())
                .inert();
            el().size(size_dip, size_dip).child(shadow).child(
                icon_el
                    .absolute(0.0, 0.0)
                    .squircle_icon(SquircleIconSpec::new(item.gpu_icon.clone()).with_squircle_mask(true)),
            )
        } else {
            icon_el
                .pixels_fit(&item.icon, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
        }
    } else if item.is_virtual_apps_launcher() {
        // Clean macOS-style 3x3 colorful grid fallback inside an `n = 4.0` continuous squircle
        // tile before `shell-win32::build_apps_launcher_icon` hydrates the pixel texture.
        let cell = (size_dip * 0.175).clamp(4.0, 12.0);
        let gap = (size_dip * 0.075).clamp(2.0, 5.5);
        let cell_r = (cell * 0.28).max(1.2);
        let grid_palette = palette::apps_launcher_grid_colors();
        let (tile_top, tile_bot) = palette::apps_launcher_tile_gradient();
        let mut grid = col().gap(gap).center();
        for row_colors in grid_palette {
            let mut r = row().gap(gap).center();
            for c in row_colors {
                r = r.child(el().size(cell, cell).radius(cell_r).fill(c));
            }
            grid = grid.child(r);
        }
        el().key(format!("{key_prefix}-fallback-{}", item.app_id))
            .size(size_dip, size_dip)
            .center()
            .radius(radius_dip)
            .continuous_corners()
            .gradient(tile_top, tile_bot)
            .border_gradient(1.0, Color::WHITE.alpha(0.24), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(grid)
    } else {
        let (top, bottom) = fallback_tile_gradient(&item.app_id);
        let letter = fallback_monogram(&item.title, &item.app_id);
        let font_sz = (20.0 * (size_dip / DOCK_ICON_BASE_SIZE_DIP)).clamp(10.0, 36.0);
        el().key(format!("{key_prefix}-fallback-{}", item.app_id))
            .size(size_dip, size_dip)
            .center()
            .radius(radius_dip)
            .continuous_corners()
            .gradient(top, bottom)
            .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                3.0,
                6.0,
                Color::BLACK.alpha(0.28),
            ))
            .child(
                text(letter)
                    .font(TextStyle::new(font_sz, 680.0))
                    .color(Color::WHITE.alpha(0.95))
                    .transition(Transition::none()),
            )
    };
    base = base.transition(Transition::none());

    if show_badge && let Some(badge_label) = format_dock_badge_label(item.unread_count) {
        base = base.child(dock_unread_badge(
            &item.app_id,
            &badge_label,
            size_dip,
            key_prefix,
        ));
    }
    base
}

fn build_dock_interactive_icon(
    item: &DockItemState,
    slot: Option<&DockMotionSlot>,
    metrics: &DockScaleMetrics,
    appearance: &DockItemAppearance,
) -> El {
    let eff = metrics.effective_icon_dip;
    let p = appearance.presence.clamp(0.0, 1.0);
    if appearance.is_dragged {
        return el()
            .key(format!("dock-ghost-{}", item.app_id))
            .absolute(0.0, 0.0)
            .size(eff, eff)
            .opacity(0.0)
            .transition(Transition::none())
            .inert();
    }

    let icon_visual = build_dock_icon_visual(
        item,
        eff,
        metrics.icon_radius_dip,
        p >= 0.5 && !appearance.leaving,
        "dock",
    );

    let mut interactive_icon = el()
        .key(format!("dock-btn-{}", item.app_id))
        .role("button")
        .label(item.title.clone())
        .absolute(0.0, 0.0)
        .size(eff, eff)
        .origin(0.5, 1.0)
        .transition(Transition::none())
        .press_scale(if appearance.reduce_motion || appearance.leaving {
            1.0
        } else {
            GLASS_PRESS_DOCK_ICON_SCALE
        })
        .press_motion(
            if appearance.reduce_motion || appearance.leaving {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_DOWN.into()
            },
            if appearance.reduce_motion || appearance.leaving {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_RELEASE.into()
            },
        )
        .child(icon_visual);

    if appearance.leaving {
        interactive_icon = interactive_icon.inert();
    } else {
        let app_id_click = item.app_id.clone();
        let app_id_mid = item.app_id.clone();
        let app_id_sec = item.app_id.clone();
        interactive_icon = interactive_icon
            .hit()
            .on_press(move |state: &mut DockState, _tx: &mut Tx| {
                if state.is_dragging() || state.take_suppressed_click() {
                    return;
                }
                if state.find_live_app_index(&app_id_click).is_some()
                    && let Some(cb) = &state.callbacks.on_click_app
                {
                    cb(&app_id_click);
                }
            })
            .on_middle_press(move |state: &mut DockState, _tx: &mut Tx| {
                if state.is_dragging() {
                    return;
                }
                if state.find_live_app_index(&app_id_mid).is_some()
                    && let Some(cb) = &state.callbacks.on_middle_click_app
                {
                    cb(&app_id_mid);
                }
            })
            .on_secondary_press(move |state: &mut DockState, _pt, _| {
                if state.is_dragging() {
                    return;
                }
                if let Some(current_idx) = state.find_live_app_index(&app_id_sec) {
                    let anchor_x = state.slot_anchor_x_dip(current_idx);
                    if let Some(cb) = &state.callbacks.on_secondary_click_app {
                        cb(&app_id_sec, anchor_x);
                    }
                }
            });
    }

    if appearance.is_drop_target {
        interactive_icon = interactive_icon
            .radius(metrics.icon_radius_dip)
            .continuous_corners()
            .fill(accent_blue().alpha(0.22))
            .border(1.5, accent_blue().alpha(0.95));
    }

    if let Some(motion) = slot {
        interactive_icon = interactive_icon
            .live_offset(&motion.icon_pos)
            .live_scale(&motion.scale)
            .live_opacity(&motion.icon_opacity);
    }

    interactive_icon
}

fn build_dock_running_dot(
    item: &DockItemState,
    slot: Option<&DockMotionSlot>,
    metrics: &DockScaleMetrics,
    dark: bool,
    use_dark_running_dots: bool,
) -> El {
    // Running indicator dot (`4x4 DIP` circular luminosity dot placed at pure `f32`
    // `(cx - 2.0, dot_y)` via `live_rect`, completely decoupled from icon lift/bounce and Flex).
    let dot_visible = (item.is_running || item.is_background_tray_resident)
        && !item.is_virtual_apps_launcher();
    let dot_color = if item.is_flashing {
        palette::flashing_dot_fill()
    } else {
        adaptive_running_dot_color(item.is_active, dark, use_dark_running_dots)
    };
    let mut dot = el()
        .key(format!("dock-dot-{}", item.app_id))
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .radius(metrics.dot_size_dip * 0.5)
        .analytic_dot(AnalyticDotSpec::from_color(dot_color))
        .transition(Transition::none())
        .inert();
    if dark && !use_dark_running_dots {
        dot = dot.box_shadow(Shadow::core_animation(
            0.0,
            0.5,
            1.5,
            Color::BLACK.alpha(0.38),
        ));
    }
    if let Some(motion) = slot {
        dot = dot.live_rect(&motion.dot_rect);
        dot = if dot_visible {
            dot.live_opacity(&motion.dot_opacity)
        } else {
            dot.opacity(0.0)
        };
    } else if !dot_visible {
        dot = dot.opacity(0.0);
    } else if !item.is_running && item.is_background_tray_resident {
        dot = dot.opacity(DOCK_BACKGROUND_RESIDENT_DOT_ALPHA);
    }
    dot
}

pub(super) fn dock_icon_and_dot(
    item: &DockItemState,
    slot: Option<&DockMotionSlot>,
    metrics: &DockScaleMetrics,
    appearance: &DockItemAppearance,
) -> (El, El) {
    let icon_element = build_dock_interactive_icon(item, slot, metrics, appearance);
    let dot = build_dock_running_dot(
        item,
        slot,
        metrics,
        appearance.dark,
        appearance.use_dark_running_dots,
    );
    (icon_element, dot)
}

pub(super) fn downloads_stack_icon_and_dot(
    slot_idx: usize,
    stack: &DownloadsStackViewState,
    locale: UiLocale,
    slot: Option<&DockMotionSlot>,
    metrics: &DockScaleMetrics,
    reduce_motion: bool,
) -> (El, El) {
    let icon_sz = metrics.effective_icon_dip;
    let plate_sz = icon_sz * 0.88;
    let plate_inset = (icon_sz - plate_sz) * 0.5;
    let inner_visual = if stack.has_icon {
        let icon_el = el()
            .key("dock-img-downloads-stack")
            .size(icon_sz, icon_sz);
        if stack.gpu_icon.generation() > 0 {
            icon_el
                .squircle_icon(SquircleIconSpec::new(stack.gpu_icon.clone()).with_squircle_mask(false))
        } else {
            icon_el
                .pixels_fit(&stack.icon, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
        }
    } else {
        let glyph_sz = (21.5 * (icon_sz / DOCK_ICON_BASE_SIZE_DIP)).clamp(13.0, 34.0);
        let (grad_top, grad_bot) = palette::downloads_fallback_gradient();
        el().key("dock-fallback-downloads-stack")
            .absolute(plate_inset, plate_inset)
            .size(plate_sz, plate_sz)
            .center()
            .radius(metrics.icon_radius_dip * 0.88)
            .continuous_corners()
            .gradient(grad_top, grad_bot)
            .border_gradient(1.0, Color::WHITE.alpha(0.28), Color::WHITE.alpha(0.08))
            .box_shadow(Shadow::core_animation(
                0.0,
                2.5,
                5.0,
                Color::BLACK.alpha(0.26),
            ))
            .child(icon(&DOWNLOADS_STACK_ICON, glyph_sz).color(Color::WHITE.alpha(0.96)))
    };
    let icon_visual = el()
        .size(icon_sz, icon_sz)
        .transition(Transition::none())
        .child(inner_visual);

    let mut interactive_icon = el()
        .key("dock-btn-downloads-stack")
        .role("button")
        .label(stack.tooltip_text_for(locale))
        .absolute(0.0, 0.0)
        .size(icon_sz, icon_sz)
        .origin(0.5, 1.0)
        .transition(Transition::none())
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_DOCK_ICON_SCALE
        })
        .press_motion(
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_DOWN.into()
            },
            if reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_RELEASE.into()
            },
        )
        .hit()
        .on_press(move |state: &mut DockState| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_downloads_stack_click {
                cb(false, anchor_x);
            }
        })
        .on_secondary_press(move |state: &mut DockState, _pt, _| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_downloads_stack_click {
                cb(true, anchor_x);
            }
        })
        .child(icon_visual);

    let mut dot_spacer = el()
        .key("dock-dot-downloads-stack")
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .opacity(0.0)
        .transition(Transition::none())
        .inert();

    if let Some(motion) = slot {
        interactive_icon = interactive_icon
            .live_offset(&motion.icon_pos)
            .live_scale(&motion.scale)
            .live_opacity(&motion.icon_opacity);
        dot_spacer = dot_spacer.live_rect(&motion.dot_rect);
    }

    (interactive_icon, dot_spacer)
}

pub(super) fn recycle_bin_icon_and_dot(
    slot_idx: usize,
    trash: &RecycleBinViewState,
    locale: UiLocale,
    slot: Option<&DockMotionSlot>,
    metrics: &DockScaleMetrics,
    appearance: &DockItemAppearance,
) -> (El, El) {
    let icon_sz = metrics.effective_icon_dip;
    let plate_sz = icon_sz * 0.88;
    let plate_inset = (icon_sz - plate_sz) * 0.5;
    let inner_visual = if trash.has_icon {
        let icon_el = el()
            .key("dock-img-recycle-bin")
            .size(icon_sz, icon_sz);
        if trash.gpu_icon.generation() > 0 {
            icon_el
                .squircle_icon(SquircleIconSpec::new(trash.gpu_icon.clone()).with_squircle_mask(false))
        } else {
            icon_el
                .pixels_fit(&trash.icon, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
        }
    } else {
        let is_empty = trash.is_empty || trash.item_count == 0;
        let (top, bottom) = palette::recycle_bin_gradient(is_empty);
        let glyph = if is_empty {
            &TRASH_EMPTY_ICON
        } else {
            &TRASH_FULL_ICON
        };
        let glyph_sz = (21.5 * (icon_sz / DOCK_ICON_BASE_SIZE_DIP)).clamp(13.0, 34.0);
        el().key("dock-fallback-recycle-bin")
            .absolute(plate_inset, plate_inset)
            .size(plate_sz, plate_sz)
            .center()
            .radius(metrics.icon_radius_dip * 0.88)
            .continuous_corners()
            .gradient(top, bottom)
            .border_gradient(1.0, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.06))
            .box_shadow(Shadow::core_animation(
                0.0,
                2.5,
                5.0,
                Color::BLACK.alpha(0.26),
            ))
            .child(icon(glyph, glyph_sz).color(if appearance.dark {
                Color::WHITE.alpha(0.95)
            } else {
                palette::recycle_bin_glyph_light()
            }))
    };
    let icon_visual = el()
        .size(icon_sz, icon_sz)
        .transition(Transition::none())
        .child(inner_visual);

    let mut interactive_icon = el()
        .key("dock-btn-recycle-bin")
        .role("button")
        .label(trash.tooltip_text_for(locale))
        .absolute(0.0, 0.0)
        .size(icon_sz, icon_sz)
        .origin(0.5, 1.0)
        .transition(Transition::none())
        .press_scale(if appearance.reduce_motion {
            1.0
        } else {
            GLASS_PRESS_DOCK_ICON_SCALE
        })
        .press_motion(
            if appearance.reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_DOWN.into()
            },
            if appearance.reduce_motion {
                Anim::INSTANT
            } else {
                SPRING_GLASS_PRESS_RELEASE.into()
            },
        )
        .hit()
        .on_press(move |state: &mut DockState| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_recycle_bin_click {
                cb(false, anchor_x);
            }
        })
        .on_secondary_press(move |state: &mut DockState, _pt, _| {
            if state.is_dragging() {
                return;
            }
            let anchor_x = state.slot_anchor_x_dip(slot_idx);
            if let Some(cb) = &state.callbacks.on_recycle_bin_click {
                cb(true, anchor_x);
            }
        })
        .child(icon_visual);

    if appearance.is_drop_target {
        interactive_icon = interactive_icon
            .radius(metrics.icon_radius_dip)
            .continuous_corners()
            .fill(accent_blue().alpha(0.22))
            .border(1.5, accent_blue().alpha(0.95));
    }

    let mut dot_spacer = el()
        .key("dock-dot-recycle-bin")
        .absolute(0.0, 0.0)
        .size(metrics.dot_size_dip, metrics.dot_size_dip)
        .opacity(0.0)
        .transition(Transition::none())
        .inert();

    if let Some(motion) = slot {
        interactive_icon = interactive_icon
            .live_offset(&motion.icon_pos)
            .live_scale(&motion.scale)
            .live_opacity(&motion.icon_opacity);
        dot_spacer = dot_spacer.live_rect(&motion.dot_rect);
    }

    (interactive_icon, dot_spacer)
}
