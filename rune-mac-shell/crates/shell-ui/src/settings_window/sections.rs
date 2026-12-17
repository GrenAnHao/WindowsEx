//! Detail pane section builders for all 5 tabs in the global Settings window.

use rune::{El, col};

use crate::appearance::{GlassEffectStyle, WindowAnimationStyle};
use crate::i18n::{I18nStrings, UiLocale};

use super::controls::{
    ActionRowSpec, SegmentOption, SettingsTheme, StepperRowSpec, ToggleRowSpec, settings_action_row,
    settings_note_row, settings_section_card, settings_segmented_row, settings_stepper_row,
    settings_toggle_row,
};
use super::state::SettingsWindowState;

pub(super) fn build_appearance_tab(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    col()
        .key("settings-pane-appearance")
        .w_full()
        .gap(16.0)
        .child(build_appearance_glass_card(s, strings, theme))
        .child(build_appearance_motion_card(s, strings, theme))
}

fn build_appearance_glass_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    let glass_opts = [
        SegmentOption {
            key: "settings-glass-liquid",
            label: strings.cc_glass_liquid,
            value: GlassEffectStyle::LiquidGlass,
        },
        SegmentOption {
            key: "settings-glass-light",
            label: strings.cc_glass_light_blur,
            value: GlassEffectStyle::LightBlur,
        },
        SegmentOption {
            key: "settings-glass-translucent",
            label: strings.cc_glass_translucent,
            value: GlassEffectStyle::Translucent,
        },
        SegmentOption {
            key: "settings-glass-solid",
            label: strings.cc_glass_solid,
            value: GlassEffectStyle::Solid,
        },
    ];

    settings_section_card(
        "settings-sec-glass",
        strings.settings_sec_glass,
        vec![
            settings_segmented_row(
                "settings-row-glass-style",
                strings.cc_glass_effect_heading,
                s.glass_effect_style,
                &glass_opts,
                theme,
                |st, style| {
                    st.glass_effect_style = style;
                    if let Some(cb) = &st.callbacks.on_set_glass_style {
                        cb(style);
                    }
                },
            ),
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-blur-strength",
                    label: strings.cc_blur_strength_heading,
                    value_text: format!("{}%", s.glass_blur_strength),
                    can_dec: s.glass_blur_strength > 0,
                    can_inc: s.glass_blur_strength < 100,
                },
                theme,
                |st| {
                    let next = st.glass_blur_strength.saturating_sub(10);
                    st.glass_blur_strength = next;
                    if let Some(cb) = &st.callbacks.on_set_blur_strength {
                        cb(next);
                    }
                },
                |st| {
                    let next = (st.glass_blur_strength + 10).min(100);
                    st.glass_blur_strength = next;
                    if let Some(cb) = &st.callbacks.on_set_blur_strength {
                        cb(next);
                    }
                },
            ),
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-refraction-strength",
                    label: strings.settings_glass_refraction,
                    value_text: format!("{}%", s.glass_refraction_strength),
                    can_dec: s.glass_refraction_strength > 0,
                    can_inc: s.glass_refraction_strength < 150,
                },
                theme,
                |st| {
                    let next = st.glass_refraction_strength.saturating_sub(10);
                    st.glass_refraction_strength = next;
                    if let Some(cb) = &st.callbacks.on_set_refraction_strength {
                        cb(next);
                    }
                },
                |st| {
                    let next = (st.glass_refraction_strength + 10).min(150);
                    st.glass_refraction_strength = next;
                    if let Some(cb) = &st.callbacks.on_set_refraction_strength {
                        cb(next);
                    }
                },
            ),
            settings_note_row("settings-row-theme-note", strings.settings_theme_follows_os, theme),
        ],
        theme,
    )
}

fn build_appearance_motion_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    let anim_opts = [
        SegmentOption {
            key: "settings-anim-genie",
            label: strings.cc_anim_genie,
            value: WindowAnimationStyle::Genie,
        },
        SegmentOption {
            key: "settings-anim-scale",
            label: strings.cc_anim_scale,
            value: WindowAnimationStyle::Scale,
        },
        SegmentOption {
            key: "settings-anim-fade",
            label: strings.cc_anim_fade,
            value: WindowAnimationStyle::Fade,
        },
        SegmentOption {
            key: "settings-anim-off",
            label: strings.cc_anim_off,
            value: WindowAnimationStyle::Off,
        },
    ];
    let lang_opts = [
        SegmentOption {
            key: "settings-lang-zh-cn",
            label: UiLocale::ZhCn.short_label(),
            value: UiLocale::ZhCn,
        },
        SegmentOption {
            key: "settings-lang-zh-tw",
            label: UiLocale::ZhTw.short_label(),
            value: UiLocale::ZhTw,
        },
        SegmentOption {
            key: "settings-lang-zh-hk",
            label: UiLocale::ZhHk.short_label(),
            value: UiLocale::ZhHk,
        },
        SegmentOption {
            key: "settings-lang-en-us",
            label: UiLocale::EnUs.short_label(),
            value: UiLocale::EnUs,
        },
    ];

    settings_section_card(
        "settings-sec-motion",
        strings.settings_sec_motion,
        vec![
            settings_segmented_row(
                "settings-row-win-anim",
                strings.cc_window_animation_heading,
                s.window_animation_style,
                &anim_opts,
                theme,
                |st, style| {
                    st.window_animation_style = style;
                    if let Some(cb) = &st.callbacks.on_set_window_anim_style {
                        cb(style);
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-reduce-motion",
                    label: strings.settings_reduce_motion,
                    hint: None,
                    checked: s.reduce_motion,
                    disabled: false,
                },
                theme,
                |st| {
                    st.reduce_motion = !st.reduce_motion;
                    if let Some(cb) = &st.callbacks.on_toggle_reduce_motion {
                        cb();
                    }
                },
            ),
            settings_segmented_row(
                "settings-row-language",
                strings.settings_language,
                s.locale,
                &lang_opts,
                theme,
                |st, loc| {
                    st.locale = loc;
                    if let Some(cb) = &st.callbacks.on_set_locale {
                        cb(loc);
                    }
                },
            ),
        ],
        theme,
    )
}

pub(super) fn build_dock_tab(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    col()
        .key("settings-pane-dock")
        .w_full()
        .gap(16.0)
        .child(build_dock_layout_card(s, strings, theme))
        .child(build_dock_items_card(s, strings, theme))
}

fn build_dock_layout_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    let dodge_disabled = s.dock_auto_hide || s.reserve_dock_workarea;
    let dodge_hint = if s.dock_auto_hide {
        Some(strings.settings_dock_dodge_autohide_hint)
    } else if s.reserve_dock_workarea {
        Some(strings.settings_dock_dodge_reserve_hint)
    } else {
        None
    };

    settings_section_card(
        "settings-sec-dock-layout",
        strings.settings_sec_dock_layout,
        vec![
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-autohide",
                    label: strings.settings_dock_autohide,
                    hint: None,
                    checked: s.dock_auto_hide,
                    disabled: false,
                },
                theme,
                |st| {
                    st.dock_auto_hide = !st.dock_auto_hide;
                    if let Some(cb) = &st.callbacks.on_toggle_dock_autohide {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-dodge-maximized",
                    label: strings.settings_dock_dodge_maximized,
                    hint: dodge_hint,
                    checked: !dodge_disabled && s.dodge_maximized,
                    disabled: dodge_disabled,
                },
                theme,
                |st| {
                    st.dodge_maximized = !st.dodge_maximized;
                    if let Some(cb) = &st.callbacks.on_toggle_dodge_maximized {
                        cb();
                    }
                },
            ),
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-dock-size",
                    label: strings.settings_dock_icon_size,
                    value_text: format!("{}", s.dock_icon_size_dip),
                    can_dec: s.dock_icon_size_dip > 32,
                    can_inc: s.dock_icon_size_dip < 72,
                },
                theme,
                |st| {
                    let next = st.dock_icon_size_dip.saturating_sub(4).max(32);
                    st.dock_icon_size_dip = next;
                    if let Some(cb) = &st.callbacks.on_set_dock_icon_size {
                        cb(next);
                    }
                },
                |st| {
                    let next = (st.dock_icon_size_dip + 4).min(72);
                    st.dock_icon_size_dip = next;
                    if let Some(cb) = &st.callbacks.on_set_dock_icon_size {
                        cb(next);
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-magnify-toggle",
                    label: strings.cc_dock_magnify,
                    hint: None,
                    checked: s.dock_magnify_percent > 100,
                    disabled: false,
                },
                theme,
                |st| {
                    let next = if st.dock_magnify_percent > 100 {
                        100
                    } else {
                        148
                    };
                    st.dock_magnify_percent = next;
                    if let Some(cb) = &st.callbacks.on_set_dock_magnify_percent {
                        cb(next);
                    }
                },
            ),
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-dock-magnify",
                    label: strings.settings_dock_magnify_strength,
                    value_text: if s.dock_magnify_percent <= 100 {
                        strings.menu_dock_magnify_off.to_string()
                    } else {
                        format!("{:.2}x", s.dock_magnify_percent as f32 / 100.0)
                    },
                    can_dec: s.dock_magnify_percent > 100,
                    can_inc: s.dock_magnify_percent < 200,
                },
                theme,
                |st| {
                    let next = if st.dock_magnify_percent <= 110 {
                        100
                    } else {
                        st.dock_magnify_percent.saturating_sub(10).max(100)
                    };
                    st.dock_magnify_percent = next;
                    if let Some(cb) = &st.callbacks.on_set_dock_magnify_percent {
                        cb(next);
                    }
                },
                |st| {
                    let next = if st.dock_magnify_percent <= 100 {
                        120
                    } else {
                        (st.dock_magnify_percent + 10).min(200)
                    };
                    st.dock_magnify_percent = next;
                    if let Some(cb) = &st.callbacks.on_set_dock_magnify_percent {
                        cb(next);
                    }
                },
            ),
        ],
        theme,
    )
}

fn build_dock_items_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    settings_section_card(
        "settings-sec-dock-items",
        strings.settings_sec_dock_items,
        vec![
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-recents",
                    label: strings.settings_dock_show_recents,
                    hint: None,
                    checked: s.show_recents,
                    disabled: false,
                },
                theme,
                |st| {
                    st.show_recents = !st.show_recents;
                    if let Some(cb) = &st.callbacks.on_toggle_show_recents {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-downloads",
                    label: strings.settings_dock_downloads_stack,
                    hint: None,
                    checked: s.downloads_stack,
                    disabled: false,
                },
                theme,
                |st| {
                    st.downloads_stack = !st.downloads_stack;
                    if let Some(cb) = &st.callbacks.on_toggle_downloads_stack {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-launchpad",
                    label: strings.settings_dock_show_launchpad,
                    hint: None,
                    checked: s.show_apps_launcher,
                    disabled: false,
                },
                theme,
                |st| {
                    st.show_apps_launcher = !st.show_apps_launcher;
                    if let Some(cb) = &st.callbacks.on_toggle_show_apps_launcher {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-tiles",
                    label: strings.settings_dock_icon_tiles,
                    hint: None,
                    checked: s.icon_tiles,
                    disabled: false,
                },
                theme,
                |st| {
                    st.icon_tiles = !st.icon_tiles;
                    if let Some(cb) = &st.callbacks.on_toggle_icon_tiles {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-dock-secondary",
                    label: strings.settings_dock_secondary_monitors,
                    hint: None,
                    checked: s.separate_spaces,
                    disabled: false,
                },
                theme,
                |st| {
                    st.separate_spaces = !st.separate_spaces;
                    if let Some(cb) = &st.callbacks.on_toggle_secondary_docks {
                        cb();
                    }
                },
            ),
        ],
        theme,
    )
}

pub(super) fn build_menubar_tab(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    let tray_card = settings_section_card(
        "settings-sec-menubar-tray",
        strings.settings_sec_menubar_tray,
        vec![
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-tray-spacing",
                    label: strings.settings_menubar_tray_spacing,
                    value_text: format!("{}", s.menubar_tray_spacing_dip),
                    can_dec: s.menubar_tray_spacing_dip > 1,
                    can_inc: s.menubar_tray_spacing_dip < 14,
                },
                theme,
                |st| {
                    let next = st.menubar_tray_spacing_dip.saturating_sub(1).max(1);
                    st.menubar_tray_spacing_dip = next;
                    if let Some(cb) = &st.callbacks.on_set_tray_spacing_dip {
                        cb(next);
                    }
                },
                |st| {
                    let next = (st.menubar_tray_spacing_dip + 1).min(14);
                    st.menubar_tray_spacing_dip = next;
                    if let Some(cb) = &st.callbacks.on_set_tray_spacing_dip {
                        cb(next);
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-tray-hover-bg",
                    label: strings.settings_menubar_tray_hover_bg,
                    hint: None,
                    checked: s.menubar_tray_hover_bg,
                    disabled: false,
                },
                theme,
                |st| {
                    st.menubar_tray_hover_bg = !st.menubar_tray_hover_bg;
                    if let Some(cb) = &st.callbacks.on_toggle_tray_hover_bg {
                        cb();
                    }
                },
            ),
        ],
        theme,
    );

    let bar_card = settings_section_card(
        "settings-sec-menubar-style",
        strings.settings_sec_menubar_style,
        vec![settings_toggle_row(
            ToggleRowSpec {
                key: "settings-row-menubar-frosted",
                label: strings.settings_menubar_frosted_bar,
                hint: None,
                checked: s.menubar_frosted_bar,
                disabled: false,
            },
            theme,
            |st| {
                st.menubar_frosted_bar = !st.menubar_frosted_bar;
                if let Some(cb) = &st.callbacks.on_toggle_menubar_frosted_bar {
                    cb();
                }
            },
        )],
        theme,
    );

    col()
        .key("settings-pane-menubar")
        .w_full()
        .gap(16.0)
        .child(tray_card)
        .child(bar_card)
}

pub(super) fn build_launchpad_tab(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    let mode_opts = [
        SegmentOption {
            key: "settings-lp-mode-fullscreen",
            label: strings.settings_launchpad_fullscreen,
            value: true,
        },
        SegmentOption {
            key: "settings-lp-mode-compact",
            label: strings.settings_launchpad_compact,
            value: false,
        },
    ];
    let mode_card = settings_section_card(
        "settings-sec-launchpad-mode",
        strings.settings_sec_launchpad_mode,
        vec![settings_segmented_row(
            "settings-row-launchpad-mode",
            strings.apps_launcher_title,
            s.launchpad_fullscreen,
            &mode_opts,
            theme,
            |st, full| {
                st.launchpad_fullscreen = full;
                if let Some(cb) = &st.callbacks.on_set_launchpad_fullscreen {
                    cb(full);
                }
            },
        )],
        theme,
    );

    let grid_card = settings_section_card(
        "settings-sec-launchpad-grid",
        strings.settings_sec_launchpad_grid,
        vec![
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-lp-cols",
                    label: strings.settings_launchpad_columns,
                    value_text: format!("{}", s.launchpad_columns),
                    can_dec: s.launchpad_columns > 5,
                    can_inc: s.launchpad_columns < 9,
                },
                theme,
                |st| {
                    let cols = st.launchpad_columns.saturating_sub(1).max(5);
                    st.launchpad_columns = cols;
                    let rows = st.launchpad_rows;
                    if let Some(cb) = &st.callbacks.on_set_launchpad_grid {
                        cb(cols, rows);
                    }
                },
                |st| {
                    let cols = (st.launchpad_columns + 1).min(9);
                    st.launchpad_columns = cols;
                    let rows = st.launchpad_rows;
                    if let Some(cb) = &st.callbacks.on_set_launchpad_grid {
                        cb(cols, rows);
                    }
                },
            ),
            settings_stepper_row(
                StepperRowSpec {
                    key: "settings-row-lp-rows",
                    label: strings.settings_launchpad_rows,
                    value_text: format!("{}", s.launchpad_rows),
                    can_dec: s.launchpad_rows > 3,
                    can_inc: s.launchpad_rows < 6,
                },
                theme,
                |st| {
                    let rows = st.launchpad_rows.saturating_sub(1).max(3);
                    st.launchpad_rows = rows;
                    let cols = st.launchpad_columns;
                    if let Some(cb) = &st.callbacks.on_set_launchpad_grid {
                        cb(cols, rows);
                    }
                },
                |st| {
                    let rows = (st.launchpad_rows + 1).min(6);
                    st.launchpad_rows = rows;
                    let cols = st.launchpad_columns;
                    if let Some(cb) = &st.callbacks.on_set_launchpad_grid {
                        cb(cols, rows);
                    }
                },
            ),
        ],
        theme,
    );

    col()
        .key("settings-pane-launchpad")
        .w_full()
        .gap(16.0)
        .child(mode_card)
        .child(grid_card)
}

pub(super) fn build_windows_tab(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    col()
        .key("settings-pane-windows")
        .w_full()
        .gap(16.0)
        .child(build_windows_workarea_card(s, strings, theme))
        .child(build_windows_desktop_card(s, strings, theme))
        .child(build_windows_diagnostics_card(strings, theme))
}

fn build_windows_workarea_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    settings_section_card(
        "settings-sec-workarea",
        strings.settings_sec_workarea,
        vec![
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-reserve-menubar",
                    label: strings.settings_reserve_menubar_workarea,
                    hint: None,
                    checked: s.reserve_menubar_workarea,
                    disabled: false,
                },
                theme,
                |st| {
                    st.reserve_menubar_workarea = !st.reserve_menubar_workarea;
                    if let Some(cb) = &st.callbacks.on_toggle_reserve_menubar_workarea {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-reserve-dock",
                    label: strings.settings_reserve_dock_workarea,
                    hint: s
                        .dock_auto_hide
                        .then_some(strings.settings_reserve_dock_autohide_hint),
                    checked: !s.dock_auto_hide && s.reserve_dock_workarea,
                    disabled: s.dock_auto_hide,
                },
                theme,
                |st| {
                    st.reserve_dock_workarea = !st.reserve_dock_workarea;
                    if let Some(cb) = &st.callbacks.on_toggle_reserve_dock_workarea {
                        cb();
                    }
                },
            ),
        ],
        theme,
    )
}

fn build_windows_desktop_card(
    s: &SettingsWindowState,
    strings: &I18nStrings,
    theme: SettingsTheme,
) -> El {
    settings_section_card(
        "settings-sec-desktop",
        strings.settings_sec_desktop,
        vec![
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-stage-manager",
                    label: strings.cc_stage_manager,
                    hint: None,
                    checked: s.stage_manager_enabled,
                    disabled: false,
                },
                theme,
                |st| {
                    st.stage_manager_enabled = !st.stage_manager_enabled;
                    if let Some(cb) = &st.callbacks.on_toggle_stage_manager {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-desktop-icons",
                    label: strings.settings_desktop_icons,
                    hint: None,
                    checked: s.desktop_icons_visible,
                    disabled: false,
                },
                theme,
                |st| {
                    st.desktop_icons_visible = !st.desktop_icons_visible;
                    if let Some(cb) = &st.callbacks.on_toggle_desktop_icons {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-desktop-widgets",
                    label: strings.settings_desktop_widgets,
                    hint: None,
                    checked: s.desktop_widgets_visible,
                    disabled: false,
                },
                theme,
                |st| {
                    st.desktop_widgets_visible = !st.desktop_widgets_visible;
                    if let Some(cb) = &st.callbacks.on_toggle_desktop_widgets {
                        cb();
                    }
                },
            ),
            settings_toggle_row(
                ToggleRowSpec {
                    key: "settings-row-game-mode",
                    label: strings.settings_game_mode,
                    hint: Some(strings.settings_game_mode_hint),
                    checked: s.game_mode,
                    disabled: false,
                },
                theme,
                |st| {
                    st.game_mode = !st.game_mode;
                    if let Some(cb) = &st.callbacks.on_toggle_game_mode {
                        cb();
                    }
                },
            ),
        ],
        theme,
    )
}

fn build_windows_diagnostics_card(strings: &I18nStrings, theme: SettingsTheme) -> El {
    settings_section_card(
        "settings-sec-diagnostics",
        strings.settings_sec_diagnostics,
        vec![
            settings_action_row(
                ActionRowSpec {
                    key: "settings-row-export-diag",
                    label: strings.settings_export_diag,
                    hint: Some(strings.settings_export_diag_hint),
                    button_label: strings.settings_export_diag_btn,
                },
                theme,
                |st| {
                    if let Some(cb) = &st.callbacks.on_export_diagnostics {
                        cb();
                    }
                },
            ),
            settings_action_row(
                ActionRowSpec {
                    key: "settings-row-copy-issue-summary",
                    label: strings.settings_copy_issue_summary,
                    hint: Some(strings.settings_copy_issue_summary_hint),
                    button_label: strings.settings_copy_issue_summary_btn,
                },
                theme,
                |st| {
                    if let Some(cb) = &st.callbacks.on_copy_issue_summary {
                        cb();
                    }
                },
            ),
            settings_action_row(
                ActionRowSpec {
                    key: "settings-row-open-logs",
                    label: strings.settings_open_log_folder,
                    hint: Some(strings.settings_open_log_folder_hint),
                    button_label: strings.settings_open_log_folder_btn,
                },
                theme,
                |st| {
                    if let Some(cb) = &st.callbacks.on_open_log_folder {
                        cb();
                    }
                },
            ),
        ],
        theme,
    )
}
