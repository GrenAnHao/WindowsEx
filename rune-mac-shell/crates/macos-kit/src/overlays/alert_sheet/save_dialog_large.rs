//! Expanded `Large 1000×448` Save Dialog layout builder (`MacSplitView` sidebar + toolbar +
//! 4-column `MacOutlineView`).

use rune::{Align, Color, El, Icon, TextStyle, col, el, icon, row, text};

use crate::chrome::window::MacTrafficLights;
use crate::containers::list_table::{
    MacOutlineNode, MacOutlineView, MacTableCell, MacTableColumn, SortDirection,
    mac_table_thumbnail_icon,
};
use crate::containers::split_view::MacSplitView;
use crate::icons::MacIcon;
use crate::materials::apply_liquid_glass_with_spec;
use crate::theme::MacTheme;
use crate::tokens::sizes::SAVE_DIALOG_CORNER_RADIUS_DIP;
use crate::tokens::typography::{FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography};
use crate::tokens::{GlassTier, MacAccent};

use super::save_dialog_chrome::{
    SaveDialogStyles, make_disclosure_btn, make_focused_field, make_plain_field, make_popup,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn build_save_dialog_large_body(
    kp: &str,
    w: f32,
    h: f32,
    filename: String,
    tags: String,
    format_str: String,
    location: String,
    filename_field: Option<El>,
    tags_field: Option<El>,
    location_popup: Option<El>,
    on_toggle_expand: Option<Box<dyn FnOnce(El) -> El>>,
    browser_content: Option<El>,
    footer: El,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    // Official `Save Dialog - Large` (`1000×448`, `174:9424` + `4361:10562`, `T5-P0-04`):
    // Full-height `210pt` `MacSplitView::save_dialog()` dual-blur sidebar + `790pt`
    // trailing pane (centered `Save As / Tags` + 3-zone toolbar + 4-col `MacOutlineView`
    // + `56pt` footer with `New Folder`).
    let sidebar_content = build_large_sidebar(styles, theme);
    let top_area = build_large_top_area(
        kp,
        filename,
        tags,
        location,
        filename_field,
        tags_field,
        location_popup,
        on_toggle_expand,
        styles,
        theme,
    );
    let file_browser = build_large_file_browser(browser_content, &format_str, styles, theme);

    let trailing_pane = col()
        .w_full()
        .h_full()
        .child(top_area)
        .child(file_browser)
        .child(footer);

    MacSplitView::save_dialog()
        .key(format!("{kp}-split"))
        .size(w, h)
        .corner_radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
        .resizable(false)
        .sidebar(sidebar_content)
        .content(trailing_pane)
        .build(theme)
}

fn build_large_sidebar(styles: &SaveDialogStyles, theme: &MacTheme) -> El {
    let palette = theme.palette();
    let sidebar_toggle_btn = apply_liquid_glass_with_spec(
        row()
            .key("mac-save-dialog-sidebar-toggle")
            .size(36.0, 36.0)
            .center()
            .child(icon(&MacIcon::SIDEBAR_LEFT, 14.0).color(palette.label_primary)),
        theme,
        GlassTier::Small,
        18.0,
        None,
        1.0,
    );

    let sb_top_chrome = row()
        .w_full()
        .h(52.0)
        .px(14.0)
        .center_y()
        .justify_between()
        .child(
            MacTrafficLights::new()
                .key("mac-save-dialog-traffic-lights")
                .window_active(true)
                .build(theme),
        )
        .child(sidebar_toggle_btn);

    let sb_sec_style = TextStyle {
        weight: FONT_WEIGHT_BOLD,
        ..MacTypography::style(MacTextRole::Caption1, true)
    };
    let sb_item_style = TextStyle {
        weight: FONT_WEIGHT_MEDIUM,
        ..styles.sub_style
    };

    let sb_section = |title: &str| {
        row()
            .w_full()
            .h(22.0)
            .px(14.0)
            .items_end()
            .pb(2.0)
            .child(text(title).font(sb_sec_style).color(palette.label_tertiary))
    };

    let sb_row = |ic: &'static Icon, label: &str, selected: bool| {
        let pill_bg = if selected {
            if theme.dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::BLACK.alpha(0.08)
            }
        } else {
            Color::TRANSPARENT
        };
        row()
            .w_full()
            .h(24.0)
            .px(10.0)
            .child(
                row()
                    .w_full()
                    .h(24.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(8.0)
                    .continuous_corners()
                    .fill(pill_bg)
                    .child(icon(ic, 12.0).color(if selected {
                        theme.accent_color()
                    } else {
                        palette.label_secondary
                    }))
                    .child(
                        text(label)
                            .font(sb_item_style)
                            .color(palette.label_primary)
                            .truncate(),
                    ),
            )
    };

    let sb_tag_row = |label: &str, dot: Color| {
        row()
            .w_full()
            .h(24.0)
            .px(18.0)
            .gap(8.0)
            .center_y()
            .child(el().size(9.0, 9.0).radius(4.5).fill(dot).a11y_hidden())
            .child(
                text(label)
                    .font(sb_item_style)
                    .color(palette.label_primary)
                    .truncate(),
            )
    };

    col()
        .key("mac-save-dialog-sidebar")
        .w_full()
        .h_full()
        .pb(12.0)
        .gap(1.0)
        .child(sb_top_chrome)
        .child(sb_section(theme.tr("Favorites", "个人收藏")))
        .child(sb_row(
            &MacIcon::REFRESH,
            theme.tr("Recents", "最近项目"),
            false,
        ))
        .child(sb_row(&MacIcon::STAR, theme.tr("Desktop", "桌面"), false))
        .child(sb_row(
            &MacIcon::FOLDER,
            theme.tr("Documents", "文稿"),
            true,
        ))
        .child(sb_row(&MacIcon::DOC, theme.tr("Downloads", "下载"), false))
        .child(sb_section(theme.tr("Locations", "位置")))
        .child(sb_row(&MacIcon::SPARKLES, "iCloud Drive", false))
        .child(sb_row(&MacIcon::FOLDER, "Macintosh HD", false))
        .child(sb_section(theme.tr("Tags", "标签")))
        .child(sb_tag_row(
            theme.tr("Red", "红色"),
            MacAccent::Red.color(theme.dark, theme.high_contrast),
        ))
        .child(sb_tag_row(
            theme.tr("Blue", "蓝色"),
            MacAccent::Blue.color(theme.dark, theme.high_contrast),
        ))
}

#[allow(clippy::too_many_arguments)]
fn build_large_top_area(
    kp: &str,
    filename: String,
    tags: String,
    location: String,
    filename_field: Option<El>,
    tags_field: Option<El>,
    location_popup: Option<El>,
    on_toggle_expand: Option<Box<dyn FnOnce(El) -> El>>,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let save_as_el_lg =
        filename_field.unwrap_or_else(|| make_focused_field(filename, 330.0, styles, theme));
    let tags_el_lg = tags_field.unwrap_or_else(|| {
        make_plain_field(tags, theme.tr("Add Tags…", "添加标签…"), 330.0, styles, theme)
    });
    let where_el_lg = location_popup
        .unwrap_or_else(|| make_popup(Some(&MacIcon::FOLDER), location, 184.0, styles, theme));
    let mut disc_btn_lg = make_disclosure_btn(true, styles, theme);
    if let Some(toggle) = on_toggle_expand {
        disc_btn_lg = toggle(disc_btn_lg);
    }

    // Top centered form header (`Save As` + `Tags`).
    let save_as_row = row()
        .key(format!("{kp}-filename-row"))
        .w(410.0)
        .min_h(24.0)
        .gap(8.0)
        .center_y()
        .child(
            row()
                .w(72.0)
                .justify_end()
                .child(
                    text(theme.tr("Save As:", "存储为："))
                        .font(styles.form_label_tight)
                        .color(palette.label_secondary),
                ),
        )
        .child(save_as_el_lg);

    let tags_row = row()
        .key(format!("{kp}-tags-row"))
        .w(410.0)
        .min_h(24.0)
        .gap(8.0)
        .center_y()
        .child(
            row()
                .w(72.0)
                .justify_end()
                .child(
                    text(theme.tr("Tags:", "标签："))
                        .font(styles.form_label_tight)
                        .color(palette.label_secondary),
                ),
        )
        .child(tags_el_lg);

    // 3-zone Browser Toolbar: Left (Back/Forward + View/Sort), Center (`Where` +
    // collapse), Right (`168×24 r=8` Search).
    let nav_seg = row()
        .w(48.0)
        .h(24.0)
        .radius(6.0)
        .continuous_corners()
        .fill(styles.popup_bg)
        .center_y()
        .child(
            row()
                .w(23.5)
                .h(24.0)
                .center()
                .child(icon(&MacIcon::CHEVRON_LEFT, 10.0).color(palette.label_secondary)),
        )
        .child(
            el().w(styles.hairline)
                .h(14.0)
                .fill(palette.table_column_separator)
                .a11y_hidden(),
        )
        .child(
            row()
                .w(23.5)
                .h(24.0)
                .center()
                .child(icon(&MacIcon::CHEVRON_RIGHT, 10.0).color(palette.label_tertiary)),
        );

    let view_sort = row()
        .w(67.0)
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .continuous_corners()
        .fill(styles.popup_bg)
        .center()
        .child(icon(&MacIcon::SLIDERS_HORIZONTAL, 12.0).color(palette.label_primary))
        .child(icon(&MacIcon::CHEVRON_DOWN, 9.0).color(palette.label_secondary));

    let toolbar_left = row().gap(8.0).center_y().child(nav_seg).child(view_sort);
    let toolbar_center = row()
        .key(format!("{kp}-where-row"))
        .gap(8.0)
        .center_y()
        .child(where_el_lg)
        .child(disc_btn_lg);

    let toolbar_search = row()
        .key(format!("{kp}-search"))
        .w(168.0)
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(styles.field_bg)
        .border(styles.hairline, styles.field_border)
        .child(icon(&MacIcon::SEARCH, 11.5).color(palette.label_tertiary))
        .child(
            text(theme.tr("Search", "搜索"))
                .font(styles.body_style)
                .color(palette.label_tertiary),
        );

    let toolbar_strip = row()
        .key(format!("{kp}-toolbar"))
        .w_full()
        .h(24.0)
        .center_y()
        .justify_between()
        .child(toolbar_left)
        .child(toolbar_center)
        .child(toolbar_search);

    col()
        .w_full()
        .pt(14.0)
        .px(18.0)
        .pb(10.0)
        .gap(8.0)
        .items_center()
        .child(save_as_row)
        .child(tags_row)
        .child(toolbar_strip)
}

fn build_large_file_browser(
    browser_content: Option<El>,
    format_str: &str,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    if let Some(custom) = browser_content {
        return custom.w_full().grow(1.0).min_h(0.0);
    }
    let palette = theme.palette();
    // Middle 4-column `MacOutlineView` (`Name`, `Date Modified`, `Size`, `Kind`).
    let outline = MacOutlineView::new()
        .key("mac-save-dialog-filelist")
        .column(MacTableColumn::new("name", theme.tr("Name", "名称")).flex(2.0).sortable(true))
        .column(
            MacTableColumn::new("modified", theme.tr("Date Modified", "修改日期")).width(148.0),
        )
        .column(
            MacTableColumn::new("size", theme.tr("Size", "大小"))
                .width(84.0)
                .align(Align::End),
        )
        .column(MacTableColumn::new("kind", theme.tr("Kind", "种类")).width(136.0))
        .sort("name", SortDirection::Ascending)
        .root(
            MacOutlineNode::new("dlg-f0", "Design Assets")
                .thumbnail(mac_table_thumbnail_icon(
                    &MacIcon::FOLDER,
                    theme.accent_color(),
                    theme,
                ))
                .expanded(true)
                .cells(vec![
                    MacTableCell::text("Today, 14:20"),
                    MacTableCell::tabular("--"),
                    MacTableCell::text("Folder"),
                ])
                .child(
                    MacOutlineNode::new("dlg-f0-a", "LiquidGlass.fig")
                        .thumbnail(mac_table_thumbnail_icon(
                            &MacIcon::DOC,
                            MacAccent::Purple.color(theme.dark, theme.high_contrast),
                            theme,
                        ))
                        .selected(true)
                        .cells(vec![
                            MacTableCell::text("Today, 13:05"),
                            MacTableCell::tabular("48.2 MB"),
                            MacTableCell::text("Figma Document"),
                        ]),
                ),
        )
        .root(
            MacOutlineNode::new("dlg-f1", "Release Notes.md")
                .thumbnail(mac_table_thumbnail_icon(
                    &MacIcon::DOC,
                    palette.label_secondary,
                    theme,
                ))
                .cells(vec![
                    MacTableCell::text("Yesterday, 19:42"),
                    MacTableCell::tabular("18 KB"),
                    MacTableCell::text("Markdown"),
                ]),
        )
        .root(
            MacOutlineNode::new("dlg-f2", "Quarterly Report.rtf")
                .thumbnail(mac_table_thumbnail_icon(
                    &MacIcon::DOC,
                    MacAccent::Blue.color(theme.dark, theme.high_contrast),
                    theme,
                ))
                .cells(vec![
                    MacTableCell::text("Nov 26, 09:15"),
                    MacTableCell::tabular("244 KB"),
                    MacTableCell::text(format_str),
                ]),
        )
        .min_visible_rows(9)
        .build(theme);

    el().key("mac-save-dialog-browser")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .border_sides(
            [styles.hairline, 0.0, styles.hairline, 0.0],
            palette.table_column_separator,
        )
        .child(outline)
}
