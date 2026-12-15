use rune::ElementInfo;
use shell_widget_ir::{
    UiAuditIssue, UiAuditKind, WidgetSize, WidgetTree, contains_forbidden_emoji,
};

use super::mode_color::{approx_linear_to_srgb_rgb, relative_luminance, wcag_contrast_ratio};
use super::tokens::{WIDGET_MIN_FONT_DIP, WIDGET_MIN_HIT_DIP, WIDGET_MIN_WCAG_CONTRAST};

fn is_notepad_header_element(node_key: &str) -> bool {
    node_key.contains("-hdr-")
        || node_key.ends_with("-copy-btn")
        || node_key.ends_with("-clear-btn")
        || node_key.ends_with("-copied")
        || node_key.ends_with("-copied-txt")
}

fn is_notepad_header_text(node_key: &str) -> bool {
    node_key.ends_with("-hdr-title") || node_key.ends_with("-copied-txt")
}

struct AuditCardCtx {
    card_left: f32,
    card_top: f32,
    card_right: f32,
    card_bottom: f32,
    safe_pad: f32,
    is_accessory: bool,
    effective_bg_rgb: [u8; 3],
    has_yellow_notes_header: bool,
    card_is_dark: bool,
}

fn check_safe_margin(
    el: &ElementInfo,
    node_key: &str,
    ctx: &AuditCardCtx,
    issues: &mut Vec<UiAuditIssue>,
) {
    let is_leaf_content = el.text.is_some() || matches!(el.role, "button" | "checkbox" | "switch");
    if !is_leaf_content || ctx.is_accessory {
        return;
    }
    let r = el.rect;
    let m_left = r[0] - ctx.card_left;
    let m_top = r[1] - ctx.card_top;
    let m_right = ctx.card_right - (r[0] + r[2]);
    let m_bottom = ctx.card_bottom - (r[1] + r[3]);
    if is_notepad_header_element(node_key) {
        let min_hdr = m_left.min(m_bottom);
        if min_hdr < ctx.safe_pad - 1.5 || m_top < 4.0 || m_right < 8.0 {
            issues.push(UiAuditIssue {
                kind: UiAuditKind::SafeMargin,
                node_key: node_key.to_string(),
                rect_dip: r,
                message: format!(
                    "Header margin (l={m_left:.1}, t={m_top:.1}, r={m_right:.1}) violates slim header inset"
                ),
                measured: min_hdr.min(m_top).min(m_right),
                threshold: 4.0,
            });
        }
    } else {
        let min_margin = m_left.min(m_top).min(m_right).min(m_bottom);
        if min_margin < ctx.safe_pad - 1.5 {
            issues.push(UiAuditIssue {
                kind: UiAuditKind::SafeMargin,
                node_key: node_key.to_string(),
                rect_dip: r,
                message: format!(
                    "Content margin {min_margin:.1} violates {:.1} concentric inset",
                    ctx.safe_pad
                ),
                measured: min_margin,
                threshold: ctx.safe_pad,
            });
        }
    }
}

fn audit_single_element(
    el: &ElementInfo,
    ctx: &AuditCardCtx,
    issues: &mut Vec<UiAuditIssue>,
) {
    let r = el.rect;
    let node_key = el.key.clone().unwrap_or_else(|| el.path.clone());
    if node_key.contains("-dev-") || node_key.contains("-chrome-") {
        return;
    }
    let has_nonempty_text = el.text.as_ref().is_some_and(|t| !t.trim().is_empty());
    let is_interactive = matches!(el.role, "button" | "checkbox" | "switch");
    if r[2] <= 1.0 || r[3] <= 1.0 {
        if (has_nonempty_text || is_interactive)
            && r[0] >= ctx.card_left - 2.0
            && r[0] <= ctx.card_right + 2.0
            && r[1] >= ctx.card_top - 2.0
            && r[1] <= ctx.card_bottom + 2.0
        {
            issues.push(UiAuditIssue {
                kind: UiAuditKind::TextCut,
                node_key,
                rect_dip: r,
                message: format!(
                    "Element crushed to zero width/height ({:.1}x{:.1}): {:?}",
                    r[2],
                    r[3],
                    el.text.as_deref().unwrap_or("")
                ),
                measured: r[2].min(r[3]),
                threshold: 2.0,
            });
        }
        return;
    }
    let cx = r[0] + r[2] * 0.5;
    let cy = r[1] + r[3] * 0.5;
    if cx < ctx.card_left || cx > ctx.card_right || cy < ctx.card_top || cy > ctx.card_bottom {
        return;
    }

    let overflowing = el
        .text_size
        .is_some_and(|[tw, _]| r[2] > 1.0 && tw > r[2] + 1.5);
    if el.role != "textbox" && (el.text_cut || overflowing) {
        issues.push(UiAuditIssue {
            kind: UiAuditKind::TextCut,
            node_key: node_key.clone(),
            rect_dip: r,
            message: format!(
                "Text clipped/overflowing in `{node_key}`: {:?}",
                el.text.as_deref().unwrap_or("")
            ),
            measured: el.text_size.map_or(r[2], |[tw, _]| tw),
            threshold: r[2],
        });
    }

    if let Some(ref ts) = el.text_style
        && has_nonempty_text
        && ts.size < WIDGET_MIN_FONT_DIP - 0.05
    {
        issues.push(UiAuditIssue {
            kind: UiAuditKind::SubMinFont,
            node_key: node_key.clone(),
            rect_dip: r,
            message: format!(
                "Font size {:.1} below HIG minimum {WIDGET_MIN_FONT_DIP:.1}",
                ts.size
            ),
            measured: ts.size,
            threshold: WIDGET_MIN_FONT_DIP,
        });
    }

    check_safe_margin(el, &node_key, ctx, issues);

    if is_interactive && (r[2] < WIDGET_MIN_HIT_DIP - 0.5 || r[3] < WIDGET_MIN_HIT_DIP - 0.5) {
        issues.push(UiAuditIssue {
            kind: UiAuditKind::SmallHitTarget,
            node_key: node_key.clone(),
            rect_dip: r,
            message: format!(
                "Interactive hit box {:.1}x{:.1} smaller than {WIDGET_MIN_HIT_DIP:.0}x{WIDGET_MIN_HIT_DIP:.0}",
                r[2], r[3]
            ),
            measured: r[2].min(r[3]),
            threshold: WIDGET_MIN_HIT_DIP,
        });
    }

    if let Some(txt) = &el.text
        && contains_forbidden_emoji(txt)
    {
        issues.push(UiAuditIssue {
            kind: UiAuditKind::ForbiddenEmoji,
            node_key: node_key.clone(),
            rect_dip: r,
            message: format!("Forbidden Emoji/PUA found in `{txt}`; use SfSymbol vector icons"),
            measured: 1.0,
            threshold: 0.0,
        });
    }

    if let Some(fg_color) = el.text_color
        && has_nonempty_text
    {
        let fg_rgb = approx_linear_to_srgb_rgb(fg_color);
        if ctx.has_yellow_notes_header && is_notepad_header_text(&node_key) {
            let (top_rgb, bot_rgb) = crate::colors::widget_notes_fullcolor_header_rgb(ctx.card_is_dark);
            let min_ratio =
                wcag_contrast_ratio(fg_rgb, top_rgb).min(wcag_contrast_ratio(fg_rgb, bot_rgb));
            let fg_lum = relative_luminance(fg_rgb);
            let passes = min_ratio >= WIDGET_MIN_WCAG_CONTRAST
                || (fg_lum >= 0.90 && min_ratio >= 1.55);
            if !passes {
                issues.push(UiAuditIssue {
                    kind: UiAuditKind::LowContrast,
                    node_key,
                    rect_dip: r,
                    message: format!(
                        "Notes banner contrast {min_ratio:.2}:1 (lum {fg_lum:.2}) insufficient on yellow header"
                    ),
                    measured: min_ratio,
                    threshold: WIDGET_MIN_WCAG_CONTRAST,
                });
            }
        } else {
            let ratio = wcag_contrast_ratio(fg_rgb, ctx.effective_bg_rgb);
            if ratio < WIDGET_MIN_WCAG_CONTRAST {
                issues.push(UiAuditIssue {
                    kind: UiAuditKind::LowContrast,
                    node_key,
                    rect_dip: r,
                    message: format!(
                        "Contrast {ratio:.2}:1 below WCAG AA {WIDGET_MIN_WCAG_CONTRAST:.1}:1"
                    ),
                    measured: ratio,
                    threshold: WIDGET_MIN_WCAG_CONTRAST,
                });
            }
        }
    }
}

/// Runs the six automated Apple HIG UI layout & legibility audits against rendered [`ElementInfo`]
/// boxes inside `card_rect = [x, y, w, h]`.
pub fn audit_widget_elements(
    card_rect: [f32; 4],
    card_size: WidgetSize,
    effective_bg_rgb: [u8; 3],
    _tree: &WidgetTree,
    elements: &[ElementInfo],
) -> Vec<UiAuditIssue> {
    let card_left = card_rect[0];
    let card_top = card_rect[1];
    let card_right = card_left + card_rect[2];
    let card_bottom = card_top + card_rect[3];
    let has_yellow_notes_header = elements.iter().any(|e| {
        let r = e.rect;
        let cx = r[0] + r[2] * 0.5;
        let cy = r[1] + r[3] * 0.5;
        e.key
            .as_deref()
            .is_some_and(|k| k.ends_with("-hdr-yellow"))
            && cx >= card_left
            && cx <= card_right
            && cy >= card_top
            && cy <= card_bottom
    });
    let ctx = AuditCardCtx {
        card_left,
        card_top,
        card_right,
        card_bottom,
        safe_pad: if card_size.is_accessory() {
            4.0
        } else {
            card_size.inner_padding_dip()
        },
        is_accessory: card_size.is_accessory(),
        effective_bg_rgb,
        has_yellow_notes_header,
        card_is_dark: relative_luminance(effective_bg_rgb) < 0.30,
    };
    let mut issues = Vec::new();
    for el in elements {
        audit_single_element(el, &ctx, &mut issues);
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, TextStyle, el, row, text};
    use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetNode};

    #[test]
    fn catches_crushed_zero_width_nonempty_text() {
        let tree = WidgetTree {
            manifest_id: "clock_calendar".to_string(),
            size: WidgetSize::Medium,
            background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60,
            smart_relevance_score: 0.8,
            skeleton_loading: false,
            root: KeyedWidgetNode::new("r", WidgetNode::Divider),
        };
        let mut rt = Runtime::new(
            (),
            |_: &(), _| {
                row()
                    .absolute(24.0, 44.0)
                    .size(344.0, 164.0)
                    .padding(14.0)
                    .child(
                        text("10")
                            .key("w1-dnum")
                            .font(TextStyle::new(32.0, 400.0))
                            .color(rune::Color::WHITE)
                            .w(0.0),
                    )
                    .child(el().key("w1-fill").grow(1.0).h(40.0))
            },
            (400.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let issues = audit_widget_elements(
            [24.0, 44.0, 344.0, 164.0],
            WidgetSize::Medium,
            [24, 26, 32],
            &tree,
            &rt.elements(),
        );
        assert!(issues.iter().any(|i| i.kind == UiAuditKind::TextCut));
    }

    #[test]
    fn notes_yellow_header_checks_actual_yellow_stops_and_slim_header_margins() {
        let tree = WidgetTree {
            manifest_id: "notes_quick".to_string(),
            size: WidgetSize::Medium,
            background: WidgetBackground::Gradient {
                from_rgb: [36, 36, 40],
                to_rgb: [27, 27, 31],
                angle_deg: 180.0,
            },
            next_refresh_secs: 300,
            smart_relevance_score: 0.8,
            skeleton_loading: false,
            root: KeyedWidgetNode::new("pad", WidgetNode::Divider),
        };
        let dark_hdr = crate::colors::widget_notes_header_colors(
            shell_widget_ir::WidgetRenderMode::FullColor,
            true,
            rune::Color::WHITE,
        );
        let light_hdr = crate::colors::widget_notes_header_colors(
            shell_widget_ir::WidgetRenderMode::FullColor,
            false,
            rune::Color::BLACK,
        );
        #[derive(Clone, Copy)]
        struct TestHdrCfg {
            ink: rune::Color,
            hdr: crate::colors::NotesHeaderColors,
            top_flush: bool,
        }
        fn hdr_test_view(cfg: &TestHdrCfg, _: &mut rune::Cx<TestHdrCfg>) -> rune::El {
            let mut r = row()
                .key("w1-pad-hdr-yellow")
                .w_full()
                .h(36.0)
                .pl(14.0)
                .pr(10.0)
                .gradient(cfg.hdr.bg_top, cfg.hdr.bg_bottom);
            r = if cfg.top_flush { r.items_start() } else { r.items_center() };
            r = r.child(
                text("快速备忘录")
                    .key("w1-pad-hdr-title")
                    .font(TextStyle::new(13.0, 680.0))
                    .color(cfg.ink)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
            if !cfg.top_flush {
                r = r.child(row().key("w1-pad-copy-btn").role("button").size(26.0, 26.0));
            }
            rune::el().size(400.0, 240.0).child(
                rune::col()
                    .absolute(24.0, 44.0)
                    .size(344.0, 164.0)
                    .child(r),
            )
        }
        let run_with = |cfg: TestHdrCfg, bg_rgb: [u8; 3]| {
            let mut rt = Runtime::new(cfg, hdr_test_view, (400.0, 240.0), Env::new(true, 1.0));
            rt.frame(0.0);
            audit_widget_elements(
                [24.0, 44.0, 344.0, 164.0],
                WidgetSize::Medium,
                bg_rgb,
                &tree,
                &rt.elements(),
            )
        };

        let dark_white_issues = run_with(
            TestHdrCfg {
                ink: dark_hdr.ink,
                hdr: dark_hdr,
                top_flush: false,
            },
            [31, 31, 35],
        );
        assert!(
            dark_white_issues.is_empty(),
            "white ink on dark-mode golden yellow header should pass cleanly: {dark_white_issues:?}"
        );

        let light_white_issues = run_with(
            TestHdrCfg {
                ink: light_hdr.ink,
                hdr: light_hdr,
                top_flush: false,
            },
            [251, 248, 240],
        );
        assert!(
            light_white_issues.is_empty(),
            "white ink on light-mode golden yellow header should pass cleanly: {light_white_issues:?}"
        );

        let mid_gray_issues = run_with(
            TestHdrCfg {
                ink: crate::colors::srgb_rgba(140, 140, 140, 1.0),
                hdr: dark_hdr,
                top_flush: false,
            },
            [31, 31, 35],
        );
        assert!(
            mid_gray_issues.iter().any(|i| i.kind == UiAuditKind::LowContrast),
            "washed-out mid-gray text on golden yellow header must fail LowContrast: {mid_gray_issues:?}"
        );

        let top_flush_issues = run_with(
            TestHdrCfg {
                ink: dark_hdr.ink,
                hdr: dark_hdr,
                top_flush: true,
            },
            [31, 31, 35],
        );
        assert!(
            top_flush_issues.iter().any(|i| i.kind == UiAuditKind::SafeMargin),
            "top-flush header text (m_top < 4.0) must fail SafeMargin: {top_flush_issues:?}"
        );
    }
}
