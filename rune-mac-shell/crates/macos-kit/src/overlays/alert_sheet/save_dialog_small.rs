//! Compact `Small 390×318` Save Dialog layout builder.

use rune::{El, Icon, TextStyle, col, icon, row, text};

use crate::icons::MacIcon;
use crate::theme::MacTheme;
use crate::tokens::sizes::SAVE_DIALOG_CORNER_RADIUS_DIP;
use crate::tokens::typography::{MacTextRole, MacTypography};

use super::save_dialog_chrome::{
    SaveDialogStyles, make_disclosure_btn, make_focused_field, make_plain_field, make_popup,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn build_save_dialog_small_body(
    kp: &str,
    header_icon: Option<&'static Icon>,
    title_str: String,
    desc_str: String,
    filename: String,
    tags: String,
    format_str: String,
    location: String,
    filename_field: Option<El>,
    tags_field: Option<El>,
    format_popup: Option<El>,
    location_popup: Option<El>,
    on_toggle_expand: Option<Box<dyn FnOnce(El) -> El>>,
    footer: El,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    // Official `Save Dialog - Small` (`390×318`, `171:9049`, `T5-P0-04`):
    // Clean 2-col layout (`pad = [20, 40, 10, 40]`, `80pt` right-aligned labels +
    // `223pt` controls: `Save As`, `Tags`, `File Format`, `Where`).
    let header_text = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(5.0)
        .child(
            text(title_str)
                .font(MacTypography::style(MacTextRole::Headline, false))
                .color(palette.label_primary)
                .truncate(),
        )
        .child(
            text(desc_str)
                .font(styles.sub_style)
                .color(palette.label_secondary)
                .wrap()
                .w_full(),
        );

    let header_block = if let Some(ic) = header_icon {
        row()
            .w_full()
            .pb(6.0)
            .gap(6.0)
            .center_y()
            .child(
                row()
                    .w(81.0)
                    .justify_end()
                    .center_y()
                    .child(
                        row()
                            .size(44.0, 44.0)
                            .radius(10.0)
                            .continuous_corners()
                            .fill(theme.accent_color().alpha(if theme.dark { 0.20 } else { 0.12 }))
                            .center()
                            .child(icon(ic, 22.0).color(theme.accent_color())),
                    ),
            )
            .child(header_text)
    } else {
        header_text.w_full().pb(6.0)
    };

    let label_slot = |lbl: &str, style: TextStyle| {
        row()
            .w(81.0)
            .h(24.0)
            .justify_end()
            .center_y()
            .child(text(lbl).font(style).color(palette.label_secondary))
    };

    let save_as_el =
        filename_field.unwrap_or_else(|| make_focused_field(filename, 223.0, styles, theme));
    let tags_el = tags_field.unwrap_or_else(|| {
        make_plain_field(tags, theme.tr("Add Tags…", "添加标签…"), 223.0, styles, theme)
    });
    let format_el = format_popup.unwrap_or_else(|| make_popup(None, format_str, 223.0, styles, theme));
    let where_el = location_popup
        .unwrap_or_else(|| make_popup(Some(&MacIcon::FOLDER), location, 191.0, styles, theme));
    let mut disc_btn = make_disclosure_btn(false, styles, theme);
    if let Some(toggle) = on_toggle_expand {
        disc_btn = toggle(disc_btn);
    }

    let save_as_row = row()
        .key(format!("{kp}-filename-row"))
        .w_full()
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .child(label_slot(theme.tr("Save As:", "存储为："), styles.form_label_tight))
        .child(save_as_el);

    let tags_row = row()
        .key(format!("{kp}-tags-row"))
        .w_full()
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .child(label_slot(theme.tr("Tags:", "标签："), styles.form_label_tight))
        .child(tags_el);

    let format_row = row()
        .key(format!("{kp}-format-row"))
        .w_full()
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .child(label_slot(
            theme.tr("File Format:", "文件格式："),
            styles.form_label_tight,
        ))
        .child(format_el);

    let where_row = row()
        .key(format!("{kp}-where-row"))
        .w_full()
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .child(label_slot(theme.tr("Where:", "位置："), styles.form_label_normal))
        .child(
            row()
                .w(223.0)
                .gap(8.0)
                .center_y()
                .child(where_el)
                .child(disc_btn),
        );

    let top_section = col()
        .key(format!("{kp}-top-section"))
        .w_full()
        .grow(1.0)
        .pt(20.0)
        .pr(40.0)
        .pb(10.0)
        .pl(40.0)
        .gap(12.0)
        .child(header_block)
        .child(save_as_row)
        .child(tags_row)
        .child(format_row)
        .child(where_row);

    col()
        .w_full()
        .h_full()
        .radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
        .continuous_corners()
        .clip_rounded(SAVE_DIALOG_CORNER_RADIUS_DIP)
        .child(top_section)
        .child(footer)
}
