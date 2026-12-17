//! Apple macOS Sequoia-inspired interactive top `MenuBarView` (`28 DIPs` height) with localized
//! menus (`窗口`/`Window`, `工作区`/`Workspace`), live System Tray icon strip, Battery,
//! icon-only Control Center trigger (zero permanent pill boxes at rest), and tabular Clock.

#[cfg(test)]
use rune::icon;
use rune::{Anim, Color, Cx, El, Spring, Tx, col, el, row, spacer};

#[cfg(test)]
use crate::colors::{
    menubar_tray_hover_border, menubar_tray_hover_fill, menubar_tray_press_border,
    menubar_tray_press_fill,
};
use crate::colors::{
    GlassMaterialVariant, fg_muted, fg_primary, fg_secondary, glass_surface_gradient_for_style,
    lerp_color, menubar_active_pill, menubar_active_pill_border, menubar_hairline_accessible,
    menubar_hover_fill, menubar_press_energize_fill, menubar_tahoe_scrim_gradient_blended,
};
use crate::motion::{SPRING_FULLSCREEN_SLIDE, ShellMotionProfile, glass_press_motion_pair};
#[cfg(test)]
use crate::state::{MenuBarNetworkIconState, MenuBarTriggerKind, TrayClickEvent};
use crate::state::{MenuBarBackdropMode, MenuBarState, TrayIconViewItem};
pub use crate::tokens::{
    MENUBAR_CAPSULE_HEIGHT_DIP, MENUBAR_HEIGHT_DIP, MENUBAR_HIGHLIGHT_RADIUS_DIP,
    MENUBAR_LEFT_CLUSTER_FULL_W_DIP, MENUBAR_RIGHT_GUTTER_DIP, MENUBAR_SAFE_MARGIN_X_DIP,
    MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP, MENUBAR_STATUS_CLUSTER_W_DIP,
    MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP, MENUBAR_TRAY_CHEVRON_W_DIP,
    MENUBAR_TRAY_COLLAPSED_MAX, MENUBAR_TRAY_DIVIDER_ALPHA, MENUBAR_TRAY_DIVIDER_H_DIP,
    MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP, MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP,
    MENUBAR_TRAY_DIVIDER_W_DIP, MENUBAR_TRAY_DRAG_LIFT_SCALE, MENUBAR_TRAY_DRAG_SHADOW_ALPHA,
    MENUBAR_TRAY_DRAG_SHADOW_BLUR_DIP, MENUBAR_TRAY_DRAG_SHADOW_OFFSET_Y_DIP,
    MENUBAR_TRAY_DRAG_THRESHOLD_DIP, MENUBAR_TRAY_EMPTY_DROP_ZONE_ACTIVE_ALPHA,
    MENUBAR_TRAY_EMPTY_DROP_ZONE_ALPHA, MENUBAR_TRAY_EMPTY_DROP_ZONE_BORDER_ALPHA,
    MENUBAR_TRAY_EMPTY_DROP_ZONE_RADIUS_DIP, MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP,
    MENUBAR_TRAY_ITEM_GAP_DIP, MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP,
    MENUBAR_TRAY_TOOLTIP_DWELL_S, MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S,
    MENUBAR_TRAY_TOOLTIP_SWITCH_S, MENUBAR_VOLUME_SCROLL_STEP,
};
use crate::tray_strip::{
    TrayDragPhase, TrayDragPreviewLayout, TrayDragSession,
    compute_dual_zone_tray_geometry_ex_with_gap, compute_tray_drag_preview_layout_with_gap,
};

#[path = "menubar_sections/clusters.rs"]
mod clusters;
#[path = "menubar_sections/tray.rs"]
mod tray;
#[path = "menubar_sections/trigger_rects.rs"]
mod trigger_rects;

#[cfg(test)]
pub(crate) use trigger_rects::TRIGGER_TEST_LOCK;
pub use trigger_rects::{
    MenuBarTriggerLayoutRects, clear_menubar_toggle_consumed,
    clear_menubar_trigger_rects_for_monitor, hit_test_menubar_trigger_dip,
    hit_test_menubar_trigger_dip_for_monitor, is_clock_hit_dip, is_menubar_toggle_consumed,
    menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor,
    set_primary_menubar_monitor_id,
};

#[cfg(test)]
use clusters::DND_MOON_ICON;
use clusters::{MenuBarClusterTheme, build_left_cluster, build_right_cluster};

/// macOS 27 MenuBar clock date-to-time separation (`8.0pt`, Track 3 `T3-P1-14`).
pub const MENUBAR_CLOCK_DATE_TIME_GAP_DIP: f32 = 8.0;

/// macOS 27 MenuBar active selection capsule backdrop blur radius (`15.0pt`, Track 3 `T3-P0-11`).
pub const MENUBAR_ACTIVE_CAPSULE_BLUR_DIP: f32 = 15.0;

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    /// macOS charging green (`#34C759`): battery fill while plugged in or charging.
    const BATTERY_CHARGING_GREEN: (u8, u8, u8) = (52, 199, 89);

    #[inline]
    pub(super) fn light_transparent_muted() -> Color {
        // Keep truncated secondary window titles >= 4.5:1 WCAG AA over bright sky wallpapers.
        srgb_rgba(18, 18, 22, 0.68)
    }

    #[inline]
    pub(super) fn tray_separator_light() -> Color {
        srgb_rgba(0, 0, 0, 0.14)
    }

    #[inline]
    pub(super) fn tray_monogram_light_bg() -> Color {
        srgb_rgba(0, 0, 0, 0.12)
    }

    #[inline]
    pub(super) fn battery_charging_fill(fg_alpha: f32) -> Color {
        srgb_rgba(
            BATTERY_CHARGING_GREEN.0,
            BATTERY_CHARGING_GREEN.1,
            BATTERY_CHARGING_GREEN.2,
            (0.96 * fg_alpha).clamp(0.0, 1.0),
        )
    }

    #[inline]
    pub(super) fn battery_low_fill(fg_alpha: f32) -> Color {
        srgb_rgba(255, 92, 84, (0.96 * fg_alpha).clamp(0.0, 1.0))
    }
}

/// Splits a formatted MenuBar clock string (e.g. `"11月26日 周四 10:31"` or `"Thu Nov 26  10:31"`
/// or `"Thu Nov 26 10:31 AM"`) into `(date, time)` so MenuBar can apply the calibrated macOS 27
/// `8.0pt` date-to-time separation (`T3-P1-14`) without breaking single-token time strings.
pub fn split_clock_date_time(clock_text: &str) -> Option<(&str, &str)> {
    let trimmed = clock_text.trim();
    let (prefix, last) = trimmed.rsplit_once(char::is_whitespace)?;
    let prefix = prefix.trim_end();
    if prefix.is_empty() {
        return None;
    }
    if last.contains(':') {
        return Some((prefix, last));
    }
    if last.eq_ignore_ascii_case("AM") || last.eq_ignore_ascii_case("PM") {
        let (date_part, time_token) = prefix.rsplit_once(char::is_whitespace)?;
        let date_part = date_part.trim_end();
        if !date_part.is_empty() && time_token.contains(':') {
            let time_start = trimmed.len() - last.len() - 1 - time_token.len();
            if let Some(time_with_ampm) = trimmed.get(time_start..) {
                return Some((date_part, time_with_ampm.trim_start()));
            }
        }
    }
    None
}

/// Multiplies a color's alpha channel by `factor` (clamped to `[0.0, 1.0]`) without touching RGB.
#[inline]
pub(super) fn scale_color_alpha(color: Color, factor: f32) -> Color {
    color.alpha((color.a * factor).clamp(0.0, 1.0))
}

/// Resolves the `(primary, secondary, muted)` foreground text & vector-icon colors for a MenuBar,
/// already scaled by `s.effective_foreground_opacity()` (`1.0` on active monitor, `0.55` on
/// inactive secondary monitors).
///
/// Dimming strictly at foreground color level guarantees the background frosted-glass layer
/// (`menubar-root`) and bottom hairline (`menubar-hairline`) are NEVER attenuated by a container
/// opacity pass on inactive secondary displays.
pub fn menubar_effective_foreground_colors(s: &MenuBarState) -> (Color, Color, Color) {
    let dark = s.dark;
    let reduce_transparency = s.reduce_transparency;
    let transparent_mode =
        s.backdrop_mode == MenuBarBackdropMode::TahoeTransparent && !reduce_transparency;
    let light_blend = if transparent_mode {
        s.effective_light_wallpaper_blend()
    } else if dark {
        0.0
    } else {
        1.0
    };
    let fg_alpha = s.effective_foreground_opacity();
    let primary = scale_color_alpha(
        lerp_color(fg_primary(true), fg_primary(false), light_blend),
        fg_alpha,
    );
    let secondary = scale_color_alpha(
        lerp_color(fg_secondary(true), fg_secondary(false), light_blend),
        fg_alpha,
    );
    let light_muted = if transparent_mode {
        palette::light_transparent_muted()
    } else {
        fg_muted(false)
    };
    let muted = scale_color_alpha(lerp_color(fg_muted(true), light_muted, light_blend), fg_alpha);
    (primary, secondary, muted)
}

fn resolve_menubar_cluster_theme(
    s: &MenuBarState,
    motion_profile: ShellMotionProfile,
) -> MenuBarClusterTheme {
    let dark = s.dark;
    let reduce_transparency = s.reduce_transparency;
    let transparent_mode =
        s.backdrop_mode == MenuBarBackdropMode::TahoeTransparent && !reduce_transparency;
    let light_blend = if transparent_mode {
        s.effective_light_wallpaper_blend()
    } else if dark {
        0.0
    } else {
        1.0
    };
    let fg_alpha = s.effective_foreground_opacity();
    let (primary, secondary, muted) = menubar_effective_foreground_colors(s);
    MenuBarClusterTheme {
        strings: s.locale.strings(),
        transparent_mode,
        reduce_transparency,
        light_blend,
        fg_alpha,
        primary,
        secondary,
        muted,
        hover_bg: lerp_color(
            menubar_hover_fill(true),
            menubar_hover_fill(false),
            light_blend,
        ),
        press_bg: lerp_color(
            menubar_press_energize_fill(true, reduce_transparency),
            menubar_press_energize_fill(false, reduce_transparency),
            light_blend,
        ),
        active_bg: lerp_color(
            menubar_active_pill(true),
            menubar_active_pill(false),
            light_blend,
        ),
        active_border: lerp_color(
            menubar_active_pill_border(true, reduce_transparency),
            menubar_active_pill_border(false, reduce_transparency),
            light_blend,
        ),
        label_shadow_color: scale_color_alpha(
            lerp_color(
                Color::BLACK.alpha(0.32),
                Color::WHITE.alpha(0.32),
                light_blend,
            ),
            fg_alpha,
        ),
        press_motion: glass_press_motion_pair(motion_profile),
    }
}

fn build_menubar_root(
    s: &MenuBarState,
    motion_profile: ShellMotionProfile,
    left: El,
    right: El,
) -> El {
    // Top-level bar supporting `TahoeTransparent` (transparent + adaptive top legibility scrim)
    // and `FrostedBar` (Liquid Glass `Clear` optical sheen or solid `Reduce Transparency` fill).
    // IMPORTANT (Module 4.2 / Round 2): Inactive secondary MenuBars dim ONLY foreground text &
    // icon colors (`fg_alpha = 0.55` applied per foreground leaf) with ZERO container `.opacity()`
    // on `menubar-root` or `menubar-content`. The background frosted glass tint & bottom hairline
    // on `menubar-root` / `menubar-hairline` remain 100% identical to the active primary display.
    let bar_content = row()
        .key("menubar-content")
        .w_full()
        .h(MENUBAR_HEIGHT_DIP)
        .center_y()
        .child(left)
        .child(spacer())
        .child(right);

    let (bg_top, bg_bot, hairline_color) = menubar_backdrop_surface_colors(s);
    let bottom_line = el()
        .key("menubar-hairline")
        .absolute(0.0, MENUBAR_HEIGHT_DIP - 1.0)
        .w_full()
        .h(1.0)
        .fill(hairline_color)
        .inert();

    let root = col()
        .key("menubar-root")
        .w_full()
        .h(MENUBAR_HEIGHT_DIP)
        .motion(Spring::NONE)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .live_offset(
            s.fullscreen_offset
                .smooth(motion_profile.spring_or_instant(SPRING_FULLSCREEN_SLIDE)),
        )
        .live_opacity(
            s.fullscreen_opacity
                .smooth(motion_profile.opacity_spring(SPRING_FULLSCREEN_SLIDE)),
        )
        .gradient(bg_top, bg_bot);
    root
        .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] > 0.0 && (state.window_width_dip - rect[2]).abs() > 0.25 {
                state.window_width_dip = rect[2];
            } else {
                tx.live_only();
            }
        })
        .on_hover_change(|state: &mut MenuBarState, hovered: bool, tx: &mut Tx| {
            tx.live_only();
            if !hovered {
                if let Some(move_cb) = &state.callbacks.on_tray_pointer_move {
                    move_cb(None);
                }
                if let Some(cmd) = state.tray_tooltip.leave_zone() {
                    state.emit_tray_tooltip_hide_command(cmd);
                }
            }
        })
        .child(bar_content)
        .child(bottom_line)
}

/// Declarative Rune view for the full-width `28 DIP` interactive macOS-style MenuBar.
pub fn menubar_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
    let theme = resolve_menubar_cluster_theme(s, motion_profile);

    // Every live tray icon is laid out (no count cap); only a physical overflow bound clamps the
    // strip when it cannot possibly fit, so core left items (`Apple`, `Window`, `Workspace`) + right
    // status controls never overlap. `cx.layout_size("menubar-root")` settles synchronously on the
    // very first frame, while `on_layout` on `menubar-root` mirrors the width into
    // `state.window_width_dip`.
    let effective_bar_w = cx
        .layout_size("menubar-root")
        .map(|[w, _]| w)
        .filter(|&w| w > 0.0)
        .unwrap_or(if s.window_width_dip > 0.0 {
            s.window_width_dip
        } else {
            1440.0
        });
    let tray_gap_dip = s.effective_tray_item_gap_dip();
    let max_expanded_tray = MenuBarState::physical_tray_capacity_for_width_with_gap(
        effective_bar_w,
        s.battery_percent.is_some(),
        tray_gap_dip,
    );
    let tray_len = s.tray_items.len();
    let (collapsible_items, pinned_items) = s.partitioned_tray_items(max_expanded_tray);
    let tray_progress = s.tray_expand_progress();
    let active_drag_session: Option<&TrayDragSession> = match &s.tray_drag {
        TrayDragPhase::Active(sess) => Some(sess),
        TrayDragPhase::Idle | TrayDragPhase::Pending(_) => None,
    };
    let is_full_expand_mode =
        s.tray_expanded || tray_progress > 0.0 || active_drag_session.is_some();
    let peeking_items: Vec<&TrayIconViewItem> = if is_full_expand_mode {
        Vec::new()
    } else {
        s.tray_auto_peek_items(&collapsible_items)
    };
    let peek_progress = if is_full_expand_mode || peeking_items.is_empty() {
        0.0
    } else {
        s.tray_peek_progress()
    };
    let auto_peek_active = !is_full_expand_mode && !peeking_items.is_empty() && peek_progress > 0.0;
    let displayed_left_items: &[&TrayIconViewItem] = if auto_peek_active {
        &peeking_items
    } else {
        &collapsible_items
    };
    let left_zone_progress = if auto_peek_active {
        peek_progress
    } else {
        tray_progress
    };
    let has_overflow_chevron = tray_len > 0
        && (!collapsible_items.is_empty()
            || s.tray_expanded
            || tray_progress > 0.0
            || auto_peek_active
            || active_drag_session.is_some()
            || s.tray_zones_explicit);
    let drag_preview: Option<TrayDragPreviewLayout> = active_drag_session.map(|sess| {
        compute_tray_drag_preview_layout_with_gap(
            0.0,
            sess,
            has_overflow_chevron,
            tray_progress,
            cx.env().scale,
            tray_gap_dip,
        )
    });
    let tray_geom = if let Some(ref preview) = drag_preview {
        preview.geometry.clone()
    } else {
        compute_dual_zone_tray_geometry_ex_with_gap(
            0.0,
            pinned_items.len(),
            displayed_left_items.len(),
            has_overflow_chevron,
            left_zone_progress,
            cx.env().scale,
            false,
            is_full_expand_mode,
            tray_gap_dip,
        )
    };
    let estimated_right_w = if tray_len == 0 {
        0.0
    } else {
        tray_geom.total_w() + MENUBAR_RIGHT_GUTTER_DIP
    } + if s.battery_percent.is_some() {
        MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP
    } else {
        MENUBAR_STATUS_CLUSTER_W_DIP
    };
    let left_budget = effective_bar_w - estimated_right_w;
    let title_budget = (left_budget - MENUBAR_LEFT_CLUSTER_FULL_W_DIP).clamp(0.0, 260.0);
    // Adaptive de-escalation for very wide expanded tray strips (15–30+ icons): drop the window
    // title first (budget above), then the App Name label, keeping `Apple` / `Window` / `Workspace` and
    // every tray icon visible instead of truncating the strip.
    let show_app_name = left_budget >= MENUBAR_LEFT_CLUSTER_FULL_W_DIP;

    let left = build_left_cluster(s, show_app_name, title_budget, &theme);
    let right = build_right_cluster(
        s,
        tray_len,
        displayed_left_items,
        &pinned_items,
        left_zone_progress,
        &tray_geom,
        active_drag_session,
        drag_preview.as_ref(),
        &theme,
    );

    build_menubar_root(s, motion_profile, left, right)
}

/// Resolves the `(top_fill, bottom_fill, hairline_color)` backdrop colors for `menubar-root` and
/// `menubar-hairline`.
///
/// Strictly invariant with respect to `s.is_active_monitor` / `effective_foreground_opacity()`:
/// inactive secondary MenuBars dim ONLY `menubar-content` foreground text and icons to `0.55`
/// while preserving 100% identical background frosted glass tint and hairline opacity.
pub fn menubar_backdrop_surface_colors(s: &MenuBarState) -> (Color, Color, Color) {
    let dark = s.dark;
    let reduce_transparency = s.reduce_transparency;
    let transparent_mode =
        s.backdrop_mode == MenuBarBackdropMode::TahoeTransparent && !reduce_transparency;
    let light_blend = s.effective_light_wallpaper_blend();
    if transparent_mode {
        let (scrim_top, scrim_bot) = menubar_tahoe_scrim_gradient_blended(light_blend);
        (scrim_top, scrim_bot, Color::TRANSPARENT)
    } else {
        let (top, bot) = glass_surface_gradient_for_style(
            GlassMaterialVariant::Clear,
            dark,
            reduce_transparency,
            s.glass_effect_style,
        );
        (
            top,
            bot,
            menubar_hairline_accessible(dark, reduce_transparency),
        )
    }
}

#[cfg(test)]
mod tests;
