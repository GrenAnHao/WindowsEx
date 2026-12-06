//! Apple macOS Sequoia-inspired interactive top `MenuBarView` (`28 DIPs` height) with localized
//! menus (`窗口`/`Window`, `工作区`/`Workspace`), live System Tray icon strip, Battery,
//! icon-only Control Center trigger (zero permanent pill boxes at rest), and tabular Clock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use macos_kit::tokens::typography::{FONT_WEIGHT_HEAVY, FONT_WEIGHT_SEMIBOLD};
use rune::{
    Anim, Color, Cx, Drag, El, Icon, Phase, Shadow, Spring, SurfaceFit, TextStyle, Transition, Tx,
    col, el, icon, row, spacer, text,
};

use crate::colors::{
    GlassMaterialVariant, fallback_monogram, fg_muted, fg_primary, fg_secondary,
    glass_surface_gradient, lerp_color, menubar_active_pill, menubar_active_pill_border,
    menubar_hairline_accessible, menubar_hover_fill, menubar_press_energize_fill,
    menubar_tahoe_scrim_gradient_blended, menubar_tray_hover_border, menubar_tray_hover_fill,
    menubar_tray_press_border, menubar_tray_press_fill, srgb_rgba,
};
use crate::i18n::I18nStrings;
use crate::motion::{
    GLASS_PRESS_PILL_SCALE, SPRING_FULLSCREEN_SLIDE, ShellMotionProfile, glass_press_motion_pair,
};
use crate::popover::{ETHERNET_RJ45_ICON, WIFI_OFF_SLASH_ICON, wifi_signal_icon_for_bars};
use crate::state::{
    MenuBarBackdropMode, MenuBarNetworkIconState, MenuBarPopoverTrigger, MenuBarState,
    MenuBarTriggerKind, TrayClickEvent, TrayIconViewItem,
};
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
    TrayDragPhase, TrayDragPreviewLayout, TrayDragSession, TrayStripGeometry, TrayZone,
    compute_dual_zone_tray_geometry_ex, compute_tray_drag_preview_layout,
};

/// macOS 27 MenuBar clock date-to-time separation (`8.0pt`, Track 3 `T3-P1-14`).
pub const MENUBAR_CLOCK_DATE_TIME_GAP_DIP: f32 = 8.0;

/// macOS 27 MenuBar active selection capsule backdrop blur radius (`15.0pt`, Track 3 `T3-P0-11`).
pub const MENUBAR_ACTIVE_CAPSULE_BLUR_DIP: f32 = 15.0;

/// Tracks whether the current MenuBar primary press cycle already consumed a Toggle-Off on
/// `WM_LBUTTONDOWN`, ensuring any subsequent `WM_LBUTTONUP` in the same cycle is ignored.
static MENUBAR_CONSUMED_TOGGLE: AtomicBool = AtomicBool::new(false);

/// Returns `true` if the active MenuBar press cycle already closed an open popover on pointer-down.
#[inline]
pub fn is_menubar_toggle_consumed() -> bool {
    MENUBAR_CONSUMED_TOGGLE.load(Ordering::Acquire)
}

/// Explicitly clears the MenuBar toggle-consumed latch (called on pointer-up).
#[inline]
pub fn clear_menubar_toggle_consumed() {
    MENUBAR_CONSUMED_TOGGLE.store(false, Ordering::Release);
}

/// Latest Rune-measured logical DIP rects (`[x, y, width, height]`) for every MenuBar popover
/// trigger button, used to derive exact physical screen rects from `GetWindowRect(menubar_hwnd)`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuBarTriggerLayoutRects {
    pub apple: [f32; 4],
    pub window: [f32; 4],
    pub workspace: [f32; 4],
    pub network: [f32; 4],
    pub control_center: [f32; 4],
    pub clock: [f32; 4],
}

static MENUBAR_TRIGGER_RECTS: OnceLock<RwLock<MenuBarTriggerLayoutRects>> = OnceLock::new();
static MENUBAR_TRIGGER_RECTS_BY_MONITOR: OnceLock<RwLock<HashMap<isize, MenuBarTriggerLayoutRects>>> =
    OnceLock::new();

fn trigger_rects_lock() -> &'static RwLock<MenuBarTriggerLayoutRects> {
    MENUBAR_TRIGGER_RECTS.get_or_init(|| RwLock::new(MenuBarTriggerLayoutRects::default()))
}

fn trigger_rects_by_monitor_lock() -> &'static RwLock<HashMap<isize, MenuBarTriggerLayoutRects>> {
    MENUBAR_TRIGGER_RECTS_BY_MONITOR.get_or_init(|| RwLock::new(HashMap::new()))
}

fn record_trigger_rect_for(
    monitor_id: isize,
    update: impl FnOnce(&mut MenuBarTriggerLayoutRects),
) {
    if monitor_id == 0 {
        let mut guard = trigger_rects_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        update(&mut guard);
    } else {
        let mut map = trigger_rects_by_monitor_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(monitor_id).or_default();
        update(entry);
    }
}

/// Removes cached layout trigger rects when a secondary display is disconnected.
pub fn clear_menubar_trigger_rects_for_monitor(monitor_id: isize) {
    if monitor_id != 0 {
        let mut map = trigger_rects_by_monitor_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        map.remove(&monitor_id);
    }
}

#[inline]
fn read_trigger_rects_snapshot(monitor_id: isize) -> MenuBarTriggerLayoutRects {
    if monitor_id != 0
        && let Some(snap) = trigger_rects_by_monitor_lock()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&monitor_id)
            .copied()
    {
        return snap;
    }
    *trigger_rects_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn is_valid_rect(r: [f32; 4]) -> bool {
    r[2] > 0.5 && r[3] > 0.5 && r[0].is_finite() && r[1].is_finite()
}

/// Returns the Rune-measured local DIP rect(s) (`[x, y, width, height]`) for the active MenuBar
/// trigger button(s) owning `kind` on `monitor_id` (falling back to default / center anchor).
pub fn menubar_trigger_rects_dip_for_monitor(
    monitor_id: isize,
    kind: MenuBarTriggerKind,
    anchor_x_dip: f32,
) -> Vec<[f32; 4]> {
    let snap = read_trigger_rects_snapshot(monitor_id);
    let mut out = Vec::with_capacity(3);
    match kind {
        MenuBarTriggerKind::AppleMenu => {
            if is_valid_rect(snap.apple) {
                out.push(snap.apple);
            }
        }
        MenuBarTriggerKind::WindowMenu => {
            if is_valid_rect(snap.window) {
                out.push(snap.window);
            }
        }
        MenuBarTriggerKind::WorkspaceMenu => {
            if is_valid_rect(snap.workspace) {
                out.push(snap.workspace);
            }
        }
        MenuBarTriggerKind::Network => {
            if is_valid_rect(snap.network) {
                out.push(snap.network);
            }
        }
        MenuBarTriggerKind::ControlCenter => {
            if is_valid_rect(snap.control_center) {
                out.push(snap.control_center);
            }
        }
        MenuBarTriggerKind::Clock => {
            if is_valid_rect(snap.clock) {
                out.push(snap.clock);
            }
        }
    }
    if out.is_empty() && anchor_x_dip.is_finite() {
        let fallback_w = match kind {
            MenuBarTriggerKind::AppleMenu => 28.0,
            MenuBarTriggerKind::WindowMenu | MenuBarTriggerKind::WorkspaceMenu => 56.0,
            MenuBarTriggerKind::Network => 26.0,
            MenuBarTriggerKind::ControlCenter => 36.0,
            MenuBarTriggerKind::Clock => 112.0,
        };
        out.push([
            (anchor_x_dip - fallback_w * 0.5).max(0.0),
            0.0,
            fallback_w,
            MENUBAR_HEIGHT_DIP,
        ]);
    }
    out
}

/// Returns the Rune-measured local DIP rect(s) (`[x, y, width, height]`) for the active MenuBar
/// trigger button(s) owning `kind`, falling back to a tight rect centered on `anchor_x_dip` if
/// layout has not yet reported that button.
pub fn menubar_trigger_rects_dip(kind: MenuBarTriggerKind, anchor_x_dip: f32) -> Vec<[f32; 4]> {
    menubar_trigger_rects_dip_for_monitor(0, kind, anchor_x_dip)
}

/// Returns `true` if `(x_dip, y_dip)` in MenuBar-window DIPs falls inside the measured Clock button rect.
pub fn is_clock_hit_dip(x_dip: f32, y_dip: f32) -> bool {
    let snap = read_trigger_rects_snapshot(0);
    let r = snap.clock;
    is_valid_rect(r)
        && x_dip >= r[0]
        && x_dip <= r[0] + r[2]
        && y_dip >= r[1]
        && y_dip <= r[1] + r[3]
}

/// Hit-tests `(x_dip, y_dip)` in MenuBar-window DIPs for a specific `monitor_id`.
pub fn hit_test_menubar_trigger_dip_for_monitor(
    monitor_id: isize,
    x_dip: f32,
    y_dip: f32,
) -> Option<MenuBarPopoverTrigger> {
    if !x_dip.is_finite()
        || !y_dip.is_finite()
        || !(0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip)
    {
        return None;
    }
    let snap = read_trigger_rects_snapshot(monitor_id);
    let rect_contains = |r: [f32; 4]| -> bool {
        is_valid_rect(r)
            && x_dip >= r[0]
            && x_dip <= r[0] + r[2]
            && y_dip >= r[1]
            && y_dip <= r[1] + r[3]
    };
    let anchor = |r: [f32; 4]| r[0] + r[2] * 0.5;

    if rect_contains(snap.apple) {
        Some(MenuBarPopoverTrigger::AppleMenu {
            anchor_x_dip: anchor(snap.apple),
        })
    } else if rect_contains(snap.window) {
        Some(MenuBarPopoverTrigger::WindowMenu {
            anchor_x_dip: anchor(snap.window),
        })
    } else if rect_contains(snap.workspace) {
        Some(MenuBarPopoverTrigger::WorkspaceMenu {
            anchor_x_dip: anchor(snap.workspace),
        })
    } else if rect_contains(snap.network) {
        Some(MenuBarPopoverTrigger::Network {
            anchor_x_dip: anchor(snap.network),
        })
    } else if rect_contains(snap.control_center) {
        Some(MenuBarPopoverTrigger::ControlCenter {
            anchor_x_dip: anchor(snap.control_center),
        })
    } else if rect_contains(snap.clock) {
        Some(MenuBarPopoverTrigger::Clock {
            anchor_x_dip: anchor(snap.clock),
        })
    } else {
        None
    }
}

/// Hit-tests `(x_dip, y_dip)` in default MenuBar-window DIPs (`monitor_id == 0`).
pub fn hit_test_menubar_trigger_dip(x_dip: f32, y_dip: f32) -> Option<MenuBarPopoverTrigger> {
    hit_test_menubar_trigger_dip_for_monitor(0, x_dip, y_dip)
}

/// Identity pass-through preserved for MenuBar popover trigger buttons.
///
/// MenuBar popover clicks and hover-to-switch transitions are 100% driven by `shell-app`'s Win32
/// `MenuSessionFsm` via [`hit_test_menubar_trigger_dip`], so Rune MUST NOT bind `.press_on_down()`,
/// `.on_press_tx(...)`, `.on_hover_change(...)`, or `.on_drag(...)` popover handlers here.
#[inline]
fn bind_menubar_popover_trigger(el: El) -> El {
    el
}

/// Minimal monochrome 4-pane Microsoft/Windows emblem (top-left menu trigger).
static SHELL_GLYPH: Icon = Icon {
    name: "shell-microsoft-glyph",
    view: 16.0,
    body: r#"<rect x="1.5" y="1.5" width="6" height="6" fill="currentColor"/><rect x="8.5" y="1.5" width="6" height="6" fill="currentColor"/><rect x="1.5" y="8.5" width="6" height="6" fill="currentColor"/><rect x="8.5" y="8.5" width="6" height="6" fill="currentColor"/>"#,
};

/// Charging lightning bolt drawn INSIDE the battery body (macOS menu bar style), bright white.
static BOLT_ICON: Icon = Icon {
    name: "menubar-bolt",
    view: 12.0,
    body: r#"<path d="M7.2 1L2.6 6.7h3l-.8 4.3 4.6-5.7h-3L7.2 1z" fill="currentColor"/>"#,
};

/// Same bolt with a `1.2 DIP` dark "knockout" stroke, drawn underneath [`BOLT_ICON`] so the
/// white bolt stays legible over the full green bar of a 100 % charged (plugged-in) battery —
/// never white-on-white.
static BOLT_KNOCKOUT_ICON: Icon = Icon {
    name: "menubar-bolt-knockout",
    view: 12.0,
    body: r#"<path d="M7.2 1L2.6 6.7h3l-.8 4.3 4.6-5.7h-3L7.2 1z" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

/// macOS charging green (`#34C759`): battery fill while plugged in or charging.
const BATTERY_CHARGING_GREEN: (u8, u8, u8) = (52, 199, 89);

/// Authentic macOS Sequoia Control Center dual-switch glyph.
static CONTROL_CENTER_ICON: Icon = Icon {
    name: "menubar-control-center",
    view: 16.0,
    body: r#"<rect x="2.0" y="2.8" width="12.0" height="4.3" rx="2.15" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="11.6" cy="4.95" r="1.45" fill="currentColor"/><rect x="2.0" y="8.9" width="12.0" height="4.3" rx="2.15" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="4.4" cy="11.05" r="1.45" fill="currentColor"/>"#,
};

/// Crisp monochrome crescent moon icon rendered left of the clock when Do Not Disturb is active,
/// centered strictly at `(12.00, 12.00)` on a unified `24×24` canvas (`[3.54, 20.46]²`).
static DND_MOON_ICON: Icon = Icon {
    name: "menubar-dnd-moon",
    view: 24.0,
    body: r#"<path d="M10.89 3.54A8.5 8.5 0 1 0 20.46 13.11A6.9 6.9 0 0 1 10.89 3.54Z" fill="currentColor"/>"#,
};

/// Chevron left icon to expand hidden tray icons.
static CHEVRON_LEFT_ICON: Icon = Icon {
    name: "menubar-chevron-left",
    view: 12.0,
    body: r#"<path d="M7.8 2.4L4.2 6l3.6 3.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Chevron right icon to collapse expanded tray icons.
static CHEVRON_RIGHT_ICON: Icon = Icon {
    name: "menubar-chevron-right",
    view: 12.0,
    body: r#"<path d="M4.2 2.4L7.8 6l-3.6 3.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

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

/// Active MenuBar selection capsules rely on DirectComposition `HostBackdrop` behind the bar;
/// an in-window `backdrop_blur` pass blurs only a uniform scrim over a 6-pass mip pyramid and
/// forces `Renderer::redraws_in_place` to reject partial damage across every monitor.
#[inline]
fn apply_menubar_active_capsule_blur(el: El, _active: bool, _reduce_transparency: bool) -> El {
    el
}

/// Crisp readable MenuBar text helper adding a `1px` vertical micro-shadow in `TahoeTransparent`
/// mode so labels remain crisp over both dark and bright wallpapers without adding layout width.
fn menubar_label(
    value: &str,
    style: TextStyle,
    color: Color,
    transparent_mode: bool,
    shadow_color: Color,
) -> El {
    let mut wrap = el().motion(Spring::NONE).transition(Transition::none());
    if transparent_mode {
        wrap = wrap.child(
            text(value)
                .key("shadow")
                .motion(Spring::NONE)
                .transition(Transition::none())
                .absolute(0.0, 1.0)
                .font(style)
                .color(shadow_color),
        );
    }
    wrap.child(
        text(value)
            .key("fg")
            .motion(Spring::NONE)
            .transition(Transition::none())
            .font(style)
            .color(color),
    )
}

/// Multiplies a color's alpha channel by `factor` (clamped to `[0.0, 1.0]`) without touching RGB.
#[inline]
fn scale_color_alpha(color: Color, factor: f32) -> Color {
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
        // Keep truncated secondary window titles >= 4.5:1 WCAG AA over bright sky wallpapers.
        srgb_rgba(18, 18, 22, 0.68)
    } else {
        fg_muted(false)
    };
    let muted = scale_color_alpha(lerp_color(fg_muted(true), light_muted, light_blend), fg_alpha);
    (primary, secondary, muted)
}

/// Declarative Rune view for the full-width `28 DIP` interactive macOS-style MenuBar.
#[allow(clippy::too_many_lines)]
pub fn menubar_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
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
    let strings = s.locale.strings();
    let fg_alpha = s.effective_foreground_opacity();
    let (primary, secondary, muted) = menubar_effective_foreground_colors(s);
    let hover_bg = lerp_color(
        menubar_hover_fill(true),
        menubar_hover_fill(false),
        light_blend,
    );
    let press_bg = lerp_color(
        menubar_press_energize_fill(true, reduce_transparency),
        menubar_press_energize_fill(false, reduce_transparency),
        light_blend,
    );
    let active_bg = lerp_color(
        menubar_active_pill(true),
        menubar_active_pill(false),
        light_blend,
    );
    let active_border = lerp_color(
        menubar_active_pill_border(true, reduce_transparency),
        menubar_active_pill_border(false, reduce_transparency),
        light_blend,
    );
    let label_shadow_color = scale_color_alpha(
        lerp_color(
            Color::BLACK.alpha(0.32),
            Color::WHITE.alpha(0.32),
            light_blend,
        ),
        fg_alpha,
    );
    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
    let press_motion = glass_press_motion_pair(motion_profile);

    let is_active = |kind: MenuBarTriggerKind| s.active_trigger == Some(kind);

    // -------------------------------------------------------------------------
    // Left cluster: Apple/Shell trigger, Heavy Active App Name (860), Window,
    // Workspace, and subtle truncated window title (zero inter-item dead-zone gaps).
    // -------------------------------------------------------------------------
    let shell_active = is_active(MenuBarTriggerKind::AppleMenu);
    let shell_btn = apply_menubar_active_capsule_blur(
        bind_menubar_popover_trigger(
            row()
                .key("menubar-shell-btn")
                .role("button")
                .label(strings.menubar_shell_menu)
                .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .px(10.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if shell_active {
                    active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if shell_active {
                        active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if shell_active {
                    Color::TRANSPARENT
                } else {
                    hover_bg
                })
                .press(if shell_active {
                    Color::TRANSPARENT
                } else {
                    press_bg
                })
                .press_motion(press_motion.0, press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.apple_x = rect[0] + rect[2] * 0.5;
                    record_trigger_rect_for(state.monitor_id, |r| r.apple = rect);
                    tx.live_only();
                }),
        ),
        shell_active,
        reduce_transparency,
    )
    .child(
        icon(&SHELL_GLYPH, 13.5)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(primary),
    );

    let app_name = text(if s.active_app_name.trim().is_empty() {
        strings.menubar_desktop
    } else {
        s.active_app_name.as_str()
    })
    .key("menubar-app-name")
    .motion(Spring::NONE)
    .transition(Transition::none())
    .max_w(160.0)
    .truncate()
    .font(TextStyle::new(13.0, FONT_WEIGHT_HEAVY))
    .color(primary);

    let window_active = is_active(MenuBarTriggerKind::WindowMenu);
    let window_btn = apply_menubar_active_capsule_blur(
        bind_menubar_popover_trigger(
            row()
                .key("menubar-item-Window")
                .role("button")
                .label(strings.menubar_window)
                .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .px(10.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if window_active {
                    active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if window_active {
                        active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if window_active {
                    Color::TRANSPARENT
                } else {
                    hover_bg
                })
                .press(if window_active {
                    Color::TRANSPARENT
                } else {
                    press_bg
                })
                .press_motion(press_motion.0, press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.window_x = rect[0] + rect[2] * 0.5;
                    record_trigger_rect_for(state.monitor_id, |r| r.window = rect);
                    tx.live_only();
                }),
        ),
        window_active,
        reduce_transparency,
    )
    .child(menubar_label(
        strings.menubar_window,
        TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD),
        if window_active { primary } else { secondary },
        transparent_mode,
        label_shadow_color,
    ));

    let workspace_active = is_active(MenuBarTriggerKind::WorkspaceMenu);
    let workspace_btn = apply_menubar_active_capsule_blur(
        bind_menubar_popover_trigger(
            row()
                .key("menubar-item-Workspace")
                .role("button")
                .label(strings.menubar_workspace)
                .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .px(10.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if workspace_active {
                    active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if workspace_active {
                        active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if workspace_active {
                    Color::TRANSPARENT
                } else {
                    hover_bg
                })
                .press(if workspace_active {
                    Color::TRANSPARENT
                } else {
                    press_bg
                })
                .press_motion(press_motion.0, press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.workspace_x = rect[0] + rect[2] * 0.5;
                    record_trigger_rect_for(state.monitor_id, |r| r.workspace = rect);
                    tx.live_only();
                }),
        ),
        workspace_active,
        reduce_transparency,
    )
    .child(menubar_label(
        strings.menubar_workspace,
        TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD),
        if workspace_active { primary } else { secondary },
        transparent_mode,
        label_shadow_color,
    ));

    // Every live tray icon is laid out (no count cap); only a physical overflow bound clamps the
    // strip when it cannot possibly fit, so core left items (`, `Window`, `Workspace`) + right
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
    let max_expanded_tray = MenuBarState::physical_tray_capacity_for_width(
        effective_bar_w,
        s.battery_percent.is_some(),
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
        compute_tray_drag_preview_layout(
            0.0,
            sess,
            has_overflow_chevron,
            tray_progress,
            cx.env().scale,
        )
    });
    let tray_geom = if let Some(ref preview) = drag_preview {
        preview.geometry.clone()
    } else {
        compute_dual_zone_tray_geometry_ex(
            0.0,
            pinned_items.len(),
            displayed_left_items.len(),
            has_overflow_chevron,
            left_zone_progress,
            cx.env().scale,
            false,
            is_full_expand_mode,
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
    // title first (budget above), then the App Name label, keeping ` / `Window` / `Workspace` and
    // every tray icon visible instead of truncating the strip.
    let show_app_name = left_budget >= MENUBAR_LEFT_CLUSTER_FULL_W_DIP;

    // Keep `flex_shrink = 0.0` on `menubar-left` and its core buttons (``, App Name, `Window`,
    // `Workspace`) with `gap = 0.0` (zero dead-zone hit gaps, Track 3 `T3-P1-13`); only
    // `menubar-window-title` shrinks/truncates!
    let mut left = row()
        .key("menubar-left")
        .h_full()
        .pl(MENUBAR_SAFE_MARGIN_X_DIP)
        .gap(0.0)
        .center_y()
        .child(shell_btn);
    if show_app_name {
        left = left.child(
            row()
                .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .pl(11.0)
                .pr(9.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .child(app_name),
        );
    }
    left = left.child(window_btn).child(workspace_btn);

    let show_title = title_budget >= 48.0
        && !s.active_window_title.trim().is_empty()
        && !s
            .active_window_title
            .eq_ignore_ascii_case(s.active_app_name.trim());
    if show_title {
        left = left
            .child(
                el().size(3.0, 3.0)
                    .radius(1.5)
                    .motion(Spring::NONE)
                    .transition(Transition::none())
                    .fill(muted)
                    .ml(4.0)
                    .mr(4.0),
            )
            .child(
                text(s.active_window_title.as_str())
                    .key("menubar-window-title")
                    .motion(Spring::NONE)
                    .transition(Transition::none())
                    .max_w(title_budget)
                    .truncate()
                    .shrink()
                    .font(TextStyle::new(12.0, 450.0))
                    .color(muted),
            );
    }

    // -------------------------------------------------------------------------
    // Right cluster: Zero permanent pill boxes at rest!
    // Live System Tray strip + hairline + Battery (when present) + icon-only
    // Control Center (28x25) + localized tabular Clock.
    // -------------------------------------------------------------------------
    let mut right = row()
        .key("menubar-right")
        .h_full()
        .pr(MENUBAR_SAFE_MARGIN_X_DIP)
        .gap(0.0)
        .center_y()
        .instant_changes();

    if tray_len > 0 {
        right = right.child(system_tray_strip(
            s,
            displayed_left_items,
            &pinned_items,
            left_zone_progress,
            &tray_geom,
            active_drag_session,
            drag_preview.as_ref(),
            strings,
            light_blend,
            secondary,
            fg_alpha,
            s.reduce_motion,
            press_motion,
        ));
        right = right.child(
            el().size(1.0, 12.0)
                .motion(Spring::NONE)
                .transition(Transition::none())
                .fill(scale_color_alpha(
                    lerp_color(
                        Color::WHITE.alpha(0.14),
                        srgb_rgba(0, 0, 0, 0.14),
                        light_blend,
                    ),
                    fg_alpha,
                ))
                .mx(4.0),
        );
    }

    let net_active = is_active(MenuBarTriggerKind::Network);
    let (net_glyph, net_color, net_icon_key) = match s.network_icon {
        MenuBarNetworkIconState::Wifi { bars } => (
            wifi_signal_icon_for_bars(true, true, true, Some(bars)),
            primary,
            "menubar-network-wifi",
        ),
        MenuBarNetworkIconState::Ethernet => {
            (&ETHERNET_RJ45_ICON, primary, "menubar-network-ethernet")
        }
        MenuBarNetworkIconState::Disconnected => (
            &WIFI_OFF_SLASH_ICON,
            secondary,
            "menubar-network-disconnected",
        ),
    };
    let network_btn = apply_menubar_active_capsule_blur(
        bind_menubar_popover_trigger(
            row()
                .key("menubar-network")
                .role("button")
                .label(strings.menubar_network)
                .size(26.0, MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if net_active {
                    active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if net_active {
                        active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if net_active {
                    Color::TRANSPARENT
                } else {
                    hover_bg
                })
                .press(if net_active {
                    Color::TRANSPARENT
                } else {
                    press_bg
                })
                .motion(Spring::NONE)
                .press_motion(press_motion.0, press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.network_x = rect[0] + rect[2] * 0.5;
                    record_trigger_rect_for(state.monitor_id, |r| r.network = rect);
                    tx.live_only();
                })
                .on_hover_change(|state: &mut MenuBarState, hovered: bool, tx: &mut Tx| {
                    tx.live_only();
                    if let Some(ref cb) = state.callbacks.on_network_hover {
                        if !hovered {
                            cb(None);
                        } else if state.active_trigger.is_none() && !state.is_tray_dragging() {
                            let label = if !state.network_tooltip.trim().is_empty() {
                                state.network_tooltip.as_str()
                            } else {
                                state.locale.strings().menubar_network
                            };
                            cb(Some((label, state.anchors.network_x)));
                        }
                        // Hovering while a MenuBar popover is active (or during a tray drag)
                        // stays completely silent: no duplicate tooltip AND no spurious hide.
                    }
                }),
        ),
        net_active,
        reduce_transparency,
    )
    .child(
        icon(net_glyph, 14.0)
            .key(net_icon_key)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(net_color),
    );
    right = right.child(network_btn);

    let cc_active = is_active(MenuBarTriggerKind::ControlCenter);
    let cc_btn = apply_menubar_active_capsule_blur(
        bind_menubar_popover_trigger(
            row()
                .key("menubar-control-center")
                .role("button")
                .label(strings.menubar_control_center)
                .size(28.0, MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if cc_active {
                    active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if cc_active {
                        active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if cc_active { Color::TRANSPARENT } else { hover_bg })
                .press(if cc_active {
                    Color::TRANSPARENT
                } else {
                    press_bg
                })
                .motion(Spring::NONE)
                .press_motion(press_motion.0, press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.control_center_x = rect[0] + rect[2] * 0.5;
                    record_trigger_rect_for(state.monitor_id, |r| r.control_center = rect);
                    tx.live_only();
                }),
        ),
        cc_active,
        reduce_transparency,
    )
    .child(
        icon(&CONTROL_CENTER_ICON, 14.0)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(primary),
    );

    if let Some(pct) = s.battery_percent {
        let clamped = pct.min(100);
        right = right.child(battery_indicator(
            clamped,
            s.is_charging,
            primary,
            secondary,
            hover_bg,
            transparent_mode,
            label_shadow_color,
            fg_alpha,
        ));
    }

    right = right.child(cc_btn);

    let clock_active = is_active(MenuBarTriggerKind::Clock);
    let mut clock_btn = apply_menubar_active_capsule_blur(
        row()
            .key("menubar-clock")
            .role("button")
            .label(strings.menubar_clock)
            .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
            .px(9.0)
            .gap(5.0)
            .center()
            .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
            .continuous_corners()
            .fill(if clock_active {
                active_bg
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if clock_active {
                    active_border
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(if clock_active { Color::TRANSPARENT } else { hover_bg })
            .press(if clock_active { Color::TRANSPARENT } else { press_bg })
            .motion(Spring::NONE)
            .press_motion(press_motion.0, press_motion.1)
            .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                state.anchors.clock_x = rect[0] + rect[2] * 0.5;
                state.clock_rect_dip = rect;
                record_trigger_rect_for(state.monitor_id, |r| r.clock = rect);
                tx.live_only();
            }),
        clock_active,
        reduce_transparency,
    );

    if s.do_not_disturb {
        clock_btn = clock_btn.child(
            icon(&DND_MOON_ICON, 11.5)
                .key("menubar-dnd-moon")
                .motion(Spring::NONE)
                .transition(Transition::none())
                .color(primary),
        );
    }

    let clock_style = TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD).features("'tnum' 1");
    let clock_label = if let Some((date_part, time_part)) = split_clock_date_time(&s.clock_text) {
        row()
            .key("menubar-clock-text")
            .motion(Spring::NONE)
            .transition(Transition::none())
            .center_y()
            .gap(MENUBAR_CLOCK_DATE_TIME_GAP_DIP)
            .child(
                menubar_label(
                    date_part,
                    clock_style,
                    primary,
                    transparent_mode,
                    label_shadow_color,
                )
                .key("menubar-clock-date"),
            )
            .child(
                menubar_label(
                    time_part,
                    clock_style,
                    primary,
                    transparent_mode,
                    label_shadow_color,
                )
                .key("menubar-clock-time"),
            )
    } else {
        menubar_label(
            s.clock_text.as_str(),
            clock_style,
            primary,
            transparent_mode,
            label_shadow_color,
        )
        .key("menubar-clock-text")
    };

    clock_btn = clock_btn.child(clock_label);

    right = right.child(clock_btn);

    // Top-level bar supporting `TahoeTransparent` (transparent + adaptive top legibility scrim)
    // and `FrostedBar` (Liquid Glass `Clear` optical sheen or solid `Reduce Transparency` fill).
    // IMPORTANT (Module 4.2 / Round 2): Inactive secondary MenuBars dim ONLY foreground text &
    // icon colors (`fg_alpha = 0.55` applied per foreground leaf) with ZERO container `.opacity()`
    // on `menubar-root` or `menubar-content`. The background frosted glass tint & bottom hairline
    // on `menubar-root` / `menubar-hairline` remain 100% identical to the active primary display.
    let bar_content = row()
        .key("menubar-content")
        .w_full()
        .h(MENUBAR_HEIGHT_DIP - 1.0)
        .center_y()
        .child(left)
        .child(spacer())
        .child(right);

    let (bg_top, bg_bot, hairline_color) = menubar_backdrop_surface_colors(s);
    let bottom_line = el()
        .key("menubar-hairline")
        .w_full()
        .h(1.0)
        .fill(hairline_color);

    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
    let root_surface = col()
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
    root_surface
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
        let (top, bot) =
            glass_surface_gradient(GlassMaterialVariant::Clear, dark, reduce_transparency);
        (
            top,
            bot,
            menubar_hairline_accessible(dark, reduce_transparency),
        )
    }
}

fn tray_icon_glyph(
    item: &TrayIconViewItem,
    monogram_bg: Color,
    secondary: Color,
    fg_alpha: f32,
) -> Option<El> {
    if item.is_effectively_blank() {
        // Intentional transparent blink-off frame or 1200ms Ghost-Hold frame:
        // skip submitting BOTH the icon image primitive AND any monogram fallback badge.
        // The parent fixed-width `row()` preserves exact slot width (0.0 px horizontal jitter).
        return None;
    }
    if item.has_icon {
        // Render native real-time `TRAYDATA.hIcon` bitmap 1:1 with zero white squircle plate.
        let base = el()
            .key("glyph-img")
            .size(16.0, 16.0)
            .pixels_fit(&item.icon, SurfaceFit::Fit);
        Some(if (fg_alpha - 1.0).abs() > 1e-3 {
            base.opacity(fg_alpha)
        } else {
            base
        })
    } else {
        Some(
            el().key("glyph-monogram")
                .size(16.0, 16.0)
                .center()
                .radius(4.0)
                .motion(Spring::NONE)
                .transition(Transition::none())
                .fill(monogram_bg)
                .child(
                    text(fallback_monogram(&item.tooltip, &item.id))
                        .motion(Spring::NONE)
                        .transition(Transition::none())
                        .font(TextStyle::new(9.5, 650.0))
                        .color(secondary),
                ),
        )
    }
}

fn tray_empty_drop_zone(
    key: &'static str,
    width: f32,
    height: f32,
    light_blend: f32,
    highlighted: bool,
    opacity: f32,
) -> El {
    let fill_alpha = if highlighted {
        MENUBAR_TRAY_EMPTY_DROP_ZONE_ACTIVE_ALPHA
    } else {
        MENUBAR_TRAY_EMPTY_DROP_ZONE_ALPHA
    };
    let fill_color = lerp_color(
        Color::WHITE.alpha(fill_alpha),
        Color::BLACK.alpha(fill_alpha),
        light_blend,
    );
    let border_color = lerp_color(
        Color::WHITE.alpha(MENUBAR_TRAY_EMPTY_DROP_ZONE_BORDER_ALPHA),
        Color::BLACK.alpha(MENUBAR_TRAY_EMPTY_DROP_ZONE_BORDER_ALPHA),
        light_blend,
    );
    let mut zone = el()
        .key(key)
        .size(width, height)
        .radius(MENUBAR_TRAY_EMPTY_DROP_ZONE_RADIUS_DIP)
        .continuous_corners()
        .motion(Spring::NONE)
        .transition(Transition::none())
        .fill(fill_color)
        .border(1.0, border_color)
        .inert();
    if opacity < 1.0 {
        zone = zone.opacity(opacity);
    }
    zone
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn system_tray_strip(
    s: &MenuBarState,
    collapsible_items: &[&TrayIconViewItem],
    pinned_items: &[&TrayIconViewItem],
    progress: f32,
    geom: &TrayStripGeometry,
    active_drag: Option<&TrayDragSession>,
    drag_preview: Option<&TrayDragPreviewLayout>,
    strings: &'static I18nStrings,
    light_blend: f32,
    secondary: Color,
    fg_alpha: f32,
    reduce_motion: bool,
    press_motion: (Anim, Anim),
) -> El {
    let expanded = s.tray_expanded || active_drag.is_some();
    let tray_hover_bg = lerp_color(
        menubar_tray_hover_fill(true),
        menubar_tray_hover_fill(false),
        light_blend,
    );
    let tray_press_bg = lerp_color(
        menubar_tray_press_fill(true),
        menubar_tray_press_fill(false),
        light_blend,
    );
    let tray_hover_border = lerp_color(
        menubar_tray_hover_border(true),
        menubar_tray_hover_border(false),
        light_blend,
    );
    let tray_press_border = lerp_color(
        menubar_tray_press_border(true),
        menubar_tray_press_border(false),
        light_blend,
    );
    let monogram_bg = scale_color_alpha(
        lerp_color(Color::WHITE.alpha(0.14), srgb_rgba(0, 0, 0, 0.12), light_blend),
        fg_alpha,
    );
    let total_w = geom.total_w();
    let mut strip = el()
        .key("menubar-tray-strip")
        .w(total_w)
        .min_w(total_w)
        .h(MENUBAR_TRAY_ITEM_H_DIP)
        .instant_changes()
        .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] > 0.0 {
                state.tray_strip_rect = Some(rect);
            }
            tx.live_only();
        })
        .on_hover_change(|state: &mut MenuBarState, hovered: bool, tx: &mut Tx| {
            tx.live_only();
            if !hovered && !state.is_tray_dragging() {
                if let Some(move_cb) = &state.callbacks.on_tray_pointer_move {
                    move_cb(None);
                }
                if let Some(cmd) = state.tray_tooltip.leave_zone() {
                    state.emit_tray_tooltip_hide_command(cmd);
                }
            }
        })
        .on_any_press(|state: &mut MenuBarState, _btn, _ev, tx: &mut Tx| {
            tx.live_only();
            if state.tray_tooltip.hovered().is_some() || state.tray_tooltip.tooltip_visible() {
                let _ = state.on_tray_mouse_button_down();
            }
        });

    if let Some(chev_rect) = geom.chevron {
        let chevron = row()
            .key("menubar-tray-chevron")
            .role("button")
            .label(if expanded {
                strings.menubar_tray_collapse
            } else {
                strings.menubar_tray_expand
            })
            .size(MENUBAR_TRAY_CHEVRON_W_DIP, MENUBAR_TRAY_ITEM_H_DIP)
            .absolute(chev_rect[0] - geom.left_edge, chev_rect[1])
            .center()
            .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
            .continuous_corners()
            .fill(Color::TRANSPARENT)
            .hover_fill(tray_hover_bg)
            .press_fill(tray_press_bg)
            .border(1.0, Color::TRANSPARENT)
            .hover_border(tray_hover_border)
            .press_border(tray_press_border)
            .press_scale(if reduce_motion {
                1.0
            } else {
                GLASS_PRESS_PILL_SCALE
            })
            .press_motion(press_motion.0, press_motion.1)
            .no_focus_ring()
            .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                if rect[2] > 0.0 {
                    state.tray_chevron_rect = Some(rect);
                    if let Some(cb) = &state.callbacks.on_tray_rect {
                        cb(None, rect);
                    }
                }
                tx.live_only();
            })
            .on_press_tx(|state: &mut MenuBarState, tx: &mut Tx| {
                if state.is_tray_dragging() {
                    return;
                }
                if let Some(cmd) = state.toggle_tray_expanded(tx.clock()) {
                    state.emit_tray_tooltip_hide_command(cmd);
                }
                tx.instant();
                tx.wake_after(std::time::Duration::ZERO);
            })
            .on_hover_change(|state: &mut MenuBarState, hovered: bool, tx: &mut Tx| {
                tx.live_only();
                if hovered && !state.is_tray_dragging() {
                    if let Some(move_cb) = &state.callbacks.on_tray_pointer_move {
                        move_cb(None);
                    }
                    if let Some(cmd) = state.tray_tooltip.leave_zone() {
                        state.emit_tray_tooltip_hide_command(cmd);
                    }
                }
            })
            .child(
                icon(
                    if expanded {
                        &CHEVRON_RIGHT_ICON
                    } else {
                        &CHEVRON_LEFT_ICON
                    },
                    10.5,
                )
                .motion(Spring::NONE)
                .transition(Transition::none())
                .color(secondary),
            );
        strip = strip.child(chevron);
    }

    let items_by_id: HashMap<&str, &TrayIconViewItem> = s
        .tray_items
        .iter()
        .map(|it| (it.id.as_str(), it))
        .collect();

    if geom.viewport_w > 0.0 {
        let pitch = MENUBAR_TRAY_ITEM_W_DIP + MENUBAR_TRAY_ITEM_GAP_DIP;
        let clip_w = if active_drag.is_some() && progress >= 0.99 {
            geom.viewport_w
        } else {
            (geom.collapsible_clip_right - geom.viewport_x).max(0.0)
        };

        let mut viewport = el()
            .key("menubar-tray-overflow-viewport")
            .absolute(geom.viewport_x - geom.left_edge, 0.0)
            .w(geom.viewport_w)
            .h(MENUBAR_TRAY_ITEM_H_DIP)
            .clip_rounded(0.0)
            .transition(Transition::none());

        let mut coll_clip = el()
            .key("menubar-tray-collapsible-clip")
            .absolute(0.0, 0.0)
            .w(clip_w)
            .h(MENUBAR_TRAY_ITEM_H_DIP)
            .clip_rounded(0.0)
            .transition(Transition::none());

        if let Some(empty_c) = geom.empty_collapsible_zone {
            let highlighted =
                active_drag.is_some_and(|sess| sess.target_zone == TrayZone::Collapsible);
            coll_clip = coll_clip.child(
                tray_empty_drop_zone(
                    "menubar-tray-empty-collapsible",
                    empty_c[2],
                    empty_c[3],
                    light_blend,
                    highlighted,
                    progress,
                )
                .absolute(empty_c[0] - geom.viewport_x, empty_c[1]),
            );
        }

        if let (Some(sess), Some(preview)) = (active_drag, drag_preview) {
            for id in &sess.rest_collapsible_ids {
                let Some(&item) = items_by_id.get(id.as_str()) else {
                    continue;
                };
                let rel_x = s
                    .tray_slot_springs
                    .get(id)
                    .map(|sp| sp.pos)
                    .or_else(|| preview.item_target_x.get(id).copied())
                    .unwrap_or(geom.viewport_x);
                let local_x = rel_x - geom.viewport_x;
                let mut btn = tray_item_button(
                    item,
                    monogram_bg,
                    secondary,
                    fg_alpha,
                    tray_hover_bg,
                    tray_press_bg,
                    tray_hover_border,
                    tray_press_border,
                    reduce_motion,
                    press_motion,
                )
                .absolute(local_x, 0.0)
                .transition(Transition::none());
                if progress < 1.0 {
                    btn = btn.opacity(progress);
                }
                coll_clip = coll_clip.child(btn);
            }
            // Keep the dragged collapsible item mounted at its exact tree path (hidden) so
            // Rune's active `on_drag` handler never drops mid-gesture when crossing `│`.
            if sess.origin_zone == TrayZone::Collapsible
                && let Some(&drag_item) = items_by_id.get(sess.id.as_str())
            {
                coll_clip = coll_clip.child(
                    tray_item_button(
                        drag_item,
                        monogram_bg,
                        secondary,
                        fg_alpha,
                        tray_hover_bg,
                        tray_press_bg,
                        tray_hover_border,
                        tray_press_border,
                        reduce_motion,
                        press_motion,
                    )
                    .absolute(0.0, 0.0)
                    .opacity(0.0)
                    .transition(Transition::none()),
                );
            }
        } else {
            for (j, item) in collapsible_items.iter().enumerate() {
                let local_x = (j as f32) * pitch;
                if local_x >= clip_w {
                    break;
                }
                let mut btn = tray_item_button(
                    item,
                    monogram_bg,
                    secondary,
                    fg_alpha,
                    tray_hover_bg,
                    tray_press_bg,
                    tray_hover_border,
                    tray_press_border,
                    reduce_motion,
                    press_motion,
                )
                .absolute(local_x, 0.0)
                .transition(Transition::none());
                if progress < 1.0 {
                    btn = btn.opacity(progress);
                }
                coll_clip = coll_clip.child(btn);
            }
        }

        viewport = viewport.child(coll_clip);
        strip = strip.child(viewport);
    }

    // Vertical translucent divider `│` (1px wide, 14 DIP tall, alpha = 0.22), rendered strictly
    // left of `pinned_left_edge` at rest and smoothly spring-displaced during active drag.
    let divider_rect = if let (Some(_sess), Some(preview)) = (active_drag, drag_preview) {
        let div_x = s
            .tray_divider_spring
            .map(|sp| sp.pos)
            .or(preview.divider_target_x);
        div_x.map(|x| {
            [
                x,
                (MENUBAR_TRAY_ITEM_H_DIP - MENUBAR_TRAY_DIVIDER_H_DIP) * 0.5,
                MENUBAR_TRAY_DIVIDER_W_DIP,
                MENUBAR_TRAY_DIVIDER_H_DIP,
            ]
        })
    } else {
        geom.divider
    };
    if let Some(div) = divider_rect {
        let div_alpha =
            (MENUBAR_TRAY_DIVIDER_ALPHA * progress.clamp(0.0, 1.0) * fg_alpha).clamp(0.0, 1.0);
        if div_alpha > 1e-4 {
            let div_color = lerp_color(
                Color::WHITE.alpha(div_alpha),
                Color::BLACK.alpha(div_alpha),
                light_blend,
            );
            strip = strip.child(
                el().key("menubar-tray-divider")
                    .absolute(div[0] - geom.left_edge, div[1])
                    .size(div[2], div[3])
                    .motion(Spring::NONE)
                    .transition(Transition::none())
                    .fill(div_color)
                    .inert(),
            );
        }
    }

    if let Some(empty_p) = geom.empty_pinned_zone {
        let highlighted = active_drag.is_some_and(|sess| sess.target_zone == TrayZone::Pinned);
        strip = strip.child(
            tray_empty_drop_zone(
                "menubar-tray-empty-pinned",
                empty_p[2],
                empty_p[3],
                light_blend,
                highlighted,
                progress,
            )
            .absolute(empty_p[0] - geom.left_edge, empty_p[1]),
        );
    }

    if let (Some(sess), Some(preview)) = (active_drag, drag_preview) {
        for id in &sess.rest_pinned_ids {
            let Some(&item) = items_by_id.get(id.as_str()) else {
                continue;
            };
            let rel_x = s
                .tray_slot_springs
                .get(id)
                .map(|sp| sp.pos)
                .or_else(|| preview.item_target_x.get(id).copied())
                .unwrap_or(geom.pinned_left_edge);
            strip = strip.child(
                tray_item_button(
                    item,
                    monogram_bg,
                    secondary,
                    fg_alpha,
                    tray_hover_bg,
                    tray_press_bg,
                    tray_hover_border,
                    tray_press_border,
                    reduce_motion,
                    press_motion,
                )
                .absolute(rel_x - geom.left_edge, 0.0)
                .transition(Transition::none()),
            );
        }
        // Keep dragged pinned item mounted at its exact tree path (hidden) so Rune's active
        // `on_drag` handler continues receiving Move/Up across the entire MenuBar.
        if sess.origin_zone == TrayZone::Pinned
            && let Some(&drag_item) = items_by_id.get(sess.id.as_str())
        {
            strip = strip.child(
                tray_item_button(
                    drag_item,
                    monogram_bg,
                    secondary,
                    fg_alpha,
                    tray_hover_bg,
                    tray_press_bg,
                    tray_hover_border,
                    tray_press_border,
                    reduce_motion,
                    press_motion,
                )
                .absolute(0.0, 0.0)
                .opacity(0.0)
                .transition(Transition::none()),
            );
        }

        // Lifted cursor-following drag ghost rendered top-most (`1.12x` scale + soft drop shadow).
        if let Some(&drag_item) = items_by_id.get(sess.id.as_str()) {
            let lift_scale = if reduce_motion {
                1.0
            } else {
                MENUBAR_TRAY_DRAG_LIFT_SCALE
            };
            let ghost_x =
                preview.drag_center_x - MENUBAR_TRAY_ITEM_W_DIP * 0.5 - geom.left_edge;
            let mut ghost = row()
                .key("menubar-tray-drag-ghost")
                .size(MENUBAR_TRAY_ITEM_W_DIP, MENUBAR_TRAY_ITEM_H_DIP)
                .absolute(ghost_x, 0.0)
                .center()
                .origin(0.5, 0.5)
                .scale(lift_scale)
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(tray_press_bg)
                .border(1.0, tray_press_border)
                .box_shadow(Shadow::core_animation(
                    0.0,
                    MENUBAR_TRAY_DRAG_SHADOW_OFFSET_Y_DIP,
                    MENUBAR_TRAY_DRAG_SHADOW_BLUR_DIP,
                    Color::BLACK.alpha(MENUBAR_TRAY_DRAG_SHADOW_ALPHA),
                ))
                .motion(Spring::NONE)
                .transition(Transition::none())
                .inert();
            if let Some(glyph) = tray_icon_glyph(drag_item, monogram_bg, secondary, fg_alpha) {
                ghost = ghost.child(glyph);
            }
            strip = strip.child(ghost);
        }
    } else {
        for (item, r) in pinned_items.iter().zip(geom.pinned.iter()) {
            strip = strip.child(
                tray_item_button(
                    item,
                    monogram_bg,
                    secondary,
                    fg_alpha,
                    tray_hover_bg,
                    tray_press_bg,
                    tray_hover_border,
                    tray_press_border,
                    reduce_motion,
                    press_motion,
                )
                .absolute(r[0] - geom.left_edge, r[1]),
            );
        }
    }

    strip
}

#[allow(clippy::too_many_arguments)]
fn tray_item_button(
    item: &TrayIconViewItem,
    monogram_bg: Color,
    secondary: Color,
    fg_alpha: f32,
    hover_bg: Color,
    press_bg: Color,
    hover_border: Color,
    press_border: Color,
    reduce_motion: bool,
    press_motion: (Anim, Anim),
) -> El {
    let id_layout = item.id.clone();
    let id_hover = item.id.clone();
    let id_move = item.id.clone();
    let id_click = item.id.clone();
    let id_right = item.id.clone();

    let glyph = tray_icon_glyph(item, monogram_bg, secondary, fg_alpha);

    let mut btn = row()
        .key(format!("menubar-tray-item-{}", item.id))
        .role("button")
        .label(if item.tooltip.is_empty() {
            item.id.clone()
        } else {
            item.tooltip.clone()
        })
        .size(MENUBAR_TRAY_ITEM_W_DIP, MENUBAR_TRAY_ITEM_H_DIP)
        .center()
        .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover_fill(hover_bg)
        .press_fill(press_bg)
        .border(1.0, Color::TRANSPARENT)
        .hover_border(hover_border)
        .press_border(press_border)
        .press_scale(if reduce_motion {
            1.0
        } else {
            GLASS_PRESS_PILL_SCALE
        })
        .press_motion(press_motion.0, press_motion.1)
        .no_focus_ring()
        .on_layout_tx(move |state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] > 0.0 && !state.is_tray_item_dragged(&id_layout) {
                state
                    .tray_anchors
                    .insert(id_layout.clone(), rect[0] + rect[2] * 0.5);
                state.tray_rects.insert(id_layout.clone(), rect);
                if let Some(cb) = &state.callbacks.on_tray_rect {
                    cb(Some(id_layout.as_str()), rect);
                }
            }
            tx.live_only();
        })
        .on_hover_change(move |state: &mut MenuBarState, hovered: bool, tx: &mut Tx| {
            tx.live_only();
            if state.is_tray_dragging() {
                return;
            }
            if hovered {
                let now = tx.clock();
                let is_known_flyout = state.is_known_custom_flyout_id(&id_hover);
                if let Some(cmd) = state
                    .tray_tooltip
                    .enter_with_profile(&id_hover, now, is_known_flyout)
                {
                    state.emit_tray_tooltip_hide_command(cmd);
                }
                if let Some(move_cb) = &state.callbacks.on_tray_pointer_move {
                    let anchor = state.tray_anchors.get(&id_hover).copied().unwrap_or(0.0);
                    move_cb(Some((id_hover.as_str(), anchor)));
                }
                if let Some(deadline) = state.tray_tooltip.next_deadline() {
                    tx.wake_after(std::time::Duration::from_secs_f64((deadline - now).max(0.0)));
                }
            } else {
                state.tray_tooltip.leave_icon(&id_hover);
            }
        })
        .on_pointer_move_local(move |state: &mut MenuBarState, _pt, tx: &mut Tx| {
            tx.live_only();
            if state.is_tray_dragging() {
                return;
            }
            if let Some(move_cb) = &state.callbacks.on_tray_pointer_move {
                let anchor = state.tray_anchors.get(&id_move).copied().unwrap_or(0.0);
                move_cb(Some((id_move.as_str(), anchor)));
            }
        })
        .on_drag(move |state: &mut MenuBarState, d: &mut Drag, tx: &mut Tx| {
            let [wx, wy] = d.window_point();
            match d.phase {
                Phase::Down => {
                    // Never forward click on pointer-down! Record pending press for 4.0 DIP
                    // click-vs-drag disambiguation.
                    let _ = state.begin_tray_press(&id_click, wx, wy, d.clicks);
                }
                Phase::Move => {
                    if state.update_tray_drag(wx, wy, tx.clock()) {
                        tx.wake_after(std::time::Duration::ZERO);
                    }
                }
                Phase::Up => {
                    if d.cancelled() {
                        if state.cancel_tray_drag(tx.clock()) {
                            tx.wake_after(std::time::Duration::ZERO);
                        }
                    } else {
                        let _ = state.finish_tray_press_or_drag(wx, wy, tx.clock());
                        if state.tray_animating()
                            || state.tray_peek_animating()
                            || state.tray_reorder_animating()
                        {
                            tx.wake_after(std::time::Duration::ZERO);
                        }
                    }
                }
            }
        })
        .on_secondary_press(move |state: &mut MenuBarState, _pt, tx: &mut Tx| {
            if state.is_tray_dragging() {
                return;
            }
            let _ = state.on_tray_mouse_button_down();
            if let Some(cb) = &state.callbacks.on_tray_click {
                cb(&id_right, TrayClickEvent::RightClick);
            }
            if state.clear_tray_item_blinking(&id_right) && state.tray_peek_animating() {
                tx.wake_after(std::time::Duration::ZERO);
            }
        });
    if let Some(glyph) = glyph {
        btn = btn.child(glyph);
    }
    btn
}

#[allow(clippy::too_many_arguments)]
fn battery_indicator(
    percent: u8,
    charging: bool,
    primary: Color,
    secondary: Color,
    hover_bg: Color,
    transparent_mode: bool,
    label_shadow_color: Color,
    fg_alpha: f32,
) -> El {
    let fill_color = if charging {
        srgb_rgba(
            BATTERY_CHARGING_GREEN.0,
            BATTERY_CHARGING_GREEN.1,
            BATTERY_CHARGING_GREEN.2,
            (0.96 * fg_alpha).clamp(0.0, 1.0),
        )
    } else if percent <= 20 {
        srgb_rgba(255, 92, 84, (0.96 * fg_alpha).clamp(0.0, 1.0))
    } else {
        primary
    };
    let inner_w = (16.0 * (f32::from(percent) / 100.0)).clamp(2.0, 16.0);
    let outline_color = scale_color_alpha(primary, 0.55);

    let mut body = el()
        .size(20.0, 11.0)
        .radius(3.0)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .border(1.0, outline_color)
        .pl(2.0)
        .pr(2.0)
        .center_y()
        .child(
            el().size(inner_w, 7.0)
                .radius(1.5)
                .motion(Spring::NONE)
                .transition(Transition::none())
                .fill(fill_color),
        );
    if charging {
        // Bolt centered on the 20x11 body (10x10 glyph => x 5, y 0.5): knockout first, white on top.
        let knockout = Color::BLACK.alpha((0.6 * fg_alpha).clamp(0.0, 1.0));
        body = body.child(
            el()
                .size(10.0, 10.0)
                .center()
                .motion(Spring::NONE)
                .transition(Transition::none())
                .absolute(5.0, 0.5)
                .child(icon(&BOLT_KNOCKOUT_ICON, 10.0).color(knockout))
                .child(
                    icon(&BOLT_ICON, 10.0)
                        .color(Color::WHITE)
                        .absolute(0.0, 0.0),
                ),
        );
    }

    let cap = el()
        .size(1.8, 4.5)
        .radius(1.0)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .fill(outline_color);

    row()
        .key("menubar-battery")
        .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(hover_bg)
        .child(menubar_label(
            &format!("{percent}%"),
            TextStyle::new(11.5, 520.0).features("'tnum' 1"),
            secondary,
            transparent_mode,
            label_shadow_color,
        ))
        .child(row().gap(1.5).center_y().child(body).child(cap))
}

#[cfg(test)]
mod tests;
