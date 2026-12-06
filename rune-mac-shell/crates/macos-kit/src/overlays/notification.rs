//! macOS 27 `MacNotificationBanner` (`344pt` wide, `V = HUG` dynamic `56/72/77pt` height,
//! `r = 20pt`, `GlassTier::Notification`, `32×32` icon in `40pt` slot, optional trailing `32×32
//! r = 6` attachment thumbnail, single clipped `312×68` in `344×8` unshadowed stack strip) and
//! `MacMiniHud` (`GlassTier::Small` compact volume/brightness HUD).
//!
//! Aligned with Figma Track 5 `Notifications` (`4358:11439`, `T5-P0-05`, `T5-P0-06`, `T5-P1-04`,
//! `T5-P2-05`, `T5-P2-06`).

use rune::{Color, El, Icon, Spring, TextStyle, Transition, Vec2, col, el, icon, row, spacer, text};

use crate::icons::MacIcon;
use crate::materials::{
    apply_control_bg, apply_density_glass, apply_elevation_shadow, shadow_wrapper,
};
use crate::motion::{GLASS_PRESS_BUTTON_SCALE, apply_glass_press_energize};
use crate::overlay_host::panel_overlay_transition;
use crate::theme::{ControlState, MacTheme};
use crate::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_REGULAR};
use crate::tokens::{
    CAPSULE_RADIUS_DIP, ControlBgRole, ControlSize, FloatingElevation, MacAccent, MacTextRole,
    MacTextStyleExt, MacTypography, NOTIFICATION_CORNER_RADIUS_DIP, NOTIFICATION_GAP_DIP,
    NOTIFICATION_H_DIP, NOTIFICATION_PAD_BOTTOM_DIP, NOTIFICATION_PAD_LEFT_DIP,
    NOTIFICATION_PAD_RIGHT_DIP, NOTIFICATION_PAD_TOP_DIP, NOTIFICATION_W_DIP, OpticalDensityTier,
    srgb_rgba,
};

/// Official macOS 27 Notification app icon slot (`32×32` icon centered inside `40pt` wrapper,
/// `T5-P1-04`).
pub const NOTIFICATION_ICON_SLOT_W_DIP: f32 = 40.0;
pub const NOTIFICATION_ICON_SIZE_DIP: f32 = 32.0;
pub const NOTIFICATION_ICON_RADIUS_DIP: f32 = 8.0;

/// Official macOS 27 Notification trailing attachment thumbnail (`32×32`, `r = 6pt`, `T5-P0-05`).
pub const NOTIFICATION_ATTACHMENT_SIZE_DIP: f32 = 32.0;
pub const NOTIFICATION_ATTACHMENT_RADIUS_DIP: f32 = 6.0;

/// Official macOS 27 Notification Stack rear card (`312×68`, unshadowed) clipped inside a bottom
/// `344×8` strip (`4358:11439`, `T5-P0-06`).
pub const NOTIFICATION_STACK_CARD_W_DIP: f32 = 312.0;
pub const NOTIFICATION_STACK_CARD_H_DIP: f32 = 68.0;
pub const NOTIFICATION_STACK_STRIP_H_DIP: f32 = 8.0;
pub const NOTIFICATION_STACK_INSET_X_DIP: f32 = 16.0;

const NOTIFICATION_CLOSE_PILL_SIZE_DIP: f32 = 20.0;
/// Official compact Mini HUD width (`228.0 DIP`).
pub const MINI_HUD_WIDTH_DIP: f32 = 228.0;
/// Official single-line Mini HUD height (`44.0 DIP`).
pub const MINI_HUD_HEIGHT_DIP: f32 = 44.0;
/// Canonical two-line Mini HUD height when a status subtitle is present (`67.0 DIP`).
pub const MINI_HUD_SUBTITLE_HEIGHT_DIP: f32 = 67.0;
const MINI_HUD_RADIUS_DIP: f32 = 16.0;
const MINI_HUD_PAD_X_DIP: f32 = 14.0;
const MINI_HUD_PAD_Y_DIP: f32 = 7.0;
const MINI_HUD_SUBTITLE_PAD_Y_DIP: f32 = 10.0;
const MINI_HUD_ICON_SIZE_DIP: f32 = 16.0;
const MINI_HUD_TRACK_H_DIP: f32 = 6.0;
const MINI_HUD_TRACK_RADIUS_DIP: f32 = 3.0;

/// Presentation mode for [`MacNotificationBanner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum NotificationPresentation {
    #[default]
    Single,
    /// Collapsed notification stack preview (`count >= 2` appends the single official `312×68`
    /// unshadowed rear card clipped inside a bottom `344×8` strip).
    Stack { count: usize },
}

/// Deterministic layer layout metrics for a stacked notification preview (`4358:11439`, `T5-P0-06`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotificationStackLayer {
    pub width: f32,
    pub height: f32,
    pub offset_y: f32,
    pub inset_x: f32,
    pub opacity: f32,
}

/// Computes visual stack layers for `presentation`:
/// - `Single`: `[front (344×HUG)]` (1 layer).
/// - `Stack { count >= 2 }`: `[front (344×HUG), rear (312×68 clipped inside 344×8 bottom strip,
///   inset_x = 16pt, offset_y = 8pt, unshadowed)]` (2 layers total per Figma `4358:11439`).
pub fn notification_stack_layers(presentation: NotificationPresentation) -> Vec<NotificationStackLayer> {
    let has_rear = match presentation {
        NotificationPresentation::Single => false,
        NotificationPresentation::Stack { count } => count >= 2,
    };
    let mut layers = Vec::with_capacity(if has_rear { 2 } else { 1 });
    layers.push(NotificationStackLayer {
        width: NOTIFICATION_W_DIP,
        height: NOTIFICATION_H_DIP,
        offset_y: 0.0,
        inset_x: 0.0,
        opacity: 1.0,
    });
    if has_rear {
        layers.push(NotificationStackLayer {
            width: NOTIFICATION_STACK_CARD_W_DIP,
            height: NOTIFICATION_STACK_CARD_H_DIP,
            offset_y: NOTIFICATION_STACK_STRIP_H_DIP,
            inset_x: NOTIFICATION_STACK_INSET_X_DIP,
            opacity: 1.0,
        });
    }
    layers
}

/// Right-side action button for [`MacNotificationBanner`] (desktop interactive extension).
pub struct MacNotificationAction {
    label: String,
    binder: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacNotificationAction {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            binder: None,
        }
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.binder = Some(Box::new(move |e| e.on_press(f)));
        self
    }
}

/// macOS 27.0.2 Notification Banner (`344pt` wide, dynamic `V = HUG` height `56 / 72 / 77pt`,
/// `r = 20pt`, padding `(10, 12, 14, 12)`, gap `8pt`, `32×32` app icon in `40pt` slot,
/// `13pt Bold / 13pt Regular` Vibrant Primary + `11pt` Vibrant Tertiary timestamp, optional
/// `32×32 r = 6` attachment thumbnail, hover close pill, and clipped `312×68` stack strip).
pub struct MacNotificationBanner {
    key: Option<String>,
    key_prefix: Option<String>,
    title: String,
    body: String,
    timestamp: String,
    app_icon: Option<&'static Icon>,
    app_badge: Option<El>,
    badge_accent: MacAccent,
    attachment: Option<El>,
    attachment_thumb_spec: Option<(&'static Icon, MacAccent)>,
    action: Option<MacNotificationAction>,
    presentation: NotificationPresentation,
    force_close_visible: bool,
    animated: bool,
    shadow_margin: f32,
    on_close: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacNotificationBanner {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            key: None,
            key_prefix: None,
            title: title.into(),
            body: body.into(),
            timestamp: "now".to_string(),
            app_icon: Some(&MacIcon::BELL),
            app_badge: None,
            badge_accent: MacAccent::Blue,
            attachment: None,
            attachment_thumb_spec: None,
            action: None,
            presentation: NotificationPresentation::Single,
            force_close_visible: false,
            animated: true,
            shadow_margin: 0.0,
            on_close: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Scopes all internal child keys under `{prefix}-*` so multiple live notifications in
    /// [`crate::overlay_host::NotificationLane`] never share child Rune keys.
    pub fn key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = Some(prefix.into());
        self
    }

    /// Enables/disables standalone Rune `panel_overlay_transition`. Set to `false` when mounted
    /// inside [`crate::overlay_host::NotificationLane`] so the instance's own `enter_exit_spring`
    /// is the sole animation driver with zero duplicate transition or `pop_layout` drift.
    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
        self
    }

    pub fn timestamp(mut self, timestamp: impl Into<String>) -> Self {
        self.timestamp = timestamp.into();
        self
    }

    pub fn app_icon(mut self, glyph: &'static Icon, accent: MacAccent) -> Self {
        self.app_icon = Some(glyph);
        self.badge_accent = accent;
        self.app_badge = None;
        self
    }

    pub fn app_badge(mut self, badge: El) -> Self {
        self.app_badge = Some(badge);
        self
    }

    /// Attaches a custom trailing `32×32 r = 6` attachment preview element (`4358:11439`).
    pub fn attachment(mut self, slot: El) -> Self {
        self.attachment = Some(slot);
        self.attachment_thumb_spec = None;
        self
    }

    /// Attaches a stylized `32×32 r = 6` vector thumbnail preview on the trailing edge.
    pub fn attachment_thumbnail(mut self, glyph: &'static Icon, accent: MacAccent) -> Self {
        self.attachment = None;
        self.attachment_thumb_spec = Some((glyph, accent));
        self
    }

    pub fn action(mut self, action: MacNotificationAction) -> Self {
        self.action = Some(action);
        self
    }

    pub fn presentation(mut self, presentation: NotificationPresentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Forces the top-left close pill visible (e.g. for hovered component gallery snapshots).
    pub fn close_visible(mut self, visible: bool) -> Self {
        self.force_close_visible = visible;
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_close = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let layers = notification_stack_layers(self.presentation);
        let has_stack_rear = layers.len() >= 2;
        let prefix = self.key_prefix.as_deref();

        let icon_slot = build_notification_icon_slot(
            prefix,
            self.app_badge,
            self.app_icon,
            self.badge_accent,
            theme,
        );
        let text_col = build_notification_text_column(
            prefix,
            &self.title,
            &self.body,
            self.timestamp,
            theme,
        );

        // Dynamic `V = HUG` (`56 / 72 / 77pt` natural height based on line count & attachment).
        let mut content_row = row()
            .key(notification_child_key(prefix, "content"))
            .w_full()
            .pl(NOTIFICATION_PAD_LEFT_DIP)
            .pt(NOTIFICATION_PAD_TOP_DIP)
            .pr(NOTIFICATION_PAD_RIGHT_DIP)
            .pb(NOTIFICATION_PAD_BOTTOM_DIP)
            .gap(NOTIFICATION_GAP_DIP)
            .center_y()
            .radius(NOTIFICATION_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(NOTIFICATION_CORNER_RADIUS_DIP)
            .child(icon_slot)
            .child(text_col);

        if let Some(thumb) = build_notification_attachment(
            prefix,
            self.attachment,
            self.attachment_thumb_spec,
        ) {
            content_row = content_row.child(thumb);
        }

        if let Some(act) = self.action {
            content_row = content_row.child(build_notification_action_button(prefix, act, theme));
        }

        // Keep `.clip_rounded` on inner `content_row` so outer `box_shadow` stays unclipped.
        // Tier 3 `ModalPanelAndSheet`: fixed 36px blur sigma, Dark rgba(36,36,42,0.88) /
        // Light rgba(248,248,250,0.91) at 100% density from Frame 0.
        let mut front_card = el()
            .key(notification_child_key(prefix, "front"))
            .role("region")
            .label(self.title)
            .description(self.body)
            .w(NOTIFICATION_W_DIP);
        front_card = apply_density_glass(
            front_card,
            OpticalDensityTier::ModalPanelAndSheet,
            NOTIFICATION_CORNER_RADIUS_DIP,
            None,
            theme,
        );
        // Official `Notification` deep ambient shadow (`MenuPopover: dy=8, r=48`), auto-adapting
        // to `Panel` when placed inside a compact `< 60pt` soft-clip envelope (`36pt` probes).
        let elevation = if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 {
            FloatingElevation::Panel
        } else {
            FloatingElevation::MenuPopover
        };
        front_card = apply_elevation_shadow(front_card, elevation, theme.dark).child(content_row);

        let close_pill = build_notification_close_pill(
            prefix,
            self.force_close_visible,
            self.on_close,
            theme,
            palette.label_primary,
        );

        let mut stack_col = col().w(NOTIFICATION_W_DIP).gap(0.0).child(front_card);

        // Official `Stack` (`4358:11439`, `T5-P0-06`): ONE unshadowed `312×68` rear card clipped
        // strictly inside a bottom `344×8` strip beneath the front banner.
        if has_stack_rear {
            stack_col = stack_col.child(build_notification_stack_strip(prefix, theme));
        }

        let mut host = el()
            .w(NOTIFICATION_W_DIP)
            .origin(1.0, 0.0)
            .instant_changes()
            .hover_group()
            .child(stack_col)
            .child(close_pill);
        if self.animated {
            let (notif_tr, notif_enter, notif_exit) =
                panel_overlay_transition(Vec2::new(1.0, 0.0), theme.reduce_motion);
            host = host
                .transition(notif_tr)
                .transition_motion(notif_enter, notif_exit);
        } else {
            host = host.transition(Transition::none()).motion(Spring::NONE);
        }
        if let Some(key) = self.key {
            host = host.key(key);
        }

        if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, host)
        } else {
            host
        }
    }
}

fn notification_child_key(prefix: Option<&str>, suffix: &str) -> String {
    match prefix {
        Some(p) => format!("{p}-{suffix}"),
        None => format!("mac-notification-{suffix}"),
    }
}

fn build_notification_icon_slot(
    prefix: Option<&str>,
    app_badge: Option<El>,
    app_icon: Option<&'static Icon>,
    badge_accent: MacAccent,
    theme: &MacTheme,
) -> El {
    // Official `32×32` (`r = 8pt`) app icon centered inside a `40pt`-wide slot (`T5-P1-04`).
    let badge_inner = if let Some(custom) = app_badge {
        custom
    } else {
        let glyph = app_icon.unwrap_or(&MacIcon::BELL);
        let c0 = badge_accent.color(theme.dark, theme.high_contrast);
        let c1 = badge_accent.vibrant(theme.dark, theme.high_contrast);
        el().key(notification_child_key(prefix, "badge"))
            .size(NOTIFICATION_ICON_SIZE_DIP, NOTIFICATION_ICON_SIZE_DIP)
            .radius(NOTIFICATION_ICON_RADIUS_DIP)
            .continuous_corners()
            .center()
            .gradient(c0, c1)
            .border_gradient(
                theme.hairline_dip(),
                Color::WHITE.alpha(0.32),
                Color::WHITE.alpha(0.08),
            )
            .child(icon(glyph, 16.0).color(Color::WHITE))
    };
    row()
        .key(notification_child_key(prefix, "icon-slot"))
        .w(NOTIFICATION_ICON_SLOT_W_DIP)
        .h(NOTIFICATION_ICON_SIZE_DIP)
        .px(4.0)
        .center()
        .child(badge_inner)
}

fn build_notification_text_column(
    prefix: Option<&str>,
    title: &str,
    body: &str,
    timestamp: String,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    // Official typography & Vibrant foreground hierarchy (`T5-P1-04`, `T5-P2-05`):
    // - Title: `13pt Bold (700) lh 16`, `ls = -2%` (`-0.26`), Vibrant Primary.
    // - Body: `13pt Regular (400) lh 16`, `ls = -0.8%` (`-0.104`), Vibrant Primary.
    // - Timestamp: `11pt Regular (400) lh 14` tabular, Vibrant Tertiary.
    let title_style = TextStyle {
        weight: FONT_WEIGHT_BOLD,
        ..MacTypography::style(MacTextRole::Body, true)
    }
    .tracking(-0.26);
    let body_style = TextStyle {
        weight: FONT_WEIGHT_REGULAR,
        ..MacTypography::style(MacTextRole::Body, false)
    }
    .tracking(-0.104);
    let ts_style = MacTypography::style(MacTextRole::Subheadline, false).tabular_nums();

    let primary_fg = if theme.reduce_transparency || theme.high_contrast {
        palette.label_primary
    } else {
        palette.label_vibrant_primary
    };
    let ts_fg = if theme.reduce_transparency || theme.high_contrast {
        palette.label_secondary
    } else if theme.dark {
        Color::WHITE.alpha(0.56)
    } else {
        palette.label_secondary
    };

    let header = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(title.to_owned())
                .font(title_style)
                .color(primary_fg)
                .truncate()
                .grow(1.0)
                .shrink(),
        )
        .child(text(timestamp).font(ts_style).color(ts_fg));

    col()
        .key(notification_child_key(prefix, "copy"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(0.0)
        .child(header)
        .child(
            text(body.to_owned())
                .font(body_style)
                .color(primary_fg)
                .wrap()
                .w_full(),
        )
}

fn build_notification_attachment(
    prefix: Option<&str>,
    attachment: Option<El>,
    thumb_spec: Option<(&'static Icon, MacAccent)>,
) -> Option<El> {
    if let Some(thumb) = attachment {
        return Some(thumb);
    }
    let (glyph, accent) = thumb_spec?;
    Some(
        el().key(notification_child_key(prefix, "attachment"))
            .size(
                NOTIFICATION_ATTACHMENT_SIZE_DIP,
                NOTIFICATION_ATTACHMENT_SIZE_DIP,
            )
            .radius(NOTIFICATION_ATTACHMENT_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(NOTIFICATION_ATTACHMENT_RADIUS_DIP)
            .center()
            .gradient(accent.color(false, false), accent.vibrant(true, false))
            .border(0.5, Color::WHITE.alpha(0.28))
            .a11y_hidden()
            .child(icon(glyph, 16.0).color(Color::WHITE)),
    )
}

fn build_notification_action_button(
    prefix: Option<&str>,
    act: MacNotificationAction,
    theme: &MacTheme,
) -> El {
    let spec = theme.control_bg(ControlBgRole::Bordered, ControlState::Rest, false, true);
    let mut action_btn = row()
        .key(notification_child_key(prefix, "action"))
        .role("button")
        .label(act.label.clone())
        .h(24.0)
        .px(9.0)
        .w_fit()
        .max_w(84.0)
        .shrink()
        .center()
        .radius(CAPSULE_RADIUS_DIP);
    action_btn = apply_control_bg(
        action_btn,
        ControlBgRole::Bordered,
        ControlState::Rest,
        false,
        true,
        theme,
    )
    .radius(CAPSULE_RADIUS_DIP);
    action_btn = apply_glass_press_energize(action_btn, GLASS_PRESS_BUTTON_SCALE, theme)
        .hit()
        .child(
            text(act.label)
                .font(MacTypography::control_label(ControlSize::Small, true))
                .color(spec.fg)
                .truncate(),
        );
    if let Some(bind) = act.binder {
        action_btn = bind(action_btn);
    }
    action_btn
}

fn build_notification_close_pill(
    prefix: Option<&str>,
    force_close_visible: bool,
    on_close: Option<Box<dyn FnOnce(El) -> El>>,
    theme: &MacTheme,
    label_primary: Color,
) -> El {
    let close_bg = if theme.dark {
        srgb_rgba(48, 50, 58, 0.94)
    } else {
        srgb_rgba(248, 249, 252, 0.96)
    };
    let close_border = if theme.dark {
        Color::WHITE.alpha(0.24)
    } else {
        Color::BLACK.alpha(0.16)
    };
    let mut close_pill = row()
        .key(notification_child_key(prefix, "close"))
        .role("button")
        .label(theme.tr("Close Notification", "关闭通知"))
        .absolute(-3.0, -3.0)
        .size(
            NOTIFICATION_CLOSE_PILL_SIZE_DIP,
            NOTIFICATION_CLOSE_PILL_SIZE_DIP,
        )
        .radius(NOTIFICATION_CLOSE_PILL_SIZE_DIP * 0.5)
        .center()
        .fill(close_bg)
        .border(theme.hairline_dip(), close_border)
        .box_shadow(rune::Shadow::core_animation(
            0.0,
            2.0,
            4.0,
            Color::BLACK.alpha(0.24),
        ))
        .hit()
        .group_opacity(if force_close_visible { 1.0 } else { 0.0 }, 1.0)
        .child(icon(&MacIcon::XMARK, 9.5).color(label_primary));

    if let Some(on_close) = on_close {
        close_pill = on_close(close_pill);
    }
    close_pill
}

fn build_notification_stack_strip(prefix: Option<&str>, theme: &MacTheme) -> El {
    let rear_card = apply_density_glass(
        el().key(notification_child_key(prefix, "stack-1"))
            .absolute(
                NOTIFICATION_STACK_INSET_X_DIP,
                -(NOTIFICATION_STACK_CARD_H_DIP - NOTIFICATION_STACK_STRIP_H_DIP),
            )
            .size(NOTIFICATION_STACK_CARD_W_DIP, NOTIFICATION_STACK_CARD_H_DIP)
            .a11y_hidden(),
        OpticalDensityTier::ModalPanelAndSheet,
        NOTIFICATION_CORNER_RADIUS_DIP,
        None,
        theme,
    );
    el().key(notification_child_key(prefix, "stack-strip"))
        .size(NOTIFICATION_W_DIP, NOTIFICATION_STACK_STRIP_H_DIP)
        .clip_rounded(0.0)
        .a11y_hidden()
        .child(rear_card)
}

// ---------------------------------------------------------------------------
// MacMiniHud
// ---------------------------------------------------------------------------

/// Semantic payload displayed by [`MacMiniHud`].
#[derive(Clone, Debug)]
pub enum MiniHudKind {
    Volume { level: u8, muted: bool },
    Brightness { level: u8 },
    Custom {
        icon: &'static Icon,
        label: String,
        level: f32,
    },
}

impl PartialEq for MiniHudKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Volume { level: l0, muted: m0 },
                Self::Volume { level: l1, muted: m1 },
            ) => l0 == l1 && m0 == m1,
            (Self::Brightness { level: l0 }, Self::Brightness { level: l1 }) => l0 == l1,
            (
                Self::Custom {
                    icon: i0,
                    label: s0,
                    level: v0,
                },
                Self::Custom {
                    icon: i1,
                    label: s1,
                    level: v1,
                },
            ) => i0.name == i1.name && s0 == s1 && v0 == v1,
            _ => false,
        }
    }
}

/// macOS 27 compact `GlassTier::Small` Mini HUD (volume / brightness vector glyph + level track).
pub struct MacMiniHud {
    key: Option<String>,
    key_prefix: Option<String>,
    kind: MiniHudKind,
    subtitle: Option<String>,
    width: f32,
    animated: bool,
    shadow_margin: f32,
}

impl MacMiniHud {
    pub fn volume(level: u8, muted: bool) -> Self {
        Self {
            key: None,
            key_prefix: None,
            kind: MiniHudKind::Volume {
                level: level.min(100),
                muted,
            },
            subtitle: None,
            width: MINI_HUD_WIDTH_DIP,
            animated: true,
            shadow_margin: 0.0,
        }
    }

    pub fn brightness(level: u8) -> Self {
        Self {
            key: None,
            key_prefix: None,
            kind: MiniHudKind::Brightness {
                level: level.min(100),
            },
            subtitle: None,
            width: MINI_HUD_WIDTH_DIP,
            animated: true,
            shadow_margin: 0.0,
        }
    }

    pub fn custom(glyph: &'static Icon, label: impl Into<String>, level: f32) -> Self {
        Self {
            key: None,
            key_prefix: None,
            kind: MiniHudKind::Custom {
                icon: glyph,
                label: label.into(),
                level: if level.is_finite() {
                    level.clamp(0.0, 1.0)
                } else {
                    0.0
                },
            },
            subtitle: None,
            width: MINI_HUD_WIDTH_DIP,
            animated: true,
            shadow_margin: 0.0,
        }
    }

    /// Optional second-line status caption rendered with unclipped vertical line-height headroom.
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Scopes internal child keys under `{prefix}-*` so concurrent/replacing HUD instances in
    /// [`crate::overlay_host::SystemHudSlot`] never share child Rune keys.
    pub fn key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = Some(prefix.into());
        self
    }

    /// Enables/disables standalone Rune `panel_overlay_transition`. Set to `false` when mounted
    /// inside [`crate::overlay_host::SystemHudSlot`] so the instance's own `enter_exit_spring`
    /// drives entrance and dismissal cleanly at its frozen bottom-center anchor.
    pub fn animated(mut self, animated: bool) -> Self {
        self.animated = animated;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 80.0 {
            self.width = width;
        }
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let prefix = self.key_prefix.as_deref();
        let (glyph, title, frac, is_muted, value_text) = resolve_mini_hud_spec(&self.kind, theme);

        let red = MacAccent::Red.color(theme.dark, theme.high_contrast);
        let glyph_color = if is_muted { red } else { palette.label_primary };
        let track_w = (self.width - MINI_HUD_PAD_X_DIP * 2.0 - MINI_HUD_ICON_SIZE_DIP - 10.0)
            .max(24.0);
        let has_subtitle = self.subtitle.is_some();
        let hud_min_h = if has_subtitle { 64.0 } else { MINI_HUD_HEIGHT_DIP };
        let hud_pad_y = if has_subtitle {
            MINI_HUD_SUBTITLE_PAD_Y_DIP
        } else {
            MINI_HUD_PAD_Y_DIP
        };

        // Keep `.clip_rounded` on inner `clip_body` so outer `box_shadow` stays unclipped, and
        // size vertically via `min_h` + natural hug so line 2 text NEVER clips at the bottom edge.
        // Tier 3 `ModalPanelAndSheet`: fixed 36px blur sigma, Dark rgba(36,36,42,0.88) /
        // Light rgba(248,248,250,0.91) at 100% density from Frame 0.
        let mut hud = el()
            .role("status")
            .label(format!("{title}: {value_text}"))
            .w(self.width)
            .min_h(hud_min_h)
            .origin(0.5, 1.0)
            .instant_changes();
        if self.animated {
            let (hud_tr, hud_enter, hud_exit) =
                panel_overlay_transition(Vec2::new(0.5, 1.0), theme.reduce_motion);
            hud = hud
                .transition(hud_tr)
                .transition_motion(hud_enter, hud_exit);
        } else {
            hud = hud.transition(Transition::none()).motion(Spring::NONE);
        }

        if let Some(key) = self.key {
            hud = hud.key(key);
        }

        hud = apply_density_glass(
            hud,
            OpticalDensityTier::ModalPanelAndSheet,
            MINI_HUD_RADIUS_DIP,
            None,
            theme,
        );
        hud = apply_elevation_shadow(hud, FloatingElevation::Popover, theme.dark);

        let meter = build_mini_hud_meter(
            prefix,
            title,
            value_text,
            frac,
            is_muted,
            track_w,
            self.subtitle,
            theme,
        );

        let clip_body = row()
            .key(mini_hud_child_key(prefix, "body"))
            .w_full()
            .min_h(hud_min_h)
            .px(MINI_HUD_PAD_X_DIP)
            .py(hud_pad_y)
            .gap(10.0)
            .center_y()
            .radius(MINI_HUD_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(MINI_HUD_RADIUS_DIP)
            .child(
                el().size(MINI_HUD_ICON_SIZE_DIP, MINI_HUD_ICON_SIZE_DIP)
                    .center()
                    .child(icon(glyph, MINI_HUD_ICON_SIZE_DIP).color(glyph_color)),
            )
            .child(meter);

        hud = hud.child(clip_body);

        if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, hud)
        } else {
            hud
        }
    }
}

fn mini_hud_child_key(prefix: Option<&str>, suffix: &str) -> String {
    match prefix {
        Some(p) => format!("{p}-{suffix}"),
        None => format!("mac-mini-hud-{suffix}"),
    }
}

fn resolve_mini_hud_spec(
    kind: &MiniHudKind,
    theme: &MacTheme,
) -> (&'static Icon, String, f32, bool, String) {
    match kind {
        MiniHudKind::Volume { level, muted } => {
            let pct = (*level).min(100);
            let glyph = if *muted || pct == 0 {
                &MacIcon::SPEAKER_SLASH
            } else {
                &MacIcon::SPEAKER_WAVE
            };
            let val = if *muted {
                theme.tr("Muted", "静音").to_string()
            } else {
                format!("{pct}%")
            };
            (
                glyph,
                theme.tr("Volume", "音量").to_string(),
                if *muted { 0.0 } else { f32::from(pct) / 100.0 },
                *muted,
                val,
            )
        }
        MiniHudKind::Brightness { level } => {
            let pct = (*level).min(100);
            (
                &MacIcon::SUN,
                theme.tr("Brightness", "亮度").to_string(),
                f32::from(pct) / 100.0,
                false,
                format!("{pct}%"),
            )
        }
        MiniHudKind::Custom { icon, label, level } => {
            let f = level.clamp(0.0, 1.0);
            let pct = (f * 100.0).round() as u8;
            (*icon, label.clone(), f, false, format!("{pct}%"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_mini_hud_meter(
    prefix: Option<&str>,
    title: String,
    value_text: String,
    frac: f32,
    is_muted: bool,
    track_w: f32,
    subtitle: Option<String>,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let red = MacAccent::Red.color(theme.dark, theme.high_contrast);
    let fill_w = if frac <= 0.0 {
        0.0
    } else {
        (track_w * frac).clamp(MINI_HUD_TRACK_H_DIP, track_w)
    };
    let trough_fill = if theme.dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    };
    let fill_color = if theme.high_contrast {
        theme.accent_color()
    } else if theme.dark {
        Color::WHITE.alpha(0.92)
    } else {
        theme.accent_color()
    };

    let title_style = MacTypography::single_line(MacTextRole::Subheadline, true).lh(16.0);
    let val_style = MacTypography::single_line(MacTextRole::Subheadline, false)
        .lh(16.0)
        .tabular_nums();
    let sub_style = MacTypography::single_line(MacTextRole::Caption1, false).lh(15.0);
    let meter_gap = if subtitle.is_some() { 5.0 } else { 4.0 };

    let mut meter = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(meter_gap)
        .child(
            row()
                .w_full()
                .center_y()
                .child(text(title).font(title_style).color(palette.label_primary))
                .child(spacer())
                .child(
                    text(value_text)
                        .font(val_style)
                        .color(if is_muted { red } else { palette.label_secondary }),
                ),
        )
        .child(
            el().key(mini_hud_child_key(prefix, "track"))
                .w(track_w)
                .h(MINI_HUD_TRACK_H_DIP)
                .radius(MINI_HUD_TRACK_RADIUS_DIP)
                .fill(trough_fill)
                .children((fill_w > 0.0).then(|| {
                    el().key(mini_hud_child_key(prefix, "fill"))
                        .size(fill_w, MINI_HUD_TRACK_H_DIP)
                        .radius(MINI_HUD_TRACK_RADIUS_DIP)
                        .fill(fill_color)
                })),
        );
    if let Some(sub) = subtitle {
        meter = meter.child(
            text(sub)
                .key(mini_hud_child_key(prefix, "subtitle"))
                .font(sub_style)
                .color(palette.label_secondary)
                .truncate(),
        );
    }
    meter
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn notification_hug_height_attachment_and_single_clipped_stack_match_spec() {
        let single = notification_stack_layers(NotificationPresentation::Single);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].width, NOTIFICATION_W_DIP);

        let stack = notification_stack_layers(NotificationPresentation::Stack { count: 4 });
        assert_eq!(stack.len(), 2, "official stack has exactly 1 clipped rear card");
        assert_eq!(
            (stack[1].width, stack[1].height, stack[1].inset_x, stack[1].offset_y),
            (312.0, 68.0, 16.0, 8.0)
        );

        fn view(stacked: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            col()
                .gap(12.0)
                .child(
                    MacNotificationBanner::new("Build Succeeded", "0 warnings.")
                        .key("notif-short")
                        .timestamp("now")
                        .build(&theme),
                )
                .child(
                    MacNotificationBanner::new(
                        "Workspace Snapshot Ready",
                        "Light, Dark, and Split backdrop captures completed cleanly.",
                    )
                    .key("notif-long")
                    .timestamp("2m ago")
                    .attachment_thumbnail(&MacIcon::SPARKLES, MacAccent::Purple)
                    .presentation(if *stacked {
                        NotificationPresentation::Stack { count: 3 }
                    } else {
                        NotificationPresentation::Single
                    })
                    .build(&theme),
                )
                .child(MacMiniHud::volume(68, false).key("hud").build(&theme))
        }

        let mut rt = Runtime::new(false, view, (420.0, 320.0), Env::new(true, 1.5));
        rt.frame(0.0);
        let (short_r, _) = rt.presented("notif-short").expect("short notif");
        let (long_r, _) = rt.presented("notif-long").expect("long notif");
        assert_eq!(short_r[2].round(), 344.0);
        assert!(
            short_r[3] >= 54.0 && short_r[3] <= 60.0,
            "single-line V=HUG height should be ~56pt, got {}",
            short_r[3]
        );
        assert!(
            long_r[3] > short_r[3],
            "multi-line V=HUG banner ({}) must grow taller than single-line ({})",
            long_r[3],
            short_r[3]
        );
        assert!(rt.presented("mac-notification-attachment").is_some());
        assert!(rt.presented("mac-notification-stack-strip").is_none());

        let (icon_slot, _) = rt.presented("mac-notification-icon-slot").expect("40pt icon slot");
        assert!((icon_slot[2] - 40.0).abs() < 0.5);
        let (badge, _) = rt.presented("mac-notification-badge").expect("32x32 badge");
        assert_eq!((badge[2].round(), badge[3].round()), (32.0, 32.0));

        let (hud, _) = rt.presented("hud").expect("hud");
        assert_eq!((hud[2].round(), hud[3].round()), (228.0, 44.0));

        rt.update(|s, _| *s = true);
        rt.frame(0.0);
        let (strip, _) = rt
            .presented("mac-notification-stack-strip")
            .expect("344x8 stack strip");
        assert_eq!((strip[2].round(), strip[3].round()), (344.0, 8.0));
        assert!(rt.presented("mac-notification-stack-1").is_some());
        assert!(rt.presented("mac-notification-stack-2").is_none());

        // Verify Brightness and Muted MiniHud variants render cleanly under Reduce Transparency.
        fn hud_variants_view(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::light().with_reduce_transparency(true);
            col()
                .gap(8.0)
                .child(MacMiniHud::volume(0, true).key("hud-muted").build(&theme))
                .child(MacMiniHud::brightness(82).key("hud-bright").build(&theme))
                .child(
                    MacMiniHud::custom(&MacIcon::WIFI, "Signal", 0.75)
                        .key("hud-custom")
                        .build(&theme),
                )
        }
        let mut rt_hud = Runtime::new((), hud_variants_view, (300.0, 200.0), Env::new(false, 1.0));
        rt_hud.frame(0.0);
        assert!(rt_hud.presented("hud-muted").is_some());
        assert!(rt_hud.presented("hud-bright").is_some());
        assert!(rt_hud.presented("hud-custom").is_some());
    }
}
