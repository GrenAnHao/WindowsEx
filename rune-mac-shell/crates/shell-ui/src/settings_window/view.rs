//! Top-level declarative layout and chrome for `shell-ui::settings_window`.

use rune::{
    Cx, Drag, El, Icon, Key, KeyEvent, Phase, ScrollFade, ScrollSpec, TextStyle, Tx, col, el,
    icon, row, spacer, text,
};

use crate::appearance::GlassEffectStyle;
use crate::colors::{
    FloatingElevation, GlassMaterialVariant, apply_floating_elevation_shadow,
    apply_popover_dual_hairline_bezel_with_accessibility, apply_unified_glass_surface,
    settings_close_dot_border, settings_close_dot_fill, settings_close_dot_hover_fill,
    settings_diag_status_color, settings_primary_action_border, settings_primary_action_fill,
    settings_primary_action_hover_fill, settings_reset_button_fill,
    settings_reset_button_hover_fill, settings_sidebar_active_fill, settings_sidebar_bg,
    settings_sidebar_divider, settings_sidebar_hover_fill,
};
use crate::tokens::{
    SETTINGS_SIDEBAR_WIDTH_DIP, SETTINGS_TITLEBAR_HEIGHT_DIP, SETTINGS_WINDOW_CORNER_RADIUS_DIP,
    SETTINGS_WINDOW_HEIGHT_DIP, SETTINGS_WINDOW_WIDTH_DIP,
};

use super::controls::SettingsTheme;
use super::sections::{
    build_appearance_tab, build_dock_tab, build_launchpad_tab, build_menubar_tab, build_windows_tab,
};
use super::state::{SettingsTab, SettingsWindowState};

static TAB_APPEARANCE_ICON: Icon = Icon {
    name: "settings-tab-appearance",
    view: 16.0,
    body: r#"<path d="M8 2.2a5.8 5.8 0 1 0 0 11.6c.9 0 1.4-.5 1.4-1.2 0-.4-.2-.8-.4-1-.3-.3-.4-.6-.4-1 0-.7.6-1.2 1.3-1.2h1.4c1.4 0 2.5-1 2.5-2.4C13.8 4.1 11.2 2.2 8 2.2Z" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="5.4" cy="6.6" r="0.9" fill="currentColor"/><circle cx="8" cy="5.0" r="0.9" fill="currentColor"/><circle cx="10.6" cy="6.6" r="0.9" fill="currentColor"/>"#,
};

static TAB_DOCK_ICON: Icon = Icon {
    name: "settings-tab-dock",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.6" width="11.6" height="10.8" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="4.0" y="9.8" width="8.0" height="2.0" rx="1.0" fill="currentColor"/>"#,
};

static TAB_MENUBAR_ICON: Icon = Icon {
    name: "settings-tab-menubar",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.6" width="11.6" height="10.8" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="2.8" y="3.2" width="10.4" height="2.6" rx="1.0" fill="currentColor"/>"#,
};

static TAB_LAUNCHPAD_ICON: Icon = Icon {
    name: "settings-tab-launchpad",
    view: 16.0,
    body: r#"<rect x="2.4" y="2.4" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="6.5" y="2.4" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="10.6" y="2.4" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="2.4" y="6.5" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="6.5" y="6.5" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="10.6" y="6.5" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="2.4" y="10.6" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="6.5" y="10.6" width="3.0" height="3.0" rx="0.8" fill="currentColor"/><rect x="10.6" y="10.6" width="3.0" height="3.0" rx="0.8" fill="currentColor"/>"#,
};

static TAB_WINDOWS_ICON: Icon = Icon {
    name: "settings-tab-windows",
    view: 16.0,
    body: r#"<rect x="2.2" y="3.2" width="8.0" height="7.0" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="5.8" y="5.8" width="8.0" height="7.0" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/>"#,
};

static SIDEBAR_ISSUE_LOG_ICON: Icon = Icon {
    name: "settings-sidebar-issue-log",
    view: 16.0,
    body: r#"<path d="M4.2 2.2h5.2l3 3v8.6a1 1 0 0 1-1 1H4.2a1 1 0 0 1-1-1V3.2a1 1 0 0 1 1-1Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M9.4 2.2v3h3" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M5.4 8.2h5.2M5.4 11h3.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

fn tab_icon(tab: SettingsTab) -> &'static Icon {
    match tab {
        SettingsTab::Appearance => &TAB_APPEARANCE_ICON,
        SettingsTab::Dock => &TAB_DOCK_ICON,
        SettingsTab::MenuBar => &TAB_MENUBAR_ICON,
        SettingsTab::Launchpad => &TAB_LAUNCHPAD_ICON,
        SettingsTab::Windows => &TAB_WINDOWS_ICON,
    }
}

fn build_sidebar_footer(s: &SettingsWindowState, theme: SettingsTheme) -> El {
    let strings = s.locale.strings();
    let export_log_btn = row()
        .key("settings-export-issue-log-btn")
        .role("button")
        .label(strings.settings_sidebar_export_log)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(6.0)
        .center()
        .radius(8.0)
        .continuous_corners()
        .fill(settings_primary_action_fill(theme.dark))
        .hover(settings_primary_action_hover_fill(theme.dark))
        .border(1.0, settings_primary_action_border(theme.dark))
        .hit()
        .on_press(|st: &mut SettingsWindowState| {
            if let Some(cb) = &st.callbacks.on_export_diagnostics {
                cb();
            }
        })
        .child(icon(&SIDEBAR_ISSUE_LOG_ICON, 14.0).color(settings_diag_status_color(theme.dark)))
        .child(
            text(strings.settings_sidebar_export_log)
                .font(TextStyle::new(12.2, 580.0))
                .color(theme.primary)
                .truncate(),
        );

    let reset_btn = row()
        .key("settings-reset-defaults-btn")
        .role("button")
        .label(strings.settings_reset_defaults)
        .w_full()
        .h(32.0)
        .px(10.0)
        .center()
        .radius(8.0)
        .continuous_corners()
        .fill(settings_reset_button_fill(theme.dark))
        .hover(settings_reset_button_hover_fill(theme.dark))
        .hit()
        .on_press(|st: &mut SettingsWindowState| {
            if let Some(cb) = &st.callbacks.on_reset_defaults {
                cb();
            }
        })
        .child(
            text(strings.settings_reset_defaults)
                .font(TextStyle::new(12.2, 540.0))
                .color(theme.secondary)
                .truncate(),
        );

    let mut footer = col().w_full().padding(12.0).gap(8.0);
    if let Some(msg) = s.diag_status_text.as_deref()
        && !msg.trim().is_empty()
    {
        footer = footer.child(
            row().key("settings-diag-status").w_full().px(2.0).child(
                text(msg)
                    .font(TextStyle::new(11.0, 500.0))
                    .color(settings_diag_status_color(theme.dark))
                    .wrap(),
            ),
        );
    }
    footer.child(export_log_btn).child(reset_btn)
}

fn build_sidebar(s: &SettingsWindowState, theme: SettingsTheme) -> El {
    let strings = s.locale.strings();
    let close_dot = el()
        .key("settings-close-btn")
        .role("button")
        .label(strings.settings_close_label)
        .size(13.0, 13.0)
        .radius(6.5)
        .fill(settings_close_dot_fill())
        .hover(settings_close_dot_hover_fill())
        .border(1.0, settings_close_dot_border())
        .hit()
        .on_press(|st: &mut SettingsWindowState| {
            if let Some(cb) = &st.callbacks.on_close {
                cb();
            }
        });

    let drag_title = row()
        .key("settings-sidebar-drag")
        .grow(1.0)
        .h_full()
        .center_y()
        .hit()
        .on_drag(|st: &mut SettingsWindowState, d: &mut Drag, _| {
            if matches!(d.phase, Phase::Down)
                && let Some(cb) = &st.callbacks.on_drag_titlebar
            {
                cb();
            }
        })
        .child(
            text(strings.settings_window_title)
                .font(TextStyle::new(13.5, 640.0))
                .color(theme.secondary)
                .truncate(),
        );

    let top_bar = row()
        .w_full()
        .h(SETTINGS_TITLEBAR_HEIGHT_DIP)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .child(close_dot)
        .child(drag_title);

    let mut nav_list = col().w_full().px(10.0).py(4.0).gap(3.0);
    let hover = settings_sidebar_hover_fill(theme.dark);
    let active_fill = settings_sidebar_active_fill(theme.dark);

    for tab in SettingsTab::ALL {
        let active = s.active_tab == tab;
        let label = tab.label(s.locale);
        let mut item = row()
            .key(format!("settings-tab-{}", tab.key_slug()))
            .role("button")
            .label(label)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(9.0)
            .center_y()
            .radius(8.0)
            .continuous_corners()
            .hit()
            .on_press(move |st: &mut SettingsWindowState| st.select_tab(tab));
        item = if active {
            item.fill(active_fill)
        } else {
            item.hover(hover)
        };
        item = item
            .child(icon(tab_icon(tab), 15.0).color(if active {
                theme.accent
            } else {
                theme.secondary
            }))
            .child(
                text(label)
                    .font(TextStyle::new(13.0, if active { 620.0 } else { 500.0 }))
                    .color(if active {
                        theme.primary
                    } else {
                        theme.secondary
                    })
                    .truncate(),
            );
        nav_list = nav_list.child(item);
    }

    col()
        .key("settings-sidebar")
        .w(SETTINGS_SIDEBAR_WIDTH_DIP)
        .h_full()
        .fill(settings_sidebar_bg(theme.dark, theme.reduce_transparency))
        .child(top_bar)
        .child(nav_list)
        .child(spacer())
        .child(build_sidebar_footer(s, theme))
}

fn build_detail_pane(s: &SettingsWindowState, theme: SettingsTheme) -> El {
    let strings = s.locale.strings();
    let title = s.active_tab.label(s.locale);

    let header = row()
        .key("settings-detail-header")
        .w_full()
        .h(SETTINGS_TITLEBAR_HEIGHT_DIP + 6.0)
        .px(20.0)
        .center_y()
        .hit()
        .on_drag(|st: &mut SettingsWindowState, d: &mut Drag, _| {
            if matches!(d.phase, Phase::Down)
                && let Some(cb) = &st.callbacks.on_drag_titlebar
            {
                cb();
            }
        })
        .child(
            text(title)
                .font(TextStyle::new(15.5, 650.0))
                .color(theme.primary)
                .truncate(),
        );

    let body = match s.active_tab {
        SettingsTab::Appearance => build_appearance_tab(s, strings, theme),
        SettingsTab::Dock => build_dock_tab(s, strings, theme),
        SettingsTab::MenuBar => build_menubar_tab(s, strings, theme),
        SettingsTab::Launchpad => build_launchpad_tab(s, strings, theme),
        SettingsTab::Windows => build_windows_tab(s, strings, theme),
    };

    let scroll_area = col()
        .key(format!("settings-scroll-{}", s.active_tab.key_slug()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .pb(18.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(10.0))
        .child(body);

    col()
        .key("settings-detail-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(header)
        .child(scroll_area)
}

/// Top-level macOS System Settings window view (`740 × 520 DIP` rounded Liquid Glass window).
pub fn settings_window_view(s: &SettingsWindowState, cx: &mut Cx<SettingsWindowState>) -> El {
    let dark = s.dark;
    let rt = s.reduce_transparency;
    let scale = cx.env().scale.max(0.5);
    let theme = SettingsTheme::new(dark, rt);

    let content = row()
        .key("settings-window-content")
        .w_full()
        .h_full()
        .clip_rounded(SETTINGS_WINDOW_CORNER_RADIUS_DIP)
        .radius(SETTINGS_WINDOW_CORNER_RADIUS_DIP)
        .child(build_sidebar(s, theme))
        .child(el().w(1.0).h_full().fill(settings_sidebar_divider(dark)))
        .child(build_detail_pane(s, theme));

    let margin = s.shadow_margin_dip.max(0.0);
    let mut shell = apply_unified_glass_surface(
        el().key("settings-window-shell")
            .radius(SETTINGS_WINDOW_CORNER_RADIUS_DIP),
        GlassMaterialVariant::Regular,
        dark,
        rt,
        s.glass_effect_style,
        s.glass_refraction_strength,
    );
    shell = if margin > 0.0 {
        apply_floating_elevation_shadow(
            shell.size(SETTINGS_WINDOW_WIDTH_DIP, SETTINGS_WINDOW_HEIGHT_DIP),
            FloatingElevation::Panel,
            dark,
        )
    } else {
        shell.w_full().h_full()
    };
    if rt || s.glass_effect_style != GlassEffectStyle::LiquidGlass {
        shell = apply_popover_dual_hairline_bezel_with_accessibility(shell, scale, dark, rt);
    }
    shell = shell.child(content);

    let mut root = el()
        .key("settings-window-root")
        .w_full()
        .h_full()
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(|st: &mut SettingsWindowState, ev: &KeyEvent, _tx: &mut Tx| {
            if ev.key == Key::Escape {
                if let Some(cb) = &st.callbacks.on_close {
                    cb();
                }
                true
            } else {
                false
            }
        });
    if margin > 0.0 {
        let pad = 1.0_f32.min(margin);
        root = root
            .padding(pad)
            .child(el().padding((margin - pad).max(0.0)).child(shell));
    } else {
        root = root.child(shell);
    }
    root
}
