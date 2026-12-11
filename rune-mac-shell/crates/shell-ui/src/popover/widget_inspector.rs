//! 4-tab Widget Dev Inspector rendered inside the shared `PopoverWindow` (`Diagnostics`,
//! `UI Audit`, `Sandbox & Perf`, `Logs`) with live error/stacktrace inspection, 2Hz fault flash,
//! mode/size/skeleton overrides, and stress injection controls.

use rune::{El, ScrollFade, ScrollSpec, Spring, TextStyle, col, el, icon, row, text};
use shell_widget_ir::{
    SfSymbol, WidgetDevAction, WidgetDevOverride, WidgetDevSnapshot, WidgetHealthState,
    WidgetRenderMode, WidgetSize, WidgetStressKind,
};

use crate::colors::{
    accent_blue_for, cc_telemetry_green, destructive_red_for, fg_muted, fg_primary, fg_secondary,
    lerp_color, popover_card_border, popover_card_fill_accessible, popover_hover_fill,
    popover_separator, warning_amber_for, widget_dev_pill_colors,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};
use crate::widget_renderer::icon_for_sf_symbol;

use super::model::{PopoverContent, PopoverState};

/// Width (DIPs) of the Widget Dev Inspector popover panel.
pub const WIDGET_INSPECTOR_WIDTH_DIP: f32 = 440.0;
/// Height (DIPs) of the Widget Dev Inspector popover panel.
pub const WIDGET_INSPECTOR_HEIGHT_DIP: f32 = 520.0;

/// Active tab inside [`WidgetDevInspectorState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum WidgetInspectorTab {
    #[default]
    Diagnostics,
    UiAudit,
    SandboxPerf,
    Logs,
}

/// Complete inspector state for one desktop widget instance (`440 x 520 DIP`).
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetDevInspectorState {
    pub snapshot: WidgetDevSnapshot,
    pub active_tab: WidgetInspectorTab,
    pub wireframe_on: bool,
    pub locale: UiLocale,
}

pub(super) fn widget_inspector_body(
    insp: &WidgetDevInspectorState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let pri = fg_primary(dark);
    let sec = fg_secondary(dark);
    let mut_fg = fg_muted(dark);
    let card_bg = popover_card_fill_accessible(dark, reduce_transparency);
    let card_border = popover_card_border(dark);
    let hover_bg = popover_hover_fill(dark);
    let sep = popover_separator(dark);

    let header = render_inspector_header(insp, pri, sec, hover_bg, card_bg);
    let tab_bar = render_tab_bar(insp.active_tab, insp.locale, dark, pri, sec, hover_bg);
    let body = match insp.active_tab {
        WidgetInspectorTab::Diagnostics => {
            render_diagnostics_tab(insp, dark, pri, sec, mut_fg, card_bg, card_border, hover_bg)
        }
        WidgetInspectorTab::UiAudit => {
            render_ui_audit_tab(insp, dark, pri, sec, card_bg, card_border, hover_bg)
        }
        WidgetInspectorTab::SandboxPerf => {
            render_sandbox_perf_tab(insp, dark, pri, sec, card_bg, card_border, hover_bg)
        }
        WidgetInspectorTab::Logs => render_logs_tab(insp, dark, pri, sec, card_bg, card_border),
    };

    col()
        .key("popover-widget-inspector")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .child(header)
        .child(tab_bar)
        .child(el().w_full().h(1.0).fill(sep))
        .child(body.grow(1.0))
}

fn render_inspector_header(
    insp: &WidgetDevInspectorState,
    pri: rune::Color,
    sec: rune::Color,
    hover_bg: rune::Color,
    card_bg: rune::Color,
) -> El {
    let s = insp.locale.strings();
    let inst_id = insp.snapshot.instance_id;
    let level = match &insp.snapshot.health {
        WidgetHealthState::CompileError(_) | WidgetHealthState::RuntimeTrap(_) => 2,
        WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. } => {
            if insp.snapshot.ui_issues.is_empty() {
                0
            } else {
                1
            }
        }
    };
    let (pill_bg, pill_border, pill_fg) = widget_dev_pill_colors(level);
    let badge_text = match &insp.snapshot.health {
        WidgetHealthState::CompileError(errs) => {
            let l = errs.first().map_or(1, |e| e.line);
            format!("ERR L{l}")
        }
        WidgetHealthState::RuntimeTrap(trap) => trap.kind.badge_tag().to_string(),
        WidgetHealthState::Ok { render_us } | WidgetHealthState::UiWarn { render_us, .. } => {
            if !insp.snapshot.ui_issues.is_empty() {
                format!("UI WARN ({})", insp.snapshot.ui_issues.len())
            } else {
                format!("{:.2}ms", (*render_us as f64) / 1000.0)
            }
        }
    };

    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(icon(icon_for_sf_symbol(SfSymbol::Bug), 16.0).color(pri))
        .child(
            col()
                .grow(1.0)
                .gap(1.0)
                .child(
                    text(insp.snapshot.widget_id.clone())
                        .font(TextStyle::new(13.5, 650.0))
                        .color(pri)
                        .truncate(),
                )
                .child(
                    text(format!("gen {} · #{}", insp.snapshot.generation, inst_id))
                        .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                        .color(sec)
                        .truncate(),
                ),
        )
        .child(
            row()
                .h(22.0)
                .px(7.0)
                .center()
                .radius(11.0)
                .fill(pill_bg)
                .border(1.0, pill_border)
                .child(
                    text(badge_text)
                        .font(TextStyle::new(11.0, 650.0).features("'tnum' 1"))
                        .color(pill_fg),
                ),
        )
        .child(inspector_icon_btn(
            "insp-reload",
            s.widget_dev_reload,
            SfSymbol::Refresh,
            card_bg,
            hover_bg,
            pri,
            move |st| emit_dev_action(st, WidgetDevAction::ReloadScript(inst_id)),
        ))
        .child(inspector_icon_btn(
            "insp-step",
            s.widget_dev_step,
            SfSymbol::Forward,
            card_bg,
            hover_bg,
            pri,
            move |st| emit_dev_action(st, WidgetDevAction::SingleStepTick(inst_id)),
        ))
}

fn render_tab_bar(
    active: WidgetInspectorTab,
    locale: UiLocale,
    dark: bool,
    pri: rune::Color,
    sec: rune::Color,
    hover_bg: rune::Color,
) -> El {
    let s = locale.strings();
    let accent = accent_blue_for(dark);
    let tabs = [
        (WidgetInspectorTab::Diagnostics, s.widget_dev_tab_diag, "diag"),
        (WidgetInspectorTab::UiAudit, s.widget_dev_tab_audit, "audit"),
        (
            WidgetInspectorTab::SandboxPerf,
            s.widget_dev_tab_sandbox,
            "perf",
        ),
        (WidgetInspectorTab::Logs, s.widget_dev_tab_logs, "logs"),
    ];

    let mut r = row().w_full().gap(4.0);
    for (tab, title, key_suffix) in tabs {
        let selected = tab == active;
        r = r.child(
            row()
                .key(format!("insp-tab-{key_suffix}"))
                .role("tab")
                .label(title)
                .grow(1.0)
                .h(26.0)
                .center()
                .radius(7.0)
                .fill(if selected { accent } else { hover_bg })
                .hover(if selected { accent } else { hover_bg })
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    if let PopoverContent::WidgetInspector(inner) = &mut st.content {
                        inner.active_tab = tab;
                    }
                })
                .motion(Spring::NONE)
                .child(
                    text(title)
                        .font(TextStyle::new(11.5, if selected { 650.0 } else { 500.0 }))
                        .color(if selected {
                            rune::Color::WHITE
                        } else {
                            lerp_color(sec, pri, 0.3)
                        })
                        .truncate(),
                ),
        );
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn render_diagnostics_tab(
    insp: &WidgetDevInspectorState,
    dark: bool,
    pri: rune::Color,
    sec: rune::Color,
    mut_fg: rune::Color,
    card_bg: rune::Color,
    card_border: rune::Color,
    hover_bg: rune::Color,
) -> El {
    let s = insp.locale.strings();
    let crit = destructive_red_for(dark);
    let ok_col = cc_telemetry_green();
    let inst_id = insp.snapshot.instance_id;
    let widget_id = insp.snapshot.widget_id.clone();

    let fault_box = match &insp.snapshot.health {
        WidgetHealthState::CompileError(errs) => {
            let mut list = col().w_full().gap(6.0);
            for err in errs.iter().take(6) {
                list = list.child(
                    col()
                        .w_full()
                        .padding(8.0)
                        .radius(8.0)
                        .fill(card_bg)
                        .border(1.0, card_border)
                        .gap(3.0)
                        .child(
                            text(format!("L{}:{} · {}", err.line, err.col, err.file))
                                .font(TextStyle::new(11.0, 650.0).features("'tnum' 1"))
                                .color(crit)
                                .truncate(),
                        )
                        .child(
                            text(err.message.clone())
                                .font(TextStyle::new(11.5, 450.0))
                                .color(pri)
                                .max_lines(3),
                        ),
                );
            }
            list
        }
        WidgetHealthState::RuntimeTrap(trap) => {
            let mut trace = col()
                .w_full()
                .padding(10.0)
                .radius(9.0)
                .fill(card_bg)
                .border(1.0, card_border)
                .gap(4.0)
                .child(
                    text(format!("{} · {}", trap.kind.badge_tag(), trap.message))
                        .font(TextStyle::new(12.0, 600.0))
                        .color(crit)
                        .max_lines(3),
                );
            for frame in trap.frames.iter().take(6) {
                trace = trace.child(
                    text(format!("at {} ({}:{})", frame.function, frame.file, frame.line))
                        .font(TextStyle::new(11.0, 400.0).mono())
                        .color(sec)
                        .truncate(),
                );
            }
            trace
        }
        WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. } => row()
            .w_full()
            .padding(12.0)
            .gap(8.0)
            .items_center()
            .radius(10.0)
            .fill(card_bg)
            .border(1.0, card_border)
            .child(icon(icon_for_sf_symbol(SfSymbol::CheckCircle), 16.0).color(ok_col))
            .child(
                text(s.widget_dev_healthy)
                    .font(TextStyle::new(12.5, 550.0))
                    .color(pri),
            ),
    };

    let controls = row()
        .w_full()
        .gap(6.0)
        .child(inspector_text_btn(
            "insp-wireframe",
            if insp.wireframe_on {
                "W · Caliper On"
            } else {
                "W · Caliper"
            },
            card_bg,
            hover_bg,
            pri,
            |st| emit_dev_action(st, WidgetDevAction::ToggleWireframe),
        ))
        .child(inspector_text_btn(
            "insp-clear-kv",
            s.widget_dev_clear_kv,
            card_bg,
            hover_bg,
            pri,
            move |st| emit_dev_action(st, WidgetDevAction::ClearKv(widget_id.clone())),
        ));

    let stress = row()
        .w_full()
        .gap(6.0)
        .child(inspector_text_btn(
            "insp-stress-cut",
            "Inject TextCut",
            card_bg,
            hover_bg,
            pri,
            move |st| {
                emit_dev_action(
                    st,
                    WidgetDevAction::InjectStress {
                        instance_id: inst_id,
                        kind: WidgetStressKind::TextCutOverflow,
                    },
                )
            },
        ))
        .child(inspector_text_btn(
            "insp-stress-loop",
            "Inject LoopTrap",
            card_bg,
            hover_bg,
            pri,
            move |st| {
                emit_dev_action(
                    st,
                    WidgetDevAction::InjectStress {
                        instance_id: inst_id,
                        kind: WidgetStressKind::InfiniteLoopBudget,
                    },
                )
            },
        ));

    col()
        .w_full()
        .gap(8.0)
        .child(
            text(insp.snapshot.script_path.clone())
                .font(TextStyle::new(11.0, 400.0).mono())
                .color(mut_fg)
                .truncate(),
        )
        .child(
            col()
                .w_full()
                .grow(1.0)
                .scroll(ScrollSpec::default())
                .scroll_fade(ScrollFade::feather(18.0))
                .child(fault_box),
        )
        .child(controls)
        .child(stress)
}

fn render_ui_audit_tab(
    insp: &WidgetDevInspectorState,
    dark: bool,
    pri: rune::Color,
    sec: rune::Color,
    card_bg: rune::Color,
    card_border: rune::Color,
    hover_bg: rune::Color,
) -> El {
    let s = insp.locale.strings();
    let warn_col = warning_amber_for(dark);
    let ok_col = cc_telemetry_green();
    let inst_id = insp.snapshot.instance_id;

    if insp.snapshot.ui_issues.is_empty() {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .child(icon(icon_for_sf_symbol(SfSymbol::CheckCircle), 24.0).color(ok_col))
            .child(
                text(s.widget_dev_audit_clean)
                    .font(TextStyle::new(13.0, 600.0))
                    .color(pri),
            );
    }

    let mut list = col().w_full().gap(6.0);
    for (idx, issue) in insp.snapshot.ui_issues.iter().enumerate() {
        let rect = issue.rect_dip;
        list = list.child(
            row()
                .key(format!("insp-issue-{idx}"))
                .role("button")
                .label(format!("Flash {}", issue.node_key))
                .w_full()
                .min_h(36.0)
                .padding(8.0)
                .gap(8.0)
                .items_center()
                .radius(8.0)
                .fill(card_bg)
                .hover(hover_bg)
                .border(1.0, card_border)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_dev_action(
                        st,
                        WidgetDevAction::FlashAuditRect {
                            instance_id: inst_id,
                            rect_dip: rect,
                        },
                    );
                })
                .motion(Spring::NONE)
                .child(icon(icon_for_sf_symbol(SfSymbol::ExclamationTriangle), 14.0).color(warn_col))
                .child(
                    col()
                        .grow(1.0)
                        .gap(1.0)
                        .child(
                            text(format!("[{}] {}", issue.kind.code(), issue.node_key))
                                .font(TextStyle::new(11.5, 650.0))
                                .color(pri)
                                .truncate(),
                        )
                        .child(
                            text(issue.message.clone())
                                .font(TextStyle::new(11.0, 400.0))
                                .color(sec)
                                .truncate(),
                        ),
                ),
        );
    }

    col()
        .w_full()
        .h_full()
        .gap(6.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(list)
}

fn render_sandbox_perf_tab(
    insp: &WidgetDevInspectorState,
    dark: bool,
    pri: rune::Color,
    sec: rune::Color,
    card_bg: rune::Color,
    card_border: rune::Color,
    hover_bg: rune::Color,
) -> El {
    let accent = accent_blue_for(dark);
    let inst_id = insp.snapshot.instance_id;
    let cur = insp.snapshot.active_override.clone();
    let render_us = match &insp.snapshot.health {
        WidgetHealthState::Ok { render_us } | WidgetHealthState::UiWarn { render_us, .. } => {
            *render_us
        }
        _ => 0,
    };

    let stats_card = row()
        .w_full()
        .padding(10.0)
        .gap(10.0)
        .radius(10.0)
        .fill(card_bg)
        .border(1.0, card_border)
        .child(stat_tile("Render", &format!("{render_us} us"), pri, sec))
        .child(stat_tile(
            "KV Storage",
            &format!("{} B", insp.snapshot.kv_bytes),
            pri,
            sec,
        ))
        .child(stat_tile(
            "UI Issues",
            &insp.snapshot.ui_issues.len().to_string(),
            pri,
            sec,
        ));

    let modes = [
        (None, "Auto"),
        (Some(WidgetRenderMode::FullColor), "Full"),
        (Some(WidgetRenderMode::Vibrant), "Vibrant"),
        (Some(WidgetRenderMode::Clear), "Clear"),
        (Some(WidgetRenderMode::Tinted), "Tinted"),
    ];
    let mut mode_row = row().w_full().gap(4.0);
    for (idx, (m, lbl)) in modes.into_iter().enumerate() {
        let selected = cur.render_mode == m;
        let next_ov = WidgetDevOverride {
            render_mode: m,
            ..cur.clone()
        };
        mode_row = mode_row.child(chip_button(
            format!("insp-mode-{idx}"),
            lbl,
            selected,
            accent,
            card_bg,
            hover_bg,
            pri,
            move |st| {
                emit_override(st, inst_id, next_ov.clone());
            },
        ));
    }

    let sizes = [
        (None, "Default"),
        (Some(WidgetSize::Small), "S"),
        (Some(WidgetSize::Medium), "M"),
        (Some(WidgetSize::Large), "L"),
        (Some(WidgetSize::XLarge), "XL"),
    ];
    let mut size_row = row().w_full().gap(4.0);
    for (idx, (sz, lbl)) in sizes.into_iter().enumerate() {
        let selected = cur.size == sz;
        let next_ov = WidgetDevOverride {
            size: sz,
            ..cur.clone()
        };
        size_row = size_row.child(chip_button(
            format!("insp-sz-{idx}"),
            lbl,
            selected,
            accent,
            card_bg,
            hover_bg,
            pri,
            move |st| {
                emit_override(st, inst_id, next_ov.clone());
            },
        ));
    }

    let skel_next = WidgetDevOverride {
        force_skeleton: !cur.force_skeleton,
        ..cur
    };

    col()
        .w_full()
        .gap(10.0)
        .child(stats_card)
        .child(
            text("Appearance Override")
                .font(TextStyle::new(11.5, 600.0))
                .color(sec),
        )
        .child(mode_row)
        .child(
            text("Size Override")
                .font(TextStyle::new(11.5, 600.0))
                .color(sec),
        )
        .child(size_row)
        .child(chip_button(
            "insp-skeleton".to_string(),
            if skel_next.force_skeleton {
                "Force Skeleton: OFF"
            } else {
                "Force Skeleton: ON"
            },
            !skel_next.force_skeleton,
            accent,
            card_bg,
            hover_bg,
            pri,
            move |st| emit_override(st, inst_id, skel_next.clone()),
        ))
}

fn render_logs_tab(
    insp: &WidgetDevInspectorState,
    _dark: bool,
    pri: rune::Color,
    sec: rune::Color,
    card_bg: rune::Color,
    card_border: rune::Color,
) -> El {
    let mut list = col().w_full().gap(4.0);
    if insp.snapshot.logs.is_empty() {
        list = list.child(
            text("No script log messages recorded yet.")
                .font(TextStyle::new(12.0, 450.0))
                .color(sec),
        );
    } else {
        for (idx, entry) in insp.snapshot.logs.iter().rev().take(80).enumerate() {
            list = list.child(
                row()
                    .key(format!("insp-log-{idx}"))
                    .w_full()
                    .padding(6.0)
                    .gap(6.0)
                    .radius(6.0)
                    .fill(card_bg)
                    .border(0.75, card_border)
                    .child(
                        text(format!("[{}]", entry.source))
                            .font(TextStyle::new(11.0, 600.0).mono())
                            .color(sec),
                    )
                    .child(
                        text(entry.message.clone())
                            .font(TextStyle::new(11.0, 400.0).mono())
                            .color(pri)
                            .max_lines(2)
                            .grow(1.0),
                    ),
            );
        }
    }
    col()
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::feather(18.0))
        .child(list)
}

fn stat_tile(label: &str, val: &str, pri: rune::Color, sec: rune::Color) -> El {
    col()
        .grow(1.0)
        .gap(2.0)
        .child(
            text(label)
                .font(TextStyle::new(11.0, 500.0))
                .color(sec),
        )
        .child(
            text(val)
                .font(TextStyle::new(13.0, 650.0).features("'tnum' 1"))
                .color(pri),
        )
}

#[allow(clippy::too_many_arguments)]
fn chip_button(
    key: String,
    label: &str,
    selected: bool,
    accent: rune::Color,
    card_bg: rune::Color,
    hover_bg: rune::Color,
    pri: rune::Color,
    on_tap: impl Fn(&mut PopoverState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .grow(1.0)
        .min_h(26.0)
        .px(6.0)
        .center()
        .radius(7.0)
        .fill(if selected { accent } else { card_bg })
        .hover(if selected { accent } else { hover_bg })
        .hit()
        .on_press(on_tap)
        .motion(Spring::NONE)
        .child(
            text(label)
                .font(TextStyle::new(11.0, 600.0))
                .color(if selected { rune::Color::WHITE } else { pri })
                .truncate(),
        )
}

fn inspector_icon_btn(
    key: &str,
    label: &str,
    sym: SfSymbol,
    fill: rune::Color,
    hover: rune::Color,
    fg: rune::Color,
    on_tap: impl Fn(&mut PopoverState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .size(26.0, 26.0)
        .center()
        .radius(7.0)
        .fill(fill)
        .hover(hover)
        .hit()
        .on_press(on_tap)
        .motion(Spring::NONE)
        .child(icon(icon_for_sf_symbol(sym), 13.0).color(fg))
}

fn inspector_text_btn(
    key: &str,
    label: &str,
    fill: rune::Color,
    hover: rune::Color,
    fg: rune::Color,
    on_tap: impl Fn(&mut PopoverState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .grow(1.0)
        .min_h(28.0)
        .px(8.0)
        .center()
        .radius(8.0)
        .fill(fill)
        .hover(hover)
        .hit()
        .on_press(on_tap)
        .motion(Spring::NONE)
        .child(
            text(label)
                .font(TextStyle::new(11.5, 600.0))
                .color(fg)
                .truncate(),
        )
}

fn emit_dev_action(st: &mut PopoverState, action: WidgetDevAction) {
    if let WidgetDevAction::ToggleWireframe = action
        && let PopoverContent::WidgetInspector(inner) = &mut st.content
    {
        inner.wireframe_on = !inner.wireframe_on;
    }
    if let Some(cb) = &st.callbacks.on_widget_dev_action {
        cb(action);
    }
}

fn emit_override(st: &mut PopoverState, instance_id: u64, ov: WidgetDevOverride) {
    if let PopoverContent::WidgetInspector(inner) = &mut st.content {
        inner.snapshot.active_override = ov.clone();
    }
    if let Some(cb) = &st.callbacks.on_widget_dev_action {
        cb(WidgetDevAction::SetOverride {
            instance_id,
            override_cfg: ov,
        });
    }
}
