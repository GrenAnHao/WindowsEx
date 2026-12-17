use rune::ElementInfo;
use shell_widget_ir::{UiAuditIssue, UiAuditKind, WidgetSize, WidgetTree, contains_forbidden_emoji};

use super::mode_color::{approx_linear_to_srgb_rgb, relative_luminance, wcag_contrast_ratio};
use super::tokens::{WIDGET_MIN_FONT_DIP, WIDGET_MIN_HIT_DIP, WIDGET_MIN_WCAG_CONTRAST};

fn is_notepad_header_el(k: &str) -> bool {
    k.contains("-hdr-") || k.ends_with("-copy-btn") || k.ends_with("-clear-btn") || k.ends_with("-copied") || k.ends_with("-copied-txt")
}

struct AuditCardCtx {
    left: f32, top: f32, right: f32, bottom: f32, safe_pad: f32,
    is_accessory: bool, bg_rgb: [u8; 3], has_yellow_notes_hdr: bool, is_dark: bool,
}

fn push(issues: &mut Vec<UiAuditIssue>, kind: UiAuditKind, key: &str, rect_dip: [f32; 4], message: String, measured: f32, threshold: f32) {
    issues.push(UiAuditIssue { kind, node_key: key.to_string(), rect_dip, message, measured, threshold });
}

fn audit_element(el: &ElementInfo, ctx: &AuditCardCtx, issues: &mut Vec<UiAuditIssue>) {
    let r = el.rect;
    let key = el.key.as_deref().unwrap_or(el.path.as_str());
    if key.contains("-dev-") || key.contains("-chrome-") { return; }
    let has_text = el.text.as_ref().is_some_and(|t| !t.trim().is_empty());
    let is_interactive = matches!(el.role, "button" | "checkbox" | "switch");
    if r[2] <= 1.0 || r[3] <= 1.0 {
        if (has_text || is_interactive) && r[0] >= ctx.left - 2.0 && r[0] <= ctx.right + 2.0 && r[1] >= ctx.top - 2.0 && r[1] <= ctx.bottom + 2.0 {
            push(issues, UiAuditKind::TextCut, key, r, format!("Element crushed ({:.1}x{:.1}): {:?}", r[2], r[3], el.text.as_deref().unwrap_or("")), r[2].min(r[3]), 2.0);
        }
        return;
    }
    let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
    if cx < ctx.left || cx > ctx.right || cy < ctx.top || cy > ctx.bottom { return; }

    if el.role != "textbox" && (el.text_cut || el.text_size.is_some_and(|[tw, _]| r[2] > 1.0 && tw > r[2] + 1.5)) {
        push(issues, UiAuditKind::TextCut, key, r, format!("Text clipped/overflowing in `{key}`: {:?}", el.text.as_deref().unwrap_or("")), el.text_size.map_or(r[2], |[tw, _]| tw), r[2]);
    }
    if let Some(ref ts) = el.text_style && has_text && ts.size < WIDGET_MIN_FONT_DIP - 0.05 {
        push(issues, UiAuditKind::SubMinFont, key, r, format!("Font size {:.1} below HIG minimum {WIDGET_MIN_FONT_DIP:.1}", ts.size), ts.size, WIDGET_MIN_FONT_DIP);
    }
    if !ctx.is_accessory && (el.text.is_some() || is_interactive) {
        let (ml, mt, mr, mb) = (r[0] - ctx.left, r[1] - ctx.top, ctx.right - (r[0] + r[2]), ctx.bottom - (r[1] + r[3]));
        if is_notepad_header_el(key) {
            let min_hdr = ml.min(mb);
            if min_hdr < ctx.safe_pad - 1.5 || mt < 4.0 || mr < 8.0 {
                push(issues, UiAuditKind::SafeMargin, key, r, format!("Header margin (l={ml:.1}, t={mt:.1}, r={mr:.1}) violates slim header inset"), min_hdr.min(mt).min(mr), 4.0);
            }
        } else {
            let min_m = ml.min(mt).min(mr).min(mb);
            if min_m < ctx.safe_pad - 1.5 {
                push(issues, UiAuditKind::SafeMargin, key, r, format!("Content margin {min_m:.1} violates {:.1} concentric inset", ctx.safe_pad), min_m, ctx.safe_pad);
            }
        }
    }
    if is_interactive && (r[2] < WIDGET_MIN_HIT_DIP - 0.5 || r[3] < WIDGET_MIN_HIT_DIP - 0.5) {
        push(issues, UiAuditKind::SmallHitTarget, key, r, format!("Hit box {:.1}x{:.1} smaller than {WIDGET_MIN_HIT_DIP:.0}x{WIDGET_MIN_HIT_DIP:.0}", r[2], r[3]), r[2].min(r[3]), WIDGET_MIN_HIT_DIP);
    }
    if let Some(txt) = &el.text && contains_forbidden_emoji(txt) {
        push(issues, UiAuditKind::ForbiddenEmoji, key, r, format!("Forbidden Emoji/PUA in `{txt}`; use SfSymbol vector icons"), 1.0, 0.0);
    }
    if let Some(fg) = el.text_color && has_text {
        let fg_rgb = approx_linear_to_srgb_rgb(fg);
        if ctx.has_yellow_notes_hdr && (key.ends_with("-hdr-title") || key.ends_with("-copied-txt")) {
            let (top_rgb, bot_rgb) = crate::colors::widget_notes_fullcolor_header_rgb(ctx.is_dark);
            let min_r = wcag_contrast_ratio(fg_rgb, top_rgb).min(wcag_contrast_ratio(fg_rgb, bot_rgb));
            let fg_lum = relative_luminance(fg_rgb);
            if min_r < WIDGET_MIN_WCAG_CONTRAST && !(fg_lum >= 0.90 && min_r >= 1.55) {
                push(issues, UiAuditKind::LowContrast, key, r, format!("Notes banner contrast {min_r:.2}:1 (lum {fg_lum:.2}) insufficient"), min_r, WIDGET_MIN_WCAG_CONTRAST);
            }
        } else {
            let ratio = wcag_contrast_ratio(fg_rgb, ctx.bg_rgb);
            if ratio < WIDGET_MIN_WCAG_CONTRAST {
                push(issues, UiAuditKind::LowContrast, key, r, format!("Contrast {ratio:.2}:1 below WCAG AA {WIDGET_MIN_WCAG_CONTRAST:.1}:1"), ratio, WIDGET_MIN_WCAG_CONTRAST);
            }
        }
    }
}

/// Runs the six automated Apple HIG UI layout & legibility audits against rendered [`ElementInfo`] boxes.
pub fn audit_widget_elements(card_rect: [f32; 4], card_size: WidgetSize, effective_bg_rgb: [u8; 3], _tree: &WidgetTree, elements: &[ElementInfo]) -> Vec<UiAuditIssue> {
    let [left, top, w, h] = card_rect;
    let (right, bottom) = (left + w, top + h);
    let has_yellow_notes_hdr = elements.iter().any(|e| {
        let [x, y, ew, eh] = e.rect;
        let (cx, cy) = (x + ew * 0.5, y + eh * 0.5);
        e.key.as_deref().is_some_and(|k| k.ends_with("-hdr-yellow")) && cx >= left && cx <= right && cy >= top && cy <= bottom
    });
    let ctx = AuditCardCtx {
        left, top, right, bottom,
        safe_pad: if card_size.is_accessory() { 4.0 } else { card_size.inner_padding_dip() },
        is_accessory: card_size.is_accessory(), bg_rgb: effective_bg_rgb, has_yellow_notes_hdr,
        is_dark: relative_luminance(effective_bg_rgb) < 0.30,
    };
    let mut issues = Vec::new();
    for el in elements { audit_element(el, &ctx, &mut issues); }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, TextStyle, el, row, text};
    use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetNode};

    fn dummy_tree(id: &str) -> WidgetTree {
        WidgetTree {
            manifest_id: id.into(), size: WidgetSize::Medium, background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60, smart_relevance_score: 0.8, skeleton_loading: false, root: KeyedWidgetNode::new("r", WidgetNode::Divider),
        }
    }

    #[test]
    fn catches_crushed_zero_width_nonempty_text() {
        let mut rt = Runtime::new((), |_: &(), _| {
            row().absolute(24.0, 44.0).size(344.0, 164.0).padding(14.0)
                .child(text("10").key("w1-dnum").font(TextStyle::new(32.0, 400.0)).color(rune::Color::WHITE).w(0.0))
                .child(el().key("w1-fill").grow(1.0).h(40.0))
        }, (400.0, 240.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let issues = audit_widget_elements([24.0, 44.0, 344.0, 164.0], WidgetSize::Medium, [24, 26, 32], &dummy_tree("clock_calendar"), &rt.elements());
        assert!(issues.iter().any(|i| i.kind == UiAuditKind::TextCut));
    }

    #[test]
    fn notes_yellow_header_checks_actual_yellow_stops_and_slim_header_margins() {
        let dark_hdr = crate::colors::widget_notes_header_colors(shell_widget_ir::WidgetRenderMode::FullColor, true, rune::Color::WHITE);
        let light_hdr = crate::colors::widget_notes_header_colors(shell_widget_ir::WidgetRenderMode::FullColor, false, rune::Color::BLACK);
        #[derive(Clone, Copy)]
        struct Cfg { ink: rune::Color, hdr: crate::colors::NotesHeaderColors, top_flush: bool }
        fn view(cfg: &Cfg, _: &mut rune::Cx<Cfg>) -> rune::El {
            let mut r = row().key("w1-pad-hdr-yellow").w_full().h(36.0).pl(14.0).pr(10.0).gradient(cfg.hdr.bg_top, cfg.hdr.bg_bottom);
            r = if cfg.top_flush { r.items_start() } else { r.items_center() };
            r = r.child(text("快速备忘录").key("w1-pad-hdr-title").font(TextStyle::new(13.0, 680.0)).color(cfg.ink).grow(1.0).min_w(0.0).truncate());
            if !cfg.top_flush { r = r.child(row().key("w1-pad-copy-btn").role("button").size(26.0, 26.0)); }
            el().size(400.0, 240.0).child(rune::col().absolute(24.0, 44.0).size(344.0, 164.0).child(r))
        }
        let tree = dummy_tree("notes_quick");
        let run = |ink, hdr, top_flush, bg| {
            let mut rt = Runtime::new(Cfg { ink, hdr, top_flush }, view, (400.0, 240.0), Env::new(true, 1.0));
            rt.frame(0.0);
            audit_widget_elements([24.0, 44.0, 344.0, 164.0], WidgetSize::Medium, bg, &tree, &rt.elements())
        };
        assert!(run(dark_hdr.ink, dark_hdr, false, [31, 31, 35]).is_empty());
        assert!(run(light_hdr.ink, light_hdr, false, [251, 248, 240]).is_empty());
        assert!(run(crate::colors::srgb_rgba(140, 140, 140, 1.0), dark_hdr, false, [31, 31, 35]).iter().any(|i| i.kind == UiAuditKind::LowContrast));
        assert!(run(dark_hdr.ink, dark_hdr, true, [31, 31, 35]).iter().any(|i| i.kind == UiAuditKind::SafeMargin));
    }
}
