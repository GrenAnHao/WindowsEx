use std::collections::HashMap;
use std::sync::Arc;

use rune::{Align, Anim, Color, El, Pixels, SurfaceFit, TextStyle, col, el, row, text};

use crate::colors::{
    accent_blue, fallback_monogram, fallback_tile_gradient, fg_muted, fg_primary,
    popover_card_active_fill, popover_card_border, popover_card_fill, popover_hover_fill,
    srgb_rgba,
};
use crate::i18n::{I18nStrings, UiLocale};
use crate::tokens::{
    WINDOW_FAN_CARD_GAP_DIP, WINDOW_FAN_CARD_HEIGHT_DIP, WINDOW_FAN_CARD_MIN_WIDTH_DIP,
    WINDOW_FAN_CARD_PAD_DIP, WINDOW_FAN_CARD_RADIUS_DIP, WINDOW_FAN_CARD_WIDTH_DIP,
    WINDOW_FAN_HEADER_GAP_DIP, WINDOW_FAN_HEADER_HEIGHT_DIP, WINDOW_FAN_MAX_CARDS,
    WINDOW_FAN_MAX_WIDTH_DIP, WINDOW_FAN_PADDING_DIP, WINDOW_FAN_THUMB_HEIGHT_DIP,
    WINDOW_FAN_THUMB_RADIUS_DIP, WINDOW_FAN_TITLE_HEIGHT_DIP,
};

use super::model::{PopoverState, RgbaImage};

/// Canonical action ID prefix emitted when a card inside [`PopoverContent::WindowFan`] is clicked
/// and no dedicated `on_window_fan_select` callback is installed (`"window_fan:select:<hwnd>:<0|1>"`).
pub const WINDOW_FAN_SELECT_PREFIX: &str = "window_fan:select:";

/// Parsed window selection payload emitted by clicking a [`PopoverContent::WindowFan`] card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFanSelectAction {
    pub hwnd: isize,
    pub is_minimized: bool,
}

/// Parses a canonical Window Fan action ID (`"window_fan:select:<hwnd>:<0|1>"` or
/// `"window_fan:select:<hwnd>"`) into a typed [`WindowFanSelectAction`].
pub fn parse_window_fan_action(action_id: &str) -> Option<WindowFanSelectAction> {
    let rest = action_id.strip_prefix(WINDOW_FAN_SELECT_PREFIX)?;
    if let Some((hwnd_str, min_str)) = rest.split_once(':') {
        let hwnd = hwnd_str.parse::<isize>().ok()?;
        let is_minimized = matches!(min_str, "1" | "true");
        Some(WindowFanSelectAction { hwnd, is_minimized })
    } else {
        let hwnd = rest.parse::<isize>().ok()?;
        Some(WindowFanSelectAction {
            hwnd,
            is_minimized: false,
        })
    }
}

/// Callback invoked with `(hwnd, is_minimized)` when a card inside [`PopoverContent::WindowFan`]
/// is clicked so `shell-app` activates visible windows or Genie-restores minimized windows.
pub type WindowFanSelectCallback = Arc<dyn Fn(isize, bool) + Send + Sync>;

/// One preview card rendered inside a [`PopoverContent::WindowFan`] flyout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowFanCard {
    pub hwnd: isize,
    pub title: String,
    pub is_active: bool,
    pub is_minimized: bool,
    /// Optional downscaled window preview thumbnail (`<= 220x140 px`, straight-alpha RGBA8).
    pub thumbnail: Option<RgbaImage>,
    /// Optional application icon bitmap shown as a clean centered fallback when `thumbnail` is `None`.
    pub app_icon: Option<RgbaImage>,
}

impl WindowFanCard {
    /// Creates a new [`WindowFanCard`] without thumbnail/icon textures attached yet.
    pub fn new(hwnd: isize, title: impl Into<String>, is_active: bool, is_minimized: bool) -> Self {
        Self {
            hwnd,
            title: title.into(),
            is_active,
            is_minimized,
            thumbnail: None,
            app_icon: None,
        }
    }

    /// Attaches a downscaled straight-alpha RGBA8 window preview thumbnail.
    pub fn with_thumbnail(mut self, thumbnail: Option<RgbaImage>) -> Self {
        self.thumbnail = thumbnail;
        self
    }

    /// Attaches a straight-alpha RGBA8 application icon fallback used when window capture is unavailable.
    pub fn with_app_icon(mut self, app_icon: Option<RgbaImage>) -> Self {
        self.app_icon = app_icon;
        self
    }
}

/// Hit-test result for a card inside [`PopoverContent::WindowFan`] in DIPs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowFanCardHit {
    pub index: usize,
    pub hwnd: isize,
    pub is_active: bool,
    pub is_minimized: bool,
    pub rect_dip: [f32; 4],
}

/// Computes the horizontal width (DIPs) of each card in a Window Fan flyout hosting `card_count`
/// visible cards (`1..=WINDOW_FAN_MAX_CARDS`), compressing gracefully above 5 cards so 8 cards fit
/// cleanly within `WINDOW_FAN_MAX_WIDTH_DIP`.
#[inline]
pub fn compute_window_fan_card_width_dip(card_count: usize) -> f32 {
    let n = card_count.clamp(1, WINDOW_FAN_MAX_CARDS);
    let max_inner_w =
        WINDOW_FAN_MAX_WIDTH_DIP - WINDOW_FAN_PADDING_DIP * 2.0 - (n.saturating_sub(1) as f32) * WINDOW_FAN_CARD_GAP_DIP;
    let fitted = (max_inner_w / n as f32).floor();
    fitted.clamp(WINDOW_FAN_CARD_MIN_WIDTH_DIP, WINDOW_FAN_CARD_WIDTH_DIP)
}

struct WindowFanPalette {
    primary: Color,
    muted: Color,
    hover_bg: Color,
    card_bg: Color,
    card_border: Color,
}

struct WindowFanCardInputs<'a> {
    app_id: &'a str,
    app_name: &'a str,
    card_w: f32,
    thumb_w: f32,
    thumbs: &'a HashMap<isize, Pixels>,
    icons: &'a HashMap<isize, Pixels>,
    is_zh: bool,
    dark: bool,
}

fn render_window_fan_header(
    app_name: &str,
    total_windows: usize,
    locale: UiLocale,
    primary: Color,
    muted: Color,
) -> El {
    row()
        .key("window-fan-header")
        .w_full()
        .h(WINDOW_FAN_HEADER_HEIGHT_DIP)
        .px(4.0)
        .center_y()
        .child(
            text(app_name)
                .key("window-fan-app-name")
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(12.5, 650.0))
                .color(primary),
        )
        .child(
            text(locale.format_window_count(total_windows))
                .key("window-fan-count")
                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                .color(muted),
        )
}

fn render_window_fan_preview_well(
    idx: usize,
    card: &WindowFanCard,
    inputs: &WindowFanCardInputs<'_>,
    strings: &I18nStrings,
) -> El {
    let hwnd = card.hwnd;
    let is_minimized = card.is_minimized;
    let is_active = card.is_active;
    let dark = inputs.dark;

    // Preview surface: downscaled thumbnail if available, else clean macOS window chrome + app icon fallback.
    let mut preview_well = el()
        .key(format!("window-fan-thumb-{idx}"))
        .size(inputs.thumb_w, WINDOW_FAN_THUMB_HEIGHT_DIP)
        .radius(WINDOW_FAN_THUMB_RADIUS_DIP)
        .clip_rounded(WINDOW_FAN_THUMB_RADIUS_DIP)
        .fill(if dark {
            srgb_rgba(14, 16, 22, 0.72)
        } else {
            srgb_rgba(235, 238, 244, 0.85)
        })
        .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.35 }));

    if let Some(thumb_px) = inputs.thumbs.get(&hwnd) {
        let img = el()
            .key(format!("window-fan-thumb-img-{idx}"))
            .w_full()
            .h_full()
            .pixels_fit(thumb_px, SurfaceFit::Fit)
            .surface_anchor(Align::Center, Align::Center)
            .opacity(if is_minimized { 0.72 } else { 1.0 });
        preview_well = preview_well.child(img);
    } else {
        let fallback_icon = if let Some(icon_px) = inputs.icons.get(&hwnd) {
            el().key(format!("window-fan-fallback-icon-{idx}"))
                .size(40.0, 40.0)
                .pixels_fit(icon_px, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
        } else {
            let (top, bottom) = fallback_tile_gradient(inputs.app_id);
            let letter = fallback_monogram(inputs.app_name, inputs.app_id);
            el().key(format!("window-fan-fallback-monogram-{idx}"))
                .size(40.0, 40.0)
                .center()
                .radius(9.0)
                .continuous_corners()
                .gradient(top, bottom)
                .border_gradient(1.0, Color::WHITE.alpha(0.24), Color::WHITE.alpha(0.06))
                .child(
                    text(letter)
                        .font(TextStyle::new(18.0, 680.0))
                        .color(Color::WHITE.alpha(0.95)),
                )
        };
        let traffic_dots = row()
            .absolute(6.0, 6.0)
            .gap(4.0)
            .child(el().size(4.5, 4.5).radius(2.25).fill(srgb_rgba(255, 95, 86, 0.78)))
            .child(el().size(4.5, 4.5).radius(2.25).fill(srgb_rgba(255, 189, 46, 0.78)))
            .child(el().size(4.5, 4.5).radius(2.25).fill(srgb_rgba(40, 205, 65, 0.78)));
        preview_well = preview_well
            .child(traffic_dots)
            .child(
                el().w_full()
                    .h_full()
                    .center()
                    .opacity(if is_minimized { 0.74 } else { 0.96 })
                    .child(fallback_icon),
            );
    }

    // Active / Minimized visual distinction pill anchored in top-right of preview well.
    if is_active {
        preview_well = preview_well.child(
            row()
                .key(format!("window-fan-badge-active-{idx}"))
                .absolute(inputs.thumb_w - 42.0, 5.0)
                .w(37.0)
                .h(16.0)
                .center()
                .radius(8.0)
                .fill(accent_blue().alpha(0.92))
                .child(
                    text(strings.window_fan_active)
                        .font(TextStyle::new(9.5, 660.0))
                        .color(Color::WHITE),
                ),
        );
    } else if is_minimized {
        let badge_w = if inputs.is_zh { 48.0 } else { 56.0 };
        preview_well = preview_well.child(
            row()
                .key(format!("window-fan-badge-min-{idx}"))
                .absolute((inputs.thumb_w - badge_w - 5.0).max(4.0), 5.0)
                .w(badge_w)
                .h(16.0)
                .center()
                .radius(8.0)
                .fill(srgb_rgba(32, 34, 42, 0.86))
                .border(1.0, Color::WHITE.alpha(0.18))
                .child(
                    text(strings.window_fan_minimized)
                        .font(TextStyle::new(9.5, 600.0))
                        .color(srgb_rgba(255, 204, 88, 0.96)),
                ),
        );
    }

    preview_well
}

fn render_window_fan_card(
    idx: usize,
    card: &WindowFanCard,
    inputs: &WindowFanCardInputs<'_>,
    palette: &WindowFanPalette,
    strings: &I18nStrings,
) -> El {
    let hwnd = card.hwnd;
    let is_minimized = card.is_minimized;
    let is_active = card.is_active;
    let title_label = if card.title.trim().is_empty() {
        strings.window_fan_untitled
    } else {
        card.title.as_str()
    };

    let preview_well = render_window_fan_preview_well(idx, card, inputs, strings);

    let title_row = row()
        .w_full()
        .h(WINDOW_FAN_TITLE_HEIGHT_DIP)
        .px(2.0)
        .gap(5.0)
        .center_y()
        .children(is_active.then(|| {
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(accent_blue())
        }))
        .child(
            text(title_label)
                .key(format!("window-fan-title-{idx}"))
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(11.5, if is_active { 620.0 } else { 520.0 }))
                .color(if is_minimized { palette.muted } else { palette.primary }),
        );

    let border_color = if is_active {
        accent_blue().alpha(0.88)
    } else {
        palette.card_border
    };
    let border_w = if is_active { 1.5 } else { 1.0 };

    col()
        .key(format!("window-fan-card-{idx}"))
        .role("button")
        .label(title_label.to_string())
        .size(inputs.card_w, WINDOW_FAN_CARD_HEIGHT_DIP)
        .padding(WINDOW_FAN_CARD_PAD_DIP)
        .gap(6.0)
        .radius(WINDOW_FAN_CARD_RADIUS_DIP)
        .continuous_corners()
        .fill(if is_active {
            popover_card_active_fill(inputs.dark)
        } else {
            palette.card_bg
        })
        .border(border_w, border_color)
        .hover(palette.hover_bg)
        .hit()
        .on_press(move |state: &mut PopoverState| {
            state.emit_window_fan_select(hwnd, is_minimized);
        })
        .child(preview_well)
        .child(title_row)
}

pub(super) fn window_fan_body(
    app_id: &str,
    app_name: &str,
    windows: &[WindowFanCard],
    thumbs: &HashMap<isize, Pixels>,
    icons: &HashMap<isize, Pixels>,
    is_zh: bool,
    dark: bool,
) -> El {
    let locale = if is_zh { UiLocale::ZhCn } else { UiLocale::EnUs };
    let strings = locale.strings();
    let palette = WindowFanPalette {
        primary: fg_primary(dark),
        muted: fg_muted(dark),
        hover_bg: popover_hover_fill(dark),
        card_bg: popover_card_fill(dark),
        card_border: popover_card_border(dark),
    };
    let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
    let card_w = compute_window_fan_card_width_dip(visible.len());
    let thumb_w = (card_w - WINDOW_FAN_CARD_PAD_DIP * 2.0).max(40.0);
    let inputs = WindowFanCardInputs {
        app_id,
        app_name,
        card_w,
        thumb_w,
        thumbs,
        icons,
        is_zh,
        dark,
    };

    let header = render_window_fan_header(
        app_name,
        windows.len(),
        locale,
        palette.primary,
        palette.muted,
    );

    let mut cards_row = row()
        .key("window-fan-cards")
        .w_full()
        .h(WINDOW_FAN_CARD_HEIGHT_DIP)
        .gap(WINDOW_FAN_CARD_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    for (idx, card) in visible.iter().enumerate() {
        cards_row = cards_row.child(render_window_fan_card(
            idx,
            card,
            &inputs,
            &palette,
            strings,
        ));
    }

    col()
        .key("popover-window-fan")
        .w_full()
        .h_full()
        .padding(WINDOW_FAN_PADDING_DIP)
        .gap(WINDOW_FAN_HEADER_GAP_DIP)
        .child(header)
        .child(cards_row)
}
