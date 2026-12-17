//! 4-tab Widget Dev Inspector rendered inside `PopoverWindow` (`Diagnostics`, `UI Audit`, `Sandbox & Perf`, `Logs`).

use rune::{Color, El, ScrollFade, ScrollSpec, Spring, TextStyle, col, el, icon, row, text};
use shell_widget_ir::{SfSymbol, WidgetDevAction, WidgetDevOverride, WidgetDevSnapshot, WidgetHealthState, WidgetRenderMode, WidgetSize, WidgetStressKind};

use crate::colors::{
    accent_blue_for, cc_telemetry_green, destructive_red_for, fg_muted, fg_primary, fg_secondary,
    lerp_color, popover_card_border, popover_card_fill_accessible, popover_hover_fill, popover_separator,
    warning_amber_for, widget_dev_pill_colors,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};
use crate::widget_renderer::icon_for_sf_symbol;

use super::model::{PopoverContent, PopoverState};

pub const WIDGET_INSPECTOR_WIDTH_DIP: f32 = 440.0;
pub const WIDGET_INSPECTOR_HEIGHT_DIP: f32 = 520.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum WidgetInspectorTab { #[default] Diagnostics, UiAudit, SandboxPerf, Logs }

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetDevInspectorState {
    pub snapshot: WidgetDevSnapshot, pub active_tab: WidgetInspectorTab, pub wireframe_on: bool, pub locale: UiLocale,
}

struct InspPal {
    dark: bool, pri: Color, sec: Color, mut_fg: Color, card_bg: Color, card_border: Color, hover_bg: Color, accent: Color,
}

pub(super) fn widget_inspector_body(insp: &WidgetDevInspectorState, dark: bool, reduce_transparency: bool) -> El {
    let pal = InspPal {
        dark, pri: fg_primary(dark), sec: fg_secondary(dark), mut_fg: fg_muted(dark),
        card_bg: popover_card_fill_accessible(dark, reduce_transparency), card_border: popover_card_border(dark),
        hover_bg: popover_hover_fill(dark), accent: accent_blue_for(dark),
    };
    let s = insp.locale.strings();
    let inst_id = insp.snapshot.instance_id;
    let level = match &insp.snapshot.health {
        WidgetHealthState::CompileError(_) | WidgetHealthState::RuntimeTrap(_) => 2,
        _ => if insp.snapshot.ui_issues.is_empty() { 0 } else { 1 },
    };
    let (pill_bg, pill_border, pill_fg) = widget_dev_pill_colors(level);
    let badge_text = match &insp.snapshot.health {
        WidgetHealthState::CompileError(errs) => format!("ERR L{}", errs.first().map_or(1, |e| e.line)),
        WidgetHealthState::RuntimeTrap(trap) => trap.kind.badge_tag().into(),
        WidgetHealthState::Ok { render_us } | WidgetHealthState::UiWarn { render_us, .. } => {
            if !insp.snapshot.ui_issues.is_empty() { format!("UI WARN ({})", insp.snapshot.ui_issues.len()) }
            else { format!("{:.2}ms", (*render_us as f64) / 1000.0) }
        }
    };
    let header = row().w_full().gap(8.0).items_center()
        .child(icon(icon_for_sf_symbol(SfSymbol::Bug), 16.0).color(pal.pri))
        .child(col().grow(1.0).gap(1.0).child(text(insp.snapshot.widget_id.clone()).font(TextStyle::new(13.5, 650.0)).color(pal.pri).truncate())
            .child(text(format!("gen {} · #{}", insp.snapshot.generation, inst_id)).font(TextStyle::new(11.0, 500.0).features("'tnum' 1")).color(pal.sec).truncate()))
        .child(row().h(22.0).px(7.0).center().radius(11.0).fill(pill_bg).border(1.0, pill_border)
            .child(text(badge_text).font(TextStyle::new(11.0, 650.0).features("'tnum' 1")).color(pill_fg)))
        .child(icon_btn("insp-reload", s.widget_dev_reload, SfSymbol::Refresh, &pal, move |st| emit_dev_action(st, WidgetDevAction::ReloadScript(inst_id))))
        .child(icon_btn("insp-step", s.widget_dev_step, SfSymbol::Forward, &pal, move |st| emit_dev_action(st, WidgetDevAction::SingleStepTick(inst_id))));

    let tabs = [
        (WidgetInspectorTab::Diagnostics, s.widget_dev_tab_diag, "diag"), (WidgetInspectorTab::UiAudit, s.widget_dev_tab_audit, "audit"),
        (WidgetInspectorTab::SandboxPerf, s.widget_dev_tab_sandbox, "perf"), (WidgetInspectorTab::Logs, s.widget_dev_tab_logs, "logs"),
    ];
    let mut tab_bar = row().w_full().gap(4.0);
    for (tab, title, suf) in tabs {
        let sel = tab == insp.active_tab;
        tab_bar = tab_bar.child(row().key(format!("insp-tab-{suf}")).role("tab").label(title).grow(1.0).h(26.0).center().radius(7.0)
            .fill(if sel { pal.accent } else { pal.hover_bg }).hover(if sel { pal.accent } else { pal.hover_bg }).hit()
            .on_press(move |st: &mut PopoverState| { if let PopoverContent::WidgetInspector(inner) = &mut st.content { inner.active_tab = tab; } })
            .motion(Spring::NONE).child(text(title).font(TextStyle::new(11.5, if sel { 650.0 } else { 500.0 })).color(if sel { Color::WHITE } else { lerp_color(pal.sec, pal.pri, 0.3) }).truncate()));
    }
    let body = match insp.active_tab {
        WidgetInspectorTab::Diagnostics => render_diagnostics_tab(insp, &pal),
        WidgetInspectorTab::UiAudit => render_ui_audit_tab(insp, &pal),
        WidgetInspectorTab::SandboxPerf => render_sandbox_perf_tab(insp, &pal),
        WidgetInspectorTab::Logs => render_logs_tab(insp, &pal),
    };
    col().key("popover-widget-inspector").w_full().h_full().padding(CC_PAD_DIP).gap(CC_GAP_DIP)
        .child(header).child(tab_bar).child(el().w_full().h(1.0).fill(popover_separator(dark))).child(body.grow(1.0))
}

fn render_diagnostics_tab(insp: &WidgetDevInspectorState, pal: &InspPal) -> El {
    let (s, crit, ok_col, inst_id, widget_id) = (insp.locale.strings(), destructive_red_for(pal.dark), cc_telemetry_green(), insp.snapshot.instance_id, insp.snapshot.widget_id.clone());
    let fault_box = match &insp.snapshot.health {
        WidgetHealthState::CompileError(errs) => {
            let mut list = col().w_full().gap(6.0);
            for err in errs.iter().take(6) {
                list = list.child(col().w_full().padding(8.0).radius(8.0).fill(pal.card_bg).border(1.0, pal.card_border).gap(3.0)
                    .child(text(format!("L{}:{} · {}", err.line, err.col, err.file)).font(TextStyle::new(11.0, 650.0).features("'tnum' 1")).color(crit).truncate())
                    .child(text(err.message.clone()).font(TextStyle::new(11.5, 450.0)).color(pal.pri).max_lines(3)));
            }
            list
        }
        WidgetHealthState::RuntimeTrap(trap) => {
            let mut tr = col().w_full().padding(10.0).radius(9.0).fill(pal.card_bg).border(1.0, pal.card_border).gap(4.0)
                .child(text(format!("{} · {}", trap.kind.badge_tag(), trap.message)).font(TextStyle::new(12.0, 600.0)).color(crit).max_lines(3));
            for f in trap.frames.iter().take(6) {
                tr = tr.child(text(format!("at {} ({}:{})", f.function, f.file, f.line)).font(TextStyle::new(11.0, 400.0).mono()).color(pal.sec).truncate());
            }
            tr
        }
        WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. } => row().w_full().padding(12.0).gap(8.0).items_center().radius(10.0).fill(pal.card_bg).border(1.0, pal.card_border)
            .child(icon(icon_for_sf_symbol(SfSymbol::CheckCircle), 16.0).color(ok_col)).child(text(s.widget_dev_healthy).font(TextStyle::new(12.5, 550.0)).color(pal.pri)),
    };
    let controls = row().w_full().gap(6.0)
        .child(text_btn("insp-wireframe", if insp.wireframe_on { "W · Caliper On" } else { "W · Caliper" }, pal, |st| emit_dev_action(st, WidgetDevAction::ToggleWireframe)))
        .child(text_btn("insp-clear-kv", s.widget_dev_clear_kv, pal, move |st| emit_dev_action(st, WidgetDevAction::ClearKv(widget_id.clone()))));
    let stress = row().w_full().gap(6.0)
        .child(text_btn("insp-stress-cut", "Inject TextCut", pal, move |st| emit_dev_action(st, WidgetDevAction::InjectStress { instance_id: inst_id, kind: WidgetStressKind::TextCutOverflow })))
        .child(text_btn("insp-stress-loop", "Inject LoopTrap", pal, move |st| emit_dev_action(st, WidgetDevAction::InjectStress { instance_id: inst_id, kind: WidgetStressKind::InfiniteLoopBudget })));
    col().w_full().gap(8.0)
        .child(text(insp.snapshot.script_path.clone()).font(TextStyle::new(11.0, 400.0).mono()).color(pal.mut_fg).truncate())
        .child(col().w_full().grow(1.0).scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(18.0)).child(fault_box))
        .child(controls).child(stress)
}

fn render_ui_audit_tab(insp: &WidgetDevInspectorState, pal: &InspPal) -> El {
    let (s, warn_col, ok_col, inst_id) = (insp.locale.strings(), warning_amber_for(pal.dark), cc_telemetry_green(), insp.snapshot.instance_id);
    if insp.snapshot.ui_issues.is_empty() {
        return col().w_full().h_full().center().gap(8.0).child(icon(icon_for_sf_symbol(SfSymbol::CheckCircle), 24.0).color(ok_col))
            .child(text(s.widget_dev_audit_clean).font(TextStyle::new(13.0, 600.0)).color(pal.pri));
    }
    let mut list = col().w_full().gap(6.0);
    for (idx, issue) in insp.snapshot.ui_issues.iter().enumerate() {
        let rect = issue.rect_dip;
        list = list.child(row().key(format!("insp-issue-{idx}")).role("button").label(format!("Flash {}", issue.node_key)).w_full().min_h(36.0).padding(8.0).gap(8.0).items_center()
            .radius(8.0).fill(pal.card_bg).hover(pal.hover_bg).border(1.0, pal.card_border).hit()
            .on_press(move |st: &mut PopoverState| emit_dev_action(st, WidgetDevAction::FlashAuditRect { instance_id: inst_id, rect_dip: rect }))
            .motion(Spring::NONE).child(icon(icon_for_sf_symbol(SfSymbol::ExclamationTriangle), 14.0).color(warn_col))
            .child(col().grow(1.0).gap(1.0).child(text(format!("[{}] {}", issue.kind.code(), issue.node_key)).font(TextStyle::new(11.5, 650.0)).color(pal.pri).truncate())
                .child(text(issue.message.clone()).font(TextStyle::new(11.0, 400.0)).color(pal.sec).truncate())));
    }
    col().w_full().h_full().gap(6.0).scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(18.0)).child(list)
}

fn render_sandbox_perf_tab(insp: &WidgetDevInspectorState, pal: &InspPal) -> El {
    let (inst_id, cur) = (insp.snapshot.instance_id, insp.snapshot.active_override.clone());
    let render_us = match &insp.snapshot.health { WidgetHealthState::Ok { render_us } | WidgetHealthState::UiWarn { render_us, .. } => *render_us, _ => 0 };
    let stat = |lbl: &str, val: String| col().grow(1.0).gap(2.0).child(text(lbl).font(TextStyle::new(11.0, 500.0)).color(pal.sec)).child(text(val).font(TextStyle::new(13.0, 650.0).features("'tnum' 1")).color(pal.pri));
    let stats_card = row().w_full().padding(10.0).gap(10.0).radius(10.0).fill(pal.card_bg).border(1.0, pal.card_border)
        .child(stat("Render", format!("{render_us} us"))).child(stat("KV Storage", format!("{} B", insp.snapshot.kv_bytes))).child(stat("UI Issues", insp.snapshot.ui_issues.len().to_string()));
    let modes = [(None, "Auto"), (Some(WidgetRenderMode::FullColor), "Full"), (Some(WidgetRenderMode::Vibrant), "Vibrant"), (Some(WidgetRenderMode::Clear), "Clear"), (Some(WidgetRenderMode::Tinted), "Tinted")];
    let mut mode_row = row().w_full().gap(4.0);
    for (i, (m, lbl)) in modes.into_iter().enumerate() {
        let ov = WidgetDevOverride { render_mode: m, ..cur.clone() };
        mode_row = mode_row.child(chip_button(format!("insp-mode-{i}"), lbl, cur.render_mode == m, pal, move |st| emit_override(st, inst_id, ov.clone())));
    }
    let sizes = [(None, "Default"), (Some(WidgetSize::Small), "S"), (Some(WidgetSize::Medium), "M"), (Some(WidgetSize::Large), "L"), (Some(WidgetSize::XLarge), "XL")];
    let mut size_row = row().w_full().gap(4.0);
    for (i, (sz, lbl)) in sizes.into_iter().enumerate() {
        let ov = WidgetDevOverride { size: sz, ..cur.clone() };
        size_row = size_row.child(chip_button(format!("insp-sz-{i}"), lbl, cur.size == sz, pal, move |st| emit_override(st, inst_id, ov.clone())));
    }
    let skel_ov = WidgetDevOverride { force_skeleton: !cur.force_skeleton, ..cur };
    col().w_full().gap(10.0).child(stats_card)
        .child(text("Appearance Override").font(TextStyle::new(11.5, 600.0)).color(pal.sec)).child(mode_row)
        .child(text("Size Override").font(TextStyle::new(11.5, 600.0)).color(pal.sec)).child(size_row)
        .child(chip_button("insp-skeleton".into(), if skel_ov.force_skeleton { "Force Skeleton: OFF" } else { "Force Skeleton: ON" }, !skel_ov.force_skeleton, pal, move |st| emit_override(st, inst_id, skel_ov.clone())))
}

fn render_logs_tab(insp: &WidgetDevInspectorState, pal: &InspPal) -> El {
    let mut list = col().w_full().gap(4.0);
    if insp.snapshot.logs.is_empty() {
        list = list.child(text("No script log messages recorded yet.").font(TextStyle::new(12.0, 450.0)).color(pal.sec));
    } else {
        for (idx, e) in insp.snapshot.logs.iter().rev().take(80).enumerate() {
            list = list.child(row().key(format!("insp-log-{idx}")).w_full().padding(6.0).gap(6.0).radius(6.0).fill(pal.card_bg).border(0.75, pal.card_border)
                .child(text(format!("[{}]", e.source)).font(TextStyle::new(11.0, 600.0).mono()).color(pal.sec))
                .child(text(e.message.clone()).font(TextStyle::new(11.0, 400.0).mono()).color(pal.pri).max_lines(2).grow(1.0)));
        }
    }
    col().w_full().h_full().scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(18.0)).child(list)
}

fn chip_button(key: String, label: &str, selected: bool, pal: &InspPal, on_tap: impl Fn(&mut PopoverState) + 'static) -> El {
    row().key(key).role("button").label(label).grow(1.0).min_h(26.0).px(6.0).center().radius(7.0)
        .fill(if selected { pal.accent } else { pal.card_bg }).hover(if selected { pal.accent } else { pal.hover_bg })
        .hit().on_press(on_tap).motion(Spring::NONE).child(text(label).font(TextStyle::new(11.0, 600.0)).color(if selected { Color::WHITE } else { pal.pri }).truncate())
}

fn icon_btn(key: &str, label: &str, sym: SfSymbol, pal: &InspPal, on_tap: impl Fn(&mut PopoverState) + 'static) -> El {
    row().key(key).role("button").label(label).size(26.0, 26.0).center().radius(7.0).fill(pal.card_bg).hover(pal.hover_bg)
        .hit().on_press(on_tap).motion(Spring::NONE).child(icon(icon_for_sf_symbol(sym), 13.0).color(pal.pri))
}

fn text_btn(key: &str, label: &str, pal: &InspPal, on_tap: impl Fn(&mut PopoverState) + 'static) -> El {
    row().key(key).role("button").label(label).grow(1.0).min_h(28.0).px(8.0).center().radius(8.0).fill(pal.card_bg).hover(pal.hover_bg)
        .hit().on_press(on_tap).motion(Spring::NONE).child(text(label).font(TextStyle::new(11.5, 600.0)).color(pal.pri).truncate())
}

fn emit_dev_action(st: &mut PopoverState, action: WidgetDevAction) {
    if let WidgetDevAction::ToggleWireframe = action && let PopoverContent::WidgetInspector(inner) = &mut st.content { inner.wireframe_on = !inner.wireframe_on; }
    if let Some(cb) = &st.callbacks.on_widget_dev_action { cb(action); }
}

fn emit_override(st: &mut PopoverState, instance_id: u64, ov: WidgetDevOverride) {
    if let PopoverContent::WidgetInspector(inner) = &mut st.content { inner.snapshot.active_override = ov.clone(); }
    if let Some(cb) = &st.callbacks.on_widget_dev_action { cb(WidgetDevAction::SetOverride { instance_id, override_cfg: ov }); }
}
