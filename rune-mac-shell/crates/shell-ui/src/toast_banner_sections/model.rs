use std::fmt;
use std::sync::Arc;

use macos_kit::overlay_host::OverlayInstanceId;

use crate::popover::RgbaImage;
use crate::tokens::{
    TOAST_BANNER_CONTENT_GAP_DIP, TOAST_BANNER_DEFAULT_LIFETIME_SECS, TOAST_BANNER_ICON_SIZE_DIP,
    TOAST_BANNER_MIN_HEIGHT_DIP, TOAST_BANNER_PAD_BOTTOM_DIP, TOAST_BANNER_PAD_LEFT_DIP,
    TOAST_BANNER_PAD_RIGHT_DIP, TOAST_BANNER_PAD_TOP_DIP, TOAST_BANNER_WIDTH_DIP,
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
pub(super) const TOAST_EYEBROW_LINE_HEIGHT_DIP: f32 = 15.0;
/// Primary title line height in DIPs (generous headroom for CJK + Latin descenders).
pub(super) const TOAST_TITLE_LINE_HEIGHT_DIP: f32 = 18.0;
/// Body line height in DIPs (generous headroom for descenders `g, j, p, q, y`).
pub(super) const TOAST_BODY_LINE_HEIGHT_DIP: f32 = 17.5;
/// Vertical gap between lines inside the toast banner text stack.
pub(super) const TOAST_TEXT_GAP_DIP: f32 = 2.0;

/// Incoming notification payload submitted by `shell-app` (from WPN `WpnEvent` or Shell-mode
/// `NIF_INFO` tray balloon) into [`super::ToastBannerState::push_or_update`].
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
    pub(super) fn from_input(input: ToastBannerInput, default_lifetime_secs: f32) -> Self {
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

/// Outcome returned by [`super::ToastBannerState::push_or_update`].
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

/// Per-frame step summary returned by [`super::ToastBannerState::step`].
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

#[inline]
pub(super) fn sanitize_lifetime(custom: Option<f32>, default_secs: f32) -> f32 {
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
