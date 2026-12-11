use rune::{El, ElementInfo, Spring, TextStyle, el, row, text};
use shell_widget_ir::{UiAuditIssue, WidgetHealthState};

use crate::colors::{widget_dev_overlay_colors, widget_dev_pill_colors};

use super::tokens::{WIDGET_INNER_PADDING_DIP, WIDGET_INNER_RADIUS_DIP, WIDGET_OUTER_RADIUS_DIP};

/// Renders the compact top-right Dev Mode health badge (`OK · 0.4ms`, `UI WARN (N)`,
/// `ERR L42:12`, or `TRAP BUDGET`). Zero allocations when Dev Mode is off.
pub fn render_dev_status_pill(
    instance_id: u64,
    health: &WidgetHealthState,
    ui_issues: &[UiAuditIssue],
    on_open_inspector: Option<std::sync::Arc<dyn Fn(u64) + Send + Sync>>,
) -> El {
    let (level, label) = match health {
        WidgetHealthState::CompileError(errs) => {
            let line = errs.first().map_or(1, |e| e.line);
            let col = errs.first().map_or(1, |e| e.col);
            (2u8, format!("ERR L{line}:{col}"))
        }
        WidgetHealthState::RuntimeTrap(trap) => (2u8, trap.kind.badge_tag().to_string()),
        WidgetHealthState::Ok { render_us } | WidgetHealthState::UiWarn { render_us, .. } => {
            if !ui_issues.is_empty() {
                (1u8, format!("UI WARN ({})", ui_issues.len()))
            } else {
                let ms = (*render_us as f64) / 1000.0;
                (0u8, format!("OK · {ms:.1}ms"))
            }
        }
    };

    let (fill, border, fg) = widget_dev_pill_colors(level);
    let open_cb = on_open_inspector;
    row()
        .key(format!("widget-{instance_id}-dev-pill"))
        .role("button")
        .label(label.clone())
        .h(20.0)
        .px(7.0)
        .center()
        .radius(10.0)
        .fill(fill)
        .border(1.0, border)
        .hit()
        .on_press(rune::TxHandler::any(move |_| {
            if let Some(cb) = &open_cb {
                cb(instance_id);
            }
        }))
        .motion(Spring::NONE)
        .child(
            text(label)
                .key(format!("widget-{instance_id}-dev-pill-txt"))
                .font(TextStyle::new(10.0, 700.0))
                .color(fg)
                .motion(Spring::NONE),
        )
}

/// Renders the `W`-hotkey optical concentric corner caliper (`R22 = P14 + R8`), `ElementInfo`
/// bounding wireframes inside `card_rect`, and optional 2Hz diagnostic flash highlight.
pub fn render_card_wireframe_and_caliper(
    instance_id: u64,
    card_rect: [f32; 4],
    wireframe_on: bool,
    flash_rect: Option<[f32; 4]>,
    elements: &[ElementInfo],
    flash_phase_on: bool,
) -> El {
    let [cx, cy, cw, ch] = card_rect;
    let (caliper_col, pad_col, wire_col, flash_col) = widget_dev_overlay_colors();
    let mut overlay = el()
        .key(format!("widget-{instance_id}-dev-overlay"))
        .absolute(0.0, 0.0)
        .size(cw, ch)
        .a11y_hidden();

    if wireframe_on {
        // Outer R22 boundary ring
        overlay = overlay.child(
            el().key(format!("widget-{instance_id}-dev-caliper-outer"))
                .absolute(0.0, 0.0)
                .size(cw, ch)
                .radius(WIDGET_OUTER_RADIUS_DIP)
                .border(1.2, caliper_col),
        );
        // P14 concentric safe-margin inner caliper (R8 = 22 - 14)
        let iw = (cw - WIDGET_INNER_PADDING_DIP * 2.0).max(4.0);
        let ih = (ch - WIDGET_INNER_PADDING_DIP * 2.0).max(4.0);
        overlay = overlay
            .child(
                el().key(format!("widget-{instance_id}-dev-caliper-inner"))
                    .absolute(WIDGET_INNER_PADDING_DIP, WIDGET_INNER_PADDING_DIP)
                    .size(iw, ih)
                    .radius(WIDGET_INNER_RADIUS_DIP)
                    .border(1.0, pad_col),
            )
            .child(
                text("R22 = P14 + R8")
                    .key(format!("widget-{instance_id}-dev-caliper-lbl"))
                    .absolute(WIDGET_INNER_PADDING_DIP, 2.0)
                    .font(TextStyle::new(9.5, 700.0))
                    .color(caliper_col)
                    .motion(Spring::NONE),
            );

        for (idx, info) in elements.iter().take(48).enumerate() {
            let r = info.rect;
            if r[2] <= 0.5 || r[3] <= 0.5 {
                continue;
            }
            let ex = r[0] + r[2] * 0.5;
            let ey = r[1] + r[3] * 0.5;
            if ex < cx || ex > cx + cw || ey < cy || ey > cy + ch {
                continue;
            }
            let k = info.key.as_deref().unwrap_or("");
            if k.contains("-dev-") || k.contains("-chrome-") {
                continue;
            }
            overlay = overlay.child(
                el().key(format!("widget-{instance_id}-dev-wire-{idx}"))
                    .absolute(r[0] - cx, r[1] - cy)
                    .size(r[2], r[3])
                    .border(0.75, wire_col),
            );
        }
    }

    if let Some(fr) = flash_rect
        && flash_phase_on
    {
        overlay = overlay.child(
            el().key(format!("widget-{instance_id}-dev-flash"))
                .absolute(fr[0] - cx, fr[1] - cy)
                .size(fr[2].max(8.0), fr[3].max(8.0))
                .radius(4.0)
                .border(2.0, flash_col),
        );
    }

    overlay
}
