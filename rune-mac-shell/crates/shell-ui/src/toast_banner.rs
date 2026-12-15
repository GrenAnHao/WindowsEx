//! Floating macOS 27 Tier 3 Liquid Glass desktop Toast Notification Banner state machine,
//! presentation gating policy (task 3.3), spring-driven stack reflow, and declarative Rune view.
//!
//! Pure Rust (`#![forbid(unsafe_code)]`, zero `windows*` dependencies), aligned with:
//! - `openspec/changes/wpn-notification-takeover/design.md` (D4, D6, D8)
//! - `openspec/changes/wpn-notification-takeover/specs/notification-presentation/spec.md`
//! - `docs/APPLE_LIQUID_GLASS_SPEC.md` & `docs/MACOS_DESIGN_BASELINE.md`
//! - `macos_kit::overlay_host` top-right `NotificationLane` stacking geometry (`10 DIP` gap,
//!   `16 DIP` right margin, `12 DIP` top gap, `24 DIP` slide travel, `5.0 s` default lifetime)

use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::{
    NOTIFICATION_DEFAULT_LIFETIME_SECS, NOTIFICATION_LANE_MARGIN_RIGHT_DIP,
    NOTIFICATION_LANE_SLIDE_X_DIP, NOTIFICATION_LANE_STACK_GAP_DIP, NOTIFICATION_LANE_TOP_GAP_DIP,
    NotificationLane,
};
use rune::{
    Anim, Color, Cx, El, Shadow, Spring, SurfaceFit, TextStyle, Transition, Tx, col, el, icon,
    row, text,
};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, GlassMaterialVariant, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, apply_unified_glass_surface,
    fallback_monogram, fallback_tile_gradient, fg_muted, fg_primary, fg_secondary,
    toast_banner_body_hover_fill, toast_banner_close_pill_border, toast_banner_close_pill_fill,
    toast_banner_close_pill_hover_fill,
};
use crate::i18n::UiLocale;
use crate::motion::{REDUCE_MOTION_MAX_FADE_MS, ShellMotionProfile};
use crate::tokens::{
    POPOVER_SOFT_CLIP_BOTTOM_DIP, POPOVER_SOFT_CLIP_EDGE_DIP,
    TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP, TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
    TOAST_BANNER_CONTENT_GAP_DIP, TOAST_BANNER_CORNER_RADIUS_DIP,
    TOAST_BANNER_DEFAULT_LIFETIME_SECS, TOAST_BANNER_DEFAULT_MAX_ACTIVE,
    TOAST_BANNER_ICON_RADIUS_DIP, TOAST_BANNER_ICON_SIZE_DIP, TOAST_BANNER_MARGIN_RIGHT_DIP,
    TOAST_BANNER_MIN_HEIGHT_DIP, TOAST_BANNER_PAD_BOTTOM_DIP, TOAST_BANNER_PAD_LEFT_DIP,
    TOAST_BANNER_PAD_RIGHT_DIP, TOAST_BANNER_PAD_TOP_DIP, TOAST_BANNER_SLIDE_X_DIP,
    TOAST_BANNER_STACK_GAP_DIP, TOAST_BANNER_TOP_GAP_DIP, TOAST_BANNER_WIDTH_DIP,
};

#[path = "toast_banner_sections/model.rs"]
mod model;
#[path = "toast_banner_sections/policy.rs"]
mod policy;
#[path = "toast_banner_sections/slot.rs"]
mod slot;
#[path = "toast_banner_sections/state.rs"]
mod state;

pub use model::{
    ToastBannerCallbacks, ToastBannerIdCallback, ToastBannerInput, ToastBannerItem,
    ToastBannerRectsCallback, ToastBannerTickResult, ToastBannerVisibilityCallback,
    ToastPushOutcome, clamp_toast_body_text, estimate_toast_card_height_dip,
};
pub use policy::{
    QUNS_PRESENTATION_MODE_RAW, QUNS_RUNNING_D3D_FULL_SCREEN_RAW, ToastPresentationDecision,
    ToastPresentationPolicy, ToastSuppressionReason, is_quns_fullscreen_or_presentation,
    should_show_banner,
};
pub use slot::ToastBannerSlot;
pub use state::ToastBannerState;

use model::{
    TOAST_BODY_LINE_HEIGHT_DIP, TOAST_EYEBROW_LINE_HEIGHT_DIP, TOAST_TEXT_GAP_DIP,
    TOAST_TITLE_LINE_HEIGHT_DIP,
};

// Compile-time invariants locking `shell-ui` tokens to `macos-kit::overlay_host::NotificationLane`.
const _: () = {
    assert!(TOAST_BANNER_STACK_GAP_DIP == NOTIFICATION_LANE_STACK_GAP_DIP);
    assert!(TOAST_BANNER_MARGIN_RIGHT_DIP == NOTIFICATION_LANE_MARGIN_RIGHT_DIP);
    assert!(TOAST_BANNER_TOP_GAP_DIP == NOTIFICATION_LANE_TOP_GAP_DIP);
    assert!(TOAST_BANNER_SLIDE_X_DIP == NOTIFICATION_LANE_SLIDE_X_DIP);
    assert!(TOAST_BANNER_DEFAULT_LIFETIME_SECS == NOTIFICATION_DEFAULT_LIFETIME_SECS);
    assert!(TOAST_BANNER_DEFAULT_MAX_ACTIVE == NotificationLane::<()>::DEFAULT_MAX_ACTIVE);
};

mod palette {
    use rune::Color;

    use crate::colors::srgb_rgba;

    #[inline]
    pub(super) fn fallback_icon_light_border() -> Color {
        srgb_rgba(0, 0, 0, 0.12)
    }
}

#[inline]
fn reduce_motion_fade_spring(profile: ShellMotionProfile) -> Spring {
    let ms = profile.reduce_motion_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS);
    if ms == 0 {
        Spring::NONE
    } else {
        // Critically damped (`bounce = 0.0`) <= 80 ms pure opacity fade.
        Spring::new((ms as f32 / 1000.0).min(0.080), 0.0)
    }
}

/// Frame poll hook for [`ToastBannerState`] driving enter/exit/reflow springs at 120 Hz while in
/// motion, sleeping cleanly (`0 Hz`) during steady countdowns until exact expiry, and issuing
/// **zero wakeups** when empty or paused by hover.
pub fn toast_banner_poll(s: &mut ToastBannerState, now: f64, tx: &mut Tx) -> bool {
    let prev_now = s.clock_now;
    s.clock_now = now;
    if s.is_empty() {
        return false;
    }

    let dt = if prev_now > 0.0 && now > prev_now {
        (now - prev_now).clamp(1.0 / 360.0, 0.25) as f32
    } else {
        // First tick after idle sleep: wake slightly later without skipping countdown.
        1.0 / 120.0
    };

    let tick = s.step(dt);

    if tick.needs_animation_frame {
        tx.wake_after(std::time::Duration::ZERO);
    } else if let Some(rem_secs) = tick.next_expiry_secs {
        // Sleep at 0 fps until the exact moment the next unpaused banner expires.
        tx.wake_at(now + f64::from(rem_secs).max(1.0 / 360.0));
    }

    tick.visual_changed
}

fn render_toast_icon(slot: &ToastBannerSlot, dark: bool) -> El {
    let key_base = slot.instance_id.scoped_key("toast-icon");
    if let Some(px) = &slot.icon_pixels {
        return el()
            .key(key_base)
            .size(TOAST_BANNER_ICON_SIZE_DIP, TOAST_BANNER_ICON_SIZE_DIP)
            .radius(TOAST_BANNER_ICON_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(TOAST_BANNER_ICON_RADIUS_DIP)
            .pixels_fit(px, SurfaceFit::Fit)
            .motion(Spring::NONE);
    }
    let monogram = fallback_monogram(&slot.item.app_name, &slot.item.aumid);
    let (top, bot) = fallback_tile_gradient(if !slot.item.app_name.trim().is_empty() {
        slot.item.app_name.as_str()
    } else {
        slot.item.aumid.as_str()
    });
    el().key(key_base)
        .size(TOAST_BANNER_ICON_SIZE_DIP, TOAST_BANNER_ICON_SIZE_DIP)
        .center()
        .radius(TOAST_BANNER_ICON_RADIUS_DIP)
        .continuous_corners()
        .gradient(top, bot)
        .border(
            1.0,
            if dark {
                Color::WHITE.alpha(0.18)
            } else {
                palette::fallback_icon_light_border()
            },
        )
        .child(
            text(monogram)
                .font(TextStyle::new(16.0, 660.0).lh(18.0))
                .color(Color::WHITE.alpha(0.96))
                .motion(Spring::NONE),
        )
}

struct ToastCardRenderCtx {
    dark: bool,
    scale: f32,
    reduce_motion: bool,
    reduce_transparency: bool,
    glass_effect_style: GlassEffectStyle,
    glass_refraction_strength: u32,
    locale: UiLocale,
    now_unix_secs: i64,
    shadow_margin_dip: f32,
}

fn resolve_toast_rel_time(slot: &ToastBannerSlot, rctx: &ToastCardRenderCtx) -> String {
    let strings = rctx.locale.strings();
    if slot.item.arrival_time > 0 && rctx.now_unix_secs > 0 {
        let formatted = rctx
            .locale
            .format_relative_notification_time(slot.item.arrival_time, rctx.now_unix_secs);
        if formatted.is_empty() {
            strings.nc_just_now.to_string()
        } else {
            formatted
        }
    } else {
        strings.nc_just_now.to_string()
    }
}

fn build_toast_text_col(
    slot: &ToastBannerSlot,
    key_prefix: &str,
    headline: &str,
    body_clamped: &str,
    rel_time: String,
    (primary, secondary, muted): (Color, Color, Color),
) -> El {
    let eyebrow_style = TextStyle::new(11.0, 560.0).lh(TOAST_EYEBROW_LINE_HEIGHT_DIP);
    let ts_style = TextStyle::new(11.0, 500.0)
        .lh(TOAST_EYEBROW_LINE_HEIGHT_DIP)
        .features("'tnum' 1");
    let title_style = TextStyle::new(13.0, 660.0).lh(TOAST_TITLE_LINE_HEIGHT_DIP);
    let body_style = TextStyle::new(12.5, 450.0).lh(TOAST_BODY_LINE_HEIGHT_DIP);

    let mut text_col = col()
        .key(format!("{key_prefix}-text"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(TOAST_TEXT_GAP_DIP);

    if slot.item.has_distinct_eyebrow() {
        let eyebrow_row = row()
            .key(format!("{key_prefix}-eyebrow"))
            .w_full()
            .gap(6.0)
            .center_y()
            .child(
                text(slot.item.app_name.trim().to_string())
                    .font(eyebrow_style)
                    .color(muted)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .motion(Spring::NONE),
            )
            .child(
                text(rel_time)
                    .font(ts_style)
                    .color(muted)
                    .motion(Spring::NONE),
            );
        text_col = text_col.child(eyebrow_row).child(
            text(headline)
                .key(format!("{key_prefix}-title"))
                .font(title_style)
                .color(primary)
                .truncate()
                .w_full()
                .motion(Spring::NONE),
        );
    } else {
        let header_row = row()
            .key(format!("{key_prefix}-header"))
            .w_full()
            .gap(6.0)
            .center_y()
            .child(
                text(headline)
                    .key(format!("{key_prefix}-title"))
                    .font(title_style)
                    .color(primary)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .motion(Spring::NONE),
            )
            .child(
                text(rel_time)
                    .font(ts_style)
                    .color(muted)
                    .motion(Spring::NONE),
            );
        text_col = text_col.child(header_row);
    }

    if !body_clamped.is_empty() {
        text_col = text_col.child(
            text(body_clamped)
                .key(format!("{key_prefix}-body"))
                .font(body_style)
                .color(secondary)
                .wrap()
                .w_full()
                .motion(Spring::NONE),
        );
    }

    text_col
}

fn build_toast_close_pill(
    slot: &ToastBannerSlot,
    key_prefix: &str,
    primary: Color,
    rctx: &ToastCardRenderCtx,
) -> El {
    let strings = rctx.locale.strings();
    let notif_id = slot.item.id;
    let close_visible = slot.item.hovered || slot.item.force_close_visible;
    let one_px_dip = (1.0 / rctx.scale.max(0.5)).clamp(0.25, 1.0);
    row()
        .key(format!("{key_prefix}-close"))
        .role("button")
        .label(strings.nc_dismiss)
        .absolute(
            TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
            TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
        )
        .size(
            TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
            TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
        )
        .radius(TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP * 0.5)
        .center()
        .fill(toast_banner_close_pill_fill(
            rctx.dark,
            rctx.reduce_transparency,
        ))
        .hover(toast_banner_close_pill_hover_fill(
            rctx.dark,
            rctx.reduce_transparency,
        ))
        .border(
            one_px_dip,
            toast_banner_close_pill_border(rctx.dark, rctx.reduce_transparency),
        )
        .box_shadow(Shadow::core_animation(
            0.0,
            2.0,
            4.0,
            Color::BLACK.alpha(if rctx.dark { 0.28 } else { 0.18 }),
        ))
        .hit()
        .group_opacity(if close_visible { 1.0 } else { 0.0 }, 1.0)
        .motion(Spring::NONE)
        .on_press(move |state: &mut ToastBannerState| {
            state.handle_user_dismiss(notif_id);
        })
        .child(
            icon(&MacIcon::XMARK, 9.5)
                .color(primary)
                .motion(Spring::NONE),
        )
}

fn render_toast_card(slot: &ToastBannerSlot, rctx: &ToastCardRenderCtx) -> El {
    let dark = rctx.dark;
    let reduce_transparency = rctx.reduce_transparency;
    let notif_id = slot.item.id;
    let instance_id = slot.instance_id;
    let key_prefix = instance_id.scoped_key("toast-card");

    let primary = fg_primary(dark);
    let secondary = if reduce_transparency {
        fg_primary(dark)
    } else {
        fg_secondary(dark)
    };
    let muted = if reduce_transparency {
        fg_secondary(dark)
    } else {
        fg_muted(dark)
    };

    let rel_time = resolve_toast_rel_time(slot, rctx);
    let headline = slot.item.display_headline().to_string();
    let body_clamped = clamp_toast_body_text(&slot.item.body);
    let text_col = build_toast_text_col(
        slot,
        &key_prefix,
        &headline,
        &body_clamped,
        rel_time,
        (primary, secondary, muted),
    );
    let icon_el = render_toast_icon(slot, dark);

    // Inner clipped content surface (keeps `.clip_rounded` strictly inside outer card shadow).
    let content_row = row()
        .key(format!("{key_prefix}-content"))
        .role("button")
        .label(headline)
        .description(body_clamped)
        .w_full()
        .min_h(TOAST_BANNER_MIN_HEIGHT_DIP)
        .pl(TOAST_BANNER_PAD_LEFT_DIP)
        .pt(TOAST_BANNER_PAD_TOP_DIP)
        .pr(TOAST_BANNER_PAD_RIGHT_DIP)
        .pb(TOAST_BANNER_PAD_BOTTOM_DIP)
        .gap(TOAST_BANNER_CONTENT_GAP_DIP)
        .center_y()
        .radius(TOAST_BANNER_CORNER_RADIUS_DIP)
        .continuous_corners()
        .clip_rounded(TOAST_BANNER_CORNER_RADIUS_DIP)
        .hover(toast_banner_body_hover_fill(dark, reduce_transparency))
        .hit()
        .motion(Spring::NONE)
        .on_press(move |state: &mut ToastBannerState| {
            state.handle_user_activate(notif_id);
        })
        .child(icon_el)
        .child(text_col);

    // Tier 3 Liquid Glass card shell (`Dark 0.88->0.85` / `Light 0.91->0.88`, `Reduce Transparency >= 0.98`),
    // calibrated two-layer floating shadow (`FloatingElevation::Panel`), and DPI-crisp dual-hairline bezel.
    let card_shell = apply_unified_glass_surface(
        el().key(format!("{key_prefix}-shell"))
            .w(TOAST_BANNER_WIDTH_DIP)
            .min_h(TOAST_BANNER_MIN_HEIGHT_DIP)
            .radius(TOAST_BANNER_CORNER_RADIUS_DIP)
            .continuous_corners(),
        GlassMaterialVariant::NotificationBanner,
        dark,
        reduce_transparency,
        rctx.glass_effect_style,
        rctx.glass_refraction_strength,
    );
    let mut card_shell = apply_floating_elevation_shadow(card_shell, FloatingElevation::Panel, dark);
    if reduce_transparency || rctx.glass_effect_style != GlassEffectStyle::LiquidGlass {
        card_shell = apply_popover_dual_hairline_bezel_with_accessibility(
            card_shell,
            rctx.scale,
            dark,
            reduce_transparency,
        );
    }
    let card_shell = card_shell
        .on_layout(move |state: &mut ToastBannerState, rect: [f32; 4]| {
        state.update_measured_card_height(instance_id, rect[3]);
    })
    .motion(Spring::NONE)
    .child(content_row);

    let close_pill = build_toast_close_pill(slot, &key_prefix, primary, rctx);

    let margin = rctx.shadow_margin_dip.max(0.0);
    let slide_x = slot.visual_slide_offset_x(rctx.reduce_motion);
    let opacity = slot.visual_opacity(rctx.reduce_motion);
    let card_x = margin;
    let card_y = margin + slot.y_spring.pos.max(0.0);

    let mut host = el()
        .key(key_prefix)
        .absolute(card_x, card_y)
        .w(TOAST_BANNER_WIDTH_DIP)
        .hover_group()
        .transition(Transition::none())
        .motion(Spring::NONE)
        .offset_motion(Anim::INSTANT)
        .instant_changes()
        .on_hover_change(move |state: &mut ToastBannerState, hovered: bool, tx: &mut Tx| {
            state.set_card_hovered(notif_id, hovered);
            if !hovered
                && let Some(rem) = state.min_active_unpaused_remaining_secs()
            {
                tx.wake_after(std::time::Duration::from_secs_f32(rem.max(1.0 / 60.0)));
            }
        })
        .child(card_shell)
        .child(close_pill);

    if slide_x.abs() > 0.001 {
        host = host.offset(slide_x, 0.0);
    }
    if opacity < 0.999 {
        host = host.opacity(opacity);
    }
    if slot.is_dismissing() {
        host = host.inert();
    }
    host
}

/// Declarative Rune view for the floating desktop Toast Notification Banner stack.
///
/// Reserves `shadow_margin_dip` (`POPOVER_SHADOW_MARGIN_DIP = 36.0`) around all live cards with
/// soft outer `clip_fade(12, 12, 12, 14)` and a `1.0 DIP` transparent outer guard so the outermost
/// `1px` perimeter of the transparent overlay HWND always stays `Alpha == 0`.
pub fn toast_banner_view(s: &ToastBannerState, cx: &mut Cx<ToastBannerState>) -> El {
    let dark = s.dark;
    let scale = cx.env().scale.max(0.5);
    let rm = s.effective_reduce_motion();
    let rt = s.reduce_transparency;
    let margin = s.shadow_margin_dip.max(0.0);

    let mut stage = el()
        .key("toast-banner-stage")
        .w_full()
        .h_full()
        .transition(Transition::none())
        .motion(Spring::NONE);

    let rctx = ToastCardRenderCtx {
        dark,
        scale,
        reduce_motion: rm,
        reduce_transparency: rt,
        glass_effect_style: s.glass_effect_style,
        glass_refraction_strength: s.glass_refraction_strength,
        locale: s.locale,
        now_unix_secs: s.now_unix_secs,
        shadow_margin_dip: margin,
    };

    // Render dismissing cards underneath active cards so incoming/reflowing cards stay crisp on top.
    for slot in s.slots.iter().filter(|slot| slot.is_dismissing()) {
        stage = stage.child(render_toast_card(slot, &rctx));
    }
    for slot in s.slots.iter().filter(|slot| slot.is_active()) {
        stage = stage.child(render_toast_card(slot, &rctx));
    }

    let root = el()
        .key("toast-banner-root")
        .w_full()
        .h_full()
        .transition(Transition::none())
        .motion(Spring::NONE);

    if margin > 0.0 {
        let outer_pad = 1.0_f32.min(margin);
        // Shift inner stage by `-outer_pad` so absolute card coordinates remain anchored at exact
        // `margin` DIPs from the outer HWND origin while `outer_pad` enforces perimeter Alpha == 0.
        let inner = el()
            .key("toast-banner-shadow-clip")
            .w_full()
            .h_full()
            .clip_fade(
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_BOTTOM_DIP,
            )
            .child(
                el().key("toast-banner-stage-offset")
                    .w_full()
                    .h_full()
                    .offset(-outer_pad, -outer_pad)
                    .offset_motion(Anim::INSTANT)
                    .child(stage),
            );
        root.padding(outer_pad).child(inner)
    } else {
        root.child(stage)
    }
}

#[cfg(test)]
mod tests;
