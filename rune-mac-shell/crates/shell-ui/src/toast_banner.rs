//! Floating macOS 27 Tier 3 Liquid Glass desktop Toast Notification Banner state machine,
//! presentation gating policy (task 3.3), spring-driven stack reflow, and declarative Rune view.
//!
//! Pure Rust (`#![forbid(unsafe_code)]`, zero `windows*` dependencies), aligned with:
//! - `openspec/changes/wpn-notification-takeover/design.md` (D4, D6, D8)
//! - `openspec/changes/wpn-notification-takeover/specs/notification-presentation/spec.md`
//! - `docs/APPLE_LIQUID_GLASS_SPEC.md` & `docs/MACOS_DESIGN_BASELINE.md`
//! - `macos_kit::overlay_host` top-right `NotificationLane` stacking geometry (`10 DIP` gap,
//!   `16 DIP` right margin, `12 DIP` top gap, `24 DIP` slide travel, `5.0 s` default lifetime)

use std::fmt;
use std::sync::Arc;

use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::{
    AnchorRect, NOTIFICATION_DEFAULT_LIFETIME_SECS, NOTIFICATION_LANE_MARGIN_RIGHT_DIP,
    NOTIFICATION_LANE_SLIDE_X_DIP, NOTIFICATION_LANE_STACK_GAP_DIP, NOTIFICATION_LANE_TOP_GAP_DIP,
    NotificationLane, OVERLAY_PANEL_ENTER_ALPHA, OverlayAnchorMode, OverlayInstanceId,
    OverlayLifecyclePhase,
};
use rune::{
    Anim, Color, Cx, El, Pixels, Shadow, Spring, SurfaceFit, TextStyle, Transition, Tx, col, el,
    icon, row, text,
};

use crate::colors::{
    FloatingElevation, GlassMaterialVariant, apply_floating_elevation_shadow, apply_glass_surface,
    apply_popover_dual_hairline_bezel_with_accessibility, fallback_monogram,
    fallback_tile_gradient, fg_muted, fg_primary, fg_secondary, srgb_rgba,
    toast_banner_body_hover_fill, toast_banner_close_pill_border, toast_banner_close_pill_fill,
    toast_banner_close_pill_hover_fill,
};
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, REDUCE_MOTION_MAX_FADE_MS, SPRING_TOAST_ENTER, SPRING_TOAST_EXIT,
    SPRING_TOAST_REFLOW, ShellMotionProfile,
};
use crate::motion_config::MotionConfig;
use crate::popover::RgbaImage;
use crate::state::load_straight_rgba;
use crate::tokens::{
    POPOVER_SHADOW_MARGIN_DIP, POPOVER_SOFT_CLIP_BOTTOM_DIP, POPOVER_SOFT_CLIP_EDGE_DIP,
    TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP, TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
    TOAST_BANNER_CONTENT_GAP_DIP, TOAST_BANNER_CORNER_RADIUS_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP,
    TOAST_BANNER_DEFAULT_LIFETIME_SECS, TOAST_BANNER_DEFAULT_MAX_ACTIVE,
    TOAST_BANNER_ICON_RADIUS_DIP, TOAST_BANNER_ICON_SIZE_DIP, TOAST_BANNER_MARGIN_RIGHT_DIP,
    TOAST_BANNER_MIN_HEIGHT_DIP, TOAST_BANNER_PAD_BOTTOM_DIP, TOAST_BANNER_PAD_LEFT_DIP,
    TOAST_BANNER_PAD_RIGHT_DIP, TOAST_BANNER_PAD_TOP_DIP, TOAST_BANNER_SLIDE_X_DIP,
    TOAST_BANNER_STACK_GAP_DIP, TOAST_BANNER_TOP_GAP_DIP, TOAST_BANNER_WIDTH_DIP,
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

/// Maximum wrapped body lines rendered inside a single desktop toast banner card before graceful
/// ellipsis clamping, preventing pathological walls of text from overflowing the monitor.
const TOAST_BODY_MAX_LINES: usize = 3;
/// Approximate inner text column width (`344 - 12 - 36 - 10 - 14 = 272 DIP`).
const TOAST_TEXT_COLUMN_WIDTH_DIP: f32 = TOAST_BANNER_WIDTH_DIP
    - TOAST_BANNER_PAD_LEFT_DIP
    - TOAST_BANNER_ICON_SIZE_DIP
    - TOAST_BANNER_CONTENT_GAP_DIP
    - TOAST_BANNER_PAD_RIGHT_DIP;
/// Eyebrow (`app_name` + timestamp) line height in DIPs.
const TOAST_EYEBROW_LINE_HEIGHT_DIP: f32 = 15.0;
/// Primary title line height in DIPs (generous headroom for CJK + Latin descenders).
const TOAST_TITLE_LINE_HEIGHT_DIP: f32 = 18.0;
/// Body line height in DIPs (generous headroom for descenders `g, j, p, q, y`).
const TOAST_BODY_LINE_HEIGHT_DIP: f32 = 17.5;
/// Vertical gap between lines inside the toast banner text stack.
const TOAST_TEXT_GAP_DIP: f32 = 2.0;
/// Raw `QUERY_USER_NOTIFICATION_STATE` value for D3D exclusive fullscreen (`QUNS_RUNNING_D3D_FULL_SCREEN`).
pub const QUNS_RUNNING_D3D_FULL_SCREEN_RAW: i32 = 3;
/// Raw `QUERY_USER_NOTIFICATION_STATE` value for presentation mode (`QUNS_PRESENTATION_MODE`).
pub const QUNS_PRESENTATION_MODE_RAW: i32 = 4;

// ---------------------------------------------------------------------------
// 3.3 Presentation Gating Pure Logic (D4 / D6)
// ---------------------------------------------------------------------------

/// Pure helper returning `true` when raw `SHQueryUserNotificationState` equals `3`
/// (`QUNS_RUNNING_D3D_FULL_SCREEN`) or `4` (`QUNS_PRESENTATION_MODE`).
#[inline]
pub const fn is_quns_fullscreen_or_presentation(quns_state: i32) -> bool {
    quns_state == QUNS_RUNNING_D3D_FULL_SCREEN_RAW || quns_state == QUNS_PRESENTATION_MODE_RAW
}

/// Reason why a toast notification was routed silently to Notification Center instead of popping a
/// desktop banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToastSuppressionReason {
    /// User's pre-takeover Windows toast preference (`NOC_GLOBAL_SETTING_TOASTS_ENABLED`) was `0`.
    UserOriginallyDisabled,
    /// Shell Do Not Disturb mode is currently enabled.
    DoNotDisturb,
    /// OS reported D3D exclusive fullscreen (`QUNS == 3`) or Presentation Mode (`QUNS == 4`).
    FullscreenOrPresentation,
}

/// Pure routing decision returned by [`ToastPresentationPolicy::evaluate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToastPresentationDecision {
    /// Pop a floating desktop toast banner AND store the notification in Notification Center.
    ShowBannerAndStore,
    /// Do NOT pop a desktop banner; still store the notification in Notification Center.
    NotificationCenterOnly(ToastSuppressionReason),
}

impl ToastPresentationDecision {
    /// Returns `true` iff the desktop banner should be presented.
    #[inline]
    pub const fn should_show_banner(self) -> bool {
        matches!(self, Self::ShowBannerAndStore)
    }

    /// Returns the suppression reason when the banner is withheld (`None` when showing).
    #[inline]
    pub const fn suppression_reason(self) -> Option<ToastSuppressionReason> {
        match self {
            Self::ShowBannerAndStore => None,
            Self::NotificationCenterOnly(reason) => Some(reason),
        }
    }
}

/// Pure presentation policy inputs evaluated before popping a desktop toast banner (task 3.3).
///
/// Regardless of the decision, callers still persist the incoming notification into Notification
/// Center and Dock unread badges; this policy strictly controls whether the floating desktop
/// banner pops up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ToastPresentationPolicy {
    /// Whether the shell's Do Not Disturb toggle is enabled.
    pub is_dnd_enabled: bool,
    /// Whether the user had natively disabled toast banners prior to WPN takeover
    /// (`NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0`, design D4).
    pub user_originally_disabled: bool,
    /// Whether `SHQueryUserNotificationState` returned `3` (`QUNS_RUNNING_D3D_FULL_SCREEN`) or
    /// `4` (`QUNS_PRESENTATION_MODE`) (design D6).
    pub user_notification_state_fullscreen_or_presentation: bool,
}

impl ToastPresentationPolicy {
    /// Constructs a [`ToastPresentationPolicy`] directly from raw `SHQueryUserNotificationState`.
    #[inline]
    pub const fn from_quns(
        is_dnd_enabled: bool,
        user_originally_disabled: bool,
        quns_state: i32,
    ) -> Self {
        Self {
            is_dnd_enabled,
            user_originally_disabled,
            user_notification_state_fullscreen_or_presentation: is_quns_fullscreen_or_presentation(
                quns_state,
            ),
        }
    }

    /// Evaluates whether the notification should pop a desktop banner or go to Notification Center
    /// only.
    #[inline]
    pub const fn evaluate(self) -> ToastPresentationDecision {
        if self.user_originally_disabled {
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled,
            )
        } else if self.is_dnd_enabled {
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        } else if self.user_notification_state_fullscreen_or_presentation {
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation,
            )
        } else {
            ToastPresentationDecision::ShowBannerAndStore
        }
    }

    /// Convenience boolean predicate (`true` iff the desktop banner should be shown).
    #[inline]
    pub const fn should_show_banner(self) -> bool {
        self.evaluate().should_show_banner()
    }
}

/// Top-level pure predicate deciding whether a desktop toast banner should pop under `policy`.
#[inline]
pub const fn should_show_banner(policy: ToastPresentationPolicy) -> bool {
    policy.should_show_banner()
}

// ---------------------------------------------------------------------------
// Banner Item, Input DTO & Callbacks
// ---------------------------------------------------------------------------

/// Incoming notification payload submitted by `shell-app` (from WPN `WpnEvent` or Shell-mode
/// `NIF_INFO` tray balloon) into [`ToastBannerState::push_or_update`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ToastBannerInput {
    pub id: u32,
    pub aumid: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub tag: String,
    pub group: String,
    /// Arrival timestamp in Unix epoch seconds (`0` displays localized `"刚刚"` / `"Now"`).
    pub arrival_time: i64,
    pub icon_rgba: Option<RgbaImage>,
    /// Optional custom auto-dismiss lifetime in seconds (falls back to
    /// [`TOAST_BANNER_DEFAULT_LIFETIME_SECS`]).
    pub lifetime_secs: Option<f32>,
}

impl ToastBannerInput {
    /// Creates a new [`ToastBannerInput`] with sensible defaults.
    pub fn new(
        id: u32,
        aumid: impl Into<String>,
        app_name: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id,
            aumid: aumid.into(),
            app_name: app_name.into(),
            title: title.into(),
            body: body.into(),
            tag: String::new(),
            group: String::new(),
            arrival_time: 0,
            icon_rgba: None,
            lifetime_secs: None,
        }
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = tag.into();
        self
    }

    pub fn with_group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    pub fn with_arrival_time(mut self, arrival_time: i64) -> Self {
        self.arrival_time = arrival_time;
        self
    }

    pub fn with_icon_rgba(mut self, icon_rgba: Option<RgbaImage>) -> Self {
        self.icon_rgba = icon_rgba;
        self
    }

    pub fn with_lifetime_secs(mut self, secs: f32) -> Self {
        self.lifetime_secs = Some(secs);
        self
    }
}

/// Self-contained desktop toast banner item holding notification metadata, icon bitmap, countdown
/// timer state, and hover interaction state.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastBannerItem {
    pub id: u32,
    pub aumid: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub tag: String,
    pub group: String,
    pub arrival_time: i64,
    pub icon_rgba: Option<RgbaImage>,
    /// Configured lifetime (seconds) restored whenever the card refreshes in-place.
    pub lifetime_secs: f32,
    /// Remaining auto-dismiss countdown seconds (`None` while dismissing or persistent).
    pub remaining_secs: Option<f32>,
    /// `true` while auto-dismiss countdown is frozen due to pointer hover.
    pub countdown_paused: bool,
    /// `true` while the pointer is hovering directly over this banner card.
    pub hovered: bool,
    /// Forces the top-left close pill (`×`) visible (useful for deterministic hover snapshots).
    pub force_close_visible: bool,
}

impl ToastBannerItem {
    fn from_input(input: ToastBannerInput, default_lifetime_secs: f32) -> Self {
        let lifetime = sanitize_lifetime(input.lifetime_secs, default_lifetime_secs);
        Self {
            id: input.id,
            aumid: input.aumid,
            app_name: input.app_name,
            title: input.title,
            body: input.body,
            tag: input.tag,
            group: input.group,
            arrival_time: input.arrival_time,
            icon_rgba: input.icon_rgba,
            lifetime_secs: lifetime,
            remaining_secs: Some(lifetime),
            countdown_paused: false,
            hovered: false,
            force_close_visible: false,
        }
    }

    /// Returns `true` when the card should render a dedicated app-name eyebrow above the bold
    /// title (both non-empty and case-insensitively distinct).
    #[inline]
    pub fn has_distinct_eyebrow(&self) -> bool {
        let app = self.app_name.trim();
        let title = self.title.trim();
        !app.is_empty() && !title.is_empty() && !app.eq_ignore_ascii_case(title)
    }

    /// Returns the resolved primary headline (`title`, falling back to `app_name`).
    #[inline]
    pub fn display_headline(&self) -> &str {
        let title = self.title.trim();
        if !title.is_empty() {
            title
        } else if !self.app_name.trim().is_empty() {
            self.app_name.trim()
        } else {
            "Notification"
        }
    }
}

/// Outcome returned by [`ToastBannerState::push_or_update`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPushOutcome {
    /// A new banner card was inserted into the top-right stack.
    Inserted {
        instance_id: OverlayInstanceId,
        id: u32,
    },
    /// An existing active card with the same `(aumid, tag)` (or same non-zero `id`) was refreshed
    /// in-place and its countdown reset without adding a duplicate card.
    UpdatedInPlace {
        instance_id: OverlayInstanceId,
        id: u32,
    },
    /// The incoming payload had an empty body (e.g. `NIF_INFO` balloon withdrawal), triggering
    /// dismissal of matching card(s) without inserting a blank banner.
    DismissedEmptyBody { dismissed_count: usize },
}

/// Callback receiving a notification `id` (`u32`) on click-activation, user dismiss, or expiry.
pub type ToastBannerIdCallback = Arc<dyn Fn(u32) + Send + Sync>;

/// Callback receiving `(interactive_hit_rects_dip, backdrop_card_rects_dip)` whenever card
/// rectangles move, resize, appear, or disappear so `shell-compositor` keeps `WM_NCHITTEST` and
/// DirectComposition `HostBackdrop` in pixel lockstep.
pub type ToastBannerRectsCallback = Arc<dyn Fn(&[[f32; 4]], &[[f32; 4]]) + Send + Sync>;

/// Callback fired when the toast banner window transitions between hidden (`false`) and visible
/// (`true`).
pub type ToastBannerVisibilityCallback = Arc<dyn Fn(bool) + Send + Sync>;

/// Integration callbacks wired by `shell-app` to connect user banner clicks, dismisses, expiry,
/// and compositor hit/backdrop rects.
#[derive(Clone, Default)]
pub struct ToastBannerCallbacks {
    /// User clicked the notification banner body (activate source app or send `NIN_BALLOONUSERCLICK`).
    pub on_activate: Option<ToastBannerIdCallback>,
    /// User explicitly clicked the hover close button (`×`).
    pub on_dismiss: Option<ToastBannerIdCallback>,
    /// Banner auto-dismissed after its countdown elapsed (e.g. send `NIN_BALLOONTIMEOUT`).
    pub on_expired: Option<ToastBannerIdCallback>,
    /// Card interactive hit rects and backdrop card rects changed in window-local DIP coordinates.
    pub on_rects_changed: Option<ToastBannerRectsCallback>,
    /// Banner stack transitioned between empty (`false`) and visible (`true`).
    pub on_visibility_changed: Option<ToastBannerVisibilityCallback>,
}

impl fmt::Debug for ToastBannerCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastBannerCallbacks")
            .field("on_activate", &self.on_activate.is_some())
            .field("on_dismiss", &self.on_dismiss.is_some())
            .field("on_expired", &self.on_expired.is_some())
            .field("on_rects_changed", &self.on_rects_changed.is_some())
            .field("on_visibility_changed", &self.on_visibility_changed.is_some())
            .finish()
    }
}

/// Per-frame step summary returned by [`ToastBannerState::step`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToastBannerTickResult {
    /// `true` when any card's visual transform, opacity, phase, or membership changed.
    pub visual_changed: bool,
    /// `true` while any enter/exit/reflow spring is still in motion (requires 120 Hz frames).
    pub needs_animation_frame: bool,
    /// Minimum remaining seconds until the next unpaused active card expires (`None` when paused
    /// or empty — allows 0 Hz sleep until exact expiry!).
    pub next_expiry_secs: Option<f32>,
    /// Notification IDs whose countdown expired during this step.
    pub expired_ids: Vec<u32>,
    /// `true` when the very last live card finished dismissing during this step (`0 fps` hide).
    pub became_empty: bool,
}

// ---------------------------------------------------------------------------
// Text Measurement & Safe Truncation Helpers
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_lifetime(custom: Option<f32>, default_secs: f32) -> f32 {
    let fallback = if default_secs.is_finite() && default_secs > 0.0 {
        default_secs
    } else {
        TOAST_BANNER_DEFAULT_LIFETIME_SECS
    };
    match custom {
        Some(v) if v.is_finite() && v > 0.0 => v,
        _ => fallback,
    }
}

#[inline]
fn approx_char_advance_dip(ch: char) -> f32 {
    if ch.is_ascii_whitespace() {
        3.8
    } else if ch.is_ascii_uppercase() || matches!(ch, 'm' | 'w' | 'M' | 'W' | '@' | '%') {
        8.2
    } else if ch.is_ascii() {
        6.5
    } else {
        // CJK full-width & emoji glyph advance at ~12.5 DIP body font size.
        12.6
    }
}

/// Clamps overly verbose toast bodies to at most [`TOAST_BODY_MAX_LINES`] wrapped lines with a clean
/// `…` ellipsis so single cards stay compact and never clip descenders or overflow the monitor.
pub fn clamp_toast_body_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let max_line_w = (TOAST_TEXT_COLUMN_WIDTH_DIP - 4.0).max(80.0);
    let mut lines = 1usize;
    let mut line_w = 0.0_f32;
    let mut out = String::with_capacity(trimmed.len().min(192));
    let mut chars = trimmed.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            if lines >= TOAST_BODY_MAX_LINES {
                if chars.peek().is_some() {
                    out = out.trim_end().to_string();
                    out.push('…');
                }
                break;
            }
            out.push('\n');
            lines += 1;
            line_w = 0.0;
            continue;
        }
        let adv = approx_char_advance_dip(ch);
        if line_w + adv > max_line_w {
            if lines >= TOAST_BODY_MAX_LINES {
                out = out.trim_end().to_string();
                if out.chars().count() > 1 {
                    out.pop();
                }
                out.push('…');
                break;
            }
            lines += 1;
            line_w = adv;
        } else {
            line_w += adv;
        }
        out.push(ch);
    }

    out
}

/// Deterministically estimates the natural card height in DIPs for `item` prior to GPU layout
/// measurement (`on_layout`), eliminating Frame-0 -> Frame-1 stack jitter.
pub fn estimate_toast_card_height_dip(item: &ToastBannerItem) -> f32 {
    let body = clamp_toast_body_text(&item.body);
    let body_lines = if body.is_empty() {
        0usize
    } else {
        let max_line_w = (TOAST_TEXT_COLUMN_WIDTH_DIP - 4.0).max(80.0);
        let mut lines = 1usize;
        let mut line_w = 0.0_f32;
        for ch in body.chars() {
            if ch == '\n' {
                lines += 1;
                line_w = 0.0;
                continue;
            }
            let adv = approx_char_advance_dip(ch);
            if line_w + adv > max_line_w {
                lines += 1;
                line_w = adv;
            } else {
                line_w += adv;
            }
        }
        lines.min(TOAST_BODY_MAX_LINES)
    };

    let mut content_h = TOAST_TITLE_LINE_HEIGHT_DIP;
    if item.has_distinct_eyebrow() {
        content_h += TOAST_EYEBROW_LINE_HEIGHT_DIP + TOAST_TEXT_GAP_DIP;
    }
    if body_lines > 0 {
        content_h += TOAST_TEXT_GAP_DIP + (body_lines as f32) * TOAST_BODY_LINE_HEIGHT_DIP;
    }
    let min_icon_h = TOAST_BANNER_ICON_SIZE_DIP;
    let total_h = content_h.max(min_icon_h) + TOAST_BANNER_PAD_TOP_DIP + TOAST_BANNER_PAD_BOTTOM_DIP;
    total_h.max(TOAST_BANNER_MIN_HEIGHT_DIP).ceil()
}

// ---------------------------------------------------------------------------
// Live Slot & State Machine (`ToastBannerSlot` + `ToastBannerState`)
// ---------------------------------------------------------------------------

/// Live animated slot inside [`ToastBannerState`] carrying its own [`OverlayInstanceId`],
/// `macos_kit::overlay_host::OverlayAnchorMode::TopRightNotification` geometry, vertical reflow
/// spring, and enter/exit spring.
#[derive(Clone)]
pub struct ToastBannerSlot {
    pub instance_id: OverlayInstanceId,
    pub item: ToastBannerItem,
    pub anchor_mode: OverlayAnchorMode,
    pub phase: OverlayLifecyclePhase,
    /// Target top-right card rect in content-local DIPs (`x = 0`, `y = stack_offset_y`,
    /// `w = 344`, `h = effective_height`).
    pub target_rect: AnchorRect,
    /// Smooth vertical reflow spring (`SPRING_TOAST_REFLOW`, snaps under `reduce_motion`).
    pub y_spring: AnalyticSpring1D,
    /// Enter (`0 -> 1`) / Dismiss (`1 -> 0`) progress spring preserving velocity on interruption.
    pub enter_exit_spring: AnalyticSpring1D,
    pub estimated_height_dip: f32,
    pub measured_height_dip: Option<f32>,
    icon_pixels: Option<Pixels>,
}

impl fmt::Debug for ToastBannerSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastBannerSlot")
            .field("instance_id", &self.instance_id)
            .field("item", &self.item)
            .field("anchor_mode", &self.anchor_mode)
            .field("phase", &self.phase)
            .field("target_rect", &self.target_rect)
            .field("y_spring", &self.y_spring)
            .field("enter_exit_spring", &self.enter_exit_spring)
            .field("estimated_height_dip", &self.estimated_height_dip)
            .field("measured_height_dip", &self.measured_height_dip)
            .field("has_icon_pixels", &self.icon_pixels.is_some())
            .finish()
    }
}

impl ToastBannerSlot {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn effective_height_dip(&self) -> f32 {
        self.measured_height_dip
            .unwrap_or(self.estimated_height_dip)
            .max(TOAST_BANNER_MIN_HEIGHT_DIP)
    }

    /// Current visual opacity:
    /// - Under normal motion: Frame-0 locked `1.0` (`OVERLAY_PANEL_ENTER_ALPHA`) during
    ///   `Entering`/`Active` (zero glass bleed-through), smoothly fading `1.0 -> 0.0` on dismiss.
    /// - Under `Reduce Motion`: pure `<= 80 ms` opacity fade on BOTH entrance (`0 -> 1`) and
    ///   dismissal (`1 -> 0`) with zero spatial slide or bounce.
    #[inline]
    pub fn visual_opacity(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            match self.phase {
                OverlayLifecyclePhase::Active => 1.0,
                OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Dismissing => {
                    self.enter_exit_spring.pos.clamp(0.0, 1.0)
                }
            }
        } else {
            match self.phase {
                OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                    OVERLAY_PANEL_ENTER_ALPHA
                }
                OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
            }
        }
    }

    /// Horizontal slide displacement along the top-right X axis (`+24 -> 0 DIP` on enter,
    /// `0 -> +24 DIP` on dismiss; strictly `0.0` under `reduce_motion`).
    #[inline]
    pub fn visual_slide_offset_x(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 0.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        (1.0 - progress) * TOAST_BANNER_SLIDE_X_DIP
    }

    /// Current live card rectangle `[x, y, w, h]` in expanded window-local client DIPs (including
    /// `shadow_margin_dip` and active spring transforms).
    #[inline]
    pub fn visual_card_rect_in_window(
        &self,
        shadow_margin_dip: f32,
        reduce_motion: bool,
    ) -> [f32; 4] {
        let margin = shadow_margin_dip.max(0.0);
        let x = margin + self.visual_slide_offset_x(reduce_motion);
        let y = margin + self.y_spring.pos.max(0.0);
        [x, y, TOAST_BANNER_WIDTH_DIP, self.effective_height_dip()]
    }

    /// Interactive `WM_NCHITTEST` `HTCLIENT` rectangles in window-local client DIPs for this slot.
    /// Returns the card body rectangle plus (when the top-left close pill is visible or hovered)
    /// the overhanging `20×20 DIP` close-button hitbox so clicks on the `×` pill never pass through.
    pub fn interactive_hit_rects_in_window(
        &self,
        shadow_margin_dip: f32,
        reduce_motion: bool,
    ) -> Vec<[f32; 4]> {
        if !self.is_active() {
            return Vec::new();
        }
        let card = self.visual_card_rect_in_window(shadow_margin_dip, reduce_motion);
        let mut rects = Vec::with_capacity(2);
        rects.push(card);
        if self.item.hovered || self.item.force_close_visible {
            rects.push([
                (card[0] + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP).max(0.0),
                (card[1] + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP).max(0.0),
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
            ]);
        }
        rects
    }

    fn upload_icon_from_item(&mut self) {
        self.icon_pixels = self.item.icon_rgba.as_ref().and_then(|img| {
            if !img.is_valid() {
                return None;
            }
            let px = Pixels::new();
            if load_straight_rgba(&px, img.width, img.height, img.rgba.clone()) {
                Some(px)
            } else {
                None
            }
        });
    }

    fn begin_dismiss(&mut self, reduce_motion: bool) {
        if self.phase == OverlayLifecyclePhase::Dismissing {
            return;
        }
        self.phase = OverlayLifecyclePhase::Dismissing;
        self.item.remaining_secs = None;
        self.item.hovered = false;
        self.item.countdown_paused = false;
        // Freeze Y position during dismiss (matching `NotificationLane` frozen_rect contract).
        self.y_spring.snap_to(self.y_spring.pos);
        if reduce_motion && self.enter_exit_spring.pos <= 0.01 {
            self.enter_exit_spring.snap_to(0.0);
        } else {
            // Preserves instantaneous spring velocity on mid-flight interruption!
            self.enter_exit_spring.retarget(0.0);
        }
    }
}

/// Complete live state for the desktop Toast Notification Banner overlay surface.
pub struct ToastBannerState {
    slots: Vec<ToastBannerSlot>,
    max_active: usize,
    default_lifetime_secs: f32,
    pub pause_entire_stack_on_hover: bool,
    stack_hovered: bool,
    pub dark: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub locale: UiLocale,
    pub motion_config: MotionConfig,
    pub shadow_margin_dip: f32,
    pub now_unix_secs: i64,
    clock_now: f64,
    pub callbacks: ToastBannerCallbacks,
    last_emitted_visible: bool,
    last_emitted_hit_rects: Vec<[f32; 4]>,
    last_emitted_backdrop_rects: Vec<[f32; 4]>,
}

impl fmt::Debug for ToastBannerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastBannerState")
            .field("slots", &self.slots)
            .field("max_active", &self.max_active)
            .field("default_lifetime_secs", &self.default_lifetime_secs)
            .field("pause_entire_stack_on_hover", &self.pause_entire_stack_on_hover)
            .field("stack_hovered", &self.stack_hovered)
            .field("dark", &self.dark)
            .field("reduce_motion", &self.reduce_motion)
            .field("reduce_transparency", &self.reduce_transparency)
            .field("locale", &self.locale)
            .field("shadow_margin_dip", &self.shadow_margin_dip)
            .field("now_unix_secs", &self.now_unix_secs)
            .field("callbacks", &self.callbacks)
            .finish()
    }
}

impl Default for ToastBannerState {
    fn default() -> Self {
        Self::new(ToastBannerCallbacks::default())
    }
}

impl ToastBannerState {
    /// Creates an empty desktop toast banner state with macOS 27 defaults (`max_active = 3`,
    /// `lifetime = 5.0 s`, `shadow_margin = 36.0 DIP`, `pause_entire_stack_on_hover = true`).
    pub fn new(callbacks: ToastBannerCallbacks) -> Self {
        Self {
            slots: Vec::new(),
            max_active: TOAST_BANNER_DEFAULT_MAX_ACTIVE,
            default_lifetime_secs: TOAST_BANNER_DEFAULT_LIFETIME_SECS,
            pause_entire_stack_on_hover: true,
            stack_hovered: false,
            dark: true,
            reduce_motion: false,
            reduce_transparency: false,
            locale: UiLocale::default(),
            motion_config: MotionConfig::default(),
            shadow_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            now_unix_secs: 0,
            clock_now: 0.0,
            callbacks,
            last_emitted_visible: false,
            last_emitted_hit_rects: Vec::new(),
            last_emitted_backdrop_rects: Vec::new(),
        }
    }

    pub fn with_max_active(mut self, max_active: usize) -> Self {
        self.max_active = max_active.max(1);
        self
    }

    pub fn with_default_lifetime_secs(mut self, secs: f32) -> Self {
        if secs.is_finite() && secs > 0.0 {
            self.default_lifetime_secs = secs;
        }
        self
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
    }

    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
    }

    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            POPOVER_SHADOW_MARGIN_DIP
        };
    }

    pub fn set_now_unix_secs(&mut self, now_unix_secs: i64) {
        self.now_unix_secs = now_unix_secs;
    }

    /// Returns the resolved [`ShellMotionProfile`] combining `MotionConfig` and OS `Reduce Motion`.
    #[inline]
    pub fn motion_profile(&self) -> ShellMotionProfile {
        ShellMotionProfile::from_config(&self.motion_config, self.reduce_motion)
    }

    /// Returns whether `Reduce Motion` is effectively active for this surface.
    #[inline]
    pub fn effective_reduce_motion(&self) -> bool {
        self.motion_profile().reduce_motion
    }

    /// Evaluates [`ToastPresentationPolicy`] and pushes/updates the banner only when permitted.
    ///
    /// Note: Even when `policy` suppresses the banner (`NotificationCenterOnly`), an empty-body
    /// withdrawal payload still dismisses any currently visible matching card so retracted bubbles
    /// never linger on screen.
    pub fn push_with_policy(
        &mut self,
        input: ToastBannerInput,
        policy: ToastPresentationPolicy,
    ) -> (ToastPresentationDecision, Option<ToastPushOutcome>) {
        if input.body.trim().is_empty() {
            let outcome = self.push_or_update(input);
            return (policy.evaluate(), Some(outcome));
        }
        let decision = policy.evaluate();
        if !decision.should_show_banner() {
            return (decision, None);
        }
        let outcome = self.push_or_update(input);
        (decision, Some(outcome))
    }

    /// Inserts a new desktop toast banner, refreshes an existing `(aumid, tag)` (or matching `id`)
    /// card in-place, or dismisses matching card(s) when `input.body` is empty (e.g. `NIF_INFO`
    /// balloon withdrawal).
    pub fn push_or_update(&mut self, input: ToastBannerInput) -> ToastPushOutcome {
        let rm = self.effective_reduce_motion();

        // Empty body triggers dismissal of matching card(s) without spawning a blank banner.
        if input.body.trim().is_empty() {
            let dismissed = if (!input.tag.trim().is_empty()
                && self.dismiss_by_tag(&input.aumid, &input.tag))
                || (input.id != 0 && self.dismiss_by_id(input.id))
            {
                1
            } else if !input.aumid.trim().is_empty() {
                self.dismiss_by_aumid(&input.aumid)
            } else {
                0
            };
            return ToastPushOutcome::DismissedEmptyBody {
                dismissed_count: dismissed,
            };
        }

        // Priority 1: Same `(aumid, tag)` when `tag` is non-empty -> refresh in-place & reset timer.
        let existing_idx = if !input.tag.trim().is_empty() {
            self.slots.iter().position(|slot| {
                slot.is_active()
                    && slot.item.aumid == input.aumid
                    && slot.item.tag == input.tag
            })
        } else {
            None
        }
        // Priority 2: Same non-zero `id` -> refresh in-place (handles WPN `Updated` events).
        .or_else(|| {
            if input.id != 0 {
                self.slots
                    .iter()
                    .position(|slot| slot.is_active() && slot.item.id == input.id)
            } else {
                None
            }
        });

        if let Some(idx) = existing_idx {
            let lifetime = sanitize_lifetime(input.lifetime_secs, self.default_lifetime_secs);
            let icon_changed = self.slots[idx].item.icon_rgba != input.icon_rgba;
            let slot = &mut self.slots[idx];
            slot.item.id = input.id;
            slot.item.aumid = input.aumid;
            slot.item.app_name = input.app_name;
            slot.item.title = input.title;
            slot.item.body = input.body;
            slot.item.tag = input.tag;
            slot.item.group = input.group;
            slot.item.arrival_time = input.arrival_time;
            slot.item.lifetime_secs = lifetime;
            slot.item.remaining_secs = Some(lifetime);
            if icon_changed {
                slot.item.icon_rgba = input.icon_rgba;
                slot.upload_icon_from_item();
            }
            slot.estimated_height_dip = estimate_toast_card_height_dip(&slot.item);
            slot.measured_height_dip = None;
            let instance_id = slot.instance_id;
            let id = slot.item.id;
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
            return ToastPushOutcome::UpdatedInPlace { instance_id, id };
        }

        // Evict the oldest active card if stack capacity is reached.
        if self.active_count() >= self.max_active
            && let Some(oldest) = self.slots.iter_mut().find(|slot| slot.is_active())
        {
            oldest.begin_dismiss(rm);
        }

        let item = ToastBannerItem::from_input(input, self.default_lifetime_secs);
        let id = item.id;
        let est_h = estimate_toast_card_height_dip(&item);
        let instance_id = OverlayInstanceId::next();

        // Compute stack_y below currently active cards (`10 DIP` gap matching `NotificationLane`).
        self.reflow_active_targets(rm);
        let stack_y = self.next_active_stack_y();
        let target_rect = compute_lane_content_rect(est_h, stack_y);

        let mut enter_spring = AnalyticSpring1D::normalized(0.0);
        enter_spring.retarget(1.0);

        let mut slot = ToastBannerSlot {
            instance_id,
            item,
            anchor_mode: OverlayAnchorMode::TopRightNotification,
            phase: OverlayLifecyclePhase::Entering,
            target_rect,
            y_spring: AnalyticSpring1D::new(stack_y),
            enter_exit_spring: enter_spring,
            estimated_height_dip: est_h,
            measured_height_dip: None,
            icon_pixels: None,
        };
        slot.upload_icon_from_item();
        self.slots.push(slot);
        self.sync_hover_pause_flags();
        self.emit_geometry_and_visibility();

        ToastPushOutcome::Inserted { instance_id, id }
    }

    /// Transitions the active banner with notification `id` into `Dismissing` and smoothly reflows
    /// remaining active banners upward via [`SPRING_TOAST_REFLOW`].
    pub fn dismiss_by_id(&mut self, id: u32) -> bool {
        let rm = self.effective_reduce_motion();
        let mut found = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.id == id {
                slot.begin_dismiss(rm);
                found = true;
            }
        }
        if found {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        found
    }

    /// Transitions the active banner matching `(aumid, tag)` (`tag` non-empty) into `Dismissing`
    /// and smoothly reflows remaining banners.
    pub fn dismiss_by_tag(&mut self, aumid: &str, tag: &str) -> bool {
        if tag.trim().is_empty() {
            return false;
        }
        let rm = self.effective_reduce_motion();
        let mut found = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.aumid == aumid && slot.item.tag == tag {
                slot.begin_dismiss(rm);
                found = true;
            }
        }
        if found {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        found
    }

    /// Transitions all active banners belonging to `aumid` into `Dismissing` (used for empty-body
    /// `NIF_INFO` tray balloon retraction when `tag` is empty). Returns the number dismissed.
    pub fn dismiss_by_aumid(&mut self, aumid: &str) -> usize {
        if aumid.trim().is_empty() {
            return 0;
        }
        let rm = self.effective_reduce_motion();
        let mut count = 0usize;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.aumid == aumid {
                slot.begin_dismiss(rm);
                count += 1;
            }
        }
        if count > 0 {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        count
    }

    /// Transitions all currently active banners into `Dismissing`.
    pub fn dismiss_all(&mut self) -> bool {
        let rm = self.effective_reduce_motion();
        let mut any = false;
        for slot in &mut self.slots {
            if slot.is_active() {
                slot.begin_dismiss(rm);
                any = true;
            }
        }
        if any {
            self.stack_hovered = false;
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        any
    }

    /// Immediately clears all active and dismissing banners without exit animations.
    pub fn clear_immediate(&mut self) {
        self.slots.clear();
        self.stack_hovered = false;
        self.emit_geometry_and_visibility();
    }

    /// Updates pointer hover state on a specific banner card (`id`), freezing/resuming countdown
    /// timers accordingly and updating interactive hit rectangles for the overhanging close pill.
    pub fn set_card_hovered(&mut self, id: u32, hovered: bool) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.is_active() && slot.item.id == id && slot.item.hovered != hovered {
                slot.item.hovered = hovered;
                changed = true;
            }
        }
        if changed {
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Updates whole-stack hover state (for example from a Win32 surface hook).
    pub fn set_stack_hovered(&mut self, hovered: bool) -> bool {
        if self.stack_hovered == hovered {
            return false;
        }
        self.stack_hovered = hovered;
        self.sync_hover_pause_flags();
        true
    }

    /// Clears hover state across the entire stack (call on Win32 `WM_MOUSELEAVE` / `PointerLeave`).
    pub fn clear_all_hover(&mut self) -> bool {
        let mut changed = self.stack_hovered;
        self.stack_hovered = false;
        for slot in &mut self.slots {
            if slot.item.hovered {
                slot.item.hovered = false;
                changed = true;
            }
        }
        if changed {
            self.sync_hover_pause_flags();
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Forces the top-left close pill (`×`) visible on banner `id` (used for deterministic
    /// headless hover-state visual snapshots).
    pub fn set_force_close_visible(&mut self, id: u32, visible: bool) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.item.id == id && slot.item.force_close_visible != visible {
                slot.item.force_close_visible = visible;
                changed = true;
            }
        }
        if changed {
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Returns `true` if any active card or the stack itself is currently hovered.
    #[inline]
    pub fn is_any_hovered(&self) -> bool {
        self.stack_hovered || self.slots.iter().any(|s| s.is_active() && s.item.hovered)
    }

    /// Snaps all currently entering banners directly to settled `Active` and snaps vertical reflow
    /// springs to their targets (used for deterministic static GPU snapshots).
    pub fn snap_all_active(&mut self) {
        let rm = self.effective_reduce_motion();
        self.reflow_active_targets(rm);
        for slot in &mut self.slots {
            if slot.phase == OverlayLifecyclePhase::Entering {
                slot.enter_exit_spring.snap_to(1.0);
                slot.phase = OverlayLifecyclePhase::Active;
            }
            if slot.is_active() {
                slot.y_spring.snap_to(slot.target_rect.y);
            }
        }
        self.emit_geometry_and_visibility();
    }

    /// Records a real GPU-laid-out card height from Rune `El::on_layout`, triggering smooth reflow
    /// for sibling banners below if height changed by `> 0.5 DIP`.
    pub fn update_measured_card_height(
        &mut self,
        instance_id: OverlayInstanceId,
        measured_h: f32,
    ) -> bool {
        if !measured_h.is_finite() || measured_h < 16.0 {
            return false;
        }
        let clamped_h = measured_h.max(TOAST_BANNER_MIN_HEIGHT_DIP);
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.instance_id == instance_id && slot.is_active() {
                let prev = slot.effective_height_dip();
                if (prev - clamped_h).abs() > 0.5 {
                    slot.measured_height_dip = Some(clamped_h);
                    changed = true;
                }
                break;
            }
        }
        if changed {
            let rm = self.effective_reduce_motion();
            self.reflow_active_targets(rm);
            self.emit_geometry_and_visibility();
        }
        changed
    }

    /// Advances all enter/exit springs, vertical reflow springs, and unpaused auto-dismiss
    /// countdowns by `dt` seconds.
    pub fn step(&mut self, dt: f32) -> ToastBannerTickResult {
        if self.slots.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return ToastBannerTickResult::default();
        }

        let profile = self.motion_profile();
        let rm = profile.reduce_motion;
        let rm_fade_spring = reduce_motion_fade_spring(profile);

        self.sync_hover_pause_flags();

        let mut visual_changed = false;
        let mut expired_ids = Vec::new();
        let mut any_newly_dismissing = false;

        for slot in &mut self.slots {
            // 1. Advance vertical reflow spring for active cards (instant snap under Reduce Motion).
            if slot.is_active() && slot.y_spring.step_with_motion(SPRING_TOAST_REFLOW, dt, rm) {
                visual_changed = true;
            }

            // 2. Advance lifecycle phase & enter/exit spring.
            match slot.phase {
                OverlayLifecyclePhase::Entering => {
                    let spring = if rm { rm_fade_spring } else { SPRING_TOAST_ENTER };
                    if spring == Spring::NONE {
                        slot.enter_exit_spring.snap_to(1.0);
                        slot.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    } else {
                        if slot.enter_exit_spring.step(spring, dt) {
                            visual_changed = true;
                        }
                        if slot.enter_exit_spring.settled {
                            slot.phase = OverlayLifecyclePhase::Active;
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if !slot.item.countdown_paused
                        && let Some(rem) = &mut slot.item.remaining_secs
                    {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            let id = slot.item.id;
                            slot.begin_dismiss(rm);
                            expired_ids.push(id);
                            any_newly_dismissing = true;
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    let spring = if rm { rm_fade_spring } else { SPRING_TOAST_EXIT };
                    if spring == Spring::NONE {
                        slot.enter_exit_spring.snap_to(0.0);
                        visual_changed = true;
                    } else if slot.enter_exit_spring.step(spring, dt) {
                        visual_changed = true;
                    }
                }
            }
        }

        if any_newly_dismissing {
            self.sync_hover_pause_flags();
            self.reflow_active_targets(rm);
        }

        let prev_len = self.slots.len();
        self.slots.retain(|slot| {
            !(slot.phase == OverlayLifecyclePhase::Dismissing
                && slot.enter_exit_spring.settled
                && slot.enter_exit_spring.pos <= 0.01)
        });
        if self.slots.len() != prev_len {
            visual_changed = true;
        }

        let became_empty = prev_len > 0 && self.slots.is_empty();
        if became_empty {
            self.stack_hovered = false;
        }

        if visual_changed || became_empty {
            self.emit_geometry_and_visibility();
        }

        if !expired_ids.is_empty()
            && let Some(cb) = &self.callbacks.on_expired
        {
            for &id in &expired_ids {
                cb(id);
            }
        }

        let needs_animation_frame = self.any_spring_animating();
        let next_expiry_secs = self.min_active_unpaused_remaining_secs();

        ToastBannerTickResult {
            visual_changed,
            needs_animation_frame,
            next_expiry_secs,
            expired_ids,
            became_empty,
        }
    }

    #[inline]
    pub fn slots(&self) -> &[ToastBannerSlot] {
        &self.slots
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_active()).count()
    }

    #[inline]
    pub fn dismissing_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_dismissing()).count()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Returns `true` if any enter, exit, or vertical reflow spring is currently moving.
    #[inline]
    pub fn any_spring_animating(&self) -> bool {
        self.slots.iter().any(|slot| {
            slot.phase != OverlayLifecyclePhase::Active
                || !slot.enter_exit_spring.settled
                || (slot.is_active() && !slot.y_spring.settled)
        })
    }

    /// Returns `true` while any animation spring is running OR any unpaused countdown is ticking.
    /// Returns `false` when empty (guaranteeing 0 fps idle wakeups) or while all timers are paused.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        self.any_spring_animating() || self.min_active_unpaused_remaining_secs().is_some()
    }

    /// Minimum remaining auto-dismiss duration (seconds) across active unpaused cards.
    #[inline]
    pub fn min_active_unpaused_remaining_secs(&self) -> Option<f32> {
        self.slots
            .iter()
            .filter(|s| s.phase == OverlayLifecyclePhase::Active && !s.item.countdown_paused)
            .filter_map(|s| s.item.remaining_secs)
            .filter(|&rem| rem.is_finite() && rem > 0.0)
            .reduce(f32::min)
    }

    /// Logical content bounding size `(width_dip, height_dip)` of the card column (excluding the
    /// surrounding `shadow_margin_dip`). Returns `(0.0, 0.0)` when empty.
    pub fn content_size_dip(&self) -> (f32, f32) {
        if self.slots.is_empty() {
            return (0.0, 0.0);
        }
        let max_bottom = self
            .slots
            .iter()
            .map(|s| {
                let y = s.y_spring.pos.max(s.target_rect.y).max(0.0);
                y + s.effective_height_dip()
            })
            .fold(0.0_f32, f32::max);
        (
            TOAST_BANNER_WIDTH_DIP,
            max_bottom.max(TOAST_BANNER_DEFAULT_HEIGHT_DIP).ceil(),
        )
    }

    /// Full expanded transparent overlay window size `(width_dip, height_dip)` including
    /// `shadow_margin_dip` (`POPOVER_SHADOW_MARGIN_DIP = 36.0`) on all four sides.
    /// Returns `(0.0, 0.0)` when empty.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (cw, ch) = self.content_size_dip();
        if cw <= 0.0 || ch <= 0.0 {
            return (0.0, 0.0);
        }
        let margin = self.shadow_margin_dip.max(0.0);
        (cw + margin * 2.0, ch + margin * 2.0)
    }

    /// Returns all currently interactive `HTCLIENT` rectangles (`[x, y, w, h]` in window-local DIPs)
    /// for `shell-compositor`'s `InteractiveHitRegions`. Empty shadow margins and `10 DIP` gaps
    /// between cards stay excluded (`HTTRANSPARENT`).
    pub fn interactive_card_rects_dip(&self) -> Vec<[f32; 4]> {
        let rm = self.effective_reduce_motion();
        let margin = self.shadow_margin_dip.max(0.0);
        let mut rects = Vec::with_capacity(self.slots.len() * 2);
        for slot in &self.slots {
            rects.extend(slot.interactive_hit_rects_in_window(margin, rm));
        }
        rects
    }

    /// Returns exact visual card rectangles (`[x, y, w, h]` in window-local DIPs) for
    /// `shell-compositor`'s multi-region DirectComposition `HostBackdropController`.
    pub fn backdrop_card_rects_dip(&self) -> Vec<[f32; 4]> {
        let rm = self.effective_reduce_motion();
        let margin = self.shadow_margin_dip.max(0.0);
        self.slots
            .iter()
            .filter(|slot| slot.visual_opacity(rm) > 0.02)
            .map(|slot| slot.visual_card_rect_in_window(margin, rm))
            .collect()
    }

    fn next_active_stack_y(&self) -> f32 {
        self.slots
            .iter()
            .filter(|s| s.is_active())
            .map(|s| s.effective_height_dip() + TOAST_BANNER_STACK_GAP_DIP)
            .sum()
    }

    fn sync_hover_pause_flags(&mut self) {
        let any_hovered = self.is_any_hovered();
        for slot in &mut self.slots {
            if slot.is_active() {
                slot.item.countdown_paused = if self.pause_entire_stack_on_hover {
                    any_hovered
                } else {
                    self.stack_hovered || slot.item.hovered
                };
            } else {
                slot.item.countdown_paused = false;
            }
        }
    }

    fn reflow_active_targets(&mut self, reduce_motion: bool) {
        let mut stack_y = 0.0_f32;
        for slot in &mut self.slots {
            if !slot.is_active() {
                continue;
            }
            let h = slot.effective_height_dip();
            slot.target_rect = compute_lane_content_rect(h, stack_y);
            slot.y_spring.set_target_with_motion(stack_y, reduce_motion);
            stack_y += h + TOAST_BANNER_STACK_GAP_DIP;
        }
    }

    fn emit_geometry_and_visibility(&mut self) {
        let visible = !self.slots.is_empty();
        if visible != self.last_emitted_visible {
            self.last_emitted_visible = visible;
            if let Some(cb) = &self.callbacks.on_visibility_changed {
                cb(visible);
            }
        }
        let hit_rects = self.interactive_card_rects_dip();
        let backdrop_rects = self.backdrop_card_rects_dip();
        if hit_rects != self.last_emitted_hit_rects
            || backdrop_rects != self.last_emitted_backdrop_rects
        {
            self.last_emitted_hit_rects = hit_rects.clone();
            self.last_emitted_backdrop_rects = backdrop_rects.clone();
            if let Some(cb) = &self.callbacks.on_rects_changed {
                cb(&hit_rects, &backdrop_rects);
            }
        }
    }

    fn handle_user_activate(&mut self, id: u32) {
        if let Some(cb) = &self.callbacks.on_activate {
            cb(id);
        }
        let _ = self.dismiss_by_id(id);
    }

    fn handle_user_dismiss(&mut self, id: u32) {
        let _ = self.dismiss_by_id(id);
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb(id);
        }
    }
}

/// Computes content-local [`AnchorRect`] via `OverlayAnchorMode::TopRightNotification` so the
/// vertical stack coordinate math stays locked to `macos-kit::overlay_host::NotificationLane`.
#[inline]
fn compute_lane_content_rect(card_h: f32, stack_y: f32) -> AnchorRect {
    let raw = OverlayAnchorMode::TopRightNotification.compute_rect(
        TOAST_BANNER_WIDTH_DIP + TOAST_BANNER_MARGIN_RIGHT_DIP,
        0.0,
        0.0,
        TOAST_BANNER_WIDTH_DIP,
        card_h,
        stack_y,
    );
    AnchorRect::new(
        raw.x,
        (raw.y - TOAST_BANNER_TOP_GAP_DIP).max(0.0),
        raw.w,
        raw.h,
    )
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

// ---------------------------------------------------------------------------
// Rune Frame Poll & Declarative Liquid Glass View
// ---------------------------------------------------------------------------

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
        (now - prev_now).clamp(1.0 / 240.0, 0.25) as f32
    } else {
        // First tick after idle sleep: wake slightly later without skipping countdown.
        1.0 / 120.0
    };

    let tick = s.step(dt);

    if tick.needs_animation_frame {
        tx.wake_at(now + 1.0 / 120.0);
    } else if let Some(rem_secs) = tick.next_expiry_secs {
        // Sleep at 0 fps until the exact moment the next unpaused banner expires.
        tx.wake_at(now + f64::from(rem_secs).max(1.0 / 60.0));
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
                srgb_rgba(0, 0, 0, 0.12)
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
    locale: UiLocale,
    now_unix_secs: i64,
    shadow_margin_dip: f32,
}

fn render_toast_card(slot: &ToastBannerSlot, rctx: &ToastCardRenderCtx) -> El {
    let dark = rctx.dark;
    let scale = rctx.scale;
    let reduce_motion = rctx.reduce_motion;
    let reduce_transparency = rctx.reduce_transparency;
    let locale = rctx.locale;
    let now_unix_secs = rctx.now_unix_secs;
    let shadow_margin_dip = rctx.shadow_margin_dip;
    let strings = locale.strings();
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

    let rel_time = if slot.item.arrival_time > 0 && now_unix_secs > 0 {
        let formatted = locale.format_relative_notification_time(slot.item.arrival_time, now_unix_secs);
        if formatted.is_empty() {
            strings.nc_just_now.to_string()
        } else {
            formatted
        }
    } else {
        strings.nc_just_now.to_string()
    };

    let headline = slot.item.display_headline().to_string();
    let body_clamped = clamp_toast_body_text(&slot.item.body);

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
            text(headline.clone())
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
                text(headline.clone())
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
            text(body_clamped.clone())
                .key(format!("{key_prefix}-body"))
                .font(body_style)
                .color(secondary)
                .wrap()
                .w_full()
                .motion(Spring::NONE),
        );
    }

    let icon_el = render_toast_icon(slot, dark);

    // Inner clipped content surface (keeps `.clip_rounded` strictly inside outer card shadow).
    let content_row = row()
        .key(format!("{key_prefix}-content"))
        .role("button")
        .label(headline.clone())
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
    let card_shell = apply_glass_surface(
        el().key(format!("{key_prefix}-shell"))
            .w(TOAST_BANNER_WIDTH_DIP)
            .min_h(TOAST_BANNER_MIN_HEIGHT_DIP)
            .radius(TOAST_BANNER_CORNER_RADIUS_DIP)
            .continuous_corners(),
        GlassMaterialVariant::NotificationBanner,
        dark,
        reduce_transparency,
    );
    let card_shell = apply_floating_elevation_shadow(card_shell, FloatingElevation::Panel, dark);
    let card_shell = apply_popover_dual_hairline_bezel_with_accessibility(
        card_shell,
        scale,
        dark,
        reduce_transparency,
    )
    .on_layout(move |state: &mut ToastBannerState, rect: [f32; 4]| {
        state.update_measured_card_height(instance_id, rect[3]);
    })
    .motion(Spring::NONE)
    .child(content_row);

    // Top-left hover close pill (`×` SVG `MacIcon::XMARK`), overlapping corner by `-4 DIP`.
    let close_visible = slot.item.hovered || slot.item.force_close_visible;
    let one_px_dip = (1.0 / scale.max(0.5)).clamp(0.25, 1.0);
    let close_pill = row()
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
        .fill(toast_banner_close_pill_fill(dark, reduce_transparency))
        .hover(toast_banner_close_pill_hover_fill(dark, reduce_transparency))
        .border(
            one_px_dip,
            toast_banner_close_pill_border(dark, reduce_transparency),
        )
        .box_shadow(Shadow::core_animation(
            0.0,
            2.0,
            4.0,
            Color::BLACK.alpha(if dark { 0.28 } else { 0.18 }),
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
        );

    let margin = shadow_margin_dip.max(0.0);
    let slide_x = slot.visual_slide_offset_x(reduce_motion);
    let opacity = slot.visual_opacity(reduce_motion);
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
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn presentation_policy_gates_dnd_user_disabled_and_quns_3_4() {
        // Normal desktop (QUNS = 5 QUNS_ACCEPTS_NOTIFICATIONS) -> show banner.
        let normal = ToastPresentationPolicy::from_quns(false, false, 5);
        assert!(should_show_banner(normal));
        assert_eq!(normal.evaluate(), ToastPresentationDecision::ShowBannerAndStore);
        assert_eq!(normal.evaluate().suppression_reason(), None);

        // QUNS 1, 2, 6, 7 are NOT 3 or 4.
        for quns in [1, 2, 5, 6, 7] {
            assert!(!is_quns_fullscreen_or_presentation(quns));
            assert!(should_show_banner(ToastPresentationPolicy::from_quns(
                false, false, quns
            )));
        }

        // QUNS = 3 (D3D exclusive fullscreen) & QUNS = 4 (Presentation Mode) -> NC only.
        for quns in [3, 4] {
            assert!(is_quns_fullscreen_or_presentation(quns));
            let p = ToastPresentationPolicy::from_quns(false, false, quns);
            assert!(!should_show_banner(p));
            assert_eq!(
                p.evaluate(),
                ToastPresentationDecision::NotificationCenterOnly(
                    ToastSuppressionReason::FullscreenOrPresentation
                )
            );
        }

        // Shell Do Not Disturb -> NC only.
        let dnd = ToastPresentationPolicy::from_quns(true, false, 5);
        assert!(!should_show_banner(dnd));
        assert_eq!(
            dnd.evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        );

        // User originally disabled native toasts (NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0) -> NC only.
        let disabled = ToastPresentationPolicy::from_quns(false, true, 5);
        assert!(!should_show_banner(disabled));
        assert_eq!(
            disabled.evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled
            )
        );
    }

    #[test]
    fn same_aumid_and_nonempty_tag_refreshes_in_place_and_resets_countdown() {
        let mut state = ToastBannerState::default();
        let first = state.push_or_update(
            ToastBannerInput::new(101, "com.example.mail", "Mail", "Inbox", "1 unread message")
                .with_tag("sync-progress"),
        );
        let first_inst = match first {
            ToastPushOutcome::Inserted { instance_id, id } => {
                assert_eq!(id, 101);
                instance_id
            }
            other => panic!("expected Inserted, got {other:?}"),
        };
        state.snap_all_active();

        // Advance 3.5s of the 5.0s countdown.
        let _ = state.step(3.5);
        let rem_before = state.slots()[0].item.remaining_secs.expect("remaining");
        assert!((rem_before - 1.5).abs() < 0.05);

        // Push another toast with same (aumid, tag) -> must update in-place, NOT insert a 2nd card.
        let second = state.push_or_update(
            ToastBannerInput::new(
                102,
                "com.example.mail",
                "Mail",
                "Inbox",
                "3 unread messages from Design Team",
            )
            .with_tag("sync-progress"),
        );
        assert_eq!(
            second,
            ToastPushOutcome::UpdatedInPlace {
                instance_id: first_inst,
                id: 102
            }
        );
        assert_eq!(state.active_count(), 1);
        assert_eq!(state.slots().len(), 1);
        assert_eq!(state.slots()[0].item.id, 102);
        assert_eq!(state.slots()[0].item.body, "3 unread messages from Design Team");
        let rem_after = state.slots()[0].item.remaining_secs.expect("reset remaining");
        assert!((rem_after - TOAST_BANNER_DEFAULT_LIFETIME_SECS).abs() < 1e-4);

        // Empty tag with same aumid but different id MUST stack as a 2nd card.
        let third = state.push_or_update(ToastBannerInput::new(
            103,
            "com.example.mail",
            "Mail",
            "Calendar",
            "Design sync in 10 minutes",
        ));
        assert!(matches!(third, ToastPushOutcome::Inserted { id: 103, .. }));
        assert_eq!(state.active_count(), 2);
    }

    #[test]
    fn empty_body_and_explicit_dismiss_by_id_or_tag_dismiss_cleanly() {
        let mut state = ToastBannerState::default();
        state.push_or_update(
            ToastBannerInput::new(1, "tray:clash.exe", "Proxy", "Connected", "Rule mode active")
                .with_tag("status"),
        );
        state.push_or_update(ToastBannerInput::new(
            2,
            "tray:sync.exe",
            "Cloud Drive",
            "Uploading",
            "Uploading 3 files…",
        ));
        state.snap_all_active();
        assert_eq!(state.active_count(), 2);

        // Empty body with same (aumid, tag) retracts matching card.
        let retract_tag = state.push_or_update(
            ToastBannerInput::new(1, "tray:clash.exe", "Proxy", "", "").with_tag("status"),
        );
        assert_eq!(
            retract_tag,
            ToastPushOutcome::DismissedEmptyBody { dismissed_count: 1 }
        );
        assert_eq!(state.active_count(), 1);

        // Empty body without tag retracts matching aumid tray balloon.
        let retract_aumid =
            state.push_or_update(ToastBannerInput::new(0, "tray:sync.exe", "Cloud Drive", "", ""));
        assert_eq!(
            retract_aumid,
            ToastPushOutcome::DismissedEmptyBody { dismissed_count: 1 }
        );
        assert_eq!(state.active_count(), 0);

        // Explicit dismiss_by_id and dismiss_by_tag.
        state.push_or_update(
            ToastBannerInput::new(10, "app.a", "App A", "Title A", "Body A").with_tag("t1"),
        );
        state.push_or_update(
            ToastBannerInput::new(11, "app.b", "App B", "Title B", "Body B").with_tag("t2"),
        );
        state.snap_all_active();
        assert!(state.dismiss_by_id(10));
        assert!(!state.dismiss_by_id(10));
        assert!(state.dismiss_by_tag("app.b", "t2"));
        assert!(!state.dismiss_by_tag("app.b", ""));
        assert_eq!(state.active_count(), 0);
    }

    #[test]
    fn hover_pauses_countdown_and_unhover_resumes_cleanly() {
        let expired = Arc::new(Mutex::new(Vec::<u32>::new()));
        let expired_clone = Arc::clone(&expired);
        let mut state = ToastBannerState::new(ToastBannerCallbacks {
            on_expired: Some(Arc::new(move |id| {
                expired_clone.lock().unwrap().push(id);
            })),
            ..Default::default()
        });
        state.push_or_update(
            ToastBannerInput::new(20, "app.chat", "Messages", "Alex", "Are you free for lunch?")
                .with_lifetime_secs(2.0),
        );
        state.snap_all_active();

        // Advance 1.0s unhovered -> ~1.0s remaining.
        let _ = state.step(1.0);
        assert!((state.slots()[0].item.remaining_secs.unwrap() - 1.0).abs() < 0.05);

        // Hover card -> countdown freezes even across 5.0 seconds!
        assert!(state.set_card_hovered(20, true));
        assert!(state.slots()[0].item.countdown_paused);
        assert_eq!(state.min_active_unpaused_remaining_secs(), None);
        for _ in 0..50 {
            let tick = state.step(0.1);
            assert!(tick.expired_ids.is_empty());
        }
        assert_eq!(state.active_count(), 1);
        assert!((state.slots()[0].item.remaining_secs.unwrap() - 1.0).abs() < 0.05);

        // Unhover -> resumes and expires after ~1.0s.
        assert!(state.set_card_hovered(20, false));
        assert!(!state.slots()[0].item.countdown_paused);
        let tick = state.step(1.05);
        assert_eq!(tick.expired_ids, vec![20]);
        assert_eq!(*expired.lock().unwrap(), vec![20]);
        assert_eq!(state.active_count(), 0);
        assert_eq!(state.dismissing_count(), 1);

        // Step exit spring until completely gone and 0-fps idle.
        for _ in 0..120 {
            let _ = state.step(1.0 / 120.0);
            if state.is_empty() {
                break;
            }
        }
        assert!(state.is_empty());
        assert!(!state.needs_poll());
    }

    #[test]
    fn dismissing_top_card_reflows_siblings_smoothly_with_10dip_stack_gap() {
        let mut state = ToastBannerState::default();
        state.push_or_update(ToastBannerInput::new(
            1,
            "app.1",
            "Calendar",
            "Standup",
            "Starts in 5 minutes",
        ));
        state.push_or_update(ToastBannerInput::new(
            2,
            "app.2",
            "Mail",
            "Release Notes",
            "Version 2.4 is ready for review",
        ));
        state.push_or_update(ToastBannerInput::new(
            3,
            "app.3",
            "Finder",
            "Transfer Complete",
            "Backup finished cleanly",
        ));
        state.snap_all_active();

        let h0 = state.slots()[0].effective_height_dip();
        let y1_before = state.slots()[1].y_spring.pos;
        assert!(
            (y1_before - (h0 + TOAST_BANNER_STACK_GAP_DIP)).abs() < 0.01,
            "second card must sit exactly h0 + 10 DIP below first card"
        );

        // Dismiss top card (id=1). Card 2 must target y=0.0 and smoothly spring upward (not jump!).
        assert!(state.dismiss_by_id(1));
        assert_eq!(state.slots()[1].target_rect.y, 0.0);
        assert!(!state.slots()[1].y_spring.settled);
        let mid_tick = state.step(0.05);
        assert!(mid_tick.visual_changed);
        let y1_mid = state
            .slots()
            .iter()
            .find(|s| s.item.id == 2)
            .unwrap()
            .y_spring
            .pos;
        assert!(
            y1_mid > 0.5 && y1_mid < y1_before - 0.5,
            "card 2 must smoothly glide upward during reflow, got y1_mid={y1_mid} (from {y1_before})"
        );

        // Settle reflow completely.
        for _ in 0..240 {
            let _ = state.step(1.0 / 120.0);
            if !state.any_spring_animating() {
                break;
            }
        }
        assert_eq!(state.slots().len(), 2);
        let s2 = &state.slots()[0];
        let s3 = &state.slots()[1];
        assert_eq!(s2.item.id, 2);
        assert_eq!(s3.item.id, 3);
        assert!((s2.y_spring.pos - 0.0).abs() < 0.05);
        assert!(
            (s3.y_spring.pos - (s2.effective_height_dip() + TOAST_BANNER_STACK_GAP_DIP)).abs()
                < 0.1
        );
    }

    #[test]
    fn reduce_motion_disables_spatial_slide_and_completes_fade_within_80ms() {
        let mut state = ToastBannerState::default();
        state.set_reduce_motion(true);

        state.push_or_update(ToastBannerInput::new(
            7,
            "app.notes",
            "Notes",
            "Saved",
            "Meeting notes synced to iCloud",
        ));

        // Frame 0 under Reduce Motion: strictly zero X slide, opacity starts near 0 and fades in.
        assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
        assert!(state.slots()[0].visual_opacity(true) < 0.05);

        // Advance <= 80ms -> must settle to Active (opacity == 1.0) with zero X displacement.
        let mut elapsed_ms = 0.0_f32;
        while elapsed_ms < 250.0 && state.slots()[0].phase != OverlayLifecyclePhase::Active {
            let _ = state.step(0.005);
            elapsed_ms += 5.0;
            assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
        }
        assert_eq!(state.slots()[0].phase, OverlayLifecyclePhase::Active);
        assert!((state.slots()[0].visual_opacity(true) - 1.0).abs() < 1e-4);

        // Verify fade spring duration is capped <= 80ms.
        let rm_spring = reduce_motion_fade_spring(state.motion_profile());
        assert!(rm_spring.duration <= 0.080 + 1e-6);

        // Dismiss under Reduce Motion: zero X slide, pure opacity fade-out, settles cleanly.
        assert!(state.dismiss_by_id(7));
        for _ in 0..60 {
            if let Some(slot) = state.slots().first() {
                assert_eq!(slot.visual_slide_offset_x(true), 0.0);
            }
            let _ = state.step(0.005);
            if state.is_empty() {
                break;
            }
        }
        assert!(state.is_empty());
    }

    #[test]
    fn interactive_rects_include_overhanging_close_pill_only_when_hovered_or_forced() {
        let mut state = ToastBannerState::default();
        state.push_or_update(ToastBannerInput::new(
            42,
            "app.calendar",
            "Calendar",
            "Design Review",
            "Starts at 3:00 PM in Room 302",
        ));
        state.snap_all_active();

        // Resting card -> 1 interactive rect (exact card body at shadow_margin offset).
        let rest_rects = state.interactive_card_rects_dip();
        assert_eq!(rest_rects.len(), 1);
        assert_eq!(rest_rects[0][0], POPOVER_SHADOW_MARGIN_DIP);
        assert_eq!(rest_rects[0][1], POPOVER_SHADOW_MARGIN_DIP);
        assert_eq!(rest_rects[0][2], TOAST_BANNER_WIDTH_DIP);

        // Hovered card -> 2 interactive rects (card body + top-left close pill).
        state.set_card_hovered(42, true);
        let hover_rects = state.interactive_card_rects_dip();
        assert_eq!(hover_rects.len(), 2);
        assert_eq!(
            hover_rects[1],
            [
                POPOVER_SHADOW_MARGIN_DIP + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
                POPOVER_SHADOW_MARGIN_DIP + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
                TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
            ]
        );
    }
}
