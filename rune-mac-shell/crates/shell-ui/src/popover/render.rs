use rune::{
    Anim, Color, Cx, El, Key, KeyEvent, Spring, TextStyle, Tx, col, el, icon, row, spacer, text,
};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, GlassMaterialVariant, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, apply_unified_glass_surface,
    cc_slider_trough, destructive_red, fg_disabled, fg_muted, fg_primary, fg_secondary,
    popover_hover_fill, popover_separator, srgb_rgba,
};
use crate::i18n::UiLocale;
use crate::motion::{
    SPRING_CC_FLOATING_SHEET, SPRING_PANEL_POP, ShellMotionProfile, TRANSITION_MENU_HOVER_SWITCH,
    TRANSITION_MENU_OPEN, popover_content_open_anim,
};
use crate::tokens::{
    DOWNLOADS_STACK_FOOTER_HEIGHT_DIP, DOWNLOADS_STACK_HEADER_HEIGHT_DIP,
    DOWNLOADS_STACK_MAX_ITEMS, DOWNLOADS_STACK_ROW_HEIGHT_DIP, POPOVER_MENU_FONT_SIZE_DIP,
    POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_RADIUS_DIP, POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
    POPOVER_SOFT_CLIP_BOTTOM_DIP, POPOVER_SOFT_CLIP_EDGE_DIP, VOLUME_HUD_ICON_BOX_RADIUS_DIP,
    VOLUME_HUD_ICON_SIZE_DIP, VOLUME_HUD_PAD_X_DIP, VOLUME_HUD_PAD_Y_DIP,
    VOLUME_HUD_TRACK_HEIGHT_DIP, VOLUME_HUD_TRACK_RADIUS_DIP, VOLUME_HUD_WIDTH_DIP,
};

use super::battery::battery_popover_body;
use super::control_center::control_center_body;
use super::control_center_sheets::network_menu_body;
use super::icons::{
    PC_MONITOR_ICON, SPEAKER_ICON, SPEAKER_MUTED_ICON, STACK_EXPLORER_ICON, STACK_FILE_ICON,
    STACK_FOLDER_ICON,
};
use super::menu::{menu_body, submenu_body};
use super::model::{
    AboutPcState, DOWNLOADS_STACK_OPEN_FOLDER_PREFIX, DOWNLOADS_STACK_OPEN_ITEM_PREFIX,
    DownloadsStackItem, PopoverContent, PopoverMenuItem, PopoverState, popover_corner_radius_dip,
};
use super::notification::notification_center_body;
use super::stack_editor::stack_editor_body;
use super::widget_gallery::widget_gallery_body;
use super::widget_inspector::widget_inspector_body;
use super::widget_settings::widget_settings_body;
use super::window_fan::window_fan_body;

/// Frame poll hook for `PopoverState` driving menu click confirmation flashes,
/// Control Center iOS floating sheet morph springs (`SPRING_CC_FLOATING_SHEET`), and
/// copied-IP toast expiry while emitting zero idle wakeups otherwise.
pub fn popover_poll(s: &mut PopoverState, now: f64, tx: &mut rune::Tx) -> bool {
    let prev_now = s.clock_now;
    let dt = if prev_now > 0.0 && now > prev_now {
        (now - prev_now).clamp(1.0 / 360.0, 0.05) as f32
    } else {
        1.0 / 120.0
    };

    let prev_phase = s.confirm_flash.as_ref().map(|f| f.phase);
    let flash_active = s.advance_confirm_flash(now);
    let next_phase = s.confirm_flash.as_ref().map(|f| f.phase);
    let mut needs_rebuild = prev_phase != next_phase;

    // Advance Control Center iOS floating sheet morph spring (`0.22s, zeta = 0.94`, or
    // `<= 80ms` critically damped opacity fade under Reduce Motion) at native display VSync.
    let mut sheet_active = false;
    if !s.sheet_anim.settled {
        let elapsed = if s.sheet_last_step_now > 0.0 && now > s.sheet_last_step_now {
            now - s.sheet_last_step_now
        } else {
            f64::from(dt)
        };
        let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
        let sheet_spring = if motion_profile.reduce_motion {
            motion_profile.opacity_spring(SPRING_CC_FLOATING_SHEET)
        } else {
            SPRING_CC_FLOATING_SHEET
        };
        if sheet_spring == Spring::NONE {
            s.sheet_anim.snap_to(s.sheet_anim.target);
        } else {
            s.sheet_anim
                .step(sheet_spring, elapsed.clamp(1.0 / 360.0, 0.05) as f32);
        }
        s.sheet_last_step_now = now;
        tx.instant();
        needs_rebuild = true;
        if s.sheet_anim.settled && s.sheet_anim.target <= 0.0 {
            s.sheet_render_kind = None;
            s.sheet_last_step_now = 0.0;
        } else if !s.sheet_anim.settled {
            sheet_active = true;
        }
    }

    // Expire transient `"Copied"` feedback badge in Wired floating sheet (zero spinning wakeups).
    if let Some((_, expiry)) = s.cc_copied_ip_flash {
        if now >= expiry {
            s.cc_copied_ip_flash = None;
            needs_rebuild = true;
        } else {
            tx.wake_at(expiry);
        }
    }

    let (fan_rebuilt, fan_active) = s.step_window_fan_springs(now, dt);
    let (se_rebuilt, se_active) = s.step_stack_editor_spring(dt);
    needs_rebuild |= fan_rebuilt || se_rebuilt;
    let open_reveal_active = s.advance_open_reveal(now, tx);

    if flash_active || sheet_active || fan_active || se_active {
        tx.wake_after(std::time::Duration::ZERO);
        if !needs_rebuild {
            tx.live_only();
        }
    } else if open_reveal_active && !needs_rebuild {
        tx.live_only();
    }
    needs_rebuild
}

#[allow(clippy::too_many_arguments)]
fn build_popover_card_chrome(
    s: &PopoverState,
    key: String,
    body: El,
    needs_card_clip: bool,
    fixed_size_dip: Option<(f32, f32)>,
    radius: f32,
    glass_variant: GlassMaterialVariant,
    elevation: FloatingElevation,
    dark: bool,
    scale: f32,
    scale_spring: Spring,
    opacity_spring: Spring,
    content_open_anim: Anim,
) -> El {
    let mut clip_body = col()
        .key(format!("{key}-clip"))
        .w_full()
        .h_full()
        .radius(radius)
        .continuous_corners();
    if needs_card_clip {
        clip_body = clip_body.clip_rounded(radius);
    }
    let clip_body = clip_body
        .child(body)
        .on_mount(|state: &mut PopoverState, _tx: &mut Tx| state.ensure_content_visible_on_mount());
    let clip_body = if s.confirm_flash.is_some() {
        clip_body.live_opacity(&s.content_opacity)
    } else {
        clip_body.live_opacity(s.content_opacity.smooth_with(content_open_anim))
    };

    let card_shell = apply_unified_glass_surface(
        col().key(key).radius(radius).continuous_corners(),
        glass_variant,
        dark,
        s.reduce_transparency,
        s.glass_effect_style,
        s.glass_refraction_strength,
    );
    let mut card_shell = if let Some((cw, ch)) = fixed_size_dip {
        apply_floating_elevation_shadow(card_shell.size(cw, ch), elevation, dark)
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
    let mut card = card_shell
        .origin(0.5, 0.0)
    .live_scale(s.enter_scale.smooth(scale_spring))
    .on_mount(|state: &mut PopoverState, _tx: &mut Tx| {
        if state.is_open && state.confirm_flash.is_none() {
            state.enter_scale.set(1.0);
            state.enter_opacity.set(1.0);
            state.set_content_opacity(1.0);
        }
    })
    .child(clip_body);

    if s.confirm_flash.is_some() {
        card = card.live_opacity(&s.enter_opacity);
    } else {
        card = card.live_opacity(s.enter_opacity.smooth(opacity_spring));
    }
    card
}

struct PopoverChromeConfig {
    radius: f32,
    glass_variant: GlassMaterialVariant,
    elevation: FloatingElevation,
    dark: bool,
    scale: f32,
    scale_spring: Spring,
    opacity_spring: Spring,
    content_open_anim: Anim,
}

fn wrap_popover_root_with_shadow_margin(root: El, content: El, margin: f32) -> El {
    if margin > 0.0 {
        let outer_pad = 1.0_f32.min(margin);
        let inner_pad = (margin - outer_pad).max(0.0);
        let shadow_clip = el()
            .key("popover-shadow-clip")
            .w_full()
            .h_full()
            .clip_fade(
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_BOTTOM_DIP,
            )
            .padding(inner_pad)
            .child(content);
        root.padding(outer_pad).child(shadow_clip)
    } else {
        root.child(content)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_cascading_menu_popover(
    s: &PopoverState,
    title: Option<&str>,
    items: &[PopoverMenuItem],
    sub_items: &[PopoverMenuItem],
    open_idx: usize,
    layout: super::model::MenuSubmenuLayoutDip,
    sr: [f32; 4],
    margin: f32,
    flash: Option<(&str, super::model::MenuConfirmFlashPhase)>,
    cfg: &PopoverChromeConfig,
) -> El {
    let pr = layout.parent_rect;
    let parent_body = menu_body(
        title,
        items,
        cfg.dark,
        flash,
        s.option_alt_held,
        s.hovered_menu_index,
        s.open_submenu_index,
        s.reduce_transparency,
    );
    let sub_body = submenu_body(
        sub_items,
        cfg.dark,
        flash,
        s.option_alt_held,
        s.hovered_submenu_item_index,
    );
    let mut parent_card = build_popover_card_chrome(
        s,
        format!("popover-card-{}", s.open_generation),
        parent_body,
        true,
        if margin > 0.0 {
            Some((pr[2], pr[3]))
        } else {
            None
        },
        cfg.radius,
        cfg.glass_variant,
        cfg.elevation,
        cfg.dark,
        cfg.scale,
        cfg.scale_spring,
        cfg.opacity_spring,
        cfg.content_open_anim,
    )
    .absolute(pr[0], pr[1]);
    if margin <= 0.0 {
        parent_card = parent_card.size(pr[2], pr[3]);
    }
    let mut sub_card = build_popover_card_chrome(
        s,
        format!("popover-submenu-card-{}-{}", s.open_generation, open_idx),
        sub_body,
        true,
        if margin > 0.0 {
            Some((sr[2], sr[3]))
        } else {
            None
        },
        cfg.radius,
        cfg.glass_variant,
        cfg.elevation,
        cfg.dark,
        cfg.scale,
        cfg.scale_spring,
        cfg.opacity_spring,
        cfg.content_open_anim,
    )
    .absolute(sr[0], sr[1]);
    if margin <= 0.0 {
        sub_card = sub_card.size(sr[2], sr[3]);
    }

    let (tw, th) = layout.total_size;
    let mut group = el()
        .key(format!("popover-menu-group-{}", s.open_generation))
        .size(tw, th)
        .child(parent_card)
        .child(sub_card);
    if let Some(br) = layout.bridge_rect {
        group = group.child(
            el().key("popover-submenu-bridge")
                .absolute(br[0], br[1])
                .size(br[2], br[3])
                .hit()
                .on_hover_change(|_: &mut PopoverState, _, _| {}),
        );
    }
    group
}

fn build_popover_body(
    s: &PopoverState,
    dark: bool,
    scale: f32,
    motion_profile: ShellMotionProfile,
    flash: Option<(&str, super::model::MenuConfirmFlashPhase)>,
) -> El {
    match &s.content {
        PopoverContent::Menu { title, items } => menu_body(
            title.as_deref(),
            items,
            dark,
            flash,
            s.option_alt_held,
            s.hovered_menu_index,
            s.open_submenu_index,
            s.reduce_transparency,
        ),
        PopoverContent::ControlCenter(cc) => {
            control_center_body(s, cc, dark, scale, s.reduce_transparency, motion_profile)
        }
        PopoverContent::NetworkMenu(net) => {
            network_menu_body(s, net, dark, s.reduce_transparency)
        }
        PopoverContent::NotificationCenter(nc) => notification_center_body(
            nc,
            &s.notification_icons,
            &s.photo_cache,
            dark,
            s.reduce_transparency,
            motion_profile,
            s.callbacks.on_widget_node_action.clone(),
        ),
        PopoverContent::Battery(bat) => battery_popover_body(bat, dark, s.reduce_transparency),
        PopoverContent::AboutPc(about) => about_pc_body(about, dark),
        PopoverContent::Tooltip(label) => tooltip_body(label, dark),
        PopoverContent::VolumeHud {
            level,
            muted,
            locale,
        } => build_volume_hud_tree(*level, *muted, *locale, dark),
        PopoverContent::DownloadsStack {
            folder_title,
            folder_path,
            items,
            error_or_empty_hint,
            locale,
        } => downloads_stack_body(
            folder_title,
            folder_path,
            items,
            error_or_empty_hint.as_deref(),
            *locale,
            dark,
        ),
        PopoverContent::WindowFan {
            app_id,
            app_name,
            windows,
            locale,
        } => window_fan_body(s, app_id, app_name, windows, *locale, dark),
        PopoverContent::WidgetGallery(gal) => {
            widget_gallery_body(s, gal, dark, s.reduce_transparency)
        }
        PopoverContent::StackEditor(ed) => stack_editor_body(s, ed, dark, s.reduce_transparency),
        PopoverContent::WidgetInspector(insp) => {
            widget_inspector_body(insp, dark, s.reduce_transparency)
        }
        PopoverContent::WidgetSettings(ws) => {
            widget_settings_body(s, ws, dark, s.reduce_transparency)
        }
    }
}

/// Declarative Rune view for the shared frosted-glass `PopoverWindow`.
///
/// Uses standard circular corners (`n = 2`) matching DirectComposition's `update_circular_rounded_region`
/// plus a DPI-aware Dual-Hairline Bezel and an outer transparent shadow margin when `shadow_margin_dip > 0.0`.
pub fn popover_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
    let dark = s.dark;
    let scale = cx.env().scale.max(0.5);
    let radius = popover_corner_radius_dip(&s.content);
    let flash = s.active_confirm_flash();
    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);

    let is_panel = matches!(
        s.content,
        PopoverContent::ControlCenter(_)
            | PopoverContent::NetworkMenu(_)
            | PopoverContent::NotificationCenter(_)
            | PopoverContent::Battery(_)
            | PopoverContent::AboutPc(_)
            | PopoverContent::WidgetGallery(_)
            | PopoverContent::StackEditor(_)
            | PopoverContent::WidgetInspector(_)
            | PopoverContent::WidgetSettings(_)
    );
    let enter_spring = if s.hover_switch_instant {
        TRANSITION_MENU_HOVER_SWITCH
    } else if is_panel {
        SPRING_PANEL_POP
    } else {
        TRANSITION_MENU_OPEN
    };
    let cfg = PopoverChromeConfig {
        radius,
        glass_variant: if matches!(s.content, PopoverContent::VolumeHud { .. }) {
            GlassMaterialVariant::Clear
        } else {
            GlassMaterialVariant::Regular
        },
        elevation: if is_panel {
            FloatingElevation::Panel
        } else {
            FloatingElevation::Popover
        },
        dark,
        scale,
        scale_spring: motion_profile.spring_or_instant(enter_spring),
        opacity_spring: motion_profile.opacity_spring(enter_spring),
        content_open_anim: popover_content_open_anim(
            is_panel,
            s.hover_switch_instant,
            s.reduce_motion,
        ),
    };
    let needs_card_clip = !matches!(
        s.content,
        PopoverContent::ControlCenter(_) | PopoverContent::NetworkMenu(_)
    );
    let margin = s.shadow_margin_dip.max(0.0);

    let root = el()
        .key("popover-root")
        .w_full()
        .h_full()
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(|state: &mut PopoverState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                if state.handle_escape_key(Some(tx)) {
                    return true;
                }
                if let Some(cb) = &state.callbacks.on_dismiss {
                    cb();
                }
                return true;
            }
            false
        });

    if let PopoverContent::Menu { title, items } = &s.content
        && let Some(layout) = s.active_menu_layout_dip()
        && let Some(sr) = layout.submenu_rect
        && let Some(open_idx) = s.open_submenu_index
        && let Some(PopoverMenuItem::Submenu {
            items: sub_items, ..
        }) = items.get(open_idx)
    {
        let group = build_cascading_menu_popover(
            s,
            title.as_deref(),
            items,
            sub_items,
            open_idx,
            layout,
            sr,
            margin,
            flash,
            &cfg,
        );
        return wrap_popover_root_with_shadow_margin(root, group, margin);
    }

    if let PopoverContent::WindowFan {
        app_id,
        app_name,
        windows,
        locale,
    } = &s.content
    {
        // Arc-fanned floating cards render directly on a frameless transparent stage without any
        // outer rectangular glass box or card chrome.
        let stage = window_fan_body(s, app_id, app_name, windows, *locale, dark);
        return wrap_popover_root_with_shadow_margin(root, stage, margin);
    }

    let body = build_popover_body(s, dark, scale, motion_profile, flash);

    let card = build_popover_card_chrome(
        s,
        format!("popover-card-{}", s.open_generation),
        body,
        needs_card_clip,
        (margin > 0.0).then(|| s.card_size_dip()),
        cfg.radius,
        cfg.glass_variant,
        cfg.elevation,
        cfg.dark,
        cfg.scale,
        cfg.scale_spring,
        cfg.opacity_spring,
        cfg.content_open_anim,
    );
    let card = if s.drag_out_dimmed {
        card.opacity(0.16)
    } else {
        card
    };

    let mut wrapped = wrap_popover_root_with_shadow_margin(root, card, margin);
    if let PopoverContent::WidgetGallery(gal) = &s.content
        && let Some(overlay) = super::widget_gallery_grid::render_gallery_drag_overlay(
            s,
            gal,
            dark,
            s.reduce_transparency,
        )
    {
        wrapped = wrapped.child(overlay);
    }
    wrapped
}

/// Pure declarative view builder for the Tahoe top-right mini Volume HUD capsule.
pub fn build_volume_hud_tree(level: u8, muted: bool, locale: UiLocale, dark: bool) -> El {
    let strings = locale.strings();
    let clamped = level.min(100);
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let icon_color = if muted {
        destructive_red()
    } else {
        primary
    };
    let glyph = if muted || clamped == 0 {
        &SPEAKER_MUTED_ICON
    } else {
        &SPEAKER_ICON
    };

    // Track width = total width - outer pad_x*2 - icon(16) - row_gap(10).
    let track_w = (VOLUME_HUD_WIDTH_DIP - VOLUME_HUD_PAD_X_DIP * 2.0 - VOLUME_HUD_ICON_SIZE_DIP - 10.0)
        .max(24.0);
    let fill_w = if muted || clamped == 0 {
        0.0
    } else {
        (track_w * (f32::from(clamped) / 100.0)).clamp(VOLUME_HUD_TRACK_HEIGHT_DIP, track_w)
    };
    let value_label = if muted {
        strings.hud_muted.to_string()
    } else {
        format!("{clamped}%")
    };

    row()
        .key("popover-volume-hud")
        .w_full()
        .h_full()
        .px(VOLUME_HUD_PAD_X_DIP)
        .py(VOLUME_HUD_PAD_Y_DIP)
        .gap(10.0)
        .center_y()
        .child(
            el().key("volume-hud-icon")
                .size(VOLUME_HUD_ICON_SIZE_DIP, VOLUME_HUD_ICON_SIZE_DIP)
                .radius(VOLUME_HUD_ICON_BOX_RADIUS_DIP)
                .center()
                .child(icon(glyph, VOLUME_HUD_ICON_SIZE_DIP).color(icon_color)),
        )
        .child(
            col()
                .key("volume-hud-meter")
                .grow(1.0)
                .gap(5.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(
                            text(strings.hud_volume)
                                .key("volume-hud-title")
                                .font(TextStyle::new(11.0, 600.0))
                                .color(primary),
                        )
                        .child(spacer())
                        .child(
                            text(value_label)
                                .key("volume-hud-value")
                                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                                .color(if muted { destructive_red() } else { secondary }),
                        ),
                )
                .child(
                    el().key("volume-hud-track")
                        .w(track_w)
                        .h(VOLUME_HUD_TRACK_HEIGHT_DIP)
                        .radius(VOLUME_HUD_TRACK_RADIUS_DIP)
                        .fill(cc_slider_trough(dark))
                        .children((fill_w > 0.0).then(|| {
                            el().key("volume-hud-fill")
                                .size(fill_w, VOLUME_HUD_TRACK_HEIGHT_DIP)
                                .radius(VOLUME_HUD_TRACK_RADIUS_DIP)
                                .fill(primary)
                        })),
                ),
        )
}

fn tooltip_body(label: &str, dark: bool) -> El {
    row()
        .key("popover-tooltip-body")
        .w_full()
        .h_full()
        .px(10.0)
        .center()
        .child(
            text(label)
                .key("popover-tooltip-text")
                .truncate()
                .font(TextStyle::new(12.0, 500.0))
                .color(fg_primary(dark)),
        )
}

struct DownloadsStackPalette {
    primary: Color,
    secondary: Color,
    muted: Color,
    disabled_fg: Color,
    hover_bg: Color,
    sep_color: Color,
    folder_tint: Color,
}

fn render_downloads_stack_header(
    title_label: &str,
    visible_count: usize,
    p: &DownloadsStackPalette,
) -> El {
    let mut header = row()
        .key("downloads-stack-header")
        .w_full()
        .h(DOWNLOADS_STACK_HEADER_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .child(icon(&STACK_FOLDER_ICON, 14.0).color(p.folder_tint))
        .child(
            text(title_label)
                .key("downloads-stack-title")
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(12.5, 650.0))
                .color(p.primary),
        );
    if visible_count > 0 {
        header = header.child(
            text(visible_count.to_string())
                .key("downloads-stack-count")
                .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                .color(p.muted),
        );
    }
    header
}

fn render_downloads_stack_separator(key: &'static str, sep_color: Color) -> El {
    row()
        .key(key)
        .w_full()
        .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
        .px(6.0)
        .center_y()
        .child(el().w_full().h(1.0).fill(sep_color))
}

fn render_downloads_stack_item(
    idx: usize,
    item: &DownloadsStackItem,
    p: &DownloadsStackPalette,
) -> El {
    let action_id = format!("{DOWNLOADS_STACK_OPEN_ITEM_PREFIX}{}", item.full_path);
    let glyph = if item.is_dir {
        &STACK_FOLDER_ICON
    } else {
        &STACK_FILE_ICON
    };
    let glyph_color = if item.is_dir {
        p.folder_tint
    } else {
        p.secondary
    };
    let mut item_row = row()
        .key(format!("downloads-stack-item-{idx}"))
        .role("menuitem")
        .label(item.name.clone())
        .w_full()
        .h(DOWNLOADS_STACK_ROW_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .radius(POPOVER_MENU_ROW_RADIUS_DIP)
        .continuous_corners()
        .motion(Spring::NONE)
        .hover(p.hover_bg)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            state.emit_downloads_stack_action(&action_id);
        })
        .child(icon(glyph, 14.0).color(glyph_color))
        .child(
            text(item.name.as_str())
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, 500.0))
                .color(p.primary)
                .motion(Spring::NONE),
        );
    if !item.relative_time.is_empty() {
        item_row = item_row.child(
            text(item.relative_time.as_str())
                .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                .color(p.muted)
                .motion(Spring::NONE),
        );
    }
    item_row
}

fn render_downloads_stack_footer(
    folder_path: &str,
    label: &'static str,
    p: &DownloadsStackPalette,
) -> El {
    let open_folder_action = format!("{DOWNLOADS_STACK_OPEN_FOLDER_PREFIX}{folder_path}");
    row()
        .key("downloads-stack-open-explorer")
        .role("menuitem")
        .label(label)
        .w_full()
        .h(DOWNLOADS_STACK_FOOTER_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .radius(POPOVER_MENU_ROW_RADIUS_DIP)
        .continuous_corners()
        .motion(Spring::NONE)
        .hover(p.hover_bg)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            state.emit_downloads_stack_action(&open_folder_action);
        })
        .child(icon(&STACK_EXPLORER_ICON, 13.5).color(p.secondary))
        .child(
            text(label)
                .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, 560.0))
                .color(p.primary)
                .motion(Spring::NONE),
        )
        .child(spacer())
}

fn downloads_stack_body(
    folder_title: &str,
    folder_path: &str,
    items: &[DownloadsStackItem],
    error_or_empty_hint: Option<&str>,
    locale: UiLocale,
    dark: bool,
) -> El {
    let strings = locale.strings();
    let p = DownloadsStackPalette {
        primary: fg_primary(dark),
        secondary: fg_secondary(dark),
        muted: fg_muted(dark),
        disabled_fg: fg_disabled(dark),
        hover_bg: popover_hover_fill(dark),
        sep_color: popover_separator(dark),
        folder_tint: srgb_rgba(90, 200, 250, 0.96),
    };

    let title_label = if folder_title.trim().is_empty() {
        strings.dock_downloads_label
    } else {
        folder_title
    };
    let visible_items = &items[..items.len().min(DOWNLOADS_STACK_MAX_ITEMS)];

    let mut list = col()
        .key("popover-downloads-stack")
        .w_full()
        .h_full()
        .padding(POPOVER_MENU_PADDING_DIP)
        .gap(0.0)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .child(render_downloads_stack_header(
            title_label,
            visible_items.len(),
            &p,
        ))
        .child(render_downloads_stack_separator(
            "downloads-stack-sep-top",
            p.sep_color,
        ));

    // 2. Up to 15 recent visible entries, or a dimmed disabled empty/unreachable state row.
    if visible_items.is_empty() {
        let hint = error_or_empty_hint
            .filter(|h| !h.trim().is_empty())
            .unwrap_or(strings.downloads_empty);
        list = list.child(
            row()
                .key("downloads-stack-empty")
                .w_full()
                .h(DOWNLOADS_STACK_ROW_HEIGHT_DIP)
                .px(8.0)
                .center_y()
                .inert()
                .child(
                    text(hint)
                        .truncate()
                        .font(TextStyle::new(12.0, 480.0))
                        .color(p.disabled_fg),
                ),
        );
    } else {
        for (idx, item) in visible_items.iter().enumerate() {
            list = list.child(render_downloads_stack_item(idx, item, &p));
        }
    }

    // 3. Trailing separator + "Open in Explorer" footer button.
    list.child(render_downloads_stack_separator(
        "downloads-stack-sep-bottom",
        p.sep_color,
    ))
    .child(render_downloads_stack_footer(
        folder_path,
        strings.menu_open_in_explorer,
        &p,
    ))
}

fn about_pc_body(about: &AboutPcState, dark: bool) -> El {
    let strings = about.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let sep = popover_separator(dark);
    let hover_bg = popover_hover_fill(dark);

    let spec_row = |label: &'static str, value: &str| {
        row()
            .w_full()
            .h(20.0)
            .gap(10.0)
            .center_y()
            .child(
                text(label)
                    .w(74.0)
                    .font(TextStyle::new(11.5, 560.0))
                    .color(muted),
            )
            .child(
                text(value)
                    .grow(1.0)
                    .shrink()
                    .truncate()
                    .font(TextStyle::new(12.0, 500.0))
                    .color(secondary),
            )
    };

    let os_summary = if about.os_build.trim().is_empty() {
        about.os_name.clone()
    } else {
        format!("{} ({})", about.os_name, about.os_build)
    };

    col()
        .key("popover-about-pc")
        .w_full()
        .h_full()
        .padding(16.0)
        .gap(8.0)
        .items_center()
        .child(
            el().size(42.0, 42.0)
                .center()
                .radius(12.0)
                .continuous_corners()
                .gradient(
                    srgb_rgba(68, 154, 255, 0.94),
                    srgb_rgba(24, 92, 214, 0.94),
                )
                .border(1.0, Color::WHITE.alpha(0.22))
                .child(icon(&PC_MONITOR_ICON, 21.0).color(Color::WHITE)),
        )
        .child(
            col()
                .items_center()
                .gap(2.0)
                .child(
                    text(strings.about_title)
                        .font(TextStyle::new(15.0, 680.0))
                        .color(primary),
                )
                .child(
                    text(about.os_name.as_str())
                        .font(TextStyle::new(11.5, 480.0))
                        .color(muted),
                ),
        )
        .child(el().w_full().h(1.0).fill(sep))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(spec_row(strings.about_system, &os_summary))
                .child(spec_row(strings.about_processor, &about.cpu_name))
                .child(spec_row(strings.about_memory, &about.ram_summary))
                .child(spec_row(strings.about_graphics, &about.gpu_name)),
        )
        .child(spacer())
        .child(
            row()
                .key("about-pc-dismiss")
                .role("button")
                .label(strings.about_done)
                .h(26.0)
                .px(18.0)
                .center()
                .radius(7.0)
                .continuous_corners()
                .fill(Color::WHITE.alpha(0.12))
                .hover(hover_bg)
                .on_press(|state: &mut PopoverState| {
                    if let Some(cb) = &state.callbacks.on_dismiss {
                        cb();
                    }
                })
                .child(
                    text(strings.about_done)
                        .font(TextStyle::new(12.0, 580.0))
                        .color(primary),
                ),
        )
}
