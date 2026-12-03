//! Shared frosted-glass `PopoverView` for macOS Sequoia Bento Control Center, Dropdown Menus,
//! and About This PC summary cards — with zero outer HWND shadow clipping and full `zh-CN` /
//! `en-US` localization.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use macos_kit::icons::MacIcon;
use macos_kit::materials::apply_magnify_lens;
use macos_kit::overlays::menu::MENU_HOVER_KEY_BLUE_HEX;
use macos_kit::theme::{GlassBackdropMode, MacTheme};
use macos_kit::tokens::sizes::CAPSULE_RADIUS_DIP;
use macos_kit::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};
use rune::{
    Align, Anim, Color, Cx, Drag, El, Icon, Key, KeyEvent, Live, Phase, Pixels, ScrollFade,
    ScrollSpec, Shadow, Spring, SurfaceFit, TextEdit, TextStyle, Tx, WheelEvent, col, el, icon,
    row, spacer, text, text_input,
};

use crate::colors::{
    FloatingElevation, GlassMaterialVariant, accent_blue, accent_blue_for, apply_bento_card_border,
    apply_floating_elevation_shadow, apply_glass_surface,
    apply_popover_dual_hairline_bezel_with_accessibility, cc_medallion_blue, cc_medallion_inactive,
    cc_music_gradient, cc_pill_press_energize_fill, cc_slider_trough, cc_telemetry_green,
    destructive_red, destructive_red_for, fallback_monogram, fallback_tile_gradient, fg_disabled,
    fg_muted, fg_primary, fg_secondary, popover_card_active_fill,
    popover_card_active_fill_accessible, popover_card_border, popover_card_fill,
    popover_card_fill_accessible, popover_card_press_energize_border,
    popover_card_press_energize_fill, popover_hover_fill, popover_separator, popover_shortcut_fg,
    srgb_rgba,
};
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, CC_CIRCLE_PRESS_SCALE, GLASS_PRESS_CARD_SCALE, GLASS_PRESS_PILL_SCALE,
    GLASS_PRESS_ROW_SCALE, PANEL_POP_INITIAL_SCALE, POPOVER_DISMISS_CONTENT_LEAD_RATIO,
    SPRING_CC_CIRCLE_PRESS, SPRING_CC_FLOATING_SHEET, SPRING_PANEL_POP, ShellMotionProfile,
    TRANSITION_MENU_HOVER_SWITCH, TRANSITION_MENU_OPEN, glass_press_motion_pair,
    popover_content_open_anim, set_live_with_motion,
};
use crate::motion_config::MotionConfig;
use crate::state::load_straight_rgba;
pub use crate::tokens::{
    ABOUT_PC_HEIGHT_DIP, ABOUT_PC_WIDTH_DIP, CC_BENTO_COL_W_DIP, CC_BENTO_ROW1_HEIGHT_DIP,
    CC_BENTO_ROW2_HEIGHT_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_PAD_DIP,
    CC_CONNECTIVITY_ROW_GAP_DIP, CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_CONNECTIVITY_ROW_RADIUS_DIP,
    CC_FLOATING_SHEET_BACKDROP_SCALE, CC_FLOATING_SHEET_GRABBER_H_DIP,
    CC_FLOATING_SHEET_GRABBER_W_DIP, CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
    CC_FLOATING_SHEET_RADIUS_DIP, CC_FLOATING_SHEET_SCRIM_ALPHA, CC_FLOATING_SHEET_WIDTH_DIP,
    CC_FOOTER_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP, CC_GESTURE_CLICK_SLOP_DIP,
    CC_LANG_PAD_DIP, CC_LANG_SEGMENT_RADIUS_DIP, CC_LOCALE_PILL_W_DIP, CC_MEDALLION_SIZE_DIP,
    CC_MODULE_RADIUS_DIP, CC_PAD_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP,
    CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP, CC_TELEMETRY_PILL_W_DIP, CC_TOGGLE_CARD_HEIGHT_DIP,
    CC_TOGGLE_GAP_DIP, CC_TOGGLE_PAD_X_DIP, CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP,
    CC_TOGGLE_TITLE_FONT_SIZE_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOWNLOADS_STACK_FOOTER_HEIGHT_DIP,
    DOWNLOADS_STACK_HEADER_HEIGHT_DIP, DOWNLOADS_STACK_MAX_ITEMS,
    DOWNLOADS_STACK_POPOVER_WIDTH_DIP, DOWNLOADS_STACK_ROW_HEIGHT_DIP,
    NETWORK_POPOVER_HEIGHT_DIP, NETWORK_POPOVER_WIDTH_DIP, POPOVER_CORNER_RADIUS_DIP,
    POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_MENU_FONT_SIZE_DIP,
    POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ICON_SLOT_WIDTH_DIP, POPOVER_MENU_ITEM_GAP_DIP,
    POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_HEIGHT_DIP, POPOVER_MENU_ROW_RADIUS_DIP,
    POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP, POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP,
    POPOVER_MENU_TITLE_HEIGHT_DIP, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SOFT_CLIP_BOTTOM_DIP,
    POPOVER_SOFT_CLIP_EDGE_DIP, POPOVER_TOOLTIP_CORNER_RADIUS_DIP, VOLUME_HUD_CORNER_RADIUS_DIP,
    VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_ICON_BOX_RADIUS_DIP, VOLUME_HUD_ICON_SIZE_DIP,
    VOLUME_HUD_MARGIN_RIGHT_DIP, VOLUME_HUD_MARGIN_TOP_DIP, VOLUME_HUD_PAD_X_DIP,
    VOLUME_HUD_PAD_Y_DIP, VOLUME_HUD_TRACK_HEIGHT_DIP, VOLUME_HUD_TRACK_RADIUS_DIP,
    VOLUME_HUD_WIDTH_DIP, WINDOW_FAN_CARD_GAP_DIP, WINDOW_FAN_CARD_HEIGHT_DIP,
    WINDOW_FAN_CARD_MIN_WIDTH_DIP, WINDOW_FAN_CARD_PAD_DIP, WINDOW_FAN_CARD_RADIUS_DIP,
    WINDOW_FAN_CARD_WIDTH_DIP, WINDOW_FAN_CORNER_RADIUS_DIP, WINDOW_FAN_HEADER_GAP_DIP,
    WINDOW_FAN_HEADER_HEIGHT_DIP, WINDOW_FAN_MAX_CARDS, WINDOW_FAN_MAX_WIDTH_DIP,
    WINDOW_FAN_PADDING_DIP, WINDOW_FAN_THUMB_HEIGHT_DIP, WINDOW_FAN_THUMB_RADIUS_DIP,
    WINDOW_FAN_TITLE_HEIGHT_DIP,
};

/// macOS 27 Control Center resting horizontal stadium capsule thumb width (`28.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_THUMB_REST_W_DIP: f32 = 28.0;
/// macOS 27 Control Center resting horizontal stadium capsule thumb height (`18.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_THUMB_REST_H_DIP: f32 = 18.0;
/// macOS 27 Control Center active press/drag `MagnifyLens` capsule width (`36.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_LENS_W_DIP: f32 = 36.0;
/// macOS 27 Control Center active press/drag `MagnifyLens` capsule height (`26.0 DIP`, Track 2 `T2-P1-05`).
pub const CC_SLIDER_LENS_H_DIP: f32 = 26.0;

/// macOS 27 menu fixed monospace keycap cell width (`12.0pt`, Track 3 `T3-P1-14`).
const MENU_SHORTCUT_KEYCAP_W_DIP: f32 = 12.0;
/// macOS 27 menu fixed monospace keycap cell height (`16.0pt`, Track 3 `T3-P1-14`).
const MENU_SHORTCUT_KEYCAP_H_DIP: f32 = 16.0;
/// macOS 27 menu separator horizontal inset (`6.0 - 1.333` bleed, Track 3 `T3-P1-15`).
const MENU_SEPARATOR_INSET_X_DIP: f32 = 4.667;

#[inline]
fn menu_hover_key_blue() -> Color {
    srgb_rgba(
        ((MENU_HOVER_KEY_BLUE_HEX >> 16) & 0xFF) as u8,
        ((MENU_HOVER_KEY_BLUE_HEX >> 8) & 0xFF) as u8,
        (MENU_HOVER_KEY_BLUE_HEX & 0xFF) as u8,
        1.0,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlCenterSliderKind {
    Volume,
    Brightness,
}

static SPEAKER_ICON: Icon = Icon {
    name: "cc-speaker",
    view: 16.0,
    body: r#"<path d="M2.5 6.2h2.6l3.4-2.8v9.2L5.1 9.8H2.5a.8.8 0 0 1-.8-.8V7a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.8 5.4a3.6 3.6 0 0 1 0 5.2M12.7 3.6a6 6 0 0 1 0 8.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

static SPEAKER_MUTED_ICON: Icon = Icon {
    name: "cc-speaker-muted",
    view: 16.0,
    body: r#"<path d="M2.5 6.2h2.6l3.4-2.8v9.2L5.1 9.8H2.5a.8.8 0 0 1-.8-.8V7a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.8 5.8l3.6 4.4M14.4 5.8l-3.6 4.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

static MUSIC_NOTE_ICON: Icon = Icon {
    name: "cc-music-note",
    view: 16.0,
    body: r#"<path d="M6.2 11.4V4.1l6.6-1.4v7.3" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4.6" cy="11.6" r="1.9" fill="currentColor"/><circle cx="11.2" cy="10.2" r="1.9" fill="currentColor"/>"#,
};

static MEDIA_PREV_ICON: Icon = Icon {
    name: "cc-media-prev",
    view: 16.0,
    body: r#"<rect x="2.6" y="4.2" width="1.6" height="7.6" rx="0.7" fill="currentColor"/><path d="M12.6 4.2L6.2 8l6.4 3.8V4.2z" fill="currentColor"/>"#,
};

static MEDIA_PLAY_ICON: Icon = Icon {
    name: "cc-media-play",
    view: 16.0,
    body: r#"<path d="M4.8 3.6l7.8 4.4-7.8 4.4V3.6z" fill="currentColor"/>"#,
};

static MEDIA_PAUSE_ICON: Icon = Icon {
    name: "cc-media-pause",
    view: 16.0,
    body: r#"<rect x="4.2" y="3.5" width="2.6" height="9" rx="0.9" fill="currentColor"/><rect x="9.2" y="3.5" width="2.6" height="9" rx="0.9" fill="currentColor"/>"#,
};

static MEDIA_NEXT_ICON: Icon = Icon {
    name: "cc-media-next",
    view: 16.0,
    body: r#"<path d="M3.4 4.2L9.8 8l-6.4 3.8V4.2z" fill="currentColor"/><rect x="11.8" y="4.2" width="1.6" height="7.6" rx="0.7" fill="currentColor"/>"#,
};

static DOCK_TOGGLE_ICON: Icon = Icon {
    name: "cc-dock-toggle",
    view: 16.0,
    body: r#"<rect x="2" y="3" width="12" height="10" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="4.2" y="9.8" width="7.6" height="1.6" rx="0.8" fill="currentColor"/>"#,
};

static DESKTOP_TOGGLE_ICON: Icon = Icon {
    name: "cc-desktop-toggle",
    view: 16.0,
    body: r#"<rect x="2.4" y="2.6" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="9.2" y="2.6" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="2.4" y="9" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="9.2" y="9" width="4.4" height="4.4" rx="1.1" fill="currentColor"/>"#,
};

static BLUETOOTH_ICON: Icon = Icon {
    name: "cc-bluetooth",
    view: 24.0,
    body: r#"<path d="M7.2 7.4l9.6 9.2-4.8 4.1V3.3l4.8 4.1-9.6 9.2" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp `24×24` centered Ethernet RJ45 socket vector emblem (latch notch + 4 gold-pin contacts;
/// NEVER Wi-Fi arcs). Shared between Control Center Wired module and MenuBar dual-stack indicator.
pub static ETHERNET_RJ45_ICON: Icon = Icon {
    name: "cc-ethernet-rj45",
    view: 24.0,
    body: r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linejoin="round"/><path d="M8.5 4.5v2.7h7V4.5" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linejoin="round"/><path d="M8.3 14.3v4.9M10.75 14.3v4.9M13.25 14.3v4.9M15.7 14.3v4.9" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered 3-bar Wi-Fi signal vector icon.
pub static WIFI_BARS_3_ICON: Icon = Icon {
    name: "cc-wifi-bars-3",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered 2-bar Wi-Fi signal vector icon (outer arc subtly dimmed).
pub static WIFI_BARS_2_ICON: Icon = Icon {
    name: "cc-wifi-bars-2",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" opacity="0.28"/><path d="M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered 1-bar Wi-Fi signal vector icon (outer + middle arcs dimmed).
pub static WIFI_BARS_1_ICON: Icon = Icon {
    name: "cc-wifi-bars-1",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" opacity="0.28"/><path d="M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered Wi-Fi Off / No Adapter slashed vector icon.
pub static WIFI_OFF_SLASH_ICON: Icon = Icon {
    name: "cc-wifi-off-slash",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" opacity="0.42"/><circle cx="12" cy="19.1" r="1.45" fill="currentColor" opacity="0.48"/><path d="M4.2 4.2L19.8 19.8" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered padlock icon for secured Wi-Fi networks.
static WIFI_LOCK_ICON: Icon = Icon {
    name: "cc-wifi-lock",
    view: 24.0,
    body: r#"<rect x="5.5" y="10.8" width="13" height="9.2" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M8.5 10.8V8.1a3.5 3.5 0 0 1 7 0v2.7" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered copy emblem for `[ Copy IP ]`.
static COPY_ICON: Icon = Icon {
    name: "cc-copy-ip",
    view: 24.0,
    body: r#"<rect x="8.8" y="8.8" width="10.7" height="10.7" rx="2.0" fill="none" stroke="currentColor" stroke-width="1.85"/><path d="M15.2 8.8V6.5a2.0 2.0 0 0 0-2.0-2.0H6.5a2.0 2.0 0 0 0-2.0 2.0v6.7a2.0 2.0 0 0 0 2.0 2.0h2.3" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered headphones emblem for Bluetooth audio devices.
static BT_AUDIO_ICON: Icon = Icon {
    name: "cc-bt-audio",
    view: 24.0,
    body: r#"<path d="M4.5 13.5v-1.2a7.5 7.5 0 0 1 15 0v1.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><rect x="3.5" y="13.0" width="3.8" height="6.8" rx="1.8" fill="currentColor"/><rect x="16.7" y="13.0" width="3.8" height="6.8" rx="1.8" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered peripheral device emblem for non-audio Bluetooth devices.
static BT_DEVICE_ICON: Icon = Icon {
    name: "cc-bt-device",
    view: 24.0,
    body: r#"<rect x="6.6" y="3.8" width="10.8" height="16.4" rx="5.4" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M12 7.5v3.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered eye-open icon for password reveal toggle.
static EYE_OPEN_ICON: Icon = Icon {
    name: "cc-eye-open",
    view: 24.0,
    body: r#"<path d="M2.5 12s3.5-5.8 9.5-5.8S21.5 12 21.5 12s-3.5 5.8-9.5 5.8S2.5 12 2.5 12z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.6" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered eye-closed icon for password hide toggle.
static EYE_CLOSED_ICON: Icon = Icon {
    name: "cc-eye-closed",
    view: 24.0,
    body: r#"<path d="M3.2 12s3.2-5.4 8.8-5.4c1.9 0 3.6.6 5 1.5M20.8 12s-3.2 5.4-8.8 5.4c-1.9 0-3.6-.6-5-1.5M4 4l16 16" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Resolves the crisp `24×24` Wi-Fi vector icon for `(adapter_present, radio_on, connected, bars)`.
#[inline]
pub fn wifi_signal_icon_for_bars(
    adapter_present: bool,
    radio_on: bool,
    connected: bool,
    signal_bars: Option<u8>,
) -> &'static Icon {
    if !adapter_present || !radio_on {
        return &WIFI_OFF_SLASH_ICON;
    }
    if !connected {
        return &WIFI_BARS_3_ICON;
    }
    match signal_bars.unwrap_or(3) {
        0 | 1 => &WIFI_BARS_1_ICON,
        2 => &WIFI_BARS_2_ICON,
        _ => &WIFI_BARS_3_ICON,
    }
}

static PC_MONITOR_ICON: Icon = Icon {
    name: "about-pc-monitor",
    view: 24.0,
    body: r#"<rect x="2.5" y="3.5" width="19" height="13" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8.5 20.5h7M12 16.5v4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};

static REDUCE_MOTION_ICON: Icon = Icon {
    name: "cc-reduce-motion",
    view: 16.0,
    body: r#"<circle cx="9.8" cy="8" r="4.2" fill="none" stroke="currentColor" stroke-width="1.4"/><circle cx="6.2" cy="8" r="3.4" fill="none" stroke="currentColor" stroke-width="1.2" opacity="0.55"/>"#,
};

/// Mathematically centered 2-arc crescent (`moon.fill`) on a unified `24×24` canvas
/// (exact bounding box `[3.54, 20.46] × [3.54, 20.46]`, center `(12.00, 12.00)`).
static DND_MOON_ICON: Icon = Icon {
    name: "cc-do-not-disturb",
    view: 24.0,
    body: r#"<path d="M10.89 3.54A8.5 8.5 0 1 0 20.46 13.11A6.9 6.9 0 0 1 10.89 3.54Z" fill="currentColor"/>"#,
};

static SUN_ICON: Icon = Icon {
    name: "cc-display-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="3.1" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Crisp 24×24 centered right chevron for expanding the Sound output device switcher.
static CC_CHEVRON_RIGHT_ICON: Icon = Icon {
    name: "cc-chevron-right",
    view: 24.0,
    body: r#"<path d="M9.5 6.5L15 12l-5.5 5.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered down chevron shown when the Sound output device switcher is expanded.
static CC_CHEVRON_DOWN_ICON: Icon = Icon {
    name: "cc-chevron-down",
    view: 24.0,
    body: r#"<path d="M6.5 9.5L12 15l5.5-5.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered checkmark for the active default audio output device.
static CC_CHECKMARK_ICON: Icon = Icon {
    name: "cc-checkmark",
    view: 24.0,
    body: r#"<path d="M5.5 12.6l4.2 4.2L18.5 7.5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered Night Shift (warm sun-moon) emblem.
static CC_NIGHT_SHIFT_ICON: Icon = Icon {
    name: "cc-night-shift",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="4.4" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M12 3.2v2.2M12 18.6v2.2M3.2 12h2.2M18.6 12h2.2M5.8 5.8l1.6 1.6M16.6 16.6l1.6 1.6M18.2 5.8l-1.6 1.6M7.4 16.6l-1.6 1.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M12.2 7.8a4.2 4.2 0 1 0 0 8.4a3.2 3.2 0 0 1 0-8.4z" fill="currentColor"/>"#,
};

/// Crisp 24×24 centered Energy Saver / Low Power leaf-bolt emblem.
static CC_ENERGY_SAVER_ICON: Icon = Icon {
    name: "cc-energy-saver",
    view: 24.0,
    body: r#"<path d="M13.2 3.2L6.6 13h5l-1.1 7.8L17.4 11h-5l.8-7.8z" fill="currentColor"/>"#,
};

/// Crisp 24×24 centered Notification bell emblem.
static NC_BELL_ICON: Icon = Icon {
    name: "nc-bell",
    view: 24.0,
    body: r#"<path d="M18 15.2V10a6 6 0 1 0-12 0v5.2l-1.6 1.9a.7.7 0 0 0 .54 1.15h14.12a.7.7 0 0 0 .54-1.15L18 15.2z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><path d="M9.8 18.6a2.3 2.3 0 0 0 4.4 0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};

/// Crisp 24×24 centered close/dismiss `×` glyph for individual notification cards.
static NC_DISMISS_X_ICON: Icon = Icon {
    name: "nc-dismiss-x",
    view: 24.0,
    body: r#"<path d="M7.5 7.5l9 9M16.5 7.5l-9 9" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>"#,
};

static STACK_FOLDER_ICON: Icon = Icon {
    name: "downloads-stack-folder",
    view: 16.0,
    body: r#"<path d="M2 4.4A1.4 1.4 0 0 1 3.4 3h2.8l1.4 1.5h5A1.4 1.4 0 0 1 14 5.9v5.7A1.4 1.4 0 0 1 12.6 13H3.4A1.4 1.4 0 0 1 2 11.6V4.4z" fill="currentColor" opacity="0.28"/><path d="M2 4.4A1.4 1.4 0 0 1 3.4 3h2.8l1.4 1.5h5A1.4 1.4 0 0 1 14 5.9v5.7A1.4 1.4 0 0 1 12.6 13H3.4A1.4 1.4 0 0 1 2 11.6V4.4z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

static STACK_FILE_ICON: Icon = Icon {
    name: "downloads-stack-file",
    view: 16.0,
    body: r#"<path d="M4 2.4h5l3 3v8.2A1.2 1.2 0 0 1 10.8 14.8H4A1.2 1.2 0 0 1 2.8 13.6V3.6A1.2 1.2 0 0 1 4 2.4z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M9 2.4v3h3" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

static STACK_EXPLORER_ICON: Icon = Icon {
    name: "downloads-stack-explorer",
    view: 16.0,
    body: r#"<path d="M6.2 3.5H3.8A1.3 1.3 0 0 0 2.5 4.8v7.4a1.3 1.3 0 0 0 1.3 1.3h7.4a1.3 1.3 0 0 0 1.3-1.3V9.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><path d="M8.8 2.5h4.7v4.7M13.3 2.7L7.4 8.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Single entry inside a [`PopoverContent::Menu`] dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopoverMenuItem {
    Action {
        id: String,
        label: String,
        shortcut: Option<String>,
        checked: bool,
        destructive: bool,
        enabled: bool,
        alt_id: Option<String>,
        alt_label: Option<String>,
        alt_destructive: Option<bool>,
    },
    Header(String),
    Separator,
}

impl PopoverMenuItem {
    /// Creates an enabled standard menu action item.
    pub fn action(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Action {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            checked: false,
            destructive: false,
            enabled: true,
            alt_id: None,
            alt_label: None,
            alt_destructive: None,
        }
    }

    /// Sets the right-aligned muted keyboard shortcut hint on an [`Action`](Self::Action).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        if let Self::Action {
            shortcut: ref mut s,
            ..
        } = self
        {
            *s = Some(shortcut.into());
        }
        self
    }

    /// Sets the checkmark state on an [`Action`](Self::Action).
    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action {
            checked: ref mut c, ..
        } = self
        {
            *c = checked;
        }
        self
    }

    /// Marks an [`Action`](Self::Action) as destructive (tinted `#FF5F57`).
    pub fn destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            destructive: ref mut d,
            ..
        } = self
        {
            *d = destructive;
        }
        self
    }

    /// Sets whether an [`Action`](Self::Action) is enabled.
    pub fn enabled(mut self, enabled: bool) -> Self {
        if let Self::Action {
            enabled: ref mut e, ..
        } = self
        {
            *e = enabled;
        }
        self
    }

    /// Configures an `Option/Alt` alternate `(id, label)` for live modifier switching.
    pub fn alt(mut self, alt_id: impl Into<String>, alt_label: impl Into<String>) -> Self {
        if let Self::Action {
            alt_id: ref mut aid,
            alt_label: ref mut alabel,
            ..
        } = self
        {
            *aid = Some(alt_id.into());
            *alabel = Some(alt_label.into());
        }
        self
    }

    /// Overrides whether the `Option/Alt` alternate variant is rendered in destructive red.
    pub fn alt_destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            alt_destructive: ref mut ad,
            ..
        } = self
        {
            *ad = Some(destructive);
        }
        self
    }

    /// Resolves the active action ID for `option_alt_held`.
    pub fn effective_id(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action { id, alt_id, .. } => Some(if option_alt_held {
                alt_id.as_deref().unwrap_or(id.as_str())
            } else {
                id.as_str()
            }),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves the active display label for `option_alt_held`.
    pub fn effective_label(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action {
                label, alt_label, ..
            } => Some(if option_alt_held {
                alt_label.as_deref().unwrap_or(label.as_str())
            } else {
                label.as_str()
            }),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves whether the item is destructive for `option_alt_held`.
    pub fn effective_destructive(&self, option_alt_held: bool) -> bool {
        match self {
            Self::Action {
                destructive,
                alt_destructive,
                ..
            } => {
                if option_alt_held {
                    alt_destructive.unwrap_or(*destructive)
                } else {
                    *destructive
                }
            }
            Self::Header(_) | Self::Separator => false,
        }
    }
}

/// Maximum number of active playback devices displayed inline in the expanded Sound card.
pub const CC_SOUND_OUTPUT_MAX_VISIBLE: usize = 5;
/// Row height (DIPs) of each audio output device item inside the expanded Sound card.
pub const CC_SOUND_OUTPUT_ROW_HEIGHT_DIP: f32 = 28.0;

/// Four-state network connectivity classification mirrored from Win11 24H2-safe Native Wifi +
/// `GetNetworkConnectivityHint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ControlCenterNetworkKind {
    Wifi,
    WifiNoInternet,
    Ethernet,
    #[default]
    Offline,
}

/// Active independent iOS-style morphing floating sheet inside Control Center.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlCenterSheetKind {
    Wired,
    Wifi,
    Bluetooth,
    Sound,
}

/// Interactive hotzone inside an iOS-style Control Center connectivity/audio row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlCenterHitZone {
    /// Left `32×32 DIP` circular power toggle button (click toggles switch only).
    CircleToggleZone,
    /// Outer capsule area (title/subtitle/trailing space — click or pull-down opens floating sheet).
    OuterExpandZone,
}

/// Pure-Rust view model for a physical/USB wired Ethernet adapter (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EthernetAdapterViewItem {
    pub interface_index: u32,
    pub name: String,
    pub friendly_name: String,
    pub connected: bool,
    pub admin_enabled: bool,
    pub link_speed_bps: u64,
    pub speed_compact: String,
    pub speed_detail: String,
    pub ipv4_address: Option<String>,
    pub gateway_ipv4: Option<String>,
    pub dns_servers: Vec<String>,
    pub dhcp_enabled: bool,
}

/// Pure-Rust view model for a scanned Wi-Fi network (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetworkViewItem {
    pub ssid: String,
    pub signal_quality: u8,
    pub signal_bars: u8,
    pub secured: bool,
    pub security_tag: String,
    pub cipher_tag: String,
    pub phy_generation: String,
    pub connected: bool,
    pub has_profile: bool,
    pub interface_guid_u128: u128,
}

/// Pure-Rust view model for a paired or nearby Bluetooth device (zero `windows*` dependencies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDeviceViewItem {
    pub id: String,
    pub container_id: Option<String>,
    pub name: String,
    pub is_paired: bool,
    pub is_connected: bool,
    pub is_audio: bool,
    pub is_connecting: bool,
    pub battery_percent: Option<u8>,
}

/// Pure-Rust active audio playback output device entry rendered inside the Control Center Sound
/// secondary switcher (zero `windows::*` types).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputDeviceItem {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Live state for the `320 DIP` macOS / iOS Bento Control Center popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlCenterState {
    pub volume_percent: u8,
    pub is_muted: bool,
    pub audio_output_devices: Vec<AudioOutputDeviceItem>,
    pub sound_outputs_expanded: bool,
    // Independent Wired (Ethernet) state
    pub ethernet_adapters: Vec<EthernetAdapterViewItem>,
    pub ethernet_connected: bool,
    pub ethernet_admin_enabled: bool,
    pub ethernet_speed_label: Option<String>,
    pub ethernet_tun_proxy_active: bool,
    pub ethernet_tun_proxy_name: Option<String>,
    pub wired_permission_hint: Option<String>,
    // Independent Wireless (WLAN) state
    pub wifi_adapter_present: bool,
    pub wifi_connected: bool,
    pub wifi_ssid: Option<String>,
    pub wifi_radio_on: bool,
    pub wifi_signal_bars: Option<u8>,
    pub wifi_networks: Vec<WifiNetworkViewItem>,
    pub wifi_scanning: bool,
    pub wifi_connecting_ssid: Option<String>,
    pub wifi_status_error: Option<String>,
    // Legacy compatibility mirrors (synced from Ethernet/Wi-Fi)
    pub network_is_ethernet: bool,
    pub network_kind: ControlCenterNetworkKind,
    // Independent Bluetooth state
    pub bluetooth_available: bool,
    pub bluetooth_enabled: bool,
    pub bluetooth_name: Option<String>,
    pub bluetooth_paired_devices: Vec<BluetoothDeviceViewItem>,
    pub bluetooth_nearby_devices: Vec<BluetoothDeviceViewItem>,
    pub bluetooth_scanning_nearby: bool,
    pub bluetooth_status_hint: Option<String>,
    // Display, Power, Media & Shell Toggles
    pub brightness_percent: Option<u8>,
    pub night_light_enabled: Option<bool>,
    pub energy_saver_enabled: Option<bool>,
    pub media_title: Option<String>,
    pub media_artist: Option<String>,
    pub media_is_playing: bool,
    pub media_can_prev: bool,
    pub media_can_next: bool,
    pub cpu_percent: u8,
    pub memory_percent: u8,
    pub dock_auto_hide: bool,
    pub desktop_icons_visible: bool,
    pub reduce_motion: bool,
    pub do_not_disturb: bool,
    pub locale: UiLocale,
}

impl Default for ControlCenterState {
    fn default() -> Self {
        Self {
            volume_percent: 0,
            is_muted: false,
            audio_output_devices: Vec::new(),
            sound_outputs_expanded: false,
            ethernet_adapters: Vec::new(),
            ethernet_connected: false,
            ethernet_admin_enabled: true,
            ethernet_speed_label: None,
            ethernet_tun_proxy_active: false,
            ethernet_tun_proxy_name: None,
            wired_permission_hint: None,
            wifi_adapter_present: true,
            wifi_connected: false,
            wifi_ssid: None,
            wifi_radio_on: false,
            wifi_signal_bars: None,
            wifi_networks: Vec::new(),
            wifi_scanning: false,
            wifi_connecting_ssid: None,
            wifi_status_error: None,
            network_is_ethernet: false,
            network_kind: ControlCenterNetworkKind::Offline,
            bluetooth_available: false,
            bluetooth_enabled: false,
            bluetooth_name: None,
            bluetooth_paired_devices: Vec::new(),
            bluetooth_nearby_devices: Vec::new(),
            bluetooth_scanning_nearby: false,
            bluetooth_status_hint: None,
            brightness_percent: None,
            night_light_enabled: None,
            energy_saver_enabled: None,
            media_title: None,
            media_artist: None,
            media_is_playing: false,
            media_can_prev: false,
            media_can_next: false,
            cpu_percent: 0,
            memory_percent: 0,
            dock_auto_hide: false,
            desktop_icons_visible: true,
            reduce_motion: false,
            do_not_disturb: false,
            locale: UiLocale::default(),
        }
    }
}

/// Formats the independent Wired Ethernet row subtitle (`已连接 · 2.5 Gbps` / `已连接 · 1 Gbps` /
/// `已连接` / `未插网线` / `已禁用`).
pub fn format_wired_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    let any_connected =
        cc.ethernet_connected || cc.ethernet_adapters.iter().any(|adapter| adapter.connected);
    if any_connected {
        let speed = cc
            .ethernet_speed_label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                cc.ethernet_adapters
                    .iter()
                    .find(|a| a.connected)
                    .map(|a| a.speed_compact.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        return match speed {
            Some(sp) => cc.locale.format_wired_connected_speed(sp),
            None => strings.cc_connected.to_string(),
        };
    }
    let all_disabled = !cc.ethernet_admin_enabled
        || (!cc.ethernet_adapters.is_empty()
            && cc.ethernet_adapters.iter().all(|a| !a.admin_enabled));
    if all_disabled {
        strings.cc_disabled.to_string()
    } else {
        strings.cc_unplugged.to_string()
    }
}

/// Formats the independent Wireless (WLAN) row subtitle (`<SSID>` / `未连接` / `已关闭` / `无无线网卡`).
pub fn format_wifi_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    if !cc.wifi_adapter_present {
        return strings.cc_no_wifi_adapter.to_string();
    }
    if cc.wifi_connected {
        return cc
            .wifi_ssid
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(strings.cc_connected)
            .to_string();
    }
    if cc.wifi_radio_on {
        strings.cc_disconnected.to_string()
    } else {
        strings.cc_bluetooth_off.to_string()
    }
}

/// Formats the independent Bluetooth row subtitle:
/// - 1 connected device -> device name
/// - N > 1 connected devices -> `已连接 N 台`
/// - On with 0 connected devices -> strictly `已开启` (NEVER repeats `"蓝牙"` / `"Bluetooth"`!)
/// - Off -> `已关闭`; unavailable -> `不可用`.
pub fn format_bluetooth_subtitle(cc: &ControlCenterState) -> String {
    let strings = cc.locale.strings();
    if !cc.bluetooth_available {
        return strings.cc_bluetooth_unavailable.to_string();
    }
    if !cc.bluetooth_enabled {
        return strings.cc_bluetooth_off.to_string();
    }
    let connected_names: Vec<&str> = cc
        .bluetooth_paired_devices
        .iter()
        .filter(|d| d.is_connected && !d.name.trim().is_empty())
        .map(|d| d.name.as_str())
        .collect();
    match connected_names.len() {
        1 => connected_names[0].to_string(),
        n if n > 1 => cc.locale.format_bt_connected_count(n),
        _ => {
            if let Some(raw) = cc.bluetooth_name.as_deref().map(str::trim)
                && !raw.is_empty()
                && raw != "蓝牙"
                && !raw.eq_ignore_ascii_case("bluetooth")
                && !raw.to_ascii_lowercase().contains("generic bluetooth")
            {
                raw.to_string()
            } else {
                strings.cc_bluetooth_on.to_string()
            }
        }
    }
}

/// Computes the extra vertical height (DIPs) required inside `cc-sound-card` when the secondary
/// audio output device switcher is expanded (`0.0` when collapsed).
#[inline]
pub fn control_center_sound_outputs_extra_height_dip(cc: &ControlCenterState) -> f32 {
    if !cc.sound_outputs_expanded {
        return 0.0;
    }
    let rows = cc
        .audio_output_devices
        .len()
        .clamp(1, CC_SOUND_OUTPUT_MAX_VISIBLE);
    // Card gap (7) + separator (7) + header (16) + rows * 28 + (rows + 1) * 2
    30.0 + (rows as f32) * CC_SOUND_OUTPUT_ROW_HEIGHT_DIP + ((rows + 1) as f32) * 2.0
}

/// Width (DIPs) of the Notification Center popover anchored beneath the MenuBar clock.
pub const NOTIFICATION_CENTER_WIDTH_DIP: f32 = CONTROL_CENTER_WIDTH_DIP;
/// Header bar height (DIPs) inside the Notification Center popover.
pub const NC_HEADER_HEIGHT_DIP: f32 = 34.0;
/// Application group header row height (DIPs) (`[16×16 icon] App Name [Clear Group]`).
pub const NC_GROUP_HEADER_HEIGHT_DIP: f32 = 24.0;
/// Vertical gap (DIPs) between distinct application notification groups.
pub const NC_GROUP_GAP_DIP: f32 = 10.0;
/// Base height (DIPs) of a single notification card (time row + title + body).
pub const NC_CARD_HEIGHT_DIP: f32 = 72.0;
/// Extra height (DIPs) added when a notification card includes an attribution row (e.g. `通过 Microsoft Edge`).
pub const NC_CARD_ATTRIBUTION_EXTRA_DIP: f32 = 16.0;
/// Extra height (DIPs) added when a collapsed group card displays the `+N 个通知` pill.
pub const NC_CARD_MORE_BADGE_EXTRA_DIP: f32 = 28.0;
/// Vertical gap (DIPs) between notification cards inside an expanded group.
pub const NC_CARD_GAP_DIP: f32 = 6.0;
/// Empty-state canvas height (DIPs) when no notifications are present.
pub const NC_EMPTY_HEIGHT_DIP: f32 = 132.0;
/// Footer action row height (DIPs) for `"Notification Settings…"`.
pub const NC_FOOTER_HEIGHT_DIP: f32 = 30.0;
/// Maximum height (DIPs) of the scrollable grouped notification list viewport.
pub const NC_MAX_LIST_HEIGHT_DIP: f32 = 460.0;
/// Legacy constant preserved for backwards compatibility.
pub const NC_MAX_VISIBLE_CARDS: usize = 5;

/// Pure-Rust notification card payload rendered inside [`PopoverContent::NotificationCenter`].
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NotificationItemView {
    pub id: u32,
    pub group_key: String,
    pub app_name: String,
    pub attribution: String,
    pub title: String,
    pub body: String,
    pub relative_time: String,
    pub icon_key: String,
    pub icon: Option<RgbaImage>,
}

/// Live state for the MenuBar Clock Notification Center popover (`320 DIP` Liquid Glass panel)
/// with per-application grouped aggregation, inline icons, and click-to-activate support.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NotificationCenterState {
    pub items: Vec<NotificationItemView>,
    pub expanded_groups: Vec<String>,
    pub do_not_disturb: bool,
    pub locale: UiLocale,
}

/// Aggregated application group derived deterministically from [`NotificationCenterState::items`].
pub struct NotificationGroup<'a> {
    pub group_key: String,
    pub app_name: &'a str,
    pub icon_key: &'a str,
    pub items: Vec<&'a NotificationItemView>,
}

/// Groups notification items by canonical `group_key` (falling back to lowercased `app_name`),
/// preserving newest-application-first order.
pub fn group_notification_items(items: &[NotificationItemView]) -> Vec<NotificationGroup<'_>> {
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<NotificationGroup<'_>> = Vec::new();

    for item in items {
        let key = if !item.group_key.trim().is_empty() {
            item.group_key.trim().to_ascii_lowercase()
        } else if !item.app_name.trim().is_empty() {
            item.app_name.trim().to_ascii_lowercase()
        } else {
            "windows".to_string()
        };
        if let Some(&idx) = index_by_key.get(&key) {
            groups[idx].items.push(item);
        } else {
            let idx = groups.len();
            index_by_key.insert(key.clone(), idx);
            let app_name = if item.app_name.trim().is_empty() {
                "Windows"
            } else {
                item.app_name.as_str()
            };
            groups.push(NotificationGroup {
                group_key: key,
                app_name,
                icon_key: item.icon_key.as_str(),
                items: vec![item],
            });
        }
    }
    groups
}

fn notification_card_height_dip(item: &NotificationItemView, show_more_pill: bool) -> f32 {
    let mut h = NC_CARD_HEIGHT_DIP;
    if !item.attribution.trim().is_empty() {
        h += NC_CARD_ATTRIBUTION_EXTRA_DIP;
    }
    if show_more_pill {
        h += NC_CARD_MORE_BADGE_EXTRA_DIP;
    }
    h
}

/// Computes `(viewport_height_dip, needs_scroll)` for [`NotificationCenterState`]'s grouped list.
pub fn compute_notification_center_list_height_dip(nc: &NotificationCenterState) -> (f32, bool) {
    if nc.items.is_empty() {
        return (NC_EMPTY_HEIGHT_DIP, false);
    }
    let groups = group_notification_items(&nc.items);
    let mut total_h = 0.0_f32;
    for (g_idx, grp) in groups.iter().enumerate() {
        if g_idx > 0 {
            total_h += NC_GROUP_GAP_DIP;
        }
        total_h += NC_GROUP_HEADER_HEIGHT_DIP + 4.0;
        let is_expanded = nc.expanded_groups.iter().any(|k| k == &grp.group_key);
        if is_expanded {
            for (c_idx, item) in grp.items.iter().enumerate() {
                if c_idx > 0 {
                    total_h += NC_CARD_GAP_DIP;
                }
                total_h += notification_card_height_dip(item, false);
            }
        } else if let Some(first) = grp.items.first() {
            total_h += notification_card_height_dip(first, grp.items.len() > 1);
        }
    }
    if total_h > NC_MAX_LIST_HEIGHT_DIP {
        (NC_MAX_LIST_HEIGHT_DIP, true)
    } else {
        (total_h.max(NC_CARD_HEIGHT_DIP), false)
    }
}

/// Hardware & OS summary rendered inside the About This PC popover card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AboutPcState {
    pub os_name: String,
    pub os_build: String,
    pub cpu_name: String,
    pub ram_summary: String,
    pub gpu_name: String,
    pub locale: UiLocale,
}

impl Default for AboutPcState {
    fn default() -> Self {
        Self {
            os_name: "Windows 11 Pro".to_string(),
            os_build: "Build 26100".to_string(),
            cpu_name: "Unknown Processor".to_string(),
            ram_summary: "32 GB".to_string(),
            gpu_name: "DirectX 12 GPU".to_string(),
            locale: UiLocale::default(),
        }
    }
}

/// Canonical action ID prefix emitted when a file or folder inside [`PopoverContent::DownloadsStack`] is clicked.
pub const DOWNLOADS_STACK_OPEN_ITEM_PREFIX: &str = "downloads_stack:open:";
/// Canonical action ID prefix emitted when the "Open in Explorer" footer inside [`PopoverContent::DownloadsStack`] is clicked.
pub const DOWNLOADS_STACK_OPEN_FOLDER_PREFIX: &str = "downloads_stack:open_folder:";

/// Parsed action emitted by clicking a row or footer in [`PopoverContent::DownloadsStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadsStackAction {
    OpenItem(String),
    OpenFolder(String),
}

/// Parses a canonical Downloads Stack popover action ID into a typed [`DownloadsStackAction`].
pub fn parse_downloads_stack_action(action_id: &str) -> Option<DownloadsStackAction> {
    if let Some(path) = action_id.strip_prefix(DOWNLOADS_STACK_OPEN_ITEM_PREFIX) {
        Some(DownloadsStackAction::OpenItem(path.to_string()))
    } else {
        action_id
            .strip_prefix(DOWNLOADS_STACK_OPEN_FOLDER_PREFIX)
            .map(|path| DownloadsStackAction::OpenFolder(path.to_string()))
    }
}

/// Single recent file or folder row rendered inside [`PopoverContent::DownloadsStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsStackItem {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub relative_time: String,
}

impl DownloadsStackItem {
    /// Creates a new [`DownloadsStackItem`].
    pub fn new(
        name: impl Into<String>,
        full_path: impl Into<String>,
        is_dir: bool,
        relative_time: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            full_path: full_path.into(),
            is_dir,
            relative_time: relative_time.into(),
        }
    }
}

/// Self-contained straight-alpha sRGB RGBA8 bitmap image (used for Window Fan downscaled
/// thumbnails and fallback application icons without introducing extra crate dependencies).
#[derive(Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl fmt::Debug for RgbaImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RgbaImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

impl RgbaImage {
    /// Creates a validated straight-alpha RGBA8 image (`width > 0`, `height > 0`,
    /// `rgba.len() == width * height * 4`).
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(rgba.len()) {
            return None;
        }
        Some(Self {
            width,
            height,
            rgba,
        })
    }

    /// Returns `true` when dimensions are positive and `rgba.len() == width * height * 4`.
    #[inline]
    pub fn is_valid(&self) -> bool {
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4));
        self.width > 0 && self.height > 0 && expected == Some(self.rgba.len())
    }
}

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

/// Active network section displayed inside the standalone MenuBar Network Switcher popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NetworkMenuTab {
    #[default]
    Wifi,
    Wired,
}

/// Live state rendered inside the standalone MenuBar Network Switcher popover
/// (`306 × 418 DIP` Liquid Glass card anchored beneath the MenuBar network status icon).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NetworkMenuState {
    pub active_tab: NetworkMenuTab,
    pub cc: ControlCenterState,
}

/// Payload variants rendered inside the shared frosted-glass [`popover_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum PopoverContent {
    Menu {
        title: Option<String>,
        items: Vec<PopoverMenuItem>,
    },
    ControlCenter(ControlCenterState),
    /// Standalone MenuBar Network Switcher popover (`[ Wireless | Wired ]` switcher, live Wi-Fi
    /// scanning/connect/password drawer, physical Ethernet details, and bottom settings footer).
    NetworkMenu(NetworkMenuState),
    /// MenuBar Clock Notification Center panel (toast list, DND toggle, single/all dismiss).
    NotificationCenter(NotificationCenterState),
    AboutPc(AboutPcState),
    /// Lightweight macOS-style floating tooltip bubble (e.g. MenuBar system tray hover tooltip).
    Tooltip(String),
    /// Tahoe top-right mini Volume HUD capsule rendered directly beneath Control Center anchor.
    VolumeHud {
        level: u8,
        muted: bool,
        locale: UiLocale,
    },
    /// Frosted-glass Downloads folder stack listing up to 15 recent files/folders plus Explorer handoff.
    DownloadsStack {
        folder_title: String,
        folder_path: String,
        items: Vec<DownloadsStackItem>,
        error_or_empty_hint: Option<String>,
        is_zh: bool,
    },
    /// Hover-dwell multi-window preview card flyout (`<= 8` horizontal cards) anchored above
    /// multi-window Dock icons without stealing foreground focus.
    WindowFan {
        app_id: String,
        app_name: String,
        windows: Vec<WindowFanCard>,
        is_zh: bool,
    },
}

impl Default for PopoverContent {
    fn default() -> Self {
        Self::Menu {
            title: None,
            items: Vec::new(),
        }
    }
}

/// Returns the corner radius (in DIPs) for `content`:
/// `20.0` for Control Center & About This PC, `16.0` for Window Fan, `12.0` for dropdown menus &
/// Downloads Stack (concentric `12/8`), `7.0` for tooltips, `14.0` for Tahoe mini Volume HUD.
#[inline]
pub fn popover_corner_radius_dip(content: &PopoverContent) -> f32 {
    match content {
        PopoverContent::Menu { .. } | PopoverContent::DownloadsStack { .. } => {
            POPOVER_MENU_CORNER_RADIUS_DIP
        }
        PopoverContent::Tooltip(_) => POPOVER_TOOLTIP_CORNER_RADIUS_DIP,
        PopoverContent::VolumeHud { .. } => VOLUME_HUD_CORNER_RADIUS_DIP,
        PopoverContent::WindowFan { .. } => WINDOW_FAN_CORNER_RADIUS_DIP,
        PopoverContent::ControlCenter(_)
        | PopoverContent::NetworkMenu(_)
        | PopoverContent::NotificationCenter(_)
        | PopoverContent::AboutPc(_) => POPOVER_CORNER_RADIUS_DIP,
    }
}

/// Callback receiving a string identifier (e.g., menu action id).
pub type PopoverMenuActionCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Callback receiving a `0..=100` volume percentage.
pub type PopoverVolumeCallback = Arc<dyn Fn(u8) + Send + Sync>;
/// Callback receiving the newly selected [`UiLocale`].
pub type PopoverLocaleCallback = Arc<dyn Fn(UiLocale) + Send + Sync>;
/// Callback receiving a `u32` notification identifier to dismiss.
pub type PopoverNotificationIdCallback = Arc<dyn Fn(u32) + Send + Sync>;
/// Zero-argument popover action callback.
pub type PopoverSimpleCallback = Arc<dyn Fn() + Send + Sync>;

/// Callback receiving `(interface_index, enable)` for Wired Ethernet adapter toggle.
pub type PopoverWiredToggleCallback = Arc<dyn Fn(u32, bool) + Send + Sync>;
/// Callback notifying `shell-app` whenever the active Control Center floating sheet changes.
pub type PopoverSheetChangedCallback =
    Arc<dyn Fn(Option<ControlCenterSheetKind>) + Send + Sync>;
/// Callback receiving `(ssid, interface_guid_u128)` to connect to a saved Wi-Fi profile.
pub type PopoverWifiConnectSavedCallback = Arc<dyn Fn(&str, u128) + Send + Sync>;
/// Callback receiving `(ssid, password_bytes, security_tag, cipher_tag, interface_guid_u128)`
/// to connect to a secured/open Wi-Fi network.
pub type PopoverWifiConnectPasswordCallback =
    Arc<dyn Fn(&str, &[u8], &str, &str, u128) + Send + Sync>;
/// Callback notifying `shell-app` whether the inline Wi-Fi password input needs keyboard focus.
pub type PopoverBoolCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback receiving `(device_id, container_id, currently_connected)` to connect/disconnect a
/// paired Bluetooth device.
pub type PopoverBtToggleDeviceCallback =
    Arc<dyn Fn(&str, Option<&str>, bool) + Send + Sync>;

/// Action callbacks emitted by [`popover_view`].
#[derive(Clone, Default)]
pub struct PopoverCallbacks {
    pub on_menu_action: Option<PopoverMenuActionCallback>,
    pub on_volume_change: Option<PopoverVolumeCallback>,
    pub on_brightness_change: Option<PopoverVolumeCallback>,
    pub on_toggle_mute: Option<PopoverSimpleCallback>,
    pub on_toggle_sound_outputs: Option<PopoverSimpleCallback>,
    pub on_select_audio_output: Option<PopoverMenuActionCallback>,
    pub on_media_prev: Option<PopoverSimpleCallback>,
    pub on_media_play_pause: Option<PopoverSimpleCallback>,
    pub on_media_next: Option<PopoverSimpleCallback>,
    pub on_toggle_autohide: Option<PopoverSimpleCallback>,
    pub on_toggle_desktop_icons: Option<PopoverSimpleCallback>,
    pub on_toggle_reduce_motion: Option<PopoverSimpleCallback>,
    pub on_toggle_do_not_disturb: Option<PopoverSimpleCallback>,
    pub on_toggle_night_light: Option<PopoverSimpleCallback>,
    pub on_toggle_energy_saver: Option<PopoverSimpleCallback>,
    pub on_toggle_wired: Option<PopoverWiredToggleCallback>,
    pub on_copy_ip: Option<PopoverMenuActionCallback>,
    pub on_toggle_wifi: Option<PopoverSimpleCallback>,
    pub on_toggle_bluetooth: Option<PopoverSimpleCallback>,
    /// Legacy unused field retained for struct-literal compatibility; primary grid NEVER invokes it.
    pub on_open_bluetooth: Option<PopoverSimpleCallback>,
    /// Legacy unused field retained for struct-literal compatibility; primary grid NEVER invokes it.
    pub on_open_network: Option<PopoverSimpleCallback>,
    pub on_cc_sheet_changed: Option<PopoverSheetChangedCallback>,
    pub on_wifi_connect_saved: Option<PopoverWifiConnectSavedCallback>,
    pub on_wifi_connect_password: Option<PopoverWifiConnectPasswordCallback>,
    pub on_wifi_disconnect: Option<PopoverSimpleCallback>,
    pub on_wifi_password_focus_changed: Option<PopoverBoolCallback>,
    pub on_bt_toggle_device: Option<PopoverBtToggleDeviceCallback>,
    pub on_bt_pair_device: Option<PopoverMenuActionCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:network-ethernet`).
    pub on_open_ethernet_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:network-wifi`).
    pub on_open_wifi_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:bluetooth`).
    pub on_open_bluetooth_settings: Option<PopoverSimpleCallback>,
    /// Floating-sheet bottom footer ONLY (`ms-settings:sound`).
    pub on_open_sound_settings: Option<PopoverSimpleCallback>,
    pub on_activate_notification: Option<PopoverNotificationIdCallback>,
    pub on_dismiss_notification: Option<PopoverNotificationIdCallback>,
    pub on_dismiss_notification_group: Option<PopoverMenuActionCallback>,
    pub on_toggle_notification_group: Option<PopoverMenuActionCallback>,
    pub on_clear_all_notifications: Option<PopoverSimpleCallback>,
    pub on_open_notification_settings: Option<PopoverSimpleCallback>,
    pub on_set_locale: Option<PopoverLocaleCallback>,
    pub on_dismiss: Option<PopoverSimpleCallback>,
}

/// Hit-test result for a dropdown / context menu item in DIPs.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItemHit {
    pub index: usize,
    pub id: String,
    pub enabled: bool,
    pub destructive: bool,
    pub rect_dip: [f32; 4],
}

/// Active visual phase of a clicked menu item's macOS confirmation flash
/// (`45ms off -> 45ms on -> 100ms fadeout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuConfirmFlashPhase {
    Off,
    On,
    FadeOut,
}

#[derive(Clone, Debug)]
pub(crate) struct MenuConfirmFlash {
    pub action_id: String,
    /// Anchored lazily on the first `advance_confirm_flash(now_secs)` tick so clicking after
    /// an idle 0-FPS pause never skips the confirmation blink due to a stale `clock_now`.
    pub started_at: Option<f64>,
    pub phase: MenuConfirmFlashPhase,
}

#[derive(Clone, Debug)]
pub(crate) struct CcRowGestureState {
    pub target: ControlCenterSheetKind,
    pub start_zone: ControlCenterHitZone,
    pub moved_max: f32,
    pub promoted_to_pull: bool,
    pub triggered_sheet: bool,
}

/// Complete state owned by the shared `PopoverWindow` Rune surface.
pub struct PopoverState {
    pub content: PopoverContent,
    pub is_open: bool,
    pub dark: bool,
    pub locale: UiLocale,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub option_alt_held: bool,
    pub motion_config: MotionConfig,
    pub hovered_menu_index: Option<usize>,
    pub shadow_margin_dip: f32,
    pub active_slider_drag: bool,
    pub volume_slider_card_rect_dip: Option<(f32, f32, f32, f32)>,
    pub callbacks: PopoverCallbacks,
    /// Currently open iOS-style morphing floating sheet inside Control Center (`None` = Bento grid).
    pub active_floating_sheet: Option<ControlCenterSheetKind>,
    pub(crate) sheet_render_kind: Option<ControlCenterSheetKind>,
    pub(crate) sheet_origin_rect_dip: [f32; 4],
    pub(crate) sheet_anim: AnalyticSpring1D,
    pub(crate) sheet_push_up_dy: f32,
    pub(crate) cc_row_rects_dip: HashMap<ControlCenterSheetKind, [f32; 4]>,
    pub(crate) cc_hovered_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_hovered_outer: Option<ControlCenterSheetKind>,
    pub(crate) cc_pressed_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_row_gesture: Option<CcRowGestureState>,
    pub(crate) cc_pull_preview: Option<(ControlCenterSheetKind, f32)>,
    pub(crate) cc_copied_ip_flash: Option<(String, f64)>,
    pub(crate) wifi_password_target_ssid: Option<String>,
    pub(crate) wifi_password_target_security: String,
    pub(crate) wifi_password_target_cipher: String,
    pub(crate) wifi_password_target_guid: u128,
    pub(crate) wifi_password_edit: TextEdit,
    pub(crate) wifi_password_revealed: bool,
    pub(crate) wifi_password_error: Option<String>,
    pub(crate) active_slider_target: Option<ControlCenterSliderKind>,
    pub(crate) open_generation: u64,
    pub(crate) hover_switch_instant: bool,
    pub(crate) confirm_flash: Option<MenuConfirmFlash>,
    pub(crate) clock_now: f64,
    pub(crate) enter_scale: Live<f32>,
    pub(crate) enter_opacity: Live<f32>,
    pub(crate) content_opacity: Live<f32>,
    pub(crate) on_downloads_stack_action: Option<PopoverMenuActionCallback>,
    pub(crate) on_window_fan_select: Option<WindowFanSelectCallback>,
    pub(crate) window_fan_thumbs: HashMap<isize, Pixels>,
    pub(crate) window_fan_icons: HashMap<isize, Pixels>,
    pub(crate) notification_icons: HashMap<String, Pixels>,
}

impl Default for PopoverState {
    fn default() -> Self {
        Self::new(PopoverContent::default(), PopoverCallbacks::default())
    }
}

impl PopoverState {
    /// Creates a new `PopoverState` initially closed (settled at rest).
    pub fn new(content: PopoverContent, callbacks: PopoverCallbacks) -> Self {
        let locale = match &content {
            PopoverContent::ControlCenter(cc) => cc.locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale,
            PopoverContent::NotificationCenter(nc) => nc.locale,
            PopoverContent::AboutPc(about) => about.locale,
            PopoverContent::VolumeHud { locale, .. } => *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                }
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => UiLocale::default(),
        };
        let mut pw_edit = TextEdit::default();
        pw_edit.set_single_line(true);
        pw_edit.set_secure(true);
        let mut st = Self {
            content,
            is_open: false,
            dark: true,
            locale,
            reduce_motion: false,
            reduce_transparency: false,
            option_alt_held: false,
            motion_config: MotionConfig::default(),
            hovered_menu_index: None,
            shadow_margin_dip: 0.0,
            active_slider_drag: false,
            volume_slider_card_rect_dip: None,
            callbacks,
            active_floating_sheet: None,
            sheet_render_kind: None,
            sheet_origin_rect_dip: [14.0, 14.0, 138.0, 54.0],
            sheet_anim: AnalyticSpring1D::normalized(0.0),
            sheet_push_up_dy: 0.0,
            cc_row_rects_dip: HashMap::new(),
            cc_hovered_circle: None,
            cc_hovered_outer: None,
            cc_pressed_circle: None,
            cc_row_gesture: None,
            cc_pull_preview: None,
            cc_copied_ip_flash: None,
            wifi_password_target_ssid: None,
            wifi_password_target_security: String::new(),
            wifi_password_target_cipher: String::new(),
            wifi_password_target_guid: 0,
            wifi_password_edit: pw_edit,
            wifi_password_revealed: false,
            wifi_password_error: None,
            active_slider_target: None,
            open_generation: 0,
            hover_switch_instant: false,
            confirm_flash: None,
            clock_now: 0.0,
            enter_scale: Live::new(1.0),
            enter_opacity: Live::new(1.0),
            content_opacity: Live::new(1.0),
            on_downloads_stack_action: None,
            on_window_fan_select: None,
            window_fan_thumbs: HashMap::new(),
            window_fan_icons: HashMap::new(),
            notification_icons: HashMap::new(),
        };
        st.sync_window_fan_textures();
        st.sync_notification_icons();
        st
    }

    /// Registers an optional dedicated callback invoked when a file/folder or "Open in Explorer"
    /// inside [`PopoverContent::DownloadsStack`] is clicked (falls back to
    /// `callbacks.on_menu_action` when unset, preserving full [`PopoverCallbacks`] struct-literal
    /// compatibility).
    pub fn set_on_downloads_stack_action(&mut self, cb: Option<PopoverMenuActionCallback>) {
        self.on_downloads_stack_action = cb;
    }

    /// Registers an optional dedicated callback invoked with `(hwnd, is_minimized)` when a card
    /// inside [`PopoverContent::WindowFan`] is clicked (falls back to `callbacks.on_menu_action`
    /// with `"window_fan:select:<hwnd>:<0|1>"` when unset).
    pub fn set_on_window_fan_select(&mut self, cb: Option<WindowFanSelectCallback>) {
        self.on_window_fan_select = cb;
    }

    pub(crate) fn emit_downloads_stack_action(&self, action_id: &str) {
        if let Some(cb) = &self.on_downloads_stack_action {
            cb(action_id);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            cb(action_id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    pub(crate) fn emit_window_fan_select(&self, hwnd: isize, is_minimized: bool) {
        if let Some(cb) = &self.on_window_fan_select {
            cb(hwnd, is_minimized);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            let id = format!(
                "{WINDOW_FAN_SELECT_PREFIX}{hwnd}:{}",
                u8::from(is_minimized)
            );
            cb(&id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    /// Hydrates or replaces a single Window Fan card's thumbnail texture in place (zero reopen
    /// animation or generation bump) when the background capture worker completes.
    /// Returns `true` if a matching card was found and updated.
    pub fn update_window_fan_thumbnail(&mut self, hwnd: isize, thumbnail: RgbaImage) -> bool {
        if !thumbnail.is_valid() {
            return false;
        }
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        let Some(card) = windows.iter_mut().find(|c| c.hwnd == hwnd) else {
            return false;
        };
        let px = self.window_fan_thumbs.entry(hwnd).or_default();
        px.set(thumbnail.width, thumbnail.height, thumbnail.rgba.clone());
        card.thumbnail = Some(thumbnail);
        true
    }

    /// Replaces the card list of an already-open [`PopoverContent::WindowFan`] in place while
    /// preserving active textures and avoiding entrance re-animation.
    pub fn update_window_fan_cards(&mut self, next_windows: Vec<WindowFanCard>) -> bool {
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        *windows = next_windows;
        self.sync_window_fan_textures();
        true
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against any active
    /// [`PopoverContent::WindowFan`] cards after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_window_fan_card_at(
        &self,
        local_x_dip: f32,
        local_y_dip: f32,
    ) -> Option<WindowFanCardHit> {
        let m = self.shadow_margin_dip.max(0.0);
        hit_test_window_fan_card_at(&self.content, local_x_dip - m, local_y_dip - m)
    }

    fn sync_window_fan_textures(&mut self) {
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            self.window_fan_thumbs.clear();
            self.window_fan_icons.clear();
            return;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        let live_hwnds: std::collections::HashSet<isize> = visible.iter().map(|c| c.hwnd).collect();
        self.window_fan_thumbs
            .retain(|hwnd, _| live_hwnds.contains(hwnd));
        self.window_fan_icons
            .retain(|hwnd, _| live_hwnds.contains(hwnd));

        for card in visible {
            if let Some(ref thumb) = card.thumbnail
                && thumb.is_valid()
            {
                let px = self.window_fan_thumbs.entry(card.hwnd).or_default();
                px.set(thumb.width, thumb.height, thumb.rgba.clone());
            } else {
                self.window_fan_thumbs.remove(&card.hwnd);
            }

            if let Some(ref icon_img) = card.app_icon
                && icon_img.is_valid()
            {
                let px = self.window_fan_icons.entry(card.hwnd).or_default();
                let _ = load_straight_rgba(
                    px,
                    icon_img.width,
                    icon_img.height,
                    icon_img.rgba.clone(),
                );
            } else {
                self.window_fan_icons.remove(&card.hwnd);
            }
        }
    }

    fn sync_notification_icons(&mut self) {
        let PopoverContent::NotificationCenter(ref nc) = self.content else {
            self.notification_icons.clear();
            return;
        };
        let mut live_keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for item in &nc.items {
            if !item.icon_key.is_empty() && item.icon.as_ref().is_some_and(RgbaImage::is_valid) {
                live_keys.insert(item.icon_key.as_str());
            }
        }
        self.notification_icons
            .retain(|k, _| live_keys.contains(k.as_str()));

        for item in &nc.items {
            if item.icon_key.is_empty() {
                continue;
            }
            if let Some(ref img) = item.icon
                && img.is_valid()
                && !self.notification_icons.contains_key(&item.icon_key)
            {
                let px = Pixels::new();
                if load_straight_rgba(&px, img.width, img.height, img.rgba.clone()) {
                    self.notification_icons.insert(item.icon_key.clone(), px);
                }
            }
        }
    }

    /// Updates `reduce_motion` and snaps any spatial scale to `1.0` if active.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.enter_scale.snap(1.0);
            self.content_opacity.snap(1.0);
        }
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates live `Option/Alt` modifier state for alternate menu labels & destructive styling.
    pub fn set_option_alt_held(&mut self, held: bool) {
        self.option_alt_held = held;
    }

    /// Updates the 3-tier [`MotionConfig`] controlling confirmation flash pulses & fade timing.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Opens the popover with `content` and arms the calibrated entrance transition
    /// (`SPRING_PANEL_POP` `0.96 -> 1.0` for Control Center / About PC, `TRANSITION_MENU_OPEN`
    /// `0.08s` for dropdown menus, or pure opacity fade without spatial scale when `reduce_motion` is true).
    pub fn open(&mut self, content: PopoverContent) {
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::VolumeHud { locale, .. } => self.locale = *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                self.locale = if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                };
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(false);
        self.content = content;
        self.sync_window_fan_textures();
        self.sync_notification_icons();
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        let init_scale = if self.reduce_motion {
            1.0
        } else {
            match self.content {
                PopoverContent::ControlCenter(_)
                | PopoverContent::NetworkMenu(_)
                | PopoverContent::NotificationCenter(_)
                | PopoverContent::AboutPc(_) => PANEL_POP_INITIAL_SCALE,
                PopoverContent::Menu { .. }
                | PopoverContent::Tooltip(_)
                | PopoverContent::VolumeHud { .. }
                | PopoverContent::DownloadsStack { .. }
                | PopoverContent::WindowFan { .. } => 1.0,
            }
        };
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(0.0);
        self.content_opacity
            .snap(if self.reduce_motion { 1.0 } else { 0.0 });
    }

    /// Seamlessly replaces the popover's content in-place while already open (e.g. macOS MenuBar
    /// Hover-to-Switch or moving between tray tooltips) with `0.00s` instant cut.
    pub fn switch_content(&mut self, content: PopoverContent) {
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::VolumeHud { locale, .. } => self.locale = *locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                self.locale = if *is_zh {
                    UiLocale::ZhCn
                } else {
                    UiLocale::EnUs
                };
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.hover_switch_instant = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        if !matches!(content, PopoverContent::ControlCenter(_)) {
            self.volume_slider_card_rect_dip = None;
            self.reset_cc_sheet_state(true);
        }
        self.content = content;
        self.sync_window_fan_textures();
        self.sync_notification_icons();
        self.is_open = true;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Closes the popover and resets entrance/flash state.
    pub fn close(&mut self) {
        self.is_open = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        let target_scale = if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        set_live_with_motion(&self.enter_scale, target_scale, self.reduce_motion);
        self.enter_opacity.set(0.0);
        if self.reduce_motion {
            self.content_opacity.snap(1.0);
        } else {
            self.content_opacity.set(0.0);
        }
    }

    /// Hard-hides the popover in `0 ms` on the current frame (`is_open = false`,
    /// `enter_opacity = 0.0`, `content_opacity = 0.0`, `enter_scale = 1.0`) without triggering
    /// any `80/90 ms` close fade-out animation.
    pub fn hard_hide(&mut self) {
        self.is_open = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(0.0);
        self.content_opacity.snap(0.0);
    }

    /// Read-only accessor returning the current `enter_opacity` scalar (`0.0..=1.0`).
    #[inline]
    pub fn enter_opacity_value(&self) -> f32 {
        self.enter_opacity.get()
    }

    /// Returns `true` when the popover is currently open displaying a [`PopoverContent::Tooltip`].
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.is_open && matches!(self.content, PopoverContent::Tooltip(_))
    }

    /// Snaps the entrance spring directly to its settled pose (`scale = 1.0`, `opacity = 1.0`).
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against the active menu items
    /// after subtracting any configured [`Self::shadow_margin_dip`].
    pub fn hit_test_menu_item_at(&self, local_x_dip: f32, local_y_dip: f32) -> Option<MenuItemHit> {
        let m = self.shadow_margin_dip.max(0.0);
        hit_test_menu_item_at(
            &self.content,
            local_x_dip - m,
            local_y_dip - m,
            self.option_alt_held,
        )
    }

    /// Updates live pointer-drag hover state for Press-Drag-Release, highlighting ONLY enabled
    /// action items and returning the hit item (if any).
    pub fn set_drag_hover_point(&mut self, point_dip: Option<(f32, f32)>) -> Option<MenuItemHit> {
        let hit = point_dip.and_then(|(x, y)| self.hit_test_menu_item_at(x, y));
        self.hovered_menu_index = hit.as_ref().filter(|h| h.enabled).map(|h| h.index);
        hit
    }

    /// Begins the menu confirmation flash for a hit-tested enabled item (returns `false` for disabled items).
    pub fn execute_menu_hit_with_flash(&mut self, hit: &MenuItemHit) -> bool {
        if !hit.enabled {
            return false;
        }
        self.begin_menu_confirm_flash(hit.id.clone());
        true
    }

    /// Starts the menu confirmation flash (`menu_confirm_flash_pulses` pulses + fadeout, or
    /// pure `<= 80ms` fade under Reduce Motion) for `action_id`.
    pub fn begin_menu_confirm_flash(&mut self, action_id: impl Into<String>) {
        self.hovered_menu_index = None;
        let initial_phase =
            if self.reduce_motion || self.motion_config.tunables.menu_confirm_flash_pulses == 0 {
                MenuConfirmFlashPhase::FadeOut
            } else {
                MenuConfirmFlashPhase::Off
            };
        self.confirm_flash = Some(MenuConfirmFlash {
            action_id: action_id.into(),
            started_at: None,
            phase: initial_phase,
        });
        self.enter_opacity.snap(1.0);
        self.content_opacity.snap(1.0);
    }

    /// Returns the active confirmation flash `(action_id, phase)` if currently running.
    pub fn active_confirm_flash(&self) -> Option<(&str, MenuConfirmFlashPhase)> {
        self.confirm_flash
            .as_ref()
            .map(|f| (f.action_id.as_str(), f.phase))
    }

    /// Immediately finishes any in-flight menu confirmation flash and dispatches its committed
    /// `on_menu_action` callback (preventing outside-click dismissal during the 190ms flash from
    /// silently dropping an already-clicked menu item). Returns `true` if a pending action ran.
    pub fn flush_confirm_flash_action(&mut self) -> bool {
        let Some(flash) = self.confirm_flash.take() else {
            return false;
        };
        self.enter_opacity.snap(0.0);
        self.content_opacity.snap(0.0);
        if let Some(cb) = &self.callbacks.on_menu_action {
            cb(&flash.action_id);
        }
        true
    }

    /// Advances an active menu confirmation flash to monotonic timestamp `now_secs`.
    /// Returns `true` if the flash is still in flight (caller should continue polling), or `false`
    /// once complete or idle.
    pub fn advance_confirm_flash(&mut self, now_secs: f64) -> bool {
        self.clock_now = now_secs;
        let Some(ref mut flash) = self.confirm_flash else {
            return false;
        };
        let started_at = *flash.started_at.get_or_insert(now_secs);
        let elapsed_ms = ((now_secs - started_at).max(0.0) * 1000.0) as u64;
        if self.reduce_motion {
            let fade_ms = u64::from(self.motion_config.effective_reduce_motion_fade_ms());
            if elapsed_ms < fade_ms && fade_ms > 0 {
                flash.phase = MenuConfirmFlashPhase::FadeOut;
                let alpha = (1.0 - elapsed_ms as f32 / fade_ms as f32).clamp(0.0, 1.0);
                self.enter_opacity.set(alpha);
                self.content_opacity.snap(1.0);
                return true;
            }
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            return false;
        }

        let pulses = u64::from(self.motion_config.tunables.menu_confirm_flash_pulses);
        let pulse_ms = u64::from(self.motion_config.tunables.menu_confirm_pulse_ms.max(1));
        let fadeout_ms = u64::from(self.motion_config.tunables.menu_confirm_fadeout_ms);
        let cycle_ms = pulse_ms * 2;
        let flash_total_ms = pulses * cycle_ms;
        let total_ms = flash_total_ms + fadeout_ms;

        if elapsed_ms < flash_total_ms {
            let in_cycle = elapsed_ms % cycle_ms;
            flash.phase = if in_cycle < pulse_ms {
                MenuConfirmFlashPhase::Off
            } else {
                MenuConfirmFlashPhase::On
            };
            self.enter_opacity.set(1.0);
            self.content_opacity.set(1.0);
            true
        } else if elapsed_ms < total_ms && fadeout_ms > 0 {
            flash.phase = MenuConfirmFlashPhase::FadeOut;
            let fade_elapsed = (elapsed_ms - flash_total_ms) as f32;
            let fade_progress = (fade_elapsed / (fadeout_ms as f32)).clamp(0.0, 1.0);
            let shell_alpha = (1.0 - fade_progress).clamp(0.0, 1.0);
            let content_alpha =
                (1.0 - fade_progress / POPOVER_DISMISS_CONTENT_LEAD_RATIO).clamp(0.0, 1.0);
            self.enter_opacity.set(shell_alpha);
            self.content_opacity.set(content_alpha);
            true
        } else {
            let action_id = flash.action_id.clone();
            self.confirm_flash = None;
            self.enter_opacity.snap(0.0);
            self.content_opacity.snap(0.0);
            if let Some(cb) = &self.callbacks.on_menu_action {
                cb(&action_id);
            }
            false
        }
    }

    pub(crate) fn control_center_ref(&self) -> Option<&ControlCenterState> {
        match &self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&net.cc),
            _ => None,
        }
    }

    pub(crate) fn control_center_mut(&mut self) -> Option<&mut ControlCenterState> {
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&mut net.cc),
            _ => None,
        }
    }

    /// Updates Control Center metrics/media in-place when Control Center is already open without
    /// re-triggering the entrance spring.
    pub fn update_control_center(&mut self, next: ControlCenterState) {
        if matches!(self.content, PopoverContent::ControlCenter(_)) {
            self.locale = next.locale;
            self.content = PopoverContent::ControlCenter(next);
        }
    }

    /// Updates the standalone MenuBar Network Switcher state in-place while preserving the
    /// user's selected `[ Wireless | Wired ]` tab and any active inline password drawer.
    pub fn update_network_menu(&mut self, next_cc: ControlCenterState) {
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            self.locale = next_cc.locale;
            net.cc = next_cc;
        }
    }

    /// Updates Notification Center items/DND state in-place when Notification Center is already
    /// open without re-triggering the entrance spring (preserving expanded group state across
    /// refreshes for groups that still contain notifications).
    pub fn update_notification_center(&mut self, mut next: NotificationCenterState) {
        if let PopoverContent::NotificationCenter(ref current) = self.content {
            if next.expanded_groups.is_empty() && !current.expanded_groups.is_empty() {
                let live_groups: std::collections::HashSet<String> = group_notification_items(&next.items)
                    .into_iter()
                    .map(|g| g.group_key)
                    .collect();
                next.expanded_groups = current
                    .expanded_groups
                    .iter()
                    .filter(|k| live_groups.contains(*k))
                    .cloned()
                    .collect();
            }
            self.locale = next.locale;
            self.content = PopoverContent::NotificationCenter(next);
            self.sync_notification_icons();
        }
    }

    /// Updates `self.locale` and synchronizes any open Control Center, Network Menu,
    /// Notification Center, About PC, or Volume HUD payload in-place.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => cc.locale = locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale = locale,
            PopoverContent::NotificationCenter(nc) => nc.locale = locale,
            PopoverContent::AboutPc(about) => about.locale = locale,
            PopoverContent::VolumeHud { locale: loc, .. } => *loc = locale,
            PopoverContent::DownloadsStack { is_zh, .. }
            | PopoverContent::WindowFan { is_zh, .. } => {
                *is_zh = matches!(locale, UiLocale::ZhCn);
            }
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
    }

    /// Sets the transparent outer shadow margin (in DIPs) wrapped around the popover card.
    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
    }

    /// Returns the logical `(width_dip, height_dip)` of the popover glass card itself.
    pub fn card_size_dip(&self) -> (f32, f32) {
        compute_popover_size_dip(&self.content)
    }

    /// Returns the exact logical `(width_dip, height_dip)` needed to host the current content.
    pub fn size_dip(&self) -> (f32, f32) {
        self.card_size_dip()
    }

    /// Returns the full host-window logical `(width_dip, height_dip)` including
    /// symmetric [`Self::shadow_margin_dip`] padding on every side.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (cw, ch) = self.card_size_dip();
        let m = self.shadow_margin_dip.max(0.0);
        (cw + 2.0 * m, ch + 2.0 * m)
    }

    /// Returns `true` when `(window_x_dip, window_y_dip)` in Popover-window DIPs falls inside
    /// the inner card bounds (excluding any transparent [`Self::shadow_margin_dip`] border).
    pub fn is_point_in_card_dip(&self, window_x_dip: f32, window_y_dip: f32) -> bool {
        if !window_x_dip.is_finite() || !window_y_dip.is_finite() {
            return false;
        }
        let (cw, ch) = self.card_size_dip();
        let m = self.shadow_margin_dip.max(0.0);
        let lx = window_x_dip - m;
        let ly = window_y_dip - m;
        lx >= 0.0 && lx <= cw && ly >= 0.0 && ly <= ch
    }

    /// Marks whether an active Control Center volume-slider pointer drag is locking all other controls.
    pub fn set_active_slider_drag(&mut self, active: bool) {
        self.active_slider_drag = active;
        if active {
            if self.active_slider_target.is_none() {
                self.active_slider_target = Some(ControlCenterSliderKind::Volume);
            }
        } else {
            self.active_slider_target = None;
        }
    }

    /// Returns the laid-out Control Center Volume slider rect `(x, y, w, h)` in window DIPs
    /// (offset by [`Self::shadow_margin_dip`]), or `None` when not showing Control Center or not laid out.
    pub fn volume_slider_rect_in_window_dip(&self) -> Option<(f32, f32, f32, f32)> {
        if !matches!(self.content, PopoverContent::ControlCenter(_)) {
            return None;
        }
        let (x, y, w, h) = self.volume_slider_card_rect_dip?;
        let m = self.shadow_margin_dip.max(0.0);
        Some((x + m, y + m, w, h))
    }

    /// Maps `window_x_dip` across the Control Center Volume slider track into `[0.0, 1.0]`.
    pub fn volume_scalar_from_window_x_dip(&self, window_x_dip: f32) -> Option<f32> {
        if !window_x_dip.is_finite() {
            return None;
        }
        let (rx, _ry, rw, _rh) = self.volume_slider_rect_in_window_dip()?;
        let thumb_size = 20.0_f32;
        let thumb_inset = 2.0_f32;
        let min_center = rx + thumb_inset + thumb_size * 0.5;
        let span = (rw - thumb_size - thumb_inset * 2.0).max(1.0);
        Some(((window_x_dip - min_center) / span).clamp(0.0, 1.0))
    }

    /// Returns the corner radius (in DIPs) for the current content.
    pub fn corner_radius_dip(&self) -> f32 {
        popover_corner_radius_dip(&self.content)
    }

    fn apply_volume_from_fraction(&mut self, fraction: f32) {
        let vol = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.volume_percent == vol && cc.is_muted == (vol == 0) {
                changed = false;
            } else {
                cc.volume_percent = vol;
                cc.is_muted = vol == 0;
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_volume_change {
            cb(vol);
        }
    }

    fn apply_brightness_from_fraction(&mut self, fraction: f32) {
        let pct = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.brightness_percent == Some(pct) {
                changed = false;
            } else {
                cc.brightness_percent = Some(pct);
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_brightness_change {
            cb(pct);
        }
    }

    pub(crate) fn reset_cc_sheet_state(&mut self, notify_callbacks: bool) {
        let had_sheet = self.active_floating_sheet.is_some();
        let had_pw = self.wifi_password_target_ssid.is_some();
        self.active_floating_sheet = None;
        self.sheet_render_kind = None;
        self.sheet_anim.snap_to(0.0);
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_row_gesture = None;
        self.cc_pull_preview = None;
        self.cc_copied_ip_flash = None;
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_callbacks {
            if had_pw && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
                cb(false);
            }
            if had_sheet && let Some(cb) = &self.callbacks.on_cc_sheet_changed {
                cb(None);
            }
        }
    }

    /// Returns `true` when Control Center currently has an inline Wi-Fi password input open.
    #[inline]
    pub fn is_wifi_password_open(&self) -> bool {
        self.wifi_password_target_ssid.is_some()
    }

    /// Opens an iOS-style morphing floating sheet (`Wired` / `Wifi` / `Bluetooth` / `Sound`)
    /// anchored from its Bento row rect with spring `response = 0.22s, zeta = 0.94`.
    pub fn open_cc_floating_sheet(&mut self, kind: ControlCenterSheetKind, tx: Option<&mut Tx>) {
        let origin = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.sheet_origin_rect_dip = origin;
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_pull_preview = None;
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        self.sheet_anim.retarget(1.0);
        if let Some(t) = tx {
            t.wake_after(Duration::from_millis(8));
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Switches directly between `[ 无线网络 | 有线网络 ]` inside the open network floating sheet
    /// or standalone MenuBar Network Switcher without closing or flickering.
    pub fn switch_cc_network_sheet(&mut self, kind: ControlCenterSheetKind) {
        if !matches!(
            kind,
            ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
        ) {
            return;
        }
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            let next_tab = match kind {
                ControlCenterSheetKind::Wired => NetworkMenuTab::Wired,
                ControlCenterSheetKind::Wifi => NetworkMenuTab::Wifi,
                _ => return,
            };
            let changed = net.active_tab != next_tab;
            net.active_tab = next_tab;
            if kind != ControlCenterSheetKind::Wifi {
                self.close_wifi_password(true);
            }
            if changed
                && let Some(cb) = &self.callbacks.on_cc_sheet_changed
            {
                cb(Some(kind));
            }
            return;
        }
        if let Some(origin) = self.cc_row_rects_dip.get(&kind).copied() {
            self.sheet_origin_rect_dip = origin;
        }
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Smoothly collapses the active iOS floating sheet back to the Control Center Bento grid.
    pub fn close_cc_floating_sheet(&mut self, tx: Option<&mut Tx>) {
        self.close_wifi_password(true);
        let prev = self.active_floating_sheet.take();
        self.sheet_push_up_dy = 0.0;
        self.cc_pull_preview = None;
        self.sheet_anim.retarget(0.0);
        if let Some(t) = tx {
            t.wake_after(Duration::from_millis(8));
        }
        if prev.is_some()
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(None);
        }
    }

    /// Immediately opens and settles a Control Center floating sheet (`pos = 1.0`, zero in-flight
    /// spring) for deterministic headless `--snap` exports and unit tests.
    pub fn snap_cc_floating_sheet_settled(&mut self, kind: ControlCenterSheetKind) {
        self.sheet_origin_rect_dip = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.sheet_anim.snap_to(1.0);
    }

    /// Opens the inline Wi-Fi password input drawer beneath `ssid`.
    pub fn open_wifi_password_for(
        &mut self,
        ssid: String,
        security_tag: String,
        cipher_tag: String,
        interface_guid_u128: u128,
        tx: Option<&mut Tx>,
    ) {
        self.wifi_password_target_ssid = Some(ssid);
        self.wifi_password_target_security = security_tag;
        self.wifi_password_target_cipher = cipher_tag;
        self.wifi_password_target_guid = interface_guid_u128;
        self.wifi_password_edit.clear();
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if let Some(t) = tx {
            t.focus("cc-wifi-password-input", true);
        }
        if let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
            cb(true);
        }
    }

    /// Pre-populates the inline Wi-Fi password drawer for deterministic `--snap` snapshots.
    pub fn snap_wifi_password_drawer_open(
        &mut self,
        ssid: impl Into<String>,
        security_tag: impl Into<String>,
        cipher_tag: impl Into<String>,
        sample_password: &str,
        error_hint: Option<String>,
    ) {
        self.wifi_password_target_ssid = Some(ssid.into());
        self.wifi_password_target_security = security_tag.into();
        self.wifi_password_target_cipher = cipher_tag.into();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit = TextEdit::new(sample_password);
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = error_hint;
    }

    /// Closes the inline Wi-Fi password input drawer and wipes its memory buffer cleanly.
    pub fn close_wifi_password(&mut self, notify_focus: bool) {
        let was_open = self.wifi_password_target_ssid.is_some();
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_focus
            && was_open
            && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed
        {
            cb(false);
        }
    }

    /// Submits the inline Wi-Fi password, immediately zeroizing temporary secret buffers.
    pub fn submit_wifi_password(&mut self) {
        let Some(ssid) = self.wifi_password_target_ssid.clone() else {
            return;
        };
        let mut pw_bytes = self.wifi_password_edit.text.as_bytes().to_vec();
        if pw_bytes.len() < 8
            && !self.wifi_password_target_security.eq_ignore_ascii_case("open")
        {
            pw_bytes.fill(0);
            self.wifi_password_error = Some(match self.locale {
                UiLocale::ZhCn => "无线密码长度至少为 8 位".to_string(),
                UiLocale::EnUs => "Wi-Fi password must be at least 8 characters".to_string(),
            });
            return;
        }
        let security = self.wifi_password_target_security.clone();
        let cipher = self.wifi_password_target_cipher.clone();
        let guid = self.wifi_password_target_guid;
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_connecting_ssid = Some(ssid.clone());
            inner.wifi_status_error = None;
        }
        if let Some(cb) = &self.callbacks.on_wifi_connect_password {
            cb(&ssid, &pw_bytes, &security, &cipher, guid);
        }
        pw_bytes.fill(0);
        self.close_wifi_password(true);
    }

    /// Handles `Escape` inside Control Center or MenuBar Network Switcher with strict layered priority:
    /// 1. If inline Wi-Fi password drawer is open -> close password drawer (returns `true`).
    /// 2. Else if a Control Center iOS floating sheet is open -> collapse floating sheet back to Bento grid (returns `true`).
    /// 3. Else -> returns `false` so caller dismisses the entire popover.
    pub fn handle_escape_key(&mut self, tx: Option<&mut Tx>) -> bool {
        if matches!(
            self.content,
            PopoverContent::ControlCenter(_) | PopoverContent::NetworkMenu(_)
        ) && self.wifi_password_target_ssid.is_some()
        {
            self.close_wifi_password(true);
            return true;
        }
        if matches!(self.content, PopoverContent::ControlCenter(_))
            && self.active_floating_sheet.is_some()
        {
            self.close_cc_floating_sheet(tx);
            return true;
        }
        false
    }

    pub(crate) fn trigger_wired_circle_toggle(&mut self, tx: Option<&mut Tx>) {
        let (if_index, target_enable) = match self.control_center_ref() {
            Some(inner) => {
                if let Some(primary) = inner
                    .ethernet_adapters
                    .iter()
                    .find(|a| a.connected)
                    .or_else(|| inner.ethernet_adapters.first())
                {
                    (primary.interface_index, !primary.admin_enabled)
                } else {
                    (0, !inner.ethernet_admin_enabled)
                }
            }
            None => return,
        };
        if let Some(cb) = &self.callbacks.on_toggle_wired {
            cb(if_index, target_enable);
        } else {
            // Standard-user or unit fallback without elevated toggle callback:
            // show admin hint inside the Wired view (never jump directly to Settings!).
            if let Some(inner) = self.control_center_mut() {
                let strings = inner.locale.strings();
                inner.wired_permission_hint = Some(strings.cc_wired_admin_hint.to_string());
            }
            if matches!(self.content, PopoverContent::NetworkMenu(_)) {
                self.switch_cc_network_sheet(ControlCenterSheetKind::Wired);
            } else {
                self.open_cc_floating_sheet(ControlCenterSheetKind::Wired, tx);
            }
        }
    }

    pub(crate) fn trigger_wifi_circle_toggle(&mut self) {
        let adapter_present = self
            .control_center_ref()
            .is_some_and(|inner| inner.wifi_adapter_present);
        if !adapter_present {
            // Desktop without physical WLAN adapter: damped press feedback only, zero jump/open.
            return;
        }
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_radio_on = !inner.wifi_radio_on;
            if !inner.wifi_radio_on {
                inner.wifi_connected = false;
                inner.wifi_signal_bars = None;
                inner.wifi_connecting_ssid = None;
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_wifi {
            cb();
        }
    }

    pub(crate) fn trigger_bluetooth_circle_toggle(&mut self) {
        let available = matches!(
            &self.content,
            PopoverContent::ControlCenter(inner) if inner.bluetooth_available
        );
        if !available {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut self.content {
            inner.bluetooth_enabled = !inner.bluetooth_enabled;
            if !inner.bluetooth_enabled {
                for dev in &mut inner.bluetooth_paired_devices {
                    dev.is_connected = false;
                    dev.is_connecting = false;
                }
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_bluetooth {
            cb();
        }
    }

    pub(crate) fn handle_cc_row_drag(
        &mut self,
        kind: ControlCenterSheetKind,
        start_zone: ControlCenterHitZone,
        d: &mut Drag,
        tx: &mut Tx,
    ) {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return;
        }
        match d.phase {
            Phase::Down => {
                if start_zone == ControlCenterHitZone::CircleToggleZone {
                    self.cc_pressed_circle = Some(kind);
                }
                self.cc_row_gesture = Some(CcRowGestureState {
                    target: kind,
                    start_zone,
                    moved_max: 0.0,
                    promoted_to_pull: false,
                    triggered_sheet: false,
                });
                self.cc_pull_preview = None;
            }
            Phase::Move => {
                let dist = d.dx.hypot(d.dy);
                let mut should_open = false;
                if let Some(ref mut g) = self.cc_row_gesture
                    && g.target == kind
                {
                    g.moved_max = g.moved_max.max(dist);
                    if d.dy > 0.0 {
                        if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP && !g.triggered_sheet {
                            g.promoted_to_pull = true;
                            g.triggered_sheet = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview = None;
                            should_open = true;
                        } else if d.dy > 1.5 {
                            g.promoted_to_pull = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview =
                                Some((kind, d.dy.clamp(0.0, CC_PULL_DOWN_OPEN_THRESHOLD_DIP)));
                        }
                    } else if g.moved_max >= CC_GESTURE_CLICK_SLOP_DIP {
                        self.cc_pressed_circle = None;
                    }
                }
                if should_open {
                    self.open_cc_floating_sheet(kind, Some(tx));
                }
            }
            Phase::Up => {
                self.cc_pressed_circle = None;
                self.cc_pull_preview = None;
                let gesture = self.cc_row_gesture.take();
                if d.cancelled() {
                    return;
                }
                let (zone, moved_max, promoted, triggered) = match gesture {
                    Some(g) if g.target == kind => (
                        g.start_zone,
                        g.moved_max.max(d.dx.hypot(d.dy)),
                        g.promoted_to_pull,
                        g.triggered_sheet,
                    ),
                    _ => (start_zone, d.dx.hypot(d.dy), false, false),
                };
                if triggered {
                    return;
                }
                if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP {
                    self.open_cc_floating_sheet(kind, Some(tx));
                    return;
                }
                if !promoted && moved_max < CC_GESTURE_CLICK_SLOP_DIP {
                    match zone {
                        ControlCenterHitZone::CircleToggleZone => match kind {
                            ControlCenterSheetKind::Wired => {
                                self.trigger_wired_circle_toggle(Some(tx));
                            }
                            ControlCenterSheetKind::Wifi => {
                                self.trigger_wifi_circle_toggle();
                            }
                            ControlCenterSheetKind::Bluetooth => {
                                self.trigger_bluetooth_circle_toggle();
                            }
                            ControlCenterSheetKind::Sound => {
                                if let PopoverContent::ControlCenter(inner) = &mut self.content {
                                    inner.is_muted = !inner.is_muted;
                                }
                                if let Some(cb) = &self.callbacks.on_toggle_mute {
                                    cb();
                                }
                            }
                        },
                        ControlCenterHitZone::OuterExpandZone => {
                            self.open_cc_floating_sheet(kind, Some(tx));
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn handle_cc_row_wheel(
        &mut self,
        kind: ControlCenterSheetKind,
        ev: WheelEvent,
        tx: &mut Tx,
    ) -> bool {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return false;
        }
        // Negative `WheelEvent::dy` = downward scroll/trackpad pull gesture.
        if ev.dy <= -8.0 {
            self.open_cc_floating_sheet(kind, Some(tx));
            return true;
        }
        false
    }
}

#[inline]
fn default_cc_sheet_origin_rect(kind: ControlCenterSheetKind) -> [f32; 4] {
    match kind {
        ControlCenterSheetKind::Wired => [14.0, 14.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Wifi => [14.0, 72.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Bluetooth => [14.0, 130.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Sound => [10.0, 258.0, 300.0, CC_FULL_CARD_HEIGHT_DIP],
    }
}

/// Estimates display text width in DIPs, accounting for fullwidth CJK ideographs (`~1.08 * font_px`)
/// vs proportional Latin/ASCII glyphs (`~0.62 * font_px`).
fn estimate_text_width_dip(s: &str, font_px: f32) -> f32 {
    s.chars()
        .map(|ch| {
            if u32::from(ch) >= 0x2E80 {
                font_px * 1.08
            } else {
                font_px * 0.62
            }
        })
        .sum()
}

/// Pure helper computing the exact `(width_dip, height_dip)` for any [`PopoverContent`] so
/// `shell-app` and `shell-compositor` size `PopoverWindow` and its `HostBackdrop` clip cleanly
/// with zero vertical clipping or slack.
pub fn compute_popover_size_dip(content: &PopoverContent) -> (f32, f32) {
    match content {
        PopoverContent::Menu { title, items } => {
            let mut max_text_w = 0.0_f32;
            if let Some(t) = title {
                max_text_w = max_text_w.max(estimate_text_width_dip(t, 12.0) + 28.0);
            }
            for item in items {
                match item {
                    PopoverMenuItem::Action {
                        label, shortcut, ..
                    } => {
                        let label_w = estimate_text_width_dip(label, POPOVER_MENU_FONT_SIZE_DIP);
                        let shortcut_w = shortcut.as_ref().map_or(0.0, |s| {
                            if !s.contains('+') && s.chars().count() <= 4 {
                                (s.chars().count() as f32) * (MENU_SHORTCUT_KEYCAP_W_DIP + 1.0)
                                    + 18.0
                            } else {
                                estimate_text_width_dip(s, POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP)
                                    + 26.0
                            }
                        });
                        // Left icon slot (20) + horizontal padding (POPOVER_MENU_PADDING_DIP*2 + row px*2 = 22) + gap (16)
                        max_text_w = max_text_w
                            .max(POPOVER_MENU_ICON_SLOT_WIDTH_DIP + 38.0 + label_w + shortcut_w);
                    }
                    PopoverMenuItem::Header(text) => {
                        max_text_w = max_text_w
                            .max(32.0 + estimate_text_width_dip(text, POPOVER_MENU_FONT_SIZE_DIP));
                    }
                    PopoverMenuItem::Separator => {}
                }
            }
            let width = max_text_w
                .ceil()
                .clamp(POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_MAX_WIDTH_DIP);

            let mut row_count = items.len();
            let mut height = POPOVER_MENU_PADDING_DIP * 2.0;
            if title.is_some() {
                height += POPOVER_MENU_TITLE_HEIGHT_DIP;
                row_count += 1;
            }
            for item in items {
                height += match item {
                    PopoverMenuItem::Action { .. } => POPOVER_MENU_ROW_HEIGHT_DIP,
                    PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
                    PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
                };
            }
            if row_count > 1 {
                height += (row_count - 1) as f32 * POPOVER_MENU_ITEM_GAP_DIP;
            }
            (width, height.max(40.0))
        }
        PopoverContent::ControlCenter(cc) => {
            let mut extra_h = 0.0_f32;
            // Row 2 always pairs Reduce Motion + Energy Saver symmetrically; only Night Shift adds an optional row.
            if cc.night_light_enabled.is_some() {
                extra_h += CC_TOGGLE_CARD_HEIGHT_DIP + CC_GAP_DIP;
            }
            if cc.brightness_percent.is_some() {
                extra_h += CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP;
            }
            extra_h += control_center_sound_outputs_extra_height_dip(cc);
            (
                CONTROL_CENTER_WIDTH_DIP,
                CONTROL_CENTER_TOTAL_HEIGHT_DIP + extra_h,
            )
        }
        PopoverContent::NetworkMenu(_) => (NETWORK_POPOVER_WIDTH_DIP, NETWORK_POPOVER_HEIGHT_DIP),
        PopoverContent::NotificationCenter(nc) => {
            let (list_h, _) = compute_notification_center_list_height_dip(nc);
            // Top/bottom padding (20) + header (34) + gap (10) + list/empty + gap (10) + sep (1) + gap (6) + footer (30)
            let height = CC_PAD_DIP * 2.0
                + NC_HEADER_HEIGHT_DIP
                + CC_GAP_DIP
                + list_h
                + CC_GAP_DIP
                + 1.0
                + 6.0
                + NC_FOOTER_HEIGHT_DIP;
            (NOTIFICATION_CENTER_WIDTH_DIP, height)
        }
        PopoverContent::AboutPc(_) => (ABOUT_PC_WIDTH_DIP, ABOUT_PC_HEIGHT_DIP),
        PopoverContent::Tooltip(label) => {
            let width = (estimate_text_width_dip(label, 12.0) + 22.0)
                .ceil()
                .clamp(48.0, 280.0);
            (width, 26.0)
        }
        PopoverContent::VolumeHud { .. } => (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
        PopoverContent::DownloadsStack { items, .. } => {
            let visible_rows = items.len().clamp(1, DOWNLOADS_STACK_MAX_ITEMS);
            let height = POPOVER_MENU_PADDING_DIP * 2.0
                + DOWNLOADS_STACK_HEADER_HEIGHT_DIP
                + POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP * 2.0
                + (visible_rows as f32) * DOWNLOADS_STACK_ROW_HEIGHT_DIP
                + DOWNLOADS_STACK_FOOTER_HEIGHT_DIP;
            (DOWNLOADS_STACK_POPOVER_WIDTH_DIP, height)
        }
        PopoverContent::WindowFan { windows, .. } => {
            let count = windows.len().clamp(1, WINDOW_FAN_MAX_CARDS);
            let card_w = compute_window_fan_card_width_dip(count);
            let width = WINDOW_FAN_PADDING_DIP * 2.0
                + (count as f32) * card_w
                + (count.saturating_sub(1) as f32) * WINDOW_FAN_CARD_GAP_DIP;
            let height = WINDOW_FAN_PADDING_DIP * 2.0
                + WINDOW_FAN_HEADER_HEIGHT_DIP
                + WINDOW_FAN_HEADER_GAP_DIP
                + WINDOW_FAN_CARD_HEIGHT_DIP;
            (width, height)
        }
    }
}

/// Pure hit-testing helper for [`PopoverContent::WindowFan`] card geometry (in inner card-local DIPs).
pub fn hit_test_window_fan_card_at(
    content: &PopoverContent,
    x_dip: f32,
    y_dip: f32,
) -> Option<WindowFanCardHit> {
    let PopoverContent::WindowFan { windows, .. } = content else {
        return None;
    };
    let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
    if visible.is_empty() {
        return None;
    }
    let card_w = compute_window_fan_card_width_dip(visible.len());
    let card_y0 = WINDOW_FAN_PADDING_DIP + WINDOW_FAN_HEADER_HEIGHT_DIP + WINDOW_FAN_HEADER_GAP_DIP;
    let card_y1 = card_y0 + WINDOW_FAN_CARD_HEIGHT_DIP;
    if y_dip < card_y0 || y_dip > card_y1 {
        return None;
    }
    for (idx, card) in visible.iter().enumerate() {
        let card_x0 =
            WINDOW_FAN_PADDING_DIP + (idx as f32) * (card_w + WINDOW_FAN_CARD_GAP_DIP);
        let card_x1 = card_x0 + card_w;
        if x_dip >= card_x0 && x_dip <= card_x1 {
            return Some(WindowFanCardHit {
                index: idx,
                hwnd: card.hwnd,
                is_active: card.is_active,
                is_minimized: card.is_minimized,
                rect_dip: [card_x0, card_y0, card_w, WINDOW_FAN_CARD_HEIGHT_DIP],
            });
        }
    }
    None
}

/// Pure hit-testing helper for Press-Drag-Release over a [`PopoverContent::Menu`] surface.
/// Returns `Some(MenuItemHit)` when `(x_dip, y_dip)` falls over an [`PopoverMenuItem::Action`] row
/// (including disabled rows, with `enabled: false` so callers can ignore clicks cleanly).
pub fn hit_test_menu_item_at(
    content: &PopoverContent,
    x_dip: f32,
    y_dip: f32,
    option_alt_held: bool,
) -> Option<MenuItemHit> {
    let PopoverContent::Menu { title, items } = content else {
        return None;
    };
    let (menu_w, _) = compute_popover_size_dip(content);
    let inner_x0 = POPOVER_MENU_PADDING_DIP;
    let inner_x1 = (menu_w - POPOVER_MENU_PADDING_DIP).max(inner_x0);
    if x_dip < inner_x0 || x_dip > inner_x1 {
        return None;
    }

    let mut cur_y = POPOVER_MENU_PADDING_DIP;
    if title.is_some() {
        cur_y += POPOVER_MENU_TITLE_HEIGHT_DIP + POPOVER_MENU_ITEM_GAP_DIP;
    }

    for (idx, item) in items.iter().enumerate() {
        let row_h = match item {
            PopoverMenuItem::Action { .. } => POPOVER_MENU_ROW_HEIGHT_DIP,
            PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
            PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
        };
        if y_dip >= cur_y
            && y_dip <= cur_y + row_h
            && let PopoverMenuItem::Action { enabled, .. } = item
        {
            let id = item
                .effective_id(option_alt_held)
                .unwrap_or_default()
                .to_string();
            let destructive = item.effective_destructive(option_alt_held);
            return Some(MenuItemHit {
                index: idx,
                id,
                enabled: *enabled,
                destructive,
                rect_dip: [inner_x0, cur_y, inner_x1 - inner_x0, row_h],
            });
        }
        cur_y += row_h + POPOVER_MENU_ITEM_GAP_DIP;
    }
    None
}

/// Frame poll hook for `PopoverState` driving menu click confirmation flashes,
/// Control Center iOS floating sheet morph springs (`SPRING_CC_FLOATING_SHEET`), and
/// copied-IP toast expiry while emitting zero idle wakeups otherwise.
pub fn popover_poll(s: &mut PopoverState, now: f64, tx: &mut rune::Tx) -> bool {
    let prev_now = s.clock_now;
    let dt = if prev_now > 0.0 && now > prev_now {
        (now - prev_now).clamp(1.0 / 240.0, 0.05) as f32
    } else {
        1.0 / 60.0
    };

    let prev_phase = s.confirm_flash.as_ref().map(|f| f.phase);
    let flash_active = s.advance_confirm_flash(now);
    let next_phase = s.confirm_flash.as_ref().map(|f| f.phase);
    let mut needs_rebuild = prev_phase != next_phase;

    // Advance Control Center iOS floating sheet morph spring (`0.22s, zeta = 0.94`, or
    // `<= 80ms` critically damped opacity fade under Reduce Motion).
    let mut sheet_active = false;
    if !s.sheet_anim.settled {
        let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
        let sheet_spring = if motion_profile.reduce_motion {
            motion_profile.opacity_spring(SPRING_CC_FLOATING_SHEET)
        } else {
            SPRING_CC_FLOATING_SHEET
        };
        if sheet_spring == Spring::NONE {
            s.sheet_anim.snap_to(s.sheet_anim.target);
        } else {
            s.sheet_anim.step(sheet_spring, dt);
        }
        needs_rebuild = true;
        if s.sheet_anim.settled && s.sheet_anim.target <= 0.0 {
            s.sheet_render_kind = None;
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

    if flash_active || sheet_active {
        tx.wake_at(now + 1.0 / 120.0);
        if !needs_rebuild {
            tx.live_only();
        }
    }
    needs_rebuild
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
    let body = match &s.content {
        PopoverContent::Menu { title, items } => menu_body(
            title.as_deref(),
            items,
            dark,
            flash,
            s.option_alt_held,
            s.hovered_menu_index,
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
            dark,
            s.reduce_transparency,
            motion_profile,
        ),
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
            is_zh,
        } => downloads_stack_body(
            folder_title,
            folder_path,
            items,
            error_or_empty_hint.as_deref(),
            *is_zh,
            dark,
        ),
        PopoverContent::WindowFan {
            app_id,
            app_name,
            windows,
            is_zh,
        } => window_fan_body(
            app_id,
            app_name,
            windows,
            &s.window_fan_thumbs,
            &s.window_fan_icons,
            *is_zh,
            dark,
        ),
    };

    let is_panel = matches!(
        s.content,
        PopoverContent::ControlCenter(_)
            | PopoverContent::NetworkMenu(_)
            | PopoverContent::NotificationCenter(_)
            | PopoverContent::AboutPc(_)
    );
    let enter_spring = if s.hover_switch_instant {
        TRANSITION_MENU_HOVER_SWITCH
    } else if is_panel {
        SPRING_PANEL_POP
    } else {
        TRANSITION_MENU_OPEN
    };
    let scale_spring = motion_profile.spring_or_instant(enter_spring);
    let opacity_spring = motion_profile.opacity_spring(enter_spring);
    let content_open_anim =
        popover_content_open_anim(is_panel, s.hover_switch_instant, s.reduce_motion);

    let clip_body = col()
        .key("popover-card-clip")
        .w_full()
        .h_full()
        .radius(radius)
        .clip_rounded(radius)
        .child(body);
    let clip_body = if s.confirm_flash.is_some() {
        clip_body.live_opacity(&s.content_opacity)
    } else {
        clip_body.live_opacity(s.content_opacity.smooth_with(content_open_anim))
    };

    let glass_variant = if matches!(s.content, PopoverContent::VolumeHud { .. }) {
        GlassMaterialVariant::Clear
    } else {
        GlassMaterialVariant::Regular
    };
    let margin = s.shadow_margin_dip.max(0.0);
    let mut card_shell = apply_glass_surface(
        col()
            .key(format!("popover-card-{}", s.open_generation))
            .radius(radius),
        glass_variant,
        dark,
        s.reduce_transparency,
    );
    card_shell = if margin > 0.0 {
        let (cw, ch) = s.card_size_dip();
        let elevation = if is_panel {
            FloatingElevation::Panel
        } else {
            FloatingElevation::Popover
        };
        apply_floating_elevation_shadow(card_shell.size(cw, ch), elevation, dark)
    } else {
        card_shell.w_full().h_full()
    };

    let mut card = apply_popover_dual_hairline_bezel_with_accessibility(
        card_shell,
        scale,
        dark,
        s.reduce_transparency,
    )
        .origin(0.5, 0.0)
        .live_scale(s.enter_scale.smooth(scale_spring))
        .on_mount(|state: &mut PopoverState, _tx: &mut Tx| {
            if state.is_open && state.confirm_flash.is_none() {
                state.enter_scale.set(1.0);
                state.enter_opacity.set(1.0);
                state.content_opacity.set(1.0);
            }
        })
        .child(clip_body);

    card = if s.confirm_flash.is_some() {
        card.live_opacity(&s.enter_opacity)
    } else {
        card.live_opacity(s.enter_opacity.smooth(opacity_spring))
    };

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
            .child(card);
        root.padding(outer_pad).child(shadow_clip)
    } else {
        root.child(card)
    }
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

fn window_fan_body(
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
    let primary = fg_primary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let card_bg = popover_card_fill(dark);
    let card_border = popover_card_border(dark);
    let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
    let card_w = compute_window_fan_card_width_dip(visible.len());
    let thumb_w = (card_w - WINDOW_FAN_CARD_PAD_DIP * 2.0).max(40.0);

    let header = row()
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
            text(locale.format_window_count(windows.len()))
                .key("window-fan-count")
                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                .color(muted),
        );

    let mut cards_row = row()
        .key("window-fan-cards")
        .w_full()
        .h(WINDOW_FAN_CARD_HEIGHT_DIP)
        .gap(WINDOW_FAN_CARD_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    for (idx, card) in visible.iter().enumerate() {
        let hwnd = card.hwnd;
        let is_minimized = card.is_minimized;
        let is_active = card.is_active;
        let title_label = if card.title.trim().is_empty() {
            strings.window_fan_untitled
        } else {
            card.title.as_str()
        };

        // Preview surface: downscaled thumbnail if available, else clean macOS window chrome + app icon fallback.
        let mut preview_well = el()
            .key(format!("window-fan-thumb-{idx}"))
            .size(thumb_w, WINDOW_FAN_THUMB_HEIGHT_DIP)
            .radius(WINDOW_FAN_THUMB_RADIUS_DIP)
            .clip_rounded(WINDOW_FAN_THUMB_RADIUS_DIP)
            .fill(if dark {
                srgb_rgba(14, 16, 22, 0.72)
            } else {
                srgb_rgba(235, 238, 244, 0.85)
            })
            .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.35 }));

        if let Some(thumb_px) = thumbs.get(&hwnd) {
            let img = el()
                .key(format!("window-fan-thumb-img-{idx}"))
                .w_full()
                .h_full()
                .pixels_fit(thumb_px, SurfaceFit::Fit)
                .surface_anchor(Align::Center, Align::Center)
                .opacity(if is_minimized { 0.72 } else { 1.0 });
            preview_well = preview_well.child(img);
        } else {
            let fallback_icon = if let Some(icon_px) = icons.get(&hwnd) {
                el().key(format!("window-fan-fallback-icon-{idx}"))
                    .size(40.0, 40.0)
                    .pixels_fit(icon_px, SurfaceFit::Fit)
                    .surface_anchor(Align::Center, Align::Center)
            } else {
                let (top, bottom) = fallback_tile_gradient(app_id);
                let letter = fallback_monogram(app_name, app_id);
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
                    .absolute(thumb_w - 42.0, 5.0)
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
            let badge_w = if is_zh { 48.0 } else { 56.0 };
            preview_well = preview_well.child(
                row()
                    .key(format!("window-fan-badge-min-{idx}"))
                    .absolute((thumb_w - badge_w - 5.0).max(4.0), 5.0)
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
                    .color(if is_minimized { muted } else { primary }),
            );

        let border_color = if is_active {
            accent_blue().alpha(0.88)
        } else {
            card_border
        };
        let border_w = if is_active { 1.5 } else { 1.0 };

        let card_el = col()
            .key(format!("window-fan-card-{idx}"))
            .role("button")
            .label(title_label.to_string())
            .size(card_w, WINDOW_FAN_CARD_HEIGHT_DIP)
            .padding(WINDOW_FAN_CARD_PAD_DIP)
            .gap(6.0)
            .radius(WINDOW_FAN_CARD_RADIUS_DIP)
            .continuous_corners()
            .fill(if is_active {
                popover_card_active_fill(dark)
            } else {
                card_bg
            })
            .border(border_w, border_color)
            .hover(hover_bg)
            .hit()
            .on_press(move |state: &mut PopoverState| {
                state.emit_window_fan_select(hwnd, is_minimized);
            })
            .child(preview_well)
            .child(title_row);

        cards_row = cards_row.child(card_el);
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

fn downloads_stack_body(
    folder_title: &str,
    folder_path: &str,
    items: &[DownloadsStackItem],
    error_or_empty_hint: Option<&str>,
    is_zh: bool,
    dark: bool,
) -> El {
    let locale = if is_zh { UiLocale::ZhCn } else { UiLocale::EnUs };
    let strings = locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let disabled_fg = fg_disabled(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let folder_tint = srgb_rgba(90, 200, 250, 0.96);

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
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    // 1. Header row (folder title + optional item count badge).
    let mut header = row()
        .key("downloads-stack-header")
        .w_full()
        .h(DOWNLOADS_STACK_HEADER_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .child(icon(&STACK_FOLDER_ICON, 14.0).color(folder_tint))
        .child(
            text(title_label)
                .key("downloads-stack-title")
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(12.5, 650.0))
                .color(primary),
        );
    if !visible_items.is_empty() {
        header = header.child(
            text(visible_items.len().to_string())
                .key("downloads-stack-count")
                .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                .color(muted),
        );
    }
    list = list.child(header).child(
        row()
            .key("downloads-stack-sep-top")
            .w_full()
            .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
            .px(6.0)
            .center_y()
            .child(el().w_full().h(1.0).fill(sep_color)),
    );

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
                        .color(disabled_fg),
                ),
        );
    } else {
        for (idx, item) in visible_items.iter().enumerate() {
            let action_id = format!("{DOWNLOADS_STACK_OPEN_ITEM_PREFIX}{}", item.full_path);
            let glyph = if item.is_dir {
                &STACK_FOLDER_ICON
            } else {
                &STACK_FILE_ICON
            };
            let glyph_color = if item.is_dir { folder_tint } else { secondary };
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
                .hover(hover_bg)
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
                        .color(primary)
                        .motion(Spring::NONE),
                );
            if !item.relative_time.is_empty() {
                item_row = item_row.child(
                    text(item.relative_time.as_str())
                        .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                        .color(muted)
                        .motion(Spring::NONE),
                );
            }
            list = list.child(item_row);
        }
    }

    // 3. Trailing separator + "Open in Explorer" footer button.
    let open_folder_action = format!("{DOWNLOADS_STACK_OPEN_FOLDER_PREFIX}{folder_path}");
    list = list
        .child(
            row()
                .key("downloads-stack-sep-bottom")
                .w_full()
                .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
                .px(6.0)
                .center_y()
                .child(el().w_full().h(1.0).fill(sep_color)),
        )
        .child(
            row()
                .key("downloads-stack-open-explorer")
                .role("menuitem")
                .label(strings.menu_open_in_explorer)
                .w_full()
                .h(DOWNLOADS_STACK_FOOTER_HEIGHT_DIP)
                .px(8.0)
                .gap(7.0)
                .center_y()
                .radius(POPOVER_MENU_ROW_RADIUS_DIP)
                .continuous_corners()
                .motion(Spring::NONE)
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    state.emit_downloads_stack_action(&open_folder_action);
                })
                .child(icon(&STACK_EXPLORER_ICON, 13.5).color(secondary))
                .child(
                    text(strings.menu_open_in_explorer)
                        .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, 560.0))
                        .color(primary)
                        .motion(Spring::NONE),
                )
                .child(spacer()),
        );

    list
}

/// Renders a macOS 27 fixed-cell monospace keycap shortcut grid (`T3-P1-14`).
///
/// Pure macOS modifier/glyph shortcuts (e.g. `⇧⌘V`, `⌘Q`) use exact `12×16` cells with `1pt` gap
/// (`13pt` Medium `510`). Multi-character Windows `+`-delimited combos (e.g. `Alt+F4`,
/// `Ctrl+Shift+Esc`) render in aligned `16pt`-tall tabular keycap cells without glyph overlap.
fn render_menu_shortcut_grid(shortcut: &str, color: Color) -> El {
    let mut grid = row().key("menu-shortcut-grid").gap(1.0).center_y();
    let is_macos_glyph_seq = !shortcut.contains('+') && shortcut.chars().count() <= 4;
    if is_macos_glyph_seq {
        let style = TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_MEDIUM)
            .features("'tnum' 1");
        for ch in shortcut.chars() {
            grid = grid.child(
                el().size(MENU_SHORTCUT_KEYCAP_W_DIP, MENU_SHORTCUT_KEYCAP_H_DIP)
                    .center()
                    .child(text(ch.to_string()).font(style).color(color).motion(Spring::NONE)),
            );
        }
    } else {
        let mut win_grid = row().key("menu-shortcut-grid").gap(0.0).center_y();
        let style = TextStyle::new(POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, FONT_WEIGHT_MEDIUM)
            .features("'tnum' 1");
        for (tok_idx, token) in shortcut.split('+').enumerate() {
            if tok_idx > 0 {
                win_grid = win_grid.child(
                    el().size(6.0, MENU_SHORTCUT_KEYCAP_H_DIP)
                        .center()
                        .child(
                            text("+")
                                .font(style)
                                .color(color.alpha(color.a * 0.72))
                                .motion(Spring::NONE),
                        ),
                );
            }
            let cell = if token.chars().count() <= 1 {
                el().size(MENU_SHORTCUT_KEYCAP_W_DIP, MENU_SHORTCUT_KEYCAP_H_DIP)
                    .center()
            } else {
                el().min_w(MENU_SHORTCUT_KEYCAP_W_DIP)
                    .h(MENU_SHORTCUT_KEYCAP_H_DIP)
                    .px(0.5)
                    .center()
            };
            win_grid = win_grid.child(
                cell.child(text(token).font(style).color(color).motion(Spring::NONE)),
            );
        }
        return win_grid;
    }
    grid
}

fn menu_body(
    title: Option<&str>,
    items: &[PopoverMenuItem],
    dark: bool,
    flash: Option<(&str, MenuConfirmFlashPhase)>,
    option_alt_held: bool,
    hovered_menu_index: Option<usize>,
) -> El {
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let shortcut_fg = popover_shortcut_fg(dark);
    let disabled_fg = fg_disabled(dark);
    let hover_key_blue = menu_hover_key_blue();
    let sep_color = popover_separator(dark);

    let mut list = col()
        .key("popover-menu-list")
        .w_full()
        .h_full()
        .padding(POPOVER_MENU_PADDING_DIP)
        .gap(POPOVER_MENU_ITEM_GAP_DIP)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

    if let Some(title_text) = title {
        list = list.child(
            row()
                .key("popover-menu-title")
                .w_full()
                .h(POPOVER_MENU_TITLE_HEIGHT_DIP)
                .px(8.0)
                .center_y()
                .child(
                    text(title_text)
                        .font(TextStyle::new(POPOVER_MENU_FONT_SIZE_DIP, FONT_WEIGHT_BOLD))
                        .color(secondary),
                ),
        );
    }

    for (idx, item) in items.iter().enumerate() {
        match item {
            PopoverMenuItem::Header(header) => {
                list = list.child(
                    row()
                        .key(format!("popover-header-{idx}"))
                        .w_full()
                        .h(POPOVER_MENU_HEADER_HEIGHT_DIP)
                        .px(8.0)
                        .center_y()
                        .child(
                            text(header.as_str())
                                .font(TextStyle::new(
                                    POPOVER_MENU_FONT_SIZE_DIP,
                                    FONT_WEIGHT_BOLD,
                                ))
                                .color(secondary),
                        ),
                );
            }
            PopoverMenuItem::Separator => {
                list = list.child(
                    row()
                        .key(format!("popover-sep-{idx}"))
                        .w_full()
                        .h(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP)
                        .px(MENU_SEPARATOR_INSET_X_DIP)
                        .center_y()
                        .child(el().w_full().h(1.0).fill(sep_color)),
                );
            }
            PopoverMenuItem::Action {
                id,
                label,
                shortcut,
                checked,
                destructive,
                enabled,
                alt_id,
                alt_label,
                alt_destructive,
            } => {
                let effective_id = if option_alt_held {
                    alt_id.as_deref().unwrap_or(id.as_str())
                } else {
                    id.as_str()
                };
                let effective_label = if option_alt_held {
                    alt_label.as_deref().unwrap_or(label.as_str())
                } else {
                    label.as_str()
                };
                let effective_destructive = if option_alt_held {
                    alt_destructive.unwrap_or(*destructive)
                } else {
                    *destructive
                };

                let flash_match = flash
                    .filter(|(fid, _)| *fid == effective_id || *fid == id.as_str())
                    .map(|(_, p)| p);
                let drag_hovered = *enabled && flash.is_none() && hovered_menu_index == Some(idx);
                let row_highlighted = matches!(
                    flash_match,
                    Some(MenuConfirmFlashPhase::On | MenuConfirmFlashPhase::FadeOut)
                ) || drag_hovered;
                let row_fill = if row_highlighted {
                    hover_key_blue
                } else {
                    Color::TRANSPARENT
                };

                let ink = if !enabled {
                    disabled_fg
                } else if row_highlighted {
                    Color::WHITE
                } else if effective_destructive {
                    destructive_red_for(dark)
                } else {
                    primary
                };
                let shortcut_ink = if !enabled {
                    disabled_fg
                } else if row_highlighted {
                    Color::WHITE.alpha(0.92)
                } else {
                    shortcut_fg
                };

                let safe_key_id = id.replace('/', "_");
                let mut item_row = row()
                    .key(format!("popover-item-{safe_key_id}"))
                    .role("menuitem")
                    .label(effective_label.to_string())
                    .w_full()
                    .h(POPOVER_MENU_ROW_HEIGHT_DIP)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(POPOVER_MENU_ROW_RADIUS_DIP)
                    .continuous_corners()
                    .motion(Spring::NONE)
                    .fill(row_fill);

                if *enabled && flash.is_none() {
                    let action_id = effective_id.to_string();
                    item_row = item_row
                        .hit()
                        .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                            if hovered {
                                if state.hovered_menu_index != Some(idx) {
                                    state.hovered_menu_index = Some(idx);
                                    tx.instant();
                                }
                            } else if state.hovered_menu_index == Some(idx) {
                                state.hovered_menu_index = None;
                                tx.instant();
                            }
                        })
                        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                            state.begin_menu_confirm_flash(action_id.clone());
                            tx.wake_after(Duration::from_millis(8));
                        });
                }

                // Always reserve the fixed 20.0 DIP left status/icon slot for clean macOS column alignment.
                let check_slot = el()
                    .w(POPOVER_MENU_ICON_SLOT_WIDTH_DIP)
                    .h(14.0)
                    .center()
                    .children(checked.then(|| {
                        icon(&MacIcon::CHECKMARK, 12.0)
                            .color(ink)
                            .motion(Spring::NONE)
                    }));
                item_row = item_row.child(check_slot);

                item_row = item_row.child(
                    text(effective_label)
                        .font(TextStyle::new(
                            POPOVER_MENU_FONT_SIZE_DIP,
                            if effective_destructive { 540.0 } else { FONT_WEIGHT_MEDIUM },
                        ))
                        .color(ink)
                        .motion(Spring::NONE)
                        .truncate()
                        .shrink(),
                );

                item_row = item_row.child(spacer());

                if let Some(sc) = shortcut {
                    item_row = item_row.child(render_menu_shortcut_grid(sc.as_str(), shortcut_ink));
                }

                list = list.child(item_row);
            }
        }
    }

    let _ = muted;
    list
}

#[allow(clippy::too_many_arguments)]
fn build_cc_slider_thumb(
    key: &'static str,
    center_x: f32,
    track_w: f32,
    track_h: f32,
    is_dragging: bool,
    thumb_color: Color,
    dark: bool,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let thumb_motion = if reduce_motion {
        Spring::NONE
    } else {
        Spring::new(0.16, 0.0)
    };
    if is_dragging {
        let w = CC_SLIDER_LENS_W_DIP;
        let h = CC_SLIDER_LENS_H_DIP;
        let x = (center_x - w * 0.5).clamp(-2.0, (track_w - w + 2.0).max(-2.0));
        let y = (track_h - h) * 0.5;
        if reduce_transparency {
            let rim = if dark {
                Color::BLACK.alpha(0.38)
            } else {
                Color::BLACK.alpha(0.28)
            };
            return el()
                .key(key)
                .absolute(x, y)
                .size(w, h)
                .motion(thumb_motion)
                .radius(h * 0.5)
                .continuous_corners()
                .fill(thumb_color)
                .border(1.0, rim)
                .box_shadow(Shadow::core_animation(
                    0.0,
                    2.0,
                    6.0,
                    Color::BLACK.alpha(0.32),
                ));
        }
        let lens_theme = MacTheme {
            dark,
            reduce_transparency,
            reduce_motion,
            backdrop_mode: GlassBackdropMode::InWindowBlur,
            ..MacTheme::default()
        };
        apply_magnify_lens(
            el().key(key).absolute(x, y).size(w, h).motion(thumb_motion),
            &lens_theme,
            CAPSULE_RADIUS_DIP,
            1.0,
            true,
        )
    } else {
        let w = CC_SLIDER_THUMB_REST_W_DIP;
        let h = CC_SLIDER_THUMB_REST_H_DIP;
        let x = (center_x - w * 0.5).clamp(2.0, (track_w - w - 2.0).max(2.0));
        let y = (track_h - h) * 0.5;
        let border_color = if reduce_transparency {
            if dark {
                Color::BLACK.alpha(0.35)
            } else {
                Color::BLACK.alpha(0.24)
            }
        } else {
            Color::BLACK.alpha(0.10)
        };
        el().key(key)
            .absolute(x, y)
            .size(w, h)
            .motion(thumb_motion)
            .radius(h * 0.5)
            .continuous_corners()
            .fill(thumb_color)
            .border(0.5, border_color)
            .box_shadow(Shadow::core_animation(
                0.0,
                1.0,
                3.0,
                Color::BLACK.alpha(0.30),
            ))
    }
}

fn control_center_body(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    scale: f32,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let lock_other_controls = s.active_slider_drag;
    let active_slider_target = s.active_slider_target;
    let sheet_open = s.active_floating_sheet.is_some();
    let sheet_progress = s.sheet_anim.pos.clamp(0.0, 1.05);
    let sheet_visible = s.sheet_render_kind.is_some() && (sheet_open || sheet_progress > 0.002);

    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_active_bg = popover_card_active_fill_accessible(dark, reduce_transparency);
    let hover_bg = popover_hover_fill(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let reduce_motion = motion_profile.reduce_motion;
    let (press_down_anim, press_up_anim) = glass_press_motion_pair(motion_profile);
    let pill_press = cc_pill_press_energize_fill(dark, reduce_transparency);

    // =========================================================================
    // Row 1 — Pixel-Symmetric 2-Column Bento Grid (`height = 178 DIP`, `gap = 8 DIP`)
    // Left: 3 independent connectivity capsules (`有线网络`, `无线网络`, `蓝牙`)
    // Right: 3 independent stacked tiles (`自动隐藏`, `桌面图标`, `勿扰模式`)
    // =========================================================================
    let build_connectivity_row = |kind: ControlCenterSheetKind,
                                  row_key: &'static str,
                                  circle_key: &'static str,
                                  outer_key: &'static str,
                                  title: &'static str,
                                  subtitle: String,
                                  active: bool,
                                  circle_dimmed: bool,
                                  glyph: &'static Icon|
     -> El {
        let circle_hovered =
            s.cc_hovered_circle == Some(kind) && !sheet_open && !lock_other_controls;
        let outer_hovered = s.cc_hovered_outer == Some(kind)
            && s.cc_hovered_circle != Some(kind)
            && !sheet_open
            && !lock_other_controls;
        let circle_pressed = s.cc_pressed_circle == Some(kind) && !sheet_open;
        let pull_dy = s
            .cc_pull_preview
            .filter(|(k, _)| *k == kind)
            .map(|(_, dy)| dy)
            .unwrap_or(0.0);
        let pull_frac = (pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

        // CircleToggleZone (`32×32 DIP`): independent hover glow + critically damped press rebound.
        let circle_base_fill = if active {
            if circle_hovered {
                medallion_blue.mix(Color::WHITE, 0.16)
            } else {
                medallion_blue
            }
        } else if circle_hovered {
            if dark {
                Color::WHITE.alpha(0.24)
            } else {
                srgb_rgba(0, 0, 0, 0.16)
            }
        } else {
            medallion_off
        };
        let circle_border = if circle_hovered {
            if dark {
                Color::WHITE.alpha(0.42)
            } else {
                srgb_rgba(0, 0, 0, 0.22)
            }
        } else if active {
            Color::WHITE.alpha(0.16)
        } else {
            Color::WHITE.alpha(if dark { 0.08 } else { 0.12 })
        };
        let circle_scale = if circle_pressed && !reduce_motion {
            CC_CIRCLE_PRESS_SCALE
        } else {
            1.0
        };
        let circle_spring = if reduce_motion {
            Spring::NONE
        } else {
            SPRING_CC_CIRCLE_PRESS
        };

        let circle_disc = el()
            .key(circle_key)
            .role("button")
            .label(title)
            .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
            .radius(CC_CONNECTIVITY_CIRCLE_SIZE_DIP * 0.5)
            .fill(circle_base_fill)
            .border(1.0, circle_border)
            .opacity(if circle_dimmed { 0.52 } else { 1.0 })
            .scale(circle_scale)
            .motion(circle_spring)
            .hit()
            .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                if hovered {
                    if state.cc_hovered_circle != Some(kind) {
                        state.cc_hovered_circle = Some(kind);
                        tx.instant();
                    }
                } else if state.cc_hovered_circle == Some(kind) {
                    state.cc_hovered_circle = None;
                    tx.instant();
                }
            })
            .on_drag(move |state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
                state.handle_cc_row_drag(kind, ControlCenterHitZone::CircleToggleZone, d, tx);
            });

        let circle_wrap = el()
            .key(format!("{circle_key}-wrap"))
            .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
            .child(circle_disc)
            .child(
                el().key(format!("{circle_key}-icon"))
                    .absolute(0.0, 0.0)
                    .size(CC_CONNECTIVITY_CIRCLE_SIZE_DIP, CC_CONNECTIVITY_CIRCLE_SIZE_DIP)
                    .center()
                    .inert()
                    .opacity(if circle_dimmed { 0.65 } else { 1.0 })
                    .child(icon(glyph, 15.0).motion(Spring::NONE).color(if active {
                        Color::WHITE.alpha(0.98)
                    } else {
                        secondary
                    })),
            );

        // OuterExpandZone: title + subtitle + subtle pull-down chevron indicator on hover.
        let mut outer_col = row()
            .key(outer_key)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .gap(4.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.5)
                    .child(
                        text(title)
                            .font(TextStyle::new(12.2, 620.0))
                            .color(primary)
                            .truncate(),
                    )
                    .child(
                        text(subtitle)
                            .key(format!("{row_key}-subtitle"))
                            .font(TextStyle::new(10.2, 470.0))
                            .color(muted)
                            .truncate(),
                    ),
            );
        if outer_hovered || pull_frac > 0.05 {
            outer_col = outer_col.child(
                icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                    .key(format!("{row_key}-chevron"))
                    .motion(Spring::NONE)
                    .color(muted.alpha(0.75 + 0.20 * pull_frac)),
            );
        }

        let row_bg = if pull_frac > 0.02 {
            if dark {
                Color::WHITE.alpha(0.11 + 0.07 * pull_frac)
            } else {
                srgb_rgba(0, 0, 0, 0.07 + 0.05 * pull_frac)
            }
        } else if outer_hovered {
            hover_bg
        } else {
            Color::TRANSPARENT
        };
        let pull_scale = if reduce_motion {
            1.0
        } else {
            1.0 + 0.03 * pull_frac
        };

        row()
            .key(row_key)
            .role("group")
            .label(title)
            .w_full()
            .h(CC_CONNECTIVITY_ROW_HEIGHT_DIP)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(CC_CONNECTIVITY_ROW_RADIUS_DIP)
            .continuous_corners()
            .fill(row_bg)
            .scale(pull_scale)
            .offset(0.0, if reduce_motion { 0.0 } else { pull_dy * 0.25 })
            .motion(if reduce_motion {
                Spring::NONE
            } else {
                Spring::new(0.12, 0.0)
            })
            .on_layout(move |state: &mut PopoverState, rect: [f32; 4]| {
                if rect[2] > 0.5 && rect[3] > 0.5 {
                    let m = state.shadow_margin_dip.max(0.0);
                    state
                        .cc_row_rects_dip
                        .insert(kind, [rect[0] - m, rect[1] - m, rect[2], rect[3]]);
                }
            })
            .hit()
            .on_hover_change(move |state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
                if hovered {
                    if state.cc_hovered_outer != Some(kind) {
                        state.cc_hovered_outer = Some(kind);
                        tx.instant();
                    }
                } else if state.cc_hovered_outer == Some(kind) {
                    state.cc_hovered_outer = None;
                    tx.instant();
                }
            })
            .on_drag(move |state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
                state.handle_cc_row_drag(kind, ControlCenterHitZone::OuterExpandZone, d, tx);
            })
            .on_wheel(move |state: &mut PopoverState, ev: WheelEvent, tx: &mut Tx| {
                state.handle_cc_row_wheel(kind, ev, tx)
            })
            .child(circle_wrap)
            .child(outer_col)
    };

    let wired_active =
        cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
    let wired_row = build_connectivity_row(
        ControlCenterSheetKind::Wired,
        "cc-row-wired",
        "cc-circle-wired",
        "cc-outer-wired",
        strings.cc_wired_network,
        format_wired_subtitle(cc),
        wired_active,
        !cc.ethernet_admin_enabled && !wired_active,
        &ETHERNET_RJ45_ICON,
    );

    let wifi_active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
    let wifi_icon = wifi_signal_icon_for_bars(
        cc.wifi_adapter_present,
        cc.wifi_radio_on,
        cc.wifi_connected,
        cc.wifi_signal_bars,
    );
    let wifi_row = build_connectivity_row(
        ControlCenterSheetKind::Wifi,
        "cc-row-wifi",
        "cc-circle-wifi",
        "cc-outer-wifi",
        strings.cc_wireless_network,
        format_wifi_subtitle(cc),
        wifi_active,
        !cc.wifi_adapter_present,
        wifi_icon,
    );

    let bluetooth_active = cc.bluetooth_available && cc.bluetooth_enabled;
    let bluetooth_row = build_connectivity_row(
        ControlCenterSheetKind::Bluetooth,
        "cc-row-bluetooth",
        "cc-circle-bluetooth",
        "cc-outer-bluetooth",
        strings.cc_bluetooth,
        format_bluetooth_subtitle(cc),
        bluetooth_active,
        !cc.bluetooth_available,
        &BLUETOOTH_ICON,
    );

    let connectivity_card = apply_bento_card_border(
        col()
            .key("cc-connectivity-card")
            .w(CC_BENTO_COL_W_DIP)
            .h(CC_BENTO_ROW1_HEIGHT_DIP)
            .px(CC_CONNECTIVITY_PAD_DIP)
            .py(CC_CONNECTIVITY_PAD_DIP)
            .gap(CC_CONNECTIVITY_ROW_GAP_DIP)
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_bg),
        dark,
        false,
        reduce_transparency,
    )
    .child(wired_row)
    .child(wifi_row)
    .child(bluetooth_row);

    let bento_toggle_card = |key: &'static str,
                             title: &'static str,
                             subtitle: &'static str,
                             active: bool,
                             glyph: &'static Icon| {
        let mut r = apply_bento_card_border(
            row()
                .key(key)
                .role("button")
                .label(title)
                .w(CC_BENTO_COL_W_DIP)
                .h(CC_TOGGLE_CARD_HEIGHT_DIP)
                .px(CC_TOGGLE_PAD_X_DIP)
                .gap(CC_TOGGLE_GAP_DIP)
                .center_y()
                .radius(CC_MODULE_RADIUS_DIP)
                .continuous_corners()
                .fill(if active { card_active_bg } else { card_bg }),
            dark,
            active,
            reduce_transparency,
        );
        if !lock_other_controls && !sheet_open {
            r = r
                .hover(if active {
                    if dark {
                        Color::WHITE.alpha(0.19)
                    } else {
                        srgb_rgba(0, 0, 0, 0.13)
                    }
                } else {
                    hover_bg
                })
                .press(popover_card_press_energize_fill(
                    dark,
                    active,
                    reduce_transparency,
                ))
                .press_border(popover_card_press_energize_border(
                    dark,
                    reduce_transparency,
                ))
                .press_scale(if reduce_motion {
                    1.0
                } else {
                    GLASS_PRESS_CARD_SCALE
                })
                .press_motion(press_down_anim, press_up_anim);
        }
        r.child(
            el().size(CC_MEDALLION_SIZE_DIP, CC_MEDALLION_SIZE_DIP)
                .center()
                .radius(CC_MEDALLION_SIZE_DIP * 0.5)
                .fill(if active { medallion_blue } else { medallion_off })
                .child(icon(glyph, 14.0).color(if active || dark {
                    Color::WHITE.alpha(0.96)
                } else {
                    primary
                })),
        )
        .child(
            col()
                .gap(1.5)
                .shrink()
                .child(
                    text(title)
                        .font(TextStyle::new(CC_TOGGLE_TITLE_FONT_SIZE_DIP, 620.0))
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .font(TextStyle::new(CC_TOGGLE_SUBTITLE_FONT_SIZE_DIP, 480.0))
                        .color(if active { secondary } else { muted })
                        .truncate(),
                ),
        )
    };

    let autohide_btn = bento_toggle_card(
        "cc-toggle-autohide",
        strings.cc_autohide,
        if cc.dock_auto_hide {
            strings.cc_on
        } else {
            strings.cc_off
        },
        cc.dock_auto_hide,
        &DOCK_TOGGLE_ICON,
    )
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content {
            inner.dock_auto_hide = !inner.dock_auto_hide;
        }
        if let Some(cb) = &state.callbacks.on_toggle_autohide {
            cb();
        }
    });

    let desktop_icons_btn = bento_toggle_card(
        "cc-toggle-desktop-icons",
        strings.cc_desktop_icons,
        if cc.desktop_icons_visible {
            strings.cc_visible
        } else {
            strings.cc_hidden
        },
        cc.desktop_icons_visible,
        &DESKTOP_TOGGLE_ICON,
    )
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content {
            inner.desktop_icons_visible = !inner.desktop_icons_visible;
        }
        if let Some(cb) = &state.callbacks.on_toggle_desktop_icons {
            cb();
        }
    });

    let dnd_btn = bento_toggle_card(
        "cc-toggle-dnd",
        strings.cc_do_not_disturb,
        if cc.do_not_disturb {
            strings.cc_on
        } else {
            strings.cc_off
        },
        cc.do_not_disturb,
        &DND_MOON_ICON,
    )
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content {
            inner.do_not_disturb = !inner.do_not_disturb;
        }
        if let Some(cb) = &state.callbacks.on_toggle_do_not_disturb {
            cb();
        }
    });

    let right_toggles_col = col()
        .key("cc-toggles-col")
        .w(CC_BENTO_COL_W_DIP)
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(autohide_btn)
        .child(desktop_icons_btn)
        .child(dnd_btn);

    let bento_row1 = row()
        .key("cc-bento-row1")
        .w_full()
        .h(CC_BENTO_ROW1_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(connectivity_card)
        .child(right_toggles_col);

    // =========================================================================
    // Row 2 — Strictly Symmetric 2-Column Row (`54 DIP`):
    // Left `[ 减弱动态效果 ]` + Right `[ 节能模式 ]`
    // =========================================================================
    let reduce_motion_btn = bento_toggle_card(
        "cc-toggle-reduce-motion",
        strings.cc_reduce_motion,
        if cc.reduce_motion {
            strings.cc_on
        } else {
            strings.cc_off
        },
        cc.reduce_motion,
        &REDUCE_MOTION_ICON,
    )
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content {
            inner.reduce_motion = !inner.reduce_motion;
            state.reduce_motion = inner.reduce_motion;
        }
        if let Some(cb) = &state.callbacks.on_toggle_reduce_motion {
            cb();
        }
    });

    let energy_saver_on = cc.energy_saver_enabled.unwrap_or(false);
    let energy_saver_btn = bento_toggle_card(
        "cc-toggle-energy-saver",
        strings.cc_energy_saver,
        if energy_saver_on {
            strings.cc_on
        } else {
            strings.cc_off
        },
        energy_saver_on,
        &CC_ENERGY_SAVER_ICON,
    )
    .on_press(|state: &mut PopoverState| {
        if state.active_slider_drag || state.active_floating_sheet.is_some() {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut state.content {
            let next = !inner.energy_saver_enabled.unwrap_or(false);
            inner.energy_saver_enabled = Some(next);
        }
        if let Some(cb) = &state.callbacks.on_toggle_energy_saver {
            cb();
        }
    });

    let bento_row2 = row()
        .key("cc-bento-row2")
        .w_full()
        .h(CC_BENTO_ROW2_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .child(reduce_motion_btn)
        .child(energy_saver_btn);

    // Optional Night Shift tile row ONLY when Night Shift is explicitly populated.
    let night_light_row: Option<El> = cc.night_light_enabled.map(|nl_on| {
        let full_w = CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0;
        bento_toggle_card(
            "cc-toggle-night-light",
            strings.cc_night_light,
            if nl_on { strings.cc_on } else { strings.cc_off },
            nl_on,
            &CC_NIGHT_SHIFT_ICON,
        )
        .w(full_w)
        .on_press(|state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content
                && let Some(cur) = inner.night_light_enabled
            {
                inner.night_light_enabled = Some(!cur);
            }
            if let Some(cb) = &state.callbacks.on_toggle_night_light {
                cb();
            }
        })
    });

    // =========================================================================
    // Row 3 — Sound Card (`300 x 68 DIP`) with iOS Hotzone + Pull-Down -> Sound Floating Sheet
    // =========================================================================
    let vol = cc.volume_percent.min(100);
    let sound_chevron_w = 24.0_f32;
    let sound_chevron_gap = 6.0_f32;
    let full_slider_track_w = (CONTROL_CENTER_WIDTH_DIP - CC_PAD_DIP * 2.0) - 24.0 - 26.0 - 8.0;
    let slider_track_w = full_slider_track_w - sound_chevron_gap - sound_chevron_w;
    let slider_track_h = 24.0_f32;
    let pointer_thumb_size = 20.0_f32;
    let thumb_inset = 2.0_f32;
    let visual_travel_w = (slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let full_visual_travel_w =
        (full_slider_track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let fill_frac = f32::from(vol) / 100.0;
    let thumb_center_x = thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5 + visual_travel_w * fill_frac;
    let volume_dragging =
        lock_other_controls && active_slider_target != Some(ControlCenterSliderKind::Brightness);
    let fill_pill_w = if volume_dragging && !reduce_transparency {
        (thumb_center_x - thumb_inset).clamp(2.0, slider_track_w - 4.0)
    } else {
        (thumb_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
            .clamp(CC_SLIDER_THUMB_REST_W_DIP, slider_track_w - 4.0)
    };

    let mute_hovered =
        s.cc_hovered_circle == Some(ControlCenterSheetKind::Sound) && !sheet_open && !lock_other_controls;
    let sound_header_hovered = s.cc_hovered_outer == Some(ControlCenterSheetKind::Sound)
        && s.cc_hovered_circle != Some(ControlCenterSheetKind::Sound)
        && !sheet_open
        && !lock_other_controls;
    let sound_pull_dy = s
        .cc_pull_preview
        .filter(|(k, _)| *k == ControlCenterSheetKind::Sound)
        .map(|(_, dy)| dy)
        .unwrap_or(0.0);
    let sound_pull_frac = (sound_pull_dy / CC_PULL_DOWN_OPEN_THRESHOLD_DIP).clamp(0.0, 1.0);

    let mut mute_disc = el()
        .key("cc-mute-btn")
        .role("button")
        .label(if cc.is_muted {
            strings.cc_unmute
        } else {
            strings.cc_mute
        })
        .size(26.0, 24.0)
        .radius(12.0)
        .fill(if cc.is_muted {
            destructive_red().alpha(if mute_hovered { 0.28 } else { 0.18 })
        } else if mute_hovered {
            hover_bg
        } else {
            Color::TRANSPARENT
        });
    if !lock_other_controls && !sheet_open {
        mute_disc = mute_disc
            .press(pill_press)
            .press_scale(if reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(press_down_anim, press_up_anim);
    }
    let mute_disc = mute_disc
        .hit()
        .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
            if hovered {
                if state.cc_hovered_circle != Some(ControlCenterSheetKind::Sound) {
                    state.cc_hovered_circle = Some(ControlCenterSheetKind::Sound);
                    tx.instant();
                }
            } else if state.cc_hovered_circle == Some(ControlCenterSheetKind::Sound) {
                state.cc_hovered_circle = None;
                tx.instant();
            }
        })
        .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
            state.handle_cc_row_drag(
                ControlCenterSheetKind::Sound,
                ControlCenterHitZone::CircleToggleZone,
                d,
                tx,
            );
        });
    let mute_btn = el()
        .key("cc-mute-btn-wrap")
        .size(26.0, 24.0)
        .child(mute_disc)
        .child(
            el().key("cc-mute-btn-icon")
                .absolute(0.0, 0.0)
                .size(26.0, 24.0)
                .center()
                .inert()
                .child(
                    icon(
                        if cc.is_muted || vol == 0 {
                            &SPEAKER_MUTED_ICON
                        } else {
                            &SPEAKER_ICON
                        },
                        14.5,
                    )
                    .motion(Spring::NONE)
                    .color(if cc.is_muted {
                        destructive_red()
                    } else {
                        secondary
                    }),
                ),
        );

    let slider_fill_color = if cc.is_muted {
        Color::WHITE.alpha(0.32)
    } else if dark {
        Color::WHITE.alpha(0.92)
    } else {
        medallion_blue
    };
    let thumb_color = if cc.is_muted && dark {
        Color::WHITE.alpha(0.84)
    } else {
        Color::WHITE
    };

    let volume_slider = el()
        .key("cc-volume-slider")
        .role("slider")
        .label(strings.cc_sound)
        .size(slider_track_w, slider_track_h)
        .on_layout(|state: &mut PopoverState, rect: [f32; 4]| {
            if rect[2] > 0.5 && rect[3] > 0.5 {
                let m = state.shadow_margin_dip.max(0.0);
                state.volume_slider_card_rect_dip =
                    Some((rect[0] - m, rect[1] - m, rect[2], rect[3]));
            }
        })
        .hit()
        .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
            if state.active_floating_sheet.is_some() {
                return;
            }
            if d.phase == Phase::Up {
                state.active_slider_drag = false;
                state.active_slider_target = None;
                if d.cancelled() {
                    return;
                }
            } else {
                state.active_slider_drag = true;
                state.active_slider_target = Some(ControlCenterSliderKind::Volume);
            }
            let min_center = thumb_inset + pointer_thumb_size * 0.5;
            let span = (d.w - pointer_thumb_size - thumb_inset * 2.0).max(1.0);
            let frac = ((d.x - min_center) / span).clamp(0.0, 1.0);
            state.apply_volume_from_fraction(frac);
        })
        .on_wheel(|state: &mut PopoverState, ev: WheelEvent, _tx: &mut Tx| {
            if state.active_floating_sheet.is_some() || ev.dy.abs() < 0.01 {
                return false;
            }
            let delta: i16 = if ev.dy > 0.0 { 4 } else { -4 };
            let cur = match &state.content {
                PopoverContent::ControlCenter(inner) => i16::from(inner.volume_percent),
                _ => return false,
            };
            let next = (cur + delta).clamp(0, 100) as f32 / 100.0;
            state.apply_volume_from_fraction(next);
            true
        })
        .child(
            el().absolute(0.0, 0.0)
                .size(slider_track_w, slider_track_h)
                .radius(12.0)
                .clip_rounded(12.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(slider_track_w, slider_track_h)
                        .radius(12.0)
                        .fill(cc_slider_trough(dark))
                        .border(1.0, Color::WHITE.alpha(0.09)),
                )
                .children((vol > 0).then(|| {
                    el().key("cc-volume-fill")
                        .absolute(thumb_inset, thumb_inset)
                        .size(fill_pill_w, pointer_thumb_size)
                        .radius(pointer_thumb_size * 0.5)
                        .fill(slider_fill_color)
                })),
        )
        .child(build_cc_slider_thumb(
            "cc-volume-thumb",
            thumb_center_x,
            slider_track_w,
            slider_track_h,
            volume_dragging,
            thumb_color,
            dark,
            reduce_transparency,
            reduce_motion,
        ));

    // Clicking the right `›` audio output button opens the Sound iOS floating sheet.
    let mut sound_outputs_disc = el()
        .key("cc-sound-outputs-toggle")
        .role("button")
        .label(strings.cc_output_devices)
        .size(sound_chevron_w, 24.0)
        .radius(12.0)
        .fill(Color::TRANSPARENT);
    if !lock_other_controls && !sheet_open {
        sound_outputs_disc = sound_outputs_disc
            .hover(hover_bg)
            .press(pill_press)
            .press_scale(if reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(press_down_anim, press_up_anim);
    }
    let sound_outputs_disc =
        sound_outputs_disc
            .hit()
            .on_press_tx(|state: &mut PopoverState, tx: &mut Tx| {
                if state.active_slider_drag || state.active_floating_sheet.is_some() {
                    return;
                }
                state.open_cc_floating_sheet(ControlCenterSheetKind::Sound, Some(tx));
                if let Some(cb) = &state.callbacks.on_toggle_sound_outputs {
                    cb();
                }
            });
    let sound_outputs_btn = el()
        .key("cc-sound-outputs-toggle-wrap")
        .size(sound_chevron_w, 24.0)
        .child(sound_outputs_disc)
        .child(
            el().key("cc-sound-outputs-toggle-icon")
                .absolute(0.0, 0.0)
                .size(sound_chevron_w, 24.0)
                .center()
                .inert()
                .child(
                    icon(&CC_CHEVRON_RIGHT_ICON, 14.0)
                        .motion(Spring::NONE)
                        .color(secondary),
                ),
        );

    let sound_header_row = row()
        .key("cc-sound-header")
        .w_full()
        .h(20.0)
        .px(4.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .fill(if sound_header_hovered || sound_pull_frac > 0.02 {
            hover_bg
        } else {
            Color::TRANSPARENT
        })
        .hit()
        .on_hover_change(|state: &mut PopoverState, hovered: bool, tx: &mut Tx| {
            if hovered {
                if state.cc_hovered_outer != Some(ControlCenterSheetKind::Sound) {
                    state.cc_hovered_outer = Some(ControlCenterSheetKind::Sound);
                    tx.instant();
                }
            } else if state.cc_hovered_outer == Some(ControlCenterSheetKind::Sound) {
                state.cc_hovered_outer = None;
                tx.instant();
            }
        })
        .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| {
            state.handle_cc_row_drag(
                ControlCenterSheetKind::Sound,
                ControlCenterHitZone::OuterExpandZone,
                d,
                tx,
            );
        })
        .on_wheel(|state: &mut PopoverState, ev: WheelEvent, tx: &mut Tx| {
            state.handle_cc_row_wheel(ControlCenterSheetKind::Sound, ev, tx)
        })
        .child(
            text(strings.cc_sound)
                .font(TextStyle::new(12.0, 620.0))
                .color(primary),
        )
        .children((sound_header_hovered || sound_pull_frac > 0.05).then(|| {
            icon(&CC_CHEVRON_DOWN_ICON, 11.0)
                .motion(Spring::NONE)
                .color(muted.alpha(0.8))
        }))
        .child(spacer())
        .child(
            text(if cc.is_muted {
                strings.cc_muted.to_string()
            } else {
                format!("{vol}%")
            })
            .key("cc-volume-label")
            .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
            .color(if cc.is_muted { muted } else { secondary }),
        );

    let sound_card = apply_bento_card_border(
        col()
            .key("cc-sound-card")
            .w_full()
            .h(CC_FULL_CARD_HEIGHT_DIP)
            .px(10.0)
            .py(9.0)
            .gap(6.0)
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_bg)
            .scale(if reduce_motion {
                1.0
            } else {
                1.0 + 0.02 * sound_pull_frac
            }),
        dark,
        false,
        reduce_transparency,
    )
    .on_layout(|state: &mut PopoverState, rect: [f32; 4]| {
        if rect[2] > 0.5 && rect[3] > 0.5 {
            let m = state.shadow_margin_dip.max(0.0);
            state.cc_row_rects_dip.insert(
                ControlCenterSheetKind::Sound,
                [rect[0] - m, rect[1] - m, rect[2], rect[3]],
            );
        }
    })
    .child(sound_header_row)
    .child(
        row()
            .w_full()
            .h(24.0)
            .px(2.0)
            .center_y()
            .child(mute_btn)
            .child(el().w(8.0))
            .child(volume_slider)
            .child(el().w(sound_chevron_gap))
            .child(sound_outputs_btn),
    );

    // Optional built-in LCD / External DDC-CI Display Brightness capsule card (`300 x 68 DIP`).
    let display_card: Option<El> = cc.brightness_percent.map(|raw_bright| {
        let bright = raw_bright.min(100);
        let b_center_x = thumb_inset
            + CC_SLIDER_THUMB_REST_W_DIP * 0.5
            + full_visual_travel_w * (f32::from(bright) / 100.0);
        let brightness_dragging =
            lock_other_controls && active_slider_target == Some(ControlCenterSliderKind::Brightness);
        let b_fill_w = if brightness_dragging && !reduce_transparency {
            (b_center_x - thumb_inset).clamp(2.0, full_slider_track_w - 4.0)
        } else {
            (b_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
                .clamp(CC_SLIDER_THUMB_REST_W_DIP, full_slider_track_w - 4.0)
        };
        let b_fill_color = if dark {
            Color::WHITE.alpha(0.92)
        } else {
            medallion_blue
        };

        let display_badge = el()
            .size(26.0, 24.0)
            .center()
            .child(icon(&SUN_ICON, 14.5).color(secondary));

        let brightness_slider = el()
            .key("cc-brightness-slider")
            .role("slider")
            .label(strings.cc_display)
            .size(full_slider_track_w, slider_track_h)
            .hit()
            .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
                if state.active_floating_sheet.is_some() {
                    return;
                }
                if d.phase == Phase::Up {
                    state.active_slider_drag = false;
                    state.active_slider_target = None;
                    if d.cancelled() {
                        return;
                    }
                } else {
                    state.active_slider_drag = true;
                    state.active_slider_target = Some(ControlCenterSliderKind::Brightness);
                }
                let min_center = thumb_inset + pointer_thumb_size * 0.5;
                let span = (d.w - pointer_thumb_size - thumb_inset * 2.0).max(1.0);
                let frac = ((d.x - min_center) / span).clamp(0.0, 1.0);
                state.apply_brightness_from_fraction(frac);
            })
            .on_wheel(|state: &mut PopoverState, ev: WheelEvent, _tx: &mut Tx| {
                if state.active_floating_sheet.is_some() || ev.dy.abs() < 0.01 {
                    return false;
                }
                let delta: i16 = if ev.dy > 0.0 { 4 } else { -4 };
                let cur = match &state.content {
                    PopoverContent::ControlCenter(inner) => {
                        inner.brightness_percent.map(i16::from).unwrap_or(50)
                    }
                    _ => return false,
                };
                let next = (cur + delta).clamp(0, 100) as f32 / 100.0;
                state.apply_brightness_from_fraction(next);
                true
            })
            .child(
                el().absolute(0.0, 0.0)
                    .size(full_slider_track_w, slider_track_h)
                    .radius(12.0)
                    .clip_rounded(12.0)
                    .child(
                        el().absolute(0.0, 0.0)
                            .size(full_slider_track_w, slider_track_h)
                            .radius(12.0)
                            .fill(cc_slider_trough(dark))
                            .border(1.0, Color::WHITE.alpha(0.09)),
                    )
                    .children((bright > 0).then(|| {
                        el().key("cc-brightness-fill")
                            .absolute(thumb_inset, thumb_inset)
                            .size(b_fill_w, pointer_thumb_size)
                            .radius(pointer_thumb_size * 0.5)
                            .fill(b_fill_color)
                    })),
            )
            .child(build_cc_slider_thumb(
                "cc-brightness-thumb",
                b_center_x,
                full_slider_track_w,
                slider_track_h,
                brightness_dragging,
                Color::WHITE,
                dark,
                reduce_transparency,
                reduce_motion,
            ));

        apply_bento_card_border(
            col()
                .key("cc-display-card")
                .w_full()
                .h(CC_FULL_CARD_HEIGHT_DIP)
                .px(12.0)
                .py(10.0)
                .gap(7.0)
                .radius(CC_MODULE_RADIUS_DIP)
                .continuous_corners()
                .fill(card_bg),
            dark,
            false,
            reduce_transparency,
        )
        .child(
            row()
                .w_full()
                .h(17.0)
                .center_y()
                .child(
                    text(strings.cc_display)
                        .font(TextStyle::new(12.0, 620.0))
                        .color(primary),
                )
                .child(spacer())
                .child(
                    text(format!("{bright}%"))
                        .key("cc-brightness-label")
                        .font(TextStyle::new(11.5, 560.0).features("'tnum' 1"))
                        .color(secondary),
                ),
        )
        .child(
            row()
                .w_full()
                .h(24.0)
                .gap(8.0)
                .center_y()
                .child(display_badge)
                .child(brightness_slider),
        )
    });

    // =========================================================================
    // Row 4 — Sleek Now Playing Media Card (`300 x 68 DIP`)
    // =========================================================================
    let media_title = cc
        .media_title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(strings.cc_not_playing);
    let media_artist = cc
        .media_artist
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or(strings.cc_media_subtitle);

    let (music_top, music_bot) = cc_music_gradient();
    let art_tile = el()
        .size(40.0, 40.0)
        .center()
        .radius(10.0)
        .continuous_corners()
        .gradient(music_top, music_bot)
        .border(1.0, Color::WHITE.alpha(0.20))
        .child(icon(&MUSIC_NOTE_ICON, 18.0).color(Color::WHITE.alpha(0.96)));

    let transport_hover = if dark {
        Color::WHITE.alpha(0.15)
    } else {
        srgb_rgba(0, 0, 0, 0.10)
    };
    let media_btn = |key: &'static str,
                     label: &'static str,
                     glyph: &'static Icon,
                     enabled: bool,
                     on_press: fn(&mut PopoverState)| {
        let mut disc = el()
            .key(key)
            .role("button")
            .label(label)
            .size(28.0, 28.0)
            .radius(14.0)
            .fill(Color::TRANSPARENT);
        if enabled && !lock_other_controls && !sheet_open {
            disc = disc
                .hover(transport_hover)
                .press(pill_press)
                .press_scale(if reduce_motion {
                    1.0
                } else {
                    GLASS_PRESS_PILL_SCALE
                })
                .press_motion(press_down_anim, press_up_anim);
        }
        let disc = disc.hit().on_press(on_press);
        el().key(format!("{key}-wrap"))
            .size(28.0, 28.0)
            .child(disc)
            .child(
                el().key(format!("{key}-icon"))
                    .absolute(0.0, 0.0)
                    .size(28.0, 28.0)
                    .center()
                    .inert()
                    .child(icon(glyph, 13.5).motion(Spring::NONE).color(if enabled {
                        primary
                    } else {
                        muted.alpha(0.45)
                    })),
            )
    };

    let prev_btn = media_btn(
        "cc-media-prev",
        strings.cc_prev_track,
        &MEDIA_PREV_ICON,
        cc.media_can_prev,
        |state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if !matches!(
                &state.content,
                PopoverContent::ControlCenter(inner) if inner.media_can_prev
            ) {
                return;
            }
            if let Some(cb) = &state.callbacks.on_media_prev {
                cb();
            }
        },
    );
    let play_pause_btn = media_btn(
        "cc-media-play-pause",
        if cc.media_is_playing {
            strings.cc_pause
        } else {
            strings.cc_play
        },
        if cc.media_is_playing {
            &MEDIA_PAUSE_ICON
        } else {
            &MEDIA_PLAY_ICON
        },
        true,
        |state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if let PopoverContent::ControlCenter(inner) = &mut state.content {
                inner.media_is_playing = !inner.media_is_playing;
            }
            if let Some(cb) = &state.callbacks.on_media_play_pause {
                cb();
            }
        },
    );
    let next_btn = media_btn(
        "cc-media-next",
        strings.cc_next_track,
        &MEDIA_NEXT_ICON,
        cc.media_can_next,
        |state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            if !matches!(
                &state.content,
                PopoverContent::ControlCenter(inner) if inner.media_can_next
            ) {
                return;
            }
            if let Some(cb) = &state.callbacks.on_media_next {
                cb();
            }
        },
    );

    let media_card = apply_bento_card_border(
        row()
            .key("cc-media-card")
            .w_full()
            .h(CC_FULL_CARD_HEIGHT_DIP)
            .px(12.0)
            .gap(10.0)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_bg),
        dark,
        false,
        reduce_transparency,
    )
    .child(art_tile)
    .child(
        col()
            .grow(1.0)
            .shrink()
            .gap(2.0)
            .child(
                text(media_title)
                    .key("cc-media-title")
                    .font(TextStyle::new(12.5, 620.0))
                    .color(primary)
                    .truncate(),
            )
            .child(
                text(media_artist)
                    .key("cc-media-artist")
                    .font(TextStyle::new(10.5, 460.0))
                    .color(muted)
                    .truncate(),
            ),
    )
    .child(
        row()
            .gap(2.0)
            .center_y()
            .child(prev_btn)
            .child(play_pause_btn)
            .child(next_btn),
    );

    // =========================================================================
    // Row 5 — Compact Telemetry (`196 × 42`) + Language Segmented Pill (`96 × 42`)
    // =========================================================================
    let mini_bar_w = (CC_TELEMETRY_PILL_W_DIP - 20.0 - 19.0) * 0.5;
    let telemetry_metric =
        |key: &'static str, label: &'static str, pct: u8, bar_color: Color| -> El {
            let clamped = pct.min(100);
            let fill_w = (mini_bar_w * (f32::from(clamped) / 100.0)).clamp(3.0, mini_bar_w);
            col()
                .key(key)
                .w(mini_bar_w)
                .gap(4.5)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(
                            text(label)
                                .font(TextStyle::new(10.5, 580.0))
                                .color(muted),
                        )
                        .child(spacer())
                        .child(
                            text(format!("{clamped}%"))
                                .font(TextStyle::new(11.0, 640.0).features("'tnum' 1"))
                                .color(primary),
                        ),
                )
                .child(
                    el().w(mini_bar_w)
                        .h(4.0)
                        .radius(2.0)
                        .fill(if dark {
                            Color::WHITE.alpha(0.12)
                        } else {
                            srgb_rgba(0, 0, 0, 0.10)
                        })
                        .child(el().size(fill_w, 4.0).radius(2.0).fill(bar_color)),
                )
        };

    let telemetry_pill = apply_bento_card_border(
        row()
            .key("cc-telemetry-row")
            .w(CC_TELEMETRY_PILL_W_DIP)
            .h(CC_FOOTER_HEIGHT_DIP)
            .px(10.0)
            .gap(9.0)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_bg),
        dark,
        false,
        reduce_transparency,
    )
    .child(telemetry_metric(
        "cc-cpu-badge",
        strings.cc_cpu,
        cc.cpu_percent,
        cc_telemetry_green(),
    ))
    .child(
        el().size(1.0, 20.0)
            .fill(Color::WHITE.alpha(if dark { 0.10 } else { 0.16 })),
    )
    .child(telemetry_metric(
        "cc-mem-badge",
        strings.cc_mem,
        cc.memory_percent,
        medallion_blue,
    ));

    let seg_active_bg = if dark {
        Color::WHITE.alpha(0.22)
    } else {
        srgb_rgba(0, 0, 0, 0.12)
    };
    let seg_hover_bg = if dark {
        Color::WHITE.alpha(0.10)
    } else {
        srgb_rgba(0, 0, 0, 0.06)
    };

    let locale_segment = |key: &'static str, label: &'static str, target: UiLocale| {
        let active = cc.locale == target;
        let mut r = row()
            .key(key)
            .role("button")
            .label(label)
            .grow(1.0)
            .h_full()
            .center()
            .radius(CC_LANG_SEGMENT_RADIUS_DIP)
            .continuous_corners()
            .fill(if active {
                seg_active_bg
            } else {
                Color::TRANSPARENT
            });
        if !lock_other_controls && !sheet_open {
            r = r
                .hover(if active { seg_active_bg } else { seg_hover_bg })
                .press(pill_press)
                .press_scale(if reduce_motion {
                    1.0
                } else {
                    GLASS_PRESS_ROW_SCALE
                })
                .press_motion(press_down_anim, press_up_anim);
        }
        r.on_press(move |state: &mut PopoverState| {
            if state.active_slider_drag || state.active_floating_sheet.is_some() {
                return;
            }
            let changed = state.locale != target
                || matches!(
                    &state.content,
                    PopoverContent::ControlCenter(inner) if inner.locale != target
                );
            state.set_locale(target);
            if changed && let Some(cb) = &state.callbacks.on_set_locale {
                cb(target);
            }
        })
        .child(
            text(label)
                .font(TextStyle::new(11.5, if active { 650.0 } else { 520.0 }))
                .color(if active { primary } else { muted }),
        )
    };

    let language_pill = apply_bento_card_border(
        row()
            .key("cc-locale-switch")
            .w(CC_LOCALE_PILL_W_DIP)
            .h(CC_FOOTER_HEIGHT_DIP)
            .padding(CC_LANG_PAD_DIP)
            .gap(2.0)
            .center_y()
            .radius(CC_MODULE_RADIUS_DIP)
            .continuous_corners()
            .fill(card_bg),
        dark,
        false,
        reduce_transparency,
    )
    .child(locale_segment("cc-lang-zh", "中文", UiLocale::ZhCn))
    .child(locale_segment("cc-lang-en", "EN", UiLocale::EnUs));

    let footer_row = row()
        .key("cc-footer-row")
        .w_full()
        .h(CC_FOOTER_HEIGHT_DIP)
        .gap(CC_GAP_DIP)
        .center_y()
        .child(telemetry_pill)
        .child(language_pill);

    // Layer 0 — Bento grid smoothly scales to 0.96 behind the dimmed depth scrim when a sheet opens.
    let bg_scale = if reduce_motion {
        1.0
    } else {
        1.0 - (1.0 - CC_FLOATING_SHEET_BACKDROP_SCALE) * sheet_progress.clamp(0.0, 1.0)
    };
    let mut bento_grid = col()
        .key("popover-control-center")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .origin(0.5, 0.5)
        .scale(bg_scale)
        .child(bento_row1)
        .child(bento_row2)
        .children(night_light_row)
        .children(display_card)
        .child(sound_card)
        .child(media_card)
        .child(footer_row);
    if sheet_open {
        bento_grid = bento_grid.inert();
    }

    let mut host = el()
        .key("popover-control-center-host")
        .w_full()
        .h_full()
        .child(bento_grid);

    if sheet_visible
        && let Some(kind) = s.sheet_render_kind
    {
        let p_clamped = sheet_progress.clamp(0.0, 1.0);
        // Layer 1 — Dimmed depth scrim (`rgba(0, 0, 0, 0.40)`). Clicking outside collapses sheet.
        let scrim = el()
            .key("cc-sheet-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(Color::BLACK.alpha(CC_FLOATING_SHEET_SCRIM_ALPHA * p_clamped))
            .hit()
            .on_background_press_tx(|state: &mut PopoverState, tx: &mut Tx| {
                state.close_cc_floating_sheet(Some(tx));
            });

        // Layer 2 — Independent Liquid Glass Morphing Floating Sheet (`306 DIP`, `r = 22 DIP`).
        let floating_sheet = build_cc_floating_sheet(
            s,
            cc,
            kind,
            sheet_progress,
            dark,
            scale,
            reduce_transparency,
            motion_profile,
        );

        host = host.child(scrim).child(floating_sheet);
    }

    host
}

#[allow(clippy::too_many_arguments)]
fn build_cc_floating_sheet(
    s: &PopoverState,
    cc: &ControlCenterState,
    kind: ControlCenterSheetKind,
    sheet_progress: f32,
    dark: bool,
    scale: f32,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let strings = cc.locale.strings();
    let reduce_motion = motion_profile.reduce_motion;
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let caret_blue = accent_blue_for(dark);
    let (_, card_h) = compute_popover_size_dip(&s.content);

    let sheet_w = CC_FLOATING_SHEET_WIDTH_DIP;
    let sheet_h = (card_h - 32.0).clamp(356.0, 434.0);
    let target_x = ((CONTROL_CENTER_WIDTH_DIP - sheet_w) * 0.5).max(4.0);
    let target_y = ((card_h - sheet_h) * 0.5).max(12.0);

    let [ox, oy, ow, oh] = s.sheet_origin_rect_dip;
    let origin_cx = ox + ow * 0.5;
    let origin_cy = oy + oh * 0.5;
    let target_cx = target_x + sheet_w * 0.5;
    let target_cy = target_y + sheet_h * 0.5;

    let p = sheet_progress;
    let p_clamped = p.clamp(0.0, 1.0);
    let push_up_offset = s.sheet_push_up_dy.min(0.0) * 0.65;
    let (cur_x, cur_y, sheet_scale, sheet_opacity) = if reduce_motion {
        (target_x, target_y + push_up_offset, 1.0, p_clamped)
    } else {
        let x = target_x + (origin_cx - target_cx) * (1.0 - p_clamped);
        let y = target_y + (origin_cy - target_cy) * (1.0 - p_clamped) + push_up_offset;
        let sc = (0.62 + 0.38 * p).clamp(0.58, 1.015);
        let op = (p_clamped / 0.32).clamp(0.0, 1.0);
        (x, y, sc, op)
    };

    // Tier-3 Liquid Glass floating sheet fill (`blur = 36px`, dark `0.88..0.90` / light `0.91..0.93`;
    // near-solid matte `>= 0.98` when `reduce_transparency` is active).
    let (sheet_top, sheet_bot) = if reduce_transparency {
        if dark {
            (srgb_rgba(30, 32, 40, 0.98), srgb_rgba(24, 26, 34, 0.99))
        } else {
            (srgb_rgba(248, 249, 253, 0.99), srgb_rgba(240, 242, 248, 0.99))
        }
    } else if dark {
        (srgb_rgba(40, 43, 55, 0.88), srgb_rgba(27, 29, 39, 0.91))
    } else {
        (srgb_rgba(250, 251, 255, 0.91), srgb_rgba(242, 244, 250, 0.93))
    };

    let item_card_bg = if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.10 } else { 0.075 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.07 } else { 0.045 })
    };
    let emerald = srgb_rgba(48, 209, 88, 1.0);

    // 1. Top centered iOS grabber pill (`36×4 DIP`) + push-up close gesture (`dy <= -14 DIP`).
    let grabber_row = row()
        .key("cc-sheet-grabber-bar")
        .w_full()
        .h(16.0)
        .center()
        .child(
            el().key("cc-sheet-grabber")
                .size(
                    CC_FLOATING_SHEET_GRABBER_W_DIP,
                    CC_FLOATING_SHEET_GRABBER_H_DIP,
                )
                .radius(CC_FLOATING_SHEET_GRABBER_H_DIP * 0.5)
                .fill(if dark {
                    Color::WHITE.alpha(0.32)
                } else {
                    srgb_rgba(0, 0, 0, 0.22)
                }),
        );

    // 2. Network sheets top segmented pill `[ 无线网络 | 有线网络 ]` (neutral elevated active pill, 10% accent discipline).
    let network_switcher: Option<El> = matches!(
        kind,
        ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
    )
    .then(|| {
        let seg_trough = if dark {
            Color::WHITE.alpha(0.09)
        } else {
            srgb_rgba(0, 0, 0, 0.065)
        };
        let seg_active = if dark {
            Color::WHITE.alpha(0.20)
        } else {
            Color::WHITE.alpha(0.95)
        };
        let seg_tab = |tab_key: &'static str,
                       label: &'static str,
                       tab_kind: ControlCenterSheetKind| {
            let active = kind == tab_kind;
            let mut tab = row()
                .key(tab_key)
                .role("button")
                .label(label)
                .grow(1.0)
                .h_full()
                .center()
                .radius(7.5)
                .continuous_corners()
                .fill(if active { seg_active } else { Color::TRANSPARENT })
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    state.switch_cc_network_sheet(tab_kind);
                });
            if active && !dark {
                tab = tab.box_shadow(Shadow::core_animation(
                    0.0,
                    1.0,
                    2.5,
                    Color::BLACK.alpha(0.10),
                ));
            }
            tab.child(
                text(label)
                    .font(TextStyle::new(11.5, if active { 640.0 } else { 520.0 }))
                    .color(if active { primary } else { muted }),
            )
        };
        row()
            .key("cc-net-sheet-switcher")
            .w_full()
            .h(28.0)
            .padding(2.5)
            .gap(2.0)
            .radius(10.0)
            .continuous_corners()
            .fill(seg_trough)
            .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.14 }))
            .child(seg_tab(
                "cc-net-tab-wifi",
                strings.cc_wireless_network,
                ControlCenterSheetKind::Wifi,
            ))
            .child(seg_tab(
                "cc-net-tab-wired",
                strings.cc_wired_network,
                ControlCenterSheetKind::Wired,
            ))
    });

    // 3. Common Sheet Header (`36×36 DIP` circular master toggle + bold title + live subtitle + status badge).
    let (header_title, header_subtitle, header_active, header_icon, header_dimmed): (
        &'static str,
        String,
        bool,
        &'static Icon,
        bool,
    ) = match kind {
        ControlCenterSheetKind::Wired => {
            let active =
                cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
            (
                strings.cc_wired_network,
                format_wired_subtitle(cc),
                active,
                &ETHERNET_RJ45_ICON,
                !cc.ethernet_admin_enabled && !active,
            )
        }
        ControlCenterSheetKind::Wifi => {
            let active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
            (
                strings.cc_wireless_network,
                format_wifi_subtitle(cc),
                active,
                wifi_signal_icon_for_bars(
                    cc.wifi_adapter_present,
                    cc.wifi_radio_on,
                    cc.wifi_connected,
                    cc.wifi_signal_bars,
                ),
                !cc.wifi_adapter_present,
            )
        }
        ControlCenterSheetKind::Bluetooth => {
            let active = cc.bluetooth_available && cc.bluetooth_enabled;
            (
                strings.cc_bluetooth,
                format_bluetooth_subtitle(cc),
                active,
                &BLUETOOTH_ICON,
                !cc.bluetooth_available,
            )
        }
        ControlCenterSheetKind::Sound => {
            let vol = cc.volume_percent.min(100);
            let sub = if cc.is_muted {
                strings.cc_muted.to_string()
            } else {
                format!("{vol}%")
            };
            (
                strings.cc_sound,
                sub,
                !cc.is_muted && vol > 0,
                if cc.is_muted || vol == 0 {
                    &SPEAKER_MUTED_ICON
                } else {
                    &SPEAKER_ICON
                },
                false,
            )
        }
    };

    let master_toggle = el()
        .key("cc-sheet-master-toggle")
        .role("button")
        .label(header_title)
        .size(
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
        )
        .radius(CC_FLOATING_SHEET_HEADER_CIRCLE_DIP * 0.5)
        .center()
        .fill(if header_active {
            medallion_blue
        } else {
            medallion_off
        })
        .border(1.0, Color::WHITE.alpha(if header_active { 0.22 } else { 0.10 }))
        .opacity(if header_dimmed { 0.52 } else { 1.0 })
        .hit()
        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| match kind {
            ControlCenterSheetKind::Wired => state.trigger_wired_circle_toggle(Some(tx)),
            ControlCenterSheetKind::Wifi => state.trigger_wifi_circle_toggle(),
            ControlCenterSheetKind::Bluetooth => state.trigger_bluetooth_circle_toggle(),
            ControlCenterSheetKind::Sound => {
                if let PopoverContent::ControlCenter(inner) = &mut state.content {
                    inner.is_muted = !inner.is_muted;
                }
                if let Some(cb) = &state.callbacks.on_toggle_mute {
                    cb();
                }
            }
        })
        .child(icon(header_icon, 17.0).color(if header_active {
            Color::WHITE.alpha(0.98)
        } else {
            secondary
        }));

    let mut header_row = row()
        .key("cc-sheet-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(master_toggle)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(header_title)
                        .font(TextStyle::new(14.5, 660.0))
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(header_subtitle)
                        .key("cc-sheet-header-subtitle")
                        .font(TextStyle::new(11.0, 480.0))
                        .color(muted)
                        .truncate(),
                ),
        );

    if kind == ControlCenterSheetKind::Wired && cc.ethernet_tun_proxy_active {
        header_row = header_row.child(
            row()
                .key("cc-wired-tun-badge")
                .h(20.0)
                .px(7.0)
                .gap(4.5)
                .center_y()
                .radius(10.0)
                .fill(emerald.alpha(0.16))
                .border(1.0, emerald.alpha(0.32))
                .child(el().size(5.5, 5.5).radius(2.75).fill(emerald))
                .child(
                    text(strings.cc_tun_proxy_active)
                        .font(TextStyle::new(9.8, 600.0))
                        .color(if dark {
                            srgb_rgba(110, 238, 144, 0.96)
                        } else {
                            srgb_rgba(22, 130, 56, 0.98)
                        }),
                ),
        );
    } else if (kind == ControlCenterSheetKind::Wifi && cc.wifi_scanning)
        || (kind == ControlCenterSheetKind::Bluetooth && cc.bluetooth_scanning_nearby)
    {
        header_row = header_row.child(
            text(strings.cc_scanning)
                .key("cc-sheet-scanning-badge")
                .font(TextStyle::new(10.5, 520.0))
                .color(muted),
        );
    }

    // Draggable top chrome (`grabber` + optional network switcher + header): pushing up >= 14 DIP closes sheet.
    let top_drag_zone = col()
        .key("cc-sheet-drag-zone")
        .w_full()
        .gap(8.0)
        .hit()
        .on_drag(|state: &mut PopoverState, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                state.sheet_push_up_dy = 0.0;
            }
            Phase::Move => {
                if d.dy < 0.0 {
                    state.sheet_push_up_dy = d.dy.max(-44.0);
                    if d.dy <= -CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP {
                        state.close_cc_floating_sheet(Some(tx));
                    }
                } else {
                    state.sheet_push_up_dy = 0.0;
                }
            }
            Phase::Up => {
                let dy = d.dy;
                state.sheet_push_up_dy = 0.0;
                if !d.cancelled() && dy <= -CC_SHEET_PUSH_UP_CLOSE_THRESHOLD_DIP {
                    state.close_cc_floating_sheet(Some(tx));
                }
            }
        })
        .child(grabber_row)
        .children(network_switcher)
        .child(header_row);

    // 4. Scrollable Content Body (`ScrollFade::feather(18.0)`).
    let content_list = match kind {
        ControlCenterSheetKind::Wired => {
            build_wired_sheet_content(s, cc, dark, item_card_bg, emerald)
        }
        ControlCenterSheetKind::Wifi => {
            build_wifi_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, caret_blue)
        }
        ControlCenterSheetKind::Bluetooth => {
            build_bluetooth_sheet_content(cc, dark, item_card_bg, hover_bg, medallion_blue, medallion_off)
        }
        ControlCenterSheetKind::Sound => {
            build_sound_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, medallion_off, reduce_transparency, reduce_motion)
        }
    };

    let scroll_body = col()
        .key("cc-sheet-scroll-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(content_list);

    // 5. Bottom Settings Footer Row (ONLY location in Control Center permitted to open `ms-settings:`).
    let footer_label = match kind {
        ControlCenterSheetKind::Wired => strings.cc_open_ethernet_settings,
        ControlCenterSheetKind::Wifi => strings.cc_open_wifi_settings,
        ControlCenterSheetKind::Bluetooth => strings.cc_open_bluetooth_settings,
        ControlCenterSheetKind::Sound => strings.cc_open_sound_settings,
    };
    let settings_footer = col()
        .key("cc-sheet-footer-wrap")
        .w_full()
        .gap(6.0)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(
            row()
                .key("cc-sheet-settings-footer")
                .role("button")
                .label(footer_label)
                .w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(8.0)
                .continuous_corners()
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    let cb = match kind {
                        ControlCenterSheetKind::Wired => &state.callbacks.on_open_ethernet_settings,
                        ControlCenterSheetKind::Wifi => &state.callbacks.on_open_wifi_settings,
                        ControlCenterSheetKind::Bluetooth => {
                            &state.callbacks.on_open_bluetooth_settings
                        }
                        ControlCenterSheetKind::Sound => &state.callbacks.on_open_sound_settings,
                    };
                    if let Some(f) = cb {
                        f();
                    }
                    if let Some(dismiss) = &state.callbacks.on_dismiss {
                        dismiss();
                    }
                })
                .child(
                    text(footer_label)
                        .font(TextStyle::new(12.0, 520.0))
                        .color(secondary)
                        .truncate(),
                )
                .child(spacer())
                .child(icon(&CC_CHEVRON_RIGHT_ICON, 12.0).color(muted)),
        );

    let sheet_inner = col()
        .key("cc-floating-sheet-inner")
        .w_full()
        .h_full()
        .px(12.0)
        .pt(4.0)
        .pb(10.0)
        .gap(8.0)
        .radius(CC_FLOATING_SHEET_RADIUS_DIP)
        .clip_rounded(CC_FLOATING_SHEET_RADIUS_DIP)
        .child(top_drag_zone)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(scroll_body)
        .child(settings_footer);

    let mut sheet_base = col()
        .key("cc-floating-sheet")
        .absolute(cur_x, cur_y)
        .size(sheet_w, sheet_h)
        .radius(CC_FLOATING_SHEET_RADIUS_DIP)
        .continuous_corners()
        .gradient(sheet_top, sheet_bot)
        .origin(0.5, 0.5)
        .scale(sheet_scale)
        .opacity(sheet_opacity);
    if !reduce_transparency {
        sheet_base = sheet_base.backdrop_blur(36.0);
    }

    apply_popover_dual_hairline_bezel_with_accessibility(
        apply_floating_elevation_shadow(sheet_base, FloatingElevation::Panel, dark),
        scale,
        dark,
        reduce_transparency,
    )
    .child(sheet_inner)
}

/// Standalone MenuBar Network Switcher popover body (`306 × 418 DIP`) anchored directly beneath
/// the top MenuBar network status icon. Reuses the exact Wi-Fi / Wired content builders and
/// interactions from the Control Center network floating sheets without any duplication.
fn network_menu_body(
    s: &PopoverState,
    net: &NetworkMenuState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let cc = &net.cc;
    let kind = match net.active_tab {
        NetworkMenuTab::Wifi => ControlCenterSheetKind::Wifi,
        NetworkMenuTab::Wired => ControlCenterSheetKind::Wired,
    };
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep_color = popover_separator(dark);
    let medallion_blue = cc_medallion_blue();
    let medallion_off = cc_medallion_inactive(dark);
    let caret_blue = accent_blue_for(dark);
    let emerald = srgb_rgba(48, 209, 88, 1.0);
    let item_card_bg = if dark {
        Color::WHITE.alpha(if reduce_transparency { 0.10 } else { 0.075 })
    } else {
        srgb_rgba(0, 0, 0, if reduce_transparency { 0.07 } else { 0.045 })
    };

    // 1. Top segmented switcher `[ 无线网络 | 有线网络 ]` (neutral elevated active pill, 10% accent discipline).
    let seg_trough = if dark {
        Color::WHITE.alpha(0.09)
    } else {
        srgb_rgba(0, 0, 0, 0.065)
    };
    let seg_active = if dark {
        Color::WHITE.alpha(0.20)
    } else {
        Color::WHITE.alpha(0.95)
    };
    let seg_tab = |tab_key: &'static str, label: &'static str, tab_kind: ControlCenterSheetKind| {
        let active = kind == tab_kind;
        let mut tab = row()
            .key(tab_key)
            .role("button")
            .label(label)
            .grow(1.0)
            .h_full()
            .center()
            .radius(7.5)
            .continuous_corners()
            .fill(if active {
                seg_active
            } else {
                Color::TRANSPARENT
            })
            .hit()
            .on_press(move |state: &mut PopoverState| {
                state.switch_cc_network_sheet(tab_kind);
            });
        if active && !dark {
            tab = tab.box_shadow(Shadow::core_animation(
                0.0,
                1.0,
                2.5,
                Color::BLACK.alpha(0.10),
            ));
        }
        tab.child(
            text(label)
                .font(TextStyle::new(11.5, if active { 640.0 } else { 520.0 }))
                .color(if active { primary } else { muted }),
        )
    };
    let network_switcher = row()
        .key("cc-net-sheet-switcher")
        .w_full()
        .h(28.0)
        .padding(2.5)
        .gap(2.0)
        .radius(10.0)
        .continuous_corners()
        .fill(seg_trough)
        .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.14 }))
        .child(seg_tab(
            "cc-net-tab-wifi",
            strings.cc_wireless_network,
            ControlCenterSheetKind::Wifi,
        ))
        .child(seg_tab(
            "cc-net-tab-wired",
            strings.cc_wired_network,
            ControlCenterSheetKind::Wired,
        ));

    // 2. Header (`36×36 DIP` circular master toggle + bold title + live subtitle + status badge).
    let (header_title, header_subtitle, header_active, header_icon, header_dimmed): (
        &'static str,
        String,
        bool,
        &'static Icon,
        bool,
    ) = match net.active_tab {
        NetworkMenuTab::Wired => {
            let active =
                cc.ethernet_connected || cc.ethernet_adapters.iter().any(|a| a.connected);
            (
                strings.cc_wired_network,
                format_wired_subtitle(cc),
                active,
                &ETHERNET_RJ45_ICON,
                !cc.ethernet_admin_enabled && !active,
            )
        }
        NetworkMenuTab::Wifi => {
            let active = cc.wifi_adapter_present && (cc.wifi_connected || cc.wifi_radio_on);
            (
                strings.cc_wireless_network,
                format_wifi_subtitle(cc),
                active,
                wifi_signal_icon_for_bars(
                    cc.wifi_adapter_present,
                    cc.wifi_radio_on,
                    cc.wifi_connected,
                    cc.wifi_signal_bars,
                ),
                !cc.wifi_adapter_present,
            )
        }
    };

    let master_toggle = el()
        .key("cc-sheet-master-toggle")
        .role("button")
        .label(header_title)
        .size(
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
            CC_FLOATING_SHEET_HEADER_CIRCLE_DIP,
        )
        .radius(CC_FLOATING_SHEET_HEADER_CIRCLE_DIP * 0.5)
        .center()
        .fill(if header_active {
            medallion_blue
        } else {
            medallion_off
        })
        .border(1.0, Color::WHITE.alpha(if header_active { 0.22 } else { 0.10 }))
        .opacity(if header_dimmed { 0.52 } else { 1.0 })
        .hit()
        .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| match kind {
            ControlCenterSheetKind::Wired => state.trigger_wired_circle_toggle(Some(tx)),
            ControlCenterSheetKind::Wifi => state.trigger_wifi_circle_toggle(),
            _ => {}
        })
        .child(icon(header_icon, 17.0).color(if header_active {
            Color::WHITE.alpha(0.98)
        } else {
            secondary
        }));

    let mut header_row = row()
        .key("cc-sheet-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(master_toggle)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(header_title)
                        .font(TextStyle::new(14.5, 660.0))
                        .color(primary)
                        .truncate(),
                )
                .child(
                    text(header_subtitle)
                        .key("cc-sheet-header-subtitle")
                        .font(TextStyle::new(11.0, 480.0))
                        .color(muted)
                        .truncate(),
                ),
        );

    if net.active_tab == NetworkMenuTab::Wired && cc.ethernet_tun_proxy_active {
        header_row = header_row.child(
            row()
                .key("cc-wired-tun-badge")
                .h(20.0)
                .px(7.0)
                .gap(4.5)
                .center_y()
                .radius(10.0)
                .fill(emerald.alpha(0.16))
                .border(1.0, emerald.alpha(0.32))
                .child(el().size(5.5, 5.5).radius(2.75).fill(emerald))
                .child(
                    text(strings.cc_tun_proxy_active)
                        .font(TextStyle::new(9.8, 600.0))
                        .color(if dark {
                            srgb_rgba(110, 238, 144, 0.96)
                        } else {
                            srgb_rgba(22, 130, 56, 0.98)
                        }),
                ),
        );
    } else if net.active_tab == NetworkMenuTab::Wifi && cc.wifi_scanning {
        header_row = header_row.child(
            text(strings.cc_scanning)
                .key("cc-sheet-scanning-badge")
                .font(TextStyle::new(10.5, 520.0))
                .color(muted),
        );
    }

    // 3. Scrollable Content Body (`ScrollFade::feather(18.0)`).
    let content_list = match net.active_tab {
        NetworkMenuTab::Wired => build_wired_sheet_content(s, cc, dark, item_card_bg, emerald),
        NetworkMenuTab::Wifi => {
            build_wifi_sheet_content(s, cc, dark, item_card_bg, hover_bg, medallion_blue, caret_blue)
        }
    };
    let scroll_body = col()
        .key("cc-sheet-scroll-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(content_list);

    // 4. Bottom Settings Footer Row (ONLY location permitted to open `ms-settings:`).
    let footer_label = match net.active_tab {
        NetworkMenuTab::Wired => strings.cc_open_ethernet_settings,
        NetworkMenuTab::Wifi => strings.cc_open_wifi_settings,
    };
    let settings_footer = col()
        .key("cc-sheet-footer-wrap")
        .w_full()
        .gap(6.0)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(
            row()
                .key("cc-sheet-settings-footer")
                .role("button")
                .label(footer_label)
                .w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(8.0)
                .continuous_corners()
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    let cb = match kind {
                        ControlCenterSheetKind::Wired => &state.callbacks.on_open_ethernet_settings,
                        ControlCenterSheetKind::Wifi => &state.callbacks.on_open_wifi_settings,
                        _ => &None,
                    };
                    if let Some(f) = cb {
                        f();
                    }
                    if let Some(dismiss) = &state.callbacks.on_dismiss {
                        dismiss();
                    }
                })
                .child(
                    text(footer_label)
                        .font(TextStyle::new(12.0, 520.0))
                        .color(secondary)
                        .truncate(),
                )
                .child(spacer())
                .child(icon(&CC_CHEVRON_RIGHT_ICON, 12.0).color(muted)),
        );

    col()
        .key("popover-network-menu")
        .w_full()
        .h_full()
        .px(12.0)
        .py(11.0)
        .gap(8.0)
        .child(network_switcher)
        .child(header_row)
        .child(el().w_full().h(1.0).fill(sep_color))
        .child(scroll_body)
        .child(settings_footer)
}

fn build_wired_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    emerald: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let hover_bg = popover_hover_fill(dark);

    let mut list = col().key("cc-wired-list").w_full().gap(8.0).py(2.0);

    if let Some(hint) = cc
        .wired_permission_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-wired-permission-banner")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(10.0)
                .continuous_corners()
                .fill(srgb_rgba(255, 189, 46, if dark { 0.16 } else { 0.14 }))
                .border(1.0, srgb_rgba(255, 189, 46, 0.30))
                .child(
                    text(hint)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(if dark {
                            srgb_rgba(255, 224, 140, 0.96)
                        } else {
                            srgb_rgba(148, 92, 0, 0.96)
                        }),
                ),
        );
    }

    if cc.ethernet_adapters.is_empty() {
        return list.child(
            col()
                .key("cc-wired-empty")
                .w_full()
                .py(36.0)
                .gap(8.0)
                .center()
                .child(icon(&ETHERNET_RJ45_ICON, 28.0).color(muted.alpha(0.65)))
                .child(
                    text(strings.cc_no_wired_adapter)
                        .font(TextStyle::new(12.0, 520.0))
                        .color(muted),
                ),
        );
    }

    for (idx, adapter) in cc.ethernet_adapters.iter().enumerate() {
        let speed_text = if adapter.connected {
            if !adapter.speed_detail.is_empty() {
                adapter.speed_detail.as_str()
            } else {
                strings.cc_connected
            }
        } else if !adapter.admin_enabled {
            strings.cc_disabled
        } else {
            strings.cc_unplugged
        };

        let mut card = col()
            .key(format!("cc-wired-adapter-card-{idx}"))
            .w_full()
            .px(10.0)
            .py(9.0)
            .gap(6.0)
            .radius(12.0)
            .continuous_corners()
            .fill(item_card_bg)
            .border(1.0, Color::WHITE.alpha(if dark { 0.08 } else { 0.12 }))
            .child(
                row()
                    .w_full()
                    .gap(7.0)
                    .center_y()
                    .child(
                        el().size(7.0, 7.0)
                            .radius(3.5)
                            .fill(if adapter.connected { emerald } else { muted.alpha(0.45) }),
                    )
                    .child(
                        text(adapter.name.as_str())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(TextStyle::new(12.2, 640.0))
                            .color(primary),
                    )
                    .child(
                        el().h(19.0)
                            .px(6.5)
                            .center()
                            .radius(6.5)
                            .fill(if adapter.connected {
                                emerald.alpha(0.16)
                            } else {
                                Color::WHITE.alpha(if dark { 0.08 } else { 0.06 })
                            })
                            .child(
                                text(speed_text)
                                    .font(TextStyle::new(10.2, 600.0).features("'tnum' 1"))
                                    .color(if adapter.connected {
                                        if dark {
                                            srgb_rgba(116, 240, 148, 0.98)
                                        } else {
                                            srgb_rgba(20, 132, 54, 0.98)
                                        }
                                    } else {
                                        muted
                                    }),
                            ),
                    ),
            );

        // IPv4 row with `[ 复制 IP ]` quick pill flashing `"已复制"`.
        if let Some(ref ipv4) = adapter.ipv4_address {
            let ip_clone = ipv4.clone();
            let is_copied = s
                .cc_copied_ip_flash
                .as_ref()
                .is_some_and(|(copied_ip, _)| copied_ip == ipv4);
            let copy_btn = row()
                .key(format!("cc-wired-copy-ip-{idx}"))
                .role("button")
                .label(if is_copied {
                    strings.cc_copied
                } else {
                    strings.cc_copy_ip
                })
                .h(20.0)
                .px(6.5)
                .gap(4.0)
                .center_y()
                .radius(6.5)
                .fill(if is_copied {
                    emerald.alpha(0.20)
                } else if dark {
                    Color::WHITE.alpha(0.11)
                } else {
                    srgb_rgba(0, 0, 0, 0.07)
                })
                .hover(if is_copied { emerald.alpha(0.24) } else { hover_bg })
                .hit()
                .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                    if let Some(cb) = &state.callbacks.on_copy_ip {
                        cb(&ip_clone);
                    }
                    let expiry = state.clock_now + 1.4;
                    state.cc_copied_ip_flash = Some((ip_clone.clone(), expiry));
                    tx.wake_after(Duration::from_millis(1400));
                })
                .child(
                    icon(
                        if is_copied {
                            &CC_CHECKMARK_ICON
                        } else {
                            &COPY_ICON
                        },
                        10.5,
                    )
                    .color(if is_copied { emerald } else { secondary }),
                )
                .child(
                    text(if is_copied {
                        strings.cc_copied
                    } else {
                        strings.cc_copy_ip
                    })
                    .font(TextStyle::new(10.0, 580.0))
                    .color(if is_copied {
                        if dark {
                            srgb_rgba(120, 242, 152, 0.98)
                        } else {
                            srgb_rgba(20, 132, 54, 0.98)
                        }
                    } else {
                        primary
                    }),
                );

            card = card.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(strings.cc_ipv4)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(ipv4.as_str())
                            .font(TextStyle::new(11.2, 580.0).features("'tnum' 1"))
                            .color(primary),
                    )
                    .child(copy_btn),
            );
        }

        if let Some(ref gw) = adapter.gateway_ipv4 {
            card = card.child(
                row()
                    .w_full()
                    .center_y()
                    .child(
                        text(strings.cc_gateway)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(gw.as_str())
                            .font(TextStyle::new(11.0, 520.0).features("'tnum' 1"))
                            .color(secondary),
                    ),
            );
        }

        if !adapter.dns_servers.is_empty() {
            let dns_joined = adapter
                .dns_servers
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            card = card.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(strings.cc_dns)
                            .font(TextStyle::new(10.8, 500.0))
                            .color(muted),
                    )
                    .child(spacer())
                    .child(
                        text(dns_joined)
                            .truncate()
                            .font(TextStyle::new(10.8, 500.0).features("'tnum' 1"))
                            .color(secondary),
                    ),
            );
        }

        // Bottom line: Friendly name + DHCP/Static badge
        let mode_label = if adapter.dhcp_enabled {
            strings.cc_dhcp
        } else {
            strings.cc_static_ip
        };
        card = card.child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(adapter.friendly_name.as_str())
                        .font(TextStyle::new(10.2, 480.0))
                        .color(muted)
                        .truncate(),
                )
                .child(spacer())
                .child(
                    el().h(17.0)
                        .px(6.0)
                        .center()
                        .radius(5.0)
                        .fill(if dark {
                            Color::WHITE.alpha(0.09)
                        } else {
                            srgb_rgba(0, 0, 0, 0.06)
                        })
                        .child(
                            text(mode_label)
                                .font(TextStyle::new(9.8, 580.0))
                                .color(secondary),
                        ),
                ),
        );

        list = list.child(card);
    }

    list
}

#[allow(clippy::too_many_arguments)]
fn build_wifi_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    caret_blue: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    if !cc.wifi_adapter_present {
        return col()
            .key("cc-wifi-no-adapter")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(muted.alpha(0.70)))
            .child(
                text(strings.cc_no_wifi_adapter_detail)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(muted),
            );
    }

    if !cc.wifi_radio_on {
        return col()
            .key("cc-wifi-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&WIFI_OFF_SLASH_ICON, 30.0).color(muted.alpha(0.70)))
            .child(
                text(strings.cc_wifi_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
            );
    }

    let mut list = col().key("cc-wifi-list").w_full().gap(6.0).py(2.0);

    if let Some(err) = s
        .wifi_password_error
        .as_deref()
        .or(cc.wifi_status_error.as_deref())
        .filter(|e| !e.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-wifi-error-banner")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(10.0)
                .continuous_corners()
                .fill(destructive_red().alpha(0.16))
                .border(1.0, destructive_red().alpha(0.32))
                .child(
                    text(err)
                        .font(TextStyle::new(11.0, 540.0))
                        .color(destructive_red_for(dark)),
                ),
        );
    }

    let known: Vec<&WifiNetworkViewItem> = cc
        .wifi_networks
        .iter()
        .filter(|n| n.connected || n.has_profile)
        .collect();
    let others: Vec<&WifiNetworkViewItem> = cc
        .wifi_networks
        .iter()
        .filter(|n| !n.connected && !n.has_profile)
        .collect();

    if known.is_empty() && others.is_empty() {
        return list.child(
            col()
                .key("cc-wifi-empty")
                .w_full()
                .py(38.0)
                .gap(8.0)
                .center()
                .child(icon(&WIFI_BARS_3_ICON, 26.0).color(muted.alpha(0.6)))
                .child(
                    text(if cc.wifi_scanning {
                        strings.cc_scanning
                    } else {
                        strings.cc_no_wifi_networks
                    })
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
                ),
        );
    }

    let render_wifi_row = |idx: usize, prefix: &'static str, net: &WifiNetworkViewItem| -> El {
        let is_connecting = cc
            .wifi_connecting_ssid
            .as_deref()
            .is_some_and(|c| c == net.ssid);
        let is_pw_target = s
            .wifi_password_target_ssid
            .as_deref()
            .is_some_and(|t| t == net.ssid);
        let sig_icon = wifi_signal_icon_for_bars(true, true, true, Some(net.signal_bars));

        let ssid_click = net.ssid.clone();
        let sec_click = net.security_tag.clone();
        let cipher_click = net.cipher_tag.clone();
        let guid_click = net.interface_guid_u128;
        let is_connected = net.connected;
        let has_profile = net.has_profile;
        let is_secured = net.secured;

        let mut row_el = row()
            .key(format!("cc-wifi-{prefix}-{idx}"))
            .role("button")
            .label(net.ssid.clone())
            .w_full()
            .h(38.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(10.0)
            .continuous_corners()
            .fill(if is_connected || is_pw_target {
                item_card_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(hover_bg)
            .hit()
            .on_press_tx(move |state: &mut PopoverState, tx: &mut Tx| {
                if is_connected {
                    return;
                }
                if has_profile || !is_secured {
                    state.close_wifi_password(true);
                    if let Some(inner) = state.control_center_mut() {
                        inner.wifi_connecting_ssid = Some(ssid_click.clone());
                        inner.wifi_status_error = None;
                    }
                    if has_profile {
                        if let Some(cb) = &state.callbacks.on_wifi_connect_saved {
                            cb(&ssid_click, guid_click);
                        }
                    } else if let Some(cb) = &state.callbacks.on_wifi_connect_password {
                        cb(&ssid_click, &[], &sec_click, &cipher_click, guid_click);
                    }
                } else {
                    state.open_wifi_password_for(
                        ssid_click.clone(),
                        sec_click.clone(),
                        cipher_click.clone(),
                        guid_click,
                        Some(tx),
                    );
                }
            })
            .child(
                el().size(24.0, 24.0)
                    .center()
                    .radius(12.0)
                    .fill(if is_connected {
                        medallion_blue
                    } else if dark {
                        Color::WHITE.alpha(0.11)
                    } else {
                        srgb_rgba(0, 0, 0, 0.07)
                    })
                    .child(icon(sig_icon, 13.0).color(if is_connected {
                        Color::WHITE
                    } else {
                        secondary
                    })),
            )
            .child(
                text(net.ssid.as_str())
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .font(TextStyle::new(12.2, if is_connected { 640.0 } else { 520.0 }))
                    .color(primary),
            );

        if !net.phy_generation.is_empty() {
            row_el = row_el.child(
                el().h(16.0)
                    .px(5.0)
                    .center()
                    .radius(5.0)
                    .fill(if dark {
                        Color::WHITE.alpha(0.10)
                    } else {
                        srgb_rgba(0, 0, 0, 0.065)
                    })
                    .child(
                        text(net.phy_generation.as_str())
                            .font(TextStyle::new(9.2, 580.0))
                            .color(muted),
                    ),
            );
        }

        if net.secured {
            row_el = row_el.child(icon(&WIFI_LOCK_ICON, 11.5).color(muted.alpha(0.85)));
        }

        if is_connected {
            row_el = row_el.child(
                row()
                    .key(format!("cc-wifi-disconnect-{idx}"))
                    .role("button")
                    .label(strings.cc_disconnect)
                    .h(22.0)
                    .px(8.0)
                    .center()
                    .radius(7.0)
                    .fill(if dark {
                        Color::WHITE.alpha(0.13)
                    } else {
                        srgb_rgba(0, 0, 0, 0.08)
                    })
                    .hover(hover_bg)
                    .hit()
                    .on_press(|state: &mut PopoverState| {
                        if let Some(inner) = state.control_center_mut() {
                            inner.wifi_connected = false;
                            inner.wifi_ssid = None;
                            for item in &mut inner.wifi_networks {
                                item.connected = false;
                            }
                        }
                        if let Some(cb) = &state.callbacks.on_wifi_disconnect {
                            cb();
                        }
                    })
                    .child(
                        text(strings.cc_disconnect)
                            .font(TextStyle::new(10.5, 580.0))
                            .color(primary),
                    ),
            );
        } else if is_connecting {
            row_el = row_el.child(
                text(strings.cc_connecting)
                    .font(TextStyle::new(10.5, 520.0))
                    .color(muted),
            );
        }

        if !is_pw_target {
            return row_el;
        }

        // Inline password drawer directly beneath the selected secured SSID.
        let pw_field = text_input(&s.wifi_password_edit, TextStyle::new(12.2, 480.0))
            .key("cc-wifi-password-input")
            .label(strings.cc_password_placeholder)
            .single_line()
            .secure()
            .revealed(s.wifi_password_revealed)
            .grow(1.0)
            .min_w(0.0)
            .color(primary)
            .caret(caret_blue, caret_blue.alpha(0.32))
            .placeholder(strings.cc_password_placeholder, muted)
            .on_edit(|state: &mut PopoverState| &mut state.wifi_password_edit)
            .on_input_key(|state: &mut PopoverState, ev: &KeyEvent, _tx: &mut Tx| {
                if ev.key == Key::Enter {
                    state.submit_wifi_password();
                    return true;
                }
                if ev.key == Key::Escape {
                    state.close_wifi_password(true);
                    return true;
                }
                false
            });

        let reveal_btn = el()
            .key("cc-wifi-password-reveal")
            .role("button")
            .size(22.0, 22.0)
            .center()
            .radius(6.0)
            .hover(hover_bg)
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.wifi_password_revealed = !state.wifi_password_revealed;
            })
            .child(
                icon(
                    if s.wifi_password_revealed {
                        &EYE_OPEN_ICON
                    } else {
                        &EYE_CLOSED_ICON
                    },
                    13.0,
                )
                .color(muted),
            );

        let pw_input_box = row()
            .key("cc-wifi-password-box")
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .continuous_corners()
            .fill(if dark {
                srgb_rgba(16, 18, 24, 0.88)
            } else {
                srgb_rgba(255, 255, 255, 0.96)
            })
            .border(1.5, medallion_blue.alpha(0.88))
            .child(pw_field)
            .child(reveal_btn);

        // Strict HIG button order: `[ Cancel ]` on the LEFT, `[ Join ]` primary CTA (`#007AFF`) on the RIGHT.
        let cancel_btn = row()
            .key("cc-wifi-password-cancel")
            .role("button")
            .label(strings.cc_cancel)
            .h(26.0)
            .px(12.0)
            .center()
            .radius(7.5)
            .continuous_corners()
            .fill(if dark {
                Color::WHITE.alpha(0.12)
            } else {
                srgb_rgba(0, 0, 0, 0.08)
            })
            .hover(hover_bg)
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.close_wifi_password(true);
            })
            .child(
                text(strings.cc_cancel)
                    .font(TextStyle::new(11.5, 560.0))
                    .color(primary),
            );

        let join_btn = row()
            .key("cc-wifi-password-join")
            .role("button")
            .label(strings.cc_join)
            .h(26.0)
            .px(14.0)
            .center()
            .radius(7.5)
            .continuous_corners()
            .fill(medallion_blue)
            .hover(medallion_blue.mix(Color::WHITE, 0.14))
            .hit()
            .on_press(|state: &mut PopoverState| {
                state.submit_wifi_password();
            })
            .child(
                text(strings.cc_join)
                    .font(TextStyle::new(11.5, 640.0))
                    .color(Color::WHITE),
            );

        let drawer = col()
            .key("cc-wifi-password-drawer")
            .w_full()
            .px(8.0)
            .py(8.0)
            .gap(8.0)
            .radius(10.0)
            .continuous_corners()
            .fill(if dark {
                Color::WHITE.alpha(0.065)
            } else {
                srgb_rgba(0, 0, 0, 0.04)
            })
            .border(1.0, Color::WHITE.alpha(if dark { 0.10 } else { 0.12 }))
            .child(pw_input_box)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(spacer())
                    .child(cancel_btn)
                    .child(join_btn),
            );

        col().w_full().gap(4.0).child(row_el).child(drawer)
    };

    if !known.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(2.0).child(
                text(strings.cc_known_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );
        for (idx, net) in known.iter().enumerate() {
            list = list.child(render_wifi_row(idx, "known", net));
        }
    }

    if !others.is_empty() {
        list = list.child(
            row().w_full().px(4.0).pt(4.0).child(
                text(strings.cc_other_networks)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );
        for (idx, net) in others.iter().enumerate() {
            list = list.child(render_wifi_row(idx, "other", net));
        }
    }

    list
}

fn build_bluetooth_sheet_content(
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    if !cc.bluetooth_available {
        return col()
            .key("cc-bt-unavailable")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(muted.alpha(0.6)))
            .child(
                text(strings.cc_bluetooth_unavailable)
                    .font(TextStyle::new(12.2, 540.0))
                    .color(muted),
            );
    }

    if !cc.bluetooth_enabled {
        return col()
            .key("cc-bt-off-state")
            .w_full()
            .py(46.0)
            .gap(10.0)
            .center()
            .child(icon(&BLUETOOTH_ICON, 28.0).color(muted.alpha(0.6)))
            .child(
                text(strings.cc_bt_off_hint)
                    .font(TextStyle::new(12.0, 520.0))
                    .color(muted),
            );
    }

    let mut list = col().key("cc-bt-list").w_full().gap(6.0).py(2.0);

    if let Some(hint) = cc
        .bluetooth_status_hint
        .as_deref()
        .filter(|h| !h.trim().is_empty())
    {
        list = list.child(
            row()
                .key("cc-bt-status-hint")
                .w_full()
                .px(10.0)
                .py(6.0)
                .radius(9.0)
                .fill(item_card_bg)
                .child(
                    text(hint)
                        .font(TextStyle::new(10.8, 500.0))
                        .color(secondary),
                ),
        );
    }

    // Section 1: My Devices (paired, ContainerId-deduplicated).
    list = list.child(
        row().w_full().px(4.0).pt(2.0).child(
            text(strings.cc_my_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(muted),
        ),
    );
    if cc.bluetooth_paired_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-bt-my-empty")
                .w_full()
                .h(32.0)
                .px(8.0)
                .center_y()
                .child(
                    text(strings.cc_bt_no_paired)
                        .font(TextStyle::new(11.5, 480.0))
                        .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_paired_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let container_id = dev.container_id.clone();
            let is_connected = dev.is_connected;
            let glyph = if dev.is_audio {
                &BT_AUDIO_ICON
            } else {
                &BT_DEVICE_ICON
            };
            let status_text = if dev.is_connecting {
                strings.cc_connecting.to_string()
            } else if dev.is_connected {
                match dev.battery_percent {
                    Some(pct) => format!("{} · {pct}%", strings.cc_connected),
                    None => strings.cc_connected.to_string(),
                }
            } else {
                strings.cc_bt_not_connected.to_string()
            };

            let dev_row = row()
                .key(format!("cc-bt-paired-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(42.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(if is_connected {
                    item_card_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content
                        && let Some(item) = inner
                            .bluetooth_paired_devices
                            .iter_mut()
                            .find(|d| d.id == dev_id)
                    {
                        item.is_connecting = true;
                    }
                    if let Some(cb) = &state.callbacks.on_bt_toggle_device {
                        cb(&dev_id, container_id.as_deref(), is_connected);
                    }
                })
                .child(
                    el().size(28.0, 28.0)
                        .center()
                        .radius(14.0)
                        .fill(if is_connected {
                            medallion_blue
                        } else {
                            medallion_off
                        })
                        .child(icon(glyph, 14.5).color(if is_connected {
                            Color::WHITE
                        } else {
                            secondary
                        })),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.5)
                        .child(
                            text(dev.name.as_str())
                                .font(TextStyle::new(12.2, if is_connected { 640.0 } else { 540.0 }))
                                .color(primary)
                                .truncate(),
                        )
                        .child(
                            text(status_text)
                                .font(TextStyle::new(10.4, 480.0))
                                .color(if dev.is_connecting {
                                    secondary
                                } else if is_connected {
                                    medallion_blue.mix(Color::WHITE, if dark { 0.35 } else { 0.0 })
                                } else {
                                    muted
                                })
                                .truncate(),
                        ),
                );
            list = list.child(dev_row);
        }
    }

    // Section 2: Other Devices (nearby scan active ONLY while Bluetooth sheet is open).
    list = list.child(
        row().w_full().px(4.0).pt(6.0).child(
            text(strings.cc_other_devices)
                .font(TextStyle::new(10.5, 620.0))
                .color(muted),
        ),
    );
    if cc.bluetooth_nearby_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-bt-nearby-empty")
                .w_full()
                .h(32.0)
                .px(8.0)
                .center_y()
                .child(
                    text(if cc.bluetooth_scanning_nearby {
                        strings.cc_scanning
                    } else {
                        strings.cc_bt_no_nearby
                    })
                    .font(TextStyle::new(11.5, 480.0))
                    .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.bluetooth_nearby_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let glyph = if dev.is_audio {
                &BT_AUDIO_ICON
            } else {
                &BT_DEVICE_ICON
            };
            let nearby_row = row()
                .key(format!("cc-bt-nearby-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(38.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content
                        && let Some(item) = inner
                            .bluetooth_nearby_devices
                            .iter_mut()
                            .find(|d| d.id == dev_id)
                    {
                        item.is_connecting = true;
                    }
                    if let Some(cb) = &state.callbacks.on_bt_pair_device {
                        cb(&dev_id);
                    }
                })
                .child(
                    el().size(26.0, 26.0)
                        .center()
                        .radius(13.0)
                        .fill(medallion_off)
                        .child(icon(glyph, 13.5).color(secondary)),
                )
                .child(
                    text(dev.name.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(TextStyle::new(12.0, 520.0))
                        .color(primary),
                )
                .child(
                    el().h(22.0)
                        .px(8.0)
                        .center()
                        .radius(7.0)
                        .fill(if dark {
                            Color::WHITE.alpha(0.12)
                        } else {
                            srgb_rgba(0, 0, 0, 0.07)
                        })
                        .child(
                            text(if dev.is_connecting {
                                strings.cc_bt_pairing
                            } else {
                                strings.cc_bt_pair
                            })
                            .font(TextStyle::new(10.5, 580.0))
                            .color(primary),
                        ),
                );
            list = list.child(nearby_row);
        }
    }

    list
}

#[allow(clippy::too_many_arguments)]
fn build_sound_sheet_content(
    s: &PopoverState,
    cc: &ControlCenterState,
    dark: bool,
    item_card_bg: Color,
    hover_bg: Color,
    medallion_blue: Color,
    medallion_off: Color,
    reduce_transparency: bool,
    reduce_motion: bool,
) -> El {
    let strings = cc.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);

    let vol = cc.volume_percent.min(100);
    let track_w = CC_FLOATING_SHEET_WIDTH_DIP - 24.0;
    let track_h = 24.0_f32;
    let thumb_inset = 2.0_f32;
    let pointer_thumb_size = 20.0_f32;
    let visual_travel_w = (track_w - CC_SLIDER_THUMB_REST_W_DIP - thumb_inset * 2.0).max(1.0);
    let thumb_center_x =
        thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5 + visual_travel_w * (f32::from(vol) / 100.0);
    let fill_w = (thumb_center_x - thumb_inset + CC_SLIDER_THUMB_REST_W_DIP * 0.5)
        .clamp(CC_SLIDER_THUMB_REST_W_DIP, track_w - 4.0);
    let fill_color = if cc.is_muted {
        Color::WHITE.alpha(0.32)
    } else if dark {
        Color::WHITE.alpha(0.92)
    } else {
        medallion_blue
    };

    let sheet_slider = el()
        .key("cc-sheet-volume-slider")
        .role("slider")
        .label(strings.cc_sound)
        .size(track_w, track_h)
        .hit()
        .on_drag(move |state: &mut PopoverState, d: &mut Drag, _tx: &mut Tx| {
            if d.phase == Phase::Up {
                state.active_slider_drag = false;
                state.active_slider_target = None;
                if d.cancelled() {
                    return;
                }
            } else {
                state.active_slider_drag = true;
                state.active_slider_target = Some(ControlCenterSliderKind::Volume);
            }
            let min_center = thumb_inset + pointer_thumb_size * 0.5;
            let span = (d.w - pointer_thumb_size - thumb_inset * 2.0).max(1.0);
            let frac = ((d.x - min_center) / span).clamp(0.0, 1.0);
            state.apply_volume_from_fraction(frac);
        })
        .child(
            el().absolute(0.0, 0.0)
                .size(track_w, track_h)
                .radius(12.0)
                .clip_rounded(12.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(track_w, track_h)
                        .radius(12.0)
                        .fill(cc_slider_trough(dark))
                        .border(1.0, Color::WHITE.alpha(0.09)),
                )
                .children((vol > 0).then(|| {
                    el().absolute(thumb_inset, thumb_inset)
                        .size(fill_w, pointer_thumb_size)
                        .radius(pointer_thumb_size * 0.5)
                        .fill(fill_color)
                })),
        )
        .child(build_cc_slider_thumb(
            "cc-sheet-volume-thumb",
            thumb_center_x,
            track_w,
            track_h,
            s.active_slider_drag,
            Color::WHITE,
            dark,
            reduce_transparency,
            reduce_motion,
        ));

    let mut list = col()
        .key("cc-sound-sheet-list")
        .w_full()
        .gap(8.0)
        .py(4.0)
        .child(sheet_slider)
        .child(
            row().w_full().px(4.0).pt(4.0).child(
                text(strings.cc_output_devices)
                    .font(TextStyle::new(10.5, 620.0))
                    .color(muted),
            ),
        );

    if cc.audio_output_devices.is_empty() {
        list = list.child(
            row()
                .key("cc-sound-output-empty")
                .w_full()
                .h(34.0)
                .px(8.0)
                .center_y()
                .child(
                    text(strings.cc_no_output_devices)
                        .font(TextStyle::new(11.8, 480.0))
                        .color(muted),
                ),
        );
    } else {
        for (idx, dev) in cc.audio_output_devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let is_default = dev.is_default;
            let mut dev_row = row()
                .key(format!("cc-sound-output-{idx}"))
                .role("button")
                .label(dev.name.clone())
                .w_full()
                .h(38.0)
                .px(8.0)
                .gap(9.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(if is_default {
                    item_card_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(hover_bg)
                .hit()
                .on_press(move |state: &mut PopoverState| {
                    if let PopoverContent::ControlCenter(inner) = &mut state.content {
                        for item in &mut inner.audio_output_devices {
                            item.is_default = item.id == dev_id;
                        }
                    }
                    if let Some(cb) = &state.callbacks.on_select_audio_output {
                        cb(&dev_id);
                    }
                })
                .child(
                    el().size(24.0, 24.0)
                        .center()
                        .radius(12.0)
                        .fill(if is_default {
                            medallion_blue
                        } else {
                            medallion_off
                        })
                        .child(icon(&SPEAKER_ICON, 12.5).color(if is_default {
                            Color::WHITE
                        } else {
                            secondary
                        })),
                )
                .child(
                    text(dev.name.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(TextStyle::new(12.0, if is_default { 640.0 } else { 520.0 }))
                        .color(if is_default { primary } else { secondary }),
                );
            if is_default {
                dev_row = dev_row.child(
                    icon(&CC_CHECKMARK_ICON, 13.5)
                        .key(format!("cc-sound-output-check-{idx}"))
                        .color(medallion_blue),
                );
            }
            list = list.child(dev_row);
        }
    }

    list
}

fn render_notification_icon_badge(
    icon_key: &str,
    app_name: &str,
    size_dip: f32,
    radius_dip: f32,
    icon_map: &HashMap<String, Pixels>,
    dark: bool,
) -> El {
    if !icon_key.is_empty()
        && let Some(px) = icon_map.get(icon_key)
    {
        return el()
            .size(size_dip, size_dip)
            .radius(radius_dip)
            .clip_rounded(radius_dip)
            .pixels_fit(px, SurfaceFit::Fit)
            .motion(Spring::NONE);
    }
    let monogram = fallback_monogram(app_name, icon_key);
    let (top, bot) = fallback_tile_gradient(app_name);
    el().size(size_dip, size_dip)
        .center()
        .radius(radius_dip)
        .continuous_corners()
        .gradient(top, bot)
        .border(
            1.0,
            if dark {
                Color::WHITE.alpha(0.16)
            } else {
                srgb_rgba(0, 0, 0, 0.12)
            },
        )
        .child(
            text(monogram)
                .font(TextStyle::new((size_dip * 0.56).max(9.0), 650.0))
                .color(Color::WHITE.alpha(0.95))
                .motion(Spring::NONE),
        )
}

fn notification_center_body(
    nc: &NotificationCenterState,
    notification_icons: &HashMap<String, Pixels>,
    dark: bool,
    reduce_transparency: bool,
    motion_profile: ShellMotionProfile,
) -> El {
    let strings = nc.locale.strings();
    let reduce_motion = motion_profile.reduce_motion;
    let (press_down_anim, press_up_anim) = glass_press_motion_pair(motion_profile);
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let sep = popover_separator(dark);
    let hover_bg = popover_hover_fill(dark);
    let pill_press = cc_pill_press_energize_fill(dark, reduce_transparency);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_border = popover_card_border(dark);
    let card_hover_bg = if dark {
        Color::WHITE.alpha(0.11)
    } else {
        srgb_rgba(0, 0, 0, 0.07)
    };
    let dnd_active_bg = accent_blue();

    // 1. Header bar: Title + count + DND moon button + "Clear All" pill.
    let mut header_left = row().gap(6.0).center_y().child(
        text(strings.nc_title)
            .font(TextStyle::new(15.0, 660.0))
            .color(primary)
            .motion(Spring::NONE),
    );
    if !nc.items.is_empty() {
        header_left = header_left.child(
            el().key("nc-count-pill")
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(if dark {
                    Color::WHITE.alpha(0.12)
                } else {
                    srgb_rgba(0, 0, 0, 0.08)
                })
                .child(
                    text(nc.items.len().to_string())
                        .font(TextStyle::new(10.5, 620.0).features("'tnum' 1"))
                        .color(secondary)
                        .motion(Spring::NONE),
                ),
        );
    }

    let dnd_btn = row()
        .key("nc-toggle-dnd")
        .role("button")
        .label(strings.cc_do_not_disturb)
        .size(26.0, 26.0)
        .center()
        .radius(13.0)
        .fill(if nc.do_not_disturb {
            dnd_active_bg
        } else if dark {
            Color::WHITE.alpha(0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        })
        .hover(if nc.do_not_disturb {
            dnd_active_bg
        } else {
            hover_bg
        })
        .press(pill_press)
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_PILL_SCALE
        })
        .press_motion(press_down_anim, press_up_anim)
        .hit()
        .on_press(|state: &mut PopoverState| {
            if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                inner.do_not_disturb = !inner.do_not_disturb;
            }
            if let Some(cb) = &state.callbacks.on_toggle_do_not_disturb {
                cb();
            }
        })
        .child(
            icon(&DND_MOON_ICON, 13.0)
                .color(if nc.do_not_disturb {
                    Color::WHITE
                } else {
                    secondary
                })
                .motion(Spring::NONE),
        );

    let mut header_right = row().gap(6.0).center_y().child(dnd_btn);
    if !nc.items.is_empty() {
        let clear_btn = row()
            .key("nc-clear-all")
            .role("button")
            .label(strings.nc_clear_all)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(13.0)
            .fill(if dark {
                Color::WHITE.alpha(0.10)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            })
            .hover(hover_bg)
            .press(pill_press)
            .press_scale(if reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(press_down_anim, press_up_anim)
            .hit()
            .on_press(|state: &mut PopoverState| {
                if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                    inner.items.clear();
                    inner.expanded_groups.clear();
                }
                if let Some(cb) = &state.callbacks.on_clear_all_notifications {
                    cb();
                }
            })
            .child(
                text(strings.nc_clear_all)
                    .font(TextStyle::new(11.5, 560.0))
                    .color(primary)
                    .motion(Spring::NONE),
            );
        header_right = header_right.child(clear_btn);
    }

    let header = row()
        .key("nc-header")
        .w_full()
        .h(NC_HEADER_HEIGHT_DIP)
        .px(4.0)
        .center_y()
        .child(header_left)
        .child(spacer())
        .child(header_right);

    // 2. Grouped notification list (or quiet empty state).
    let list_section: El = if nc.items.is_empty() {
        let empty_icon = if nc.do_not_disturb {
            &DND_MOON_ICON
        } else {
            &NC_BELL_ICON
        };
        let empty_title = if nc.do_not_disturb {
            strings.nc_empty_dnd_title
        } else {
            strings.nc_empty_title
        };
        col()
            .key("nc-empty-state")
            .w_full()
            .h(NC_EMPTY_HEIGHT_DIP)
            .center()
            .gap(8.0)
            .child(
                el().size(38.0, 38.0)
                    .center()
                    .radius(19.0)
                    .fill(if dark {
                        Color::WHITE.alpha(0.08)
                    } else {
                        srgb_rgba(0, 0, 0, 0.06)
                    })
                    .child(icon(empty_icon, 18.0).color(muted).motion(Spring::NONE)),
            )
            .child(
                text(empty_title)
                    .font(TextStyle::new(13.0, 600.0))
                    .color(primary)
                    .motion(Spring::NONE),
            )
            .child(
                text(strings.nc_empty_hint)
                    .font(TextStyle::new(11.0, 460.0))
                    .color(muted)
                    .motion(Spring::NONE),
            )
    } else {
        let (list_h, needs_scroll) = compute_notification_center_list_height_dip(nc);
        let groups = group_notification_items(&nc.items);
        let pill_bg = if dark {
            Color::WHITE.alpha(0.11)
        } else {
            srgb_rgba(0, 0, 0, 0.07)
        };

        let mut groups_col = col().key("nc-groups-col").w_full().gap(NC_GROUP_GAP_DIP);

        for (g_idx, grp) in groups.iter().enumerate() {
            let group_key = grp.group_key.clone();
            let is_expanded = nc.expanded_groups.iter().any(|k| k == &group_key);
            let total_in_group = grp.items.len();

            // Group header: `[16×16 app icon] App Name  [Show Less?] [× Clear Group]`
            let app_icon_el = render_notification_icon_badge(
                grp.icon_key,
                grp.app_name,
                16.0,
                4.0,
                notification_icons,
                dark,
            );

            let mut grp_header = row()
                .key(format!("nc-group-header-{g_idx}"))
                .w_full()
                .h(NC_GROUP_HEADER_HEIGHT_DIP)
                .px(4.0)
                .gap(7.0)
                .center_y()
                .child(app_icon_el)
                .child(
                    text(grp.app_name)
                        .font(TextStyle::new(12.0, 600.0))
                        .color(primary)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0)
                        .motion(Spring::NONE),
                );

            if is_expanded && total_in_group > 1 {
                let collapse_key = group_key.clone();
                grp_header = grp_header.child(
                    row()
                        .key(format!("nc-group-collapse-{g_idx}"))
                        .role("button")
                        .label(strings.nc_collapse_group)
                        .h(20.0)
                        .px(7.0)
                        .center()
                        .radius(10.0)
                        .fill(pill_bg)
                        .hover(hover_bg)
                        .press(pill_press)
                        .hit()
                        .on_press(move |state: &mut PopoverState| {
                            if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                                inner.expanded_groups.retain(|k| k != &collapse_key);
                            }
                            if let Some(cb) = &state.callbacks.on_toggle_notification_group {
                                cb(&collapse_key);
                            }
                        })
                        .child(
                            text(strings.nc_collapse_group)
                                .font(TextStyle::new(10.5, 560.0))
                                .color(secondary)
                                .motion(Spring::NONE),
                        ),
                );
            }

            let clear_group_key = group_key.clone();
            grp_header = grp_header.child(
                row()
                    .key(format!("nc-group-dismiss-{g_idx}"))
                    .role("button")
                    .label(strings.nc_dismiss_group)
                    .size(20.0, 20.0)
                    .center()
                    .radius(10.0)
                    .fill(Color::TRANSPARENT)
                    .hover(hover_bg)
                    .press(pill_press)
                    .hit()
                    .on_press(move |state: &mut PopoverState| {
                        if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                            inner.items.retain(|n| {
                                let k = if !n.group_key.trim().is_empty() {
                                    n.group_key.trim().to_ascii_lowercase()
                                } else {
                                    n.app_name.trim().to_ascii_lowercase()
                                };
                                k != clear_group_key
                            });
                            inner.expanded_groups.retain(|k| k != &clear_group_key);
                        }
                        if let Some(cb) = &state.callbacks.on_dismiss_notification_group {
                            cb(&clear_group_key);
                        }
                    })
                    .child(icon(&NC_DISMISS_X_ICON, 10.5).color(muted).motion(Spring::NONE)),
            );

            let visible_items: &[&NotificationItemView] = if is_expanded {
                &grp.items
            } else {
                &grp.items[..1]
            };

            let mut cards_col = col().w_full().gap(NC_CARD_GAP_DIP);
            for (c_idx, item) in visible_items.iter().enumerate() {
                let notif_id = item.id;
                let extra_count = if !is_expanded && total_in_group > 1 {
                    total_in_group - 1
                } else {
                    0
                };
                let card_h = notification_card_height_dip(item, extra_count > 0);
                let title_text = if !item.title.is_empty() {
                    item.title.as_str()
                } else if !item.body.is_empty() {
                    item.body.as_str()
                } else {
                    grp.app_name
                };
                let body_text = if !item.title.is_empty() {
                    item.body.as_str()
                } else {
                    ""
                };

                // Sibling 1: Top metadata row (relative time + independent single-dismiss `×`).
                let dismiss_btn = row()
                    .key(format!("nc-dismiss-{g_idx}-{c_idx}"))
                    .role("button")
                    .label(strings.nc_dismiss)
                    .size(20.0, 20.0)
                    .center()
                    .radius(10.0)
                    .fill(Color::TRANSPARENT)
                    .hover(hover_bg)
                    .press(pill_press)
                    .hit()
                    .on_press(move |state: &mut PopoverState| {
                        if let PopoverContent::NotificationCenter(inner) = &mut state.content {
                            inner.items.retain(|n| n.id != notif_id);
                        }
                        if let Some(cb) = &state.callbacks.on_dismiss_notification {
                            cb(notif_id);
                        }
                    })
                    .child(icon(&NC_DISMISS_X_ICON, 10.5).color(muted).motion(Spring::NONE));

                let time_label = if item.relative_time.is_empty() {
                    strings.nc_just_now
                } else {
                    item.relative_time.as_str()
                };
                let top_row = row()
                    .w_full()
                    .h(18.0)
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(time_label)
                            .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
                            .color(muted)
                            .motion(Spring::NONE),
                    )
                    .child(spacer())
                    .child(dismiss_btn);

                // Sibling 2: Clickable notification body (triggers native app activation!).
                // If this notification carries a dedicated avatar/logo (`logo:...`), display it inline.
                let has_dedicated_logo = item.icon_key.starts_with("logo:")
                    && notification_icons.contains_key(&item.icon_key);

                let mut text_stack = col().grow(1.0).min_w(0.0).gap(2.0).child(
                    text(title_text)
                        .font(TextStyle::new(12.5, 620.0))
                        .color(primary)
                        .truncate()
                        .w_full()
                        .motion(Spring::NONE),
                );
                if !body_text.is_empty() {
                    text_stack = text_stack.child(
                        text(body_text)
                            .font(TextStyle::new(11.5, 460.0))
                            .color(secondary)
                            .truncate()
                            .w_full()
                            .motion(Spring::NONE),
                    );
                }
                if !item.attribution.trim().is_empty() {
                    text_stack = text_stack.child(
                        text(item.attribution.as_str())
                            .font(TextStyle::new(10.5, 480.0))
                            .color(muted)
                            .truncate()
                            .w_full()
                            .motion(Spring::NONE),
                    );
                }

                let mut body_click_row = row()
                    .key(format!("nc-card-open-{g_idx}-{c_idx}"))
                    .role("button")
                    .label(title_text)
                    .w_full()
                    .grow(1.0)
                    .gap(8.0)
                    .center_y()
                    .radius(6.0)
                    .hit()
                    .on_press(move |state: &mut PopoverState| {
                        if let Some(cb) = &state.callbacks.on_activate_notification {
                            cb(notif_id);
                        }
                    });
                if has_dedicated_logo {
                    body_click_row = body_click_row.child(render_notification_icon_badge(
                        &item.icon_key,
                        grp.app_name,
                        30.0,
                        8.0,
                        notification_icons,
                        dark,
                    ));
                }
                body_click_row = body_click_row.child(text_stack);

                let mut card = col()
                    .key(format!("nc-card-{g_idx}-{c_idx}"))
                    .w_full()
                    .h(card_h)
                    .px(10.0)
                    .py(7.0)
                    .gap(3.0)
                    .radius(10.0)
                    .continuous_corners()
                    .fill(card_bg)
                    .border(1.0, card_border)
                    .hover(card_hover_bg)
                    .child(top_row)
                    .child(body_click_row);

                // Sibling 3 (optional): `+N 个通知` expand pill for collapsed multi-notification groups.
                if extra_count > 0 {
                    let expand_key = group_key.clone();
                    let more_text = nc.locale.format_more_notifications(extra_count);
                    let more_pill = row()
                        .key(format!("nc-group-expand-{g_idx}"))
                        .role("button")
                        .label(more_text.clone())
                        .h(22.0)
                        .px(9.0)
                        .center_y()
                        .radius(7.0)
                        .continuous_corners()
                        .fill(pill_bg)
                        .hover(hover_bg)
                        .press(pill_press)
                        .hit()
                        .on_press(move |state: &mut PopoverState| {
                            if let PopoverContent::NotificationCenter(inner) = &mut state.content
                                && !inner.expanded_groups.iter().any(|k| k == &expand_key)
                            {
                                inner.expanded_groups.push(expand_key.clone());
                            }
                            if let Some(cb) = &state.callbacks.on_toggle_notification_group {
                                cb(&expand_key);
                            }
                        })
                        .child(
                            text(more_text)
                                .font(TextStyle::new(11.0, 560.0).features("'tnum' 1"))
                                .color(primary)
                                .motion(Spring::NONE),
                        );
                    card = card.child(row().w_full().child(more_pill).child(spacer()));
                }

                cards_col = cards_col.child(card);
            }

            let group_block = col()
                .key(format!("nc-group-{g_idx}"))
                .w_full()
                .gap(4.0)
                .child(grp_header)
                .child(cards_col);
            groups_col = groups_col.child(group_block);
        }

        if needs_scroll {
            col()
                .key("nc-scroll-viewport")
                .w_full()
                .h(list_h)
                .radius(10.0)
                .clip_rounded(10.0)
                .scroll(ScrollSpec::default())
                .scroll_fade(ScrollFade::feather(18.0))
                .child(groups_col)
        } else {
            col()
                .key("nc-list-viewport")
                .w_full()
                .h(list_h)
                .child(groups_col)
        }
    };

    // 3. Footer separator + "Notification Settings…" action row.
    let footer = row()
        .key("nc-open-settings")
        .role("button")
        .label(strings.nc_open_settings)
        .w_full()
        .h(NC_FOOTER_HEIGHT_DIP)
        .px(8.0)
        .gap(7.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(hover_bg)
        .press(pill_press)
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_ROW_SCALE
        })
        .press_motion(press_down_anim, press_up_anim)
        .hit()
        .on_press(|state: &mut PopoverState| {
            if let Some(cb) = &state.callbacks.on_open_notification_settings {
                cb();
            }
        })
        .child(icon(&NC_BELL_ICON, 13.5).color(secondary).motion(Spring::NONE))
        .child(
            text(strings.nc_open_settings)
                .font(TextStyle::new(12.0, 540.0))
                .color(primary)
                .motion(Spring::NONE),
        )
        .child(spacer())
        .child(
            icon(&CC_CHEVRON_RIGHT_ICON, 12.0)
                .color(muted)
                .motion(Spring::NONE),
        );

    col()
        .key("popover-notification-center")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(0.0)
        .child(header)
        .child(el().h(CC_GAP_DIP))
        .child(list_section)
        .child(el().h(CC_GAP_DIP))
        .child(el().w_full().h(1.0).fill(sep))
        .child(el().h(6.0))
        .child(footer)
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rune::{Env, Key, KeyEvent, Runtime};

    use super::*;

    #[test]
    fn popover_ignores_window_focus_loss_and_dismisses_only_on_escape_or_explicit_action() {
        let dismisses = Arc::new(AtomicUsize::new(0));
        let volumes = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let d_cb = Arc::clone(&dismisses);
        let v_cb = Arc::clone(&volumes);

        let mut state = PopoverState::new(
            PopoverContent::ControlCenter(ControlCenterState {
                volume_percent: 40,
                ..Default::default()
            }),
            PopoverCallbacks {
                on_dismiss: Some(Arc::new(move || {
                    d_cb.fetch_add(1, Ordering::SeqCst);
                })),
                on_volume_change: Some(Arc::new(move |v| {
                    v_cb.lock().unwrap().push(v);
                })),
                ..Default::default()
            },
        );
        state.snap_open_settled();

        let size = state.size_dip();
        let mut rt = Runtime::new(state, popover_view, size, Env::new(true, 1.5));
        rt.frame(0.0);

        // Simulated OS window deactivation / focus loss MUST NOT auto-dismiss PopoverWindow.
        rt.window_focus(false);
        rt.frame(1.0 / 60.0);
        rt.window_focus(true);
        rt.window_focus(false);
        rt.frame(1.0 / 60.0);
        assert_eq!(dismisses.load(Ordering::SeqCst), 0);

        // Dragging the Control Center volume slider MUST update volume without dismissing.
        let slider_rect = rt.presented("cc-volume-slider").expect("volume slider").0;
        let sy = slider_rect[1] + slider_rect[3] * 0.5;
        let sx1 = slider_rect[0] + slider_rect[2] * 0.25;
        let sx2 = slider_rect[0] + slider_rect[2] * 0.85;
        rt.pointer_down(sx1, sy);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(sx2, sy);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(sx2, sy);
        rt.frame(1.0 / 60.0);
        assert_eq!(dismisses.load(Ordering::SeqCst), 0);
        assert!(!volumes.lock().unwrap().is_empty());

        // Escape key explicitly dismisses PopoverWindow.
        rt.window_focus(true);
        rt.update(|_, tx| tx.focus("popover-root", true));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(1.0 / 60.0);
        assert_eq!(dismisses.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn menu_click_executes_2_pulse_flash_and_fadeout_before_action() {
        let fired = Arc::new(Mutex::new(Vec::<String>::new()));
        let fired_cb = Arc::clone(&fired);
        let mut st = PopoverState::new(
            PopoverContent::Menu {
                title: None,
                items: vec![PopoverMenuItem::action("about", "About")],
            },
            PopoverCallbacks {
                on_menu_action: Some(Arc::new(move |id| {
                    fired_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
        );
        st.snap_open_settled();
        // Simulate an idle 0-FPS gap: `clock_now` stayed at 1.0 while the click lands at 5.0.
        st.clock_now = 1.0;

        st.begin_menu_confirm_flash("about");
        assert_eq!(
            st.active_confirm_flash(),
            Some(("about", MenuConfirmFlashPhase::Off))
        );
        // First tick at t=5.000 anchors `started_at = Some(5.000)` rather than skipping the blink.
        assert!(st.advance_confirm_flash(5.000));
        assert_eq!(
            st.active_confirm_flash(),
            Some(("about", MenuConfirmFlashPhase::Off))
        );
        assert!(st.advance_confirm_flash(5.030));
        assert_eq!(
            st.active_confirm_flash(),
            Some(("about", MenuConfirmFlashPhase::Off))
        );

        // Single pulse On (45..90ms)
        assert!(st.advance_confirm_flash(5.050));
        assert_eq!(
            st.active_confirm_flash(),
            Some(("about", MenuConfirmFlashPhase::On))
        );

        // FadeOut (90..190ms)
        assert!(st.advance_confirm_flash(5.130));
        assert_eq!(
            st.active_confirm_flash(),
            Some(("about", MenuConfirmFlashPhase::FadeOut))
        );
        let fade_alpha = st.enter_opacity.get();
        assert!(fade_alpha > 0.0 && fade_alpha < 1.0, "fade alpha={fade_alpha}");
        assert!(fired.lock().unwrap().is_empty());

        // Completes at >= 190ms (1 * 90 + 100), invokes action, and stops polling.
        assert!(!st.advance_confirm_flash(5.195));
        assert_eq!(st.active_confirm_flash(), None);
        assert_eq!(fired.lock().unwrap().as_slice(), &["about"]);
        assert!(!st.advance_confirm_flash(5.250));
    }

    #[test]
    fn confirm_flash_decouples_content_fadeout_ahead_of_glass_shell() {
        let mut st = PopoverState::new(
            PopoverContent::Menu {
                title: None,
                items: vec![PopoverMenuItem::action("about", "About")],
            },
            PopoverCallbacks::default(),
        );
        // Fresh open: container leads content (`enter_opacity == 0.0`, `content_opacity == 0.0`).
        st.open(PopoverContent::ControlCenter(ControlCenterState::default()));
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert_eq!(st.content_opacity.get(), 0.0);

        // Under Reduce Motion: content stays 1.0 so card performs a single unified <= 80ms fade.
        st.set_reduce_motion(true);
        st.open(PopoverContent::ControlCenter(ControlCenterState::default()));
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert_eq!(st.content_opacity.get(), 1.0);

        st.set_reduce_motion(false);
        st.open(PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("about", "About")],
        });
        st.switch_content(PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("about", "About")],
        });
        assert_eq!(st.content_opacity.get(), 1.0);

        // Begin confirm flash: pulses (0..90ms) keep both opacities at 1.0, then FadeOut (90..190ms)
        // clears inner content in the first 60ms (`content_opacity == 0.0` at 5.150) while the glass
        // container lingers at 40% (`enter_opacity == 0.40`).
        st.begin_menu_confirm_flash("about");
        assert!(st.advance_confirm_flash(5.000));
        assert_eq!(st.content_opacity.get(), 1.0);
        assert!(st.advance_confirm_flash(5.120));
        assert!((st.content_opacity.get() - 0.5).abs() < 0.02);
        assert!(st.content_opacity.get() < st.enter_opacity.get());

        assert!(st.advance_confirm_flash(5.150));
        assert_eq!(st.content_opacity.get(), 0.0);
        assert!(
            st.enter_opacity.get() >= 0.35,
            "glass shell should remain visible while content finishes early (got {})",
            st.enter_opacity.get()
        );

        assert!(!st.advance_confirm_flash(5.195));
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert_eq!(st.content_opacity.get(), 0.0);

        // Reduce Motion keeps content_opacity = 1.0 during card-level opacity fade and clears on end.
        st.set_reduce_motion(true);
        st.snap_open_settled();
        st.begin_menu_confirm_flash("about");
        assert!(st.advance_confirm_flash(6.000));
        assert!(st.advance_confirm_flash(6.030));
        assert_eq!(st.content_opacity.get(), 1.0);
        assert!(st.enter_opacity.get() > 0.0 && st.enter_opacity.get() < 1.0);
        assert!(!st.advance_confirm_flash(6.090));
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert_eq!(st.content_opacity.get(), 0.0);
    }

    #[test]
    fn menu_disabled_item_option_alternates_and_press_drag_release_hit_test() {
        let mut items = crate::i18n::build_window_menu_items(UiLocale::EnUs, false, false);
        items.push(
            PopoverMenuItem::action("dock:quit", "Quit")
                .alt("dock:force_quit", "Force Quit")
                .alt_destructive(true),
        );
        let content = PopoverContent::Menu {
            title: None,
            items,
        };
        let (w, _) = compute_popover_size_dip(&content);
        let mut st = PopoverState::new(content, PopoverCallbacks::default());
        st.snap_open_settled();

        // Row 0 is disabled `win:tile_left`: hit test returns it with enabled=false, drag hover does NOT highlight.
        let hit_disabled = st.set_drag_hover_point(Some((w * 0.5, POPOVER_MENU_PADDING_DIP + 10.0)));
        assert!(hit_disabled.as_ref().is_some_and(|h| !h.enabled && h.id == "win:tile_left"));
        assert_eq!(st.hovered_menu_index, None);
        assert!(!st.execute_menu_hit_with_flash(hit_disabled.as_ref().unwrap()));

        // Last row is enabled `dock:quit` -> switches to `dock:force_quit` (destructive) under Option/Alt.
        let (_, h) = st.size_dip();
        let last_y = h - POPOVER_MENU_PADDING_DIP - 10.0;
        let hit_normal = st.set_drag_hover_point(Some((w * 0.5, last_y))).expect("quit row");
        assert!(hit_normal.enabled);
        assert_eq!(hit_normal.id, "dock:quit");
        assert!(!hit_normal.destructive);
        assert!(st.hovered_menu_index.is_some());

        st.set_option_alt_held(true);
        let hit_alt = st.hit_test_menu_item_at(w * 0.5, last_y).expect("alt quit row");
        assert_eq!(hit_alt.id, "dock:force_quit");
        assert!(hit_alt.destructive);
    }

    #[test]
    fn control_center_row2_toggles_and_volume_hud_render_cleanly() {
        let rm_hits = Arc::new(AtomicUsize::new(0));
        let dnd_hits = Arc::new(AtomicUsize::new(0));
        let rm_cb = Arc::clone(&rm_hits);
        let dnd_cb = Arc::clone(&dnd_hits);
        let mut st = PopoverState::new(
            PopoverContent::ControlCenter(ControlCenterState::default()),
            PopoverCallbacks {
                on_toggle_reduce_motion: Some(Arc::new(move || {
                    rm_cb.fetch_add(1, Ordering::SeqCst);
                })),
                on_toggle_do_not_disturb: Some(Arc::new(move || {
                    dnd_cb.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        st.snap_open_settled();
        let size = st.size_dip();
        assert_eq!(size, (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP));

        let mut rt = Runtime::new(st, popover_view, size, Env::new(true, 1.5));
        rt.frame(0.0);

        let (rx, ry) = rt.find("cc-toggle-reduce-motion").expect("reduce motion tile");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        let (dx, dy) = rt.find("cc-toggle-dnd").expect("dnd tile");
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(1.0 / 60.0);
        assert_eq!(rm_hits.load(Ordering::SeqCst), 1);
        assert_eq!(dnd_hits.load(Ordering::SeqCst), 1);

        let hud_content = PopoverContent::VolumeHud {
            level: 64,
            muted: false,
            locale: UiLocale::EnUs,
        };
        assert_eq!(
            compute_popover_size_dip(&hud_content),
            (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP)
        );
        let mut hud_st = PopoverState::new(hud_content, PopoverCallbacks::default());
        hud_st.snap_open_settled();
        let hud_size = hud_st.size_dip();
        let mut hud_rt = Runtime::new(hud_st, popover_view, hud_size, Env::new(true, 2.0));
        hud_rt.frame(0.0);
        assert!(hud_rt.find("popover-volume-hud").is_some());
        assert!(hud_rt.find("volume-hud-fill").is_some());
    }

    #[test]
    fn shadow_margin_offsets_menu_hit_test_card_bounds_and_slider_lock() {
        let content = PopoverContent::Menu {
            title: None,
            items: vec![
                PopoverMenuItem::action("one", "First Action"),
                PopoverMenuItem::action("two", "Second Action"),
            ],
        };
        let mut menu_st = PopoverState::new(content, PopoverCallbacks::default());
        menu_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        let (cw, ch) = menu_st.card_size_dip();
        assert_eq!(
            menu_st.window_size_dip(),
            (
                cw + 2.0 * POPOVER_SHADOW_MARGIN_DIP,
                ch + 2.0 * POPOVER_SHADOW_MARGIN_DIP
            )
        );
        assert!(!menu_st.is_point_in_card_dip(10.0, 10.0));
        assert!(menu_st.is_point_in_card_dip(
            POPOVER_SHADOW_MARGIN_DIP + 10.0,
            POPOVER_SHADOW_MARGIN_DIP + 10.0
        ));
        assert!(menu_st.hit_test_menu_item_at(10.0, 10.0).is_none());
        let hit = menu_st
            .hit_test_menu_item_at(
                POPOVER_SHADOW_MARGIN_DIP + cw * 0.5,
                POPOVER_SHADOW_MARGIN_DIP + POPOVER_MENU_PADDING_DIP + 10.0,
            )
            .expect("offset menu item hit");
        assert_eq!(hit.id, "one");

        // Control Center slider lock & window DIP coordinate mapping
        let autohide_hits = Arc::new(AtomicUsize::new(0));
        let ah_cb = Arc::clone(&autohide_hits);
        let desktop_hits = Arc::new(AtomicUsize::new(0));
        let dt_cb = Arc::clone(&desktop_hits);
        let mut cc_st = PopoverState::new(
            PopoverContent::ControlCenter(ControlCenterState::default()),
            PopoverCallbacks {
                on_toggle_autohide: Some(Arc::new(move || {
                    ah_cb.fetch_add(1, Ordering::SeqCst);
                })),
                on_toggle_desktop_icons: Some(Arc::new(move || {
                    dt_cb.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        cc_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        cc_st.snap_open_settled();
        let win_size = cc_st.window_size_dip();
        let mut rt = Runtime::new(cc_st, popover_view, win_size, Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let (sx, sy, sw, sh) = rt
            .state
            .volume_slider_rect_in_window_dip()
            .expect("slider rect recorded");
        assert!(sx > POPOVER_SHADOW_MARGIN_DIP && sy > POPOVER_SHADOW_MARGIN_DIP);
        assert!(sw > 200.0 && (sh - 24.0).abs() < 0.1);
        let s0 = rt.state.volume_scalar_from_window_x_dip(sx).unwrap();
        let s1 = rt.state.volume_scalar_from_window_x_dip(sx + sw).unwrap();
        assert_eq!(s0, 0.0);
        assert_eq!(s1, 1.0);

        // Locking active_slider_drag blocks Auto-Hide & Desktop Icons activations.
        rt.state.set_active_slider_drag(true);
        rt.frame(1.0 / 60.0);
        let (ax, ay) = rt.find("cc-toggle-autohide").expect("autohide tile");
        let (dx, dy) = rt.find("cc-toggle-desktop-icons").expect("desktop icons tile");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(1.0 / 60.0);
        assert_eq!(autohide_hits.load(Ordering::SeqCst), 0);
        assert_eq!(desktop_hits.load(Ordering::SeqCst), 0);

        // Unlocking restores normal presses.
        rt.state.set_active_slider_drag(false);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(1.0 / 60.0);
        assert_eq!(autohide_hits.load(Ordering::SeqCst), 1);

        // Optional Display Brightness card expands height strictly by card + gap and fires callback.
        let default_size = compute_popover_size_dip(&PopoverContent::ControlCenter(
            ControlCenterState::default(),
        ));
        assert_eq!(
            default_size,
            (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP)
        );
        let with_brightness = PopoverContent::ControlCenter(ControlCenterState {
            brightness_percent: Some(72),
            wifi_connected: true,
            wifi_ssid: Some("StudioWiFi".to_string()),
            ..Default::default()
        });
        assert_eq!(
            compute_popover_size_dip(&with_brightness),
            (
                CONTROL_CENTER_WIDTH_DIP,
                CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP
            )
        );

        let bright_reported = Arc::new(AtomicUsize::new(0));
        let bright_cb = Arc::clone(&bright_reported);
        let mut bright_st = PopoverState::new(
            with_brightness,
            PopoverCallbacks {
                on_brightness_change: Some(Arc::new(move |pct| {
                    bright_cb.store(usize::from(pct), Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        bright_st.apply_brightness_from_fraction(0.5);
        assert_eq!(bright_reported.load(Ordering::SeqCst), 50);
        assert!(matches!(
            bright_st.content,
            PopoverContent::ControlCenter(ControlCenterState {
                brightness_percent: Some(50),
                ..
            })
        ));
    }

    #[test]
    fn downloads_stack_popover_caps_15_items_handles_empty_and_dispatches_clicks() {
        use std::sync::Mutex;

        // 1. Cap at 15 visible entries even if 20 are supplied, and verify concentric corner radius.
        let many_items: Vec<DownloadsStackItem> = (0..20)
            .map(|i| {
                DownloadsStackItem::new(
                    format!("report-{i:02}.pdf"),
                    format!(r"C:\Users\Demo\Downloads\report-{i:02}.pdf"),
                    i % 3 == 0,
                    format!("{}m", i + 1),
                )
            })
            .collect();
        let full_content = PopoverContent::DownloadsStack {
            folder_title: "下载".to_string(),
            folder_path: r"C:\Users\Demo\Downloads".to_string(),
            items: many_items,
            error_or_empty_hint: None,
            is_zh: true,
        };
        assert_eq!(
            popover_corner_radius_dip(&full_content),
            POPOVER_MENU_CORNER_RADIUS_DIP
        );
        let (fw, fh) = compute_popover_size_dip(&full_content);
        assert_eq!(fw, DOWNLOADS_STACK_POPOVER_WIDTH_DIP);
        let expected_15_h = POPOVER_MENU_PADDING_DIP * 2.0
            + DOWNLOADS_STACK_HEADER_HEIGHT_DIP
            + POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP * 2.0
            + 15.0 * DOWNLOADS_STACK_ROW_HEIGHT_DIP
            + DOWNLOADS_STACK_FOOTER_HEIGHT_DIP;
        assert!((fh - expected_15_h).abs() < 1e-4);

        // 2. Click item row & "Open in Explorer" footer -> emits canonical actions + dismisses.
        let actions = Arc::new(Mutex::new(Vec::<String>::new()));
        let actions_cb = Arc::clone(&actions);
        let dismissed = Arc::new(AtomicUsize::new(0));
        let dismissed_cb = Arc::clone(&dismissed);
        let mut st = PopoverState::new(
            full_content,
            PopoverCallbacks {
                on_menu_action: Some(Arc::new(move |id| {
                    actions_cb.lock().unwrap().push(id.to_string());
                })),
                on_dismiss: Some(Arc::new(move || {
                    dismissed_cb.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.snap_open_settled();
        let win_sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("downloads-stack-item-0").is_some());
        assert!(rt.presented("downloads-stack-item-14").is_some());
        assert!(
            rt.presented("downloads-stack-item-15").is_none(),
            "DownloadsStack popover must cap displayed items at 15"
        );

        let (ix, iy) = rt.find("downloads-stack-item-0").expect("item 0");
        rt.pointer_move(ix, iy);
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        rt.frame(0.016);
        let (fx, fy) = rt.find("downloads-stack-open-explorer").expect("footer");
        rt.pointer_move(fx, fy);
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(0.016);

        let log = actions.lock().unwrap().clone();
        assert_eq!(log.len(), 2);
        assert_eq!(
            parse_downloads_stack_action(&log[0]),
            Some(DownloadsStackAction::OpenItem(
                r"C:\Users\Demo\Downloads\report-00.pdf".to_string()
            ))
        );
        assert_eq!(
            parse_downloads_stack_action(&log[1]),
            Some(DownloadsStackAction::OpenFolder(
                r"C:\Users\Demo\Downloads".to_string()
            ))
        );
        assert_eq!(dismissed.load(Ordering::SeqCst), 2);

        // 3. Empty / unreachable folder renders dimmed disabled empty row above Open in Explorer.
        let empty_content = PopoverContent::DownloadsStack {
            folder_title: "Downloads".to_string(),
            folder_path: r"Z:\Missing".to_string(),
            items: Vec::new(),
            error_or_empty_hint: Some("Folder is unavailable".to_string()),
            is_zh: false,
        };
        let mut empty_st = PopoverState::new(empty_content, PopoverCallbacks::default());
        empty_st.snap_open_settled();
        let esz = empty_st.window_size_dip();
        let mut ert = rune::Runtime::new(empty_st, popover_view, esz, rune::Env::new(true, 1.0));
        ert.frame(0.0);
        assert!(ert.presented("downloads-stack-empty").is_some());
        assert!(ert.presented("downloads-stack-open-explorer").is_some());
    }

    #[test]
    fn window_fan_popover_caps_8_cards_hit_tests_hydrates_thumbnails_and_dispatches_select() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 1. Cap at 8 cards even if 11 windows are provided, keeping width <= WINDOW_FAN_MAX_WIDTH_DIP.
        let cards_11: Vec<WindowFanCard> = (0..11)
            .map(|i| WindowFanCard::new(1000 + i as isize, format!("Document {i}"), i == 0, i == 2))
            .collect();
        let fan_11 = PopoverContent::WindowFan {
            app_id: "code".to_string(),
            app_name: "VS Code".to_string(),
            windows: cards_11,
            is_zh: false,
        };
        let (w11, h11) = compute_popover_size_dip(&fan_11);
        assert!(w11 <= WINDOW_FAN_MAX_WIDTH_DIP + 1e-3);
        let expected_h = WINDOW_FAN_PADDING_DIP * 2.0
            + WINDOW_FAN_HEADER_HEIGHT_DIP
            + WINDOW_FAN_HEADER_GAP_DIP
            + WINDOW_FAN_CARD_HEIGHT_DIP;
        assert!((h11 - expected_h).abs() < 1e-4);
        assert_eq!(popover_corner_radius_dip(&fan_11), WINDOW_FAN_CORNER_RADIUS_DIP);

        // 2. Render 3-card fan (active, minimized, fallback), hydrate thumbnail in place,
        //    hit-test cards with shadow margin, and click both dedicated callback & fallback action.
        let sample_thumb = RgbaImage::new(160, 100, vec![90u8; 160 * 100 * 4]).unwrap();
        let sample_icon = RgbaImage::new(64, 64, vec![200u8; 64 * 64 * 4]).unwrap();
        let fan_3 = PopoverContent::WindowFan {
            app_id: "edge".to_string(),
            app_name: "Microsoft Edge".to_string(),
            windows: vec![
                WindowFanCard::new(101, "Main Workspace", true, false),
                WindowFanCard::new(102, "Minimized Notes", false, true)
                    .with_thumbnail(Some(sample_thumb.clone())),
                WindowFanCard::new(103, "DRM Protected Video", false, false)
                    .with_app_icon(Some(sample_icon)),
            ],
            is_zh: true,
        };

        let selected = Arc::new(Mutex::new(Vec::<(isize, bool)>::new()));
        let selected_cb = Arc::clone(&selected);
        let dismissed = Arc::new(AtomicUsize::new(0));
        let dismissed_cb = Arc::clone(&dismissed);

        let mut st = PopoverState::new(
            fan_3,
            PopoverCallbacks {
                on_dismiss: Some(Arc::new(move || {
                    dismissed_cb.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        st.set_on_window_fan_select(Some(Arc::new(move |hwnd, is_min| {
            selected_cb.lock().unwrap().push((hwnd, is_min));
        })));
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.snap_open_settled();

        // Hydrate card 0 thumbnail dynamically without bumping open_generation.
        let gen_before = st.open_generation;
        assert!(st.update_window_fan_thumbnail(101, sample_thumb));
        assert_eq!(st.open_generation, gen_before);

        // Pure hit-testing accounts for shadow_margin_dip.
        let card1_x = POPOVER_SHADOW_MARGIN_DIP
            + WINDOW_FAN_PADDING_DIP
            + WINDOW_FAN_CARD_WIDTH_DIP
            + WINDOW_FAN_CARD_GAP_DIP
            + 20.0;
        let card_y = POPOVER_SHADOW_MARGIN_DIP
            + WINDOW_FAN_PADDING_DIP
            + WINDOW_FAN_HEADER_HEIGHT_DIP
            + WINDOW_FAN_HEADER_GAP_DIP
            + 40.0;
        let hit = st
            .hit_test_window_fan_card_at(card1_x, card_y)
            .expect("hit card 1");
        assert_eq!(hit.index, 1);
        assert_eq!(hit.hwnd, 102);
        assert!(hit.is_minimized);

        let win_sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("window-fan-card-0").is_some());
        assert!(rt.presented("window-fan-card-1").is_some());
        assert!(rt.presented("window-fan-card-2").is_some());
        assert!(rt.presented("window-fan-badge-active-0").is_some());
        assert!(rt.presented("window-fan-badge-min-1").is_some());
        assert!(rt.presented("window-fan-fallback-icon-2").is_some());

        let (c0x, c0y) = rt.find("window-fan-card-0").expect("card 0");
        rt.pointer_down(c0x, c0y);
        rt.pointer_up(c0x, c0y);
        rt.frame(1.0 / 60.0);
        let (c1x, c1y) = rt.find("window-fan-card-1").expect("card 1");
        rt.pointer_down(c1x, c1y);
        rt.pointer_up(c1x, c1y);
        rt.frame(1.0 / 60.0);

        assert_eq!(*selected.lock().unwrap(), vec![(101, false), (102, true)]);
        assert_eq!(dismissed.load(Ordering::SeqCst), 2);

        // Action ID parser fallback check.
        assert_eq!(
            parse_window_fan_action("window_fan:select:4242:1"),
            Some(WindowFanSelectAction {
                hwnd: 4242,
                is_minimized: true,
            })
        );
        assert_eq!(
            parse_window_fan_action("window_fan:select:4242:0"),
            Some(WindowFanSelectAction {
                hwnd: 4242,
                is_minimized: false,
            })
        );
    }

    #[test]
    fn dock_context_menu_click_and_mid_flash_dismiss_still_dispatch_hide_close_and_quit() {
        use std::sync::Mutex;

        let dispatched = Arc::new(Mutex::new(Vec::<String>::new()));
        let dispatched_cb = Arc::clone(&dispatched);

        let app_id = r"c:\program files\clash verge\clash-verge.exe";
        let make_menu = |id: &str| PopoverContent::Menu {
            title: Some("Clash Verge".to_string()),
            items: vec![
                PopoverMenuItem::action(format!("dock:hide:{id}"), "隐藏")
                    .enabled(true)
                    .alt(format!("dock:hide_others:{id}"), "隐藏其他"),
                PopoverMenuItem::action(format!("dock:close_all:{id}"), "关闭全部窗口")
                    .enabled(true),
                PopoverMenuItem::action(format!("dock:quit:{id}"), "退出")
                    .enabled(true)
                    .alt(format!("dock:force_quit:{id}"), "强制退出")
                    .alt_destructive(true),
            ],
        };

        let mut st = PopoverState::new(
            make_menu(app_id),
            PopoverCallbacks {
                on_menu_action: Some(Arc::new(move |id| {
                    dispatched_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
        );
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.snap_open_settled();

        let win_sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
        rt.frame(0.0);

        // 1. Click `dock:hide:...` and advance the real `popover_poll` through the 190ms confirm flash.
        let hide_key = format!("popover-item-dock:hide:{app_id}");
        let (hx, hy) = rt.find(&hide_key).expect("hide menu item rect");
        rt.pointer_move(hx, hy);
        rt.pointer_down(hx, hy);
        rt.pointer_up(hx, hy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.active_confirm_flash().is_some());
        for step in 1..=25 {
            let t = 0.01 + step as f64 * 0.015;
            rt.update_if(|st, tx| popover_poll(st, t, tx));
            rt.frame(0.015);
        }
        assert_eq!(
            *dispatched.lock().unwrap(),
            vec![format!("dock:hide:{app_id}")]
        );

        // 2. Re-open menu via `rt.update`, click `dock:close_all:...`, then simulate an outside
        //    click mid-flash via `flush_confirm_flash_action()` — the action MUST still execute.
        rt.update(|st, _| {
            st.open(make_menu(app_id));
            st.snap_open_settled();
        });
        rt.frame(1.0 / 60.0);
        let close_key = format!("popover-item-dock:close_all:{app_id}");
        let (cx, cy) = rt.find(&close_key).expect("close_all menu item rect");
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.active_confirm_flash().is_some());
        assert!(rt.state.flush_confirm_flash_action());
        assert!(rt.state.active_confirm_flash().is_none());
        assert_eq!(
            *dispatched.lock().unwrap(),
            vec![
                format!("dock:hide:{app_id}"),
                format!("dock:close_all:{app_id}"),
            ]
        );

        // 3. Action IDs containing `/` are key-sanitized for Rune path safety while preserving the
        //    exact original `action_id` payload passed to `on_menu_action`.
        let slash_id = "vendor/clash";
        rt.update(|st, _| {
            st.open(make_menu(slash_id));
            st.snap_open_settled();
        });
        rt.frame(1.0 / 60.0);
        let (qx, qy) = rt
            .find("popover-item-dock:quit:vendor_clash")
            .expect("sanitized quit item rect");
        rt.pointer_move(qx, qy);
        rt.pointer_down(qx, qy);
        rt.pointer_up(qx, qy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.flush_confirm_flash_action());
        assert_eq!(
            dispatched.lock().unwrap().last().map(String::as_str),
            Some("dock:quit:vendor/clash")
        );
    }

    #[test]
    fn popover_macos27_menu_radii_hover_key_and_cc_stadium_magnify_lens_thumbs() {
        // 1. Menu concentric 12/8 radii, 11pt separator slot, keycap shortcut grid, & live Hover+Key.
        let menu = PopoverContent::Menu {
            title: Some("Edit".to_string()),
            items: vec![
                PopoverMenuItem::Header("Clipboard".to_string()),
                PopoverMenuItem::action("copy", "Copy").shortcut("⌘C").checked(true),
                PopoverMenuItem::action("paste", "Paste and Match Style").shortcut("⇧⌘V"),
                PopoverMenuItem::Separator,
                PopoverMenuItem::action("close", "Close Window").shortcut("Alt+F4"),
            ],
        };
        assert_eq!(popover_corner_radius_dip(&menu), 12.0);
        assert_eq!(POPOVER_MENU_ROW_RADIUS_DIP, 8.0);
        assert_eq!(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP, 11.0);

        let mut st = PopoverState::new(menu.clone(), PopoverCallbacks::default());
        st.open(menu);
        st.snap_open_settled();
        let sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, sz, rune::Env::new(true, 1.5));
        rt.frame(0.0);

        let sep_rect = rt.presented("popover-sep-3").expect("separator slot").0;
        assert!((sep_rect[3] - 11.0).abs() < 0.1);
        let (px, py) = rt.find("popover-item-paste").expect("paste item");
        rt.pointer_move(px, py);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.hovered_menu_index,
            Some(2),
            "pointer hover must activate Hover+Key row index for #0069F9 + white ink"
        );

        // 2. Control Center horizontal stadium capsule thumbs (28x18) + active MagnifyLens (36x26).
        let cc = PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 64,
            brightness_percent: Some(72),
            ..Default::default()
        });
        let mut cc_st = PopoverState::new(cc.clone(), PopoverCallbacks::default());
        cc_st.open(cc);
        cc_st.snap_open_settled();
        let cc_sz = cc_st.window_size_dip();
        let mut cc_rt = rune::Runtime::new(cc_st, popover_view, cc_sz, rune::Env::new(true, 1.5));
        cc_rt.frame(0.0);

        let vol_thumb_rest = cc_rt.presented("cc-volume-thumb").expect("volume thumb").0;
        let br_thumb_rest = cc_rt
            .presented("cc-brightness-thumb")
            .expect("brightness thumb")
            .0;
        assert!(
            vol_thumb_rest[2] > vol_thumb_rest[3] + 6.0
                && (vol_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
                && (vol_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
            "volume thumb must be a horizontal stadium capsule at rest, got {vol_thumb_rest:?}"
        );
        assert!(
            (br_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
                && (br_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
            "brightness thumb must be a horizontal stadium capsule at rest, got {br_thumb_rest:?}"
        );

        // Engaging Volume slider drag morphs ONLY volume thumb into MagnifyLens (36x26).
        cc_rt.update(|s, _| s.set_active_slider_drag(true));
        for step in 1..=36 {
            cc_rt.frame(step as f64 / 60.0);
        }
        let vol_thumb_drag = cc_rt.presented("cc-volume-thumb").expect("volume lens").0;
        let br_thumb_idle = cc_rt
            .presented("cc-brightness-thumb")
            .expect("brightness thumb stays resting")
            .0;
        assert!(
            (vol_thumb_drag[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25
                && (vol_thumb_drag[3] - CC_SLIDER_LENS_H_DIP).abs() < 0.25,
            "active volume drag must expand thumb into MagnifyLens, got {vol_thumb_drag:?}"
        );
        assert!(
            (br_thumb_idle[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1,
            "brightness thumb must stay at rest during volume drag"
        );

        // Reduce Transparency also keeps clean layout with opaque matte fallback (zero panic).
        cc_rt.update(|s, _| s.set_reduce_transparency(true));
        cc_rt.frame(37.0 / 60.0);
        let vol_thumb_rt = cc_rt.presented("cc-volume-thumb").expect("rt thumb").0;
        assert!((vol_thumb_rt[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25);
    }

    #[test]
    fn dnd_moon_icon_is_centered_24x24_and_cc_circular_buttons_settle_monotonically() {
        assert_eq!(DND_MOON_ICON.view, 24.0);

        // 1. Verify exact rasterized bounding-box centering of `DND_MOON_ICON` on a 24×24 canvas @ 2x.
        if let Some(gpu) = rune::render::Gpu::test_headless() {
            let mut renderer =
                rune::render::Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
            let mut icon_rt = Runtime::new(
                (),
                |_: &(), _: &mut Cx<()>| {
                    el().size(24.0, 24.0)
                        .center()
                        .child(icon(&DND_MOON_ICON, 24.0).color(Color::WHITE))
                },
                (24.0, 24.0),
                Env::new(true, 2.0),
            );
            icon_rt.set_transparent(true);
            icon_rt.frame(0.0);
            let target = rune::render::Offscreen::new(&gpu.device, 48, 48);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut icon_rt);
            let rgba = target.read(&gpu.device);
            let (mut x_min, mut x_max, mut y_min, mut y_max) = (48u32, 0u32, 48u32, 0u32);
            for y in 0..48u32 {
                for x in 0..48u32 {
                    if rgba[((y * 48 + x) * 4 + 3) as usize] >= 16 {
                        x_min = x_min.min(x);
                        x_max = x_max.max(x);
                        y_min = y_min.min(y);
                        y_max = y_max.max(y);
                    }
                }
            }
            assert!(x_max > x_min && y_max > y_min, "DND_MOON_ICON rendered empty");
            let cx = (x_min as f32 + x_max as f32 + 1.0) * 0.5;
            let cy = (y_min as f32 + y_max as f32 + 1.0) * 0.5;
            assert!(
                (cx - 24.0).abs() <= 0.5 && (cy - 24.0).abs() <= 0.5,
                "DND_MOON_ICON bbox center ({cx:.2}, {cy:.2}) deviated from (24.0, 24.0) (x={x_min}..={x_max}, y={y_min}..={y_max})"
            );
            assert!(
                ((x_max - x_min) as i32 - (y_max - y_min) as i32).abs() <= 1,
                "DND_MOON_ICON must be symmetric square bbox (x={x_min}..={x_max}, y={y_min}..={y_max})"
            );
        }

        // 2. Verify Control Center circular transport buttons & mute pill:
        //    - Click-through through isolated `.inert()` icon overlay fires callbacks cleanly
        //    - Fixed layout box size across press & release (zero Flex mutation)
        //    - Critically damped monotonic release (p[i+1] <= p[i], zero bounce) within <= 200ms
        //    - Isolated icon overlay stays strictly at scale == 1.0 and !moving throughout
        let play_hits = Arc::new(AtomicUsize::new(0));
        let mute_hits = Arc::new(AtomicUsize::new(0));
        let p_cb = Arc::clone(&play_hits);
        let m_cb = Arc::clone(&mute_hits);

        let mut st = PopoverState::new(
            PopoverContent::ControlCenter(ControlCenterState {
                volume_percent: 50,
                ..Default::default()
            }),
            PopoverCallbacks {
                on_media_play_pause: Some(Arc::new(move || {
                    p_cb.fetch_add(1, Ordering::SeqCst);
                })),
                on_toggle_mute: Some(Arc::new(move || {
                    m_cb.fetch_add(1, Ordering::SeqCst);
                })),
                ..Default::default()
            },
        );
        st.snap_open_settled();
        let sz = st.size_dip();
        let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        for (wrap_key, btn_key, icon_key, expected_w, expected_h, counter) in [
            (
                "cc-media-play-pause-wrap",
                "cc-media-play-pause",
                "cc-media-play-pause-icon",
                28.0_f32,
                28.0_f32,
                &play_hits,
            ),
            (
                "cc-mute-btn-wrap",
                "cc-mute-btn",
                "cc-mute-btn-icon",
                26.0_f32,
                24.0_f32,
                &mute_hits,
            ),
        ] {
            let (bx, by) = rt.find(btn_key).unwrap_or_else(|| panic!("find {btn_key}"));
            let dt = 0.0166_f64;

            // PointerDown & hold 6 frames (~100ms)
            rt.pointer_down(bx, by);
            for _ in 0..6 {
                rt.frame(dt);
                let elems = rt.elements();
                let wrap = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(wrap_key))
                    .unwrap_or_else(|| panic!("element {wrap_key}"));
                let btn = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(btn_key))
                    .unwrap_or_else(|| panic!("element {btn_key}"));
                let ic = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(icon_key))
                    .unwrap_or_else(|| panic!("element {icon_key}"));
                assert!(
                    (wrap.rect[2] - expected_w).abs() < 0.05
                        && (wrap.rect[3] - expected_h).abs() < 0.05
                        && (btn.target[2] - expected_w).abs() < 0.05
                        && (btn.target[3] - expected_h).abs() < 0.05,
                    "{btn_key} layout box mutated during press: wrap={:?} target={:?}",
                    wrap.rect,
                    btn.target
                );
                assert!(
                    (ic.scale - 1.0).abs() < 1e-5,
                    "{icon_key} must stay unscaled during press, got {}",
                    ic.scale
                );
            }

            // PointerUp -> step 0..500ms @ 16.6ms
            rt.pointer_up(bx, by);
            let mut prev_press = f32::INFINITY;
            let mut prev_scale = f32::INFINITY;
            let mut settled_ms: Option<f64> = None;
            let total_steps = (0.500 / dt).ceil() as usize;
            for step in 1..=total_steps {
                rt.frame(dt);
                if step == 1 {
                    assert_eq!(
                        counter.load(Ordering::SeqCst),
                        1,
                        "{btn_key} click-through callback must fire cleanly on release"
                    );
                }
                let elems = rt.elements();
                let wrap = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(wrap_key))
                    .unwrap();
                let btn = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(btn_key))
                    .unwrap();
                let ic = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(icon_key))
                    .unwrap();
                assert!(
                    (wrap.rect[2] - expected_w).abs() < 0.05
                        && (wrap.rect[3] - expected_h).abs() < 0.05
                        && (btn.target[2] - expected_w).abs() < 0.05
                        && (btn.target[3] - expected_h).abs() < 0.05,
                    "{btn_key} layout box mutated during release step={step}: wrap={:?} target={:?}",
                    wrap.rect,
                    btn.target
                );
                assert!(
                    btn.press <= prev_press + 1e-6,
                    "{btn_key} step={step}: press bounced upward (prev={prev_press}, now={})",
                    btn.press
                );
                assert!(
                    btn.scale >= 1.0 - 1e-5 && btn.scale <= prev_scale + 1e-5,
                    "{btn_key} step={step}: scale bounced (prev={prev_scale}, now={})",
                    btn.scale
                );
                assert!(
                    (ic.scale - 1.0).abs() < 1e-5 && !ic.moving,
                    "{icon_key} step={step}: isolated icon moved or scaled (scale={}, moving={})",
                    ic.scale,
                    ic.moving
                );
                prev_press = btn.press;
                prev_scale = btn.scale;

                if !btn.moving && btn.press == 0.0 && (btn.scale - 1.0).abs() < 1e-5 && settled_ms.is_none() {
                    settled_ms = Some(step as f64 * dt * 1000.0);
                }
            }
            let ms = settled_ms.unwrap_or_else(|| panic!("{btn_key} did not settle within 500ms"));
            assert!(
                ms <= 200.0,
                "{btn_key} release settled in {ms:.2}ms (must be <= 200ms)"
            );
            assert!(
                rt.wake_deadline().is_none(),
                "{btn_key} left stale wake_deadline after settle"
            );
        }
    }

    #[test]
    fn control_center_ios_hotzone_separation_pull_down_push_up_scrim_and_zero_settings_jump() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let wifi_toggles = Arc::new(AtomicUsize::new(0));
        let bt_toggles = Arc::new(AtomicUsize::new(0));
        let wired_toggles = Arc::new(AtomicUsize::new(0));
        let legacy_net_opens = Arc::new(AtomicUsize::new(0));
        let legacy_bt_opens = Arc::new(AtomicUsize::new(0));
        let eth_settings_opens = Arc::new(AtomicUsize::new(0));
        let wifi_settings_opens = Arc::new(AtomicUsize::new(0));
        let bt_settings_opens = Arc::new(AtomicUsize::new(0));
        let sound_settings_opens = Arc::new(AtomicUsize::new(0));
        let prev_clicks = Arc::new(AtomicUsize::new(0));
        let next_clicks = Arc::new(AtomicUsize::new(0));

        let callbacks = PopoverCallbacks {
            on_toggle_wired: Some(Arc::new({
                let c = Arc::clone(&wired_toggles);
                move |_, _| {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_toggle_wifi: Some(Arc::new({
                let c = Arc::clone(&wifi_toggles);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_toggle_bluetooth: Some(Arc::new({
                let c = Arc::clone(&bt_toggles);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_network: Some(Arc::new({
                let c = Arc::clone(&legacy_net_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_bluetooth: Some(Arc::new({
                let c = Arc::clone(&legacy_bt_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_ethernet_settings: Some(Arc::new({
                let c = Arc::clone(&eth_settings_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_wifi_settings: Some(Arc::new({
                let c = Arc::clone(&wifi_settings_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_bluetooth_settings: Some(Arc::new({
                let c = Arc::clone(&bt_settings_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_open_sound_settings: Some(Arc::new({
                let c = Arc::clone(&sound_settings_opens);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_media_prev: Some(Arc::new({
                let c = Arc::clone(&prev_clicks);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_media_next: Some(Arc::new({
                let c = Arc::clone(&next_clicks);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            ..Default::default()
        };

        let mut st = PopoverState::new(
            PopoverContent::ControlCenter(ControlCenterState {
                ethernet_connected: true,
                ethernet_admin_enabled: true,
                ethernet_speed_label: Some("2.5 Gbps".into()),
                wifi_adapter_present: true,
                wifi_radio_on: false,
                wifi_connected: false,
                bluetooth_available: true,
                bluetooth_enabled: false,
                media_title: Some("Song".into()),
                media_can_prev: false,
                media_can_next: true,
                ..Default::default()
            }),
            callbacks,
        );
        st.snap_open_settled();
        let sz = st.size_dip();
        let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
        rt.frame(0.0);

        let total_settings_opens = || {
            legacy_net_opens.load(Ordering::SeqCst)
                + legacy_bt_opens.load(Ordering::SeqCst)
                + eth_settings_opens.load(Ordering::SeqCst)
                + wifi_settings_opens.load(Ordering::SeqCst)
                + bt_settings_opens.load(Ordering::SeqCst)
                + sound_settings_opens.load(Ordering::SeqCst)
        };

        let settle_frames = |rt: &mut Runtime<PopoverState>, base_t: f64| {
            for i in 1..=60 {
                let t = base_t + i as f64 / 60.0;
                rt.update_if(|st, tx| popover_poll(st, t, tx));
                rt.frame(1.0 / 60.0);
            }
        };

        // 1. Click Wi-Fi CircleToggleZone (< 5 DIP travel): flips radio ONLY, never opens sheet or Settings!
        let (wx, wy) = rt.find("cc-circle-wifi").expect("find cc-circle-wifi");
        rt.pointer_down(wx, wy);
        rt.pointer_move(wx + 1.5, wy + 1.5);
        rt.pointer_up(wx + 1.5, wy + 1.5);
        rt.frame(0.02);
        assert_eq!(wifi_toggles.load(Ordering::SeqCst), 1);
        assert_eq!(rt.state.active_floating_sheet, None);
        assert!(matches!(
            &rt.state.content,
            PopoverContent::ControlCenter(cc) if cc.wifi_radio_on
        ));
        assert_eq!(total_settings_opens(), 0);

        // 2. Click Bluetooth CircleToggleZone: flips Bluetooth ONLY, never opens sheet or Settings!
        let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
        rt.pointer_down(bx, by);
        rt.pointer_move(bx + 1.0, by + 1.0);
        rt.pointer_up(bx + 1.0, by + 1.0);
        rt.frame(0.04);
        assert_eq!(bt_toggles.load(Ordering::SeqCst), 1);
        assert_eq!(rt.state.active_floating_sheet, None);
        assert!(matches!(
            &rt.state.content,
            PopoverContent::ControlCenter(cc) if cc.bluetooth_enabled
        ));
        assert_eq!(total_settings_opens(), 0);

        // 3. Click Wi-Fi OuterExpandZone (< 5 DIP travel): opens Wi-Fi floating sheet WITHOUT toggling Wi-Fi!
        let (ox, oy) = rt.find("cc-outer-wifi").expect("find cc-outer-wifi");
        rt.pointer_down(ox, oy);
        rt.pointer_move(ox + 1.0, oy);
        rt.pointer_up(ox + 1.0, oy);
        settle_frames(&mut rt, 0.05);
        assert_eq!(
            rt.state.active_floating_sheet,
            Some(ControlCenterSheetKind::Wifi)
        );
        assert_eq!(
            wifi_toggles.load(Ordering::SeqCst),
            1,
            "clicking OuterExpandZone must NOT toggle Wi-Fi switch"
        );
        assert_eq!(total_settings_opens(), 0);

        // 4. Switch in place between `[ 无线网络 | 有线网络 ]` inside the Network floating sheet.
        let (tx, ty) = rt.find("cc-net-tab-wired").expect("find cc-net-tab-wired");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.75);
        assert_eq!(
            rt.state.active_floating_sheet,
            Some(ControlCenterSheetKind::Wired)
        );

        // 5. Dismiss Method ①: click dimmed backdrop scrim outside sheet (`(3.0, 3.0)`).
        rt.pointer_down(3.0, 3.0);
        rt.pointer_up(3.0, 3.0);
        settle_frames(&mut rt, 0.80);
        assert_eq!(rt.state.active_floating_sheet, None);
        assert!(rt.find("cc-floating-sheet").is_none());

        // 6. Pull-Down Gesture starting INSIDE CircleToggleZone (`dy = 16.0 >= 12.0`):
        //    MUST cancel toggle flip and expand Bluetooth floating sheet!
        let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
        rt.pointer_down(bx, by);
        rt.pointer_move(bx, by + 6.0);
        rt.frame(1.50);
        assert!(
            rt.state.cc_pull_preview.is_some(),
            "0 < dy < 12 DIP should activate rubber-band pull preview"
        );
        rt.pointer_move(bx, by + 16.0);
        rt.pointer_up(bx, by + 16.0);
        settle_frames(&mut rt, 1.55);
        assert_eq!(
            rt.state.active_floating_sheet,
            Some(ControlCenterSheetKind::Bluetooth)
        );
        assert_eq!(
            bt_toggles.load(Ordering::SeqCst),
            1,
            "pull-down gesture starting on circle must cancel switch toggle"
        );

        // 7. Dismiss Method ②: push up >= 14 DIP on floating sheet top drag zone (`dy = -18.0`).
        let (dx, dy) = rt
            .find("cc-sheet-drag-zone")
            .expect("find cc-sheet-drag-zone");
        rt.pointer_down(dx, dy);
        rt.pointer_move(dx, dy - 18.0);
        rt.pointer_up(dx, dy - 18.0);
        settle_frames(&mut rt, 2.30);
        assert_eq!(rt.state.active_floating_sheet, None);

        // 8. Downward wheel scroll over Wired row expands Wired sheet; Escape dismisses sheet first.
        let (rx, ry) = rt.find("cc-row-wired").expect("find cc-row-wired");
        rt.wheel_event(rune::WheelEvent::new(0.0, -24.0).at(rx, ry));
        settle_frames(&mut rt, 3.10);
        assert_eq!(
            rt.state.active_floating_sheet,
            Some(ControlCenterSheetKind::Wired)
        );
        assert!(
            rt.state.handle_escape_key(None),
            "Escape must consume and close floating sheet first"
        );
        settle_frames(&mut rt, 3.80);
        assert_eq!(rt.state.active_floating_sheet, None);

        // 9. Verify disabled media_can_prev stays inert while media_can_next fires.
        let (px, py) = rt.find("cc-media-prev").expect("find cc-media-prev");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(4.60);
        assert_eq!(prev_clicks.load(Ordering::SeqCst), 0);
        let (nx, ny) = rt.find("cc-media-next").expect("find cc-media-next");
        rt.pointer_down(nx, ny);
        rt.pointer_up(nx, ny);
        rt.frame(4.62);
        assert_eq!(next_clicks.load(Ordering::SeqCst), 1);

        // Primary view MUST have triggered ZERO settings jumps throughout all interactions!
        assert_eq!(
            total_settings_opens(),
            0,
            "primary Control Center view must NEVER open ms-settings"
        );

        // 10. Only the bottom footer row inside an expanded sheet may launch Settings.
        rt.update(|st, _| {
            st.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wired);
        });
        rt.frame(4.70);
        let (fx, fy) = rt
            .find("cc-sheet-settings-footer")
            .expect("find cc-sheet-settings-footer");
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(4.72);
        assert_eq!(eth_settings_opens.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn control_center_dual_network_coexistence_and_bluetooth_subtitle_and_bento_symmetry() {
        // Wired 1 Gbps connected + Wi-Fi on & unconnected + Bluetooth on with 0 connected devices
        // (even if legacy radio_name contains "蓝牙").
        let cc = ControlCenterState {
            ethernet_connected: true,
            ethernet_admin_enabled: true,
            ethernet_speed_label: Some("1 Gbps".into()),
            wifi_adapter_present: true,
            wifi_radio_on: true,
            wifi_connected: false,
            wifi_ssid: None,
            bluetooth_available: true,
            bluetooth_enabled: true,
            bluetooth_name: Some("蓝牙".into()),
            bluetooth_paired_devices: Vec::new(),
            energy_saver_enabled: Some(false),
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        assert_eq!(format_wired_subtitle(&cc), "已连接 · 1 Gbps");
        assert_eq!(format_wifi_subtitle(&cc), "未连接");
        assert_eq!(
            format_bluetooth_subtitle(&cc),
            "已开启",
            "Bluetooth subtitle with 0 connected devices must be '已开启' and NEVER '蓝牙'"
        );

        // Additional states: no Wi-Fi adapter, Wi-Fi connected, BT 1 & 2 connected devices.
        let mut cc2 = cc.clone();
        cc2.wifi_adapter_present = false;
        cc2.ethernet_connected = false;
        cc2.ethernet_admin_enabled = true;
        cc2.bluetooth_paired_devices = vec![BluetoothDeviceViewItem {
            id: "b1".into(),
            container_id: None,
            name: "AirPods Pro".into(),
            is_paired: true,
            is_connected: true,
            is_audio: true,
            is_connecting: false,
            battery_percent: None,
        }];
        assert_eq!(format_wired_subtitle(&cc2), "未插网线");
        assert_eq!(format_wifi_subtitle(&cc2), "无无线网卡");
        assert_eq!(format_bluetooth_subtitle(&cc2), "AirPods Pro");

        cc2.bluetooth_paired_devices.push(BluetoothDeviceViewItem {
            id: "b2".into(),
            container_id: None,
            name: "MX Master 3S".into(),
            is_paired: true,
            is_connected: true,
            is_audio: false,
            is_connecting: false,
            battery_percent: None,
        });
        assert_eq!(format_bluetooth_subtitle(&cc2), "已连接 2 台");

        // Verify Bento pixel-exact symmetry:
        // Left connectivity card height == Right 3 stacked tiles height (`178.0 DIP`),
        // Row 2 Reduce Motion width == Energy Saver width (`146.0 DIP`).
        let mut st = PopoverState::new(
            PopoverContent::ControlCenter(cc),
            PopoverCallbacks::default(),
        );
        st.snap_open_settled();
        let sz = st.size_dip();
        assert_eq!(sz, (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP));
        let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
        rt.frame(0.0);
        let elems = rt.elements();
        let rect_of = |key: &str| {
            elems
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect
        };
        let conn_r = rect_of("cc-connectivity-card");
        let toggles_r = rect_of("cc-toggles-col");
        assert!(
            (conn_r[3] - toggles_r[3]).abs() < 0.01 && (conn_r[3] - 178.0).abs() < 0.01,
            "Row 1 left/right must be strictly equal height 178 DIP: left={conn_r:?}, right={toggles_r:?}"
        );
        let rm_r = rect_of("cc-toggle-reduce-motion");
        let es_r = rect_of("cc-toggle-energy-saver");
        assert!(
            (rm_r[2] - es_r[2]).abs() < 0.01 && (rm_r[2] - CC_BENTO_COL_W_DIP).abs() < 0.01,
            "Row 2 Reduce Motion & Energy Saver must be symmetric 2-column (146 DIP each): rm={rm_r:?}, es={es_r:?}"
        );
    }

    #[test]
    fn popover_hard_hide_clears_tooltip_visibility_and_opacity_on_same_frame() {
        // 1. Direct state check from fully settled tooltip -> hard_hide() clears immediately.
        let mut st = PopoverState::new(
            PopoverContent::Tooltip("Argus Monitor".into()),
            PopoverCallbacks::default(),
        );
        st.open(PopoverContent::Tooltip("Argus Monitor".into()));
        assert!(st.is_tooltip_visible());
        st.snap_open_settled();
        assert!(st.is_open);
        assert!(st.is_tooltip_visible());
        assert_eq!(st.enter_opacity_value(), 1.0);

        // 2. Runtime frame check: after hard_hide(), same-frame card opacity MUST be 0.0 with zero
        //    80/90ms fade-out tail (unlike close(), which animates via smooth opacity spring).
        let sz = st.size_dip();
        let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.5));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let card_key = format!("popover-card-{}", rt.state.open_generation);
        let open_card = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(card_key.as_str()))
            .expect("open tooltip card");
        assert!((open_card.opacity - 1.0).abs() < 1e-5);

        rt.state.hard_hide();
        assert!(!rt.state.is_open);
        assert!(!rt.state.is_tooltip_visible());
        assert_eq!(rt.state.enter_opacity_value(), 0.0);

        rt.frame(0.0);
        let hidden_card = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(card_key.as_str()))
            .expect("hard-hidden tooltip card");
        assert_eq!(
            hidden_card.opacity, 0.0,
            "hard_hide() must land opacity at 0.0 on the very same frame"
        );
        assert!(
            !hidden_card.moving,
            "hard_hide() must never schedule an 80/90ms fade-out animation"
        );
        assert!(
            rt.wake_deadline().is_none(),
            "hard_hide() must leave zero pending wakeups"
        );

        // 3. Contrast with normal close(): close() animates an 80ms fade-out (opacity > 0 at 16ms),
        //    and calling hard_hide() mid-fade-out cancels it to 0.0 on the very same frame.
        let mut close_st = PopoverState::new(
            PopoverContent::Tooltip("Fade Contrast".into()),
            PopoverCallbacks::default(),
        );
        close_st.open(PopoverContent::Tooltip("Fade Contrast".into()));
        close_st.snap_open_settled();
        let close_sz = close_st.size_dip();
        let mut close_rt = Runtime::new(close_st, popover_view, close_sz, Env::new(true, 1.5));
        close_rt.frame(0.0);
        close_rt.frame(1.0 / 60.0);
        let close_key = format!("popover-card-{}", close_rt.state.open_generation);
        close_rt.state.close();
        close_rt.frame(0.016);
        let closing_card = close_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(close_key.as_str()))
            .expect("closing tooltip card");
        assert!(
            closing_card.opacity > 0.05 && closing_card.moving,
            "normal close() should still be mid-fade at 16ms (opacity={})",
            closing_card.opacity
        );
        close_rt.state.hard_hide();
        close_rt.frame(0.0);
        let close_hard_hidden = close_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(close_key.as_str()))
            .expect("hard-hidden mid-close tooltip card");
        assert_eq!(close_hard_hidden.opacity, 0.0);
        assert!(!close_hard_hidden.moving);
        assert!(close_rt.wake_deadline().is_none());

        // 4. Hard-hide mid-fade-in (while enter_opacity is animating 0->1):
        //    cancels in-flight fade and lands at visible==false && opacity==0.0 on the same frame.
        let mut mid_st = PopoverState::new(
            PopoverContent::Tooltip("Slow Panel App".into()),
            PopoverCallbacks::default(),
        );
        mid_st.open(PopoverContent::Tooltip("Slow Panel App".into()));
        let mid_sz = mid_st.size_dip();
        let mut mid_rt = Runtime::new(mid_st, popover_view, mid_sz, Env::new(true, 1.5));
        mid_rt.frame(0.0);
        mid_rt.state.enter_opacity.snap(0.0);
        mid_rt.frame(0.0);
        mid_rt.state.enter_opacity.set(1.0);
        mid_rt.frame(0.020);
        let mid_key = format!("popover-card-{}", mid_rt.state.open_generation);
        let mid_open = mid_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(mid_key.as_str()))
            .expect("mid-fade open card");
        assert!(
            mid_open.opacity > 0.0 && mid_open.opacity < 1.0,
            "expected mid-fade-in opacity in (0, 1), got {}",
            mid_open.opacity
        );
        assert!(mid_rt.state.is_tooltip_visible());

        mid_rt.state.hard_hide();
        assert!(!mid_rt.state.is_open);
        assert!(!mid_rt.state.is_tooltip_visible());
        assert_eq!(mid_rt.state.enter_opacity_value(), 0.0);
        mid_rt.frame(0.0);
        let mid_hidden = mid_rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(mid_key.as_str()))
            .expect("mid-fade hard-hidden card");
        assert_eq!(mid_hidden.opacity, 0.0);
        assert!(!mid_hidden.moving);
        assert!(mid_rt.wake_deadline().is_none());

        // 5. Non-tooltip popover open -> is_tooltip_visible() is strictly false.
        rt.state.open(PopoverContent::Menu {
            title: None,
            items: Vec::new(),
        });
        assert!(rt.state.is_open);
        assert!(!rt.state.is_tooltip_visible());
    }

    #[test]
    fn control_center_sound_outputs_switcher_and_power_night_tiles_work_optimistically() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let toggle_outputs_hits = Arc::new(AtomicUsize::new(0));
        let selected_device = Arc::new(Mutex::new(Option::<String>::None));
        let night_hits = Arc::new(AtomicUsize::new(0));
        let saver_hits = Arc::new(AtomicUsize::new(0));

        let callbacks = PopoverCallbacks {
            on_toggle_sound_outputs: Some(Arc::new({
                let c = Arc::clone(&toggle_outputs_hits);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_select_audio_output: Some(Arc::new({
                let sel = Arc::clone(&selected_device);
                move |id: &str| {
                    *sel.lock().unwrap() = Some(id.to_string());
                }
            })),
            on_toggle_night_light: Some(Arc::new({
                let c = Arc::clone(&night_hits);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            on_toggle_energy_saver: Some(Arc::new({
                let c = Arc::clone(&saver_hits);
                move || {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            })),
            ..Default::default()
        };

        let cc = ControlCenterState {
            volume_percent: 64,
            audio_output_devices: vec![
                AudioOutputDeviceItem {
                    id: "{dev-speakers}".into(),
                    name: "Speakers (Realtek)".into(),
                    is_default: true,
                },
                AudioOutputDeviceItem {
                    id: "{dev-dp-monitor}".into(),
                    name: "DELL U2723QE (DP Audio)".into(),
                    is_default: false,
                },
            ],
            sound_outputs_expanded: false,
            night_light_enabled: Some(false),
            energy_saver_enabled: Some(false),
            ..Default::default()
        };

        let collapsed_sz = compute_popover_size_dip(&PopoverContent::ControlCenter(cc.clone()));
        assert_eq!(
            collapsed_sz,
            (
                CONTROL_CENTER_WIDTH_DIP,
                CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_TOGGLE_CARD_HEIGHT_DIP + CC_GAP_DIP
            )
        );

        let mut st = PopoverState::new(PopoverContent::ControlCenter(cc), callbacks);
        st.snap_open_settled();
        let mut rt = Runtime::new(st, popover_view, collapsed_sz, Env::new(true, 1.0));
        rt.frame(0.0);

        let click = |rt: &mut Runtime<PopoverState>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };

        // Click Night Shift & Energy Saver -> 0ms optimistic state flip + callback fire.
        click(&mut rt, "cc-toggle-night-light");
        assert_eq!(night_hits.load(Ordering::SeqCst), 1);
        assert!(matches!(
            &rt.state.content,
            PopoverContent::ControlCenter(inner) if inner.night_light_enabled == Some(true)
        ));

        click(&mut rt, "cc-toggle-energy-saver");
        assert_eq!(saver_hits.load(Ordering::SeqCst), 1);
        assert!(matches!(
            &rt.state.content,
            PopoverContent::ControlCenter(inner) if inner.energy_saver_enabled == Some(true)
        ));

        // Click `›` expand button -> opens Sound iOS floating sheet without resizing window.
        click(&mut rt, "cc-sound-outputs-toggle");
        assert_eq!(toggle_outputs_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            rt.state.active_floating_sheet,
            Some(ControlCenterSheetKind::Sound)
        );
        rt.update(|st, _| {
            st.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Sound);
        });
        rt.frame(1.0 / 30.0);

        // Click second output device inside Sound floating sheet -> 0ms optimistic switch.
        click(&mut rt, "cc-sound-output-1");
        assert_eq!(
            selected_device.lock().unwrap().as_deref(),
            Some("{dev-dp-monitor}")
        );
        if let PopoverContent::ControlCenter(inner) = &rt.state.content {
            assert!(!inner.audio_output_devices[0].is_default);
            assert!(inner.audio_output_devices[1].is_default);
        } else {
            panic!("expected ControlCenter");
        }
    }

    #[test]
    fn notification_center_optimistic_dismiss_clear_all_dnd_and_dynamic_height() {
        let activated_ids = Arc::new(Mutex::new(Vec::<u32>::new()));
        let dismissed_ids = Arc::new(Mutex::new(Vec::<u32>::new()));
        let dismissed_groups = Arc::new(Mutex::new(Vec::<String>::new()));
        let toggled_groups = Arc::new(Mutex::new(Vec::<String>::new()));
        let cleared_hits = Arc::new(AtomicUsize::new(0));
        let dnd_hits = Arc::new(AtomicUsize::new(0));
        let settings_hits = Arc::new(AtomicUsize::new(0));

        let callbacks = PopoverCallbacks {
            on_activate_notification: Some({
                let ids = Arc::clone(&activated_ids);
                Arc::new(move |id| ids.lock().unwrap().push(id))
            }),
            on_dismiss_notification: Some({
                let ids = Arc::clone(&dismissed_ids);
                Arc::new(move |id| ids.lock().unwrap().push(id))
            }),
            on_dismiss_notification_group: Some({
                let gs = Arc::clone(&dismissed_groups);
                Arc::new(move |g| gs.lock().unwrap().push(g.to_string()))
            }),
            on_toggle_notification_group: Some({
                let gs = Arc::clone(&toggled_groups);
                Arc::new(move |g| gs.lock().unwrap().push(g.to_string()))
            }),
            on_clear_all_notifications: Some({
                let c = Arc::clone(&cleared_hits);
                Arc::new(move || {
                    c.fetch_add(1, Ordering::SeqCst);
                })
            }),
            on_toggle_do_not_disturb: Some({
                let c = Arc::clone(&dnd_hits);
                Arc::new(move || {
                    c.fetch_add(1, Ordering::SeqCst);
                })
            }),
            on_open_notification_settings: Some({
                let c = Arc::clone(&settings_hits);
                Arc::new(move || {
                    c.fetch_add(1, Ordering::SeqCst);
                })
            }),
            ..Default::default()
        };

        let sample_icon = RgbaImage::new(2, 2, vec![255; 16]);
        let nc = NotificationCenterState {
            items: vec![
                NotificationItemView {
                    id: 101,
                    group_key: "electron.app.antigravity".into(),
                    app_name: "Antigravity".into(),
                    attribution: String::new(),
                    title: "Antigravity".into(),
                    body: "Agent finished: Task 1".into(),
                    relative_time: "刚刚".into(),
                    icon_key: "app:electron.app.antigravity".into(),
                    icon: sample_icon.clone(),
                },
                NotificationItemView {
                    id: 102,
                    group_key: "electron.app.antigravity".into(),
                    app_name: "Antigravity".into(),
                    attribution: String::new(),
                    title: "Antigravity".into(),
                    body: "Agent finished: Task 2".into(),
                    relative_time: "3 分钟前".into(),
                    icon_key: "app:electron.app.antigravity".into(),
                    icon: sample_icon,
                },
                NotificationItemView {
                    id: 202,
                    group_key: "edge:127.0.0.1".into(),
                    app_name: "127.0.0.1".into(),
                    attribution: "通过 Microsoft Edge".into(),
                    title: "cef-rs-component".into(),
                    body: "仓库变更提醒".into(),
                    relative_time: "5 分钟前".into(),
                    icon_key: "app:edge:127.0.0.1".into(),
                    icon: None,
                },
            ],
            expanded_groups: Vec::new(),
            do_not_disturb: false,
            locale: UiLocale::ZhCn,
        };

        let collapsed_sz =
            compute_popover_size_dip(&PopoverContent::NotificationCenter(nc.clone()));
        let empty_sz = compute_popover_size_dip(&PopoverContent::NotificationCenter(
            NotificationCenterState::default(),
        ));
        assert_eq!(collapsed_sz.0, NOTIFICATION_CENTER_WIDTH_DIP);
        assert!(collapsed_sz.1 > empty_sz.1);

        let mut st = PopoverState::new(PopoverContent::NotificationCenter(nc), callbacks);
        assert!(st.notification_icons.contains_key("app:electron.app.antigravity"));
        st.snap_open_settled();
        let mut rt = Runtime::new(st, popover_view, collapsed_sz, Env::new(true, 1.0));
        rt.frame(0.0);

        let click = |rt: &mut Runtime<PopoverState>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };

        // 1. Clicking notification body fires native activation callback without dismissing or expanding.
        click(&mut rt, "nc-card-open-0-0");
        assert_eq!(activated_ids.lock().unwrap().as_slice(), &[101]);

        // 2. Clicking `+1 个通知` expands the Antigravity group and grows popover height.
        click(&mut rt, "nc-group-expand-0");
        assert_eq!(
            toggled_groups.lock().unwrap().as_slice(),
            &["electron.app.antigravity"]
        );
        let expanded_sz = rt.state.size_dip();
        assert!(expanded_sz.1 > collapsed_sz.1);

        // 3. Rebuild runtime at expanded size and click single dismiss on second Antigravity card.
        let mut rt = Runtime::new(rt.state, popover_view, expanded_sz, Env::new(true, 1.0));
        rt.frame(0.0);
        click(&mut rt, "nc-dismiss-0-1");
        assert_eq!(dismissed_ids.lock().unwrap().as_slice(), &[102]);

        // 4. Toggle DND optimistically.
        click(&mut rt, "nc-toggle-dnd");
        assert_eq!(dnd_hits.load(Ordering::SeqCst), 1);

        // 5. Dismiss entire group 0 optimistically.
        click(&mut rt, "nc-group-dismiss-0");
        assert_eq!(
            dismissed_groups.lock().unwrap().as_slice(),
            &["electron.app.antigravity"]
        );
        assert!(matches!(
            &rt.state.content,
            PopoverContent::NotificationCenter(inner)
                if inner.items.len() == 1 && inner.items[0].id == 202
        ));

        // 6. Clear all optimistically -> transitions cleanly to empty state.
        let one_sz = rt.state.size_dip();
        let mut rt = Runtime::new(rt.state, popover_view, one_sz, Env::new(true, 1.0));
        rt.frame(0.0);
        click(&mut rt, "nc-clear-all");
        assert_eq!(cleared_hits.load(Ordering::SeqCst), 1);
        assert!(matches!(
            &rt.state.content,
            PopoverContent::NotificationCenter(inner) if inner.items.is_empty()
        ));

        // 7. Open notification settings button fires callback.
        let mut rt_empty = Runtime::new(rt.state, popover_view, empty_sz, Env::new(true, 1.0));
        rt_empty.frame(0.0);
        click(&mut rt_empty, "nc-open-settings");
        assert_eq!(settings_hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn standalone_menubar_network_menu_supports_tab_switch_wifi_connect_password_and_wired_copy() {
        let saved_connects: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let pw_connects: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let disconnects = Arc::new(AtomicUsize::new(0));
        let wifi_toggles = Arc::new(AtomicUsize::new(0));
        let copied_ips: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sheet_changes: Arc<Mutex<Vec<Option<ControlCenterSheetKind>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let wifi_settings_hits = Arc::new(AtomicUsize::new(0));
        let eth_settings_hits = Arc::new(AtomicUsize::new(0));

        let sc = Arc::clone(&saved_connects);
        let pc = Arc::clone(&pw_connects);
        let dc = Arc::clone(&disconnects);
        let wt = Arc::clone(&wifi_toggles);
        let ci = Arc::clone(&copied_ips);
        let sh = Arc::clone(&sheet_changes);
        let ws = Arc::clone(&wifi_settings_hits);
        let es = Arc::clone(&eth_settings_hits);

        let cc = ControlCenterState {
            ethernet_adapters: vec![EthernetAdapterViewItem {
                interface_index: 7,
                name: "Realtek Gaming 2.5GbE".into(),
                friendly_name: "以太网".into(),
                connected: true,
                admin_enabled: true,
                link_speed_bps: 2_500_000_000,
                speed_compact: "2.5 Gbps".into(),
                speed_detail: "2.5 Gbps".into(),
                ipv4_address: Some("192.168.1.42".into()),
                gateway_ipv4: Some("192.168.1.1".into()),
                dns_servers: vec!["223.5.5.5".into()],
                dhcp_enabled: true,
            }],
            ethernet_connected: true,
            ethernet_admin_enabled: true,
            ethernet_speed_label: Some("2.5 Gbps".into()),
            ethernet_tun_proxy_active: true,
            ethernet_tun_proxy_name: Some("Meta".into()),
            wifi_adapter_present: true,
            wifi_connected: true,
            wifi_ssid: Some("Studio-5G".into()),
            wifi_radio_on: true,
            wifi_signal_bars: Some(3),
            wifi_networks: vec![
                WifiNetworkViewItem {
                    ssid: "Studio-5G".into(),
                    signal_quality: 94,
                    signal_bars: 3,
                    secured: true,
                    security_tag: "WPA3".into(),
                    cipher_tag: "AES".into(),
                    phy_generation: "Wi-Fi 6".into(),
                    connected: true,
                    has_profile: true,
                    interface_guid_u128: 11,
                },
                WifiNetworkViewItem {
                    ssid: "Home-Mesh".into(),
                    signal_quality: 78,
                    signal_bars: 3,
                    secured: true,
                    security_tag: "WPA2".into(),
                    cipher_tag: "AES".into(),
                    phy_generation: "Wi-Fi 5".into(),
                    connected: false,
                    has_profile: true,
                    interface_guid_u128: 11,
                },
                WifiNetworkViewItem {
                    ssid: "Guest-Lab".into(),
                    signal_quality: 64,
                    signal_bars: 2,
                    secured: true,
                    security_tag: "WPA2".into(),
                    cipher_tag: "AES".into(),
                    phy_generation: "Wi-Fi 6".into(),
                    connected: false,
                    has_profile: false,
                    interface_guid_u128: 11,
                },
            ],
            locale: UiLocale::ZhCn,
            ..Default::default()
        };

        let content = PopoverContent::NetworkMenu(NetworkMenuState {
            active_tab: NetworkMenuTab::Wifi,
            cc,
        });
        let sz = compute_popover_size_dip(&content);
        assert_eq!(sz, (NETWORK_POPOVER_WIDTH_DIP, NETWORK_POPOVER_HEIGHT_DIP));
        assert_eq!(popover_corner_radius_dip(&content), POPOVER_CORNER_RADIUS_DIP);

        let callbacks = PopoverCallbacks {
            on_wifi_connect_saved: Some(Arc::new(move |ssid, _| {
                sc.lock().unwrap().push(ssid.to_string());
            })),
            on_wifi_connect_password: Some(Arc::new(move |ssid, pw, _, _, _| {
                pc.lock()
                    .unwrap()
                    .push((ssid.to_string(), String::from_utf8_lossy(pw).into_owned()));
            })),
            on_wifi_disconnect: Some(Arc::new(move || {
                dc.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_wifi: Some(Arc::new(move || {
                wt.fetch_add(1, Ordering::SeqCst);
            })),
            on_copy_ip: Some(Arc::new(move |ip| {
                ci.lock().unwrap().push(ip.to_string());
            })),
            on_cc_sheet_changed: Some(Arc::new(move |kind| {
                sh.lock().unwrap().push(kind);
            })),
            on_open_wifi_settings: Some(Arc::new(move || {
                ws.fetch_add(1, Ordering::SeqCst);
            })),
            on_open_ethernet_settings: Some(Arc::new(move || {
                es.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        };

        let mut st = PopoverState::new(content, callbacks);
        st.snap_open_settled();
        let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
        rt.frame(0.0);

        let click = |rt: &mut Runtime<PopoverState>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };

        // 1. Clicking saved Wi-Fi row invokes `on_wifi_connect_saved`.
        click(&mut rt, "cc-wifi-known-1");
        assert_eq!(saved_connects.lock().unwrap().as_slice(), &["Home-Mesh"]);

        // 2. Clicking secured unsaved Wi-Fi expands inline password drawer; Escape closes ONLY drawer.
        click(&mut rt, "cc-wifi-other-0");
        assert!(rt.state.is_wifi_password_open());
        assert!(rt.find("cc-wifi-password-drawer").is_some());
        assert!(rt.state.handle_escape_key(None));
        assert!(!rt.state.is_wifi_password_open());
        assert!(!rt.state.handle_escape_key(None));

        // 3. Re-open password drawer, enter password, click Join -> submits & zeroizes edit buffer.
        click(&mut rt, "cc-wifi-other-0");
        rt.update(|s, _| {
            s.wifi_password_edit = TextEdit::new("supersecret99");
        });
        rt.frame(1.0 / 60.0);
        click(&mut rt, "cc-wifi-password-join");
        assert_eq!(
            pw_connects.lock().unwrap().as_slice(),
            &[("Guest-Lab".to_string(), "supersecret99".to_string())]
        );
        assert!(!rt.state.is_wifi_password_open());
        assert!(rt.state.wifi_password_edit.text.is_empty());

        // 4. Disconnect button & footer Wi-Fi settings work directly inside standalone NetworkMenu.
        click(&mut rt, "cc-wifi-disconnect-0");
        assert_eq!(disconnects.load(Ordering::SeqCst), 1);
        click(&mut rt, "cc-sheet-settings-footer");
        assert_eq!(wifi_settings_hits.load(Ordering::SeqCst), 1);

        // 5. Switch to Wired tab via `[ 有线网络 ]` pill -> shows TUN badge, Copy IP, Ethernet footer.
        click(&mut rt, "cc-net-tab-wired");
        assert!(matches!(
            &rt.state.content,
            PopoverContent::NetworkMenu(nm) if nm.active_tab == NetworkMenuTab::Wired
        ));
        assert_eq!(
            sheet_changes.lock().unwrap().last(),
            Some(&Some(ControlCenterSheetKind::Wired))
        );
        assert!(rt.find("cc-wired-tun-badge").is_some());
        click(&mut rt, "cc-wired-copy-ip-0");
        assert_eq!(copied_ips.lock().unwrap().as_slice(), &["192.168.1.42"]);
        click(&mut rt, "cc-sheet-settings-footer");
        assert_eq!(eth_settings_hits.load(Ordering::SeqCst), 1);

        // 6. Switch back to Wi-Fi tab and toggle master switch.
        click(&mut rt, "cc-net-tab-wifi");
        click(&mut rt, "cc-sheet-master-toggle");
        assert_eq!(wifi_toggles.load(Ordering::SeqCst), 1);
    }
}
