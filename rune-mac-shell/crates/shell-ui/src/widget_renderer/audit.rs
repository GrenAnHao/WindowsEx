use rune::ElementInfo;
use shell_widget_ir::{
    UiAuditIssue, UiAuditKind, WidgetSize, WidgetTree, contains_forbidden_emoji,
};

use super::mode_color::{approx_linear_to_srgb_rgb, wcag_contrast_ratio};
use super::tokens::{WIDGET_MIN_FONT_DIP, WIDGET_MIN_HIT_DIP, WIDGET_MIN_WCAG_CONTRAST};

/// Runs the six automated Apple HIG UI layout & legibility audits against rendered [`ElementInfo`]
/// boxes inside `card_rect = [x, y, w, h]`.
pub fn audit_widget_elements(
    card_rect: [f32; 4],
    card_size: WidgetSize,
    effective_bg_rgb: [u8; 3],
    _tree: &WidgetTree,
    elements: &[ElementInfo],
) -> Vec<UiAuditIssue> {
    let mut issues = Vec::new();
    let card_left = card_rect[0];
    let card_top = card_rect[1];
    let card_right = card_left + card_rect[2];
    let card_bottom = card_top + card_rect[3];
    let safe_pad = if card_size.is_accessory() {
        4.0
    } else {
        card_size.inner_padding_dip()
    };

    for el in elements {
        let r = el.rect;
        let node_key = el.key.clone().unwrap_or_else(|| el.path.clone());
        if node_key.contains("-dev-") || node_key.contains("-chrome-") {
            continue;
        }
        let has_nonempty_text = el.text.as_ref().is_some_and(|t| !t.trim().is_empty());
        let is_interactive = matches!(el.role, "button" | "checkbox" | "switch");
        if r[2] <= 1.0 || r[3] <= 1.0 {
            if (has_nonempty_text || is_interactive)
                && r[0] >= card_left - 2.0
                && r[0] <= card_right + 2.0
                && r[1] >= card_top - 2.0
                && r[1] <= card_bottom + 2.0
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
            continue;
        }
        // Only inspect elements belonging spatially to this card (`>= 50%` center inside card).
        let cx = r[0] + r[2] * 0.5;
        let cy = r[1] + r[3] * 0.5;
        if cx < card_left || cx > card_right || cy < card_top || cy > card_bottom {
            continue;
        }

        // 1. TextCut (ellipsis truncation OR natural width overflowing box)
        let overflowing = el
            .text_size
            .is_some_and(|[tw, _]| r[2] > 1.0 && tw > r[2] + 1.5);
        if el.text_cut || overflowing {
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

        // 2. SubMinFont (< 11.0 DIP)
        if let Some(ref ts) = el.text_style
            && el.text.as_ref().is_some_and(|t| !t.trim().is_empty())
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

        // 3. SafeMargin violation (leaf text / controls intruding outer concentric pad)
        let is_leaf_content = el.text.is_some() || matches!(el.role, "button" | "checkbox" | "switch");
        if is_leaf_content && !card_size.is_accessory() {
            let min_margin = (r[0] - card_left)
                .min(r[1] - card_top)
                .min(card_right - (r[0] + r[2]))
                .min(card_bottom - (r[1] + r[3]));
            if min_margin < safe_pad - 1.5 {
                issues.push(UiAuditIssue {
                    kind: UiAuditKind::SafeMargin,
                    node_key: node_key.clone(),
                    rect_dip: r,
                    message: format!(
                        "Content margin {min_margin:.1} violates {safe_pad:.1} concentric inset"
                    ),
                    measured: min_margin,
                    threshold: safe_pad,
                });
            }
        }

        // 4. SmallHitTarget (< 24x24 DIP)
        if matches!(el.role, "button" | "checkbox" | "switch")
            && (r[2] < WIDGET_MIN_HIT_DIP - 0.5 || r[3] < WIDGET_MIN_HIT_DIP - 0.5)
        {
            let min_dim = r[2].min(r[3]);
            issues.push(UiAuditIssue {
                kind: UiAuditKind::SmallHitTarget,
                node_key: node_key.clone(),
                rect_dip: r,
                message: format!(
                    "Interactive hit box {:.1}x{:.1} smaller than {WIDGET_MIN_HIT_DIP:.0}x{WIDGET_MIN_HIT_DIP:.0}",
                    r[2], r[3]
                ),
                measured: min_dim,
                threshold: WIDGET_MIN_HIT_DIP,
            });
        }

        // 5. ForbiddenEmoji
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

        // 6. LowContrast (WCAG < 4.5:1)
        if let Some(fg_color) = el.text_color
            && el.text.as_ref().is_some_and(|t| !t.trim().is_empty())
        {
            let fg_rgb = approx_linear_to_srgb_rgb(fg_color);
            let ratio = wcag_contrast_ratio(fg_rgb, effective_bg_rgb);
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
}
