use macos_kit::chrome::window::{mac_toolbar_island_button, mac_toolbar_island_button_overlay};
use macos_kit::chrome::{
    MacSidebar, MacSidebarItem, MacSidebarSection, MacToolbar, MacTrafficLights,
    SidebarPresentationMode, SidebarRowDensity, TrafficLightSize,
};
use macos_kit::controls::{ButtonRole, MacButton, MacSearchField, MacSwitch, SearchFieldStyle};
use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::DualPlaneOverlayHost;
use macos_kit::overlays::{AlertAction, AlertLayout, MacAlert, MacSheet};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::{ControlSize, ControlState, GlassBackdropMode, MacTheme};
use rune::{Color, Cx, El, Key, KeyEvent, Mods, Spring, Transition, Tx, col, el, row, text};

use crate::inspector;
use crate::pages;
use crate::stage;
use crate::state::{
    OverlayKind, STUDIO_SIDEBAR_WIDTH_DIP, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop, StudioPageId,
    StudioState, TIME_SCALE_PRESETS,
};

fn build_topbar(state: &StudioState, leading_inset: f32, trailing_inset: f32) -> El {
    let theme = &state.theme;
    let ui_theme = theme.with_size(ControlSize::Small);
    let theme_icon_overlay = state.theme_toggle_icon_overlay();

    // Standalone WWDC25 circular Liquid Glass island buttons (zero single-button Matryoshka capsules).
    // Uses physical Glass/Icon isolation + deterministic two-phase `80ms + 80ms` Sun/Moon swap with
    // `tx.color_motion(Spring::NONE)` so polarity never cross-fades through muddy grey.
    let theme_island = mac_toolbar_island_button_overlay(
        "tb-theme-toggle",
        theme_icon_overlay,
        ui_theme.tr("Toggle Light/Dark", "切换深浅外观"),
        false,
        state.window_active,
        |s: &mut StudioState, tx| {
            s.set_widget_focus_tx(None, tx);
            s.toggle_dark_with_transition(tx);
        },
        &ui_theme,
    );

    let leading_group = row()
        .key("studio-tb-leading-wrap")
        .gap(10.0)
        .center_y()
        .child(theme_island)
        .child(
            text(if state.active_page == StudioPageId::MotionLab {
                ui_theme.tr(
                    "macOS 27 · Optical & Physics Lab",
                    "macOS 27 · 光学与物理实验室",
                )
            } else {
                ui_theme.tr("macOS 27 · 1:1 Bench", "macOS 27 · 1:1 对账台")
            })
            .font(MacTypography::single_line(MacTextRole::Headline, false))
            .color(ui_theme.palette().label_primary),
        );

    let insp_island = mac_toolbar_island_button(
        "tb-inspector-toggle",
        &MacIcon::SIDEBAR_LEFT,
        ui_theme.tr("Toggle Inspector", "显隐检查器"),
        state.inspector_open,
        state.window_active,
        |s: &mut StudioState, tx| {
            s.set_widget_focus_tx(None, tx);
            s.toggle_inspector();
        },
        &ui_theme,
    );

    let bar = MacToolbar::new()
        .key("studio-main-toolbar")
        .height(STUDIO_TOPBAR_HEIGHT_DIP)
        .leading_inset(leading_inset)
        .trailing_inset(trailing_inset)
        .drag_window(true)
        .leading(leading_group)
        .trailing(insp_island)
        .build(&ui_theme);

    let (top_bg, bot_bg, sep) = if theme.reduce_transparency {
        if theme.dark {
            (
                srgb_rgba(24, 25, 32, 0.98),
                srgb_rgba(20, 21, 28, 0.98),
                Color::WHITE.alpha(0.14),
            )
        } else {
            (
                srgb_rgba(246, 247, 251, 0.98),
                srgb_rgba(240, 242, 247, 0.98),
                Color::BLACK.alpha(0.12),
            )
        }
    } else if theme.dark {
        (
            srgb_rgba(20, 24, 36, 0.48),
            srgb_rgba(14, 17, 26, 0.36),
            Color::WHITE.alpha(0.10),
        )
    } else {
        (
            srgb_rgba(255, 255, 255, 0.62),
            srgb_rgba(245, 248, 254, 0.48),
            Color::BLACK.alpha(0.08),
        )
    };

    // Pin strictly to the right of the full-height sidebar (`x >= STUDIO_SIDEBAR_WIDTH_DIP`) so
    // the content topbar bottom hairline NEVER cuts across the sidebar traffic-lights / SearchField zone.
    let mut host = el()
        .key("studio-topbar-glass")
        .pin(Some(STUDIO_SIDEBAR_WIDTH_DIP), Some(0.0), Some(0.0), None)
        .h(STUDIO_TOPBAR_HEIGHT_DIP)
        .gradient(top_bg, bot_bg)
        .border_sides([0.0, 0.0, ui_theme.hairline_dip(), 0.0], sep)
        .child(bar);
    if !theme.reduce_transparency && theme.backdrop_mode == GlassBackdropMode::InWindowBlur {
        host = host.backdrop_blur(24.0);
    }
    host
}

fn populate_sidebar_nav(
    mut sb: MacSidebar,
    state: &StudioState,
    ui_theme: &MacTheme,
    matches: &[StudioPageId],
) -> MacSidebar {
    let palette = ui_theme.palette();
    if matches.is_empty() {
        return sb.child(
            col()
                .w_full()
                .padding(12.0)
                .gap(4.0)
                .child(
                    text(ui_theme.tr("No matching pages", "未找到匹配页面"))
                        .font(MacTypography::style(MacTextRole::Subheadline, true))
                        .color(palette.label_secondary),
                )
                .child(
                    text(ui_theme.tr(
                        "Try \"glass\", \"lens\", or \"dock\".",
                        "可尝试搜索 glass / lens / dock。",
                    ))
                    .font(MacTypography::style(MacTextRole::Footnote, false))
                    .color(palette.label_tertiary)
                    .wrap(),
                ),
        );
    }

    for sec_idx in 0..4usize {
        let section_pages: Vec<StudioPageId> = matches
            .iter()
            .copied()
            .filter(|p| p.section_index() == sec_idx)
            .collect();
        if section_pages.is_empty() {
            continue;
        }
        if sec_idx == 0 {
            // Mount top-level Overview & Foundations directly below the search bar without a
            // duplicate "1:1 Alignment Bench" section sub-header or redundant horizontal rule.
            for page in section_pages {
                let selected = state.active_page == page;
                sb = sb.item(
                    MacSidebarItem::new(
                        format!("sb-page-{}", page.slug()),
                        page.title(ui_theme.language),
                    )
                    .icon(page.icon())
                    .selected(selected)
                    .window_active(state.window_active)
                    .on_select_tx(move |s: &mut StudioState, tx: &mut Tx| {
                        s.select_page_tx(page, tx);
                    }),
                );
            }
        } else {
            let mut section =
                MacSidebarSection::new(StudioPageId::section_title(sec_idx, ui_theme.language))
                    .key(format!("studio-sb-sec-{sec_idx}"))
                    .density(SidebarRowDensity::Medium)
                    .window_active(state.window_active);
            for page in section_pages {
                let selected = state.active_page == page;
                section = section.item(
                    MacSidebarItem::new(
                        format!("sb-page-{}", page.slug()),
                        page.title(ui_theme.language),
                    )
                    .icon(page.icon())
                    .selected(selected)
                    .window_active(state.window_active)
                    .on_select_tx(move |s: &mut StudioState, tx: &mut Tx| {
                        s.select_page_tx(page, tx);
                    }),
                );
            }
            sb = sb.section(section);
        }
    }
    sb
}

fn build_left_sidebar(state: &StudioState) -> El {
    let theme = &state.theme;
    let ui_theme = theme.with_size(ControlSize::Small);
    let palette = ui_theme.palette();

    // Official macOS 27 Full-Height Sidebar traffic lights inside dedicated `0..44 DIP` safe zone
    // (`x = 16 DIP`, vertically centered, wired to Win32 frameless window controls).
    let traffic_lights = MacTrafficLights::new()
        .key("studio-window-traffic-lights")
        .size(TrafficLightSize::Classic12)
        .window_active(state.window_active)
        .option_alt_held(state.option_alt_held)
        .on_close(|_: &mut StudioState, tx: &mut Tx| tx.close_window())
        .on_minimize(|_: &mut StudioState, tx: &mut Tx| tx.minimize())
        .on_zoom(|_: &mut StudioState, tx: &mut Tx| tx.toggle_maximized())
        .build(&ui_theme);

    // Module 1.1 Sidebar SearchField (`y = 48 DIP`, `12 DIP` L/R outer margin -> `w = sidebar_w - 24`,
    // `h = 28 DIP`, `r = 8 DIP` continuous squircle, zero horizontal divider below, pure `12 DIP` gap).
    let search_focused = state.focus.is_focused("studio-sidebar-search");
    let sidebar_search = MacSearchField::new(&state.search_edit)
        .key("studio-sidebar-search")
        .field_style(SearchFieldStyle::Sidebar)
        .width(None)
        .placeholder(ui_theme.tr("Filter 10 pages…", "搜索全部 10 个页面…"))
        .state(if search_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .window_active(state.window_active)
        .caret_blink(&state.caret_blink)
        .on_caret_blink(|s: &mut StudioState| &mut s.caret_blink)
        .on_edit(|s: &mut StudioState| &mut s.search_edit)
        .on_focus(|s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some("studio-sidebar-search"));
            } else if s.focus.is_focused("studio-sidebar-search") {
                s.set_widget_focus(None);
            }
        })
        .build(&ui_theme);

    let matches = StudioPageId::filter_pages(&state.search_edit.text);
    let sb = MacSidebar::new()
        .key("studio-main-sidebar")
        .width(STUDIO_SIDEBAR_WIDTH_DIP)
        .mode(SidebarPresentationMode::EdgeToEdge)
        .density(SidebarRowDensity::Medium)
        .scroll_edge(ScrollEdgeStyle::Soft)
        .window_active(state.window_active)
        .traffic_lights(traffic_lights)
        .search_field(sidebar_search)
        .footer(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("macOS 27.0.2")
                        .font(MacTypography::single_line(MacTextRole::Caption2, true))
                        .color(palette.label_secondary),
                )
                .child(
                    text(if theme.reduce_motion {
                        ui_theme.tr("Reduce Motion", "减弱动态")
                    } else if TIME_SCALE_PRESETS
                        .iter()
                        .any(|&p| (p - state.time_scale).abs() < 0.01)
                    {
                        ui_theme.tr("60fps Ready", "60fps 就绪")
                    } else {
                        ui_theme.tr("Custom Scale", "自定义倍率")
                    })
                    .font(MacTypography::single_line(MacTextRole::Caption2, false))
                    .color(palette.label_tertiary),
                ),
        );

    populate_sidebar_nav(sb, state, &ui_theme, &matches).build(&ui_theme)
}

fn build_modal_alert_host(state: &StudioState) -> El {
    let theme = &state.theme;
    // Native macOS modal Alert: `260 DIP` Tier-4 UltraThick glass, `56×56 DIP` app icon,
    // zero black full-screen scrim, HIG `[ Cancel ]` LEFT / `[ Save ]` (blue primary) RIGHT.
    let mut alert = MacAlert::new(
        theme.tr("Do you want to save changes?", "是否存储对文稿的更改？"),
        theme.tr(
            "Your recent edits will be lost if you close without saving.",
            "如果不存储，您最近所做的更改将会丢失。",
        ),
    )
    .key("studio-modal-alert")
    .key_prefix("studio-modal-alert")
    .icon(&MacIcon::SPARKLES)
    .layout(state.overlay_alert_layout)
    .overlay(false);

    if state.overlay_alert_layout == AlertLayout::Stacked {
        alert = alert
            .action(AlertAction::primary(theme.tr("Save", "存储")).on_press(
                |s: &mut StudioState| {
                    s.overlay_menu_last_action = "Alert: Save".to_owned();
                    s.active_overlay = OverlayKind::None;
                },
            ))
            .action(
                AlertAction::destructive(theme.tr("Don't Save", "不存储")).on_press(
                    |s: &mut StudioState| {
                        s.overlay_menu_last_action = "Alert: Don't Save".to_owned();
                        s.active_overlay = OverlayKind::None;
                    },
                ),
            )
            .action(AlertAction::cancel(theme.tr("Cancel", "取消")).on_press(
                |s: &mut StudioState| {
                    s.active_overlay = OverlayKind::None;
                },
            ));
    } else {
        alert = alert
            .action(AlertAction::cancel(theme.tr("Cancel", "取消")).on_press(
                |s: &mut StudioState| {
                    s.active_overlay = OverlayKind::None;
                },
            ))
            .action(AlertAction::primary(theme.tr("Save", "存储")).on_press(
                |s: &mut StudioState| {
                    s.overlay_menu_last_action = "Alert: Save".to_owned();
                    s.active_overlay = OverlayKind::None;
                },
            ));
    }

    // Explicit `Transition::none()` + `Spring::NONE` on the modal host wrapper guarantees
    // `MacAlert` never inherits Rune's default `300 ms` `0.0 -> 1.0` fade-in and renders
    // visibly at Frame 0 immediately upon clicking `ov-trig-alert`. Using `.modal(true, ...)`
    // directly on the `260 DIP` alert card (with `no_shadow_margin()`, since the centered
    // full-window host already provides > 300 DIP unclipped shadow headroom) ensures clicks
    // inside the alert body NEVER bubble to dismissal while outside clicks & Escape close it.
    el().key("studio-modal-alert-host")
        .w_full()
        .h_full()
        .center()
        .transition(Transition::none())
        .motion(Spring::NONE)
        .child(
            alert
                .no_shadow_margin()
                .build(theme)
                .modal(true, |s: &mut StudioState| {
                    s.active_overlay = OverlayKind::None;
                }),
        )
}

fn build_modal_sheet(state: &StudioState) -> El {
    let theme = &state.theme;
    // Plane A (`ContentModalLayer`, strictly clipped `y >= STUDIO_TOPBAR_HEIGHT_DIP = 46pt`):
    // MacSheet and its dimming scrim slide out below the topbar and NEVER darken or cover
    // the window titlebar or Red/Yellow/Green traffic lights!
    MacSheet::new()
        .key("studio-modal-sheet")
        .title(theme.tr("Export Workspace Copy", "导出工作区副本"))
        .subtitle(theme.tr(
            "Choose export options before saving a copy to your destination folder.",
            "选择导出选项后即可将当前工作区副本存储至目标文件夹。",
        ))
        .width(420.0)
        .content_padding(20.0)
        .overlay(true)
        .motion_state(state.overlay_sheet_motion)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(theme.tr(
                        "Include Light & Dark variants",
                        "同时包含深色与浅色外观变体",
                    ))
                    .font(MacTypography::style(MacTextRole::Body, false))
                    .color(theme.palette().label_primary),
                )
                .child(
                    MacSwitch::new(state.overlay_sheet_include_variants)
                        .key("studio-sheet-variants-sw")
                        .size(ControlSize::Small)
                        .label(theme.tr(
                            "Include Light & Dark variants",
                            "包含深色与浅色变体",
                        ))
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.overlay_sheet_include_variants = !s.overlay_sheet_include_variants;
                        })
                        .build(theme),
                ),
        )
        .footer(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    MacButton::new(theme.tr("Cancel", "取消"))
                        .key("studio-sheet-cancel")
                        .size(ControlSize::Large)
                        .on_press(|s: &mut StudioState| {
                            s.overlay_sheet_motion
                                .set_open(false, s.theme.reduce_motion);
                            s.active_overlay = OverlayKind::None;
                        })
                        .build(theme),
                )
                .child(
                    MacButton::new(theme.tr("Export", "导出"))
                        .key("studio-sheet-done")
                        .size(ControlSize::Large)
                        .role(ButtonRole::Prominent)
                        .on_press(|s: &mut StudioState| {
                            s.overlay_menu_last_action = "Exported Copy".to_owned();
                            s.overlay_sheet_motion
                                .set_open(false, s.theme.reduce_motion);
                            s.active_overlay = OverlayKind::None;
                        })
                        .build(theme),
                ),
        )
        .build(theme)
}

fn populate_modal_overlays(state: &StudioState, host: &mut DualPlaneOverlayHost) {
    match state.active_overlay {
        OverlayKind::Alert => {
            host.push_dialog_modal(build_modal_alert_host(state));
        }
        OverlayKind::SaveDialog => {
            // Modal SaveDialog pushes its open File Format / Where PopUpButton menus into
            // Plane B (`TopmostFloatingLayer`), strictly ABOVE the modal dialog itself!
            let mut topmost_menus = Vec::new();
            let dlg = pages::overlays::build_interactive_save_dialog(
                state,
                true,
                &mut topmost_menus,
            );
            host.push_dialog_modal(dlg);
            host.extend_topmost(topmost_menus);
        }
        OverlayKind::Sheet => {
            host.push_content_modal(build_modal_sheet(state));
        }
        _ => {}
    }
}

/// Top-level Rune view function for `macos-kit-studio`.
pub fn studio_view(state: &StudioState, cx: &mut Cx<StudioState>) -> El {
    let mut overlay_layer = Vec::new();
    let page_el = pages::render_page(state, &mut overlay_layer);

    let insets = cx.chrome_insets();
    let topbar = build_topbar(state, 12.0, insets.trailing.max(12.0));
    let left_sidebar = build_left_sidebar(state);
    let center_stage = stage::build_stage(state, page_el);

    // Full-height workspace row extends UNDER the floating `44pt` frosted glass topbar so scrolling
    // cards glide smoothly beneath it with real live GPU blur penetration.
    let mut body = row()
        .key("studio-workspace-row")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(left_sidebar)
        .child(center_stage);

    if state.inspector_open {
        body = body.child(inspector::build_inspector(state));
    }

    // Window-level Dual-Plane OverlayHost:
    // - Plane A (`macos-overlay-content-modal`, `y >= 44pt`): MacSheet & scrim (never dims topbar!)
    // - DialogModalLayer (`macos-overlay-dialog-modal`): MacSaveDialog & scrimless MacAlert
    // - Plane B (`macos-overlay-topmost-floating`): MacMenu+submenu, PopUpButton menus (including
    //   those opened from inside modal SaveDialog!), MacPopover, MacTooltip, Notification, MiniHud.
    let mut overlay_host = DualPlaneOverlayHost::new(STUDIO_TOPBAR_HEIGHT_DIP)
        .time_scale(state.effective_time_scale());
    populate_modal_overlays(state, &mut overlay_host);
    overlay_host.extend_topmost(overlay_layer);
    pages::overlays::push_transient_lanes(state, &mut overlay_host);

    el().key("studio-root")
        .w_full()
        .h_full()
        .fill(state.theme.window_bg())
        .on_layout_tx(|s: &mut StudioState, rect, tx| {
            if !s.on_window_size_changed(rect[2], rect[3]) {
                tx.live_only();
            }
        })
        .on_background_press_tx(|s: &mut StudioState, tx: &mut Tx| {
            s.close_inputs_popups();
            s.set_widget_focus_tx(None, tx);
        })
        .on_key_preview(|s: &mut StudioState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                // Preserve MacSearchField Stage-1 Escape (clear text while keeping focus) when no
                // floating overlay is open above the search box.
                if !s.has_open_transient_overlay() && s.focused_search_has_text() {
                    return false;
                }
                let dismissed = s.dismiss_topmost_overlay();
                if dismissed && s.focus.focused().is_none() {
                    tx.blur();
                }
                dismissed
            } else if ev.key == Key::Tab {
                s.cycle_dialog_focus_tx(ev.mods.shift, tx)
            } else {
                false
            }
        })
        .child(stage::build_backdrop(
            StudioBackdrop::VividTahoeWallpaper,
            state.theme.dark,
        ))
        .child(body)
        .child(topbar)
        .children(overlay_host.build_layers())
}

pub fn on_poll_state(state: &mut StudioState, now_secs: f64, tx: &mut Tx) -> bool {
    state.poll(now_secs, tx)
}

pub fn on_modifiers_changed(state: &mut StudioState, mods: Mods, tx: &mut Tx) {
    if state.option_alt_held != mods.alt {
        state.option_alt_held = mods.alt;
        tx.instant();
    }
}
