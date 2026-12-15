use macos_kit::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM};
use rune::{Anim, Color, El, Icon, Spring, TextStyle, Transition, Tx, el, icon, row, text};

use crate::colors::lerp_color;
use crate::i18n::I18nStrings;
use crate::popover::{ETHERNET_RJ45_ICON, WIFI_OFF_SLASH_ICON, wifi_signal_icon_for_bars};
use crate::state::{
    MenuBarNetworkIconState, MenuBarState, MenuBarTriggerKind, TrayIconViewItem,
};
use crate::tokens::{
    MENUBAR_HIGHLIGHT_RADIUS_DIP, MENUBAR_RIGHT_GUTTER_DIP, MENUBAR_SAFE_MARGIN_X_DIP,
    MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP,
};
use crate::tray_strip::{TrayDragPreviewLayout, TrayDragSession, TrayStripGeometry};

use super::tray::system_tray_strip;
use super::trigger_rects::{
    bind_headless_menubar_trigger, bind_menubar_popover_trigger, clear_battery_trigger_rect_for,
    record_trigger_rect_for,
};
use super::{palette, scale_color_alpha, split_clock_date_time};
use super::MENUBAR_CLOCK_DATE_TIME_GAP_DIP;

/// Minimal monochrome 4-pane Microsoft/Windows emblem (top-left menu trigger).
static SHELL_GLYPH: Icon = Icon {
    name: "shell-microsoft-glyph",
    view: 16.0,
    body: r#"<rect x="1.5" y="1.5" width="6" height="6" rx="1.2" fill="currentColor"/><rect x="8.5" y="1.5" width="6" height="6" rx="1.2" fill="currentColor"/><rect x="1.5" y="8.5" width="6" height="6" rx="1.2" fill="currentColor"/><rect x="8.5" y="8.5" width="6" height="6" rx="1.2" fill="currentColor"/>"#,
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
    body: r#"<path d="M7.2 1L2.6 6.7h3l-.8 4.3 4.6-5.7h-3L7.2 1z" fill="currentColor" stroke="currentColor" stroke-width="1.0" stroke-linejoin="round"/>"#,
};

/// Authentic macOS Sequoia Control Center dual-switch glyph.
static CONTROL_CENTER_ICON: Icon = Icon {
    name: "menubar-control-center",
    view: 16.0,
    body: r#"<rect x="2.0" y="2.8" width="12.0" height="4.3" rx="2.15" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="11.6" cy="4.95" r="1.45" fill="currentColor"/><rect x="2.0" y="8.9" width="12.0" height="4.3" rx="2.15" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="4.4" cy="11.05" r="1.45" fill="currentColor"/>"#,
};

/// Crisp monochrome crescent moon icon rendered left of the clock when Do Not Disturb is active,
/// centered strictly at `(12.00, 12.00)` on a unified `24×24` canvas (`[3.54, 20.46]²`).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) static DND_MOON_ICON: Icon = Icon {
    name: "menubar-dnd-moon",
    view: 24.0,
    body: r#"<path d="M10.89 3.54A8.5 8.5 0 1 0 20.46 13.11A6.9 6.9 0 0 1 10.89 3.54Z" fill="currentColor"/>"#,
};

pub(super) struct MenuBarClusterTheme {
    pub(super) strings: &'static I18nStrings,
    pub(super) transparent_mode: bool,
    pub(super) reduce_transparency: bool,
    pub(super) light_blend: f32,
    pub(super) fg_alpha: f32,
    pub(super) primary: Color,
    pub(super) secondary: Color,
    pub(super) muted: Color,
    pub(super) hover_bg: Color,
    pub(super) press_bg: Color,
    pub(super) active_bg: Color,
    pub(super) active_border: Color,
    pub(super) label_shadow_color: Color,
    pub(super) press_motion: (Anim, Anim),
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
    let fg = text(value)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .font(style)
        .color(color);
    if !transparent_mode {
        return fg;
    }
    el().motion(Spring::NONE)
        .transition(Transition::none())
        .child(
            text(value)
                .key("shadow")
                .motion(Spring::NONE)
                .transition(Transition::none())
                .absolute(0.0, 1.0)
                .font(style)
                .color(shadow_color),
        )
        .child(fg.key("fg"))
}

#[allow(clippy::too_many_arguments)]
fn menubar_truncated_label(
    key: &'static str,
    value: &str,
    style: TextStyle,
    color: Color,
    max_w: f32,
    shrink: bool,
    transparent_mode: bool,
    shadow_color: Color,
) -> El {
    let mut fg = text(value)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .max_w(max_w)
        .truncate()
        .font(style)
        .color(color);
    if shrink {
        fg = fg.shrink();
    }
    if !transparent_mode {
        return fg.key(key);
    }
    let mut shadow = text(value)
        .key("shadow")
        .motion(Spring::NONE)
        .transition(Transition::none())
        .absolute(0.0, 1.0)
        .max_w(max_w)
        .truncate()
        .font(style)
        .color(shadow_color);
    if shrink {
        shadow = shadow.shrink();
    }
    let mut wrap = el()
        .key(key)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .max_w(max_w);
    if shrink {
        wrap = wrap.shrink();
    }
    wrap.child(shadow).child(fg.key("fg"))
}

fn build_shell_button(s: &MenuBarState, theme: &MenuBarClusterTheme) -> El {
    let shell_active = s.active_trigger == Some(MenuBarTriggerKind::AppleMenu);
    apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            bind_menubar_popover_trigger(
                row()
                    .key("menubar-shell-btn")
                    .role("button")
                    .label(theme.strings.menubar_shell_menu)
                    .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                    .px(10.0)
                    .center()
                    .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if shell_active {
                        theme.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if shell_active {
                            theme.active_border
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if shell_active {
                        Color::TRANSPARENT
                    } else {
                        theme.hover_bg
                    })
                    .press(if shell_active {
                        Color::TRANSPARENT
                    } else {
                        theme.press_bg
                    })
                    .press_motion(theme.press_motion.0, theme.press_motion.1)
                    .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                        state.anchors.apple_x = rect[0] + rect[2] * 0.5;
                        record_trigger_rect_for(state.monitor_id, |r| r.apple = rect);
                        tx.live_only();
                    }),
            ),
            s.headless_direct_triggers,
            MenuBarTriggerKind::AppleMenu,
        ),
        shell_active,
        theme.reduce_transparency,
    )
    .child(
        icon(&SHELL_GLYPH, 13.5)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(theme.primary),
    )
}

fn build_menubar_text_trigger(
    key: &'static str,
    label: &'static str,
    active: bool,
    kind: MenuBarTriggerKind,
    headless_direct: bool,
    theme: &MenuBarClusterTheme,
) -> El {
    apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            bind_menubar_popover_trigger(
                row()
                    .key(key)
                    .role("button")
                    .label(label)
                    .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                    .px(10.0)
                    .center()
                    .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if active {
                        theme.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if active {
                            theme.active_border
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if active {
                        Color::TRANSPARENT
                    } else {
                        theme.hover_bg
                    })
                    .press(if active {
                        Color::TRANSPARENT
                    } else {
                        theme.press_bg
                    })
                    .press_motion(theme.press_motion.0, theme.press_motion.1)
                    .on_layout_tx(move |state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                        let cx = rect[0] + rect[2] * 0.5;
                        match kind {
                            MenuBarTriggerKind::WorkspaceMenu => {
                                state.anchors.workspace_x = cx;
                                record_trigger_rect_for(state.monitor_id, |r| r.workspace = rect);
                            }
                            MenuBarTriggerKind::Widgets => {
                                state.anchors.widgets_x = cx;
                                record_trigger_rect_for(state.monitor_id, |r| r.widgets = rect);
                            }
                            MenuBarTriggerKind::Settings => {
                                state.anchors.settings_x = cx;
                                record_trigger_rect_for(state.monitor_id, |r| r.settings = rect);
                            }
                            _ => {
                                state.anchors.window_x = cx;
                                record_trigger_rect_for(state.monitor_id, |r| r.window = rect);
                            }
                        }
                        tx.live_only();
                    }),
            ),
            headless_direct,
            kind,
        ),
        active,
        theme.reduce_transparency,
    )
    .child(menubar_label(
        label,
        TextStyle::new(13.0, FONT_WEIGHT_MEDIUM),
        if active {
            theme.primary
        } else {
            theme.secondary
        },
        theme.transparent_mode,
        theme.label_shadow_color,
    ))
}

pub(super) fn build_left_cluster(
    s: &MenuBarState,
    show_app_name: bool,
    title_budget: f32,
    theme: &MenuBarClusterTheme,
) -> El {
    let shell_btn = build_shell_button(s, theme);
    let app_name = menubar_truncated_label(
        "menubar-app-name",
        if s.active_app_name.trim().is_empty() {
            theme.strings.menubar_desktop
        } else {
            s.active_app_name.as_str()
        },
        TextStyle::new(13.0, FONT_WEIGHT_BOLD),
        theme.primary,
        160.0,
        false,
        theme.transparent_mode,
        theme.label_shadow_color,
    );

    let window_btn = build_menubar_text_trigger(
        "menubar-item-Window",
        theme.strings.menubar_window,
        s.active_trigger == Some(MenuBarTriggerKind::WindowMenu),
        MenuBarTriggerKind::WindowMenu,
        s.headless_direct_triggers,
        theme,
    );
    let workspace_btn = build_menubar_text_trigger(
        "menubar-item-Workspace",
        theme.strings.menubar_workspace,
        s.active_trigger == Some(MenuBarTriggerKind::WorkspaceMenu),
        MenuBarTriggerKind::WorkspaceMenu,
        s.headless_direct_triggers,
        theme,
    );
    let widgets_btn = build_menubar_text_trigger(
        "menubar-item-Widgets",
        theme.strings.menubar_widgets,
        s.active_trigger == Some(MenuBarTriggerKind::Widgets),
        MenuBarTriggerKind::Widgets,
        s.headless_direct_triggers,
        theme,
    );
    let settings_btn = build_menubar_text_trigger(
        "menubar-item-Settings",
        theme.strings.menubar_settings,
        s.active_trigger == Some(MenuBarTriggerKind::Settings),
        MenuBarTriggerKind::Settings,
        s.headless_direct_triggers,
        theme,
    );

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
                .px(10.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .child(app_name),
        );
    }
    left = left
        .child(window_btn)
        .child(workspace_btn)
        .child(widgets_btn)
        .child(settings_btn);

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
                    .fill(theme.muted)
                    .ml(4.0)
                    .mr(4.0),
            )
            .child(menubar_truncated_label(
                "menubar-window-title",
                s.active_window_title.as_str(),
                TextStyle::new(12.0, 450.0),
                theme.muted,
                title_budget,
                true,
                theme.transparent_mode,
                theme.label_shadow_color,
            ));
    }

    left
}

fn build_network_button(s: &MenuBarState, theme: &MenuBarClusterTheme) -> El {
    let net_active = s.active_trigger == Some(MenuBarTriggerKind::Network);
    let (net_glyph, net_color, net_icon_key) = match s.network_icon {
        MenuBarNetworkIconState::Wifi { bars } => (
            wifi_signal_icon_for_bars(true, true, true, Some(bars)),
            theme.primary,
            "menubar-network-wifi",
        ),
        MenuBarNetworkIconState::Ethernet => (
            &ETHERNET_RJ45_ICON,
            theme.primary,
            "menubar-network-ethernet",
        ),
        MenuBarNetworkIconState::Disconnected => (
            &WIFI_OFF_SLASH_ICON,
            theme.secondary,
            "menubar-network-disconnected",
        ),
    };
    apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            bind_menubar_popover_trigger(
                row()
                    .key("menubar-network")
                    .role("button")
                    .label(theme.strings.menubar_network)
                    .size(26.0, MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                    .center()
                    .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if net_active {
                        theme.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if net_active {
                            theme.active_border
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if net_active {
                        Color::TRANSPARENT
                    } else {
                        theme.hover_bg
                    })
                    .press(if net_active {
                        Color::TRANSPARENT
                    } else {
                        theme.press_bg
                    })
                    .motion(Spring::NONE)
                    .press_motion(theme.press_motion.0, theme.press_motion.1)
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
            s.headless_direct_triggers,
            MenuBarTriggerKind::Network,
        ),
        net_active,
        theme.reduce_transparency,
    )
    .child(
        icon(net_glyph, 14.0)
            .key(net_icon_key)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(net_color),
    )
}

fn build_control_center_button(s: &MenuBarState, theme: &MenuBarClusterTheme) -> El {
    let cc_active = s.active_trigger == Some(MenuBarTriggerKind::ControlCenter);
    apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            bind_menubar_popover_trigger(
                row()
                    .key("menubar-control-center")
                    .role("button")
                    .label(theme.strings.menubar_control_center)
                    .size(26.0, MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                    .center()
                    .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if cc_active {
                        theme.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if cc_active {
                            theme.active_border
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if cc_active {
                        Color::TRANSPARENT
                    } else {
                        theme.hover_bg
                    })
                    .press(if cc_active {
                        Color::TRANSPARENT
                    } else {
                        theme.press_bg
                    })
                    .motion(Spring::NONE)
                    .press_motion(theme.press_motion.0, theme.press_motion.1)
                    .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                        state.anchors.control_center_x = rect[0] + rect[2] * 0.5;
                        record_trigger_rect_for(state.monitor_id, |r| r.control_center = rect);
                        tx.live_only();
                    }),
            ),
            s.headless_direct_triggers,
            MenuBarTriggerKind::ControlCenter,
        ),
        cc_active,
        theme.reduce_transparency,
    )
    .child(
        icon(&CONTROL_CENTER_ICON, 14.0)
            .motion(Spring::NONE)
            .transition(Transition::none())
            .color(theme.primary),
    )
}

fn battery_indicator(
    percent: u8,
    charging: bool,
    battery_active: bool,
    headless_direct: bool,
    theme: &MenuBarClusterTheme,
) -> El {
    let fill_color = if charging {
        palette::battery_charging_fill(theme.fg_alpha)
    } else if percent <= 20 {
        palette::battery_low_fill(theme.fg_alpha)
    } else {
        theme.primary
    };
    let inner_w = (17.0 * (f32::from(percent) / 100.0)).clamp(2.0, 17.0);
    let outline_color = scale_color_alpha(theme.primary, 0.55);

    let mut body = el()
        .size(21.0, 11.5)
        .radius(3.0)
        .motion(Spring::NONE)
        .transition(Transition::none())
        .border(1.0, outline_color)
        .pl(2.0)
        .pr(2.0)
        .center_y()
        .child(
            el().size(inner_w, 7.5)
                .radius(1.5)
                .motion(Spring::NONE)
                .transition(Transition::none())
                .fill(fill_color),
        );
    if charging {
        // Crisp 8.5 DIP bolt centered on the 21x11.5 body: subtle 1.0px knockout first, white on top.
        let knockout = Color::BLACK.alpha((0.52 * theme.fg_alpha).clamp(0.0, 1.0));
        body = body.child(
            el().size(8.5, 8.5)
                .center()
                .motion(Spring::NONE)
                .transition(Transition::none())
                .absolute(6.25, 1.5)
                .child(icon(&BOLT_KNOCKOUT_ICON, 8.5).color(knockout))
                .child(
                    icon(&BOLT_ICON, 8.5)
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

    apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            bind_menubar_popover_trigger(
                row()
                    .key("menubar-battery")
                    .role("button")
                    .label(theme.strings.menubar_battery)
                    .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                    .continuous_corners()
                    .fill(if battery_active {
                        theme.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if battery_active {
                            theme.active_border
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(if battery_active {
                        Color::TRANSPARENT
                    } else {
                        theme.hover_bg
                    })
                    .press(if battery_active {
                        Color::TRANSPARENT
                    } else {
                        theme.press_bg
                    })
                    .motion(Spring::NONE)
                    .press_motion(theme.press_motion.0, theme.press_motion.1)
                    .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                        state.anchors.battery_x = rect[0] + rect[2] * 0.5;
                        record_trigger_rect_for(state.monitor_id, |r| r.battery = rect);
                        tx.live_only();
                    }),
            ),
            headless_direct,
            MenuBarTriggerKind::Battery,
        ),
        battery_active,
        theme.reduce_transparency,
    )
    .child(menubar_label(
        &format!("{percent}%"),
        TextStyle::new(11.5, 520.0).features("'tnum' 1"),
        theme.secondary,
        theme.transparent_mode,
        theme.label_shadow_color,
    ))
    .child(row().gap(1.5).center_y().child(body).child(cap))
}

fn build_clock_button(s: &MenuBarState, theme: &MenuBarClusterTheme) -> El {
    let clock_active = s.active_trigger == Some(MenuBarTriggerKind::Clock);
    let mut clock_btn = apply_menubar_active_capsule_blur(
        bind_headless_menubar_trigger(
            row()
                .key("menubar-clock")
                .role("button")
                .label(theme.strings.menubar_clock)
                .h(MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP)
                .px(9.0)
                .gap(5.0)
                .center()
                .radius(MENUBAR_HIGHLIGHT_RADIUS_DIP)
                .continuous_corners()
                .fill(if clock_active {
                    theme.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if clock_active {
                        theme.active_border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if clock_active {
                    Color::TRANSPARENT
                } else {
                    theme.hover_bg
                })
                .press(if clock_active {
                    Color::TRANSPARENT
                } else {
                    theme.press_bg
                })
                .motion(Spring::NONE)
                .press_motion(theme.press_motion.0, theme.press_motion.1)
                .on_layout_tx(|state: &mut MenuBarState, rect: [f32; 4], tx: &mut Tx| {
                    state.anchors.clock_x = rect[0] + rect[2] * 0.5;
                    state.clock_rect_dip = rect;
                    record_trigger_rect_for(state.monitor_id, |r| r.clock = rect);
                    tx.live_only();
                }),
            s.headless_direct_triggers,
            MenuBarTriggerKind::Clock,
        ),
        clock_active,
        theme.reduce_transparency,
    );

    if s.do_not_disturb {
        clock_btn = clock_btn.child(
            icon(&DND_MOON_ICON, 11.5)
                .key("menubar-dnd-moon")
                .motion(Spring::NONE)
                .transition(Transition::none())
                .color(theme.primary),
        );
    }

    let clock_style = TextStyle::new(13.0, FONT_WEIGHT_MEDIUM).features("'tnum' 1");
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
                    theme.primary,
                    theme.transparent_mode,
                    theme.label_shadow_color,
                )
                .key("menubar-clock-date"),
            )
            .child(
                menubar_label(
                    time_part,
                    clock_style,
                    theme.primary,
                    theme.transparent_mode,
                    theme.label_shadow_color,
                )
                .key("menubar-clock-time"),
            )
    } else {
        menubar_label(
            s.clock_text.as_str(),
            clock_style,
            theme.primary,
            theme.transparent_mode,
            theme.label_shadow_color,
        )
        .key("menubar-clock-text")
    };

    clock_btn.child(clock_label)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_right_cluster(
    s: &MenuBarState,
    tray_len: usize,
    displayed_left_items: &[&TrayIconViewItem],
    pinned_items: &[&TrayIconViewItem],
    left_zone_progress: f32,
    tray_geom: &TrayStripGeometry,
    active_drag_session: Option<&TrayDragSession>,
    drag_preview: Option<&TrayDragPreviewLayout>,
    theme: &MenuBarClusterTheme,
) -> El {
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
            pinned_items,
            left_zone_progress,
            tray_geom,
            active_drag_session,
            drag_preview,
            theme.strings,
            theme.light_blend,
            theme.secondary,
            theme.fg_alpha,
            s.reduce_motion,
            theme.press_motion,
        ));
        right = right.child(
            el().size(1.0, 12.0)
                .motion(Spring::NONE)
                .transition(Transition::none())
                .fill(scale_color_alpha(
                    lerp_color(
                        Color::WHITE.alpha(0.14),
                        palette::tray_separator_light(),
                        theme.light_blend,
                    ),
                    theme.fg_alpha,
                ))
                .mx((MENUBAR_RIGHT_GUTTER_DIP - 1.0) * 0.5),
        );
    }

    right = right.child(build_network_button(s, theme));

    if let Some(pct) = s.battery_percent {
        let clamped = pct.min(100);
        let battery_active = s.active_trigger == Some(MenuBarTriggerKind::Battery);
        right = right.child(battery_indicator(
            clamped,
            s.is_charging,
            battery_active,
            s.headless_direct_triggers,
            theme,
        ));
    } else {
        clear_battery_trigger_rect_for(s.monitor_id);
    }

    right = right.child(build_control_center_button(s, theme));
    right.child(build_clock_button(s, theme))
}
